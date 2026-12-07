use crate::{
    playback::{normalized, Track},
    timing::{Credit, Line, Lyrics, Word},
};
use serde_json::Value;
use std::time::{Duration, Instant};
use url::Url;

pub struct Provider {
    key: String,
    retry_at: Option<Instant>,
}

impl Provider {
    pub fn from_env() -> Option<Self> {
        let key = std::env::var("ULTRATONE_SPICY_LYRICS_KEY").ok()?;
        let key = key.trim();
        (key.starts_with("sl_pk_")
            && key.len() > 6
            && key.len() < 256
            && key.bytes().all(|c| c.is_ascii_graphic()))
        .then(|| Self {
            key: key.into(),
            retry_at: None,
        })
    }

    fn get(&mut self, agent: &ureq::Agent, url: &Url) -> Option<Value> {
        if self.retry_at.is_some_and(|time| Instant::now() < time) {
            return None;
        }
        let request = agent
            .get(url.as_str())
            .header("Authorization", format!("Bearer {}", self.key));
        match request.call() {
            Ok(mut response) => response
                .body_mut()
                .with_config()
                .limit(900_000)
                .read_json()
                .ok(),
            Err(ureq::Error::StatusCode(429)) => {
                self.retry_at = Some(Instant::now() + Duration::from_secs(60));
                None
            }
            Err(_) => None,
        }
    }

    pub fn lyrics(&mut self, agent: &ureq::Agent, track: &Track) -> Option<Lyrics> {
        let mut search = Url::parse("https://api.spicylyrics.org/v1/tracks/search").ok()?;
        let id = if let Some(id) = track
            .id
            .strip_prefix("spicetify|spotify:track:")
            .filter(|id| spotify_id(id))
        {
            id.to_owned()
        } else {
            if track.duration <= 1.0 {
                return None;
            }
            {
                let mut pairs = search.query_pairs_mut();
                let title: String = track.row.title.chars().take(200).collect();
                let artist: String = track.row.artist.chars().take(200).collect();
                pairs
                    .append_pair("title", &title)
                    .append_pair("artist", &artist)
                    .append_pair("duration", &track.duration.round().to_string());
                if !track.album.is_empty() {
                    pairs.append_pair("album", &track.album.chars().take(200).collect::<String>());
                }
            }
            let results = self.get(agent, &search)?;
            exact_id(&results, track)?.to_owned()
        };
        let url = Url::parse(&format!("https://api.spicylyrics.org/v1/lyrics/{id}")).ok()?;
        let value = self.get(agent, &url)?;
        let body = &value["Body"];
        if body["id"].as_str()? != id {
            return None;
        }
        word_lyrics(body)
    }
}

fn spotify_id(id: &str) -> bool {
    id.len() == 22 && id.bytes().all(|c| c.is_ascii_alphanumeric())
}

fn exact_id<'a>(value: &'a Value, track: &Track) -> Option<&'a str> {
    value["Body"]["results"].as_array()?.iter().find_map(|row| {
        let id = row["id"].as_str().filter(|id| spotify_id(id))?;
        let time = row["duration"].as_f64()?;
        let title = row["title"].as_str()?;
        (row["tier"].as_str() == Some("exact")
            && (time - track.duration).abs() <= 3.0
            && normalized(title) == normalized(&track.row.title))
        .then_some(id)
    })
}

fn contributor(value: &Value, role: &str) -> Option<Credit> {
    let user: String = value["username"]
        .as_str()?
        .trim()
        .chars()
        .take(64)
        .collect();
    let url = Url::parse(value["url"].as_str()?).ok()?;
    (!user.is_empty() && url.scheme() == "https" && url.host_str() == Some("spicylyrics.org")).then(
        || Credit {
            label: format!("{role} {user}"),
            url: Some(url.into()),
        },
    )
}

fn word_lyrics(body: &Value) -> Option<Lyrics> {
    if body["Type"].as_str()? != "Syllable" {
        return None;
    }
    let source = match body["source"].as_str() {
        Some("spicy_lyrics") => "Spicy Lyrics",
        Some("apple_music") => "Apple Music",
        Some("spotify") => "Spotify",
        Some("lrclib") => "LRCLIB",
        Some("musixmatch") => "Musixmatch",
        Some("lyricfind") => "LyricFind",
        Some(other) if !other.trim().is_empty() => other,
        _ => "Unknown provider",
    };
    let mut credits = vec![Credit {
        label: format!(
            "Lyrics from {}",
            source.chars().take(60).collect::<String>()
        ),
        url: None,
    }];
    if source == "Spicy Lyrics" {
        let attribution = &body["UploadAttribution"];
        credits.push(contributor(&attribution["Uploader"], "Uploaded by")?);
        if !attribution["Maker"].is_null() {
            credits.push(contributor(&attribution["Maker"], "Synced by")?);
        }
    }
    let lines = body["Content"]
        .as_array()?
        .iter()
        .take(1_600)
        .filter_map(|row| {
            if row["Type"].as_str()? != "Vocal" {
                return None;
            }
            let mut syllables = row["Lead"]["Syllables"]
                .as_array()?
                .iter()
                .take(720)
                .peekable();
            let mut words = Vec::new();
            let mut text = String::new();
            let mut start = 0.0;
            while let Some(syllable) = syllables.next() {
                let (Some(segment), Some(begin), Some(end)) = (
                    syllable["Text"].as_str(),
                    syllable["StartTime"].as_f64(),
                    syllable["EndTime"].as_f64(),
                ) else {
                    continue;
                };
                if segment.is_empty()
                    || !(0.0..=86_400.0).contains(&begin)
                    || !(begin..=86_400.0).contains(&end)
                {
                    continue;
                }
                if text.is_empty() {
                    start = begin;
                }
                text.push_str(segment);
                if syllable["IsPartOfWord"].as_bool() != Some(true) || syllables.peek().is_none() {
                    let word = std::mem::take(&mut text);
                    if !word.trim().is_empty() && end > start {
                        words.push(Word {
                            text: word.trim().into(),
                            start,
                            end,
                        });
                    }
                }
            }
            words.sort_by(|a, b| a.start.total_cmp(&b.start));
            let text = words
                .iter()
                .map(|word| word.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            Some(Line { text, words })
        })
        .collect();
    let mut lyrics = Lyrics::new(lines);
    lyrics.credits = credits;
    (!lyrics.lines.is_empty()).then_some(lyrics)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spicy_syllables_keep_word_boundaries_and_credit_both_contributors() {
        let fixture = serde_json::json!({
            "Type":"Syllable","source":"spicy_lyrics",
            "UploadAttribution":{
                "Uploader":{"username":"Example uploader","url":"https://spicylyrics.org/uid/123"},
                "Maker":{"username":"Example maker","url":"https://spicylyrics.org/uid/456"}
            },
            "Content":[{"Type":"Vocal","Lead":{"Syllables":[
                {"Text":"Win","StartTime":2.1,"EndTime":2.23,"IsPartOfWord":true},
                {"Text":"dow","StartTime":2.23,"EndTime":2.46},
                {"Text":"light","StartTime":2.49,"EndTime":2.85}
            ]}}]
        });
        let lyrics = word_lyrics(&fixture).unwrap();
        assert_eq!(lyrics.lines[0].text, "Window light");
        assert_eq!(lyrics.active(2.25).unwrap().1, 0);
        assert_eq!(lyrics.active(2.50).unwrap().1, 1);
        assert_eq!(lyrics.credits.len(), 3);
        assert!(lyrics.credits[2].url.as_ref().unwrap().ends_with("/456"));
    }
}
