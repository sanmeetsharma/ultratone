use crate::{
    capture::Source,
    playback::{Row, Thumbnail},
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicU8, Ordering},
        mpsc::{self, SyncSender},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use url::Url;
use windows::{
    core::{w, PCWSTR},
    Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
};

const REDIRECT: &str = "http://127.0.0.1:43837/ultratone";
const TOKEN_URL: &str = "https://accounts.spotify.com/api/token";

#[derive(Clone, Default)]
pub struct LiveQueue {
    pub current: Row,
    pub rows: Vec<Row>,
    pub thumbnails: Arc<Vec<Thumbnail>>,
}

type Snapshot = Arc<Mutex<(String, Option<LiveQueue>)>>;

pub struct Connector {
    begin: SyncSender<()>,
    snapshot: Snapshot,
}

impl Connector {
    pub fn start(source: Arc<AtomicU8>) -> Option<Self> {
        let id = std::env::var("ULTRATONE_SPOTIFY_CLIENT_ID")
            .ok()
            .or_else(|| option_env!("ULTRATONE_SPOTIFY_CLIENT_ID").map(str::to_owned))?;
        if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let (begin, commands) = mpsc::sync_channel(1);
        let snapshot = Arc::new(Mutex::new((
            "Select Spotify to link its full queue.".into(),
            None,
        )));
        let target = snapshot.clone();
        thread::spawn(move || {
            let agent = crate::http_agent();
            let mut token = None;
            let mut artwork = VecDeque::new();
            loop {
                let requested = commands.recv_timeout(Duration::from_secs(3)).is_ok();
                if source.load(Ordering::Relaxed) != Source::Spotify as u8 {
                    continue;
                }
                if requested && token.is_none() {
                    *target.lock().unwrap() = (
                        "Waiting for Spotify authorization in your browser…".into(),
                        None,
                    );
                    match authorize(&id, &agent) {
                        Ok(value) => token = Some(value),
                        Err(message) => *target.lock().unwrap() = (message, None),
                    }
                }
                let Some(active) = token.take() else { continue };
                let live = if Instant::now() >= active.expires {
                    active
                        .refresh
                        .as_deref()
                        .and_then(|refresh| refresh_token(&id, &agent, refresh).ok())
                } else {
                    Some(active)
                };
                let Some(active) = live else {
                    *target.lock().unwrap() =
                        ("Select Spotify again to reconnect the queue.".into(), None);
                    continue;
                };
                match api_queue(&agent, &active.access) {
                    Ok(Some((mut queue, images))) => {
                        let cached =
                            |cache: &VecDeque<(String, Option<Arc<image::RgbaImage>>, Instant)>| {
                                images
                                    .iter()
                                    .filter_map(|(row, url)| {
                                        let (_, image, _) =
                                            cache.iter().find(|(old, _, _)| old == url)?;
                                        Some(Thumbnail {
                                            row: row.clone(),
                                            image: image.as_ref()?.clone(),
                                        })
                                    })
                                    .collect()
                            };
                        queue.thumbnails = Arc::new(cached(&artwork));
                        *target.lock().unwrap() =
                            ("Spotify queue connected.".into(), Some(queue.clone()));
                        artwork.retain(|(_, image, at)| {
                            image.is_some() || at.elapsed() < Duration::from_secs(45)
                        });
                        if let Some((_, url)) = images
                            .iter()
                            .find(|(_, url)| !artwork.iter().any(|(old, _, _)| old == url))
                        {
                            let image = thumbnail(&agent, url).map(Arc::new);
                            artwork.push_back((url.clone(), image, Instant::now()));
                            if artwork.len() > 96 {
                                artwork.pop_front();
                            }
                            queue.thumbnails = Arc::new(cached(&artwork));
                            if source.load(Ordering::Relaxed) == Source::Spotify as u8 {
                                *target.lock().unwrap() =
                                    ("Spotify queue connected.".into(), Some(queue));
                            }
                        }
                    }
                    Ok(None) => *target.lock().unwrap() = ("Spotify queue connected.".into(), None),
                    Err(ureq::Error::StatusCode(401)) => {
                        token = Some(Token {
                            expires: Instant::now(),
                            ..active
                        });
                        continue;
                    }
                    Err(ureq::Error::StatusCode(403)) => {
                        *target.lock().unwrap() = (
                            "Spotify declined queue access for this account or app.".into(),
                            None,
                        );
                        continue;
                    }
                    Err(ureq::Error::StatusCode(429)) => {
                        *target.lock().unwrap() = (
                            "Spotify queue rate limit reached. Retrying shortly.".into(),
                            None,
                        );
                        thread::sleep(Duration::from_secs(30));
                    }
                    Err(_) => {
                        *target.lock().unwrap() =
                            ("Spotify queue temporarily unavailable.".into(), None)
                    }
                }
                token = Some(active);
            }
        });
        Some(Self { begin, snapshot })
    }

    pub fn authorize(&self) {
        let _ = self.begin.try_send(());
    }
    pub fn read(&self) -> (String, Option<LiveQueue>) {
        self.snapshot.lock().unwrap().clone()
    }
}

#[derive(Deserialize)]
struct TokenReply {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: u64,
}

struct Token {
    access: String,
    refresh: Option<String>,
    expires: Instant,
}

fn exchange(
    agent: &ureq::Agent,
    form: &[(&str, &str)],
    reuse: Option<&str>,
) -> Result<Token, ureq::Error> {
    let reply: TokenReply = agent
        .post(TOKEN_URL)
        .send_form(form.iter().copied())?
        .body_mut()
        .with_config()
        .limit(32_000)
        .read_json()?;
    Ok(Token {
        access: reply.access_token,
        refresh: reply.refresh_token.or_else(|| reuse.map(str::to_owned)),
        expires: Instant::now() + Duration::from_secs(reply.expires_in.clamp(35, 7200) - 30),
    })
}

fn refresh_token(id: &str, agent: &ureq::Agent, refresh: &str) -> Result<Token, ureq::Error> {
    exchange(
        agent,
        &[
            ("grant_type", "refresh_token"),
            ("client_id", id),
            ("refresh_token", refresh),
        ],
        Some(refresh),
    )
}

fn new_secret() -> Option<String> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).ok()?;
    Some(URL_SAFE_NO_PAD.encode(bytes))
}

fn authorize(id: &str, agent: &ureq::Agent) -> Result<Token, String> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 43837))
        .map_err(|_| "Spotify authorization port is busy.".to_owned())?;
    listener
        .set_nonblocking(true)
        .map_err(|_| "Could not start the local Spotify authorization callback.".to_owned())?;
    let state = new_secret().ok_or("Could not initialize Spotify authorization.")?;
    let verifier = new_secret().ok_or("Could not initialize Spotify authorization.")?;
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut url = Url::parse("https://accounts.spotify.com/authorize").unwrap();
    url.query_pairs_mut().extend_pairs([
        ("client_id", id),
        ("response_type", "code"),
        ("redirect_uri", REDIRECT),
        ("state", &state),
        ("code_challenge_method", "S256"),
        ("code_challenge", &challenge),
        ("scope", "user-read-currently-playing"),
    ]);
    let command: Vec<u16> = url.as_str().encode_utf16().chain([0]).collect();
    if unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(command.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        )
        .0 as isize
    } <= 32
    {
        return Err("Could not open your browser for Spotify authorization.".into());
    }
    let deadline = Instant::now() + Duration::from_secs(120);
    while Instant::now() < deadline {
        if let Ok((mut stream, _)) = listener.accept() {
            if let Some(result) = callback(&mut stream, &state) {
                let code = result?;
                return exchange(
                    agent,
                    &[
                        ("grant_type", "authorization_code"),
                        ("client_id", id),
                        ("redirect_uri", REDIRECT),
                        ("code", &code),
                        ("code_verifier", &verifier),
                    ],
                    None,
                )
                .map_err(|_| "Spotify could not complete authorization.".into());
            }
        }
        thread::sleep(Duration::from_millis(80));
    }
    Err("Spotify sign-in timed out. Select Spotify again to retry.".into())
}

fn callback(stream: &mut TcpStream, state: &str) -> Option<Result<String, String>> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let mut line = String::new();
    BufReader::new((&mut *stream).take(8192))
        .read_line(&mut line)
        .ok()?;
    let mut parts = line.split_whitespace();
    if parts.next()? != "GET" {
        return None;
    }
    let request = parts.next()?;
    if !request.starts_with("/ultratone?") {
        return None;
    }
    let url = Url::parse(&format!("http://127.0.0.1:43837{request}")).ok()?;
    let mut pairs = url.query_pairs();
    if !pairs.any(|(key, value)| key == "state" && value == state) {
        return None;
    }
    let code = url
        .query_pairs()
        .find(|(key, _)| key == "code")
        .map(|(_, value)| value.into_owned());
    let body = if code.is_some() {
        "Spotify authorization received. You can return to Ultratone."
    } else {
        "Spotify authorization was not granted."
    };
    let _=write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body);
    Some(code.ok_or_else(|| "Spotify authorization was declined.".into()))
}

fn queue_row(value: &serde_json::Value) -> Option<Row> {
    let title = value["name"].as_str()?.trim().to_owned();
    if title.is_empty() {
        return None;
    }
    let artist = value["artists"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|artist| artist["name"].as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let artist = if artist.is_empty() {
        value["show"]["name"].as_str().unwrap_or("").to_owned()
    } else {
        artist
    };
    Some(Row { title, artist })
}

fn artwork_url(value: &serde_json::Value) -> Option<String> {
    value["album"]["images"]
        .as_array()
        .or_else(|| value["images"].as_array())?
        .iter()
        .filter_map(|image| {
            let url = Url::parse(image["url"].as_str()?).ok()?;
            (url.scheme() == "https" && url.host_str() == Some("i.scdn.co")).then(|| {
                (
                    image["width"].as_u64().unwrap_or(640).abs_diff(100),
                    url.to_string(),
                )
            })
        })
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, url)| url)
}

pub(crate) fn thumbnail(agent: &ureq::Agent, url: &str) -> Option<image::RgbaImage> {
    let bytes = agent
        .get(url)
        .call()
        .ok()?
        .body_mut()
        .with_config()
        .limit(450_000)
        .read_to_vec()
        .ok()?;
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(1024);
    limits.max_image_height = Some(1024);
    limits.max_alloc = Some(8 * 1024 * 1024);
    reader.limits(limits);
    Some(reader.decode().ok()?.thumbnail(88, 88).into_rgba8())
}

type ArtworkLinks = Vec<(Row, String)>;

fn api_queue(
    agent: &ureq::Agent,
    token: &str,
) -> Result<Option<(LiveQueue, ArtworkLinks)>, ureq::Error> {
    let mut reply = agent
        .get("https://api.spotify.com/v1/me/player/queue")
        .header("Authorization", format!("Bearer {token}"))
        .call()?;
    if reply.status().as_u16() == 204 {
        return Ok(None);
    }
    let value: serde_json::Value = reply
        .body_mut()
        .with_config()
        .limit(3_500_000)
        .read_json()?;
    Ok(queue_row(&value["currently_playing"]).map(|current| {
        let mut queue = LiveQueue {
            current,
            ..Default::default()
        };
        let mut images = Vec::new();
        for item in value["queue"].as_array().into_iter().flatten() {
            let Some(row) = queue_row(item) else { continue };
            if let Some(url) = artwork_url(item) {
                images.push((row.clone(), url));
            }
            queue.rows.push(row);
        }
        (queue, images)
    }))
}

#[cfg(test)]
mod tests {
    use super::queue_row;
    #[test]
    fn spotify_payload_keeps_artist_order_and_episode_names() {
        let song = serde_json::json!({"name":"Song", "artists":[{"name":"One"},{"name":"Two"}]});
        let episode = serde_json::json!({"name":"Episode","show":{"name":"Show"}});
        assert_eq!(queue_row(&song).unwrap().artist, "One, Two");
        assert_eq!(queue_row(&episode).unwrap().artist, "Show");
        assert!(queue_row(&serde_json::Value::Null).is_none());
    }
}
