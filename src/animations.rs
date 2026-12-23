//! Drag-and-drop animation presets for any clip (in / out / loop), applied as
//! ordinary keyframes so they stay editable in the keyframe editor.

use crate::effects::{Effect, EffectKind};
use crate::keyframe::{Anim, Easing};
use crate::model::Clip;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    In,
    Out,
    Loop,
}

impl Phase {
    pub fn label(self) -> &'static str {
        match self {
            Phase::In => "In animations",
            Phase::Out => "Out animations",
            Phase::Loop => "Loops & emphasis",
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Fx {
    Fade,
    Slide(f32, f32),
    Zoom(f32),
    Pop,
    Drop,
    Spin,
    Blur,
    FlipX,
    FlipY,
    Swing,
    Stretch,
    Elastic,
    Rise,
    Pulse,
    Float,
    Shake,
    Heartbeat,
    Wobble,
    Breathe,
    Blink,
    Orbit,
}

pub struct Preset {
    pub name: &'static str,
    pub phase: Phase,
    pub desc: &'static str,
    fx: Fx,
}

const fn pr(name: &'static str, phase: Phase, desc: &'static str, fx: Fx) -> Preset {
    Preset { name, phase, desc, fx }
}

pub const PRESETS: [Preset; 31] = [
    pr("Fade In", Phase::In, "Opacity 0 → 100", Fx::Fade),
    pr("Slide from Left", Phase::In, "Glides in from the left edge", Fx::Slide(-1.0, 0.0)),
    pr("Slide from Right", Phase::In, "Glides in from the right edge", Fx::Slide(1.0, 0.0)),
    pr("Slide from Top", Phase::In, "Drops in from above", Fx::Slide(0.0, -1.0)),
    pr("Slide from Bottom", Phase::In, "Rises in from below", Fx::Slide(0.0, 1.0)),
    pr("Zoom In", Phase::In, "Scales up from small with a fade", Fx::Zoom(0.0)),
    pr("Zoom Out (from big)", Phase::In, "Shrinks into place from large", Fx::Zoom(2.2)),
    pr("Pop", Phase::In, "Overshooting pop-in", Fx::Pop),
    pr("Drop & Bounce", Phase::In, "Falls in and bounces", Fx::Drop),
    pr("Spin In", Phase::In, "Rotates and scales in", Fx::Spin),
    pr("Blur In", Phase::In, "Sharpens out of a blur", Fx::Blur),
    pr("Flip In (horizontal)", Phase::In, "Flips open like a card", Fx::FlipX),
    pr("Flip In (vertical)", Phase::In, "Flips down like a sign", Fx::FlipY),
    pr("Swing In", Phase::In, "Swings in from a tilt", Fx::Swing),
    pr("Stretch In", Phase::In, "Squash & stretch entrance", Fx::Stretch),
    pr("Elastic In", Phase::In, "Springy scale with wobble", Fx::Elastic),
    pr("Rise & Fade", Phase::In, "Small rise with a fade — great for text", Fx::Rise),
    pr("Fade Out", Phase::Out, "Opacity 100 → 0", Fx::Fade),
    pr("Slide to Left", Phase::Out, "Exits to the left", Fx::Slide(-1.0, 0.0)),
    pr("Slide to Right", Phase::Out, "Exits to the right", Fx::Slide(1.0, 0.0)),
    pr("Zoom Away", Phase::Out, "Shrinks and fades", Fx::Zoom(0.0)),
    pr("Spin Out", Phase::Out, "Rotates and shrinks away", Fx::Spin),
    pr("Blur Out", Phase::Out, "Dissolves into a blur", Fx::Blur),
    pr("Pulse", Phase::Loop, "Gentle scale beat", Fx::Pulse),
    pr("Float", Phase::Loop, "Slow up-and-down hover", Fx::Float),
    pr("Shake", Phase::Loop, "Nervous jitter (wiggle expression)", Fx::Shake),
    pr("Heartbeat", Phase::Loop, "Double-beat pulse", Fx::Heartbeat),
    pr("Wobble", Phase::Loop, "Rocks side to side", Fx::Wobble),
    pr("Breathe", Phase::Loop, "Slow fade and scale breathing", Fx::Breathe),
    pr("Orbit", Phase::Loop, "Moves in a small circle", Fx::Orbit),
    pr("Blink", Phase::Loop, "Flashes on and off", Fx::Blink),
];

fn key(a: &mut Anim, t: f64, v: f32, e: Easing) {
    a.set_key(t, v);
    a.set_easing_at(t, e);
}

/// Remove keys inside [t0, t1] so re-applying a preset doesn't pile up.
fn clear(a: &mut Anim, t0: f64, t1: f64) {
    if a.keys.is_empty() {
        return;
    }
    let keep_v = a.base(t0);
    a.keys.retain(|k| k.t < t0 - 1e-6 || k.t > t1 + 1e-6);
    if a.keys.is_empty() {
        a.value = keep_v;
    }
}

/// Apply preset `idx` to the clip. `len` is the in/out length in seconds;
/// `pw`/`ph` the project size (slides travel one frame width).
#[cfg(test)]
pub fn apply(c: &mut Clip, idx: usize, len: f64, pw: f32, ph: f32) -> bool {
    apply_with(c, idx, len, pw, ph, None)
}

/// When preset `idx` plays on a clip `dur` seconds long.
fn span_of(phase: Phase, dur: f64, len: f64) -> (f64, f64) {
    let dur = dur.max(0.05);
    let d = len.min(dur * 0.5).max(0.05);
    match phase {
        Phase::In => (0.0, d),
        Phase::Out => (dur - d, dur),
        Phase::Loop => (0.0, dur),
    }
}

/// As `apply`; `ease` replaces the preset's own speed curves (every keyframe
/// it writes then moves with that curve: Ease In, Bounce, Elastic…).
pub fn apply_with(c: &mut Clip, idx: usize, len: f64, pw: f32, ph: f32, ease: Option<Easing>) -> bool {
    if !apply_preset(c, idx, len, pw, ph) {
        return false;
    }
    if let Some(e) = ease {
        let (t0, t1) = span_of(PRESETS[idx].phase, c.duration, len);
        let restyle = |a: &mut Anim| {
            // a key's curve runs to the next key: all but the last one of the span
            for k in a.keys.iter_mut().filter(|k| k.t >= t0 - 1e-6 && k.t < t1 - 1e-6) {
                k.easing = e;
            }
        };
        for (_, a) in c.transform.anims_mut() {
            restyle(a);
        }
        for fx in &mut c.effects {
            for a in &mut fx.params {
                restyle(a);
            }
        }
    }
    true
}

fn apply_preset(c: &mut Clip, idx: usize, len: f64, pw: f32, ph: f32) -> bool {
    let Some(p) = PRESETS.get(idx) else { return false };
    let dur = c.duration.max(0.05);
    let (t0, t1) = span_of(p.phase, dur, len);
    // for in-animations the "rest" values are at t1, for out at t0
    let rest_t = if p.phase == Phase::Out { t0 } else { t1 };
    let tr = &mut c.transform;
    let rest = |a: &Anim| a.base(rest_t);
    let (x0, y0, s0, sx0, sy0, r0, o0) = (rest(&tr.x), rest(&tr.y), rest(&tr.scale), rest(&tr.scale_x), rest(&tr.scale_y), rest(&tr.rotation), rest(&tr.opacity));
    // (from = animated-away state, to = rest) for In; reversed for Out
    let span = |a: &mut Anim, away: f32, restv: f32, e: Easing, phase: Phase| {
        clear(a, t0, t1);
        match phase {
            Phase::In => {
                key(a, t0, away, e);
                key(a, t1, restv, Easing::Linear);
            }
            _ => {
                key(a, t0, restv, e);
                key(a, t1, away, Easing::Linear);
            }
        }
    };
    let ph_ = p.phase;
    let out_e = |e: Easing| if ph_ == Phase::Out { match e { Easing::EaseOut => Easing::EaseIn, other => other } } else { e };
    match p.fx {
        Fx::Fade => span(&mut tr.opacity, 0.0, o0, out_e(Easing::EaseInOut), ph_),
        Fx::Slide(dx, dy) => {
            let e = out_e(Easing::EaseOut);
            if dx != 0.0 {
                span(&mut tr.x, x0 + dx * pw, x0, e, ph_);
            }
            if dy != 0.0 {
                span(&mut tr.y, y0 + dy * ph, y0, e, ph_);
            }
        }
        Fx::Zoom(from) => {
            span(&mut tr.scale, s0 * from, s0, out_e(Easing::EaseOut), ph_);
            span(&mut tr.opacity, 0.0, o0, Easing::EaseOut, ph_);
        }
        Fx::Pop => {
            span(&mut tr.scale, 0.0, s0, Easing::Back, ph_);
            span(&mut tr.opacity, 0.0, o0, Easing::EaseOut, ph_);
        }
        Fx::Drop => {
            span(&mut tr.y, y0 - ph * 0.7, y0, Easing::Bounce, ph_);
        }
        Fx::Spin => {
            let e = out_e(Easing::EaseOut);
            span(&mut tr.rotation, r0 - 360.0, r0, e, ph_);
            span(&mut tr.scale, 0.0, s0, e, ph_);
        }
        Fx::Blur => {
            span(&mut tr.opacity, 0.0, o0, Easing::EaseOut, ph_);
            let mut e = Effect::new(EffectKind::GaussianBlur);
            let mut a = Anim::new(0.0);
            let blur = 40.0;
            match ph_ {
                Phase::In => {
                    key(&mut a, t0, blur, Easing::EaseOut);
                    key(&mut a, t1, 0.0, Easing::Linear);
                }
                _ => {
                    key(&mut a, t0, 0.0, Easing::EaseIn);
                    key(&mut a, t1, blur, Easing::Linear);
                }
            }
            e.params[0] = a;
            c.effects.push(e);
        }
        Fx::FlipX => span(&mut tr.scale_x, 0.0, sx0, Easing::Back, ph_),
        Fx::FlipY => span(&mut tr.scale_y, 0.0, sy0, Easing::Back, ph_),
        Fx::Swing => {
            span(&mut tr.rotation, r0 - 25.0, r0, Easing::Back, ph_);
            span(&mut tr.opacity, 0.0, o0, Easing::EaseOut, ph_);
        }
        Fx::Stretch => {
            clear(&mut tr.scale_x, t0, t1);
            clear(&mut tr.scale_y, t0, t1);
            let n = [(0.0, 0.0, 160.0), (0.45, 130.0, 70.0), (0.7, 90.0, 115.0), (1.0, 100.0, 100.0)];
            for (f, sx, sy) in n {
                let t = t0 + (t1 - t0) * f;
                key(&mut tr.scale_x, t, sx0 * sx / 100.0, Easing::EaseInOut);
                key(&mut tr.scale_y, t, sy0 * sy / 100.0, Easing::EaseInOut);
            }
        }
        Fx::Elastic => {
            clear(&mut tr.scale, t0, t1);
            let n = [(0.0, 0.0), (0.35, 118.0), (0.55, 92.0), (0.75, 104.0), (1.0, 100.0)];
            for (f, s) in n {
                key(&mut tr.scale, t0 + (t1 - t0) * f, s0 * s / 100.0, Easing::EaseInOut);
            }
        }
        Fx::Rise => {
            span(&mut tr.y, y0 + ph * 0.06, y0, Easing::EaseOut, ph_);
            span(&mut tr.opacity, 0.0, o0, Easing::EaseOut, ph_);
        }
        Fx::Pulse => periodic(&mut tr.scale, dur, 0.8, &[(0.0, s0), (0.5, s0 * 1.08)]),
        Fx::Float => periodic(&mut tr.y, dur, 2.4, &[(0.0, y0), (0.5, y0 - ph * 0.02)]),
        Fx::Shake => {
            tr.x.wiggle = Some(crate::keyframe::Wiggle { freq: 9.0, amp: pw * 0.006, seed: 11 });
            tr.y.wiggle = Some(crate::keyframe::Wiggle { freq: 9.0, amp: ph * 0.006, seed: 29 });
            tr.rotation.wiggle = Some(crate::keyframe::Wiggle { freq: 7.0, amp: 1.2, seed: 5 });
        }
        Fx::Heartbeat => periodic(&mut tr.scale, dur, 1.1, &[(0.0, s0), (0.12, s0 * 1.1), (0.24, s0), (0.36, s0 * 1.06), (0.5, s0)]),
        Fx::Wobble => periodic(&mut tr.rotation, dur, 1.4, &[(0.0, r0 - 5.0), (0.5, r0 + 5.0)]),
        Fx::Breathe => {
            periodic(&mut tr.scale, dur, 3.0, &[(0.0, s0), (0.5, s0 * 1.04)]);
            periodic(&mut tr.opacity, dur, 3.0, &[(0.0, o0), (0.5, o0 * 0.75)]);
        }
        Fx::Blink => periodic(&mut tr.opacity, dur, 0.6, &[(0.0, o0), (0.5, 0.0)]),
        Fx::Orbit => {
            let r = ph * 0.02;
            let n = 8;
            clear(&mut tr.x, 0.0, dur);
            clear(&mut tr.y, 0.0, dur);
            let period = 2.0;
            let mut t = 0.0;
            let mut i = 0;
            while t <= dur + 1e-6 {
                let a = std::f32::consts::TAU * (i % n) as f32 / n as f32;
                key(&mut tr.x, t, x0 + r * a.cos(), Easing::EaseInOut);
                key(&mut tr.y, t, y0 + r * a.sin(), Easing::EaseInOut);
                t += period / n as f64;
                i += 1;
            }
        }
    }
    true
}

/// Repeat a keyframe pattern (fractions of one period) for the whole clip.
fn periodic(a: &mut Anim, dur: f64, period: f64, pattern: &[(f64, f32)]) {
    clear(a, 0.0, dur);
    let mut base = 0.0;
    while base < dur - 1e-6 {
        for &(f, v) in pattern {
            let t = base + f * period;
            if t <= dur {
                key(a, t, v, Easing::EaseInOut);
            }
        }
        base += period;
    }
    let v_end = pattern[0].1;
    if (dur - base).abs() > 1e-3 {
        key(a, dur, v_end, Easing::EaseInOut);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ClipSource;

    #[test]
    fn every_preset_applies_and_changes_the_clip() {
        for i in 0..PRESETS.len() {
            let mut c = Clip::new(1, "t", ClipSource::Color([1.0; 4]), 0.0, 4.0);
            let before = format!("{:?}{:?}", c.transform, c.effects);
            assert!(apply(&mut c, i, 0.6, 1920.0, 1080.0));
            assert_ne!(before, format!("{:?}{:?}", c.transform, c.effects), "{}", PRESETS[i].name);
        }
    }

    #[test]
    fn in_animation_ends_at_rest_values() {
        let mut c = Clip::new(1, "t", ClipSource::Color([1.0; 4]), 0.0, 4.0);
        c.transform.x = Anim::new(50.0);
        apply(&mut c, 1, 0.5, 1920.0, 1080.0); // slide from left
        assert!((c.transform.x.eval(0.0) - (50.0 - 1920.0)).abs() < 1e-3);
        assert!((c.transform.x.eval(0.5) - 50.0).abs() < 1e-3);
        assert!((c.transform.x.eval(3.0) - 50.0).abs() < 1e-3);
    }

    #[test]
    fn reapplying_does_not_pile_up_keys() {
        let mut c = Clip::new(1, "t", ClipSource::Color([1.0; 4]), 0.0, 4.0);
        apply(&mut c, 0, 0.5, 1920.0, 1080.0);
        let n = c.transform.opacity.keys.len();
        apply(&mut c, 0, 0.5, 1920.0, 1080.0);
        assert_eq!(n, c.transform.opacity.keys.len());
    }

    #[test]
    fn speed_override_restyles_the_preset_keys() {
        let mut c = Clip::new(1, "t", ClipSource::Color([1.0; 4]), 0.0, 4.0);
        c.transform.x = Anim::new(50.0);
        assert!(apply_with(&mut c, 1, 0.5, 1920.0, 1080.0, Some(Easing::Linear)));
        // linear: half-way in time is half-way in space
        let mid = c.transform.x.eval(0.25);
        assert!((mid - (50.0 - 960.0)).abs() < 1.0, "{mid}");
        assert!((c.transform.x.eval(0.5) - 50.0).abs() < 1e-3);
        // the preset's own curve is not linear there
        let mut d = Clip::new(1, "t", ClipSource::Color([1.0; 4]), 0.0, 4.0);
        d.transform.x = Anim::new(50.0);
        apply_with(&mut d, 1, 0.5, 1920.0, 1080.0, None);
        assert!((d.transform.x.eval(0.25) - mid).abs() > 10.0);
    }
}
