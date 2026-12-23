//! Weather effects: rain on a window, a steamy shower door, mist and fog.
//! All algorithms are original implementations.
//!
//! Glass: every drop is a tiny lens. Inside a drop we show the scene behind
//! flipped and shrunk (what a real water bead does), with a dark rim and a
//! highlight; around the drops the glass shows a softened view, fogged by
//! condensation. Trickles run down and wipe a clear trail through the fog.
//!
//! Air: fractal value noise, drifting with time. Mist lies low and wispy;
//! fog is denser, thicker with distance (towards the top of the frame), and
//! makes lights glow.

use crate::effects::{EffectCategory, EffectKind, FxCtx, ParamDef};
use crate::img::{Img, gaussian_blur, luma};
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
        WindowRain => "Rain on Window",
        WindowShower => "Shower Glass (Steamy)",
        Mist => "Mist",
        Fog => "Fog",
        _ => "?",
    }
}

pub fn category(_k: EffectKind) -> EffectCategory {
    EffectCategory::Light
}

pub fn params(k: EffectKind) -> &'static [ParamDef] {
    use EffectKind::*;
    match k {
        WindowRain => pd!(
            p("Drops %", 0.0, 100.0, 60.0),
            px("Drop Size", 3.0, 80.0, 22.0),
            p("Trickles %", 0.0, 100.0, 40.0),
            p("Speed", 0.0, 4.0, 1.0),
            px("Glass Blur", 0.0, 40.0, 8.0),
            p("Condensation %", 0.0, 100.0, 15.0),
        ),
        WindowShower => pd!(
            p("Drops %", 0.0, 100.0, 80.0),
            px("Drop Size", 2.0, 60.0, 9.0),
            p("Streams %", 0.0, 100.0, 70.0),
            p("Speed", 0.0, 4.0, 1.6),
            px("Glass Blur", 0.0, 60.0, 18.0),
            p("Steam %", 0.0, 100.0, 60.0),
            p("Water Sheet %", 0.0, 100.0, 40.0),
        ),
        Mist => pd!(
            p("Density %", 0.0, 100.0, 70.0),
            p("Height %", 5.0, 100.0, 50.0),
            px("Wisp Size", 20.0, 800.0, 260.0),
            p("Drift", -5.0, 5.0, 0.6),
            p("Softness %", 0.0, 100.0, 40.0),
        ),
        Fog => pd!(
            p("Density %", 0.0, 100.0, 55.0),
            p("Depth %", 0.0, 100.0, 60.0),
            p("Patches %", 0.0, 100.0, 35.0),
            px("Patch Size", 20.0, 1000.0, 380.0),
            p("Drift", -5.0, 5.0, 0.3),
            p("Glow %", 0.0, 100.0, 40.0),
        ),
        _ => pd!(),
    }
}

pub fn color_param(k: EffectKind) -> Option<(&'static str, [f32; 4])> {
    use EffectKind::*;
    match k {
        WindowRain => Some(("Condensation Color", [0.85, 0.88, 0.9, 1.0])),
        WindowShower => Some(("Steam Color", [0.92, 0.94, 0.95, 1.0])),
        Mist => Some(("Mist Color", [0.86, 0.89, 0.92, 1.0])),
        Fog => Some(("Fog Color", [0.78, 0.81, 0.84, 1.0])),
        _ => None,
    }
}

pub fn description(k: EffectKind) -> &'static str {
    use EffectKind::*;
    match k {
        WindowRain => "Looking through a rainy window: water beads that act as little lenses, drops that form and dry, and trickles running down that leave clear trails.",
        WindowShower => "A steamy shower door: fogged glass, lots of small beads, streams of water wiping clear lines through the steam, and a rippling sheet of water.",
        Mist => "Light mist drifting low over the ground in soft wisps.",
        Fog => "Dense fog: a haze that thickens with distance (towards the top of the frame), drifting patches and a soft glow around lights.",
        _ => "",
    }
}

pub fn apply(k: EffectKind, v: &[f32], col: [f32; 4], _col2: [f32; 4], img: &mut Img, cx: &FxCtx) {
    use EffectKind::*;
    if img.w < 2 || img.h < 2 {
        return;
    }
    let t = cx.time as f32;
    match k {
        WindowRain => glass(
            img,
            &Glass { drops: v[0] / 100.0, size: v[1], trickles: v[2] / 100.0, speed: v[3], blur: v[4], fog: v[5] / 100.0, sheet: 0.0, shower: false },
            col,
            t,
        ),
        WindowShower => glass(
            img,
            &Glass { drops: v[0] / 100.0, size: v[1], trickles: v[2] / 100.0, speed: v[3], blur: v[4], fog: v[5] / 100.0, sheet: v[6] / 100.0, shower: true },
            col,
            t,
        ),
        Mist => mist(img, v[0] / 100.0, v[1] / 100.0, v[2], v[3], v[4] / 100.0, col, t, cx.scale),
        Fog => fog(img, v[0] / 100.0, v[1] / 100.0, v[2] / 100.0, v[3], v[4], v[5] / 100.0, col, t, cx.scale),
        _ => {}
    }
}

// ------------------------------------------------------------------ noise

#[inline]
fn hash(a: i32, b: i32, c: i32) -> f32 {
    let mut h = (a as u32).wrapping_mul(0x8da6_b343) ^ (b as u32).wrapping_mul(0xd816_3841) ^ (c as u32).wrapping_mul(0xcb1a_b31f);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297a_2d39);
    h ^= h >> 15;
    (h >> 8) as f32 / (1u32 << 24) as f32
}

#[inline]
fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    smooth(((x - a) / (b - a)).clamp(0.0, 1.0))
}

/// Value noise in 0..1.
fn vnoise(x: f32, y: f32, seed: i32) -> f32 {
    let (x0, y0) = (x.floor(), y.floor());
    let (tx, ty) = (smooth(x - x0), smooth(y - y0));
    let (xi, yi) = (x0 as i32, y0 as i32);
    let a = hash(xi, yi, seed);
    let b = hash(xi + 1, yi, seed);
    let c = hash(xi, yi + 1, seed);
    let d = hash(xi + 1, yi + 1, seed);
    let top = a + (b - a) * tx;
    let bot = c + (d - c) * tx;
    top + (bot - top) * ty
}

/// Fractal noise (4 octaves) in 0..1.
fn fbm(x: f32, y: f32, seed: i32) -> f32 {
    let (mut sum, mut amp, mut f, mut norm) = (0.0, 0.5, 1.0, 0.0);
    for o in 0..4 {
        sum += vnoise(x * f, y * f, seed + o * 31) * amp;
        norm += amp;
        amp *= 0.5;
        f *= 2.03;
    }
    sum / norm
}

/// A smooth field evaluated on a coarse grid (every `step` pixels) and read
/// back bilinearly: mist and fog don't need per-pixel noise.
struct Field {
    w: usize,
    h: usize,
    step: f32,
    v: Vec<f32>,
}

impl Field {
    fn new(w: usize, h: usize, step: usize, f: impl Fn(f32, f32) -> f32 + Sync) -> Field {
        let (fw, fh) = (w / step + 2, h / step + 2);
        let v: Vec<f32> = (0..fw * fh).into_par_iter().map(|i| f(((i % fw) * step) as f32, ((i / fw) * step) as f32)).collect();
        Field { w: fw, h: fh, step: step as f32, v }
    }
    #[inline]
    fn at(&self, x: f32, y: f32) -> f32 {
        let (fx, fy) = (x / self.step, y / self.step);
        let (x0, y0) = ((fx.floor() as usize).min(self.w - 2), (fy.floor() as usize).min(self.h - 2));
        let (tx, ty) = ((fx - x0 as f32).clamp(0.0, 1.0), (fy - y0 as f32).clamp(0.0, 1.0));
        let i = y0 * self.w + x0;
        let top = self.v[i] + (self.v[i + 1] - self.v[i]) * tx;
        let bot = self.v[i + self.w] + (self.v[i + self.w + 1] - self.v[i + self.w]) * tx;
        top + (bot - top) * ty
    }
}

/// Mix a premultiplied pixel towards a (straight) colour, keeping its alpha.
#[inline]
fn tint(p: &mut [f32; 4], col: [f32; 4], a: f32) {
    let a = a * col[3];
    for c in 0..3 {
        p[c] = p[c] * (1.0 - a) + col[c] * p[3] * a;
    }
}

// ------------------------------------------------------------------ glass

struct Glass {
    drops: f32,
    size: f32,
    trickles: f32,
    speed: f32,
    blur: f32,
    fog: f32,
    sheet: f32,
    shower: bool,
}

/// A drop under a pixel: centre, radii, and the pixel's offset inside it (-1..1).
#[derive(Clone, Copy)]
struct Hit {
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    dx: f32,
    dy: f32,
    /// 0 at the rim, 1 at the centre.
    depth: f32,
    alpha: f32,
    /// Bead lens strength (flip + shrink); a thin stream barely bends the view.
    lens: f32,
    /// How dark the rim gets.
    rim: f32,
}

fn sample_clamped(img: &Img, x: f32, y: f32) -> [f32; 4] {
    img.sample(x.clamp(0.5, img.w as f32 - 0.5), y.clamp(0.5, img.h as f32 - 0.5))
}

fn glass(img: &mut Img, g: &Glass, fog_col: [f32; 4], t: f32) {
    let (w, h) = (img.w, img.h);
    let hf = h as f32;
    let sharp = img.clone();
    let mut back = img.clone();
    if g.blur > 0.3 {
        gaussian_blur(&mut back, g.blur * 0.5, g.blur * 0.5);
    }
    let size = g.size.max(1.5);
    let cell = size * if g.shower { 2.2 } else { 2.8 };
    let col_w = size * if g.shower { 2.0 } else { 3.6 };
    let density = g.drops * if g.shower { 0.95 } else { 0.9 };
    let speed = g.speed;

    // what lies under a pixel (the drop nearest to its centre wins)
    let probe = |xf: f32, yf: f32| -> (Option<Hit>, f32) {
        let mut best: Option<Hit> = None;
        let mut clear = 0.0f32;
        let mut consider = |hit: Hit| {
            if best.map(|b| hit.depth > b.depth).unwrap_or(true) {
                best = Some(hit);
            }
        };
        let ellipse = |cx: f32, cy: f32, rx: f32, ry: f32, alpha: f32| -> Option<Hit> {
            let (dx, dy) = ((xf - cx) / rx, (yf - cy) / ry);
            let d2 = dx * dx + dy * dy;
            if d2 >= 1.0 {
                return None;
            }
            Some(Hit { cx, cy, rx, ry, dx, dy, depth: 1.0 - d2.sqrt(), alpha, lens: 2.6, rim: 0.6 })
        };
        // beads: one per cell (if any), each living a few seconds
        let (gx, gy) = ((xf / cell).floor() as i32, (yf / cell).floor() as i32);
        for cy in gy - 1..=gy + 1 {
            for cxi in gx - 1..=gx + 1 {
                if hash(cxi, cy, 1) > density {
                    continue;
                }
                let life = if g.shower { 3.0 } else { 6.0 } + 6.0 * hash(cxi, cy, 2);
                let tt = t * (0.25 + 0.75 * speed.min(2.0)) / life + hash(cxi, cy, 3);
                let (generation, age) = (tt.floor() as i32, tt.fract());
                let k = hash(cxi, cy, generation.wrapping_mul(7) + 4);
                let r = size * (0.22 + 0.78 * k * k);
                let bx = (cxi as f32 + 0.15 + 0.7 * hash(cxi, cy, generation.wrapping_mul(7) + 5)) * cell;
                let by = (cy as f32 + 0.15 + 0.7 * hash(cxi, cy, generation.wrapping_mul(7) + 6)) * cell;
                // forms quickly, dries at the end of its life
                let a = (age * 10.0).min(1.0) * ((1.0 - age) * 6.0).min(1.0);
                if a <= 0.0 {
                    continue;
                }
                let r = r * (0.55 + 0.45 * a);
                if let Some(hit) = ellipse(bx, by + r * 0.06, r, r * 1.08, a) {
                    consider(hit);
                }
            }
        }
        // trickles: a drop running down, with a trail behind it
        if g.trickles > 0.0 && speed > 0.0 {
            let tc = (xf / col_w).floor() as i32;
            for c in tc - 1..=tc + 1 {
                if hash(c, 0, 11) > g.trickles * if g.shower { 0.9 } else { 0.5 } {
                    continue;
                }
                let v = (0.12 + 0.4 * hash(c, 0, 12)) * speed * if g.shower { 1.8 } else { 1.0 };
                let run = hash(c, 0, 13) + t * v * 0.35;
                let (cycle, f) = (run.floor() as i32, run.fract());
                // stop-and-go descent, like real trickles
                let f = f + 0.03 * (f * 40.0 + c as f32).sin();
                let head = (f * 1.5 - 0.25) * hf;
                let x0 = (c as f32 + 0.25 + 0.5 * hash(c, cycle, 14)) * col_w;
                let wob = hash(c, cycle, 16) * 6.28;
                let sway = if g.shower { 0.35 } else { 1.0 };
                let path = |y: f32| x0 + ((y / (size * 3.0) + wob).sin() * size * 0.5 + (y / (size * 9.0) + wob * 2.0).sin() * size * 0.8) * sway;
                let rr = size * (0.5 + 0.45 * hash(c, cycle, 15)) * if g.shower { 0.75 } else { 1.0 };
                if let Some(hit) = ellipse(path(head), head, rr, rr * 1.35, 1.0) {
                    consider(hit);
                }
                let trail = hf * (0.25 + 0.45 * hash(c, cycle, 17)) * if g.shower { 1.6 } else { 1.0 };
                if yf < head && yf > head - trail {
                    let k = (head - yf) / trail; // 0 at the head, 1 at the top
                    let dx = xf - path(yf);
                    // the trail wipes the condensation off the glass
                    let cw = rr * if g.shower { 2.6 } else { 1.5 };
                    if dx.abs() < cw {
                        clear = clear.max((1.0 - k) * smooth(1.0 - dx.abs() / cw));
                    }
                    let tw = rr * 0.38 * (1.0 - k).sqrt();
                    if tw > 0.6 && dx.abs() < tw {
                        let d = dx / tw;
                        // a stream of clear water: bends the view a little, bright edge
                        consider(Hit { cx: path(yf), cy: yf, rx: tw, ry: tw, dx: d, dy: 0.0, depth: (1.0 - d * d).sqrt() * 0.6, alpha: 0.9 * (1.0 - k * k), lens: -0.8, rim: 0.12 });
                    }
                }
            }
        }
        (best, clear)
    };

    img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            let (xf, yf) = (x as f32 + 0.5, y as f32 + 0.5);
            // a sheet of water flowing down the glass bends the view
            let (mut ox, mut oy) = (0.0, 0.0);
            if g.sheet > 0.0 {
                let ph = yf / (size * 2.2) - t * speed * 5.0 + (xf / (size * 9.0)).sin() * 2.5;
                ox = ph.sin() * g.sheet * size * 0.35;
                oy = (ph * 0.7 + 1.3).cos() * g.sheet * size * 0.12;
            }
            let (hit, clear) = probe(xf, yf);
            // the glass: soft view, sharper where a trickle wiped it, fogged by condensation
            let mut bg = sample_clamped(&back, xf + ox, yf + oy);
            if clear > 0.0 {
                let s = sample_clamped(&sharp, xf + ox, yf + oy);
                let k = clear * 0.75;
                for c in 0..4 {
                    bg[c] = bg[c] * (1.0 - k) + s[c] * k;
                }
            }
            let fog = g.fog * (1.0 - clear * 0.9) * if g.shower { 0.85 } else { 0.6 };
            if fog > 0.0 {
                tint(&mut bg, fog_col, fog);
            }
            let Some(d) = hit else {
                *p = bg;
                continue;
            };
            // the drop: the scene behind, flipped and shrunk by the bead lens
            let mut c = sample_clamped(&sharp, d.cx - d.dx * d.rx * d.lens + ox, d.cy - d.dy * d.ry * d.lens + oy);
            let d2 = d.dx * d.dx + d.dy * d.dy;
            let rim = 1.0 - d.rim * d2 * d2;
            let spot = (-((d.dx + 0.35).powi(2) + (d.dy + 0.42).powi(2)) * 28.0).exp() * 0.75;
            let under = (-((d.dx - 0.1).powi(2) + (d.dy - 0.55).powi(2)) * 14.0).exp() * 0.18;
            for ch in 0..3 {
                c[ch] = c[ch] * rim + (spot + under) * c[3].max(bg[3]);
            }
            c[3] = c[3].max(bg[3]);
            // one-pixel soft edge
            let edge = (d.depth * d.rx.min(d.ry) * 1.2).clamp(0.0, 1.0) * d.alpha;
            for ch in 0..4 {
                p[ch] = bg[ch] * (1.0 - edge) + c[ch] * edge;
            }
        }
    });
}

// ------------------------------------------------------------------ air

#[allow(clippy::too_many_arguments)]
fn mist(img: &mut Img, density: f32, height: f32, size: f32, drift: f32, soft: f32, col: [f32; 4], t: f32, scale: f32) {
    let (w, h) = (img.w, img.h);
    let hf = h as f32;
    let size = size.max(4.0);
    // drift in project pixels per second, so previews move like the export
    let dx = t * drift * 18.0 * scale.max(1e-3);
    let (lo, hi) = (0.42 - soft * 0.3, 0.62 + soft * 0.3);
    let field = Field::new(w, h, 4, |x, y| {
        let n1 = fbm((x + dx) / size, y / (size * 0.4), 7);
        let n2 = fbm((x - dx * 1.7) / (size * 0.55) + 17.0, y / (size * 0.25) + 5.0, 19);
        let wisps = smoothstep(lo, hi, n1 * 0.6 + n2 * 0.4);
        // lies low: full at the bottom, gone above the chosen height
        let m = smooth((((y / hf) - (1.0 - height)) / (height * 0.7)).clamp(0.0, 1.0));
        (density * m * (0.4 + 0.6 * wisps)).min(0.92)
    });
    img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            let a = field.at(x as f32, y as f32);
            if a > 0.0 {
                // mist scatters light: shadows lift before the colour takes over
                for c in 0..3 {
                    p[c] += (p[3] - p[c]) * a * 0.12;
                }
                tint(p, col, a);
            }
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn fog(img: &mut Img, density: f32, depth: f32, patches: f32, size: f32, drift: f32, glow: f32, col: [f32; 4], t: f32, scale: f32) {
    let (w, h) = (img.w, img.h);
    let hf = h as f32;
    let size = size.max(4.0);
    let dx = t * drift * 18.0 * scale.max(1e-3);
    let field = Field::new(w, h, 4, |x, y| {
        // further away towards the top of the frame
        let far = (1.0 - y / hf).clamp(0.0, 1.0).powf(0.8);
        let base = (1.0 - depth) + depth * (0.25 + 0.75 * far);
        let n = fbm((x + dx) / size, y / (size * 0.6) + t * drift * 0.02, 41);
        let patch = 1.0 - patches + patches * (0.35 + 1.3 * n);
        (density * base * patch).clamp(0.0, 0.97)
    });
    // lights bloom in fog
    let bloom = if glow > 0.0 {
        let mut b = img.clone();
        let s = (w.max(h) as f32 * 0.012).max(1.0);
        gaussian_blur(&mut b, s, s);
        Some(b)
    } else {
        None
    };
    img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            let a = field.at(x as f32, y as f32);
            if let Some(b) = &bloom {
                let q = b.px[y * w + x];
                // bright areas spread their light more
                let k = a * glow * (0.35 + 0.65 * luma(&[q[0], q[1], q[2]]).clamp(0.0, 1.0));
                for c in 0..4 {
                    p[c] = p[c] * (1.0 - k) + q[c] * k;
                }
            }
            tint(p, col, a);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::{Effect, apply};

    fn cx() -> FxCtx {
        FxCtx { local_t: 1.3, time: 1.3, scale: 0.25 }
    }

    /// A scene with detail: vertical stripes, dark at the top, bright below.
    fn scene() -> Img {
        let mut im = Img::filled(320, 180, [0.0; 4]);
        for y in 0..180 {
            for x in 0..320 {
                let s = if (x / 8) % 2 == 0 { 0.2 } else { 0.8 };
                let v = s * (0.3 + 0.7 * y as f32 / 180.0);
                im.px[y * 320 + x] = [v, v * 0.9, v * 0.7, 1.0];
            }
        }
        im
    }

    fn detail(im: &Img) -> f32 {
        // mean horizontal difference = how sharp the stripes still are
        let mut s = 0.0;
        for y in 0..im.h {
            for x in 1..im.w {
                s += (im.px[y * im.w + x][0] - im.px[y * im.w + x - 1][0]).abs();
            }
        }
        s / (im.w * im.h) as f32
    }

    #[test]
    fn glass_effects_soften_the_view_and_add_drops() {
        // full scale: the 8 px stripes are finer than the glass blur
        let cx = || FxCtx { local_t: 1.3, time: 1.3, scale: 1.0 };
        for k in [EffectKind::WindowRain, EffectKind::WindowShower] {
            let src = scene();
            let mut im = src.clone();
            apply(&Effect::new(k), &mut im, &cx());
            assert!(im.px.iter().all(|p| p.iter().all(|c| c.is_finite()) && p[3] > 0.99), "{k:?}");
            assert!(detail(&im) < detail(&src) * 0.8, "{k:?}: the glass softens the view");
            let changed = im.px.iter().zip(&src.px).filter(|(a, b)| (a[0] - b[0]).abs() > 0.02).count();
            assert!(changed > im.px.len() / 4, "{k:?}");
        }
        // the shower is steamier than the window: a dark scene turns paler
        let dark = || Img::filled(320, 180, [0.05, 0.05, 0.05, 1.0]);
        let mean = |im: &Img| im.px.iter().map(|p| p[0]).sum::<f32>() / im.px.len() as f32;
        let (mut a, mut b) = (dark(), dark());
        apply(&Effect::new(EffectKind::WindowRain), &mut a, &cx());
        apply(&Effect::new(EffectKind::WindowShower), &mut b, &cx());
        assert!(mean(&b) > mean(&a) + 0.15, "steam {} vs window {}", mean(&b), mean(&a));
    }

    #[test]
    fn trickles_move_over_time() {
        let mut a = scene();
        let mut b = scene();
        let e = Effect::new(EffectKind::WindowRain);
        apply(&e, &mut a, &FxCtx { local_t: 0.0, time: 0.0, scale: 0.25 });
        apply(&e, &mut b, &FxCtx { local_t: 0.5, time: 0.5, scale: 0.25 });
        assert!(a.px.iter().zip(&b.px).any(|(p, q)| (p[0] - q[0]).abs() > 0.05));
    }

    #[test]
    fn mist_lies_low_and_fog_is_thicker_far_away() {
        let flat = || Img::filled(200, 120, [0.1, 0.1, 0.1, 1.0]);
        let row_mean = |im: &Img, y: usize| im.px[y * im.w..(y + 1) * im.w].iter().map(|p| p[0]).sum::<f32>() / im.w as f32;
        let mut m = flat();
        apply(&Effect::new(EffectKind::Mist), &mut m, &cx());
        assert!(row_mean(&m, 115) > row_mean(&m, 5) + 0.15, "mist near the ground");
        assert!((row_mean(&m, 5) - 0.1).abs() < 0.02, "clear sky above the mist");
        let mut f = flat();
        apply(&Effect::new(EffectKind::Fog), &mut f, &cx());
        assert!(row_mean(&f, 5) > row_mean(&f, 115), "thicker towards the horizon");
        assert!(row_mean(&f, 115) > 0.2, "fog everywhere");
        assert!(f.px.iter().all(|p| p.iter().all(|c| c.is_finite()) && (p[3] - 1.0).abs() < 1e-5));
    }
}

/// Visual check: `FX_IN=in.rgba FX_W=… FX_H=… FX_OUT=dir cargo test weather_gallery -- --ignored`.
#[cfg(test)]
mod gallery {
    use crate::effects::{Effect, EffectKind, FxCtx, apply};
    use crate::img::Img;

    #[test]
    #[ignore]
    fn weather_gallery() {
        let (Ok(inp), Ok(out)) = (std::env::var("FX_IN"), std::env::var("FX_OUT")) else { return };
        let w: usize = std::env::var("FX_W").unwrap().parse().unwrap();
        let h: usize = std::env::var("FX_H").unwrap().parse().unwrap();
        let bytes = std::fs::read(inp).unwrap();
        let src = Img { w, h, px: bytes.chunks(4).map(|c| [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0, 1.0]).collect() };
        for (name, k) in [("rain", EffectKind::WindowRain), ("shower", EffectKind::WindowShower), ("mist", EffectKind::Mist), ("fog", EffectKind::Fog)] {
            for t in [0.5f64, 1.5] {
                let mut im = src.clone();
                let t0 = std::time::Instant::now();
                apply(&Effect::new(k), &mut im, &FxCtx { local_t: t, time: t, scale: w as f32 / 1920.0 });
                eprintln!("{name} t={t}: {:?}", t0.elapsed());
                let b: Vec<u8> = im.px.iter().flat_map(|p| p.iter().map(|c| (c.clamp(0.0, 1.0) * 255.0) as u8)).collect();
                std::fs::write(format!("{out}/{name}_{t}.rgba"), b).unwrap();
            }
        }
    }
}
