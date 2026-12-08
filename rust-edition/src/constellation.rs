use crate::{
    paint::{blend, Color, Font, Painter, INK, WHITE},
    scenes::{liquid_glass_backdrop, ClaritySplash, Frame},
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

fn analog(color: Color, warm: bool) -> Color {
    if warm {
        blend(color, [1.0, 0.72, 0.56], 0.34)
    } else {
        blend(color, [0.58, 0.78, 1.0], 0.36)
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
        let next_start = sky.get(i + 1).map(|nxt| nxt.word.start);
        let ended = if frozen || i + 1 < count {
            Some(
                next_start
                    .unwrap_or(item.word.end + 0.35)
                    .min(item.word.end + 0.35),
            )
        } else if now > item.word.end + 0.35 {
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
    let (w, h) = (f.width, f.height);
    let k = (h / 1080.0).clamp(0.75, 2.0);
    let t = f.motion;
    let rim = blend(hi, WHITE, 0.42 + 0.25 * pulse);
    p.perimeter(w, h, rim, 0.18 + 0.22 * pulse);
    p.outline(
        crate::paint::rect(2.5 * k, 2.5 * k, w - 5.0 * k, h - 5.0 * k),
        w.min(h) * 0.028,
        rim,
        0.58 + 0.26 * pulse,
    );

    // Three slowly drifting analog light patches along the frame perimeter
    let warm = analog(hi, true);
    let cool = analog(hi, false);
    for (speed, phase, amp, lobe_col) in [
        (0.28_f32, 0.0_f32, 0.20_f32, rim),
        (-0.19, 0.37, 0.16, warm),
        (0.13, 0.68, 0.14, cool),
    ] {
        let u = (phase + t * speed * 0.15).rem_euclid(1.0);
        let (lx, ly) = if u < 0.25 {
            (w * (u / 0.25), 0.0)
        } else if u < 0.50 {
            (w, h * ((u - 0.25) / 0.25))
        } else if u < 0.75 {
            (w * (1.0 - (u - 0.50) / 0.25), h)
        } else {
            (0.0, h * (1.0 - (u - 0.75) / 0.25))
        };
        p.glow(lx, ly, w * 0.26, h * 0.22, lobe_col, amp * (1.0 + 0.5 * pulse));
    }
}

fn draw_sky(
    p: &mut Painter,
    f: &Frame,
    nodes: &[Node<'_>],
    hi: Color,
    out: f32,
    frozen: bool,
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

    let positions: Vec<(f32, f32)> = nodes
        .iter()
        .map(|nd| node_drift(nd, f.motion, lift, k))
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

    // 1. Growing connecting constellation lines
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

        if is_cur {
            p.glow(px, py, 56.0 * k, 56.0 * k, hi, 0.39 * al);
        }

        if nd.dot && !is_cur {
            p.circle(px, py, r * 0.5 * pop, col, al * twinkle);
        } else {
            p.star(px, py, r * pop, col, al * twinkle);
        }
        if is_cur {
            let rr = r + (7.0 + 1.5 * (f.motion * 4.0).sin()) * k;
            p.ring(px, py, rr * pop, 1.6 * k, col, 0.90 * al);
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
    let k = (h / 800.0).max(0.8);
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
    let mut splashes = Vec::new();

    if let Some(si) = active_sky_idx {
        let sky = &skies[si];
        let visible = sky.partition_point(|w_item| w_item.word.start <= f.time);
        let base_id: usize = skies[..si].iter().map(Vec::len).sum();
        any_estimated = sky.iter().take(visible).any(|item| item.estimated);
        active_nodes = layout_sky(sky, visible, base_id, track_hash, w, h, f.time, false);

        if let Some(last_nd) = active_nodes.last() {
            let age = (f.time - last_nd.born).max(0.0) as f32;
            pulse = (1.0 - age / 0.65).clamp(0.0, 1.0).powi(2);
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

        for nd in active_nodes.iter().rev().take(4) {
            let age = (f.time - nd.born).max(0.0) as f32;
            if nd.ended.is_some() && age > 1.25 {
                continue;
            }
            let clarity = if nd.ended.is_none() {
                0.88
            } else {
                0.84 * (1.0 - age / 1.25).clamp(0.0, 1.0)
            };
            let (px, py) = node_drift(nd, f.motion, 0.0, k);
            let font_px = h * (0.034 + 0.046 * nd.emph);
            let tw = p.width(nd.text, Font::Bold, font_px).min(w * 0.34);
            let (cx, cy) = word_anchor(nd, px, py, 10.0 * k, tw, font_px, k, w, h);
            let sx = px * 0.38 + cx * 0.62;
            let sy = py * 0.38 + cy * 0.62;
            splashes.push(ClaritySplash {
                x: sx,
                y: sy,
                radius: (118.0 + 52.0 * nd.emph) * k,
                age,
                clarity,
                ripple: (1.0 - age / 0.85).clamp(0.0, 1.0),
                tint: hi,
            });
        }
    }

    liquid_glass_backdrop(p, f, color, &splashes);
    draw_border(p, f, hi, pulse);
    if !ghost_nodes.is_empty() {
        draw_sky(p, f, &ghost_nodes, hi, ghost_out, true);
    }
    draw_sky(p, f, &active_nodes, hi, 0.0, false);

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
