use crate::wallpaper_video::VideoFrame;
use image::RgbaImage;
#[cfg(windows)]
use crate::{playback::Artwork, wallpaper::Wallpaper};
#[cfg(windows)]
use std::sync::Arc;

pub type Color = [f32; 3];
pub const WHITE: Color = [0.98, 0.97, 1.0];
pub const INK: Color = [0.055, 0.047, 0.052];

pub fn blend(a: Color, b: Color, t: f32) -> Color {
    std::array::from_fn(|i| a[i] * (1.0 - t) + b[i] * t)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Font {
    Sans,
    Bold,
    Heavy,
    Mono,
    LightItalic,
}

pub enum Art {
    Still,
    Blur,
}

pub(crate) fn blur_video_frame(frame: &VideoFrame) -> RgbaImage {
    let fw = frame.width.max(1);
    let fh = frame.height.max(1);
    let max_dim = fw.max(fh);
    let tw = ((fw as f32 * 192.0 / max_dim as f32).round() as u32).clamp(8, fw);
    let th = ((fh as f32 * 192.0 / max_dim as f32).round() as u32).clamp(8, fh);
    let small = RgbaImage::from_fn(tw, th, |x, y| {
        let sx = (x * fw / tw).min(fw - 1);
        let sy = (y * fh / th).min(fh - 1);
        let idx = ((sy * fw + sx) as usize) * 4;
        if let Some(px) = frame.pixels.get(idx..idx + 3) {
            image::Rgba([px[2], px[1], px[0], 255])
        } else {
            image::Rgba([16, 14, 24, 255])
        }
    });
    image::imageops::blur(&small, 9.0)
}

#[cfg(target_os = "macos")]
#[path = "paint_macos.rs"]
mod imp;

pub use imp::*;

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::wallpaper::{sun_pulse, SandFlow};
    use std::collections::HashMap;
    use windows::{
        core::{w, Interface, PCWSTR},
        Win32::{
            Foundation::{E_FAIL, HWND},
            Graphics::{
                Direct2D::{Common::*, *},
                DirectWrite::*,
                Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            },
        },
    };
    use windows_numerics::{Matrix3x2, Vector2};

    pub type Result<T> = windows::core::Result<T>;
    pub type Rect = D2D_RECT_F;

    pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        }
    }
    pub fn point(x: f32, y: f32) -> Vector2 {
        Vector2 { X: x, Y: y }
    }
    pub fn identity() -> Matrix3x2 {
        Matrix3x2 {
            M11: 1.0,
            M12: 0.0,
            M21: 0.0,
            M22: 1.0,
            M31: 0.0,
            M32: 0.0,
        }
    }
    fn rgba(c: Color, a: f32) -> D2D1_COLOR_F {
        D2D1_COLOR_F {
            r: c[0],
            g: c[1],
            b: c[2],
            a: a.clamp(0.0, 1.0),
        }
    }

    impl Font {
        fn props(self) -> (PCWSTR, DWRITE_FONT_WEIGHT, DWRITE_FONT_STYLE) {
            match self {
                Self::Sans => (
                    w!("Segoe UI"),
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                ),
                Self::Bold => (
                    w!("Segoe UI"),
                    DWRITE_FONT_WEIGHT_BOLD,
                    DWRITE_FONT_STYLE_NORMAL,
                ),
                Self::Heavy => (
                    w!("Segoe UI"),
                    DWRITE_FONT_WEIGHT_BLACK,
                    DWRITE_FONT_STYLE_NORMAL,
                ),
                Self::Mono => (
                    w!("Consolas"),
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                ),
                Self::LightItalic => (
                    w!("Segoe UI"),
                    DWRITE_FONT_WEIGHT_LIGHT,
                    DWRITE_FONT_STYLE_ITALIC,
                ),
            }
        }
    }

    type Label = (IDWriteTextLayout, f32, f32);

    struct SandWallpaper {
        base: ID2D1Bitmap,
        highlights: ID2D1Bitmap,
        sand: ID2D1Bitmap,
        flow: SandFlow,
    }

    pub struct Painter {
    pub target: ID2D1RenderTarget,
    window_target: Option<ID2D1HwndRenderTarget>,
    pub hardware: bool,
    fonts: IDWriteFactory,
    brush: ID2D1SolidColorBrush,
    rounded_stroke: Option<ID2D1StrokeStyle>,
    perimeter: Option<([u8; 3], u32, ID2D1Bitmap)>,
    arc_bloom: Option<(u32, u32, ID2D1Bitmap, Vec<u8>)>,
    wallpaper: Option<SandWallpaper>,
    currents_poster: Option<ID2D1Bitmap>,
    video_wallpaper: Option<(u32, u32, ID2D1Bitmap)>,
    video_source: Option<Arc<VideoFrame>>,
    video_blur: Option<(Arc<VideoFrame>, ID2D1Bitmap)>,
    custom_image: Option<(Arc<RgbaImage>, ID2D1Bitmap)>,
    brand: Option<ID2D1Bitmap>,
    thumbnails: Vec<(Arc<RgbaImage>, ID2D1Bitmap)>,
    glows: HashMap<[u8; 3], ID2D1RadialGradientBrush>,
    star_shape: Option<ID2D1PathGeometry>,
    formats: HashMap<Font, IDWriteTextFormat>,
    labels: HashMap<(Font, String), Label>,
    outlines: HashMap<(Font, String), ID2D1PathGeometry>,
    disc_brush: Option<ID2D1BitmapBrush>,
    artwork: Option<Arc<Artwork>>,
    cover: Option<ID2D1Bitmap>,
    blur: Option<ID2D1Bitmap>,
}

impl Painter {
    pub fn new(window: HWND, width: u32, height: u32, accelerated: bool) -> Result<Self> {
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let hwnd = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd: window,
                pixelSize: D2D_SIZE_U { width, height },
                presentOptions: D2D1_PRESENT_OPTIONS_NONE,
            };
            let props = |r#type| D2D1_RENDER_TARGET_PROPERTIES {
                r#type,
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let gpu = accelerated
                .then(|| {
                    factory
                        .CreateHwndRenderTarget(&props(D2D1_RENDER_TARGET_TYPE_HARDWARE), &hwnd)
                        .ok()
                })
                .flatten();
            let hardware = gpu.is_some();
            let target = match gpu {
                Some(target) => target,
                None => factory
                    .CreateHwndRenderTarget(&props(D2D1_RENDER_TARGET_TYPE_SOFTWARE), &hwnd)?,
            };
            Self::from_target(target.cast()?, hardware)
        }
    }

    #[cfg(test)]
    pub fn for_dc(
        dc: windows::Win32::Graphics::Gdi::HDC,
        area: &windows::Win32::Foundation::RECT,
    ) -> Result<Self> {
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let target = factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                dpiX: 96.,
                dpiY: 96.,
                ..Default::default()
            })?;
            target.BindDC(dc, area)?;
            Self::from_target(target.cast()?, false)
        }
    }

    fn from_target(target: ID2D1RenderTarget, hardware: bool) -> Result<Self> {
        unsafe {
            let fonts = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let brush = target.CreateSolidColorBrush(&rgba(WHITE, 1.0), None)?;
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            Ok(Self {
                window_target: target.cast().ok(),
                hardware,
                fonts,
                brush,
                rounded_stroke: target.GetFactory().ok().and_then(|factory| {
                    factory
                        .CreateStrokeStyle(
                            &D2D1_STROKE_STYLE_PROPERTIES {
                                startCap: D2D1_CAP_STYLE_ROUND,
                                endCap: D2D1_CAP_STYLE_ROUND,
                                miterLimit: 10.0,
                                ..Default::default()
                            },
                            None,
                        )
                        .ok()
                }),
                perimeter: None,
                arc_bloom: None,
                wallpaper: None,
                currents_poster: None,
                video_wallpaper: None,
                video_source: None,
                video_blur: None,
                custom_image: None,
                brand: None,
                thumbnails: Vec::new(),
                target,
                glows: HashMap::new(),
                star_shape: None,
                formats: HashMap::new(),
                labels: HashMap::new(),
                outlines: HashMap::new(),
                disc_brush: None,
                artwork: None,
                cover: None,
                blur: None,
            })
        }
    }

    pub fn begin(&self, color: Color) {
        unsafe {
            self.target.BeginDraw();
            self.target.SetTransform(&identity());
            self.target.Clear(Some(&rgba(color, 1.0)));
        }
    }
    pub fn end(&self) -> Result<()> {
        unsafe {
            self.target.EndDraw(None, None)?;
            if let Some(window) = &self.window_target {
                let _ = window.CheckWindowState();
            }
            Ok(())
        }
    }

    pub fn opacity_group(&mut self, area: Rect, opacity: f32, draw: impl FnOnce(&mut Self)) {
        if opacity <= 0.0 {
            return;
        }
        if opacity >= 1.0 {
            draw(self);
            return;
        }
        let layer = D2D1_LAYER_PARAMETERS {
            contentBounds: area,
            maskTransform: identity(),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            opacity,
            ..Default::default()
        };
        unsafe {
            self.target.PushLayer(&layer, None::<&ID2D1Layer>);
        }
        draw(self);
        unsafe {
            self.target.PopLayer();
        }
    }

    pub fn radial_mask(
        &mut self,
        x: f32,
        y: f32,
        rx: f32,
        ry: f32,
        peak_alpha: f32,
        draw: impl FnOnce(&mut Self),
    ) {
        let opacity = peak_alpha.clamp(0.0, 1.0);
        if opacity <= 0.01 || rx <= 1.0 || ry <= 1.0 {
            return;
        }
        unsafe {
            let stops = [(0.0, 1.0), (0.24, 0.68), (0.55, 0.25), (0.82, 0.05), (1.0, 0.0)].map(
                |(pos, a)| D2D1_GRADIENT_STOP {
                    position: pos,
                    color: rgba(WHITE, a),
                },
            );
            let Ok(collection) = self.target.CreateGradientStopCollection(
                &stops,
                D2D1_GAMMA_1_0,
                D2D1_EXTEND_MODE_CLAMP,
            ) else {
                return;
            };
            let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                center: point(x, y),
                gradientOriginOffset: point(0.0, 0.0),
                radiusX: rx,
                radiusY: ry,
            };
            let Ok(radial) = self.target.CreateRadialGradientBrush(&props, None, &collection) else {
                return;
            };
            let Ok(mask_brush) = radial.cast::<ID2D1Brush>() else {
                return;
            };
            let layer = D2D1_LAYER_PARAMETERS {
                contentBounds: rect(x - rx - 4.0, y - ry - 4.0, rx * 2.0 + 8.0, ry * 2.0 + 8.0),
                maskTransform: identity(),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                opacity,
                opacityBrush: std::mem::ManuallyDrop::new(Some(mask_brush)),
                ..Default::default()
            };
            self.target.PushLayer(&layer, None::<&ID2D1Layer>);
            draw(self);
            self.target.PopLayer();
            let _ = std::mem::ManuallyDrop::into_inner(std::ptr::read(&layer.opacityBrush));
        }
    }

    pub fn occluded(&self) -> bool {
        self.window_target.as_ref().is_some_and(|target| unsafe {
            target
                .CheckWindowState()
                .contains(D2D1_WINDOW_STATE_OCCLUDED)
        })
    }

    pub fn line(
        &self,
        x: f32,
        y: f32,
        end_x: f32,
        end_y: f32,
        width: f32,
        color: Color,
        alpha: f32,
    ) {
        unsafe {
            self.brush.SetColor(&rgba(color, alpha));
            self.target
                .DrawLine(point(x, y), point(end_x, end_y), &self.brush, width, None);
        }
    }

    unsafe fn gradient_brush(
        &self,
        p0: (f32, f32),
        p1: (f32, f32),
        c0: Color,
        a0: f32,
        c1: Color,
        a1: f32,
    ) -> Option<ID2D1LinearGradientBrush> {
        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: rgba(c0, a0),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: rgba(c1, a1),
            },
        ];
        let collection = self
            .target
            .CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
            .ok()?;
        let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
            startPoint: point(p0.0, p0.1),
            endPoint: point(p1.0, p1.1),
        };
        self.target
            .CreateLinearGradientBrush(&props, None, &collection)
            .ok()
    }

    pub fn gradient_line(
        &self,
        p0: (f32, f32),
        p1: (f32, f32),
        width: f32,
        c0: Color,
        a0: f32,
        c1: Color,
        a1: f32,
    ) {
        if a0 <= 0.001 && a1 <= 0.001 {
            return;
        }
        unsafe {
            if c0 == c1 && (a0 - a1).abs() < 0.01 {
                self.brush.SetColor(&rgba(c0, a0));
                self.target.DrawLine(
                    point(p0.0, p0.1),
                    point(p1.0, p1.1),
                    &self.brush,
                    width,
                    self.rounded_stroke.as_ref(),
                );
            } else if let Some(brush) = self.gradient_brush(p0, p1, c0, a0, c1, a1) {
                self.target.DrawLine(
                    point(p0.0, p0.1),
                    point(p1.0, p1.1),
                    &brush,
                    width,
                    self.rounded_stroke.as_ref(),
                );
            }
        }
    }

    pub fn bezier(
        &self,
        p0: (f32, f32),
        c1_pt: (f32, f32),
        c2_pt: (f32, f32),
        p1: (f32, f32),
        width: f32,
        c0: Color,
        a0: f32,
        c1: Color,
        a1: f32,
    ) {
        if a0 <= 0.001 && a1 <= 0.001 {
            return;
        }
        unsafe {
            let Ok(factory) = self.target.GetFactory() else {
                return;
            };
            let Ok(path) = factory.CreatePathGeometry() else {
                return;
            };
            let Ok(sink) = path.Open() else {
                return;
            };
            sink.BeginFigure(point(p0.0, p0.1), D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                point1: point(c1_pt.0, c1_pt.1),
                point2: point(c2_pt.0, c2_pt.1),
                point3: point(p1.0, p1.1),
            });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            if sink.Close().is_err() {
                return;
            }
            if c0 == c1 && (a0 - a1).abs() < 0.01 {
                self.brush.SetColor(&rgba(c0, a0));
                self.target.DrawGeometry(
                    &path,
                    &self.brush,
                    width,
                    self.rounded_stroke.as_ref(),
                );
            } else if let Some(brush) = self.gradient_brush(p0, p1, c0, a0, c1, a1) {
                self.target
                    .DrawGeometry(&path, &brush, width, self.rounded_stroke.as_ref());
            }
        }
    }

    pub fn poly(&self, pts: &[(f32, f32)], color: Color, alpha: f32) {
        if pts.len() < 3 || alpha <= 0.002 {
            return;
        }
        unsafe {
            let Ok(factory) = self.target.GetFactory() else {
                return;
            };
            let Ok(path) = factory.CreatePathGeometry() else {
                return;
            };
            let Ok(sink) = path.Open() else {
                return;
            };
            sink.BeginFigure(point(pts[0].0, pts[0].1), D2D1_FIGURE_BEGIN_FILLED);
            for &(x, y) in &pts[1..] {
                sink.AddLine(point(x, y));
            }
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            if sink.Close().is_ok() {
                self.brush.SetColor(&rgba(color, alpha));
                self.target.FillGeometry(&path, &self.brush, None);
            }
        }
    }

    pub fn stroke_poly(
        &self,
        pts: &[(f32, f32)],
        width: f32,
        color: Color,
        alpha: f32,
        closed: bool,
    ) {
        if pts.len() < 2 || alpha <= 0.002 {
            return;
        }
        unsafe {
            let Ok(factory) = self.target.GetFactory() else {
                return;
            };
            let Ok(path) = factory.CreatePathGeometry() else {
                return;
            };
            let Ok(sink) = path.Open() else {
                return;
            };
            sink.BeginFigure(point(pts[0].0, pts[0].1), D2D1_FIGURE_BEGIN_HOLLOW);
            for &(x, y) in &pts[1..] {
                sink.AddLine(point(x, y));
            }
            sink.EndFigure(if closed {
                D2D1_FIGURE_END_CLOSED
            } else {
                D2D1_FIGURE_END_OPEN
            });
            if sink.Close().is_ok() {
                self.brush.SetColor(&rgba(color, alpha));
                self.target
                    .DrawGeometry(&path, &self.brush, width, self.rounded_stroke.as_ref());
            }
        }
    }

    pub fn smooth_curve_stream(
        &self,
        pts: &[(f32, f32)],
        width: f32,
        stops: &[(f32, Color, f32)],
    ) {
        if pts.len() < 2 || stops.len() < 2 {
            return;
        }
        unsafe {
            let Ok(factory) = self.target.GetFactory() else {
                return;
            };
            let Ok(path) = factory.CreatePathGeometry() else {
                return;
            };
            let Ok(sink) = path.Open() else {
                return;
            };
            sink.BeginFigure(point(pts[0].0, pts[0].1), D2D1_FIGURE_BEGIN_HOLLOW);
            let last = pts.len() - 1;
            for i in 0..last {
                let p0 = pts[i];
                let p1 = pts[i + 1];
                let pm1 = pts[i.saturating_sub(1)];
                let p2 = pts[(i + 2).min(last)];
                let c1 = point(p0.0 + (p1.0 - pm1.0) / 6.0, p0.1 + (p1.1 - pm1.1) / 6.0);
                let c2 = point(p1.0 - (p2.0 - p0.0) / 6.0, p1.1 - (p2.1 - p0.1) / 6.0);
                sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                    point1: c1,
                    point2: c2,
                    point3: point(p1.0, p1.1),
                });
            }
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            if sink.Close().is_err() {
                return;
            }
            let d2d_stops: Vec<D2D1_GRADIENT_STOP> = stops
                .iter()
                .map(|&(pos, col, al)| D2D1_GRADIENT_STOP {
                    position: pos.clamp(0.0, 1.0),
                    color: rgba(col, al),
                })
                .collect();
            let Ok(collection) = self.target.CreateGradientStopCollection(
                &d2d_stops,
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            ) else {
                return;
            };
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: point(pts[0].0, 0.0),
                endPoint: point(pts[last].0, 0.0),
            };
            if let Ok(brush) = self.target.CreateLinearGradientBrush(&props, None, &collection) {
                self.target
                    .DrawGeometry(&path, &brush, width, self.rounded_stroke.as_ref());
            }
        }
    }

    pub fn spectrum(
        &self,
        x: f32,
        y: f32,
        segments: &[(f32, f32, f32)],
        inner: f32,
        width: f32,
        color: Color,
        alpha: f32,
    ) {
        unsafe {
            self.brush.SetColor(&rgba(color, alpha));
            for &(cos, sin, length) in segments {
                let outer = inner + length;
                self.target.DrawLine(
                    point(x + inner * cos, y + inner * sin),
                    point(x + outer * cos, y + outer * sin),
                    &self.brush,
                    width,
                    self.rounded_stroke.as_ref(),
                );
            }
        }
    }

    pub fn perimeter(&mut self, width: f32, height: f32, color: Color, alpha: f32) {
        let key = color.map(|v| (v * 255.0).round() as u8);
        let aspect = (width / height * 1000.).round() as u32;
        if self
            .perimeter
            .as_ref()
            .is_none_or(|(rgb, ratio, _)| *rgb != key || *ratio != aspect)
        {
            let short = width.min(height);
            let (w, h) = (
                (width / short * 160.).round().clamp(1., 768.) as u32,
                (height / short * 160.).round().clamp(1., 768.) as u32,
            );
            let fade = |d: f32| {
                let shoulder = (1.0 - d / 0.13).max(0.0);
                let rim = (1.0 - d / 0.031).max(0.0);
                0.58 * shoulder.powi(3) + 0.42 * rim
            };
            let image = RgbaImage::from_fn(w, h, |x, y| {
                let dx = x.min(w - 1 - x) as f32 * width / (w - 1).max(1) as f32 / short;
                let dy = y.min(h - 1 - y) as f32 * height / (h - 1).max(1) as f32 / short;
                let a = 1.0 - (1.0 - fade(dx)) * (1.0 - fade(dy));
                image::Rgba([key[0], key[1], key[2], (255. * a).round() as u8])
            });
            self.perimeter = self.bitmap(&image).ok().map(|bmp| (key, aspect, bmp));
        }
        if let Some((_, _, bitmap)) = &self.perimeter {
            unsafe {
                self.target.DrawBitmap(
                    bitmap,
                    Some(&rect(0., 0., width, height)),
                    alpha,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }
        }
    }

    pub fn edge_arc(
        &mut self,
        width: f32,
        height: f32,
        center: f32,
        span: f32,
        bass: f32,
        color: Color,
    ) {
        let short = width.min(height).max(1.0);
        let bw = ((width / short * 160.0).round() as u32).clamp(32, 360);
        let bh = ((height / short * 160.0).round() as u32).clamp(32, 360);
        let center = center.rem_euclid(1.0);
        let span = span.clamp(0.12, 0.30);
        let bass = bass.clamp(0.0, 1.0);

        let perim = (2.0 * (width + height)).max(1.0);
        let f_top = width / perim;
        let f_right = f_top + height / perim;
        let f_bot = f_right + width / perim;
        let half_span = span * 0.50;
        let sigma = (span * 0.34).max(0.045);
        let reach = 0.068 + bass * 0.068;
        let decay = 0.020 + bass * 0.022;

        let sample_rect = |u: f32, margin: f32| -> (f32, f32) {
            let s = u.rem_euclid(1.0);
            if s < f_top {
                let frac = s / f_top.max(1e-6);
                (margin + frac * (width - 2.0 * margin), margin)
            } else if s < f_right {
                let frac = (s - f_top) / (f_right - f_top).max(1e-6);
                (width - margin, margin + frac * (height - 2.0 * margin))
            } else if s < f_bot {
                let frac = (s - f_right) / (f_bot - f_right).max(1e-6);
                (width - margin - frac * (width - 2.0 * margin), height - margin)
            } else {
                let frac = (s - f_bot) / (1.0 - f_bot).max(1e-6);
                (margin, height - margin - frac * (height - 2.0 * margin))
            }
        };

        if self
            .arc_bloom
            .as_ref()
            .is_none_or(|(cw, ch, _, _)| (*cw, *ch) != (bw, bh))
        {
            let len = bw as usize * bh as usize * 4;
            let props = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
            };
            let pixels = vec![0_u8; len];
            if let Ok(bmp) = unsafe {
                self.target.CreateBitmap(
                    D2D_SIZE_U { width: bw, height: bh },
                    Some(pixels.as_ptr().cast()),
                    bw * 4,
                    &props,
                )
            } {
                self.arc_bloom = Some((bw, bh, bmp, pixels));
            } else {
                return;
            }
        }

        let Some((_, _, bitmap, pixels)) = &mut self.arc_bloom else {
            return;
        };
        let gain = 0.68 + 0.32 * bass;
        let reach_px = reach * short;
        let inv_2s2 = 1.0 / (2.0 * sigma * sigma);
        let wall_weight = |d_px: f32, u: f32| -> (f32, f32) {
            if d_px >= reach_px {
                return (0.0, 0.0);
            }
            let delta = (u - center).rem_euclid(1.0);
            let d_arc = delta.min(1.0 - delta);
            let w_arc = (-d_arc * d_arc * inv_2s2).exp();
            if w_arc < 0.004 {
                return (0.0, 0.0);
            }
            let d = d_px / short;
            let env = (1.0 - d / reach).clamp(0.0, 1.0);
            let glow = (-d / decay).exp() * env * w_arc;
            let core = (-d / 0.011).exp() * env * w_arc;
            (glow, core)
        };

        for py in 0..bh {
            let y = py as f32 * height / (bh - 1).max(1) as f32;
            let dt = y;
            let db = height - y;
            let u_right = f_top + (y / height) * (f_right - f_top);
            let u_left = f_bot + (1.0 - y / height) * (1.0 - f_bot);
            for px in 0..bw {
                let x = px as f32 * width / (bw - 1).max(1) as f32;
                let out_idx = ((py * bw + px) as usize) * 4;
                if x > reach_px && width - x > reach_px && dt > reach_px && db > reach_px {
                    pixels[out_idx..out_idx + 4].fill(0);
                    continue;
                }
                let u_top = (x / width) * f_top;
                let u_bot = f_right + (1.0 - x / width) * (f_bot - f_right);
                let (gt, ct) = wall_weight(dt, u_top);
                let (gr, cr) = wall_weight(width - x, u_right);
                let (gb, cb) = wall_weight(db, u_bot);
                let (gl, cl) = wall_weight(x, u_left);
                let glow_e = 1.0 - (1.0 - gt) * (1.0 - gr) * (1.0 - gb) * (1.0 - gl);
                let core_e = 1.0 - (1.0 - ct) * (1.0 - cr) * (1.0 - cb) * (1.0 - cl);
                let alpha = (glow_e * gain).clamp(0.0, 1.0);
                if alpha < 0.003 {
                    pixels[out_idx..out_idx + 4].fill(0);
                    continue;
                }
                let hot = (0.56 * core_e).clamp(0.0, 0.72);
                let tone = blend(color, WHITE, hot);
                let a = (alpha * 255.0).round() as u8;
                pixels[out_idx] = (tone[2] * alpha * 255.0).round() as u8;
                pixels[out_idx + 1] = (tone[1] * alpha * 255.0).round() as u8;
                pixels[out_idx + 2] = (tone[0] * alpha * 255.0).round() as u8;
                pixels[out_idx + 3] = a;
            }
        }

        unsafe {
            let _ = bitmap.CopyFromMemory(None, pixels.as_ptr().cast(), bw * 4);
            self.target.DrawBitmap(
                &*bitmap,
                Some(&rect(0.0, 0.0, width, height)),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
        }

        // Crisp rectangular border hairline following the exact straight edges & 90-degree corners
        let scale = (short / 865.0).clamp(0.75, 2.0);
        let inset = (1.1 * scale).max(1.0);
        let Ok(factory) = (unsafe { self.target.GetFactory() }) else {
            return;
        };
        let u0 = center - half_span;
        let u1 = center + half_span;
        let p_mid = sample_rect(center, inset);
        let p_left = sample_rect(u0, inset);
        let p_right = sample_rect(u1, inset);
        let grad_r = (p_left.0 - p_mid.0)
            .hypot(p_left.1 - p_mid.1)
            .min((p_right.0 - p_mid.0).hypot(p_right.1 - p_mid.1))
            .max(16.0);

        let mut milestones = Vec::with_capacity(12);
        milestones.push(u0);
        for wrap in -1..=1 {
            let base = wrap as f32;
            for corner in [0.0_f32, f_top, f_right, f_bot] {
                let uc = base + corner;
                if uc > u0 + 1e-4 && uc < u1 - 1e-4 {
                    milestones.push(uc);
                }
            }
        }
        milestones.push(u1);
        milestones.sort_by(|a, b| a.total_cmp(b));

        let Ok(path) = (unsafe { factory.CreatePathGeometry() }) else {
            return;
        };
        let Ok(sink) = (unsafe { path.Open() }) else {
            return;
        };
        unsafe {
            sink.BeginFigure(point(p_left.0, p_left.1), D2D1_FIGURE_BEGIN_HOLLOW);
            for &um in &milestones[1..] {
                let pt = sample_rect(um, inset);
                sink.AddLine(point(pt.0, pt.1));
            }
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            if sink.Close().is_err() {
                return;
            }
            let stops = [
                (0.0, blend(color, WHITE, 0.72), 1.0),
                (0.28, blend(color, WHITE, 0.50), 0.76),
                (0.58, blend(color, WHITE, 0.24), 0.34),
                (0.84, color, 0.08),
                (1.0, color, 0.0),
            ]
            .map(|(position, tone, a)| D2D1_GRADIENT_STOP {
                position,
                color: rgba(tone, a),
            });
            let Ok(collection) = self.target.CreateGradientStopCollection(
                &stops,
                D2D1_GAMMA_1_0,
                D2D1_EXTEND_MODE_CLAMP,
            ) else {
                return;
            };
            let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                center: point(p_mid.0, p_mid.1),
                gradientOriginOffset: point(0.0, 0.0),
                radiusX: grad_r,
                radiusY: grad_r,
            };
            let Ok(grad) = self
                .target
                .CreateRadialGradientBrush(&props, None, &collection)
            else {
                return;
            };
            grad.SetOpacity((gain * 0.34).clamp(0.0, 1.0));
            self.target.DrawGeometry(
                &path,
                &grad,
                5.0 * scale,
                self.rounded_stroke.as_ref(),
            );
            grad.SetOpacity((gain * 0.94).clamp(0.0, 1.0));
            self.target.DrawGeometry(
                &path,
                &grad,
                1.95 * scale,
                self.rounded_stroke.as_ref(),
            );
        }
    }

    pub fn brand(&mut self, area: Rect) {
        if self.brand.is_none() {
            let image = image::load_from_memory(include_bytes!("../assets/ultratone.png"))
                .expect("valid bundled Ultratone mark")
                .into_rgba8();
            self.brand = self.bitmap(&image).ok();
        }
        if let Some(bitmap) = &self.brand {
            self.draw_cover(bitmap, area, 1.0);
        }
    }

    fn sync_video_bitmap(&mut self, frame: &Arc<VideoFrame>) -> Result<()> {
        let stale = self
            .video_wallpaper
            .as_ref()
            .is_none_or(|(w, h, _)| (*w, *h) != (frame.width, frame.height));
        if stale {
            let props = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                dpiX: 96.0,
                dpiY: 96.0,
            };
            let bitmap = unsafe {
                self.target.CreateBitmap(
                    D2D_SIZE_U {
                        width: frame.width,
                        height: frame.height,
                    },
                    Some(frame.pixels.as_ptr().cast()),
                    frame.width * 4,
                    &props,
                )?
            };
            self.video_wallpaper = Some((frame.width, frame.height, bitmap));
            self.video_source = Some(frame.clone());
        } else if !self
            .video_source
            .as_ref()
            .is_some_and(|prev| Arc::ptr_eq(prev, frame))
        {
            if let Some((_, _, bitmap)) = &self.video_wallpaper {
                unsafe {
                    bitmap.CopyFromMemory(
                        None,
                        frame.pixels.as_ptr().cast(),
                        frame.width * 4,
                    )?;
                }
            }
            self.video_source = Some(frame.clone());
        }
        Ok(())
    }

    fn draw_video_frame(&mut self, area: Rect, frame: &Arc<VideoFrame>) -> Result<()> {
        self.sync_video_bitmap(frame)?;
        if let Some((_, _, bitmap)) = &self.video_wallpaper {
            self.draw_cover(bitmap, area, 1.0);
        }
        Ok(())
    }

    pub fn wallpaper(
        &mut self,
        area: Rect,
        time: f32,
        kind: Wallpaper,
        video: Option<&Arc<VideoFrame>>,
        custom_image: Option<&Arc<RgbaImage>>,
    ) -> Result<()> {
        if kind == Wallpaper::Currents {
            self.wallpaper = None;
            self.custom_image = None;
            if let Some(frame) = video {
                return self.draw_video_frame(area, frame);
            }
            if self.currents_poster.is_none() {
                let poster =
                    image::load_from_memory(include_bytes!("../assets/currents-poster.jpg"))
                        .expect("valid bundled Currents poster")
                        .into_rgba8();
                self.currents_poster = Some(self.bitmap(&poster)?);
            }
            if let Some(bitmap) = &self.currents_poster {
                self.draw_cover(bitmap, area, 1.0);
            }
            return Ok(());
        }

        if kind == Wallpaper::Custom {
            self.wallpaper = None;
            if let Some(frame) = video {
                self.custom_image = None;
                return self.draw_video_frame(area, frame);
            }
            self.video_wallpaper = None;
            self.video_source = None;
            let Some(image) = custom_image else {
                self.custom_image = None;
                return Err(E_FAIL.into());
            };
            let cached = self
                .custom_image
                .as_ref()
                .is_some_and(|(prev, _)| Arc::ptr_eq(prev, image));
            if !cached {
                let bitmap = self.bitmap(image)?;
                self.custom_image = Some((image.clone(), bitmap));
            }
            if let Some((_, bitmap)) = &self.custom_image {
                self.draw_cover(bitmap, area, 1.0);
            }
            return Ok(());
        }

        if kind == Wallpaper::LiquidGlass {
            self.wallpaper = None;
            self.custom_image = None;
            return Err(E_FAIL.into());
        }

        self.video_wallpaper = None;
        self.video_source = None;
        self.video_blur = None;
        self.custom_image = None;
        if self.wallpaper.is_none() {
            let flow = SandFlow::load();
            self.wallpaper = Some(SandWallpaper {
                base: self.bitmap(&flow.base)?,
                highlights: self.bitmap(&flow.highlights)?,
                sand: self.bitmap(&flow.frame)?,
                flow,
            });
        }
        let wallpaper = self.wallpaper.as_mut().unwrap();
        unsafe {
            if wallpaper.flow.update(time) {
                let frame = &wallpaper.flow.frame;
                wallpaper.sand.CopyFromMemory(
                    None,
                    frame.as_raw().as_ptr().cast(),
                    frame.width() * 4,
                )?;
            }
            let size = wallpaper.base.GetSize();
            let (w, h) = (area.right - area.left, area.bottom - area.top);
            let cover = (w / size.width).max(h / size.height);
            let (width, height) = (cover * size.width, cover * size.height);
            let (x, y) = (area.left + (w - width) * 0.5, area.top + (h - height) * 0.5);
            let full = rect(x, y, width, height);
            let top = height * wallpaper.flow.top;
            let sand = rect(x, y + top, width, height - top);
            self.target
                .PushAxisAlignedClip(&area, D2D1_ANTIALIAS_MODE_ALIASED);
            for (bitmap, bounds, opacity) in [
                (&wallpaper.base, full, 1.0),
                (&wallpaper.sand, sand, 1.0),
                (&wallpaper.highlights, full, sun_pulse(time)),
            ] {
                self.target.DrawBitmap(
                    bitmap,
                    Some(&bounds),
                    opacity,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }
            self.target.PopAxisAlignedClip();
        }
        Ok(())
    }

    pub fn thumbnail(&mut self, image: &Arc<RgbaImage>, area: Rect) -> bool {
        if self.thumbnails.len() >= 40 {
            self.thumbnails.clear();
        }
        let i = self
            .thumbnails
            .iter()
            .position(|(cached, _)| Arc::ptr_eq(image, cached));
        let i = if let Some(i) = i {
            i
        } else if let Ok(bmp) = self.bitmap(image) {
            self.thumbnails.push((image.clone(), bmp));
            self.thumbnails.len() - 1
        } else {
            return false;
        };
        self.draw_cover(&self.thumbnails[i].1, area, 1.0);
        true
    }
    pub fn fill(&self, bounds: Rect, color: Color, alpha: f32) {
        unsafe {
            self.brush.SetColor(&rgba(color, alpha));
            self.target.FillRectangle(&bounds, &self.brush);
        }
    }
    pub fn rounded(&self, bounds: Rect, radius: f32, color: Color, alpha: f32) {
        let shape = D2D1_ROUNDED_RECT {
            rect: bounds,
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            self.brush.SetColor(&rgba(color, alpha));
            self.target.FillRoundedRectangle(&shape, &self.brush);
        }
    }
    pub fn outline(&self, bounds: Rect, radius: f32, color: Color, alpha: f32) {
        let shape = D2D1_ROUNDED_RECT {
            rect: bounds,
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            self.brush.SetColor(&rgba(color, alpha));
            self.target
                .DrawRoundedRectangle(&shape, &self.brush, 1.0, None);
        }
    }
    pub fn circle(&self, x: f32, y: f32, r: f32, color: Color, alpha: f32) {
        let ellipse = D2D1_ELLIPSE {
            point: point(x, y),
            radiusX: r,
            radiusY: r,
        };
        unsafe {
            self.brush.SetColor(&rgba(color, alpha));
            self.target.FillEllipse(&ellipse, &self.brush);
        }
    }
    pub fn star(&mut self, x: f32, y: f32, r: f32, color: Color, alpha: f32) {
        self.star_scaled(x, y, r, r, color, alpha);
    }

    pub fn star_scaled(
        &mut self,
        x: f32,
        y: f32,
        rx: f32,
        ry: f32,
        color: Color,
        alpha: f32,
    ) {
        if alpha <= 0.002 || rx <= 0.1 || ry <= 0.1 {
            return;
        }
        unsafe {
            if self.star_shape.is_none() {
                if let Ok(factory) = self.target.GetFactory() {
                    if let Ok(path) = factory.CreatePathGeometry() {
                        if let Ok(sink) = path.Open() {
                            sink.BeginFigure(point(0.0, -1.0), D2D1_FIGURE_BEGIN_FILLED);
                            for target in [
                                point(1.0, 0.0),
                                point(0.0, 1.0),
                                point(-1.0, 0.0),
                                point(0.0, -1.0),
                            ] {
                                sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                                    point1: point(0.0, 0.0),
                                    point2: target,
                                });
                            }
                            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                            if sink.Close().is_ok() {
                                self.star_shape = Some(path);
                            }
                        }
                    }
                }
            }
            let Some(shape) = &self.star_shape else {
                self.circle(x, y, rx.min(ry) * 0.45, color, alpha);
                return;
            };
            self.brush.SetColor(&rgba(color, alpha));
            self.target.SetTransform(&Matrix3x2 {
                M11: rx,
                M22: ry,
                M31: x,
                M32: y,
                ..identity()
            });
            self.target.FillGeometry(shape, &self.brush, None);
            self.target.SetTransform(&identity());
        }
    }

    pub fn ring(&self, x: f32, y: f32, r: f32, width: f32, color: Color, alpha: f32) {
        let ellipse = D2D1_ELLIPSE {
            point: point(x, y),
            radiusX: r,
            radiusY: r,
        };
        unsafe {
            self.brush.SetColor(&rgba(color, alpha));
            self.target.DrawEllipse(&ellipse, &self.brush, width, None);
        }
    }
    pub fn glow(&mut self, x: f32, y: f32, rx: f32, ry: f32, color: Color, alpha: f32) {
        let key = color.map(|n| (n.clamp(0.0, 1.0) * 255.0).round() as u8);
        if self.glows.len() > 24 {
            self.glows.clear();
        }
        unsafe {
            if !self.glows.contains_key(&key) {
                let stops =
                    [(0.0, 1.0), (0.24, 0.61), (0.57, 0.19), (1.0, 0.0)].map(|(position, a)| {
                        D2D1_GRADIENT_STOP {
                            position,
                            color: rgba(color, a),
                        }
                    });
                if let Ok(stops) = self.target.CreateGradientStopCollection(
                    &stops,
                    D2D1_GAMMA_1_0,
                    D2D1_EXTEND_MODE_CLAMP,
                ) {
                    let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                        center: point(x, y),
                        gradientOriginOffset: point(0.0, 0.0),
                        radiusX: rx,
                        radiusY: ry,
                    };
                    if let Ok(brush) = self.target.CreateRadialGradientBrush(&props, None, &stops) {
                        self.glows.insert(key, brush);
                    }
                }
            }
            if let Some(brush) = self.glows.get(&key) {
                brush.SetCenter(point(x, y));
                brush.SetRadiusX(rx);
                brush.SetRadiusY(ry);
                brush.SetOpacity(alpha.clamp(0.0, 1.0));
                let ellipse = D2D1_ELLIPSE {
                    point: point(x, y),
                    radiusX: rx,
                    radiusY: ry,
                };
                self.target.FillEllipse(&ellipse, brush);
            }
        }
    }

    fn layout(&mut self, text: &str, font: Font) -> Option<Label> {
        let key = (font, text.to_owned());
        if let Some(label) = self.labels.get(&key) {
            return Some(label.clone());
        }
        if self.labels.len() >= 720 {
            self.labels.clear();
        }
        unsafe {
            let format = if let Some(format) = self.formats.get(&font) {
                format.clone()
            } else {
                let (family, weight, style) = font.props();
                let format = self
                    .fonts
                    .CreateTextFormat(
                        family,
                        None,
                        weight,
                        style,
                        DWRITE_FONT_STRETCH_NORMAL,
                        48.0,
                        w!("en-US"),
                    )
                    .ok()?;
                format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP).ok()?;
                self.formats.insert(font, format.clone());
                format
            };
            let utf16: Vec<_> = text.encode_utf16().collect();
            let layout = self
                .fonts
                .CreateTextLayout(&utf16, &format, 14000.0, 144.0)
                .ok()?;
            let mut metrics = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut metrics).ok()?;
            let label = (
                layout,
                metrics.widthIncludingTrailingWhitespace,
                metrics.height,
            );
            self.labels.insert(key, label.clone());
            Some(label)
        }
    }

    pub fn width(&mut self, text: &str, font: Font, size: f32) -> f32 {
        self.layout(text, font)
            .map_or(0.0, |label| label.1 * size / 48.0)
    }
    pub fn text(
        &mut self,
        text: &str,
        font: Font,
        size: f32,
        x: f32,
        y: f32,
        color: Color,
        alpha: f32,
    ) {
        let Some((layout, _, height)) = self.layout(text, font) else {
            return;
        };
        let s = size / 48.0;
        let matrix = Matrix3x2 {
            M11: s,
            M22: s,
            M31: x,
            M32: y - height * s * 0.50,
            ..identity()
        };
        unsafe {
            self.brush.SetColor(&rgba(color, alpha));
            self.target.SetTransform(&matrix);
            self.target.DrawTextLayout(
                point(0.0, 0.0),
                &layout,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_NO_SNAP,
            );
            self.target.SetTransform(&identity());
        }
    }
    pub fn center(
        &mut self,
        text: &str,
        font: Font,
        size: f32,
        x: f32,
        y: f32,
        color: Color,
        alpha: f32,
    ) {
        let width = self.width(text, font, size);
        self.text(text, font, size, x - width / 2.0, y, color, alpha);
    }

    fn word_path(&mut self, font: Font, text: &str) -> Option<ID2D1PathGeometry> {
        let key = (font, text.to_owned());
        if let Some(path) = self.outlines.get(&key) {
            return Some(path.clone());
        }
        let (family, weight, style) = font.props();
        unsafe {
            let mut system = None;
            self.fonts
                .GetSystemFontCollection(&mut system, false)
                .ok()?;
            let system = system?;
            let mut index = 0;
            let mut exists = windows::core::BOOL::default();
            system
                .FindFamilyName(family, &mut index, &mut exists)
                .ok()?;
            if !exists.as_bool() {
                return None;
            }
            let face = system
                .GetFontFamily(index)
                .ok()?
                .GetFirstMatchingFont(weight, DWRITE_FONT_STRETCH_NORMAL, style)
                .ok()?
                .CreateFontFace()
                .ok()?;
            let codes: Vec<u32> = text.chars().map(u32::from).collect();
            let count = codes.len() as u32;
            let mut glyphs = vec![0; codes.len()];
            face.GetGlyphIndices(codes.as_ptr(), count, glyphs.as_mut_ptr()).ok()?;
            if count == 0 || glyphs.contains(&0) {
                return None;
            }
            let path = self.target.GetFactory().ok()?.CreatePathGeometry().ok()?;
            let sink = path.Open().ok()?;
            face.GetGlyphRunOutline(48.0, glyphs.as_ptr(), None, None, count, false, false, &sink)
                .ok()?;
            sink.Close().ok()?;
            if self.outlines.len() >= 300 {
                self.outlines.clear();
            }
            self.outlines.insert(key, path.clone());
            Some(path)
        }
    }

    pub fn outlined_word(
        &mut self,
        text: &str,
        font: Font,
        size: f32,
        x: f32,
        y: f32,
        color: Color,
        alpha: f32,
    ) {
        // Keep shaped scripts on the normal text path instead of splitting their glyph clusters.
        let Some(path) = text.is_ascii().then(|| self.word_path(font, text)).flatten() else {
            self.text(text, font, size, x, y, color, alpha);
            return;
        };
        let Some((layout, _, height)) = self.layout(text, font) else {
            return;
        };
        let mut metrics = [DWRITE_LINE_METRICS::default()];
        let mut count = 0;
        unsafe {
            if layout
                .GetLineMetrics(Some(&mut metrics), &mut count)
                .is_err()
            {
                return;
            }
            let scale = size / 48.0;
            self.target.SetTransform(&Matrix3x2 {
                M11: scale,
                M22: scale,
                M31: x,
                M32: y + (metrics[0].baseline - height * 0.5) * scale,
                ..identity()
            });
            for (tone, width) in [(color, 4.5), (INK, 2.8), (color, 1.0)] {
                self.brush.SetColor(&rgba(tone, alpha));
                self.target
                    .DrawGeometry(&path, &self.brush, width, self.rounded_stroke.as_ref());
            }
            self.target.SetTransform(&identity());
        }
    }
    pub fn capped(
        &mut self,
        text: &str,
        font: Font,
        size: f32,
        x: f32,
        y: f32,
        width: f32,
        color: Color,
        alpha: f32,
    ) {
        let clipping = rect(x, y - size, width, size * 2.0);
        unsafe {
            self.target
                .PushAxisAlignedClip(&clipping, D2D1_ANTIALIAS_MODE_ALIASED);
        }
        self.text(text, font, size, x, y, color, alpha);
        unsafe {
            self.target.PopAxisAlignedClip();
        }
    }

    pub fn ellipsized(
        &mut self,
        text: &str,
        font: Font,
        size: f32,
        x: f32,
        y: f32,
        width: f32,
        color: Color,
        alpha: f32,
    ) {
        let measured = self.width(text, font, size);
        if measured <= width {
            self.text(text, font, size, x, y, color, alpha);
            return;
        }
        let ends: Vec<_> = text.char_indices().map(|(index, _)| index).collect();
        let mut clipped = String::new();
        let count = ends.partition_point(|&end| {
            clipped.clear();
            clipped.push_str(text[..end].trim_end());
            clipped.push('…');
            self.width(&clipped, font, size) <= width
        });
        if let Some(&end) = count.checked_sub(1).and_then(|i| ends.get(i)) {
            clipped.clear();
            clipped.push_str(text[..end].trim_end());
            clipped.push('…');
            self.text(&clipped, font, size, x, y, color, alpha);
        }
    }

    fn bitmap(&self, art: &RgbaImage) -> Result<ID2D1Bitmap> {
        let mut pixels = art.as_raw().clone();
        for chunk in pixels.chunks_exact_mut(4) {
            let alpha = chunk[3] as u16;
            chunk.swap(0, 2);
            for channel in &mut chunk[..3] {
                *channel = ((*channel as u16 * alpha + 127) / 255) as u8;
            }
        }
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        unsafe {
            self.target.CreateBitmap(
                D2D_SIZE_U {
                    width: art.width(),
                    height: art.height(),
                },
                Some(pixels.as_ptr().cast()),
                art.width() * 4,
                &props,
            )
        }
    }
    pub fn prepare_art(&mut self, art: Option<&Arc<Artwork>>) {
        match (&self.artwork, art) {
            (None, None) => return,
            (Some(from), Some(to)) if Arc::ptr_eq(from, to) => return,
            _ => {}
        }
        self.artwork = art.cloned();
        self.cover = art.and_then(|art| self.bitmap(&art.still).ok());
        self.disc_brush = self
            .cover
            .as_ref()
            .and_then(|bitmap| unsafe { self.target.CreateBitmapBrush(bitmap, None, None).ok() });
        self.blur = art.and_then(|art| self.bitmap(&art.blur).ok());
    }
    pub fn has_art(&self) -> bool {
        self.cover.is_some()
    }

    pub fn image(&mut self, art: Art, area: Rect, opacity: f32) {
        self.image_transformed(art, area, opacity, 0.0, 0.0, 1.0);
    }

    pub fn image_transformed(
        &mut self,
        art: Art,
        area: Rect,
        opacity: f32,
        pan_x: f32,
        pan_y: f32,
        zoom: f32,
    ) {
        let bitmap = match art {
            Art::Still => self.cover.as_ref(),
            Art::Blur => self.blur.as_ref(),
        };
        if let Some(bitmap) = bitmap {
            self.draw_cover_zoomed(bitmap, area, opacity, pan_x, pan_y, zoom);
        }
    }

    pub fn video_still(
        &mut self,
        frame: &Arc<VideoFrame>,
        area: Rect,
        opacity: f32,
        pan_x: f32,
        pan_y: f32,
        zoom: f32,
    ) -> Result<()> {
        self.sync_video_bitmap(frame)?;
        if let Some((_, _, bitmap)) = &self.video_wallpaper {
            self.draw_cover_zoomed(bitmap, area, opacity, pan_x, pan_y, zoom);
        }
        Ok(())
    }

    pub fn video_blur(
        &mut self,
        frame: &Arc<VideoFrame>,
        area: Rect,
        opacity: f32,
        pan_x: f32,
        pan_y: f32,
        zoom: f32,
    ) -> Result<()> {
        let cached = self
            .video_blur
            .as_ref()
            .is_some_and(|(prev, _)| Arc::ptr_eq(prev, frame));
        if !cached {
            let blurred = blur_video_frame(frame);
            let bitmap = self.bitmap(&blurred)?;
            self.video_blur = Some((frame.clone(), bitmap));
        }
        if let Some((_, bitmap)) = &self.video_blur {
            self.draw_cover_zoomed(bitmap, area, opacity, pan_x, pan_y, zoom);
        }
        Ok(())
    }

    fn draw_cover(&self, bitmap: &ID2D1Bitmap, area: Rect, opacity: f32) {
        self.draw_cover_zoomed(bitmap, area, opacity, 0.0, 0.0, 1.0);
    }

    fn draw_cover_zoomed(
        &self,
        bitmap: &ID2D1Bitmap,
        area: Rect,
        opacity: f32,
        pan_x: f32,
        pan_y: f32,
        zoom: f32,
    ) {
        unsafe {
            let size = bitmap.GetSize();
            let width = area.right - area.left;
            let height = area.bottom - area.top;
            let scale = (width / size.width).max(height / size.height) * zoom.max(1.0);
            let crop_w = width / scale;
            let crop_h = height / scale;
            let max_dx = (size.width - crop_w).max(0.0);
            let max_dy = (size.height - crop_h).max(0.0);
            let left = (max_dx * 0.5 + pan_x * max_dx * 0.5).clamp(0.0, max_dx);
            let top = (max_dy * 0.5 + pan_y * max_dy * 0.5).clamp(0.0, max_dy);
            let cropped = rect(left, top, crop_w, crop_h);
            self.target.DrawBitmap(
                bitmap,
                Some(&area),
                opacity,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                Some(&cropped),
            );
        }
    }
    pub fn disc(&self, x: f32, y: f32, r: f32, angle: f32) {
        let (Some(brush), Some(bitmap)) = (&self.disc_brush, &self.cover) else {
            return;
        };
        unsafe {
            let size = bitmap.GetSize();
            let scale = 2. * r / size.width.min(size.height);
            let (sin, cos) = angle.sin_cos();
            let (c, s) = (cos * scale, sin * scale);
            brush.SetTransform(&Matrix3x2 {
                M11: c,
                M12: s,
                M21: -s,
                M22: c,
                M31: x - 0.5 * (size.width * c - size.height * s),
                M32: y - 0.5 * (size.width * s + size.height * c),
            });
            self.target.FillEllipse(
                &D2D1_ELLIPSE {
                    point: point(x, y),
                    radiusX: r,
                    radiusY: r,
                },
                brush,
            );
        }
    }
}
}

#[cfg(test)]
pub(crate) struct TestSurface {
    painter: std::mem::ManuallyDrop<Painter>,
    #[cfg(windows)]
    dc: windows::Win32::Graphics::Gdi::HDC,
    #[cfg(windows)]
    bitmap: windows::Win32::Graphics::Gdi::HBITMAP,
    #[cfg(windows)]
    old: windows::Win32::Graphics::Gdi::HGDIOBJ,
    #[cfg(windows)]
    bits: *const u8,
    #[cfg(windows)]
    len: usize,
}

#[cfg(test)]
impl TestSurface {
    pub fn new(width: usize, height: usize) -> Self {
        #[cfg(windows)]
        {
            use windows::Win32::{Foundation::RECT, Graphics::Gdi::*};
            let mut bits = std::ptr::null_mut();
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width as i32,
                    biHeight: -(height as i32),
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
            let painter = Painter::for_dc(
                dc,
                &RECT {
                    left: 0,
                    top: 0,
                    right: width as i32,
                    bottom: height as i32,
                },
            )
            .unwrap();
            Self {
                painter: std::mem::ManuallyDrop::new(painter),
                dc,
                bitmap,
                old,
                bits: bits.cast(),
                len: width * height * 4,
            }
        }
        #[cfg(target_os = "macos")]
        {
            Self {
                painter: std::mem::ManuallyDrop::new(
                    Painter::offscreen(width as u32, height as u32).unwrap(),
                ),
            }
        }
    }

    pub fn painter(&mut self) -> &mut Painter {
        &mut self.painter
    }

    pub fn bgra(&self) -> Vec<u8> {
        #[cfg(windows)]
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::GdiFlush();
            std::slice::from_raw_parts(self.bits, self.len).to_vec()
        }
        #[cfg(target_os = "macos")]
        {
            self.painter.snapshot_bgra()
        }
    }
}

#[cfg(test)]
impl Drop for TestSurface {
    fn drop(&mut self) {
        unsafe {
            std::mem::ManuallyDrop::drop(&mut self.painter);
            #[cfg(windows)]
            {
                use windows::Win32::Graphics::Gdi::{DeleteDC, DeleteObject, SelectObject};
                SelectObject(self.dc, self.old);
                let _ = DeleteObject(self.bitmap.into());
                let _ = DeleteDC(self.dc);
            }
        }
    }
}
