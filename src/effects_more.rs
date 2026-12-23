//! Pro colour & finishing effects (Lightroom / Resolve / Red Giant style):
//! shadows & highlights, clarity, dehaze, HSL secondary, colour replace,
//! lens distortion, neon edges, tile, polar coordinates, strobe and dither.

use crate::effects::{EffectCategory, EffectKind, FxCtx, ParamDef, hsl_to_rgb, rand01, rgb_to_hsl};
use crate::img::{self, Img, luma};
use rayon::prelude::*;
use std::f32::consts::{PI, TAU};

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
        ShadowsHighlights => "Shadows / Highlights",
        Clarity => "Clarity (Local Contrast)",
        Dehaze => "Dehaze",
        SelectiveColor => "HSL Secondary (Selective Color)",
        ColorReplace => "Color Replace",
        LensDistortion => "Lens Distortion",
        NeonEdges => "Neon Edges",
        Tile => "Tile / Motion Tile",
        PolarCoordinates => "Polar Coordinates",
        Strobe => "Strobe Light",
        Dither => "Retro Dither",
        LowFrameRate => "Low Frame Rate",
        NodeGraph => "Node Graph",
        k => crate::effects_pro::label(k),
    }
}

pub fn category(k: EffectKind) -> EffectCategory {
    use EffectKind::*;
    match k {
        ShadowsHighlights | Clarity | Dehaze | SelectiveColor | ColorReplace => EffectCategory::Color,
        LensDistortion | Tile | PolarCoordinates => EffectCategory::Distort,
        NeonEdges => EffectCategory::Light,
        Strobe => EffectCategory::Stylize,
        Dither => EffectCategory::Retro,
        LowFrameRate => EffectCategory::Stylize,
        NodeGraph => EffectCategory::Stylize,
        k => crate::effects_pro::category(k),
    }
}

pub fn params(k: EffectKind) -> &'static [ParamDef] {
    use EffectKind::*;
    match k {
        ShadowsHighlights => pd!(p("Shadows", -100.0, 100.0, 35.0), p("Highlights", -100.0, 100.0, -30.0), p("Midtone Contrast", -100.0, 100.0, 0.0), px("Radius", 0.0, 120.0, 30.0)),
        Clarity => pd!(p("Amount", -100.0, 100.0, 40.0), px("Radius", 2.0, 150.0, 40.0)),
        Dehaze => pd!(p("Amount", -100.0, 100.0, 40.0), px("Radius", 2.0, 80.0, 15.0)),
        SelectiveColor => pd!(
            p("Hue Center", 0.0, 360.0, 30.0),
            p("Hue Range", 1.0, 180.0, 30.0),
            p("Softness", 0.0, 90.0, 20.0),
            p("Hue Shift", -180.0, 180.0, 0.0),
            p("Saturation", -100.0, 100.0, 30.0),
            p("Lightness", -100.0, 100.0, 0.0),
            p("Show Mask", 0.0, 1.0, 0.0),
        ),
        ColorReplace => pd!(p("Tolerance", 1.0, 180.0, 25.0), p("Softness", 0.0, 90.0, 15.0), p("Amount", 0.0, 100.0, 100.0)),
        LensDistortion => pd!(p("Curvature", -100.0, 100.0, 30.0), p("Zoom %", 50.0, 200.0, 100.0), px("Fringing", 0.0, 30.0, 0.0)),
        NeonEdges => pd!(p("Edge Strength", 0.0, 400.0, 160.0), px("Glow Radius", 0.0, 60.0, 10.0), p("Keep Image %", 0.0, 100.0, 15.0), p("Hue Cycle", 0.0, 2.0, 0.0)),
        Tile => pd!(p("Tiles X", 1.0, 16.0, 3.0), p("Tiles Y", 1.0, 16.0, 3.0), p("Mirror Edges", 0.0, 1.0, 1.0), p("Phase X", -1.0, 1.0, 0.0), p("Phase Y", -1.0, 1.0, 0.0)),
        PolarCoordinates => pd!(p("Amount %", 0.0, 100.0, 100.0), p("Mode", 0.0, 1.0, 0.0), p("Rotate", -180.0, 180.0, 0.0)),
        Strobe => pd!(p("Rate (Hz)", 0.2, 30.0, 6.0), p("Duty %", 1.0, 99.0, 35.0), p("Mode", 0.0, 2.0, 0.0), p("Strength", 0.0, 100.0, 85.0)),
        LowFrameRate => pd!(p("Frame Rate", 1.0, 30.0, 8.0), p("Stutter %", 0.0, 100.0, 0.0)),
        Dither => pd!(p("Levels", 2.0, 16.0, 4.0), px("Pixel Size", 1.0, 20.0, 3.0), p("Pattern", 0.0, 1.0, 0.0), p("Monochrome", 0.0, 1.0, 0.0)),
        k => crate::effects_pro::params(k),
    }
}

pub fn color_param(k: EffectKind) -> Option<(&'static str, [f32; 4])> {
    use EffectKind::*;
    match k {
        ColorReplace => Some(("Source Color", [0.9, 0.15, 0.1, 1.0])),
        NeonEdges => Some(("Neon Color", [0.2, 0.9, 1.0, 1.0])),
        Strobe => Some(("Flash Color", [1.0, 1.0, 1.0, 1.0])),
        k => crate::effects_pro::color_param(k),
    }
}

pub fn color_param2(k: EffectKind) -> Option<(&'static str, [f32; 4])> {
    match k {
        EffectKind::ColorReplace => Some(("New Color", [0.1, 0.4, 1.0, 1.0])),
        k => crate::effects_pro::color_param2(k),
    }
}

pub fn description(k: EffectKind) -> &'static str {
    use EffectKind::*;
    match k {
        ShadowsHighlights => "Recover detail: lift dark areas and pull back bright ones using local brightness.",
        Clarity => "Boost (or soften) local mid-tone contrast for punchy, detailed images.",
        Dehaze => "Remove atmospheric haze (positive) or add a misty look (negative).",
        SelectiveColor => "Grade one hue range only: shift its hue, saturation and lightness (Resolve HSL qualifier).",
        ColorReplace => "Swap one colour for another while keeping shading.",
        LensDistortion => "Barrel / pincushion lens curvature with chromatic fringing.",
        NeonEdges => "Glowing neon outlines traced from the image edges.",
        Tile => "Repeat the image in a grid, optionally mirrored (AE Motion Tile).",
        PolarCoordinates => "Wrap the image into a circle (tiny planet) or unwrap it.",
        Strobe => "Flashing strobe: mode 0 flash colour, 1 blink transparent, 2 invert.",
        NodeGraph => "Node-based compositing: chain, branch and merge effects, mattes, transforms and motion graphics. Edit it in the Effects Creator.",
        LowFrameRate => "Plays the clip at a lower frame rate: each frame is held (stop-motion, anime, choppy security-camera look). Stutter makes the holds uneven, like hand animation.",
        Dither => "Ordered (Bayer) or noise dithering with a reduced palette — 8-bit console look.",
        k => crate::effects_pro::description(k),
    }
}

fn straight(p: &[f32; 4]) -> [f32; 3] {
    let a = p[3].max(1e-6);
    [p[0] / a, p[1] / a, p[2] / a]
}

/// Blurred luminance of the image (straight), stored in channel 0.
fn blurred_luma(img: &Img, sigma: f32) -> Img {
    let mut l = Img::new(img.w, img.h);
    l.px.par_iter_mut().zip(img.px.par_iter()).for_each(|(o, p)| {
        let v = luma(&straight(p));
        *o = [v, v, v, 1.0];
    });
    if sigma > 0.3 {
        img::gaussian_blur(&mut l, sigma, sigma);
    }
    l
}

fn sobel(img: &Img, x: usize, y: usize) -> f32 {
    let g = |dx: isize, dy: isize| {
        let p = img.get_c(x as isize + dx, y as isize + dy);
        luma(&[p[0], p[1], p[2]])
    };
    let gx = -g(-1, -1) - 2.0 * g(-1, 0) - g(-1, 1) + g(1, -1) + 2.0 * g(1, 0) + g(1, 1);
    let gy = -g(-1, -1) - 2.0 * g(0, -1) - g(1, -1) + g(-1, 1) + 2.0 * g(0, 1) + g(1, 1);
    (gx * gx + gy * gy).sqrt()
}

pub fn apply(k: EffectKind, v: &[f32], col: [f32; 4], col2: [f32; 4], img: &mut Img, cx: &FxCtx) {
    use EffectKind::*;
    let (w, h) = (img.w, img.h);
    let (fw, fh) = (w as f32, h as f32);
    let t = cx.time as f32;
    match k {
        ShadowsHighlights => {
            let (sh, hi, mid) = (v[0] / 100.0, v[1] / 100.0, v[2] / 100.0);
            let base = blurred_luma(img, v[3] * 0.5);
            img.map_straight(|c, x, y| {
                let bl = base.px[y * w + x][0];
                let sw = (1.0 - bl).powi(2);
                let hw = bl.powi(2);
                let l = luma(c);
                let mut nl = l + sh * sw * if sh > 0.0 { (1.0 - l) * 0.8 } else { l * 0.8 };
                nl = nl + hi * hw * if hi < 0.0 { nl * 0.7 } else { (1.0 - nl) * 0.7 };
                if mid != 0.0 {
                    nl = 0.5 + (nl - 0.5) * (1.0 + mid * 0.8 * (1.0 - (2.0 * nl - 1.0).abs()));
                }
                let k = if l > 1e-4 { nl / l } else { 1.0 };
                for ch in c.iter_mut() {
                    *ch = if l > 1e-4 { *ch * k } else { nl };
                }
            });
        }
        Clarity => {
            let amt = v[0] / 100.0;
            let base = blurred_luma(img, v[1] * 0.5);
            img.map_straight(|c, x, y| {
                let l = luma(c);
                let bl = base.px[y * w + x][0];
                let midw = 1.0 - (2.0 * l - 1.0).powi(2);
                let d = (l - bl) * amt * 1.5 * midw;
                for ch in c.iter_mut() {
                    *ch += d;
                }
            });
        }
        Dehaze => {
            let amt = v[0] / 100.0;
            if amt >= 0.0 {
                // dark channel prior (simplified, haze colour = white-ish)
                let mut dark = Img::new(w, h);
                dark.px.par_iter_mut().zip(img.px.par_iter()).for_each(|(o, p)| {
                    let s = straight(p);
                    let m = s[0].min(s[1]).min(s[2]);
                    *o = [m, m, m, 1.0];
                });
                let sig = v[1] * 0.5;
                if sig > 0.3 {
                    img::gaussian_blur(&mut dark, sig, sig);
                }
                let air = 0.95f32;
                img.map_straight(|c, x, y| {
                    let d = dark.px[y * w + x][0];
                    let tr = (1.0 - amt * 0.9 * d / air).max(0.15);
                    for ch in c.iter_mut() {
                        *ch = (*ch - air) / tr + air;
                    }
                });
            } else {
                let a = -amt;
                img.map_straight(|c, _, y| {
                    let k = a * (0.55 + 0.25 * (1.0 - y as f32 / fh));
                    for ch in c.iter_mut() {
                        *ch += (0.85 - *ch) * k;
                    }
                });
            }
        }
        LensDistortion => {
            let k1 = v[0] / 100.0 * 0.5;
            let zoom = 100.0 / v[1].max(1.0);
            let fr = v[2] * cx.scale;
            let src = img.clone();
            let (cxp, cyp) = (fw / 2.0, fh / 2.0);
            let norm = (cxp * cxp + cyp * cyp).sqrt();
            img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                for (x, o) in row.iter_mut().enumerate() {
                    let dx = (x as f32 + 0.5 - cxp) / norm;
                    let dy = (y as f32 + 0.5 - cyp) / norm;
                    let r2 = dx * dx + dy * dy;
                    let f = (1.0 + k1 * r2) * zoom;
                    let sx = cxp + dx * f * norm;
                    let sy = cyp + dy * f * norm;
                    if fr > 0.0 {
                        let r = r2.sqrt().max(1e-4);
                        let (ux, uy) = (dx / r * fr * r, dy / r * fr * r);
                        let a = src.sample(sx + ux, sy + uy);
                        let g = src.sample(sx, sy);
                        let b = src.sample(sx - ux, sy - uy);
                        *o = [a[0], g[1], b[2], g[3].max(a[3]).max(b[3])];
                    } else {
                        *o = src.sample(sx, sy);
                    }
                }
            });
        }
        NeonEdges => {
            let strength = v[0] / 100.0;
            let keep = v[2] / 100.0;
            let src = img.clone();
            let mut edges = Img::new(w, h);
            let hue_cycle = v[3];
            edges.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                for (x, o) in row.iter_mut().enumerate() {
                    let e = (sobel(&src, x, y) * strength).clamp(0.0, 1.0);
                    let c = if hue_cycle > 0.0 {
                        let (hh, s, l) = rgb_to_hsl([col[0], col[1], col[2]]);
                        hsl_to_rgb((hh + x as f32 / fw * hue_cycle + t * 0.2 * hue_cycle).rem_euclid(1.0), s.max(0.6), l.clamp(0.4, 0.7))
                    } else {
                        [col[0], col[1], col[2]]
                    };
                    *o = [c[0] * e, c[1] * e, c[2] * e, e];
                }
            });
            let mut glow = edges.clone();
            let sig = v[1];
            if sig > 0.3 {
                img::gaussian_blur(&mut glow, sig, sig);
            }
            img.px.par_iter_mut().enumerate().for_each(|(i, o)| {
                let base = [o[0] * keep, o[1] * keep, o[2] * keep];
                let a = o[3];
                let e = edges.px[i];
                let g = glow.px[i];
                let mut c = [0.0; 3];
                for k in 0..3 {
                    c[k] = (base[k] + e[k] + g[k] * 1.6).min(a.max(e[3]).max(1.0));
                }
                let na = a.max(e[3]).max((g[3] * 1.6).min(1.0));
                *o = [c[0].min(na), c[1].min(na), c[2].min(na), na];
            });
        }
        Tile => {
            let (nx, ny) = (v[0].max(1.0), v[1].max(1.0));
            let mirror = v[2] >= 0.5;
            let (phx, phy) = (v[3], v[4]);
            let src = img.clone();
            let wrap = |u: f32, n: f32| {
                let s = u * n;
                let cell = s.floor();
                let f = s - cell;
                if mirror && (cell as i64).rem_euclid(2) == 1 { 1.0 - f } else { f }
            };
            img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                for (x, o) in row.iter_mut().enumerate() {
                    let u = (x as f32 + 0.5) / fw + phx / nx;
                    let vv = (y as f32 + 0.5) / fh + phy / ny;
                    *o = src.sample_clamped(wrap(u, nx) * fw, wrap(vv, ny) * fh);
                }
            });
        }
        PolarCoordinates => {
            let amt = v[0] / 100.0;
            let to_polar = v[1] < 0.5;
            let rot = v[2].to_radians();
            let src = img.clone();
            let (cxp, cyp) = (fw / 2.0, fh / 2.0);
            let rmax = cxp.min(cyp);
            img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                for (x, o) in row.iter_mut().enumerate() {
                    let (xf, yf) = (x as f32 + 0.5, y as f32 + 0.5);
                    let (sx, sy) = if to_polar {
                        // tiny planet: angle → x, radius → y (bottom = centre)
                        let dx = xf - cxp;
                        let dy = yf - cyp;
                        let a = (dx.atan2(-dy) + rot).rem_euclid(TAU) / TAU;
                        let r = (dx * dx + dy * dy).sqrt() / rmax;
                        (a * fw, (1.0 - r) * fh)
                    } else {
                        let a = xf / fw * TAU - rot;
                        let r = (1.0 - yf / fh) * rmax;
                        (cxp + a.sin() * r, cyp - a.cos() * r)
                    };
                    let px = xf + (sx - xf) * amt;
                    let py = yf + (sy - yf) * amt;
                    *o = if to_polar { src.sample_clamped(px.rem_euclid(fw), py) } else { src.sample(px, py) };
                }
            });
            let _ = PI;
        }
        Strobe => {
            let rate = v[0].max(0.01);
            let duty = v[1] / 100.0;
            let on = (t * rate).fract() < duty;
            if !on {
                return;
            }
            let s = v[3] / 100.0;
            match v[2].round() as i32 {
                1 => img.px.par_iter_mut().for_each(|p| {
                    for c in p.iter_mut() {
                        *c *= 1.0 - s;
                    }
                }),
                2 => img.px.par_iter_mut().for_each(|p| {
                    for c in 0..3 {
                        let inv = p[3] - p[c];
                        p[c] += (inv - p[c]) * s;
                    }
                }),
                _ => img.px.par_iter_mut().for_each(|p| {
                    for c in 0..3 {
                        p[c] += (col[c] * p[3] - p[c]) * s;
                    }
                }),
            }
        }
        Dither => {
            const BAYER: [[f32; 4]; 4] = [[0.0, 8.0, 2.0, 10.0], [12.0, 4.0, 14.0, 6.0], [3.0, 11.0, 1.0, 9.0], [15.0, 7.0, 13.0, 5.0]];
            let levels = v[0].round().max(2.0) - 1.0;
            let ps = v[1].max(1.0).round() as usize;
            let noise = v[2] >= 0.5;
            let mono = v[3] >= 0.5;
            let src = img.clone();
            img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                for (x, o) in row.iter_mut().enumerate() {
                    let (bx, by) = (x / ps, y / ps);
                    let p = src.px[(by * ps + ps / 2).min(h - 1) * w + (bx * ps + ps / 2).min(w - 1)];
                    let a = p[3];
                    if a <= 1e-6 {
                        *o = [0.0; 4];
                        continue;
                    }
                    let mut c = straight(&p);
                    if mono {
                        c = [luma(&c); 3];
                    }
                    let th = if noise { rand01(bx as u32, by as u32, 99) } else { (BAYER[by % 4][bx % 4] + 0.5) / 16.0 } - 0.5;
                    for ch in c.iter_mut() {
                        *ch = ((*ch * levels + th).round() / levels).clamp(0.0, 1.0);
                    }
                    *o = [c[0] * a, c[1] * a, c[2] * a, a];
                }
            });
        }
        k => crate::effects_pro::apply(k, v, col, col2, img, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::Effect;

    fn ramp() -> Img {
        let mut im = Img::new(40, 24);
        for (i, p) in im.px.iter_mut().enumerate() {
            let u = (i % 40) as f32 / 40.0;
            *p = [u, 0.3 + 0.4 * u, 1.0 - u, 1.0];
        }
        im
    }

    #[test]
    fn new_effects_change_the_image() {
        let cx = FxCtx { local_t: 0.0, time: 0.01, scale: 0.05 };
        for k in [EffectKind::ShadowsHighlights, EffectKind::Clarity, EffectKind::Dehaze, EffectKind::LensDistortion, EffectKind::NeonEdges, EffectKind::Tile, EffectKind::PolarCoordinates, EffectKind::Strobe, EffectKind::Dither] {
            let mut im = ramp();
            crate::effects::apply(&Effect::new(k), &mut im, &cx);
            let base = ramp();
            let diff: f32 = im.px.iter().zip(base.px.iter()).map(|(a, b)| (0..4).map(|i| (a[i] - b[i]).abs()).sum::<f32>()).sum();
            assert!(diff > 0.01, "{k:?} did nothing");
            assert!(im.px.iter().all(|p| p.iter().all(|c| c.is_finite() && *c >= -1e-4 && *c <= 1.0 + 1e-3)), "{k:?} out of range");
        }
    }

    #[test]
    fn selective_color_only_touches_its_hue() {
        let mut im = Img::new(2, 1);
        im.px[0] = [1.0, 0.0, 0.0, 1.0]; // red
        im.px[1] = [0.0, 0.0, 1.0, 1.0]; // blue
        let mut e = Effect::new(EffectKind::SelectiveColor);
        e.params[0] = crate::keyframe::Anim::new(0.0); // red
        e.params[3] = crate::keyframe::Anim::new(120.0); // shift hue
        crate::effects::apply(&e, &mut im, &FxCtx { local_t: 0.0, time: 0.0, scale: 1.0 });
        assert!(im.px[0][1] > 0.5, "red should become green-ish: {:?}", im.px[0]);
        assert_eq!(im.px[1], [0.0, 0.0, 1.0, 1.0]);
    }
}
