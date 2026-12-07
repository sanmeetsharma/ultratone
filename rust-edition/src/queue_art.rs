use crate::playback::{normalized, Row, Thumbnail};
use image::RgbaImage;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    thread,
    time::{Duration, Instant},
};
use url::Url;

const MISS_TTL: Duration = Duration::from_secs(300);

#[derive(Default)]
struct State {
    requested: Vec<Row>,
    generation: u64,
    covers: Arc<Vec<Thumbnail>>,
}

pub struct Lookup(Arc<(Mutex<State>, Condvar)>);

impl Lookup {
    pub fn start(directory: PathBuf) -> Self {
        let state = Arc::new((Mutex::new(State::default()), Condvar::new()));
        let shared = state.clone();
        thread::spawn(move || run(&directory, &shared));
        Self(state)
    }

    pub fn covers<'a>(&self, wanted: impl Iterator<Item = &'a Row> + Clone) -> Arc<Vec<Thumbnail>> {
        let (state, wake) = &*self.0;
        let mut state = state.lock().unwrap();
        if state.requested.iter().ne(wanted.clone()) {
            state.requested = wanted.cloned().collect();
            state.generation = state.generation.wrapping_add(1);
            wake.notify_one();
        }
        state.covers.clone()
    }
}

enum Outcome {
    Hit(RgbaImage),
    Miss,
    Retry,
}

fn run(directory: &Path, shared: &(Mutex<State>, Condvar)) {
    let (state, wake) = shared;
    let agent = crate::http_agent();
    let mut last_musicbrainz = Instant::now() - Duration::from_secs(2);
    let mut saved: VecDeque<Thumbnail> = VecDeque::new();
    let mut misses: VecDeque<(Row, Instant)> = VecDeque::new();
    let mut last = 0;
    loop {
        let next = wake
            .wait_while(state.lock().unwrap(), |s| s.generation == last)
            .unwrap();
        last = next.generation;
        let wanted = next.requested.clone();
        drop(next);

        misses.retain(|(_, at)| at.elapsed() < MISS_TTL);
        let mut ready = Vec::with_capacity(wanted.len());
        let mut pending = Vec::new();
        for row in wanted {
            if let Some(thumb) = saved.iter().find(|t| t.row == row) {
                ready.push(Thumbnail {
                    row,
                    image: thumb.image.clone(),
                });
            } else if let Some(image) = read_cached(directory, &row) {
                let image = Arc::new(image);
                remember(&mut saved, &row, &image);
                ready.push(Thumbnail { row, image });
            } else if !misses.iter().any(|(missed, _)| *missed == row) {
                pending.push(row);
            }
        }
        publish(state, last, &ready);

        for row in pending {
            if state.lock().unwrap().generation != last {
                break;
            }
            match resolve(&agent, directory, &row, &mut last_musicbrainz) {
                Outcome::Hit(image) => {
                    let image = Arc::new(image);
                    remember(&mut saved, &row, &image);
                    ready.push(Thumbnail { row, image });
                    publish(state, last, &ready);
                }
                Outcome::Miss => {
                    misses.push_back((row, Instant::now()));
                    if misses.len() > 64 {
                        misses.pop_front();
                    }
                }
                Outcome::Retry => {}
            }
        }
    }
}

fn remember(saved: &mut VecDeque<Thumbnail>, row: &Row, image: &Arc<RgbaImage>) {
    saved.push_back(Thumbnail {
        row: row.clone(),
        image: image.clone(),
    });
    if saved.len() > 64 {
        saved.pop_front();
    }
}

fn publish(state: &Mutex<State>, generation: u64, ready: &[Thumbnail]) {
    let mut next = state.lock().unwrap();
    if next.generation == generation {
        next.covers = Arc::new(
            ready
                .iter()
                .map(|t| Thumbnail {
                    row: t.row.clone(),
                    image: t.image.clone(),
                })
                .collect(),
        );
    }
}

fn cache_path(directory: &Path, row: &Row) -> PathBuf {
    let key = format!("{}\0{}", normalized(&row.title), normalized(&row.artist));
    directory.join(format!("{:x}.png", Sha256::digest(key.as_bytes())))
}

fn read_cached(directory: &Path, row: &Row) -> Option<RgbaImage> {
    if row.title.trim().is_empty() || row.artist.trim().is_empty() {
        return None;
    }
    let cache = cache_path(directory, row);
    image::open(&cache)
        .ok()
        .map(|image| image.thumbnail(88, 88).into_rgba8())
}

fn resolve(
    agent: &ureq::Agent,
    directory: &Path,
    row: &Row,
    last_musicbrainz: &mut Instant,
) -> Outcome {
    if row.title.trim().is_empty() || row.artist.trim().is_empty() {
        return Outcome::Miss;
    }
    if let Some(image) = read_cached(directory, row) {
        return Outcome::Hit(image);
    }

    let (image, had_network_error) = match resolve_itunes(agent, row) {
        Ok(Some(image)) => (Some(image), false),
        Ok(None) => match resolve_musicbrainz(agent, row, last_musicbrainz) {
            Ok(found) => (found, false),
            Err(()) => (None, true),
        },
        Err(()) => match resolve_musicbrainz(agent, row, last_musicbrainz) {
            Ok(Some(image)) => (Some(image), false),
            Ok(None) | Err(()) => (None, true),
        },
    };

    if let Some(image) = image {
        if fs::create_dir_all(directory).is_ok() {
            let _ = image.save(cache_path(directory, row));
        }
        return Outcome::Hit(image);
    }
    if had_network_error {
        Outcome::Retry
    } else {
        Outcome::Miss
    }
}

fn resolve_itunes(agent: &ureq::Agent, row: &Row) -> Result<Option<RgbaImage>, ()> {
    let mut query = Url::parse("https://itunes.apple.com/search").map_err(|_| ())?;
    let term: String = format!("{} {}", row.title.trim(), row.artist.trim())
        .chars()
        .take(200)
        .collect();
    query
        .query_pairs_mut()
        .append_pair("term", &term)
        .append_pair("entity", "song")
        .append_pair("limit", "10");
    let result: Value = agent
        .get(query.as_str())
        .call()
        .map_err(|_| ())?
        .body_mut()
        .with_config()
        .limit(750_000)
        .read_json()
        .map_err(|_| ())?;
    Ok(itunes_cover_urls(&result, row)
        .into_iter()
        .take(3)
        .find_map(|url| crate::spotify::thumbnail(agent, url)))
}

fn resolve_musicbrainz(
    agent: &ureq::Agent,
    row: &Row,
    last: &mut Instant,
) -> Result<Option<RgbaImage>, ()> {
    let Some(artist) = row.artist.split(", ").next().map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let mut query = Url::parse("https://musicbrainz.org/ws/2/recording").map_err(|_| ())?;
    let searchable = |text: &str| {
        text.chars()
            .filter(|&c| c != '"' && c != '\\')
            .take(150)
            .collect::<String>()
    };
    query
        .query_pairs_mut()
        .append_pair(
            "query",
            &format!(
                "recording:\"{}\" AND artist:\"{}\"",
                searchable(&row.title),
                searchable(artist)
            ),
        )
        .append_pair("fmt", "json")
        .append_pair("limit", "12");
    thread::sleep(Duration::from_millis(1250).saturating_sub(last.elapsed()));
    *last = Instant::now();
    let result: Value = agent
        .get(query.as_str())
        .header(
            "User-Agent",
            concat!(
                "Ultratone/",
                env!("CARGO_PKG_VERSION"),
                " (https://github.com/sanmeetsharma/ultratone)"
            ),
        )
        .call()
        .map_err(|_| ())?
        .body_mut()
        .with_config()
        .limit(750_000)
        .read_json()
        .map_err(|_| ())?;
    Ok(release_groups(&result, row)
        .into_iter()
        .take(3)
        .find_map(|id| {
            crate::spotify::thumbnail(
                agent,
                &format!("https://coverartarchive.org/release-group/{id}/front-250"),
            )
        }))
}

fn split_feat(title: &str) -> (&str, Option<&str>) {
    let trimmed = title.trim();
    for (open, close) in [('(', ')'), ('[', ']')] {
        if let Some(rest) = trimmed.strip_suffix(close) {
            if let Some(start) = rest.rfind(open) {
                let inner = rest[start + 1..].trim();
                let lower = inner.to_ascii_lowercase();
                for prefix in ["feat. ", "feat ", "ft. ", "ft ", "with "] {
                    if lower.starts_with(prefix) {
                        let feat = inner[prefix.len()..].trim();
                        if !feat.is_empty() {
                            return (rest[..start].trim_end(), Some(feat));
                        }
                    }
                }
            }
        }
    }
    (trimmed, None)
}

fn track_matches(candidate_title: &str, candidate_artist: &str, row: &Row) -> bool {
    let want_title = normalized(&row.title);
    let want_artist = normalized(&row.artist);
    if want_title.is_empty() || want_artist.is_empty() {
        return false;
    }
    let got_title = normalized(candidate_title);
    let got_artist = normalized(candidate_artist);
    if got_title == want_title && got_artist == want_artist {
        return true;
    }
    let (cand_base, cand_feat) = split_feat(candidate_title);
    if let Some(feat) = cand_feat {
        if normalized(cand_base) == want_title
            && format!("{got_artist}{}", normalized(feat)) == want_artist
        {
            return true;
        }
    }
    let (row_base, row_feat) = split_feat(&row.title);
    if let Some(feat) = row_feat {
        if got_title == normalized(row_base)
            && format!("{want_artist}{}", normalized(feat)) == got_artist
        {
            return true;
        }
    }
    false
}

fn valid_itunes_artwork(raw: &str) -> bool {
    Url::parse(raw).is_ok_and(|url| {
        url.scheme() == "https"
            && url
                .host_str()
                .is_some_and(|host| host == "mzstatic.com" || host.ends_with(".mzstatic.com"))
    })
}

fn itunes_cover_urls<'a>(result: &'a Value, row: &Row) -> Vec<&'a str> {
    let mut urls = Vec::new();
    for item in result["results"].as_array().into_iter().flatten() {
        let (Some(title), Some(artist), Some(artwork)) = (
            item["trackName"].as_str(),
            item["artistName"].as_str(),
            item["artworkUrl100"].as_str(),
        ) else {
            continue;
        };
        if !valid_itunes_artwork(artwork) || !track_matches(title, artist, row) {
            continue;
        }
        if !urls.contains(&artwork) {
            urls.push(artwork);
        }
    }
    urls
}

fn release_groups<'a>(result: &'a Value, row: &Row) -> Vec<&'a str> {
    let title = normalized(&row.title);
    let artist = normalized(&row.artist);
    let mut groups = Vec::new();
    for recording in result["recordings"].as_array().into_iter().flatten() {
        if recording["title"]
            .as_str()
            .is_none_or(|name| normalized(name) != title)
        {
            continue;
        }
        let names: String = recording["artist-credit"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|credit| {
                credit["name"]
                    .as_str()
                    .or_else(|| credit["artist"]["name"].as_str())
            })
            .map(normalized)
            .collect();
        if names != artist {
            continue;
        }
        for release in recording["releases"].as_array().into_iter().flatten() {
            let group = &release["release-group"];
            let Some(id) = group["id"].as_str().filter(|id| valid_id(id)) else {
                continue;
            };
            if release["status"] != "Official" || groups.iter().any(|(_, _, seen)| *seen == id) {
                continue;
            }
            let alternate = group["secondary-types"]
                .as_array()
                .is_some_and(|types| !types.is_empty());
            groups.push((alternate, release["date"].as_str().unwrap_or("9999"), id));
        }
    }
    groups.sort_unstable();
    groups.into_iter().map(|(_, _, id)| id).collect()
}

fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, byte)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_catalog_requires_the_track_and_artist() {
        let id = "a561b2c6-2427-4df0-8c93-62d589ddcc9a";
        let data = serde_json::json!({"recordings":[{"title":"No More Lies",
            "artist-credit":[{"name":"Thundercat"},{"name":"Tame Impala"}],
            "releases":[{"status":"Official","release-group":{"id":id}}]}]});
        let row = Row {
            title: "No More Lies".into(),
            artist: "Thundercat, Tame Impala".into(),
        };
        assert_eq!(release_groups(&data, &row), [id]);
        assert!(release_groups(
            &data,
            &Row {
                artist: "Iron Maiden".into(),
                ..row
            }
        )
        .is_empty());
    }

    #[test]
    fn itunes_cover_requires_matching_title_and_artist() {
        let good = "https://is1-ssl.mzstatic.com/image/thumb/Music116/v4/38/e1/32/cover.jpg/100x100bb.jpg";
        let tribute = "https://is1-ssl.mzstatic.com/image/thumb/Music221/v4/59/e7/b3/tribute.jpg/100x100bb.jpg";
        let payload = serde_json::json!({
            "results": [
                {
                    "trackName": "Paranoia (Instrumental)",
                    "artistName": "Piano Tribute Players",
                    "artworkUrl100": tribute
                },
                {
                    "trackName": "No More Lies",
                    "artistName": "Thundercat & Tame Impala",
                    "artworkUrl100": good
                },
                {
                    "trackName": "Keep Falling in Love",
                    "artistName": "Sports",
                    "artworkUrl100": "http://insecure.mzstatic.com/cover.jpg"
                },
                {
                    "trackName": "IknowhowIfeel",
                    "artistName": "Parcels",
                    "artworkUrl100": "https://example.com/bad-host.jpg"
                }
            ]
        });
        assert_eq!(
            itunes_cover_urls(
                &payload,
                &Row {
                    title: "No More Lies".into(),
                    artist: "Thundercat, Tame Impala".into()
                }
            ),
            [good]
        );
        assert!(itunes_cover_urls(
            &payload,
            &Row {
                title: "Paranoia".into(),
                artist: "The Marías".into()
            }
        )
        .is_empty());
        assert!(itunes_cover_urls(
            &payload,
            &Row {
                title: "Keep Falling in Love".into(),
                artist: "Sports".into()
            }
        )
        .is_empty());
        assert!(itunes_cover_urls(
            &payload,
            &Row {
                title: "IknowhowIfeel".into(),
                artist: "Parcels".into()
            }
        )
        .is_empty());

        let feat_payload = serde_json::json!({
            "results": [{
                "trackName": "Borderline (feat. Guest)",
                "artistName": "Main Artist",
                "artworkUrl100": good
            }]
        });
        assert_eq!(
            itunes_cover_urls(
                &feat_payload,
                &Row {
                    title: "Borderline".into(),
                    artist: "Main Artist, Guest".into()
                }
            ),
            [good]
        );
    }

    #[test]
    #[ignore = "requires live catalog API"]
    fn live_queue_covers_match_the_requested_tracks() {
        let dir = std::env::temp_dir().join(format!("ultratone-queue-art-{}", std::process::id()));
        let lookup = Lookup::start(dir.clone());
        let rows = [
            Row {
                title: "Why Won't You Make Up Your Mind?".into(),
                artist: "Tame Impala".into(),
            },
            Row {
                title: "Keep Falling in Love".into(),
                artist: "Sports".into(),
            },
            Row {
                title: "No More Lies".into(),
                artist: "Thundercat, Tame Impala".into(),
            },
            Row {
                title: "IknowhowIfeel".into(),
                artist: "Parcels".into(),
            },
        ];
        let mut covers = lookup.covers(rows.iter());
        for _ in 0..80 {
            if covers.len() == rows.len() {
                break;
            }
            thread::sleep(Duration::from_millis(150));
            covers = lookup.covers(rows.iter());
        }
        assert_eq!(covers.len(), rows.len(), "missing some live queue covers");
        for row in &rows {
            let thumb = covers.iter().find(|t| t.row == *row).unwrap();
            assert!(thumb.image.width() > 0 && thumb.image.height() > 0);
        }
        let _ = fs::remove_dir_all(dir);
    }
}
