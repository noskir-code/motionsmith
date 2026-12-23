//! Per-pixel colour operations, and running a chain of them in one pass.
//!
//! Effects that only look at one pixel at a time (exposure, contrast, hue,
//! levels, lift/gamma/gain, colour wheels, LUTs…) are described here once.
//! A run of them in a clip's effect stack is fused: the image is read and
//! written once for the whole run instead of once per effect, on the CPU
//! ([`run`]) and on the GPU (the same maths in `gpu/compose.wgsl`).

use crate::effects::{Effect, EffectKind, FxCtx, hsl_to_rgb, rgb_to_hsl, sepia};
use crate::grading::Lut3d;
use crate::img::{Img, luma};
use rayon::prelude::*;
use std::sync::Arc;

/// One colour operation on straight (un-premultiplied) RGB.
#[derive(Clone, Debug)]
pub enum PixelOp {
    BrightnessContrast { b: f32, k: f32 },
    Exposure { gain: f32, off: f32, g: f32 },
    HueSaturation { hue: f32, sat: f32, light: f32 },
    Vibrance { amt: f32 },
    Temperature { t: f32, tint: f32 },
    Levels { ib: f32, iw: f32, g: f32, ob: f32, ow: f32 },
    LiftGammaGain { lift: f32, gamma: f32, gain: f32 },
    Tint { amt: f32, col: [f32; 3] },
    BlackWhite { amt: f32 },
    Sepia { amt: f32 },
    Invert { amt: f32 },
    Posterize { n: f32 },
    Threshold { lv: f32 },
    Wheels { lift: [f32; 3], exps: [f32; 3], gain: [f32; 3], offset: [f32; 3], contrast: f32, pivot: f32, sat: f32 },
    Lut { lut: Arc<Lut3d>, amount: f32 },
    Thermal { amt: f32 },
    FadeMatte { fade: f32, warm: f32, des: f32 },
    /// `hi` at white, `lo` at black.
    Duotone { amt: f32, k: f32, hi: [f32; 3], lo: [f32; 3] },
    ColorSplash { kh: f32, tol: f32, soft: f32 },
    SelectiveColor { center: f32, range: f32, soft: f32, shift: f32, sat: f32, light: f32, show: bool },
    ColorReplace { tol: f32, soft: f32, amt: f32, sh: f32, ss: f32, th: f32, ts: f32, tl: f32 },
    OverContrast { amt: f32, pivot: f32, crush: f32, blow: f32, keep: bool, slope: f32 },
    HueTint { hue: f32, amt: f32, keep: bool, col: [f32; 3], tl: f32 },
    ColorAdjust { hue: f32, tint: f32, light: f32, sat: f32, ck: f32, col: [f32; 3], tl: f32 },
}

/// Thermal camera palette, dark to hot.
pub const THERMAL: [[f32; 3]; 6] = [[0.0, 0.0, 0.1], [0.1, 0.0, 0.6], [0.7, 0.0, 0.7], [1.0, 0.2, 0.0], [1.0, 0.85, 0.0], [1.0, 1.0, 1.0]];

fn hue_dist(a: f32, b: f32) -> f32 {
    let d = (a - b).rem_euclid(360.0);
    d.min(360.0 - d)
}

/// Hue rotation that keeps luminance (rotation around the grey axis).
pub fn rotate_hue(c: [f32; 3], turns: f32) -> [f32; 3] {
    let (h, s, l) = rgb_to_hsl(c);
    let o = hsl_to_rgb((h + turns).rem_euclid(1.0), s, l);
    // restore perceived brightness, which HSL rotation changes
    let (l0, l1) = (luma(&c), luma(&o).max(1e-4));
    let k = (l0 / l1).min(4.0);
    [o[0] * k, o[1] * k, o[2] * k]
}

impl PixelOp {
    /// The operation for an effect with evaluated parameters `v`, if the
    /// effect is a per-pixel colour operation.
    pub fn new(e: &Effect, v: &[f32]) -> Option<PixelOp> {
        use EffectKind::*;
        let col = e.color;
        Some(match e.kind {
            BrightnessContrast => {
                let c = v[1] / 100.0;
                PixelOp::BrightnessContrast { b: v[0] / 100.0 * 0.5, k: if c >= 0.0 { 1.0 / (1.0 - c * 0.99) } else { 1.0 + c } }
            }
            Exposure => PixelOp::Exposure { gain: 2f32.powf(v[0]), off: v[1], g: 1.0 / v[2].max(0.01) },
            HueSaturation => PixelOp::HueSaturation { hue: v[0], sat: 1.0 + v[1] / 100.0, light: v[2] / 100.0 },
            Vibrance => PixelOp::Vibrance { amt: v[0] / 100.0 },
            Temperature => PixelOp::Temperature { t: v[0] / 100.0 * 0.25, tint: v[1] / 100.0 * 0.2 },
            Levels => {
                let ib = v[0] / 255.0;
                PixelOp::Levels { ib, iw: (v[1] / 255.0).max(ib + 1e-3), g: 1.0 / v[2].max(0.01), ob: v[3] / 255.0, ow: v[4] / 255.0 }
            }
            LiftGammaGain => PixelOp::LiftGammaGain { lift: v[0], gamma: 1.0 / v[1].max(0.01), gain: v[2] },
            Tint => PixelOp::Tint { amt: v[0] / 100.0, col: [col[0], col[1], col[2]] },
            BlackWhite => PixelOp::BlackWhite { amt: v[0] / 100.0 },
            Sepia => PixelOp::Sepia { amt: v[0] / 100.0 },
            Invert => PixelOp::Invert { amt: v[0] / 100.0 },
            Posterize => PixelOp::Posterize { n: v[0].round().max(2.0) - 1.0 },
            Threshold => PixelOp::Threshold { lv: v[0] / 255.0 },
            ColorWheels => {
                if v.len() < 18 {
                    return None;
                }
                let gamma = [v[4] + v[7], v[5] + v[7], v[6] + v[7]];
                PixelOp::Wheels {
                    lift: [v[0] + v[3], v[1] + v[3], v[2] + v[3]],
                    exps: gamma.map(|g| 2f32.powf(-g * 2.0)),
                    gain: [1.0 + v[8] + v[11], 1.0 + v[9] + v[11], 1.0 + v[10] + v[11]],
                    offset: [v[12], v[13], v[14]],
                    contrast: v[15],
                    pivot: v[16],
                    sat: v[17],
                }
            }
            Lut => PixelOp::Lut { lut: crate::grading::load_lut(e.file.as_deref()?).ok()?, amount: (v[0] / 100.0).clamp(0.0, 1.0) },
            Thermal => PixelOp::Thermal { amt: v[0] / 100.0 },
            FadeMatte => PixelOp::FadeMatte { fade: v[0] / 100.0, warm: v[1] / 100.0, des: v[2] / 100.0 },
            Duotone => {
                let c2 = e.color2;
                PixelOp::Duotone { amt: v[0] / 100.0, k: 1.0 + v[1] / 100.0, hi: [col[0], col[1], col[2]], lo: [c2[0], c2[1], c2[2]] }
            }
            ColorSplash => PixelOp::ColorSplash { kh: rgb_to_hsl([col[0], col[1], col[2]]).0, tol: v[0] / 360.0, soft: (v[1] / 360.0).max(1e-3) },
            SelectiveColor => PixelOp::SelectiveColor { center: v[0], range: v[1], soft: v[2].max(0.01), shift: v[3] / 360.0, sat: v[4] / 100.0, light: v[5] / 100.0, show: v[6] >= 0.5 },
            ColorReplace => {
                let c2 = e.color2;
                let (sh, ss, _) = rgb_to_hsl([col[0], col[1], col[2]]);
                let (th, ts, tl) = rgb_to_hsl([c2[0], c2[1], c2[2]]);
                PixelOp::ColorReplace { tol: v[0], soft: v[1].max(0.01), amt: v[2] / 100.0, sh, ss, th, ts, tl }
            }
            OverContrast => {
                let amt = v[0] / 100.0;
                PixelOp::OverContrast { amt, pivot: v[1] / 100.0, crush: v[2] / 100.0 * 0.35, blow: v[3] / 100.0 * 0.35, keep: v[4] > 0.5, slope: 1.0 + amt * 5.0 }
            }
            HueTint => PixelOp::HueTint { hue: v[0] / 360.0, amt: v[1] / 100.0, keep: v[2] > 0.5, col: [col[0], col[1], col[2]], tl: luma(&[col[0], col[1], col[2]]).max(1e-3) },
            ColorAdjust => {
                let con = v[4] / 100.0;
                PixelOp::ColorAdjust {
                    hue: v[0] / 360.0,
                    tint: v[1] / 100.0,
                    light: v[2] / 100.0,
                    sat: 1.0 + v[3] / 100.0,
                    ck: if con >= 0.0 { 1.0 + con * 2.0 } else { 1.0 + con * 0.95 },
                    col: [col[0], col[1], col[2]],
                    tl: luma(&[col[0], col[1], col[2]]).max(1e-3),
                }
            }
            _ => return None,
        })
    }

    /// Apply to one straight-colour pixel (the caller clamps to 0..1).
    #[inline]
    pub fn apply(&self, p: &mut [f32; 3]) {
        match self {
            PixelOp::BrightnessContrast { b, k } => {
                for ch in p.iter_mut() {
                    *ch = (*ch - 0.5) * k + 0.5 + b;
                }
            }
            PixelOp::Exposure { gain, off, g } => {
                for ch in p.iter_mut() {
                    *ch = ((*ch * gain + off).max(0.0)).powf(*g);
                }
            }
            PixelOp::HueSaturation { hue, sat, light } => {
                let (mut h, mut s, mut l) = rgb_to_hsl(*p);
                h = (h + hue / 360.0).rem_euclid(1.0);
                s = (s * sat).clamp(0.0, 1.0);
                l = if *light >= 0.0 { l + (1.0 - l) * light } else { l * (1.0 + light) };
                *p = hsl_to_rgb(h, s, l);
            }
            PixelOp::Vibrance { amt } => {
                let mx = p[0].max(p[1]).max(p[2]);
                let mn = p[0].min(p[1]).min(p[2]);
                let k = 1.0 + amt * (1.0 - (mx - mn)) * 1.5;
                let l = luma(p);
                for ch in p.iter_mut() {
                    *ch = l + (*ch - l) * k;
                }
            }
            PixelOp::Temperature { t, tint } => {
                p[0] += t;
                p[2] -= t;
                p[1] -= tint;
                p[0] += tint * 0.5;
                p[2] += tint * 0.5;
            }
            PixelOp::Levels { ib, iw, g, ob, ow } => {
                for ch in p.iter_mut() {
                    let x = ((*ch - ib) / (iw - ib)).clamp(0.0, 1.0).powf(*g);
                    *ch = ob + x * (ow - ob);
                }
            }
            PixelOp::LiftGammaGain { lift, gamma, gain } => {
                for ch in p.iter_mut() {
                    let x = (*ch * gain + lift * (1.0 - *ch)).max(0.0);
                    *ch = x.powf(*gamma);
                }
            }
            PixelOp::Tint { amt, col } => {
                let l = luma(p);
                for i in 0..3 {
                    let t = col[i] * l;
                    p[i] += (t - p[i]) * amt;
                }
            }
            PixelOp::BlackWhite { amt } => {
                let l = luma(p);
                for ch in p.iter_mut() {
                    *ch += (l - *ch) * amt;
                }
            }
            PixelOp::Sepia { amt } => sepia(p, *amt),
            PixelOp::Invert { amt } => {
                for ch in p.iter_mut() {
                    *ch += (1.0 - 2.0 * *ch) * amt;
                }
            }
            PixelOp::Posterize { n } => {
                for ch in p.iter_mut() {
                    *ch = (*ch * n).round() / n;
                }
            }
            PixelOp::Threshold { lv } => {
                let o = if luma(p) >= *lv { 1.0 } else { 0.0 };
                *p = [o; 3];
            }
            PixelOp::Wheels { lift, exps, gain, offset, contrast, pivot, sat } => {
                for i in 0..3 {
                    let mut x = p[i] + offset[i];
                    x = x * (1.0 - lift[i]) + lift[i];
                    x *= gain[i];
                    x = x.max(0.0).powf(exps[i]);
                    x = (x - pivot) * contrast + pivot;
                    p[i] = x;
                }
                if (sat - 1.0).abs() > 1e-4 {
                    let l = luma(p);
                    for x in p.iter_mut() {
                        *x = l + (*x - l) * sat;
                    }
                }
            }
            PixelOp::Lut { lut, amount } => {
                let o = lut.lookup(*p);
                for i in 0..3 {
                    p[i] += (o[i] - p[i]) * amount;
                }
            }
            PixelOp::Thermal { amt } => {
                let l = luma(p).clamp(0.0, 1.0) * 5.0;
                let i = (l.floor() as usize).min(4);
                let f = l - i as f32;
                for ch in 0..3 {
                    let tv = THERMAL[i][ch] + (THERMAL[i + 1][ch] - THERMAL[i][ch]) * f;
                    p[ch] += (tv - p[ch]) * amt;
                }
            }
            PixelOp::FadeMatte { fade, warm, des } => {
                let l = luma(p);
                for ch in p.iter_mut() {
                    *ch = l + (*ch - l) * (1.0 - des);
                    *ch = *ch * (1.0 - fade * 0.35) + fade * 0.13;
                }
                p[0] += warm * 0.05;
                p[2] -= warm * 0.05;
            }
            PixelOp::Duotone { amt, k, hi, lo } => {
                let l = ((luma(p) - 0.5) * k + 0.5).clamp(0.0, 1.0);
                for ch in 0..3 {
                    let tv = lo[ch] + (hi[ch] - lo[ch]) * l;
                    p[ch] += (tv - p[ch]) * amt;
                }
            }
            PixelOp::ColorSplash { kh, tol, soft } => {
                let (hh, s, _) = rgb_to_hsl(*p);
                let mut d = (hh - kh).abs();
                d = d.min(1.0 - d);
                let keep = (1.0 - ((d - tol) / soft).clamp(0.0, 1.0)) * (s * 3.0).min(1.0);
                let l = luma(p);
                for ch in p.iter_mut() {
                    *ch = l + (*ch - l) * keep;
                }
            }
            PixelOp::SelectiveColor { center, range, soft, shift, sat, light, show } => {
                let (hh, s, l) = rgb_to_hsl(*p);
                let d = hue_dist(hh * 360.0, *center);
                let m = (1.0 - ((d - range) / soft).clamp(0.0, 1.0)) * (s * 4.0).min(1.0);
                if *show {
                    *p = [m; 3];
                } else if m > 0.0 {
                    let nh = (hh + shift * m).rem_euclid(1.0);
                    let ns = (s * (1.0 + sat * m)).clamp(0.0, 1.0);
                    let nl = (l + light * m * if *light > 0.0 { 1.0 - l } else { l }).clamp(0.0, 1.0);
                    *p = hsl_to_rgb(nh, ns, nl);
                }
            }
            PixelOp::ColorReplace { tol, soft, amt, sh, ss, th, ts, tl } => {
                let (hh, s, l) = rgb_to_hsl(*p);
                let d = hue_dist(hh * 360.0, sh * 360.0) + (s - ss).abs() * 60.0;
                let m = (1.0 - ((d - tol) / soft).clamp(0.0, 1.0)) * amt;
                if m > 0.0 {
                    // keep the pixel's shading relative to the source colour
                    let nl = (l + (tl - 0.5) * 0.6).clamp(0.0, 1.0);
                    let n = hsl_to_rgb(*th, (ts * (s / ss.max(0.05))).clamp(0.0, 1.0), nl);
                    for i in 0..3 {
                        p[i] += (n[i] - p[i]) * m;
                    }
                }
            }
            PixelOp::OverContrast { amt, pivot, crush, blow, keep, slope } => {
                let curve = |x: f32| {
                    // steep S around the pivot, then crush / blow the ends
                    let y = ((x - pivot) * slope).tanh() / slope.tanh().max(1e-3) * 0.5 + 0.5;
                    let y = x + (y - x) * amt.min(1.0).sqrt();
                    ((y - crush) / (1.0 - crush - blow).max(0.05)).clamp(0.0, 1.0)
                };
                if *keep {
                    // brightness = strongest channel, so saturated colours aren't crushed
                    let l = p[0].max(p[1]).max(p[2]).max(1e-4);
                    let nl = curve(l);
                    let r = nl / l;
                    for ch in p.iter_mut() {
                        *ch = (*ch * r).min(1.0);
                    }
                    // anything that overflowed bleeds to white, like a blown sensor
                    // (`l * (nl / l)` can round just below 1)
                    let over = p.iter().cloned().fold(0.0, f32::max);
                    if nl > 0.98 && over >= 0.9999 {
                        for ch in p.iter_mut() {
                            *ch += (1.0 - *ch) * ((nl - 0.98) * 50.0).min(1.0);
                        }
                    }
                } else {
                    for ch in p.iter_mut() {
                        *ch = curve(*ch);
                    }
                }
            }
            PixelOp::HueTint { hue, amt, keep, col, tl } => {
                if hue.abs() > 1e-5 {
                    *p = rotate_hue(*p, *hue);
                }
                if *amt > 0.0 {
                    let l = luma(p);
                    let t = if *keep { [col[0] * l / tl, col[1] * l / tl, col[2] * l / tl] } else { [col[0] * l * 2.0, col[1] * l * 2.0, col[2] * l * 2.0] };
                    for i in 0..3 {
                        p[i] += (t[i].min(1.0) - p[i]) * amt;
                    }
                }
            }
            PixelOp::ColorAdjust { hue, tint, light, sat, ck, col, tl } => {
                if hue.abs() > 1e-5 {
                    *p = rotate_hue(*p, *hue);
                }
                if *tint > 0.0 {
                    let l = luma(p);
                    for i in 0..3 {
                        p[i] += ((col[i] * l / tl).min(1.0) - p[i]) * tint;
                    }
                }
                let l = luma(p);
                for ch in p.iter_mut() {
                    *ch = l + (*ch - l) * sat;
                }
                for ch in p.iter_mut() {
                    *ch = if *light >= 0.0 { *ch + (1.0 - *ch) * light } else { *ch * (1.0 + light) };
                    *ch = (*ch - 0.5) * ck + 0.5;
                }
            }
        }
    }
}

/// An operation in a fused run, with its effect's mix amount (0..1).
#[derive(Clone, Debug)]
pub struct Step {
    pub op: PixelOp,
    pub mix: f32,
}

/// The fused step for an effect, if it is a per-pixel colour operation
/// that can join a run (no mask: masks need the pixel's position).
pub fn step_for(e: &Effect, cx: &FxCtx) -> Option<Step> {
    if !e.enabled || e.mix <= 0.0 || e.mask.is_some() {
        return None;
    }
    let v = crate::effects::param_values(e, cx);
    Some(Step { op: PixelOp::new(e, &v)?, mix: (e.mix / 100.0).clamp(0.0, 1.0) })
}

/// Run a chain of steps on one straight-colour pixel. Same result as the
/// effects one after the other: each clamps, then blends by its mix.
#[inline]
pub fn run_px(steps: &[Step], c: &mut [f32; 3]) {
    for s in steps {
        let before = *c;
        s.op.apply(c);
        for x in c.iter_mut() {
            *x = x.clamp(0.0, 1.0);
        }
        if s.mix < 1.0 {
            for i in 0..3 {
                c[i] = before[i] + (c[i] - before[i]) * s.mix;
            }
        }
    }
}

/// Apply a fused run to an image in a single pass.
pub fn run(img: &mut Img, steps: &[Step]) {
    if steps.is_empty() {
        return;
    }
    img.px.par_chunks_mut(4096).for_each(|chunk| {
        for p in chunk {
            let a = p[3];
            if a <= 1e-6 {
                continue;
            }
            let mut c = [p[0] / a, p[1] / a, p[2] / a];
            run_px(steps, &mut c);
            p[0] = c[0] * a;
            p[1] = c[1] * a;
            p[2] = c[2] * a;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::{Effect, EffectKind, apply_full};

    fn picture() -> Img {
        let mut img = Img::new(64, 32);
        for (i, p) in img.px.iter_mut().enumerate() {
            let (x, y) = ((i % 64) as f32 / 63.0, (i / 64) as f32 / 31.0);
            let a = if i % 7 == 0 { 0.5 } else { 1.0 };
            *p = [x * a, y * a, (1.0 - x) * 0.7 * a, a];
        }
        img
    }

    #[test]
    fn a_fused_run_matches_the_effects_one_by_one() {
        let cx = FxCtx { local_t: 0.0, time: 0.0, scale: 1.0 };
        let mut chain = Vec::new();
        for (k, vals) in [
            (EffectKind::Exposure, vec![0.4, 0.02, 1.1]),
            (EffectKind::BrightnessContrast, vec![10.0, 25.0]),
            (EffectKind::HueSaturation, vec![30.0, 20.0, -10.0]),
            (EffectKind::Vibrance, vec![40.0]),
            (EffectKind::Temperature, vec![30.0, -20.0]),
            (EffectKind::Levels, vec![10.0, 240.0, 1.2, 5.0, 250.0]),
            (EffectKind::LiftGammaGain, vec![0.05, 1.1, 0.95]),
            (EffectKind::Tint, vec![30.0]),
            (EffectKind::Sepia, vec![40.0]),
            (EffectKind::Invert, vec![10.0]),
            (EffectKind::ColorWheels, vec![0.02, 0.0, -0.02, 0.0, 0.05, 0.0, -0.05, 0.0, 0.1, 0.0, 0.0, 0.05, 0.01, 0.0, -0.01, 1.2, 0.435, 0.9]),
            (EffectKind::BlackWhite, vec![30.0]),
            (EffectKind::Posterize, vec![12.0]),
        ] {
            let mut e = Effect::new(k);
            for (a, v) in e.params.iter_mut().zip(vals) {
                *a = crate::keyframe::Anim::new(v);
            }
            if k == EffectKind::Vibrance {
                e.mix = 60.0;
            }
            chain.push(e);
        }
        let mut one_by_one = picture();
        for e in &chain {
            apply_full(e, &mut one_by_one, &cx);
        }
        let steps: Vec<Step> = chain.iter().map(|e| step_for(e, &cx).unwrap()).collect();
        let mut fused = picture();
        run(&mut fused, &steps);
        let err = one_by_one.px.iter().zip(&fused.px).flat_map(|(a, b)| (0..4).map(move |i| (a[i] - b[i]).abs())).fold(0.0f32, f32::max);
        assert!(err < 2e-4, "fused run differs by {err}");
        // and the chain helper picks the same result
        let mut via_chain = picture();
        crate::effects::apply_chain(&chain, &mut via_chain, &cx);
        assert_eq!(via_chain.px, fused.px);
    }
}
