use crate::{
    playback::{primary_artist, strip_feature_tags, Track},
    timing::{self, group_syllables, Credit, Line, Lyrics, Word},
};
use base64::{engine::general_purpose::STANDARD, Engine};
use flate2::read::ZlibDecoder;
use serde_json::Value;
use std::{
    collections::HashMap,
    io::Read,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use url::Url;

const DURATION_TOLERANCE: f64 = 8.0;
const USER_AGENT: &str = concat!(
    "Ultratone/",
    env!("CARGO_PKG_VERSION"),
    " (open-source lyrics app)"
);
const KRC_KEY: [u8; 16] = [
    0x40, 0x47, 0x61, 0x77, 0x5E, 0x32, 0x74, 0x47, 0x51, 0x36, 0x31, 0x2D, 0xCE, 0xD2, 0x6E, 0x69,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SourceKind {
    LrcRed,
    BiniLyrics,
    KuGou,
    BetterLyrics,
    Musixmatch,
}

impl SourceKind {
    const ALL: [Self; 5] = [
        Self::LrcRed,
        Self::BiniLyrics,
        Self::KuGou,
        Self::BetterLyrics,
        Self::Musixmatch,
    ];
}

#[derive(Default)]
struct Health {
    failures: HashMap<SourceKind, (u8, Instant)>,
}

impl Health {
    fn is_tripped(&self, id: SourceKind) -> bool {
        self.failures
            .get(&id)
            .is_some_and(|(count, until)| *count >= 3 && Instant::now() < *until)
    }

    fn record(&mut self, id: SourceKind, ok: bool) {
        if ok {
            self.failures.remove(&id);
        } else {
            let count = self.failures.get(&id).map_or(0, |(n, _)| *n).saturating_add(1);
            self.failures
                .insert(id, (count, Instant::now() + Duration::from_secs(600)));
        }
    }
}

#[derive(Clone)]
pub struct Provider {
    lyricsplus: crate::lyricsplus::Provider,
    health: Arc<Mutex<Health>>,
    musixmatch_key: Option<String>,
}

impl Provider {
    pub fn new() -> Self {
        let musixmatch_key = std::env::var("ULTRATONE_MUSIXMATCH_KEY")
            .or_else(|_| std::env::var("MUSIXMATCH_API_KEY"))
            .ok()
            .map(|k| k.trim().to_owned())
            .filter(|k| !k.is_empty());
        Self {
            lyricsplus: crate::lyricsplus::Provider::new(),
            health: Arc::new(Mutex::new(Health::default())),
            musixmatch_key,
        }
    }

    /// Run Constelyric providers concurrently: all healthy sources race at once
    /// and the first word-synced result cancels slower queries and wins immediately.
    #[cfg(test)]
    pub fn lyrics(&mut self, agent: &ureq::Agent, track: &Track) -> Option<Lyrics> {
        let stop = Arc::new(AtomicBool::new(false));
        let winner = self.lyrics_fast(agent, track, &stop);
        stop.store(true, Ordering::Relaxed);
        winner
    }

    pub fn lyrics_fast(
        &self,
        agent: &ureq::Agent,
        track: &Track,
        stop: &Arc<AtomicBool>,
    ) -> Option<Lyrics> {
        enum Found {
            Source(Result<Option<Lyrics>, ()>),
            Plus(Option<Lyrics>),
        }

        let (tx, rx) = mpsc::channel();
        let mut active = 0_usize;

        let spawn_source = |kind: SourceKind,
                            op: Box<dyn FnOnce(&ureq::Agent, &Track, &AtomicBool) -> Result<Option<Lyrics>, ()> + Send>| {
            if self.health.lock().unwrap().is_tripped(kind) {
                return 0;
            }
            let tx = tx.clone();
            let agent = agent.clone();
            let track = track.clone();
            let stop = stop.clone();
            let health = self.health.clone();
            thread::spawn(move || {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                let res = op(&agent, &track, &stop);
                health.lock().unwrap().record(kind, res.is_ok());
                let _ = tx.send(Found::Source(res));
            });
            1
        };

        active += spawn_source(
            SourceKind::LrcRed,
            Box::new(|a, t, s| fetch_lrcred(a, t, s)),
        );
        active += spawn_source(
            SourceKind::BiniLyrics,
            Box::new(|a, t, s| fetch_binilyrics(a, t, s)),
        );
        active += spawn_source(
            SourceKind::BetterLyrics,
            Box::new(|a, t, s| fetch_betterlyrics(a, t, s)),
        );
        active += spawn_source(
            SourceKind::KuGou,
            Box::new(|a, t, s| fetch_kugou(a, t, s)),
        );

        {
            active += 1;
            let tx = tx.clone();
            let agent = agent.clone();
            let track = track.clone();
            let stop = stop.clone();
            let plus = self.lyricsplus.clone();
            thread::spawn(move || {
                let res = plus.lyrics_fast(&agent, &track, &stop);
                let _ = tx.send(Found::Plus(res));
            });
        }

        if let Some(key) = self.musixmatch_key.clone() {
            active += spawn_source(
                SourceKind::Musixmatch,
                Box::new(move |a, t, s| fetch_musixmatch(a, t, &key, s)),
            );
        }

        drop(tx);
        let _ = SourceKind::ALL;
        let mut fallback: Option<Lyrics> = None;
        let mut pending = active;
        while pending > 0 {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            match rx.recv_timeout(Duration::from_millis(20)) {
                Ok(msg) => {
                    pending -= 1;
                    let candidate = match msg {
                        Found::Source(Ok(found)) => found,
                        Found::Source(Err(())) => None,
                        Found::Plus(found) => found,
                    };
                    if let Some(lyrics) = candidate {
                        if !lyrics.lines.is_empty() {
                            stop.store(true, Ordering::Relaxed);
                            return Some(lyrics);
                        }
                        if fallback.is_none() && lyrics.has_lines() {
                            fallback = Some(lyrics);
                        }
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        fallback
    }
}

pub(crate) fn clean_title(raw: &str) -> String {
    let mut s = String::with_capacity(raw.len());
    let mut round = 0_usize;
    let mut square = 0_usize;
    for c in raw.chars() {
        match c {
            '(' => round += 1,
            ')' if round > 0 => round -= 1,
            '[' => square += 1,
            ']' if square > 0 => square -= 1,
            _ if round == 0 && square == 0 => s.push(c),
            _ => {}
        }
    }
    let trimmed = s.trim();
    let lower = trimmed.to_ascii_lowercase();
    let cut = [" - ", " | ", " feat. ", " feat ", " ft. ", " ft "]
        .iter()
        .filter_map(|sep| lower.find(sep))
        .min()
        .unwrap_or(trimmed.len());
    let head = trimmed[..cut].trim();
    if head.is_empty() {
        strip_feature_tags(raw).trim().to_owned()
    } else {
        head.to_owned()
    }
}

pub(crate) fn first_artist(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    let cut = [",", "&", ";", "/", " feat. ", " feat ", " ft. ", " ft ", " and "]
        .iter()
        .filter_map(|sep| lower.find(sep))
        .min()
        .unwrap_or(raw.len());
    let head = raw[..cut].trim();
    if head.is_empty() {
        primary_artist(raw).trim().to_owned()
    } else {
        head.to_owned()
    }
}

fn query_pairs(track: &Track) -> Vec<(String, String)> {
    let first = (track.row.artist.clone(), track.row.title.clone());
    let cleaned = (first_artist(&track.row.artist), clean_title(&track.row.title));
    let mut out = Vec::with_capacity(3);
    if !cleaned.0.is_empty() && !cleaned.1.is_empty() {
        out.push(cleaned);
    }
    if !out.iter().any(|p| p == &first) && !first.0.is_empty() && !first.1.is_empty() {
        out.push(first);
    }
    let prim = primary_artist(&track.row.artist).to_owned();
    let stripped = strip_feature_tags(&track.row.title).to_owned();
    if !prim.is_empty()
        && !stripped.is_empty()
        && !out.iter().any(|(a, t)| a == &prim && t == &stripped)
    {
        out.push((prim, stripped));
    }
    out
}

fn dur_ok(ours: f64, theirs: Option<f64>) -> bool {
    if ours < 1.0 {
        return true;
    }
    match theirs {
        Some(t) if t.is_finite() && t > 0.0 => (ours - t).abs() <= DURATION_TOLERANCE,
        _ => true,
    }
}

fn get_json(agent: &ureq::Agent, url: &str, limit: u64) -> Result<Option<Value>, ()> {
    match agent.get(url).header("User-Agent", USER_AGENT).call() {
        Ok(mut response) => Ok(response.body_mut().with_config().limit(limit).read_json().ok()),
        Err(ureq::Error::StatusCode(404)) => Ok(None),
        Err(ureq::Error::StatusCode(429 | 500..=599)) => Err(()),
        Err(ureq::Error::StatusCode(_)) => Ok(None),
        Err(_) => Err(()),
    }
}

fn get_text(agent: &ureq::Agent, url: &str, limit: u64) -> Result<Option<String>, ()> {
    match agent.get(url).header("User-Agent", USER_AGENT).call() {
        Ok(mut response) => Ok(response
            .body_mut()
            .with_config()
            .limit(limit)
            .read_to_string()
            .ok()),
        Err(ureq::Error::StatusCode(404)) => Ok(None),
        Err(ureq::Error::StatusCode(429 | 500..=599)) => Err(()),
        Err(ureq::Error::StatusCode(_)) => Ok(None),
        Err(_) => Err(()),
    }
}

fn valid_isrc(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()
        && trimmed.len() <= 32
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
    .then_some(trimmed)
}

pub(crate) fn parse_lrcred_song(song: &Value, duration: f64, isrc: Option<&str>) -> Option<Lyrics> {
    let song_dur = song["duration"].as_f64();
    if !dur_ok(duration, song_dur) {
        return None;
    }
    let lyr = &song["lyrics"];
    let word_level = lyr["sync"].as_str() == Some("word");
    let mut word_lines = Vec::new();
    let mut line_cues = Vec::new();
    for ln in lyr["lines"].as_array().into_iter().flatten().take(1_800) {
        let text = ln["text"].as_str().unwrap_or("").trim();
        if text.is_empty() || text.len() > 1_400 {
            continue;
        }
        let b = ln["begin"].as_f64().unwrap_or(0.0);
        let e = ln["end"].as_f64().unwrap_or(b + 4.0).max(b);
        let mut words = Vec::new();
        if word_level {
            if let Some(entries) = ln["words"].as_array() {
                for word in entries.iter().take(240) {
                    let Some(sylls) = word.as_array() else {
                        continue;
                    };
                    if sylls.is_empty() {
                        continue;
                    }
                    let joined: String = sylls
                        .iter()
                        .filter_map(|s| s["text"].as_str())
                        .collect();
                    let trimmed = joined.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let t0 = sylls[0]["begin"].as_f64().unwrap_or(b);
                    let t1 = sylls
                        .last()
                        .and_then(|s| s["end"].as_f64())
                        .unwrap_or(t0 + 0.2);
                    if t0.is_finite() && t0 >= 0.0 && t1.is_finite() {
                        words.push(Word {
                            text: trimmed.to_owned(),
                            start: t0,
                            end: t1.max(t0 + 0.05),
                        });
                    }
                }
            }
        }
        if !words.is_empty() {
            let line_text = words
                .iter()
                .map(|w| w.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            word_lines.push(Line {
                text: line_text,
                words,
            });
        } else {
            line_cues.push((b, e, text.to_owned()));
        }
    }

    let credit_url = isrc
        .and_then(valid_isrc)
        .map(|code| format!("https://lrc.red/s/{code}"));
    let credits = vec![Credit {
        label: "Lyrics from lrc.red".into(),
        url: credit_url,
    }];
    let resolved_dur = song_dur.unwrap_or(duration);

    if !word_lines.is_empty() {
        return Some(Lyrics::with_word_lines(
            word_lines,
            line_cues,
            resolved_dur,
            credits,
        ));
    }
    if !line_cues.is_empty() {
        return Some(Lyrics::cues_only(line_cues, resolved_dur, credits));
    }
    if let Some(ttml_raw) = song["source"].as_str().filter(|s| s.trim_start().starts_with('<')) {
        let mut lyrics = timing::ttml(ttml_raw);
        if lyrics.has_lines() {
            lyrics.credits = credits;
            return Some(lyrics);
        }
    }
    None
}

fn fetch_lrcred(
    agent: &ureq::Agent,
    track: &Track,
    stop: &AtomicBool,
) -> Result<Option<Lyrics>, ()> {
    for (artist, title) in query_pairs(track) {
        if stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let Ok(mut url) = Url::parse("https://lrc.red/match.json") else {
            continue;
        };
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("track", &title).append_pair("artist", &artist);
            if track.duration >= 1.0 {
                pairs.append_pair("duration", &track.duration.round().to_string());
            }
        }
        let Some(matched) = get_json(agent, url.as_str(), 500_000)? else {
            continue;
        };
        let Some(isrc) = matched["hits"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|h| h["isrc"].as_str())
            .find_map(valid_isrc)
        else {
            continue;
        };
        let song_url = format!("https://lrc.red/s/{isrc}.song.json");
        let Some(song) = get_json(agent, &song_url, 1_500_000)? else {
            continue;
        };
        if let Some(lyrics) = parse_lrcred_song(&song, track.duration, Some(isrc)) {
            return Ok(Some(lyrics));
        }
    }
    Ok(None)
}

fn fetch_binilyrics(
    agent: &ureq::Agent,
    track: &Track,
    stop: &AtomicBool,
) -> Result<Option<Lyrics>, ()> {
    for (artist, title) in query_pairs(track) {
        if stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let Ok(mut url) = Url::parse("https://lyrics-api.binimum.org/") else {
            continue;
        };
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("track", &title).append_pair("artist", &artist);
            if track.duration >= 1.0 {
                pairs.append_pair("duration", &track.duration.round().to_string());
            }
        }
        let Some(data) = get_json(agent, url.as_str(), 500_000)? else {
            continue;
        };
        let Some(ttml_url) = data["results"]
            .as_array()
            .and_then(|arr| arr.first())
            .and_then(|first| first["lyricsUrl"].as_str())
            .filter(|raw| Url::parse(raw).is_ok_and(|u| u.scheme() == "https"))
        else {
            continue;
        };
        let Some(raw) = get_text(agent, ttml_url, 1_500_000)? else {
            continue;
        };
        let mut lyrics = timing::ttml(&raw);
        if lyrics.has_lines() {
            lyrics.credits = vec![Credit {
                label: "Lyrics from BiniLyrics".into(),
                url: Some(ttml_url.to_owned()),
            }];
            return Ok(Some(lyrics));
        }
    }
    Ok(None)
}

pub(crate) fn decode_krc(encoded_base64: &str) -> Option<String> {
    let raw = STANDARD.decode(encoded_base64.trim()).ok()?;
    if raw.len() <= 4 {
        return None;
    }
    let decoded: Vec<u8> = raw[4..]
        .iter()
        .enumerate()
        .map(|(i, b)| b ^ KRC_KEY[i % KRC_KEY.len()])
        .collect();
    let mut out = Vec::new();
    ZlibDecoder::new(decoded.as_slice())
        .take(2 * 1024 * 1024)
        .read_to_end(&mut out)
        .ok()?;
    Some(String::from_utf8_lossy(&out).into_owned())
}

pub(crate) fn parse_krc(text: &str) -> Lyrics {
    let mut word_lines = Vec::new();
    let mut line_cues = Vec::new();
    for row in text.lines().take(1_600) {
        let Some(rest_bracket) = row.trim().strip_prefix('[') else {
            continue;
        };
        let Some((header, body)) = rest_bracket.split_once(']') else {
            continue;
        };
        let Some((ls_s, ld_s)) = header.split_once(',') else {
            continue;
        };
        let (Ok(ls_ms), Ok(ld_ms)) = (ls_s.trim().parse::<u64>(), ld_s.trim().parse::<u64>()) else {
            continue;
        };
        let ls = ls_ms as f64 / 1000.0;
        let ld = ld_ms as f64 / 1000.0;

        let mut sylls = Vec::new();
        let mut cursor = body;
        while let Some(open) = cursor.find('<') {
            cursor = &cursor[open + 1..];
            let Some(close) = cursor.find('>') else {
                break;
            };
            let nums = &cursor[..close];
            cursor = &cursor[close + 1..];
            let next_tag = cursor.find('<').unwrap_or(cursor.len());
            let txt = &cursor[..next_tag];
            cursor = &cursor[next_tag..];

            let mut parts = nums.split(',');
            let (Some(off_s), Some(dur_s), Some(_)) =
                (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let (Ok(off_ms), Ok(dur_ms)) =
                (off_s.trim().parse::<u64>(), dur_s.trim().parse::<u64>())
            else {
                continue;
            };
            if !txt.is_empty() {
                let t0 = ls + off_ms as f64 / 1000.0;
                let t1 = t0 + dur_ms as f64 / 1000.0;
                sylls.push((txt.to_owned(), t0, t1));
            }
        }

        let words = group_syllables(sylls);
        if !words.is_empty() {
            let line_text = words
                .iter()
                .map(|w| w.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            word_lines.push(Line {
                text: line_text,
                words,
            });
        } else {
            let plain = strip_angle_tags(body);
            let trimmed = plain.trim();
            if !trimmed.is_empty() {
                line_cues.push((ls, ls + ld.max(0.5), trimmed.to_owned()));
            }
        }
    }

    let credits = vec![Credit {
        label: "Lyrics from KuGou".into(),
        url: None,
    }];
    if !word_lines.is_empty() {
        Lyrics::with_word_lines(word_lines, line_cues, 0.0, credits)
    } else if !line_cues.is_empty() {
        Lyrics::cues_only(line_cues, 0.0, credits)
    } else {
        Lyrics::default()
    }
}

fn strip_angle_tags(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut inside = false;
    for c in raw.chars() {
        match c {
            '<' => inside = true,
            '>' => inside = false,
            _ if !inside => out.push(c),
            _ => {}
        }
    }
    out
}

fn fetch_kugou(
    agent: &ureq::Agent,
    track: &Track,
    stop: &AtomicBool,
) -> Result<Option<Lyrics>, ()> {
    if stop.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let keyword = format!(
        "{} - {}",
        clean_title(&track.row.title),
        first_artist(&track.row.artist)
    );
    let Ok(mut search_url) = Url::parse("https://mobileservice.kugou.com/api/v3/search/song")
    else {
        return Ok(None);
    };
    search_url
        .query_pairs_mut()
        .append_pair("version", "9108")
        .append_pair("plat", "0")
        .append_pair("pagesize", "8")
        .append_pair("showtype", "0")
        .append_pair("keyword", &keyword);
    let Some(search) = get_json(agent, search_url.as_str(), 500_000)? else {
        return Ok(None);
    };
    let infos = search["data"]["info"].as_array().into_iter().flatten();
    let hashes: Vec<&str> = infos
        .filter_map(|song| {
            let hash = song["hash"].as_str().filter(|h| !h.trim().is_empty())?;
            dur_ok(track.duration, song["duration"].as_f64()).then_some(hash)
        })
        .take(3)
        .collect();

    for hash in hashes {
        if stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let Ok(mut cand_url) = Url::parse("https://lyrics.kugou.com/search") else {
            continue;
        };
        cand_url
            .query_pairs_mut()
            .append_pair("ver", "1")
            .append_pair("man", "yes")
            .append_pair("client", "pc")
            .append_pair("hash", hash);
        let Some(cand) = get_json(agent, cand_url.as_str(), 250_000)? else {
            continue;
        };
        let Some(first) = cand["candidates"].as_array().and_then(|a| a.first()) else {
            continue;
        };
        let (Some(id), Some(key)) = (first["id"].as_str(), first["accesskey"].as_str()) else {
            continue;
        };
        for fmt in ["krc", "lrc"] {
            let Ok(mut dl_url) = Url::parse("https://lyrics.kugou.com/download") else {
                continue;
            };
            dl_url
                .query_pairs_mut()
                .append_pair("fmt", fmt)
                .append_pair("charset", "utf8")
                .append_pair("client", "pc")
                .append_pair("ver", "1")
                .append_pair("id", id)
                .append_pair("accesskey", key);
            let Some(dl) = get_json(agent, dl_url.as_str(), 1_500_000)? else {
                continue;
            };
            let Some(content) = dl["content"].as_str().filter(|s| !s.is_empty()) else {
                continue;
            };
            if fmt == "krc" {
                if let Some(text) = decode_krc(content) {
                    let lyrics = parse_krc(&text);
                    if lyrics.has_lines() {
                        return Ok(Some(lyrics));
                    }
                }
            } else if let Ok(bytes) = STANDARD.decode(content.trim()) {
                let text = String::from_utf8_lossy(&bytes);
                let mut lyrics = timing::lrc_with_duration(text.trim_start_matches('\u{feff}'), track.duration);
                if lyrics.has_lines() {
                    lyrics.credits = vec![Credit {
                        label: "Lyrics from KuGou".into(),
                        url: None,
                    }];
                    return Ok(Some(lyrics));
                }
            }
        }
    }
    Ok(None)
}

pub(crate) fn parse_betterlyrics_body(body: &str) -> Option<Lyrics> {
    let trimmed = body.trim();
    let ttml = if trimmed.starts_with('<') {
        trimmed.to_owned()
    } else if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        value["ttml"]
            .as_str()
            .or_else(|| value["lyrics"].as_str())?
            .to_owned()
    } else {
        return None;
    };
    if !ttml.trim_start().starts_with('<') {
        return None;
    }
    let mut lyrics = timing::ttml(&ttml);
    if lyrics.has_lines() {
        lyrics.credits = vec![Credit {
            label: "Lyrics from BetterLyrics".into(),
            url: None,
        }];
        Some(lyrics)
    } else {
        None
    }
}

fn fetch_betterlyrics(
    agent: &ureq::Agent,
    track: &Track,
    stop: &AtomicBool,
) -> Result<Option<Lyrics>, ()> {
    for (artist, title) in query_pairs(track) {
        if stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let Ok(mut url) = Url::parse("https://lyrics-api.boidu.dev/getLyrics") else {
            continue;
        };
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("s", &title).append_pair("a", &artist);
            if track.duration >= 1.0 {
                pairs.append_pair("d", &track.duration.round().to_string());
            }
        }
        let Some(body) = get_text(agent, url.as_str(), 1_500_000)? else {
            continue;
        };
        if let Some(lyrics) = parse_betterlyrics_body(&body) {
            return Ok(Some(lyrics));
        }
    }
    Ok(None)
}

pub(crate) fn parse_richsync(body: &str) -> Option<Lyrics> {
    let rows: Vec<Value> = serde_json::from_str(body).ok()?;
    let mut lines = Vec::new();
    for entry in rows.iter().take(1_600) {
        let (Some(ts), Some(te)) = (entry["ts"].as_f64(), entry["te"].as_f64()) else {
            continue;
        };
        let toks = entry["l"].as_array()?;
        let mut sylls = Vec::with_capacity(toks.len());
        for (j, tok) in toks.iter().enumerate() {
            let txt = tok["c"].as_str().unwrap_or("");
            if txt.is_empty() {
                continue;
            }
            let t0 = ts + tok["o"].as_f64().unwrap_or(0.0);
            let t1 = toks
                .get(j + 1)
                .and_then(|nxt| nxt["o"].as_f64())
                .map_or(te, |off| ts + off);
            sylls.push((txt.to_owned(), t0, t1));
        }
        let words = group_syllables(sylls);
        if !words.is_empty() {
            let text = words
                .iter()
                .map(|w| w.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            lines.push(Line { text, words });
        }
    }
    if lines.is_empty() {
        return None;
    }
    let mut lyrics = Lyrics::new(lines);
    lyrics.credits = vec![Credit {
        label: "Lyrics from Musixmatch".into(),
        url: None,
    }];
    Some(lyrics)
}

fn musixmatch_call(
    agent: &ureq::Agent,
    method: &str,
    key: &str,
    params: &[(&str, &str)],
) -> Result<Option<Value>, ()> {
    let Ok(mut url) = Url::parse(&format!("https://api.musixmatch.com/ws/1.1/{method}")) else {
        return Ok(None);
    };
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("apikey", key).append_pair("format", "json");
        for (k, v) in params {
            pairs.append_pair(k, v);
        }
    }
    let Some(data) = get_json(agent, url.as_str(), 1_000_000)? else {
        return Ok(None);
    };
    let status = data["message"]["header"]["status_code"].as_u64();
    if status == Some(200) {
        Ok(Some(data["message"]["body"].clone()))
    } else {
        Ok(None)
    }
}

fn fetch_musixmatch(
    agent: &ureq::Agent,
    track: &Track,
    key: &str,
    stop: &AtomicBool,
) -> Result<Option<Lyrics>, ()> {
    if stop.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let title = clean_title(&track.row.title);
    let artist = first_artist(&track.row.artist);
    let Some(body) = musixmatch_call(
        agent,
        "matcher.track.get",
        key,
        &[("q_track", &title), ("q_artist", &artist)],
    )?
    else {
        return Ok(None);
    };
    let tr = &body["track"];
    if !dur_ok(track.duration, tr["track_length"].as_f64()) {
        return Ok(None);
    }
    let Some(tid) = tr["track_id"].as_u64() else {
        return Ok(None);
    };
    let tid_s = tid.to_string();
    if tr["has_richsync"].as_u64() == Some(1) || tr["has_richsync"].as_bool() == Some(true) {
        if let Some(rs) = musixmatch_call(agent, "track.richsync.get", key, &[("track_id", &tid_s)])?
        {
            if let Some(raw_body) = rs["richsync"]["richsync_body"].as_str() {
                if let Some(lyrics) = parse_richsync(raw_body) {
                    return Ok(Some(lyrics));
                }
            }
        }
    }
    if tr["has_subtitles"].as_u64() == Some(1) || tr["has_subtitles"].as_bool() == Some(true) {
        if let Some(sub) = musixmatch_call(
            agent,
            "track.subtitle.get",
            key,
            &[("track_id", &tid_s), ("subtitle_format", "lrc")],
        )? {
            if let Some(raw_lrc) = sub["subtitle"]["subtitle_body"].as_str() {
                let mut lyrics = timing::lrc_with_duration(raw_lrc, track.duration);
                if lyrics.has_lines() {
                    lyrics.credits = vec![Credit {
                        label: "Lyrics from Musixmatch".into(),
                        url: None,
                    }];
                    return Ok(Some(lyrics));
                }
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playback::Row;
    use crate::timing::Position;
    use flate2::{write::ZlibEncoder, Compression};
    use std::io::Write;

    #[test]
    fn clean_title_and_first_artist_match_constelyric_rules() {
        assert_eq!(clean_title("Dracula (with JENNIE)"), "Dracula");
        assert_eq!(clean_title("Song [Remix] - Live"), "Song");
        assert_eq!(first_artist("Thundercat, Tame Impala"), "Thundercat");
        assert_eq!(first_artist("Artist feat. Guest"), "Artist");
    }

    #[test]
    fn parses_lrcred_word_syllables_and_checks_duration() {
        let song = serde_json::json!({
            "duration": 200,
            "lyrics": {
                "sync": "word",
                "lines": [{
                    "text": "Hello world",
                    "begin": 1.0,
                    "end": 3.0,
                    "words": [
                        [{"text": "Hel", "begin": 1.0, "end": 1.4}, {"text": "lo", "begin": 1.4, "end": 2.0}],
                        [{"text": "world", "begin": 2.0, "end": 3.0}]
                    ]
                }]
            }
        });
        let lyrics = parse_lrcred_song(&song, 200.0, Some("USX123")).unwrap();
        assert_eq!(lyrics.lines[0].text, "Hello world");
        assert_eq!(lyrics.lines[0].words[0].text, "Hello");
        assert_eq!(lyrics.active(1.6).unwrap().1, 0);
        assert_eq!(lyrics.credits[0].label, "Lyrics from lrc.red");
        assert!(parse_lrcred_song(&song, 100.0, Some("USX123")).is_none());
    }

    #[test]
    fn decodes_and_parses_kugou_krc_with_cjk_grouping() {
        let krc = "[id:$0]\n[0,3000]<0,500,0>Hel<500,500,0>lo <1000,800,0>world\n[3000,2000]<0,1000,0>你<1000,500,0>好<1500,500,0>吗\n";
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(krc.as_bytes()).unwrap();
        let compressed = enc.finish().unwrap();
        let mut blob = b"krc1".to_vec();
        blob.extend(
            compressed
                .iter()
                .enumerate()
                .map(|(i, b)| b ^ KRC_KEY[i % KRC_KEY.len()]),
        );
        let decoded = decode_krc(&STANDARD.encode(blob)).unwrap();
        let lyrics = parse_krc(&decoded);
        assert_eq!(
            lyrics.lines[0].words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>(),
            ["Hello", "world"]
        );
        assert!((lyrics.lines[0].words[1].start - 1.0).abs() < 0.001);
        assert_eq!(
            lyrics.lines[1].words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>(),
            ["你好", "吗"]
        );
    }

    #[test]
    fn parses_musixmatch_richsync_and_betterlyrics_ttml() {
        let rs = r#"[{"ts":5.0,"te":8.0,"l":[{"c":"Hel","o":0},{"c":"lo","o":0.4},{"c":" ","o":0.8},{"c":"you","o":1.0}]}]"#;
        let lyrics = parse_richsync(rs).unwrap();
        assert_eq!(lyrics.lines[0].text, "Hello you");

        let ttml_json = serde_json::json!({
            "ttml": r#"<tt xmlns="http://www.w3.org/ns/ttml"><body><div><p begin="1.0s" end="3.0s"><span begin="1.0s" end="1.4s">Hel</span><span begin="1.4s" end="1.9s">lo</span> <span begin="2.0s" end="2.9s">there</span></p></div></body></tt>"#
        })
        .to_string();
        let bl = parse_betterlyrics_body(&ttml_json).unwrap();
        assert_eq!(bl.lines[0].text, "Hello there");
        assert_eq!(bl.credits[0].label, "Lyrics from BetterLyrics");
    }

    #[test]
    fn health_breaker_trips_on_three_errors_and_resets_on_ok() {
        let mut health = Health::default();
        assert!(!health.is_tripped(SourceKind::LrcRed));
        health.record(SourceKind::LrcRed, false);
        health.record(SourceKind::LrcRed, false);
        assert!(!health.is_tripped(SourceKind::LrcRed));
        health.record(SourceKind::LrcRed, false);
        assert!(health.is_tripped(SourceKind::LrcRed));
        health.record(SourceKind::LrcRed, true);
        assert!(!health.is_tripped(SourceKind::LrcRed));
    }

    #[test]
    fn query_pairs_prioritize_clean_and_honor_stop_flag() {
        let track = Track {
            id: "fast".into(),
            row: Row {
                title: "Dracula (with JENNIE)".into(),
                artist: "Tame Impala, JENNIE".into(),
            },
            album: String::new(),
            duration: 206.0,
            position: Position::default(),
            spotify: true,
            art: None,
            canvas_url: None,
        };
        let pairs = query_pairs(&track);
        assert_eq!(pairs[0], ("Tame Impala".to_owned(), "Dracula".to_owned()));
        assert_eq!(
            pairs[1],
            (
                "Tame Impala, JENNIE".to_owned(),
                "Dracula (with JENNIE)".to_owned()
            )
        );
        let provider = Provider::new();
        let agent = crate::http_agent_with_timeout(1);
        let stop = Arc::new(AtomicBool::new(true));
        assert!(provider.lyrics_fast(&agent, &track, &stop).is_none());
    }

    #[test]
    #[ignore = "requires live Constelyric word-sync APIs"]
    fn live_constelyric_sources_find_word_sync() {
        let agent = crate::http_agent();
        let mut provider = Provider::new();
        for (title, artist, duration) in [
            ("Reminder", "The Weeknd", 219.0),
            ("Lovers Rock", "TV Girl", 214.0),
            ("One More Hour", "Tame Impala", 429.0),
        ] {
            let track = Track {
                id: title.into(),
                row: Row {
                    title: title.into(),
                    artist: artist.into(),
                },
                album: String::new(),
                duration,
                position: Position::default(),
                spotify: true,
                art: None,
                canvas_url: None,
            };
            let lyrics = provider
                .lyrics(&agent, &track)
                .unwrap_or_else(|| panic!("{title}: missing Constelyric word-sync"));
            let words: usize = lyrics.lines.iter().map(|l| l.words.len()).sum();
            println!("{title}: {words} words ({})", lyrics.credits[0].label);
            assert!(words > 30, "{title}: expected word sync");
        }
    }
}
