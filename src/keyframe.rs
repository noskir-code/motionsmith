//! After Effects–style animatable values.
//!
//! An [`Anim`] holds a static value plus an optional list of keyframes. When it has
//! keyframes it is "animated" (the stopwatch is on) and its value is interpolated
//! between keys. Key times are clip-local seconds (0 = clip start).

use serde::{Deserialize, Serialize};

/// Interpolation used for the segment that *leaves* a keyframe.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Easing {
    #[default]
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
    /// Hold the value until the next key (AE "toggle hold keyframe").
    Hold,
    /// Overshoot then settle.
    Back,
    Bounce,
    /// Springs past the end and wobbles into place.
    Elastic,
}

impl Easing {
    pub const ALL: [Easing; 8] = [
        Easing::Linear,
        Easing::EaseIn,
        Easing::EaseOut,
        Easing::EaseInOut,
        Easing::Hold,
        Easing::Back,
        Easing::Bounce,
        Easing::Elastic,
    ];

    /// The curves that make sense for a movement from start to end (paths,
    /// transitions, animations): all but Hold.
    pub const CURVES: [Easing; 7] = [
        Easing::Linear,
        Easing::EaseIn,
        Easing::EaseOut,
        Easing::EaseInOut,
        Easing::Back,
        Easing::Bounce,
        Easing::Elastic,
    ];

    /// What the curve does, for tooltips.
    pub fn hint(self) -> &'static str {
        match self {
            Easing::Linear => "Even speed all the way",
            Easing::EaseIn => "Starts slowly and speeds up",
            Easing::EaseOut => "Starts fast and slows down to stop",
            Easing::EaseInOut => "Speeds up, then slows down to stop",
            Easing::Hold => "Jumps to the next value",
            Easing::Back => "Goes a little past the end, then settles",
            Easing::Bounce => "Bounces at the end like a dropped ball",
            Easing::Elastic => "Springs past the end and wobbles into place",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Easing::Linear => "Linear",
            Easing::EaseIn => "Ease In",
            Easing::EaseOut => "Ease Out",
            Easing::EaseInOut => "Easy Ease",
            Easing::Hold => "Hold",
            Easing::Back => "Overshoot",
            Easing::Bounce => "Bounce",
            Easing::Elastic => "Elastic",
        }
    }

    /// Map linear progress `x` in 0..1 to eased progress.
    pub fn apply(self, x: f32) -> f32 {
        let x = x.clamp(0.0, 1.0);
        match self {
            Easing::Linear => x,
            Easing::EaseIn => x * x * x,
            Easing::EaseOut => 1.0 - (1.0 - x).powi(3),
            Easing::EaseInOut => {
                if x < 0.5 {
                    4.0 * x * x * x
                } else {
                    1.0 - (-2.0 * x + 2.0).powi(3) / 2.0
                }
            }
            Easing::Hold => 0.0,
            Easing::Back => {
                let c1 = 1.70158;
                let c3 = c1 + 1.0;
                1.0 + c3 * (x - 1.0).powi(3) + c1 * (x - 1.0).powi(2)
            }
            Easing::Bounce => bounce_out(x),
            Easing::Elastic => {
                if x <= 0.0 || x >= 1.0 {
                    x
                } else {
                    let c4 = std::f32::consts::TAU / 3.0;
                    2f32.powf(-10.0 * x) * ((x * 10.0 - 0.75) * c4).sin() + 1.0
                }
            }
        }
    }
}

fn bounce_out(x: f32) -> f32 {
    let n1 = 7.5625;
    let d1 = 2.75;
    if x < 1.0 / d1 {
        n1 * x * x
    } else if x < 2.0 / d1 {
        let x = x - 1.5 / d1;
        n1 * x * x + 0.75
    } else if x < 2.5 / d1 {
        let x = x - 2.25 / d1;
        n1 * x * x + 0.9375
    } else {
        let x = x - 2.625 / d1;
        n1 * x * x + 0.984375
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Keyframe {
    pub t: f64,
    pub v: f32,
    #[serde(default)]
    pub easing: Easing,
}

/// Tolerance used when matching a time to an existing key.
pub const KEY_EPS: f64 = 1e-4;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Anim {
    pub value: f32,
    #[serde(default)]
    pub keys: Vec<Keyframe>,
    /// AE-style `wiggle(freq, amp)` expression added on top of the value.
    #[serde(default)]
    pub wiggle: Option<Wiggle>,
}

/// Smooth random variation: `freq` wiggles per second, `amp` in the
/// property's units.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Wiggle {
    pub freq: f32,
    pub amp: f32,
    pub seed: u32,
}

impl Wiggle {
    pub fn offset(&self, t: f64) -> f32 {
        let t = t as f32 * self.freq.max(0.0);
        let mut v = 0.0;
        let mut amp = 1.0;
        let mut norm = 0.0;
        for o in 0..3u32 {
            let h = |k: u32| {
                let mut x = self.seed.wrapping_mul(0x9E37_79B9) ^ k.wrapping_mul(0x85EB_CA6B) ^ o.wrapping_mul(0xC2B2_AE35);
                x ^= x >> 15;
                x = x.wrapping_mul(0x2C1B_3C6D);
                x ^= x >> 12;
                (x & 0xFFFF) as f32 / 65535.0
            };
            // value noise with smooth interpolation
            let f = (1u32 << o) as f32;
            let x = t * f;
            let i = x.floor();
            let fr = x - i;
            let a = h(i as u32) * 2.0 - 1.0;
            let b = h(i as u32 + 1) * 2.0 - 1.0;
            let s = fr * fr * (3.0 - 2.0 * fr);
            v += (a + (b - a) * s) * amp;
            norm += amp;
            amp *= 0.5;
        }
        v / norm * self.amp
    }
}

impl Anim {
    pub fn new(value: f32) -> Self {
        Self { value, keys: Vec::new(), wiggle: None }
    }

    /// Value including the wiggle expression.
    pub fn eval(&self, t: f64) -> f32 {
        let b = self.base(t);
        match &self.wiggle {
            Some(w) => b + w.offset(t),
            None => b,
        }
    }

    pub fn animated(&self) -> bool {
        !self.keys.is_empty()
    }

    /// Keyframed value without expressions.
    pub fn base(&self, t: f64) -> f32 {
        let keys = &self.keys;
        match keys.len() {
            0 => self.value,
            1 => keys[0].v,
            _ => {
                if t <= keys[0].t {
                    return keys[0].v;
                }
                let last = keys[keys.len() - 1];
                if t >= last.t {
                    return last.v;
                }
                // Keys are kept sorted; find the segment containing t.
                let i = keys.partition_point(|k| k.t <= t) - 1;
                let a = keys[i];
                let b = keys[i + 1];
                let span = (b.t - a.t).max(1e-9);
                let x = ((t - a.t) / span) as f32;
                let e = a.easing.apply(x);
                a.v + (b.v - a.v) * e
            }
        }
    }

    pub fn key_index_at(&self, t: f64) -> Option<usize> {
        self.keys.iter().position(|k| (k.t - t).abs() < KEY_EPS)
    }

    /// Set the value at clip-local time `t`. When animated this creates or
    /// updates a keyframe (AE behaviour); otherwise it changes the static value.
    pub fn set(&mut self, t: f64, v: f32) {
        if self.animated() {
            self.set_key(t, v);
        } else {
            self.value = v;
        }
    }

    pub fn set_key(&mut self, t: f64, v: f32) {
        if let Some(i) = self.key_index_at(t) {
            self.keys[i].v = v;
        } else {
            let easing = self
                .keys
                .iter()
                .rev()
                .find(|k| k.t < t)
                .map(|k| k.easing)
                .unwrap_or_default();
            let i = self.keys.partition_point(|k| k.t < t);
            self.keys.insert(i, Keyframe { t, v, easing });
        }
    }

    /// Stopwatch toggle: turning it on adds a key at `t` with the current value;
    /// turning it off removes all keys, keeping the value at `t`.
    pub fn toggle_stopwatch(&mut self, t: f64) {
        if self.animated() {
            self.value = self.base(t);
            self.keys.clear();
        } else {
            self.keys.push(Keyframe { t, v: self.value, easing: Easing::Linear });
        }
    }

    /// Add or remove a key exactly at `t`.
    pub fn toggle_key(&mut self, t: f64) {
        if let Some(i) = self.key_index_at(t) {
            let v = self.keys[i].v;
            self.keys.remove(i);
            if self.keys.is_empty() {
                self.value = v;
            }
        } else {
            let v = self.base(t);
            self.set_key(t, v);
        }
    }

    pub fn prev_key(&self, t: f64) -> Option<f64> {
        self.keys.iter().rev().map(|k| k.t).find(|&k| k < t - KEY_EPS)
    }

    pub fn next_key(&self, t: f64) -> Option<f64> {
        self.keys.iter().map(|k| k.t).find(|&k| k > t + KEY_EPS)
    }

    /// Shift every key by `dt` (used when the clip's left edge is trimmed so the
    /// animation stays put in timeline time).
    pub fn shift(&mut self, dt: f64) {
        for k in &mut self.keys {
            k.t += dt;
        }
    }

    /// Multiply key times (used when clip speed changes).
    pub fn scale_time(&mut self, factor: f64) {
        for k in &mut self.keys {
            k.t *= factor;
        }
    }

    pub fn set_easing_at(&mut self, t: f64, easing: Easing) {
        if let Some(i) = self.key_index_at(t) {
            self.keys[i].easing = easing;
        }
    }

    /// Split support: keep the curve continuous for the part from `t` onwards,
    /// re-basing keys so `t` becomes 0.
    pub fn split_tail(&self, t: f64) -> Anim {
        if !self.animated() {
            return self.clone();
        }
        let mut out = Anim::new(self.base(t));
        out.wiggle = self.wiggle;
        out.keys.push(Keyframe { t: 0.0, v: self.base(t), easing: self.easing_at(t) });
        for k in self.keys.iter().filter(|k| k.t > t + KEY_EPS) {
            out.keys.push(Keyframe { t: k.t - t, ..*k });
        }
        out
    }

    /// Split support: the part before `t`.
    pub fn split_head(&self, t: f64) -> Anim {
        if !self.animated() {
            return self.clone();
        }
        let mut out = Anim::new(self.base(t));
        out.wiggle = self.wiggle;
        for k in self.keys.iter().filter(|k| k.t < t - KEY_EPS) {
            out.keys.push(*k);
        }
        out.keys.push(Keyframe { t, v: self.base(t), easing: Easing::Linear });
        out
    }

    fn easing_at(&self, t: f64) -> Easing {
        self.keys.iter().rev().find(|k| k.t <= t).map(|k| k.easing).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolates_linear() {
        let mut a = Anim::new(0.0);
        a.toggle_stopwatch(0.0);
        a.set(1.0, 10.0);
        assert!((a.eval(0.5) - 5.0).abs() < 1e-5);
        assert_eq!(a.eval(-1.0), 0.0);
        assert_eq!(a.eval(2.0), 10.0);
    }

    #[test]
    fn wiggle_is_smooth_and_bounded() {
        let mut a = Anim::new(10.0);
        a.wiggle = Some(Wiggle { freq: 2.0, amp: 5.0, seed: 3 });
        let mut prev = a.eval(0.0);
        for i in 1..1000 {
            let v = a.eval(i as f64 * 0.005);
            assert!((v - 10.0).abs() <= 5.0 + 1e-3);
            assert!((v - prev).abs() < 0.5, "jump at {i}");
            prev = v;
        }
        assert_eq!(a.base(0.3), 10.0);
    }

    #[test]
    fn hold_keeps_value() {
        let mut a = Anim::new(1.0);
        a.toggle_stopwatch(0.0);
        a.set_easing_at(0.0, Easing::Hold);
        a.set(2.0, 5.0);
        assert_eq!(a.eval(1.9), 1.0);
    }

    #[test]
    fn every_curve_starts_at_0_and_ends_at_1() {
        for e in Easing::CURVES {
            assert!(e.apply(0.0).abs() < 1e-4, "{e:?}");
            assert!((e.apply(1.0) - 1.0).abs() < 1e-3, "{e:?}");
        }
        // ease in is slow at the start, ease out fast
        assert!(Easing::EaseIn.apply(0.25) < 0.25 && Easing::EaseOut.apply(0.25) > 0.25);
        // elastic overshoots on the way
        assert!((0..100).any(|i| Easing::Elastic.apply(i as f32 / 100.0) > 1.0));
    }

    #[test]
    fn split_is_continuous() {
        let mut a = Anim::new(0.0);
        a.toggle_stopwatch(0.0);
        a.set(2.0, 20.0);
        let tail = a.split_tail(1.0);
        let head = a.split_head(1.0);
        assert!((tail.eval(0.0) - 10.0).abs() < 1e-4);
        assert!((tail.eval(1.0) - 20.0).abs() < 1e-4);
        assert!((head.eval(1.0) - 10.0).abs() < 1e-4);
    }
}
