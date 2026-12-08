use super::{Artwork, Control, Latest, RepeatMode, Row, Track, Transport, TransportState};
use crate::{
    capture::Source,
    macos::{is_process_running, osascript},
    timing::Position,
};
use std::{
    fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicU8, Ordering},
        mpsc::{self, Receiver},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum TargetApp {
    Spotify,
    Music,
    Chrome,
    Edge,
    Firefox,
}

struct Snapshot {
    app: TargetApp,
    track: Track,
    art_url: Option<String>,
    shuffle: Option<bool>,
    repeat: Option<RepeatMode>,
    volume: Option<f32>,
    liked: Option<bool>,
}

const SEP: char = '\x1e';

fn query_spotify() -> Option<Snapshot> {
    if !is_process_running("Spotify") {
        return None;
    }
    let script = r#"
tell application "Spotify"
    set sep to character id 30
    set st to player state as string
    set pos to (player position as string)
    set vol to (sound volume as string)
    set shf to (shuffling as string)
    set rep to (repeating as string)
    if st is "stopped" then return ""
    set tr to current track
    set dur to (duration of tr as string)
    set nm to (name of tr as string)
    set ar to (artist of tr as string)
    set al to (album of tr as string)
    set artu to ""
    try
        set artu to (artwork url of tr as string)
    end try
    set tid to ""
    try
        set tid to (id of tr as string)
    end try
    return st & sep & pos & sep & dur & sep & nm & sep & ar & sep & al & sep & artu & sep & tid & sep & shf & sep & rep & sep & vol
end tell
"#;
    let raw = osascript(script)?;
    if raw.is_empty() {
        return None;
    }
    let parts: Vec<&str> = raw.split(SEP).collect();
    if parts.len() < 11 {
        return None;
    }
    let title = parts[3].trim();
    if title.is_empty() {
        return None;
    }
    let playing = parts[0].trim().eq_ignore_ascii_case("playing");
    let pos_s = parts[1].trim().replace(',', ".").parse::<f64>().unwrap_or(0.0).max(0.0);
    // Spotify AppleScript returns track duration in milliseconds.
    let dur_ms = parts[2].trim().replace(',', ".").parse::<f64>().unwrap_or(0.0).max(0.0);
    let duration = dur_ms / 1000.0;
    let artist = parts[4].trim().to_owned();
    let album = parts[5].trim().to_owned();
    let art_url = (!parts[6].trim().is_empty()).then(|| parts[6].trim().to_owned());
    let track_uri = parts[7].trim();
    let id = if track_uri.is_empty() {
        format!("Spotify|{}|{}|{}", title, artist, album)
    } else {
        track_uri.to_owned()
    };
    let shuffle = parts[8].trim().eq_ignore_ascii_case("true");
    let repeat = if parts[9].trim().eq_ignore_ascii_case("true") {
        RepeatMode::All
    } else {
        RepeatMode::Off
    };
    let volume = parts[10]
        .trim()
        .parse::<f32>()
        .ok()
        .map(|v| (v / 100.0).clamp(0.0, 1.0));
    Some(Snapshot {
        app: TargetApp::Spotify,
        track: Track {
            id,
            row: Row {
                title: title.to_owned(),
                artist,
            },
            album,
            duration,
            position: Position {
                seconds: pos_s,
                observed: Instant::now(),
                playing,
                rate: 1.0,
            },
            spotify: true,
            art: None,
            canvas_url: None,
        },
        art_url,
        shuffle: Some(shuffle),
        repeat: Some(repeat),
        volume,
        liked: None,
    })
}

fn query_music() -> Option<Snapshot> {
    if !is_process_running("Music") {
        return None;
    }
    let script = r#"
tell application "Music"
    set sep to character id 30
    set st to player state as string
    if st is "stopped" then return ""
    set pos to (player position as string)
    set vol to (sound volume as string)
    set shf to "false"
    try
        set shf to (shuffle enabled as string)
    end try
    set rep to "off"
    try
        set rep to (song repeat as string)
    end try
    set fav to ""
    set tr to current track
    try
        set fav to (favorited of tr as string)
    on error
        try
            set fav to (loved of tr as string)
        end try
    end try
    set dur to (duration of tr as string)
    set nm to (name of tr as string)
    set ar to (artist of tr as string)
    set al to (album of tr as string)
    set pid to ""
    try
        set pid to (persistent ID of tr as string)
    end try
    return st & sep & pos & sep & dur & sep & nm & sep & ar & sep & al & sep & pid & sep & shf & sep & rep & sep & vol & sep & fav
end tell
"#;
    let raw = osascript(script)?;
    if raw.is_empty() {
        return None;
    }
    let parts: Vec<&str> = raw.split(SEP).collect();
    if parts.len() < 11 {
        return None;
    }
    let title = parts[3].trim();
    if title.is_empty() {
        return None;
    }
    let playing = parts[0].trim().eq_ignore_ascii_case("playing");
    let pos_s = parts[1].trim().replace(',', ".").parse::<f64>().unwrap_or(0.0).max(0.0);
    // Apple Music AppleScript returns duration in seconds.
    let duration = parts[2].trim().replace(',', ".").parse::<f64>().unwrap_or(0.0).max(0.0);
    let artist = parts[4].trim().to_owned();
    let album = parts[5].trim().to_owned();
    let persistent_id = parts[6].trim();
    let id = if persistent_id.is_empty() {
        format!("Music|{}|{}|{}", title, artist, album)
    } else {
        format!("music:{persistent_id}")
    };
    let shuffle = parts[7].trim().eq_ignore_ascii_case("true");
    let repeat = match parts[8].trim().to_ascii_lowercase().as_str() {
        "one" => RepeatMode::One,
        "all" => RepeatMode::All,
        _ => RepeatMode::Off,
    };
    let volume = parts[9]
        .trim()
        .parse::<f32>()
        .ok()
        .map(|v| (v / 100.0).clamp(0.0, 1.0));
    let liked = match parts[10].trim().to_ascii_lowercase().as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    };
    Some(Snapshot {
        app: TargetApp::Music,
        track: Track {
            id,
            row: Row {
                title: title.to_owned(),
                artist,
            },
            album,
            duration,
            position: Position {
                seconds: pos_s,
                observed: Instant::now(),
                playing,
                rate: 1.0,
            },
            spotify: false,
            art: None,
            canvas_url: None,
        },
        art_url: None,
        shuffle: Some(shuffle),
        repeat: Some(repeat),
        volume,
        liked,
    })
}

fn strip_browser_suffix(title: &str) -> String {
    let mut s = title.trim();
    for suffix in [
        " - YouTube Music",
        " - YouTube",
        " - SoundCloud",
        " — Mozilla Firefox",
        " - Google Chrome",
        " - Microsoft Edge",
    ] {
        if let Some(trimmed) = s.strip_suffix(suffix) {
            s = trimmed.trim();
        }
    }
    s.to_owned()
}

fn query_browser(app: TargetApp) -> Option<Snapshot> {
    let (proc_name, app_name, is_chromium) = match app {
        TargetApp::Chrome => ("Google Chrome", "Google Chrome", true),
        TargetApp::Edge => ("Microsoft Edge", "Microsoft Edge", true),
        TargetApp::Firefox => ("firefox", "Firefox", false),
        _ => return None,
    };
    if !is_process_running(proc_name) {
        return None;
    }
    let raw_title = if is_chromium {
        osascript(&format!(
            "tell application \"{app_name}\" to if (count of windows) > 0 then return title of active tab of front window"
        ))?
    } else {
        osascript(&format!(
            "tell application \"System Events\" to tell process \"{app_name}\" to if (count of windows) > 0 then return name of front window"
        ))?
    };
    let clean = strip_browser_suffix(&raw_title);
    if clean.is_empty() || clean.eq_ignore_ascii_case("YouTube") || clean.eq_ignore_ascii_case("New Tab") {
        return None;
    }
    let row = super::catalog_identity(&Row {
        title: clean,
        artist: String::new(),
    });
    Some(Snapshot {
        app,
        track: Track {
            id: format!("{proc_name}|{}|{}", row.title, row.artist),
            row,
            album: String::new(),
            duration: 0.0,
            position: Position {
                seconds: 0.0,
                observed: Instant::now(),
                playing: true,
                rate: 1.0,
            },
            spotify: false,
            art: None,
            canvas_url: None,
        },
        art_url: None,
        shuffle: None,
        repeat: None,
        volume: None,
        liked: None,
    })
}

fn fetch_music_artwork(temp_art: &PathBuf) -> Option<Artwork> {
    let _ = fs::remove_file(temp_art);
    let path_str = temp_art.to_str()?;
    let script = format!(
        r#"tell application "Music"
    if (count of artworks of current track) > 0 then
        set rawData to raw data of artwork 1 of current track
        set fRef to open for access (POSIX file "{}") with write permission
        try
            set eof of fRef to 0
            write rawData to fRef
            close access fRef
            return "ok"
        on error
            try
                close access fRef
            end try
        end try
    end if
end tell"#,
        path_str.replace('"', "")
    );
    let ok = osascript(&script)?;
    if ok != "ok" {
        return None;
    }
    let bytes = fs::read(temp_art).ok()?;
    let _ = fs::remove_file(temp_art);
    Artwork::decode(&bytes)
}

fn read_system_volume() -> Option<f32> {
    let out = osascript("output volume of (get volume settings)")?;
    out.trim()
        .parse::<f32>()
        .ok()
        .map(|v| (v / 100.0).clamp(0.0, 1.0))
}

fn set_system_volume(level: f32) -> bool {
    let pct = (level.clamp(0.0, 1.0) * 100.0).round() as u32;
    osascript(&format!("set volume output volume {pct}")).is_some()
}

fn send_command(source: Source, active_app: Option<TargetApp>, command: Control, transport: &Transport) {
    let app = match source {
        Source::Spotify => Some(TargetApp::Spotify),
        Source::Music => Some(TargetApp::Music),
        Source::Chrome => Some(TargetApp::Chrome),
        Source::Edge => Some(TargetApp::Edge),
        Source::Firefox => Some(TargetApp::Firefox),
        Source::System => active_app,
        Source::Sample => None,
    };
    if let Control::Volume(level) = command {
        let clamped = level.clamp(0.0, 1.0);
        let pct = (clamped * 100.0).round() as u32;
        let ok = match app {
            Some(TargetApp::Spotify) => {
                osascript(&format!("tell application \"Spotify\" to set sound volume to {pct}")).is_some()
            }
            Some(TargetApp::Music) => {
                osascript(&format!("tell application \"Music\" to set sound volume to {pct}")).is_some()
            }
            _ => set_system_volume(clamped),
        };
        if ok {
            transport.lock().unwrap().volume = Some(clamped);
        }
        return;
    }
    let Some(app) = app else {
        return;
    };
    match app {
        TargetApp::Spotify => {
            let cmd = match command {
                Control::Previous => "tell application \"Spotify\" to previous track".to_owned(),
                Control::Toggle => "tell application \"Spotify\" to playpause".to_owned(),
                Control::Next => "tell application \"Spotify\" to next track".to_owned(),
                Control::Seek(secs) => {
                    format!("tell application \"Spotify\" to set player position to {:.2}", secs.max(0.0))
                }
                Control::Shuffle(s) => format!("tell application \"Spotify\" to set shuffling to {s}"),
                Control::Repeat(m) => {
                    format!(
                        "tell application \"Spotify\" to set repeating to {}",
                        m != RepeatMode::Off
                    )
                }
                Control::ToggleLike | Control::Volume(_) => return,
            };
            let _ = osascript(&cmd);
        }
        TargetApp::Music => {
            match command {
                Control::Previous => {
                    let _ = osascript("tell application \"Music\" to previous track");
                }
                Control::Toggle => {
                    let _ = osascript("tell application \"Music\" to playpause");
                }
                Control::Next => {
                    let _ = osascript("tell application \"Music\" to next track");
                }
                Control::Seek(secs) => {
                    let _ = osascript(&format!(
                        "tell application \"Music\" to set player position to {:.2}",
                        secs.max(0.0)
                    ));
                }
                Control::Shuffle(s) => {
                    let _ = osascript(&format!("tell application \"Music\" to set shuffle enabled to {s}"));
                }
                Control::Repeat(m) => {
                    let r = match m {
                        RepeatMode::Off => "off",
                        RepeatMode::All => "all",
                        RepeatMode::One => "one",
                    };
                    let _ = osascript(&format!("tell application \"Music\" to set song repeat to {r}"));
                }
                Control::ToggleLike => {
                    if let Some(res) = osascript(
                        r#"tell application "Music"
    try
        set favorited of current track to not (favorited of current track)
        return (favorited of current track) as string
    on error
        set loved of current track to not (loved of current track)
        return (loved of current track) as string
    end try
end tell"#,
                    ) {
                        transport.lock().unwrap().liked = match res.trim() {
                            "true" => Some(true),
                            "false" => Some(false),
                            _ => None,
                        };
                    }
                }
                Control::Volume(_) => {}
            }
        }
        _ => {}
    }
}

pub fn start(
    selected: Arc<AtomicU8>,
    latest: Latest,
    transport: Transport,
    controls: Receiver<Control>,
) {
    let (art_tx, art_rx) = mpsc::sync_channel::<(String, TargetApp, Option<String>)>(1);
    let (done_tx, done_rx) = mpsc::sync_channel::<(String, Arc<Artwork>)>(1);
    let temp_art = std::env::temp_dir().join(format!("ultratone-am-{}.art", std::process::id()));
    thread::spawn(move || {
        let agent = crate::http_agent_with_timeout(5);
        while let Ok((id, app, url)) = art_rx.recv() {
            let decoded = match app {
                TargetApp::Music => fetch_music_artwork(&temp_art),
                TargetApp::Spotify => url.and_then(|u| {
                    let parsed = url::Url::parse(&u).ok()?;
                    if parsed.scheme() != "https" {
                        return None;
                    }
                    let bytes = agent
                        .get(&u)
                        .call()
                        .ok()?
                        .body_mut()
                        .with_config()
                        .limit(4_000_000)
                        .read_to_vec()
                        .ok()?;
                    Artwork::decode(&bytes)
                }),
                _ => None,
            };
            if let Some(art) = decoded {
                let _ = done_tx.send((id, Arc::new(art)));
            }
        }
    });

    thread::spawn(move || {
        let mut cached_art: Option<(String, Arc<Artwork>)> = None;
        let mut requested_id = String::new();
        let mut prev_source = None;
        let mut last_sys_vol = Instant::now() - Duration::from_secs(1);

        loop {
            let source = Source::from_u8(selected.load(Ordering::Relaxed));
            if prev_source != Some(source) {
                cached_art = None;
                requested_id.clear();
                *latest.lock().unwrap() = None;
                *transport.lock().unwrap() = TransportState::default();
                prev_source = Some(source);
            }
            if source == Source::Sample {
                *latest.lock().unwrap() = None;
                while controls.try_recv().is_ok() {}
                thread::sleep(Duration::from_millis(180));
                continue;
            }

            let snap = match source {
                Source::Spotify => query_spotify(),
                Source::Music => query_music(),
                Source::Chrome => query_browser(TargetApp::Chrome),
                Source::Edge => query_browser(TargetApp::Edge),
                Source::Firefox => query_browser(TargetApp::Firefox),
                Source::System => {
                    let s = query_spotify();
                    if s.as_ref().is_some_and(|n| n.track.position.playing) {
                        s
                    } else {
                        let m = query_music();
                        if m.as_ref().is_some_and(|n| n.track.position.playing) {
                            m
                        } else {
                            s.or(m).or_else(|| query_browser(TargetApp::Chrome))
                        }
                    }
                }
                Source::Sample => None,
            };

            while let Ok((id, art)) = done_rx.try_recv() {
                cached_art = Some((id, art));
            }

            let active_app = if let Some(mut snap) = snap {
                let app = Some(snap.app);
                if requested_id != snap.track.id {
                    requested_id = snap.track.id.clone();
                    cached_art = None;
                    let _ = art_tx.try_send((snap.track.id.clone(), snap.app, snap.art_url.clone()));
                }
                if let Some((cid, art)) = &cached_art {
                    if cid == &snap.track.id {
                        snap.track.art = Some(art.clone());
                    }
                }
                {
                    let mut ts = transport.lock().unwrap();
                    ts.shuffle = snap.shuffle;
                    ts.repeat = snap.repeat;
                    if snap.volume.is_some() {
                        ts.volume = snap.volume;
                    }
                    ts.liked = snap.liked;
                }
                if selected.load(Ordering::Relaxed) == source as u8 {
                    *latest.lock().unwrap() = Some(snap.track);
                }
                app
            } else {
                *latest.lock().unwrap() = None;
                if last_sys_vol.elapsed() >= Duration::from_millis(900) {
                    last_sys_vol = Instant::now();
                    if matches!(source, Source::System | Source::Chrome | Source::Edge | Source::Firefox) {
                        if let Some(v) = read_system_volume() {
                            transport.lock().unwrap().volume = Some(v);
                        }
                    }
                }
                None
            };

            while let Some(command) = controls
                .try_recv()
                .ok()
                .filter(|_| selected.load(Ordering::Relaxed) == source as u8)
            {
                send_command(source, active_app, command, &transport);
            }

            thread::sleep(Duration::from_millis(320));
        }
    });
}
