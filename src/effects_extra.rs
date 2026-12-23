//! Consumer-NLE style effects (PowerDirector / Filmora inspired):
//! retro & glitch looks, artistic filters, lens & particle overlays, and
//! extra blurs / distortions.

use crate::effects::{EffectCategory, EffectKind, FxCtx, ParamDef, hsl_to_rgb, rand01, sepia};
use crate::img::{self, Img, Px, luma};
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
        Vhs => "VHS",
        Glitch => "Digital Glitch",
        Scanlines => "CRT Scanlines",
        LightLeak => "Light Leak",
        NightVision => "Night Vision",
        Thermal => "Thermal Camera",
        FadeMatte => "Faded Film",
        Cartoon => "Cartoon",
        PencilSketch => "Pencil Sketch",
        Halftone => "Halftone Dots",
        Duotone => "Duotone",
        ColorSplash => "Color Splash",
        PixelArt => "Pixel Art",
        RadialBlur => "Zoom Blur",
        SpinBlur => "Spin Blur",
        TiltShift => "Tilt-Shift (Miniature)",
        Fisheye => "Fisheye / Bulge",
        Kaleidoscope => "Kaleidoscope",
        Ripple => "Water Ripple",
        CameraShake => "Camera Shake",
        MirrorQuad => "Mirror Split",
        Letterbox => "Cinematic Letterbox",
        LensFlare => "Lens Flare",
        Snow => "Snow",
        Rain => "Rain",
        Sparkles => "Sparkles",
        ColorWheels => "Color Wheels (Lift/Gamma/Gain)",
        Lut => "LUT (.cube)",
        k => crate::effects_more::label(k),
    }
}

pub fn category(k: EffectKind) -> EffectCategory {
    use EffectKind::*;
    match k {
        Vhs | Glitch | Scanlines | NightVision | Thermal | FadeMatte => EffectCategory::Retro,
        Cartoon | PencilSketch | Halftone | Duotone | ColorSplash | PixelArt => EffectCategory::Artistic,
        RadialBlur | SpinBlur | TiltShift => EffectCategory::Blur,
        Fisheye | Kaleidoscope | Ripple | CameraShake | MirrorQuad => EffectCategory::Distort,
        LightLeak | Letterbox | LensFlare | Snow | Rain | Sparkles => EffectCategory::Light,
        ColorWheels | Lut => EffectCategory::Color,
        k => crate::effects_more::category(k),
    }
}

pub fn params(k: EffectKind) -> &'static [ParamDef] {
    use EffectKind::*;
    match k {
        Vhs => pd!(p("Amount", 0.0, 100.0, 70.0), px("Color Bleed", 0.0, 30.0, 6.0), p("Noise", 0.0, 100.0, 30.0), p("Tracking", 0.0, 100.0, 50.0)),
        Glitch => pd!(p("Amount", 0.0, 100.0, 50.0), px("Block Height", 2.0, 200.0, 24.0), px("RGB Split", 0.0, 60.0, 12.0), p("Speed", 0.0, 30.0, 8.0)),
        Scanlines => pd!(p("Intensity", 0.0, 100.0, 45.0), px("Line Spacing", 2.0, 20.0, 4.0), p("RGB Mask", 0.0, 100.0, 30.0)),
        LightLeak => pd!(p("Intensity", 0.0, 200.0, 80.0), p("Speed", 0.0, 3.0, 0.4), p("Size", 10.0, 200.0, 70.0)),
        NightVision => pd!(p("Amount", 0.0, 100.0, 100.0), p("Noise", 0.0, 100.0, 35.0), p("Gain", 0.5, 4.0, 1.8)),
        Thermal => pd!(p("Amount", 0.0, 100.0, 100.0)),
        FadeMatte => pd!(p("Fade", 0.0, 100.0, 40.0), p("Warmth", -100.0, 100.0, 20.0), p("Desaturate", 0.0, 100.0, 25.0)),
        Cartoon => pd!(p("Color Levels", 2.0, 16.0, 6.0), p("Edge Strength", 0.0, 100.0, 70.0), px("Smoothing", 0.0, 10.0, 2.0)),
        PencilSketch => pd!(p("Amount", 0.0, 100.0, 100.0), px("Detail", 1.0, 30.0, 6.0), p("Keep Color", 0.0, 100.0, 0.0)),
        Halftone => pd!(px("Dot Size", 3.0, 60.0, 10.0), p("Ink", 0.0, 1.0, 0.0), p("Screen Angle", -90.0, 90.0, 0.0), p("Paper Tone", 0.0, 100.0, 40.0)),
        Duotone => pd!(p("Amount", 0.0, 100.0, 100.0), p("Contrast", -100.0, 100.0, 10.0)),
        ColorSplash => pd!(p("Tolerance", 1.0, 180.0, 30.0), p("Softness", 0.0, 90.0, 15.0)),
        PixelArt => pd!(px("Pixel Size", 2.0, 80.0, 12.0), p("Color Levels", 2.0, 32.0, 8.0)),
        RadialBlur => pd!(p("Amount", 0.0, 100.0, 30.0), p("Center X %", 0.0, 100.0, 50.0), p("Center Y %", 0.0, 100.0, 50.0)),
        SpinBlur => pd!(p("Angle", 0.0, 90.0, 12.0), p("Center X %", 0.0, 100.0, 50.0), p("Center Y %", 0.0, 100.0, 50.0)),
        TiltShift => pd!(p("Focus Position %", 0.0, 100.0, 55.0), p("Focus Size %", 2.0, 90.0, 22.0), px("Blur", 0.0, 60.0, 14.0), p("Saturation", 0.0, 100.0, 35.0)),
        Fisheye => pd!(p("Amount", -100.0, 100.0, 50.0), p("Radius %", 10.0, 150.0, 70.0)),
        Kaleidoscope => pd!(p("Segments", 2.0, 16.0, 6.0), p("Rotation", -180.0, 180.0, 0.0), p("Spin Speed", -90.0, 90.0, 0.0)),
        Ripple => pd!(px("Amplitude", 0.0, 60.0, 8.0), px("Wavelength", 5.0, 400.0, 60.0), p("Speed", -10.0, 10.0, 2.0)),
        CameraShake => pd!(px("Intensity", 0.0, 120.0, 18.0), p("Speed", 0.1, 20.0, 6.0), p("Rotation", 0.0, 10.0, 1.0), p("Zoom %", 100.0, 130.0, 106.0)),
        MirrorQuad => pd!(p("Mode", 0.0, 3.0, 0.0)),
        Letterbox => pd!(p("Bar Size %", 0.0, 40.0, 12.0), p("Animate In (s)", 0.0, 5.0, 0.0)),
        LensFlare => pd!(p("X %", -20.0, 120.0, 25.0), p("Y %", -20.0, 120.0, 25.0), p("Intensity", 0.0, 200.0, 100.0), p("Streak", 0.0, 100.0, 60.0)),
        Snow => pd!(p("Amount", 0.0, 100.0, 50.0), px("Flake Size", 1.0, 20.0, 4.0), p("Speed", 0.0, 3.0, 1.0), p("Wind", -2.0, 2.0, 0.3)),
        Rain => pd!(p("Amount", 0.0, 100.0, 60.0), px("Drop Length", 4.0, 200.0, 60.0), p("Speed", 0.2, 4.0, 1.6), p("Angle", -45.0, 45.0, 12.0), px("Drop Size", 0.5, 12.0, 2.5)),
        Sparkles => pd!(p("Amount", 0.0, 100.0, 40.0), px("Size", 2.0, 60.0, 14.0), p("Twinkle Speed", 0.1, 10.0, 3.0)),
        ColorWheels => pd!(
            p("Lift R", -0.5, 0.5, 0.0),
            p("Lift G", -0.5, 0.5, 0.0),
            p("Lift B", -0.5, 0.5, 0.0),
            p("Lift Master", -0.5, 0.5, 0.0),
            p("Gamma R", -0.5, 0.5, 0.0),
            p("Gamma G", -0.5, 0.5, 0.0),
            p("Gamma B", -0.5, 0.5, 0.0),
            p("Gamma Master", -0.5, 0.5, 0.0),
            p("Gain R", -1.0, 1.0, 0.0),
            p("Gain G", -1.0, 1.0, 0.0),
            p("Gain B", -1.0, 1.0, 0.0),
            p("Gain Master", -1.0, 1.0, 0.0),
            p("Offset R", -0.3, 0.3, 0.0),
            p("Offset G", -0.3, 0.3, 0.0),
            p("Offset B", -0.3, 0.3, 0.0),
            p("Contrast", 0.0, 2.0, 1.0),
            p("Pivot", 0.0, 1.0, 0.435),
            p("Saturation", 0.0, 2.0, 1.0),
        ),
        Lut => pd!(p("Intensity", 0.0, 100.0, 100.0)),
        k => crate::effects_more::params(k),
    }
}

pub fn color_param(k: EffectKind) -> Option<(&'static str, [f32; 4])> {
    use EffectKind::*;
    match k {
        LightLeak => Some(("Leak Color", [1.0, 0.55, 0.2, 1.0])),
        Duotone => Some(("Highlights", [1.0, 0.82, 0.35, 1.0])),
        ColorSplash => Some(("Keep Color", [0.9, 0.1, 0.1, 1.0])),
        Letterbox => Some(("Bar Color", [0.0, 0.0, 0.0, 1.0])),
        LensFlare => Some(("Flare Color", [1.0, 0.85, 0.6, 1.0])),
        Snow => Some(("Flake Color", [1.0, 1.0, 1.0, 1.0])),
        Rain => Some(("Rain Color", [0.75, 0.85, 1.0, 1.0])),
        Sparkles => Some(("Sparkle Color", [1.0, 0.95, 0.7, 1.0])),
        k => crate::effects_more::color_param(k),
    }
}

pub fn color_param2(k: EffectKind) -> Option<(&'static str, [f32; 4])> {
    match k {
        EffectKind::Duotone => Some(("Shadows", [0.15, 0.05, 0.4, 1.0])),
        k => crate::effects_more::color_param2(k),
    }
}

pub fn description(k: EffectKind) -> &'static str {
    use EffectKind::*;
    match k {
        Vhs => "Analog tape look: colour bleed, noise, scanlines and a rolling tracking band.",
        Glitch => "Animated digital corruption with block shifts and RGB split.",
        Scanlines => "Old CRT monitor lines and phosphor mask.",
        LightLeak => "Warm moving film light leaks.",
        NightVision => "Green amplified night-vision goggles.",
        Thermal => "False-colour heat camera.",
        FadeMatte => "Lifted blacks and soft contrast of faded film stock.",
        Cartoon => "Flat colours with ink outlines.",
        PencilSketch => "Hand-drawn pencil sketch.",
        Halftone => "Printing dots: black ink, or real colour printing with cyan, magenta, yellow and black screens at their own angles.",
        Duotone => "Map shadows and highlights to two colours.",
        ColorSplash => "Keep one colour, make everything else black & white.",
        PixelArt => "Chunky retro pixels with a reduced palette.",
        RadialBlur => "Zoom-burst motion blur towards a point.",
        SpinBlur => "Rotational motion blur around a point.",
        TiltShift => "Blur above and below a focus band — makes scenes look like miniatures.",
        Fisheye => "Bulge (or pinch) the centre of the image.",
        Kaleidoscope => "Mirrored kaleidoscope segments.",
        Ripple => "Animated circular water ripples.",
        CameraShake => "Handheld / earthquake shake.",
        MirrorQuad => "Mirror halves: 0 left→right, 1 top→bottom, 2 four-way, 3 right→left.",
        Letterbox => "Cinematic black bars, optionally sliding in.",
        LensFlare => "Bright lens flare with ghosts and a streak.",
        Snow => "Falling snow overlay.",
        Rain => "Falling rain streaks.",
        Sparkles => "Twinkling star sparkles.",
        ColorWheels => "DaVinci Resolve style primaries: lift, gamma, gain and offset wheels with contrast, pivot and saturation.",
        Lut => "Apply a 3D look-up table (.cube) from Resolve, Premiere or a LUT pack.",
        k => crate::effects_more::description(k),
    }
}

// ------------------------------------------------------------------ helpers

/// Additive-ish "over" splat of a soft dot.
fn splat(img: &mut Img, x: f32, y: f32, r: f32, col: [f32; 4], a: f32) {
    let r = r.max(0.5);
    let x0 = ((x - r - 1.0).floor() as isize).max(0);
    let x1 = ((x + r + 1.0).ceil() as isize).min(img.w as isize);
    let y0 = ((y - r - 1.0).floor() as isize).max(0);
    let y1 = ((y + r + 1.0).ceil() as isize).min(img.h as isize);
    for yy in y0..y1 {
        for xx in x0..x1 {
            let dx = xx as f32 + 0.5 - x;
            let dy = yy as f32 + 0.5 - y;
            let d = (dx * dx + dy * dy).sqrt() / r;
            if d >= 1.0 {
                continue;
            }
            let k = (1.0 - d * d) * a * col[3];
            let pi = &mut img.px[yy as usize * img.w + xx as usize];
            for c in 0..3 {
                pi[c] = pi[c] * (1.0 - k) + col[c] * k;
            }
            pi[3] = k + pi[3] * (1.0 - k);
        }
    }
}

/// The soft dots Snow, Rain and Sparkles draw, in drawing order: x, y,
/// radius, alpha (each drawn with `splat`). Shared with the GPU compositor.
pub(crate) fn dots(kind: EffectKind, v: &[f32], t: f32, fw: f32, fh: f32) -> Vec<[f32; 4]> {
    use EffectKind::*;
    let mut out = Vec::new();
    match kind {
        Snow => {
            let n = (v[0] / 100.0 * 700.0) as u32;
            let size = v[1];
            let sp = v[2];
            let wind = v[3];
            for i in 0..n {
                let depth = 0.4 + 0.6 * rand01(i, 1, 2);
                let speed = (0.08 + 0.12 * depth) * sp;
                let y = ((rand01(i, 3, 4) + t * speed).fract() * 1.1 - 0.05) * fh;
                let sway = (t * (0.5 + rand01(i, 5, 6)) + rand01(i, 7, 8) * TAU).sin() * 0.01;
                let x = ((rand01(i, 9, 10) + sway + wind * t * 0.05 * depth).rem_euclid(1.0)) * fw;
                out.push([x, y, size * depth, 0.55 + 0.45 * depth]);
            }
        }
        Rain => {
            let n = (v[0] / 100.0 * 500.0) as u32;
            let len = v[1];
            let sp = v[2];
            let ang = v[3].to_radians();
            let (dxs, dys) = (ang.sin(), ang.cos());
            for i in 0..n {
                let depth = 0.4 + 0.6 * rand01(i, 1, 3);
                let y = ((rand01(i, 4, 5) + t * sp * (0.6 + 0.6 * depth)).fract() * 1.2 - 0.1) * fh;
                let x = (rand01(i, 6, 7) * 1.2 - 0.1) * fw + y * dxs;
                let l = len * depth;
                // drop radius (Drop Size is the streak width, already in render pixels)
                let r = (v[4] * 0.5 * depth.max(0.6)).max(0.4);
                let step = (r * 0.8).clamp(0.6, 1.5);
                let steps = (l / step).ceil().max(1.0) as usize;
                // overlapping splats build up opacity: keep thick drops as see-through as thin ones
                let a = 0.5 * depth / (r / step).max(1.0).sqrt();
                for s in 0..steps {
                    let f = s as f32 / steps as f32;
                    // the tail fades out, the head is brightest
                    out.push([x - dxs * l * f, y - dys * l * f, r, a * (1.0 - 0.6 * f)]);
                }
            }
        }
        Sparkles => {
            let n = (v[0] / 100.0 * 120.0) as u32;
            let size = v[1];
            let tw = v[2];
            for i in 0..n {
                let x = rand01(i, 11, 12) * fw;
                let y = rand01(i, 13, 14) * fh;
                let ph = rand01(i, 15, 16) * TAU;
                let b = ((t * tw * (0.6 + rand01(i, 17, 18)) + ph).sin() * 0.5 + 0.5).powi(6);
                if b < 0.02 {
                    continue;
                }
                let s = size * (0.5 + rand01(i, 19, 20)) * b;
                out.push([x, y, s * 0.25 + 1.0, b]);
                let steps = (s / 1.5).ceil() as i32;
                for k in -steps..=steps {
                    let f = 1.0 - (k.abs() as f32 / steps.max(1) as f32);
                    let o = k as f32 * 1.5;
                    out.push([x + o, y, 0.9, b * f * 0.8]);
                    out.push([x, y + o, 0.9, b * f * 0.8]);
                }
            }
        }
        _ => {}
    }
    out
}

/// The three light-leak blobs at time `t`: x, y, radius, strength.
pub(crate) fn light_leak_blobs(inten: f32, sp: f32, size: f32, t: f32, fw: f32, fh: f32) -> [[f32; 4]; 3] {
    std::array::from_fn(|i| {
        let i = i as u32;
        let x = (0.5 + 0.6 * smooth_noise(t * sp * 0.6, 40 + i)) * fw;
        let y = (0.5 + 0.6 * smooth_noise(t * sp * 0.5, 80 + i)) * fh;
        let r = fw.max(fh) * size * (0.35 + 0.3 * rand01(i, 3, 9));
        let a = (0.6 + 0.4 * smooth_noise(t * sp, 120 + i)).max(0.0) * inten;
        [x, y, r, a]
    })
}

pub(crate) fn smooth_noise(t: f32, seed: u32) -> f32 {
    // sum of sines with pseudo-random phases → smooth -1..1
    let mut v = 0.0;
    let mut amp = 1.0;
    let mut norm = 0.0;
    for i in 0..4 {
        let ph = rand01(seed, i, 7) * TAU;
        let f = 1.0 + i as f32 * 1.7 + rand01(seed, i, 11);
        v += (t * f + ph).sin() * amp;
        norm += amp;
        amp *= 0.55;
    }
    v / norm
}

fn resample(img: &mut Img, f: impl Fn(f32, f32) -> (f32, f32) + Sync) {
    let src = img.clone();
    let w = img.w;
    img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, o) in row.iter_mut().enumerate() {
            let (sx, sy) = f(x as f32 + 0.5, y as f32 + 0.5);
            *o = src.sample(sx, sy);
        }
    });
}

fn gray(p: &Px) -> f32 {
    if p[3] <= 1e-6 {
        return 0.0;
    }
    luma(&[p[0] / p[3], p[1] / p[3], p[2] / p[3]])
}

// ------------------------------------------------------------------ apply

pub fn apply(k: EffectKind, v: &[f32], col: [f32; 4], col2: [f32; 4], img: &mut Img, cx: &FxCtx) {
    use EffectKind::*;
    let (w, h) = (img.w, img.h);
    let (fw, fh) = (w as f32, h as f32);
    let t = cx.time as f32;
    let frame = (cx.time * 30.0) as u32;
    match k {
        Vhs => {
            let amt = v[0] / 100.0;
            let bleed = v[1];
            let noise = v[2] / 100.0;
            let track = v[3] / 100.0;
            let src = img.clone();
            let band = ((t * 0.23).fract()) * fh * 1.2 - fh * 0.1;
            img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                let yf = y as f32;
                let mut jitter = (rand01(y as u32, frame, 3) - 0.5) * 2.0 * amt * cx.scale.max(0.3);
                let db = (yf - band).abs();
                if db < fh * 0.035 * track.max(0.01) {
                    jitter += (rand01(y as u32 / 3, frame, 5) - 0.3) * 40.0 * track * cx.scale.max(0.3);
                }
                let scan = if y % 2 == 0 { 1.0 } else { 1.0 - 0.18 * amt };
                for (x, o) in row.iter_mut().enumerate() {
                    let xf = x as f32 + 0.5 + jitter;
                    let yc = yf + 0.5;
                    let r = src.sample_clamped(xf + bleed, yc);
                    let g = src.sample_clamped(xf, yc);
                    let b = src.sample_clamped(xf - bleed, yc);
                    let a = g[3];
                    if a <= 1e-6 {
                        continue;
                    }
                    let n = (rand01(x as u32, y as u32, frame) - 0.5) * noise * 0.35;
                    let mut c = [r[0] / r[3].max(1e-6), g[1] / a, b[2] / b[3].max(1e-6)];
                    let l = luma(&c);
                    for ch in c.iter_mut() {
                        *ch = (l + (*ch - l) * (1.0 - 0.25 * amt) + 0.04 * amt + n) * scan;
                    }
                    *o = [c[0].clamp(0.0, 1.0) * a, c[1].clamp(0.0, 1.0) * a, c[2].clamp(0.0, 1.0) * a, a];
                }
            });
        }
        Glitch => {
            let amt = v[0] / 100.0;
            let bh = v[1].max(1.0) as usize;
            let split = v[2] * amt;
            let seed = (t * v[3]) as u32;
            let src = img.clone();
            img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                let block = (y / bh) as u32;
                let on = rand01(block, seed, 1) < amt * 0.45;
                let dx = if on { (rand01(block, seed, 2) - 0.5) * fw * 0.15 * amt } else { 0.0 };
                let invert = on && rand01(block, seed, 3) < 0.15;
                let s = if on { split * 1.8 } else { split * 0.4 };
                for (x, o) in row.iter_mut().enumerate() {
                    let xf = x as f32 + 0.5 + dx;
                    let yf = y as f32 + 0.5;
                    let r = src.sample_clamped(xf + s, yf);
                    let g = src.sample_clamped(xf, yf);
                    let b = src.sample_clamped(xf - s, yf);
                    let a = g[3].max(r[3]).max(b[3]);
                    let mut p = [r[0], g[1], b[2], a];
                    if invert {
                        for c in 0..3 {
                            p[c] = a - p[c];
                        }
                    }
                    *o = p;
                }
            });
        }
        Scanlines => {
            let inten = v[0] / 100.0;
            let sp = v[1].max(2.0);
            let mask = v[2] / 100.0;
            img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                let ph = (y as f32 % sp) / sp;
                let line = 1.0 - inten * (0.5 - 0.5 * (ph * TAU).cos());
                for (x, o) in row.iter_mut().enumerate() {
                    let m = match x % 3 {
                        0 => [1.0, 1.0 - mask * 0.5, 1.0 - mask * 0.5],
                        1 => [1.0 - mask * 0.5, 1.0, 1.0 - mask * 0.5],
                        _ => [1.0 - mask * 0.5, 1.0 - mask * 0.5, 1.0],
                    };
                    for c in 0..3 {
                        o[c] *= line * m[c] * (1.0 + inten * 0.25);
                        o[c] = o[c].min(o[3]);
                    }
                }
            });
        }
        LightLeak => {
            let inten = v[0] / 100.0;
            let sp = v[1];
            let size = v[2] / 100.0;
            let blobs = light_leak_blobs(inten, sp, size, t, fw, fh);
            img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                for (x, o) in row.iter_mut().enumerate() {
                    let mut add = 0.0;
                    for &[bx, by, br, ba] in &blobs {
                        let d = ((x as f32 - bx).powi(2) + (y as f32 - by).powi(2)).sqrt() / br;
                        if d < 1.0 {
                            add += (1.0 - d * d).powi(2) * ba;
                        }
                    }
                    if add > 0.0 && o[3] > 0.0 {
                        for c in 0..3 {
                            // screen blend
                            let s = (col[c] * add).min(1.0) * o[3];
                            o[c] = o[c] + s - o[c] * s / o[3].max(1e-6);
                        }
                    }
                }
            });
        }
        NightVision => {
            let amt = v[0] / 100.0;
            let noise = v[1] / 100.0;
            let gain = v[2];
            img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                for (x, o) in row.iter_mut().enumerate() {
                    let a = o[3];
                    if a <= 1e-6 {
                        continue;
                    }
                    let c = [o[0] / a, o[1] / a, o[2] / a];
                    let n = (rand01(x as u32 / 2, y as u32 / 2, frame) - 0.5) * noise * 0.5;
                    let dx = (x as f32 + 0.5) / fw * 2.0 - 1.0;
                    let dy = (y as f32 + 0.5) / fh * 2.0 - 1.0;
                    let vig = (1.0 - (dx * dx + dy * dy) * 0.5).clamp(0.0, 1.0);
                    let l = ((luma(&c) * gain + n) * vig).clamp(0.0, 1.0);
                    let nv = [l * 0.25, l, l * 0.3];
                    for ch in 0..3 {
                        o[ch] = (c[ch] + (nv[ch] - c[ch]) * amt) * a;
                    }
                }
            });
        }
        Cartoon => {
            let levels = v[0].round().max(2.0) - 1.0;
            let edge = v[1] / 100.0;
            let mut smooth = img.clone();
            if v[2] > 0.3 {
                img::gaussian_blur(&mut smooth, v[2], v[2]);
            }
            let src = smooth.clone();
            img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                for (x, o) in row.iter_mut().enumerate() {
                    let s = src.px[y * w + x];
                    let a = s[3];
                    if a <= 1e-6 {
                        *o = s;
                        continue;
                    }
                    let (xi, yi) = (x as isize, y as isize);
                    let l = |dx: isize, dy: isize| gray(&src.get_c(xi + dx, yi + dy));
                    let gx = l(1, 0) - l(-1, 0) + 0.5 * (l(1, 1) - l(-1, 1) + l(1, -1) - l(-1, -1));
                    let gy = l(0, 1) - l(0, -1) + 0.5 * (l(1, 1) - l(1, -1) + l(-1, 1) - l(-1, -1));
                    let e = ((gx * gx + gy * gy).sqrt() * 4.0 - 0.25).clamp(0.0, 1.0) * edge;
                    let mut c = [s[0] / a, s[1] / a, s[2] / a];
                    for ch in c.iter_mut() {
                        *ch = ((*ch * levels).round() / levels) * (1.0 - e);
                    }
                    *o = [c[0] * a, c[1] * a, c[2] * a, a];
                }
            });
        }
        PencilSketch => {
            let amt = v[0] / 100.0;
            let keep = v[2] / 100.0;
            let mut inv = img.clone();
            inv.px.par_iter_mut().for_each(|p| {
                let g = gray(p);
                *p = [1.0 - g, 1.0 - g, 1.0 - g, 1.0];
            });
            img::gaussian_blur(&mut inv, v[1], v[1]);
            img.px.par_iter_mut().zip(inv.px.par_iter()).for_each(|(o, b)| {
                let a = o[3];
                if a <= 1e-6 {
                    return;
                }
                let g = gray(o);
                let dodge = (g / (1.0 - b[0]).max(1e-3)).min(1.0);
                let sketch = dodge.powf(1.6);
                for c in 0..3 {
                    let orig = o[c] / a;
                    let target = sketch * (1.0 - keep) + orig * sketch * keep;
                    o[c] = (orig + (target - orig) * amt) * a;
                }
            });
        }
        Halftone => {
            let cell = v[0].max(2.0);
            let color = v[1] > 0.5;
            let base = v[2].to_radians();
            let pt = v[3] / 100.0;
            let paper = [1.0 - 0.03 * pt, 1.0 - 0.05 * pt, 1.0 - 0.11 * pt];
            let src = img.clone();
            // one screen: (angle, which ink)
            #[derive(Clone, Copy)]
            enum Ink {
                C,
                M,
                Y,
                K,
            }
            let screens: &[(f32, Ink)] = if color {
                &[(15.0, Ink::C), (75.0, Ink::M), (0.0, Ink::Y), (45.0, Ink::K)]
            } else {
                &[(45.0, Ink::K)]
            };
            // ink colours (what each ink lets through)
            let ink_rgb = |i: Ink| match i {
                Ink::C => [0.0, 0.62, 0.93],
                Ink::M => [0.93, 0.0, 0.55],
                Ink::Y => [1.0, 0.93, 0.0],
                Ink::K => [0.1, 0.1, 0.12],
            };
            let amount = |s: &crate::img::Px, i: Ink| -> f32 {
                let a = s[3];
                if a <= 1e-6 {
                    return 0.0;
                }
                let c = [s[0] / a, s[1] / a, s[2] / a];
                if !color {
                    return 1.0 - luma(&c);
                }
                // CMYK with partial black generation
                let k = 1.0 - c[0].max(c[1]).max(c[2]);
                let kk = k * 0.8;
                let ink = |v: f32| ((1.0 - v - kk) / (1.0 - kk).max(1e-3)).clamp(0.0, 1.0);
                match i {
                    Ink::C => ink(c[0]),
                    Ink::M => ink(c[1]),
                    Ink::Y => ink(c[2]),
                    Ink::K => kk,
                }
            };
            img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                for (x, o) in row.iter_mut().enumerate() {
                    let a = src.px[y * w + x][3];
                    if a <= 1e-6 {
                        continue;
                    }
                    let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                    let mut out = paper;
                    for &(ang, ink) in screens {
                        let (sn, cs) = (ang.to_radians() + base).sin_cos();
                        // into screen space, find the cell centre, back to image space
                        let u = fx * cs + fy * sn;
                        let vv = -fx * sn + fy * cs;
                        let (cu, cv) = (((u / cell).floor() + 0.5) * cell, ((vv / cell).floor() + 0.5) * cell);
                        let mut cover = 0.0f32;
                        // check the neighbouring dots too: big dots overlap their cells
                        for (ou, ov) in [(0.0, 0.0), (cell, 0.0), (-cell, 0.0), (0.0, cell), (0.0, -cell)] {
                            let (pu, pv) = (cu + ou, cv + ov);
                            let sx = pu * cs - pv * sn;
                            let sy = pu * sn + pv * cs;
                            let s = src.sample_clamped(sx, sy);
                            let val = amount(&s, ink);
                            // dot area proportional to the ink amount
                            // (π r² = val · cell², then grows to touch the neighbours at 100 %)
                            let r = cell * 0.5642 * val.sqrt() * (1.0 + 0.26 * val.powi(4));
                            let d = ((u - pu).powi(2) + (vv - pv).powi(2)).sqrt();
                            cover = cover.max((r - d + 0.5).clamp(0.0, 1.0));
                        }
                        let ic = ink_rgb(ink);
                        for c in 0..3 {
                            // inks multiply (subtractive)
                            out[c] *= 1.0 - cover * (1.0 - ic[c]);
                        }
                    }
                    for c in 0..3 {
                        o[c] = out[c] * a;
                    }
                    o[3] = a;
                }
            });
        }
        PixelArt => {
            let size = v[0].max(1.0) as usize;
            let levels = v[1].round().max(2.0) - 1.0;
            let src = img.clone();
            let bw = w.div_ceil(size);
            img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                let by = y / size;
                for (x, o) in row.iter_mut().enumerate() {
                    let bx = x / size;
                    let s = src.get_c((bx * size + size / 2) as isize, (by * size + size / 2) as isize);
                    let _ = bw;
                    let a = s[3];
                    if a <= 1e-6 {
                        *o = [0.0; 4];
                        continue;
                    }
                    let mut p = [0.0; 4];
                    for c in 0..3 {
                        p[c] = ((s[c] / a * levels).round() / levels) * a;
                    }
                    p[3] = a;
                    *o = p;
                }
            });
        }
        RadialBlur => {
            let amt = v[0] / 100.0 * 0.4;
            let (ccx, ccy) = (v[1] / 100.0 * fw, v[2] / 100.0 * fh);
            let src = img.clone();
            let n = 24;
            img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                for (x, o) in row.iter_mut().enumerate() {
                    let (xf, yf) = (x as f32 + 0.5, y as f32 + 0.5);
                    let mut acc = [0.0f32; 4];
                    for i in 0..n {
                        let k = 1.0 - amt * i as f32 / n as f32;
                        let s = src.sample_clamped(ccx + (xf - ccx) * k, ccy + (yf - ccy) * k);
                        for c in 0..4 {
                            acc[c] += s[c];
                        }
                    }
                    *o = acc.map(|a| a / n as f32);
                }
            });
        }
        SpinBlur => {
            let ang = v[0].to_radians();
            let (ccx, ccy) = (v[1] / 100.0 * fw, v[2] / 100.0 * fh);
            let src = img.clone();
            let n = 20;
            img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                for (x, o) in row.iter_mut().enumerate() {
                    let (dx, dy) = (x as f32 + 0.5 - ccx, y as f32 + 0.5 - ccy);
                    let mut acc = [0.0f32; 4];
                    for i in 0..n {
                        let a = (i as f32 / (n - 1) as f32 - 0.5) * ang;
                        let (s, c) = a.sin_cos();
                        let p = src.sample_clamped(ccx + dx * c - dy * s, ccy + dx * s + dy * c);
                        for ch in 0..4 {
                            acc[ch] += p[ch];
                        }
                    }
                    *o = acc.map(|a| a / n as f32);
                }
            });
        }
        TiltShift => {
            let pos = v[0] / 100.0 * fh;
            let band = v[1] / 100.0 * fh / 2.0;
            let sat = v[3] / 100.0;
            let mut blurred = img.clone();
            img::gaussian_blur(&mut blurred, v[2] / 2.0, v[2] / 2.0);
            img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                let d = ((y as f32 - pos).abs() - band).max(0.0) / (fh * 0.15);
                let k = d.clamp(0.0, 1.0);
                for (x, o) in row.iter_mut().enumerate() {
                    let b = blurred.px[y * w + x];
                    for c in 0..4 {
                        o[c] += (b[c] - o[c]) * k;
                    }
                    if o[3] > 1e-6 && sat > 0.0 {
                        let a = o[3];
                        let cc = [o[0] / a, o[1] / a, o[2] / a];
                        let l = luma(&cc);
                        for c in 0..3 {
                            o[c] = ((l + (cc[c] - l) * (1.0 + sat)).clamp(0.0, 1.0)) * a;
                        }
                    }
                }
            });
        }
        Fisheye => {
            let amt = v[0] / 100.0;
            let r = v[1] / 100.0 * fw.min(fh) * 0.5;
            let (ccx, ccy) = (fw / 2.0, fh / 2.0);
            resample(img, |x, y| {
                let (dx, dy) = (x - ccx, y - ccy);
                let d = (dx * dx + dy * dy).sqrt();
                if d >= r || d < 1e-3 {
                    return (x, y);
                }
                let nd = d / r;
                let k = if amt >= 0.0 { nd.powf(1.0 + amt * 1.5) / nd } else { nd.powf(1.0 / (1.0 - amt * 1.5)) / nd };
                (ccx + dx * k, ccy + dy * k)
            });
        }
        Kaleidoscope => {
            let segs = v[0].round().max(2.0);
            let rot = (v[1] + v[2] * t).to_radians();
            let seg = TAU / segs;
            let (ccx, ccy) = (fw / 2.0, fh / 2.0);
            resample(img, |x, y| {
                let (dx, dy) = (x - ccx, y - ccy);
                let r = (dx * dx + dy * dy).sqrt();
                let mut a = dy.atan2(dx) - rot;
                a = a.rem_euclid(seg);
                if a > seg / 2.0 {
                    a = seg - a;
                }
                let a = a + rot;
                (ccx + r * a.cos(), ccy + r * a.sin())
            });
            // fill outside the source by clamping
            let _ = PI;
        }
        Ripple => {
            let amp = v[0];
            let wl = v[1].max(1.0);
            let ph = t * v[2] * TAU;
            let (ccx, ccy) = (fw / 2.0, fh / 2.0);
            resample(img, |x, y| {
                let (dx, dy) = (x - ccx, y - ccy);
                let d = (dx * dx + dy * dy).sqrt().max(1e-3);
                let off = (d / wl * TAU - ph).sin() * amp;
                (x + dx / d * off, y + dy / d * off)
            });
        }
        CameraShake => {
            let inten = v[0];
            let sp = v[1];
            let ox = smooth_noise(t * sp, 1) * inten;
            let oy = smooth_noise(t * sp, 2) * inten;
            let rot = smooth_noise(t * sp, 3) * v[2].to_radians();
            let zoom = v[3] / 100.0;
            let (ccx, ccy) = (fw / 2.0, fh / 2.0);
            let (s, c) = (-rot).sin_cos();
            let src = img.clone();
            img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                for (x, o) in row.iter_mut().enumerate() {
                    let dx = x as f32 + 0.5 - ccx - ox;
                    let dy = y as f32 + 0.5 - ccy - oy;
                    let rx = (dx * c - dy * s) / zoom + ccx;
                    let ry = (dx * s + dy * c) / zoom + ccy;
                    *o = src.sample_clamped(rx, ry);
                }
            });
        }
        MirrorQuad => {
            let mode = v[0].round() as i32;
            resample(img, |x, y| match mode {
                0 => (if x > fw / 2.0 { fw - x } else { x }, y),
                1 => (x, if y > fh / 2.0 { fh - y } else { y }),
                2 => (if x > fw / 2.0 { fw - x } else { x }, if y > fh / 2.0 { fh - y } else { y }),
                _ => (if x < fw / 2.0 { fw - x } else { x }, y),
            });
        }
        Letterbox => {
            let mut size = v[0] / 100.0;
            if v[1] > 0.01 {
                let k = (cx.local_t as f32 / v[1]).clamp(0.0, 1.0);
                size *= 1.0 - (1.0 - k).powi(3);
            }
            let bar = (size * fh / 2.0).round() as usize;
            let c = img::premul([col[0], col[1], col[2], col[3]]);
            img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                if y < bar || y >= h.saturating_sub(bar) {
                    for o in row.iter_mut() {
                        *o = c;
                    }
                }
            });
        }
        LensFlare => {
            let (lx, ly) = (v[0] / 100.0 * fw, v[1] / 100.0 * fh);
            let inten = v[2] / 100.0;
            let streak = v[3] / 100.0;
            let (ccx, ccy) = (fw / 2.0, fh / 2.0);
            let diag = (fw * fw + fh * fh).sqrt();
            let ghosts: [(f32, f32, [f32; 3]); 5] = [
                (0.4, 0.05, [0.6, 0.8, 1.0]),
                (0.7, 0.025, [1.0, 0.6, 0.3]),
                (1.1, 0.07, [0.5, 1.0, 0.6]),
                (1.4, 0.035, [0.9, 0.5, 1.0]),
                (1.8, 0.1, [0.6, 0.7, 1.0]),
            ];
            img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                for (x, o) in row.iter_mut().enumerate() {
                    let (xf, yf) = (x as f32 + 0.5, y as f32 + 0.5);
                    let d = ((xf - lx).powi(2) + (yf - ly).powi(2)).sqrt() / diag;
                    let mut add = [0.0f32; 3];
                    let core = (0.02 / (d + 0.02)).powi(2) * 1.2 + (0.15 / (d + 0.15)).powi(3) * 0.3;
                    for c in 0..3 {
                        add[c] += core * col[c];
                    }
                    let sd = ((yf - ly).abs() / diag * 60.0 + 1.0).recip() * (1.0 - ((xf - lx).abs() / (fw * 0.6)).min(1.0));
                    for c in 0..3 {
                        add[c] += sd * streak * 0.6 * col[c];
                    }
                    for (pos, size, gc) in ghosts.iter() {
                        let gx = lx + (ccx - lx) * pos;
                        let gy = ly + (ccy - ly) * pos;
                        let gd = ((xf - gx).powi(2) + (yf - gy).powi(2)).sqrt() / diag;
                        if gd < *size {
                            let k = (1.0 - gd / size).powi(2) * 0.22;
                            for c in 0..3 {
                                add[c] += k * gc[c];
                            }
                        }
                    }
                    if o[3] > 0.0 {
                        for c in 0..3 {
                            o[c] = (o[c] + add[c] * inten * o[3]).min(o[3]);
                        }
                    }
                }
            });
        }
        Snow | Rain | Sparkles => {
            for d in dots(k, v, t, fw, fh) {
                splat(img, d[0], d[1], d[2], col, d[3]);
            }
        }
        k => {
            let _ = sepia;
            let _ = hsl_to_rgb;
            crate::effects_more::apply(k, v, col, col2, img, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::{Effect, apply_full};

    #[test]
    fn rain_drop_size_makes_bigger_drops() {
        let covered = |size: f32| {
            let mut img = Img::filled(480, 270, [0.0, 0.0, 0.0, 1.0]);
            let mut e = Effect::new(EffectKind::Rain);
            e.params[4] = crate::keyframe::Anim::new(size);
            apply_full(&e, &mut img, &FxCtx { local_t: 0.5, time: 1.3, scale: 0.25 * 4.0 });
            if let Ok(dir) = std::env::var("FX_OUT") {
                let bytes: Vec<u8> = img.px.iter().flat_map(|p| p.iter().map(|c| (c.clamp(0.0, 1.0) * 255.0) as u8)).collect();
                std::fs::write(format!("{dir}/rain_{size}.rgba"), bytes).unwrap();
            }
            img.px.iter().filter(|p| p[2] > 0.08).count()
        };
        let (thin, thick) = (covered(1.0), covered(6.0));
        covered(2.5);
        assert!(thin > 500, "rain is visible ({thin})");
        assert!(thick > thin * 2, "bigger drops cover more ({thin} → {thick})");
    }

    #[test]
    fn every_effect_runs_and_stays_finite() {
        let mut base = Img::new(48, 27);
        for (i, p) in base.px.iter_mut().enumerate() {
            let v = (i % 48) as f32 / 48.0;
            *p = [v, 0.5, 1.0 - v, 1.0];
        }
        for k in EffectKind::ALL {
            let mut img = base.clone();
            let mut e = Effect::new(k);
            e.mask = Some(Default::default());
            e.mix = 80.0;
            apply_full(&e, &mut img, &FxCtx { local_t: 0.5, time: 1.3, scale: 0.05 });
            assert!(img.px.iter().all(|p| p.iter().all(|c| c.is_finite())), "{k:?}");
        }
    }
}
