use crate::{
    capture::Signal,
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

pub const TIMELINE: usize = 5;
pub const TEMPLATES: [(usize, &str, &str); 2] = [
    (0, "Record", "Spinning cover, spectrum and queue"),
    (TIMELINE, "Timeline", "Words along a moving time axis"),
];

pub fn saved_template(value: usize) -> usize {
    // Keep the original Timeline identifier so existing profiles open the same scene.
    if value == TIMELINE {
        TIMELINE
    } else {
        0
    }
}

pub struct Frame<'a> {
    pub width: f32,
    pub height: f32,
    pub time: f64,
    pub motion: f32,
    pub disc_angle: f32,
    pub signal: Signal,
    pub track: Option<&'a Track>,
    pub lyrics: &'a Lyrics,
    pub queued: &'a [Row],
    pub queue_note: &'a str,
    pub recently_played: bool,
    pub overlay_opacity: f32,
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

fn bands(p: &mut Painter, f: &Frame, color: Color, strength: f32) {
    let (w, h) = (f.width, f.height);
    let bass_color = blend(color, [0.92, 0.68, 0.81], 0.44);
    let treble_color = blend(color, [0.45, 0.61, 0.96], 0.50);
    // Each half fades into the middle. Its width and opacity depend only on its own band.
    for (top, level, tint) in [
        (true, f.signal.bass, bass_color),
        (false, f.signal.treble, treble_color),
    ] {
        let y = if top { 0.0 } else { h };
        for i in 0..5 {
            let x = w * (i as f32 / 4.0);
            let width = w * 0.24;
            let height = h * (0.10 + level * 0.22);
            p.glow(x, y, width, height, tint, strength * (0.13 + level * 0.75));
        }
        let side_y = if top { h * 0.18 } else { h * 0.82 };
        p.glow(
            0.0,
            side_y,
            w * 0.092,
            h * 0.29,
            tint,
            strength * (0.12 + level * 0.65),
        );
        p.glow(
            w,
            side_y,
            w * 0.092,
            h * 0.29,
            tint,
            strength * (0.12 + level * 0.65),
        );
    }
}

fn timeline_backdrop(p: &mut Painter, f: &Frame, color: Color) {
    let (w, h) = (f.width, f.height);
    let t = f.motion;
    let offset = (t * 0.18).sin();
    p.image(
        Art::Glass,
        rect(
            -w * 0.07 + w * 0.028 * offset,
            -h * 0.075 + (t * 0.11).cos() * h * 0.025,
            w * 1.14,
            h * 1.15,
        ),
        0.96,
    );
    p.fill(rect(0.0, 0.0, w, h), [0.022, 0.014, 0.036], 0.40);
    p.glow(
        w * (0.26 + offset * 0.17),
        h * 0.14,
        w * 0.46,
        h * 0.50,
        WHITE,
        0.12,
    );
    p.glow(
        w * (0.68 - offset * 0.18),
        h * 0.80,
        w * 0.55,
        h * 0.45,
        color,
        0.16,
    );
    p.glow(w * 0.50, h * 0.50, w * 0.48, h * 0.52, INK, 0.50);
    bands(p, f, color, 0.22);
}

fn fit(p: &mut Painter, text: &str, font: Font, size: f32, max: f32) -> f32 {
    let width = p.width(text, font, size);
    size * (max / width.max(1.0)).min(1.0)
}

const SPECTRUM: [Color; 5] = [
    [0.32, 0.74, 1.00], // vivid sky cyan
    [0.25, 0.92, 0.56], // bright emerald green
    [0.98, 0.80, 0.24], // warm amber gold
    [0.99, 0.36, 0.50], // coral rose red
    [0.70, 0.44, 1.00], // electric violet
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

fn timeline(p: &mut Painter, f: &Frame, tl: &Timeline, color: Color) {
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
                -delta.min(1.8) * (h * 0.115)
            } else {
                (-delta).min(1.8) * (h * 0.155)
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
            let hue = blend(SPECTRUM[global_idx % SPECTRUM.len()], color, 0.08);
            nodes.push(Node {
                line_idx: li,
                word_idx: wi,
                text: &word.text,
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
        m * m * (3.0 - 2.0 * m)
    };

    let cursor_sx = sx(cursor_wx);
    let cursor_sy = cursor_wy;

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
                p.gradient_line(a_pt, b_pt, 6.2 * s, WHITE, alpha_a * 0.16, WHITE, alpha_b * 0.16);
                p.gradient_line(a_pt, b_pt, 2.8 * s, WHITE, alpha_a, WHITE, alpha_b);
            } else if idx > act_idx {
                p.gradient_line(a_pt, b_pt, 2.6 * s, a.color, alpha_a, b.color, alpha_b);
            } else {
                let mid = (cursor_sx, cursor_sy);
                let split_col = blend(a.color, b.color, tl.progress);
                if tl.progress > 0.005 {
                    p.gradient_line(a_pt, mid, 6.2 * s, WHITE, alpha_a * 0.18, WHITE, alpha_a * 0.22);
                    p.gradient_line(a_pt, mid, 2.8 * s, WHITE, alpha_a, WHITE, alpha_b.max(alpha_a));
                }
                if tl.progress < 0.995 {
                    p.gradient_line(mid, b_pt, 2.6 * s, split_col, alpha_a.max(alpha_b), b.color, alpha_b);
                }
            }
        } else {
            let (c1, c2) = bridge_controls(a_pt, b_pt);
            if idx < act_idx {
                p.bezier(a_pt, c1, c2, b_pt, 6.0 * s, WHITE, alpha_a * 0.15, WHITE, alpha_b * 0.15);
                p.bezier(a_pt, c1, c2, b_pt, 2.8 * s, WHITE, alpha_a, WHITE, alpha_b);
            } else if idx > act_idx {
                p.bezier(a_pt, c1, c2, b_pt, 2.6 * s, a.color, alpha_a, b.color, alpha_b);
            } else {
                let (left_seg, right_seg) = split_bezier(a_pt, c1, c2, b_pt, tl.progress);
                let split_col = blend(a.color, b.color, tl.progress);
                if tl.progress > 0.005 {
                    p.bezier(
                        left_seg[0], left_seg[1], left_seg[2], left_seg[3],
                        6.0 * s, WHITE, alpha_a * 0.16, WHITE, alpha_a * 0.20,
                    );
                    p.bezier(
                        left_seg[0], left_seg[1], left_seg[2], left_seg[3],
                        2.8 * s, WHITE, alpha_a, WHITE, alpha_a.max(alpha_b),
                    );
                }
                if tl.progress < 0.995 {
                    p.bezier(
                        right_seg[0], right_seg[1], right_seg[2], right_seg[3],
                        2.6 * s, split_col, alpha_a.max(alpha_b), b.color, alpha_b,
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
        if idx < act_idx || (idx == act_idx && tl.progress > 0.02) {
            p.glow(x, node.y, 11.0 * s, 11.0 * s, WHITE, 0.16 * fade);
            p.circle(x, node.y, 4.4 * s, WHITE, 0.94 * fade);
        } else if idx > act_idx {
            p.circle(x, node.y, 4.6 * s, INK, 0.96 * fade);
            p.ring(x, node.y, 4.6 * s, 2.0 * s, node.color, 0.95 * fade);
        }
    }

    // 3. Glowing playhead ring on active track position
    let cursor_fade = edge_alpha(cursor_sx);
    if cursor_fade > 0.01 {
        let pulse = 1.0 - tl.progress * 0.25;
        p.glow(cursor_sx, cursor_sy, 25.0 * s, 25.0 * s, WHITE, 0.45 * pulse * cursor_fade);
        p.circle(cursor_sx, cursor_sy, 6.8 * s, INK, 0.96 * cursor_fade);
        p.ring(cursor_sx, cursor_sy, 6.8 * s, 2.5 * s, WHITE, cursor_fade);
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
            (Font::Bold, 27.5 * s, 1.0, 0.72)
        } else if same_line && passed {
            (Font::Sans, 24.0 * s, 0.88, 0.58)
        } else if same_line {
            (Font::Sans, 24.0 * s, 0.56, 0.45)
        } else {
            (Font::Sans, 22.5 * s, 0.40, 0.34)
        };
        let label_y = node.y + 31.0 * s;
        let size = fit(p, node.text, font, target_size, w * 0.24);
        if active {
            p.glow(x, label_y, node.width * 0.65 + 16.0 * s, 22.0 * s, WHITE, 0.14 * fade);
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
        timeline_backdrop(p, f, color);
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
                    0.72 * f.overlay_opacity,
                );
            }
        } else if let Some(text) = f.lyrics.line_at(f.time) {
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
        }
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
            (f.width * 0.5, f.height * 0.52)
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
