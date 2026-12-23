//! Comic book and cartoon effects: comic book print, manga screentones, cel
//! shading, speed lines and comic panels (the building block of the comic
//! page layouts). All algorithms are original implementations.

use crate::effects::{EffectCategory, EffectKind, FxCtx, ParamDef, hsl_to_rgb, rgb_to_hsl};
use crate::img::{Img, luma};
use rayon::prelude::*;

const fn p(name: &'static str, min: f32, max: f32, default: f32) -> ParamDef {
    ParamDef { name, min, max, default, pixels: false }
}
const fn px(name: &'static str, min: f32, max: f32, default: f32) -> ParamDef {
    ParamDef { name, min, max, default, pixels: true }
}

macro_rules! pd {
    ($($e:expr),* $(,)?) => {{
        const P: &[ParamDef] = &[$($e),*];
        P
    }};
}

pub fn label(k: EffectKind) -> &'static str {
    use EffectKind::*;
    match k {
        ComicBook => "Comic Book",
        Manga => "Manga (Screentone)",
        CelShade => "Cel Shading (Toon)",
        SpeedLines => "Speed Lines (Action)",
        ComicPanel => "Comic Panel",
        _ => "?",
    }
}

pub fn category(_k: EffectKind) -> EffectCategory {
    EffectCategory::Artistic
}

pub fn params(k: EffectKind) -> &'static [ParamDef] {
    use EffectKind::*;
    match k {
        ComicBook => pd!(
            p("Style", 0.0, 2.0, 0.0),
            px("Ink Lines", 0.0, 6.0, 2.0),
            p("Line Amount %", 0.0, 100.0, 70.0),
            p("Color Levels", 2.0, 8.0, 4.0),
            p("Dots %", 0.0, 100.0, 60.0),
            px("Dot Size", 2.0, 24.0, 7.0),
            p("Saturation %", 0.0, 200.0, 130.0),
        ),
        Manga => pd!(
            p("Screentone", 0.0, 2.0, 0.0),
            px("Ink Lines", 0.0, 6.0, 2.0),
            p("Line Amount %", 0.0, 100.0, 75.0),
            p("Black Level %", 0.0, 60.0, 22.0),
            p("White Level %", 40.0, 100.0, 68.0),
            px("Tone Size", 2.0, 16.0, 5.0),
        ),
        CelShade => pd!(p("Shades", 2.0, 6.0, 3.0), p("Smoothness %", 0.0, 100.0, 60.0), px("Outline", 0.0, 6.0, 1.5), p("Saturation %", 0.0, 200.0, 125.0), p("Hard Edges %", 0.0, 100.0, 80.0)),
        SpeedLines => pd!(
            p("Center X %", 0.0, 100.0, 50.0),
            p("Center Y %", 0.0, 100.0, 50.0),
            p("Clear Area %", 0.0, 90.0, 38.0),
            p("Lines", 10.0, 300.0, 110.0),
            px("Thickness", 1.0, 30.0, 6.0),
            p("Opacity %", 0.0, 100.0, 90.0),
            p("Speed", 0.0, 30.0, 12.0),
        ),
        ComicPanel => pd!(
            p("Left %", 0.0, 100.0, 4.0),
            p("Top %", 0.0, 100.0, 5.0),
            p("Right %", 0.0, 100.0, 96.0),
            p("Bottom %", 0.0, 100.0, 95.0),
            p("Slant %", -30.0, 30.0, 0.0),
            px("Border", 0.0, 40.0, 8.0),
            p("Zoom %", 50.0, 300.0, 100.0),
            p("Pan X %", -100.0, 100.0, 0.0),
            p("Pan Y %", -100.0, 100.0, 0.0),
        ),
        _ => pd!(),
    }
}

pub fn color_param(k: EffectKind) -> Option<(&'static str, [f32; 4])> {
    use EffectKind::*;
    match k {
        SpeedLines => Some(("Line Color", [0.0, 0.0, 0.0, 1.0])),
        ComicPanel => Some(("Border Color", [0.05, 0.05, 0.05, 1.0])),
        _ => None,
    }
}

pub fn description(k: EffectKind) -> &'static str {
    use EffectKind::*;
    match k {
        ComicBook => "Turns video into a printed comic: flat colours, black ink outlines and Ben-Day dots. Vintage adds yellowed newsprint and slightly misprinted inks; Pop Art uses big bold dots.",
        Manga => "Black and white manga: ink outlines, solid blacks and screentone dots, lines or cross-hatching for the greys.",
        CelShade => "Cartoon (toon) shading: smooth flat colours in a few bands of light and shadow, with an optional outline.",
        SpeedLines => "Animated action lines rushing towards a point, like a comic or anime action shot.",
        ComicPanel => "Shows the clip inside a comic panel with a border, on a transparent page. Stack clips with different panels to build a comic page (Tools ▸ Comic Page Layout).",
        _ => "",
    }
}

pub fn choices(k: EffectKind, idx: usize) -> Option<&'static [&'static str]> {
    use EffectKind::*;
    match (k, idx) {
        (ComicBook, 0) => Some(&["Modern comic", "Vintage newsprint", "Pop art"]),
        (Manga, 0) => Some(&["Dots", "Lines", "Cross-hatching"]),
        _ => None,
    }
}

pub fn apply(k: EffectKind, v: &[f32], col: [f32; 4], _col2: [f32; 4], img: &mut Img, cx: &FxCtx) {
    use EffectKind::*;
    if img.w < 2 || img.h < 2 {
        return;
    }
    match k {
        ComicBook => comic(img, v[0].round() as u32, v[1], v[2] / 100.0, v[3].round() as u32, v[4] / 100.0, v[5].max(2.0), v[6] / 100.0),
        Manga => manga(img, v[0].round() as u32, v[1], v[2] / 100.0, v[3] / 100.0, v[4] / 100.0, v[5].max(2.0)),
        CelShade => cel(img, v[0].round() as u32, v[1] / 100.0, v[2], v[3] / 100.0, v[4] / 100.0),
        SpeedLines => speed_lines(img, [v[0] / 100.0, v[1] / 100.0], v[2] / 100.0, v[3].round() as usize, v[4], v[5] / 100.0, v[6], col, cx.time),
        ComicPanel => panel(img, [v[0] / 100.0, v[1] / 100.0, v[2] / 100.0, v[3] / 100.0], v[4] / 100.0, v[5], v[6] / 100.0, [v[7] / 100.0, v[8] / 100.0], col),
        _ => {}
    }
}

// ------------------------------------------------------------------ helpers

/// Box blur of a plane (two passes ≈ Gaussian), radius `r`.
fn blur(v: &mut [f32], w: usize, h: usize, r: usize) {
    if r == 0 {
        return;
    }
    let row_pass = |v: &mut [f32], w: usize| {
        v.par_chunks_mut(w).for_each(|row| {
            let src = row.to_vec();
            let g = |i: isize| src[i.clamp(0, w as isize - 1) as usize];
            let n = (2 * r + 1) as f32;
            let mut acc: f32 = (-(r as isize)..=r as isize).map(g).sum();
            for x in 0..w {
                row[x] = acc / n;
                acc += g(x as isize + r as isize + 1) - g(x as isize - r as isize);
            }
        });
    };
    let transpose = |v: &[f32], w: usize, h: usize| {
        let mut t = vec![0.0f32; w * h];
        t.par_chunks_mut(h).enumerate().for_each(|(x, col)| {
            for y in 0..h {
                col[y] = v[y * w + x];
            }
        });
        t
    };
    for _ in 0..2 {
        row_pass(v, w);
        let mut t = transpose(v, w, h);
        row_pass(&mut t, h);
        v.copy_from_slice(&transpose(&t, h, w));
    }
}

/// Edge-preserving smoothing: a self-guided filter per channel flattens
/// textures into areas of colour but keeps the outlines.
fn flatten(img: &mut Img, r: usize, eps: f32) {
    let (w, h) = (img.w, img.h);
    for c in 0..3 {
        let i: Vec<f32> = img.px.iter().map(|p| p[c]).collect();
        let mut mi = i.clone();
        let mut ii: Vec<f32> = i.iter().map(|x| x * x).collect();
        blur(&mut mi, w, h, r);
        blur(&mut ii, w, h, r);
        let mut a: Vec<f32> = mi.iter().zip(&ii).map(|(m, s)| {
            let var = (s - m * m).max(0.0);
            var / (var + eps)
        }).collect();
        let mut b: Vec<f32> = a.iter().zip(&mi).map(|(a, m)| (1.0 - a) * m).collect();
        blur(&mut a, w, h, r);
        blur(&mut b, w, h, r);
        img.px.par_iter_mut().enumerate().for_each(|(k, p)| p[c] = (a[k] * i[k] + b[k]).clamp(0.0, p[3].max(1e-6)));
    }
}

/// Ink outlines (difference of Gaussians on brightness): 0 = no ink, 1 = black.
fn ink(img: &Img, width: f32, amount: f32) -> Vec<f32> {
    let (w, h) = (img.w, img.h);
    if width <= 0.05 || amount <= 0.0 {
        return vec![0.0; w * h];
    }
    let l: Vec<f32> = img.px.iter().map(|p| luma(&[p[0], p[1], p[2]])).collect();
    let mut a = l.clone();
    let mut b = l;
    let r1 = (width * 0.6).round().max(1.0) as usize;
    let r2 = (width * 1.3).round().max(2.0) as usize;
    blur(&mut a, w, h, r1);
    blur(&mut b, w, h, r2);
    // dark side of an edge, scaled so that a clear edge gives full ink
    // normalise by the local contrast so dull footage still gets outlines
    let mut lc: Vec<f32> = a.iter().zip(&b).map(|(a, b)| (a - b).abs()).collect();
    blur(&mut lc, w, h, r2 * 3);
    let sens = 0.012 * (1.2 - amount);
    a.iter()
        .zip(&b)
        .zip(&lc)
        .map(|((a, b), c)| {
            let e = (b - a) / (c * 1.5 + 0.035);
            ((e * 0.06 - sens) / (sens + 0.006)).clamp(0.0, 1.0) * amount.clamp(0.2, 1.0)
        })
        .collect()
}

/// Dot screen coverage at pixel (x, y): 1 inside a dot of a cell sized `cell`
/// whose area fraction is `cov` (anti-aliased), at `angle` radians.
#[inline]
fn dot(x: f32, y: f32, cell: f32, angle: f32, cov: f32) -> f32 {
    if cov <= 0.0 {
        return 0.0;
    }
    let (s, c) = angle.sin_cos();
    let (u, v) = ((x * c + y * s) / cell, (-x * s + y * c) / cell);
    let (fu, fv) = (u - u.round(), v - v.round());
    let d = (fu * fu + fv * fv).sqrt() * cell;
    let r = cell * 0.5642 * cov.min(1.3).sqrt();
    (r - d + 0.5).clamp(0.0, 1.0)
}

// ------------------------------------------------------------------ effects

#[allow(clippy::too_many_arguments)]
fn comic(img: &mut Img, style: u32, line_w: f32, line_amt: f32, levels: u32, dots: f32, cell: f32, sat: f32) {
    let (w, h) = (img.w, img.h);
    let r = ((h as f32 / 270.0).round() as usize).clamp(2, 8);
    flatten(img, r, 0.004);
    let ink_map = ink(img, line_w, line_amt);
    let levels = levels.max(2) as f32;
    let paper = match style {
        1 => [0.93, 0.88, 0.74],
        _ => [1.0, 0.99, 0.96],
    };
    let (sat, cell) = if style == 2 { (sat * 1.25, cell * 1.6) } else { (sat, cell) };
    let src = img.clone();
    // vintage presses print the inks a little out of register
    let shift = if style == 1 { (h as f32 / 360.0).max(1.0) } else { 0.0 };
    img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            let a = p[3];
            if a <= 0.0 {
                continue;
            }
            let get = |dx: f32| {
                let xx = (x as f32 + dx).round().clamp(0.0, w as f32 - 1.0) as usize;
                let q = src.px[y * w + xx];
                [q[0] / a, q[1] / a, q[2] / a]
            };
            let c = get(0.0);
            let (hh, s, l) = rgb_to_hsl([c[0], c[1], c[2]]);
            // posterised light, boosted colour
            let lq = ((l * levels).floor() + 0.5) / levels;
            let lq = lq.clamp(0.0, 1.0);
            let s2 = (s * sat).min(1.0);
            let [mut r_, mut g_, mut b_] = hsl_to_rgb(hh, s2, lq.max(0.12));
            if style == 1 {
                // misregistered red plate, faded inks
                let cr = get(shift);
                let (h2, s3, l2) = rgb_to_hsl([cr[0], cr[1], cr[2]]);
                let [r2, _, _] = hsl_to_rgb(h2, (s3 * sat).min(1.0), (((l2 * levels).floor() + 0.5) / levels).max(0.12));
                r_ = r2;
                r_ = r_ * 0.85 + paper[0] * 0.15;
                g_ = g_ * 0.85 + paper[1] * 0.15;
                b_ = b_ * 0.82 + paper[2] * 0.18;
            }
            // Ben-Day dots: shadows and midtones become dots of a darker
            // ink over a lighter version of the colour
            let mut out = [r_, g_, b_];
            if dots > 0.0 {
                let tone = (1.0 - l).clamp(0.0, 1.0);
                let cov = (tone * 1.15 - 0.15).max(0.0) * dots;
                let k = dot(x as f32, y as f32, cell, 0.785, cov);
                let light = [r_ * 0.55 + paper[0] * 0.45, g_ * 0.55 + paper[1] * 0.45, b_ * 0.55 + paper[2] * 0.45];
                let dark = [r_ * 0.62, g_ * 0.62, b_ * 0.62];
                let mix = dots.min(1.0);
                for i in 0..3 {
                    let dotted = light[i] + (dark[i] - light[i]) * k;
                    out[i] = out[i] + (dotted - out[i]) * mix;
                }
            }
            let ik = ink_map[y * w + x];
            let inkc = if style == 1 { 0.12 } else { 0.03 };
            for i in 0..3 {
                p[i] = ((out[i] * (1.0 - ik) + inkc * ik).clamp(0.0, 1.0)) * a;
            }
        }
    });
}

fn manga(img: &mut Img, tone: u32, line_w: f32, line_amt: f32, black: f32, white: f32, cell: f32) {
    let (w, h) = (img.w, img.h);
    let r = ((h as f32 / 270.0).round() as usize).clamp(2, 8);
    flatten(img, r, 0.003);
    let ink_map = ink(img, line_w, line_amt);
    let white = white.max(black + 0.05);
    img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            let a = p[3];
            if a <= 0.0 {
                continue;
            }
            let l = luma(&[p[0] / a, p[1] / a, p[2] / a]);
            let (xf, yf) = (x as f32, y as f32);
            let v = if l < black {
                0.04
            } else if l > white {
                1.0
            } else {
                // greys become screentone, denser the darker
                let t = 1.0 - (l - black) / (white - black);
                let cov = 0.08 + t * 0.75;
                let k = match tone {
                    1 => line(yf * 0.7071 + xf * 0.7071, cell, cov),
                    2 => line(yf * 0.7071 + xf * 0.7071, cell, cov * 0.6).max(if t > 0.45 { line(yf * 0.7071 - xf * 0.7071, cell, (t - 0.45) * 1.2) } else { 0.0 }),
                    _ => dot(xf, yf, cell, 0.785, cov),
                };
                1.0 - k * 0.96
            };
            let ik = ink_map[y * w + x];
            let v = v * (1.0 - ik) + 0.03 * ik;
            p[0] = v * a;
            p[1] = v * a;
            p[2] = v * a;
        }
    });
}

/// Parallel lines across `u` with period `cell` covering fraction `cov`.
#[inline]
fn line(u: f32, cell: f32, cov: f32) -> f32 {
    let f = (u / cell).rem_euclid(1.0);
    let d = (f - 0.5).abs() * cell;
    (cov.clamp(0.0, 1.0) * cell * 0.5 - d + 0.5).clamp(0.0, 1.0)
}

fn cel(img: &mut Img, shades: u32, smooth: f32, outline: f32, sat: f32, hard: f32) {
    let (w, h) = (img.w, img.h);
    let r = ((h as f32 / 1080.0 * (2.0 + smooth * 10.0)).round() as usize).clamp(1, 14);
    flatten(img, r, 0.002 + smooth * 0.01);
    let ink_map = ink(img, outline, 0.8);
    let n = shades.max(2) as f32;
    // band edges: hard = a sharp step, soft = a short ramp
    let soft = (1.0 - hard).clamp(0.0, 1.0) * 0.5 + 0.02;
    img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            let a = p[3];
            if a <= 0.0 {
                continue;
            }
            let (hh, s, l) = rgb_to_hsl([p[0] / a, p[1] / a, p[2] / a]);
            let f = l * n;
            let band = f.floor();
            let frac = f - band;
            let step = ((frac - (1.0 - soft)) / soft).clamp(0.0, 1.0);
            let lq = ((band + step) / (n - 1.0).max(1.0)).clamp(0.0, 1.0) * 0.86 + 0.08;
            let [r_, g_, b_] = hsl_to_rgb(hh, (s * sat).min(1.0), lq);
            let ik = ink_map[y * w + x];
            for (i, c) in [r_, g_, b_].into_iter().enumerate() {
                p[i] = (c * (1.0 - ik) + 0.04 * ik).clamp(0.0, 1.0) * a;
            }
        }
    });
}

/// Small integer hash → 0..1.
#[inline]
fn hash(n: u32) -> f32 {
    let mut x = n.wrapping_mul(0x9E37_79B9) ^ 0x85EB_CA6B;
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    (x & 0xFFFF) as f32 / 65535.0
}

/// Per line: angle, start radius (as a fraction of the half diagonal), width.
pub(crate) fn speed_line_list(clear: f32, count: usize, thick: f32, speed: f32, time: f64) -> Vec<(f32, f32, f32)> {
    // lines change `speed` times a second (comics redraw them every frame)
    let beat = if speed > 0.0 { (time * speed as f64).floor() as u32 } else { 0 };
    (0..count)
        .map(|i| {
            let seed = i as u32 * 7919 + beat * 104_729;
            let ang = (i as f32 + hash(seed) * 0.9) / count as f32 * std::f32::consts::TAU;
            let start = clear * (0.85 + hash(seed + 1) * 0.6);
            let wdt = thick * (0.35 + hash(seed + 2) * 1.0);
            (ang, start, wdt)
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn speed_lines(img: &mut Img, c: [f32; 2], clear: f32, count: usize, thick: f32, opacity: f32, speed: f32, col: [f32; 4], time: f64) {
    let (w, h) = (img.w as f32, img.h as f32);
    let (cx, cy) = (c[0] * w, c[1] * h);
    let diag = (w * w + h * h).sqrt() * 0.5;
    let count = count.max(3);
    let lines = speed_line_list(clear, count, thick, speed, time);
    let colp = crate::img::premul([col[0], col[1], col[2], 1.0]);
    let wi = img.w;
    img.px.par_chunks_mut(wi).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let r = (dx * dx + dy * dy).sqrt();
            let rn = r / diag;
            if rn < clear * 0.8 {
                continue;
            }
            let ang = dy.atan2(dx).rem_euclid(std::f32::consts::TAU);
            // the nearest lines by angle
            let fi = ang / std::f32::consts::TAU * count as f32;
            let mut cov = 0.0f32;
            for k in [fi.floor() as isize - 1, fi.floor() as isize, fi.floor() as isize + 1] {
                let (la, ls, lw) = lines[k.rem_euclid(count as isize) as usize];
                if rn < ls {
                    continue;
                }
                let mut da = (ang - la).abs();
                if da > std::f32::consts::PI {
                    da = std::f32::consts::TAU - da;
                }
                // wedge: thin at the start, full width at the frame edge
                let grow = ((rn - ls) / (1.0 - ls).max(0.05)).clamp(0.0, 1.0);
                let half = lw * 0.5 * (0.15 + grow * 1.6);
                let d = da * r;
                let a = (half - d + 0.5).clamp(0.0, 1.0) * ((rn - ls) / 0.04).clamp(0.0, 1.0);
                cov = cov.max(a);
            }
            let k = cov * opacity;
            if k > 0.0 {
                for i in 0..4 {
                    p[i] = p[i] * (1.0 - k) + colp[i] * k;
                }
            }
        }
    });
}

/// Show the picture inside a comic panel: (left, top, right, bottom) as
/// fractions, `slant` leans the vertical sides, the picture covers the panel.
fn panel(img: &mut Img, r: [f32; 4], slant: f32, border: f32, zoom: f32, pan: [f32; 2], col: [f32; 4]) {
    let (w, h) = (img.w as f32, img.h as f32);
    let (l, t, rr, b) = (r[0].min(r[2]) * w, r[1].min(r[3]) * h, r[0].max(r[2]) * w, r[1].max(r[3]) * h);
    if rr - l < 2.0 || b - t < 2.0 {
        img.px.iter_mut().for_each(|p| *p = [0.0; 4]);
        return;
    }
    let (pw, ph) = (rr - l, b - t);
    let lean = slant * ph; // horizontal shift of the top edge vs the bottom
    // the four corners (top edge shifted by +lean/2, bottom by -lean/2)
    let quad = [[l + lean * 0.5, t], [rr + lean * 0.5, t], [rr - lean * 0.5, b], [l - lean * 0.5, b]];
    // picture covering the panel's bounding box
    let bw = pw + lean.abs();
    let k = (w / bw).min(h / ph) / zoom.max(0.05);
    let (pcx, pcy) = ((l + rr) * 0.5, (t + b) * 0.5);
    let (scx, scy) = (w * 0.5 + pan[0] * (w - bw * k).abs() * 0.5, h * 0.5 + pan[1] * (h - ph * k).abs() * 0.5);
    let src = img.clone();
    let colp = crate::img::premul(col);
    // signed distance to the quad (negative inside)
    let sd = |x: f32, y: f32| -> f32 {
        let mut d = f32::MAX;
        let mut inside = true;
        for i in 0..4 {
            let (a, bq) = (quad[i], quad[(i + 1) % 4]);
            let (ex, ey) = (bq[0] - a[0], bq[1] - a[1]);
            let (vx, vy) = (x - a[0], y - a[1]);
            let tt = ((vx * ex + vy * ey) / (ex * ex + ey * ey)).clamp(0.0, 1.0);
            let (qx, qy) = (vx - ex * tt, vy - ey * tt);
            d = d.min((qx * qx + qy * qy).sqrt());
            if ex * vy - ey * vx < 0.0 {
                inside = false;
            }
        }
        if inside { -d } else { d }
    };
    let wi = img.w;
    img.px.par_chunks_mut(wi).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            let (xf, yf) = (x as f32 + 0.5, y as f32 + 0.5);
            let d = sd(xf, yf);
            if d > border + 1.0 {
                *p = [0.0; 4];
                continue;
            }
            let inner = (-d - border * 0.5 + 0.5).clamp(0.0, 1.0);
            let pic = if inner > 0.0 { src.sample(scx + (xf - pcx) * k - 0.5, scy + (yf - pcy) * k - 0.5) } else { [0.0; 4] };
            // border straddles the panel edge
            let bk = if border > 0.0 { (border * 0.5 - d.abs() + 0.5).clamp(0.0, 1.0) } else { 0.0 };
            for i in 0..4 {
                let v = pic[i] * inner;
                p[i] = v * (1.0 - bk) + colp[i] * bk;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::{Effect, apply};

    fn cx() -> FxCtx {
        FxCtx { local_t: 0.0, time: 0.0, scale: 1.0 }
    }

    fn test_img() -> Img {
        let mut im = Img::filled(120, 80, [0.85, 0.3, 0.25, 1.0]);
        for y in 20..60 {
            for x in 40..80 {
                im.px[y * 120 + x] = [0.2, 0.4, 0.8, 1.0];
            }
        }
        im
    }

    #[test]
    fn comic_and_manga_ink_the_edges() {
        for k in [EffectKind::ComicBook, EffectKind::Manga, EffectKind::CelShade] {
            let mut im = test_img();
            apply(&Effect::new(k), &mut im, &cx());
            let edge = im.get(40, 40);
            let flat = im.get(10, 70);
            assert!(luma(&[edge[0], edge[1], edge[2]]) < luma(&[flat[0], flat[1], flat[2]]), "{k:?}: the square's outline should be inked");
            assert!(im.px.iter().all(|p| p.iter().all(|c| c.is_finite())));
        }
        // manga is black and white
        let mut im = test_img();
        apply(&Effect::new(EffectKind::Manga), &mut im, &cx());
        assert!(im.px.iter().all(|p| (p[0] - p[1]).abs() < 1e-4 && (p[1] - p[2]).abs() < 1e-4));
    }

    #[test]
    fn panel_keeps_only_the_panel() {
        let mut im = test_img();
        let mut e = Effect::new(EffectKind::ComicPanel);
        for (i, v) in [(0, 10.0), (1, 10.0), (2, 50.0), (3, 90.0), (5, 4.0)] {
            e.params[i] = crate::keyframe::Anim::new(v);
        }
        apply(&e, &mut im, &cx());
        assert_eq!(im.get(100, 40)[3], 0.0, "outside the panel is see-through");
        assert!(im.get(30, 40)[3] > 0.99, "inside is picture");
        let b = im.get(12, 40);
        assert!(b[3] > 0.9 && b[0] < 0.1, "the border is dark: {b:?}");
    }

    #[test]
    fn speed_lines_leave_the_centre_clear() {
        let mut im = Img::filled(200, 120, [1.0, 1.0, 1.0, 1.0]);
        apply(&Effect::new(EffectKind::SpeedLines), &mut im, &cx());
        assert_eq!(im.get(100, 60)[0], 1.0);
        let dark = im.px.iter().filter(|p| p[0] < 0.5).count();
        assert!(dark > 1000, "lines drawn near the edges ({dark})");
    }
}

/// Visual check: `FX_IN=in.rgba FX_W=800 FX_H=… FX_OUT=dir cargo test comic_gallery -- --ignored`.
#[cfg(test)]
mod gallery {
    use crate::effects::{Effect, EffectKind as K, FxCtx, apply};
    use crate::img::Img;

    #[test]
    #[ignore]
    fn comic_gallery() {
        let (Ok(inp), Ok(out)) = (std::env::var("FX_IN"), std::env::var("FX_OUT")) else { return };
        let w: usize = std::env::var("FX_W").unwrap().parse().unwrap();
        let h: usize = std::env::var("FX_H").unwrap().parse().unwrap();
        let raw = std::fs::read(inp).unwrap();
        let mut src = Img::new(w, h);
        for (p, c) in src.px.iter_mut().zip(raw.chunks_exact(4)) {
            *p = [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0, 1.0];
        }
        let set = |k: K, vals: &[(usize, f32)]| {
            let mut e = Effect::new(k);
            for (i, v) in vals {
                e.params[*i] = crate::keyframe::Anim::new(*v);
            }
            e
        };
        let list = [
            ("comic", set(K::ComicBook, &[])),
            ("comic_vintage", set(K::ComicBook, &[(0, 1.0)])),
            ("comic_pop", set(K::ComicBook, &[(0, 2.0)])),
            ("manga", set(K::Manga, &[])),
            ("manga_hatch", set(K::Manga, &[(0, 2.0)])),
            ("cel", set(K::CelShade, &[])),
            ("speed", set(K::SpeedLines, &[])),
            ("panel", set(K::ComicPanel, &[(0, 8.0), (2, 60.0), (4, 8.0)])),
        ];
        for (name, e) in list {
            let mut im = src.clone();
            let t0 = std::time::Instant::now();
            apply(&e, &mut im, &FxCtx { local_t: 0.0, time: 3.37, scale: w as f32 / 1920.0 * 2.0 });
            println!("{name}: {:?}", t0.elapsed());
            let mut bg = Img::filled(w, h, [0.5, 0.5, 0.5, 1.0]);
            crate::img::composite(&mut bg, &im, crate::img::BlendMode::Normal, 1.0);
            std::fs::write(format!("{out}/{name}.rgba"), bg.to_rgba8()).unwrap();
        }
    }
}
