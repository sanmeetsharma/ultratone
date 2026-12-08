use rustfft::{num_complex::Complex32, Fft, FftPlanner};
use serde::{Deserialize, Serialize};
#[cfg(windows)]
use std::{
    sync::atomic::{AtomicU8, Ordering},
    thread,
    time::Duration,
};
use std::{
    sync::{Arc, Mutex},
    time::Instant,
};
#[cfg(windows)]
use wasapi::{AudioClient, DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat};
#[cfg(windows)]
use windows::Win32::{Foundation::CloseHandle, System::Diagnostics::ToolHelp::*};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum Source {
    #[default]
    System,
    Spotify,
    Chrome,
    Edge,
    Firefox,
    Sample,
    Music,
}

impl Source {
    #[cfg(windows)]
    pub const ALL: [Self; 6] = [
        Self::System,
        Self::Spotify,
        Self::Chrome,
        Self::Edge,
        Self::Firefox,
        Self::Sample,
    ];

    #[cfg(target_os = "macos")]
    pub const ALL: [Self; 6] = [
        Self::System,
        Self::Spotify,
        Self::Music,
        Self::Chrome,
        Self::Firefox,
        Self::Sample,
    ];

    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::System,
            1 => Self::Spotify,
            2 => Self::Chrome,
            3 => Self::Edge,
            4 => Self::Firefox,
            5 => Self::Sample,
            6 => Self::Music,
            _ => Self::System,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System audio",
            Self::Spotify => "Spotify",
            Self::Chrome => "Chrome",
            Self::Edge => "Edge",
            Self::Firefox => "Firefox",
            Self::Sample => "Sample",
            Self::Music => "Apple Music",
        }
    }

    #[cfg(windows)]
    fn exe(self) -> Option<&'static str> {
        match self {
            Self::Spotify => Some("spotify.exe"),
            Self::Chrome => Some("chrome.exe"),
            Self::Edge => Some("msedge.exe"),
            Self::Firefox => Some("firefox.exe"),
            _ => None,
        }
    }

    #[cfg(windows)]
    pub fn matches(self, id: &str) -> bool {
        let name = id.to_ascii_lowercase();
        match self {
            Self::System => true,
            Self::Spotify => name.contains("spotify"),
            Self::Music => name.contains("music"),
            Self::Chrome => name.contains("chrome") || name.starts_with("chromium"),
            Self::Edge => name.contains("edge"),
            Self::Firefox => name.contains("firefox") || name.starts_with("mozilla"),
            Self::Sample => false,
        }
    }
}

#[cfg(windows)]
pub fn process_ids(source: Source) -> Vec<u32> {
    let Some(executable) = source.exe() else {
        return Vec::new();
    };
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return Vec::new();
    };
    let mut ids = Vec::new();
    unsafe {
        let mut row = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snapshot, &mut row).is_ok() {
            loop {
                let n = row
                    .szExeFile
                    .iter()
                    .position(|&ch| ch == 0)
                    .unwrap_or(row.szExeFile.len());
                if String::from_utf16_lossy(&row.szExeFile[..n]).eq_ignore_ascii_case(executable) {
                    ids.push(row.th32ProcessID);
                }
                if Process32NextW(snapshot, &mut row).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snapshot);
    }
    ids
}

#[cfg(windows)]
pub fn process(source: Source) -> Option<u32> {
    let executable = source.exe()?;
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()? };
    let mut list = Vec::new();
    unsafe {
        let mut row = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snapshot, &mut row).is_ok() {
            loop {
                let n = row
                    .szExeFile
                    .iter()
                    .position(|&ch| ch == 0)
                    .unwrap_or(row.szExeFile.len());
                if String::from_utf16_lossy(&row.szExeFile[..n]).eq_ignore_ascii_case(executable) {
                    list.push((row.th32ProcessID, row.th32ParentProcessID));
                }
                if Process32NextW(snapshot, &mut row).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snapshot);
    }
    list.iter()
        .filter(|(_, parent)| !list.iter().any(|(pid, _)| pid == parent))
        .map(|(pid, _)| *pid)
        .min()
}

const SIZE: usize = 2048;
const SAMPLE_RATE: usize = 48_000;
pub const BINS: usize = 72;

#[derive(Clone, Copy)]
pub struct Signal {
    pub bins: [f32; BINS],
    pub bass: f32,
    pub treble: f32,
    pub activity: f32,
}

impl Default for Signal {
    fn default() -> Self {
        Self {
            bins: [0.0; BINS],
            bass: 0.0,
            treble: 0.0,
            activity: 0.0,
        }
    }
}

impl Signal {
    fn from_bands(bins: [f32; BINS]) -> Self {
        // With logarithmic spacing from 40 Hz to 18 kHz, these cuts are about 260 Hz and 2 kHz.
        let strength = |bands: &[f32]| {
            // A single bass note or cymbal can light its region, while a chord fills it further.
            let peak = bands.iter().copied().fold(0.0, f32::max);
            let rms = (bands.iter().map(|v| v * v).sum::<f32>() / bands.len() as f32).sqrt();
            0.35 * peak + 0.65 * rms
        };
        let bass = strength(&bins[..22]);
        let mids = strength(&bins[22..46]);
        let treble = strength(&bins[46..]);
        Self {
            bins,
            bass,
            treble,
            activity: 0.45 * bass + 0.30 * mids + 0.25 * treble,
        }
    }

    pub fn sample(t: f32) -> Self {
        let beat = (t * 2.0).fract();
        let bass = 0.13 + 0.74 * (1.0 - beat).powi(4);
        let treble = 0.13 + 0.59 * (1.0 - (t * 4.0).fract()).powi(6);
        let bins = std::array::from_fn(|i| {
            let x = i as f32 / BINS as f32;
            let swing = 0.62 + 0.38 * (x * 17.0 + t * 4.3).sin().powi(2);
            swing * (bass * (1.0 - x).powi(2) + treble * x * 0.74)
        });
        Self::from_bands(bins)
    }
}

pub(crate) struct Spectrum {
    stereo: [Complex32; SIZE],
    fft_bins: [Complex32; SIZE],
    window: [f32; SIZE],
    band_ranges: [(usize, usize); BINS],
    fft: Arc<dyn Fft<f32>>,
    scratch: Vec<Complex32>,
    index: usize,
}

impl Spectrum {
    pub(crate) fn new() -> Self {
        let fft = FftPlanner::new().plan_fft_forward(SIZE);
        let scratch = vec![Complex32::default(); fft.get_inplace_scratch_len()];
        Self {
            stereo: [Complex32::default(); SIZE],
            fft_bins: [Complex32::default(); SIZE],
            window: std::array::from_fn(|i| {
                0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / SIZE as f32).cos()
            }),
            band_ranges: std::array::from_fn(|i| {
                let edge = |i: usize| {
                    let hz = 40.0 * (18_000.0_f32 / 40.0).powf(i as f32 / BINS as f32);
                    (hz * SIZE as f32 / SAMPLE_RATE as f32).round() as usize
                };
                let lo = edge(i).clamp(1, SIZE / 2 - 1);
                (lo, edge(i + 1).clamp(lo + 1, SIZE / 2))
            }),
            fft,
            scratch,
            index: 0,
        }
    }

    #[cfg(any(windows, test))]
    pub(crate) fn push(&mut self, little_endian: &[u8]) {
        for stereo in little_endian.chunks_exact(8) {
            let left = f32::from_le_bytes(stereo[..4].try_into().unwrap());
            let right = f32::from_le_bytes(stereo[4..].try_into().unwrap());
            self.push_pair(left, right);
        }
    }

    #[inline]
    fn push_pair(&mut self, left: f32, right: f32) {
        let finite = |sample: f32| {
            if sample.is_finite() {
                sample.clamp(-16.0, 16.0)
            } else {
                0.0
            }
        };
        self.stereo[self.index] = Complex32::new(finite(left), finite(right));
        self.index = (self.index + 1) % SIZE;
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn push_interleaved(&mut self, samples: &[f32], channels: usize, sample_rate: f64) {
        if channels == 0 || samples.is_empty() || sample_rate <= 1.0 {
            return;
        }
        let frames_in = samples.len() / channels;
        if frames_in == 0 {
            return;
        }
        let step = sample_rate / SAMPLE_RATE as f64;
        if (step - 1.0).abs() < 0.01 {
            for f in 0..frames_in {
                let l = samples[f * channels];
                let r = if channels >= 2 { samples[f * channels + 1] } else { l };
                self.push_pair(l, r);
            }
            return;
        }
        let out_frames = ((frames_in as f64 / step).round() as usize).max(1);
        for o in 0..out_frames {
            let pos = (o as f64 * step).min((frames_in - 1) as f64);
            let i0 = pos.floor() as usize;
            let i1 = (i0 + 1).min(frames_in - 1);
            let frac = (pos - i0 as f64) as f32;
            let l = samples[i0 * channels] * (1.0 - frac) + samples[i1 * channels] * frac;
            let r = if channels >= 2 {
                samples[i0 * channels + 1] * (1.0 - frac) + samples[i1 * channels + 1] * frac
            } else {
                l
            };
            self.push_pair(l, r);
        }
    }

    pub(crate) fn signal(&mut self) -> Signal {
        for (i, item) in self.fft_bins.iter_mut().enumerate() {
            *item = self.stereo[(self.index + i) % SIZE] * self.window[i];
        }
        self.fft
            .process_with_scratch(&mut self.fft_bins, &mut self.scratch);
        // L + iR packs stereo into one FFT. Summing mirrored-bin powers keeps both
        // channels, including sounds that would cancel when downmixed to mono.
        let power = self.band_ranges.map(|(lo, hi)| {
            (lo..hi)
                .map(|k| self.fft_bins[k].norm_sqr() + self.fft_bins[SIZE - k].norm_sqr())
                .fold(0.0, f32::max)
        });
        let peak = power.iter().copied().fold(0.0, f32::max);
        if peak == 0.0 {
            return Signal::default();
        }
        // Absolute level only gates near-silence. At -92 dBFS and above, scaling the
        // entire input cancels out of every band's power ratio in this same frame.
        let peak_dbfs = 10.0 * (peak * (2.0 / SIZE as f32).powi(2)).log10();
        let gate = ((peak_dbfs + 104.0) / 12.0).clamp(0.0, 1.0);
        if gate == 0.0 {
            return Signal::default();
        }
        let bands = power.map(|p| {
            let relative_db = 10.0 * (p / peak).max(1.0e-5).log10();
            gate * (1.0 + relative_db / 50.0).clamp(0.0, 1.0)
        });
        Signal::from_bands(bands)
    }
}

pub type Latest = Arc<Mutex<(Signal, Instant)>>;

#[cfg(target_os = "macos")]
#[path = "capture_macos.rs"]
mod mac_capture;

#[cfg(target_os = "macos")]
pub use mac_capture::start;

#[cfg(windows)]
pub fn start(selected: Arc<AtomicU8>, latest: Latest, status: Arc<Mutex<String>>) {
    thread::spawn(move || {
        if let Err(error) = wasapi::initialize_mta().ok() {
            *status.lock().unwrap() = error.to_string();
            return;
        }
        let mut spectrum = Spectrum::new();
        loop {
            let index = selected.load(Ordering::Relaxed);
            let source = Source::from_u8(index);
            if source == Source::Sample {
                thread::sleep(Duration::from_millis(40));
                continue;
            }
            let pid = process(source);
            let result = capture(
                source,
                pid,
                index,
                &selected,
                &latest,
                &mut spectrum,
                &status,
            );
            if let Err(error) = result {
                *status.lock().unwrap() = error.to_string();
                for _ in 0..8 {
                    if selected.load(Ordering::Relaxed) != index {
                        break;
                    }
                    thread::sleep(Duration::from_millis(120));
                }
            }
        }
    });
}

#[cfg(windows)]
fn capture(
    source: Source,
    pid: Option<u32>,
    index: u8,
    selected: &AtomicU8,
    latest: &Latest,
    spectrum: &mut Spectrum,
    status: &Mutex<String>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut device_id = None;
    let mut client = if source == Source::System {
        let device = DeviceEnumerator::new()?.get_default_device(Direction::Render)?;
        device_id = Some(device.get_id()?);
        device.get_iaudioclient()?
    } else if let Some(pid) = pid {
        AudioClient::new_application_loopback_client(pid, true)?
    } else {
        return Err(format!("Open {} and start playback.", source.label()).into());
    };
    let format = WaveFormat::new(32, 32, SampleType::Float, SAMPLE_RATE, 2, None);
    client.initialize_client(
        &format,
        Direction::Capture,
        StreamMode::EventsShared {
            autoconvert: true,
            buffer_duration_hns: if pid.is_some() { 0 } else { 300_000 },
        },
        None,
    )?;
    let event = client.set_get_eventhandle()?;
    let capture = client.get_audiocaptureclient()?;
    let mut buffer = vec![0; 4096 * 8];
    client.start_stream()?;
    *status.lock().unwrap() = String::new();
    spectrum.stereo.fill(Complex32::default());
    spectrum.index = 0;
    let mut published = Instant::now();
    let mut checked = published;
    loop {
        if selected.load(Ordering::Relaxed) != index {
            break;
        }
        let _ = event.wait_for_event(60);
        let mut received = false;
        while let Some(frames) = capture.get_next_packet_size()? {
            if frames == 0 {
                break;
            }
            if frames as usize * 8 > buffer.len() {
                buffer.resize(frames as usize * 8, 0);
            }
            let (frames, _) = capture.read_from_device(&mut buffer)?;
            if frames == 0 {
                break;
            }
            spectrum.push(&buffer[..frames as usize * 8]);
            received = true;
        }
        let now = Instant::now();
        if received && now.duration_since(published).as_millis() >= 15 {
            *latest.lock().unwrap() = (spectrum.signal(), now);
            published = now;
        }
        if now.duration_since(checked).as_secs() >= 2 {
            checked = now;
            if let Some(id) = &device_id {
                if DeviceEnumerator::new()?
                    .get_default_device(Direction::Render)?
                    .get_id()?
                    != *id
                {
                    break;
                }
            } else if process(source) != pid {
                break;
            }
        }
    }
    client.stop_stream()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn analyze(frames: &[[f32; 2]], gain: f32) -> Vec<Signal> {
        let mut analyzer = Spectrum::new();
        let mut results = Vec::new();
        for packet in frames.chunks(960) {
            let bytes = packet
                .iter()
                .flatten()
                .flat_map(|s| (s * gain).to_le_bytes())
                .collect::<Vec<_>>();
            analyzer.push(&bytes);
            results.push(analyzer.signal());
        }
        results
    }

    fn max_difference(a: &Signal, b: &Signal) -> f32 {
        let bars = a.bins.iter().zip(b.bins).map(|(a, b)| (a - b).abs());
        bars.chain([
            (a.bass - b.bass).abs(),
            (a.treble - b.treble).abs(),
            (a.activity - b.activity).abs(),
        ])
        .fold(0., f32::max)
    }

    fn check_gain(frames: &[[f32; 2]], gains: &[f32]) {
        let reference = analyze(frames, 1.);
        assert!(reference.iter().any(|frame| frame.activity > 0.1));
        for &gain in gains {
            let result = analyze(frames, gain);
            let error = reference
                .iter()
                .zip(&result)
                .map(|(a, b)| max_difference(a, b))
                .fold(0., f32::max);
            println!("Gain {gain:.3}: maximum bar or light difference {error:.6} on a 0–1 scale");
            assert!(
                error < 0.001,
                "gain {gain} changed the frequency response by {error}"
            );
        }
    }

    #[test]
    fn music_gain_preserves_bars_and_lighting() {
        let music = (0..SAMPLE_RATE)
            .map(|i| {
                let t = i as f32 / SAMPLE_RATE as f32;
                let tone = |hz: f32| (std::f32::consts::TAU * t * hz).sin();
                let bass = (0.12 + 0.24 * (1. - (3. * t).fract()).powi(3)) * tone(75.);
                let mid = 0.09 * tone(770.);
                let high = (0.03 + 0.11 * (1. - (7. * t).fract()).powi(2)) * tone(6300.);
                [bass + mid + high, bass - mid + 0.6 * high]
            })
            .collect::<Vec<_>>();
        check_gain(&music, &[0.5, 0.10, 0.01, 0.001]);
        // Release QA can run the same comparisons on a recording without bundling music.
        let Some(path) = std::env::var_os("ULTRATONE_QA_STEREO_PCM") else {
            return;
        };
        let bytes = std::fs::read(path).unwrap();
        let frames = bytes
            .chunks_exact(8)
            .map(|pair| {
                [
                    f32::from_le_bytes(pair[..4].try_into().unwrap()),
                    f32::from_le_bytes(pair[4..].try_into().unwrap()),
                ]
            })
            .collect::<Vec<_>>();
        assert!(frames.len() >= SAMPLE_RATE);
        println!("Recorded passage, {} stereo frames", frames.len());
        check_gain(&frames, &[0.5, 0.1, 0.01]);
    }

    #[test]
    fn changing_gain_mid_playback_settles_within_one_window() {
        let frames: Vec<_> = (0..9600)
            .map(|i| {
                let phase = std::f32::consts::TAU * i as f32 / SAMPLE_RATE as f32;
                [0.32 * (83. * phase).sin(), 0.15 * (4100. * phase).sin()]
            })
            .collect();
        let reference = analyze(&frames, 1.);
        let mut adjusted = frames.clone();
        for pair in &mut adjusted[1920..5760] {
            for sample in pair {
                *sample *= 0.01;
            }
        }
        for (i, signal) in analyze(&adjusted, 1.).iter().enumerate() {
            let end = (i + 1) * 960;
            if end <= 1920 || (1920 + SIZE..=5760).contains(&end) || end >= 5760 + SIZE {
                assert!(max_difference(&reference[i], signal) < 0.001);
            }
        }
        adjusted[5760..].fill([0., 0.]);
        let last = analyze(&adjusted, 1.).pop().unwrap();
        assert_eq!(max_difference(&last, &Signal::default()), 0.);
    }

    #[test]
    fn stereo_phase_and_silence() {
        let frames: Vec<_> = (0..SIZE)
            .map(|i| {
                let s = 0.3 * (std::f32::consts::TAU * 375. * i as f32 / SAMPLE_RATE as f32).sin();
                [s, s]
            })
            .collect();
        let inverted: Vec<_> = frames.iter().map(|[l, r]| [*l, -r]).collect();
        let normal = analyze(&frames, 1.).pop().unwrap();
        let opposite = analyze(&inverted, 1.).pop().unwrap();
        assert!(normal.bins[22..46].iter().any(|band| *band > 0.99));
        assert!(normal.activity > 0.0);
        assert!(max_difference(&opposite, &normal) < 0.001);
        for gain in [0., 0.000001] {
            let quiet = analyze(&frames, gain);
            assert!(quiet
                .iter()
                .all(|frame| max_difference(frame, &Signal::default()) == 0.));
        }
    }

    #[test]
    fn bass_and_treble_are_independent() {
        let tone = |frequency: f32| {
            let frames = (0..SIZE)
                .map(|i| {
                    let s = (std::f32::consts::TAU * frequency * i as f32 / SAMPLE_RATE as f32)
                        .sin()
                        * 0.8;
                    [s, s]
                })
                .collect::<Vec<_>>();
            analyze(&frames, 0.01).pop().unwrap()
        };
        let low = tone(85.0);
        let high = tone(5100.0);
        assert!(low.bass > low.treble * 4.0);
        assert!(high.treble > high.bass * 4.0);
    }
}
