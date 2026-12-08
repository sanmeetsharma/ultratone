use crate::{
    capture::{Signal, BINS},
    paint::{blend, rect, Art, Color, Font, Painter, INK, WHITE},
    playback::{Row, Track},
    timing::{Lyrics, Timeline},
    wallpaper::Wallpaper,
    wallpaper_video::VideoFrame,
};
use image::RgbaImage;
use std::sync::Arc;

#[cfg(test)]
#[path = "scene_tests.rs"]
mod tests;

pub const RECORD: usize = 0;
pub const TIMELINE: usize = 5;
pub const CONSTELLATION: usize = 6;
pub const TEMPLATES: [(usize, &str, &str); 3] = [
    (RECORD, "Record", "Cover, spectrum & queue"),
    (TIMELINE, "Timeline", "Moving time-axis word sync"),
    (CONSTELLATION, "Constellation", "Words bloom into stars"),
];

pub fn saved_template(value: usize) -> usize {
    // Keep saved scene identifiers stable across releases.
    match value {
        TIMELINE => TIMELINE,
        CONSTELLATION => CONSTELLATION,
        _ => RECORD,
    }
}

#[derive(Clone, Copy)]
pub struct ClaritySplash {
    pub x: f32,
    pub y: f32,
    pub radius: f32,
    pub clarity: f32,
    pub ripple: f32,
    pub tint: Color,
}

pub struct Frame<'a> {
    pub width: f32,
    pub height: f32,
    pub time: f64,
    pub motion: f32,
    pub disc_angle: f32,
    pub edge_phase: f32,
    pub signal: Signal,
    pub track: Option<&'a Track>,
    pub lyrics: &'a Lyrics,
    pub queued: &'a [Row],
    pub queue_note: &'a str,
    pub recently_played: bool,
    pub overlay_opacity: f32,
    pub always_show_queue: bool,
    pub loading: bool,
    pub offline: bool,
    pub thumbnails: &'a [crate::playback::Thumbnail],
    pub queue_thumbnails: &'a [crate::playback::Thumbnail],
    pub wallpaper: Wallpaper,
    pub wallpaper_frame: Option<&'a Arc<VideoFrame>>,
    pub custom_image: Option<&'a Arc<RgbaImage>>,
}

impl Frame<'_> {
    pub(crate) fn scale(&self) -> f32 {
        (self.width / 1400.0).min(self.height / 865.0)
    }
}

fn bass_rim_level(signal: &Signal) -> f32 {
    ((signal.bass - 0.22) / 0.78).clamp(0.0, 1.0)
}

fn draw_timeline_edge_glow(p: &mut Painter, f: &Frame, color: Color) {
    let bass = bass_rim_level(&f.signal);
    if bass <= 0.0 {
        return;
    }
    let span = 0.19 + 0.06 * bass;
    let rim = blend(color, WHITE, 0.30 + 0.24 * bass);
    p.edge_arc(f.width, f.height, f.edge_phase, span, bass, rim);
}

fn splash_glows(p: &mut Painter, splashes: &[ClaritySplash]) {
    for splash in splashes.iter().take(4) {
        let rx = splash.radius * 1.48;
        let ry = splash.radius * 1.06;
        let glow_col = blend(splash.tint, WHITE, 0.52);
        let boost = 1.0 + 0.75 * splash.ripple;
        if splash.clarity > 0.03 {
            p.glow(
                splash.x,
                splash.y,
                rx * 0.88,
                ry * 0.78,
                glow_col,
                (0.16 * splash.clarity * boost).clamp(0.0, 0.42),
            );
            if splash.ripple > 0.02 {
                p.glow(
                    splash.x,
                    splash.y,
                    rx * 0.52,
                    ry * 0.45,
                    WHITE,
                    (0.18 * splash.ripple).clamp(0.0, 0.36),
                );
            }
        }
    }
}

pub fn scene_backdrop(
    p: &mut Painter,
    f: &Frame,
    color: Color,
    splashes: &[ClaritySplash],
    deep_dark: bool,
) {
    if f.wallpaper == crate::wallpaper::Wallpaper::LiquidGlass {
        liquid_glass_backdrop(p, f, color, splashes, deep_dark);
        return;
    }
    let (w, h) = (f.width, f.height);
    let full = rect(0.0, 0.0, w, h);
    if p.wallpaper(full, f.motion, f.wallpaper, f.wallpaper_frame, f.custom_image)
        .is_ok()
    {
        p.fill(full, [0.015, 0.012, 0.028], if deep_dark { 0.54 } else { 0.34 });
    } else {
        p.glow(w * 0.58, h * 0.42, w * 0.68, h * 0.72, color, 0.18);
    }
    splash_glows(p, splashes);
    if !deep_dark {
        draw_timeline_edge_glow(p, f, color);
    }
}

pub fn liquid_glass_backdrop(
    p: &mut Painter,
    f: &Frame,
    color: Color,
    splashes: &[ClaritySplash],
    deep_dark: bool,
) {
    let (w, h) = (f.width, f.height);
    let full = rect(0.0, 0.0, w, h);
    let t = f.motion;
    let pan_x = (t * 0.19).sin() * 0.72 + (t * 0.07).cos() * 0.28;
    let pan_y = (t * 0.14).cos() * 0.72 + (t * 0.05).sin() * 0.28;
    let zoom = 1.12 + 0.03 * (t * 0.22).sin() + f.signal.bass * 0.035;

    // 1. Dynamic frosted glass blur base (Spotify Canvas video if live, else dynamic album cover).
    if let Some(frame) = f.wallpaper_frame {
        let _ = p.video_blur(frame, full, 0.96, pan_x, pan_y, zoom);
        let _ = p.video_blur(frame, full, 0.36, -pan_x * 0.72, -pan_y * 0.68, zoom + 0.16);
    } else if p.has_art() {
        p.image_transformed(Art::Blur, full, 0.96, pan_x, pan_y, zoom);
        p.image_transformed(Art::Blur, full, 0.36, -pan_x * 0.72, -pan_y * 0.68, zoom + 0.18);
    } else {
        let mist = blend(color, [0.46, 0.68, 1.0], 0.45);
        p.glow(
            w * (0.35 + pan_x * 0.16),
            h * (0.36 + pan_y * 0.12),
            w * 0.52,
            h * 0.48,
            color,
            0.34,
        );
        p.glow(
            w * (0.68 - pan_x * 0.15),
            h * (0.64 - pan_y * 0.12),
            w * 0.56,
            h * 0.52,
            mist,
            0.28,
        );
    }

    // 2. Moody liquid glass depth veil (darker obsidian base in Constellation, vivid glass in Timeline).
    let scrim_alpha = if deep_dark { 0.68 } else { 0.36 };
    p.fill(full, [0.015, 0.012, 0.028], scrim_alpha);

    // 3. Soft drifting organic liquid clouds & word-popup glows (feathered, never circular rings).
    let has_media = f.wallpaper_frame.is_some() || p.has_art();
    if has_media && deep_dark {
        // Amorphous drifting mist patches revealing the album art softly through the dark glass.
        let bass_lift = 0.24 + 0.26 * f.signal.bass;
        for &(cx, cy, rx, ry, gain) in &[
            (
                w * (0.64 + (t * 0.21).sin() * 0.14),
                h * (0.56 + (t * 0.17).cos() * 0.12),
                w * 0.32,
                h * 0.38,
                bass_lift,
            ),
            (
                w * (0.34 - (t * 0.15).cos() * 0.12),
                h * (0.44 + (t * 0.23).sin() * 0.12),
                w * 0.26,
                h * 0.32,
                bass_lift * 0.78,
            ),
        ] {
            p.radial_mask(cx, cy, rx, ry, gain.clamp(0.0, 0.62), |p| {
                let glass_zoom = zoom + 0.04;
                if let Some(frame) = f.wallpaper_frame {
                    let _ = p.video_still(frame, full, 0.62, pan_x, pan_y, glass_zoom);
                } else {
                    p.image_transformed(Art::Still, full, 0.62, pan_x, pan_y, glass_zoom);
                }
            });
        }
    }

    for splash in splashes.iter().take(4) {
        let rx = splash.radius * 1.48;
        let ry = splash.radius * 1.06;
        let organic_reveal = (splash.clarity * if deep_dark { 0.56 } else { 0.48 }).clamp(0.0, 0.64);
        if has_media && organic_reveal > 0.02 {
            let lens_zoom = zoom + 0.05;
            p.radial_mask(splash.x, splash.y, rx, ry, organic_reveal, |p| {
                if let Some(frame) = f.wallpaper_frame {
                    let _ = p.video_still(frame, full, 0.74, pan_x, pan_y, lens_zoom);
                } else {
                    p.image_transformed(Art::Still, full, 0.74, pan_x, pan_y, lens_zoom);
                }
            });
        }
    }
    splash_glows(p, splashes);

    p.glow(
        w * (0.28 + pan_x * 0.14),
        h * (0.18 + pan_y * 0.08),
        w * 0.45,
        h * 0.44,
        WHITE,
        if deep_dark { 0.05 } else { 0.095 },
    );
    p.glow(
        w * (0.68 - pan_x * 0.15),
        h * (0.78 - pan_y * 0.08),
        w * 0.52,
        h * 0.42,
        color,
        if deep_dark {
            0.10 + f.signal.bass * 0.08
        } else {
            0.16 + f.signal.bass * 0.07
        },
    );
    p.glow(
        w * 0.50,
        h * 0.50,
        w * 0.48,
        h * 0.48,
        INK,
        if deep_dark { 0.18 } else { 0.24 },
    );
    if !deep_dark {
        draw_timeline_edge_glow(p, f, color);
    }
}

fn fit(p: &mut Painter, text: &str, font: Font, size: f32, max: f32) -> f32 {
    let width = p.width(text, font, size);
    size * (max / width.max(1.0)).min(1.0)
}

const SPECTRUM: [Color; 5] = [
    [0.24, 0.72, 1.00], // vivid sky blue
    [0.22, 0.94, 0.50], // neon emerald green
    [0.98, 0.82, 0.20], // golden yellow
    [1.00, 0.34, 0.46], // coral rose / red
    [0.74, 0.40, 1.00], // electric violet
];

fn lerp_pt(a: (f32, f32), b: (f32, f32), t: f32) -> (f32, f32) {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

fn bridge_controls(a: (f32, f32), b: (f32, f32)) -> ((f32, f32), (f32, f32)) {
    let dx = b.0 - a.0;
    ((a.0 + dx * 0.46, a.1), (b.0 - dx * 0.46, b.1))
}

fn split_bezier(
    p0: (f32, f32),
    c1: (f32, f32),
    c2: (f32, f32),
    p1: (f32, f32),
    t: f32,
) -> ([(f32, f32); 4], [(f32, f32); 4]) {
    let q0 = lerp_pt(p0, c1, t);
    let q1 = lerp_pt(c1, c2, t);
    let q2 = lerp_pt(c2, p1, t);
    let r0 = lerp_pt(q0, q1, t);
    let r1 = lerp_pt(q1, q2, t);
    let mid = lerp_pt(r0, r1, t);
    ([p0, q0, r0, mid], [mid, r1, q2, p1])
}

fn wave_sample_y(f: &Frame, u: f32, base_y: f32, s: f32, inst: f32) -> f32 {
    let u = u.clamp(0.0, 1.0);
    let envelope = (u * (1.0 - u) * 4.0).clamp(0.0, 1.0).powf(0.85);
    let center_sym = 1.0 - (u * 2.0 - 1.0).abs();
    let band_idx = (((1.0 - center_sym) * 32.0 + u * 8.0) as usize).min(BINS - 1);
    let bin = (0.50 * f.signal.bins[band_idx]
        + 0.25 * f.signal.bins[band_idx.saturating_sub(1)]
        + 0.25 * f.signal.bins[(band_idx + 1).min(BINS - 1)])
    .clamp(0.0, 1.0);
    let t = f.motion;
    let bass = f.signal.bass.clamp(0.0, 1.0);
    let harmonic = (u * 8.5 - t * 2.7).sin() * 0.54
        + (u * 15.0 + t * 3.8).sin() * 0.26
        + (u * 4.2 - t * 1.4).sin() * 0.42;
    let energy = (0.64 * bass + 0.24 * f.signal.activity + 0.12 * f.signal.treble).clamp(0.0, 1.0);
    let amp = (8.0 + 42.0 * energy + 32.0 * bass) * s;
    let bin_push = bin * (14.0 + 28.0 * bass) * s * (u * 11.0 - t * 2.4).cos();
    base_y + (harmonic * amp + bin_push) * envelope * inst
}

fn draw_timeline_wave(
    p: &mut Painter,
    f: &Frame,
    color: Color,
    inst: f32,
    dot_from: Option<(f32, f32)>,
) {
    let inst = inst.clamp(0.0, 1.0);
    if inst <= 0.01 {
        return;
    }
    let (w, h, s) = (f.width, f.height, f.scale());
    let base_y = h * 0.515;
    let x0 = w * 0.04;
    let x1 = w * 0.96;
    let span = (x1 - x0).max(1.0);
    const SEGS: usize = 24;
    let mut pts = [(0.0_f32, 0.0_f32); SEGS + 1];
    for (i, pt) in pts.iter_mut().enumerate() {
        let u = i as f32 / SEGS as f32;
        *pt = (x0 + span * u, wave_sample_y(f, u, base_y, s, inst));
    }

    let bass = f.signal.bass.clamp(0.0, 1.0);
    let bass_pop = bass.powf(0.85);
    let glow_tint = blend(color, WHITE, 0.34 + 0.28 * bass);
    let stream_head = (f.motion * 0.36).rem_euclid(1.0);
    let surge_at = |u: f32| -> f32 {
        let d = (u - stream_head).abs();
        let wrap_d = d.min(1.0 - d);
        (-(wrap_d / 0.13).powi(2)).exp()
    };
    let end_fade = |u: f32| -> f32 {
        (u * (1.0 - u) * 4.2).clamp(0.0, 1.0).powf(0.45) * inst
    };

    let mut outer_stops = [(0.0_f32, glow_tint, 0.0_f32); SEGS + 1];
    let mut inner_stops = [(0.0_f32, WHITE, 0.0_f32); SEGS + 1];
    let mut core_stops = [(0.0_f32, WHITE, 0.0_f32); SEGS + 1];
    for i in 0..=SEGS {
        let u = i as f32 / SEGS as f32;
        let fade = end_fade(u);
        let surge = surge_at(u);
        outer_stops[i] = (
            u,
            glow_tint,
            ((0.14 + 0.36 * bass_pop + 0.10 * surge) * fade).clamp(0.0, 0.85),
        );
        inner_stops[i] = (
            u,
            WHITE,
            ((0.18 + 0.38 * bass_pop + 0.20 * surge) * fade).clamp(0.0, 0.92),
        );
        core_stops[i] = (
            u,
            WHITE,
            ((0.76 + 0.24 * surge) * fade).clamp(0.0, 1.0),
        );
    }
    p.smooth_curve_stream(&pts, (16.0 + 18.0 * bass) * s, &outer_stops);
    p.smooth_curve_stream(&pts, (8.0 + 9.0 * bass) * s, &inner_stops);
    p.smooth_curve_stream(&pts, (3.2 + 1.2 * bass) * s, &core_stops);

    // Soft bright white stream pulse node skating along the wave curve
    let sx_head = x0 + span * stream_head;
    let sy_head = wave_sample_y(f, stream_head, base_y, s, inst);
    let head_fade = end_fade(stream_head);
    if head_fade > 0.02 {
        p.glow(
            sx_head,
            sy_head,
            (48.0 + 36.0 * bass) * s,
            (22.0 + 18.0 * bass) * s,
            glow_tint,
            (0.24 + 0.34 * bass_pop) * head_fade,
        );
        p.glow(
            sx_head,
            sy_head,
            (24.0 + 18.0 * bass) * s,
            (13.0 + 10.0 * bass) * s,
            WHITE,
            (0.54 + 0.36 * bass_pop) * head_fade,
        );
    }

    // Integrating playhead dot: slides into the flowing wave core and stretches smoothly into light
    if let Some((cx, cy)) = dot_from {
        if inst < 0.995 {
            let mix = inst * inst * (3.0 - 2.0 * inst);
            let target_x = w * 0.5;
            let dot_x = cx + (target_x - cx) * mix;
            let wave_u = ((dot_x - x0) / span).clamp(0.0, 1.0);
            let target_y = wave_sample_y(f, wave_u, base_y, s, inst);
            let dot_y = cy + (target_y - cy) * mix;
            let ring_r = ((7.2 + 1.5 * bass) * s) * (1.0 - mix);
            p.glow(
                dot_x,
                dot_y,
                (22.0 + 44.0 * mix + 20.0 * bass) * s,
                ((18.0 + 16.0 * bass) * (1.0 - 0.55 * mix)) * s,
                WHITE,
                (0.45 + 0.42 * bass_pop) * (1.0 - mix * 0.65),
            );
            if ring_r > 0.6 * s {
                p.circle(dot_x, dot_y, ring_r, INK, 0.96 * (1.0 - mix));
                p.ring(
                    dot_x,
                    dot_y,
                    ring_r,
                    (2.6 + 0.7 * bass) * s * (1.0 - mix * 0.7),
                    WHITE,
                    1.0 - mix,
                );
            }
        }
    }
}

fn timeline(p: &mut Painter, f: &Frame, tl: &Timeline, color: Color) {
    if tl.fade <= 0.01 {
        scene_backdrop(p, f, color, &[], false);
        draw_timeline_wave(p, f, color, tl.instrumental, None);
        return;
    }
    let (w, h, s) = (f.width, f.height, f.scale());
    let base_y = h * 0.515;
    let word_scale = w * 0.135;
    let bridge_scale = w * 0.140;
    let base_font = 24.0 * s;

    let from_line = tl.active_line.saturating_sub(2);
    let to_line = (tl.active_line + 2).min(tl.lines.len() - 1);
    let mut global_idx: usize = tl.lines[..from_line]
        .iter()
        .map(|entry| entry.line.words.len())
        .sum();

    struct Node<'a> {
        line_idx: usize,
        word_idx: usize,
        text: &'a str,
        start: f64,
        x: f32,
        y: f32,
        width: f32,
        color: Color,
    }

    let mut nodes: Vec<Node<'_>> = Vec::with_capacity(48);
    let mut world_x = 0.0_f32;
    let mut prev_meta: Option<(usize, f64, f32)> = None;

    for (li, entry) in tl.lines[from_line..=to_line].iter().enumerate() {
        let li = from_line + li;
        let delta = li as f32 - tl.focus_line;
        let line_y = base_y
            + if delta >= 0.0 {
                -delta.min(1.8) * (h * 0.138)
            } else {
                (-delta).min(1.8) * (h * 0.165)
            };
        for (wi, word) in entry.line.words.iter().enumerate() {
            let word_width = p.width(&word.text, Font::Sans, base_font).min(w * 0.22);
            if let Some((prev_li, prev_start, prev_w)) = prev_meta {
                let dt = (word.start - prev_start).max(0.0) as f32;
                let step = if prev_li == li {
                    let min_gap = 0.5 * (prev_w + word_width) + 32.0 * s;
                    (dt * word_scale).clamp(min_gap, (0.21 * w).max(min_gap))
                } else {
                    let min_bridge = 0.5 * (prev_w + word_width) + 84.0 * s;
                    (dt * bridge_scale).clamp(min_bridge, (0.29 * w).max(min_bridge))
                };
                world_x += step;
            }
            let hue = blend(SPECTRUM[global_idx % SPECTRUM.len()], color, 0.04);
            nodes.push(Node {
                line_idx: li,
                word_idx: wi,
                text: &word.text,
                start: word.start,
                x: world_x,
                y: line_y,
                width: word_width,
                color: hue,
            });
            prev_meta = Some((li, word.start, word_width));
            global_idx += 1;
        }
    }

    let Some(act_idx) = nodes
        .iter()
        .position(|n| n.line_idx == tl.active_line && n.word_idx == tl.active_word)
    else {
        scene_backdrop(p, f, color, &[], false);
        return;
    };

    let (cursor_wx, cursor_wy) = if let Some(next) = nodes.get(act_idx + 1) {
        let cur = &nodes[act_idx];
        let a = (cur.x, cur.y);
        let b = (next.x, next.y);
        if cur.line_idx == next.line_idx {
            lerp_pt(a, b, tl.progress)
        } else {
            let (c1, c2) = bridge_controls(a, b);
            let ([_, _, _, mid], _) = split_bezier(a, c1, c2, b, tl.progress);
            mid
        }
    } else {
        (nodes[act_idx].x, nodes[act_idx].y)
    };

    let line_cam = |target_li: usize| -> f32 {
        let mut iter = nodes.iter().filter(|n| n.line_idx == target_li);
        let Some(first) = iter.next() else {
            return cursor_wx;
        };
        let last = iter.last().unwrap_or(first);
        let mid = (first.x + last.x) * 0.5;
        let pan = (cursor_wx - mid) * 0.34;
        (mid + pan).clamp(cursor_wx - 0.27 * w, cursor_wx + 0.27 * w)
    };
    let lo_li = (tl.focus_line.floor().max(from_line as f32) as usize).min(to_line);
    let hi_li = (tl.focus_line.ceil().min(to_line as f32) as usize).max(lo_li);
    let cam_frac = (tl.focus_line - lo_li as f32).clamp(0.0, 1.0);
    let cam_x = line_cam(lo_li) * (1.0 - cam_frac) + line_cam(hi_li) * cam_frac;

    let sx = |wx: f32| w * 0.5 + (wx - cam_x);
    let edge_alpha = |x: f32| -> f32 {
        let left = (x / (w * 0.095)).clamp(0.0, 1.0);
        let right = ((w - x) / (w * 0.095)).clamp(0.0, 1.0);
        let m = left.min(right);
        m * m * (3.0 - 2.0 * m) * tl.fade
    };

    let cursor_sx = sx(cursor_wx);
    let cursor_sy = cursor_wy;

    let mut splashes = Vec::with_capacity(2);
    let cur = &nodes[act_idx];
    let cur_age = (f.time - cur.start).max(0.0) as f32;
    splashes.push(ClaritySplash {
        x: sx(cur.x),
        y: cur.y + 18.0 * s,
        radius: (132.0 * s).max(cur.width * 0.78 + 56.0 * s),
        clarity: 0.90 * tl.fade,
        ripple: (1.0 - cur_age / 0.65).clamp(0.0, 1.0) * tl.fade,
        tint: cur.color,
    });
    if let Some(prev) = act_idx.checked_sub(1).and_then(|i| nodes.get(i)) {
        let prev_age = (f.time - prev.start).max(0.0) as f32;
        if prev_age < 0.95 {
            splashes.push(ClaritySplash {
                x: sx(prev.x),
                y: prev.y + 18.0 * s,
                radius: (108.0 * s).max(prev.width * 0.65 + 42.0 * s),
                clarity: 0.72 * (1.0 - prev_age / 0.95).clamp(0.0, 1.0) * tl.fade,
                ripple: 0.0,
                tint: prev.color,
            });
        }
    }
    scene_backdrop(p, f, color, &splashes, false);

    // 1. Track segments (unlit gradient ahead of playhead, luminous white behind)
    for idx in 0..nodes.len().saturating_sub(1) {
        let a = &nodes[idx];
        let b = &nodes[idx + 1];
        let ax = sx(a.x);
        let bx = sx(b.x);
        if bx < -0.15 * w || ax > 1.15 * w {
            continue;
        }
        let a_pt = (ax, a.y);
        let b_pt = (bx, b.y);
        let alpha_a = edge_alpha(ax) * if a.line_idx == tl.active_line { 0.96 } else { 0.78 };
        let alpha_b = edge_alpha(bx) * if b.line_idx == tl.active_line { 0.96 } else { 0.78 };

        if a.line_idx == b.line_idx {
            if idx < act_idx {
                p.gradient_line(a_pt, b_pt, 7.2 * s, WHITE, alpha_a * 0.18, WHITE, alpha_b * 0.18);
                p.gradient_line(a_pt, b_pt, 3.1 * s, WHITE, alpha_a, WHITE, alpha_b);
            } else if idx > act_idx {
                p.gradient_line(a_pt, b_pt, 3.0 * s, a.color, alpha_a, b.color, alpha_b);
            } else {
                let mid = (cursor_sx, cursor_sy);
                let split_col = blend(a.color, b.color, tl.progress);
                if tl.progress > 0.005 {
                    p.gradient_line(a_pt, mid, 7.2 * s, WHITE, alpha_a * 0.18, WHITE, alpha_a * 0.22);
                    p.gradient_line(a_pt, mid, 3.1 * s, WHITE, alpha_a, WHITE, alpha_b.max(alpha_a));
                }
                if tl.progress < 0.995 {
                    p.gradient_line(mid, b_pt, 3.0 * s, split_col, alpha_a.max(alpha_b), b.color, alpha_b);
                }
            }
        } else {
            let (c1, c2) = bridge_controls(a_pt, b_pt);
            if idx < act_idx {
                p.bezier(a_pt, c1, c2, b_pt, 7.2 * s, WHITE, alpha_a * 0.16, WHITE, alpha_b * 0.16);
                p.bezier(a_pt, c1, c2, b_pt, 3.1 * s, WHITE, alpha_a, WHITE, alpha_b);
            } else if idx > act_idx {
                p.bezier(a_pt, c1, c2, b_pt, 3.0 * s, a.color, alpha_a, b.color, alpha_b);
            } else {
                let (left_seg, right_seg) = split_bezier(a_pt, c1, c2, b_pt, tl.progress);
                let split_col = blend(a.color, b.color, tl.progress);
                if tl.progress > 0.005 {
                    p.bezier(
                        left_seg[0], left_seg[1], left_seg[2], left_seg[3],
                        7.2 * s, WHITE, alpha_a * 0.17, WHITE, alpha_a * 0.21,
                    );
                    p.bezier(
                        left_seg[0], left_seg[1], left_seg[2], left_seg[3],
                        3.1 * s, WHITE, alpha_a, WHITE, alpha_a.max(alpha_b),
                    );
                }
                if tl.progress < 0.995 {
                    p.bezier(
                        right_seg[0], right_seg[1], right_seg[2], right_seg[3],
                        3.0 * s, split_col, alpha_a.max(alpha_b), b.color, alpha_b,
                    );
                }
            }
        }
    }

    // 2. Word nodes along the track
    for (idx, node) in nodes.iter().enumerate() {
        let x = sx(node.x);
        if x < -0.10 * w || x > 1.10 * w {
            continue;
        }
        let fade = edge_alpha(x);
        if fade <= 0.01 {
            continue;
        }
        if idx < act_idx || (idx == act_idx && tl.progress > 0.22) {
            p.glow(x, node.y, 11.0 * s, 11.0 * s, WHITE, 0.16 * fade);
            p.circle(x, node.y, 4.4 * s, WHITE, 0.95 * fade);
        } else if idx > act_idx {
            p.circle(x, node.y, 4.8 * s, INK, 0.96 * fade);
            p.ring(x, node.y, 4.8 * s, 2.1 * s, node.color, 0.98 * fade);
        }
    }

    // 3. Music-reactive glowing playhead circle visualizer (morphs smoothly into instrumental wave)
    if tl.instrumental > 0.01 {
        draw_timeline_wave(p, f, color, tl.instrumental, Some((cursor_sx, cursor_sy)));
    }
    let cursor_fade = edge_alpha(cursor_sx);
    let onset = (1.0 - (cur_age / 0.45).clamp(0.0, 1.0)).powi(2);
    if cursor_fade > 0.01 && tl.instrumental < 0.01 {
        let bass = f.signal.bass.clamp(0.0, 1.0);
        let treble = f.signal.treble.clamp(0.0, 1.0);
        let activity = f.signal.activity.clamp(0.0, 1.0);
        let energy = (0.58 * bass + 0.24 * activity + 0.18 * treble).clamp(0.0, 1.0);
        let punch = energy.powf(0.82);
        let pulse = 1.0 - tl.progress * 0.18;
        let bloom_col = blend(cur.color, WHITE, 0.34 + 0.38 * treble);
        let warm_col = blend(cur.color, WHITE, 0.65 + 0.28 * punch);
        // Outer bass-reactive colored aura
        p.glow(
            cursor_sx,
            cursor_sy,
            (66.0 + 76.0 * bass + 12.0 * onset) * s,
            (40.0 + 54.0 * bass + 8.0 * onset) * s,
            bloom_col,
            (0.14 + 0.44 * bass.powf(0.85) + 0.12 * onset) * cursor_fade,
        );
        // Mid spectral glow synced with overall energy and treble clarity
        p.glow(
            cursor_sx,
            cursor_sy,
            (36.0 + 40.0 * energy + 8.0 * onset) * s,
            (32.0 + 36.0 * energy + 8.0 * onset) * s,
            warm_col,
            ((0.24 + 0.54 * punch + 0.14 * onset) * pulse * cursor_fade).clamp(0.0, 0.96),
        );
        // Bright inner corona around the circle edge
        p.glow(
            cursor_sx,
            cursor_sy,
            (19.0 + 18.0 * energy + 5.0 * onset) * s,
            (19.0 + 18.0 * energy + 5.0 * onset) * s,
            WHITE,
            ((0.36 + 0.58 * punch + 0.16 * onset) * pulse * cursor_fade).clamp(0.0, 1.0),
        );
        let ring_r = (7.2 + 1.5 * bass) * s;
        let ring_w = (2.6 + 0.7 * bass) * s;
        p.circle(cursor_sx, cursor_sy, ring_r, INK, 0.96 * cursor_fade);
        p.ring(cursor_sx, cursor_sy, ring_r, ring_w, WHITE, cursor_fade);
    }

    // 4. Crisp word labels aligned cleanly underneath each node
    for (idx, node) in nodes.iter().enumerate() {
        let x = sx(node.x);
        if x < -0.12 * w || x > 1.12 * w {
            continue;
        }
        let fade = edge_alpha(x);
        if fade <= 0.01 {
            continue;
        }
        let active = idx == act_idx;
        let same_line = node.line_idx == tl.active_line;
        let passed = idx < act_idx;
        let (font, target_size, text_alpha, shadow_alpha) = if active {
            (Font::Bold, 28.0 * s, 1.0, 0.72)
        } else if same_line && passed {
            (Font::Sans, 24.5 * s, 0.90, 0.58)
        } else if same_line {
            (Font::Sans, 24.5 * s, 0.58, 0.45)
        } else {
            (Font::Sans, 23.0 * s, 0.42, 0.34)
        };
        let label_y = node.y + 30.0 * s;
        let size = fit(p, node.text, font, target_size, w * 0.24);
        if active {
            p.glow(
                x,
                label_y,
                node.width * 0.90 + 36.0 * s,
                34.0 * s,
                blend(node.color, WHITE, 0.55),
                (0.22 + 0.18 * onset) * fade,
            );
            p.glow(
                x,
                label_y,
                node.width * 0.65 + 22.0 * s,
                22.0 * s,
                WHITE,
                (0.28 + 0.18 * onset) * fade,
            );
        }
        p.center(
            node.text,
            font,
            size,
            x + 1.0 * s,
            label_y + 1.5 * s,
            INK,
            shadow_alpha * fade,
        );
        p.center(node.text, font, size, x, label_y, WHITE, text_alpha * fade);
    }
}

pub fn draw(p: &mut Painter, f: &Frame, index: usize) {
    let color = f
        .track
        .and_then(|t| t.art.as_ref().map(|a| a.color))
        .unwrap_or([0.63, 0.72, 0.94]);
    p.prepare_art(f.track.and_then(|track| track.art.as_ref()));
    if index == TIMELINE {
        if let Some(tl) = f.lyrics.timeline_at(f.time) {
            timeline(p, f, &tl, color);
            if tl.estimated && f.overlay_opacity > 0.0 {
                p.center(
                    "Estimated word timing",
                    Font::Sans,
                    11.5 * f.scale(),
                    f.width * 0.5,
                    f.height * 0.21,
                    WHITE,
                    0.72 * f.overlay_opacity * tl.fade,
                );
            }
        } else if let Some(text) = f.lyrics.line_at(f.time) {
            let s = f.scale();
            scene_backdrop(
                p,
                f,
                color,
                &[ClaritySplash {
                    x: f.width * 0.5,
                    y: f.height * 0.5,
                    radius: 170.0 * s,
                    clarity: 0.85,
                    ripple: 0.0,
                    tint: color,
                }],
                false,
            );
            let size = fit(p, text, Font::Bold, 43. * f.scale(), f.width * 0.80);
            p.center(
                text,
                Font::Bold,
                size,
                f.width * 0.5,
                f.height * 0.5,
                WHITE,
                1.,
            );
        } else {
            scene_backdrop(p, f, color, &[], false);
            if f.track.is_some() {
                draw_timeline_wave(p, f, color, 1.0, None);
            }
        }
    } else if index == CONSTELLATION {
        crate::constellation::draw(p, f, color);
    } else {
        crate::record::backdrop(p, f, color);
        crate::record::draw(p, f, color);
        crate::record::lyrics(p, f, color);
    }
    let s = f.scale();
    if f.overlay_opacity > 0.0 && !f.lyrics.has_lines() {
        let (title, note) = if f.loading {
            ("", "Looking up word-timed lyrics…")
        } else if f.offline {
            ("", "Couldn’t reach the lyrics service. Retrying…")
        } else if let Some(track) = f.track {
            (
                track.row.title.as_str(),
                "No synced lyrics found for this recording",
            )
        } else {
            ("", "Start playback in your selected audio source")
        };
        let (x, y) = if index == 0 {
            (f.width * 0.23, f.height * 0.32)
        } else {
            (f.width * 0.5, f.height * 0.22)
        };
        let ink = WHITE;
        if !title.is_empty() {
            let size = fit(
                p,
                title,
                Font::Bold,
                32.0 * s,
                f.width * if index == 0 { 0.30 } else { 0.72 },
            );
            p.center(title, Font::Bold, size, x, y, ink, 0.90 * f.overlay_opacity);
        }
        p.center(
            note,
            Font::Sans,
            15.0 * s,
            x,
            y + 43.0 * s,
            ink,
            0.72 * f.overlay_opacity,
        );
    }
}
