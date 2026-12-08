use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    thread,
    time::{Duration, Instant},
};
use url::Url;

pub(crate) fn target_dimensions(width: u32, height: u32) -> (u32, u32) {
    const MAX_SIDE: u32 = 1920;
    if width <= MAX_SIDE && height <= MAX_SIDE {
        return (width, height);
    }
    let scale = (MAX_SIDE as f64 / width as f64).min(MAX_SIDE as f64 / height as f64);
    let even = |n: f64| ((n.round() as u32) & !1).max(2);
    (even(width as f64 * scale), even(height as f64 * scale))
}

#[cfg(target_os = "macos")]
#[path = "wallpaper_video_macos.rs"]
mod backend;

#[cfg(windows)]
mod backend {
    use super::{target_dimensions, VideoFrame};
    use std::{
        mem::ManuallyDrop,
        os::windows::ffi::OsStrExt,
        path::Path,
    };
    use windows::{
        core::{s, w, Interface, GUID, HRESULT, PCWSTR},
        Win32::{
            Foundation::{FreeLibrary, E_FAIL, HMODULE},
            Media::MediaFoundation::*,
            System::{
                Com::StructuredStorage::{
                    PropVariantClear, PropVariantToInt64, PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0,
                    PROPVARIANT_0_0_0,
                },
                LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
                Variant::VT_I8,
            },
        },
    };

type MfStart = unsafe extern "system" fn(u32, u32) -> HRESULT;
type MfStop = unsafe extern "system" fn() -> HRESULT;
type CreateAttributes = unsafe extern "system" fn(*mut Option<IMFAttributes>, u32) -> HRESULT;
type CreateType = unsafe extern "system" fn(*mut Option<IMFMediaType>) -> HRESULT;
type CreateReader = unsafe extern "system" fn(
    PCWSTR,
    *mut std::ffi::c_void,
    *mut Option<IMFSourceReader>,
) -> HRESULT;

struct Library(HMODULE);

impl Library {
    fn open(name: PCWSTR) -> windows::core::Result<Self> {
        unsafe { LoadLibraryExW(name, None, LOAD_LIBRARY_SEARCH_SYSTEM32).map(Self) }
    }
    fn symbol(
        &self,
        name: windows::core::PCSTR,
    ) -> windows::core::Result<unsafe extern "system" fn() -> isize> {
        unsafe { GetProcAddress(self.0, name).ok_or_else(windows::core::Error::from_thread) }
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        unsafe {
            let _ = FreeLibrary(self.0);
        }
    }
}

pub struct Api {
    _platform: Library,
    _reader: Library,
    shutdown: MfStop,
    attributes: CreateAttributes,
    media_type: CreateType,
    reader: CreateReader,
}

impl Api {
    pub fn init_thread() -> Result<(), String> {
        wasapi::initialize_mta()
            .ok()
            .map_err(|_| "Could not initialize Windows media playback.".into())
    }
    pub fn open() -> Result<Self, String> {
        let platform = Library::open(w!("mfplat.dll")).map_err(|e| e.to_string())?;
        let reader = Library::open(w!("mfreadwrite.dll")).map_err(|e| e.to_string())?;
        unsafe {
            let start: MfStart = std::mem::transmute(platform.symbol(s!("MFStartup")).map_err(|e| e.to_string())?);
            let shutdown = std::mem::transmute(platform.symbol(s!("MFShutdown")).map_err(|e| e.to_string())?);
            let attributes = std::mem::transmute(platform.symbol(s!("MFCreateAttributes")).map_err(|e| e.to_string())?);
            let media_type = std::mem::transmute(platform.symbol(s!("MFCreateMediaType")).map_err(|e| e.to_string())?);
            let create_reader =
                std::mem::transmute(reader.symbol(s!("MFCreateSourceReaderFromURL")).map_err(|e| e.to_string())?);
            start(MF_VERSION, MFSTARTUP_FULL).ok().map_err(|e| e.to_string())?;
            Ok(Self {
                _platform: platform,
                _reader: reader,
                shutdown,
                attributes,
                media_type,
                reader: create_reader,
            })
        }
    }
}

impl Drop for Api {
    fn drop(&mut self) {
        unsafe {
            let _ = (self.shutdown)();
        }
    }
}

pub struct Video {
    reader: IMFSourceReader,
    width: u32,
    height: u32,
    stride: i32,
    pub duration: Option<f64>,
    last: f64,
    next: Option<(f64, IMFSample)>,
}

const STREAM: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

impl Video {
    pub fn open(api: &Api, path: &Path) -> Result<Self, String> {
        Self::open_win(api, path).map_err(|_| "Could not open that video (unsupported format or missing codec).".into())
    }
    fn open_win(api: &Api, path: &Path) -> windows::core::Result<Self> {
        unsafe {
            let mut attributes = None;
            (api.attributes)(&mut attributes, 2).ok()?;
            let attributes = attributes.ok_or(E_FAIL)?;
            attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
            let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
            let mut source = None;
            (api.reader)(PCWSTR(name.as_ptr()), attributes.as_raw(), &mut source).ok()?;
            let reader = source.ok_or(E_FAIL)?;
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            reader.SetStreamSelection(STREAM, true)?;
            let mut media = None;
            (api.media_type)(&mut media).ok()?;
            let media = media.ok_or(E_FAIL)?;
            media.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            media.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            let native = reader
                .GetNativeMediaType(STREAM, 0)?
                .GetUINT64(&MF_MT_FRAME_SIZE)?;
            let (w, h) = ((native >> 32) as u32, native as u32);
            if w == 0 || h == 0 || w > 8192 || h > 8192 {
                return Err(E_FAIL.into());
            }
            let (sw, sh) = target_dimensions(w, h);
            let scaled = ((sw as u64) << 32) | (sh as u64);
            media.SetUINT64(&MF_MT_FRAME_SIZE, scaled)?;
            if reader.SetCurrentMediaType(STREAM, None, &media).is_err() {
                if w > 4096 || h > 4096 {
                    return Err(E_FAIL.into());
                }
                media.SetUINT64(&MF_MT_FRAME_SIZE, native)?;
                reader.SetCurrentMediaType(STREAM, None, &media)?;
            }
            let current = reader.GetCurrentMediaType(STREAM)?;
            let size = current.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let (width, height) = ((size >> 32) as u32, size as u32);
            if width == 0 || height == 0 || width > 4096 || height > 4096 {
                return Err(E_FAIL.into());
            }
            let stride = current
                .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                .map(|n| n as i32)
                .unwrap_or(-(width as i32 * 4));
            let duration = reader
                .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
                .ok()
                .and_then(|mut length| {
                    let seconds = PropVariantToInt64(&length);
                    let _ = PropVariantClear(&mut length);
                    seconds.ok().map(|s| s as f64 / 10_000_000.0)
                })
                .filter(|&d| (0.06..=86_400.0).contains(&d));
            Ok(Self {
                reader,
                width,
                height,
                stride,
                duration,
                last: -1.0,
                next: None,
            })
        }
    }

    fn seek(&mut self, seconds: f64) -> windows::core::Result<()> {
        let position = PROPVARIANT {
            Anonymous: PROPVARIANT_0 {
                Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                    vt: VT_I8,
                    Anonymous: PROPVARIANT_0_0_0 {
                        hVal: (seconds * 10_000_000.0) as i64,
                    },
                    ..Default::default()
                }),
            },
        };
        unsafe {
            self.reader.SetCurrentPosition(&GUID::zeroed(), &position)?;
        }
        self.last = -1.0;
        self.next = None;
        Ok(())
    }

    fn read(&self) -> windows::core::Result<(Option<(f64, IMFSample)>, bool)> {
        for _ in 0..8 {
            let (mut time, mut flags, mut sample) = (0, 0, None);
            unsafe {
                self.reader.ReadSample(
                    STREAM,
                    0,
                    None,
                    Some(&mut flags),
                    Some(&mut time),
                    Some(&mut sample),
                )?;
            }
            if let Some(sample) = sample {
                return Ok((Some((time as f64 / 10_000_000.0, sample)), false));
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok((None, true));
            }
        }
        Ok((None, false))
    }

    fn image(&self, sample: IMFSample) -> windows::core::Result<VideoFrame> {
        unsafe {
            let buffer = sample.ConvertToContiguousBuffer()?;
            let mut from = std::ptr::null_mut();
            let mut pixels = vec![0; self.width as usize * self.height as usize * 4];
            if let Ok(two_dimensional) = buffer.cast::<IMF2DBuffer>() {
                let mut stride: i32 = 0;
                two_dimensional.Lock2D(&mut from, &mut stride)?;
                if from.is_null() || stride.unsigned_abs() < self.width * 4 {
                    two_dimensional.Unlock2D()?;
                    return Err(E_FAIL.into());
                }
                copy_rgb(from, stride, self.width, &mut pixels);
                two_dimensional.Unlock2D()?;
            } else {
                let mut length = 0;
                buffer.Lock(&mut from, None, Some(&mut length))?;
                if from.is_null()
                    || self.stride.unsigned_abs() < self.width * 4
                    || length < self.stride.unsigned_abs().saturating_mul(self.height)
                {
                    buffer.Unlock()?;
                    return Err(E_FAIL.into());
                }
                if self.stride < 0 {
                    from =
                        from.add(self.stride.unsigned_abs() as usize * (self.height - 1) as usize);
                }
                copy_rgb(from, self.stride, self.width, &mut pixels);
                buffer.Unlock()?;
            }
            Ok(VideoFrame {
                width: self.width,
                height: self.height,
                pixels,
            })
        }
    }

    pub fn frame(&mut self, position: f64) -> Result<(Option<VideoFrame>, bool), String> {
        self.frame_win(position).map_err(|_| "Video decode failed.".into())
    }
    fn frame_win(&mut self, position: f64) -> windows::core::Result<(Option<VideoFrame>, bool)> {
        let mut target = self.duration.map_or(position, |d| position.rem_euclid(d));
        if let Some(_duration) = self.duration {
            if self.last >= 0.0 && (target + 0.06 < self.last || target - self.last > 1.45) {
                self.seek(target)?;
            }
        }
        let mut draw = None;
        let mut wrapped = false;
        for _ in 0..80 {
            if self.next.is_none() {
                let (sample, eos) = self.read()?;
                if eos && draw.is_none() {
                    self.seek(0.0)?;
                    target = 0.0;
                    wrapped = true;
                    let (restarted, _) = self.read()?;
                    self.next = restarted;
                } else {
                    self.next = sample;
                }
            }
            let Some((time, _)) = self.next.as_ref() else {
                break;
            };
            if self.duration.is_some() && *time > target + 0.015 && self.last >= 0.0 {
                break;
            }
            let (time, sample) = self.next.take().unwrap();
            self.last = time;
            draw = Some(sample);
            if self.duration.is_none() || time >= target - 0.02 {
                break;
            }
        }
        Ok((draw.map(|sample| self.image(sample)).transpose()?, wrapped))
    }
}

unsafe fn copy_rgb(from: *const u8, stride: i32, width: u32, pixels: &mut [u8]) {
    for (row, output) in pixels.chunks_exact_mut(width as usize * 4).enumerate() {
        let source =
            std::slice::from_raw_parts(from.offset(row as isize * stride as isize), output.len());
        output.copy_from_slice(source);
    }
}
}
use backend::{Api, Video};

pub struct GifClip {
    frames: Vec<(f64, Arc<VideoFrame>)>,
    duration: f64,
}

impl GifClip {
    pub fn open(path: &Path) -> Result<Option<Self>, String> {
        use image::{codecs::gif::GifDecoder, AnimationDecoder};
        use std::io::BufReader;

        let file = fs::File::open(path).map_err(|_| "Could not open GIF wallpaper.".to_owned())?;
        let decoder =
            GifDecoder::new(BufReader::new(file)).map_err(|_| "Invalid GIF wallpaper.".to_owned())?;
        let mut frames = Vec::new();
        let mut elapsed = 0.0_f64;
        let mut total_bytes: usize = 0;
        const MAX_GIF_BYTES: usize = 256 * 1024 * 1024;

        for frame in decoder.into_frames() {
            let frame = frame.map_err(|_| "Corrupted animated GIF frame.".to_owned())?;
            let (num, den) = frame.delay().numer_denom_ms();
            let raw_ms = if den == 0 { 100.0 } else { num as f64 / den as f64 };
            let step = (if raw_ms < 20.0 { 100.0 } else { raw_ms }) / 1000.0;
            let rgba = frame.into_buffer();
            let (w, h) = rgba.dimensions();
            let size = w as usize * h as usize * 4;
            total_bytes = total_bytes.saturating_add(size);
            if total_bytes > MAX_GIF_BYTES {
                return Err("Animated GIF is too large to keep looping in memory.".into());
            }
            let mut pixels = vec![0_u8; size];
            for (src, dst) in rgba.as_raw().chunks_exact(4).zip(pixels.chunks_exact_mut(4)) {
                dst[0] = src[2];
                dst[1] = src[1];
                dst[2] = src[0];
                dst[3] = 255;
            }
            elapsed += step;
            frames.push((
                elapsed,
                Arc::new(VideoFrame {
                    width: w,
                    height: h,
                    pixels,
                }),
            ));
        }
        if frames.len() <= 1 {
            return Ok(None);
        }
        Ok(Some(Self {
            frames,
            duration: elapsed.max(0.05),
        }))
    }

    pub fn frame_at(&self, position: f64) -> Arc<VideoFrame> {
        let t = position.rem_euclid(self.duration);
        let idx = self
            .frames
            .partition_point(|(end, _)| *end <= t)
            .min(self.frames.len() - 1);
        self.frames[idx].1.clone()
    }
}

const CURRENTS: &[u8] = include_bytes!("../assets/currents.mp4");

pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub enum VideoSource {
    #[default]
    None,
    Currents,
    Custom(PathBuf),
    Canvas(String),
}

#[derive(Default)]
struct State {
    source: VideoSource,
    generation: u64,
    frame: Option<Arc<VideoFrame>>,
}

pub struct VideoPlayer(Arc<(Mutex<State>, Condvar)>);

impl VideoPlayer {
    pub fn start(directory: PathBuf) -> Self {
        let state = Arc::new((Mutex::new(State::default()), Condvar::new()));
        let shared = state.clone();
        thread::spawn(move || worker(directory, &shared));
        Self(state)
    }

    pub fn frame(&self, source: &VideoSource) -> Option<Arc<VideoFrame>> {
        let (state, wake) = &*self.0;
        let mut state = state.lock().unwrap();
        if &state.source != source {
            state.source = source.clone();
            state.generation = state.generation.wrapping_add(1);
            state.frame = None;
            wake.notify_one();
        }
        state.frame.clone()
    }
}

pub fn is_animated_gif(path: &Path) -> Result<bool, String> {
    GifClip::open(path).map(|clip| clip.is_some())
}

pub fn probe_video(path: &Path) -> Result<(), String> {
    let target = path.to_path_buf();
    thread::spawn(move || {
        Api::init_thread()?;
        let api = Api::open()?;
        let mut video = Video::open(&api, &target)?;
        match video.frame(0.0) {
            Ok((Some(_), _)) => Ok(()),
            _ => Err("Could not decode any video frames from that file.".to_owned()),
        }
    })
    .join()
    .map_err(|_| "Video probe thread failed.".to_owned())?
}

fn cached_currents(directory: &Path) -> std::io::Result<PathBuf> {
    fs::create_dir_all(directory)?;
    let file = directory.join(format!("currents-{}.mp4", CURRENTS.len()));
    if fs::metadata(&file).ok().is_none_or(|m| m.len() != CURRENTS.len() as u64) {
        let temp = file.with_extension(format!("{}.tmp", std::process::id()));
        fs::write(&temp, CURRENTS)?;
        fs::rename(temp, &file)?;
    }
    Ok(file)
}

fn cached_canvas(directory: &Path, raw_url: &str) -> std::io::Result<PathBuf> {
    let Ok(parsed) = Url::parse(raw_url) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid canvas url",
        ));
    };
    if parsed.scheme() != "https" || parsed.host_str() != Some("canvaz.scdn.co") {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "untrusted canvas host",
        ));
    }
    fs::create_dir_all(directory)?;
    let name = format!("canvas-{:x}.mp4", Sha256::digest(raw_url.as_bytes()));
    let file = directory.join(&name);
    if fs::metadata(&file).is_ok_and(|m| m.len() > 256) {
        return Ok(file);
    }
    let agent = crate::http_agent_with_timeout(12);
    let mut reply = agent
        .get(raw_url)
        .call()
        .map_err(|_| std::io::Error::other("canvas fetch failed"))?;
    let bytes = reply
        .body_mut()
        .with_config()
        .limit(24 * 1024 * 1024)
        .read_to_vec()
        .map_err(|_| std::io::Error::other("canvas body read failed"))?;
    if bytes.len() <= 256 {
        return Err(std::io::Error::other("empty canvas"));
    }
    let temp = file.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&temp, &bytes)?;
    fs::rename(&temp, &file)?;

    // Keep cached Spotify Canvas clips bounded.
    if let Ok(entries) = fs::read_dir(directory) {
        let mut items: Vec<_> = entries
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                let n = p.file_name()?.to_str()?;
                if n.starts_with("canvas-") && p.extension().is_some_and(|x| x == "mp4") {
                    let mod_at = e.metadata().ok()?.modified().ok()?;
                    Some((mod_at, p))
                } else {
                    None
                }
            })
            .collect();
        if items.len() > 12 {
            items.sort_by_key(|(at, _)| *at);
            for (_, old) in items.iter().take(items.len() - 12) {
                let _ = fs::remove_file(old);
            }
        }
    }
    Ok(file)
}

fn worker(directory: PathBuf, shared: &(Mutex<State>, Condvar)) {
    if Api::init_thread().is_err() {
        return;
    }
    let (state, wake) = shared;
    let mut last = 0;
    loop {
        let state_read = wake
            .wait_while(state.lock().unwrap(), |s| {
                matches!(s.source, VideoSource::None) || s.generation == last
            })
            .unwrap();
        last = state_read.generation;
        let source = state_read.source.clone();
        drop(state_read);

        let path = match source {
            VideoSource::None => continue,
            VideoSource::Currents => match cached_currents(&directory) {
                Ok(path) => path,
                Err(_) => continue,
            },
            VideoSource::Custom(path) => path,
            VideoSource::Canvas(url) => match cached_canvas(&directory, &url) {
                Ok(path) => path,
                Err(_) => continue,
            },
        };

        if path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("gif"))
        {
            let Ok(Some(gif)) = GifClip::open(&path) else {
                continue;
            };
            let start = Instant::now();
            loop {
                let began = Instant::now();
                let frame = gif.frame_at(start.elapsed().as_secs_f64());
                let mut state_read = state.lock().unwrap();
                if state_read.generation != last {
                    break;
                }
                state_read.frame = Some(frame);
                let delay = Duration::from_millis(33).saturating_sub(began.elapsed());
                let (next, _) = wake
                    .wait_timeout_while(state_read, delay, |s| s.generation == last)
                    .unwrap();
                if next.generation != last {
                    break;
                }
            }
            continue;
        }

        let Ok(api) = Api::open() else { continue };
        let Ok(mut video) = Video::open(&api, &path) else {
            continue;
        };
        let mut start = Instant::now();
        loop {
            let began = Instant::now();
            let (frame, wrapped) = match video.frame(start.elapsed().as_secs_f64()) {
                Ok(result) => result,
                Err(_) => {
                    drop(video);
                    let (next, _) = wake
                        .wait_timeout_while(state.lock().unwrap(), Duration::from_millis(250), |s| {
                            s.generation == last
                        })
                        .unwrap();
                    if next.generation != last || matches!(next.source, VideoSource::None) {
                        break;
                    }
                    if let Ok(reopened) = Video::open(&api, &path) {
                        video = reopened;
                        start = Instant::now();
                        continue;
                    }
                    break;
                }
            };
            if wrapped {
                start = Instant::now();
            }
            let mut state_read = state.lock().unwrap();
            if state_read.generation != last {
                break;
            }
            if let Some(frame) = frame {
                state_read.frame = Some(Arc::new(frame));
            }
            let delay = Duration::from_millis(33).saturating_sub(began.elapsed());
            let (next, _) = wake
                .wait_timeout_while(state_read, delay, |s| s.generation == last)
                .unwrap();
            if next.generation != last {
                break;
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn test_frames() -> [Arc<VideoFrame>; 2] {
    let _ = Api::init_thread();
    let folder = std::env::temp_dir().join(format!(
        "ultratone-wallpaper-frames-{}",
        std::process::id()
    ));
    let path = cached_currents(&folder).unwrap();
    let api = Api::open().unwrap();
    let mut video = Video::open(&api, &path).unwrap();
    let first = Arc::new(video.frame(0.0).unwrap().0.unwrap());
    let next = Arc::new(video.frame(1.0).unwrap().0.unwrap());
    drop(video);
    drop(api);
    let _ = fs::remove_file(path);
    let _ = fs::remove_dir(folder);
    [first, next]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_currents_clip_decodes_through_its_loop() {
        let _ = Api::init_thread();
        let folder =
            std::env::temp_dir().join(format!("ultratone-wallpaper-test-{}", std::process::id()));
        let path = cached_currents(&folder).unwrap();
        let api = Api::open().unwrap();
        let mut video = Video::open(&api, &path).unwrap();
        let first = video.frame(0.0).unwrap().0.unwrap();
        let next = video.frame(1.0).unwrap().0.unwrap();
        assert_eq!((first.width, first.height), (1920, 1080));
        assert!(first.pixels != next.pixels);
        let duration = video.duration.unwrap();
        assert!(video.frame(duration + 0.03).unwrap().0.is_some());
        drop(video);
        drop(api);
        let _ = fs::remove_file(path);
        let _ = fs::remove_dir(folder);
    }

    #[test]
    fn animated_gif_decodes_and_loops() {
        use image::{codecs::gif::GifEncoder, Delay, Frame, Rgba, RgbaImage};

        let folder =
            std::env::temp_dir().join(format!("ultratone-gif-test-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let gif_path = folder.join("loop.gif");
        {
            let file = fs::File::create(&gif_path).unwrap();
            let mut encoder = GifEncoder::new(file);
            let f1 = RgbaImage::from_pixel(4, 4, Rgba([200, 10, 20, 255]));
            let f2 = RgbaImage::from_pixel(4, 4, Rgba([10, 200, 30, 255]));
            encoder
                .encode_frames([
                    Frame::from_parts(f1, 0, 0, Delay::from_numer_denom_ms(100, 1)),
                    Frame::from_parts(f2, 0, 0, Delay::from_numer_denom_ms(100, 1)),
                ])
                .unwrap();
        }
        let clip = GifClip::open(&gif_path).unwrap().expect("animated gif");
        assert!(clip.frame_at(0.02).pixels != clip.frame_at(0.15).pixels);
        assert_eq!(clip.frame_at(0.02).pixels, clip.frame_at(0.22).pixels);
        let _ = fs::remove_file(&gif_path);
        let _ = fs::remove_dir(folder);
    }
}
