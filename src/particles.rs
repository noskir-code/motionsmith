//! Particle generator (After Effects "Particular" / Resolve particles style).
//!
//! The simulation is fully deterministic and analytic: every particle's state
//! is computed from its index and the clip time, so scrubbing, preview and
//! export always agree and no state has to be stored between frames.

use crate::img::Img;
use crate::keyframe::Anim;
use serde::{Deserialize, Serialize};
use std::f32::consts::{PI, TAU};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum EmitterShape {
    #[default]
    Point,
    Line,
    Rectangle,
    Circle,
    /// Edges of the frame (good for snow / rain / confetti from above).
    TopEdge,
    BottomEdge,
}

impl EmitterShape {
    pub const ALL: [EmitterShape; 6] =
        [EmitterShape::Point, EmitterShape::Line, EmitterShape::Rectangle, EmitterShape::Circle, EmitterShape::TopEdge, EmitterShape::BottomEdge];
    pub fn label(self) -> &'static str {
        match self {
            EmitterShape::Point => "Point",
            EmitterShape::Line => "Line",
            EmitterShape::Rectangle => "Box",
            EmitterShape::Circle => "Ring",
            EmitterShape::TopEdge => "Top edge of frame",
            EmitterShape::BottomEdge => "Bottom edge of frame",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ParticleShape {
    #[default]
    Glow,
    Circle,
    Square,
    Star,
    Spark,
    Ring,
    Heart,
    Confetti,
    Smoke,
}

impl ParticleShape {
    pub const ALL: [ParticleShape; 9] = [
        ParticleShape::Glow,
        ParticleShape::Circle,
        ParticleShape::Square,
        ParticleShape::Star,
        ParticleShape::Spark,
        ParticleShape::Ring,
        ParticleShape::Heart,
        ParticleShape::Confetti,
        ParticleShape::Smoke,
    ];
    pub fn label(self) -> &'static str {
        match self {
            ParticleShape::Glow => "Soft glow",
            ParticleShape::Circle => "Circle",
            ParticleShape::Square => "Square",
            ParticleShape::Star => "Star",
            ParticleShape::Spark => "Spark (streak)",
            ParticleShape::Ring => "Ring / bubble",
            ParticleShape::Heart => "Heart",
            ParticleShape::Confetti => "Confetti",
            ParticleShape::Smoke => "Smoke puff",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ParticleSystem {
    // emitter
    pub emitter: EmitterShape,
    /// Emitter centre (0..1 of the frame), keyframeable.
    pub x: Anim,
    pub y: Anim,
    /// Emitter size (0..1 of the frame) for line / box / ring.
    pub width: f32,
    pub height: f32,
    /// Particles per second.
    pub rate: f32,
    /// Particles emitted at once at the start of the clip.
    pub burst: u32,
    /// Repeat the burst every N seconds (0 = once).
    pub burst_every: f32,
    pub lifetime: f32,
    pub lifetime_var: f32,
    // motion (pixels at project resolution)
    pub speed: f32,
    pub speed_var: f32,
    /// Degrees, 0 = right, -90 = up.
    pub direction: f32,
    pub spread: f32,
    pub gravity: f32,
    pub wind: f32,
    /// Air resistance 0..5.
    pub drag: f32,
    pub turbulence: f32,
    pub turbulence_freq: f32,
    // look
    pub shape: ParticleShape,
    pub size_start: f32,
    pub size_end: f32,
    pub size_var: f32,
    pub color_start: [f32; 4],
    pub color_end: [f32; 4],
    /// Random hue variation 0..1 (1 = rainbow).
    pub hue_var: f32,
    pub opacity: f32,
    /// Fraction of the lifetime spent fading in / out.
    pub fade_in: f32,
    pub fade_out: f32,
    /// Degrees per second.
    pub spin: f32,
    pub spin_var: f32,
    pub additive: bool,
    pub seed: u32,
    pub max_particles: u32,
}

impl Default for ParticleSystem {
    fn default() -> Self {
        Self {
            emitter: EmitterShape::Point,
            x: Anim::new(0.5),
            y: Anim::new(0.6),
            width: 0.3,
            height: 0.1,
            rate: 80.0,
            burst: 0,
            burst_every: 0.0,
            lifetime: 2.5,
            lifetime_var: 0.3,
            speed: 260.0,
            speed_var: 0.4,
            direction: -90.0,
            spread: 40.0,
            gravity: 120.0,
            wind: 0.0,
            drag: 0.3,
            turbulence: 20.0,
            turbulence_freq: 1.0,
            shape: ParticleShape::Glow,
            size_start: 16.0,
            size_end: 4.0,
            size_var: 0.4,
            color_start: [1.0, 0.85, 0.4, 1.0],
            color_end: [1.0, 0.25, 0.1, 1.0],
            hue_var: 0.0,
            opacity: 100.0,
            fade_in: 0.1,
            fade_out: 0.4,
            spin: 0.0,
            spin_var: 0.0,
            additive: true,
            seed: 1,
            max_particles: 4000,
        }
    }
}

#[inline]
fn hash(a: u32, b: u32) -> u32 {
    let mut x = a.wrapping_mul(0x9E37_79B9) ^ b.wrapping_mul(0x85EB_CA6B).rotate_left(13);
    x ^= x >> 16;
    x = x.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^ (x >> 16)
}

#[inline]
fn rnd(seed: u32, i: u32, k: u32) -> f32 {
    (hash(seed ^ k.wrapping_mul(0x632B_E5AB), i) & 0xFF_FFFF) as f32 / 16_777_215.0
}

fn smooth_noise(t: f32, seed: u32) -> f32 {
    let mut v = 0.0;
    for o in 0..3u32 {
        let ph = rnd(seed, o, 91) * TAU;
        let f = 1.0 + o as f32 * 1.9 + rnd(seed, o, 17);
        v += (t * f + ph).sin() / (o + 1) as f32;
    }
    v / 1.83
}

/// One live particle, ready to draw (project pixels).
#[derive(Clone, Copy, Debug)]
pub struct Particle {
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub size: f32,
    pub rot: f32,
    pub color: [f32; 4],
}

fn hue_shift(c: [f32; 4], dh: f32) -> [f32; 4] {
    if dh.abs() < 1e-4 {
        return c;
    }
    let (h, s, l) = crate::effects::rgb_to_hsl([c[0], c[1], c[2]]);
    let rgb = crate::effects::hsl_to_rgb((h + dh).rem_euclid(1.0), s.max(0.6), l.clamp(0.35, 0.65).max(l * 0.9));
    [rgb[0], rgb[1], rgb[2], c[3]]
}

impl ParticleSystem {
    /// Simulate all particles alive at clip-local time `t` for a `pw`×`ph` frame.
    pub fn simulate(&self, t: f32, pw: f32, ph: f32) -> Vec<Particle> {
        let mut out = Vec::new();
        if t < 0.0 {
            return out;
        }
        let max_life = self.lifetime * (1.0 + self.lifetime_var.max(0.0));
        let seed = self.seed;
        let push = |idx: u32, birth: f32, out: &mut Vec<Particle>| {
            let life = self.lifetime * (1.0 + (rnd(seed, idx, 1) * 2.0 - 1.0) * self.lifetime_var).max(0.05);
            let age = t - birth;
            if age < 0.0 || age > life {
                return;
            }
            let k = age / life;
            // emission position
            let ex = self.x.eval(birth as f64) * pw;
            let ey = self.y.eval(birth as f64) * ph;
            let (r1, r2) = (rnd(seed, idx, 2), rnd(seed, idx, 3));
            let (ox, oy) = match self.emitter {
                EmitterShape::Point => (0.0, 0.0),
                EmitterShape::Line => ((r1 - 0.5) * self.width * pw, 0.0),
                EmitterShape::Rectangle => ((r1 - 0.5) * self.width * pw, (r2 - 0.5) * self.height * ph),
                EmitterShape::Circle => {
                    let a = r1 * TAU;
                    (a.cos() * self.width * pw * 0.5, a.sin() * self.width * pw * 0.5)
                }
                EmitterShape::TopEdge => (r1 * pw * 1.1 - pw * 0.05 - ex, -ey - 20.0),
                EmitterShape::BottomEdge => (r1 * pw * 1.1 - pw * 0.05 - ex, ph - ey + 20.0),
            };
            let x0 = ex + ox;
            let y0 = ey + oy;
            // velocity
            let dir = (self.direction + (rnd(seed, idx, 4) - 0.5) * self.spread).to_radians();
            let spd = self.speed * (1.0 + (rnd(seed, idx, 5) * 2.0 - 1.0) * self.speed_var).max(0.0);
            let (vx0, vy0) = (dir.cos() * spd, dir.sin() * spd);
            // drag: v(t) = v0 e^{-dt}; x(t) = v0 (1 - e^{-dt}) / d
            let d = self.drag.max(0.0);
            let (fac, vfac) = if d < 1e-4 { (age, 1.0) } else { ((1.0 - (-d * age).exp()) / d, (-d * age).exp()) };
            let mut x = x0 + vx0 * fac + 0.5 * self.wind * age * age;
            let mut y = y0 + vy0 * fac + 0.5 * self.gravity * age * age;
            if self.turbulence > 0.0 {
                let f = self.turbulence_freq.max(0.01);
                x += smooth_noise(age * f, idx.wrapping_mul(3) ^ seed) * self.turbulence * k.min(1.0).sqrt();
                y += smooth_noise(age * f, idx.wrapping_mul(7) ^ seed ^ 0x55) * self.turbulence * k.min(1.0).sqrt();
            }
            let vx = vx0 * vfac + self.wind * age;
            let vy = vy0 * vfac + self.gravity * age;
            let sv = 1.0 + (rnd(seed, idx, 6) * 2.0 - 1.0) * self.size_var;
            let size = (self.size_start + (self.size_end - self.size_start) * k) * sv.max(0.05);
            let rot = (rnd(seed, idx, 7) * 360.0 + age * self.spin * (1.0 + (rnd(seed, idx, 8) * 2.0 - 1.0) * self.spin_var)).to_radians();
            let mut c = [0.0; 4];
            for i in 0..4 {
                c[i] = self.color_start[i] + (self.color_end[i] - self.color_start[i]) * k;
            }
            c = hue_shift(c, (rnd(seed, idx, 9) - 0.5) * self.hue_var);
            let fin = if self.fade_in > 0.0 { (k / self.fade_in).min(1.0) } else { 1.0 };
            let fout = if self.fade_out > 0.0 { ((1.0 - k) / self.fade_out).min(1.0) } else { 1.0 };
            c[3] *= fin * fout * (self.opacity / 100.0).clamp(0.0, 1.0);
            if c[3] > 0.002 && size > 0.05 {
                out.push(Particle { x, y, vx, vy, size, rot, color: c });
            }
        };
        // bursts
        if self.burst > 0 {
            let every = if self.burst_every > 0.05 { self.burst_every } else { f32::INFINITY };
            let mut n = 0u32;
            loop {
                let bt = n as f32 * every;
                if !bt.is_finite() && n > 0 || bt > t || n > 200 {
                    break;
                }
                if t - bt <= max_life {
                    for j in 0..self.burst {
                        push(1_000_000 + n * 10_000 + j, bt, &mut out);
                    }
                }
                n += 1;
                if !every.is_finite() {
                    break;
                }
            }
        }
        // continuous emission
        if self.rate > 0.0 {
            let first = (((t - max_life) * self.rate).floor().max(0.0)) as u32;
            let last = (t * self.rate).floor() as u32;
            for i in first..=last {
                let birth = i as f32 / self.rate;
                push(i, birth, &mut out);
                if out.len() as u32 >= self.max_particles {
                    break;
                }
            }
        }
        out.truncate(self.max_particles as usize);
        out
    }

    /// Render particles into a `w`×`h` image (`scale` = output px per project px).
    pub fn render(&self, t: f32, w: usize, h: usize, scale: f32, pw: f32, ph: f32) -> Img {
        let mut img = Img::new(w, h);
        for p in self.simulate(t, pw, ph) {
            draw(&mut img, &p, self.shape, scale, self.additive);
        }
        img
    }
}

/// Signed distance (negative inside) of a unit shape at local point (x, y),
/// where the shape radius is 1.
fn sdf(shape: ParticleShape, x: f32, y: f32) -> f32 {
    match shape {
        ParticleShape::Glow | ParticleShape::Circle | ParticleShape::Smoke => (x * x + y * y).sqrt() - 1.0,
        ParticleShape::Square => x.abs().max(y.abs()) - 0.85,
        ParticleShape::Confetti => (x.abs() - 1.0).max(y.abs() - 0.45),
        ParticleShape::Ring => ((x * x + y * y).sqrt() - 0.85).abs() - 0.15,
        ParticleShape::Star => {
            let r = (x * x + y * y).sqrt();
            let a = y.atan2(x) + PI / 2.0;
            let f = ((a * 5.0 / TAU).rem_euclid(1.0) * 2.0 - 1.0).abs();
            r - (0.42 + 0.58 * f)
        }
        ParticleShape::Heart => {
            let (hx, hy) = (x * 1.15, -y * 1.15 + 0.25);
            let q = (hx * hx + hy * hy - 1.0).powi(3) - hx * hx * hy * hy * hy;
            if q <= 0.0 { -0.05 } else { q.min(1.0) * 0.6 }
        }
        ParticleShape::Spark => (x * x + y * y).sqrt() - 1.0,
    }
}

fn draw(img: &mut Img, p: &Particle, shape: ParticleShape, scale: f32, additive: bool) {
    let r = (p.size * scale * 0.5).max(0.4);
    let (cx, cy) = (p.x * scale, p.y * scale);
    let c = p.color;
    // sparks are stretched along the velocity
    let (ux, uy, stretch) = if shape == ParticleShape::Spark {
        let v = (p.vx * p.vx + p.vy * p.vy).sqrt().max(1e-3);
        (p.vx / v, p.vy / v, (1.0 + v * 0.02).min(8.0))
    } else {
        (p.rot.cos(), p.rot.sin(), 1.0)
    };
    let ext = r * stretch.max(1.0) + 1.5;
    let x0 = ((cx - ext).floor() as isize).max(0);
    let x1 = ((cx + ext).ceil() as isize).min(img.w as isize);
    let y0 = ((cy - ext).floor() as isize).max(0);
    let y1 = ((cy + ext).ceil() as isize).min(img.h as isize);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let soft = matches!(shape, ParticleShape::Glow | ParticleShape::Smoke | ParticleShape::Spark);
    for yy in y0..y1 {
        for xx in x0..x1 {
            let dx = xx as f32 + 0.5 - cx;
            let dy = yy as f32 + 0.5 - cy;
            // rotate into particle space
            let lx = (dx * ux + dy * uy) / (r * stretch);
            let ly = (-dx * uy + dy * ux) / r;
            let d = sdf(shape, lx, ly);
            let a = if soft {
                let q = (1.0 - (lx * lx + ly * ly).sqrt()).clamp(0.0, 1.0);
                if shape == ParticleShape::Smoke { q * q * 0.6 } else { q * q }
            } else {
                (0.5 - d * r).clamp(0.0, 1.0)
            };
            let a = a * c[3];
            if a <= 0.001 {
                continue;
            }
            let px = &mut img.px[yy as usize * img.w + xx as usize];
            if additive {
                for i in 0..3 {
                    px[i] = (px[i] + c[i] * a).min(1.0);
                }
                px[3] = (px[3] + a).min(1.0);
            } else {
                for i in 0..3 {
                    px[i] = c[i] * a + px[i] * (1.0 - a);
                }
                px[3] = a + px[3] * (1.0 - a);
            }
        }
    }
}

/// Built-in presets.
pub fn presets() -> Vec<(&'static str, ParticleSystem)> {
    let d = ParticleSystem::default();
    vec![
        (
            "Fireworks",
            ParticleSystem {
                y: Anim::new(0.35),
                rate: 0.0,
                burst: 260,
                burst_every: 1.6,
                lifetime: 1.6,
                speed: 420.0,
                speed_var: 0.5,
                spread: 360.0,
                gravity: 220.0,
                drag: 1.2,
                turbulence: 4.0,
                shape: ParticleShape::Spark,
                size_start: 7.0,
                size_end: 2.0,
                color_start: [1.0, 0.9, 0.5, 1.0],
                color_end: [1.0, 0.2, 0.4, 1.0],
                hue_var: 0.6,
                fade_out: 0.5,
                ..d.clone()
            },
        ),
        (
            "Confetti",
            ParticleSystem {
                emitter: EmitterShape::TopEdge,
                rate: 140.0,
                lifetime: 4.0,
                speed: 60.0,
                direction: 90.0,
                spread: 60.0,
                gravity: 90.0,
                drag: 0.4,
                turbulence: 50.0,
                shape: ParticleShape::Confetti,
                size_start: 18.0,
                size_end: 18.0,
                color_start: [1.0, 0.3, 0.3, 1.0],
                color_end: [1.0, 0.3, 0.3, 1.0],
                hue_var: 1.0,
                fade_in: 0.0,
                fade_out: 0.15,
                spin: 400.0,
                spin_var: 0.8,
                additive: false,
                ..d.clone()
            },
        ),
        (
            "Snowfall",
            ParticleSystem {
                emitter: EmitterShape::TopEdge,
                rate: 90.0,
                lifetime: 9.0,
                speed: 40.0,
                direction: 90.0,
                spread: 30.0,
                gravity: 6.0,
                wind: 6.0,
                drag: 0.0,
                turbulence: 35.0,
                turbulence_freq: 0.5,
                shape: ParticleShape::Circle,
                size_start: 7.0,
                size_end: 7.0,
                size_var: 0.6,
                color_start: [1.0, 1.0, 1.0, 0.95],
                color_end: [1.0, 1.0, 1.0, 0.95],
                fade_in: 0.05,
                fade_out: 0.1,
                additive: false,
                ..d.clone()
            },
        ),
        (
            "Rain",
            ParticleSystem {
                emitter: EmitterShape::TopEdge,
                rate: 500.0,
                lifetime: 1.2,
                speed: 1300.0,
                speed_var: 0.2,
                direction: 100.0,
                spread: 2.0,
                gravity: 0.0,
                drag: 0.0,
                turbulence: 0.0,
                shape: ParticleShape::Spark,
                size_start: 2.5,
                size_end: 2.5,
                color_start: [0.7, 0.8, 1.0, 0.5],
                color_end: [0.7, 0.8, 1.0, 0.5],
                fade_in: 0.0,
                fade_out: 0.05,
                additive: true,
                ..d.clone()
            },
        ),
        (
            "Rising Embers",
            ParticleSystem {
                emitter: EmitterShape::BottomEdge,
                rate: 60.0,
                lifetime: 4.0,
                speed: 140.0,
                direction: -90.0,
                spread: 25.0,
                gravity: -20.0,
                turbulence: 60.0,
                turbulence_freq: 0.8,
                size_start: 10.0,
                size_end: 2.0,
                color_start: [1.0, 0.7, 0.2, 1.0],
                color_end: [1.0, 0.15, 0.0, 1.0],
                ..d.clone()
            },
        ),
        (
            "Magic Dust",
            ParticleSystem {
                x: {
                    let mut a = Anim::new(0.2);
                    a.toggle_stopwatch(0.0);
                    a.set_key(4.0, 0.8);
                    a
                },
                y: Anim::new(0.5),
                rate: 120.0,
                lifetime: 1.6,
                speed: 40.0,
                spread: 360.0,
                gravity: 40.0,
                turbulence: 25.0,
                shape: ParticleShape::Star,
                size_start: 14.0,
                size_end: 2.0,
                color_start: [0.8, 0.95, 1.0, 1.0],
                color_end: [0.7, 0.4, 1.0, 1.0],
                hue_var: 0.15,
                spin: 180.0,
                ..d.clone()
            },
        ),
        (
            "Bubbles",
            ParticleSystem {
                emitter: EmitterShape::BottomEdge,
                rate: 18.0,
                lifetime: 6.0,
                speed: 120.0,
                direction: -90.0,
                spread: 10.0,
                gravity: -10.0,
                drag: 0.2,
                turbulence: 40.0,
                turbulence_freq: 0.6,
                shape: ParticleShape::Ring,
                size_start: 30.0,
                size_end: 46.0,
                size_var: 0.6,
                color_start: [0.8, 0.95, 1.0, 0.8],
                color_end: [0.8, 0.95, 1.0, 0.6],
                additive: false,
                ..d.clone()
            },
        ),
        (
            "Smoke",
            ParticleSystem {
                y: Anim::new(0.85),
                rate: 25.0,
                lifetime: 5.0,
                speed: 70.0,
                spread: 30.0,
                gravity: -15.0,
                drag: 0.3,
                turbulence: 70.0,
                turbulence_freq: 0.4,
                shape: ParticleShape::Smoke,
                size_start: 80.0,
                size_end: 320.0,
                color_start: [0.75, 0.75, 0.78, 0.5],
                color_end: [0.5, 0.5, 0.55, 0.0],
                spin: 20.0,
                additive: false,
                fade_in: 0.2,
                fade_out: 0.6,
                ..d.clone()
            },
        ),
        (
            "Love Hearts",
            ParticleSystem {
                emitter: EmitterShape::BottomEdge,
                rate: 14.0,
                lifetime: 5.0,
                speed: 160.0,
                direction: -90.0,
                spread: 20.0,
                gravity: -10.0,
                turbulence: 40.0,
                shape: ParticleShape::Heart,
                size_start: 40.0,
                size_end: 60.0,
                size_var: 0.5,
                color_start: [1.0, 0.25, 0.45, 1.0],
                color_end: [1.0, 0.5, 0.7, 1.0],
                spin: 30.0,
                spin_var: 1.0,
                additive: false,
                ..d.clone()
            },
        ),
        ("Fountain", ParticleSystem { y: Anim::new(0.95), rate: 220.0, speed: 700.0, spread: 18.0, gravity: 650.0, drag: 0.1, lifetime: 2.0, shape: ParticleShape::Circle, size_start: 6.0, size_end: 3.0, color_start: [0.5, 0.8, 1.0, 0.9], color_end: [0.8, 0.95, 1.0, 0.0], additive: true, ..d.clone() }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_and_bounded() {
        for (name, ps) in presets() {
            let a = ps.simulate(2.0, 1920.0, 1080.0);
            let b = ps.simulate(2.0, 1920.0, 1080.0);
            assert_eq!(a.len(), b.len(), "{name}");
            assert!(a.len() <= ps.max_particles as usize);
            let img = ps.render(2.0, 96, 54, 0.05, 1920.0, 1080.0);
            assert!(img.px.iter().all(|p| p.iter().all(|c| c.is_finite())), "{name}");
        }
        let fw = &presets()[0].1;
        assert!(!fw.simulate(0.5, 1920.0, 1080.0).is_empty(), "fireworks burst visible");
    }
}
