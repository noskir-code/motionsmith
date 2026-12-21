//! Video effects (Premiere "Effects" / AE "Effects & Presets").
//!
//! Every effect has a list of animatable numeric parameters and optionally one
//! colour. Effects are applied to a clip's *layer* image (already transformed
//! into composition space), so blurs, glows and shadows can spill past the
//! clip bounds.

use crate::img::{self, Img, luma};
use crate::keyframe::Anim;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Hash)]
pub enum EffectCategory {
    Color,
    Blur,
    Stylize,
    Keying,
    Distort,
    Retro,
    Artistic,
    Light,
}

impl EffectCategory {
    pub const ALL: [EffectCategory; 8] = [
        EffectCategory::Color,
        EffectCategory::Blur,
        EffectCategory::Stylize,
        EffectCategory::Retro,
        EffectCategory::Artistic,
        EffectCategory::Light,
        EffectCategory::Distort,
        EffectCategory::Keying,
    ];
    pub fn label(self) -> &'static str {
        match self {
            EffectCategory::Color => "Color Correction",
            EffectCategory::Blur => "Blur & Sharpen",
            EffectCategory::Stylize => "Stylize",
            EffectCategory::Keying => "Keying",
            EffectCategory::Distort => "Distort",
            EffectCategory::Retro => "Film & Retro",
            EffectCategory::Artistic => "Artistic",
            EffectCategory::Light => "Light & Particles",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Hash)]
pub enum EffectKind {
    BrightnessContrast,
    Exposure,
    HueSaturation,
    Vibrance,
    Temperature,
    Levels,
    LiftGammaGain,
    Tint,
    BlackWhite,
    Sepia,
    Invert,
    Posterize,
    Threshold,
    Vignette,
    GaussianBlur,
    DirectionalBlur,
    Sharpen,
    Glow,
    DropShadow,
    Mosaic,
    Noise,
    FindEdges,
    Emboss,
    ChromaticAberration,
    OldFilm,
    Flip,
    ChromaKey,
    LumaKey,
    WaveWarp,
    Swirl,
    // ---- PowerDirector / Filmora style (see effects_extra.rs)
    Vhs,
    Glitch,
    Scanlines,
    LightLeak,
    NightVision,
    Thermal,
    FadeMatte,
    Cartoon,
    PencilSketch,
    Halftone,
    Duotone,
    ColorSplash,
    PixelArt,
    RadialBlur,
    SpinBlur,
    TiltShift,
    Fisheye,
    Kaleidoscope,
    Ripple,
    CameraShake,
    MirrorQuad,
    Letterbox,
    LensFlare,
    Snow,
    Rain,
    Sparkles,
    // ---- DaVinci Resolve style grading
    ColorWheels,
    Lut,
}

#[derive(Clone, Copy, Debug)]
pub struct ParamDef {
    pub name: &'static str,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    /// Pixel-unit params get scaled with render resolution.
    pub pixels: bool,
}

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

impl EffectKind {
    pub const ALL: [EffectKind; 58] = [
        EffectKind::BrightnessContrast,
        EffectKind::Exposure,
        EffectKind::HueSaturation,
        EffectKind::Vibrance,
        EffectKind::Temperature,
        EffectKind::Levels,
        EffectKind::LiftGammaGain,
        EffectKind::Tint,
        EffectKind::BlackWhite,
        EffectKind::Sepia,
        EffectKind::Invert,
        EffectKind::Posterize,
        EffectKind::Threshold,
        EffectKind::Vignette,
        EffectKind::GaussianBlur,
        EffectKind::DirectionalBlur,
        EffectKind::Sharpen,
        EffectKind::Glow,
        EffectKind::DropShadow,
        EffectKind::Mosaic,
        EffectKind::Noise,
        EffectKind::FindEdges,
        EffectKind::Emboss,
        EffectKind::ChromaticAberration,
        EffectKind::OldFilm,
        EffectKind::Flip,
        EffectKind::ChromaKey,
        EffectKind::LumaKey,
        EffectKind::WaveWarp,
        EffectKind::Swirl,
        EffectKind::Vhs,
        EffectKind::Glitch,
        EffectKind::Scanlines,
        EffectKind::LightLeak,
        EffectKind::NightVision,
        EffectKind::Thermal,
        EffectKind::FadeMatte,
        EffectKind::Cartoon,
        EffectKind::PencilSketch,
        EffectKind::Halftone,
        EffectKind::Duotone,
        EffectKind::ColorSplash,
        EffectKind::PixelArt,
        EffectKind::RadialBlur,
        EffectKind::SpinBlur,
        EffectKind::TiltShift,
        EffectKind::Fisheye,
        EffectKind::Kaleidoscope,
        EffectKind::Ripple,
        EffectKind::CameraShake,
        EffectKind::MirrorQuad,
        EffectKind::Letterbox,
        EffectKind::LensFlare,
        EffectKind::Snow,
        EffectKind::Rain,
        EffectKind::Sparkles,
    EffectKind::ColorWheels,
    EffectKind::Lut,
    ];

    pub fn label(self) -> &'static str {
        use EffectKind::*;
        match self {
            BrightnessContrast => "Brightness & Contrast",
            Exposure => "Exposure",
            HueSaturation => "Hue / Saturation",
            Vibrance => "Vibrance",
            Temperature => "Temperature & Tint",
            Levels => "Levels",
            LiftGammaGain => "Lift / Gamma / Gain",
            Tint => "Tint",
            BlackWhite => "Black & White",
            Sepia => "Sepia",
            Invert => "Invert",
            Posterize => "Posterize",
            Threshold => "Threshold",
            Vignette => "Vignette",
            GaussianBlur => "Gaussian Blur",
            DirectionalBlur => "Directional Blur",
            Sharpen => "Sharpen",
            Glow => "Glow",
            DropShadow => "Drop Shadow",
            Mosaic => "Mosaic",
            Noise => "Noise / Grain",
            FindEdges => "Find Edges",
            Emboss => "Emboss",
            ChromaticAberration => "Chromatic Aberration",
            OldFilm => "Old Film",
            Flip => "Mirror / Flip",
            ChromaKey => "Chroma Key (Green Screen)",
            LumaKey => "Luma Key",
            WaveWarp => "Wave Warp",
            Swirl => "Twirl",
            k => crate::effects_extra::label(k),
        }
    }

    pub fn category(self) -> EffectCategory {
        use EffectKind::*;
        match self {
            BrightnessContrast | Exposure | HueSaturation | Vibrance | Temperature | Levels
            | LiftGammaGain | Tint | BlackWhite | Sepia | Invert | Posterize | Threshold => {
                EffectCategory::Color
            }
            GaussianBlur | DirectionalBlur | Sharpen => EffectCategory::Blur,
            Vignette | Glow | DropShadow | Mosaic | Noise | FindEdges | Emboss
            | ChromaticAberration | OldFilm => EffectCategory::Stylize,
            ChromaKey | LumaKey => EffectCategory::Keying,
            Flip | WaveWarp | Swirl => EffectCategory::Distort,
            k => crate::effects_extra::category(k),
        }
    }

    pub fn params(self) -> &'static [ParamDef] {
        use EffectKind::*;
        match self {
            BrightnessContrast => pd!(p("Brightness", -100.0, 100.0, 0.0), p("Contrast", -100.0, 100.0, 0.0)),
            Exposure => pd!(p("Exposure (stops)", -4.0, 4.0, 0.0), p("Offset", -0.5, 0.5, 0.0), p("Gamma", 0.2, 3.0, 1.0)),
            HueSaturation => pd!(
                p("Hue", -180.0, 180.0, 0.0),
                p("Saturation", -100.0, 100.0, 0.0),
                p("Lightness", -100.0, 100.0, 0.0),
            ),
            Vibrance => pd!(p("Vibrance", -100.0, 100.0, 30.0)),
            Temperature => pd!(p("Temperature", -100.0, 100.0, 0.0), p("Tint", -100.0, 100.0, 0.0)),
            Levels => pd!(
                p("Input Black", 0.0, 255.0, 0.0),
                p("Input White", 0.0, 255.0, 255.0),
                p("Gamma", 0.1, 5.0, 1.0),
                p("Output Black", 0.0, 255.0, 0.0),
                p("Output White", 0.0, 255.0, 255.0),
            ),
            LiftGammaGain => pd!(
                p("Lift", -0.5, 0.5, 0.0),
                p("Gamma", 0.2, 3.0, 1.0),
                p("Gain", 0.0, 3.0, 1.0),
            ),
            Tint => pd!(p("Amount", 0.0, 100.0, 100.0)),
            BlackWhite => pd!(p("Amount", 0.0, 100.0, 100.0)),
            Sepia => pd!(p("Amount", 0.0, 100.0, 100.0)),
            Invert => pd!(p("Amount", 0.0, 100.0, 100.0)),
            Posterize => pd!(p("Levels", 2.0, 32.0, 6.0)),
            Threshold => pd!(p("Level", 0.0, 255.0, 128.0)),
            Vignette => pd!(
                p("Amount", -100.0, 100.0, 50.0),
                p("Size", 0.0, 100.0, 50.0),
                p("Feather", 1.0, 100.0, 50.0),
            ),
            GaussianBlur => pd!(px("Blurriness", 0.0, 200.0, 10.0), p("Horizontal %", 0.0, 100.0, 100.0), p("Vertical %", 0.0, 100.0, 100.0)),
            DirectionalBlur => pd!(px("Length", 0.0, 300.0, 20.0), p("Angle", -180.0, 180.0, 0.0)),
            Sharpen => pd!(p("Amount", 0.0, 300.0, 50.0), px("Radius", 0.5, 10.0, 1.5)),
            Glow => pd!(p("Threshold", 0.0, 100.0, 60.0), px("Radius", 0.0, 200.0, 20.0), p("Intensity", 0.0, 400.0, 100.0)),
            DropShadow => pd!(
                px("Distance", 0.0, 200.0, 12.0),
                p("Direction", -180.0, 180.0, 135.0),
                px("Softness", 0.0, 100.0, 10.0),
                p("Opacity", 0.0, 100.0, 60.0),
            ),
            Mosaic => pd!(px("Block Size", 1.0, 200.0, 20.0)),
            Noise => pd!(p("Amount", 0.0, 100.0, 20.0), p("Color Noise", 0.0, 1.0, 0.0)),
            FindEdges => pd!(p("Amount", 0.0, 100.0, 100.0), p("Invert", 0.0, 1.0, 0.0)),
            Emboss => pd!(p("Strength", 0.0, 10.0, 2.0), p("Blend", 0.0, 100.0, 0.0)),
            ChromaticAberration => pd!(px("Offset", 0.0, 50.0, 6.0)),
            OldFilm => pd!(p("Amount", 0.0, 100.0, 80.0)),
            Flip => pd!(p("Horizontal", 0.0, 1.0, 1.0), p("Vertical", 0.0, 1.0, 0.0)),
            ChromaKey => pd!(
                p("Tolerance", 0.0, 100.0, 30.0),
                p("Softness", 0.0, 100.0, 15.0),
                p("Spill Suppression", 0.0, 100.0, 50.0),
            ),
            LumaKey => pd!(p("Threshold", 0.0, 100.0, 20.0), p("Softness", 0.0, 100.0, 10.0), p("Key Out Bright", 0.0, 1.0, 0.0)),
            WaveWarp => pd!(
                px("Amplitude", 0.0, 200.0, 15.0),
                px("Wavelength", 4.0, 1000.0, 120.0),
                p("Speed (cycles/s)", -10.0, 10.0, 1.0),
                p("Vertical", 0.0, 1.0, 0.0),
            ),
            Swirl => pd!(p("Angle", -1080.0, 1080.0, 180.0), p("Radius %", 1.0, 100.0, 50.0)),
            k => crate::effects_extra::params(k),
        }
    }

    /// Optional colour parameter (label, default straight RGBA).
    pub fn color_param(self) -> Option<(&'static str, [f32; 4])> {
        use EffectKind::*;
        match self {
            Tint => Some(("Map White To", [1.0, 0.75, 0.45, 1.0])),
            Glow => Some(("Glow Color", [1.0, 1.0, 1.0, 1.0])),
            DropShadow => Some(("Shadow Color", [0.0, 0.0, 0.0, 1.0])),
            ChromaKey => Some(("Key Color", [0.0, 1.0, 0.0, 1.0])),
            Vignette => Some(("Color", [0.0, 0.0, 0.0, 1.0])),
            k => crate::effects_extra::color_param(k),
        }
    }

    /// Optional second colour parameter.
    pub fn color_param2(self) -> Option<(&'static str, [f32; 4])> {
        crate::effects_extra::color_param2(self)
    }

    pub fn description(self) -> &'static str {
        use EffectKind::*;
        match self {
            BrightnessContrast => "Simple brightness and contrast adjustment.",
            Exposure => "Photographic exposure in stops, with offset and gamma.",
            HueSaturation => "Rotate hue, change saturation and lightness.",
            Vibrance => "Boost muted colours more than saturated ones.",
            Temperature => "Warm / cool white balance and green-magenta tint.",
            Levels => "Remap input black/white points with gamma.",
            LiftGammaGain => "Three-way tonal correction for shadows, mids and highlights.",
            Tint => "Map luminance to a gradient from black to a colour.",
            BlackWhite => "Desaturate to monochrome.",
            Sepia => "Warm vintage monochrome.",
            Invert => "Invert colours.",
            Posterize => "Reduce the number of tonal levels.",
            Threshold => "High-contrast black and white.",
            Vignette => "Darken (or lighten) the frame edges.",
            GaussianBlur => "Smooth blur, optionally only horizontal or vertical.",
            DirectionalBlur => "Motion-style blur along an angle.",
            Sharpen => "Unsharp-mask sharpening.",
            Glow => "Blooms bright areas.",
            DropShadow => "Casts a soft shadow behind the layer.",
            Mosaic => "Pixelate into blocks.",
            Noise => "Add film grain; animates every frame.",
            FindEdges => "Outline edges.",
            Emboss => "Relief look.",
            ChromaticAberration => "RGB channel split lens effect.",
            OldFilm => "Sepia, grain, flicker, scratches and vignette.",
            Flip => "Mirror horizontally and/or vertically.",
            ChromaKey => "Remove a background colour (green/blue screen).",
            LumaKey => "Key out dark (or bright) areas.",
            WaveWarp => "Animated sine wave distortion.",
            Swirl => "Twist the image around its centre.",
            k => crate::effects_extra::description(k),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Effect {
    pub kind: EffectKind,
    pub enabled: bool,
    pub params: Vec<Anim>,
    #[serde(default)]
    pub color: [f32; 4],
    #[serde(default = "white")]
    pub color2: [f32; 4],
    /// Blend between the original and the processed image, percent.
    #[serde(default = "hundred")]
    pub mix: f32,
    /// Restrict the effect to a region of the frame.
    #[serde(default)]
    pub mask: Option<EffectMask>,
    /// External file used by the effect (e.g. a .cube LUT).
    #[serde(default)]
    pub file: Option<std::path::PathBuf>,
}

fn white() -> [f32; 4] {
    [1.0; 4]
}
fn hundred() -> f32 {
    100.0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum MaskShape {
    #[default]
    Rectangle,
    Ellipse,
}

/// Effect mask in frame-relative units (0..1), keyframeable.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EffectMask {
    pub shape: MaskShape,
    pub x: Anim,
    pub y: Anim,
    pub w: Anim,
    pub h: Anim,
    /// Edge softness in project pixels.
    pub feather: f32,
    pub invert: bool,
}

impl Default for EffectMask {
    fn default() -> Self {
        Self {
            shape: MaskShape::Ellipse,
            x: Anim::new(0.5),
            y: Anim::new(0.5),
            w: Anim::new(0.4),
            h: Anim::new(0.5),
            feather: 30.0,
            invert: false,
        }
    }
}

impl EffectMask {
    /// Mask weight (0..1) at output pixel (x, y) for a w×h frame.
    pub fn weights(&self, w: usize, h: usize, local: f64, scale: f32) -> Vec<f32> {
        let (fw, fh) = (w as f32, h as f32);
        let cx = self.x.eval(local) * fw;
        let cy = self.y.eval(local) * fh;
        let hw = (self.w.eval(local) * fw / 2.0).max(1.0);
        let hh = (self.h.eval(local) * fh / 2.0).max(1.0);
        let feather = (self.feather * scale).max(0.5);
        let shape = self.shape;
        let invert = self.invert;
        let mut out = vec![0f32; w * h];
        out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for (x, o) in row.iter_mut().enumerate() {
                let dx = x as f32 + 0.5 - cx;
                let dy = y as f32 + 0.5 - cy;
                // signed distance to the edge (negative inside)
                let d = match shape {
                    MaskShape::Rectangle => {
                        let qx = dx.abs() - hw;
                        let qy = dy.abs() - hh;
                        (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0)
                    }
                    MaskShape::Ellipse => {
                        let k = ((dx / hw).powi(2) + (dy / hh).powi(2)).sqrt();
                        (k - 1.0) * hw.min(hh)
                    }
                };
                let m = (0.5 - d / feather).clamp(0.0, 1.0);
                let m = m * m * (3.0 - 2.0 * m);
                *o = if invert { 1.0 - m } else { m };
            }
        });
        out
    }
}

impl Effect {
    pub fn new(kind: EffectKind) -> Self {
        Self {
            kind,
            enabled: true,
            params: kind.params().iter().map(|d| Anim::new(d.default)).collect(),
            color: kind.color_param().map(|c| c.1).unwrap_or([1.0; 4]),
            color2: kind.color_param2().map(|c| c.1).unwrap_or([1.0; 4]),
            mix: 100.0,
            mask: None,
            file: None,
        }
    }

    /// Fix up after loading an older project with a different param count.
    pub fn normalize(&mut self) {
        let defs = self.kind.params();
        self.params.truncate(defs.len());
        while self.params.len() < defs.len() {
            self.params.push(Anim::new(defs[self.params.len()].default));
        }
    }

    pub fn animated(&self) -> bool {
        self.params.iter().any(|a| a.animated())
            || self.mask.as_ref().map(|m| m.x.animated() || m.y.animated() || m.w.animated() || m.h.animated()).unwrap_or(false)
    }
}

/// Context for applying effects.
pub struct FxCtx {
    /// Clip-local time (for keyframes).
    pub local_t: f64,
    /// Absolute timeline time (for time-based noise etc.).
    pub time: f64,
    /// Output pixels per project pixel.
    pub scale: f32,
}

/// Apply an effect honouring its mix amount and mask.
pub fn apply_full(effect: &Effect, img: &mut Img, cx: &FxCtx) {
    if !effect.enabled || effect.mix <= 0.0 {
        return;
    }
    if effect.mix >= 99.95 && effect.mask.is_none() {
        apply(effect, img, cx);
        return;
    }
    let orig = img.clone();
    apply(effect, img, cx);
    let mix = (effect.mix / 100.0).clamp(0.0, 1.0);
    let weights = effect.mask.as_ref().map(|m| m.weights(img.w, img.h, cx.local_t, cx.scale));
    img.px.par_iter_mut().zip(orig.px.par_iter()).enumerate().for_each(|(i, (p, o))| {
        let k = mix * weights.as_ref().map(|w| w[i]).unwrap_or(1.0);
        for c in 0..4 {
            p[c] = o[c] + (p[c] - o[c]) * k;
        }
    });
}

pub fn apply(effect: &Effect, img: &mut Img, cx: &FxCtx) {
    if !effect.enabled {
        return;
    }
    let defs = effect.kind.params();
    let v: Vec<f32> = effect
        .params
        .iter()
        .zip(defs)
        .map(|(a, d)| {
            let x = a.eval(cx.local_t).clamp(d.min.min(d.max), d.max.max(d.min));
            if d.pixels { x * cx.scale } else { x }
        })
        .collect();
    let col = effect.color;
    use EffectKind::*;
    match effect.kind {
        BrightnessContrast => {
            let b = v[0] / 100.0 * 0.5;
            let c = v[1] / 100.0;
            let k = if c >= 0.0 { 1.0 / (1.0 - c * 0.99) } else { 1.0 + c };
            img.map_straight(|p, _, _| {
                for ch in p.iter_mut() {
                    *ch = (*ch - 0.5) * k + 0.5 + b;
                }
            });
        }
        Exposure => {
            let gain = 2f32.powf(v[0]);
            let off = v[1];
            let g = 1.0 / v[2].max(0.01);
            img.map_straight(|p, _, _| {
                for ch in p.iter_mut() {
                    *ch = ((*ch * gain + off).max(0.0)).powf(g);
                }
            });
        }
        HueSaturation => {
            let hue = v[0];
            let sat = 1.0 + v[1] / 100.0;
            let light = v[2] / 100.0;
            img.map_straight(|p, _, _| {
                let (mut h, mut s, mut l) = rgb_to_hsl(*p);
                h = (h + hue / 360.0).rem_euclid(1.0);
                s = (s * sat).clamp(0.0, 1.0);
                l = if light >= 0.0 { l + (1.0 - l) * light } else { l * (1.0 + light) };
                *p = hsl_to_rgb(h, s, l);
            });
        }
        Vibrance => {
            let amt = v[0] / 100.0;
            img.map_straight(|p, _, _| {
                let mx = p[0].max(p[1]).max(p[2]);
                let mn = p[0].min(p[1]).min(p[2]);
                let sat = mx - mn;
                let k = 1.0 + amt * (1.0 - sat) * 1.5;
                let l = luma(p);
                for ch in p.iter_mut() {
                    *ch = l + (*ch - l) * k;
                }
            });
        }
        Temperature => {
            let t = v[0] / 100.0 * 0.25;
            let tint = v[1] / 100.0 * 0.2;
            img.map_straight(|p, _, _| {
                p[0] += t;
                p[2] -= t;
                p[1] -= tint;
                p[0] += tint * 0.5;
                p[2] += tint * 0.5;
            });
        }
        Levels => {
            let ib = v[0] / 255.0;
            let iw = (v[1] / 255.0).max(ib + 1e-3);
            let g = 1.0 / v[2].max(0.01);
            let ob = v[3] / 255.0;
            let ow = v[4] / 255.0;
            img.map_straight(|p, _, _| {
                for ch in p.iter_mut() {
                    let x = ((*ch - ib) / (iw - ib)).clamp(0.0, 1.0).powf(g);
                    *ch = ob + x * (ow - ob);
                }
            });
        }
        LiftGammaGain => {
            let (lift, gamma, gain) = (v[0], 1.0 / v[1].max(0.01), v[2]);
            img.map_straight(|p, _, _| {
                for ch in p.iter_mut() {
                    let x = (*ch * gain + lift * (1.0 - *ch)).max(0.0);
                    *ch = x.powf(gamma);
                }
            });
        }
        Tint => {
            let amt = v[0] / 100.0;
            img.map_straight(|p, _, _| {
                let l = luma(p);
                for i in 0..3 {
                    let t = col[i] * l;
                    p[i] += (t - p[i]) * amt;
                }
            });
        }
        BlackWhite => {
            let amt = v[0] / 100.0;
            img.map_straight(|p, _, _| {
                let l = luma(p);
                for ch in p.iter_mut() {
                    *ch += (l - *ch) * amt;
                }
            });
        }
        Sepia => {
            let amt = v[0] / 100.0;
            img.map_straight(|p, _, _| sepia(p, amt));
        }
        Invert => {
            let amt = v[0] / 100.0;
            img.map_straight(|p, _, _| {
                for ch in p.iter_mut() {
                    *ch += (1.0 - 2.0 * *ch) * amt;
                }
            });
        }
        Posterize => {
            let n = v[0].round().max(2.0) - 1.0;
            img.map_straight(|p, _, _| {
                for ch in p.iter_mut() {
                    *ch = (*ch * n).round() / n;
                }
            });
        }
        Threshold => {
            let lv = v[0] / 255.0;
            img.map_straight(|p, _, _| {
                let o = if luma(p) >= lv { 1.0 } else { 0.0 };
                *p = [o; 3];
            });
        }
        Vignette => vignette(img, v[0] / 100.0, v[1] / 100.0, v[2] / 100.0, col),
        GaussianBlur => {
            let sigma = v[0] / 2.0;
            img::gaussian_blur(img, sigma * v[1] / 100.0, sigma * v[2] / 100.0);
        }
        DirectionalBlur => directional_blur(img, v[0], v[1].to_radians()),
        Sharpen => {
            let mut blurred = img.clone();
            img::gaussian_blur(&mut blurred, v[1], v[1]);
            let amt = v[0] / 100.0;
            img.px.par_iter_mut().zip(blurred.px.par_iter()).for_each(|(a, b)| {
                for i in 0..3 {
                    a[i] = (a[i] + (a[i] - b[i]) * amt).clamp(0.0, a[3]);
                }
            });
        }
        Glow => glow(img, v[0] / 100.0, v[1], v[2] / 100.0, col),
        DropShadow => drop_shadow(img, v[0], v[1].to_radians(), v[2], v[3] / 100.0, col),
        Mosaic => mosaic(img, v[0].max(1.0) as usize),
        Noise => noise(img, v[0] / 100.0, v[1] > 0.5, cx.time),
        FindEdges => find_edges(img, v[0] / 100.0, v[1] > 0.5),
        Emboss => emboss(img, v[0], v[1] / 100.0),
        ChromaticAberration => chromatic(img, v[0]),
        OldFilm => old_film(img, v[0] / 100.0, cx.time, cx.scale),
        Flip => {
            let (fh, fv) = (v[0] > 0.5, v[1] > 0.5);
            if fh || fv {
                let src = img.clone();
                let (w, h) = (img.w, img.h);
                img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                    let sy = if fv { h - 1 - y } else { y };
                    for (x, p) in row.iter_mut().enumerate() {
                        let sx = if fh { w - 1 - x } else { x };
                        *p = src.px[sy * w + sx];
                    }
                });
            }
        }
        ChromaKey => chroma_key(img, col, v[0] / 100.0, v[1] / 100.0, v[2] / 100.0),
        LumaKey => {
            let th = v[0] / 100.0;
            let soft = (v[1] / 100.0).max(1e-3);
            let bright = v[2] > 0.5;
            img.px.par_iter_mut().for_each(|p| {
                if p[3] <= 1e-6 {
                    return;
                }
                let c = [p[0] / p[3], p[1] / p[3], p[2] / p[3]];
                let mut l = luma(&c);
                if bright {
                    l = 1.0 - l;
                }
                let k = ((l - th) / soft).clamp(0.0, 1.0);
                for ch in p.iter_mut() {
                    *ch *= k;
                }
            });
        }
        WaveWarp => {
            let amp = v[0];
            let wl = v[1].max(1.0);
            let phase = cx.time as f32 * v[2] * std::f32::consts::TAU;
            let vertical = v[3] > 0.5;
            let src = img.clone();
            let w = img.w;
            img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                for (x, p) in row.iter_mut().enumerate() {
                    let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                    *p = if vertical {
                        let d = (fx / wl * std::f32::consts::TAU + phase).sin() * amp;
                        src.sample(fx, fy + d)
                    } else {
                        let d = (fy / wl * std::f32::consts::TAU + phase).sin() * amp;
                        src.sample(fx + d, fy)
                    };
                }
            });
        }
        Swirl => {
            let angle = v[0].to_radians();
            let src = img.clone();
            let (w, h) = (img.w as f32, img.h as f32);
            let r = (v[1] / 100.0) * w.min(h) * 0.5 * 1.4;
            let (cxp, cyp) = (w / 2.0, h / 2.0);
            let wi = img.w;
            img.px.par_chunks_mut(wi).enumerate().for_each(|(y, row)| {
                for (x, p) in row.iter_mut().enumerate() {
                    let dx = x as f32 + 0.5 - cxp;
                    let dy = y as f32 + 0.5 - cyp;
                    let d = (dx * dx + dy * dy).sqrt();
                    if d < r {
                        let f = 1.0 - d / r;
                        let a = angle * f * f;
                        let (s, c) = a.sin_cos();
                        *p = src.sample(cxp + dx * c - dy * s, cyp + dx * s + dy * c);
                    }
                }
            });
        }
        EffectKind::Lut => crate::grading::apply_lut(effect.file.as_deref(), v[0] / 100.0, img),
        EffectKind::ColorWheels => crate::grading::apply_wheels(&v, img),
        k => crate::effects_extra::apply(k, &v, col, effect.color2, img, cx),
    }
}

// ------------------------------------------------------------------ helpers

pub fn rgb_to_hsl(c: [f32; 3]) -> (f32, f32, f32) {
    let mx = c[0].max(c[1]).max(c[2]);
    let mn = c[0].min(c[1]).min(c[2]);
    let l = (mx + mn) / 2.0;
    if (mx - mn).abs() < 1e-6 {
        return (0.0, 0.0, l);
    }
    let d = mx - mn;
    let s = if l > 0.5 { d / (2.0 - mx - mn) } else { d / (mx + mn) };
    let h = if mx == c[0] {
        (c[1] - c[2]) / d + if c[1] < c[2] { 6.0 } else { 0.0 }
    } else if mx == c[1] {
        (c[2] - c[0]) / d + 2.0
    } else {
        (c[0] - c[1]) / d + 4.0
    };
    (h / 6.0, s, l)
}

pub fn hsl_to_rgb(h: f32, s: f32, l: f32) -> [f32; 3] {
    if s <= 1e-6 {
        return [l; 3];
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let f = |mut t: f32| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    [f(h + 1.0 / 3.0), f(h), f(h - 1.0 / 3.0)]
}

pub(crate) fn sepia(p: &mut [f32; 3], amt: f32) {
    let r = 0.393 * p[0] + 0.769 * p[1] + 0.189 * p[2];
    let g = 0.349 * p[0] + 0.686 * p[1] + 0.168 * p[2];
    let b = 0.272 * p[0] + 0.534 * p[1] + 0.131 * p[2];
    p[0] += (r - p[0]) * amt;
    p[1] += (g - p[1]) * amt;
    p[2] += (b - p[2]) * amt;
}

#[inline]
pub(crate) fn hash(x: u32) -> u32 {
    let mut x = x.wrapping_mul(0x9E37_79B9) ^ 0x85EB_CA6B;
    x ^= x >> 16;
    x = x.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^ (x >> 16)
}

#[inline]
pub(crate) fn rand01(a: u32, b: u32, c: u32) -> f32 {
    (hash(a ^ hash(b ^ hash(c))) & 0xFFFFFF) as f32 / 16777215.0
}

fn vignette(img: &mut Img, amount: f32, size: f32, feather: f32, col: [f32; 4]) {
    let (w, h) = (img.w as f32, img.h as f32);
    let inner = 0.25 + size * 0.6;
    let soft = feather.max(0.01) * 0.8;
    let wi = img.w;
    img.px.par_chunks_mut(wi).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            let dx = (x as f32 + 0.5) / w * 2.0 - 1.0;
            let dy = (y as f32 + 0.5) / h * 2.0 - 1.0;
            let d = (dx * dx + dy * dy).sqrt() / std::f32::consts::SQRT_2 * 1.414;
            let k = ((d - inner) / soft).clamp(0.0, 1.0);
            let k = k * k * (3.0 - 2.0 * k) * amount.abs();
            let target = if amount >= 0.0 { [col[0], col[1], col[2]] } else { [1.0, 1.0, 1.0] };
            for i in 0..3 {
                p[i] += (target[i] * p[3] - p[i]) * k;
            }
        }
    });
}

fn directional_blur(img: &mut Img, length: f32, angle: f32) {
    if length < 0.5 {
        return;
    }
    let src = img.clone();
    let (dx, dy) = (angle.cos(), angle.sin());
    let n = (length.ceil() as usize).clamp(2, 64);
    let w = img.w;
    img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            let mut acc = [0.0f32; 4];
            for i in 0..n {
                let t = (i as f32 / (n - 1) as f32 - 0.5) * length;
                let s = src.sample_clamped(x as f32 + 0.5 + dx * t, y as f32 + 0.5 + dy * t);
                for c in 0..4 {
                    acc[c] += s[c];
                }
            }
            for c in 0..4 {
                p[c] = acc[c] / n as f32;
            }
        }
    });
}

fn glow(img: &mut Img, threshold: f32, radius: f32, intensity: f32, col: [f32; 4]) {
    let mut bright = img.clone();
    bright.px.par_iter_mut().for_each(|p| {
        if p[3] <= 1e-6 {
            *p = [0.0; 4];
            return;
        }
        let c = [p[0] / p[3], p[1] / p[3], p[2] / p[3]];
        let l = luma(&c);
        let k = ((l - threshold) / (1.0 - threshold).max(1e-3)).clamp(0.0, 1.0) * p[3];
        *p = [c[0] * col[0] * k, c[1] * col[1] * k, c[2] * col[2] * k, k];
    });
    img::gaussian_blur(&mut bright, radius / 2.0, radius / 2.0);
    img.px.par_iter_mut().zip(bright.px.par_iter()).for_each(|(a, b)| {
        for i in 0..3 {
            a[i] = (a[i] + b[i] * intensity).min(1.0);
        }
        a[3] = (a[3] + b[3] * intensity).min(1.0);
        for i in 0..3 {
            a[i] = a[i].min(a[3]);
        }
    });
}

fn drop_shadow(img: &mut Img, dist: f32, angle: f32, soft: f32, opacity: f32, col: [f32; 4]) {
    let (ox, oy) = (angle.cos() * dist, angle.sin() * dist);
    let w = img.w;
    let mut sh = Img::new(img.w, img.h);
    {
        let src = &*img;
        sh.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for (x, p) in row.iter_mut().enumerate() {
                let a = src.sample(x as f32 + 0.5 - ox, y as f32 + 0.5 - oy)[3] * opacity * col[3];
                *p = [col[0] * a, col[1] * a, col[2] * a, a];
            }
        });
    }
    img::gaussian_blur(&mut sh, soft / 2.0, soft / 2.0);
    // layer over shadow
    img.px.par_iter_mut().zip(sh.px.par_iter()).for_each(|(a, s)| {
        let k = 1.0 - a[3];
        for i in 0..4 {
            a[i] += s[i] * k;
        }
    });
}

fn mosaic(img: &mut Img, block: usize) {
    if block <= 1 {
        return;
    }
    let (w, h) = (img.w, img.h);
    let bw = w.div_ceil(block);
    let bh = h.div_ceil(block);
    let mut avg = vec![[0.0f32; 4]; bw * bh];
    avg.par_chunks_mut(bw).enumerate().for_each(|(by, row)| {
        for (bx, a) in row.iter_mut().enumerate() {
            let mut acc = [0.0f32; 4];
            let mut n = 0.0;
            for y in by * block..((by + 1) * block).min(h) {
                for x in bx * block..((bx + 1) * block).min(w) {
                    let p = img.px[y * w + x];
                    for c in 0..4 {
                        acc[c] += p[c];
                    }
                    n += 1.0;
                }
            }
            *a = [acc[0] / n, acc[1] / n, acc[2] / n, acc[3] / n];
        }
    });
    img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            *p = avg[(y / block) * bw + x / block];
        }
    });
}

fn noise(img: &mut Img, amount: f32, color: bool, time: f64) {
    let seed = (time * 1000.0) as u32;
    let w = img.w;
    img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            if p[3] <= 1e-6 {
                continue;
            }
            let n = rand01(x as u32, y as u32, seed) - 0.5;
            if color {
                let n2 = rand01(x as u32, y as u32, seed ^ 0xABCD) - 0.5;
                let n3 = rand01(x as u32, y as u32, seed ^ 0x1234) - 0.5;
                p[0] = (p[0] + n * amount * p[3]).clamp(0.0, p[3]);
                p[1] = (p[1] + n2 * amount * p[3]).clamp(0.0, p[3]);
                p[2] = (p[2] + n3 * amount * p[3]).clamp(0.0, p[3]);
            } else {
                for c in 0..3 {
                    p[c] = (p[c] + n * amount * p[3]).clamp(0.0, p[3]);
                }
            }
        }
    });
}

fn find_edges(img: &mut Img, amount: f32, invert: bool) {
    let src = img.clone();
    let w = img.w;
    img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            let (xi, yi) = (x as isize, y as isize);
            let l = |dx: isize, dy: isize| {
                let s = src.get_c(xi + dx, yi + dy);
                0.2126 * s[0] + 0.7152 * s[1] + 0.0722 * s[2]
            };
            let gx = -l(-1, -1) - 2.0 * l(-1, 0) - l(-1, 1) + l(1, -1) + 2.0 * l(1, 0) + l(1, 1);
            let gy = -l(-1, -1) - 2.0 * l(0, -1) - l(1, -1) + l(-1, 1) + 2.0 * l(0, 1) + l(1, 1);
            let mut e = (gx * gx + gy * gy).sqrt().min(1.0);
            if invert {
                e = 1.0 - e;
            }
            let a = p[3];
            for c in 0..3 {
                p[c] += (e * a - p[c]) * amount;
            }
        }
    });
}

fn emboss(img: &mut Img, strength: f32, blend: f32) {
    let src = img.clone();
    let w = img.w;
    img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            let (xi, yi) = (x as isize, y as isize);
            let a = src.get_c(xi - 1, yi - 1);
            let b = src.get_c(xi + 1, yi + 1);
            let la = 0.2126 * a[0] + 0.7152 * a[1] + 0.0722 * a[2];
            let lb = 0.2126 * b[0] + 0.7152 * b[1] + 0.0722 * b[2];
            let e = (0.5 + (lb - la) * strength).clamp(0.0, 1.0) * p[3];
            for c in 0..3 {
                p[c] = e + (p[c] - e) * blend;
            }
        }
    });
}

fn chromatic(img: &mut Img, off: f32) {
    if off < 0.1 {
        return;
    }
    let src = img.clone();
    let (w, h) = (img.w as f32, img.h as f32);
    let wi = img.w;
    img.px.par_chunks_mut(wi).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            // radial direction from centre
            let dx = (fx - w / 2.0) / (w / 2.0);
            let dy = (fy - h / 2.0) / (h / 2.0);
            let r = src.sample(fx + dx * off, fy + dy * off);
            let g = src.sample(fx, fy);
            let b = src.sample(fx - dx * off, fy - dy * off);
            let a = r[3].max(g[3]).max(b[3]);
            *p = [r[0], g[1], b[2], a];
        }
    });
}

fn old_film(img: &mut Img, amt: f32, time: f64, scale: f32) {
    let frame = (time * 24.0) as u32;
    let flicker = 1.0 + (rand01(frame, 7, 3) - 0.5) * 0.15 * amt;
    let scratch_x = rand01(frame / 3, 11, 5);
    let has_scratch = rand01(frame / 3, 13, 9) > 0.4;
    let (w, h) = (img.w as f32, img.h as f32);
    let wi = img.w;
    let grain_seed = frame;
    img.px.par_chunks_mut(wi).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            let a = p[3];
            if a <= 1e-6 {
                continue;
            }
            let mut c = [p[0] / a, p[1] / a, p[2] / a];
            sepia(&mut c, amt * 0.85);
            let g = (rand01(x as u32 / 2, y as u32 / 2, grain_seed) - 0.5) * 0.18 * amt;
            let dx = (x as f32 + 0.5) / w * 2.0 - 1.0;
            let dy = (y as f32 + 0.5) / h * 2.0 - 1.0;
            let vig = 1.0 - (dx * dx + dy * dy).powf(1.5) * 0.45 * amt;
            let mut sc = 0.0;
            if has_scratch && ((x as f32 / w) - scratch_x).abs() * w < 1.2 * scale.max(0.5) {
                sc = 0.35 * amt;
            }
            for ch in c.iter_mut() {
                *ch = ((*ch * flicker + g) * vig + sc).clamp(0.0, 1.0);
            }
            p[0] = c[0] * a;
            p[1] = c[1] * a;
            p[2] = c[2] * a;
        }
    });
}

fn chroma_key(img: &mut Img, key: [f32; 4], tol: f32, soft: f32, spill: f32) {
    let (kh, ks, _) = rgb_to_hsl([key[0], key[1], key[2]]);
    let key_cb = -0.1146 * key[0] - 0.3854 * key[1] + 0.5 * key[2];
    let key_cr = 0.5 * key[0] - 0.4542 * key[1] - 0.0458 * key[2];
    let _ = (kh, ks);
    let tol = tol * 0.5;
    let soft = soft.max(0.001) * 0.4;
    // dominant channel of the key colour for spill suppression
    let dom = if key[1] >= key[0] && key[1] >= key[2] { 1 } else if key[2] >= key[0] { 2 } else { 0 };
    img.px.par_iter_mut().for_each(|p| {
        let a = p[3];
        if a <= 1e-6 {
            return;
        }
        let mut c = [p[0] / a, p[1] / a, p[2] / a];
        let cb = -0.1146 * c[0] - 0.3854 * c[1] + 0.5 * c[2];
        let cr = 0.5 * c[0] - 0.4542 * c[1] - 0.0458 * c[2];
        let d = ((cb - key_cb).powi(2) + (cr - key_cr).powi(2)).sqrt();
        let k = ((d - tol) / soft).clamp(0.0, 1.0);
        if spill > 0.0 {
            let others = match dom {
                0 => (c[1] + c[2]) / 2.0,
                1 => (c[0] + c[2]) / 2.0,
                _ => (c[0] + c[1]) / 2.0,
            };
            if c[dom] > others {
                c[dom] -= (c[dom] - others) * spill;
            }
        }
        let na = a * k;
        *p = [c[0] * na, c[1] * na, c[2] * na, na];
    });
}
