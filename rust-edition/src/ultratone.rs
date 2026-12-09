#![cfg_attr(
    all(windows, not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod capture;
mod constellation;
#[cfg(target_os = "macos")]
#[path = "host_macos.rs"]
mod host;
mod lyric_sources;
mod lyricsplus;
#[cfg(target_os = "macos")]
mod macos;
mod paint;
mod playback;
mod queue;
mod queue_art;
mod record;
mod scenes;
mod spicetify;
mod spicy;
mod spotify;
mod timing;
mod update;
mod wallpaper;
mod wallpaper_video;

use capture::{Signal, Source};
use image::RgbaImage;
use paint::{blend, rect, Font, Painter, Rect, WHITE};
use playback::{Control, RepeatMode, Row, Track};
use scenes::{Frame, TEMPLATES};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU8, Ordering},
        mpsc::{self, Receiver, SyncSender},
        Arc, Mutex,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use timing::{Lyrics, Position};
use wallpaper::{CustomKind, CustomWallpaper, Wallpaper};
#[cfg(windows)]
use win_host as host;
#[cfg(windows)]
type HostResult<T> = windows::core::Result<T>;
#[cfg(not(windows))]
type HostResult<T> = paint::Result<T>;

const TITLE_COLOR: [f32; 3] = [0.99, 0.485, 0.40];
const MUTE: [f32; 3] = [0.71, 0.69, 0.75];

fn http_agent() -> ureq::Agent {
    http_agent_with_timeout(8)
}

pub(crate) fn http_agent_with_timeout(seconds: u64) -> ureq::Agent {
    ureq::Agent::config_builder()
        .user_agent(concat!(
            "Ultratone/",
            env!("CARGO_PKG_VERSION"),
            " (Windows music visualizer)"
        ))
        .timeout_global(Some(Duration::from_secs(seconds)))
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into()
}

const AUTO_UPDATE_INTERVAL: Duration = Duration::from_secs(600);

fn should_auto_check_update(last_checked: Instant, now: Instant, state: &update::State) -> bool {
    !state.busy() && now.saturating_duration_since(last_checked) >= AUTO_UPDATE_INTERVAL
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    template: usize,
    wallpaper: Wallpaper,
    custom_wallpaper: Option<CustomWallpaper>,
    source: Source,
    hardware: bool,
    always_show_queue: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            template: 0,
            wallpaper: Wallpaper::default(),
            custom_wallpaper: None,
            source: Source::Spotify,
            hardware: true,
            always_show_queue: false,
        }
    }
}

#[cfg(test)]
#[test]
fn spotify_is_the_default_source_with_saved_choices_preserved() {
    assert_eq!(Settings::default().source, Source::Spotify);
    assert_eq!(Settings::default().wallpaper, Wallpaper::SlowRush);
    assert_eq!(Settings::default().custom_wallpaper, None);
    let partial: Settings = serde_json::from_str(r#"{"template":5}"#).unwrap();
    assert_eq!(partial.source, Source::Spotify);
    assert_eq!(partial.wallpaper, Wallpaper::SlowRush);
    assert_eq!(partial.custom_wallpaper, None);
    let saved: Settings = serde_json::from_str(
        r#"{"source":"System","wallpaper":"Currents","custom_wallpaper":{"file":"custom-1.mp4","name":"loop.mp4","kind":"Video"}}"#,
    )
    .unwrap();
    assert_eq!(saved.source, Source::System);
    assert_eq!(saved.wallpaper, Wallpaper::Currents);
    assert_eq!(
        saved.custom_wallpaper,
        Some(CustomWallpaper {
            file: "custom-1.mp4".into(),
            name: "loop.mp4".into(),
            kind: Some(CustomKind::Video),
        })
    );
}

#[derive(Clone, Copy)]
enum Action {
    Settings,
    Resume,
    Exit,
    Template(usize),
    Wallpaper(Wallpaper),
    PickWallpaper,
    Source(Source),
    Hardware,
    QueuePin,
    Update,
    Transport(Control),
    Shuffle,
    Repeat,
    Like,
    Seek(f64),
    Volume(f32),
    Credit(usize),
}

#[derive(Clone, Copy)]
pub(crate) enum KeyCommand {
    Escape,
    Space,
    Left,
    Right,
}

#[derive(Clone, Copy)]
enum DragTarget {
    Seek { bar: Rect, duration: f64 },
    Volume { bar: Rect },
}

fn overlay_opacity(pointer: Option<(isize, Instant)>, now: Instant) -> f32 {
    pointer.map_or(0.0, |(_, moved)| {
        let idle = now.saturating_duration_since(moved).as_secs_f32();
        let fade = ((idle - 5.0) / 0.30).clamp(0.0, 1.0);
        1.0 - fade * fade * (3.0 - 2.0 * fade)
    })
}

struct App {
    #[cfg(windows)]
    window: windows::Win32::Foundation::HWND,
    #[cfg(windows)]
    taskbar: Option<windows::Win32::UI::Shell::ITaskbarList2>,
    #[cfg(target_os = "macos")]
    mac_window: Option<macos::id>,
    #[cfg(target_os = "macos")]
    mac_view: Option<macos::id>,
    directory: PathBuf,
    settings: Settings,
    update: update::State,
    update_result: Receiver<update::State>,
    update_checked_at: Instant,
    open: bool,
    focused: bool,
    pointer: Option<(isize, Instant)>,
    source: Arc<AtomicU8>,
    published: capture::Latest,
    capture_status: Arc<Mutex<String>>,
    audio: Signal,
    playback: playback::Latest,
    transport: playback::Transport,
    controls: SyncSender<Control>,
    queue: Arc<Mutex<queue::Queue>>,
    queue_copy: queue::Queue,
    queue_art: queue_art::Lookup,
    queue_thumbnails: Vec<playback::Thumbnail>,
    wallpaper_video: wallpaper_video::VideoPlayer,
    custom_image: Option<Arc<RgbaImage>>,
    wallpaper_error: Option<String>,
    history: Vec<Row>,
    history_art: Vec<playback::Thumbnail>,
    spotify: Option<spotify::Connector>,
    spicetify: Option<spicetify::Bridge>,
    spicetify_queue: Option<spotify::LiveQueue>,
    spicetify_active: bool,
    spotify_status: String,
    spotify_queue: Option<spotify::LiveQueue>,
    queue_at: Instant,
    requests: playback::LyricRequests,
    results: Receiver<playback::LyricReply>,
    track: Option<Track>,
    requested: String,
    lookup_duration: f64,
    retry_at: Option<Instant>,
    lyrics: Arc<Lyrics>,
    loading: bool,
    start: Instant,
    last_frame: Instant,
    disc_angle: f32,
    edge_phase: f32,
    frame_report: Option<std::io::BufWriter<fs::File>>,
    report_previous: Option<(usize, bool, Instant)>,
    sample_clock: Position,
    sample_art: Option<Arc<playback::Artwork>>,
    sample_index: usize,
    sample_shuffle: bool,
    sample_repeat: RepeatMode,
    sample_volume: f32,
    sample_liked: bool,
    shuffle_override: Option<(bool, Instant)>,
    repeat_override: Option<(RepeatMode, Instant)>,
    volume_override: Option<(f32, Instant)>,
    liked_override: Option<(bool, Instant)>,
    hud_note: Option<(String, Instant)>,
    drag: Option<DragTarget>,
    seek_bar: Option<Rect>,
    seek_duration: f64,
    volume_bar: Option<Rect>,
    canvas: Option<Painter>,
    size: (u32, u32),
    scale_milli: u32,
    hits: Vec<(Rect, Action)>,
}

impl App {
    fn new(directory: PathBuf) -> Self {
        let mut settings: Settings = fs::read(directory.join("settings-v2.json"))
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default();
        settings.template = scenes::saved_template(settings.template);
        let valid_custom = settings
            .custom_wallpaper
            .as_ref()
            .is_some_and(|c| !c.file.is_empty() && !c.file.contains(['/', '\\', '\0']));
        if !valid_custom {
            settings.custom_wallpaper = None;
        }
        let wallpapers_dir = directory.join("Wallpapers");
        wallpaper::prune_unused_custom(
            &wallpapers_dir,
            settings.custom_wallpaper.as_ref().map(|c| c.file.as_str()),
        );
        let (custom_image, wallpaper_error) = match &settings.custom_wallpaper {
            Some(custom) if custom.kind == Some(CustomKind::Image) => {
                match wallpaper::load_custom_image(&wallpapers_dir.join(&custom.file)) {
                    Ok(img) => (Some(Arc::new(img)), None),
                    Err(err) => (None, Some(err)),
                }
            }
            Some(custom) if custom.kind == Some(CustomKind::Video) => {
                let path = wallpapers_dir.join(&custom.file);
                if path.is_file() {
                    (None, None)
                } else {
                    (None, Some("Saved custom video could not be found.".into()))
                }
            }
            _ => (None, None),
        };
        let source = Arc::new(AtomicU8::new(settings.source as u8));
        let now = Instant::now();
        let published = Arc::new(Mutex::new((Signal::default(), now)));
        let capture_status = Arc::new(Mutex::new(String::new()));
        let playback = Arc::new(Mutex::new(None));
        let transport = playback::Transport::default();
        let (controls, commands) = mpsc::sync_channel(8);
        let queue = Arc::new(Mutex::new(queue::Queue::default()));
        let requests = Arc::new(Mutex::new(None));
        let (send, results) = mpsc::sync_channel(3);
        capture::start(source.clone(), published.clone(), capture_status.clone());
        playback::start(source.clone(), playback.clone(), transport.clone(), commands);
        queue::start(source.clone(), queue.clone());
        let queue_art = queue_art::Lookup::start(directory.join("Queue Art"));
        let wallpaper_video = wallpaper_video::VideoPlayer::start(wallpapers_dir);
        let spotify = spotify::Connector::start(source.clone());
        playback::lyric_worker(directory.join("Lyrics"), requests.clone(), send);
        Self {
            #[cfg(windows)]
            window: windows::Win32::Foundation::HWND::default(),
            #[cfg(windows)]
            taskbar: None,
            #[cfg(target_os = "macos")]
            mac_window: None,
            #[cfg(target_os = "macos")]
            mac_view: None,
            directory,
            settings,
            update: update::State::Checking,
            update_result: update::check(),
            update_checked_at: now,
            open: false,
            focused: true,
            pointer: None,
            source,
            published,
            capture_status,
            audio: Signal::default(),
            playback,
            transport,
            controls,
            queue,
            queue_copy: queue::Queue::default(),
            queue_art,
            queue_thumbnails: Vec::with_capacity(12),
            wallpaper_video,
            custom_image,
            wallpaper_error,
            history: Vec::with_capacity(20),
            history_art: Vec::with_capacity(20),
            spotify,
            spicetify: spicetify::Bridge::start(),
            spicetify_queue: None,
            spicetify_active: false,
            spotify_status: String::new(),
            spotify_queue: None,
            queue_at: now,
            requests,
            results,
            track: None,
            requested: String::new(),
            lookup_duration: 0.0,
            retry_at: None,
            lyrics: Arc::new(Lyrics::default()),
            loading: false,
            start: now,
            last_frame: now,
            disc_angle: 0.,
            edge_phase: 0.,
            frame_report: std::env::var_os("ULTRATONE_FRAME_REPORT")
                .and_then(|path| fs::File::create(path).ok())
                .map(std::io::BufWriter::new),
            report_previous: None,
            sample_clock: Position {
                playing: true,
                ..Default::default()
            },
            sample_art: None,
            sample_index: 0,
            sample_shuffle: false,
            sample_repeat: RepeatMode::Off,
            sample_volume: 0.78,
            sample_liked: false,
            shuffle_override: None,
            repeat_override: None,
            volume_override: None,
            liked_override: None,
            hud_note: None,
            drag: None,
            seek_bar: None,
            seek_duration: 0.0,
            volume_bar: None,
            canvas: None,
            size: (0, 0),
            scale_milli: 1000,
            hits: Vec::with_capacity(28),
        }
    }

    fn effective_hud_values(&self, now: Instant) -> (bool, RepeatMode, Option<f32>, Option<bool>) {
        if self.settings.source == Source::Sample {
            return (
                self.sample_shuffle,
                self.sample_repeat,
                Some(self.sample_volume),
                Some(self.sample_liked),
            );
        }
        let fresh = |ts: Instant| now.saturating_duration_since(ts) < Duration::from_secs(3);
        let spicetify = (self.settings.source == Source::Spotify && self.spicetify_active)
            .then(|| self.spicetify.as_ref().and_then(spicetify::Bridge::telemetry))
            .flatten();
        let transport = *self.transport.lock().unwrap();
        let shuffle = self
            .shuffle_override
            .filter(|(_, ts)| fresh(*ts))
            .map(|(v, _)| v)
            .or_else(|| spicetify.and_then(|t| t.shuffle))
            .or(transport.shuffle)
            .unwrap_or(false);
        let repeat = self
            .repeat_override
            .filter(|(_, ts)| fresh(*ts))
            .map(|(v, _)| v)
            .or_else(|| spicetify.and_then(|t| t.repeat))
            .or(transport.repeat)
            .unwrap_or(RepeatMode::Off);
        let volume = self
            .volume_override
            .filter(|(_, ts)| fresh(*ts))
            .map(|(v, _)| v)
            .or_else(|| spicetify.and_then(|t| t.volume))
            .or(transport.volume);
        let liked = self
            .liked_override
            .filter(|(_, ts)| fresh(*ts))
            .map(|(v, _)| v)
            .or_else(|| spicetify.and_then(|t| t.liked))
            .or_else(|| {
                (self.settings.source == Source::Spotify)
                    .then(|| self.spotify_queue.as_ref().and_then(|q| q.liked))
                    .flatten()
            })
            .or(transport.liked);
        (shuffle, repeat, volume, liked)
    }

    pub(crate) fn on_pointer_move(&mut self, x: f32, _y: f32, packed: isize) {
        self.pointer = Some((packed, Instant::now()));
        if let Some(drag) = self.drag {
            self.apply_drag_x(drag, x);
        }
    }

    pub(crate) fn on_pointer_down(&mut self, x: f32, y: f32, packed: isize) -> bool {
        self.pointer = Some((packed, Instant::now()));
        if !self.open && self.track.is_some() {
            if let Some(bar) = self.seek_bar.filter(|b| inside(*b, x, y)) {
                let drag = DragTarget::Seek {
                    bar,
                    duration: self.seek_duration,
                };
                self.drag = Some(drag);
                self.apply_drag_x(drag, x);
                return true;
            }
            if let Some(bar) = self.volume_bar.filter(|b| inside(*b, x, y)) {
                let drag = DragTarget::Volume { bar };
                self.drag = Some(drag);
                self.apply_drag_x(drag, x);
                return true;
            }
        }
        false
    }

    pub(crate) fn on_drag_cancel(&mut self) {
        self.drag = None;
    }

    pub(crate) fn on_pointer_up(&mut self, x: f32, y: f32) {
        if let Some(drag) = self.drag.take() {
            self.apply_drag_x(drag, x);
            return;
        }
        let action = self
            .hits
            .iter()
            .rev()
            .find(|(bounds, _)| inside(*bounds, x, y))
            .map(|(_, action)| *action)
            .or_else(|| {
                let (w, h) = self.size;
                (!self.open
                    && self.settings.template == 0
                    && self.track.is_some()
                    && overlay_opacity(self.pointer, Instant::now()) > 0.0
                    && record::disc_hit(w as f32, h as f32, x, y))
                .then_some(Action::Transport(Control::Toggle))
            });
        if let Some(action) = action {
            self.act(action);
        }
    }

    pub(crate) fn on_key_action(&mut self, key: KeyCommand) {
        let action = match key {
            KeyCommand::Escape if self.open => Some(Action::Resume),
            KeyCommand::Escape => Some(Action::Settings),
            KeyCommand::Space if !self.open => Some(Action::Transport(Control::Toggle)),
            KeyCommand::Left if !self.open => Some(Action::Transport(Control::Previous)),
            KeyCommand::Right if !self.open => Some(Action::Transport(Control::Next)),
            _ => None,
        };
        if let Some(action) = action {
            self.act(action);
        }
    }

    fn apply_drag_x(&mut self, drag: DragTarget, x: f32) {
        match drag {
            DragTarget::Seek { bar, duration } if duration > 0.25 => {
                let frac = ((x - bar.left) / (bar.right - bar.left).max(1.0)).clamp(0.0, 1.0);
                self.act(Action::Seek(duration * f64::from(frac)));
            }
            DragTarget::Volume { bar } => {
                let frac = ((x - bar.left) / (bar.right - bar.left).max(1.0)).clamp(0.0, 1.0);
                self.act(Action::Volume(frac));
            }
            _ => {}
        }
    }

    fn save(&self) {
        if let Ok(data) = serde_json::to_vec_pretty(&self.settings) {
            let temp = self.directory.join("settings-v2.tmp");
            if fs::write(&temp, data).is_ok() {
                let _ = fs::rename(temp, self.directory.join("settings-v2.json"));
            }
        }
    }

    fn video_source(&self) -> wallpaper_video::VideoSource {
        let canvas_url = self.track.as_ref().and_then(|t| t.canvas_url.as_deref());
        resolve_video_source(&self.settings, &self.directory, canvas_url)
    }

    fn pick_custom_wallpaper(&mut self) {
        let picked = host::pick_wallpaper(self);
        if let Some(path) = picked {
            if let Err(err) = self.install_custom_wallpaper(&path) {
                self.wallpaper_error = Some(err);
            }
        }
    }

    fn install_custom_wallpaper(&mut self, source: &Path) -> std::result::Result<(), String> {
        let wallpapers_dir = self.directory.join("Wallpapers");
        let (custom, decoded_image) = import_custom_wallpaper(&wallpapers_dir, source)?;
        let dest_name = custom.file.clone();
        self.custom_image = decoded_image;
        self.settings.custom_wallpaper = Some(custom);
        self.settings.wallpaper = Wallpaper::Custom;
        self.wallpaper_error = None;
        self.save();
        let active_video = self.video_source();
        let _ = self.wallpaper_video.frame(&active_video);
        wallpaper::prune_unused_custom(&wallpapers_dir, Some(&dest_name));
        Ok(())
    }

    fn act(&mut self, action: Action) {
        if matches!(action, Action::Source(Source::Spotify)) {
            if let Some(connector) = &self.spotify {
                self.source.store(Source::Spotify as u8, Ordering::Relaxed);
                connector.authorize();
            }
        }
        match action {
            Action::Settings => self.open = true,
            Action::Update if !self.update.busy() => {
                self.update_checked_at = Instant::now();
                if let update::State::Available(release) = &self.update {
                    self.update_result = update::install(release.clone());
                    self.update = update::State::Downloading;
                } else {
                    self.update_result = update::check();
                    self.update = update::State::Checking;
                }
            }
            Action::Update => {}
            Action::Resume => self.open = false,
            Action::Exit => host::request_exit(self),
            Action::Template(i) => {
                self.settings.template = i;
                self.save();
            }
            Action::Wallpaper(Wallpaper::Custom) => {
                if self.settings.custom_wallpaper.is_some() && self.wallpaper_error.is_none() {
                    if self.settings.wallpaper != Wallpaper::Custom {
                        self.settings.wallpaper = Wallpaper::Custom;
                        self.save();
                    }
                } else {
                    self.pick_custom_wallpaper();
                }
            }
            Action::Wallpaper(wallpaper) if wallpaper != self.settings.wallpaper => {
                self.settings.wallpaper = wallpaper;
                self.wallpaper_error = None;
                self.save();
            }
            Action::Wallpaper(_) => {}
            Action::PickWallpaper => self.pick_custom_wallpaper(),
            Action::Hardware => {
                self.settings.hardware = !self.settings.hardware;
                self.canvas = None;
                self.save();
            }
            Action::QueuePin => {
                self.settings.always_show_queue = !self.settings.always_show_queue;
                self.save();
            }
            Action::Source(source) if source != self.settings.source => {
                *self.playback.lock().unwrap() = None;
                *self.requests.lock().unwrap() = None;
                *self.published.lock().unwrap() = (Signal::default(), Instant::now());
                self.source.store(source as u8, Ordering::Relaxed);
                self.settings.source = source;
                self.audio = Signal::default();
                self.track = None;
                self.history.clear();
                self.history_art.clear();
                self.spicetify_queue = None;
                self.spicetify_active = false;
                self.loading = false;
                self.requested.clear();
                self.retry_at = None;
                self.lyrics = Arc::new(Lyrics::default());
                if source == Source::Sample {
                    self.sample_clock = Position {
                        playing: true,
                        ..Default::default()
                    };
                    self.sample_art.get_or_insert_with(|| {
                        Arc::new(
                            playback::Artwork::decode(include_bytes!(
                                "../assets/still-current.webp"
                            ))
                            .expect("valid bundled sample art"),
                        )
                    });
                }
                self.save();
            }
            Action::Source(_) => {}
            Action::Credit(index) => {
                if let Some(link) = self
                    .lyrics
                    .credits
                    .get(index)
                    .and_then(|credit| credit.url.as_ref())
                    .cloned()
                {
                    host::open_url(self, &link);
                }
            }
            Action::Transport(control) => {
                if self.settings.source == Source::Sample {
                    let now = Instant::now();
                    match control {
                        Control::Toggle => {
                            self.sample_clock = Position {
                                seconds: self.sample_clock.at(now),
                                observed: now,
                                playing: !self.sample_clock.playing,
                                rate: 1.0,
                            };
                        }
                        Control::Previous | Control::Next => {
                            self.sample_index = (self.sample_index
                                + if matches!(control, Control::Next) {
                                    1
                                } else {
                                    4
                                })
                                % 5;
                            self.sample_clock = Position {
                                observed: now,
                                playing: true,
                                ..Default::default()
                            };
                        }
                        _ => {}
                    }
                } else if self.settings.source == Source::Spotify && self.spicetify_active {
                    if let Some(bridge) = &self.spicetify {
                        let cmd = match control {
                            Control::Previous => Some(r#"{"op":"previous"}"#),
                            Control::Toggle => Some(r#"{"op":"toggle"}"#),
                            Control::Next => Some(r#"{"op":"next"}"#),
                            _ => None,
                        };
                        if let Some(cmd) = cmd {
                            bridge.send_command(cmd);
                        } else {
                            let _ = self.controls.try_send(control);
                        }
                    }
                } else {
                    let _ = self.controls.try_send(control);
                }
            }
            Action::Seek(secs) => {
                let now = Instant::now();
                if self.settings.source == Source::Sample {
                    self.sample_clock = Position {
                        seconds: secs.rem_euclid(16.0),
                        observed: now,
                        playing: self.sample_clock.playing,
                        rate: 1.0,
                    };
                } else {
                    if let Some(track) = &mut self.track {
                        let clamped = if track.duration > 0.5 {
                            secs.clamp(0.0, track.duration)
                        } else {
                            secs.max(0.0)
                        };
                        track.position = Position {
                            seconds: clamped,
                            observed: now,
                            playing: track.position.playing,
                            rate: track.position.rate,
                        };
                    }
                    if self.settings.source == Source::Spotify && self.spicetify_active {
                        if let Some(bridge) = &self.spicetify {
                            let ms = (secs.max(0.0) * 1000.0).round() as u64;
                            bridge.send_command(&format!("{{\"op\":\"seek\",\"value\":{ms}}}"));
                        }
                    } else {
                        let _ = self.controls.try_send(Control::Seek(secs));
                    }
                }
            }
            Action::Shuffle => {
                let now = Instant::now();
                if self.settings.source == Source::Sample {
                    self.sample_shuffle = !self.sample_shuffle;
                } else {
                    let next = !self.effective_hud_values(now).0;
                    self.shuffle_override = Some((next, now));
                    if self.settings.source == Source::Spotify && self.spicetify_active {
                        if let Some(bridge) = &self.spicetify {
                            bridge.send_command(r#"{"op":"shuffle"}"#);
                        }
                    } else {
                        let _ = self.controls.try_send(Control::Shuffle(next));
                    }
                }
            }
            Action::Repeat => {
                let now = Instant::now();
                if self.settings.source == Source::Sample {
                    self.sample_repeat = self.sample_repeat.next();
                } else {
                    let next = self.effective_hud_values(now).1.next();
                    self.repeat_override = Some((next, now));
                    if self.settings.source == Source::Spotify && self.spicetify_active {
                        if let Some(bridge) = &self.spicetify {
                            bridge.send_command(r#"{"op":"repeat"}"#);
                        }
                    } else {
                        let _ = self.controls.try_send(Control::Repeat(next));
                    }
                }
            }
            Action::Volume(level) => {
                let level = level.clamp(0.0, 1.0);
                let now = Instant::now();
                if self.settings.source == Source::Sample {
                    self.sample_volume = level;
                } else {
                    self.volume_override = Some((level, now));
                    let _ = self.controls.try_send(Control::Volume(level));
                    if self.settings.source == Source::Spotify && self.spicetify_active {
                        if let Some(bridge) = &self.spicetify {
                            bridge
                                .send_command(&format!("{{\"op\":\"volume\",\"value\":{level:.3}}}"));
                        }
                    }
                }
            }
            Action::Like => {
                let now = Instant::now();
                if self.settings.source == Source::Sample {
                    self.sample_liked = !self.sample_liked;
                } else if self.settings.source == Source::Spotify {
                    let desired = !self.effective_hud_values(now).3.unwrap_or(false);
                    if self.spicetify_active {
                        if let Some(bridge) = &self.spicetify {
                            bridge.send_command(r#"{"op":"like"}"#);
                            self.liked_override = Some((desired, now));
                        }
                    } else if let (Some(connector), Some(tid)) = (
                        &self.spotify,
                        self.spotify_queue
                            .as_ref()
                            .and_then(|q| q.current_id.as_deref()),
                    ) {
                        connector.set_liked(tid, desired);
                        self.liked_override = Some((desired, now));
                    } else if cfg!(target_os = "macos") {
                        let _ = self.controls.try_send(Control::ToggleLike);
                        self.liked_override = Some((desired, now));
                    } else {
                        self.hud_note = Some((
                            "Link Spotify in Settings or Spicetify to save Liked Songs.".into(),
                            now,
                        ));
                    }
                } else if self.settings.source == Source::Music
                    || (self.settings.source == Source::System
                        && self
                            .track
                            .as_ref()
                            .is_some_and(|t| t.id.starts_with("music:")))
                {
                    let desired = !self.effective_hud_values(now).3.unwrap_or(false);
                    let _ = self.controls.try_send(Control::ToggleLike);
                    self.liked_override = Some((desired, now));
                } else {
                    self.hud_note = Some((
                        if cfg!(target_os = "macos") {
                            "Liked Songs sync works with Apple Music or Spotify.".into()
                        } else {
                            "Liked Songs sync is only available for Spotify on Windows.".into()
                        },
                        now,
                    ));
                }
            }
        }
        host::invalidate(self);
    }

    fn tick(&mut self, now: Instant) {
        if let Ok(state) = self.update_result.try_recv() {
            let restart = matches!(state, update::State::Restart);
            self.update = state;
            if restart {
                self.act(Action::Exit);
                return;
            }
        }
        if should_auto_check_update(self.update_checked_at, now, &self.update) {
            self.update_checked_at = now;
            self.update_result = update::check();
            if !matches!(self.update, update::State::Available(_)) {
                self.update = update::State::Checking;
            }
        }
        if self.settings.source == Source::Sample {
            if self.sample_art.is_none() {
                self.sample_art =
                    playback::Artwork::decode(include_bytes!("../assets/still-current.webp"))
                        .map(Arc::new);
            }
            if !self.requested.starts_with("sample:") {
                self.lyrics = Arc::new(timing::sample_lyrics());
            }
            self.requested = format!("sample:{}", self.sample_index);
            self.track = Some(Track {
                id: self.requested.clone(),
                row: Row {
                    title: SAMPLE[self.sample_index].into(),
                    artist: "Ultratone Sessions".into(),
                },
                album: "Low Light".into(),
                duration: 16.0,
                position: self.sample_clock,
                spotify: false,
                art: self.sample_art.clone(),
                canvas_url: None,
            });
            let time = self.sample_clock.at(now).rem_euclid(16.0);
            self.audio = if self.sample_clock.playing {
                Signal::sample(time as f32)
            } else {
                Signal::default()
            };
            return;
        }
        let mut fresh = self.playback.lock().unwrap().clone();
        self.spicetify_active = false;
        if self.settings.source == Source::Spotify {
            if let Some(track) = self
                .spicetify
                .as_ref()
                .and_then(|bridge| bridge.track(fresh.as_ref()))
            {
                self.spicetify_active = true;
                fresh = Some(track);
            }
        }
        let id = fresh.as_ref().map_or("", |track| track.id.as_str());
        if self.requested != id {
            if let Some(old) = &self.track {
                if old.position.at(now) > 0.8 {
                    self.history.retain(|row| row != &old.row);
                    self.history.insert(0, old.row.clone());
                    self.history.truncate(20);
                    if let Some(art) = &old.art {
                        self.history_art.retain(|thumb| thumb.row != old.row);
                        self.history_art.insert(
                            0,
                            playback::Thumbnail {
                                row: old.row.clone(),
                                image: Arc::new(image::imageops::thumbnail(&art.still, 72, 72)),
                            },
                        );
                        self.history_art.truncate(20);
                    }
                }
            }
            if let Some(current) = &fresh {
                self.history.retain(|row| row != &current.row);
            }
            self.requested = id.to_owned();
            self.lyrics = Arc::new(Lyrics::default());
            self.loading = fresh.is_some();
            self.retry_at = None;
            self.lookup_duration = fresh.as_ref().map_or(0., |t| t.duration);
            *self.requests.lock().unwrap() = fresh.clone();
        } else if let Some(track) = &fresh {
            if !playback::same_duration(track.duration, self.lookup_duration)
                || self.retry_at.is_some_and(|t| now >= t)
            {
                self.lookup_duration = track.duration;
                self.retry_at = None;
                self.loading = true;
                *self.requests.lock().unwrap() = Some(track.clone());
            }
        }
        self.track = fresh;
        for reply in self.results.try_iter() {
            if reply.id == self.requested
                && playback::same_duration(reply.duration, self.lookup_duration)
            {
                self.lyrics = reply.lyrics;
                self.retry_at = reply.retry.then(|| now + Duration::from_secs(60));
                self.loading = false;
            }
        }
        if now.duration_since(self.queue_at) > Duration::from_millis(550) {
            self.queue_at = now;
            self.queue_copy = self.queue.lock().unwrap().clone();
            if self.settings.source == Source::Spotify {
                self.spicetify_queue = self.spicetify.as_ref().and_then(spicetify::Bridge::queue);
                if let Some(connector) = &self.spotify {
                    (self.spotify_status, self.spotify_queue) = connector.read();
                }
            } else {
                self.spotify_status.clear();
                self.spotify_queue = None;
            }
        }
        let (signal, received) = *self.published.lock().unwrap();
        let signal = if now.duration_since(received) <= Duration::from_millis(250) {
            signal
        } else {
            Signal::default()
        };
        let dt = now.duration_since(self.last_frame).as_secs_f32();
        let step =
            |x: f32, y: f32| x + (y - x) * (1.0 - (-dt * if y > x { 24.0 } else { 8.0 }).exp());
        for (x, y) in self.audio.bins.iter_mut().zip(signal.bins) {
            *x = step(*x, y);
        }
        self.audio.bass = step(self.audio.bass, signal.bass);
        self.audio.treble = step(self.audio.treble, signal.treble);
        self.audio.activity = step(self.audio.activity, signal.activity);
    }

    fn render(&mut self) -> HostResult<()> {
        let now = Instant::now();
        self.tick(now);
        let (w, h, scale) = host::surface_metrics(self);
        if w == 0 || h == 0 {
            return Ok(());
        }
        let scale_milli = (scale * 1000.0).round() as u32;
        if self.canvas.is_none() || self.size != (w, h) || self.scale_milli != scale_milli {
            self.canvas = Some(host::create_painter(self, w, h, scale)?);
            self.size = (w, h);
            self.scale_milli = scale_milli;
        }
        let width = w as f32;
        let height = h as f32;
        let s = (width / 1400.0).min(height / 865.0);
        let frame_dt = now.duration_since(self.last_frame).as_secs_f32().min(0.10);
        if self.track.as_ref().is_some_and(|t| t.position.playing) {
            self.disc_angle = (self.disc_angle + 0.34 * frame_dt)
                .rem_euclid(std::f32::consts::TAU);
        }
        let edge_speed = if self.settings.template == scenes::TIMELINE {
            edge_arc_speed_bass(&self.audio)
        } else {
            edge_arc_speed(&self.audio)
        };
        self.edge_phase = (self.edge_phase + frame_dt * edge_speed).rem_euclid(1.0);
        self.last_frame = now;
        let time = self.track.as_ref().map_or(0.0, |track| {
            let pos = track.position.at(now).max(0.0);
            if self.settings.source == Source::Sample {
                pos.rem_euclid(16.0)
            } else if track.duration > 1.0 {
                pos.min(track.duration)
            } else {
                pos
            }
        });
        let sample = self.settings.source == Source::Sample;
        let sample_rows = if sample {
            (1..5)
                .map(|i| Row {
                    title: SAMPLE[(self.sample_index + i) % 5].into(),
                    artist: "Ultratone Sessions".into(),
                })
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let spotify = self.track.as_ref().is_some_and(|track| track.spotify);
        let bridge_queue = self
            .spicetify_queue
            .as_ref()
            .filter(|_| self.spicetify_active);
        let linked = bridge_queue
            .or(self.spotify_queue.as_ref())
            .filter(|queue| {
                self.settings.source == Source::Spotify
                    && self.track.as_ref().is_some_and(|track| {
                        spotify && queue.current.title.eq_ignore_ascii_case(&track.row.title)
                    })
            });
        let (rows, recently_played) = if sample {
            (&sample_rows[..], false)
        } else if let Some(queue) = linked {
            (&queue.rows[..], false)
        } else if spotify && !self.queue_copy.rows.is_empty() {
            (&self.queue_copy.rows[..], false)
        } else if !self.history.is_empty() {
            (&self.history[..], true)
        } else {
            (&[][..], false)
        };
        let queue_note = if linked.is_some() {
            "No upcoming tracks in Spotify"
        } else if spotify && self.queue_copy.exposed {
            "No upcoming tracks exposed"
        } else if spotify {
            if cfg!(target_os = "macos") {
                "Link Spotify or Spicetify in Settings for queue"
            } else {
                "Open the queue in Spotify for Windows"
            }
        } else {
            "Queue data depends on the player"
        };
        let motion = now.duration_since(self.start).as_secs_f32();
        self.hits.clear();
        let overlay_opacity = if self.drag.is_some() && !self.open {
            self.pointer = self.pointer.map(|(p, _)| (p, now));
            1.0
        } else {
            overlay_opacity(self.pointer, now)
        };
        self.seek_bar = None;
        self.volume_bar = None;
        self.seek_duration = 0.0;
        let video_source = self.video_source();
        let wallpaper_frame = self.wallpaper_video.frame(&video_source);
        let custom_image = (self.settings.wallpaper == Wallpaper::Custom)
            .then_some(self.custom_image.as_ref())
            .flatten();
        let linked_thumbs = linked.map_or(&[][..], |queue| queue.thumbnails.as_slice());
        let fetched_thumbs = if !sample && self.settings.template == 0 {
            self.queue_art.covers(
                rows.iter()
                    .take(record::VISIBLE_QUEUE_ROWS)
                    .filter(|row| {
                        !self
                            .history_art
                            .iter()
                            .chain(linked_thumbs)
                            .any(|thumb| thumb.row == **row)
                    }),
            )
        } else {
            self.queue_art.covers(std::iter::empty())
        };
        let queue_thumbnails: &[playback::Thumbnail] = if linked_thumbs.is_empty() {
            fetched_thumbs.as_slice()
        } else if fetched_thumbs.is_empty() {
            linked_thumbs
        } else {
            self.queue_thumbnails.clear();
            self.queue_thumbnails
                .extend(linked_thumbs.iter().map(|thumb| playback::Thumbnail {
                    row: thumb.row.clone(),
                    image: thumb.image.clone(),
                }));
            self.queue_thumbnails
                .extend(fetched_thumbs.iter().map(|thumb| playback::Thumbnail {
                    row: thumb.row.clone(),
                    image: thumb.image.clone(),
                }));
            &self.queue_thumbnails
        };
        let hud_snapshot = (overlay_opacity > 0.0 && !self.open)
            .then(|| {
                let track = self.track.as_ref()?;
                let (shuffle, repeat, volume, liked) = self.effective_hud_values(now);
                let like_supported = match self.settings.source {
                    Source::Sample => true,
                    Source::Spotify => {
                        self.spicetify_active
                            || self
                                .spotify_queue
                                .as_ref()
                                .and_then(|q| q.current_id.as_ref())
                                .is_some()
                            || self.spotify.is_some()
                            || cfg!(target_os = "macos")
                    }
                    Source::Music => cfg!(target_os = "macos"),
                    Source::System => {
                        cfg!(target_os = "macos")
                            && self
                                .track
                                .as_ref()
                                .is_some_and(|t| t.id.starts_with("music:"))
                    }
                    _ => false,
                };
                let note = self
                    .hud_note
                    .as_ref()
                    .filter(|(_, ts)| now.saturating_duration_since(*ts) < Duration::from_secs(3))
                    .map(|(msg, _)| msg.clone());
                Some((
                    track.duration,
                    track.position.playing,
                    shuffle,
                    repeat,
                    volume,
                    liked,
                    like_supported,
                    note,
                ))
            })
            .flatten();
        let canvas = self.canvas.as_mut().unwrap();
        let f = Frame {
            width,
            height,
            time,
            motion,
            disc_angle: self.disc_angle,
            edge_phase: self.edge_phase,
            signal: self.audio,
            track: self.track.as_ref(),
            lyrics: &self.lyrics,
            queued: rows,
            queue_note,
            recently_played,
            overlay_opacity: if self.open { 0.0 } else { overlay_opacity },
            always_show_queue: self.settings.always_show_queue,
            loading: self.loading,
            offline: self.retry_at.is_some(),
            thumbnails: &self.history_art,
            queue_thumbnails,
            wallpaper: self.settings.wallpaper,
            wallpaper_frame: wallpaper_frame.as_ref(),
            custom_image,
        };
        canvas.begin([0.022, 0.018, 0.035]);
        scenes::draw(canvas, &f, self.settings.template);
        if self.open {
            let mut status = if sample {
                String::new()
            } else {
                self.capture_status.lock().unwrap().clone()
            };
            if self.spicetify_active {
                status = "Receiving playback data from Spicetify.".into();
            } else if self.settings.source == Source::Spotify && !self.spotify_status.is_empty() {
                status.clone_from(&self.spotify_status);
            }
            draw_settings(
                canvas,
                &mut self.hits,
                &self.settings,
                width,
                height,
                &status,
                self.wallpaper_error.as_deref(),
                &self.update,
                motion,
            );
        } else {
            if overlay_opacity > 0.0 {
                let button = rect(width - 129.0 * s, 19.0 * s, 109.0 * s, 37.0 * s);
                let update_ready = matches!(self.update, update::State::Available(_));
                let pad = if update_ready { 20.0 * s } else { 4.0 * s };
                canvas.opacity_group(
                    rect(
                        button.left - pad,
                        (button.top - pad).max(0.0),
                        109.0 * s + pad * 2.0,
                        37.0 * s + pad * 2.0,
                    ),
                    overlay_opacity,
                    |canvas| {
                        if update_ready {
                            flash_chip(canvas, button, "Settings", s, update_flash_pulse(motion));
                        } else {
                            chip(canvas, button, "Settings", s, 0.0);
                        }
                    },
                );
                self.hits.push((button, Action::Settings));
                let credits = &self.lyrics.credits;
                if !credits.is_empty() {
                    let x = width - 306.0 * s;
                    let panel_height = (credits.len() as f32 * 23.0 + 10.0) * s;
                    let y = height - panel_height - 96.0 * s;
                    canvas.opacity_group(
                        rect(x - 10.0 * s, y - 2.0 * s, 297.0 * s, panel_height + 4.0 * s),
                        overlay_opacity,
                        |canvas| {
                            canvas.rounded(
                                rect(x - 9.0 * s, y, 295.0 * s, panel_height),
                                6.0 * s,
                                [0.03, 0.02, 0.05],
                                0.85,
                            );
                            for (index, credit) in credits.iter().enumerate() {
                                let bounds =
                                    rect(x, y + (5.0 + index as f32 * 23.0) * s, 276.0 * s, 23.0 * s);
                                canvas.ellipsized(
                                    &credit.label,
                                    if index == 0 { Font::Bold } else { Font::Sans },
                                    11.5 * s,
                                    bounds.left,
                                    bounds.top + 11.5 * s,
                                    276.0 * s,
                                    WHITE,
                                    0.91,
                                );
                            }
                        },
                    );
                    for (index, credit) in credits.iter().enumerate() {
                        if credit.url.is_some() {
                            let bounds =
                                rect(x, y + (5.0 + index as f32 * 23.0) * s, 276.0 * s, 23.0 * s);
                            self.hits.push((bounds, Action::Credit(index)));
                        }
                    }
                }
                if let Some((
                    duration,
                    playing,
                    shuffle,
                    repeat,
                    volume,
                    liked,
                    like_supported,
                    note,
                )) = &hud_snapshot
                {
                    let hud = HudState {
                        template: self.settings.template,
                        elapsed: time,
                        duration: *duration,
                        playing: *playing,
                        shuffle: *shuffle,
                        repeat: *repeat,
                        volume: *volume,
                        liked: *liked,
                        like_supported: *like_supported,
                        opacity: overlay_opacity,
                        note: note.as_deref(),
                    };
                    let (mut hud_hits, seek_bar, volume_bar) =
                        draw_player_hud(canvas, width, height, &hud);
                    self.hits.append(&mut hud_hits);
                    self.seek_bar = seek_bar;
                    self.seek_duration = *duration;
                    self.volume_bar = volume_bar;
                }
            }
            if self.settings.template == 0 && (overlay_opacity > 0.0 || self.settings.always_show_queue) {
                for (bounds, control) in record::playback_buttons(width, height)
                    .into_iter()
                    .zip([Control::Previous, Control::Next])
                {
                    self.hits.push((bounds, Action::Transport(control)));
                }
            }
        }
        if let Err(error) = canvas.end() {
            self.canvas = None;
            return Err(error);
        }
        if let Some(report) = &mut self.frame_report {
            let completed = Instant::now();
            let tag = (self.settings.template, canvas.hardware);
            if self.focused && !self.open {
                if let Some((t, gpu, previous)) = self.report_previous {
                    if (t, gpu) == tag {
                        let _ = writeln!(
                            report,
                            "{},{},{}",
                            t + 1,
                            gpu,
                            completed.duration_since(previous).as_micros()
                        );
                    }
                }
                self.report_previous = Some((tag.0, tag.1, completed));
            } else {
                self.report_previous = None;
            }
        }
        host::present(self, self.canvas.as_ref().unwrap(), scale);
        Ok(())
    }
}

const SAMPLE: [&str; 5] = [
    "Still Current",
    "Glass Signal",
    "Under the Ice",
    "Quiet Harbor",
    "Blue Interval",
];

fn update_flash_pulse(motion: f32) -> f32 {
    (0.5 - 0.5 * (motion * 5.2).cos()).powf(0.8)
}

fn flash_chip(p: &mut Painter, r: Rect, text: &str, s: f32, pulse: f32) {
    let pulse = pulse.clamp(0.0, 1.0);
    let cx = (r.left + r.right) * 0.5;
    let cy = (r.top + r.bottom) * 0.5;
    let rw = r.right - r.left;
    let rh = r.bottom - r.top;
    p.glow(
        cx,
        cy,
        rw * (0.64 + 0.14 * pulse),
        rh * (0.95 + 0.35 * pulse),
        TITLE_COLOR,
        0.14 + 0.36 * pulse,
    );
    p.rounded(
        r,
        7.0 * s,
        blend([0.165, 0.075, 0.095], [0.49, 0.18, 0.16], pulse),
        0.98,
    );
    p.outline(
        r,
        7.0 * s,
        blend(TITLE_COLOR, WHITE, 0.55 * pulse),
        0.64 + 0.36 * pulse,
    );
    p.center(
        text,
        Font::Bold,
        15.0 * s,
        cx,
        cy,
        blend(TITLE_COLOR, WHITE, 0.45 + 0.55 * pulse),
        1.0,
    );
}

fn chip(p: &mut Painter, r: Rect, text: &str, s: f32, selected: f32) {
    p.rounded(r, 7.0 * s, [0.065, 0.056, 0.080], 0.97);
    p.outline(
        r,
        7.0 * s,
        if selected > 0.0 { TITLE_COLOR } else { MUTE },
        0.33 + selected * 0.50,
    );
    p.center(
        text,
        Font::Bold,
        15.0 * s,
        (r.left + r.right) * 0.5,
        (r.top + r.bottom) * 0.5,
        if selected > 0.0 { TITLE_COLOR } else { WHITE },
        1.0,
    );
}

struct HudState<'a> {
    template: usize,
    elapsed: f64,
    duration: f64,
    playing: bool,
    shuffle: bool,
    repeat: RepeatMode,
    volume: Option<f32>,
    liked: Option<bool>,
    like_supported: bool,
    opacity: f32,
    note: Option<&'a str>,
}

fn format_clock(secs: f64) -> String {
    let total = if secs.is_finite() && secs >= 0.0 {
        secs.floor() as u64
    } else {
        0
    };
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn draw_heart_icon(
    p: &Painter,
    cx: f32,
    cy: f32,
    s: f32,
    filled: bool,
    supported: bool,
) {
    let pts = [
        (cx, cy - 2.6 * s),
        (cx - 2.6 * s, cy - 5.6 * s),
        (cx - 6.0 * s, cy - 5.0 * s),
        (cx - 7.0 * s, cy - 1.6 * s),
        (cx - 5.2 * s, cy + 2.0 * s),
        (cx, cy + 6.4 * s),
        (cx + 5.2 * s, cy + 2.0 * s),
        (cx + 7.0 * s, cy - 1.6 * s),
        (cx + 6.0 * s, cy - 5.0 * s),
        (cx + 2.6 * s, cy - 5.6 * s),
    ];
    if filled {
        p.poly(&pts, [0.99, 0.36, 0.45], 0.96);
    } else {
        p.stroke_poly(
            &pts,
            1.65 * s,
            WHITE,
            if supported { 0.80 } else { 0.36 },
            true,
        );
    }
}

fn draw_shuffle_icon(p: &Painter, cx: f32, cy: f32, s: f32, active: bool) {
    let col = if active { TITLE_COLOR } else { WHITE };
    let al = if active { 0.96 } else { 0.66 };
    p.stroke_poly(
        &[
            (cx - 7.0 * s, cy - 4.0 * s),
            (cx - 2.5 * s, cy - 4.0 * s),
            (cx + 2.5 * s, cy + 4.0 * s),
            (cx + 6.8 * s, cy + 4.0 * s),
        ],
        1.6 * s,
        col,
        al,
        false,
    );
    p.stroke_poly(
        &[
            (cx - 7.0 * s, cy + 4.0 * s),
            (cx - 2.5 * s, cy + 4.0 * s),
            (cx + 2.5 * s, cy - 4.0 * s),
            (cx + 6.8 * s, cy - 4.0 * s),
        ],
        1.6 * s,
        col,
        al,
        false,
    );
    for ay in [cy - 4.0 * s, cy + 4.0 * s] {
        p.poly(
            &[
                (cx + 4.4 * s, ay - 2.3 * s),
                (cx + 7.6 * s, ay),
                (cx + 4.4 * s, ay + 2.3 * s),
            ],
            col,
            al,
        );
    }
    if active {
        p.circle(cx, cy + 8.5 * s, 1.6 * s, TITLE_COLOR, 0.96);
    }
}

fn draw_repeat_icon(p: &mut Painter, cx: f32, cy: f32, s: f32, mode: RepeatMode) {
    let active = mode != RepeatMode::Off;
    let col = if active { TITLE_COLOR } else { WHITE };
    let al = if active { 0.96 } else { 0.66 };
    p.stroke_poly(
        &[
            (cx - 6.5 * s, cy + 0.5 * s),
            (cx - 6.5 * s, cy - 4.0 * s),
            (cx + 5.8 * s, cy - 4.0 * s),
        ],
        1.6 * s,
        col,
        al,
        false,
    );
    p.poly(
        &[
            (cx + 3.6 * s, cy - 6.3 * s),
            (cx + 7.2 * s, cy - 4.0 * s),
            (cx + 3.6 * s, cy - 1.7 * s),
        ],
        col,
        al,
    );
    p.stroke_poly(
        &[
            (cx + 6.5 * s, cy - 0.5 * s),
            (cx + 6.5 * s, cy + 4.0 * s),
            (cx - 5.8 * s, cy + 4.0 * s),
        ],
        1.6 * s,
        col,
        al,
        false,
    );
    p.poly(
        &[
            (cx - 3.6 * s, cy + 1.7 * s),
            (cx - 7.2 * s, cy + 4.0 * s),
            (cx - 3.6 * s, cy + 6.3 * s),
        ],
        col,
        al,
    );
    if mode == RepeatMode::One {
        p.center("1", Font::Bold, 9.0 * s, cx, cy, col, 0.98);
    }
    if active {
        p.circle(cx, cy + 8.5 * s, 1.6 * s, TITLE_COLOR, 0.96);
    }
}

fn draw_speaker_icon(p: &Painter, cx: f32, cy: f32, s: f32, volume: f32) {
    let al = if volume > 0.01 { 0.86 } else { 0.45 };
    p.poly(
        &[
            (cx - 6.2 * s, cy - 2.6 * s),
            (cx - 2.6 * s, cy - 2.6 * s),
            (cx + 1.4 * s, cy - 5.6 * s),
            (cx + 1.4 * s, cy + 5.6 * s),
            (cx - 2.6 * s, cy + 2.6 * s),
            (cx - 6.2 * s, cy + 2.6 * s),
        ],
        WHITE,
        al,
    );
    if volume > 0.02 {
        p.stroke_poly(
            &[
                (cx + 3.6 * s, cy - 2.6 * s),
                (cx + 4.8 * s, cy),
                (cx + 3.6 * s, cy + 2.6 * s),
            ],
            1.4 * s,
            WHITE,
            0.78,
            false,
        );
        if volume > 0.45 {
            p.stroke_poly(
                &[
                    (cx + 5.8 * s, cy - 4.6 * s),
                    (cx + 7.5 * s, cy),
                    (cx + 5.8 * s, cy + 4.6 * s),
                ],
                1.4 * s,
                WHITE,
                0.78,
                false,
            );
        }
    } else {
        p.line(
            cx + 3.2 * s,
            cy - 3.2 * s,
            cx + 7.4 * s,
            cy + 3.2 * s,
            1.5 * s,
            TITLE_COLOR,
            0.88,
        );
    }
}

fn draw_player_hud(
    p: &mut Painter,
    w: f32,
    h: f32,
    state: &HudState<'_>,
) -> (Vec<(Rect, Action)>, Option<Rect>, Option<Rect>) {
    if state.opacity <= 0.01 {
        return (Vec::new(), None, None);
    }
    let s = (w / 1400.0).min(h / 865.0);
    let mut hits = Vec::with_capacity(8);

    let (pill_left, pill_w) = if state.template == scenes::RECORD {
        let left_bound = 468.0 * s;
        let right_bound = w - 24.0 * s;
        let avail = (right_bound - left_bound).max(320.0 * s);
        let pw = avail.min(640.0 * s);
        (left_bound + (avail - pw) * 0.5, pw)
    } else {
        let pw = (w - 64.0 * s).max(340.0 * s).min(780.0 * s);
        ((w - pw) * 0.5, pw)
    };
    let pill_h = 70.0 * s;
    let pill_y = h - pill_h - 18.0 * s;
    let pill = rect(pill_left, pill_y, pill_w, pill_h);
    let row1_y = pill_y + 23.0 * s;
    let row2_y = pill_y + 52.0 * s;

    let vol_track_w = (96.0 * s).min(pill_w * 0.22);
    let vol_right = pill_left + pill_w - 18.0 * s;
    let vol_left = vol_right - vol_track_w;
    let vol_track = rect(vol_left, row1_y - 2.0 * s, vol_track_w, 4.0 * s);
    let vol_hit = rect(
        vol_left - 6.0 * s,
        row1_y - 11.0 * s,
        vol_track_w + 12.0 * s,
        22.0 * s,
    );

    let seek_left = pill_left + 60.0 * s;
    let seek_right = pill_left + pill_w - 60.0 * s;
    let seek_w = (seek_right - seek_left).max(60.0 * s);
    let seek_track = rect(seek_left, row2_y - 2.2 * s, seek_w, 4.4 * s);
    let seek_hit = rect(
        seek_left - 4.0 * s,
        row2_y - 10.0 * s,
        seek_w + 8.0 * s,
        20.0 * s,
    );

    let btn_box = |cx: f32, cy: f32| rect(cx - 16.0 * s, cy - 15.0 * s, 32.0 * s, 30.0 * s);
    let like_cx = pill_left + 30.0 * s;
    let include_transport = state.template != scenes::RECORD;

    let mut transport_hits: Vec<(Rect, Action)> = Vec::with_capacity(6);
    transport_hits.push((btn_box(like_cx, row1_y), Action::Like));

    let (shuffle_cx, prev_cx, play_cx, next_cx, repeat_cx) = if include_transport {
        let mid = pill_left + pill_w * 0.44;
        (
            mid - 74.0 * s,
            Some(mid - 39.0 * s),
            Some(mid),
            Some(mid + 39.0 * s),
            mid + 74.0 * s,
        )
    } else {
        (pill_left + 72.0 * s, None, None, None, pill_left + 114.0 * s)
    };
    transport_hits.push((btn_box(shuffle_cx, row1_y), Action::Shuffle));
    if let (Some(pcx), Some(tcx), Some(ncx)) = (prev_cx, play_cx, next_cx) {
        transport_hits.push((btn_box(pcx, row1_y), Action::Transport(Control::Previous)));
        transport_hits.push((
            rect(tcx - 18.0 * s, row1_y - 17.0 * s, 36.0 * s, 34.0 * s),
            Action::Transport(Control::Toggle),
        ));
        transport_hits.push((btn_box(ncx, row1_y), Action::Transport(Control::Next)));
    }
    transport_hits.push((btn_box(repeat_cx, row1_y), Action::Repeat));

    let group_top = if state.note.is_some() {
        pill_y - 26.0 * s
    } else {
        pill_y - 4.0 * s
    };
    let group_area = rect(
        pill_left - 4.0 * s,
        group_top,
        pill_w + 8.0 * s,
        (pill_y + pill_h + 4.0 * s) - group_top,
    );
    let vol_val = state.volume.unwrap_or(0.75).clamp(0.0, 1.0);
    let progress = if state.duration > 0.25 {
        (state.elapsed / state.duration).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };

    p.opacity_group(group_area, state.opacity, |p| {
        if let Some(msg) = state.note {
            p.center(
                msg,
                Font::Sans,
                12.0 * s,
                pill_left + pill_w * 0.5,
                pill_y - 14.0 * s,
                WHITE,
                0.88,
            );
        }
        p.rounded(pill, 14.0 * s, [0.036, 0.026, 0.056], 0.86);
        p.outline(pill, 14.0 * s, WHITE, 0.14);

        draw_heart_icon(
            p,
            like_cx,
            row1_y,
            s,
            state.liked == Some(true),
            state.like_supported,
        );
        draw_shuffle_icon(p, shuffle_cx, row1_y, s, state.shuffle);
        draw_repeat_icon(p, repeat_cx, row1_y, s, state.repeat);

        if let (Some(pcx), Some(tcx), Some(ncx)) = (prev_cx, play_cx, next_cx) {
            // Previous icon
            p.line(pcx - 5.5 * s, row1_y - 5.0 * s, pcx - 5.5 * s, row1_y + 5.0 * s, 2.0 * s, WHITE, 0.88);
            p.poly(
                &[
                    (pcx + 5.0 * s, row1_y - 5.2 * s),
                    (pcx - 4.2 * s, row1_y),
                    (pcx + 5.0 * s, row1_y + 5.2 * s),
                ],
                WHITE,
                0.88,
            );

            // Play/Pause circular pill button
            p.circle(tcx, row1_y, 14.5 * s, WHITE, 0.14);
            p.ring(tcx, row1_y, 14.5 * s, 1.2 * s, WHITE, 0.42);
            if state.playing {
                p.rounded(rect(tcx - 4.4 * s, row1_y - 5.2 * s, 3.0 * s, 10.4 * s), 1.0 * s, WHITE, 0.96);
                p.rounded(rect(tcx + 1.4 * s, row1_y - 5.2 * s, 3.0 * s, 10.4 * s), 1.0 * s, WHITE, 0.96);
            } else {
                p.poly(
                    &[
                        (tcx - 3.6 * s, row1_y - 5.8 * s),
                        (tcx + 6.4 * s, row1_y),
                        (tcx - 3.6 * s, row1_y + 5.8 * s),
                    ],
                    WHITE,
                    0.96,
                );
            }

            // Next icon
            p.poly(
                &[
                    (ncx - 5.0 * s, row1_y - 5.2 * s),
                    (ncx + 4.2 * s, row1_y),
                    (ncx - 5.0 * s, row1_y + 5.2 * s),
                ],
                WHITE,
                0.88,
            );
            p.line(ncx + 5.5 * s, row1_y - 5.0 * s, ncx + 5.5 * s, row1_y + 5.0 * s, 2.0 * s, WHITE, 0.88);
        }

        // Volume speaker + slider
        draw_speaker_icon(p, vol_left - 18.0 * s, row1_y, s, vol_val);
        p.rounded(vol_track, 2.0 * s, WHITE, 0.18);
        let vol_fill_w = (vol_track_w * vol_val).max(2.0 * s);
        let fill_col = if state.volume.is_some() { TITLE_COLOR } else { MUTE };
        p.rounded(rect(vol_left, vol_track.top, vol_fill_w, 4.0 * s), 2.0 * s, fill_col, 0.94);
        p.circle(vol_left + vol_track_w * vol_val, row1_y, 5.0 * s, WHITE, 0.96);

        // Duration seek bar + timestamps
        let elapsed_s = format_clock(state.elapsed);
        let total_s = if state.duration > 0.25 {
            format_clock(state.duration)
        } else {
            "--:--".into()
        };
        p.center(&elapsed_s, Font::Mono, 11.0 * s, pill_left + 32.0 * s, row2_y, MUTE, 0.92);
        p.center(&total_s, Font::Mono, 11.0 * s, pill_left + pill_w - 32.0 * s, row2_y, MUTE, 0.92);
        p.rounded(seek_track, 2.2 * s, WHITE, 0.18);
        let seek_fill_w = (seek_w * progress).max(if state.duration > 0.25 { 2.0 * s } else { 0.0 });
        if seek_fill_w > 0.5 {
            p.rounded(rect(seek_left, seek_track.top, seek_fill_w, 4.4 * s), 2.2 * s, WHITE, 0.94);
            let knob_x = seek_left + seek_w * progress;
            p.glow(knob_x, row2_y, 10.0 * s, 10.0 * s, WHITE, 0.30);
            p.circle(knob_x, row2_y, 5.2 * s, WHITE, 0.98);
        }
    });

    hits.extend(transport_hits);
    (
        hits,
        (state.duration > 0.25).then_some(seek_hit),
        Some(vol_hit),
    )
}

fn option_card(
    p: &mut Painter,
    bounds: Rect,
    index: usize,
    title: &str,
    desc: &str,
    s: f32,
    active: bool,
) {
    let box_x = bounds.left;
    let y = bounds.top;
    let height = bounds.bottom - bounds.top;
    p.rounded(
        bounds,
        8.0 * s,
        if active {
            [0.160, 0.079, 0.095]
        } else {
            [0.085, 0.068, 0.103]
        },
        1.0,
    );
    p.outline(
        bounds,
        8.0 * s,
        if active { TITLE_COLOR } else { MUTE },
        if active { 0.88 } else { 0.20 },
    );
    p.text(
        &format!("{:02}", index + 1),
        Font::Mono,
        16.0 * s,
        box_x + 15.0 * s,
        y + height * 0.49,
        TITLE_COLOR,
        if active { 1.0 } else { 0.77 },
    );
    p.text(
        title,
        Font::Bold,
        20.0 * s,
        box_x + 58.0 * s,
        y + height * 0.32,
        WHITE,
        1.0,
    );
    p.capped(
        desc,
        Font::Sans,
        14.0 * s,
        box_x + 58.0 * s,
        y + height * 0.71,
        (bounds.right - box_x - 74.0 * s).max(40.0 * s),
        MUTE,
        0.96,
    );
}

fn draw_settings(
    p: &mut Painter,
    hits: &mut Vec<(Rect, Action)>,
    settings: &Settings,
    w: f32,
    h: f32,
    status: &str,
    wallpaper_error: Option<&str>,
    update: &update::State,
    motion: f32,
) {
    let s = (w / 1400.0).min(h / 865.0);
    let left = w * 0.5 - 510.0 * s;
    let top = h * 0.5 - 356.0 * s;
    p.fill(rect(0.0, 0.0, w, h), [0.025, 0.020, 0.038], 0.85);
    p.rounded(
        rect(left, top, 1020.0 * s, 712.0 * s),
        17.0 * s,
        [0.062, 0.048, 0.072],
        0.98,
    );
    p.outline(
        rect(left, top, 1020.0 * s, 712.0 * s),
        17.0 * s,
        TITLE_COLOR,
        0.43,
    );
    let x = left + 38.0 * s;
    p.brand(rect(x, top + 26.0 * s, 54.0 * s, 54.0 * s));
    p.text(
        "ULTRATONE",
        Font::Heavy,
        39.0 * s,
        x + 68.0 * s,
        top + 53.0 * s,
        [1.0, 0.94, 0.81],
        1.0,
    );
    let resume = rect(left + 832.0 * s, top + 33.0 * s, 150.0 * s, 42.0 * s);
    chip(p, resume, "Back to scene", s, 0.0);
    hits.push((resume, Action::Resume));
    let exit = rect(left + 730.0 * s, top + 33.0 * s, 90.0 * s, 42.0 * s);
    chip(p, exit, "Exit", s, 0.0);
    hits.push((exit, Action::Exit));
    p.text(
        "TEMPLATE",
        Font::Mono,
        15.0 * s,
        x,
        top + 111.0 * s,
        TITLE_COLOR,
        1.0,
    );
    for (i, &(template, title, desc)) in TEMPLATES.iter().enumerate() {
        let bounds = rect(x + i as f32 * 319.0 * s, top + 136.0 * s, 305.0 * s, 66.0 * s);
        option_card(p, bounds, i, title, desc, s, settings.template == template);
        hits.push((bounds, Action::Template(template)));
    }
    p.text(
        "BACKDROP / WALLPAPER",
        Font::Mono,
        15.0 * s,
        x,
        top + 228.0 * s,
        TITLE_COLOR,
        1.0,
    );
    for (i, wallpaper) in Wallpaper::PRESETS.into_iter().enumerate() {
        let bounds = rect(x + i as f32 * 319.0 * s, top + 253.0 * s, 305.0 * s, 58.0 * s);
        option_card(
            p,
            bounds,
            i,
            wallpaper.label(),
            wallpaper.description(),
            s,
            settings.wallpaper == wallpaper,
        );
        hits.push((bounds, Action::Wallpaper(wallpaper)));
    }
    let custom_bounds = rect(x, top + 323.0 * s, 768.0 * s, 58.0 * s);
    let custom_desc = if let Some(err) = wallpaper_error {
        err.to_owned()
    } else if let Some(custom) = &settings.custom_wallpaper {
        custom.summary()
    } else {
        Wallpaper::Custom.description().to_owned()
    };
    option_card(
        p,
        custom_bounds,
        3,
        Wallpaper::Custom.label(),
        &custom_desc,
        s,
        settings.wallpaper == Wallpaper::Custom,
    );
    hits.push((custom_bounds, Action::Wallpaper(Wallpaper::Custom)));
    let browse = rect(x + 782.0 * s, top + 323.0 * s, 160.0 * s, 58.0 * s);
    chip(
        p,
        browse,
        if settings.custom_wallpaper.is_some() {
            "Change…"
        } else {
            "Browse…"
        },
        s,
        f32::from(settings.wallpaper == Wallpaper::Custom && settings.custom_wallpaper.is_none()),
    );
    hits.push((browse, Action::PickWallpaper));

    p.text(
        "AUDIO SOURCE",
        Font::Mono,
        15.0 * s,
        x,
        top + 407.0 * s,
        TITLE_COLOR,
        1.0,
    );
    for (i, source) in Source::ALL.into_iter().enumerate() {
        let bounds = rect(
            x + i as f32 * 158.0 * s,
            top + 432.0 * s,
            152.0 * s,
            45.0 * s,
        );
        chip(
            p,
            bounds,
            source.label(),
            s,
            f32::from(source == settings.source),
        );
        hits.push((bounds, Action::Source(source)));
    }
    let message = if !status.is_empty() {
        status
    } else if settings.source == Source::Sample {
        "Built-in art, spectrum and timed lyrics for testing."
    } else if matches!(
        settings.source,
        Source::Chrome | Source::Edge | Source::Firefox
    ) {
        "Captures this browser's audio, including YouTube."
    } else {
        "Play music in the selected app."
    };
    p.capped(
        message,
        Font::Sans,
        14.0 * s,
        x,
        top + 501.0 * s,
        940.0 * s,
        MUTE,
        0.90,
    );
    p.line(
        x,
        top + 528.0 * s,
        left + 982.0 * s,
        top + 528.0 * s,
        1.0,
        MUTE,
        0.23,
    );
    p.text(
        "Keep mini disc & queue",
        Font::Bold,
        20.0 * s,
        x,
        top + 563.0 * s,
        WHITE,
        1.0,
    );
    p.text(
        "Pin the small Record disc and queue card instead of fading with the HUD.",
        Font::Sans,
        14.0 * s,
        x,
        top + 594.0 * s,
        MUTE,
        0.92,
    );
    let pin = rect(left + 882.0 * s, top + 549.0 * s, 100.0 * s, 48.0 * s);
    chip(
        p,
        pin,
        if settings.always_show_queue { "On" } else { "Off" },
        s,
        f32::from(settings.always_show_queue),
    );
    hits.push((pin, Action::QueuePin));
    p.text(
        "Hardware acceleration",
        Font::Bold,
        20.0 * s,
        x,
        top + 635.0 * s,
        WHITE,
        1.0,
    );
    let description = if cfg!(target_os = "macos") {
        if p.hardware {
            "CoreGraphics Retina rendering is active."
        } else {
            "Software backing rendering is active."
        }
    } else if p.hardware {
        "Direct2D GPU rendering is active."
    } else if settings.hardware {
        "GPU target unavailable. Using Direct2D software rendering."
    } else {
        "Direct2D software rendering is active."
    };
    p.text(
        description,
        Font::Sans,
        14.0 * s,
        x,
        top + 667.0 * s,
        MUTE,
        0.92,
    );
    let gpu = rect(left + 882.0 * s, top + 622.0 * s, 100.0 * s, 48.0 * s);
    chip(
        p,
        gpu,
        if settings.hardware { "On" } else { "Off" },
        s,
        f32::from(settings.hardware),
    );
    hits.push((gpu, Action::Hardware));
    let button = rect(left + 666.0 * s, top + 622.0 * s, 186.0 * s, 48.0 * s);
    if matches!(update, update::State::Available(_)) {
        flash_chip(p, button, update.label(), s, update_flash_pulse(motion));
    } else {
        chip(p, button, update.label(), s, 0.0);
    }
    p.capped(
        &update.status(),
        Font::Sans,
        12.0 * s,
        left + 620.0 * s,
        top + 686.0 * s,
        362.0 * s,
        MUTE,
        0.90,
    );
    if !update.busy() {
        hits.push((button, Action::Update));
    }
}

#[cfg(windows)]
unsafe fn pick_wallpaper_dialog(
    window: windows::Win32::Foundation::HWND,
    taskbar: Option<&windows::Win32::UI::Shell::ITaskbarList2>,
) -> Option<PathBuf> {
    use windows::{
        core::{w, Result},
        Win32::{
            Graphics::Gdi::InvalidateRect,
            System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER},
            UI::{
                Shell::{
                    Common::COMDLG_FILTERSPEC, FileOpenDialog, IFileOpenDialog, IShellItem,
                    FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, SIGDN_FILESYSPATH,
                },
                WindowsAndMessaging::{
                    SetForegroundWindow, SetWindowPos, HWND_NOTOPMOST, HWND_TOPMOST,
                    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
                },
            },
        },
    };
    if let Some(tb) = taskbar {
        let _ = tb.MarkFullscreenWindow(window, false);
    }
    let _ = SetWindowPos(
        window,
        Some(HWND_NOTOPMOST),
        0,
        0,
        0,
        0,
        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
    );
    let picked = (|| -> Result<PathBuf> {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let opts = dialog.GetOptions()?;
        dialog.SetOptions(opts | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR)?;
        dialog.SetTitle(w!("Choose custom wallpaper"))?;
        let filters = [
            COMDLG_FILTERSPEC {
                pszName: w!("Pictures & Videos"),
                pszSpec: w!(
                    "*.png;*.jpg;*.jpeg;*.webp;*.gif;*.mp4;*.m4v;*.mov;*.wmv;*.mkv;*.webm;*.avi"
                ),
            },
            COMDLG_FILTERSPEC {
                pszName: w!("Pictures"),
                pszSpec: w!("*.png;*.jpg;*.jpeg;*.webp;*.gif"),
            },
            COMDLG_FILTERSPEC {
                pszName: w!("Videos"),
                pszSpec: w!("*.mp4;*.m4v;*.mov;*.wmv;*.mkv;*.webm;*.avi;*.gif"),
            },
            COMDLG_FILTERSPEC {
                pszName: w!("All Files"),
                pszSpec: w!("*.*"),
            },
        ];
        dialog.SetFileTypes(&filters)?;
        dialog.SetFileTypeIndex(1)?;
        dialog.Show(Some(window))?;
        let item: IShellItem = dialog.GetResult()?;
        let wide = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = wide.to_string()?;
        CoTaskMemFree(Some(wide.0.cast()));
        Ok(PathBuf::from(path))
    })()
    .ok();
    if let Some(tb) = taskbar {
        let _ = tb.MarkFullscreenWindow(window, true);
    }
    let _ = SetWindowPos(
        window,
        Some(HWND_TOPMOST),
        0,
        0,
        0,
        0,
        SWP_NOMOVE | SWP_NOSIZE,
    );
    let _ = SetForegroundWindow(window);
    let _ = InvalidateRect(Some(window), None, false);
    picked
}

fn import_custom_wallpaper(
    wallpapers_dir: &Path,
    source: &Path,
) -> std::result::Result<(CustomWallpaper, Option<Arc<RgbaImage>>), String> {
    static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

    let meta = fs::metadata(source).map_err(|_| "Could not read that wallpaper file.".to_owned())?;
    if meta.len() == 0 {
        return Err("The selected wallpaper file is empty.".into());
    }
    let ext = wallpaper::extension_lower(source);
    let name = source
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Custom wallpaper")
        .to_owned();

    let (kind, decoded_image) = if ext == "gif" {
        if meta.len() > wallpaper::MAX_CUSTOM_IMAGE_BYTES {
            return Err("Choose a GIF smaller than 64 MB.".into());
        }
        if wallpaper_video::is_animated_gif(source)? {
            (CustomKind::Video, None)
        } else {
            (
                CustomKind::Image,
                Some(Arc::new(wallpaper::load_custom_image(source)?)),
            )
        }
    } else if wallpaper::is_image_ext(&ext) {
        (
            CustomKind::Image,
            Some(Arc::new(wallpaper::load_custom_image(source)?)),
        )
    } else if wallpaper::is_video_ext(&ext) {
        if meta.len() > wallpaper::MAX_CUSTOM_VIDEO_BYTES {
            return Err("Choose a video smaller than 512 MB.".into());
        }
        wallpaper_video::probe_video(source)?;
        (CustomKind::Video, None)
    } else if let Ok(img) = wallpaper::load_custom_image(source) {
        (CustomKind::Image, Some(Arc::new(img)))
    } else {
        if meta.len() > wallpaper::MAX_CUSTOM_VIDEO_BYTES {
            return Err("Choose a video smaller than 512 MB.".into());
        }
        wallpaper_video::probe_video(source)?;
        (CustomKind::Video, None)
    };

    fs::create_dir_all(wallpapers_dir)
        .map_err(|e| format!("Could not prepare Wallpapers folder: {e}"))?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let seq = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let suffix = if ext.is_empty() { "dat" } else { ext.as_str() };
    let dest_name = format!("custom-{stamp}-{}-{seq}.{suffix}", std::process::id());
    let dest_path = wallpapers_dir.join(&dest_name);
    let temp_path = wallpapers_dir.join(format!("{dest_name}.tmp"));
    fs::copy(source, &temp_path).map_err(|e| format!("Could not copy wallpaper file: {e}"))?;
    if let Err(e) = fs::rename(&temp_path, &dest_path) {
        let _ = fs::remove_file(&temp_path);
        return Err(format!("Could not save wallpaper file: {e}"));
    }

    Ok((
        CustomWallpaper {
            file: dest_name,
            name,
            kind: Some(kind),
        },
        decoded_image,
    ))
}

fn inside(bounds: Rect, x: f32, y: f32) -> bool {
    (bounds.left..bounds.right).contains(&x) && (bounds.top..bounds.bottom).contains(&y)
}

#[cfg(windows)]
mod win_host {
    use super::*;
    use windows::{
        core::{w, Error, Result},
        Win32::{
            Foundation::{
                CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT,
                RECT, WAIT_FAILED, WPARAM,
            },
            Graphics::Gdi::{
                BeginPaint, EndPaint, EnumDisplaySettingsW, GetMonitorInfoW, InvalidateRect,
                MonitorFromPoint, UpdateWindow, DEVMODEW, ENUM_CURRENT_SETTINGS, MONITORINFO,
                MONITOR_DEFAULTTOPRIMARY, PAINTSTRUCT,
            },
            System::{
                Com::{
                    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
                    COINIT_APARTMENTTHREADED,
                },
                LibraryLoader::GetModuleHandleW,
                Threading::{
                    CreateMutexW, CreateWaitableTimerExW, SetWaitableTimer,
                    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE, TIMER_ALL_ACCESS,
                },
            },
            UI::{
                HiDpi::{
                    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
                },
                Input::KeyboardAndMouse::{ReleaseCapture, SetCapture},
                Shell::{
                    ITaskbarList2, SetCurrentProcessExplicitAppUserModelID, ShellExecuteW,
                    TaskbarList,
                },
                WindowsAndMessaging::*,
            },
        },
    };

    const CLASS: windows::core::PCWSTR = w!("Ultratone.Native.Frame.2");

    pub(super) fn surface_metrics(app: &App) -> (u32, u32, f64) {
        let mut dimensions = RECT::default();
        unsafe {
            let _ = GetClientRect(app.window, &mut dimensions);
        }
        (
            dimensions.right.max(0) as u32,
            dimensions.bottom.max(0) as u32,
            1.0,
        )
    }

    pub(super) fn create_painter(
        app: &App,
        w: u32,
        h: u32,
        _scale: f64,
    ) -> Result<Painter> {
        Painter::new(app.window, w, h, app.settings.hardware)
    }

    pub(super) fn present(_app: &App, _painter: &Painter, _scale: f64) {}

    pub(super) fn invalidate(app: &App) {
        unsafe {
            let _ = InvalidateRect(Some(app.window), None, false);
        }
    }

    pub(super) fn open_url(app: &App, link: &str) {
        let wide: Vec<u16> = link.encode_utf16().chain([0]).collect();
        unsafe {
            ShellExecuteW(
                Some(app.window),
                w!("open"),
                windows::core::PCWSTR(wide.as_ptr()),
                None,
                None,
                SW_SHOWNORMAL,
            );
        }
    }

    pub(super) fn request_exit(app: &App) {
        unsafe {
            let _ = PostMessageW(Some(app.window), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }

    pub(super) fn pick_wallpaper(app: &mut App) -> Option<PathBuf> {
        unsafe { super::pick_wallpaper_dialog(app.window, app.taskbar.as_ref()) }
    }

    pub(super) fn show_error(title: &str, message: &str) {
        let caption: Vec<u16> = title.encode_utf16().chain([0]).collect();
        let text: Vec<u16> = message.encode_utf16().chain([0]).collect();
        unsafe {
            MessageBoxW(
                None,
                windows::core::PCWSTR(text.as_ptr()),
                windows::core::PCWSTR(caption.as_ptr()),
                MB_ICONERROR,
            );
        }
    }

    fn monitor() -> RECT {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        let display = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        if GetMonitorInfoW(display, &mut info).as_bool() {
            info.rcMonitor
        } else {
            RECT {
                left: 0,
                top: 0,
                right: GetSystemMetrics(SM_CXSCREEN),
                bottom: GetSystemMetrics(SM_CYSCREEN),
            }
        }
    }
}

    unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message == WM_NCCREATE {
        let create = &*(l.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(window, GWLP_USERDATA, create.lpCreateParams as isize);
        return LRESULT(1);
    }
    let app = GetWindowLongPtrW(window, GWLP_USERDATA) as *mut App;
    if app.is_null() {
        return DefWindowProcW(window, message, w, l);
    }
    match message {
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            BeginPaint(window, &mut paint);
            if !IsIconic(window).as_bool() {
                if let Err(error) = (*app).render() {
                    let _ = fs::write((*app).directory.join("render-error.log"), error.to_string());
                }
            }
            let _ = EndPaint(window, &paint);
            return LRESULT(0);
        }
        WM_ACTIVATE => {
            let foreground = w.0 & 0xffff != 0;
            (*app).focused = foreground;
            let after = if foreground {
                HWND_TOPMOST
            } else {
                HWND_NOTOPMOST
            };
            let _ = SetWindowPos(
                window,
                Some(after),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            if foreground {
                let _ = InvalidateRect(Some(window), None, false);
            }
        }
        WM_DISPLAYCHANGE => {
            let r = monitor();
            let _ = SetWindowPos(
                window,
                None,
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        WM_MOUSEMOVE => {
            let x = (l.0 as u16 as i16) as f32;
            let y = ((l.0 >> 16) as u16 as i16) as f32;
            (*app).on_pointer_move(x, y, l.0);
            let _ = InvalidateRect(Some(window), None, false);
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let x = (l.0 as u16 as i16) as f32;
            let y = ((l.0 >> 16) as u16 as i16) as f32;
            if (*app).on_pointer_down(x, y, l.0) {
                SetCapture(window);
            }
            return LRESULT(0);
        }
        WM_CAPTURECHANGED => {
            (*app).on_drag_cancel();
        }
        WM_LBUTTONUP => {
            let was_drag = (*app).drag.is_some();
            let x = (l.0 as u16 as i16) as f32;
            let y = ((l.0 >> 16) as u16 as i16) as f32;
            (*app).on_pointer_up(x, y);
            if was_drag {
                let _ = ReleaseCapture();
            }
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            let cmd = match w.0 {
                0x1b => Some(KeyCommand::Escape),
                0x20 => Some(KeyCommand::Space),
                0x25 => Some(KeyCommand::Left),
                0x27 => Some(KeyCommand::Right),
                _ => None,
            };
            if let Some(cmd) = cmd {
                if l.0 & (1 << 30) == 0 {
                    (*app).on_key_action(cmd);
                }
                return LRESULT(0);
            }
        }
        WM_DESTROY => {
            if let Some(taskbar) = &(*app).taskbar {
                let _ = taskbar.MarkFullscreenWindow(window, false);
            }
            PostQuitMessage(0);
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(window, message, w, l)
}

fn frame_period() -> Duration {
    let mut mode = DEVMODEW {
        dmSize: std::mem::size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    let hz = if unsafe { EnumDisplaySettingsW(None, ENUM_CURRENT_SETTINGS, &mut mode) }.as_bool()
        && mode.dmDisplayFrequency >= 24
    {
        mode.dmDisplayFrequency
    } else {
        60
    };
    Duration::from_secs_f64(hz.div_ceil(90) as f64 / hz as f64)
}

unsafe fn pump(window: HWND, app: *const App) -> Result<()> {
    // A window timer coalesces with unrelated UI work. A one-shot deadline also
    // wakes on input and sleeps indefinitely when this scene is in the background.
    let timer = CreateWaitableTimerExW(
        None,
        None,
        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
        TIMER_ALL_ACCESS.0,
    )
    .or_else(|_| CreateWaitableTimerExW(None, None, 0, TIMER_ALL_ACCESS.0))?;
    let mut period = frame_period();
    let mut deadline = Instant::now();
    let result = (|| -> Result<()> {
        loop {
            let mut event = MSG::default();
            while PeekMessageW(&mut event, None, 0, 0, PM_REMOVE).as_bool() {
                if event.message == WM_QUIT {
                    return Ok(());
                }
                if event.message == WM_DISPLAYCHANGE {
                    period = frame_period();
                }
                let _ = TranslateMessage(&event);
                DispatchMessageW(&event);
            }
            if IsIconic(window).as_bool() {
                WaitMessage()?;
                deadline = Instant::now();
                continue;
            }
            if !(*app).focused && (*app).canvas.as_ref().is_some_and(Painter::occluded) {
                MsgWaitForMultipleObjectsEx(None, 250, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                deadline = Instant::now();
                continue;
            }
            let interval = if (*app).focused {
                period
            } else {
                period.max(Duration::from_millis(33))
            };
            let now = Instant::now();
            if now >= deadline {
                let missed = (now.duration_since(deadline).as_nanos() / interval.as_nanos())
                    .min(1024) as u32;
                deadline = if missed == 1024 {
                    now + interval
                } else {
                    deadline + interval * (missed + 1)
                };
                let _ = InvalidateRect(Some(window), None, false);
                let _ = UpdateWindow(window);
                continue;
            }
            let due = -((deadline.duration_since(now).as_nanos() / 100).max(1) as i64);
            SetWaitableTimer(timer, &due, 0, None, None, false)?;
            if MsgWaitForMultipleObjectsEx(
                Some(&[timer]),
                INFINITE,
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            ) == WAIT_FAILED
            {
                return Err(Error::from_thread());
            }
        }
    })();
    let _ = CloseHandle(timer);
    result
}

    pub(super) fn run() -> Result<()> {
    unsafe {
        let _ = SetCurrentProcessExplicitAppUserModelID(w!("SanmeetSharma.Ultratone"));
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let mutex = CreateMutexW(None, false, w!("Local\\Ultratone.Native.Mutex"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(active) = FindWindowW(CLASS, None) {
                let _ = ShowWindow(active, SW_RESTORE);
                let _ = SetForegroundWindow(active);
            }
            let _ = CloseHandle(mutex);
            return Ok(());
        }
        update::sweep_stale();
        let instance = GetModuleHandleW(None)?;
        if let Ok(active) = FindWindowW(CLASS, None) {
            let _ = ShowWindow(active, SW_RESTORE);
            let _ = SetForegroundWindow(active);
            let _ = CloseHandle(mutex);
            return Ok(());
        }
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance.into(),
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hIcon: LoadIconW(
                Some(instance.into()),
                windows::core::PCWSTR(101 as *const u16),
            )?,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            let _ = CloseHandle(mutex);
            return Err(Error::from_thread());
        }
        let directory = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("Ultratone");
        let _ = fs::create_dir_all(directory.join("Lyrics"));
        let mut app = Box::new(App::new(directory));
        let area = monitor();
        let window = CreateWindowExW(
            WS_EX_APPWINDOW,
            CLASS,
            w!("Ultratone"),
            WS_POPUP,
            area.left,
            area.top,
            area.right - area.left,
            area.bottom - area.top,
            None,
            None,
            Some(instance.into()),
            Some((&mut *app as *mut App).cast()),
        )?;
        app.window = window;
        app.taskbar =
            CoCreateInstance::<_, ITaskbarList2>(&TaskbarList, None, CLSCTX_INPROC_SERVER)
                .ok()
                .filter(|taskbar| taskbar.HrInit().is_ok());
        let _ = ShowWindow(window, SW_SHOW);
        if let Some(taskbar) = &app.taskbar {
            let _ = taskbar.MarkFullscreenWindow(window, true);
        }
        let _ = SetForegroundWindow(window);
        let result = pump(window, &raw const *app);
        drop(app);
        CoUninitialize();
        let _ = CloseHandle(mutex);
        result
    }
}
}

fn main() {
    if let Some(result) = update::apply_args() {
        if let Err(error) = result {
            host::show_error("Ultratone update", &error);
        }
        return;
    }
    if let Err(error) = host::run() {
        host::show_error("Ultratone", &format!("Ultratone could not start.\n{error}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paint::TestSurface;

    #[test]
    fn settings_layout_exposes_non_overlapping_wallpaper_and_source_controls() {
        const W: usize = 1280;
        const H: usize = 720;
        let mut surface = TestSurface::new(W, H);

        let settings = Settings {
            wallpaper: Wallpaper::Currents,
            ..Settings::default()
        };
        let update = update::State::Current;
        let mut hits = Vec::new();
        surface.painter().begin([0.022, 0.018, 0.035]);
        draw_settings(
            surface.painter(),
            &mut hits,
            &settings,
            W as f32,
            H as f32,
            "",
            None,
            &update,
            0.0,
        );
        surface.painter().end().unwrap();

        let available = update::State::test_available();
        let mut render_update_chip = |state: &update::State, motion: f32| -> Vec<u8> {
            let mut h_tmp = Vec::new();
            surface.painter().begin([0.022, 0.018, 0.035]);
            draw_settings(
                surface.painter(),
                &mut h_tmp,
                &settings,
                W as f32,
                H as f32,
                "",
                None,
                state,
                motion,
            );
            surface.painter().end().unwrap();
            surface.bgra()
        };
        let flash_dim = render_update_chip(&available, 0.0);
        let flash_bright = render_update_chip(&available, 0.60);
        let flash_diff = flash_dim
            .iter()
            .zip(&flash_bright)
            .filter(|(a, b)| a.abs_diff(**b) > 15)
            .count();
        assert!(
            flash_diff > 4_000,
            "Available update button did not flash across motion ({flash_diff} bytes changed)"
        );
        let current_a = render_update_chip(&update, 0.0);
        let current_b = render_update_chip(&update, 0.60);
        assert_eq!(current_a, current_b, "Up-to-date button should remain static");

        if let Some(folder) = std::env::var_os("ULTRATONE_QA_IMAGES").map(PathBuf::from) {
            std::fs::create_dir_all(&folder).unwrap();
            let rgb: Vec<u8> = flash_bright
                .chunks_exact(4)
                .flat_map(|p| [p[2], p[1], p[0]])
                .collect();
            image::save_buffer(
                folder.join("settings-update-flash.png"),
                &rgb,
                W as u32,
                H as u32,
                image::ColorType::Rgb8,
            )
            .unwrap();
        }

        for (i, (a, _)) in hits.iter().enumerate() {
            assert!(a.left >= 0.0 && a.right <= W as f32 && a.right > a.left);
            assert!(a.top >= 0.0 && a.bottom <= H as f32 && a.bottom > a.top);
            for (b, _) in &hits[i + 1..] {
                let overlap =
                    a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top;
                assert!(!overlap, "Settings controls overlapped");
            }
        }
        assert!(hits
            .iter()
            .any(|(_, action)| matches!(action, Action::Wallpaper(Wallpaper::SlowRush))));
        assert!(hits
            .iter()
            .any(|(_, action)| matches!(action, Action::Wallpaper(Wallpaper::Currents))));
        assert!(hits
            .iter()
            .any(|(_, action)| matches!(action, Action::Wallpaper(Wallpaper::LiquidGlass))));
        assert!(hits
            .iter()
            .any(|(_, action)| matches!(action, Action::Wallpaper(Wallpaper::Custom))));
        assert!(hits
            .iter()
            .any(|(_, action)| matches!(action, Action::PickWallpaper)));
        for source in Source::ALL {
            assert!(hits
                .iter()
                .any(|(_, action)| matches!(action, Action::Source(s) if *s == source)));
        }
        for (template, _, _) in TEMPLATES {
            assert!(hits
                .iter()
                .any(|(_, action)| matches!(action, Action::Template(t) if *t == template)));
        }
        assert!(hits
            .iter()
            .any(|(_, action)| matches!(action, Action::QueuePin)));
        assert!(hits
            .iter()
            .any(|(_, action)| matches!(action, Action::Hardware)));

        if let Some(folder) = std::env::var_os("ULTRATONE_QA_IMAGES").map(PathBuf::from) {
            std::fs::create_dir_all(&folder).unwrap();
            let raw = surface.bgra();
            let rgb: Vec<u8> = raw
                .chunks_exact(4)
                .flat_map(|p| [p[2], p[1], p[0]])
                .collect();
            image::save_buffer(
                folder.join("settings.png"),
                &rgb,
                W as u32,
                H as u32,
                image::ColorType::Rgb8,
            )
            .unwrap();
        }
    }

    #[test]
    fn custom_wallpaper_installs_picture_and_looping_video() {
        let root = std::env::temp_dir().join(format!(
            "ultratone-custom-wp-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let wallpapers_dir = root.join("Wallpapers");
        fs::create_dir_all(&root).unwrap();

        let src_png = root.join("bg.png");
        let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 80, 40, 255]));
        img.save(&src_png).unwrap();

        let src_mp4 = root.join("loop.mp4");
        fs::write(&src_mp4, include_bytes!("../assets/currents.mp4")).unwrap();

        let empty_file = root.join("empty.png");
        fs::write(&empty_file, []).unwrap();

        let (pic, decoded) = import_custom_wallpaper(&wallpapers_dir, &src_png).unwrap();
        assert_eq!(pic.kind, Some(CustomKind::Image));
        assert_eq!(pic.name, "bg.png");
        assert!(decoded.is_some());
        assert!(wallpapers_dir.join(&pic.file).is_file());

        let (vid, decoded) = import_custom_wallpaper(&wallpapers_dir, &src_mp4).unwrap();
        assert_eq!(vid.kind, Some(CustomKind::Video));
        assert_eq!(vid.name, "loop.mp4");
        assert!(decoded.is_none());
        assert_ne!(pic.file, vid.file);
        assert!(wallpapers_dir.join(&vid.file).is_file());

        wallpaper::prune_unused_custom(&wallpapers_dir, Some(&vid.file));
        assert!(!wallpapers_dir.join(&pic.file).exists());
        assert!(wallpapers_dir.join(&vid.file).exists());

        assert!(import_custom_wallpaper(&wallpapers_dir, &empty_file).is_err());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn video_source_follows_wallpaper_across_all_templates() {
        let dir = PathBuf::from("ultratone-test");
        let custom_vid = CustomWallpaper {
            file: "loop.mp4".into(),
            name: "loop.mp4".into(),
            kind: Some(CustomKind::Video),
        };
        for template in [0, scenes::TIMELINE, scenes::CONSTELLATION] {
            let slow_rush = Settings {
                template,
                wallpaper: Wallpaper::SlowRush,
                ..Settings::default()
            };
            assert!(matches!(
                resolve_video_source(&slow_rush, &dir, Some("https://cdn/canvas.mp4")),
                wallpaper_video::VideoSource::None
            ));

            let currents = Settings {
                template,
                wallpaper: Wallpaper::Currents,
                ..Settings::default()
            };
            assert!(matches!(
                resolve_video_source(&currents, &dir, Some("https://cdn/canvas.mp4")),
                wallpaper_video::VideoSource::Currents
            ));

            let custom = Settings {
                template,
                wallpaper: Wallpaper::Custom,
                custom_wallpaper: Some(custom_vid.clone()),
                ..Settings::default()
            };
            assert!(matches!(
                resolve_video_source(&custom, &dir, Some("https://cdn/canvas.mp4")),
                wallpaper_video::VideoSource::Custom(path)
                    if path == dir.join("Wallpapers").join("loop.mp4")
            ));

            let liquid = Settings {
                template,
                wallpaper: Wallpaper::LiquidGlass,
                ..Settings::default()
            };
            assert!(matches!(
                resolve_video_source(&liquid, &dir, Some("https://cdn/canvas.mp4")),
                wallpaper_video::VideoSource::Canvas(url) if url == "https://cdn/canvas.mp4"
            ));
        }
    }

    #[test]
    fn edge_arc_speed_is_calm_when_quiet_and_surges_with_music() {
        let silent = edge_arc_speed(&Signal::default());
        let quiet = edge_arc_speed(&Signal {
            bass: 0.06,
            treble: 0.12,
            activity: 0.16,
            ..Signal::default()
        });
        let medium = edge_arc_speed(&Signal {
            bass: 0.45,
            treble: 0.45,
            activity: 0.55,
            ..Signal::default()
        });
        let loud_signal = Signal {
            bass: 0.90,
            treble: 0.80,
            activity: 0.90,
            ..Signal::default()
        };
        let loud = edge_arc_speed(&loud_signal);
        assert!(silent < 0.01 && quiet < 0.015, "quiet edge speed too fast: silent={silent}, quiet={quiet}");
        assert!(medium > quiet * 5.0, "medium music should noticeably speed up edge glow: medium={medium}, quiet={quiet}");
        assert!(loud > quiet * 18.0 && loud > 0.25, "loud music should surge edge glow dynamically: loud={loud}, quiet={quiet}");

        let treble_only = edge_arc_speed_bass(&Signal {
            bass: 0.0,
            treble: 0.95,
            activity: 0.95,
            ..Signal::default()
        });
        let zero = edge_arc_speed_bass(&Signal::default());
        assert_eq!(treble_only, zero);
        assert!(edge_arc_speed_bass(&loud_signal) > 0.25);
    }

    #[test]
    fn auto_update_checks_every_ten_minutes() {
        let t0 = Instant::now();
        assert!(!should_auto_check_update(
            t0,
            t0 + Duration::from_secs(599),
            &update::State::Current
        ));
        assert!(should_auto_check_update(
            t0,
            t0 + Duration::from_secs(600),
            &update::State::Current
        ));
        assert!(!should_auto_check_update(
            t0,
            t0 + Duration::from_secs(700),
            &update::State::Downloading
        ));
    }

    #[test]
    fn player_hud_layout_and_controls_per_template() {
        const W: usize = 1280;
        const H: usize = 720;
        let mut surface = TestSurface::new(W, H);

        let outputs = std::env::var_os("ULTRATONE_QA_IMAGES").map(PathBuf::from);
        let art = Arc::new(
            playback::Artwork::decode(include_bytes!("../assets/still-current.webp")).unwrap(),
        );
        let track = Track {
            id: "qa".into(),
            row: Row {
                title: "Still Current".into(),
                artist: "Ultratone Sessions".into(),
            },
            album: "Low Light".into(),
            duration: 215.0,
            position: Position {
                seconds: 86.0,
                observed: Instant::now(),
                playing: true,
                rate: 1.0,
            },
            spotify: true,
            art: Some(art),
            canvas_url: None,
        };
        let lyrics = timing::sample_lyrics();
        let rows = [Row {
            title: "Glass Signal".into(),
            artist: "Ultratone Sessions".into(),
        }];

        for &(template, tag) in &[
            (scenes::RECORD, "hud-record.png"),
            (scenes::TIMELINE, "hud-timeline.png"),
            (scenes::CONSTELLATION, "hud-constellation.png"),
        ] {
            let f = Frame {
                width: W as f32,
                height: H as f32,
                time: 11.6,
                motion: 11.6,
                disc_angle: 0.4,
                edge_phase: 0.22,
                signal: Signal::sample(11.6),
                track: Some(&track),
                lyrics: &lyrics,
                queued: &rows,
                queue_note: "",
                recently_played: false,
                overlay_opacity: 1.0,
                always_show_queue: false,
                loading: false,
                offline: false,
                thumbnails: &[],
                queue_thumbnails: &[],
                wallpaper: Wallpaper::LiquidGlass,
                wallpaper_frame: None,
                custom_image: None,
            };
            surface.painter().begin([0.022, 0.018, 0.035]);
            scenes::draw(surface.painter(), &f, template);
            let hud = HudState {
                template,
                elapsed: 86.0,
                duration: 215.0,
                playing: true,
                shuffle: true,
                repeat: RepeatMode::One,
                volume: Some(0.68),
                liked: Some(true),
                like_supported: true,
                opacity: 1.0,
                note: None,
            };
            let (hits, seek_bar, volume_bar) =
                draw_player_hud(surface.painter(), W as f32, H as f32, &hud);
            surface.painter().end().unwrap();

            assert!(seek_bar.is_some(), "{tag}: missing seek bar");
            assert!(volume_bar.is_some(), "{tag}: missing volume slider");
            assert!(hits.iter().any(|(_, a)| matches!(a, Action::Shuffle)));
            assert!(hits.iter().any(|(_, a)| matches!(a, Action::Repeat)));
            assert!(hits.iter().any(|(_, a)| matches!(a, Action::Like)));

            let has_toggle = hits
                .iter()
                .any(|(_, a)| matches!(a, Action::Transport(Control::Toggle)));
            let has_prev = hits
                .iter()
                .any(|(_, a)| matches!(a, Action::Transport(Control::Previous)));
            let has_next = hits
                .iter()
                .any(|(_, a)| matches!(a, Action::Transport(Control::Next)));
            if template == scenes::RECORD {
                assert!(!has_toggle && !has_prev && !has_next, "Record HUD should omit play/prev/next");
            } else {
                assert!(has_toggle && has_prev && has_next, "{tag}: missing play/prev/next buttons");
            }

            let mut boxes: Vec<Rect> = hits.iter().map(|(r, _)| *r).collect();
            boxes.extend(seek_bar);
            boxes.extend(volume_bar);
            for (i, a) in boxes.iter().enumerate() {
                assert!(a.left >= 0.0 && a.right <= W as f32);
                assert!(a.top >= 0.0 && a.bottom <= H as f32);
                if template == scenes::RECORD {
                    let s = (W as f32 / 1400.0).min(H as f32 / 865.0);
                    assert!(a.left >= 445.0 * s, "Record HUD clipped mini-disc area: {}", a.left);
                }
                for b in &boxes[i + 1..] {
                    let overlap =
                        a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top;
                    assert!(!overlap, "{tag}: overlapping HUD controls");
                }
            }

            if let Some(folder) = &outputs {
                std::fs::create_dir_all(folder).unwrap();
                let raw = surface.bgra();
                let rgb: Vec<u8> = raw
                    .chunks_exact(4)
                    .flat_map(|p| [p[2], p[1], p[0]])
                    .collect();
                image::save_buffer(
                    folder.join(tag),
                    &rgb,
                    W as u32,
                    H as u32,
                    image::ColorType::Rgb8,
                )
                .unwrap();
            }
        }
    }
}

fn edge_arc_speed(signal: &Signal) -> f32 {
    let bass = signal.bass.clamp(0.0, 1.0);
    let activity = signal.activity.clamp(0.0, 1.0);
    let energy = (0.55 * bass + 0.35 * activity + 0.10 * signal.treble.clamp(0.0, 1.0))
        .clamp(0.0, 1.0);
    0.006 + 0.24 * bass.powi(2) + 0.12 * energy.powi(2)
}

fn edge_arc_speed_bass(signal: &Signal) -> f32 {
    let bass = signal.bass.clamp(0.0, 1.0);
    0.004 + 0.34 * bass.powi(2)
}

fn resolve_video_source(
    settings: &Settings,
    directory: &Path,
    canvas_url: Option<&str>,
) -> wallpaper_video::VideoSource {
    match settings.wallpaper {
        Wallpaper::LiquidGlass => canvas_url.map_or(wallpaper_video::VideoSource::None, |url| {
            wallpaper_video::VideoSource::Canvas(url.to_owned())
        }),
        Wallpaper::Currents => wallpaper_video::VideoSource::Currents,
        Wallpaper::Custom => match &settings.custom_wallpaper {
            Some(custom) if custom.kind == Some(CustomKind::Video) => {
                wallpaper_video::VideoSource::Custom(directory.join("Wallpapers").join(&custom.file))
            }
            _ => wallpaper_video::VideoSource::None,
        },
        Wallpaper::SlowRush => wallpaper_video::VideoSource::None,
    }
}
