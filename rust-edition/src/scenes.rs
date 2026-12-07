use crate::{
    capture::Signal,
    paint::{blend, rect, Art, Color, Font, Painter, INK, WHITE},
    playback::{Row, Track},
    timing::{Line, Lyrics},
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
    p.fill(rect(0.0, 0.0, w, h), [0.026, 0.015, 0.045], 0.34);
    p.glow(
        w * (0.26 + offset * 0.17),
        h * 0.14,
        w * 0.46,
        h * 0.50,
        WHITE,
        0.15,
    );
    p.glow(
        w * (0.68 - offset * 0.18),
        h * 0.80,
        w * 0.55,
        h * 0.45,
        color,
        0.18,
    );
    p.glow(w * 0.50, h * 0.49, w * 0.48, h * 0.55, INK, 0.54);
    bands(p, f, color, 0.23);
}

fn fit(p: &mut Painter, text: &str, font: Font, size: f32, max: f32) -> f32 {
    let width = p.width(text, font, size);
    size * (max / width.max(1.0)).min(1.0)
}

fn timeline(p: &mut Painter, f: &Frame, line: &Line, word: usize, phase: f32, color: Color) {
    let (w, h, s) = (f.width, f.height, f.scale());
    let y = h * 0.49;
    let scale = w * 0.155;
    let now = f.time;
    let start = word.saturating_sub(10);
    let end = (word + 16).min(line.words.len());
    let mut previous = None;
    let teal = blend(color, [0.20, 0.94, 0.80], 0.65);
    let rose = blend(color, [0.98, 0.48, 0.82], 0.48);
    // Advance by the same distance used to lay out the next node, even for a short word
    // or a long held note. This keeps the axis continuous at every timestamp.
    let distance = |i: usize, p: &mut Painter| {
        let pair = &line.words[i..=i + 1];
        let width = |p: &mut Painter, text: &str| p.width(text, Font::Sans, 25. * s).min(w * 0.21);
        let spacing = 0.5 * (width(p, &pair[0].text) + width(p, &pair[1].text)) + 20. * s;
        (((pair[1].start - pair[0].start) as f32) * scale).clamp(spacing, (0.30 * w).max(spacing))
    };
    let active_start = line.words[word].start;
    let playback_shift = if let Some(next) = line.words.get(word + 1) {
        let fraction =
            ((now - active_start) / (next.start - active_start).max(0.001)).clamp(0., 1.) as f32;
        fraction * distance(word, p)
    } else {
        ((now - active_start) as f32 * scale).min(scale * 0.72)
    };
    let mut x = w * 0.44 - playback_shift;
    let mut left = x;
    for i in (start..word).rev() {
        let gap = distance(i, p);
        left -= gap;
    }
    x = left;
    for i in start..end {
        let node_y = y + if i == 0 {
            34.0 * s
        } else {
            (i as f32 * 0.96).sin() * 18.0 * s
        };
        let tint = if i % 4 < 2 { rose } else { teal };
        if let Some((px, py)) = previous {
            p.line(
                px,
                py,
                x,
                node_y,
                3.0 * s,
                tint,
                if i <= word { 0.92 } else { 0.52 },
            );
        }
        let active = i == word;
        if active {
            p.glow(
                x,
                node_y,
                31.0 * s,
                31.0 * s,
                WHITE,
                0.55 + 0.36 * (1.0 - phase),
            );
        }
        p.circle(x, node_y, (if active { 7.5 } else { 4.7 }) * s, INK, 1.0);
        p.ring(
            x,
            node_y,
            (if active { 7.5 } else { 4.7 }) * s,
            (if active { 2.2 } else { 1.5 }) * s,
            if active { WHITE } else { tint },
            0.91,
        );
        let text = &line.words[i].text;
        let size = fit(
            p,
            text,
            if active { Font::Bold } else { Font::Sans },
            (if active { 30.0 } else { 25.0 }) * s,
            0.21 * w,
        );
        p.center(
            text,
            if active { Font::Bold } else { Font::Sans },
            size,
            x,
            node_y + 33.0 * s,
            WHITE,
            if active { 1.0 } else { 0.70 },
        );
        previous = Some((x, node_y));
        if i + 1 < line.words.len() {
            x += distance(i, p);
        }
        if x > 1.15 * w {
            break;
        }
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
        if let Some((line, word, phase)) = f.lyrics.display(f.time) {
            timeline(p, f, line, word, phase, color);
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
