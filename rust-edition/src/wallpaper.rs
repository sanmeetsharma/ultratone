use image::{imageops::FilterType, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Wallpaper {
    #[default]
    SlowRush,
    Currents,
    LiquidGlass,
    Custom,
}

impl Wallpaper {
    pub const PRESETS: [Self; 3] = [Self::SlowRush, Self::Currents, Self::LiquidGlass];

    pub fn label(self) -> &'static str {
        match self {
            Self::SlowRush => "The Slow Rush",
            Self::Currents => "Currents",
            Self::LiquidGlass => "Liquid Glass",
            Self::Custom => "Custom",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::SlowRush => "Animated sand & pulsing light",
            Self::Currents => "Looping chrome & waves",
            Self::LiquidGlass => "Live cover with liquid glass",
            Self::Custom => "Choose a picture or looping video",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CustomKind {
    Image,
    Video,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomWallpaper {
    pub file: String,
    pub name: String,
    pub kind: Option<CustomKind>,
}

impl CustomWallpaper {
    pub fn summary(&self) -> String {
        let name = if self.name.is_empty() {
            "Selected media"
        } else {
            self.name.as_str()
        };
        match self.kind {
            Some(CustomKind::Image) => format!("Picture · {name}"),
            Some(CustomKind::Video) => format!("Looping video · {name}"),
            None => name.to_owned(),
        }
    }
}

pub const MAX_CUSTOM_IMAGE_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_CUSTOM_VIDEO_BYTES: u64 = 512 * 1024 * 1024;

pub fn extension_lower(path: &Path) -> String {
    path.extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

pub fn is_image_ext(ext: &str) -> bool {
    matches!(ext, "png" | "jpg" | "jpeg" | "webp" | "gif")
}

pub fn is_video_ext(ext: &str) -> bool {
    matches!(ext, "mp4" | "m4v" | "mov" | "wmv" | "mkv" | "webm" | "avi")
}

pub fn load_custom_image(path: &Path) -> Result<RgbaImage, String> {
    let meta = fs::metadata(path).map_err(|_| "Could not read that wallpaper file.".to_owned())?;
    if meta.len() == 0 || meta.len() > MAX_CUSTOM_IMAGE_BYTES {
        return Err("Choose a picture smaller than 64 MB.".into());
    }
    let bytes = fs::read(path).map_err(|_| "Could not read that picture.".to_owned())?;
    let decoded = image::load_from_memory(&bytes)
        .map_err(|_| "Could not decode that image format.".to_owned())?;
    let (w, h) = (decoded.width(), decoded.height());
    if w == 0 || h == 0 {
        return Err("The selected image is empty.".into());
    }
    const MAX_W: u32 = 3840;
    const MAX_H: u32 = 2160;
    Ok(if w > MAX_W || h > MAX_H {
        decoded.resize(MAX_W, MAX_H, FilterType::Triangle).into_rgba8()
    } else {
        decoded.into_rgba8()
    })
}

pub fn prune_unused_custom(directory: &Path, keep_file: Option<&str>) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with("custom-") && keep_file != Some(name) {
            let _ = fs::remove_file(path);
        }
    }
}

const FLOW_FPS: f32 = 20.0;
const FLOW_PERIOD: f32 = 10.0;
const PHASE: &[u8; 32 * 32 * 4] = include_bytes!("../assets/slow-rush-phase.rgba");

pub struct SandFlow {
    pub base: RgbaImage,
    pub highlights: RgbaImage,
    pub frame: RgbaImage,
    pub top: f32,
    samples: Vec<Sample>,
    step: Option<u32>,
}

struct Sample {
    offset: usize,
    center: [f32; 2],
    flow: [f32; 2],
    phase: f32,
    opacity: f32,
}

fn smoothstep(x: f32) -> f32 {
    x * x * (3.0 - 2.0 * x)
}

pub fn sun_pulse(time: f32) -> f32 {
    smoothstep(0.5 + 0.5 * (time * 1.2).sin()).powf(0.65)
}

impl SandFlow {
    pub fn load() -> Self {
        let base = image::load_from_memory(include_bytes!("../assets/slow-rush.jpg"))
            .expect("valid bundled Slow Rush background")
            .into_rgba8();
        let highlights =
            image::load_from_memory(include_bytes!("../assets/slow-rush-highlights.png"))
                .expect("valid bundled Slow Rush highlight mask")
                .into_luma8();
        let highlights = RgbaImage::from_fn(highlights.width(), highlights.height(), |x, y| {
            Rgba([255, 239, 211, (highlights[(x, y)][0] as f32 * 0.36) as u8])
        });
        let field = image::load_from_memory(include_bytes!("../assets/slow-rush-flow.png"))
            .expect("valid bundled Slow Rush flow map")
            .into_rgb8();
        let (width, height) = field.dimensions();
        let top = field
            .enumerate_pixels()
            .find(|(_, _, pixel)| movement(pixel[0], pixel[1]).1 > 0.02)
            .map_or(height - 1, |(_, y, _)| y.saturating_sub(1));
        let scale = [base.width() as f32, base.height() as f32];
        let samples = field
            .enumerate_pixels()
            .filter_map(|(x, y, pixel)| {
                let (flow, opacity) = movement(pixel[0], pixel[1]);
                if opacity <= 0.02 {
                    return None;
                }
                let uv = [
                    (x as f32 + 0.5) / width as f32,
                    (y as f32 + 0.5) / height as f32,
                ];
                let [px, py] = uv.map(|n| (64.0 * n) as usize % 32);
                let phase = PHASE[4 * (py * 32 + px)] as f32 / 255.0;
                Some(Sample {
                    offset: ((y - top) * width + x) as usize * 4,
                    center: std::array::from_fn(|i| uv[i] * scale[i] - 0.5),
                    flow: std::array::from_fn(|i| flow[i] * scale[i] * 0.058),
                    phase: smoothstep(((phase - 0.2) / 0.6).clamp(0.0, 1.0)),
                    opacity: opacity.min(1.0),
                })
            })
            .collect();
        Self {
            base,
            highlights,
            frame: RgbaImage::new(width, height - top),
            top: top as f32 / height as f32,
            samples,
            step: None,
        }
    }

    pub fn update(&mut self, time: f32) -> bool {
        let step = (time.rem_euclid(FLOW_PERIOD) * FLOW_FPS) as u32;
        if self.step == Some(step) {
            return false;
        }
        self.step = Some(step);
        let t = step as f32 / (FLOW_FPS * FLOW_PERIOD);
        let offsets = [t, t + 0.5, t + 0.25, t + 0.75].map(|p| p.fract() - 0.5);
        let [a, b] = [offsets[0], offsets[2]].map(|d| 2.0 * d.abs());
        for sample in &self.samples {
            let base = &self.base;
            let pixels = self.frame.as_mut();
            let weight = [
                (1.0 - a) * (1.0 - sample.phase),
                a * (1.0 - sample.phase),
                (1.0 - b) * sample.phase,
                b * sample.phase,
            ];
            let mut rgb = [0.0_f32; 3];
            for (shift, weight) in offsets.into_iter().zip(weight) {
                if weight > 0.0 {
                    let x = sample.center[0] + sample.flow[0] * shift;
                    let y = sample.center[1] + sample.flow[1] * shift;
                    let color = bilinear(base, x, y);
                    for (total, channel) in rgb.iter_mut().zip(color) {
                        *total += channel * weight;
                    }
                }
            }
            let [r, g, b] = rgb.map(|v| (v * sample.opacity + 0.5) as u8);
            pixels[sample.offset..sample.offset + 4].copy_from_slice(&[
                b,
                g,
                r,
                (255.0 * sample.opacity + 0.5) as u8,
            ]);
        }
        true
    }
}

fn movement(r: u8, g: u8) -> ([f32; 2], f32) {
    let flow = [r, g].map(|c| (c as f32 / 255.0 - 0.498) * 2.0);
    (flow, flow[0].hypot(flow[1]))
}

#[inline]
fn bilinear(image: &RgbaImage, x: f32, y: f32) -> [f32; 3] {
    let width = image.width() as usize;
    let x = x.clamp(0.0, (width - 2) as f32);
    let y = y.clamp(0.0, (image.height() - 2) as f32);
    let (i, j) = (x as usize, y as usize);
    let (xf, yf) = (x - i as f32, y - j as f32);
    let data = image.as_raw();
    let top = (j * width + i) * 4;
    let bottom = top + width * 4;
    std::array::from_fn(|c| {
        let a = data[top + c] as f32 * (1.0 - xf) + data[top + c + 4] as f32 * xf;
        let b = data[bottom + c] as f32 * (1.0 - xf) + data[bottom + c + 4] as f32 * xf;
        a * (1.0 - yf) + b * yf
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sand_moves_through_a_seamless_loop() {
        let mut scene = SandFlow::load();
        assert!(scene.update(0.5));
        let original = scene.frame.clone();
        assert!(!scene.update(0.51));
        assert!(scene.update(3.0));
        let changed = scene
            .frame
            .as_raw()
            .iter()
            .zip(original.as_raw())
            .filter(|(a, b)| a.abs_diff(**b) > 4)
            .count();
        assert!(changed > 3000, "too few pixels moved: {changed}");
        assert!(scene.update(10.5));
        assert!(scene.frame == original);
        assert!(sun_pulse(1.3) > sun_pulse(3.9));
    }

    #[test]
    fn custom_image_loading_and_pruning() {
        let root =
            std::env::temp_dir().join(format!("ultratone-wallpaper-unit-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        let small = root.join("custom-1.png");
        RgbaImage::from_pixel(32, 16, Rgba([10, 40, 220, 255]))
            .save(&small)
            .unwrap();
        let loaded = load_custom_image(&small).unwrap();
        assert_eq!(loaded.dimensions(), (32, 16));

        let big = root.join("custom-2.png");
        RgbaImage::from_pixel(4200, 100, Rgba([90, 90, 90, 255]))
            .save(&big)
            .unwrap();
        let scaled = load_custom_image(&big).unwrap();
        assert!(scaled.width() <= 3840 && scaled.height() <= 2160);

        let keep_unrelated = root.join("currents-123.mp4");
        fs::write(&keep_unrelated, b"keep").unwrap();
        prune_unused_custom(&root, Some("custom-2.png"));
        assert!(!small.exists());
        assert!(big.exists());
        assert!(keep_unrelated.exists());

        let _ = fs::remove_dir_all(&root);
    }
}
