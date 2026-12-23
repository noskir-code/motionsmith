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
    /// A picture (PNG, JPEG, WebP, SVG…) chosen by the user.
    Image,
    /// Soft tongue of flame, stretched along its motion.
    Flame,
    /// Leaf / petal (pointed oval).
    Leaf,
}

impl ParticleShape {
    pub const ALL: [ParticleShape; 12] = [
        ParticleShape::Glow,
        ParticleShape::Circle,
        ParticleShape::Square,
        ParticleShape::Star,
        ParticleShape::Spark,
        ParticleShape::Ring,
        ParticleShape::Heart,
        ParticleShape::Confetti,
        ParticleShape::Smoke,
        ParticleShape::Flame,
        ParticleShape::Leaf,
        ParticleShape::Image,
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
            ParticleShape::Image => "Custom image (PNG / JPG / SVG)",
            ParticleShape::Flame => "Flame",
            ParticleShape::Leaf => "Leaf / petal",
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
    /// Optional middle colour (3-colour gradient over the lifetime: fire, explosions…).
    pub color_mid: Option<[f32; 4]>,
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
    /// Picture used by the `Image` shape.
    pub image: Option<std::path::PathBuf>,
    /// 0 = the picture's own colours, 1 = coloured by the particle colour.
    pub image_tint: f32,
    // path
    /// A path for the particles (a preset or an SVG's line named "path").
    pub path: Option<crate::paths::PathSpec>,
    pub path_use: PathUse,
    /// How far from the path particles may be, project pixels.
    pub path_width: f32,
    /// `MoveEmitter`: seconds for the emitter to travel the whole path.
    pub path_travel: f32,
    /// `MoveEmitter`: start again from the beginning (else stay at the end).
    pub path_loop: bool,
    /// How particles (`Flow`) or the emitter (`MoveEmitter`) speed up and slow
    /// down along the path.
    pub path_ease: crate::keyframe::Easing,
}

/// What a particle system does with its path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PathUse {
    /// Particles are born anywhere along the path, then fly as usual.
    #[default]
    EmitAlong,
    /// Particles flow along the path from its start to its end over their life.
    Flow,
    /// The emitter travels along the path, leaving a trail.
    MoveEmitter,
}

impl PathUse {
    pub const ALL: [PathUse; 3] = [PathUse::EmitAlong, PathUse::Flow, PathUse::MoveEmitter];
    pub fn label(self) -> &'static str {
        match self {
            PathUse::EmitAlong => "Born along the path",
            PathUse::Flow => "Flow along the path",
            PathUse::MoveEmitter => "Emitter moves along the path",
        }
    }
    pub fn hint(self) -> &'static str {
        match self {
            PathUse::EmitAlong => "Particles appear anywhere on the line, then fly with their speed, direction and gravity.",
            PathUse::Flow => "Each particle travels the line from start to end over its lifetime (speed, direction and gravity are not used; turbulence still is).",
            PathUse::MoveEmitter => "The emitter (with its shape) travels the line; particles fly off it as usual.",
        }
    }
}

/// Where a particle comes from: the emitter centre at its birth (before the
/// emitter shape), or, flowing along a path, where it is now and how it moves.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Origin {
    Emit { x: f32, y: f32 },
    Flow { x: f32, y: f32, vx: f32, vy: f32 },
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
            color_mid: None,
            hue_var: 0.0,
            opacity: 100.0,
            fade_in: 0.1,
            fade_out: 0.4,
            spin: 0.0,
            spin_var: 0.0,
            additive: true,
            seed: 1,
            max_particles: 4000,
            image: None,
            image_tint: 0.0,
            path: None,
            path_use: PathUse::EmitAlong,
            path_width: 12.0,
            path_travel: 4.0,
            path_loop: true,
            path_ease: crate::keyframe::Easing::Linear,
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
    /// The path placed in the frame, when there is one to use.
    pub(crate) fn path_sampler(&self, pw: f32, ph: f32) -> Option<std::sync::Arc<crate::paths::Sampler>> {
        self.path.as_ref().filter(|p| !p.is_empty()).map(|p| p.sampler(pw, ph))
    }

    /// The emitter's shape as used: born along a path, it is a point there.
    pub(crate) fn emitter_used(&self, path: bool) -> EmitterShape {
        if path && self.path_use == PathUse::EmitAlong { EmitterShape::Point } else { self.emitter }
    }

    /// Lifetime of particle `idx`.
    fn life_of(&self, idx: u32) -> f32 {
        self.lifetime * (1.0 + (rnd(self.seed, idx, 1) * 2.0 - 1.0) * self.lifetime_var).max(0.05)
    }

    /// Where particle `idx` (born at `birth`) comes from, at time `t`.
    pub(crate) fn origin(&self, idx: u32, birth: f32, t: f32, pw: f32, ph: f32, path: Option<&crate::paths::Sampler>) -> Origin {
        let seed = self.seed;
        let Some(path) = path else {
            return Origin::Emit { x: self.x.eval(birth as f64) * pw, y: self.y.eval(birth as f64) * ph };
        };
        // across the path, ± half the width
        let side = (rnd(seed, idx, 11) - 0.5) * self.path_width;
        let across = |p: [f32; 2], d: [f32; 2]| [p[0] - d[1] * side, p[1] + d[0] * side];
        match self.path_use {
            PathUse::EmitAlong => {
                let (p, d) = path.at(rnd(seed, idx, 10));
                let q = across(p, d);
                Origin::Emit { x: q[0], y: q[1] }
            }
            PathUse::Flow => {
                let life = self.life_of(idx);
                let k = ((t - birth) / life).clamp(0.0, 1.0);
                let e = self.path_ease;
                let (p, d) = path.at(e.apply(k));
                let q = across(p, d);
                // speed along the path: its length over the life, times the curve's slope
                let h = 0.01;
                let slope = (e.apply((k + h).min(1.0)) - e.apply((k - h).max(0.0))) / ((k + h).min(1.0) - (k - h).max(0.0));
                let v = path.length() / life * slope;
                Origin::Flow { x: q[0], y: q[1], vx: d[0] * v, vy: d[1] * v }
            }
            PathUse::MoveEmitter => {
                let mut k = birth / self.path_travel.max(0.05);
                if self.path_loop {
                    k = k.fract();
                }
                let (p, _) = path.at(self.path_ease.apply(k.min(1.0)));
                Origin::Emit { x: p[0], y: p[1] }
            }
        }
    }

    /// Simulate all particles alive at clip-local time `t` for a `pw`×`ph` frame.
    pub fn simulate(&self, t: f32, pw: f32, ph: f32) -> Vec<Particle> {
        let mut out = Vec::new();
        if t < 0.0 {
            return out;
        }
        let max_life = self.lifetime * (1.0 + self.lifetime_var.max(0.0));
        let seed = self.seed;
        let path = self.path_sampler(pw, ph);
        let emitter = self.emitter_used(path.is_some());
        let push = |idx: u32, birth: f32, out: &mut Vec<Particle>| {
            let life = self.life_of(idx);
            let age = t - birth;
            if age < 0.0 || age > life {
                return;
            }
            let k = age / life;
            // emission position
            let (ex, ey, flow) = match self.origin(idx, birth, t, pw, ph, path.as_deref()) {
                Origin::Emit { x, y } => (x, y, None),
                Origin::Flow { x, y, vx, vy } => (x, y, Some((vx, vy))),
            };
            let (r1, r2) = (rnd(seed, idx, 2), rnd(seed, idx, 3));
            let (ox, oy) = if flow.is_some() { (0.0, 0.0) } else { match emitter {
                EmitterShape::Point => (0.0, 0.0),
                EmitterShape::Line => ((r1 - 0.5) * self.width * pw, 0.0),
                EmitterShape::Rectangle => ((r1 - 0.5) * self.width * pw, (r2 - 0.5) * self.height * ph),
                EmitterShape::Circle => {
                    let a = r1 * TAU;
                    (a.cos() * self.width * pw * 0.5, a.sin() * self.width * pw * 0.5)
                }
                EmitterShape::TopEdge => (r1 * pw * 1.1 - pw * 0.05 - ex, -ey - 20.0),
                EmitterShape::BottomEdge => (r1 * pw * 1.1 - pw * 0.05 - ex, ph - ey + 20.0),
            } };
            let x0 = ex + ox;
            let y0 = ey + oy;
            let (mut x, mut y, vx, vy) = match flow {
                // on the path already: no flight
                Some((vx, vy)) => (x0, y0, vx, vy),
                None => {
                    // velocity
                    let dir = (self.direction + (rnd(seed, idx, 4) - 0.5) * self.spread).to_radians();
                    let spd = self.speed * (1.0 + (rnd(seed, idx, 5) * 2.0 - 1.0) * self.speed_var).max(0.0);
                    let (vx0, vy0) = (dir.cos() * spd, dir.sin() * spd);
                    // drag: v(t) = v0 e^{-dt}; x(t) = v0 (1 - e^{-dt}) / d
                    let d = self.drag.max(0.0);
                    let (fac, vfac) = if d < 1e-4 { (age, 1.0) } else { ((1.0 - (-d * age).exp()) / d, (-d * age).exp()) };
                    (
                        x0 + vx0 * fac + 0.5 * self.wind * age * age,
                        y0 + vy0 * fac + 0.5 * self.gravity * age * age,
                        vx0 * vfac + self.wind * age,
                        vy0 * vfac + self.gravity * age,
                    )
                }
            };
            if self.turbulence > 0.0 {
                let f = self.turbulence_freq.max(0.01);
                x += smooth_noise(age * f, idx.wrapping_mul(3) ^ seed) * self.turbulence * k.min(1.0).sqrt();
                y += smooth_noise(age * f, idx.wrapping_mul(7) ^ seed ^ 0x55) * self.turbulence * k.min(1.0).sqrt();
            }
            let sv = 1.0 + (rnd(seed, idx, 6) * 2.0 - 1.0) * self.size_var;
            let size = (self.size_start + (self.size_end - self.size_start) * k) * sv.max(0.05);
            let rot = (rnd(seed, idx, 7) * 360.0 + age * self.spin * (1.0 + (rnd(seed, idx, 8) * 2.0 - 1.0) * self.spin_var)).to_radians();
            let mut c = [0.0; 4];
            let (a, b, kk) = match self.color_mid {
                Some(m) if k < 0.5 => (self.color_start, m, k * 2.0),
                Some(m) => (m, self.color_end, (k - 0.5) * 2.0),
                None => (self.color_start, self.color_end, k),
            };
            for i in 0..4 {
                c[i] = a[i] + (b[i] - a[i]) * kk;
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
                // (0 × ∞ is NaN: a one-off burst happens at 0)
                let bt = if n == 0 { 0.0 } else { n as f32 * every };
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
        let sprite = if self.shape == ParticleShape::Image { self.image.as_deref().and_then(sprite) } else { None };
        for p in self.simulate(t, pw, ph) {
            match &sprite {
                Some(sp) => draw_sprite(&mut img, &p, sp, scale, self.additive, self.image_tint.clamp(0.0, 1.0)),
                // no picture chosen (or it can't be read): soft dots
                None if self.shape == ParticleShape::Image => draw(&mut img, &p, ParticleShape::Circle, scale, self.additive),
                None => draw(&mut img, &p, self.shape, scale, self.additive),
            }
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
        ParticleShape::Spark | ParticleShape::Image | ParticleShape::Flame => (x * x + y * y).sqrt() - 1.0,
        ParticleShape::Leaf => {
            // pointed oval: intersection of two offset circles
            let d1 = (x * x + (y - 0.75).powi(2)).sqrt() - 1.25;
            let d2 = (x * x + (y + 0.75).powi(2)).sqrt() - 1.25;
            d1.max(d2) / 0.8
        }
    }
}

/// A particle picture with pre-shrunk copies (each half the previous size)
/// so tiny particles stay smooth.
pub struct Sprite {
    levels: Vec<Img>,
}

/// Largest side of the loaded picture.
const SPRITE_MAX: usize = 512;

fn load_picture(path: &std::path::Path) -> Option<Img> {
    let img = if crate::assets::is_svg(path) {
        crate::assets::load_svg_image(path, SPRITE_MAX as u32)?
    } else {
        let mut dec = crate::media::VideoDecoder::open(path, true).ok()?;
        (*dec.frame_at(0.0, 1)?).clone()
    };
    let k = (SPRITE_MAX as f32 / img.w.max(img.h) as f32).min(1.0);
    Some(if k < 1.0 { img.resized(((img.w as f32 * k) as usize).max(1), ((img.h as f32 * k) as usize).max(1)) } else { img })
}

impl Sprite {
    /// The picture and its shrunk copies, biggest first.
    pub fn levels(&self) -> &[Img] {
        &self.levels
    }

    /// The smallest copy whose long side is at least `long` px.
    pub fn level_for(&self, long: f32) -> &Img {
        self.levels.iter().rev().find(|l| l.w.max(l.h) as f32 >= long).unwrap_or(&self.levels[0])
    }
}

/// Cached sprite for a picture file (reloaded when the file changes).
pub fn sprite(path: &std::path::Path) -> Option<std::sync::Arc<Sprite>> {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, OnceLock};
    type Cache = HashMap<std::path::PathBuf, (Option<std::time::SystemTime>, Option<Arc<Sprite>>)>;
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    let stamp = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let cache = CACHE.get_or_init(Default::default);
    if let Some((st, sp)) = cache.lock().ok()?.get(path)
        && *st == stamp
    {
        return sp.clone();
    }
    let sp = load_picture(path).map(|base| {
        let mut levels = vec![base];
        while let Some(l) = levels.last().filter(|l| l.w.max(l.h) > 4) {
            let next = l.resized((l.w / 2).max(1), (l.h / 2).max(1));
            levels.push(next);
        }
        Arc::new(Sprite { levels })
    });
    cache.lock().ok()?.insert(path.to_path_buf(), (stamp, sp.clone()));
    sp
}

/// Draw a picture particle: `p.size` is its long side, rotated by `p.rot`.
fn draw_sprite(img: &mut Img, p: &Particle, sp: &Sprite, scale: f32, additive: bool, tint: f32) {
    let long = (p.size * scale).max(0.5);
    // the smallest copy that is still at least as big as the particle
    let lvl = sp.levels.iter().rev().find(|l| l.w.max(l.h) as f32 >= long).unwrap_or(&sp.levels[0]);
    let k = long / lvl.w.max(lvl.h) as f32; // output px per sprite px
    let (hw, hh) = (lvl.w as f32 * k * 0.5, lvl.h as f32 * k * 0.5);
    let (cx, cy) = (p.x * scale, p.y * scale);
    let (c, s) = (p.rot.cos(), p.rot.sin());
    let ext = (hw * hw + hh * hh).sqrt() + 1.0;
    let x0 = ((cx - ext).floor() as isize).max(0);
    let x1 = ((cx + ext).ceil() as isize).min(img.w as isize);
    let y0 = ((cy - ext).floor() as isize).max(0);
    let y1 = ((cy + ext).ceil() as isize).min(img.h as isize);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let col = p.color;
    for yy in y0..y1 {
        for xx in x0..x1 {
            let dx = xx as f32 + 0.5 - cx;
            let dy = yy as f32 + 0.5 - cy;
            // rotate back into the picture
            let lx = dx * c + dy * s;
            let ly = -dx * s + dy * c;
            if lx.abs() > hw + 0.5 || ly.abs() > hh + 0.5 {
                continue;
            }
            let sx = (lx + hw) / k;
            let sy = (ly + hh) / k;
            let t = lvl.sample(sx, sy); // premultiplied, transparent outside
            let a = t[3] * col[3];
            if a <= 0.001 {
                continue;
            }
            let mut rgb = [0.0f32; 3];
            for i in 0..3 {
                rgb[i] = (t[i] * (1.0 - tint) + t[3] * col[i] * tint) * col[3];
            }
            let px = &mut img.px[yy as usize * img.w + xx as usize];
            if additive {
                for i in 0..3 {
                    px[i] = (px[i] + rgb[i]).min(1.0);
                }
                px[3] = (px[3] + a).min(1.0);
            } else {
                for i in 0..3 {
                    px[i] = rgb[i] + px[i] * (1.0 - a);
                }
                px[3] = a + px[3] * (1.0 - a);
            }
        }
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
    } else if shape == ParticleShape::Flame {
        // flames lean with their motion and stretch a little with speed
        let v = (p.vx * p.vx + p.vy * p.vy).sqrt().max(1e-3);
        (p.vx / v, p.vy / v, (1.3 + v * 0.003).min(2.4))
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
    let soft = matches!(shape, ParticleShape::Glow | ParticleShape::Smoke | ParticleShape::Spark | ParticleShape::Flame);
    for yy in y0..y1 {
        for xx in x0..x1 {
            let dx = xx as f32 + 0.5 - cx;
            let dy = yy as f32 + 0.5 - cy;
            // rotate into particle space
            let lx = (dx * ux + dy * uy) / (r * stretch);
            let ly = (-dx * uy + dy * ux) / r;
            let d = sdf(shape, lx, ly);
            let a = if shape == ParticleShape::Flame {
                // teardrop: round at the back, narrowing towards the tip (lx > 0)
                let taper = 1.0 - 0.55 * lx.clamp(0.0, 1.0);
                let q = (1.0 - (lx * lx + (ly / taper.max(0.2)).powi(2)).sqrt()).clamp(0.0, 1.0);
                q.powf(1.5)
            } else if soft {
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
                rate: 24.0,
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
        ("Fire", fire(&d)),
        (
            "Torch Flame",
            ParticleSystem { emitter: EmitterShape::Point, y: Anim::new(0.62), width: 0.0, rate: 220.0, speed: 220.0, spread: 12.0, size_start: 90.0, size_end: 10.0, turbulence: 16.0, ..fire(&d) },
        ),
        (
            "Wall of Fire",
            ParticleSystem { emitter: EmitterShape::BottomEdge, y: Anim::new(1.0), rate: 900.0, max_particles: 6000, lifetime: 1.3, speed: 300.0, size_start: 90.0, size_end: 20.0, color_start: [1.0, 0.92, 0.62, 0.8], color_mid: Some([1.0, 0.45, 0.06, 0.7]), ..fire(&d) },
        ),
        (
            "Campfire Sparks",
            ParticleSystem {
                emitter: EmitterShape::Line,
                y: Anim::new(0.85),
                width: 0.12,
                rate: 55.0,
                lifetime: 2.2,
                lifetime_var: 0.5,
                speed: 280.0,
                speed_var: 0.5,
                spread: 30.0,
                gravity: -60.0,
                drag: 0.6,
                turbulence: 45.0,
                turbulence_freq: 1.6,
                shape: ParticleShape::Spark,
                size_start: 7.0,
                size_end: 2.5,
                color_start: [1.0, 0.85, 0.4, 1.0],
                color_end: [1.0, 0.25, 0.05, 1.0],
                fade_out: 0.6,
                ..d.clone()
            },
        ),
        (
            "Explosion",
            ParticleSystem {
                y: Anim::new(0.5),
                rate: 0.0,
                burst: 500,
                burst_every: 0.0,
                lifetime: 1.4,
                lifetime_var: 0.5,
                speed: 900.0,
                speed_var: 0.7,
                spread: 360.0,
                gravity: -40.0,
                drag: 3.2,
                turbulence: 30.0,
                turbulence_freq: 1.5,
                shape: ParticleShape::Flame,
                size_start: 70.0,
                size_end: 150.0,
                size_var: 0.5,
                color_start: [1.0, 0.95, 0.75, 1.0],
                color_mid: Some([1.0, 0.45, 0.08, 0.85]),
                color_end: [0.15, 0.12, 0.1, 0.0],
                fade_in: 0.0,
                fade_out: 0.6,
                ..d.clone()
            },
        ),
        (
            "Fireflies",
            ParticleSystem {
                emitter: EmitterShape::Rectangle,
                y: Anim::new(0.55),
                width: 1.0,
                height: 0.8,
                rate: 14.0,
                lifetime: 5.0,
                lifetime_var: 0.4,
                speed: 15.0,
                spread: 360.0,
                gravity: -4.0,
                drag: 0.2,
                turbulence: 60.0,
                turbulence_freq: 0.35,
                shape: ParticleShape::Glow,
                size_start: 30.0,
                size_end: 22.0,
                color_start: [0.85, 1.0, 0.35, 1.0],
                color_end: [0.6, 1.0, 0.2, 1.0],
                fade_in: 0.3,
                fade_out: 0.3,
                ..d.clone()
            },
        ),
        (
            "Falling Leaves",
            ParticleSystem {
                emitter: EmitterShape::TopEdge,
                rate: 7.0,
                lifetime: 9.0,
                speed: 110.0,
                direction: 90.0,
                spread: 40.0,
                gravity: 18.0,
                wind: 10.0,
                drag: 0.4,
                turbulence: 90.0,
                turbulence_freq: 0.4,
                shape: ParticleShape::Leaf,
                size_start: 34.0,
                size_end: 34.0,
                size_var: 0.35,
                color_start: [0.85, 0.42, 0.1, 1.0],
                color_end: [0.65, 0.2, 0.06, 1.0],
                hue_var: 0.08,
                fade_in: 0.02,
                fade_out: 0.05,
                spin: 70.0,
                spin_var: 1.0,
                additive: false,
                ..d.clone()
            },
        ),
        (
            "Cherry Blossoms",
            ParticleSystem {
                emitter: EmitterShape::TopEdge,
                rate: 22.0,
                lifetime: 8.0,
                speed: 100.0,
                direction: 100.0,
                spread: 40.0,
                gravity: 12.0,
                wind: 22.0,
                drag: 0.3,
                turbulence: 50.0,
                turbulence_freq: 0.6,
                shape: ParticleShape::Leaf,
                size_start: 16.0,
                size_end: 14.0,
                size_var: 0.4,
                color_start: [1.0, 0.78, 0.86, 1.0],
                color_end: [1.0, 0.68, 0.8, 1.0],
                fade_in: 0.02,
                fade_out: 0.1,
                spin: 120.0,
                spin_var: 1.0,
                additive: false,
                ..d.clone()
            },
        ),
        (
            "Warp Speed",
            ParticleSystem {
                y: Anim::new(0.5),
                rate: 260.0,
                lifetime: 1.2,
                lifetime_var: 0.3,
                speed: 950.0,
                speed_var: 0.75,
                spread: 360.0,
                gravity: 0.0,
                drag: 0.0,
                turbulence: 0.0,
                shape: ParticleShape::Spark,
                size_start: 4.0,
                size_end: 12.0,
                color_start: [0.75, 0.85, 1.0, 1.0],
                color_end: [1.0, 1.0, 1.0, 1.0],
                fade_in: 0.6,
                fade_out: 0.05,
                ..d.clone()
            },
        ),
        (
            "Gold Glitter Rain",
            ParticleSystem {
                emitter: EmitterShape::TopEdge,
                rate: 120.0,
                lifetime: 4.0,
                speed: 120.0,
                direction: 90.0,
                spread: 12.0,
                gravity: 80.0,
                drag: 0.2,
                turbulence: 12.0,
                shape: ParticleShape::Star,
                size_start: 10.0,
                size_end: 6.0,
                size_var: 0.5,
                color_start: [1.0, 0.88, 0.45, 1.0],
                color_end: [1.0, 0.7, 0.2, 1.0],
                hue_var: 0.04,
                spin: 200.0,
                spin_var: 1.0,
                fade_out: 0.3,
                ..d.clone()
            },
        ),
        (
            "Party Balloons",
            ParticleSystem {
                emitter: EmitterShape::BottomEdge,
                rate: 3.0,
                lifetime: 7.0,
                speed: 60.0,
                direction: -90.0,
                spread: 10.0,
                gravity: -40.0,
                drag: 0.5,
                turbulence: 40.0,
                turbulence_freq: 0.4,
                shape: ParticleShape::Circle,
                size_start: 90.0,
                size_end: 90.0,
                size_var: 0.25,
                color_start: [1.0, 0.25, 0.35, 0.95],
                color_end: [1.0, 0.25, 0.35, 0.95],
                hue_var: 1.0,
                fade_in: 0.0,
                fade_out: 0.05,
                additive: false,
                ..d.clone()
            },
        ),
        (
            "Blizzard",
            ParticleSystem {
                emitter: EmitterShape::TopEdge,
                rate: 500.0,
                lifetime: 3.0,
                speed: 300.0,
                direction: 120.0,
                spread: 25.0,
                gravity: 60.0,
                wind: -160.0,
                drag: 0.1,
                turbulence: 60.0,
                turbulence_freq: 1.2,
                shape: ParticleShape::Circle,
                size_start: 5.0,
                size_end: 4.0,
                size_var: 0.6,
                color_start: [1.0, 1.0, 1.0, 0.9],
                color_end: [0.9, 0.95, 1.0, 0.7],
                fade_out: 0.2,
                additive: false,
                ..d.clone()
            },
        ),
    ]
}

/// A fire: flames rise (negative gravity = hot air), shrink and cool from
/// white-yellow through orange to dark red.
fn fire(d: &ParticleSystem) -> ParticleSystem {
    ParticleSystem {
        emitter: EmitterShape::Line,
        y: Anim::new(0.82),
        width: 0.16,
        rate: 300.0,
        max_particles: 5000,
        lifetime: 1.3,
        lifetime_var: 0.4,
        speed: 260.0,
        speed_var: 0.4,
        direction: -90.0,
        spread: 16.0,
        gravity: -220.0,
        drag: 0.9,
        turbulence: 22.0,
        turbulence_freq: 2.4,
        shape: ParticleShape::Flame,
        size_start: 80.0,
        size_end: 14.0,
        size_var: 0.45,
        color_start: [1.0, 0.85, 0.5, 0.45],
        color_mid: Some([1.0, 0.4, 0.05, 0.5]),
        color_end: [0.55, 0.04, 0.01, 0.0],
        hue_var: 0.0,
        fade_in: 0.08,
        fade_out: 0.45,
        spin: 0.0,
        additive: true,
        ..d.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn particles_follow_their_path() {
        use crate::paths::{PathPreset, PathSpec};
        let (pw, ph) = (1920.0, 1080.0);
        let spec = PathPreset::Wave.spec();
        let line = spec.sampler(pw, ph);
        // the distance from a point to the path
        let off = |x: f32, y: f32| (0..=2000).map(|i| line.at(i as f32 / 2000.0).0).map(|q| ((q[0] - x).powi(2) + (q[1] - y).powi(2)).sqrt()).fold(f32::MAX, f32::min);
        let base = ParticleSystem { path: Some(spec.clone()), path_width: 10.0, turbulence: 0.0, rate: 200.0, lifetime: 2.0, lifetime_var: 0.0, ..Default::default() };
        // flowing: every particle is on the path (within half its width)
        let flow = ParticleSystem { path_use: PathUse::Flow, ..base.clone() };
        let ps = flow.simulate(1.5, pw, ph);
        assert!(ps.len() > 100);
        for p in &ps {
            assert!(off(p.x, p.y) <= 5.5, "{} px off", off(p.x, p.y));
        }
        // and goes along it: older particles are further along (the wave runs left to right)
        let young = flow.simulate(0.2, pw, ph).iter().map(|p| p.x).fold(f32::MIN, f32::max);
        let old = flow.simulate(1.8, pw, ph).iter().map(|p| p.x).fold(f32::MIN, f32::max);
        assert!(old > young + 500.0, "{young} → {old}");
        // born along it: just born, they're on the path, spread over its length
        let along = ParticleSystem { path_use: PathUse::EmitAlong, speed: 0.0, gravity: 0.0, ..base.clone() };
        let ps = along.simulate(1.0, pw, ph);
        for p in &ps {
            assert!(off(p.x, p.y) <= 5.5);
        }
        let (lo, hi) = ps.iter().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p.x), b.max(p.x)));
        assert!(hi - lo > pw * 0.7, "{lo}..{hi}");
        // the emitter travels it: the newest particle is where the emitter is now
        let mover = ParticleSystem { path_use: PathUse::MoveEmitter, path_travel: 4.0, path_loop: false, speed: 0.0, gravity: 0.0, emitter: EmitterShape::Point, ..base.clone() };
        let at = line.at(2.0 / 4.0).0;
        let ps = mover.simulate(2.0, pw, ph);
        let newest = ps.last().unwrap();
        assert!(((newest.x - at[0]).powi(2) + (newest.y - at[1]).powi(2)).sqrt() < 12.0);
        // no path: unchanged
        let plain = ParticleSystem { path: None, ..flow.clone() };
        assert_eq!(plain.simulate(1.0, pw, ph).len(), ParticleSystem { path: None, ..base.clone() }.simulate(1.0, pw, ph).len());
        let _ = PathSpec::default();
    }

    #[test]
    fn path_speed_curve_moves_the_emitter() {
        use crate::keyframe::Easing;
        use crate::paths::PathPreset;
        let (pw, ph) = (1920.0, 1080.0);
        let spec = PathPreset::Wave.spec();
        let line = spec.sampler(pw, ph);
        let base = ParticleSystem { path: Some(spec), path_use: PathUse::MoveEmitter, path_travel: 4.0, path_loop: false, speed: 0.0, gravity: 0.0, turbulence: 0.0, rate: 200.0, lifetime: 2.0, lifetime_var: 0.0, emitter: EmitterShape::Point, ..Default::default() };
        for (e, k) in [(Easing::Linear, 0.25), (Easing::EaseIn, Easing::EaseIn.apply(0.25))] {
            let ps = ParticleSystem { path_ease: e, ..base.clone() }.simulate(1.0, pw, ph);
            let newest = ps.last().unwrap();
            let at = line.at(k).0;
            assert!(((newest.x - at[0]).powi(2) + (newest.y - at[1]).powi(2)).sqrt() < 12.0, "{e:?}");
        }
    }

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

    #[test]
    fn picture_particles() {
        let dir = std::env::temp_dir().join(format!("ms-psprite-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let svg = dir.join("leaf.svg");
        std::fs::write(&svg, r##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="32"><rect width="64" height="32" fill="#ff0000"/></svg>"##).unwrap();
        let sp = sprite(&svg).expect("svg sprite");
        // vectors are drawn at the full sprite size, keeping the 2:1 shape
        assert_eq!((sp.levels[0].w, sp.levels[0].h), (SPRITE_MAX, SPRITE_MAX / 2));
        assert!(sp.levels.last().unwrap().w <= 4 + 4);
        let mut ps = ParticleSystem {
            shape: ParticleShape::Image,
            image: Some(svg.clone()),
            rate: 0.0,
            burst: 1,
            speed: 0.0,
            gravity: 0.0,
            turbulence: 0.0,
            size_var: 0.0,
            size_start: 40.0,
            size_end: 40.0,
            spin: 0.0,
            fade_in: 0.0,
            fade_out: 0.0,
            additive: false,
            x: Anim::new(0.5),
            y: Anim::new(0.5),
            color_start: [0.0, 0.0, 1.0, 1.0],
            color_end: [0.0, 0.0, 1.0, 1.0],
            ..Default::default()
        };
        let centre = |ps: &ParticleSystem| {
            // rotation is random: look at the middle of the particle
            let img = ps.render(0.1, 100, 100, 1.0, 100.0, 100.0);
            img.px[50 * 100 + 50]
        };
        let own = centre(&ps);
        assert!(own[0] > 0.9 && own[2] < 0.1, "own colours {own:?}");
        ps.image_tint = 1.0;
        let tinted = centre(&ps);
        assert!(tinted[2] > 0.9 && tinted[0] < 0.1, "tinted {tinted:?}");
        assert_eq!(ps.simulate(0.1, 100.0, 100.0).len(), 1, "one-off burst emits once");
        // missing picture: falls back to dots rather than nothing
        ps.image = Some(dir.join("missing.png"));
        assert!(centre(&ps)[3] > 0.5);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `FX_OUT=dir cargo test particle_gallery -- --ignored`
    #[test]
    #[ignore]
    fn particle_gallery() {
        let Ok(out) = std::env::var("FX_OUT") else { return };
        for (name, ps) in presets().into_iter().skip(10) {
            let t = if name == "Explosion" { 0.35 } else { 3.0 };
            let im = ps.render(t, 640, 360, 640.0 / 1920.0, 1920.0, 1080.0);
            let mut bg = Img::filled(640, 360, [0.04, 0.05, 0.08, 1.0]);
            crate::img::composite(&mut bg, &im, crate::img::BlendMode::Normal, 1.0);
            std::fs::write(format!("{out}/p_{}.rgba", name.replace(' ', "_")), bg.to_rgba8()).unwrap();
        }
    }
}
