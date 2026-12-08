use crate::{
    playback::{normalized, Artwork, RepeatMode, Row, Thumbnail, Track},
    spotify::{self, LiveQueue},
    timing::Position,
};
use serde::Deserialize;
use std::{
    collections::{HashMap, VecDeque},
    io::ErrorKind,
    net::{Ipv4Addr, TcpListener},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use tungstenite::{
    handshake::server::{Request, Response},
    http::StatusCode,
    protocol::WebSocketConfig,
    Message,
};

const PORT: u16 = 43838;
const PATH: &str = "/ultratone/spotify/v1";
const ORIGIN: &str = "https://xpui.app.spotify.com";

#[derive(Clone, Deserialize)]
struct Entry {
    uri: String,
    title: String,
    #[serde(default)]
    artist: String,
    #[serde(default)]
    album: String,
    art: Option<String>,
    canvas: Option<String>,
}

impl Entry {
    fn row(&self) -> Row {
        Row {
            title: self.title.clone(),
            artist: self.artist.clone(),
        }
    }

    fn valid(&self) -> bool {
        self.uri.starts_with("spotify:")
            && self.uri.len() <= 512
            && !self.title.trim().is_empty()
            && self.title.len() <= 1_024
            && self.artist.len() <= 1_024
            && self.album.len() <= 1_024
    }

    fn art(&self) -> Option<&str> {
        let value = self.art.as_deref()?;
        let image = value.strip_prefix("https://i.scdn.co/image/")?;
        (image.len() == 40 && image.bytes().all(|c| c.is_ascii_hexdigit())).then_some(value)
    }

    fn canvas(&self) -> Option<&str> {
        let value = self.canvas.as_deref()?;
        let ok = value.starts_with("https://canvaz.scdn.co/")
            && value.len() <= 512
            && !value.chars().any(char::is_whitespace);
        ok.then_some(value)
    }
}

#[derive(Deserialize)]
struct Wire {
    current: Entry,
    queue: Option<Vec<Entry>>,
    progress_ms: u64,
    duration_ms: u64,
    playing: bool,
    #[serde(default)]
    shuffle: Option<bool>,
    #[serde(default)]
    repeat: Option<u8>,
    #[serde(default)]
    volume: Option<f32>,
    #[serde(default)]
    liked: Option<bool>,
}

#[derive(Clone, Copy, Default)]
pub struct Telemetry {
    pub shuffle: Option<bool>,
    pub repeat: Option<RepeatMode>,
    pub volume: Option<f32>,
    pub liked: Option<bool>,
}

struct Snapshot {
    wire: Wire,
    observed: Instant,
}

type Latest = Arc<Mutex<Option<Arc<Snapshot>>>>;
type Outgoing = Arc<Mutex<VecDeque<String>>>;

#[derive(Default)]
struct Pictures {
    current: Option<(String, Arc<Artwork>)>,
    thumbnails: HashMap<String, Arc<image::RgbaImage>>,
}

pub struct Bridge {
    latest: Latest,
    pictures: Arc<Mutex<Pictures>>,
    outgoing: Outgoing,
}

impl Bridge {
    pub fn start() -> Option<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, PORT)).ok()?;
        let latest = Latest::default();
        let outgoing = Outgoing::default();
        let socket = latest.clone();
        let out_tx = outgoing.clone();
        thread::spawn(move || listen(listener, socket, out_tx));
        let pictures = Arc::new(Mutex::new(Pictures::default()));
        let result = pictures.clone();
        let requests = latest.clone();
        thread::spawn(move || pictures_worker(requests, result));
        Some(Self {
            latest,
            pictures,
            outgoing,
        })
    }

    pub fn send_command(&self, json: &str) {
        let mut q = self.outgoing.lock().unwrap();
        if let Some(tag) = ["\"op\":\"volume\"", "\"op\":\"seek\""]
            .into_iter()
            .find(|tag| json.contains(tag))
        {
            q.retain(|item| !item.contains(tag));
        }
        if q.len() >= 32 {
            q.pop_front();
        }
        q.push_back(json.to_owned());
    }

    pub fn telemetry(&self) -> Option<Telemetry> {
        let snap = self.snapshot()?;
        Some(Telemetry {
            shuffle: snap.wire.shuffle,
            repeat: match snap.wire.repeat {
                Some(0) => Some(RepeatMode::Off),
                Some(1) => Some(RepeatMode::All),
                Some(2) => Some(RepeatMode::One),
                _ => None,
            },
            volume: snap
                .wire
                .volume
                .filter(|v| v.is_finite())
                .map(|v| v.clamp(0.0, 1.0)),
            liked: snap.wire.liked,
        })
    }

    fn snapshot(&self) -> Option<Arc<Snapshot>> {
        self.latest
            .lock()
            .unwrap()
            .as_ref()
            .filter(|data| data.observed.elapsed() < Duration::from_secs(3))
            .cloned()
    }

    pub fn track(&self, native: Option<&Track>) -> Option<Track> {
        let data = self.snapshot()?;
        let entry = &data.wire.current;
        let native = native.filter(|track| {
            track.spotify
                && normalized(&track.row.title) == normalized(&entry.title)
                && normalized(&track.row.artist) == normalized(&entry.artist)
        });
        let art = self
            .pictures
            .lock()
            .unwrap()
            .current
            .as_ref()
            .filter(|(url, _)| entry.art() == Some(url.as_str()))
            .map(|(_, art)| art.clone())
            .or_else(|| native.and_then(|t| t.art.clone()));
        Some(Track {
            id: format!("spicetify|{}", entry.uri),
            row: entry.row(),
            album: entry.album.clone(),
            duration: data.wire.duration_ms as f64 / 1000.,
            position: Position {
                seconds: data.wire.progress_ms as f64 / 1000.,
                observed: data.observed,
                playing: data.wire.playing,
                rate: native.map_or(1., |track| track.position.rate),
            },
            spotify: true,
            art,
            canvas_url: entry.canvas().map(str::to_owned),
        })
    }

    pub fn queue(&self) -> Option<LiveQueue> {
        let data = self.snapshot()?;
        let queue = data.wire.queue.as_ref()?;
        let pictures = self.pictures.lock().unwrap();
        Some(LiveQueue {
            current: data.wire.current.row(),
            current_id: None,
            liked: data.wire.liked,
            rows: queue.iter().map(Entry::row).collect(),
            thumbnails: Arc::new(
                queue
                    .iter()
                    .filter_map(|entry| {
                        Some(Thumbnail {
                            row: entry.row(),
                            image: pictures.thumbnails.get(entry.art()?)?.clone(),
                        })
                    })
                    .collect(),
            ),
        })
    }
}

fn listen(listener: TcpListener, latest: Latest, outgoing: Outgoing) {
    let host = listener.local_addr().ok().map(|addr| addr.to_string());
    for stream in listener.incoming().flatten() {
        if stream
            .set_read_timeout(Some(Duration::from_millis(60)))
            .is_err()
            || stream
                .set_write_timeout(Some(Duration::from_secs(2)))
                .is_err()
        {
            continue;
        }
        let config = WebSocketConfig::default()
            .max_message_size(Some(200_000))
            .max_frame_size(Some(200_000));
        let accepted = tungstenite::accept_hdr_with_config(
            stream,
            |req: &Request, response: Response| {
                if req
                    .uri()
                    .path_and_query()
                    .is_some_and(|path| path.as_str() == PATH)
                    && req
                        .headers()
                        .get("origin")
                        .and_then(|value| value.to_str().ok())
                        == Some(ORIGIN)
                    && req
                        .headers()
                        .get("host")
                        .and_then(|value| value.to_str().ok())
                        == host.as_deref()
                {
                    Ok(response)
                } else {
                    Err(tungstenite::http::Response::builder()
                        .status(StatusCode::FORBIDDEN)
                        .body(None)
                        .unwrap())
                }
            },
            Some(config),
        );
        let Ok(mut socket) = accepted else {
            continue;
        };
        let mut last_rx = Instant::now();
        loop {
            while let Some(cmd) = outgoing.lock().unwrap().pop_front() {
                if socket.send(Message::Text(cmd.into())).is_err() {
                    break;
                }
            }
            match socket.read() {
                Ok(Message::Text(text)) => {
                    last_rx = Instant::now();
                    if text.as_str() == "null" {
                        *latest.lock().unwrap() = None;
                    } else if let Some(wire) = parse(text.as_str()) {
                        *latest.lock().unwrap() = Some(Arc::new(Snapshot {
                            wire,
                            observed: Instant::now(),
                        }));
                    }
                }
                Ok(Message::Close(_)) => break,
                Ok(Message::Ping(_)) => {
                    last_rx = Instant::now();
                    if socket.flush().is_err() {
                        break;
                    }
                }
                Ok(_) => {
                    last_rx = Instant::now();
                }
                Err(tungstenite::Error::Io(e))
                    if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
                {
                    if last_rx.elapsed() > Duration::from_secs(6) {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        *latest.lock().unwrap() = None;
    }
}

fn parse(text: &str) -> Option<Wire> {
    let mut wire: Wire = serde_json::from_str(text).ok()?;
    if !wire.current.valid() || !(1..=86_400_000).contains(&wire.duration_ms) {
        return None;
    }
    wire.progress_ms = wire.progress_ms.min(wire.duration_ms);
    if let Some(queue) = &mut wire.queue {
        queue.truncate(100);
        if queue.iter().any(|entry| !entry.valid()) {
            wire.queue = None;
        }
    }
    Some(wire)
}

fn pictures_worker(requests: Latest, target: Arc<Mutex<Pictures>>) {
    let agent = crate::http_agent();
    let mut attempted = VecDeque::<(String, Instant)>::new();
    loop {
        thread::sleep(Duration::from_millis(200));
        let Some(data) = requests.lock().unwrap().clone() else {
            continue;
        };
        attempted.retain(|(_, time)| time.elapsed() < Duration::from_secs(30));
        let current = data.wire.current.art();
        if let Some(url) = current {
            if target
                .lock()
                .unwrap()
                .current
                .as_ref()
                .is_none_or(|(recent, _)| recent != url)
                && !attempted.iter().any(|(recent, _)| recent == url)
            {
                let image = agent.get(url).call().ok().and_then(|mut response| {
                    let bytes = response
                        .body_mut()
                        .with_config()
                        .limit(3_000_000)
                        .read_to_vec()
                        .ok()?;
                    Artwork::decode(&bytes).map(Arc::new)
                });
                attempted.push_back((url.to_owned(), Instant::now()));
                if let Some(image) = image {
                    let thumb = image::imageops::thumbnail(&image.still, 88, 88);
                    let mut pictures = target.lock().unwrap();
                    pictures.current = Some((url.into(), image));
                    pictures.thumbnails.insert(url.into(), Arc::new(thumb));
                }
            }
        }
        let Some(url) = data
            .wire
            .queue
            .as_ref()
            .into_iter()
            .flatten()
            .filter_map(Entry::art)
            .find(|url| {
                !attempted.iter().any(|(recent, _)| recent == url)
                    && !target.lock().unwrap().thumbnails.contains_key(*url)
            })
        else {
            continue;
        };
        attempted.push_back((url.to_owned(), Instant::now()));
        if let Some(image) = spotify::thumbnail(&agent, url) {
            let mut pictures = target.lock().unwrap();
            if pictures.thumbnails.len() >= 128 {
                pictures.thumbnails.clear();
            }
            pictures.thumbnails.insert(url.to_owned(), Arc::new(image));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn websocket_accepts_player_state_from_the_spotify_origin() {
        let latest = Latest::default();
        let outgoing = Outgoing::default();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let input = latest.clone();
        let out_tx = outgoing.clone();
        thread::spawn(move || listen(listener, input, out_tx));
        let url = format!("ws://{addr}{PATH}");
        for origin in ["https://example.org", ORIGIN] {
            let request = tungstenite::ClientRequestBuilder::new(url.parse().unwrap())
                .with_header("Origin", origin);
            let socket = tungstenite::connect(request);
            if origin != ORIGIN {
                assert!(socket.is_err());
                continue;
            }
            let (mut socket, _) = socket.unwrap();
            socket.send(Message::Text(r#"{"current":{"uri":"spotify:track:123","title":"Current","artist":"Artist"},"queue":[{"uri":"spotify:track:456","title":"Next"}],"progress_ms":12500,"duration_ms":90000,"playing":false,"shuffle":true,"repeat":2,"volume":0.65,"liked":true}"#.into())).unwrap();
            let bridge = Bridge {
                latest: latest.clone(),
                pictures: Arc::new(Mutex::new(Pictures::default())),
                outgoing: outgoing.clone(),
            };
            for _ in 0..20 {
                if bridge.snapshot().is_some() {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            let track = bridge.track(None).unwrap();
            assert_eq!(track.position.at(Instant::now()), 12.5);
            assert_eq!(bridge.queue().unwrap().rows[0].title, "Next");
            let tel = bridge.telemetry().unwrap();
            assert_eq!(tel.shuffle, Some(true));
            assert_eq!(tel.repeat, Some(RepeatMode::One));
            assert_eq!(tel.volume, Some(0.65));
            assert_eq!(tel.liked, Some(true));
            bridge.send_command(r#"{"op":"volume","value":0.5}"#);
            let msg = socket.read().unwrap();
            assert_eq!(msg.to_text().unwrap(), r#"{"op":"volume","value":0.5}"#);
        }
    }
}
