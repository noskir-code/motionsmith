//! Video transitions. A transition combines an outgoing image `a` and an
//! incoming image `b` (both composition-sized, premultiplied) at progress `p`.

use crate::img::{self, Img};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Hash)]
pub enum TransitionKind {
    CrossDissolve,
    DipToBlack,
    DipToWhite,
    BlurDissolve,
    WipeLeft,
    WipeRight,
    WipeUp,
    WipeDown,
    SlideLeft,
    SlideRight,
    SlideUp,
    SlideDown,
    PushLeft,
    PushRight,
    PushUp,
    PushDown,
    IrisRound,
    IrisDiamond,
    ClockWipe,
    BarnDoors,
    Blinds,
    Checkerboard,
    CrossZoom,
    ZoomIn,
    Spin,
    Pixelate,
    Flash,
    Glitch,
    FilmBurn,
    LightLeak,
    LumaFade,
    NoiseDissolve,
    WhipLeft,
    WhipRight,
    ZoomBlur,
    Twirl,
    Ripple,
    Squeeze,
    Flip,
    RotateIn,
    SplitHorizontal,
    SplitVertical,
    DiagonalWipe,
    Heart,
    Star,
    MosaicTiles,
    BandSlide,
    /// User-designed transition (see `CustomTransition`).
    Custom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransitionGroup {
    Dissolve,
    Wipe,
    Slide,
    Shape,
    Motion,
    Light,
    Distort,
    ThreeD,
}

impl TransitionGroup {
    pub const ALL: [TransitionGroup; 8] = [
        TransitionGroup::Dissolve,
        TransitionGroup::Wipe,
        TransitionGroup::Slide,
        TransitionGroup::Shape,
        TransitionGroup::Motion,
        TransitionGroup::Light,
        TransitionGroup::Distort,
        TransitionGroup::ThreeD,
    ];
    pub fn label(self) -> &'static str {
        match self {
            TransitionGroup::Dissolve => "Dissolve",
            TransitionGroup::Wipe => "Wipe",
            TransitionGroup::Slide => "Slide & Push",
            TransitionGroup::Shape => "Shape",
            TransitionGroup::Motion => "Motion",
            TransitionGroup::Light => "Light & Glitch",
            TransitionGroup::Distort => "Distortion",
            TransitionGroup::ThreeD => "3D-Style",
        }
    }
}

impl TransitionKind {
    pub const ALL: [TransitionKind; 47] = [
        TransitionKind::CrossDissolve,
        TransitionKind::DipToBlack,
        TransitionKind::DipToWhite,
        TransitionKind::BlurDissolve,
        TransitionKind::WipeLeft,
        TransitionKind::WipeRight,
        TransitionKind::WipeUp,
        TransitionKind::WipeDown,
        TransitionKind::SlideLeft,
        TransitionKind::SlideRight,
        TransitionKind::SlideUp,
        TransitionKind::SlideDown,
        TransitionKind::PushLeft,
        TransitionKind::PushRight,
        TransitionKind::PushUp,
        TransitionKind::PushDown,
        TransitionKind::IrisRound,
        TransitionKind::IrisDiamond,
        TransitionKind::ClockWipe,
        TransitionKind::BarnDoors,
        TransitionKind::Blinds,
        TransitionKind::Checkerboard,
        TransitionKind::CrossZoom,
        TransitionKind::ZoomIn,
        TransitionKind::Spin,
        TransitionKind::Pixelate,
        TransitionKind::Flash,
        TransitionKind::Glitch,
        TransitionKind::FilmBurn,
        TransitionKind::LightLeak,
        TransitionKind::LumaFade,
        TransitionKind::NoiseDissolve,
        TransitionKind::WhipLeft,
        TransitionKind::WhipRight,
        TransitionKind::ZoomBlur,
        TransitionKind::Twirl,
        TransitionKind::Ripple,
        TransitionKind::Squeeze,
        TransitionKind::Flip,
        TransitionKind::RotateIn,
        TransitionKind::SplitHorizontal,
        TransitionKind::SplitVertical,
        TransitionKind::DiagonalWipe,
        TransitionKind::Heart,
        TransitionKind::Star,
        TransitionKind::MosaicTiles,
        TransitionKind::BandSlide,
    ];

    pub fn label(self) -> &'static str {
        use TransitionKind::*;
        match self {
            CrossDissolve => "Cross Dissolve",
            DipToBlack => "Dip to Black",
            DipToWhite => "Dip to White",
            BlurDissolve => "Blur Dissolve",
            WipeLeft => "Wipe Left",
            WipeRight => "Wipe Right",
            WipeUp => "Wipe Up",
            WipeDown => "Wipe Down",
            SlideLeft => "Slide Left",
            SlideRight => "Slide Right",
            SlideUp => "Slide Up",
            SlideDown => "Slide Down",
            PushLeft => "Push Left",
            PushRight => "Push Right",
            PushUp => "Push Up",
            PushDown => "Push Down",
            IrisRound => "Iris Round",
            IrisDiamond => "Iris Diamond",
            ClockWipe => "Clock Wipe",
            BarnDoors => "Barn Doors",
            Blinds => "Venetian Blinds",
            Checkerboard => "Checkerboard",
            CrossZoom => "Cross Zoom",
            ZoomIn => "Zoom In",
            Spin => "Spin",
            Pixelate => "Pixelate",
            Flash => "Flash",
            Glitch => "Glitch",
            FilmBurn => "Film Burn",
            LightLeak => "Light Leak",
            LumaFade => "Luma Fade",
            NoiseDissolve => "Noise Dissolve",
            WhipLeft => "Whip Pan Left",
            WhipRight => "Whip Pan Right",
            ZoomBlur => "Zoom Blur",
            Twirl => "Twirl",
            Ripple => "Ripple",
            Squeeze => "Squeeze",
            Flip => "Card Flip",
            RotateIn => "Rotate In",
            SplitHorizontal => "Split Open (H)",
            SplitVertical => "Split Open (V)",
            DiagonalWipe => "Diagonal Wipe",
            Heart => "Heart",
            Star => "Star",
            MosaicTiles => "Mosaic Tiles",
            BandSlide => "Band Slide",
            Custom => "Custom",
        }
    }

    pub fn group(self) -> TransitionGroup {
        use TransitionKind::*;
        match self {
            CrossDissolve | DipToBlack | DipToWhite | BlurDissolve | Pixelate => TransitionGroup::Dissolve,
            WipeLeft | WipeRight | WipeUp | WipeDown | ClockWipe | BarnDoors | Blinds => TransitionGroup::Wipe,
            SlideLeft | SlideRight | SlideUp | SlideDown | PushLeft | PushRight | PushUp | PushDown => {
                TransitionGroup::Slide
            }
            IrisRound | IrisDiamond | Checkerboard => TransitionGroup::Shape,
            CrossZoom | ZoomIn | Spin | WhipLeft | WhipRight => TransitionGroup::Motion,
            Flash | Glitch | FilmBurn | LightLeak => TransitionGroup::Light,
            LumaFade | NoiseDissolve => TransitionGroup::Dissolve,
            ZoomBlur | Twirl | Ripple => TransitionGroup::Distort,
            Squeeze | Flip | RotateIn | SplitHorizontal | SplitVertical => TransitionGroup::ThreeD,
            DiagonalWipe | BandSlide => TransitionGroup::Wipe,
            Custom => TransitionGroup::Shape,
            Heart | Star | MosaicTiles => TransitionGroup::Shape,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transition {
    pub kind: TransitionKind,
    pub duration: f64,
    /// Softness of wipe/shape edges, 0..1.
    #[serde(default = "default_soft")]
    pub softness: f32,
    /// Design of a user-made transition (kind == Custom).
    #[serde(default)]
    pub custom: Option<CustomTransition>,
    /// How it speeds up and slows down (Linear: even, as before).
    #[serde(default)]
    pub ease: crate::keyframe::Easing,
}

fn default_soft() -> f32 {
    0.1
}

impl Transition {
    pub fn new(kind: TransitionKind, duration: f64) -> Self {
        Self { kind, duration, softness: 0.1, custom: None, ease: crate::keyframe::Easing::Linear }
    }

    /// Progress `p` (0..1, even in time) after the speed curve.
    pub fn eased(&self, p: f32) -> f32 {
        self.ease.apply(p.clamp(0.0, 1.0))
    }

    pub fn custom(design: CustomTransition, duration: f64) -> Self {
        Self { kind: TransitionKind::Custom, duration, softness: design.softness, custom: Some(design), ease: crate::keyframe::Easing::Linear }
    }
}

fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Mix a and b per pixel using mask m (1 = show b).
fn mask_mix(a: &Img, b: &Img, mask: impl Fn(f32, f32) -> f32 + Sync) -> Img {
    let mut out = Img::new(a.w, a.h);
    let (w, h) = (a.w as f32, a.h as f32);
    let wi = a.w;
    out.px.par_chunks_mut(wi).enumerate().for_each(|(y, row)| {
        let v = (y as f32 + 0.5) / h;
        for (x, o) in row.iter_mut().enumerate() {
            let u = (x as f32 + 0.5) / w;
            let m = mask(u, v).clamp(0.0, 1.0);
            let i = y * wi + x;
            let (pa, pb) = (a.px[i], b.px[i]);
            for c in 0..4 {
                o[c] = pa[c] + (pb[c] - pa[c]) * m;
            }
        }
    });
    out
}

/// Edge function: returns 1 where `d < edge`, with a soft ramp.
fn edge(d: f32, edge: f32, soft: f32) -> f32 {
    if soft <= 1e-4 {
        return if d < edge { 1.0 } else { 0.0 };
    }
    smooth((edge - d) / soft + 0.5)
}

/// Offset an image by (dx, dy) pixels (transparent where uncovered).
fn shifted(src: &Img, dx: f32, dy: f32) -> Img {
    let mut out = Img::new(src.w, src.h);
    let (dxi, dyi) = (dx.round() as isize, dy.round() as isize);
    let (w, h) = (src.w as isize, src.h as isize);
    let wi = src.w;
    out.px.par_chunks_mut(wi).enumerate().for_each(|(y, row)| {
        let sy = y as isize - dyi;
        if sy < 0 || sy >= h {
            return;
        }
        for (x, o) in row.iter_mut().enumerate() {
            let sx = x as isize - dxi;
            if sx >= 0 && sx < w {
                *o = src.px[(sy * w + sx) as usize];
            }
        }
    });
    out
}

fn over(dst: &mut Img, src: &Img) {
    img::composite(dst, src, img::BlendMode::Normal, 1.0);
}

/// Scale/rotate an image about its centre.
fn transformed(src: &Img, scale: f32, rot: f32, alpha: f32) -> Img {
    let mut out = Img::new(src.w, src.h);
    let (cx, cy) = (src.w as f32 / 2.0, src.h as f32 / 2.0);
    let (s, c) = (-rot).sin_cos();
    let inv = 1.0 / scale.max(1e-4);
    let wi = src.w;
    out.px.par_chunks_mut(wi).enumerate().for_each(|(y, row)| {
        for (x, o) in row.iter_mut().enumerate() {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            let rx = (dx * c - dy * s) * inv + cx;
            let ry = (dx * s + dy * c) * inv + cy;
            let p = src.sample(rx, ry);
            *o = [p[0] * alpha, p[1] * alpha, p[2] * alpha, p[3] * alpha];
        }
    });
    out
}

pub fn apply(t: &Transition, a: &Img, b: &Img, p: f32) -> Img {
    use TransitionKind::*;
    let p = p.clamp(0.0, 1.0);
    let soft = t.softness.clamp(0.0, 1.0) * 0.25;
    let (w, h) = (a.w as f32, a.h as f32);
    match t.kind {
        CrossDissolve => {
            let mut o = a.clone();
            o.lerp_from(b, p);
            o
        }
        DipToBlack | DipToWhite => {
            let col = if t.kind == DipToBlack { [0.0, 0.0, 0.0, 1.0] } else { [1.0, 1.0, 1.0, 1.0] };
            let mut o = if p < 0.5 { a.clone() } else { b.clone() };
            let k = 1.0 - (p * 2.0 - 1.0).abs();
            o.px.par_iter_mut().for_each(|px| {
                for c in 0..4 {
                    px[c] += (col[c] - px[c]) * k;
                }
            });
            o
        }
        BlurDissolve => {
            let blur = (1.0 - (p * 2.0 - 1.0).abs()) * w / 60.0;
            let mut o = a.clone();
            o.lerp_from(b, smooth(p));
            img::gaussian_blur(&mut o, blur, blur);
            o
        }
        Pixelate => {
            let k = 1.0 - (p * 2.0 - 1.0).abs();
            let block = (1.0 + k * w / 25.0) as usize;
            let mut o = if p < 0.5 { a.clone() } else { b.clone() };
            if block > 1 {
                let mut fx = crate::effects::Effect::new(crate::effects::EffectKind::Mosaic);
                fx.params[0] = crate::keyframe::Anim::new(block as f32);
                crate::effects::apply(&fx, &mut o, &crate::effects::FxCtx { local_t: 0.0, time: 0.0, scale: 1.0 });
            }
            o
        }
        WipeLeft => mask_mix(a, b, |u, _| edge(1.0 - u, p * (1.0 + soft) , soft)),
        WipeRight => mask_mix(a, b, |u, _| edge(u, p * (1.0 + soft), soft)),
        WipeUp => mask_mix(a, b, |_, v| edge(1.0 - v, p * (1.0 + soft), soft)),
        WipeDown => mask_mix(a, b, |_, v| edge(v, p * (1.0 + soft), soft)),
        BarnDoors => mask_mix(a, b, |u, _| edge((u - 0.5).abs() * 2.0, p * (1.0 + soft), soft)),
        Blinds => mask_mix(a, b, |_, v| {
            let f = (v * 10.0).fract();
            edge(f, p * (1.0 + soft), soft * 0.5)
        }),
        Checkerboard => mask_mix(a, b, |u, v| {
            let cx = (u * 8.0) as i32;
            let cy = (v * 4.5) as i32;
            let odd = (cx + cy) % 2 == 1;
            let pp = if odd { (p * 2.0 - 0.5).clamp(0.0, 1.0) } else { (p * 2.0).clamp(0.0, 1.0) };
            let f = (u * 8.0).fract();
            edge(f, pp * 1.01, 0.0)
        }),
        IrisRound => {
            let ar = w / h;
            mask_mix(a, b, |u, v| {
                let dx = (u - 0.5) * ar;
                let dy = v - 0.5;
                let d = (dx * dx + dy * dy).sqrt() / (0.5 * (ar * ar + 1.0).sqrt());
                edge(d, p * (1.0 + soft), soft)
            })
        }
        IrisDiamond => mask_mix(a, b, |u, v| {
            let d = (u - 0.5).abs() + (v - 0.5).abs();
            edge(d, p * (1.0 + soft), soft)
        }),
        ClockWipe => {
            let ar = w / h;
            mask_mix(a, b, |u, v| {
                let ang = ((u - 0.5) * ar).atan2(-(v - 0.5));
                let f = (ang / std::f32::consts::TAU).rem_euclid(1.0);
                edge(f, p * 1.0001, 0.0)
            })
        }
        SlideLeft | SlideRight | SlideUp | SlideDown => {
            let e = smooth(p);
            let (dx, dy) = match t.kind {
                SlideLeft => (w * (1.0 - e), 0.0),
                SlideRight => (-w * (1.0 - e), 0.0),
                SlideUp => (0.0, h * (1.0 - e)),
                _ => (0.0, -h * (1.0 - e)),
            };
            let mut o = a.clone();
            over(&mut o, &shifted(b, dx, dy));
            o
        }
        PushLeft | PushRight | PushUp | PushDown => {
            let e = smooth(p);
            let (dx, dy, ax, ay) = match t.kind {
                PushLeft => (w * (1.0 - e), 0.0, -w * e, 0.0),
                PushRight => (-w * (1.0 - e), 0.0, w * e, 0.0),
                PushUp => (0.0, h * (1.0 - e), 0.0, -h * e),
                _ => (0.0, -h * (1.0 - e), 0.0, h * e),
            };
            let mut o = shifted(a, ax, ay);
            over(&mut o, &shifted(b, dx, dy));
            o
        }
        CrossZoom => {
            let e = smooth(p);
            let blur = (1.0 - (p * 2.0 - 1.0).abs()) * w / 80.0;
            let mut o = if p < 0.5 {
                transformed(a, 1.0 + e * 2.0, 0.0, 1.0)
            } else {
                transformed(b, 3.0 - e * 2.0, 0.0, 1.0)
            };
            img::gaussian_blur(&mut o, blur, blur);
            o
        }
        ZoomIn => {
            let e = smooth(p);
            let mut o = a.clone();
            over(&mut o, &transformed(b, 0.01 + e * 0.99, 0.0, e.min(1.0)));
            o
        }
        Spin => {
            let e = smooth(p);
            let mut o = Img::new(a.w, a.h);
            if p < 0.5 {
                let k = 1.0 - e * 2.0;
                over(&mut o, &transformed(a, k.max(0.01), e * std::f32::consts::PI * 2.0, 1.0));
            } else {
                let k = e * 2.0 - 1.0;
                over(&mut o, &transformed(b, k.max(0.01), (1.0 - e) * -std::f32::consts::PI * 2.0, 1.0));
            }
            o
        }
        Custom => match &t.custom {
            Some(c) => apply_custom(c, a, b, p),
            None => {
                let mut o = a.clone();
                o.lerp_from(b, p);
                o
            }
        },
        k => apply_extra(k, t, a, b, p),
    }
}

// ------------------------------------------------------------------ extra transitions

/// Inverse-mapped resample (dst pixel → src pixel), transparent outside.
fn warp(src: &Img, f: impl Fn(f32, f32) -> Option<(f32, f32)> + Sync, alpha: f32) -> Img {
    let mut out = Img::new(src.w, src.h);
    let wi = src.w;
    out.px.par_chunks_mut(wi).enumerate().for_each(|(y, row)| {
        for (x, o) in row.iter_mut().enumerate() {
            if let Some((sx, sy)) = f(x as f32 + 0.5, y as f32 + 0.5) {
                let p = src.sample(sx, sy);
                *o = [p[0] * alpha, p[1] * alpha, p[2] * alpha, p[3] * alpha];
            }
        }
    });
    out
}

fn fx(kind: crate::effects::EffectKind, vals: &[f32], img: &mut Img, time: f64) {
    let mut e = crate::effects::Effect::new(kind);
    for (i, v) in vals.iter().enumerate() {
        if i < e.params.len() {
            e.params[i] = crate::keyframe::Anim::new(*v);
        }
    }
    let scale = img.w as f32 / 1920.0;
    crate::effects::apply(&e, img, &crate::effects::FxCtx { local_t: 0.0, time, scale });
}

fn apply_extra(kind: TransitionKind, t: &Transition, a: &Img, b: &Img, p: f32) -> Img {
    use TransitionKind::*;
    use crate::effects::EffectKind as E;
    let (w, h) = (a.w as f32, a.h as f32);
    let e = smooth(p);
    let peak = 1.0 - (p * 2.0 - 1.0).abs();
    let soft = t.softness.clamp(0.0, 1.0) * 0.25;
    let cross = || {
        let mut o = a.clone();
        o.lerp_from(b, e);
        o
    };
    match kind {
        Flash => {
            let mut o = if p < 0.5 { a.clone() } else { b.clone() };
            let k = peak.powf(0.6);
            o.px.par_iter_mut().for_each(|px| {
                for c in 0..3 {
                    px[c] += (1.0 - px[c]) * k;
                }
                px[3] += (1.0 - px[3]) * k;
            });
            o
        }
        Glitch => {
            let mut o = if p < 0.5 { a.clone() } else { b.clone() };
            fx(E::Glitch, &[peak * 100.0, 30.0, 40.0 * peak, 30.0], &mut o, p as f64 * 3.0);
            o
        }
        FilmBurn => {
            let mut o = cross();
            let (bx, by) = (0.25 * w, 0.35 * h);
            let r = (w.max(h)) * (0.2 + peak * 1.2);
            o.px.par_chunks_mut(a.w).enumerate().for_each(|(y, row)| {
                for (x, px) in row.iter_mut().enumerate() {
                    let d = ((x as f32 - bx).powi(2) + (y as f32 - by).powi(2) * 1.6).sqrt() / r;
                    let k = ((1.0 - d).clamp(0.0, 1.0) * peak * 1.6).min(1.0);
                    let burn = [1.0, 0.45 + 0.5 * k, 0.12 + 0.6 * k * k];
                    for c in 0..3 {
                        px[c] = px[c] + (burn[c] - px[c]) * k;
                    }
                    px[3] = px[3].max(k);
                }
            });
            o
        }
        LightLeak => {
            let mut o = cross();
            fx(E::LightLeak, &[peak * 220.0, 1.0, 110.0], &mut o, p as f64 * 4.0);
            o
        }
        LumaFade => {
            let mut out = Img::new(a.w, a.h);
            out.px.par_iter_mut().zip(a.px.par_iter().zip(b.px.par_iter())).for_each(|(o, (pa, pb))| {
                let l = if pa[3] > 0.0 { crate::img::luma(&[pa[0] / pa[3], pa[1] / pa[3], pa[2] / pa[3]]) } else { 0.0 };
                let m = edge(l, p * (1.0 + 0.2), 0.2);
                for c in 0..4 {
                    o[c] = pa[c] + (pb[c] - pa[c]) * m;
                }
            });
            out
        }
        NoiseDissolve => {
            let wi = a.w;
            let mut out = Img::new(a.w, a.h);
            out.px.par_chunks_mut(wi).enumerate().for_each(|(y, row)| {
                for (x, o) in row.iter_mut().enumerate() {
                    let r = crate::effects::rand01(x as u32 / 2, y as u32 / 2, 77);
                    let m = edge(r, p * (1.0 + soft), soft.max(0.02));
                    let i = y * wi + x;
                    for c in 0..4 {
                        o[c] = a.px[i][c] + (b.px[i][c] - a.px[i][c]) * m;
                    }
                }
            });
            out
        }
        WhipLeft | WhipRight => {
            let dir = if kind == WhipLeft { -1.0 } else { 1.0 };
            let mut o = shifted(a, dir * w * e, 0.0);
            over(&mut o, &shifted(b, -dir * w * (1.0 - e), 0.0));
            let blur = peak * w / 22.0;
            img::gaussian_blur(&mut o, blur, 0.0);
            o
        }
        ZoomBlur => {
            let mut o = cross();
            fx(E::RadialBlur, &[peak * 100.0, 50.0, 50.0], &mut o, 0.0);
            o
        }
        Twirl => {
            let mut o = if p < 0.5 { a.clone() } else { b.clone() };
            let ang = if p < 0.5 { e * 2.0 * 540.0 } else { -(1.0 - e) * 2.0 * 540.0 };
            fx(E::Swirl, &[ang, 100.0], &mut o, 0.0);
            if (0.4..0.6).contains(&p) {
                let mut other = if p < 0.5 { b.clone() } else { a.clone() };
                fx(E::Swirl, &[-ang, 100.0], &mut other, 0.0);
                let k = 1.0 - (p - 0.5).abs() * 10.0;
                o.lerp_from(&other, k * 0.5);
            }
            o
        }
        Ripple => {
            let mut o = cross();
            fx(E::Ripple, &[peak * 40.0, 90.0, 0.0], &mut o, p as f64);
            o
        }
        Squeeze => {
            let ka = (1.0 - e).max(1e-3);
            let kb = e.max(1e-3);
            let wa = w * ka;
            let mut o = warp(a, |x, y| if x < wa { Some((x / ka, y)) } else { None }, 1.0);
            let bstart = wa;
            over(&mut o, &warp(b, |x, y| if x >= bstart { Some(((x - bstart) / kb, y)) } else { None }, 1.0));
            o
        }
        Flip => {
            let c = (p * std::f32::consts::PI).cos();
            let (src, k) = if c >= 0.0 { (a, c) } else { (b, -c) };
            let k = k.max(1e-3);
            let shade = 0.6 + 0.4 * k;
            let mut o = warp(src, |x, y| {
                let sx = (x - w / 2.0) / k + w / 2.0;
                (sx >= 0.0 && sx < w).then_some((sx, y))
            }, 1.0);
            o.px.par_iter_mut().for_each(|px| {
                for c in 0..3 {
                    px[c] *= shade;
                }
            });
            o
        }
        RotateIn => {
            let mut o = a.clone();
            let ang = (1.0 - e) * std::f32::consts::FRAC_PI_2;
            let sc = 0.4 + 0.6 * e;
            let (s, c) = (-ang).sin_cos();
            over(&mut o, &warp(b, |x, y| {
                let dx = (x - w / 2.0) / sc;
                let dy = (y - h / 2.0) / sc;
                Some((dx * c - dy * s + w / 2.0, dx * s + dy * c + h / 2.0))
            }, e.min(1.0)));
            o
        }
        SplitHorizontal => {
            let mut o = b.clone();
            let off = e * h / 2.0;
            let top = warp(a, |x, y| (y < h / 2.0 - off).then_some((x, y + off)), 1.0);
            let bot = warp(a, |x, y| (y >= h / 2.0 + off).then_some((x, y - off)), 1.0);
            over(&mut o, &top);
            over(&mut o, &bot);
            o
        }
        SplitVertical => {
            let mut o = b.clone();
            let off = e * w / 2.0;
            let l = warp(a, |x, y| (x < w / 2.0 - off).then_some((x + off, y)), 1.0);
            let r = warp(a, |x, y| (x >= w / 2.0 + off).then_some((x - off, y)), 1.0);
            over(&mut o, &l);
            over(&mut o, &r);
            o
        }
        DiagonalWipe => mask_mix(a, b, |u, v| edge((u + v) / 2.0, p * (1.0 + soft), soft)),
        Heart => {
            let ar = w / h;
            mask_mix(a, b, |u, v| {
                let s = (p * 3.4).max(1e-3);
                let x = (u - 0.5) * ar / s * 2.4;
                let y = -(v - 0.52) / s * 2.4;
                let q = (x * x + y * y - 1.0).powi(3) - x * x * y * y * y;
                let inside = if q <= 0.0 { 1.0 } else { 0.0 };
                f32::max(inside, ((p - 0.85) / 0.15).clamp(0.0, 1.0))
            })
        }
        Star => {
            let ar = w / h;
            mask_mix(a, b, |u, v| {
                let dx = (u - 0.5) * ar;
                let dy = v - 0.5;
                let d = (dx * dx + dy * dy).sqrt();
                let th = dy.atan2(dx) + std::f32::consts::FRAC_PI_2;
                let f = ((th * 5.0 / std::f32::consts::TAU).rem_euclid(1.0) * 2.0 - 1.0).abs();
                let r = (0.42 + 0.58 * f) * p * 2.4;
                f32::max(edge(d, r, 0.01), ((p - 0.85) / 0.15).clamp(0.0, 1.0))
            })
        }
        MosaicTiles => mask_mix(a, b, |u, v| {
            let tx = (u * 12.0) as u32;
            let ty = (v * 7.0) as u32;
            let r = crate::effects::rand01(tx, ty, 99) * 0.8;
            ((p - r) / 0.2).clamp(0.0, 1.0)
        }),
        BandSlide => {
            let bands = 8;
            let mut o = a.clone();
            let bh = (h / bands as f32).ceil();
            let wi = a.w;
            let src = b;
            o.px.par_chunks_mut(wi).enumerate().for_each(|(y, row)| {
                let band = (y as f32 / bh) as usize;
                let delay = band as f32 * 0.06;
                let k = smooth(((p - delay) / (1.0 - 0.06 * bands as f32 + 0.06)).clamp(0.0, 1.0));
                let dir = if band % 2 == 0 { 1.0 } else { -1.0 };
                let off = dir * (1.0 - k) * w;
                for (x, px) in row.iter_mut().enumerate() {
                    let sx = x as f32 + 0.5 - off;
                    if sx >= 0.0 && sx < w {
                        let s = src.sample(sx, y as f32 + 0.5);
                        let ka = 1.0 - s[3];
                        for c in 0..4 {
                            px[c] = s[c] + px[c] * ka;
                        }
                    }
                }
            });
            o
        }
        _ => cross(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transitions_hit_endpoints() {
        let a = Img::filled(32, 18, [1.0, 0.0, 0.0, 1.0]);
        let b = Img::filled(32, 18, [0.0, 0.0, 1.0, 1.0]);
        for k in TransitionKind::ALL {
            let tr = Transition::new(k, 1.0);
            let end = apply(&tr, &a, &b, 1.0);
            let blue = end.px.iter().filter(|p| p[2] > 0.9 && p[0] < 0.1).count();
            if k == TransitionKind::Custom {
                continue;
            }
            assert!(blue as f32 > end.px.len() as f32 * 0.9, "{k:?} at p=1 shows {blue} blue px");
            let mid = apply(&tr, &a, &b, 0.5);
            assert!(mid.px.iter().all(|p| p.iter().all(|c| c.is_finite())), "{k:?}");
        }
    }
}

// ------------------------------------------------------------------ transition creator

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum WipePattern {
    #[default]
    Dissolve,
    Linear,
    Radial,
    Diamond,
    Box,
    Clock,
    Blinds,
    Checker,
    Noise,
    Spiral,
    Stripes,
    /// Hard cut at the cut point (stingers).
    Cut,
}

impl WipePattern {
    pub const ALL: [WipePattern; 12] = [
        WipePattern::Dissolve,
        WipePattern::Linear,
        WipePattern::Radial,
        WipePattern::Diamond,
        WipePattern::Box,
        WipePattern::Clock,
        WipePattern::Blinds,
        WipePattern::Checker,
        WipePattern::Noise,
        WipePattern::Spiral,
        WipePattern::Stripes,
        WipePattern::Cut,
    ];
    pub fn label(self) -> &'static str {
        match self {
            WipePattern::Dissolve => "Dissolve (no shape)",
            WipePattern::Linear => "Linear wipe",
            WipePattern::Radial => "Circle",
            WipePattern::Diamond => "Diamond",
            WipePattern::Box => "Box",
            WipePattern::Clock => "Clock",
            WipePattern::Blinds => "Blinds",
            WipePattern::Checker => "Checkerboard",
            WipePattern::Noise => "Noise",
            WipePattern::Spiral => "Spiral",
            WipePattern::Stripes => "Diagonal stripes",
            WipePattern::Cut => "Hard cut (stinger)",
        }
    }
}

/// A user-designed transition: a reveal pattern plus motion of the outgoing
/// (A) and incoming (B) shots, blur, flash and a glowing edge.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomTransition {
    pub pattern: WipePattern,
    /// Pattern angle (linear, blinds, stripes), degrees.
    pub angle: f32,
    /// Number of bands / tiles.
    pub count: u32,
    pub softness: f32,
    pub reverse: bool,
    pub easing: crate::keyframe::Easing,
    // outgoing clip at the end
    pub a_scale: f32,
    pub a_rotate: f32,
    pub a_x: f32,
    pub a_y: f32,
    pub a_opacity: f32,
    // incoming clip at the start
    pub b_scale: f32,
    pub b_rotate: f32,
    pub b_x: f32,
    pub b_y: f32,
    pub b_opacity: f32,
    /// Peak blur (pixels at 1080p).
    pub blur: f32,
    /// Peak flash amount 0..1.
    pub flash: f32,
    pub flash_color: [f32; 4],
    /// Glowing edge width along the wipe (0..0.2).
    pub edge: f32,
    pub edge_color: [f32; 4],
    /// Progress (0..1) where a hard cut happens (pattern Cut / stingers).
    pub cut: f32,
    /// Motion graphic drawn over the transition (stretched to its length).
    pub overlay: Option<crate::motion::MotionGraphic>,
    /// Video stinger drawn over the transition (stretched to its length).
    pub stinger_media: Option<StingerMedia>,
}

/// How the background of a video stinger is removed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StingerKey {
    /// The file has an alpha channel (ProRes 4444, WebM VP9 alpha, PNG…).
    #[default]
    Alpha,
    /// Green-screen key.
    Green,
    /// Blue-screen key.
    Blue,
    /// Black background, screen blending (light leaks, flares).
    Screen,
}

impl StingerKey {
    pub const ALL: [StingerKey; 4] = [StingerKey::Alpha, StingerKey::Green, StingerKey::Blue, StingerKey::Screen];
    pub fn label(self) -> &'static str {
        match self {
            StingerKey::Alpha => "Alpha channel",
            StingerKey::Green => "Green screen",
            StingerKey::Blue => "Blue screen",
            StingerKey::Screen => "Black background (screen)",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StingerMedia {
    pub path: std::path::PathBuf,
    pub key: StingerKey,
    /// Key tolerance (green / blue screen), 0..1.
    pub tolerance: f32,
}

impl Default for StingerMedia {
    fn default() -> Self {
        Self { path: Default::default(), key: StingerKey::Alpha, tolerance: 0.35 }
    }
}

/// Remove a stinger's background in place (premultiplied image).
pub fn key_stinger(img: &mut Img, key: StingerKey, tolerance: f32) {
    match key {
        StingerKey::Alpha => {}
        StingerKey::Screen => img.px.par_iter_mut().for_each(|p| {
            // keep the (premultiplied) colour, make dark areas transparent
            p[3] = p[0].max(p[1]).max(p[2]).clamp(0.0, 1.0).min(p[3]);
        }),
        StingerKey::Green | StingerKey::Blue => {
            let ch = if key == StingerKey::Green { 1 } else { 2 };
            let tol = tolerance.clamp(0.01, 1.0);
            img.px.par_iter_mut().for_each(|p| {
                let a0 = p[3].max(1e-6);
                let c = [p[0] / a0, p[1] / a0, p[2] / a0];
                let others = (0..3).filter(|i| *i != ch).map(|i| c[i]).fold(0.0f32, f32::max);
                let screen = c[ch] - others;
                let k = ((screen - tol * 0.25) / (tol * 0.75)).clamp(0.0, 1.0);
                let alpha = (1.0 - k) * p[3];
                // spill suppression
                let mut c2 = c;
                c2[ch] = c[ch].min(others);
                *p = [c2[0] * alpha, c2[1] * alpha, c2[2] * alpha, alpha];
            });
        }
    }
}

impl Default for CustomTransition {
    fn default() -> Self {
        Self {
            pattern: WipePattern::Linear,
            angle: 0.0,
            count: 8,
            softness: 0.15,
            reverse: false,
            easing: crate::keyframe::Easing::EaseInOut,
            a_scale: 1.0,
            a_rotate: 0.0,
            a_x: 0.0,
            a_y: 0.0,
            a_opacity: 1.0,
            b_scale: 1.0,
            b_rotate: 0.0,
            b_x: 0.0,
            b_y: 0.0,
            b_opacity: 1.0,
            blur: 0.0,
            flash: 0.0,
            flash_color: [1.0, 1.0, 1.0, 1.0],
            edge: 0.0,
            edge_color: [1.0, 0.7, 0.2, 1.0],
            cut: 0.5,
            overlay: None,
            stinger_media: None,
        }
    }
}

/// Reveal mask value at (u, v) for progress e: 0 → show A, 1 → show B.
fn pattern_field(c: &CustomTransition, u: f32, v: f32, ar: f32) -> f32 {
    // returns a value in 0..1 that is "revealed" when progress passes it
    let (s, co) = c.angle.to_radians().sin_cos();
    let n = c.count.max(1) as f32;
    let f = match c.pattern {
        WipePattern::Dissolve | WipePattern::Cut => 0.0,
        WipePattern::Linear => {
            let d = (u - 0.5) * co + (v - 0.5) * s;
            let ext = 0.5 * (co.abs() + s.abs());
            (d / ext.max(1e-3)) * 0.5 + 0.5
        }
        WipePattern::Radial => {
            let (dx, dy) = ((u - 0.5) * ar, v - 0.5);
            (dx * dx + dy * dy).sqrt() / (0.5 * (ar * ar + 1.0).sqrt())
        }
        WipePattern::Diamond => (u - 0.5).abs() + (v - 0.5).abs(),
        WipePattern::Box => ((u - 0.5).abs() * 2.0).max((v - 0.5).abs() * 2.0),
        WipePattern::Clock => {
            let a = ((u - 0.5) * ar).atan2(-(v - 0.5));
            (a / std::f32::consts::TAU + c.angle / 360.0).rem_euclid(1.0)
        }
        WipePattern::Blinds => {
            let d = (u - 0.5) * co + (v - 0.5) * s + 1.0;
            (d * n).fract()
        }
        WipePattern::Checker => {
            let (tx, ty) = ((u * n) as i32, (v * n / ar.max(0.1)) as i32);
            let base = if (tx + ty) % 2 == 0 { 0.0 } else { 0.5 };
            base + (u * n).fract() * 0.5
        }
        WipePattern::Noise => crate::effects::rand01((u * 160.0) as u32, (v * 90.0) as u32, 4242),
        WipePattern::Spiral => {
            let (dx, dy) = ((u - 0.5) * ar, v - 0.5);
            let r = (dx * dx + dy * dy).sqrt() / (0.5 * (ar * ar + 1.0).sqrt());
            let a = (dy.atan2(dx) / std::f32::consts::TAU + 0.5).rem_euclid(1.0);
            ((r * 0.8 + a * 0.2) * 0.999).clamp(0.0, 1.0)
        }
        WipePattern::Stripes => {
            let d = (u * co + v * s) * n;
            let stripe = d.floor();
            let parity = (stripe as i32).rem_euclid(2) as f32;
            (d.fract() * 0.5 + parity * 0.5).clamp(0.0, 1.0)
        }
    };
    if c.reverse { 1.0 - f } else { f }
}

fn xform_layer(src: &Img, scale: f32, rot_deg: f32, ox: f32, oy: f32, alpha: f32) -> Img {
    let (w, h) = (src.w as f32, src.h as f32);
    let scale = scale.max(1e-3);
    let (s, c) = (-rot_deg.to_radians()).sin_cos();
    let mut out = Img::new(src.w, src.h);
    let wi = src.w;
    out.px.par_chunks_mut(wi).enumerate().for_each(|(y, row)| {
        for (x, o) in row.iter_mut().enumerate() {
            let dx = (x as f32 + 0.5 - w / 2.0 - ox * w) / scale;
            let dy = (y as f32 + 0.5 - h / 2.0 - oy * h) / scale;
            let sx = dx * c - dy * s + w / 2.0;
            let sy = dx * s + dy * c + h / 2.0;
            let p = src.sample(sx, sy);
            *o = [p[0] * alpha, p[1] * alpha, p[2] * alpha, p[3] * alpha];
        }
    });
    out
}

pub fn apply_custom(c: &CustomTransition, a: &Img, b: &Img, p: f32) -> Img {
    apply_custom_with(c, a, b, p, None)
}

/// Like [`apply_custom`], with an already decoded and keyed video-stinger frame.
pub fn apply_custom_with(c: &CustomTransition, a: &Img, b: &Img, p: f32, stinger: Option<&Img>) -> Img {
    let e = c.easing.apply(p.clamp(0.0, 1.0)).clamp(-0.5, 1.5);
    let lin = |x0: f32, x1: f32, k: f32| x0 + (x1 - x0) * k;
    let peak = 1.0 - (p * 2.0 - 1.0).abs();
    let identity_a = c.a_scale == 1.0 && c.a_rotate == 0.0 && c.a_x == 0.0 && c.a_y == 0.0 && c.a_opacity == 1.0;
    let identity_b = c.b_scale == 1.0 && c.b_rotate == 0.0 && c.b_x == 0.0 && c.b_y == 0.0 && c.b_opacity == 1.0;
    let la = if identity_a {
        a.clone()
    } else {
        xform_layer(a, lin(1.0, c.a_scale, e), lin(0.0, c.a_rotate, e), lin(0.0, c.a_x, e), lin(0.0, c.a_y, e), lin(1.0, c.a_opacity, e).clamp(0.0, 1.0))
    };
    let lb = if identity_b {
        b.clone()
    } else {
        xform_layer(b, lin(c.b_scale, 1.0, e), lin(c.b_rotate, 0.0, e), lin(c.b_x, 0.0, e), lin(c.b_y, 0.0, e), lin(c.b_opacity, 1.0, e).clamp(0.0, 1.0))
    };
    let (w, h) = (a.w, a.h);
    let ar = w as f32 / h as f32;
    let soft = c.softness.clamp(0.001, 1.0) * 0.5;
    let edge_w = c.edge.clamp(0.0, 0.3);
    let ec = c.edge_color;
    let mut out = Img::new(w, h);
    out.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let v = (y as f32 + 0.5) / h as f32;
        for (x, o) in row.iter_mut().enumerate() {
            let u = (x as f32 + 0.5) / w as f32;
            let i = y * w + x;
            let (m, glow) = if c.pattern == WipePattern::Cut {
                (if p >= c.cut { 1.0 } else { 0.0 }, 0.0)
            } else if c.pattern == WipePattern::Dissolve {
                (e.clamp(0.0, 1.0), 0.0)
            } else {
                let f = pattern_field(c, u, v, ar);
                // threshold travels from -soft to 1+soft so the ends are clean
                let th = e * (1.0 + 2.0 * soft + edge_w) - soft;
                let m = ((th - f) / (2.0 * soft) + 0.5).clamp(0.0, 1.0);
                let m = m * m * (3.0 - 2.0 * m);
                let glow = if edge_w > 0.0 { (1.0 - ((th - f - soft).abs() / edge_w).min(1.0)).powi(2) * peak.min(1.0).max(0.25) } else { 0.0 };
                (m, glow)
            };
            let (pa, pb) = (la.px[i], lb.px[i]);
            let mut px = [0.0f32; 4];
            for k in 0..4 {
                px[k] = pa[k] + (pb[k] - pa[k]) * m;
            }
            if glow > 0.0 {
                let g = glow * ec[3];
                for k in 0..3 {
                    px[k] = px[k] + (ec[k] - px[k]) * g;
                }
                px[3] = px[3].max(g);
            }
            *o = px;
        }
    });
    if c.blur > 0.0 {
        let sigma = c.blur * peak * w as f32 / 1920.0 / 2.0;
        if sigma > 0.3 {
            img::gaussian_blur(&mut out, sigma, sigma);
        }
    }
    if c.flash > 0.0 {
        let k = (peak.powf(1.5) * c.flash).clamp(0.0, 1.0);
        let fc = c.flash_color;
        out.px.par_iter_mut().for_each(|px| {
            for i in 0..3 {
                px[i] += (fc[i] - px[i]) * k;
            }
            px[3] += (1.0 - px[3]) * k;
        });
    }
    if let Some(st) = stinger.filter(|s| s.w == w && s.h == h) {
        img::composite(&mut out, st, img::BlendMode::Normal, 1.0);
    }
    if let Some(mg) = &c.overlay {
        let sc = w as f32 / 1920.0;
        let im = mg.render(p.clamp(0.0, 1.0) * mg.duration, w, h, sc, 1920.0, 1920.0 * h as f32 / w as f32);
        img::composite(&mut out, &im, img::BlendMode::Normal, 1.0);
    }
    out
}

/// Starting points for the Transition Creator.
pub fn custom_presets() -> Vec<(&'static str, CustomTransition)> {
    let d = CustomTransition::default();
    vec![
        ("Glow wipe", CustomTransition { edge: 0.06, edge_color: [1.0, 0.75, 0.3, 1.0], ..d.clone() }),
        ("Zoom through", CustomTransition { pattern: WipePattern::Dissolve, a_scale: 3.0, a_opacity: 0.0, b_scale: 0.4, blur: 30.0, ..d.clone() }),
        ("Spin swap", CustomTransition { pattern: WipePattern::Radial, a_rotate: 90.0, a_scale: 0.6, b_rotate: -90.0, b_scale: 1.6, softness: 0.3, ..d.clone() }),
        ("Slide & blur", CustomTransition { pattern: WipePattern::Dissolve, a_x: -1.0, b_x: 1.0, blur: 24.0, easing: crate::keyframe::Easing::EaseInOut, ..d.clone() }),
        ("Flash spiral", CustomTransition { pattern: WipePattern::Spiral, flash: 0.8, softness: 0.25, ..d.clone() }),
        ("Diagonal stripes", CustomTransition { pattern: WipePattern::Stripes, angle: 45.0, count: 10, softness: 0.05, ..d.clone() }),
        ("Pixel noise", CustomTransition { pattern: WipePattern::Noise, softness: 0.08, edge: 0.03, edge_color: [0.3, 1.0, 0.8, 1.0], ..d.clone() }),
        ("Bounce in", CustomTransition { pattern: WipePattern::Dissolve, b_y: -1.0, b_opacity: 1.0, easing: crate::keyframe::Easing::Bounce, ..d.clone() }),
        ("Box zoom", CustomTransition { pattern: WipePattern::Box, b_scale: 1.4, edge: 0.04, edge_color: [1.0, 1.0, 1.0, 1.0], ..d.clone() }),
        ("Burst dissolve", CustomTransition { pattern: WipePattern::Dissolve, overlay: motion_preset("Shape Burst"), ..d.clone() }),
        ("Pulse wipe", CustomTransition { pattern: WipePattern::Radial, softness: 0.2, overlay: motion_preset("Pulse Rings"), ..d }),
    ]
}

fn motion_preset(name: &str) -> Option<crate::motion::MotionGraphic> {
    crate::motion::presets().into_iter().find(|(n, _)| *n == name).map(|(_, m)| m)
}

/// Stinger starting points: a full-frame motion graphic with a hard cut hidden behind it.
pub fn stinger_presets() -> Vec<(String, CustomTransition)> {
    crate::motion::presets()
        .into_iter()
        .filter(|(n, _)| n.starts_with("Stinger"))
        .map(|(n, m)| (n.to_string(), CustomTransition { pattern: WipePattern::Cut, cut: 0.5, easing: crate::keyframe::Easing::Linear, overlay: Some(m), ..Default::default() }))
        .collect()
}

#[cfg(test)]
mod custom_tests {
    #[test]
    fn stinger_hides_the_cut() {
        use super::*;
        let a = Img::filled(64, 36, [1.0, 0.0, 0.0, 1.0]);
        let b = Img::filled(64, 36, [0.0, 0.0, 1.0, 1.0]);
        for (name, st) in stinger_presets() {
            // before / after the stinger the plain shots show
            assert_eq!(apply_custom(&st, &a, &b, 0.0).px[0], a.px[0], "{name}");
            let end = apply_custom(&st, &a, &b, 1.0);
            assert!((end.px[0][2] - 1.0).abs() < 1e-3, "{name}");
            // around the cut the graphic covers (nearly) everything
            let mid = apply_custom(&st, &a, &b, st.cut);
            let shots = mid.px.iter().filter(|p| (p[0] > 0.99 && p[2] < 0.01) || (p[2] > 0.99 && p[0] < 0.01 && p[1] < 0.01)).count();
            assert!(shots < mid.px.len() / 10, "{name}: {shots} shot pixels visible at the cut");
        }
    }

    #[test]
    fn green_key_removes_background() {
        use super::*;
        let mut im = Img::filled(4, 4, [0.0, 1.0, 0.0, 1.0]);
        im.px[0] = [0.8, 0.2, 0.1, 1.0];
        key_stinger(&mut im, StingerKey::Green, 0.35);
        assert!(im.px[1][3] < 0.01);
        assert!(im.px[0][3] > 0.99);
    }

    use super::*;

    #[test]
    fn custom_presets_reach_both_ends() {
        let a = Img::filled(48, 27, [1.0, 0.0, 0.0, 1.0]);
        let b = Img::filled(48, 27, [0.0, 0.0, 1.0, 1.0]);
        for (name, c) in custom_presets() {
            let start = apply_custom(&c, &a, &b, 0.0);
            let end = apply_custom(&c, &a, &b, 1.0);
            let red = start.px.iter().filter(|p| p[0] > 0.8).count();
            let blue = end.px.iter().filter(|p| p[2] > 0.8 && p[0] < 0.2).count();
            assert!(red as f32 > start.px.len() as f32 * 0.85, "{name} start {red}");
            assert!(blue as f32 > end.px.len() as f32 * 0.85, "{name} end {blue}");
        }
    }

    #[test]
    fn speed_curve_keeps_the_ends() {
        let mut t = Transition::new(TransitionKind::CrossDissolve, 1.0);
        assert_eq!(t.eased(0.3), 0.3);
        t.ease = crate::keyframe::Easing::EaseIn;
        assert!(t.eased(0.3) < 0.3);
        assert!(t.eased(0.0).abs() < 1e-5 && (t.eased(1.0) - 1.0).abs() < 1e-5);
    }
}
