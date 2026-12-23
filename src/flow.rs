//! Dense optical flow (pyramidal Lucas–Kanade) and what it enables:
//! optical-flow frame interpolation for smooth slow motion, and
//! motion-compensated temporal noise reduction.

use crate::img::{self, Img, luma};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

/// How a clip shows source frames that fall between two real frames
/// (slow motion, speed changes, frame-rate conversion).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum FrameInterp {
    /// Show the nearest frame (classic stutter).
    #[default]
    Nearest,
    /// Cross-fade between neighbouring frames.
    Blend,
    /// Build new in-between frames from motion vectors.
    OpticalFlow,
}

impl FrameInterp {
    pub const ALL: [FrameInterp; 3] = [FrameInterp::Nearest, FrameInterp::Blend, FrameInterp::OpticalFlow];
    pub fn label(self) -> &'static str {
        match self {
            FrameInterp::Nearest => "Frame sampling (nearest)",
            FrameInterp::Blend => "Frame blending",
            FrameInterp::OpticalFlow => "Optical flow (smooth slow motion)",
        }
    }
}

/// Clip-level video noise reduction settings.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Denoise {
    /// Temporal strength 0..100 (averaging with neighbouring frames).
    pub temporal: f32,
    /// Spatial strength 0..100 (edge-preserving smoothing).
    pub spatial: f32,
    /// Frames each side (1..2).
    pub radius: u8,
    /// Keep fine detail 0..100.
    pub detail: f32,
    /// Align neighbouring frames with optical flow before averaging.
    pub motion_comp: bool,
}

impl Default for Denoise {
    fn default() -> Self {
        Self { temporal: 60.0, spatial: 25.0, radius: 1, detail: 50.0, motion_comp: true }
    }
}

/// Single-channel float image.
#[derive(Clone)]
pub struct Gray {
    pub w: usize,
    pub h: usize,
    pub v: Vec<f32>,
}

impl Gray {
    fn new(w: usize, h: usize) -> Self {
        Self { w, h, v: vec![0.0; w * h] }
    }

    /// Luma of `img` resampled to at most `max_w` wide.
    pub fn from_img(img: &Img, max_w: usize) -> Self {
        let small = if img.w > max_w { img.resized(max_w, ((img.h * max_w) as f32 / img.w as f32).round().max(1.0) as usize) } else { img.clone() };
        let v = small.px.par_iter().map(|p| luma(&[p[0], p[1], p[2]])).collect();
        Self { w: small.w, h: small.h, v }
    }

    #[inline]
    fn at(&self, x: isize, y: isize) -> f32 {
        let x = x.clamp(0, self.w as isize - 1) as usize;
        let y = y.clamp(0, self.h as isize - 1) as usize;
        self.v[y * self.w + x]
    }

    /// Bilinear sample, pixel centres at integer coordinates.
    #[inline]
    fn sample(&self, x: f32, y: f32) -> f32 {
        let x0 = x.floor();
        let y0 = y.floor();
        let (tx, ty) = (x - x0, y - y0);
        let (x0, y0) = (x0 as isize, y0 as isize);
        let a = self.at(x0, y0);
        let b = self.at(x0 + 1, y0);
        let c = self.at(x0, y0 + 1);
        let d = self.at(x0 + 1, y0 + 1);
        let top = a + (b - a) * tx;
        let bot = c + (d - c) * tx;
        top + (bot - top) * ty
    }

    fn half(&self) -> Self {
        let (w, h) = ((self.w / 2).max(1), (self.h / 2).max(1));
        let mut o = Self::new(w, h);
        o.v.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for (x, d) in row.iter_mut().enumerate() {
                let (sx, sy) = (x as isize * 2, y as isize * 2);
                *d = (self.at(sx, sy) + self.at(sx + 1, sy) + self.at(sx, sy + 1) + self.at(sx + 1, sy + 1)) * 0.25;
            }
        });
        o
    }
}

/// Separable box filter of radius `r` (clamped edges).
fn box_filter(v: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let mut tmp = vec![0.0; w * h];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let src = &v[y * w..(y + 1) * w];
        for (x, d) in row.iter_mut().enumerate() {
            let a = x.saturating_sub(r);
            let b = (x + r).min(w - 1);
            *d = src[a..=b].iter().sum::<f32>() / (b - a + 1) as f32;
        }
    });
    let mut out = vec![0.0; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let a = y.saturating_sub(r);
        let b = (y + r).min(h - 1);
        let n = (b - a + 1) as f32;
        for (x, d) in row.iter_mut().enumerate() {
            let mut s = 0.0;
            for yy in a..=b {
                s += tmp[yy * w + x];
            }
            *d = s / n;
        }
    });
    out
}

/// Dense motion field: `a(p) ≈ b(p + v(p))`, in the flow image's pixels.
#[derive(Clone)]
pub struct Flow {
    pub w: usize,
    pub h: usize,
    pub v: Vec<[f32; 2]>,
}

impl Flow {
    /// Motion at full-resolution pixel position (x, y) of an image `fw` wide,
    /// returned in full-resolution pixels.
    pub fn at_full(&self, x: f32, y: f32, fw: usize) -> [f32; 2] {
        let k = self.w as f32 / fw as f32;
        let (fx, fy) = ((x * k - 0.5).clamp(0.0, (self.w - 1) as f32), (y * k - 0.5).clamp(0.0, (self.h - 1) as f32));
        let (x0, y0) = (fx.floor() as usize, fy.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
        let g = |x: usize, y: usize| self.v[y * self.w + x];
        let mut o = [0.0; 2];
        for i in 0..2 {
            let top = g(x0, y0)[i] + (g(x1, y0)[i] - g(x0, y0)[i]) * tx;
            let bot = g(x0, y1)[i] + (g(x1, y1)[i] - g(x0, y1)[i]) * tx;
            o[i] = (top + (bot - top) * ty) / k;
        }
        o
    }
}

/// Pyramidal Lucas–Kanade dense optical flow from `a` to `b`.
pub fn compute(a: &Gray, b: &Gray) -> Flow {
    assert_eq!((a.w, a.h), (b.w, b.h));
    let mut pa = vec![a.clone()];
    let mut pb = vec![b.clone()];
    while pa.len() < 5 && pa.last().unwrap().w >= 48 && pa.last().unwrap().h >= 32 {
        let na = pa.last().unwrap().half();
        let nb = pb.last().unwrap().half();
        pa.push(na);
        pb.push(nb);
    }
    let top = pa.len() - 1;
    let mut flow = vec![[0.0f32; 2]; pa[top].w * pa[top].h];
    for lvl in (0..=top).rev() {
        let (ga, gb) = (&pa[lvl], &pb[lvl]);
        let (w, h) = (ga.w, ga.h);
        if lvl != top {
            // upsample the coarser flow ×2
            let (cw, ch) = (pa[lvl + 1].w, pa[lvl + 1].h);
            let coarse = std::mem::take(&mut flow);
            flow = (0..w * h)
                .into_par_iter()
                .map(|i| {
                    let (x, y) = (i % w, i / w);
                    let (cx, cy) = ((x / 2).min(cw - 1), (y / 2).min(ch - 1));
                    let f = coarse[cy * cw + cx];
                    [f[0] * 2.0, f[1] * 2.0]
                })
                .collect();
        }
        // spatial gradients of a (central differences)
        let grad: Vec<[f32; 2]> = (0..w * h)
            .into_par_iter()
            .map(|i| {
                let (x, y) = ((i % w) as isize, (i / w) as isize);
                [(ga.at(x + 1, y) - ga.at(x - 1, y)) * 0.5, (ga.at(x, y + 1) - ga.at(x, y - 1)) * 0.5]
            })
            .collect();
        let ixx = box_filter(&grad.iter().map(|g| g[0] * g[0]).collect::<Vec<_>>(), w, h, 3);
        let ixy = box_filter(&grad.iter().map(|g| g[0] * g[1]).collect::<Vec<_>>(), w, h, 3);
        let iyy = box_filter(&grad.iter().map(|g| g[1] * g[1]).collect::<Vec<_>>(), w, h, 3);
        let iters = if lvl == 0 { 3 } else { 4 };
        for _ in 0..iters {
            // temporal difference after warping b by the current flow
            let it: Vec<f32> = (0..w * h)
                .into_par_iter()
                .map(|i| {
                    let (x, y) = ((i % w) as f32, (i / w) as f32);
                    let f = flow[i];
                    gb.sample(x + f[0], y + f[1]) - ga.v[i]
                })
                .collect();
            let bx = box_filter(&grad.iter().zip(&it).map(|(g, t)| g[0] * t).collect::<Vec<_>>(), w, h, 3);
            let by = box_filter(&grad.iter().zip(&it).map(|(g, t)| g[1] * t).collect::<Vec<_>>(), w, h, 3);
            flow.par_iter_mut().enumerate().for_each(|(i, f)| {
                let (a11, a12, a22) = (ixx[i] + 1e-4, ixy[i], iyy[i] + 1e-4);
                let det = a11 * a22 - a12 * a12;
                if det.abs() < 1e-9 {
                    return;
                }
                let dx = -(a22 * bx[i] - a12 * by[i]) / det;
                let dy = -(-a12 * bx[i] + a11 * by[i]) / det;
                f[0] += dx.clamp(-2.0, 2.0);
                f[1] += dy.clamp(-2.0, 2.0);
            });
        }
        // regularise: smooth the field a little
        let fx = box_filter(&flow.iter().map(|f| f[0]).collect::<Vec<_>>(), w, h, 1);
        let fy = box_filter(&flow.iter().map(|f| f[1]).collect::<Vec<_>>(), w, h, 1);
        flow = fx.into_iter().zip(fy).map(|(x, y)| [x, y]).collect();
    }
    Flow { w: pa[0].w, h: pa[0].h, v: flow }
}

/// Working width for flow estimation.
pub const FLOW_W: usize = 360;

/// Make an in-between frame at fraction `t` (0 = a, 1 = b).
pub fn interpolate(a: &Img, b: &Img, t: f32) -> Img {
    if a.w != b.w || a.h != b.h {
        return if t < 0.5 { a.clone() } else { b.clone() };
    }
    let ga = Gray::from_img(a, FLOW_W);
    let gb = Gray::from_img(b, FLOW_W);
    let fab = compute(&ga, &gb);
    let fba = compute(&gb, &ga);
    let (w, h) = (a.w, a.h);
    let mut out = Img::new(w, h);
    out.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, o) in row.iter_mut().enumerate() {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            // estimate the motion through this output pixel from both directions
            let f1 = fab.at_full(px, py, w);
            let f2 = fba.at_full(px, py, w);
            let m = [(f1[0] - f2[0]) * 0.5, (f1[1] - f2[1]) * 0.5];
            let sa = a.sample_clamped(px - t * m[0], py - t * m[1]);
            let sb = b.sample_clamped(px + (1.0 - t) * m[0], py + (1.0 - t) * m[1]);
            // occlusion: where the two disagree, trust the nearer frame more
            let d = (luma(&[sa[0], sa[1], sa[2]]) - luma(&[sb[0], sb[1], sb[2]])).abs();
            let conf = (1.0 - d * 6.0).clamp(0.0, 1.0);
            let near = if t < 0.5 { 0.0 } else { 1.0 };
            let wb = t * conf + near * (1.0 - conf);
            for i in 0..4 {
                o[i] = sa[i] * (1.0 - wb) + sb[i] * wb;
            }
        }
    });
    out
}

/// Cross-fade blend between frames.
pub fn blend(a: &Img, b: &Img, t: f32) -> Img {
    if a.w != b.w || a.h != b.h {
        return if t < 0.5 { a.clone() } else { b.clone() };
    }
    let mut o = a.clone();
    o.lerp_from(b, t);
    o
}

/// Motion-adaptive (optionally motion-compensated) temporal + spatial denoise.
/// `frames` are the neighbouring frames (same size as `center`).
pub fn denoise(center: &Img, frames: &[&Img], d: &Denoise) -> Img {
    let (w, h) = (center.w, center.h);
    let mut out = center.clone();
    let strength = (d.temporal / 100.0).clamp(0.0, 1.0);
    if strength > 0.0 && !frames.is_empty() {
        let gc = Gray::from_img(center, FLOW_W);
        // noise tolerance: how different a neighbour pixel may be and still count as "same"
        let sigma = 0.015 + strength * 0.09;
        let aligned: Vec<Img> = frames
            .iter()
            .filter(|f| f.w == w && f.h == h)
            .map(|f| {
                if !d.motion_comp {
                    return (*f).clone();
                }
                let fl = compute(&gc, &Gray::from_img(f, FLOW_W));
                let mut o = Img::new(w, h);
                o.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                    for (x, p) in row.iter_mut().enumerate() {
                        let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                        let m = fl.at_full(px, py, w);
                        *p = f.sample_clamped(px + m[0], py + m[1]);
                    }
                });
                o
            })
            .collect();
        // compare on slightly smoothed luma so noise itself doesn't break the match
        let smooth = |im: &Img| {
            let mut s = im.clone();
            img::gaussian_blur(&mut s, 1.0, 1.0);
            s
        };
        let cs = smooth(center);
        let ns: Vec<Img> = aligned.iter().map(smooth).collect();
        out.px.par_iter_mut().enumerate().for_each(|(i, o)| {
            let c = center.px[i];
            let cl = luma(&[cs.px[i][0], cs.px[i][1], cs.px[i][2]]);
            let mut acc = c;
            let mut wsum = 1.0;
            for (n, s) in aligned.iter().zip(&ns) {
                let nl = luma(&[s.px[i][0], s.px[i][1], s.px[i][2]]);
                let diff = (nl - cl) / sigma;
                let wgt = (-diff * diff).exp() * strength;
                let q = n.px[i];
                for k in 0..4 {
                    acc[k] += q[k] * wgt;
                }
                wsum += wgt;
            }
            *o = acc.map(|v| v / wsum);
        });
    }
    let sp = (d.spatial / 100.0).clamp(0.0, 1.0);
    if sp > 0.0 {
        let mut b = out.clone();
        let sigma = 0.8 + sp * 2.2;
        img::gaussian_blur(&mut b, sigma, sigma);
        let tol = 0.015 + (1.0 - d.detail / 100.0) * 0.08;
        out.px.par_iter_mut().zip(b.px.par_iter()).for_each(|(p, q)| {
            let dl = luma(&[p[0], p[1], p[2]]) - luma(&[q[0], q[1], q[2]]);
            let k = sp * (-(dl * dl) / (tol * tol)).exp();
            for c in 0..4 {
                p[c] += (q[c] - p[c]) * k;
            }
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Smooth random texture, shifted by (dx, dy).
    fn texture(w: usize, h: usize, dx: f32, dy: f32) -> Img {
        let f = |x: f32, y: f32| {
            0.5 + 0.18 * (x * 0.21).sin() * (y * 0.17).cos() + 0.12 * ((x * 0.07 + y * 0.11).sin()) + 0.1 * ((x * 0.33 - y * 0.05).cos())
        };
        let mut im = Img::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let v = f(x as f32 - dx, y as f32 - dy);
                im.px[y * w + x] = [v, v * 0.9, 1.0 - v, 1.0];
            }
        }
        im
    }

    #[test]
    fn flow_finds_a_global_shift() {
        let a = texture(200, 120, 0.0, 0.0);
        let b = texture(200, 120, 3.0, -2.0);
        let f = compute(&Gray::from_img(&a, 400), &Gray::from_img(&b, 400));
        // median over the interior
        let mut xs: Vec<f32> = Vec::new();
        let mut ys: Vec<f32> = Vec::new();
        for y in 20..100 {
            for x in 20..180 {
                let v = f.v[y * f.w + x];
                xs.push(v[0]);
                ys.push(v[1]);
            }
        }
        xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        ys.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let (mx, my) = (xs[xs.len() / 2], ys[ys.len() / 2]);
        assert!((mx - 3.0).abs() < 0.35 && (my + 2.0).abs() < 0.35, "flow {mx} {my}");
    }

    #[test]
    fn interpolated_frame_lands_half_way() {
        let a = texture(160, 96, 0.0, 0.0);
        let b = texture(160, 96, 4.0, 0.0);
        let truth = texture(160, 96, 2.0, 0.0);
        let mid = interpolate(&a, &b, 0.5);
        let blended = blend(&a, &b, 0.5);
        let err = |im: &Img| -> f32 {
            let mut e = 0.0;
            let mut n = 0.0;
            for y in 12..84 {
                for x in 12..148 {
                    let i = y * 160 + x;
                    e += (im.px[i][0] - truth.px[i][0]).abs();
                    n += 1.0;
                }
            }
            e / n
        };
        assert!(err(&mid) < err(&blended) * 0.5, "flow {} vs blend {}", err(&mid), err(&blended));
    }

    #[test]
    fn temporal_denoise_reduces_noise_on_static_content() {
        let clean = texture(96, 64, 0.0, 0.0);
        let noisy = |seed: u32| {
            let mut im = clean.clone();
            for (i, p) in im.px.iter_mut().enumerate() {
                let n = (crate::effects::rand01(i as u32, seed, 7) - 0.5) * 0.12;
                for c in 0..3 {
                    p[c] += n;
                }
            }
            im
        };
        let (a, b, c) = (noisy(1), noisy(2), noisy(3));
        let d = Denoise { temporal: 80.0, spatial: 0.0, radius: 1, detail: 50.0, motion_comp: false };
        let out = denoise(&b, &[&a, &c], &d);
        let err = |im: &Img| im.px.iter().zip(&clean.px).map(|(p, q)| (p[0] - q[0]).abs()).sum::<f32>();
        assert!(err(&out) < err(&b) * 0.75, "{} vs {}", err(&out), err(&b));
    }
}
