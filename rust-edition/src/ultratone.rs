#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod capture;
mod constellation;
mod lyric_sources;
mod lyricsplus;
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
use playback::{Control, Row, Track};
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
use windows::{
    core::{w, Error, Result},
    Win32::{
        Foundation::{
            CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, RECT,
            WAIT_FAILED, WPARAM,
        },
        Graphics::Gdi::{
            BeginPaint, EndPaint, EnumDisplaySettingsW, GetMonitorInfoW, InvalidateRect,
            MonitorFromPoint, UpdateWindow, DEVMODEW, ENUM_CURRENT_SETTINGS, MONITORINFO,
            MONITOR_DEFAULTTOPRIMARY, PAINTSTRUCT,
        },
        System::{
            Com::{
                CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
            },
            LibraryLoader::GetModuleHandleW,
            Threading::{
                CreateMutexW, CreateWaitableTimerExW, SetWaitableTimer,
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE, TIMER_ALL_ACCESS,
            },
        },
        UI::{
            HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
            Shell::{
                Common::COMDLG_FILTERSPEC, FileOpenDialog, IFileOpenDialog, IShellItem,
                ITaskbarList2, SetCurrentProcessExplicitAppUserModelID, ShellExecuteW, TaskbarList,
                FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, SIGDN_FILESYSPATH,
            },
            WindowsAndMessaging::*,
        },
    },
};

const TITLE_COLOR: [f32; 3] = [0.99, 0.485, 0.40];
const MUTE: [f32; 3] = [0.71, 0.69, 0.75];
const CLASS: windows::core::PCWSTR = w!("Ultratone.Native.Frame.2");

fn http_agent() -> ureq::Agent {
    http_agent_with_timeout(8)
}

fn http_agent_with_timeout(seconds: u64) -> ureq::Agent {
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

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    template: usize,
    wallpaper: Wallpaper,
    custom_wallpaper: Option<CustomWallpaper>,
    source: Source,
    hardware: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            template: 0,
            wallpaper: Wallpaper::default(),
            custom_wallpaper: None,
            source: Source::Spotify,
            hardware: true,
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
    Update,
    Transport(Control),
    Credit(usize),
}

fn overlay_opacity(pointer: Option<(isize, Instant)>, now: Instant) -> f32 {
    pointer.map_or(0.0, |(_, moved)| {
        let idle = now.saturating_duration_since(moved).as_secs_f32();
        let fade = ((idle - 5.0) / 0.30).clamp(0.0, 1.0);
        1.0 - fade * fade * (3.0 - 2.0 * fade)
    })
}

struct App {
    window: HWND,
    taskbar: Option<ITaskbarList2>,
    directory: PathBuf,
    settings: Settings,
    update: update::State,
    update_result: Receiver<update::State>,
    open: bool,
    focused: bool,
    pointer: Option<(isize, Instant)>,
    source: Arc<AtomicU8>,
    published: capture::Latest,
    capture_status: Arc<Mutex<String>>,
    audio: Signal,
    playback: playback::Latest,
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
    canvas: Option<Painter>,
    size: (u32, u32),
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
        let (controls, commands) = mpsc::sync_channel(2);
        let queue = Arc::new(Mutex::new(queue::Queue::default()));
        let requests = Arc::new(Mutex::new(None));
        let (send, results) = mpsc::sync_channel(3);
        capture::start(source.clone(), published.clone(), capture_status.clone());
        playback::start(source.clone(), playback.clone(), commands);
        queue::start(source.clone(), queue.clone());
        let queue_art = queue_art::Lookup::start(directory.join("Queue Art"));
        let wallpaper_video = wallpaper_video::VideoPlayer::start(wallpapers_dir);
        let spotify = spotify::Connector::start(source.clone());
        playback::lyric_worker(directory.join("Lyrics"), requests.clone(), send);
        Self {
            window: HWND::default(),
            taskbar: None,
            directory,
            settings,
            update: update::State::Checking,
            update_result: update::check(),
            open: false,
            focused: true,
            pointer: None,
            source,
            published,
            capture_status,
            audio: Signal::default(),
            playback,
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
            canvas: None,
            size: (0, 0),
            hits: Vec::with_capacity(18),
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
        let picked = unsafe { pick_wallpaper_dialog(self.window, self.taskbar.as_ref()) };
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
            Action::Exit => unsafe {
                let _ = PostMessageW(Some(self.window), WM_CLOSE, WPARAM(0), LPARAM(0));
            },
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
                {
                    let wide: Vec<u16> = link.encode_utf16().chain([0]).collect();
                    unsafe {
                        ShellExecuteW(
                            Some(self.window),
                            w!("open"),
                            windows::core::PCWSTR(wide.as_ptr()),
                            None,
                            None,
                            SW_SHOWNORMAL,
                        );
                    }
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
                    }
                } else {
                    let _ = self.controls.try_send(control);
                }
            }
        }
        unsafe {
            let _ = InvalidateRect(Some(self.window), None, false);
        }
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

    fn render(&mut self) -> Result<()> {
        let now = Instant::now();
        self.tick(now);
        let mut dimensions = RECT::default();
        unsafe {
            GetClientRect(self.window, &mut dimensions)?;
        }
        let (w, h) = (dimensions.right as u32, dimensions.bottom as u32);
        if w == 0 || h == 0 {
            return Ok(());
        }
        if self.canvas.is_none() || self.size != (w, h) {
            self.canvas = Some(Painter::new(self.window, w, h, self.settings.hardware)?);
            self.size = (w, h);
        }
        let width = w as f32;
        let height = h as f32;
        let s = (width / 1400.0).min(height / 865.0);
        let frame_dt = now.duration_since(self.last_frame).as_secs_f32().min(0.10);
        if self.track.as_ref().is_some_and(|t| t.position.playing) {
            self.disc_angle = (self.disc_angle + 0.34 * frame_dt)
                .rem_euclid(std::f32::consts::TAU);
        }
        let edge_speed = edge_arc_speed(&self.audio);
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
            "Open the queue in Spotify for Windows"
        } else {
            "Queue data depends on the player"
        };
        let motion = now.duration_since(self.start).as_secs_f32();
        self.hits.clear();
        let overlay_opacity = overlay_opacity(self.pointer, now);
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
                if self.settings.template == 0 {
                    for (bounds, control) in record::playback_buttons(width, height)
                        .into_iter()
                        .zip([Control::Previous, Control::Next])
                    {
                        self.hits.push((bounds, Action::Transport(control)));
                    }
                }
            }
            let credits = &self.lyrics.credits;
            if !credits.is_empty() {
                let x = width - 306.0 * s;
                let panel_height = (credits.len() as f32 * 23.0 + 10.0) * s;
                let y = height - panel_height - 18.0 * s;
                canvas.rounded(
                    rect(x - 9.0 * s, y, 295.0 * s, panel_height),
                    6.0 * s,
                    [0.03, 0.02, 0.05],
                    0.85,
                );
                for (index, credit) in credits.iter().enumerate() {
                    let bounds = rect(x, y + (5.0 + index as f32 * 23.0) * s, 276.0 * s, 23.0 * s);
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
                    if credit.url.is_some() {
                        self.hits.push((bounds, Action::Credit(index)));
                    }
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
    let top = h * 0.5 - 322.0 * s;
    p.fill(rect(0.0, 0.0, w, h), [0.025, 0.020, 0.038], 0.85);
    p.rounded(
        rect(left, top, 1020.0 * s, 644.0 * s),
        17.0 * s,
        [0.062, 0.048, 0.072],
        0.98,
    );
    p.outline(
        rect(left, top, 1020.0 * s, 644.0 * s),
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
        top + 532.0 * s,
        left + 982.0 * s,
        top + 532.0 * s,
        1.0,
        MUTE,
        0.23,
    );
    p.text(
        "Hardware acceleration",
        Font::Bold,
        20.0 * s,
        x,
        top + 573.0 * s,
        WHITE,
        1.0,
    );
    let description = if p.hardware {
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
        top + 605.0 * s,
        MUTE,
        0.92,
    );
    let gpu = rect(left + 882.0 * s, top + 560.0 * s, 100.0 * s, 48.0 * s);
    chip(
        p,
        gpu,
        if settings.hardware { "On" } else { "Off" },
        s,
        f32::from(settings.hardware),
    );
    hits.push((gpu, Action::Hardware));
    let button = rect(left + 666.0 * s, top + 560.0 * s, 186.0 * s, 48.0 * s);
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
        top + 625.0 * s,
        362.0 * s,
        MUTE,
        0.90,
    );
    if !update.busy() {
        hits.push((button, Action::Update));
    }
}

unsafe fn pick_wallpaper_dialog(window: HWND, taskbar: Option<&ITaskbarList2>) -> Option<PathBuf> {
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

fn inside(bounds: Rect, x: f32, y: f32) -> bool {
    (bounds.left..bounds.right).contains(&x) && (bounds.top..bounds.bottom).contains(&y)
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
            if (*app).pointer.is_none_or(|(previous, _)| previous != l.0) {
                (*app).pointer = Some((l.0, Instant::now()));
                let _ = InvalidateRect(Some(window), None, false);
            }
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let x = (l.0 as u16 as i16) as f32;
            let y = ((l.0 >> 16) as u16 as i16) as f32;
            let action = (*app)
                .hits
                .iter()
                .rev()
                .find(|(bounds, _)| inside(*bounds, x, y))
                .map(|(_, action)| *action)
                .or_else(|| {
                    let app = &*app;
                    let (w, h) = app.size;
                    (!app.open
                        && app.settings.template == 0
                        && app.track.is_some()
                        && overlay_opacity(app.pointer, Instant::now()) > 0.0
                        && record::disc_hit(w as f32, h as f32, x, y))
                    .then_some(Action::Transport(Control::Toggle))
                });
            if let Some(action) = action {
                (*app).act(action);
            }
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            let action = match w.0 {
                0x1b if (*app).open => Some(Action::Resume),
                0x1b => Some(Action::Settings),
                0x20 if !(*app).open => Some(Action::Transport(Control::Toggle)),
                0x25 if !(*app).open => Some(Action::Transport(Control::Previous)),
                0x27 if !(*app).open => Some(Action::Transport(Control::Next)),
                _ => None,
            };
            if let Some(action) = action {
                if l.0 & (1 << 30) == 0 {
                    (*app).act(action);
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

fn run() -> Result<()> {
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

fn main() {
    if let Some(result) = update::apply_args() {
        if let Err(error) = result {
            let text: Vec<u16> = error.encode_utf16().chain([0]).collect();
            unsafe {
                MessageBoxW(
                    None,
                    windows::core::PCWSTR(text.as_ptr()),
                    w!("Ultratone update"),
                    MB_ICONERROR,
                );
            }
        }
        return;
    }
    if let Err(error) = run() {
        let text: Vec<u16> = format!("Ultratone could not start.\n{error}")
            .encode_utf16()
            .chain([0])
            .collect();
        unsafe {
            MessageBoxW(
                None,
                windows::core::PCWSTR(text.as_ptr()),
                w!("Ultratone"),
                MB_ICONERROR,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Gdi::*;

    #[test]
    fn settings_layout_exposes_non_overlapping_wallpaper_and_source_controls() {
        const W: usize = 1280;
        const H: usize = 720;
        let mut bits = std::ptr::null_mut();
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: W as i32,
                biHeight: -(H as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let dc = unsafe { CreateCompatibleDC(None) };
        let bitmap =
            unsafe { CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) }
                .unwrap();
        let old = unsafe { SelectObject(dc, bitmap.into()) };
        let mut painter = Painter::for_dc(
            dc,
            &RECT {
                left: 0,
                top: 0,
                right: W as i32,
                bottom: H as i32,
            },
        )
        .unwrap();

        let settings = Settings {
            wallpaper: Wallpaper::Currents,
            ..Settings::default()
        };
        let update = update::State::Current;
        let mut hits = Vec::new();
        painter.begin([0.022, 0.018, 0.035]);
        draw_settings(
            &mut painter,
            &mut hits,
            &settings,
            W as f32,
            H as f32,
            "",
            None,
            &update,
            0.0,
        );
        painter.end().unwrap();

        let available = update::State::test_available();
        let mut render_update_chip = |state: &update::State, motion: f32| -> Vec<u8> {
            let mut h_tmp = Vec::new();
            painter.begin([0.022, 0.018, 0.035]);
            draw_settings(
                &mut painter,
                &mut h_tmp,
                &settings,
                W as f32,
                H as f32,
                "",
                None,
                state,
                motion,
            );
            painter.end().unwrap();
            unsafe {
                let _ = GdiFlush();
                std::slice::from_raw_parts(bits.cast::<u8>(), W * H * 4).to_vec()
            }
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

        if let Some(folder) = std::env::var_os("ULTRATONE_QA_IMAGES").map(PathBuf::from) {
            std::fs::create_dir_all(&folder).unwrap();
            let raw = unsafe {
                let _ = GdiFlush();
                std::slice::from_raw_parts(bits.cast::<u8>(), W * H * 4)
            };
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

        drop(painter);
        unsafe {
            SelectObject(dc, old);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(dc);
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
        let dir = PathBuf::from("C:\\tmp\\ultratone-test");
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
                wallpaper_video::VideoSource::Custom(path) if path.ends_with("Wallpapers\\loop.mp4")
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
        let loud = edge_arc_speed(&Signal {
            bass: 0.90,
            treble: 0.80,
            activity: 0.90,
            ..Signal::default()
        });
        assert!(silent < 0.01 && quiet < 0.015, "quiet edge speed too fast: silent={silent}, quiet={quiet}");
        assert!(medium > quiet * 5.0, "medium music should noticeably speed up edge glow: medium={medium}, quiet={quiet}");
        assert!(loud > quiet * 18.0 && loud > 0.25, "loud music should surge edge glow dynamically: loud={loud}, quiet={quiet}");
    }
}

fn edge_arc_speed(signal: &Signal) -> f32 {
    let bass = signal.bass.clamp(0.0, 1.0);
    let activity = signal.activity.clamp(0.0, 1.0);
    let energy = (0.55 * bass + 0.35 * activity + 0.10 * signal.treble.clamp(0.0, 1.0))
        .clamp(0.0, 1.0);
    0.006 + 0.24 * bass.powi(2) + 0.12 * energy.powi(2)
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
