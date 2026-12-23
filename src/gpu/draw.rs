//! Pictures the GPU draws itself in GPU mode, straight into a layer's
//! source texture: colours, gradients and shapes (as `render::gradient` and
//! `render::shape`), particles (as `ParticleSystem::simulate` + `render`:
//! simulated and drawn on the GPU; the CPU only lists which particles may be
//! alive, with the emitter's position at their birth) and titles
//! (`draw_title.rs`) and motion graphics (`draw_motion.rs`).

use super::flow::{Builder, Job, NO, Prog, job};
use crate::particles::{ParticleShape, ParticleSystem, Sprite};
use eframe::egui_wgpu::wgpu;
use std::sync::Arc;

/// A picture to draw on the GPU, `w` × `h`.
pub struct Generated {
    pub w: usize,
    pub h: usize,
    pub what: Gen,
}

impl std::fmt::Debug for Generated {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Generated({}x{})", self.w, self.h)
    }
}

pub enum Gen {
    /// A plain colour (straight alpha).
    Fill([f32; 4]),
    Gradient { a: [f32; 4], b: [f32; 4], angle: f32, radial: bool },
    Shape { ellipse: bool, fill: [f32; 4], stroke: [f32; 4], stroke_width: f32, corner: f32 },
    Particles(Box<Particles>),
    Title(Box<super::draw_title::TitleDraw>),
    Motion(Box<super::draw_motion::MotionDraw>),
}

/// One frame of a particle system: simulated and drawn on the GPU.
pub struct Particles {
    pub system: ParticleSystem,
    /// Clip-local time.
    pub t: f32,
    /// Project size (the simulation's pixels).
    pub pw: f32,
    pub ph: f32,
    /// Output pixels per project pixel.
    pub scale: f32,
    /// The picture of `ParticleShape::Image` (none: soft dots).
    pub sprite: Option<Arc<Sprite>>,
}

const TILE: usize = 16;

/// Floats per candidate particle.
const CAND: usize = 6;

/// The particles that may be alive at `t`, as `simulate` goes through them
/// (bursts, then the continuous emission): index, birth time, where the
/// emitter was then (it can be keyframed, or travel along a path) and, for
/// particles flowing along a path, where they are and how they move (`origin`).
fn candidates(ps: &ParticleSystem, t: f32, pw: f32, ph: f32) -> Vec<f32> {
    let mut out = Vec::new();
    if t < 0.0 {
        return out;
    }
    let max_life = ps.lifetime * (1.0 + ps.lifetime_var.max(0.0));
    let path = ps.path_sampler(pw, ph);
    let mut push = |idx: u32, birth: f32| {
        let o = match ps.origin(idx, birth, t, pw, ph, path.as_deref()) {
            crate::particles::Origin::Emit { x, y } => [x, y, 0.0, 0.0],
            crate::particles::Origin::Flow { x, y, vx, vy } => [x, y, vx, vy],
        };
        out.extend_from_slice(&[idx as f32, birth, o[0], o[1], o[2], o[3]]);
    };
    if ps.burst > 0 {
        let every = if ps.burst_every > 0.05 { ps.burst_every } else { f32::INFINITY };
        let mut n = 0u32;
        loop {
            let bt = if n == 0 { 0.0 } else { n as f32 * every };
            if !bt.is_finite() && n > 0 || bt > t || n > 200 {
                break;
            }
            if t - bt <= max_life {
                for j in 0..ps.burst {
                    push(1_000_000 + n * 10_000 + j, bt);
                }
            }
            n += 1;
            if !every.is_finite() {
                break;
            }
        }
    }
    if ps.rate > 0.0 {
        let first = (((t - max_life) * ps.rate).floor().max(0.0)) as u32;
        let last = (t * ps.rate).floor() as u32;
        for i in first..=last {
            push(i, i as f32 / ps.rate);
        }
    }
    out
}

/// The system's numbers for `part_sim` (its B buffer).
fn sim_consts(p: &Particles) -> Vec<f32> {
    let s = &p.system;
    let mut c = vec![0f32; 40];
    let head = [p.pw, p.ph, s.width, s.height, s.lifetime, s.lifetime_var, s.speed, s.speed_var, s.direction, s.spread, s.gravity, s.wind, s.drag, s.turbulence, s.turbulence_freq, s.size_start, s.size_end, s.size_var];
    c[..18].copy_from_slice(&head);
    c[18..22].copy_from_slice(&s.color_start);
    c[22..26].copy_from_slice(&s.color_mid.unwrap_or([0.0; 4]));
    c[26..30].copy_from_slice(&s.color_end);
    c[30] = s.hue_var;
    c[31] = s.opacity;
    c[32] = s.fade_in;
    c[33] = s.fade_out;
    c[34] = s.spin;
    c[35] = s.spin_var;
    c[36] = p.scale;
    // sprite levels: size and where each starts in the sprite buffer
    if let Some(sp) = &p.sprite {
        let mut o = 0;
        for l in sp.levels() {
            c.extend_from_slice(&[l.w as f32, l.h as f32, o as f32]);
            o += l.w * l.h;
        }
    }
    c
}

/// The job drawing `g` on `dev` (programs kept in `cache`).
pub(super) fn prepare(dev: &wgpu::Device, queue: &wgpu::Queue, cache: &mut super::flow::Progs, g: &Generated) -> Option<Job> {
    let (w, h) = (g.w, g.h);
    if w == 0 || h == 0 {
        return None;
    }
    let n = w * h;
    let (wu, hu) = (w as u32, h as u32);
    let b = |v: f32| v.to_bits();
    let mut bd = Builder::default();
    let simple = |bd: &mut Builder, kind: &'static str, p: &[u32]| {
        let out = bd.buf(4 * n);
        bd.step(kind, p, [NO; 4], out, n);
        out
    };
    match &g.what {
        Gen::Fill(c) => {
            let out = simple(&mut bd, "gen_fill", &[wu, b(c[0]), b(c[1]), b(c[2]), b(c[3])]);
            Some(job(dev, queue, cache, format!("fill {w}x{h}"), bd, (w, h), None, out, vec![], |_| {}))
        }
        Gen::Gradient { a, b: c2, angle, radial } => {
            let (s, c) = angle.to_radians().sin_cos();
            let p = [wu, hu, b(a[0]), b(a[1]), b(a[2]), b(a[3]), b(c2[0]), b(c2[1]), b(c2[2]), b(c2[3]), b(s), b(c), *radial as u32];
            let out = simple(&mut bd, "gen_gradient", &p);
            Some(job(dev, queue, cache, format!("gradient {w}x{h}"), bd, (w, h), None, out, vec![], |_| {}))
        }
        Gen::Shape { ellipse, fill: f, stroke: s, stroke_width, corner } => {
            let p = [wu, hu, *ellipse as u32, b(f[0]), b(f[1]), b(f[2]), b(f[3]), b(s[0]), b(s[1]), b(s[2]), b(s[3]), b(*stroke_width), b(*corner)];
            let out = simple(&mut bd, "gen_shape", &p);
            Some(job(dev, queue, cache, format!("shape {w}x{h}"), bd, (w, h), None, out, vec![], |_| {}))
        }
        Gen::Particles(ps) => {
            let cands = candidates(&ps.system, ps.t, ps.pw, ps.ph);
            let count = cands.len() / CAND;
            let cap = count.max(64).next_power_of_two();
            let consts = sim_consts(ps);
            let levels = ps.sprite.as_ref().map_or(0, |sp| sp.levels().len());
            let sprite_px: usize = ps.sprite.as_ref().map_or(0, |sp| sp.levels().iter().map(|l| l.w * l.h).sum());
            let (cb, kb, rb, sb) = (bd.buf(cap * CAND), bd.buf(consts.len()), bd.buf(cap * 20), bd.buf(sprite_px * 4));
            let out = bd.buf(4 * n);
            let shape = if ps.system.shape == ParticleShape::Image && ps.sprite.is_none() { ParticleShape::Circle } else { ps.system.shape };
            let on_path = ps.system.path_sampler(ps.pw, ps.ph).is_some();
            let emitter = ps.system.emitter_used(on_path) as u32;
            let flow = on_path && ps.system.path_use == crate::particles::PathUse::Flow;
            let sim = [count as u32, ps.system.seed, emitter, shape as u32, wu, hu, levels as u32, ps.system.color_mid.is_some() as u32, b(ps.t), flow as u32];
            bd.step("part_sim", &sim, [cb, kb, NO, NO], rb, count);
            bd.step("part_scan", &[count as u32, ps.system.max_particles], [NO; 4], rb, 256);
            let tiles = w.div_ceil(TILE) * h.div_ceil(TILE);
            let draw = [wu, hu, w.div_ceil(TILE) as u32, count as u32, ps.system.additive as u32, b(ps.system.image_tint.clamp(0.0, 1.0)), ps.sprite.is_some() as u32];
            bd.step("particles", &draw, [rb, NO, sb, NO], out, tiles * 256);
            let sp = ps.sprite.clone();
            let key = format!("particles {w}x{h} {cap} {} {:?}", consts.len(), sp.as_ref().map(Arc::as_ptr));
            let fresh = move |prog: &Prog| {
                if let Some(sp) = &sp {
                    let mut px: Vec<f32> = Vec::with_capacity(sprite_px * 4);
                    for l in sp.levels() {
                        px.extend_from_slice(bytemuck::cast_slice(&l.px));
                    }
                    queue.write_buffer(&prog.bufs[sb], 0, bytemuck::cast_slice(&px));
                }
            };
            Some(job(dev, queue, cache, key, bd, (w, h), None, out, vec![(cb, cands), (kb, consts)], fresh))
        }
        Gen::Title(t) => super::draw_title::prepare(dev, queue, cache, t, (w, h)),
        Gen::Motion(m) => super::draw_motion::prepare(dev, queue, cache, m, (w, h)),
    }
}
