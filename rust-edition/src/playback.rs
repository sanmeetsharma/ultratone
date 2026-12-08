#[cfg(windows)]
use crate::capture::Source;
use crate::timing::{self, Lyrics, Position};
use image::{AnimationDecoder, ImageDecoder, ImageReader, Limits, RgbaImage};
use serde_json::Value;
#[cfg(windows)]
use std::{
    sync::atomic::AtomicU8,
    sync::mpsc::Receiver,
    time::{SystemTime, UNIX_EPOCH},
};
use std::{
    collections::VecDeque,
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
#[cfg(windows)]
use windows::{
    core::{AgileReference, Interface},
    Media::{
        Control::{
            GlobalSystemMediaTransportControlsSession as Session,
            GlobalSystemMediaTransportControlsSessionManager as Manager,
            GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
        },
        MediaPlaybackAutoRepeatMode,
    },
    Storage::Streams::{DataReader, IRandomAccessStreamReference},
    Win32::{
        Media::Audio::{
            eMultimedia, eRender, Endpoints::IAudioEndpointVolume, IAudioSessionControl2,
            IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator, ISimpleAudioVolume,
            MMDeviceEnumerator,
        },
        System::Com::{CoCreateInstance, CLSCTX_ALL},
    },
};

#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct Row {
    pub title: String,
    pub artist: String,
}

pub struct Thumbnail {
    pub row: Row,
    pub image: Arc<RgbaImage>,
}

#[derive(Clone)]
pub struct Track {
    pub id: String,
    pub row: Row,
    pub album: String,
    pub duration: f64,
    pub position: Position,
    pub spotify: bool,
    pub art: Option<Arc<Artwork>>,
    pub canvas_url: Option<String>,
}

pub struct Artwork {
    pub still: RgbaImage,
    pub blur: RgbaImage,
    pub color: [f32; 3],
}

impl Artwork {
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let mut reader = ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .ok()?;
        let mut limits = Limits::default();
        limits.max_image_width = Some(4096);
        limits.max_image_height = Some(4096);
        limits.max_alloc = Some(64 * 1024 * 1024);
        reader.limits(limits.clone());
        let mut first_frame = None;
        match reader.format() {
            Some(image::ImageFormat::WebP) => {
                if let Ok(mut decoder) = image::codecs::webp::WebPDecoder::new(Cursor::new(bytes)) {
                    if decoder.has_animation() && decoder.set_limits(limits.clone()).is_ok() {
                        first_frame = decoder.into_frames().next().and_then(Result::ok);
                    }
                }
            }
            Some(image::ImageFormat::Gif) => {
                if let Ok(mut decoder) = image::codecs::gif::GifDecoder::new(Cursor::new(bytes)) {
                    if decoder.set_limits(limits).is_ok() {
                        first_frame = decoder.into_frames().next().and_then(Result::ok);
                    }
                }
            }
            _ => {}
        }
        let still = if let Some(first) = first_frame {
            first.into_buffer()
        } else {
            let cover = reader.decode().ok()?;
            let size = cover.width().max(cover.height());
            if size < 720 || size > 1024 {
                cover
                    .resize(
                        size.clamp(720, 1024),
                        size.clamp(720, 1024),
                        image::imageops::FilterType::Lanczos3,
                    )
                    .into_rgba8()
            } else {
                cover.into_rgba8()
            }
        };
        let blur = image::imageops::blur(&image::imageops::thumbnail(&still, 256, 256), 11.0);
        let color = Self::palette(&still);
        Some(Self {
            still,
            blur,
            color,
        })
    }

    fn palette(still: &RgbaImage) -> [f32; 3] {
        let small = image::imageops::thumbnail(still, 32, 32);
        let mut bins = [[0.0; 4]; 48];
        for pixel in small.pixels() {
            let [r, g, b, a] = pixel.0.map(|v| v as f32 / 255.0);
            let max = r.max(g).max(b);
            let min = r.min(g).min(b);
            if a < 0.5 || max < 0.11 {
                continue;
            }
            let spread = max - min;
            let hue = if spread < 0.04 {
                0.0
            } else if max == r {
                (g - b) / spread
            } else if max == g {
                2.0 + (b - r) / spread
            } else {
                4.0 + (r - g) / spread
            };
            let bin = if spread < 0.10 {
                47
            } else {
                ((hue.rem_euclid(6.0) * 7.8) as usize).min(46)
            };
            let weight = (0.12 + spread * 3.0) * max;
            bins[bin][0] += weight * r;
            bins[bin][1] += weight * g;
            bins[bin][2] += weight * b;
            bins[bin][3] += weight;
        }
        let best = bins.iter().max_by(|a, b| a[3].total_cmp(&b[3])).unwrap();
        if best[3] == 0.0 {
            return [0.73, 0.82, 0.94];
        }
        let max = best[0].max(best[1]).max(best[2]);
        [best[0], best[1], best[2]].map(|n| 0.23 + n / max * 0.72)
    }
}

pub type Latest = Arc<Mutex<Option<Track>>>;
pub type Transport = Arc<Mutex<TransportState>>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RepeatMode {
    #[default]
    Off,
    All,
    One,
}

impl RepeatMode {
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
pub struct TransportState {
    pub shuffle: Option<bool>,
    pub repeat: Option<RepeatMode>,
    pub volume: Option<f32>,
    pub liked: Option<bool>,
}

#[derive(Clone, Copy)]
pub enum Control {
    Previous,
    Toggle,
    Next,
    Seek(f64),
    Shuffle(bool),
    Repeat(RepeatMode),
    Volume(f32),
    ToggleLike,
}

#[cfg(windows)]
fn utc_ticks() -> i64 {
    let unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    116_444_736_000_000_000 + (unix.as_nanos() / 100) as i64
}

#[cfg(any(windows, test))]
#[derive(Default)]
struct Clock {
    stamp: Option<(i64, i64)>,
    position: Position,
}

#[cfg(any(windows, test))]
impl Clock {
    fn update(
        &mut self,
        ticks: i64,
        stamp: i64,
        playing: bool,
        rate: f64,
        now: Instant,
        utc: i64,
    ) -> Position {
        if self.stamp != Some((ticks, stamp)) {
            let age = if playing && stamp > 130_000_000_000_000_000 {
                (utc - stamp).max(0) as f64 / 10_000_000.0
            } else {
                0.0
            };
            self.position = Position {
                seconds: ((ticks.max(0) as f64 / 10_000_000.0) + age * rate),
                observed: now,
                playing,
                rate,
            };
            self.stamp = Some((ticks, stamp));
        } else if self.position.playing != playing || (self.position.rate - rate).abs() > 0.001 {
            self.position = Position {
                seconds: self.position.at(now),
                observed: now,
                playing,
                rate,
            };
        }
        self.position
    }
}

#[cfg(windows)]
mod win_playback {
    use super::*;

fn select(manager: &Manager, source: Source) -> Option<Session> {
    if let Ok(active) = manager.GetCurrentSession() {
        if active
            .SourceAppUserModelId()
            .is_ok_and(|id| source.matches(&id.to_string_lossy()))
        {
            return Some(active);
        }
    }
    let sessions = manager.GetSessions().ok()?;
    let mut idle = None;
    for i in 0..sessions.Size().ok()? {
        let Ok(session) = sessions.GetAt(i) else {
            continue;
        };
        if !session
            .SourceAppUserModelId()
            .is_ok_and(|id| source.matches(&id.to_string_lossy()))
        {
            continue;
        }
        if session
            .GetPlaybackInfo()
            .is_ok_and(|p| p.PlaybackStatus().ok() == Some(Status::Playing))
        {
            return Some(session);
        }
        idle = Some(session);
    }
    idle
}

fn artwork(reference: &IRandomAccessStreamReference) -> Option<Artwork> {
    let stream = reference.OpenReadAsync().ok()?.join().ok()?;
    let len = stream.Size().ok()?;
    if !(1..=12_000_000).contains(&len) {
        return None;
    }
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0).ok()?).ok()?;
    let count = reader.LoadAsync(len as u32).ok()?.join().ok()? as usize;
    let mut bytes = vec![0; count];
    reader.ReadBytes(&mut bytes).ok()?;
    Artwork::decode(&bytes)
}

fn endpoint_device() -> Option<IMMDevice> {
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia).ok()
    }
}

fn read_source_volume(source: Source) -> Option<f32> {
    if source == Source::Sample {
        return None;
    }
    let device = endpoint_device()?;
    if source == Source::System {
        let vol: IAudioEndpointVolume = unsafe { device.Activate(CLSCTX_ALL, None).ok()? };
        return unsafe { vol.GetMasterVolumeLevelScalar().ok() }.map(|v| v.clamp(0.0, 1.0));
    }
    let pids = crate::capture::process_ids(source);
    if pids.is_empty() {
        return None;
    }
    unsafe {
        let mgr: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None).ok()?;
        let list = mgr.GetSessionEnumerator().ok()?;
        let count = list.GetCount().ok()?;
        for i in 0..count {
            let Ok(ctrl) = list.GetSession(i) else { continue };
            let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else { continue };
            let Ok(pid) = ctrl2.GetProcessId() else { continue };
            if pids.contains(&pid) {
                if let Ok(simple) = ctrl2.cast::<ISimpleAudioVolume>() {
                    if let Ok(level) = simple.GetMasterVolume() {
                        return Some(level.clamp(0.0, 1.0));
                    }
                }
            }
        }
    }
    None
}

fn write_source_volume(source: Source, level: f32) -> bool {
    let level = level.clamp(0.0, 1.0);
    if source == Source::Sample {
        return false;
    }
    let Some(device) = endpoint_device() else {
        return false;
    };
    if source == Source::System {
        if let Ok(vol) = unsafe { device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) } {
            return unsafe { vol.SetMasterVolumeLevelScalar(level, std::ptr::null()) }.is_ok();
        }
        return false;
    }
    let pids = crate::capture::process_ids(source);
    if pids.is_empty() {
        return false;
    }
    let mut updated = false;
    unsafe {
        if let Ok(mgr) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) {
            if let Ok(list) = mgr.GetSessionEnumerator() {
                if let Ok(count) = list.GetCount() {
                    for i in 0..count {
                        let Ok(ctrl) = list.GetSession(i) else { continue };
                        let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else { continue };
                        let Ok(pid) = ctrl2.GetProcessId() else { continue };
                        if pids.contains(&pid) {
                            if let Ok(simple) = ctrl2.cast::<ISimpleAudioVolume>() {
                                if simple.SetMasterVolume(level, std::ptr::null()).is_ok() {
                                    updated = true;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    updated
}

pub fn start(
    selected: Arc<AtomicU8>,
    latest: Latest,
    transport: Transport,
    controls: Receiver<Control>,
) {
    let (queue, requests) =
        mpsc::sync_channel::<(String, AgileReference<IRandomAccessStreamReference>)>(1);
    let (respond, images) = mpsc::sync_channel(2);
    thread::spawn(move || {
        if wasapi::initialize_mta().is_err() {
            return;
        }
        while let Ok((id, thumbnail)) = requests.recv() {
            if let Some(cover) = thumbnail
                .resolve()
                .ok()
                .and_then(|reference| artwork(&reference))
            {
                let _ = respond.send((id, Arc::new(cover)));
            }
        }
    });
    thread::spawn(move || {
        if wasapi::initialize_mta().is_err() {
            return;
        }
        let mut manager = None;
        let mut track: Option<Track> = None;
        let mut clock = Clock::default();
        let mut last_art: Option<Instant> = None;
        let mut old_timeline = None;
        let mut previous_source = None;
        let mut last_vol_poll = Instant::now() - Duration::from_secs(1);
        loop {
            let source = Source::from_u8(selected.load(Ordering::Relaxed));
            if previous_source != Some(source) {
                track = None;
                clock = Clock::default();
                old_timeline = None;
                last_art = None;
                *transport.lock().unwrap() = TransportState::default();
                previous_source = Some(source);
            }
            if source == Source::Sample {
                track = None;
                *latest.lock().unwrap() = None;
                thread::sleep(Duration::from_millis(180));
                continue;
            }
            if manager.is_none() {
                manager = Manager::RequestAsync().ok().and_then(|op| op.join().ok());
            }
            if let Some(session) = manager.as_ref().and_then(|manager| select(manager, source)) {
                let presentation = session
                    .TryGetMediaPropertiesAsync()
                    .ok()
                    .and_then(|op| op.join().ok());
                if let Some(song) = presentation {
                    let source_id = session
                        .SourceAppUserModelId()
                        .unwrap_or_default()
                        .to_string_lossy();
                    let row = Row {
                        title: song.Title().unwrap_or_default().to_string_lossy(),
                        artist: song.Artist().unwrap_or_default().to_string_lossy(),
                    };
                    let album = song.AlbumTitle().unwrap_or_default().to_string_lossy();
                    let id = format!("{}|{}|{}|{}", source_id, row.title, row.artist, album);
                    if !row.title.trim().is_empty() {
                        let changed = track.as_ref().is_none_or(|track| track.id != id);
                        if changed {
                            last_art = None;
                            old_timeline = clock.stamp;
                            clock = Clock::default();
                            track = Some(Track {
                                id,
                                row,
                                album,
                                duration: 0.0,
                                position: Position::default(),
                                spotify: Source::Spotify.matches(&source_id),
                                art: None,
                                canvas_url: None,
                            });
                        }
                        if let Some(current) = &mut track {
                            let now = Instant::now();
                            if let (Ok(time), Ok(info)) =
                                (session.GetTimelineProperties(), session.GetPlaybackInfo())
                            {
                                let begin = time.StartTime().map_or(0, |t| t.Duration);
                                let ticks = time.Position().map_or(0, |t| t.Duration) - begin;
                                let stamp = time.LastUpdatedTime().map_or(0, |t| t.UniversalTime);
                                if old_timeline != Some((ticks, stamp)) {
                                    old_timeline = None;
                                    current.duration =
                                        (time.EndTime().map_or(begin, |t| t.Duration) - begin)
                                            .max(0) as f64
                                            / 10_000_000.0;
                                    let playing =
                                        info.PlaybackStatus().ok() == Some(Status::Playing);
                                    let rate = info
                                        .PlaybackRate()
                                        .ok()
                                        .and_then(|value| value.Value().ok())
                                        .filter(|v| (0.1..=8.0).contains(v))
                                        .unwrap_or(1.0);
                                    current.position =
                                        clock.update(ticks, stamp, playing, rate, now, utc_ticks());
                                }
                                let shuffle = info
                                    .IsShuffleActive()
                                    .ok()
                                    .and_then(|value| value.Value().ok());
                                let repeat = info
                                    .AutoRepeatMode()
                                    .ok()
                                    .and_then(|value| value.Value().ok())
                                    .map(|mode| match mode {
                                        MediaPlaybackAutoRepeatMode::List => RepeatMode::All,
                                        MediaPlaybackAutoRepeatMode::Track => RepeatMode::One,
                                        _ => RepeatMode::Off,
                                    });
                                let mut t_state = transport.lock().unwrap();
                                t_state.shuffle = shuffle;
                                t_state.repeat = repeat;
                            }
                            for (id, cover) in images.try_iter() {
                                if id == current.id {
                                    current.art = Some(cover);
                                }
                            }
                            if selected.load(Ordering::Relaxed) == source as u8 {
                                *latest.lock().unwrap() = Some(current.clone());
                            }
                            if current.art.is_none()
                                && last_art.is_none_or(|at| at.elapsed().as_secs() >= 2)
                            {
                                last_art = Some(now);
                                if let Ok(reference) = song
                                    .Thumbnail()
                                    .and_then(|reference| AgileReference::new(&reference))
                                {
                                    let _ = queue.try_send((current.id.clone(), reference));
                                }
                            }
                        }
                    } else {
                        track = None;
                        *latest.lock().unwrap() = None;
                    }
                }
                while let Some(command) = controls
                    .try_recv()
                    .ok()
                    .filter(|_| selected.load(Ordering::Relaxed) == source as u8)
                {
                    match command {
                        Control::Volume(level) => {
                            if write_source_volume(source, level) {
                                transport.lock().unwrap().volume = Some(level.clamp(0.0, 1.0));
                            }
                        }
                        Control::Previous => {
                            if let Ok(op) = session.TrySkipPreviousAsync() {
                                let _ = op.join();
                            }
                        }
                        Control::Toggle => {
                            if let Ok(op) = session.TryTogglePlayPauseAsync() {
                                let _ = op.join();
                            }
                        }
                        Control::Next => {
                            if let Ok(op) = session.TrySkipNextAsync() {
                                let _ = op.join();
                            }
                        }
                        Control::Seek(secs) => {
                            let begin = session
                                .GetTimelineProperties()
                                .ok()
                                .and_then(|t| t.StartTime().ok())
                                .map_or(0, |t| t.Duration);
                            let target_ticks =
                                begin + (secs.max(0.0) * 10_000_000.0).round() as i64;
                            if let Ok(op) = session.TryChangePlaybackPositionAsync(target_ticks) {
                                let _ = op.join();
                            }
                        }
                        Control::Shuffle(state) => {
                            if let Ok(op) = session.TryChangeShuffleActiveAsync(state) {
                                let _ = op.join();
                            }
                        }
                        Control::Repeat(mode) => {
                            let native = match mode {
                                RepeatMode::Off => MediaPlaybackAutoRepeatMode::None,
                                RepeatMode::All => MediaPlaybackAutoRepeatMode::List,
                                RepeatMode::One => MediaPlaybackAutoRepeatMode::Track,
                            };
                            if let Ok(op) = session.TryChangeAutoRepeatModeAsync(native) {
                                let _ = op.join();
                            }
                        }
                        Control::ToggleLike => {}
                    }
                }
            } else {
                track = None;
                clock = Clock::default();
                *latest.lock().unwrap() = None;
                while let Some(command) = controls
                    .try_recv()
                    .ok()
                    .filter(|_| selected.load(Ordering::Relaxed) == source as u8)
                {
                    if let Control::Volume(level) = command {
                        if write_source_volume(source, level) {
                            transport.lock().unwrap().volume = Some(level.clamp(0.0, 1.0));
                        }
                    }
                }
            }
            if last_vol_poll.elapsed() >= Duration::from_millis(500) {
                last_vol_poll = Instant::now();
                if let Some(vol) = read_source_volume(source) {
                    transport.lock().unwrap().volume = Some(vol);
                }
            }
            thread::sleep(Duration::from_millis(215));
        }
    });
}
}

#[cfg(windows)]
pub use win_playback::start;

#[cfg(target_os = "macos")]
#[path = "playback_macos.rs"]
mod mac_playback;

#[cfg(target_os = "macos")]
pub use mac_playback::start;

fn fold_latin(c: char) -> char {
    match c {
        'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' | 'ā' => 'a',
        'é' | 'è' | 'ê' | 'ë' | 'ē' => 'e',
        'í' | 'ì' | 'î' | 'ï' | 'ī' => 'i',
        'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' | 'ō' => 'o',
        'ú' | 'ù' | 'û' | 'ü' | 'ū' => 'u',
        'ñ' | 'ń' => 'n',
        'ç' | 'ć' | 'č' => 'c',
        'ý' | 'ÿ' => 'y',
        'ž' | 'ź' | 'ż' => 'z',
        'š' | 'ś' => 's',
        'ř' => 'r',
        'ł' => 'l',
        _ => c,
    }
}

pub(crate) fn normalized(s: &str) -> String {
    s.chars()
        .filter(|c| !('\u{0300}'..='\u{036f}').contains(c))
        .flat_map(char::to_lowercase)
        .map(fold_latin)
        .filter(|c| c.is_alphanumeric())
        .collect()
}

fn local_lyrics(folder: &Path, track: &Track) -> Option<Lyrics> {
    let title = normalized(&track.row.title);
    let artist = normalized(&track.row.artist);
    let keys = [
        format!("{artist}{title}"),
        format!("{title}{artist}"),
        title,
    ];
    let mut fallback = None;
    for extension in ["yaml", "yml", "ttml", "lrc"] {
        for entry in fs::read_dir(folder).ok()?.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let Some((name, suffix)) = name.rsplit_once('.') else {
                continue;
            };
            if !suffix.eq_ignore_ascii_case(extension)
                || !keys.contains(&normalized(name.trim_end_matches(".lyricsfile")))
            {
                continue;
            }
            if entry.metadata().is_ok_and(|meta| meta.len() <= 450_000) {
                if let Ok(raw) = fs::read_to_string(entry.path()) {
                    let found = match extension {
                        "lrc" => timing::lrc_with_duration(&raw, track.duration),
                        "ttml" => timing::ttml(&raw),
                        _ => timing::yaml(&raw),
                    };
                    if !found.lines.is_empty() {
                        return Some(found);
                    }
                    if found.has_lines() && fallback.is_none() {
                        fallback = Some(found);
                    }
                }
            }
        }
    }
    fallback
}

fn catalog_identity(row: &Row) -> Row {
    let mut title = row.title.trim();
    let mut artist = row.artist.trim();
    if let Some((credit, suffix)) = artist.rsplit_once(" - ") {
        if suffix.eq_ignore_ascii_case("topic") {
            artist = credit.trim();
        }
    }
    while let Some(at) = title.rfind(['(', '[']) {
        let tag = title[at..]
            .trim_matches(['(', ')', '[', ']'])
            .trim()
            .to_lowercase();
        if ![
            "official music video",
            "official video",
            "official audio",
            "lyric video",
            "official lyric video",
            "lyrics",
            "visualizer",
        ]
        .contains(&tag.as_str())
        {
            break;
        }
        title = title[..at].trim_end();
    }
    if let Some((credit, name)) = title.split_once(" - ") {
        if artist.is_empty() || normalized(credit) == normalized(artist).trim_end_matches("vevo") {
            artist = credit.trim();
            title = name.trim();
        }
    }
    Row {
        title: title.into(),
        artist: artist.into(),
    }
}

pub(crate) fn strip_feature_tags(title: &str) -> &str {
    let mut current = title.trim();
    while let Some(at) = current.rfind(['(', '[']) {
        let inner = current[at..]
            .trim_matches(['(', ')', '[', ']'])
            .trim()
            .to_ascii_lowercase();
        if ["feat.", "feat ", "ft.", "ft ", "featuring ", "with "]
            .iter()
            .any(|prefix| inner.starts_with(prefix))
        {
            current = current[..at].trim_end();
        } else {
            break;
        }
    }
    let lower = current.to_ascii_lowercase();
    for sep in [" - feat. ", " - ft. ", " - with ", " feat. ", " ft. "] {
        if let Some(pos) = lower.find(sep) {
            current = current[..pos].trim_end();
            break;
        }
    }
    current
}

fn lead_credit(artist: &str) -> &str {
    let lower = artist.to_ascii_lowercase();
    [";", "/", " feat. ", " feat ", " ft. ", " featuring ", " with "]
        .iter()
        .filter_map(|split| lower.find(split))
        .min()
        .map_or(artist, |end| &artist[..end])
        .trim()
}

pub(crate) fn primary_artist(artist: &str) -> &str {
    let lead = lead_credit(artist);
    if let Some((head, tail)) = lead.split_once(',') {
        let after = tail.trim_start().to_ascii_lowercase();
        if !head.trim().is_empty() && !after.starts_with("the ") && !after.starts_with("wind") {
            return head.trim();
        }
    }
    lead
}

pub(crate) fn title_match(item_title: &str, track_title: &str) -> Option<u8> {
    let exact_item = normalized(item_title);
    let exact_track = normalized(track_title);
    if exact_track.is_empty() {
        return None;
    }
    if exact_item == exact_track {
        return Some(0);
    }
    let core_item = normalized(strip_feature_tags(item_title));
    let core_track = normalized(strip_feature_tags(track_title));
    (!core_track.is_empty() && core_item == core_track).then_some(1)
}

pub(crate) fn artist_match(item_artist: &str, track_artist: &str) -> Option<u8> {
    let exact_track = normalized(track_artist);
    if exact_track.is_empty() {
        return Some(0);
    }
    let exact_item = normalized(item_artist);
    if exact_item == exact_track
        || normalized(lead_credit(item_artist)) == normalized(lead_credit(track_artist))
    {
        return Some(0);
    }
    let prim_item = normalized(primary_artist(item_artist));
    let prim_track = normalized(primary_artist(track_artist));
    (!prim_track.is_empty() && prim_item == prim_track).then_some(1)
}

fn matching_rows<'a>(rows: &'a Value, track: &Track) -> Vec<&'a Value> {
    let album = normalized(&track.album);
    let mut ranked: Vec<_> = rows
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let t_rank = title_match(item["trackName"].as_str().unwrap_or(""), &track.row.title)?;
            let a_rank = artist_match(
                item["artistName"].as_str().unwrap_or(""),
                &track.row.artist,
            )?;
            let duration_ok = track.duration < 1.0
                || item["duration"]
                    .as_f64()
                    .is_some_and(|seconds| (seconds - track.duration).abs() < 8.0);
            duration_ok.then_some((item, t_rank + a_rank))
        })
        .collect();
    let same_album = |item: &Value| {
        !album.is_empty() && normalized(item["albumName"].as_str().unwrap_or("")) == album
    };
    if track.duration < 1.0 && ranked.iter().any(|(item, _)| same_album(item)) {
        // Before playback reports a duration, the album may be the only way
        // to distinguish a studio recording from a live version of the same title.
        ranked.retain(|(item, _)| same_album(item));
    }
    ranked.sort_by_key(|(item, meta_rank)| {
        (
            item["hasWordSync"].as_bool() != Some(true),
            *meta_rank,
            !same_album(item),
            if track.duration >= 1.0 {
                ((item["duration"].as_f64().unwrap_or_default() - track.duration).abs() * 10.)
                    as u32
            } else {
                0
            },
        )
    });
    ranked.into_iter().map(|(item, _)| item).collect()
}

fn catalog_lyrics(value: &Value, duration: f64) -> Lyrics {
    let mut lyrics = value["lyricsfile"]
        .as_str()
        .map(|raw| timing::yaml_with_duration(raw, duration))
        .unwrap_or_default();
    if lyrics.lines.is_empty() {
        if let Some(lrc) = value["syncedLyrics"].as_str() {
            let alternate = timing::lrc_with_duration(lrc, duration);
            if !alternate.lines.is_empty() || !lyrics.has_lines() {
                lyrics = alternate;
            }
        }
    }
    lyrics
}

#[cfg(test)]
fn online_lyrics(agent: &ureq::Agent, track: &Track) -> Result<Lyrics, ureq::Error> {
    online_lyrics_fast(agent, track, &AtomicBool::new(false))
}

fn online_lyrics_fast(
    agent: &ureq::Agent,
    track: &Track,
    stop: &AtomicBool,
) -> Result<Lyrics, ureq::Error> {
    if stop.load(Ordering::Relaxed) {
        return Ok(Lyrics::default());
    }
    let read = |url: url::Url| -> Result<Value, ureq::Error> {
        if stop.load(Ordering::Relaxed) {
            return Ok(Value::Null);
        }
        match agent.get(url.as_str()).call() {
            Ok(mut response) => response
                .body_mut()
                .with_config()
                .limit(4 * 1024 * 1024)
                .read_json(),
            Err(ureq::Error::StatusCode(404)) => Ok(Value::Null),
            Err(error) => Err(error),
        }
    };
    let mut fallback = Lyrics::default();

    // 1. Exact record lookup (/api/get), matching the previous Electron lyrics provider.
    if !track.row.title.is_empty() && !track.row.artist.is_empty() {
        let mut exact_url = url::Url::parse("https://lrclib.net/api/get").unwrap();
        {
            let mut pairs = exact_url.query_pairs_mut();
            pairs
                .append_pair("track_name", &track.row.title)
                .append_pair("artist_name", primary_artist(&track.row.artist));
            if !track.album.is_empty() {
                pairs.append_pair("album_name", &track.album);
            }
            if track.duration >= 1.0 {
                pairs.append_pair("duration", &track.duration.round().to_string());
            }
        }
        if let Ok(exact) = read(exact_url) {
            if exact.is_object() && exact["instrumental"].as_bool() != Some(true) {
                let dur = exact["duration"].as_f64().unwrap_or(track.duration);
                let lyrics = catalog_lyrics(&exact, dur);
                if exact["hasWordSync"].as_bool() == Some(true) && !lyrics.lines.is_empty() {
                    return Ok(lyrics);
                }
                if !lyrics.lines.is_empty() {
                    return Ok(lyrics);
                }
                if lyrics.has_lines() {
                    fallback = lyrics;
                }
            }
        }
    }

    let run_search = |fallback: &mut Lyrics,
                      title_q: &str,
                      artist_q: Option<&str>,
                      q_free: Option<&str>|
     -> Result<(Option<Lyrics>, bool), ureq::Error> {
        let build_url = |route: &str| {
            let mut url = url::Url::parse("https://lrclib.net/api/")
                .unwrap()
                .join(route)
                .unwrap();
            let mut pairs = url.query_pairs_mut();
            if let Some(q) = q_free {
                pairs.append_pair("q", q);
            } else {
                pairs.append_pair("track_name", title_q);
                if let Some(artist) = artist_q.filter(|a| !a.is_empty()) {
                    pairs.append_pair("artist_name", artist);
                }
            }
            drop(pairs);
            url
        };
        let rows = match read(build_url("search")) {
            Ok(v) if v.is_array() => v,
            Ok(_) => read(build_url("v2/search"))?,
            Err(ureq::Error::StatusCode(405)) => read(build_url("v2/search"))?,
            Err(err) => return Err(err),
        };
        let candidates = matching_rows(&rows, track);
        let any_matched = !candidates.is_empty();
        for row in candidates.into_iter().take(6) {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            if row["instrumental"].as_bool() == Some(true) {
                continue;
            }
            if fallback.has_lines() && row["hasWordSync"].as_bool() == Some(false) {
                break;
            }
            let record;
            let data = if row["lyricsfile"].is_string() || row["syncedLyrics"].is_string() {
                row
            } else if let Some(id) = row["id"].as_u64() {
                let url = url::Url::parse(&format!("https://lrclib.net/api/get/{id}")).unwrap();
                match read(url) {
                    Ok(value) if value.is_object() => {
                        record = value;
                        &record
                    }
                    Ok(_) => continue,
                    Err(error) if !fallback.has_lines() => return Err(error),
                    Err(_) => break,
                }
            } else {
                continue;
            };
            let duration = data["duration"].as_f64().unwrap_or(track.duration);
            let lyrics = catalog_lyrics(data, duration);
            if !lyrics.lines.is_empty() {
                return Ok((Some(lyrics), true));
            }
            if !fallback.has_lines() && lyrics.has_lines() {
                *fallback = lyrics;
            }
        }
        Ok((None, any_matched))
    };

    // 2. Primary search using LRCLIB search (or v2/search fallback).
    if stop.load(Ordering::Relaxed) {
        return Ok(fallback);
    }
    let primary = primary_artist(&track.row.artist);
    let (found, matched) = run_search(&mut fallback, &track.row.title, Some(primary), None)?;
    if let Some(word_synced) = found {
        return Ok(word_synced);
    }

    // 3. Fallback search stripping "(feat. ...)" / "(with ...)" when LRCLIB indexes the bare title.
    if stop.load(Ordering::Relaxed) {
        return Ok(fallback);
    }
    let core_title = strip_feature_tags(&track.row.title);
    if !core_title.is_empty() && (core_title != track.row.title || !matched) {
        if let Ok((found2, matched2)) = run_search(&mut fallback, core_title, Some(primary), None) {
            if let Some(word_synced) = found2 {
                return Ok(word_synced);
            }
            if !matched && !matched2 && !fallback.has_lines() && !primary.is_empty() {
                let query = format!("{primary} {core_title}");
                if let Ok((found3, _)) = run_search(&mut fallback, "", None, Some(&query)) {
                    if let Some(word_synced) = found3 {
                        return Ok(word_synced);
                    }
                }
            }
        }
    } else if !matched && !fallback.has_lines() && !primary.is_empty() {
        let query = format!("{primary} {}", track.row.title);
        if let Ok((found3, _)) = run_search(&mut fallback, "", None, Some(&query)) {
            if let Some(word_synced) = found3 {
                return Ok(word_synced);
            }
        }
    }

    Ok(fallback)
}

fn unison_query(agent: &ureq::Agent, title: &str, artist: &str, track: &Track) -> Option<Lyrics> {
    let mut request = url::Url::parse("https://unison.betterlyrics.org/lyrics").ok()?;
    let length = track.duration.round().to_string();
    request.query_pairs_mut().extend_pairs([
        ("song", title),
        ("artist", artist),
        ("duration", &length),
    ]);
    let response: Value = agent
        .get(request.as_str())
        .header(
            "User-Agent",
            concat!(
                "Ultratone/",
                env!("CARGO_PKG_VERSION"),
                " (word-synced visualizer)"
            ),
        )
        .call()
        .ok()?
        .body_mut()
        .with_config()
        .limit(460_000)
        .read_json()
        .ok()?;
    let data = &response["data"];
    if data["syncType"].as_str()? != "richsync"
        || response["matchedBy"]
            .as_str()
            .or(data["matchedBy"].as_str())
            == Some("linked_video")
        || title_match(data["song"].as_str()?, &track.row.title).is_none()
    {
        return None;
    }
    let raw = data["lyrics"].as_str()?;
    let mut lyrics = match data["format"].as_str()? {
        "ttml" => timing::ttml(raw),
        "lrc" => timing::lrc(raw),
        _ => return None,
    };
    if lyrics.lines.is_empty() {
        return None;
    }
    let segment = |raw: &str, max: usize| {
        !raw.is_empty()
            && raw.len() <= max
            && raw
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    };
    let video = data["videoId"]
        .as_str()
        .filter(|id| id.len() == 11 && segment(id, 11))?;
    let curator = data["submitter"]["keyId"]
        .as_str()
        .filter(|id| segment(id, 96))?;
    let submitter = data["submitter"]["displayName"].as_str()?.trim();
    if submitter.is_empty() {
        return None;
    }
    lyrics.credits = vec![
        timing::Credit {
            label: "Lyrics from Unison".into(),
            url: Some(format!("https://unison.betterlyrics.org/song/{video}")),
        },
        timing::Credit {
            label: format!(
                "Submitted by {}",
                submitter.chars().take(60).collect::<String>()
            ),
            url: Some(format!("https://unison.betterlyrics.org/curator/{curator}")),
        },
    ];
    Some(lyrics)
}

fn unison_fast(agent: &ureq::Agent, track: &Track, stop: &AtomicBool) -> Option<Lyrics> {
    if track.duration < 2.0 || stop.load(Ordering::Relaxed) {
        return None;
    }
    let core = strip_feature_tags(&track.row.title);
    let prim = primary_artist(&track.row.artist);
    if !core.is_empty() && !prim.is_empty() && (core != track.row.title || prim != track.row.artist)
    {
        if let Some(found) = unison_query(agent, core, prim, track) {
            return Some(found);
        }
        if stop.load(Ordering::Relaxed) {
            return None;
        }
    }
    unison_query(agent, &track.row.title, &track.row.artist, track)
}

pub type LyricRequests = Arc<Mutex<Option<Track>>>;
pub struct LyricReply {
    pub id: String,
    pub duration: f64,
    pub lyrics: Arc<Lyrics>,
    pub retry: bool,
}

pub fn same_duration(a: f64, b: f64) -> bool {
    (a < 1.0 && b < 1.0) || (a >= 1.0 && b >= 1.0 && (a - b).abs() <= 3.0)
}

pub fn lyric_worker(folder: PathBuf, latest: LyricRequests, results: SyncSender<LyricReply>) {
    enum RaceOutcome {
        Lyrics(Option<Lyrics>),
        Catalog(Result<Lyrics, ureq::Error>),
    }

    thread::spawn(move || {
        let fast_agent = crate::http_agent_with_timeout(3);
        let mut spicy = crate::spicy::Provider::from_env();
        let constelyric = crate::lyric_sources::Provider::new();
        let mut cache: VecDeque<(String, f64, Arc<Lyrics>, Instant)> = VecDeque::new();
        loop {
            let next = latest.lock().unwrap().take();
            if let Some(mut track) = next {
                if let Some((_, _, lyrics, _)) = cache.iter().find(|(id, duration, _, at)| {
                    *id == track.id
                        && same_duration(*duration, track.duration)
                        && at.elapsed().as_secs() < 900
                }) {
                    let _ = results.send(LyricReply {
                        id: track.id,
                        duration: track.duration,
                        lyrics: lyrics.clone(),
                        retry: false,
                    });
                } else {
                    let mut found = local_lyrics(&folder, &track);
                    let mut aborted = false;
                    track.row = catalog_identity(&track.row);
                    if found.as_ref().is_none_or(|lyrics| lyrics.lines.is_empty())
                        && !track.row.artist.is_empty()
                    {
                        if let Some(exact) = spicy
                            .as_mut()
                            .and_then(|provider| provider.lyrics(&fast_agent, &track))
                        {
                            found = Some(exact);
                        }
                    }
                    let mut catalog_err = false;
                    if found.as_ref().is_none_or(|lyrics| lyrics.lines.is_empty())
                        && !track.row.artist.is_empty()
                    {
                        let stop = Arc::new(AtomicBool::new(false));
                        let (tx, rx) = mpsc::channel();
                        {
                            let tx = tx.clone();
                            let agent = fast_agent.clone();
                            let track = track.clone();
                            let stop = stop.clone();
                            let provider = constelyric.clone();
                            thread::spawn(move || {
                                let _ = tx.send(RaceOutcome::Lyrics(
                                    provider.lyrics_fast(&agent, &track, &stop),
                                ));
                            });
                        }
                        {
                            let tx = tx.clone();
                            let agent = fast_agent.clone();
                            let track = track.clone();
                            let stop = stop.clone();
                            thread::spawn(move || {
                                let _ = tx.send(RaceOutcome::Catalog(online_lyrics_fast(
                                    &agent, &track, &stop,
                                )));
                            });
                        }
                        {
                            let agent = fast_agent.clone();
                            let track = track.clone();
                            let stop = stop.clone();
                            thread::spawn(move || {
                                let _ = tx.send(RaceOutcome::Lyrics(unison_fast(
                                    &agent, &track, &stop,
                                )));
                            });
                        }

                        let mut remaining = 3;
                        while remaining > 0 {
                            if latest.lock().unwrap().is_some() {
                                stop.store(true, Ordering::Relaxed);
                                aborted = true;
                                break;
                            }
                            match rx.recv_timeout(Duration::from_millis(25)) {
                                Ok(RaceOutcome::Lyrics(Some(lyrics))) => {
                                    let word_sync = !lyrics.lines.is_empty();
                                    if word_sync || found.as_ref().is_none_or(|l| !l.has_lines()) {
                                        found = Some(lyrics);
                                    }
                                    if word_sync {
                                        stop.store(true, Ordering::Relaxed);
                                        break;
                                    }
                                    remaining -= 1;
                                }
                                Ok(RaceOutcome::Lyrics(None)) => remaining -= 1,
                                Ok(RaceOutcome::Catalog(Ok(catalog))) => {
                                    let word_sync = !catalog.lines.is_empty();
                                    if word_sync
                                        || (catalog.has_lines()
                                            && found.as_ref().is_none_or(|l| !l.has_lines()))
                                    {
                                        found = Some(catalog);
                                    }
                                    if word_sync {
                                        stop.store(true, Ordering::Relaxed);
                                        break;
                                    }
                                    remaining -= 1;
                                }
                                Ok(RaceOutcome::Catalog(Err(_))) => {
                                    catalog_err = true;
                                    remaining -= 1;
                                }
                                Err(mpsc::RecvTimeoutError::Timeout) => {}
                                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            }
                        }
                        stop.store(true, Ordering::Relaxed);
                    }
                    if aborted {
                        continue;
                    }
                    let retry = catalog_err && found.as_ref().is_none_or(|l| !l.has_lines());
                    let lyrics = Arc::new(found.unwrap_or_default());
                    if lyrics.has_lines() && !retry {
                        cache.push_back((
                            track.id.clone(),
                            track.duration,
                            lyrics.clone(),
                            Instant::now(),
                        ));
                        if cache.len() > 64 {
                            cache.pop_front();
                        }
                    }
                    let _ = results.send(LyricReply {
                        id: track.id,
                        duration: track.duration,
                        lyrics,
                        retry,
                    });
                }
            }
            thread::sleep(Duration::from_millis(20));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn match_recording_with_delayed_album_or_duration() {
        let mut track = Track {
            id: "track".into(),
            row: Row {
                title: "Lover’s Rock".into(),
                artist: "TV Girl".into(),
            },
            album: "French Exit".into(),
            duration: 0.0,
            position: Position::default(),
            spotify: false,
            art: None,
            canvas_url: None,
        };
        let rows = json!([
            {"id":1,"trackName":"Lovers Rock","artistName":"TV Girl","albumName":"Live","duration":245,"hasWordSync":true},
            {"id":2,"trackName":"Lovers Rock","artistName":"TV Girl","albumName":"French Exit","duration":214,"hasWordSync":false},
            {"id":3,"trackName":"Lovers Rock","artistName":"Another Artist","albumName":"French Exit","duration":214,"hasWordSync":true},
            {"id":4,"trackName":"Lovers Rock","artistName":"TV Girl","albumName":"TV Girl","duration":214,"hasWordSync":true}
        ]);
        let ids = |track: &Track| {
            matching_rows(&rows, track)
                .into_iter()
                .map(|row| row["id"].as_i64().unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&track), vec![2]);
        track.album.clear();
        track.duration = 213.7;
        assert_eq!(ids(&track), vec![4, 2]);
        assert!(!same_duration(0., track.duration));
        assert!(same_duration(214., track.duration));
    }

    #[test]
    fn matches_four_second_offset_and_multi_artist_tracks_preferring_word_sync() {
        let track = Track {
            id: "omh".into(),
            row: Row {
                title: "One More Hour".into(),
                artist: "Tame Impala".into(),
            },
            album: "The Slow Rush".into(),
            duration: 429.0,
            position: Position::default(),
            spotify: true,
            art: None,
            canvas_url: None,
        };
        let rows = json!([
            {"id":18980223,"trackName":"One More Hour","artistName":"Tame Impala","albumName":"The Slow Rush","duration":428.1,"hasWordSync":false},
            {"id":6656713,"trackName":"One More Hour","artistName":"Tame Impala","albumName":"tameimpalaVEVO","duration":433.0,"hasWordSync":true},
            {"id":999,"trackName":"One More Hour","artistName":"Tame Impala","albumName":"Live","duration":441.0,"hasWordSync":true}
        ]);
        let matched: Vec<_> = matching_rows(&rows, &track)
            .into_iter()
            .map(|row| row["id"].as_i64().unwrap())
            .collect();
        // 433.0s word-sync (+4s < 8s) beats 428.1s line-only, while +12s is rejected.
        assert_eq!(matched, vec![6656713, 18980223]);

        let dracula = Track {
            id: "drac".into(),
            row: Row {
                title: "Dracula (with JENNIE)".into(),
                artist: "Tame Impala, JENNIE".into(),
            },
            album: "Dracula (with JENNIE)".into(),
            duration: 206.0,
            position: Position::default(),
            spotify: true,
            art: None,
            canvas_url: None,
        };
        let drac_rows = json!([
            {"id":41094600,"trackName":"Dracula (with JENNIE)","artistName":"Tame Impala","albumName":"Garde la pêche !","duration":209.0,"hasWordSync":true},
            {"id":41090517,"trackName":"Dracula","artistName":"Tame Impala/JENNIE","albumName":"Dracula (with JENNIE)","duration":210.0,"hasWordSync":true}
        ]);
        let drac_ids: Vec<_> = matching_rows(&drac_rows, &dracula)
            .into_iter()
            .map(|row| row["id"].as_i64().unwrap())
            .collect();
        // Both match with hasWordSync + rank 1; matching album ("Dracula (with JENNIE)") wins.
        assert_eq!(drac_ids, vec![41090517, 41094600]);
        assert_eq!(primary_artist("Tyler, The Creator"), "Tyler, The Creator");
        assert_eq!(primary_artist("Don Toliver, Tame Impala, FKA twigs"), "Don Toliver");
        assert_eq!(normalized("Beyoncé & Rosalía"), "beyoncerosalia");
    }

    #[test]
    fn browser_metadata_and_line_only_catalog_records() {
        let row = catalog_identity(&Row {
            title: "Tame Impala - Reality In Motion (Official Audio)".into(),
            artist: "TameImpalaVEVO".into(),
        });
        assert_eq!(
            row,
            Row {
                title: "Reality In Motion".into(),
                artist: "Tame Impala".into()
            }
        );
        let marked_live = catalog_identity(&Row {
            title: "Song (Live)".into(),
            artist: "Artist - Topic".into(),
        });
        assert_eq!(
            marked_live,
            Row {
                title: "Song (Live)".into(),
                artist: "Artist".into()
            }
        );
        let lyrics = catalog_lyrics(
            &json!({
                "lyricsfile":"lines:\n- {text: A line, start_ms: 2000, end_ms: 4200}", "syncedLyrics":""
            }),
            10.,
        );
        assert_eq!(lyrics.line_at(2.0), Some("A line"));
        assert_eq!(lyrics.line_at(4.2), None);
        assert!(lyrics.active(3.).is_none());
    }
    #[test]
    #[ignore = "requires the live LRCLIB API"]
    fn live_catalog_word_timing() {
        let agent = crate::http_agent();
        for (title, artist, album, duration) in [
            ("Lovers Rock", "TV Girl", "French Exit", 213.7),
            ("Reality In Motion", "Tame Impala", "Currents", 248.0),
            ("One More Hour", "Tame Impala", "The Slow Rush", 429.0),
            ("Breathe Deeper", "Tame Impala", "The Slow Rush", 369.0),
            ("Loser", "Tame Impala", "Deadbeat", 219.0),
            ("Dracula (with JENNIE)", "Tame Impala, JENNIE", "Dracula (with JENNIE)", 206.0),
            ("Ride", "Twenty One Pilots", "Blurryface", 214.5),
            ("Redbone", "Childish Gambino", "Awaken, My Love!", 326.9),
            ("Sweater Weather", "The Neighbourhood", "I Love You.", 240.4),
        ] {
            let track = Track {
                id: title.into(),
                row: Row {
                    title: title.into(),
                    artist: artist.into(),
                },
                album: album.into(),
                duration,
                position: Position::default(),
                spotify: true,
                art: None,
                canvas_url: None,
            };
            let lyrics =
                online_lyrics(&agent, &track).unwrap_or_else(|err| panic!("{title}: {err:?}"));
            let words: usize = lyrics.lines.iter().map(|line| line.words.len()).sum();
            println!("{title}: {words} timed words");
            assert!(words > 40, "{title}");
        }
    }
    #[test]
    fn repeated_snapshot_pause_and_backward_seek() {
        let mut clock = Clock::default();
        let now = Instant::now();
        let utc = 134_000_000_000_000_000;
        let first = clock.update(80_000_000, utc - 5_000_000, true, 1.0, now, utc);
        assert_eq!(first.at(now), 8.5);
        let later = now + Duration::from_secs(2);
        let repeated = clock.update(
            80_000_000,
            utc - 5_000_000,
            true,
            1.0,
            later,
            utc + 20_000_000,
        );
        assert_eq!(repeated.observed, now);
        let paused = clock.update(
            80_000_000,
            utc - 5_000_000,
            false,
            1.0,
            later,
            utc + 20_000_000,
        );
        assert_eq!(paused.at(later + Duration::from_secs(3)), 10.5);
        let sought = clock.update(
            12_000_000,
            utc + 20_000_000,
            false,
            1.0,
            later,
            utc + 20_000_000,
        );
        assert_eq!(sought.at(later), 1.2);
    }
}
