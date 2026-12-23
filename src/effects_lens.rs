//! Lens and colour-push effects: out-of-focus lens (bokeh), oversaturation,
//! over-contrast, hue / tint and an all-in-one hue · tint · lightness ·
//! saturation · contrast control. All algorithms are original implementations.

use crate::effects::{EffectCategory, EffectKind, FxCtx, ParamDef};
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
        LensDefocus => "Lens Defocus (Out of Focus)",
        Oversaturate => "Oversaturated",
        OverContrast => "Over-Contrast",
        HueTint => "Hue / Tint",
        ColorAdjust => "Hue, Tint, Lightness, Saturation & Contrast",
        _ => "?",
    }
}

pub fn category(k: EffectKind) -> EffectCategory {
    use EffectKind::*;
    match k {
        LensDefocus => EffectCategory::Blur,
        _ => EffectCategory::Color,
    }
}

pub fn params(k: EffectKind) -> &'static [ParamDef] {
    use EffectKind::*;
    match k {
        LensDefocus => pd!(
            px("Defocus", 0.0, 120.0, 18.0),
            p("Iris", 0.0, 3.0, 0.0),
            p("Bokeh Highlights", 0.0, 100.0, 60.0),
            p("Sharp Area %", 0.0, 100.0, 0.0),
            p("Color Fringe", 0.0, 100.0, 15.0),
        ),
        Oversaturate => pd!(p("Amount %", 0.0, 400.0, 150.0), px("Color Bleed", 0.0, 30.0, 2.0), p("Protect Skin %", 0.0, 100.0, 0.0), p("Clip", 0.0, 1.0, 1.0)),
        OverContrast => pd!(p("Amount %", 0.0, 100.0, 55.0), p("Pivot", 0.0, 100.0, 50.0), p("Crush Blacks %", 0.0, 100.0, 25.0), p("Blow Highlights %", 0.0, 100.0, 25.0), p("Keep Colors", 0.0, 1.0, 1.0)),
        HueTint => pd!(p("Hue Shift", -180.0, 180.0, 0.0), p("Tint Amount %", 0.0, 100.0, 35.0), p("Keep Brightness", 0.0, 1.0, 1.0)),
        ColorAdjust => pd!(
            p("Hue", -180.0, 180.0, 0.0),
            p("Tint %", 0.0, 100.0, 0.0),
            p("Lightness", -100.0, 100.0, 0.0),
            p("Saturation", -100.0, 100.0, 0.0),
            p("Contrast", -100.0, 100.0, 0.0),
        ),
        _ => pd!(),
    }
}

pub fn color_param(k: EffectKind) -> Option<(&'static str, [f32; 4])> {
    use EffectKind::*;
    match k {
        HueTint => Some(("Tint Color", [1.0, 0.62, 0.25, 1.0])),
        ColorAdjust => Some(("Tint Color", [0.25, 0.55, 1.0, 1.0])),
        _ => None,
    }
}

pub fn description(k: EffectKind) -> &'static str {
    use EffectKind::*;
    match k {
        LensDefocus => "An out-of-focus camera lens: the image blurs through the lens iris, so highlights turn into bright bokeh discs. Sharp Area keeps the centre in focus.",
        Oversaturate => "Pushes the colours far past natural, like an overdriven camera or a saturated music video. Colour Bleed smears the colours a little.",
        OverContrast => "Extreme contrast: deep crushed blacks and blown-out highlights.",
        HueTint => "Rotates every hue, then tints the image with a colour.",
        ColorAdjust => "Five controls in one effect: hue rotation, colour tint, lightness, saturation and contrast.",
        _ => "",
    }
}

pub fn choices(k: EffectKind, idx: usize) -> Option<&'static [&'static str]> {
    use EffectKind::*;
    match (k, idx) {
        (LensDefocus, 1) => Some(&["Round", "Hexagon (6 blades)", "Octagon (8 blades)", "Cat's eye"]),
        (Oversaturate, 3) => Some(&["Soft roll-off", "Hard clip"]),
        (OverContrast, 4) => Some(&["Per channel (harsh)", "Keep colours"]),
        (HueTint, 2) => Some(&["Off", "On"]),
        _ => None,
    }
}

pub fn apply(k: EffectKind, v: &[f32], _col: [f32; 4], _col2: [f32; 4], img: &mut Img, cx: &FxCtx) {
    use EffectKind::*;
    if img.w == 0 || img.h == 0 {
        return;
    }
    match k {
        LensDefocus => defocus(img, v[0], v[1].round() as u32, v[2] / 100.0, v[3] / 100.0, v[4] / 100.0, cx.scale),
        Oversaturate => {
            let amt = 1.0 + v[0] / 100.0;
            let bleed = v[1];
            let skin = v[2] / 100.0;
            let hard = v[3] > 0.5;
            // chroma in YCbCr, scaled, optionally blurred (bleed)
            let mut chroma = Img::new(img.w, img.h);
            chroma.px.par_iter_mut().zip(img.px.par_iter()).for_each(|(c, p)| {
                let a = p[3];
                if a > 1e-6 {
                    let s = [p[0] / a, p[1] / a, p[2] / a];
                    let y = luma(&s);
                    *c = [(s[0] - y) * a, (s[1] - y) * a, (s[2] - y) * a, a];
                }
            });
            if bleed > 0.3 {
                crate::img::gaussian_blur(&mut chroma, bleed, bleed * 0.5);
            }
            img.px.par_iter_mut().zip(chroma.px.par_iter()).for_each(|(p, c)| {
                let a = p[3];
                if a <= 1e-6 {
                    return;
                }
                let s = [p[0] / a, p[1] / a, p[2] / a];
                let y = luma(&s);
                let ca = c[3].max(1e-6);
                let keep = 1.0 - skin * skin_weight(s);
                let k = 1.0 + (amt - 1.0) * keep;
                for i in 0..3 {
                    let mut o = y + c[i] / ca * k;
                    o = if hard { o.clamp(0.0, 1.0) } else { soft_clip(o) };
                    p[i] = o * a;
                }
            });
        }
        _ => {}
    }
}

fn soft_clip(x: f32) -> f32 {
    if x < 0.0 {
        0.0
    } else if x <= 0.85 {
        x
    } else {
        0.85 + 0.15 * (1.0 - (-(x - 0.85) / 0.15).exp())
    }
}

fn skin_weight(c: [f32; 3]) -> f32 {
    let (r, g, b) = (c[0] * 255.0, c[1] * 255.0, c[2] * 255.0);
    let cb = 128.0 - 0.168_736 * r - 0.331_264 * g + 0.5 * b;
    let cr = 128.0 + 0.5 * r - 0.418_688 * g - 0.081_312 * b;
    let soft = |v: f32, lo: f32, hi: f32, f: f32| ((v - lo) / f).clamp(0.0, 1.0) * ((hi - v) / f).clamp(0.0, 1.0);
    soft(cb, 77.0, 127.0, 8.0) * soft(cr, 133.0, 173.0, 8.0)
}

/// Distance-like value of the iris shape: < 1 inside, 1 on the edge.
fn iris(x: f32, y: f32, kind: u32) -> f32 {
    let r = (x * x + y * y).sqrt();
    match kind {
        1 | 2 => {
            let n = if kind == 1 { 6.0 } else { 8.0 };
            let seg = std::f32::consts::TAU / n;
            let a = y.atan2(x) + 0.26;
            r * ((a.rem_euclid(seg)) - seg / 2.0).cos() / (seg / 2.0).cos()
        }
        // cat's eye: round iris clipped by the lens barrel (an offset circle)
        3 => r.max(((x - 0.45).powi(2) + y * y).sqrt() / 1.15),
        _ => r,
    }
}

/// The gather kernel for an iris of radius `r` (in the working size):
/// taps with an anti-aliased edge and a slightly brighter rim.
pub(crate) fn defocus_taps(r: f32, kind: u32) -> Vec<(i32, i32, f32)> {
    let ri = r.ceil() as i32 + 1;
    let mut taps: Vec<(i32, i32, f32)> = Vec::new();
    for dy in -ri..=ri {
        for dx in -ri..=ri {
            let d = iris(dx as f32 / r, dy as f32 / r, kind) * r;
            let wgt = (r + 0.5 - d).clamp(0.0, 1.0);
            if wgt > 0.0 {
                let rim = 1.0 + 0.35 * (d / r).clamp(0.0, 1.0).powi(6);
                taps.push((dx, dy, wgt * rim));
            }
        }
    }
    taps
}

/// Size of the working copy for a defocus radius (kernel radius ≤ ~6 px).
pub(crate) fn defocus_size(w: usize, h: usize, radius: f32) -> (usize, usize) {
    let f = (6.0 / radius).min(1.0);
    (((w as f32 * f).round() as usize).max(8).min(w), ((h as f32 * f).round() as usize).max(8).min(h))
}

/// Lens defocus: gather blur with an iris-shaped kernel in linear light,
/// highlights boosted so they bloom into bokeh discs.
fn defocus(img: &mut Img, radius: f32, kind: u32, bokeh: f32, sharp: f32, fringe: f32, _scale: f32) {
    if radius < 0.4 {
        return;
    }
    let (w, h) = (img.w, img.h);
    // work on a smaller copy for big radii (kernel radius ≤ ~6 px)
    let (sw, sh) = defocus_size(w, h, radius);
    let kf = sw as f32 / w as f32;
    let small = if sw == w { img.clone() } else { img.resized(sw, sh) };
    let r = (radius * kf).max(0.5);
    // linear light, highlights pushed above 1 so they keep their energy
    let lin: Vec<[f32; 4]> = small
        .px
        .par_iter()
        .map(|p| {
            let a = p[3];
            if a <= 1e-6 {
                return [0.0; 4];
            }
            let s = [p[0] / a, p[1] / a, p[2] / a];
            let l = luma(&s);
            let boost = 1.0 + bokeh * 7.0 * ((l - 0.7) / 0.3).clamp(0.0, 1.0).powi(2);
            [s[0].powf(2.2) * boost * a, s[1].powf(2.2) * boost * a, s[2].powf(2.2) * boost * a, a]
        })
        .collect();
    let taps = defocus_taps(r, kind);
    let total: f32 = taps.iter().map(|t| t.2).sum();
    let fr = 1.0 + fringe * 0.12;
    let mut out = vec![[0.0f32; 4]; sw * sh];
    out.par_chunks_mut(sw).enumerate().for_each(|(y, row)| {
        for (x, o) in row.iter_mut().enumerate() {
            let mut acc = [0.0f32; 4];
            for &(dx, dy, wgt) in &taps {
                let at = |k: f32| {
                    let xx = (x as f32 + dx as f32 * k).round().clamp(0.0, (sw - 1) as f32) as usize;
                    let yy = (y as f32 + dy as f32 * k).round().clamp(0.0, (sh - 1) as f32) as usize;
                    lin[yy * sw + xx]
                };
                let g = at(1.0);
                acc[1] += g[1] * wgt;
                acc[3] += g[3] * wgt;
                if fringe > 0.0 {
                    // red spreads a little wider than blue: coloured bokeh edges
                    acc[0] += at(fr)[0] * wgt;
                    acc[2] += at(1.0 / fr)[2] * wgt;
                } else {
                    acc[0] += g[0] * wgt;
                    acc[2] += g[2] * wgt;
                }
            }
            let a = acc[3] / total;
            if a <= 1e-6 {
                continue;
            }
            let mut c = [0.0f32; 3];
            for i in 0..3 {
                c[i] = (acc[i] / total / a).max(0.0).powf(1.0 / 2.2).min(1.0);
            }
            *o = [c[0] * a, c[1] * a, c[2] * a, a];
        }
    });
    let blurred = Img { w: sw, h: sh, px: out };
    let (sx, sy) = (sw as f32 / w as f32, sh as f32 / h as f32);
    let same = sw == w && sh == h;
    img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            let b = if same { blurred.px[y * w + x] } else { blurred.sample_clamped((x as f32 + 0.5) * sx, (y as f32 + 0.5) * sy) };
            // sharp area: a soft ellipse in the middle stays in focus
            let k = if sharp > 0.0 {
                let dx = (x as f32 + 0.5) / w as f32 * 2.0 - 1.0;
                let dy = (y as f32 + 0.5) / h as f32 * 2.0 - 1.0;
                let d = (dx * dx + dy * dy).sqrt();
                let t = ((d - sharp) / 0.35).clamp(0.0, 1.0);
                t * t * (3.0 - 2.0 * t)
            } else {
                1.0
            };
            for i in 0..4 {
                p[i] += (b[i] - p[i]) * k;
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

    #[test]
    fn defocus_turns_a_point_into_a_bright_disc() {
        let mut im = Img::filled(64, 64, [0.0, 0.0, 0.0, 1.0]);
        im.px[32 * 64 + 32] = [1.0, 1.0, 1.0, 1.0];
        let mut e = Effect::new(EffectKind::LensDefocus);
        e.params[0] = crate::keyframe::Anim::new(6.0);
        e.params[4] = crate::keyframe::Anim::new(0.0);
        apply(&e, &mut im, &cx());
        // flat-topped disc: similar brightness at the centre and 4 px away, nothing at 9 px
        let (c, mid, out) = (im.get(32, 32)[0], im.get(36, 32)[0], im.get(41, 32)[0]);
        assert!(c > 0.05 && mid > c * 0.6, "c {c} mid {mid}");
        assert!(out < 0.01, "out {out}");
    }

    #[test]
    fn colour_effects_behave() {
        let px = [0.6, 0.4, 0.3, 1.0];
        let run = |k: EffectKind, set: &[(usize, f32)]| {
            let mut im = Img::filled(4, 4, px);
            let mut e = Effect::new(k);
            for (i, v) in set {
                e.params[*i] = crate::keyframe::Anim::new(*v);
            }
            apply(&e, &mut im, &cx());
            im.get(1, 1)
        };
        let sat = |p: [f32; 4]| p[0].max(p[1]).max(p[2]) - p[0].min(p[1]).min(p[2]);
        assert!(sat(run(EffectKind::Oversaturate, &[])) > sat(px) * 1.8);
        let dark = |v: f32| {
            let mut im = Img::filled(1, 1, [v, v, v, 1.0]);
            apply(&Effect::new(EffectKind::OverContrast), &mut im, &cx());
            im.get(0, 0)[0]
        };
        assert!(dark(0.12) < 0.02 && dark(0.88) > 0.98 && (dark(0.5) - 0.5).abs() < 0.05);
        // neutral settings leave the image alone
        let n = run(EffectKind::ColorAdjust, &[]);
        assert!((n[0] - px[0]).abs() < 1e-3 && (n[2] - px[2]).abs() < 1e-3);
        // 120° hue shift moves the red-dominant pixel to green-dominant, brightness kept
        let h = run(EffectKind::HueTint, &[(0, 120.0), (1, 0.0)]);
        assert!(h[1] > h[0] && h[1] > h[2]);
        assert!((luma(&[h[0], h[1], h[2]]) - luma(&[px[0], px[1], px[2]])).abs() < 0.03);
    }
}

/// Visual check: `FX_IN=in.rgba FX_W=800 FX_H=… FX_OUT=dir cargo test fx_gallery -- --ignored`.
#[cfg(test)]
mod gallery {
    use crate::effects::{Effect, EffectKind as K, FxCtx, apply};
    use crate::img::Img;

    #[test]
    #[ignore]
    fn fx_gallery() {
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
            ("defocus", set(K::LensDefocus, &[])),
            ("defocus_hex", set(K::LensDefocus, &[(0, 30.0), (1, 1.0), (3, 25.0)])),
            ("oversat", set(K::Oversaturate, &[])),
            ("overcon", set(K::OverContrast, &[])),
            ("huetint", set(K::HueTint, &[(0, 40.0)])),
            ("coloradj", set(K::ColorAdjust, &[(0, -20.0), (1, 25.0), (2, 5.0), (3, 30.0), (4, 25.0)])),
            ("oldfilm", set(K::OldFilm, &[])),
            ("oldfilm_color", set(K::OldFilm, &[(1, 2.0)])),
            ("halftone", set(K::Halftone, &[])),
            ("halftone_cmyk", set(K::Halftone, &[(0, 7.0), (1, 1.0)])),
        ];
        for (name, e) in list {
            let mut im = src.clone();
            let t0 = std::time::Instant::now();
            apply(&e, &mut im, &FxCtx { local_t: 0.0, time: 3.37, scale: 1.0 });
            println!("{name}: {:?}", t0.elapsed());
            std::fs::write(format!("{out}/{name}.rgba"), im.to_rgba8()).unwrap();
        }
    }
}
