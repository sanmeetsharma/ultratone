use crate::{
    capture::BINS,
    paint::{blend, Color, Font, Painter, INK, WHITE},
    scenes::{scene_backdrop, Frame},
    timing::Word,
};

#[derive(Clone, Copy)]
enum Side {
    Below,
    Above,
    Left,
    Right,
}

#[derive(Clone)]
struct SkyWord<'a> {
    line_idx: usize,
    word_idx: usize,
    word: &'a Word,
    estimated: bool,
}

struct Node<'a> {
    id: usize,
    x: f32,
    y: f32,
    text: &'a str,
    dot: bool,
    side: Side,
    born: f64,
    ended: Option<f64>,
    emph: f32,
    links: Vec<usize>,
}

#[derive(Default)]
struct SplitMix(u64);

impl SplitMix {
    fn from_parts(a: u64, b: usize, c: usize) -> Self {
        let mut x = a
            ^ ((b as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15))
            ^ ((c as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9));
        x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        Self(x ^ 0x94D0_49BB_1331_11EB)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1_u32 << 24) as f32)
    }

    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.f32()
    }
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
    h
}

fn ease_out(x: f32) -> f32 {
    let c = x.clamp(0.0, 1.0);
    1.0 - (1.0 - c).powi(3)
}

fn hi_color(color: Color) -> Color {
    let max = color[0].max(color[1]).max(color[2]).max(0.01);
    if max >= 0.85 {
        color
    } else {
        let boost = (0.88 / max).min(1.8);
        color.map(|c| (c * boost).clamp(0.0, 1.0))
    }
}

fn build_skies<'a>(f: &'a Frame<'a>) -> Vec<Vec<SkyWord<'a>>> {
    let lines = f.lyrics.timeline_lines();
    let mut skies: Vec<Vec<SkyWord<'a>>> = Vec::new();
    let mut prev_end: Option<f64> = None;
    let mut prev_line: Option<usize> = None;

    for (li, entry) in lines.iter().enumerate() {
        for (wi, word) in entry.line.words.iter().enumerate() {
            let gap_break = prev_line.is_some_and(|p| p != li)
                && prev_end.is_some_and(|end| word.start - end > 2.0);
            let need_new = skies.last().is_none_or(|sky| sky.len() >= 16) || gap_break;
            if need_new {
                skies.push(Vec::with_capacity(16));
            }
            skies.last_mut().unwrap().push(SkyWord {
                line_idx: li,
                word_idx: wi,
                word,
                estimated: entry.estimated,
            });
            prev_end = Some(word.end);
            prev_line = Some(li);
        }
    }
    skies
}

fn layout_sky<'a>(
    sky: &[SkyWord<'a>],
    visible: usize,
    base_id: usize,
    track_hash: u64,
    w: f32,
    h: f32,
    now: f64,
    frozen: bool,
) -> Vec<Node<'a>> {
    let count = visible.min(sky.len());
    let mut nodes: Vec<Node<'a>> = Vec::with_capacity(count);
    for (i, item) in sky.iter().take(count).enumerate() {
        let mut rng = SplitMix::from_parts(track_hash, item.line_idx * 1009, item.word_idx * 31);
        let prev = nodes.last();
        let (x0, x1, y0, y1) = if prev.is_some() {
            (w * 0.16, w * 0.84, h * 0.34, h * 0.73)
        } else {
            (w * 0.36, w * 0.64, h * 0.45, h * 0.62)
        };
        let mut best = ((x0 + x1) * 0.5, (y0 + y1) * 0.5);
        let mut best_score = -1.0_f32;
        for _ in 0..80 {
            let x = rng.range(x0, x1);
            let y = rng.range(y0, y1);
            let mut score = nodes
                .iter()
                .map(|n| (x - n.x).hypot(y - n.y))
                .reduce(f32::min)
                .unwrap_or(h);
            if let Some(p_node) = prev {
                let d = (x - p_node.x).hypot(y - p_node.y);
                if d < w * 0.08 || d > w * 0.30 {
                    score *= 0.25;
                }
            }
            if score > best_score {
                best = (x, y);
                best_score = score;
            }
        }
        let mut links = Vec::with_capacity(2);
        if let Some(p_node) = prev {
            links.push(p_node.id);
        }
        if nodes.len() >= 3 && rng.f32() < 0.4 {
            let mut near: Vec<(f32, usize)> = nodes[..nodes.len() - 1]
                .iter()
                .map(|n| ((n.x - best.0).hypot(n.y - best.1), n.id))
                .collect();
            near.sort_by(|a, b| a.0.total_cmp(&b.0));
            let choices = near.len().min(3);
            if choices > 0 {
                let pick = (rng.next_u64() as usize) % choices;
                links.push(near[pick].1);
            }
        }
        let emph = (((item.word.end - item.word.start) - 0.2) / 0.9).clamp(0.0, 1.0) as f32;
        let dot = emph < 0.15 && rng.f32() < 0.18;
        let pref = (rng.next_u64() % 4) as usize;
        let side_candidates = [
            Side::Below,
            Side::Above,
            Side::Left,
            Side::Right,
        ];
        let mut best_side = side_candidates[pref];
        let mut best_clear = -1.0_f32;
        for rot in 0..4 {
            let cand = side_candidates[(pref + rot) % 4];
            let (ox, oy) = match cand {
                Side::Below => (0.0, 34.0),
                Side::Above => (0.0, -34.0),
                Side::Left if best.0 > w * 0.24 => (-64.0, 0.0),
                Side::Right if best.0 < w * 0.76 => (64.0, 0.0),
                _ => continue,
            };
            let cx = best.0 + ox;
            let cy = best.1 + oy;
            let clear = nodes
                .iter()
                .map(|n| (cx - n.x).hypot((cy - n.y) * 1.4))
                .reduce(f32::min)
                .unwrap_or(h);
            if clear > best_clear {
                best_clear = clear;
                best_side = cand;
            }
        }
        let side = best_side;
        let next_in_sky = sky.get(i + 1);
        let next_start = next_in_sky.map(|nxt| nxt.word.start);
        let is_sentence_end = next_in_sky.is_none_or(|nxt| nxt.line_idx != item.line_idx);
        let ended = if frozen || i + 1 < count {
            Some(
                next_start
                    .unwrap_or(item.word.end + 0.35)
                    .min(item.word.end + 0.35),
            )
        } else if !is_sentence_end && now > item.word.end + 0.35 {
            Some(item.word.end + 0.35)
        } else {
            None
        };
        nodes.push(Node {
            id: base_id + i,
            x: best.0,
            y: best.1,
            text: &item.word.text,
            dot,
            side,
            born: item.word.start,
            ended,
            emph,
            links,
        });
    }
    nodes
}

fn node_drift(node: &Node<'_>, t: f32, lift: f32, k: f32) -> (f32, f32) {
    let fid = node.id as f32;
    (
        node.x + 2.4 * k * (t * 0.7 + fid * 1.3).sin(),
        node.y + 2.4 * k * (t * 0.6 + fid * 0.9).cos() + lift,
    )
}

fn word_anchor(
    node: &Node<'_>,
    px: f32,
    py: f32,
    r: f32,
    tw: f32,
    font_px: f32,
    k: f32,
    w: f32,
    h: f32,
) -> (f32, f32) {
    let gap = r + 9.0 * k;
    let raw_cx = match node.side {
        Side::Below | Side::Above => px,
        Side::Left => px - gap - tw * 0.5,
        Side::Right => px + gap + tw * 0.5,
    };
    let raw_cy = match node.side {
        Side::Below => py + gap + font_px * 0.52,
        Side::Above => py - gap - font_px * 0.52,
        Side::Left | Side::Right => py,
    };
    let half = tw * 0.5;
    let pad_x = 18.0 * k;
    let pad_y = font_px * 0.65 + 12.0 * k;
    (
        raw_cx.clamp(half + pad_x, (w - half - pad_x).max(half + pad_x)),
        raw_cy.clamp(pad_y, (h - pad_y).max(pad_y)),
    )
}

fn draw_border(p: &mut Painter, f: &Frame, hi: Color, pulse: f32) {
    let bass = (f.signal.bass + pulse * 0.25).clamp(0.0, 1.0);
    let span = 0.19 + 0.06 * bass;
    let rim = blend(hi, WHITE, 0.22 + 0.20 * bass);
    p.edge_arc(f.width, f.height, f.edge_phase, span, bass, rim);
}

fn draw_sky(
    p: &mut Painter,
    f: &Frame,
    nodes: &[Node<'_>],
    hi: Color,
    out: f32,
    frozen: bool,
    inst: f32,
) {
    if nodes.is_empty() {
        return;
    }
    let (w, h) = (f.width, f.height);
    let k = (h / 800.0).max(0.8);
    let cream = blend(hi, WHITE, 0.50);
    let ease_o = ease_out(out);
    let fade = 1.0 - ease_o;
    let lift = -ease_o * 22.0 * k;
    let defocus_out = ease_o * 0.45;
    let n = nodes.len();
    let bass = f.signal.bass.clamp(0.0, 1.0);
    let inst = if frozen { 0.0 } else { inst.clamp(0.0, 1.0) };

    let positions: Vec<(f32, f32)> = nodes
        .iter()
        .enumerate()
        .map(|(i, nd)| {
            let (mut x, mut y) = node_drift(nd, f.motion, lift, k);
            if inst > 0.01 {
                let bin = f.signal.bins[(i * 4) % BINS].clamp(0.0, 1.0);
                let amp = (5.0 + 16.0 * bass + 12.0 * bin) * k * inst;
                x += (f.motion * 1.6 + i as f32 * 1.1).sin() * amp * 0.45;
                y += (f.motion * 2.1 + i as f32 * 0.85).cos() * amp * 0.70;
            }
            (x, y)
        })
        .collect();
    let alphas: Vec<f32> = nodes
        .iter()
        .enumerate()
        .map(|(i, nd)| {
            if nd.ended.is_none() {
                1.0
            } else {
                let rank = (n - 1 - i) as f32;
                (0.78 - 0.10 * (rank - 1.0)).max(0.42)
            }
        })
        .collect();

    // 1. Growing & music-reactive bending constellation lines + steady flowing white stream
    let stream_cursor = if inst > 0.01 && n > 1 {
        Some((f.motion * 0.34).rem_euclid(1.0) * (n - 1) as f32)
    } else {
        None
    };
    for (i, nd) in nodes.iter().enumerate() {
        let (bx, by) = positions[i];
        let age = ((f.time - nd.born).max(0.0)) as f32;
        let g = ease_out(age / 0.55);
        for &lid in &nd.links {
            let Some(j) = nodes.iter().position(|other| other.id == lid) else {
                continue;
            };
            let (ax, ay) = positions[j];
            let end = (ax + (bx - ax) * g, ay + (by - ay) * g);
            let la = if nd.ended.is_none() {
                0.80
            } else {
                0.40 * alphas[i].min(alphas[j]) / 0.45
            };
            let line_alpha = (0.58 * la.min(0.80)) * fade;
            if inst > 0.01 && g > 0.90 {
                let dx = end.0 - ax;
                let dy = end.1 - ay;
                let len = dx.hypot(dy).max(1.0);
                let nx = -dy / len;
                let ny = dx / len;
                let bin = f.signal.bins[(i * 5 + j * 3) % BINS].clamp(0.0, 1.0);
                let bow = ((f.motion * 2.4 + i as f32 * 0.9).sin()
                    * (8.0 + 26.0 * bass + 16.0 * bin)
                    * k)
                    * inst;
                let c1 = (ax + dx * 0.33 + nx * bow, ay + dy * 0.33 + ny * bow);
                let c2 = (ax + dx * 0.67 - nx * bow * 0.65, ay + dy * 0.67 - ny * bow * 0.65);
                p.bezier(
                    (ax, ay),
                    c1,
                    c2,
                    end,
                    (6.5 + 8.5 * bass * inst) * k,
                    hi,
                    (line_alpha * (0.24 + 0.36 * bass * inst)).clamp(0.0, 0.85),
                    hi,
                    (line_alpha * (0.28 + 0.38 * bass * inst)).clamp(0.0, 0.85),
                );
                let pulse_j = stream_cursor
                    .map(|sc| (-(((j as f32 - sc).abs()) / 1.15).powi(2)).exp())
                    .unwrap_or(0.0);
                let pulse_i = stream_cursor
                    .map(|sc| (-(((i as f32 - sc).abs()) / 1.15).powi(2)).exp())
                    .unwrap_or(0.0);
                let al_j = ((0.36 + 0.60 * pulse_j) * inst * fade).clamp(0.0, 1.0);
                let al_i = ((0.36 + 0.60 * pulse_i) * inst * fade).clamp(0.0, 1.0);
                p.bezier(
                    (ax, ay),
                    c1,
                    c2,
                    end,
                    (2.0 + 1.4 * bass * inst + 0.6 * (pulse_j + pulse_i)) * k,
                    WHITE,
                    al_j,
                    WHITE,
                    al_i,
                );
            } else {
                p.gradient_line(
                    (ax, ay),
                    end,
                    3.4 * k,
                    hi,
                    line_alpha * 0.22,
                    hi,
                    line_alpha * 0.26,
                );
                p.gradient_line((ax, ay), end, 1.35 * k, hi, line_alpha, hi, line_alpha);
            }
        }
    }

    // 2. Stars, halos & typography
    for (i, nd) in nodes.iter().enumerate() {
        let is_cur = nd.ended.is_none();
        let age = ((f.time - nd.born).max(0.0)) as f32;
        let enter = ease_out(age / 0.50);
        let al = alphas[i] * enter * fade;
        if al <= 0.01 {
            continue;
        }
        let (px, py) = positions[i];
        let e = nd.emph;
        let settle = match nd.ended {
            Some(end_at) if !is_cur => ease_out(((f.time - end_at).max(0.0)) as f32 / 0.35),
            _ => 0.0,
        };
        let pop = 1.0 + 0.18 * (1.0 - (age / 0.50).clamp(0.0, 1.0)).powi(2);

        let font_cur = h * (0.034 + 0.050 * e);
        let font_set = h * (0.020 + 0.022 * e);
        let font_px = (font_cur + (font_set - font_cur) * settle).max(11.0 * k);

        let r_cur = (10.0 + 12.0 * e) * k;
        let r_set = (6.0 + 6.0 * e) * k;
        let r = r_cur + (r_set - r_cur) * settle;
        let col = if is_cur { cream } else { hi };
        let twinkle = 0.85 + 0.15 * (f.motion * 3.0 + i as f32 * 1.7).sin();

        let glare = if is_cur && !frozen {
            if age < 0.15 {
                ease_out(age / 0.15)
            } else if age < 0.62 {
                let ret = ((age - 0.15) / 0.47).clamp(0.0, 1.0);
                1.0 - (ret * ret * (3.0 - 2.0 * ret))
            } else {
                0.0
            }
        } else {
            0.0
        };

        if is_cur {
            let glare_al = alphas[i] * ease_out(age / 0.08) * fade;
            let rr = r + (7.5 + 1.4 * glare) * k;
            if glare > 0.01 {
                let arm_x = r * (1.2 + 5.0 * glare);
                let arm_y = r * (1.2 + 3.4 * glare);
                p.glow(
                    px,
                    py,
                    arm_x * 0.96,
                    (12.0 + 14.0 * glare) * k,
                    hi,
                    0.36 * glare * glare_al,
                );
                p.glow(
                    px,
                    py,
                    (12.0 + 14.0 * glare) * k,
                    arm_y * 0.96,
                    hi,
                    0.32 * glare * glare_al,
                );
                p.glow(
                    px,
                    py,
                    r * (1.6 + 2.5 * glare),
                    r * (1.6 + 2.5 * glare),
                    WHITE,
                    0.66 * glare * glare_al,
                );
                let ray_col = blend(col, WHITE, 0.78);
                let outer_w = r * (0.42 + 0.34 * glare);
                let inner_w = r * (0.24 + 0.18 * glare);
                p.star_scaled(px, py, arm_x, outer_w, hi, 0.52 * glare * glare_al);
                p.star_scaled(px, py, outer_w, arm_y, hi, 0.48 * glare * glare_al);
                p.star_scaled(px, py, arm_x * 0.94, inner_w, ray_col, 0.94 * glare * glare_al);
                p.star_scaled(px, py, inner_w, arm_y * 0.94, ray_col, 0.90 * glare * glare_al);
            } else {
                p.glow(px, py, 34.0 * k, 34.0 * k, hi, 0.24 * al);
            }
            p.ring(px, py, rr, 1.6 * k, col, 0.90 * glare_al.max(al));
        }

        if nd.dot && !is_cur {
            p.circle(px, py, r * 0.5 * pop, col, al * twinkle);
        } else {
            let star_al = if is_cur { alphas[i] * ease_out(age / 0.10) * fade } else { al };
            let star_r = if is_cur { r * (1.0 + 0.14 * glare) } else { r * pop };
            p.star(px, py, star_r, col, star_al * twinkle);
        }

        let font = if is_cur { Font::Bold } else { Font::Sans };
        let scaled_font = font_px * (1.0 + (pop - 1.0) * 0.6);
        let max_w = w * 0.34;
        let raw_w = p.width(nd.text, font, scaled_font);
        let fitted = scaled_font * (max_w / raw_w.max(1.0)).min(1.0);
        let tw = p.width(nd.text, font, fitted);
        let (cx, cy) = word_anchor(nd, px, py, r, tw, fitted, k, w, h);

        let halo = if is_cur && !frozen {
            0.35 + (1.0 - enter) * 0.45 + defocus_out
        } else {
            (1.0 - enter) * 0.35 + defocus_out * 0.5
        };
        if halo > 0.05 {
            p.glow(cx, cy, tw * 0.65 + 22.0 * k, fitted * 0.95, hi, 0.32 * al * halo.min(1.0));
        }
        p.center(
            nd.text,
            font,
            fitted,
            cx + 1.1 * k,
            cy + 1.8 * k,
            INK,
            0.72 * al,
        );
        p.center(nd.text, font, fitted, cx, cy, col, al);
    }
}

pub fn draw(p: &mut Painter, f: &Frame, color: Color) {
    let (w, h) = (f.width, f.height);
    let hi = hi_color(color);
    let skies = build_skies(f);
    let track_hash = f
        .track
        .map_or(0x5555_1234, |t| hash_bytes(t.id.as_bytes()));

    let active_sky_idx = skies.iter().rposition(|sky| {
        sky.first().is_some_and(|first| first.word.start <= f.time)
    });

    let mut active_nodes = Vec::new();
    let mut ghost_nodes = Vec::new();
    let mut ghost_out = 0.0_f32;
    let mut any_estimated = false;
    let mut pulse = 0.0_f32;
    let mut instrumental_hold = 0.0_f32;

    if let Some(si) = active_sky_idx {
        let sky = &skies[si];
        let visible = sky.partition_point(|w_item| w_item.word.start <= f.time);
        let base_id: usize = skies[..si].iter().map(Vec::len).sum();
        any_estimated = sky.iter().take(visible).any(|item| item.estimated);
        active_nodes = layout_sky(sky, visible, base_id, track_hash, w, h, f.time, false);

        if let Some(last_item) = visible.checked_sub(1).and_then(|i| sky.get(i)) {
            let age = (f.time - last_item.word.start).max(0.0) as f32;
            pulse = (1.0 - age / 0.65).clamp(0.0, 1.0).powi(2);
            let silence = (f.time - last_item.word.end).max(0.0) as f32;
            let ramp_in = ((silence - 1.2) / 1.2).clamp(0.0, 1.0);
            let ramp_out = skies
                .get(si + 1)
                .and_then(|nxt| nxt.first())
                .map_or(1.0, |w| ((w.word.start - f.time) / 0.6).clamp(0.0, 1.0) as f32);
            instrumental_hold = ramp_in * ramp_out;
        }

        if si > 0 {
            let since_switch = (f.time - sky[0].word.start).max(0.0) as f32;
            if since_switch < 1.0 {
                ghost_out = (since_switch / 0.90).clamp(0.0, 1.0);
                let prev_sky = &skies[si - 1];
                let prev_base: usize = skies[..(si - 1)].iter().map(Vec::len).sum();
                ghost_nodes = layout_sky(
                    prev_sky,
                    prev_sky.len(),
                    prev_base,
                    track_hash,
                    w,
                    h,
                    f.time,
                    true,
                );
            }
        }
    }

    scene_backdrop(p, f, color, &[], true);
    draw_border(p, f, hi, pulse);
    if !ghost_nodes.is_empty() {
        draw_sky(p, f, &ghost_nodes, hi, ghost_out, true, 0.0);
    }
    if active_nodes.is_empty() {
        if f.track.is_some() {
            let intro_alpha = skies
                .first()
                .and_then(|s| s.first())
                .map_or(1.0, |first| {
                    ((first.word.start - f.time - 0.25) / 0.85).clamp(0.0, 1.0) as f32
                });
            if intro_alpha > 0.01 {
                draw_instrumental_sky(p, f, track_hash, hi, intro_alpha);
            }
        }
    } else {
        draw_sky(p, f, &active_nodes, hi, 0.0, false, instrumental_hold);
    }

    if any_estimated && f.overlay_opacity > 0.0 {
        p.center(
            "Estimated word timing",
            Font::Sans,
            11.5 * f.scale(),
            w * 0.5,
            h * 0.14,
            WHITE,
            0.72 * f.overlay_opacity,
        );
    }
}

fn draw_instrumental_sky(
    p: &mut Painter,
    f: &Frame,
    track_hash: u64,
    hi: Color,
    alpha: f32,
) {
    const STARS: usize = 13;
    let (w, h) = (f.width, f.height);
    let k = (h / 800.0).max(0.8);
    let bass = f.signal.bass.clamp(0.0, 1.0);
    let energy = (0.62 * bass + 0.25 * f.signal.activity + 0.13 * f.signal.treble).clamp(0.0, 1.0);
    let cream = blend(hi, WHITE, 0.55);

    let mut pts = [(0.0_f32, 0.0_f32); STARS];
    for (i, pt) in pts.iter_mut().enumerate() {
        let mut rng = SplitMix::from_parts(track_hash, i + 101, 17);
        let u = i as f32 / (STARS - 1) as f32;
        let base_x = w * (0.14 + u * 0.72 + rng.range(-0.025, 0.025));
        let arc_y = (u * std::f32::consts::PI).sin() * 0.08 * h;
        let base_y = h * (0.53 + rng.range(-0.14, 0.14)) - arc_y;
        let bin = f.signal.bins[(i * 5) % BINS].clamp(0.0, 1.0);
        let lift = bin * (18.0 + 34.0 * bass) * k * (if i % 2 == 0 { -1.0 } else { 1.0 });
        let sway_x = (f.motion * 0.85 + i as f32 * 1.1).sin() * (4.0 + 8.0 * energy) * k;
        let sway_y = (f.motion * 1.45 + i as f32 * 0.7).cos() * (5.0 + 14.0 * bass) * k + lift;
        *pt = (base_x + sway_x, base_y + sway_y);
    }

    let head = (f.motion * 0.34).rem_euclid(1.0) * (STARS - 1) as f32;
    let edges: Vec<(usize, usize)> = (0..STARS - 1)
        .map(|i| (i, i + 1))
        .chain([(1, 4), (4, 8), (6, 10)])
        .collect();

    for &(a_idx, b_idx) in &edges {
        let a = pts[a_idx];
        let b = pts[b_idx];
        let dx = b.0 - a.0;
        let dy = b.1 - a.1;
        let len = dx.hypot(dy).max(1.0);
        let nx = -dy / len;
        let ny = dx / len;
        let bin = f.signal.bins[(a_idx * 4 + 3) % BINS].clamp(0.0, 1.0);
        let bow = (f.motion * 2.1 + a_idx as f32 * 0.8).sin()
            * (8.0 + 28.0 * bass + 16.0 * bin)
            * k;
        let c1 = (a.0 + dx * 0.34 + nx * bow, a.1 + dy * 0.34 + ny * bow);
        let c2 = (a.0 + dx * 0.66 - nx * bow * 0.6, a.1 + dy * 0.66 - ny * bow * 0.6);

        let pulse_a = (-(((a_idx as f32 - head).abs()) / 1.1).powi(2)).exp();
        let pulse_b = (-(((b_idx as f32 - head).abs()) / 1.1).powi(2)).exp();
        let chain_link = b_idx == a_idx + 1;

        p.bezier(
            a,
            c1,
            c2,
            b,
            (8.0 + 10.0 * bass) * k,
            hi,
            (0.18 + 0.32 * bass) * alpha,
            hi,
            (0.18 + 0.32 * bass) * alpha,
        );
        let stream_base = if chain_link { 0.42 } else { 0.22 };
        p.bezier(
            a,
            c1,
            c2,
            b,
            (1.9 + 1.3 * bass + 1.1 * 0.5 * (pulse_a + pulse_b)) * k,
            WHITE,
            (stream_base + 0.56 * pulse_a) * alpha,
            WHITE,
            (stream_base + 0.56 * pulse_b) * alpha,
        );
    }

    for (i, &(px, py)) in pts.iter().enumerate() {
        let bin = f.signal.bins[(i * 5) % BINS].clamp(0.0, 1.0);
        let pulse = (-(((i as f32 - head).abs()) / 0.85).powi(2)).exp();
        let r = (6.0 + 6.5 * bin + 5.0 * bass + 4.5 * pulse) * k;
        let star_al = ((0.55 + 0.30 * bin + 0.15 * pulse) * alpha).clamp(0.0, 1.0);
        if pulse > 0.15 || bass > 0.55 {
            let glare = (pulse * 0.75 + bass * 0.45).clamp(0.0, 1.0);
            let arm = r * (1.4 + 2.8 * glare);
            p.star_scaled(px, py, arm, r * 0.32, WHITE, 0.55 * glare * alpha);
            p.star_scaled(px, py, r * 0.32, arm * 0.85, WHITE, 0.52 * glare * alpha);
        }
        p.glow(
            px,
            py,
            r * (2.6 + 1.8 * bass),
            r * (2.6 + 1.8 * bass),
            hi,
            (0.24 + 0.34 * bass + 0.18 * pulse) * alpha,
        );
        p.star(px, py, r, if pulse > 0.35 { WHITE } else { cream }, star_al);
    }
}
