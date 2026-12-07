use std::{
    fs,
    mem::ManuallyDrop,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    thread,
    time::{Duration, Instant},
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

struct Api {
    _platform: Library,
    _reader: Library,
    shutdown: MfStop,
    attributes: CreateAttributes,
    media_type: CreateType,
    reader: CreateReader,
}

impl Api {
    fn open() -> windows::core::Result<Self> {
        let platform = Library::open(w!("mfplat.dll"))?;
        let reader = Library::open(w!("mfreadwrite.dll"))?;
        unsafe {
            let start: MfStart = std::mem::transmute(platform.symbol(s!("MFStartup"))?);
            let shutdown = std::mem::transmute(platform.symbol(s!("MFShutdown"))?);
            let attributes = std::mem::transmute(platform.symbol(s!("MFCreateAttributes"))?);
            let media_type = std::mem::transmute(platform.symbol(s!("MFCreateMediaType"))?);
            let create_reader =
                std::mem::transmute(reader.symbol(s!("MFCreateSourceReaderFromURL"))?);
            start(MF_VERSION, MFSTARTUP_FULL).ok()?;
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

struct Video {
    reader: IMFSourceReader,
    width: u32,
    height: u32,
    stride: i32,
    duration: f64,
    last: f64,
    next: Option<(f64, IMFSample)>,
}

const STREAM: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

impl Video {
    fn open(api: &Api, path: &Path) -> windows::core::Result<Self> {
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
            if w == 0 || h == 0 || w > 4096 || h > 4096 {
                return Err(E_FAIL.into());
            }
            media.SetUINT64(&MF_MT_FRAME_SIZE, native)?;
            reader.SetCurrentMediaType(STREAM, None, &media)?;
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
            let mut length = reader
                .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)?;
            let seconds = PropVariantToInt64(&length);
            let _ = PropVariantClear(&mut length);
            let duration = seconds? as f64 / 10_000_000.0;
            if !(0.06..=90.0).contains(&duration) {
                return Err(E_FAIL.into());
            }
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

    fn read(&self) -> windows::core::Result<Option<(f64, IMFSample)>> {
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
                return Ok(Some((time as f64 / 10_000_000.0, sample)));
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
        }
        Ok(None)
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

    fn frame(&mut self, position: f64) -> windows::core::Result<Option<VideoFrame>> {
        let target = position.rem_euclid(self.duration);
        if target + 0.06 < self.last || target - self.last > 1.45 {
            self.seek(target)?;
        }
        let mut draw = None;
        for _ in 0..80 {
            if self.next.is_none() {
                self.next = self.read()?;
            }
            let Some((time, _)) = self.next.as_ref() else {
                break;
            };
            if *time > target + 0.015 && self.last >= 0.0 {
                break;
            }
            let (time, sample) = self.next.take().unwrap();
            self.last = time;
            draw = Some(sample);
            if time >= target - 0.02 {
                break;
            }
        }
        draw.map(|sample| self.image(sample)).transpose()
    }
}

unsafe fn copy_rgb(from: *const u8, stride: i32, width: u32, pixels: &mut [u8]) {
    for (row, output) in pixels.chunks_exact_mut(width as usize * 4).enumerate() {
        let source =
            std::slice::from_raw_parts(from.offset(row as isize * stride as isize), output.len());
        output.copy_from_slice(source);
    }
}

const CURRENTS: &[u8] = include_bytes!("../assets/currents.mp4");

pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

#[derive(Default)]
struct State {
    playing: bool,
    generation: u64,
    frame: Option<Arc<VideoFrame>>,
}

pub struct Currents(Arc<(Mutex<State>, Condvar)>);

impl Currents {
    pub fn start(directory: PathBuf) -> Self {
        let state = Arc::new((Mutex::new(State::default()), Condvar::new()));
        let shared = state.clone();
        thread::spawn(move || worker(directory, &shared));
        Self(state)
    }

    pub fn frame(&self, playing: bool) -> Option<Arc<VideoFrame>> {
        let (state, wake) = &*self.0;
        let mut state = state.lock().unwrap();
        if state.playing != playing {
            state.playing = playing;
            state.generation = state.generation.wrapping_add(1);
            if !playing {
                state.frame = None;
            }
            wake.notify_one();
        }
        state.frame.clone()
    }
}

fn cached_video(directory: &Path) -> std::io::Result<PathBuf> {
    fs::create_dir_all(directory)?;
    let file = directory.join(format!("currents-{}.mp4", CURRENTS.len()));
    if fs::metadata(&file).ok().is_none_or(|m| m.len() != CURRENTS.len() as u64) {
        let temp = file.with_extension(format!("{}.tmp", std::process::id()));
        fs::write(&temp, CURRENTS)?;
        fs::rename(temp, &file)?;
    }
    Ok(file)
}

fn worker(directory: PathBuf, shared: &(Mutex<State>, Condvar)) {
    if wasapi::initialize_mta().is_err() {
        return;
    }
    let (state, wake) = shared;
    let mut last = 0;
    loop {
        let mut state_read = wake.wait_while(state.lock().unwrap(), |s| !s.playing || s.generation == last).unwrap();
        last = state_read.generation;
        drop(state_read);

        let Ok(path) = cached_video(&directory) else { continue };
        let Ok(api) = Api::open() else { continue };
        let Ok(mut video) = Video::open(&api, &path) else { continue };
        let start = Instant::now();
        loop {
            let began = Instant::now();
            let Ok(frame) = video.frame(start.elapsed().as_secs_f64()) else {
                drop(video);
                let (next, _) = wake
                    .wait_timeout_while(state.lock().unwrap(), Duration::from_millis(250), |s| {
                        s.generation == last
                    })
                    .unwrap();
                if next.generation != last || !next.playing {
                    break;
                }
                if let Ok(reopened) = Video::open(&api, &path) {
                    video = reopened;
                    continue;
                }
                break;
            };
            state_read = state.lock().unwrap();
            if state_read.generation != last {
                break;
            }
            if let Some(frame) = frame {
                state_read.frame = Some(Arc::new(frame));
            }
            let delay = Duration::from_millis(33).saturating_sub(began.elapsed());
            let (next, _) = wake.wait_timeout_while(state_read, delay, |s| s.generation == last).unwrap();
            if next.generation != last {
                break;
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn test_frames() -> [Arc<VideoFrame>; 2] {
    let _ = wasapi::initialize_mta();
    let folder = std::env::temp_dir().join(format!(
        "ultratone-wallpaper-frames-{}",
        std::process::id()
    ));
    let path = cached_video(&folder).unwrap();
    let api = Api::open().unwrap();
    let mut video = Video::open(&api, &path).unwrap();
    let first = Arc::new(video.frame(0.0).unwrap().unwrap());
    let next = Arc::new(video.frame(1.0).unwrap().unwrap());
    drop(video);
    drop(api);
    let _ = fs::remove_file(path);
    let _ = fs::remove_dir(folder);
    [first, next]
}

#[cfg(test)]
#[test]
fn bundled_currents_clip_decodes_through_its_loop() {
    let _ = wasapi::initialize_mta();
    let folder = std::env::temp_dir().join(format!("ultratone-wallpaper-test-{}", std::process::id()));
    let path = cached_video(&folder).unwrap();
    let api = Api::open().unwrap();
    let mut video = Video::open(&api, &path).unwrap();
    let first = video.frame(0.0).unwrap().unwrap();
    let next = video.frame(1.0).unwrap().unwrap();
    assert_eq!((first.width, first.height), (1920, 1080));
    assert!(first.pixels != next.pixels);
    assert!(video.frame(video.duration + 0.03).unwrap().is_some());
    drop(video);
    drop(api);
    let _ = fs::remove_file(path);
    let _ = fs::remove_dir(folder);
}
