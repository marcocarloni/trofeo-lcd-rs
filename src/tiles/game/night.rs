//! The `night` design: a synthwave night, a sun cut in stripes over a glowing grid, mountains of
//! wire, and the readings on slanted bars of the colours of the sun, cut in slices like it.

use super::*;

/// The sun, from the top down.
const SUN: [Rgb; 3] = [(0xFF, 0xE1, 0x4D), (0xFF, 0x5B, 0x8A), (0xE0, 0x1F, 0xD0)];
const SKY: [Rgb; 3] = [(3, 3, 15), (11, 10, 46), (58, 15, 94)];
const FLOOR: [Rgb; 2] = [(21, 8, 56), (6, 2, 20)];
/// The outline of the big numbers.
const EDGE: Rgb = (9, 6, 32);
/// The small texts on the bars.
const DARK: Rgb = (18, 6, 46);
const WHITE: Rgb = (255, 255, 255);

/// The slices at the end of a bar, from the body on: the cut before each and its width, in heights
/// of the bar. The cuts grow and the slices shrink, as in the sun; each bar is cut a little
/// differently from the next.
const SLICES: [&[(f32, f32)]; 3] = [
    &[(0.05, 0.43), (0.08, 0.35), (0.11, 0.27), (0.145, 0.205), (0.18, 0.145), (0.215, 0.095), (0.25, 0.05)],
    &[(0.045, 0.47), (0.07, 0.37), (0.10, 0.28), (0.13, 0.20), (0.16, 0.13), (0.19, 0.065)],
    &[(0.035, 0.40), (0.06, 0.33), (0.085, 0.26), (0.11, 0.19), (0.135, 0.125), (0.16, 0.065)],
];
/// How far the top of a bar leans to the right, in heights of the bar.
const SLANT: f32 = 0.32;

/// The ridges at the two sides of the sun: position (0-1) and height (in radii of the sun).
const RIDGE_LEFT: [(f32, f32); 6] = [(0.0, 0.0), (0.2, 0.21), (0.4, 0.38), (0.63, 0.17), (0.76, 0.24), (1.0, 0.0)];
const RIDGE_RIGHT: [(f32, f32); 13] = [
    (0.0, 0.0), (0.058, 0.24), (0.108, 0.12), (0.167, 0.41), (0.22, 0.2), (0.283, 0.45), (0.367, 0.17),
    (0.45, 0.39), (0.567, 0.14), (0.7, 0.42), (0.817, 0.17), (0.917, 0.36), (1.0, 0.2),
];

impl Layer {
    /// Slanted pieces, `(from, width)` along the bar; `color(t)`: t = 0-1 from the top down.
    fn slanted(&mut self, r: R, lean: f32, pieces: &[(f32, f32)], color: &dyn Fn(f32) -> Rgb, alpha: u8) {
        let (x, y, _, h) = r;
        for py in y.floor() as i32..(y + h).ceil() as i32 {
            let fy = py as f32 + 0.5;
            let row = (fy - y + 0.5).min(y + h - fy + 0.5).clamp(0.0, 1.0);
            let t = ((fy - y) / h).clamp(0.0, 1.0);
            let c = color(t);
            for (from, wide) in pieces {
                let x0 = x + from + lean * (1.0 - t);
                let x1 = x0 + wide;
                for px in x0.floor() as i32..x1.ceil() as i32 {
                    let cov = ((px + 1) as f32).min(x1) - (px as f32).max(x0);
                    self.over(px, py, c, (alpha as f32 * cov.clamp(0.0, 1.0) * row).round() as u8);
                }
            }
        }
    }

    /// A round glow, full up to `core` (0-1 of the radius) and gone at the edge, above `floor`.
    fn halo(&mut self, cx: f32, cy: f32, rad: f32, core: f32, floor: f32, rgb: Rgb, alpha: f32) {
        for py in (cy - rad) as i32..floor.min(cy + rad) as i32 {
            for px in (cx - rad) as i32..(cx + rad) as i32 {
                let d = (px as f32 + 0.5 - cx).hypot(py as f32 + 0.5 - cy) / rad;
                let k = ((1.0 - d) / (1.0 - core)).clamp(0.0, 1.0);
                self.over(px, py, rgb, (alpha * k) as u8);
            }
        }
    }
}

/// Text with an outline, readable on any color.
fn edged(p: &mut Painter, x: f32, base: f32, s: &str, cap: f32, ink: Rgb, edge: Rgb) {
    let d = (cap * 0.045).max(1.5);
    for i in 0..16 {
        let a = i as f32 * std::f32::consts::TAU / 16.0;
        p.text(x + a.cos() * d, base + a.sin() * d, s, cap, W::Medium, edge, 255);
    }
    p.text(x, base, s, cap, W::Medium, ink, 255);
}

fn edged_c(p: &mut Painter, cx: f32, base: f32, s: &str, cap: f32) {
    let w = p.width(s, cap, W::Medium);
    edged(p, cx - w / 2.0, base, s, cap, WHITE, EDGE);
}

/// A neon tube: almost white inside, its colour around, on a dark shade that hides the grid.
fn neon_sign(p: &mut Painter, x: f32, base: f32, s: &str, cap: f32, w: W, tube: Rgb, glow: u32) {
    let ring = |p: &mut Painter, d: f32, n: usize, c: Rgb, a: f32| {
        for i in 0..n {
            let (sin, cos) = (i as f32 * std::f32::consts::TAU / n as f32).sin_cos();
            p.text(x + cos * d, base + sin * d, s, cap, w, c, a as u8);
        }
    };
    for (d, a) in [(9.0, 45.0), (6.0, 70.0), (3.0, 120.0)] {
        ring(p, d, 12, FLOOR[1], a);
    }
    for (d, a) in [(7.0, 0.16), (4.5, 0.26), (2.5, 0.5), (1.2, 1.2)] {
        ring(p, d, 12, tube, a * glow as f32);
    }
    p.text(x, base, s, cap, w, lerp_rgb(tube, WHITE, 0.72), 255);
}

fn stars(p: &mut Painter, horizon: f32) {
    let w = p.layer.w as f32;
    let mut seed = 7u64;
    let mut next = || {
        seed = seed * 16807 % 2_147_483_647;
        seed as f32 / 2_147_483_647.0
    };
    for _ in 0..(w * horizon / 5000.0) as usize {
        let (x, y, r, a) = (next() * w, next() * horizon * 0.75, 0.6 + next() * 1.2, 60.0 + next() * 150.0);
        p.layer.dot(x, y, r, WHITE, a as u8);
    }
}

/// The disc, cut below its middle by bands that get thicker toward the horizon.
fn sun(p: &mut Painter, cx: f32, cy: f32, rad: f32, horizon: f32, colors: &[Rgb]) {
    for py in (cy - rad).floor() as i32..horizon.min(cy + rad).round() as i32 {
        let fy = py as f32 + 0.5;
        // how much of this row a band takes
        let cut: f32 = (0..5)
            .map(|i| {
                let top = cy + rad * (-0.465 + 0.128 * i as f32);
                let end = top + rad * (0.0175 + 0.014 * i as f32);
                (end.min(fy + 0.5) - top.max(fy - 0.5)).clamp(0.0, 1.0)
            })
            .sum();
        let c = gradient_at(colors, (fy - cy + rad) / (2.0 * rad));
        let half = (rad * rad - (fy - cy) * (fy - cy)).max(0.0).sqrt();
        for px in (cx - half - 1.0).floor() as i32..(cx + half + 1.0).ceil() as i32 {
            let cov = (half + 0.5 - (px as f32 + 0.5 - cx).abs()).clamp(0.0, 1.0) * (1.0 - cut).max(0.0);
            p.layer.over(px, py, c, (255.0 * cov) as u8);
        }
    }
}

fn mountains(p: &mut Painter, (x0, x1): (f32, f32), horizon: f32, unit: f32, ridge: &[(f32, f32)], wire: Rgb) {
    if x1 - x0 < 8.0 {
        return;
    }
    let at = |(u, v): (f32, f32)| (x0 + u * (x1 - x0), horizon - v * unit);
    for side in ridge.windows(2) {
        let (a, b) = (at(side[0]), at(side[1]));
        for px in a.0.round() as i32..b.0.round() as i32 {
            let top = a.1 + (b.1 - a.1) * ((px as f32 + 0.5 - a.0) / (b.0 - a.0)).clamp(0.0, 1.0);
            for py in top.round() as i32..horizon as i32 {
                let t = (py as f32 - horizon + unit * 0.45) / (unit * 0.45);
                p.layer.over(px, py, lerp_rgb((18, 10, 60), (10, 6, 38), t.clamp(0.0, 1.0)), 255);
            }
        }
    }
    for k in 1..ridge.len() - 1 {
        let (tx, ty) = at(ridge[k]);
        // the wires from the top of a mountain stay under its two sides
        let (l, r) = (at(ridge[k - 1]).0, at(ridge[k + 1]).0);
        for foot in [tx - (tx - l) * 0.5, tx, tx + (r - tx) * 0.45] {
            p.layer.line(tx, ty, foot, horizon, 1.2, wire, 75);
        }
    }
    for side in ridge.windows(2) {
        let (a, b) = (at(side[0]), at(side[1]));
        p.layer.line(a.0, a.1, b.0, b.1, 2.0, wire, 215);
    }
}

/// The ground: lines across and lines to the point under the sun, each with a soft glow.
fn grid(p: &mut Painter, horizon: f32, vx: f32, line: Rgb, glow: u32) {
    let (w, h) = (p.layer.w as f32, p.layer.h as f32);
    let deep = h - horizon;
    if deep < 4.0 {
        return;
    }
    p.layer.vgrad((0.0, horizon.round(), w, deep), FLOOR[0], FLOOR[1], 255);
    let (near, far) = (w.max(h) * 0.078, w.max(h) * 0.0047);
    let reach = 6.0;
    let shine = |d: f32| {
        let soft = (1.0 - d / reach).max(0.0);
        ((1.35 - d).clamp(0.0, 1.0) * 235.0).max(soft * soft * 1.1 * glow as f32) as u8
    };
    for k in 1..=8 {
        let y = horizon + (k as f32 / 8.5).powf(2.1) * deep;
        for py in (y - reach).max(horizon) as i32..(y + reach).ceil() as i32 {
            p.layer.span_over(py, 0, w as i32, line, shine((py as f32 + 0.5 - y).abs()));
        }
    }
    let count = (vx.max(w - vx) / near).ceil() as i32 + 14;
    for i in -count..=count {
        let i = i as f32;
        let slope = i * (near - far) / deep;
        let len = slope.hypot(1.0);
        for py in horizon.round() as i32..h as i32 {
            let x = vx + i * far + slope * (py as f32 + 0.5 - horizon);
            let side = reach * len;
            if x + side < 0.0 || x - side > w {
                continue;
            }
            for px in (x - side).max(0.0) as i32..(x + side).min(w).ceil() as i32 {
                p.layer.over(px, py, line, shine((px as f32 + 0.5 - x).abs() / len));
            }
        }
    }
}

/// How far the top of a bar of this size leans to the right.
fn lean_of(w: f32, h: f32) -> f32 {
    (h * SLANT).min(w * 0.14)
}

/// The room for the texts in a bar, at its lower edge: it starts at the same place in all of
/// them, inside the shortest body.
fn room_in((x, _, w, h): R) -> (f32, f32) {
    let long = w - lean_of(w, h);
    let unit = h.min(long * 0.115);
    (x + unit * SLICES[0].iter().map(|(cut, wide)| cut + wide).sum::<f32>(), x + long)
}

/// A bar of the colours of the sun: slices, then the body on their right.
fn slices(p: &mut Painter, r: R, cuts: &[(f32, f32)], colors: (Rgb, Rgb), glow: u32) {
    let (_, _, w, h) = r;
    let lean = lean_of(w, h);
    let long = w - lean;
    let unit = h.min(long * 0.115);
    let body = long - unit * cuts.iter().map(|(cut, wide)| cut + wide).sum::<f32>();
    let mut pieces = vec![(0.0, body)];
    let mut at = body;
    for (cut, wide) in cuts {
        pieces.push((at + cut * unit, wide * unit));
        at += (cut + wide) * unit;
    }
    for piece in &mut pieces {
        piece.0 = long - piece.0 - piece.1;
    }
    let mid = lerp_rgb(colors.0, colors.1, 0.5);
    for (k, a) in [(6.0, 0.10), (4.0, 0.14), (2.0, 0.2)] {
        let wider: Vec<(f32, f32)> = pieces.iter().map(|(from, wide)| (from - k, wide + 2.0 * k)).collect();
        p.layer.slanted((r.0, r.1 - k, r.2, h + 2.0 * k), lean, &wider, &|_| mid, (a * 2.55 * glow as f32) as u8);
    }
    p.layer.slanted(r, lean, &pieces, &|t| lerp_rgb(colors.0, colors.1, t), 255);
}

/// The parts of the picture, one over the other, by how often they change.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    /// Sky, sun and ground: never.
    Scene,
    /// Mountains and horizon: at every step of `gaming_flow`.
    Moving,
    /// The bars, the names, the clock, the song: now and then.
    Signs,
    /// The readings: twice a second.
    Numbers,
}

/// The parts at hand, so that a change draws only what it touches: the glows and the many copies
/// of the texts with an outline are too much work for every picture while a game runs.
pub(super) struct Kept {
    scene: (String, Layer),
    signs: (String, Layer),
    /// Signs and numbers together.
    top: (String, Layer),
}

impl Kept {
    pub(super) fn new() -> Self {
        let none = || (String::new(), Layer::new(1, 1));
        Kept { scene: none(), signs: none(), top: none() }
    }

    /// Draws on `layer`, that has kept the last picture. `look` = all that the readings and the
    /// texts show, `setup` = the settings and the area.
    pub(super) fn draw(&mut self, layer: &mut Layer, sc: &Scene, r: R, setup: &str, look: &str) {
        let (w, h) = (layer.w, layer.h);
        let blank = || Layer::new(w as u32, h as u32);
        let paint = |l: &mut Layer, part: Part| draw_part(&mut Painter { layer: l, font: sc.font }, sc, r, part);
        if self.scene.0 != setup {
            self.scene = (setup.to_string(), blank());
            paint(&mut self.scene.1, Part::Scene);
        }
        let titles: Vec<&str> = sc.items.iter().map(|i| i.title.as_str()).collect();
        let signs = format!("{setup}|{:?}|{:?}|{}|{titles:?}", sc.song, sc.name(), sc.clock);
        if self.signs.0 != signs {
            self.signs = (signs, blank());
            paint(&mut self.signs.1, Part::Signs);
        }
        let mut rows = moving_rows(r, h);
        if self.top.0 != look {
            if (self.top.1.w, self.top.1.h) != (w, h) {
                self.top.1 = blank();
            }
            self.top.0 = look.to_string();
            self.top.1.px.copy_from_slice(&self.signs.1.px);
            paint(&mut self.top.1, Part::Numbers);
            rows = 0..h;
        }
        let px = rows.start * w * 4..rows.end * w * 4;
        layer.px[px.clone()].copy_from_slice(&self.scene.1.px[px]);
        paint(layer, Part::Moving);
        layer.lay(&self.top.1, rows);
    }
}

/// Where the horizon is, and the radius of the sun.
fn horizon_of(r: R) -> (f32, f32) {
    let (_, y, w, h) = r;
    if is_tall(r) {
        ((y + h * 0.31).round(), (w * 0.34).min(h * 0.2))
    } else {
        ((y + h * 0.64).round(), (h * 0.40).min(w * 0.16))
    }
}

/// The rows of the panel that the mountains and the horizon can touch.
fn moving_rows(r: R, h: usize) -> std::ops::Range<usize> {
    let (horizon, rad) = horizon_of(r);
    ((horizon - rad * 0.45 - 4.0).max(0.0) as usize).min(h)..((horizon + 9.0) as usize).min(h)
}

fn draw_part(p: &mut Painter, sc: &Scene, r: R, part: Part) {
    let (x, y, w, h) = r;
    let tall = is_tall(r);
    let (lw, lh) = (p.layer.w as f32, p.layer.h as f32);
    let glow = sc.glow();
    // with `gaming_flow` the colours of the horizon and the mountains go
    // round from cyan to magenta through violet; the sun, the bars and the ground keep theirs, so
    // that they never look the same
    let neon = |along: f32| {
        let u = (along - sc.phase.unwrap_or(0.0)).rem_euclid(1.0) * 4.0;
        let k = u as usize % 4;
        let stop = |k: usize| sc.c([1, 3, 0, 3][k % 4]);
        lerp_rgb(stop(k), stop(k + 1), u.fract())
    };
    // `gaming_bg_dim` darkens all that is behind the readings
    let dim = if sc.s.back == Back::Design { sc.s.bg_dim as f32 / 100.0 } else { 0.0 };
    let shaded = |c: Rgb| lerp_rgb(c, (0, 0, 0), dim);
    let wire = shaded(neon(0.0));
    // still, the horizon is of one colour
    let skyline = |t: f32| shaded(neon(if sc.phase.is_some() { t * 0.6 } else { 0.0 }));
    let own = sc.s.colors.as_ref().is_none_or(|c| c.is_empty());
    let shades = if own { SUN.to_vec() } else { vec![sc.c(2), lerp_rgb(sc.c(2), sc.c(0), 0.5), sc.c(0)] };
    let pad = (h.min(w) * 0.045).clamp(10.0, 26.0);
    let hcap = (h.min(w) * 0.04).clamp(11.0, 22.0);
    let (horizon, rad) = horizon_of(r);
    let (sx, sy) = (if tall { x + w / 2.0 } else { x + w * 0.27 }, horizon - rad * 0.14);

    if part == Part::Scene {
        if sc.s.back == Back::Design {
            p.layer.vgrad((0.0, 0.0, lw, (horizon / 2.0).round()), SKY[0], SKY[1], 255);
            p.layer.vgrad((0.0, (horizon / 2.0).round(), lw, horizon - (horizon / 2.0).round()), SKY[1], SKY[2], 255);
            stars(p, horizon);
        }
        p.layer.halo(sx, sy, rad * 1.75, 0.45, horizon, shades[2], 2.4 * glow as f32);
        sun(p, sx, sy, rad, horizon, &shades);
        grid(p, horizon, sx, sc.c(0), glow);
        if dim > 0.0 {
            p.layer.vgrad((0.0, 0.0, lw, lh), (0, 0, 0), (0, 0, 0), (dim * 255.0) as u8);
        }
        return;
    }
    if part == Part::Moving {
        let (l0, r1) = if tall { (0.0, lw) } else { (x + pad + hcap * 4.2, lw) };
        mountains(p, (l0, sx - rad * 1.05), horizon, rad, &RIDGE_LEFT, wire);
        mountains(p, (sx + rad * 1.13, r1), horizon, rad, if tall { &RIDGE_LEFT } else { &RIDGE_RIGHT }, wire);
        // one colour for each column, worked out once for all the rows of the line and its glow
        let colors: Vec<Rgb> = (0..p.layer.w).map(|px| skyline((px as f32 + 0.5) / lw)).collect();
        for (thick, a) in [(11.0, 0.5 * glow as f32), (7.0, 0.8 * glow as f32), (3.0f32, 255.0)] {
            for py in (horizon - thick) as i32..(horizon + thick) as i32 {
                let cov = (thick / 2.0 + 0.5 - (py as f32 + 0.5 - horizon).abs()).clamp(0.0, 1.0);
                for (px, c) in colors.iter().enumerate() {
                    p.layer.over(px as i32, py, *c, (a * cov) as u8);
                }
            }
        }
        return;
    }

    let numbers = part == Part::Numbers;

    // the FPS on the sun
    let val = sc.fps.value();
    let cap = dash::fit_vu(p, &val, "", rad * 0.7, rad * 1.6, W::Medium);
    let l = (rad * 0.13).clamp(10.0, 24.0);
    if numbers {
        edged_c(p, sx, horizon - rad * 0.06, &val, cap);
        edged_c(p, sx, horizon + l * 1.9, &fps_foot(sc), l);
    } else {
        txt_c(p, sx, sy - rad * 0.71, "FPS", l, W::Medium, EDGE, 255);
    }

    // header
    let hb = y + pad + hcap * 1.15;
    if let Some(name) = sc.name() {
        let n = fit_clip(p, &name.to_uppercase(), hcap * 1.65, w * 0.55, W::Medium);
        if !numbers {
            glow_txt(p, x + pad, hb, &n, hcap * 1.65, W::Medium, sc.c(1), glow);
        }
        let mut cx = x + pad + p.width(&n, hcap * 1.65, W::Medium) + hcap * 1.6;
        for d in sc.details().into_iter().filter(|_| numbers) {
            let dw = p.width(&d, hcap * 0.85, W::Regular);
            if cx + dw > x + w - pad - w * 0.1 {
                break;
            }
            txt(p, cx, hb, &d, hcap * 0.85, W::Regular, sc.ink, 235);
            cx += dw + hcap * 1.4;
        }
    }
    if sc.s.clock && !numbers {
        let cw = p.width(&sc.clock, hcap * 1.25, W::Medium);
        glow_txt(p, x + w - pad - cw, hb, &sc.clock, hcap * 1.25, W::Medium, sc.c(1), glow);
    }
    // average, lowest, highest on the left of the sun
    if !tall && numbers {
        for (i, (label, v)) in [("AVG", sc.fps.avg), ("MIN", sc.fps.min), ("MAX", sc.fps.max)].into_iter().enumerate() {
            mini_stat(p, x + pad, y + h * 0.16 + i as f32 * h * 0.165, label, &opt_i(v), hcap * 1.25, sc.ink, 235);
        }
    }

    // from the bottom of the sun on top to its top at the bottom: the yellow stands out on the ground
    let shade = |t: f32| lerp_rgb(gradient_at(&shades, 1.0 - t), WHITE, 0.16 * (1.0 - t));
    let on = |c: Rgb| if dash::luma(c) > 90.0 { DARK } else { WHITE };

    // the song that plays: written on the ground like a neon sign (at the bottom of a tall screen)
    let mut song_room = 0.0;
    if let Some((title, artist)) = &sc.song {
        let sh = if tall { hcap * 5.4 } else { h * 0.2 };
        song_room = sh + pad * 0.6;
        let (left, bottom) = (x + pad, y + h - pad);
        let room = if tall { w - 2.0 * pad } else { w * 0.48 - pad };
        let (big, small) = (sh * 0.36, sh * 0.19);
        let base = if artist.trim().is_empty() { bottom - sh * 0.25 } else { bottom - sh * 0.46 };
        if !numbers {
            let t = fit_clip(p, title, big, room, W::Script);
            neon_sign(p, left, base, &t, big, W::Script, sc.c(1), glow);
            let a = fit_clip(p, artist, small, room, W::Medium);
            neon_sign(p, left, bottom - sh * 0.04, &a, small, W::Medium, sc.c(0), glow);
        }
    }

    // the readings
    let n = sc.items.len().max(1) as f32;
    let zone = if tall {
        let top = horizon + pad + hcap * 2.2;
        (x + pad, top, w - 2.0 * pad, y + h - pad - song_room - top)
    } else {
        let top = y + pad * 1.6 + hcap * 2.0;
        (x + w * 0.505, top, w * 0.495 - pad, y + h - pad - top)
    };
    let gap = pad * 1.15;
    let slot = (zone.3 - gap * (n - 1.0)) / n;
    // upright the bars are narrow: lower than their room, with the name over the numbers
    let ph = if tall { slot.min(w * 0.5) } else { slot };
    for (i, panel) in sc.items.iter().enumerate() {
        let i = i as f32;
        let rect = (zone.0, zone.1 + i * (slot + gap) + (slot - ph) / 2.0, zone.2, ph);
        let colors = (shade(i / n), shade((i + 0.9) / n));
        if !numbers {
            slices(p, rect, SLICES[i as usize % SLICES.len()], colors, glow);
            continue;
        }
        let (b0, b1) = room_in(rect);
        let ink = on(lerp_rgb(colors.0, colors.1, 0.5));
        let lean = lean_of(rect.2, ph);
        // the texts start on one line, inside the slanted edge at the height of the numbers
        let side = (ph * 0.16).clamp(6.0, 30.0);
        let (inx, end) = (b0 + lean * 0.75 + side, b1 - side * 0.6);
        // temperature on the left, name in the middle, load on the right (whichever is the big one)
        let pair = |label: &str| panel.stats.iter().find(|s| s.label == label).map(|s| (s.value.as_str(), s.unit.as_str()));
        let hero = Some((panel.hero.as_str(), panel.unit.as_str()));
        let (temp, load) = if panel.unit.contains('C') { (hero, pair("LOAD")) } else { (pair("TEMP"), hero) };
        let vcap = [temp, load].into_iter().flatten().fold((ph * if tall { 0.32 } else { 0.46 }).clamp(14.0, 90.0), |cap, (v, u)| dash::fit_vu(p, v, u, cap, (end - inx) * if tall { 0.46 } else { 0.32 }, W::Medium));
        let mid = rect.1 + ph * if tall { 0.54 } else { 0.42 };
        let number = |p: &mut Painter, x: f32, (v, u): (&str, &str), hot: bool| {
            // too hot: a red number, with a light outline to stand out on the warm colours
            let (c, edge) = if hot { ((214, 0, 40), WHITE) } else { (WHITE, EDGE) };
            edged(p, x, mid + vcap / 2.0, v, vcap, c, edge);
            let ux = x + p.width(v, vcap, W::Medium) + (vcap * 0.1).max(2.0) + vcap * 0.05;
            txt(p, ux, mid + vcap / 2.0, u, (vcap * 0.42).max(7.0), W::Medium, ink, 255);
        };
        if let Some(v) = temp {
            let hot = v.0.trim().parse::<f32>().is_ok_and(|t| t >= sc.s.warn_temp as f32);
            number(p, inx, v, hot);
        }
        if let Some(v) = load {
            let wide = dash::vu_width(p, v.0, v.1, vcap, W::Medium);
            number(p, end - wide - vcap * 0.05, v, false);
        }
        let ncap = (ph * if tall { 0.15 } else { 0.27 }).clamp(10.0, 48.0);
        let title = fit_clip(p, &panel.title, ncap, (end - inx) * if tall { 1.0 } else { 0.32 }, W::Medium);
        let line = if tall { rect.1 + ph * 0.2 } else { mid };
        txt_c(p, (inx + end) / 2.0, line + ncap / 2.0, &title, ncap, W::Medium, ink, 255);
        let thick = (ph * 0.07).clamp(4.0, 10.0);
        bar(p, (inx, rect.1 + ph * 0.8, end - inx, thick), panel.frac.unwrap_or(0.0), WHITE, WHITE, (DARK, 100));
    }
}
