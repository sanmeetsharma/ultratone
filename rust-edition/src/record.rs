use crate::{
    capture::BINS,
    paint::{blend, rect, Art, Color, Font, Painter, Rect, WHITE},
    scenes::Frame,
    timing::Line,
};
use std::{f32::consts::TAU, hash::{BuildHasher, RandomState}, sync::OnceLock};

const DARK: Color = [0.020, 0.023, 0.034];
const RAYS: usize = 144;
const SENSITIVITY: f32 = 0.85;
pub(crate) const VISIBLE_QUEUE_ROWS: usize = 4;

fn bass_bump(bass: f32) -> f32 {
    const THRESHOLD: f32 = 0.36;
    SENSITIVITY * ((bass - THRESHOLD) / (1.0 - THRESHOLD)).clamp(0.0, 1.0)
}

pub fn backdrop(p: &mut Painter, f: &Frame, color: Color) {
    let (w, h, s) = (f.width, f.height, f.scale());
    let area = rect(0., 0., w, h);
    if f.wallpaper == crate::wallpaper::Wallpaper::LiquidGlass {
        let splashes = f
            .lyrics
            .record_at(f.time)
            .map_or(Vec::new(), |rec| {
                let age = (f.time - rec.line.words[rec.word].start).max(0.0) as f32;
                vec![crate::scenes::ClaritySplash {
                    x: w * 0.199,
                    y: h * 0.30,
                    radius: 175.0 * s,
                    clarity: 0.84 * rec.fade,
                    ripple: (1.0 - age / 0.78).clamp(0.0, 1.0) * rec.fade,
                    tint: color,
                }]
            });
        crate::scenes::liquid_glass_backdrop(p, f, color, &splashes, false);
    } else if p.wallpaper(area, f.motion, f.wallpaper, f.wallpaper_frame, f.custom_image)
        .is_ok()
    {
        p.fill(area, DARK, 0.23);
        p.glow(w * 0.20, h * 0.34, w * 0.31, h * 0.32, DARK, 0.74);
    } else {
        p.glow(w * 0.64, h * 0.36, w * 0.73, h * 0.83, color, 0.14);
    }
    let bump = bass_bump(f.signal.bass);
    if bump > 0.0 {
        let rim = blend(color, WHITE, 0.62);
        p.perimeter(w, h, rim, 0.95 * bump);
    }
}

pub fn draw(p: &mut Painter, f: &Frame, color: Color) {
    let (w, h, s) = (f.width, f.height, f.scale());
    let (x, y) = (w * 0.51, h * 0.475);
    let radius = (h * 0.157).min(w * 0.12);
    let light = blend(color, WHITE, 0.68);
    let activity = SENSITIVITY * f.signal.activity;
    let bass = bass_bump(f.signal.bass);
    let treble = SENSITIVITY * f.signal.treble;
    let punch = bass.powf(0.82);
    let r = radius * (1.0 + punch * 0.20);
    p.glow(
        x,
        y,
        radius * 2.5,
        radius * 2.5,
        color,
        0.32 + activity * 0.33,
    );
    p.glow(
        x,
        y,
        radius * 1.7,
        radius * 1.7,
        light,
        0.32 + activity * 0.20 + punch * 0.18,
    );

    static DIRECTIONS: OnceLock<[(f32, f32, f32); RAYS]> = OnceLock::new();
    let dirs = DIRECTIONS.get_or_init(|| {
        std::array::from_fn(|i| {
            let turn = i as f32 / RAYS as f32;
            let (sin, cos) = (turn * TAU - 0.48).sin_cos();
            // Spread bass through the top and the upper mids down the sides. The
            // second half samples a wider frequency range for a continuous arc.
            let phase = if turn < 0.5 {
                turn * 2.
            } else {
                (1. - turn) * 2.
            };
            let warp = 0.19 * (turn * TAU).sin();
            (cos, sin, (phase + warp).clamp(0.0, 1.0) * (BINS - 1) as f32)
        })
    });
    let bands = &f.signal.bins;
    let envelope: [f32; BINS] = std::array::from_fn(|i| {
        (bands[i.saturating_sub(2)]
            + 2.0 * bands[i.saturating_sub(1)]
            + 4.0 * bands[i]
            + 2.0 * bands[(i + 1).min(BINS - 1)]
            + bands[(i + 2).min(BINS - 1)])
            * 0.10
    });
    let rays = dirs.map(|(cos, sin, band)| {
        let i = band as usize;
        let amount = envelope[i] + (envelope[(i + 1).min(BINS - 1)] - envelope[i]) * band.fract();
        let length = radius * (0.023 + 0.72 * SENSITIVITY * amount.powf(1.2));
        (cos, sin, length)
    });
    p.spectrum(x, y, &rays, r + r * 0.033, (2.05 * s).max(1.0), light, 0.95);
    disc(p, x, y, r, f.disc_angle, color);
    p.circle(x, y, r - 1., light, punch * 0.15 + treble * 0.052);
    p.ring(
        x,
        y,
        r - (2.2 * s).max(1.),
        (1.1 * s).max(1.),
        light,
        0.54 * treble,
    );
    let queue_opacity = if f.always_show_queue {
        1.0
    } else {
        f.overlay_opacity
    };
    p.opacity_group(
        rect(0., h - 290. * s, 440. * s, 290. * s),
        queue_opacity,
        |p| queue(p, f, color),
    );
}

fn disc(p: &Painter, x: f32, y: f32, r: f32, angle: f32, color: Color) {
    p.circle(x, y, r, DARK, 1.);
    if p.has_art() {
        p.disc(x, y, r, angle);
    } else {
        for groove in [0.37, 0.53, 0.65, 0.73, 0.82, 0.90] {
            p.ring(x, y, r * groove, 1., color, 0.25);
        }
        p.circle(x, y, r * 0.24, color, 0.56);
        p.circle(x, y, r * 0.05, DARK, 1.);
    }
    p.ring(
        x,
        y,
        r,
        (r * 0.011).max(0.9),
        blend(color, WHITE, 0.65),
        0.76,
    );
}

fn queue_scale(w: f32, h: f32) -> f32 {
    (w / 1400.0).min(h / 865.0)
}

fn queue_origin(w: f32, h: f32) -> (f32, f32) {
    let s = queue_scale(w, h);
    (12. * s, h - 242. * s)
}

fn queue_disc(w: f32, h: f32) -> (f32, f32, f32) {
    let s = queue_scale(w, h);
    let (x, y) = queue_origin(w, h);
    let r = 91. * s;
    (x + 62. * s, y + 123. * s, r)
}

pub fn disc_hit(w: f32, h: f32, px: f32, py: f32) -> bool {
    let (x, y, r) = queue_disc(w, h);
    r > 0. && (px - x).powi(2) + (py - y).powi(2) <= r * r
}

pub fn playback_buttons(w: f32, h: f32) -> [Rect; 2] {
    let s = queue_scale(w, h);
    let (x, y) = queue_origin(w, h);
    std::array::from_fn(|i| {
        rect(
            x + (168. + 30. * i as f32) * s,
            y + 3. * s,
            26. * s,
            22. * s,
        )
    })
}

fn queue(p: &mut Painter, f: &Frame, color: Color) {
    let s = f.scale();
    let (x, y) = queue_origin(f.width, f.height);
    let ink = blend(color, WHITE, 0.65);
    p.glow(x + 153. * s, y + 116. * s, 269. * s, 159. * s, DARK, 0.97);
    let (cx, cy, radius) = queue_disc(f.width, f.height);
    p.glow(cx, cy, radius * 1.52, radius * 1.52, color, 0.39);
    disc(p, cx, cy, radius, f.disc_angle, color);
    if p.has_art() {
        let shine = blend(ink, WHITE, 0.45);
        for i in 0..24 {
            let groove = radius * (0.42 + i as f32 * 0.0235);
            let glint = (i as f32 * 0.52 - f.disc_angle * 8.0)
                .cos()
                .max(0.0)
                .powi(4);
            p.ring(cx, cy, groove, 0.62 * s, DARK, 0.43);
            p.ring(
                cx,
                cy,
                groove + 0.57 * s,
                0.52 * s,
                shine,
                0.10 + 0.22 * glint,
            );
        }
        p.circle(cx, cy, 2.2 * s, DARK, 0.96);
        p.ring(cx, cy, 2.35 * s, 0.65 * s, shine, 0.58);
    }

    let left = x + 168. * s;
    let cap = 171. * s;
    let (title, artist) = f.track.map_or(("Waiting for playback", ""), |t| {
        (t.row.title.as_str(), t.row.artist.as_str())
    });
    let cover = rect(left, y + 37. * s, 31. * s, 31. * s);
    if p.has_art() {
        p.image(Art::Still, cover, 1.);
    }
    p.text(
        "NOW PLAYING",
        Font::Mono,
        8.5 * s,
        left + 39. * s,
        y + 34. * s,
        ink,
        0.92,
    );
    p.ellipsized(
        title,
        Font::Bold,
        15. * s,
        left + 39. * s,
        y + 50. * s,
        cap - 12. * s,
        WHITE,
        1.,
    );
    p.ellipsized(
        artist,
        Font::Sans,
        11. * s,
        left + 39. * s,
        y + 65. * s,
        cap - 12. * s,
        WHITE,
        0.69,
    );
    if f.recently_played {
        p.text(
            "RECENTLY PLAYED",
            Font::Mono,
            8.5 * s,
            left,
            y + 83. * s,
            ink,
            0.82,
        );
    }
    if f.queued.is_empty() {
        p.capped(
            f.queue_note,
            Font::Sans,
            11. * s,
            left,
            y + 96. * s,
            190. * s,
            WHITE,
            0.66,
        );
    } else {
        let row_start = if f.recently_played { 96.0 } else { 88.0 };
        for (i, row) in f.queued.iter().take(VISIBLE_QUEUE_ROWS).enumerate() {
            let row_y = y + (row_start + i as f32 * 32.) * s;
            let cover = rect(left, row_y, 25. * s, 25. * s);
            let image = f
                .thumbnails
                .iter()
                .chain(f.queue_thumbnails)
                .find(|thumb| thumb.row == *row);
            if !image.is_some_and(|thumb| p.thumbnail(&thumb.image, cover)) {
                p.rounded(cover, 3. * s, ink, 0.14);
                p.ring(
                    left + 12.5 * s,
                    row_y + 12.5 * s,
                    5.2 * s,
                    1.0 * s,
                    ink,
                    0.65,
                );
                p.circle(left + 12.5 * s, row_y + 12.5 * s, 1.45 * s, ink, 0.9);
            }
            p.ellipsized(
                &row.title,
                Font::Bold,
                12. * s,
                left + 32. * s,
                row_y + 6. * s,
                cap,
                WHITE,
                0.94,
            );
            p.ellipsized(
                &row.artist,
                Font::Sans,
                9.7 * s,
                left + 32. * s,
                row_y + 18.3 * s,
                cap,
                WHITE,
                0.65,
            );
        }
    }
    transport(p, f, ink);
}

fn transport(p: &Painter, f: &Frame, ink: Color) {
    let s = f.scale();
    for (i, button) in playback_buttons(f.width, f.height).into_iter().enumerate() {
        p.rounded(button, 4. * s, DARK, 0.68);
        p.outline(button, 4. * s, ink, 0.34);
        let x = (button.left + button.right) * 0.5;
        let y = (button.top + button.bottom) * 0.5;
        let d = if i == 0 { -s } else { s };
        p.line(x - 2.8 * d, y - 4. * s, x + 2.8 * d, y, 1.5 * s, WHITE, 0.9);
        p.line(x + 2.8 * d, y, x - 2.8 * d, y + 4. * s, 1.5 * s, WHITE, 0.9);
        p.line(
            x + 5. * d,
            y - 4. * s,
            x + 5. * d,
            y + 4. * s,
            1.4 * s,
            WHITE,
            0.85,
        );
    }
}

fn word_style(roll: u64) -> (Font, bool) {
    match roll % 10 {
        7 | 8 => (Font::Heavy, true),
        9 => (Font::LightItalic, false),
        _ => (Font::Heavy, false),
    }
}

fn words(
    p: &mut Painter,
    f: &Frame,
    line: &Line,
    active: usize,
    phase: f32,
    fade: f32,
    color: Color,
) {
    let s = f.scale();
    let width = f.width * 0.29;
    let center = f.width * 0.199;
    let mut rows = vec![(0.0, 0.0_f32, Vec::new())];
    let gap = 8. * s;
    let seed = line
        .words
        .iter()
        .flat_map(|word| word.text.bytes())
        .fold(0_u32, |hash, byte| {
            hash.wrapping_mul(31).wrapping_add(u32::from(byte))
        });
    let accent = (line.words.len() >= 3 && seed % 3 == 0)
        .then(|| 1 + seed as usize % (line.words.len() - 2));
    static STYLE_RANDOM: OnceLock<RandomState> = OnceLock::new();
    let styles = STYLE_RANDOM.get_or_init(RandomState::new);
    let track = f.track.map(|track| track.id.as_str());
    let start = line.words.first().map(|word| word.start.to_bits());
    for (index, word) in line.words.iter().enumerate() {
        let label = word.text.to_uppercase();
        let (font, outline) = word_style(styles.hash_one((track, start, seed, index)));
        let base = match label.chars().count() {
            0..=2 => 28.,
            3 => 37.,
            _ => 49.,
        } * s;
        let (base, limit) = if accent == Some(index) {
            ((base * 1.52).max(66.0 * s), width * 0.72)
        } else {
            (base, width)
        };
        let size = base * (limit / p.width(&label, font, base).max(1.)).min(1.);
        let advance = p.width(&label, font, size);
        let row = rows.last().unwrap();
        if !row.2.is_empty() && row.0 + gap + advance > width {
            rows.push((0.0, 0.0, Vec::new()));
        }
        let row = rows.last_mut().unwrap();
        if !row.2.is_empty() {
            row.0 += gap;
        }
        row.2.push((label, font, size, row.0, outline));
        row.0 += advance;
        row.1 = row.1.max(size);
    }
    let mut cursor = 0;
    let mut page = 0;
    for (row, (_, _, words)) in rows.iter().enumerate() {
        if cursor + words.len() > active {
            page = row / 3;
            break;
        }
        cursor += words.len();
    }
    cursor = rows
        .iter()
        .take(page * 3)
        .map(|(_, _, words)| words.len())
        .sum();
    let mut top = f.height * 0.297 - 25.0 * s;
    let layer_area = rect(
        (center - width * 0.75).max(0.0),
        (f.height * 0.297 - 95.0 * s).max(0.0),
        width * 1.50,
        f.height * 0.48,
    );
    p.opacity_group(layer_area, fade, |p| {
        for (width, height, words) in rows.iter().skip(page * 3).take(3) {
            // The visible words grow into their final positions without recentering the line.
            let y = top + height * 0.50;
            for (label, font, size, x, outline) in words {
                if cursor > active {
                    return;
                }
                let is_active = cursor == active;
                let t = if is_active {
                    (phase * 4.5).clamp(0.0, 1.0)
                } else {
                    1.
                };
                let settle = 1. - (1. - t).powi(3);
                let x = center - width * 0.5 + x;
                let y = y + (1. - settle) * 5. * s;
                let ink = blend(WHITE, color, if is_active { 0.18 } else { 0.05 });
                let alpha = 0.48 + settle * 0.52;
                if *outline {
                    p.outlined_word(label, *font, *size, x, y, ink, alpha);
                } else {
                    p.text(label, *font, *size, x + s, y + 2. * s, DARK, 0.72 * settle);
                    p.text(label, *font, *size, x, y, ink, alpha);
                }
                cursor += 1;
            }
            top += height + 7.0 * s;
        }
    });
}

pub fn lyrics(p: &mut Painter, f: &Frame, color: Color) {
    let Some(rec) = f.lyrics.record_at(f.time) else {
        return;
    };
    words(p, f, rec.line, rec.word, rec.phase, rec.fade, color);
    if rec.estimated && f.overlay_opacity > 0.0 {
        p.center(
            "Estimated word timing",
            Font::Sans,
            11. * f.scale(),
            f.width * 0.199,
            f.height * 0.242,
            WHITE,
            0.75 * f.overlay_opacity * rec.fade,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_style_distribution_matches_7_2_1_odds() {
        let mut counts = [0; 3];
        for roll in 0..10_u64 {
            match word_style(roll) {
                (Font::Heavy, false) => counts[0] += 1,
                (Font::Heavy, true) => counts[1] += 1,
                (Font::LightItalic, false) => counts[2] += 1,
                _ => unreachable!("unexpected style combination"),
            }
        }
        assert_eq!(counts, [7, 2, 1]);
    }
}
