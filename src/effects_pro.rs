//! Finishing tools in the spirit of the big third-party packs (film emulation,
//! optical glows, beauty retouching) plus a library of one-click "Looks".
//! All algorithms are original implementations.

use crate::effects::{Effect, EffectCategory, EffectKind, FxCtx, ParamDef, hsl_to_rgb, rand01};
use crate::img::{self, Img, luma};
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
        FilmEmulation => "Film Emulation",
        Halation => "Halation",
        Diffusion => "Diffusion (Mist Filter)",
        LightRays => "Light Rays",
        StarGlint => "Star Glint",
        Prism => "Prism",
        SkinSmooth => "Skin Smoothing (Beauty)",
        OfxPlugin => "OpenFX Plugin",
        LensDefocus | Oversaturate | OverContrast | HueTint | ColorAdjust => crate::effects_lens::label(k),
        ComicBook | Manga | CelShade | SpeedLines | ComicPanel => crate::effects_comic::label(k),
        WindowRain | WindowShower | Mist | Fog => crate::effects_weather::label(k),
        _ => "?",
    }
}

pub fn category(k: EffectKind) -> EffectCategory {
    use EffectKind::*;
    match k {
        FilmEmulation => EffectCategory::Retro,
        Halation | Diffusion | LightRays | StarGlint | Prism => EffectCategory::Light,
        SkinSmooth => EffectCategory::Blur,
        LensDefocus | Oversaturate | OverContrast | HueTint | ColorAdjust => crate::effects_lens::category(k),
        ComicBook | Manga | CelShade | SpeedLines | ComicPanel => crate::effects_comic::category(k),
        WindowRain | WindowShower | Mist | Fog => crate::effects_weather::category(k),
        _ => EffectCategory::Stylize,
    }
}

pub fn params(k: EffectKind) -> &'static [ParamDef] {
    use EffectKind::*;
    match k {
        FilmEmulation => pd!(
            p("Film Stock", 0.0, (STOCKS.len() - 1) as f32, 0.0),
            p("Strength %", 0.0, 100.0, 100.0),
            p("Exposure", -2.0, 2.0, 0.0),
            p("Grain", 0.0, 100.0, 30.0),
            px("Grain Size", 0.5, 8.0, 1.4),
            p("Halation", 0.0, 100.0, 20.0),
        ),
        Halation => pd!(p("Threshold", 0.0, 100.0, 65.0), px("Radius", 1.0, 120.0, 18.0), p("Amount", 0.0, 200.0, 70.0)),
        Diffusion => pd!(p("Strength", 0.0, 100.0, 45.0), px("Radius", 2.0, 150.0, 28.0), p("Highlights Only", 0.0, 100.0, 50.0), p("Lift Blacks", 0.0, 100.0, 10.0)),
        LightRays => pd!(
            p("Center X %", -50.0, 150.0, 50.0),
            p("Center Y %", -50.0, 150.0, 25.0),
            p("Length %", 0.0, 100.0, 45.0),
            p("Intensity", 0.0, 400.0, 120.0),
            p("Threshold", 0.0, 100.0, 55.0),
        ),
        StarGlint => pd!(p("Threshold", 0.0, 100.0, 78.0), px("Length", 2.0, 400.0, 70.0), p("Rays", 1.0, 6.0, 2.0), p("Rotation", -180.0, 180.0, 20.0), p("Intensity", 0.0, 400.0, 140.0)),
        Prism => pd!(px("Spread", 0.0, 120.0, 14.0), p("Angle", -180.0, 180.0, 0.0), p("Bands", 3.0, 12.0, 7.0), p("Keep Center %", 0.0, 100.0, 30.0)),
        LensDefocus | Oversaturate | OverContrast | HueTint | ColorAdjust => crate::effects_lens::params(k),
        ComicBook | Manga | CelShade | SpeedLines | ComicPanel => crate::effects_comic::params(k),
        WindowRain | WindowShower | Mist | Fog => crate::effects_weather::params(k),
        SkinSmooth => pd!(p("Smoothing", 0.0, 100.0, 55.0), px("Radius", 1.0, 40.0, 7.0), p("Keep Detail", 0.0, 100.0, 35.0), p("Area", 0.0, 1.0, 1.0), p("Glow", 0.0, 100.0, 10.0)),
        _ => pd!(),
    }
}

pub fn color_param(k: EffectKind) -> Option<(&'static str, [f32; 4])> {
    use EffectKind::*;
    match k {
        Halation => Some(("Halo Color", [1.0, 0.32, 0.12, 1.0])),
        LightRays => Some(("Ray Tint", [1.0, 0.92, 0.75, 1.0])),
        StarGlint => Some(("Glint Tint", [1.0, 1.0, 1.0, 1.0])),
        LensDefocus | Oversaturate | OverContrast | HueTint | ColorAdjust => crate::effects_lens::color_param(k),
        ComicBook | Manga | CelShade | SpeedLines | ComicPanel => crate::effects_comic::color_param(k),
        WindowRain | WindowShower | Mist | Fog => crate::effects_weather::color_param(k),
        _ => None,
    }
}

pub fn color_param2(_k: EffectKind) -> Option<(&'static str, [f32; 4])> {
    None
}

pub fn description(k: EffectKind) -> &'static str {
    use EffectKind::*;
    match k {
        FilmEmulation => "Emulates motion-picture and photo film stocks: tone curve, colour response, grain that follows exposure, and halation.",
        Halation => "Red-orange glow that bleeds around highlights, as when light scatters through film.",
        Diffusion => "Soft mist / diffusion filter: highlights bloom, contrast softens, blacks lift slightly.",
        LightRays => "Volumetric light rays streaming from the bright parts of the image.",
        StarGlint => "Cross-screen star streaks on highlights (4, 6, 8… point stars).",
        Prism => "Spectral split: rainbow fringes, as if shot through a prism.",
        SkinSmooth => "Beauty retouch: smooths skin while keeping edges and detail. Area 1 = skin tones only.",
        OfxPlugin => "A third-party OpenFX plugin (the DaVinci Resolve plugin format).",
        LensDefocus | Oversaturate | OverContrast | HueTint | ColorAdjust => crate::effects_lens::description(k),
        ComicBook | Manga | CelShade | SpeedLines | ComicPanel => crate::effects_comic::description(k),
        WindowRain | WindowShower | Mist | Fog => crate::effects_weather::description(k),
        _ => "",
    }
}

/// Labels for choice-like parameters (shown as a dropdown).
pub fn choices(k: EffectKind, idx: usize) -> Option<&'static [&'static str]> {
    use EffectKind::*;
    match (k, idx) {
        (FilmEmulation, 0) => Some(&STOCK_NAMES),
        (SkinSmooth, 3) => Some(&["Whole image", "Skin tones only"]),
        (Strobe, 2) => Some(&["Flash colour", "Blink transparent", "Invert"]),
        (Dither, 2) => Some(&["Bayer pattern", "Noise"]),
        (Dither, 3) | (SelectiveColor, 6) => Some(&["Off", "On"]),
        (Tile, 2) => Some(&["Off", "On"]),
        (Halftone, 1) => Some(&["Black ink", "Colour (CMYK)"]),
        (OldFilm, 1) => Some(&["Sepia", "Black & white", "Faded colour"]),
        (LensDefocus | Oversaturate | OverContrast | HueTint | ColorAdjust, _) => crate::effects_lens::choices(k, idx),
        (ComicBook | Manga | CelShade | SpeedLines | ComicPanel, _) => crate::effects_comic::choices(k, idx),
        _ => None,
    }
}

// ------------------------------------------------------------------ film stocks

#[derive(Clone, Copy)]
pub(crate) struct Stock {
    /// Per-channel gamma (after the tone curve).
    pub(crate) gamma: [f32; 3],
    /// Per-channel gain.
    pub(crate) gain: [f32; 3],
    /// Per-channel black offset.
    pub(crate) lift: [f32; 3],
    pub(crate) contrast: f32,
    pub(crate) saturation: f32,
    pub(crate) shadow_tint: [f32; 3],
    pub(crate) high_tint: [f32; 3],
    pub(crate) fade: f32,
    pub(crate) mono: bool,
    /// Colour grain amount relative to luma grain.
    pub(crate) chroma_grain: f32,
}

const N: [f32; 3] = [0.0; 3];

const STOCK_NAMES: [&str; 10] = [
    "Warm Negative 400",
    "Fine Grain 50D",
    "Tungsten 500T",
    "Vivid Slide 100",
    "Cinema Print",
    "Bleach Bypass",
    "Faded Print",
    "Black & White 400",
    "Cross Process",
    "Instant Film",
];

pub(crate) const STOCKS: [Stock; 10] = [
    // warm, soft contrast portrait negative
    Stock { gamma: [0.96, 1.0, 1.06], gain: [1.03, 1.0, 0.95], lift: [0.012, 0.008, 0.0], contrast: 0.9, saturation: 0.92, shadow_tint: [0.0, 0.01, 0.02], high_tint: [0.03, 0.015, -0.02], fade: 0.02, mono: false, chroma_grain: 0.35 },
    // clean daylight stock, gentle
    Stock { gamma: [1.0, 1.0, 1.0], gain: [1.0, 1.0, 0.98], lift: [0.0, 0.0, 0.0], contrast: 1.05, saturation: 1.05, shadow_tint: [0.0, 0.0, 0.01], high_tint: [0.01, 0.005, 0.0], fade: 0.0, mono: false, chroma_grain: 0.2 },
    // tungsten-balanced: cool shadows, cyan-ish mids, warm highlights
    Stock { gamma: [1.04, 0.99, 0.94], gain: [0.97, 1.0, 1.05], lift: [0.0, 0.01, 0.02], contrast: 1.08, saturation: 0.95, shadow_tint: [-0.02, 0.01, 0.035], high_tint: [0.035, 0.012, -0.03], fade: 0.01, mono: false, chroma_grain: 0.45 },
    // punchy reversal stock
    Stock { gamma: [0.98, 0.98, 1.0], gain: [1.02, 1.0, 1.02], lift: [0.0, 0.0, 0.0], contrast: 1.3, saturation: 1.32, shadow_tint: [0.0, 0.0, 0.015], high_tint: [0.01, 0.01, 0.0], fade: 0.0, mono: false, chroma_grain: 0.25 },
    // print look: teal shadows, warm skin, rich contrast
    Stock { gamma: [0.97, 1.0, 1.02], gain: [1.03, 1.0, 0.96], lift: [0.0, 0.012, 0.022], contrast: 1.22, saturation: 1.05, shadow_tint: [-0.025, 0.015, 0.035], high_tint: [0.03, 0.012, -0.02], fade: 0.0, mono: false, chroma_grain: 0.3 },
    // silver retention: low saturation, high contrast
    Stock { gamma: [1.0, 1.0, 1.0], gain: [1.0, 1.0, 1.0], lift: [0.0, 0.0, 0.0], contrast: 1.45, saturation: 0.45, shadow_tint: [0.0, 0.005, 0.01], high_tint: [0.01, 0.01, 0.0], fade: 0.0, mono: false, chroma_grain: 0.15 },
    // faded print: lifted blacks, muted, warm
    Stock { gamma: [0.97, 1.0, 1.04], gain: [0.98, 0.97, 0.92], lift: [0.06, 0.05, 0.04], contrast: 0.82, saturation: 0.78, shadow_tint: [0.01, 0.0, 0.02], high_tint: [0.03, 0.02, -0.01], fade: 0.06, mono: false, chroma_grain: 0.3 },
    // monochrome with rich blacks
    Stock { gamma: [1.0, 1.0, 1.0], gain: [1.0, 1.0, 1.0], lift: [0.0, 0.0, 0.0], contrast: 1.2, saturation: 0.0, shadow_tint: N, high_tint: N, fade: 0.0, mono: true, chroma_grain: 0.0 },
    // cross-processed: yellow highlights, blue shadows, high saturation
    Stock { gamma: [0.92, 0.9, 1.15], gain: [1.05, 1.06, 0.85], lift: [0.0, 0.0, 0.06], contrast: 1.25, saturation: 1.3, shadow_tint: [-0.02, 0.0, 0.05], high_tint: [0.03, 0.04, -0.06], fade: 0.0, mono: false, chroma_grain: 0.5 },
    // instant photo: soft, creamy, green-ish shadows
    Stock { gamma: [0.95, 0.97, 1.03], gain: [1.0, 0.99, 0.92], lift: [0.03, 0.045, 0.03], contrast: 0.88, saturation: 0.85, shadow_tint: [-0.01, 0.025, 0.0], high_tint: [0.03, 0.02, -0.01], fade: 0.05, mono: false, chroma_grain: 0.35 },
];

/// Smooth S-curve around mid-grey with toe/shoulder roll-off.
fn s_curve(x: f32, contrast: f32) -> f32 {
    let x = x.clamp(0.0, 1.2);
    // highlight shoulder
    let x = if x > 0.8 { 0.8 + (x - 0.8) / (1.0 + (x - 0.8) * 2.5) } else { x };
    let c = contrast.max(0.05);
    let y = if x < 0.5 { 0.5 * (2.0 * x).powf(c) } else { 1.0 - 0.5 * (2.0 * (1.0 - x).max(0.0)).powf(c) };
    y.clamp(0.0, 1.0)
}

fn film_color(c: &mut [f32; 3], st: &Stock, exposure: f32) {
    let e = 2f32.powf(exposure);
    let mut v = [c[0] * e, c[1] * e, c[2] * e];
    if st.mono {
        // panchromatic response: a touch more red sensitivity
        let l = v[0] * 0.33 + v[1] * 0.55 + v[2] * 0.12;
        v = [l; 3];
    }
    for i in 0..3 {
        let t = s_curve(v[i], st.contrast);
        v[i] = (t.max(0.0).powf(st.gamma[i]) * st.gain[i] + st.lift[i]).max(0.0);
    }
    let l = luma(&v);
    let sat = st.saturation;
    for ch in v.iter_mut() {
        *ch = l + (*ch - l) * sat;
    }
    let sh = (1.0 - l).powi(2);
    let hi = l * l;
    for i in 0..3 {
        v[i] += st.shadow_tint[i] * sh + st.high_tint[i] * hi;
        v[i] = st.fade + v[i] * (1.0 - st.fade);
    }
    *c = [v[0].clamp(0.0, 1.0), v[1].clamp(0.0, 1.0), v[2].clamp(0.0, 1.0)];
}

/// Grain field: noise generated on a coarse grid (grain size) and upsampled,
/// so bigger grain is clumpier. Returns three channels in -0.5..0.5.
fn grain_field(w: usize, h: usize, size: f32, seed: u32) -> Vec<[f32; 3]> {
    let s = size.max(0.5);
    let gw = ((w as f32 / s).ceil() as usize + 2).max(2);
    let gh = ((h as f32 / s).ceil() as usize + 2).max(2);
    let grid: Vec<[f32; 3]> = (0..gw * gh)
        .into_par_iter()
        .map(|i| {
            let (x, y) = ((i % gw) as u32, (i / gw) as u32);
            [rand01(x, y, seed) - 0.5, rand01(x, y, seed ^ 0x9e37) - 0.5, rand01(x, y, seed ^ 0x7f4a) - 0.5]
        })
        .collect();
    let mut out = vec![[0.0f32; 3]; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let fy = y as f32 / s;
        let y0 = fy.floor() as usize;
        let ty = fy - y0 as f32;
        for (x, o) in row.iter_mut().enumerate() {
            let fx = x as f32 / s;
            let x0 = fx.floor() as usize;
            let tx = fx - x0 as f32;
            let g = |xx: usize, yy: usize| grid[yy.min(gh - 1) * gw + xx.min(gw - 1)];
            let (a, b, c, d) = (g(x0, y0), g(x0 + 1, y0), g(x0, y0 + 1), g(x0 + 1, y0 + 1));
            for i in 0..3 {
                let top = a[i] + (b[i] - a[i]) * tx;
                let bot = c[i] + (d[i] - c[i]) * tx;
                o[i] = top + (bot - top) * ty;
            }
        }
    });
    out
}

/// Highlights above `thr` (straight colour), premultiplied by alpha.
fn highlights(img: &Img, thr: f32, tint: [f32; 4], keep_color: bool) -> Img {
    let mut o = Img::new(img.w, img.h);
    o.px.par_iter_mut().zip(img.px.par_iter()).for_each(|(o, p)| {
        let a = p[3];
        if a <= 1e-5 {
            return;
        }
        let s = [p[0] / a, p[1] / a, p[2] / a];
        let l = luma(&s);
        let k = ((l - thr) / (1.0 - thr).max(0.02)).clamp(0.0, 1.0);
        let k = k * k * a;
        let base = if keep_color { s } else { [l; 3] };
        *o = [base[0] * tint[0] * k, base[1] * tint[1] * k, base[2] * tint[2] * k, k];
    });
    o
}

/// Downscale for expensive glow passes (returns image and factor).
fn shrink(img: &Img, max_w: usize) -> (Img, f32) {
    if img.w <= max_w {
        return (img.clone(), 1.0);
    }
    let f = max_w as f32 / img.w as f32;
    (img.resized(max_w, ((img.h as f32 * f).round() as usize).max(1)), f)
}

/// Add `glow` (possibly smaller) onto `img` with a screen-like blend.
fn add_glow(img: &mut Img, glow: &Img, amount: f32) {
    let (w, h) = (img.w, img.h);
    let (sx, sy) = (glow.w as f32 / w as f32, glow.h as f32 / h as f32);
    let same = glow.w == w && glow.h == h;
    img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            let g = if same { glow.px[y * w + x] } else { glow.sample_clamped((x as f32 + 0.5) * sx, (y as f32 + 0.5) * sy) };
            for i in 0..3 {
                let add = g[i] * amount;
                p[i] = p[i] + add * (1.0 - p[i].min(1.0) * 0.5);
            }
            p[3] = (p[3] + g[3] * amount * 0.5).min(1.0);
        }
    });
}

pub fn apply(k: EffectKind, v: &[f32], col: [f32; 4], _col2: [f32; 4], img: &mut Img, cx: &FxCtx) {
    use EffectKind::*;
    let (w, h) = (img.w, img.h);
    if w == 0 || h == 0 {
        return;
    }
    match k {
        FilmEmulation => {
            let st = STOCKS[(v[0].round() as usize).min(STOCKS.len() - 1)];
            let strength = v[1] / 100.0;
            let exposure = v[2];
            let grain = v[3] / 100.0;
            let hal = v[5] / 100.0;
            if hal > 0.0 {
                let (small, _) = shrink(img, 640);
                let mut hl = highlights(&small, 0.72, [1.0, 0.3, 0.1, 1.0], false);
                let sigma = small.w as f32 * 0.012;
                img::gaussian_blur(&mut hl, sigma, sigma);
                add_glow(img, &hl, hal * 1.2);
            }
            let orig = img.clone();
            img.map_straight(|c, _, _| film_color(c, &st, exposure));
            if strength < 0.999 {
                img.px.par_iter_mut().zip(orig.px.par_iter()).for_each(|(p, o)| {
                    for i in 0..3 {
                        p[i] = o[i] + (p[i] - o[i]) * strength;
                    }
                });
            }
            if grain > 0.0 {
                let frame = (cx.time * 24.0).floor() as u32;
                let field = grain_field(w, h, v[4], frame.wrapping_mul(2_654_435_761) ^ 0x51ed);
                let cg = st.chroma_grain;
                img.map_straight(|c, x, y| {
                    let n = field[y * w + x];
                    let l = luma(c);
                    // grain is strongest in the mid-tones, as with real emulsion
                    let amt = grain * 0.22 * (0.25 + 3.0 * l * (1.0 - l));
                    for i in 0..3 {
                        let g = n[0] + (n[i] - n[0]) * cg;
                        c[i] = (c[i] + g * amt).clamp(0.0, 1.0);
                    }
                });
            }
        }
        Halation => {
            let thr = v[0] / 100.0;
            let (small, f) = shrink(img, 800);
            let mut hl = highlights(&small, thr, [col[0], col[1], col[2], 1.0], false);
            let sigma = (v[1] * f * 0.6).max(0.5);
            img::gaussian_blur(&mut hl, sigma, sigma);
            add_glow(img, &hl, v[2] / 100.0 * 1.5);
        }
        Diffusion => {
            let strength = v[0] / 100.0;
            let hl_only = v[2] / 100.0;
            let lift = v[3] / 100.0 * 0.06;
            let (small, f) = shrink(img, 800);
            let mut b = small.clone();
            let sigma = (v[1] * f * 0.6).max(0.5);
            img::gaussian_blur(&mut b, sigma, sigma);
            let (bw, bh) = (b.w, b.h);
            let (sx, sy) = (bw as f32 / w as f32, bh as f32 / h as f32);
            img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                for (x, p) in row.iter_mut().enumerate() {
                    let a = p[3];
                    if a <= 1e-5 {
                        continue;
                    }
                    let g = b.sample_clamped((x as f32 + 0.5) * sx, (y as f32 + 0.5) * sy);
                    let ga = g[3].max(1e-5);
                    let gs = [g[0] / ga, g[1] / ga, g[2] / ga];
                    let gl = luma(&gs);
                    let wgt = strength * ((1.0 - hl_only) + hl_only * ((gl - 0.35) / 0.65).clamp(0.0, 1.0).powf(1.5));
                    for i in 0..3 {
                        let s = p[i] / a;
                        // screen blend of the blurred copy, plus soft black lift
                        let scr = 1.0 - (1.0 - s) * (1.0 - gs[i] * 0.85);
                        let o = s + (scr - s) * wgt;
                        p[i] = (lift + o * (1.0 - lift)).clamp(0.0, 1.0) * a;
                    }
                }
            });
        }
        LightRays => {
            let (small, f) = shrink(img, 480);
            let src = highlights(&small, v[4] / 100.0, [col[0], col[1], col[2], 1.0], true);
            let (sw, sh) = (src.w, src.h);
            let c = [v[0] / 100.0 * sw as f32, v[1] / 100.0 * sh as f32];
            let len = v[2] / 100.0;
            let steps = 40;
            let mut rays = Img::new(sw, sh);
            rays.px.par_chunks_mut(sw).enumerate().for_each(|(y, row)| {
                for (x, o) in row.iter_mut().enumerate() {
                    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                    let mut acc = [0.0f32; 4];
                    let mut wsum = 0.0;
                    for s in 0..steps {
                        let k = s as f32 / steps as f32;
                        let sc = 1.0 - len * k;
                        let q = src.sample_clamped(c[0] + (px - c[0]) * sc, c[1] + (py - c[1]) * sc);
                        let wgt = 1.0 - k * 0.85;
                        for i in 0..4 {
                            acc[i] += q[i] * wgt;
                        }
                        wsum += wgt;
                    }
                    *o = acc.map(|a| a / wsum);
                }
            });
            let _ = f;
            add_glow(img, &rays, v[3] / 100.0 * 1.6);
        }
        StarGlint => {
            let (small, f) = shrink(img, 640);
            let src = highlights(&small, v[0] / 100.0, [col[0], col[1], col[2], 1.0], true);
            let (sw, sh) = (src.w, src.h);
            let len = (v[1] * f).max(1.0);
            let rays = v[2].round().clamp(1.0, 6.0) as usize;
            let rot = v[3].to_radians();
            let dirs: Vec<[f32; 2]> = (0..rays)
                .map(|i| {
                    let a = rot + std::f32::consts::PI * i as f32 / rays as f32;
                    [a.cos(), a.sin()]
                })
                .collect();
            let steps = 20;
            let mut out = Img::new(sw, sh);
            out.px.par_chunks_mut(sw).enumerate().for_each(|(y, row)| {
                for (x, o) in row.iter_mut().enumerate() {
                    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                    let mut acc = [0.0f32; 4];
                    for d in &dirs {
                        for s in 1..=steps {
                            let k = s as f32 / steps as f32;
                            let wgt = (1.0 - k).powi(2) * 0.18;
                            for sign in [-1.0f32, 1.0] {
                                let q = src.sample(px + d[0] * len * k * sign, py + d[1] * len * k * sign);
                                for i in 0..4 {
                                    acc[i] += q[i] * wgt;
                                }
                            }
                        }
                    }
                    *o = acc;
                }
            });
            add_glow(img, &out, v[4] / 100.0);
        }
        Prism => {
            let spread = v[0];
            if spread <= 0.01 {
                return;
            }
            let ang = v[1].to_radians();
            let (dx, dy) = (ang.cos(), ang.sin());
            let n = v[2].round().clamp(3.0, 12.0) as usize;
            let keep = v[3] / 100.0;
            // spectral weights normalised so a neutral image stays neutral
            let mut wts: Vec<[f32; 3]> = (0..n).map(|i| hsl_to_rgb(0.8 * i as f32 / (n - 1) as f32, 1.0, 0.5)).collect();
            let mut sum = [0.0f32; 3];
            for w in &wts {
                for c in 0..3 {
                    sum[c] += w[c];
                }
            }
            for w in wts.iter_mut() {
                for c in 0..3 {
                    w[c] /= sum[c].max(1e-4);
                }
            }
            let src = img.clone();
            img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                for (x, o) in row.iter_mut().enumerate() {
                    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                    // spread grows towards the frame edges (like a real prism filter)
                    let r = (((px / w as f32 - 0.5).powi(2) + (py / h as f32 - 0.5).powi(2)).sqrt() * 2.0).min(1.0);
                    let s = spread * (keep + (1.0 - keep) * r);
                    let mut acc = [0.0f32; 4];
                    for (i, wt) in wts.iter().enumerate() {
                        let off = (i as f32 / (n - 1) as f32 - 0.5) * s;
                        let q = src.sample_clamped(px + dx * off, py + dy * off);
                        for c in 0..3 {
                            acc[c] += q[c] * wt[c];
                        }
                        acc[3] += q[3] / n as f32;
                    }
                    *o = acc;
                }
            });
        }
        SkinSmooth => {
            let amount = v[0] / 100.0;
            let detail = v[2] / 100.0;
            let skin_only = v[3] >= 0.5;
            let glow = v[4] / 100.0;
            let mut b = img.clone();
            let sigma = v[1].max(0.5);
            img::gaussian_blur(&mut b, sigma, sigma);
            // edge tolerance: low "keep detail" smooths more
            let tol = 0.02 + (1.0 - detail) * 0.12;
            img.px.par_iter_mut().zip(b.px.par_iter()).for_each(|(p, q)| {
                let a = p[3];
                if a <= 1e-5 {
                    return;
                }
                let s = [p[0] / a, p[1] / a, p[2] / a];
                let qa = q[3].max(1e-5);
                let bs = [q[0] / qa, q[1] / qa, q[2] / qa];
                let d = luma(&s) - luma(&bs);
                let edge = (-(d * d) / (tol * tol)).exp();
                let skin = if skin_only { skin_weight(s) } else { 1.0 };
                let k = amount * edge * skin;
                for i in 0..3 {
                    let o = s[i] + (bs[i] - s[i]) * k;
                    let o = o + (1.0 - o) * glow * 0.15 * skin;
                    p[i] = o.clamp(0.0, 1.0) * a;
                }
            });
        }
        LensDefocus | Oversaturate | OverContrast | HueTint | ColorAdjust => crate::effects_lens::apply(k, v, col, _col2, img, cx),
        ComicBook | Manga | CelShade | SpeedLines | ComicPanel => crate::effects_comic::apply(k, v, col, _col2, img, cx),
        WindowRain | WindowShower | Mist | Fog => crate::effects_weather::apply(k, v, col, _col2, img, cx),
        _ => {}
    }
}

/// Soft skin-tone likelihood from YCbCr chroma.
fn skin_weight(c: [f32; 3]) -> f32 {
    let (r, g, b) = (c[0] * 255.0, c[1] * 255.0, c[2] * 255.0);
    let cb = 128.0 - 0.168_736 * r - 0.331_264 * g + 0.5 * b;
    let cr = 128.0 + 0.5 * r - 0.418_688 * g - 0.081_312 * b;
    let soft = |v: f32, lo: f32, hi: f32, f: f32| ((v - lo) / f).clamp(0.0, 1.0) * ((hi - v) / f).clamp(0.0, 1.0);
    soft(cb, 77.0, 127.0, 8.0) * soft(cr, 133.0, 173.0, 8.0)
}

// ------------------------------------------------------------------ looks

/// Built-in one-click looks (effect chains), in the spirit of look-suite presets.
pub fn looks() -> Vec<(&'static str, &'static str, Vec<Effect>)> {
    use EffectKind as K;
    let with = |k: K, vals: &[(usize, f32)]| {
        let mut e = Effect::new(k);
        for (i, v) in vals {
            if let Some(a) = e.params.get_mut(*i) {
                *a = crate::keyframe::Anim::new(*v);
            }
        }
        e
    };
    let stock = |i: usize, grain: f32, hal: f32| with(K::FilmEmulation, &[(0, i as f32), (3, grain), (5, hal)]);
    vec![
        ("Blockbuster Teal & Orange", "Teal shadows, warm skin, rich contrast", vec![stock(4, 15.0, 10.0), with(K::Vibrance, &[(0, 20.0)]), with(K::Vignette, &[])]),
        ("Golden Hour", "Warm, glowing late-afternoon light", vec![with(K::Temperature, &[(0, 35.0), (1, 5.0)]), with(K::Diffusion, &[(0, 30.0)]), stock(0, 20.0, 25.0)]),
        ("Indie Film", "Soft warm negative with visible grain", vec![stock(0, 45.0, 30.0), with(K::FadeMatte, &[])]),
        ("Night City", "Tungsten stock, halation on lights, cool shadows", vec![stock(2, 35.0, 45.0), with(K::Halation, &[(0, 60.0), (2, 90.0)])]),
        ("Vivid Travel", "Punchy reversal colours", vec![stock(3, 10.0, 0.0), with(K::Clarity, &[(0, 25.0)])]),
        ("Gritty War Film", "Bleach bypass with heavy grain", vec![stock(5, 60.0, 0.0), with(K::Vignette, &[]), with(K::Clarity, &[(0, 35.0)])]),
        ("Vintage Print", "Faded, lifted blacks, warm cast", vec![stock(6, 50.0, 15.0), with(K::Vignette, &[])]),
        ("Classic Noir", "Rich black & white with grain and glow", vec![stock(7, 55.0, 0.0), with(K::Diffusion, &[(0, 25.0), (2, 70.0)]), with(K::Vignette, &[])]),
        ("Cross Processed", "Saturated, yellow-green highlights, blue shadows", vec![stock(8, 40.0, 0.0)]),
        ("Instant Memories", "Creamy instant-photo colours", vec![stock(9, 35.0, 10.0), with(K::Vignette, &[])]),
        ("Dreamy Mist", "Mist filter, soft highlights, light rays", vec![with(K::Diffusion, &[(0, 65.0), (2, 30.0), (3, 25.0)]), with(K::LightRays, &[(3, 70.0)])]),
        ("Starry Lights", "Star glints and halation on bright lights", vec![with(K::StarGlint, &[]), with(K::Halation, &[(2, 50.0)])]),
        ("Beauty Glow", "Smooth skin with a soft glow", vec![with(K::SkinSmooth, &[(4, 30.0)]), with(K::Diffusion, &[(0, 25.0), (2, 70.0)])]),
        ("Music Video Prism", "Rainbow prism edges with glow", vec![with(K::Prism, &[(0, 22.0)]), with(K::Glow, &[])]),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::Effect;

    fn ramp() -> Img {
        let mut im = Img::new(48, 32);
        for (i, p) in im.px.iter_mut().enumerate() {
            let u = (i % 48) as f32 / 48.0;
            let v = (i / 48) as f32 / 32.0;
            *p = [u, 0.3 + 0.6 * v, 1.0 - u, 1.0];
        }
        im
    }

    #[test]
    fn pro_effects_change_the_image_and_stay_in_range() {
        let cx = FxCtx { local_t: 0.0, time: 0.5, scale: 0.1 };
        for k in [EffectKind::FilmEmulation, EffectKind::Halation, EffectKind::Diffusion, EffectKind::LightRays, EffectKind::StarGlint, EffectKind::Prism, EffectKind::SkinSmooth] {
            let mut e = Effect::new(k);
            if k == EffectKind::SkinSmooth {
                e.params[3] = crate::keyframe::Anim::new(0.0);
            }
            let mut im = ramp();
            crate::effects::apply(&e, &mut im, &cx);
            let base = ramp();
            let diff: f32 = im.px.iter().zip(base.px.iter()).map(|(a, b)| (0..4).map(|i| (a[i] - b[i]).abs()).sum::<f32>()).sum();
            assert!(diff > 0.01, "{k:?} did nothing");
            assert!(im.px.iter().all(|p| p.iter().all(|c| c.is_finite() && *c >= -1e-4 && *c <= 2.0)), "{k:?} out of range");
        }
    }

    #[test]
    fn every_film_stock_renders() {
        for i in 0..STOCKS.len() {
            let mut e = Effect::new(EffectKind::FilmEmulation);
            e.params[0] = crate::keyframe::Anim::new(i as f32);
            let mut im = ramp();
            crate::effects::apply(&e, &mut im, &FxCtx { local_t: 0.0, time: 0.0, scale: 0.1 });
            assert!(im.px.iter().all(|p| p.iter().all(|c| c.is_finite())), "{}", STOCK_NAMES[i]);
        }
        assert_eq!(STOCK_NAMES.len(), STOCKS.len());
    }

    #[test]
    fn prism_keeps_grey_neutral() {
        let mut im = Img::filled(32, 32, [0.5, 0.5, 0.5, 1.0]);
        let e = Effect::new(EffectKind::Prism);
        crate::effects::apply(&e, &mut im, &FxCtx { local_t: 0.0, time: 0.0, scale: 1.0 });
        let p = im.px[16 * 32 + 16];
        assert!((p[0] - p[1]).abs() < 0.02 && (p[1] - p[2]).abs() < 0.02, "{p:?}");
    }

    #[test]
    fn looks_are_valid() {
        for (name, _, chain) in looks() {
            assert!(!chain.is_empty(), "{name}");
        }
    }
}
