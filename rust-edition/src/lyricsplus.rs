use crate::{
    playback::{artist_match, primary_artist, strip_feature_tags, title_match, Track},
    timing::{group_syllables, Credit, Line, Lyrics},
};
use serde_json::Value;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use url::Url;

const DEFAULT_BASES: [&str; 4] = [
    "https://lyricsplus.binimum.org",
    "https://lyricsplus.prjktla.workers.dev",
    "https://lyricsplus-seven.vercel.app",
    "https://lyrics-plus-backend.vercel.app",
];
const SOURCES: &str = "apple,lyricsplus,musixmatch,spotify";

struct Endpoint {
    base: String,
    retry_at: Mutex<Option<Instant>>,
}

#[derive(Clone)]
pub struct Provider {
    endpoints: Arc<Vec<Endpoint>>,
}

impl Provider {
    pub fn new() -> Self {
        let mut bases = Vec::new();
        if let Ok(custom) = std::env::var("ULTRATONE_LYRICSPLUS_URL") {
            let trimmed = custom.trim().trim_end_matches('/');
            if let Ok(parsed) = Url::parse(trimmed) {
                let allowed_http = parsed.scheme() == "http"
                    && matches!(parsed.host_str(), Some("127.0.0.1" | "localhost"));
                if parsed.scheme() == "https" || allowed_http {
                    bases.push(trimmed.to_owned());
                }
            }
        }
        for default in DEFAULT_BASES {
            if !bases.iter().any(|b| b == default) {
                bases.push(default.to_owned());
            }
        }
        Self {
            endpoints: Arc::new(
                bases
                    .into_iter()
                    .map(|base| Endpoint {
                        base,
                        retry_at: Mutex::new(None),
                    })
                    .collect(),
            ),
        }
    }

    #[cfg(test)]
    pub fn lyrics(&mut self, agent: &ureq::Agent, track: &Track) -> Option<Lyrics> {
        self.lyrics_fast(agent, track, &AtomicBool::new(false))
    }

    pub fn lyrics_fast(
        &self,
        agent: &ureq::Agent,
        track: &Track,
        stop: &AtomicBool,
    ) -> Option<Lyrics> {
        let core_title = strip_feature_tags(&track.row.title);
        let prim_artist = primary_artist(&track.row.artist);
        let mut queries = Vec::with_capacity(2);
        if !core_title.is_empty()
            && !prim_artist.is_empty()
            && (core_title != track.row.title || prim_artist != track.row.artist)
        {
            queries.push((core_title.to_owned(), prim_artist.to_owned()));
        }
        if !queries
            .iter()
            .any(|(t, a)| t == &track.row.title && a == &track.row.artist)
        {
            queries.push((track.row.title.clone(), track.row.artist.clone()));
        }

        let mut line_fallback = None;
        for (title, artist) in queries {
            if stop.load(Ordering::Relaxed)
                || title.trim().is_empty()
                || artist.trim().is_empty()
            {
                break;
            }
            let (tx, rx) = mpsc::channel();
            let mut active = 0_usize;
            for i in 0..self.endpoints.len() {
                if self.endpoints[i]
                    .retry_at
                    .lock()
                    .unwrap()
                    .is_some_and(|at| Instant::now() < at)
                {
                    continue;
                }
                let Some(url) = build_url(&self.endpoints[i].base, &title, &artist, track) else {
                    continue;
                };
                active += 1;
                let tx = tx.clone();
                let agent = agent.clone();
                let endpoints = self.endpoints.clone();
                let track = track.clone();
                thread::spawn(move || {
                    let result = agent
                        .get(url.as_str())
                        .header(
                            "User-Agent",
                            concat!(
                                "Ultratone/",
                                env!("CARGO_PKG_VERSION"),
                                " (word-synced visualizer)"
                            ),
                        )
                        .call();
                    let found = match result {
                        Ok(mut response) => response
                            .body_mut()
                            .with_config()
                            .limit(1_500_000)
                            .read_json::<Value>()
                            .ok()
                            .and_then(|value| parse_response(&value, &track)),
                        Err(ureq::Error::StatusCode(404)) => None,
                        Err(ureq::Error::StatusCode(429 | 500..=599)) => {
                            *endpoints[i].retry_at.lock().unwrap() =
                                Some(Instant::now() + Duration::from_secs(45));
                            None
                        }
                        Err(_) => {
                            *endpoints[i].retry_at.lock().unwrap() =
                                Some(Instant::now() + Duration::from_secs(20));
                            None
                        }
                    };
                    let _ = tx.send(found);
                });
            }
            drop(tx);
            for _ in 0..active {
                if stop.load(Ordering::Relaxed) {
                    return line_fallback;
                }
                match rx.recv_timeout(Duration::from_millis(250)) {
                    Ok(Some(parsed)) => {
                        if !parsed.lines.is_empty() {
                            return Some(parsed);
                        }
                        if parsed.has_lines() && line_fallback.is_none() {
                            line_fallback = Some(parsed);
                        }
                    }
                    Ok(None) => {}
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if stop.load(Ordering::Relaxed) {
                            return line_fallback;
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        }
        line_fallback
    }
}

fn build_url(base: &str, title: &str, artist: &str, track: &Track) -> Option<Url> {
    let mut url = Url::parse(&format!("{base}/v2/lyrics/get")).ok()?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs
            .append_pair("title", &title.chars().take(200).collect::<String>())
            .append_pair("artist", &artist.chars().take(200).collect::<String>())
            .append_pair("source", SOURCES);
        if !track.album.is_empty() {
            pairs.append_pair("album", &track.album.chars().take(200).collect::<String>());
        }
        if track.duration >= 1.0 {
            pairs.append_pair("duration", &track.duration.round().to_string());
        }
    }
    Some(url)
}

fn parse_duration_str(raw: &str) -> Option<f64> {
    let mut total = 0.0_f64;
    for part in raw.trim().split(':') {
        let value = part.trim().parse::<f64>().ok()?;
        if !value.is_finite() || value < 0.0 {
            return None;
        }
        total = total * 60.0 + value;
    }
    (total > 0.0).then_some(total)
}

fn metadata_duration(meta: &Value) -> Option<f64> {
    meta["durationMs"]
        .as_f64()
        .map(|ms| ms / 1000.0)
        .or_else(|| meta["totalDuration"].as_str().and_then(parse_duration_str))
        .filter(|&d| d.is_finite() && d >= 1.0)
}

fn source_label(raw: &str) -> &str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "apple" => "Apple Music",
        "musixmatch" => "Musixmatch",
        "spotify" => "Spotify",
        "qq" => "QQ Music",
        "lyricsplus" => "LyricsPlus",
        _ => raw.trim(),
    }
}

pub(crate) fn parse_response(value: &Value, track: &Track) -> Option<Lyrics> {
    if value["error"].as_bool() == Some(true) {
        return None;
    }
    let meta = &value["metadata"];
    if let Some(title) = meta["title"].as_str().filter(|t| !t.trim().is_empty()) {
        title_match(title, &track.row.title)?;
    }
    if let Some(artist) = meta["artist"].as_str().filter(|a| !a.trim().is_empty()) {
        artist_match(artist, &track.row.artist)?;
    }
    if track.duration >= 1.0 {
        if let Some(dur) = metadata_duration(meta) {
            if (dur - track.duration).abs() >= 8.0 {
                return None;
            }
        }
    }

    let rows = value["lyrics"]
        .as_array()
        .or_else(|| value["lines"].as_array())?;
    let mut credits = Vec::new();
    let provider_name = meta["source"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(source_label);
    let source_url = meta["sourceUrl"]
        .as_str()
        .and_then(|u| Url::parse(u).ok())
        .filter(|u| u.scheme() == "https")
        .map(String::from);
    if let Some(src) = provider_name {
        credits.push(Credit {
            label: if src.eq_ignore_ascii_case("LyricsPlus") {
                "Lyrics from LyricsPlus".into()
            } else {
                format!(
                    "Lyrics from {} (LyricsPlus)",
                    src.chars().take(48).collect::<String>()
                )
            },
            url: source_url,
        });
    }

    let mut word_lines = Vec::new();
    let mut line_cues = Vec::new();
    for row in rows.iter().take(1_800) {
        let syllables = row["syllabus"]
            .as_array()
            .or_else(|| row["words"].as_array());
        if let Some(syls) = syllables.filter(|s| !s.is_empty()) {
            let parsed = merge_syllables(syls);
            if !parsed.words.is_empty() {
                word_lines.push(parsed);
                continue;
            }
        }
        let line_text = row["text"].as_str().unwrap_or("").trim();
        if line_text.is_empty() || line_text.len() > 1400 {
            continue;
        }
        let start_ms = row["time"]
            .as_f64()
            .or_else(|| row["startTimeMs"].as_f64())?;
        if !start_ms.is_finite() || start_ms < 0.0 {
            continue;
        }
        let dur_ms = row["duration"].as_f64().unwrap_or(0.0);
        let end_ms = row["endTimeMs"]
            .as_f64()
            .unwrap_or_else(|| if dur_ms > 0.0 { start_ms + dur_ms } else { 0.0 });
        line_cues.push((start_ms / 1000.0, (end_ms / 1000.0).max(0.0), line_text.to_owned()));
    }

    if !word_lines.is_empty() {
        let cue_dur = metadata_duration(meta).unwrap_or(track.duration);
        return Some(Lyrics::with_word_lines(
            word_lines,
            line_cues,
            cue_dur,
            credits,
        ));
    }

    if !line_cues.is_empty() {
        let cue_dur = metadata_duration(meta).unwrap_or(track.duration);
        return Some(Lyrics::cues_only(line_cues, cue_dur, credits));
    }

    None
}

fn merge_syllables(syls: &[Value]) -> Line {
    let items: Vec<(String, f64, f64)> = syls
        .iter()
        .take(720)
        .filter(|item| item["isBackground"].as_bool() != Some(true))
        .filter_map(|item| {
            let text = item["text"].as_str()?.to_owned();
            let start_ms = item["time"]
                .as_f64()
                .or_else(|| item["startTimeMs"].as_f64())?;
            if !start_ms.is_finite() || !(0.0..=86_400_000.0).contains(&start_ms) {
                return None;
            }
            let end_ms = item["endTimeMs"].as_f64().unwrap_or_else(|| {
                let d = item["duration"].as_f64().unwrap_or(0.0).max(0.0);
                start_ms + d
            });
            Some((
                text,
                start_ms / 1000.0,
                (end_ms / 1000.0).max(start_ms / 1000.0),
            ))
        })
        .collect();
    let words = group_syllables(items);
    let text = words
        .iter()
        .map(|w| w.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    Line { text, words }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playback::Row;
    use crate::timing::Position;

    fn sample_track(title: &str, artist: &str, duration: f64) -> Track {
        Track {
            id: "lp".into(),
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
        }
    }

    #[test]
    fn merges_lyricsplus_syllables_into_timed_words_and_checks_metadata() {
        let payload = serde_json::json!({
            "type": "Word",
            "metadata": {
                "source": "Apple",
                "sourceUrl": "https://lrc.red/s/TEST123",
                "title": "One More Hour",
                "artist": "Tame Impala",
                "totalDuration": "7:09.000"
            },
            "lyrics": [
                {
                    "time": 2216,
                    "duration": 1500,
                    "text": "Just a moment",
                    "syllabus": [
                        {"time": 2216, "duration": 391, "text": "Just "},
                        {"time": 2607, "duration": 277, "text": "a "},
                        {"time": 2884, "duration": 372, "text": "mo"},
                        {"time": 3256, "duration": 460, "text": "ment"}
                    ]
                }
            ]
        });
        let lyrics = parse_response(&payload, &sample_track("One More Hour", "Tame Impala", 429.0))
            .expect("valid word match");
        assert_eq!(lyrics.lines[0].text, "Just a moment");
        assert_eq!(lyrics.lines[0].words.len(), 3);
        assert_eq!(lyrics.lines[0].words[2].text, "moment");
        assert!((lyrics.lines[0].words[2].start - 2.884).abs() < 0.001);
        assert!((lyrics.lines[0].words[2].end - 3.716).abs() < 0.001);
        assert_eq!(lyrics.active(3.1).unwrap().1, 2);
        assert_eq!(lyrics.credits[0].label, "Lyrics from Apple Music (LyricsPlus)");
        assert_eq!(
            lyrics.credits[0].url.as_deref(),
            Some("https://lrc.red/s/TEST123")
        );

        assert!(parse_response(&payload, &sample_track("One More Hour", "Tame Impala", 180.0)).is_none());
        assert!(parse_response(&payload, &sample_track("One More Hour", "Other Artist", 429.0)).is_none());
    }

    #[test]
    fn accepts_line_only_lyricsplus_fallback() {
        let payload = serde_json::json!({
            "type": "Line",
            "metadata": {
                "source": "Musixmatch",
                "title": "Reminder",
                "artist": "The Weeknd"
            },
            "lyrics": [
                {"time": 11729, "duration": 2615, "text": "Record man play my song"},
                {"time": 15000, "duration": 2000, "text": "On the radio"}
            ]
        });
        let lyrics = parse_response(&payload, &sample_track("Reminder", "The Weeknd", 219.0))
            .expect("line fallback");
        assert!(lyrics.lines.is_empty());
        assert!(lyrics.estimated_at(12.2).is_some());
        assert!(lyrics.timeline_at(12.2).unwrap().estimated);
    }

    #[test]
    #[ignore = "requires the live LyricsPlus API"]
    fn live_lyricsplus_word_timing() {
        let agent = crate::http_agent();
        let mut provider = Provider::new();
        for (title, artist, duration) in [
            ("Reminder", "The Weeknd", 219.0),
            ("Lovers Rock", "TV Girl", 214.0),
            ("Reality In Motion", "Tame Impala", 252.0),
            ("Breathe Deeper", "Tame Impala", 369.0),
        ] {
            let lyrics = provider
                .lyrics(&agent, &sample_track(title, artist, duration))
                .unwrap_or_else(|| panic!("{title}: missing LyricsPlus response"));
            let words: usize = lyrics.lines.iter().map(|line| line.words.len()).sum();
            println!("{title}: {words} timed words ({})", lyrics.credits[0].label);
            assert!(words > 40, "{title}: expected word sync, got {words}");
        }
    }
}
