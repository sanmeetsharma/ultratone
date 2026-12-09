#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals, dead_code)]

use super::{blend, blur_video_frame, Art, Color, Font, INK, WHITE};
use crate::{
    macos::{
        cf_str, CFDataCreate, CFIndex, CFRelease, CGAffineTransform, CGFloat, CGPoint, CGRect,
        CGSize,
    },
    playback::Artwork,
    wallpaper::{sun_pulse, SandFlow, Wallpaper},
    wallpaper_video::VideoFrame,
};

pub type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

use std::{collections::HashMap, ffi::c_void, sync::Arc};

type CGContextRef = *mut c_void;
type CGColorSpaceRef = *const c_void;
type CGImageRef = *const c_void;
type CGMutablePathRef = *mut c_void;
type CGPathRef = *const c_void;
type CGGradientRef = *const c_void;
type CGColorRef = *const c_void;
type CTLineRef = *const c_void;
type CTFontRef = *const c_void;

// kCGBitmapByteOrder32Little (2 << 12) | kCGImageAlphaPremultipliedFirst (2) -> premultiplied BGRA in ARM64 memory.
const BGRA_PREMUL_BITMAP_INFO: u32 = (2 << 12) | 2;
const CG_LINE_CAP_ROUND: i32 = 1;
const CG_LINE_JOIN_ROUND: i32 = 1;
const CG_GRADIENT_EXTEND: u32 = 3;
const CG_BLEND_DESTINATION_IN: i32 = 22;

extern "C" {
    fn CGColorSpaceCreateDeviceRGB() -> CGColorSpaceRef;
    fn CGColorSpaceRelease(space: CGColorSpaceRef);
    fn CGColorCreate(space: CGColorSpaceRef, components: *const CGFloat) -> CGColorRef;
    fn CGColorRelease(color: CGColorRef);

    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bitsPerComponent: usize,
        bytesPerRow: usize,
        space: CGColorSpaceRef,
        bitmapInfo: u32,
    ) -> CGContextRef;
    fn CGBitmapContextCreateImage(context: CGContextRef) -> CGImageRef;
    fn CGContextRelease(c: CGContextRef);

    fn CGContextSaveGState(c: CGContextRef);
    fn CGContextRestoreGState(c: CGContextRef);
    fn CGContextSetAlpha(c: CGContextRef, alpha: CGFloat);
    fn CGContextSetBlendMode(c: CGContextRef, mode: i32);
    fn CGContextBeginTransparencyLayerWithRect(
        c: CGContextRef,
        rect: CGRect,
        auxInfo: *const c_void,
    );
    fn CGContextEndTransparencyLayer(c: CGContextRef);
    fn CGContextClipToRect(c: CGContextRef, rect: CGRect);
    fn CGContextClip(c: CGContextRef);
    fn CGContextClearRect(c: CGContextRef, rect: CGRect);
    fn CGContextFillRect(c: CGContextRef, rect: CGRect);
    fn CGContextFillEllipseInRect(c: CGContextRef, rect: CGRect);
    fn CGContextStrokeEllipseInRect(c: CGContextRef, rect: CGRect);
    fn CGContextSetRGBFillColor(c: CGContextRef, r: CGFloat, g: CGFloat, b: CGFloat, a: CGFloat);
    fn CGContextSetRGBStrokeColor(c: CGContextRef, r: CGFloat, g: CGFloat, b: CGFloat, a: CGFloat);
    fn CGContextSetLineWidth(c: CGContextRef, width: CGFloat);
    fn CGContextSetLineCap(c: CGContextRef, cap: i32);
    fn CGContextSetLineJoin(c: CGContextRef, join: i32);
    fn CGContextTranslateCTM(c: CGContextRef, tx: CGFloat, ty: CGFloat);
    fn CGContextScaleCTM(c: CGContextRef, sx: CGFloat, sy: CGFloat);
    fn CGContextRotateCTM(c: CGContextRef, angle: CGFloat);
    fn CGContextConcatCTM(c: CGContextRef, transform: CGAffineTransform);
    fn CGContextBeginPath(c: CGContextRef);
    fn CGContextMoveToPoint(c: CGContextRef, x: CGFloat, y: CGFloat);
    fn CGContextAddLineToPoint(c: CGContextRef, x: CGFloat, y: CGFloat);
    fn CGContextAddPath(c: CGContextRef, path: CGPathRef);
    fn CGContextStrokePath(c: CGContextRef);
    fn CGContextFillPath(c: CGContextRef);
    fn CGContextReplacePathWithStrokedPath(c: CGContextRef);

    fn CGPathCreateMutable() -> CGMutablePathRef;
    fn CGPathRelease(path: CGPathRef);
    fn CGPathMoveToPoint(path: CGMutablePathRef, m: *const CGAffineTransform, x: CGFloat, y: CGFloat);
    fn CGPathAddLineToPoint(path: CGMutablePathRef, m: *const CGAffineTransform, x: CGFloat, y: CGFloat);
    fn CGPathAddQuadCurveToPoint(
        path: CGMutablePathRef,
        m: *const CGAffineTransform,
        cpx: CGFloat,
        cpy: CGFloat,
        x: CGFloat,
        y: CGFloat,
    );
    fn CGPathAddCurveToPoint(
        path: CGMutablePathRef,
        m: *const CGAffineTransform,
        cp1x: CGFloat,
        cp1y: CGFloat,
        cp2x: CGFloat,
        cp2y: CGFloat,
        x: CGFloat,
        y: CGFloat,
    );
    fn CGPathAddRoundedRect(
        path: CGMutablePathRef,
        m: *const CGAffineTransform,
        rect: CGRect,
        cornerWidth: CGFloat,
        cornerHeight: CGFloat,
    );
    fn CGPathCloseSubpath(path: CGMutablePathRef);

    fn CGDataProviderCreateWithCFData(data: *const c_void) -> *const c_void;
    fn CGDataProviderRelease(provider: *const c_void);
    fn CGImageCreate(
        width: usize,
        height: usize,
        bitsPerComponent: usize,
        bitsPerPixel: usize,
        bytesPerRow: usize,
        space: CGColorSpaceRef,
        bitmapInfo: u32,
        provider: *const c_void,
        decode: *const CGFloat,
        shouldInterpolate: bool,
        intent: i32,
    ) -> CGImageRef;
    fn CGImageCreateWithImageInRect(image: CGImageRef, rect: CGRect) -> CGImageRef;
    fn CGImageGetWidth(image: CGImageRef) -> usize;
    fn CGImageGetHeight(image: CGImageRef) -> usize;
    fn CGImageRelease(image: CGImageRef);
    fn CGContextDrawImage(c: CGContextRef, rect: CGRect, image: CGImageRef);

    fn CGGradientCreateWithColorComponents(
        space: CGColorSpaceRef,
        components: *const CGFloat,
        locations: *const CGFloat,
        count: usize,
    ) -> CGGradientRef;
    fn CGGradientRelease(gradient: CGGradientRef);
    fn CGContextDrawLinearGradient(
        c: CGContextRef,
        gradient: CGGradientRef,
        startPoint: CGPoint,
        endPoint: CGPoint,
        options: u32,
    );
    fn CGContextDrawRadialGradient(
        c: CGContextRef,
        gradient: CGGradientRef,
        startCenter: CGPoint,
        startRadius: CGFloat,
        endCenter: CGPoint,
        endRadius: CGFloat,
        options: u32,
    );

    fn CTFontCreateUIFontForLanguage(
        uiType: u32,
        size: CGFloat,
        language: *const c_void,
    ) -> CTFontRef;
    fn CTFontCreateWithName(
        name: *const c_void,
        size: CGFloat,
        matrix: *const CGAffineTransform,
    ) -> CTFontRef;
    fn CTFontCreateCopyWithSymbolicTraits(
        font: CTFontRef,
        size: CGFloat,
        matrix: *const CGAffineTransform,
        symTraitValue: u32,
        symTraitMask: u32,
    ) -> CTFontRef;
    fn CTLineCreateWithAttributedString(attrString: *const c_void) -> CTLineRef;
    fn CTLineDraw(line: CTLineRef, context: CGContextRef);
    fn CTLineGetTypographicBounds(
        line: CTLineRef,
        ascent: *mut CGFloat,
        descent: *mut CGFloat,
        leading: *mut CGFloat,
    ) -> CGFloat;
    fn CFAttributedStringCreate(
        alloc: *const c_void,
        str_ref: *const c_void,
        attributes: *const c_void,
    ) -> *const c_void;
    fn CFNumberCreate(
        allocator: *const c_void,
        theType: isize,
        valuePtr: *const c_void,
    ) -> *const c_void;

    fn CGContextSetTextMatrix(c: CGContextRef, t: CGAffineTransform);
    fn CGContextSetTextPosition(c: CGContextRef, x: CGFloat, y: CGFloat);

    static kCTFontAttributeName: *const c_void;
    static kCTForegroundColorAttributeName: *const c_void;
    static kCTStrokeWidthAttributeName: *const c_void;
    static kCTStrokeColorAttributeName: *const c_void;
}

const K_CF_NUMBER_FLOAT64_TYPE: isize = 13;
const K_CT_FONT_ITALIC_TRAIT: u32 = 1 << 0;
const K_CT_FONT_BOLD_TRAIT: u32 = 1 << 1;
const K_CT_FONT_UI_SYSTEM: u32 = 2;

struct Img(CGImageRef, u32, u32);
impl Drop for Img {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CGImageRelease(self.0) };
        }
    }
}

struct FontHandle(CTFontRef);
impl Drop for FontHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) };
        }
    }
}

struct SandWallpaper {
    base: Img,
    highlights: Img,
    sand: Img,
    flow: SandFlow,
}

pub struct Painter {
    ctx: CGContextRef,
    space: CGColorSpaceRef,
    pixels: Vec<u8>,
    px_width: u32,
    px_height: u32,
    logical_width: f32,
    logical_height: f32,
    scale_factor: f64,
    pub hardware: bool,
    fonts: HashMap<Font, FontHandle>,
    widths: HashMap<(Font, String), f32>,
    perimeter: Option<([u8; 3], u32, Img)>,
    arc_bloom: Option<(u32, u32, Vec<u8>, Img)>,
    wallpaper: Option<SandWallpaper>,
    currents_poster: Option<Img>,
    video_wallpaper: Option<(u32, u32, Img)>,
    video_source: Option<Arc<VideoFrame>>,
    video_blur: Option<(Arc<VideoFrame>, Img)>,
    custom_image: Option<(Arc<image::RgbaImage>, Img)>,
    brand: Option<Img>,
    thumbnails: Vec<(Arc<image::RgbaImage>, Img)>,
    artwork: Option<Arc<Artwork>>,
    cover: Option<Img>,
    blur: Option<Img>,
}

impl Drop for Painter {
    fn drop(&mut self) {
        self.fonts.clear();
        self.perimeter = None;
        self.arc_bloom = None;
        self.wallpaper = None;
        self.currents_poster = None;
        self.video_wallpaper = None;
        self.video_blur = None;
        self.custom_image = None;
        self.brand = None;
        self.thumbnails.clear();
        self.cover = None;
        self.blur = None;
        unsafe {
            if !self.ctx.is_null() {
                CGContextRelease(self.ctx);
            }
            if !self.space.is_null() {
                CGColorSpaceRelease(self.space);
            }
        }
    }
}

fn draw_ctx_image_rect(ctx: CGContextRef, image: CGImageRef, area: Rect, opacity: f32) {
    let a = opacity.clamp(0.0, 1.0);
    if image.is_null() || a <= 0.002 {
        return;
    }
    unsafe {
        CGContextSaveGState(ctx);
        CGContextSetAlpha(ctx, f64::from(a));
        // Compensate for global Y-down CTM so CGImage draws right-side up.
        CGContextTranslateCTM(ctx, 0.0, f64::from(area.top + area.bottom));
        CGContextScaleCTM(ctx, 1.0, -1.0);
        CGContextDrawImage(ctx, to_c_rect(area), image);
        CGContextRestoreGState(ctx);
    }
}

fn to_c_rect(r: Rect) -> CGRect {
    CGRect {
        origin: CGPoint {
            x: f64::from(r.left),
            y: f64::from(r.top),
        },
        size: CGSize {
            width: f64::from((r.right - r.left).max(0.0)),
            height: f64::from((r.bottom - r.top).max(0.0)),
        },
    }
}

fn image_from_bgra_premul(space: CGColorSpaceRef, w: u32, h: u32, bgra: &[u8]) -> Result<Img> {
    unsafe {
        let data = CFDataCreate(std::ptr::null(), bgra.as_ptr(), bgra.len() as CFIndex);
        if data.is_null() {
            return Err("Could not allocate image buffer.".into());
        }
        let provider = CGDataProviderCreateWithCFData(data);
        CFRelease(data);
        if provider.is_null() {
            return Err("Could not create CGDataProvider.".into());
        }
        let img = CGImageCreate(
            w as usize,
            h as usize,
            8,
            32,
            (w as usize) * 4,
            space,
            BGRA_PREMUL_BITMAP_INFO,
            provider,
            std::ptr::null(),
            true,
            0,
        );
        CGDataProviderRelease(provider);
        if img.is_null() {
            return Err("CGImageCreate failed.".into());
        }
        Ok(Img(img, w, h))
    }
}

fn image_from_rgba(space: CGColorSpaceRef, art: &image::RgbaImage) -> Result<Img> {
    let mut pixels = art.as_raw().clone();
    for chunk in pixels.chunks_exact_mut(4) {
        let alpha = chunk[3] as u16;
        chunk.swap(0, 2);
        for channel in &mut chunk[..3] {
            *channel = ((*channel as u16 * alpha + 127) / 255) as u8;
        }
    }
    image_from_bgra_premul(space, art.width(), art.height(), &pixels)
}

impl Painter {
    pub fn new(logical_w: u32, logical_h: u32, backing_scale: f64, _accelerated: bool) -> Result<Self> {
        let lw = logical_w.max(1);
        let lh = logical_h.max(1);
        let scale = backing_scale.clamp(1.0, 4.0);
        let pw = ((f64::from(lw) * scale).round() as u32).max(1);
        let ph = ((f64::from(lh) * scale).round() as u32).max(1);
        let pixels = vec![0_u8; pw as usize * ph as usize * 4];
        unsafe {
            let space = CGColorSpaceCreateDeviceRGB();
            let mut this = Self {
                ctx: std::ptr::null_mut(),
                space,
                pixels,
                px_width: pw,
                px_height: ph,
                logical_width: lw as f32,
                logical_height: lh as f32,
                scale_factor: scale,
                hardware: true,
                fonts: HashMap::new(),
                widths: HashMap::new(),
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
                artwork: None,
                cover: None,
                blur: None,
            };
            let ctx = CGBitmapContextCreate(
                this.pixels.as_mut_ptr().cast(),
                pw as usize,
                ph as usize,
                8,
                pw as usize * 4,
                space,
                BGRA_PREMUL_BITMAP_INFO,
            );
            if ctx.is_null() {
                return Err("CGBitmapContextCreate failed.".into());
            }
            this.ctx = ctx;
            Ok(this)
        }
    }

    #[cfg(test)]
    pub fn offscreen(width: u32, height: u32) -> Result<Self> {
        Self::new(width, height, 1.0, false)
    }

    #[cfg(test)]
    pub fn snapshot_bgra(&self) -> Vec<u8> {
        self.pixels.clone()
    }

    pub fn present_cg_image(&self) -> *const c_void {
        unsafe { CGBitmapContextCreateImage(self.ctx) }
    }

    pub fn occluded(&self) -> bool {
        false
    }

    pub fn begin(&self, color: Color) {
        unsafe {
            CGContextSaveGState(self.ctx);
            CGContextSetRGBFillColor(
                self.ctx,
                f64::from(color[0]),
                f64::from(color[1]),
                f64::from(color[2]),
                1.0,
            );
            CGContextFillRect(
                self.ctx,
                CGRect {
                    origin: CGPoint { x: 0.0, y: 0.0 },
                    size: CGSize {
                        width: f64::from(self.px_width),
                        height: f64::from(self.px_height),
                    },
                },
            );
            // Map to logical top-left Y-down coordinates matching Direct2D.
            CGContextTranslateCTM(self.ctx, 0.0, f64::from(self.px_height));
            CGContextScaleCTM(self.ctx, self.scale_factor, -self.scale_factor);
            CGContextSetLineCap(self.ctx, CG_LINE_CAP_ROUND);
            CGContextSetLineJoin(self.ctx, CG_LINE_JOIN_ROUND);
        }
    }

    pub fn end(&self) -> Result<()> {
        unsafe {
            CGContextRestoreGState(self.ctx);
        }
        Ok(())
    }

    pub fn opacity_group(&mut self, area: Rect, opacity: f32, draw: impl FnOnce(&mut Self)) {
        if opacity <= 0.0 {
            return;
        }
        if opacity >= 1.0 {
            draw(self);
            return;
        }
        unsafe {
            CGContextSaveGState(self.ctx);
            CGContextSetAlpha(self.ctx, f64::from(opacity.clamp(0.0, 1.0)));
            CGContextBeginTransparencyLayerWithRect(self.ctx, to_c_rect(area), std::ptr::null());
            CGContextSetAlpha(self.ctx, 1.0);
        }
        draw(self);
        unsafe {
            CGContextEndTransparencyLayer(self.ctx);
            CGContextRestoreGState(self.ctx);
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
        let area = rect(x - rx - 4.0, y - ry - 4.0, rx * 2.0 + 8.0, ry * 2.0 + 8.0);
        unsafe {
            CGContextSaveGState(self.ctx);
            CGContextBeginTransparencyLayerWithRect(self.ctx, to_c_rect(area), std::ptr::null());
        }
        draw(self);
        unsafe {
            CGContextSetBlendMode(self.ctx, CG_BLEND_DESTINATION_IN);
            let comps: [CGFloat; 20] = [
                1.0, 1.0, 1.0, f64::from(opacity),
                1.0, 1.0, 1.0, f64::from(opacity * 0.68),
                1.0, 1.0, 1.0, f64::from(opacity * 0.25),
                1.0, 1.0, 1.0, f64::from(opacity * 0.05),
                1.0, 1.0, 1.0, 0.0,
            ];
            let locs: [CGFloat; 5] = [0.0, 0.24, 0.55, 0.82, 1.0];
            let grad = CGGradientCreateWithColorComponents(self.space, comps.as_ptr(), locs.as_ptr(), 5);
            if !grad.is_null() {
                CGContextSaveGState(self.ctx);
                CGContextTranslateCTM(self.ctx, f64::from(x), f64::from(y));
                CGContextScaleCTM(self.ctx, f64::from(rx), f64::from(ry));
                CGContextDrawRadialGradient(
                    self.ctx,
                    grad,
                    CGPoint { x: 0.0, y: 0.0 },
                    0.0,
                    CGPoint { x: 0.0, y: 0.0 },
                    1.0,
                    0,
                );
                CGContextRestoreGState(self.ctx);
                CGGradientRelease(grad);
            }
            CGContextEndTransparencyLayer(self.ctx);
            CGContextRestoreGState(self.ctx);
        }
    }

    pub fn line(&self, x: f32, y: f32, end_x: f32, end_y: f32, width: f32, color: Color, alpha: f32) {
        if alpha <= 0.002 {
            return;
        }
        unsafe {
            CGContextSetRGBStrokeColor(
                self.ctx,
                f64::from(color[0]),
                f64::from(color[1]),
                f64::from(color[2]),
                f64::from(alpha.clamp(0.0, 1.0)),
            );
            CGContextSetLineWidth(self.ctx, f64::from(width));
            CGContextBeginPath(self.ctx);
            CGContextMoveToPoint(self.ctx, f64::from(x), f64::from(y));
            CGContextAddLineToPoint(self.ctx, f64::from(end_x), f64::from(end_y));
            CGContextStrokePath(self.ctx);
        }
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
        if a0 <= 0.002 && a1 <= 0.002 {
            return;
        }
        unsafe {
            let path = CGPathCreateMutable();
            if path.is_null() {
                return;
            }
            CGPathMoveToPoint(path, std::ptr::null(), f64::from(p0.0), f64::from(p0.1));
            CGPathAddLineToPoint(path, std::ptr::null(), f64::from(p1.0), f64::from(p1.1));
            self.stroke_path_gradient(
                path,
                width,
                p0,
                p1,
                &[(0.0, c0, a0), (1.0, c1, a1)],
            );
            CGPathRelease(path);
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
        if a0 <= 0.002 && a1 <= 0.002 {
            return;
        }
        unsafe {
            let path = CGPathCreateMutable();
            if path.is_null() {
                return;
            }
            CGPathMoveToPoint(path, std::ptr::null(), f64::from(p0.0), f64::from(p0.1));
            CGPathAddCurveToPoint(
                path,
                std::ptr::null(),
                f64::from(c1_pt.0),
                f64::from(c1_pt.1),
                f64::from(c2_pt.0),
                f64::from(c2_pt.1),
                f64::from(p1.0),
                f64::from(p1.1),
            );
            if c0 == c1 && (a0 - a1).abs() < 0.01 {
                CGContextSetRGBStrokeColor(
                    self.ctx,
                    f64::from(c0[0]),
                    f64::from(c0[1]),
                    f64::from(c0[2]),
                    f64::from(a0.clamp(0.0, 1.0)),
                );
                CGContextSetLineWidth(self.ctx, f64::from(width));
                CGContextBeginPath(self.ctx);
                CGContextAddPath(self.ctx, path);
                CGContextStrokePath(self.ctx);
            } else {
                self.stroke_path_gradient(path, width, p0, p1, &[(0.0, c0, a0), (1.0, c1, a1)]);
            }
            CGPathRelease(path);
        }
    }

    pub fn smooth_curve_stream(&self, pts: &[(f32, f32)], width: f32, stops: &[(f32, Color, f32)]) {
        if pts.len() < 2 || stops.len() < 2 {
            return;
        }
        unsafe {
            let path = CGPathCreateMutable();
            if path.is_null() {
                return;
            }
            CGPathMoveToPoint(path, std::ptr::null(), f64::from(pts[0].0), f64::from(pts[0].1));
            let last = pts.len() - 1;
            for i in 0..last {
                let p0 = pts[i];
                let p1 = pts[i + 1];
                let pm1 = pts[i.saturating_sub(1)];
                let p2 = pts[(i + 2).min(last)];
                let c1x = f64::from(p0.0 + (p1.0 - pm1.0) / 6.0);
                let c1y = f64::from(p0.1 + (p1.1 - pm1.1) / 6.0);
                let c2x = f64::from(p1.0 - (p2.0 - p0.0) / 6.0);
                let c2y = f64::from(p1.1 - (p2.1 - p0.1) / 6.0);
                CGPathAddCurveToPoint(
                    path,
                    std::ptr::null(),
                    c1x,
                    c1y,
                    c2x,
                    c2y,
                    f64::from(p1.0),
                    f64::from(p1.1),
                );
            }
            self.stroke_path_gradient(
                path,
                width,
                (pts[0].0, 0.0),
                (pts[last].0, 0.0),
                stops,
            );
            CGPathRelease(path);
        }
    }

    unsafe fn stroke_path_gradient(
        &self,
        path: CGMutablePathRef,
        width: f32,
        start: (f32, f32),
        end: (f32, f32),
        stops: &[(f32, Color, f32)],
    ) {
        let len = (end.0 - start.0).hypot(end.1 - start.1);
        if len <= 0.1 {
            return;
        }
        let mut comps = Vec::with_capacity(stops.len() * 4);
        let mut locs = Vec::with_capacity(stops.len());
        for &(pos, col, al) in stops {
            locs.push(f64::from(pos.clamp(0.0, 1.0)));
            comps.push(f64::from(col[0]));
            comps.push(f64::from(col[1]));
            comps.push(f64::from(col[2]));
            comps.push(f64::from(al.clamp(0.0, 1.0)));
        }
        let grad = CGGradientCreateWithColorComponents(
            self.space,
            comps.as_ptr(),
            locs.as_ptr(),
            locs.len(),
        );
        if grad.is_null() {
            return;
        }
        CGContextSaveGState(self.ctx);
        CGContextSetLineWidth(self.ctx, f64::from(width));
        CGContextBeginPath(self.ctx);
        CGContextAddPath(self.ctx, path);
        CGContextReplacePathWithStrokedPath(self.ctx);
        CGContextClip(self.ctx);
        CGContextDrawLinearGradient(
            self.ctx,
            grad,
            CGPoint {
                x: f64::from(start.0),
                y: f64::from(start.1),
            },
            CGPoint {
                x: f64::from(end.0),
                y: f64::from(end.1),
            },
            CG_GRADIENT_EXTEND,
        );
        CGContextRestoreGState(self.ctx);
        CGGradientRelease(grad);
    }

    pub fn poly(&self, pts: &[(f32, f32)], color: Color, alpha: f32) {
        if pts.len() < 3 || alpha <= 0.002 {
            return;
        }
        unsafe {
            CGContextSetRGBFillColor(
                self.ctx,
                f64::from(color[0]),
                f64::from(color[1]),
                f64::from(color[2]),
                f64::from(alpha.clamp(0.0, 1.0)),
            );
            CGContextBeginPath(self.ctx);
            CGContextMoveToPoint(self.ctx, f64::from(pts[0].0), f64::from(pts[0].1));
            for &(x, y) in &pts[1..] {
                CGContextAddLineToPoint(self.ctx, f64::from(x), f64::from(y));
            }
            CGContextFillPath(self.ctx);
        }
    }

    pub fn stroke_poly(&self, pts: &[(f32, f32)], width: f32, color: Color, alpha: f32, closed: bool) {
        if pts.len() < 2 || alpha <= 0.002 {
            return;
        }
        unsafe {
            let path = CGPathCreateMutable();
            if path.is_null() {
                return;
            }
            CGPathMoveToPoint(path, std::ptr::null(), f64::from(pts[0].0), f64::from(pts[0].1));
            for &(x, y) in &pts[1..] {
                CGPathAddLineToPoint(path, std::ptr::null(), f64::from(x), f64::from(y));
            }
            if closed {
                CGPathCloseSubpath(path);
            }
            CGContextSetRGBStrokeColor(
                self.ctx,
                f64::from(color[0]),
                f64::from(color[1]),
                f64::from(color[2]),
                f64::from(alpha.clamp(0.0, 1.0)),
            );
            CGContextSetLineWidth(self.ctx, f64::from(width));
            CGContextBeginPath(self.ctx);
            CGContextAddPath(self.ctx, path);
            CGContextStrokePath(self.ctx);
            CGPathRelease(path);
        }
    }

    pub fn spectrum(&self, x: f32, y: f32, segments: &[(f32, f32, f32)], inner: f32, width: f32, color: Color, alpha: f32) {
        unsafe {
            CGContextSetRGBStrokeColor(
                self.ctx,
                f64::from(color[0]),
                f64::from(color[1]),
                f64::from(color[2]),
                f64::from(alpha.clamp(0.0, 1.0)),
            );
            CGContextSetLineWidth(self.ctx, f64::from(width));
            CGContextBeginPath(self.ctx);
            for &(cos, sin, length) in segments {
                let outer = inner + length;
                CGContextMoveToPoint(
                    self.ctx,
                    f64::from(x + inner * cos),
                    f64::from(y + inner * sin),
                );
                CGContextAddLineToPoint(
                    self.ctx,
                    f64::from(x + outer * cos),
                    f64::from(y + outer * sin),
                );
            }
            CGContextStrokePath(self.ctx);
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
            let image = image::RgbaImage::from_fn(w, h, |x, y| {
                let dx = x.min(w - 1 - x) as f32 * width / (w - 1).max(1) as f32 / short;
                let dy = y.min(h - 1 - y) as f32 * height / (h - 1).max(1) as f32 / short;
                let a = 1.0 - (1.0 - fade(dx)) * (1.0 - fade(dy));
                image::Rgba([key[0], key[1], key[2], (255. * a).round() as u8])
            });
            if let Ok(img) = image_from_rgba(self.space, &image) {
                self.perimeter = Some((key, aspect, img));
            }
        }
        if let Some((_, _, img)) = &self.perimeter {
            self.draw_image_rect(img.0, rect(0., 0., width, height), alpha);
        }
    }

    pub fn edge_arc(&mut self, width: f32, height: f32, center: f32, span: f32, bass: f32, color: Color) {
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

        let len = bw as usize * bh as usize * 4;
        let need_alloc = self
            .arc_bloom
            .as_ref()
            .is_none_or(|(cw, ch, _, _)| (*cw, *ch) != (bw, bh));
        if need_alloc {
            let dummy = vec![0_u8; len];
            if let Ok(img) = image_from_bgra_premul(self.space, bw, bh, &dummy) {
                self.arc_bloom = Some((bw, bh, dummy, img));
            } else {
                return;
            }
        }
        let Some((_, _, pixels, cached_img)) = &mut self.arc_bloom else {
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
        if let Ok(updated) = image_from_bgra_premul(self.space, bw, bh, pixels) {
            *cached_img = updated;
        }
        draw_ctx_image_rect(self.ctx, cached_img.0, rect(0.0, 0.0, width, height), 1.0);

        // Straight rectangular border hairline following the exact perimeter edges
        let scale = (short / 865.0).clamp(0.75, 2.0);
        let inset = (1.1 * scale).max(1.0);
        let u0 = center - half_span;
        let u1 = center + half_span;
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

        for seg in milestones.windows(2) {
            let ua = seg[0];
            let ub = seg[1];
            let pa = sample_rect(ua, inset);
            let pb = sample_rect(ub, inset);
            let w_of = |u: f32| -> (Color, f32) {
                let d = (u - center).abs();
                let frac = (d / half_span.max(1e-4)).clamp(0.0, 1.0);
                let a = (1.0 - frac).powf(1.5) * gain;
                let tone = blend(color, WHITE, 0.72 * (1.0 - frac));
                (tone, a)
            };
            let (ca, aa) = w_of(ua);
            let (cb, ab) = w_of(ub);
            self.gradient_line(pa, pb, 5.0 * scale, ca, aa * 0.34, cb, ab * 0.34);
            self.gradient_line(pa, pb, 1.95 * scale, ca, aa * 0.94, cb, ab * 0.94);
        }
    }

    pub fn brand(&mut self, area: Rect) {
        if self.brand.is_none() {
            let image = image::load_from_memory(include_bytes!("../assets/ultratone.png"))
                .expect("valid bundled Ultratone mark")
                .into_rgba8();
            self.brand = image_from_rgba(self.space, &image).ok();
        }
        if let Some(img) = &self.brand {
            self.draw_cover(img, area, 1.0);
        }
    }

    fn sync_video_bitmap(&mut self, frame: &Arc<VideoFrame>) -> Result<()> {
        if !self
            .video_source
            .as_ref()
            .is_some_and(|prev| Arc::ptr_eq(prev, frame))
        {
            let img = image_from_bgra_premul(self.space, frame.width, frame.height, &frame.pixels)?;
            self.video_wallpaper = Some((frame.width, frame.height, img));
            self.video_source = Some(frame.clone());
        }
        Ok(())
    }

    fn draw_video_frame(&mut self, area: Rect, frame: &Arc<VideoFrame>) -> Result<()> {
        self.sync_video_bitmap(frame)?;
        if let Some((_, _, img)) = &self.video_wallpaper {
            self.draw_cover(img, area, 1.0);
        }
        Ok(())
    }

    pub fn wallpaper(
        &mut self,
        area: Rect,
        time: f32,
        kind: Wallpaper,
        video: Option<&Arc<VideoFrame>>,
        custom_image: Option<&Arc<image::RgbaImage>>,
    ) -> Result<()> {
        if kind == Wallpaper::Currents {
            self.wallpaper = None;
            self.custom_image = None;
            if let Some(frame) = video {
                return self.draw_video_frame(area, frame);
            }
            if self.currents_poster.is_none() {
                let poster = image::load_from_memory(include_bytes!("../assets/currents-poster.jpg"))
                    .expect("valid bundled Currents poster")
                    .into_rgba8();
                self.currents_poster = Some(image_from_rgba(self.space, &poster)?);
            }
            if let Some(img) = &self.currents_poster {
                self.draw_cover(img, area, 1.0);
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
                return Err("No custom wallpaper loaded".into());
            };
            let cached = self
                .custom_image
                .as_ref()
                .is_some_and(|(prev, _)| Arc::ptr_eq(prev, image));
            if !cached {
                let img = image_from_rgba(self.space, image)?;
                self.custom_image = Some((image.clone(), img));
            }
            if let Some((_, img)) = &self.custom_image {
                self.draw_cover(img, area, 1.0);
            }
            return Ok(());
        }
        if kind == Wallpaper::LiquidGlass {
            self.wallpaper = None;
            self.custom_image = None;
            return Err("Liquid Glass uses cover art".into());
        }

        self.video_wallpaper = None;
        self.video_source = None;
        self.video_blur = None;
        self.custom_image = None;
        if self.wallpaper.is_none() {
            let flow = SandFlow::load();
            let base = image_from_rgba(self.space, &flow.base)?;
            let highlights = image_from_rgba(self.space, &flow.highlights)?;
            let sand = image_from_bgra_premul(
                self.space,
                flow.frame.width(),
                flow.frame.height(),
                flow.frame.as_raw(),
            )?;
            self.wallpaper = Some(SandWallpaper {
                base,
                highlights,
                sand,
                flow,
            });
        }
        let wallpaper = self.wallpaper.as_mut().unwrap();
        if wallpaper.flow.update(time) {
            let frame = &wallpaper.flow.frame;
            if let Ok(updated) = image_from_bgra_premul(
                self.space,
                frame.width(),
                frame.height(),
                frame.as_raw(),
            ) {
                wallpaper.sand = updated;
            }
        }
        let bw = wallpaper.base.1 as f32;
        let bh = wallpaper.base.2 as f32;
        let (w, h) = (area.right - area.left, area.bottom - area.top);
        let cover = (w / bw).max(h / bh);
        let (width, height) = (cover * bw, cover * bh);
        let (x, y) = (area.left + (w - width) * 0.5, area.top + (h - height) * 0.5);
        let full = rect(x, y, width, height);
        let top = height * wallpaper.flow.top;
        let sand = rect(x, y + top, width, height - top);
        let ctx = self.ctx;
        unsafe {
            CGContextSaveGState(ctx);
            CGContextClipToRect(ctx, to_c_rect(area));
        }
        draw_ctx_image_rect(ctx, wallpaper.base.0, full, 1.0);
        draw_ctx_image_rect(ctx, wallpaper.sand.0, sand, 1.0);
        draw_ctx_image_rect(ctx, wallpaper.highlights.0, full, sun_pulse(time));
        unsafe {
            CGContextRestoreGState(ctx);
        }
        Ok(())
    }

    pub fn thumbnail(&mut self, image: &Arc<image::RgbaImage>, area: Rect) -> bool {
        if self.thumbnails.len() >= 40 {
            self.thumbnails.clear();
        }
        let i = self
            .thumbnails
            .iter()
            .position(|(cached, _)| Arc::ptr_eq(image, cached));
        let i = if let Some(i) = i {
            i
        } else if let Ok(img) = image_from_rgba(self.space, image) {
            self.thumbnails.push((image.clone(), img));
            self.thumbnails.len() - 1
        } else {
            return false;
        };
        self.draw_image_cover(self.thumbnails[i].1.0, self.thumbnails[i].1.1, self.thumbnails[i].1.2, area, 1.0, 0.0, 0.0, 1.0);
        true
    }

    pub fn fill(&self, bounds: Rect, color: Color, alpha: f32) {
        if alpha <= 0.002 {
            return;
        }
        unsafe {
            CGContextSetRGBFillColor(
                self.ctx,
                f64::from(color[0]),
                f64::from(color[1]),
                f64::from(color[2]),
                f64::from(alpha.clamp(0.0, 1.0)),
            );
            CGContextFillRect(self.ctx, to_c_rect(bounds));
        }
    }

    pub fn rounded(&self, bounds: Rect, radius: f32, color: Color, alpha: f32) {
        if alpha <= 0.002 {
            return;
        }
        unsafe {
            let path = CGPathCreateMutable();
            if path.is_null() {
                return;
            }
            let r = to_c_rect(bounds);
            let rad = f64::from(radius).min(r.size.width * 0.5).min(r.size.height * 0.5).max(0.0);
            CGPathAddRoundedRect(path, std::ptr::null(), r, rad, rad);
            CGContextSetRGBFillColor(
                self.ctx,
                f64::from(color[0]),
                f64::from(color[1]),
                f64::from(color[2]),
                f64::from(alpha.clamp(0.0, 1.0)),
            );
            CGContextBeginPath(self.ctx);
            CGContextAddPath(self.ctx, path);
            CGContextFillPath(self.ctx);
            CGPathRelease(path);
        }
    }

    pub fn outline(&self, bounds: Rect, radius: f32, color: Color, alpha: f32) {
        if alpha <= 0.002 {
            return;
        }
        unsafe {
            let path = CGPathCreateMutable();
            if path.is_null() {
                return;
            }
            let r = to_c_rect(bounds);
            let rad = f64::from(radius).min(r.size.width * 0.5).min(r.size.height * 0.5).max(0.0);
            CGPathAddRoundedRect(path, std::ptr::null(), r, rad, rad);
            CGContextSetRGBStrokeColor(
                self.ctx,
                f64::from(color[0]),
                f64::from(color[1]),
                f64::from(color[2]),
                f64::from(alpha.clamp(0.0, 1.0)),
            );
            CGContextSetLineWidth(self.ctx, 1.0);
            CGContextBeginPath(self.ctx);
            CGContextAddPath(self.ctx, path);
            CGContextStrokePath(self.ctx);
            CGPathRelease(path);
        }
    }

    pub fn circle(&self, x: f32, y: f32, r: f32, color: Color, alpha: f32) {
        if alpha <= 0.002 || r <= 0.05 {
            return;
        }
        unsafe {
            CGContextSetRGBFillColor(
                self.ctx,
                f64::from(color[0]),
                f64::from(color[1]),
                f64::from(color[2]),
                f64::from(alpha.clamp(0.0, 1.0)),
            );
            CGContextFillEllipseInRect(
                self.ctx,
                to_c_rect(rect(x - r, y - r, r * 2.0, r * 2.0)),
            );
        }
    }

    pub fn star(&mut self, x: f32, y: f32, r: f32, color: Color, alpha: f32) {
        self.star_scaled(x, y, r, r, color, alpha);
    }

    pub fn star_scaled(&mut self, x: f32, y: f32, rx: f32, ry: f32, color: Color, alpha: f32) {
        if alpha <= 0.002 || rx <= 0.1 || ry <= 0.1 {
            return;
        }
        unsafe {
            let path = CGPathCreateMutable();
            if path.is_null() {
                return;
            }
            let cx = f64::from(x);
            let cy = f64::from(y);
            let ax = f64::from(rx);
            let ay = f64::from(ry);
            CGPathMoveToPoint(path, std::ptr::null(), cx, cy - ay);
            CGPathAddQuadCurveToPoint(path, std::ptr::null(), cx, cy, cx + ax, cy);
            CGPathAddQuadCurveToPoint(path, std::ptr::null(), cx, cy, cx, cy + ay);
            CGPathAddQuadCurveToPoint(path, std::ptr::null(), cx, cy, cx - ax, cy);
            CGPathAddQuadCurveToPoint(path, std::ptr::null(), cx, cy, cx, cy - ay);
            CGPathCloseSubpath(path);
            CGContextSetRGBFillColor(
                self.ctx,
                f64::from(color[0]),
                f64::from(color[1]),
                f64::from(color[2]),
                f64::from(alpha.clamp(0.0, 1.0)),
            );
            CGContextBeginPath(self.ctx);
            CGContextAddPath(self.ctx, path);
            CGContextFillPath(self.ctx);
            CGPathRelease(path);
        }
    }

    pub fn ring(&self, x: f32, y: f32, r: f32, width: f32, color: Color, alpha: f32) {
        if alpha <= 0.002 || r <= 0.05 {
            return;
        }
        unsafe {
            CGContextSetRGBStrokeColor(
                self.ctx,
                f64::from(color[0]),
                f64::from(color[1]),
                f64::from(color[2]),
                f64::from(alpha.clamp(0.0, 1.0)),
            );
            CGContextSetLineWidth(self.ctx, f64::from(width));
            CGContextStrokeEllipseInRect(
                self.ctx,
                to_c_rect(rect(x - r, y - r, r * 2.0, r * 2.0)),
            );
        }
    }

    pub fn glow(&mut self, x: f32, y: f32, rx: f32, ry: f32, color: Color, alpha: f32) {
        let a = alpha.clamp(0.0, 1.0);
        if a <= 0.002 || rx <= 0.5 || ry <= 0.5 {
            return;
        }
        unsafe {
            let comps: [CGFloat; 16] = [
                f64::from(color[0]), f64::from(color[1]), f64::from(color[2]), f64::from(a),
                f64::from(color[0]), f64::from(color[1]), f64::from(color[2]), f64::from(a * 0.61),
                f64::from(color[0]), f64::from(color[1]), f64::from(color[2]), f64::from(a * 0.19),
                f64::from(color[0]), f64::from(color[1]), f64::from(color[2]), 0.0,
            ];
            let locs: [CGFloat; 4] = [0.0, 0.24, 0.57, 1.0];
            let grad = CGGradientCreateWithColorComponents(self.space, comps.as_ptr(), locs.as_ptr(), 4);
            if grad.is_null() {
                return;
            }
            CGContextSaveGState(self.ctx);
            CGContextTranslateCTM(self.ctx, f64::from(x), f64::from(y));
            CGContextScaleCTM(self.ctx, f64::from(rx), f64::from(ry));
            CGContextDrawRadialGradient(
                self.ctx,
                grad,
                CGPoint { x: 0.0, y: 0.0 },
                0.0,
                CGPoint { x: 0.0, y: 0.0 },
                1.0,
                0,
            );
            CGContextRestoreGState(self.ctx);
            CGGradientRelease(grad);
        }
    }

    fn font_ref(&mut self, font: Font) -> CTFontRef {
        if let Some(h) = self.fonts.get(&font) {
            return h.0;
        }
        unsafe {
            let system_font = || -> CTFontRef {
                let ui = CTFontCreateUIFontForLanguage(K_CT_FONT_UI_SYSTEM, 48.0, std::ptr::null());
                if !ui.is_null() {
                    return ui;
                }
                let name = cf_str("HelveticaNeue");
                let f = CTFontCreateWithName(name, 48.0, std::ptr::null());
                CFRelease(name);
                f
            };
            let derived_system = |traits: u32| -> CTFontRef {
                let base = system_font();
                if base.is_null() || traits == 0 {
                    return base;
                }
                let derived = CTFontCreateCopyWithSymbolicTraits(
                    base,
                    48.0,
                    std::ptr::null(),
                    traits,
                    traits,
                );
                if !derived.is_null() {
                    CFRelease(base);
                    derived
                } else {
                    base
                }
            };
            let named = |face: &str| -> CTFontRef {
                let s = cf_str(face);
                let f = CTFontCreateWithName(s, 48.0, std::ptr::null());
                CFRelease(s);
                if !f.is_null() {
                    f
                } else {
                    system_font()
                }
            };
            let f_ref = match font {
                Font::Sans => system_font(),
                Font::Bold => derived_system(K_CT_FONT_BOLD_TRAIT),
                Font::Heavy => named("HelveticaNeue-CondensedBlack"),
                Font::Mono => named("Menlo-Regular"),
                Font::LightItalic => derived_system(K_CT_FONT_ITALIC_TRAIT),
            };
            if f_ref.is_null() {
                return std::ptr::null();
            }
            self.fonts.insert(font, FontHandle(f_ref));
            f_ref
        }
    }

    fn build_line(&mut self, text: &str, font: Font, color: Color, alpha: f32, stroke: Option<f64>) -> (CTLineRef, f32, f32, f32) {
        let font_ref = self.font_ref(font);
        if font_ref.is_null() {
            return (std::ptr::null(), 0.0, 0.0, 0.0);
        }
        unsafe {
            let comps: [CGFloat; 4] = [
                f64::from(color[0]),
                f64::from(color[1]),
                f64::from(color[2]),
                f64::from(alpha.clamp(0.0, 1.0)),
            ];
            let cg_col = CGColorCreate(self.space, comps.as_ptr());
            let s = cf_str(text);
            let mut keys = vec![kCTFontAttributeName, kCTForegroundColorAttributeName];
            let mut vals = vec![font_ref, cg_col];
            let mut stroke_num = std::ptr::null();
            if let Some(w_pct) = stroke {
                stroke_num = CFNumberCreate(
                    std::ptr::null(),
                    K_CF_NUMBER_FLOAT64_TYPE,
                    (&w_pct as *const f64).cast(),
                );
                keys.push(kCTStrokeWidthAttributeName);
                vals.push(stroke_num);
                keys.push(kCTStrokeColorAttributeName);
                vals.push(cg_col);
            }
            let dict = crate::macos::CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                vals.as_ptr(),
                keys.len() as CFIndex,
                &crate::macos::kCFTypeDictionaryKeyCallBacks as *const _ as *const c_void,
                &crate::macos::kCFTypeDictionaryValueCallBacks as *const _ as *const c_void,
            );
            let attr = CFAttributedStringCreate(std::ptr::null(), s, dict);
            let line = CTLineCreateWithAttributedString(attr);
            CFRelease(attr);
            CFRelease(dict);
            CFRelease(s);
            CFRelease(cg_col);
            if !stroke_num.is_null() {
                CFRelease(stroke_num);
            }
            let mut ascent = 0.0_f64;
            let mut descent = 0.0_f64;
            let mut leading = 0.0_f64;
            let w = CTLineGetTypographicBounds(line, &mut ascent, &mut descent, &mut leading);
            (line, w as f32, ascent as f32, descent as f32)
        }
    }

    pub fn width(&mut self, text: &str, font: Font, size: f32) -> f32 {
        let key = (font, text.to_owned());
        if let Some(&w) = self.widths.get(&key) {
            return w * size / 48.0;
        }
        if self.widths.len() >= 720 {
            self.widths.clear();
        }
        let (line, w, _, _) = self.build_line(text, font, WHITE, 1.0, None);
        if !line.is_null() {
            unsafe { CFRelease(line) };
        }
        self.widths.insert(key, w);
        w * size / 48.0
    }

    pub fn text(&mut self, text: &str, font: Font, size: f32, x: f32, y: f32, color: Color, alpha: f32) {
        if alpha <= 0.002 || text.is_empty() {
            return;
        }
        let (line, _, ascent, descent) = self.build_line(text, font, color, alpha, None);
        if line.is_null() {
            return;
        }
        let s = size / 48.0;
        unsafe {
            CGContextSaveGState(self.ctx);
            CGContextSetTextMatrix(
                self.ctx,
                CGAffineTransform {
                    a: f64::from(s),
                    b: 0.0,
                    c: 0.0,
                    d: f64::from(-s),
                    tx: f64::from(x),
                    ty: f64::from(y + (ascent - descent) * 0.5 * s),
                },
            );
            CGContextSetTextPosition(self.ctx, 0.0, 0.0);
            CTLineDraw(line, self.ctx);
            CGContextRestoreGState(self.ctx);
            CFRelease(line);
        }
    }

    pub fn center(&mut self, text: &str, font: Font, size: f32, x: f32, y: f32, color: Color, alpha: f32) {
        let width = self.width(text, font, size);
        self.text(text, font, size, x - width * 0.5, y, color, alpha);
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
        if alpha <= 0.002 || text.is_empty() {
            return;
        }
        let s = size / 48.0;
        for (tone, width_pct) in [(color, 9.5), (INK, 5.8), (color, 2.2)] {
            let (line, _, ascent, descent) = self.build_line(text, font, tone, alpha, Some(width_pct));
            if line.is_null() {
                continue;
            }
            unsafe {
                CGContextSaveGState(self.ctx);
                CGContextSetTextMatrix(
                    self.ctx,
                    CGAffineTransform {
                        a: f64::from(s),
                        b: 0.0,
                        c: 0.0,
                        d: f64::from(-s),
                        tx: f64::from(x),
                        ty: f64::from(y + (ascent - descent) * 0.5 * s),
                    },
                );
                CGContextSetTextPosition(self.ctx, 0.0, 0.0);
                CTLineDraw(line, self.ctx);
                CGContextRestoreGState(self.ctx);
                CFRelease(line);
            }
        }
    }

    pub fn capped(&mut self, text: &str, font: Font, size: f32, x: f32, y: f32, width: f32, color: Color, alpha: f32) {
        let clipping = rect(x, y - size, width, size * 2.0);
        unsafe {
            CGContextSaveGState(self.ctx);
            CGContextClipToRect(self.ctx, to_c_rect(clipping));
        }
        self.text(text, font, size, x, y, color, alpha);
        unsafe {
            CGContextRestoreGState(self.ctx);
        }
    }

    pub fn ellipsized(&mut self, text: &str, font: Font, size: f32, x: f32, y: f32, width: f32, color: Color, alpha: f32) {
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

    pub fn prepare_art(&mut self, art: Option<&Arc<Artwork>>) {
        match (&self.artwork, art) {
            (None, None) => return,
            (Some(from), Some(to)) if Arc::ptr_eq(from, to) => return,
            _ => {}
        }
        self.artwork = art.cloned();
        self.cover = art.and_then(|art| image_from_rgba(self.space, &art.still).ok());
        self.blur = art.and_then(|art| image_from_rgba(self.space, &art.blur).ok());
    }

    pub fn has_art(&self) -> bool {
        self.cover.is_some()
    }

    pub fn image(&mut self, art: Art, area: Rect, opacity: f32) {
        self.image_transformed(art, area, opacity, 0.0, 0.0, 1.0);
    }

    pub fn image_transformed(&mut self, art: Art, area: Rect, opacity: f32, pan_x: f32, pan_y: f32, zoom: f32) {
        let img = match art {
            Art::Still => self.cover.as_ref(),
            Art::Blur => self.blur.as_ref(),
        };
        if let Some(img) = img {
            self.draw_image_cover(img.0, img.1, img.2, area, opacity, pan_x, pan_y, zoom);
        }
    }

    pub fn video_still(&mut self, frame: &Arc<VideoFrame>, area: Rect, opacity: f32, pan_x: f32, pan_y: f32, zoom: f32) -> Result<()> {
        self.sync_video_bitmap(frame)?;
        if let Some((w, h, img)) = &self.video_wallpaper {
            self.draw_image_cover(img.0, *w, *h, area, opacity, pan_x, pan_y, zoom);
        }
        Ok(())
    }

    pub fn video_blur(&mut self, frame: &Arc<VideoFrame>, area: Rect, opacity: f32, pan_x: f32, pan_y: f32, zoom: f32) -> Result<()> {
        let cached = self
            .video_blur
            .as_ref()
            .is_some_and(|(prev, _)| Arc::ptr_eq(prev, frame));
        if !cached {
            let blurred = blur_video_frame(frame);
            let img = image_from_rgba(self.space, &blurred)?;
            self.video_blur = Some((frame.clone(), img));
        }
        if let Some((_, img)) = &self.video_blur {
            self.draw_image_cover(img.0, img.1, img.2, area, opacity, pan_x, pan_y, zoom);
        }
        Ok(())
    }

    fn draw_image_rect(&self, image: CGImageRef, area: Rect, opacity: f32) {
        draw_ctx_image_rect(self.ctx, image, area, opacity);
    }

    fn draw_cover(&self, img: &Img, area: Rect, opacity: f32) {
        self.draw_image_cover(img.0, img.1, img.2, area, opacity, 0.0, 0.0, 1.0);
    }

    fn draw_image_cover(
        &self,
        image: CGImageRef,
        img_w: u32,
        img_h: u32,
        area: Rect,
        opacity: f32,
        pan_x: f32,
        pan_y: f32,
        zoom: f32,
    ) {
        if image.is_null() || opacity <= 0.002 {
            return;
        }
        let iw = img_w.max(1) as f32;
        let ih = img_h.max(1) as f32;
        let width = area.right - area.left;
        let height = area.bottom - area.top;
        let scale = (width / iw).max(height / ih) * zoom.max(1.0);
        let crop_w = width / scale;
        let crop_h = height / scale;
        let max_dx = (iw - crop_w).max(0.0);
        let max_dy = (ih - crop_h).max(0.0);
        let left = (max_dx * 0.5 + pan_x * max_dx * 0.5).clamp(0.0, max_dx);
        let top = (max_dy * 0.5 + pan_y * max_dy * 0.5).clamp(0.0, max_dy);
        let cropped = CGRect {
            origin: CGPoint {
                x: f64::from(left),
                y: f64::from(top),
            },
            size: CGSize {
                width: f64::from(crop_w),
                height: f64::from(crop_h),
            },
        };
        unsafe {
            let sub = CGImageCreateWithImageInRect(image, cropped);
            if !sub.is_null() {
                self.draw_image_rect(sub, area, opacity);
                CGImageRelease(sub);
            }
        }
    }

    pub fn disc(&self, x: f32, y: f32, r: f32, angle: f32) {
        let Some(img) = &self.cover else {
            return;
        };
        let iw = img.1.max(1) as f32;
        let ih = img.2.max(1) as f32;
        let scale = 2.0 * r / iw.min(ih);
        let dw = iw * scale;
        let dh = ih * scale;
        unsafe {
            CGContextSaveGState(self.ctx);
            CGContextBeginPath(self.ctx);
            CGContextClipToRect(self.ctx, to_c_rect(rect(x - r, y - r, r * 2.0, r * 2.0)));
            let path = CGPathCreateMutable();
            if !path.is_null() {
                let rr = f64::from(r);
                CGPathAddRoundedRect(
                    path,
                    std::ptr::null(),
                    to_c_rect(rect(x - r, y - r, r * 2.0, r * 2.0)),
                    rr,
                    rr,
                );
                CGContextBeginPath(self.ctx);
                CGContextAddPath(self.ctx, path);
                CGContextClip(self.ctx);
                CGPathRelease(path);
            }
            CGContextTranslateCTM(self.ctx, f64::from(x), f64::from(y));
            CGContextRotateCTM(self.ctx, f64::from(angle));
            CGContextScaleCTM(self.ctx, 1.0, -1.0);
            CGContextDrawImage(
                self.ctx,
                CGRect {
                    origin: CGPoint {
                        x: f64::from(-dw * 0.5),
                        y: f64::from(-dh * 0.5),
                    },
                    size: CGSize {
                        width: f64::from(dw),
                        height: f64::from(dh),
                    },
                },
                img.0,
            );
            CGContextRestoreGState(self.ctx);
        }
    }
}
