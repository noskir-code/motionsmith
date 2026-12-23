//! Float RGBA image buffer used throughout the compositor.
//!
//! Pixels are premultiplied-alpha, gamma-encoded (sRGB-ish) values in 0..1,
//! which matches how most NLEs composite in 8-bit/float "video" mode.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

pub type Px = [f32; 4];

#[derive(Debug)]
pub struct Img {
    pub w: usize,
    pub h: usize,
    pub px: Vec<Px>,
}

// ---------------------------------------------------------------- buffer pool
//
// A frame makes and drops many full-size images (layers, effect passes,
// transitions). Their pixel buffers go back to a pool when an image is
// dropped and the next image of that size reuses one, so playback doesn't
// ask the system for (and fault in) fresh memory every frame.

/// Buffers smaller than this (in pixels) aren't worth pooling.
const POOL_MIN: usize = 64 * 1024;
/// Most memory the pool keeps, in pixels (16 bytes each): 1 GB.
const POOL_MAX_PX: usize = 64 * 1024 * 1024;

struct Pool {
    bufs: Vec<Vec<Px>>,
    px: usize,
}

static POOL: parking_lot::Mutex<Pool> = parking_lot::Mutex::new(Pool { bufs: Vec::new(), px: 0 });

/// A buffer of exactly `n` pixels, reused when one of that size is free.
fn take(n: usize) -> Option<Vec<Px>> {
    if n < POOL_MIN {
        return None;
    }
    let mut p = POOL.lock();
    let i = p.bufs.iter().rposition(|b| b.len() == n)?;
    let b = p.bufs.swap_remove(i);
    p.px -= b.len();
    Some(b)
}

fn give(b: Vec<Px>) {
    let n = b.len();
    if n < POOL_MIN || b.capacity() != n {
        return;
    }
    let mut p = POOL.lock();
    // keep the newest; drop the oldest when full
    while p.px + n > POOL_MAX_PX && !p.bufs.is_empty() {
        let old = p.bufs.remove(0);
        p.px -= old.len();
    }
    if n <= POOL_MAX_PX {
        p.px += n;
        p.bufs.push(b);
    }
}

impl Drop for Img {
    fn drop(&mut self) {
        give(std::mem::take(&mut self.px));
    }
}

impl Clone for Img {
    fn clone(&self) -> Self {
        let px = match take(self.px.len()) {
            Some(mut b) => {
                b.copy_from_slice(&self.px);
                b
            }
            None => self.px.clone(),
        };
        Self { w: self.w, h: self.h, px }
    }
}

impl Img {
    pub fn new(w: usize, h: usize) -> Self {
        Self::filled_premul(w, h, [0.0; 4])
    }

    pub fn filled(w: usize, h: usize, c: Px) -> Self {
        Self::filled_premul(w, h, premul(c))
    }

    fn filled_premul(w: usize, h: usize, c: Px) -> Self {
        let px = match take(w * h) {
            Some(mut b) => {
                if w * h >= 1 << 18 {
                    b.par_chunks_mut(1 << 15).for_each(|ch| ch.fill(c));
                } else {
                    b.fill(c);
                }
                b
            }
            None => vec![c; w * h],
        };
        Self { w, h, px }
    }

    #[cfg(test)]
    pub fn get(&self, x: usize, y: usize) -> Px {
        self.px[y * self.w + x]
    }

    /// Clamped pixel fetch.
    #[inline]
    pub fn get_c(&self, x: isize, y: isize) -> Px {
        let x = x.clamp(0, self.w as isize - 1) as usize;
        let y = y.clamp(0, self.h as isize - 1) as usize;
        self.px[y * self.w + x]
    }

    /// Bilinear sample in pixel coordinates (pixel centres at +0.5).
    /// Outside the image the result fades to transparent over one pixel.
    #[inline]
    pub fn sample(&self, x: f32, y: f32) -> Px {
        let fx = x - 0.5;
        let fy = y - 0.5;
        let x0 = fx.floor();
        let y0 = fy.floor();
        let tx = fx - x0;
        let ty = fy - y0;
        let x0 = x0 as isize;
        let y0 = y0 as isize;
        let w = self.w as isize;
        let h = self.h as isize;
        let fetch = |x: isize, y: isize| -> Px {
            if x < 0 || y < 0 || x >= w || y >= h {
                [0.0; 4]
            } else {
                self.px[(y * w + x) as usize]
            }
        };
        let a = fetch(x0, y0);
        let b = fetch(x0 + 1, y0);
        let c = fetch(x0, y0 + 1);
        let d = fetch(x0 + 1, y0 + 1);
        let mut o = [0.0; 4];
        for i in 0..4 {
            let top = a[i] + (b[i] - a[i]) * tx;
            let bot = c[i] + (d[i] - c[i]) * tx;
            o[i] = top + (bot - top) * ty;
        }
        o
    }

    /// Sample with edge clamping (no fade to transparent).
    #[inline]
    pub fn sample_clamped(&self, x: f32, y: f32) -> Px {
        let x = x.clamp(0.5, self.w as f32 - 0.5);
        let y = y.clamp(0.5, self.h as f32 - 0.5);
        self.sample(x, y)
    }

    /// Resize with box/bilinear filtering (used for thumbnails / proxies).
    pub fn resized(&self, nw: usize, nh: usize) -> Img {
        let nw = nw.max(1);
        let nh = nh.max(1);
        let sx = self.w as f32 / nw as f32;
        let sy = self.h as f32 / nh as f32;
        let mut out = Img::new(nw, nh);
        out.px.par_chunks_mut(nw).enumerate().for_each(|(y, row)| {
            for (x, p) in row.iter_mut().enumerate() {
                if sx > 1.5 || sy > 1.5 {
                    // area average
                    let x0 = (x as f32 * sx) as usize;
                    let x1 = (((x + 1) as f32 * sx) as usize).clamp(x0 + 1, self.w);
                    let y0 = (y as f32 * sy) as usize;
                    let y1 = (((y + 1) as f32 * sy) as usize).clamp(y0 + 1, self.h);
                    let mut acc = [0.0f32; 4];
                    for yy in y0..y1 {
                        for xx in x0..x1 {
                            let s = self.px[yy * self.w + xx];
                            for i in 0..4 {
                                acc[i] += s[i];
                            }
                        }
                    }
                    let n = ((x1 - x0) * (y1 - y0)) as f32;
                    *p = [acc[0] / n, acc[1] / n, acc[2] / n, acc[3] / n];
                } else {
                    *p = self.sample_clamped((x as f32 + 0.5) * sx, (y as f32 + 0.5) * sy);
                }
            }
        });
        out
    }

    /// Convert to 8-bit straight-alpha RGBA.
    pub fn to_rgba8(&self) -> Vec<u8> {
        let mut out = vec![0u8; self.w * self.h * 4];
        out.par_chunks_mut(4).zip(self.px.par_iter()).for_each(|(o, p)| {
            let a = p[3].clamp(0.0, 1.0);
            let inv = if a > 1e-6 { 1.0 / a } else { 0.0 };
            o[0] = to8(p[0] * inv);
            o[1] = to8(p[1] * inv);
            o[2] = to8(p[2] * inv);
            o[3] = to8(a);
        });
        out
    }

    /// Convert to 8-bit premultiplied RGBA (for GPU textures).
    pub fn to_rgba8_premul(&self) -> Vec<u8> {
        let mut out = vec![0u8; self.w * self.h * 4];
        out.par_chunks_mut(4).zip(self.px.par_iter()).for_each(|(o, p)| {
            for i in 0..4 {
                o[i] = to8(p[i]);
            }
        });
        out
    }

    /// The picture over black as RGB0 bytes (4 a pixel; the 4th is unused).
    pub fn to_rgb0_over_black(&self, out: &mut Vec<u8>) {
        out.resize(self.w * self.h * 4, 0);
        out.par_chunks_mut(4).zip(self.px.par_iter()).for_each(|(o, p)| {
            o[0] = to8(p[0]);
            o[1] = to8(p[1]);
            o[2] = to8(p[2]);
            o[3] = 255;
        });
    }

    /// Apply a per-pixel function on *straight* (un-premultiplied) colour.
    pub fn map_straight(&mut self, f: impl Fn(&mut [f32; 3], usize, usize) + Sync) {
        let w = self.w;
        self.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for (x, p) in row.iter_mut().enumerate() {
                let a = p[3];
                if a <= 1e-6 {
                    continue;
                }
                let mut c = [p[0] / a, p[1] / a, p[2] / a];
                f(&mut c, x, y);
                p[0] = c[0].clamp(0.0, 1.0) * a;
                p[1] = c[1].clamp(0.0, 1.0) * a;
                p[2] = c[2].clamp(0.0, 1.0) * a;
            }
        });
    }

    /// Linear blend towards `other` by `t` (both same size).
    pub fn lerp_from(&mut self, other: &Img, t: f32) {
        self.px.par_iter_mut().zip(other.px.par_iter()).for_each(|(a, b)| {
            for i in 0..4 {
                a[i] += (b[i] - a[i]) * t;
            }
        });
    }
}

#[inline]
pub fn to8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

#[inline]
pub fn premul(c: Px) -> Px {
    [c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]]
}

#[inline]
pub fn luma(c: &[f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

// ---------------------------------------------------------------- blur

/// Approximate gaussian blur with three box passes (separable, parallel).
pub fn gaussian_blur(img: &mut Img, sigma_x: f32, sigma_y: f32) {
    if sigma_x >= 0.5 {
        let boxes = boxes_for_gauss(sigma_x);
        for r in boxes {
            box_blur_h(img, r);
        }
    }
    if sigma_y >= 0.5 {
        let mut t = transpose(img);
        let boxes = boxes_for_gauss(sigma_y);
        for r in boxes {
            box_blur_h(&mut t, r);
        }
        *img = transpose(&t);
    }
}

pub(crate) fn boxes_for_gauss(sigma: f32) -> [usize; 3] {
    let n = 3.0;
    let w_ideal = (12.0 * sigma * sigma / n + 1.0).sqrt();
    let mut wl = w_ideal.floor() as i32;
    if wl % 2 == 0 {
        wl -= 1;
    }
    let wu = wl + 2;
    let m_ideal =
        (12.0 * sigma * sigma - n * (wl * wl) as f32 - 4.0 * n * wl as f32 - 3.0 * n) / (-4.0 * wl as f32 - 4.0);
    let m = m_ideal.round() as i32;
    let mut out = [0usize; 3];
    for (i, o) in out.iter_mut().enumerate() {
        let size = if (i as i32) < m { wl } else { wu };
        *o = ((size - 1) / 2).max(0) as usize;
    }
    out
}

fn box_blur_h(img: &mut Img, r: usize) {
    if r == 0 {
        return;
    }
    let w = img.w;
    let inv = 1.0 / (2 * r + 1) as f32;
    img.px.par_chunks_mut(w).for_each(|row| {
        let src: Vec<Px> = row.to_vec();
        let get = |i: isize| -> Px { src[i.clamp(0, w as isize - 1) as usize] };
        let mut acc = [0.0f32; 4];
        for i in -(r as isize)..=(r as isize) {
            let p = get(i);
            for c in 0..4 {
                acc[c] += p[c];
            }
        }
        for x in 0..w {
            for c in 0..4 {
                row[x][c] = acc[c] * inv;
            }
            let add = get(x as isize + r as isize + 1);
            let sub = get(x as isize - r as isize);
            for c in 0..4 {
                acc[c] += add[c] - sub[c];
            }
        }
    });
}

pub fn transpose(img: &Img) -> Img {
    let mut out = Img::new(img.h, img.w);
    let (w, h) = (img.w, img.h);
    out.px.par_chunks_mut(h).enumerate().for_each(|(x, col)| {
        for y in 0..h {
            col[y] = img.px[y * w + x];
        }
    });
    out
}

// ---------------------------------------------------------------- blend modes

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum BlendMode {
    #[default]
    Normal,
    Add,
    Multiply,
    Screen,
    Overlay,
    SoftLight,
    HardLight,
    Darken,
    Lighten,
    Difference,
    ColorDodge,
    ColorBurn,
}

impl BlendMode {
    pub const ALL: [BlendMode; 12] = [
        BlendMode::Normal,
        BlendMode::Add,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::SoftLight,
        BlendMode::HardLight,
        BlendMode::Darken,
        BlendMode::Lighten,
        BlendMode::Difference,
        BlendMode::ColorDodge,
        BlendMode::ColorBurn,
    ];

    pub fn label(self) -> &'static str {
        match self {
            BlendMode::Normal => "Normal",
            BlendMode::Add => "Add",
            BlendMode::Multiply => "Multiply",
            BlendMode::Screen => "Screen",
            BlendMode::Overlay => "Overlay",
            BlendMode::SoftLight => "Soft Light",
            BlendMode::HardLight => "Hard Light",
            BlendMode::Darken => "Darken",
            BlendMode::Lighten => "Lighten",
            BlendMode::Difference => "Difference",
            BlendMode::ColorDodge => "Color Dodge",
            BlendMode::ColorBurn => "Color Burn",
        }
    }

    /// Separable blend function on straight colours: b = backdrop, s = source.
    #[inline]
    fn f(self, b: f32, s: f32) -> f32 {
        match self {
            BlendMode::Normal => s,
            BlendMode::Add => (b + s).min(1.0),
            BlendMode::Multiply => b * s,
            BlendMode::Screen => b + s - b * s,
            BlendMode::Overlay => BlendMode::HardLight.f(s, b),
            BlendMode::HardLight => {
                if s <= 0.5 {
                    b * 2.0 * s
                } else {
                    let s2 = 2.0 * s - 1.0;
                    b + s2 - b * s2
                }
            }
            BlendMode::SoftLight => {
                if s <= 0.5 {
                    b - (1.0 - 2.0 * s) * b * (1.0 - b)
                } else {
                    let d = if b <= 0.25 { ((16.0 * b - 12.0) * b + 4.0) * b } else { b.sqrt() };
                    b + (2.0 * s - 1.0) * (d - b)
                }
            }
            BlendMode::Darken => b.min(s),
            BlendMode::Lighten => b.max(s),
            BlendMode::Difference => (b - s).abs(),
            BlendMode::ColorDodge => {
                if b <= 0.0 {
                    0.0
                } else if s >= 1.0 {
                    1.0
                } else {
                    (b / (1.0 - s)).min(1.0)
                }
            }
            BlendMode::ColorBurn => {
                if b >= 1.0 {
                    1.0
                } else if s <= 0.0 {
                    0.0
                } else {
                    1.0 - ((1.0 - b) / s).min(1.0)
                }
            }
        }
    }
}

/// Composite `src` over `dst` (both premultiplied, same size) with a blend mode
/// and extra opacity.
pub fn composite(dst: &mut Img, src: &Img, mode: BlendMode, opacity: f32) {
    debug_assert_eq!(dst.w, src.w);
    debug_assert_eq!(dst.h, src.h);
    dst.px.par_iter_mut().zip(src.px.par_iter()).for_each(|(d, s)| {
        let sa = s[3] * opacity;
        if sa <= 1e-6 {
            return;
        }
        if mode == BlendMode::Normal {
            let k = 1.0 - sa;
            for i in 0..3 {
                d[i] = s[i] * opacity + d[i] * k;
            }
            d[3] = sa + d[3] * k;
            return;
        }
        let da = d[3];
        // straight colours
        let sc = [s[0] / s[3], s[1] / s[3], s[2] / s[3]];
        let dc = if da > 1e-6 { [d[0] / da, d[1] / da, d[2] / da] } else { [0.0; 3] };
        let ra = sa + da * (1.0 - sa);
        for i in 0..3 {
            let blended = mode.f(dc[i], sc[i]);
            // W3C compositing formula
            let c = (1.0 - da) * sc[i] + da * blended;
            d[i] = sa * c + (1.0 - sa) * d[i];
        }
        d[3] = ra;
    });
}
