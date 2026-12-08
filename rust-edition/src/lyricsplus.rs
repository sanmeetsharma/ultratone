use crate::{
    playback::{artist_match, primary_artist, strip_feature_tags, title_match, Track},
    timing::{Credit, Line, Lyrics, Word},
};
use serde_json::Value;
use std::time::{Duration, Instant};
use url::Url;

const DEFAULT_BASES: [&str; 2] = [
    "https://lyricsplus.binimum.org",
    "https://lyricsplus-seven.vercel.app",
];
const SOURCES: &str = "apple,lyricsplus,musixmatch,spotify";

struct Endpoint {
    base: String,
    retry_at: Option<Instant>,
}

pub struct Provider {
    endpoints: Vec<Endpoint>,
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
            endpoints: bases
                .into_iter()
                .map(|base| Endpoint {
                    base,
                    retry_at: None,
                })
                .collect(),
        }
    }

    pub fn lyrics(&mut self, agent: &ureq::Agent, track: &Track) -> Option<Lyrics> {
        let core_title = strip_feature_tags(&track.row.title);
        let prim_artist = primary_artist(&track.row.artist);
        let mut queries = vec![(track.row.title.as_str(), track.row.artist.as_str())];
        if !core_title.is_empty()
            && !prim_artist.is_empty()
            && (core_title != track.row.title || prim_artist != track.row.artist)
        {
            queries.push((core_title, prim_artist));
        }

        let mut line_fallback = None;
        for (title, artist) in queries {
            if title.trim().is_empty() || artist.trim().is_empty() {
                continue;
            }
            for i in 0..self.endpoints.len() {
                if self.endpoints[i]
                    .retry_at
                    .is_some_and(|at| Instant::now() < at)
                {
                    continue;
                }
                let Some(url) = build_url(&self.endpoints[i].base, title, artist, track) else {
                    continue;
                };
                match agent
                    .get(url.as_str())
                    .header(
                        "User-Agent",
                        concat!(
                            "Ultratone/",
                            env!("CARGO_PKG_VERSION"),
                            " (word-synced visualizer)"
                        ),
                    )
                    .call()
                {
                    Ok(mut response) => {
                        let Ok(value) = response
                            .body_mut()
                            .with_config()
                            .limit(1_500_000)
                            .read_json::<Value>()
                        else {
                            continue;
                        };
                        if let Some(parsed) = parse_response(&value, track) {
                            if !parsed.lines.is_empty() {
                                return Some(parsed);
                            }
                            if parsed.has_lines() && line_fallback.is_none() {
                                line_fallback = Some(parsed);
                            }
                        }
                    }
                    Err(ureq::Error::StatusCode(404)) => {}
                    Err(ureq::Error::StatusCode(429 | 500..=599)) => {
                        self.endpoints[i].retry_at =
                            Some(Instant::now() + Duration::from_secs(45));
                    }
                    Err(_) => {
                        self.endpoints[i].retry_at =
                            Some(Instant::now() + Duration::from_secs(20));
                    }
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
        let mut lyrics = Lyrics::new(word_lines);
        if !line_cues.is_empty() {
            let cue_dur = metadata_duration(meta).unwrap_or(track.duration);
            lyrics.set_raw_cues(line_cues, cue_dur);
        }
        lyrics.credits = credits;
        return Some(lyrics);
    }

    if !line_cues.is_empty() {
        let cue_dur = metadata_duration(meta).unwrap_or(track.duration);
        return Some(Lyrics::cues_only(line_cues, cue_dur, credits));
    }

    None
}

fn merge_syllables(syls: &[Value]) -> Line {
    let mut words = Vec::new();
    let mut buf = String::new();
    let mut word_start = 0.0_f64;
    let mut word_end = 0.0_f64;

    let flush =
        |words: &mut Vec<Word>, buf: &mut String, start: &mut f64, end: &mut f64, next: Option<f64>| {
            let text = buf.trim().to_owned();
            buf.clear();
            if text.is_empty() {
                *start = 0.0;
                *end = 0.0;
                return;
            }
            let resolved_end = if *end > *start {
                *end
            } else {
                next.filter(|t| *t > *start).unwrap_or(*start + 0.35)
            };
            words.push(Word {
                text,
                start: *start,
                end: resolved_end,
            });
            *start = 0.0;
            *end = 0.0;
        };

    let items: Vec<(String, f64, f64)> = syls
        .iter()
        .take(720)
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

    for (idx, (segment, start, end)) in items.iter().enumerate() {
        let next_start = items.get(idx + 1).map(|next| next.1);
        if segment.trim().is_empty() {
            flush(&mut words, &mut buf, &mut word_start, &mut word_end, next_start);
            continue;
        }
        if !buf.is_empty() && segment.starts_with(char::is_whitespace) {
            flush(&mut words, &mut buf, &mut word_start, &mut word_end, Some(*start));
        }
        if buf.is_empty() {
            word_start = *start;
            word_end = *end;
        } else {
            word_end = word_end.max(*end);
        }
        buf.push_str(segment.trim_start());
        if segment.ends_with(char::is_whitespace) || idx + 1 == items.len() {
            flush(&mut words, &mut buf, &mut word_start, &mut word_end, next_start);
        }
    }
    flush(&mut words, &mut buf, &mut word_start, &mut word_end, None);

    words.sort_by(|a, b| a.start.total_cmp(&b.start));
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
