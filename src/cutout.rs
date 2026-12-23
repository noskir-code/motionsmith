//! Background removal ("subject cut-out"), like a green screen without the
//! green screen.
//!
//! * Segmentation: U²-Net salient-object models (Apache-2.0), run on the
//!   graphics card (`gpu::nn`) when AI features use it, else on the CPU with
//!   `tract`. *Fast* is U²-Netp (4.6 MB), *Quality* is Silueta (44 MB,
//!   a compressed full U²-Net). Downloaded once into the models folder.
//! * Picking the subject: draw a box around it. Each frame the model runs on
//!   a crop around the subject (so it finds *that* subject, even in a crowd),
//!   keeps the regions that continue the subject from the frame before, and
//!   the box follows it. Without a box the main subject of the whole frame
//!   is kept.
//! * The clip is analysed in the background; the mattes (one per frame) are
//!   stored compressed in the cache folder. Rendering scales the matte up,
//!   snaps its edges to the picture (guided filter), and makes the
//!   background transparent, blurred, a colour, or greyscale.

use crate::img::Img;
use anyhow::{Context, Result, anyhow};
use parking_lot::Mutex;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use crate::gpu::nn::Model;

// ------------------------------------------------------------------ models

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CutModel {
    #[default]
    Fast,
    Quality,
}

impl CutModel {
    pub const ALL: [CutModel; 2] = [CutModel::Fast, CutModel::Quality];
    pub fn label(self) -> &'static str {
        match self {
            CutModel::Fast => "Fast (4.6 MB model)",
            CutModel::Quality => "Quality (44 MB model, ~4× slower)",
        }
    }
    pub fn file(self) -> &'static str {
        match self {
            CutModel::Fast => "u2netp.onnx",
            CutModel::Quality => "silueta.onnx",
        }
    }
    fn url(self) -> String {
        format!("https://github.com/danielgatis/rembg/releases/download/v0.0.0/{}", self.file())
    }
    pub fn path(self) -> PathBuf {
        crate::speech::models_dir().join(self.file())
    }
    pub fn ready(self) -> bool {
        self.path().exists()
    }
    /// Download the model if it is missing.
    pub fn ensure(self, progress: &dyn Fn(f32)) -> Result<()> {
        if !self.ready() {
            crate::stock::download(&self.url(), &self.path(), 100 << 20, progress).with_context(|| format!("downloading {}", self.file()))?;
        }
        Ok(())
    }
}

/// Model input size.
const SIZE: usize = 320;

pub struct Engine {
    model: Model,
}

/// Let tract spread convolutions over the cores (once per process).
fn use_all_cores() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let n = crate::cpu::threads().clamp(1, 16);
        tract_linalg::multithread::set_default_executor(tract_linalg::multithread::Executor::multithread_with_name(n, "cutout"));
    });
}

impl Engine {
    /// On the graphics card when AI features use it, else on the CPU.
    pub fn load(path: &Path) -> Result<Self> {
        use_all_cores();
        Ok(Engine { model: Model::load(path, [1, 3, SIZE, SIZE])? })
    }

    #[cfg(test)]
    pub fn load_cpu(path: &Path) -> Result<Self> {
        use_all_cores();
        Ok(Engine { model: Model::load_cpu(path, [1, 3, SIZE, SIZE])? })
    }

    /// Foreground probability (0..1) of `img`, `SIZE`×`SIZE`.
    pub fn segment(&self, img: &Img) -> Result<Vec<f32>> {
        let small = img.resized(SIZE, SIZE);
        let mean = [0.485f32, 0.456, 0.406];
        let std = [0.229f32, 0.224, 0.225];
        let mut max = 1e-6f32;
        for p in &small.px {
            max = max.max(p[0]).max(p[1]).max(p[2]);
        }
        let n = SIZE * SIZE;
        let mut input = vec![0f32; 3 * n];
        let scale = max.clamp(0.05, 1.0);
        for (i, p) in small.px.iter().enumerate() {
            // premultiplied → straight (cut-outs of cut-outs stay correct)
            let a = p[3].max(1e-6);
            for c in 0..3 {
                input[c * n + i] = ((p[c] / a).min(1.0) / scale - mean[c]) / std[c];
            }
        }
        let mut m = self.model.run([1, 3, SIZE, SIZE], &input)?.swap_remove(0);
        if m.len() != SIZE * SIZE {
            return Err(anyhow!("unexpected model output"));
        }
        // the models' outputs are relative: stretch to 0..1 like rembg does
        let (lo, hi) = m.iter().fold((f32::MAX, f32::MIN), |(a, b), &x| (a.min(x), b.max(x)));
        if hi - lo > 0.05 {
            for x in &mut m {
                *x = (*x - lo) / (hi - lo);
            }
        } else {
            // nothing stands out
            m.iter_mut().for_each(|x| *x = 0.0);
        }
        Ok(m)
    }
}

// ------------------------------------------------------------------ mattes

/// One frame's matte (alpha 0..255), at analysis resolution.
#[derive(Clone, Debug, PartialEq)]
pub struct Matte {
    pub w: usize,
    pub h: usize,
    pub a: Vec<u8>,
}

impl Matte {
    pub fn empty(w: usize, h: usize) -> Self {
        Matte { w, h, a: vec![0; w * h] }
    }

    /// Bilinear alpha at relative position (0..1).
    #[inline]
    fn sample(&self, u: f32, v: f32) -> f32 {
        let x = (u * self.w as f32 - 0.5).clamp(0.0, self.w as f32 - 1.0);
        let y = (v * self.h as f32 - 0.5).clamp(0.0, self.h as f32 - 1.0);
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let g = |x: usize, y: usize| self.a[y * self.w + x] as f32;
        let top = g(x0, y0) + (g(x1, y0) - g(x0, y0)) * fx;
        let bot = g(x0, y1) + (g(x1, y1) - g(x0, y1)) * fx;
        (top + (bot - top) * fy) / 255.0
    }

    /// Run-length encoding: mattes are mostly long runs of 0 and 255.
    fn encode(&self, out: &mut Vec<u8>) {
        out.extend((self.w as u32).to_le_bytes());
        out.extend((self.h as u32).to_le_bytes());
        let mut i = 0;
        while i < self.a.len() {
            let v = self.a[i];
            let mut n = 1;
            while i + n < self.a.len() && self.a[i + n] == v && n < 255 {
                n += 1;
            }
            out.push(n as u8);
            out.push(v);
            i += n;
        }
    }

    fn decode(d: &[u8], pos: &mut usize) -> Option<Matte> {
        let rd = |p: usize| d.get(p..p + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
        let (w, h) = (rd(*pos)?, rd(*pos + 4)?);
        *pos += 8;
        if w == 0 || h == 0 || w * h > 1 << 24 {
            return None;
        }
        let mut a = Vec::with_capacity(w * h);
        while a.len() < w * h {
            let (n, v) = (*d.get(*pos)? as usize, *d.get(*pos + 1)?);
            a.extend(std::iter::repeat_n(v, n));
            *pos += 2;
        }
        a.truncate(w * h);
        Some(Matte { w, h, a })
    }
}

/// The analysed mattes of one clip: frame `i` is at `t0 + i / fps`.
#[derive(Clone, Debug, PartialEq)]
pub struct MatteSeq {
    pub t0: f64,
    pub fps: f64,
    pub frames: Vec<Matte>,
}

impl MatteSeq {
    /// The matte shown at source time `t`.
    pub fn at(&self, t: f64) -> Option<&Matte> {
        if self.frames.is_empty() {
            return None;
        }
        let i = ((t - self.t0) * self.fps + 1e-6).floor();
        if i < -1.0 || i > self.frames.len() as f64 {
            return None;
        }
        self.frames.get((i.max(0.0) as usize).min(self.frames.len() - 1))
    }

    fn save(&self, path: &Path) -> Result<()> {
        let mut out = b"MSMATTE1".to_vec();
        out.extend(self.t0.to_le_bytes());
        out.extend(self.fps.to_le_bytes());
        out.extend((self.frames.len() as u32).to_le_bytes());
        for f in &self.frames {
            f.encode(&mut out);
        }
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = path.with_extension("part");
        std::fs::write(&tmp, out)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    fn load(path: &Path) -> Option<MatteSeq> {
        let d = std::fs::read(path).ok()?;
        if d.get(..8)? != b"MSMATTE1" {
            return None;
        }
        let f8 = |p: usize| d.get(p..p + 8).map(|b| f64::from_le_bytes(b.try_into().unwrap()));
        let (t0, fps) = (f8(8)?, f8(16)?);
        let n = u32::from_le_bytes(d.get(24..28)?.try_into().ok()?) as usize;
        let mut pos = 28;
        let mut frames = Vec::with_capacity(n);
        for _ in 0..n {
            frames.push(Matte::decode(&d, &mut pos)?);
        }
        Some(MatteSeq { t0, fps, frames })
    }
}

pub fn cache_dir() -> PathBuf {
    crate::platform::cache_dir().join("cutout")
}

fn seq_path(key: u64) -> PathBuf {
    cache_dir().join(format!("{key:016x}.msmatte"))
}

fn loaded() -> &'static Mutex<HashMap<u64, Option<Arc<MatteSeq>>>> {
    static L: OnceLock<Mutex<HashMap<u64, Option<Arc<MatteSeq>>>>> = OnceLock::new();
    L.get_or_init(Default::default)
}

/// The mattes stored under `key` (loaded from the cache folder once).
pub fn mattes(key: u64) -> Option<Arc<MatteSeq>> {
    if key == 0 {
        return None;
    }
    let mut l = loaded().lock();
    l.entry(key).or_insert_with(|| MatteSeq::load(&seq_path(key)).map(Arc::new)).clone()
}

/// Mattes made up by a test, under `key`.
#[cfg(test)]
pub fn insert_for_test(key: u64, seq: MatteSeq) {
    loaded().lock().insert(key, Some(Arc::new(seq)));
}

fn store(key: u64, seq: MatteSeq) -> Result<()> {
    seq.save(&seq_path(key))?;
    loaded().lock().insert(key, Some(Arc::new(seq)));
    Ok(())
}

// ------------------------------------------------------------------ clip settings

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Background {
    /// See-through: the tracks below show (like a keyed green screen).
    #[default]
    Transparent,
    Blur,
    Color,
    Greyscale,
}

impl Background {
    pub const ALL: [Background; 4] = [Background::Transparent, Background::Blur, Background::Color, Background::Greyscale];
    pub fn label(self) -> &'static str {
        match self {
            Background::Transparent => "Transparent (tracks below show)",
            Background::Blur => "Blurred",
            Background::Color => "Solid colour",
            Background::Greyscale => "Black & white (subject in colour)",
        }
    }
}

/// Background removal settings of a clip.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cutout {
    pub enabled: bool,
    pub model: CutModel,
    /// Subject box (relative x, y, w, h) at source time `pick_t`; `None` =
    /// the main subject of the whole frame.
    pub pick: Option<[f32; 4]>,
    pub pick_t: f64,
    pub background: Background,
    pub color: [f32; 4],
    /// Background blur (0..100).
    pub blur: f32,
    /// Shrink (−) or grow (+) the matte, in % of the frame height × 10.
    pub choke: f32,
    /// Soft edge, 0..100.
    pub feather: f32,
    /// Snap the matte's edges to the picture (hair, fingers).
    pub refine: bool,
    /// Show the matte instead of the result.
    pub show_matte: bool,
    /// Analysis result in the cache folder (0 = not analysed).
    pub key: u64,
}

impl Default for Cutout {
    fn default() -> Self {
        Cutout {
            enabled: true,
            model: CutModel::Fast,
            pick: None,
            pick_t: 0.0,
            background: Background::Transparent,
            color: [0.0, 0.69, 0.25, 1.0],
            blur: 60.0,
            choke: 0.0,
            feather: 15.0,
            refine: true,
            show_matte: false,
            key: 0,
        }
    }
}

impl Cutout {
    /// Settings that change the picture (render cache key).
    pub fn render_key(&self) -> String {
        format!("{}:{}:{:?}:{:?}:{}:{}:{}:{}:{}", self.key, self.enabled, self.background, self.color, self.blur, self.choke, self.feather, self.refine, self.show_matte)
    }
}

// ------------------------------------------------------------------ applying

/// Box blur of a float plane, radius `r` (two passes ≈ Gaussian).
fn box_blur(v: &mut [f32], w: usize, h: usize, r: usize) {
    if r == 0 {
        return;
    }
    let pass = |v: &mut [f32], w: usize, h: usize| {
        v.par_chunks_mut(w).for_each(|row| {
            let mut acc = 0.0f32;
            let n = (2 * r + 1) as f32;
            let src = row.to_vec();
            let g = |i: isize| src[i.clamp(0, w as isize - 1) as usize];
            for i in -(r as isize)..=(r as isize) {
                acc += g(i);
            }
            for x in 0..w {
                row[x] = acc / n;
                acc += g(x as isize + r as isize + 1) - g(x as isize - r as isize);
            }
        });
        let _ = h;
    };
    let transpose = |v: &[f32], w: usize, h: usize| {
        let mut t = vec![0.0f32; w * h];
        t.par_chunks_mut(h).enumerate().for_each(|(x, col)| {
            for y in 0..h {
                col[y] = v[y * w + x];
            }
        });
        t
    };
    for _ in 0..2 {
        pass(v, w, h);
        let mut t = transpose(v, w, h);
        pass(&mut t, h, w);
        v.copy_from_slice(&transpose(&t, h, w));
    }
}

/// Guided filter (He et al.): makes the matte follow the picture's edges.
fn guided(alpha: &mut [f32], guide: &[f32], w: usize, h: usize, r: usize, eps: f32) {
    let n = w * h;
    let mut mi = guide.to_vec();
    let mut mp = alpha.to_vec();
    let mut ii: Vec<f32> = guide.iter().map(|g| g * g).collect();
    let mut ip: Vec<f32> = guide.iter().zip(alpha.iter()).map(|(g, p)| g * p).collect();
    for v in [&mut mi, &mut mp, &mut ii, &mut ip] {
        box_blur(v, w, h, r);
    }
    let mut a = vec![0.0f32; n];
    let mut b = vec![0.0f32; n];
    for i in 0..n {
        let var = ii[i] - mi[i] * mi[i];
        let cov = ip[i] - mi[i] * mp[i];
        a[i] = cov / (var + eps);
        b[i] = mp[i] - a[i] * mi[i];
    }
    box_blur(&mut a, w, h, r);
    box_blur(&mut b, w, h, r);
    for i in 0..n {
        alpha[i] = (a[i] * guide[i] + b[i]).clamp(0.0, 1.0);
    }
}

/// Full-size alpha for `img` from matte `m`.
pub fn alpha_for(img: &Img, m: &Matte, cut: &Cutout) -> Vec<f32> {
    let (w, h) = (img.w, img.h);
    let mut a: Vec<f32> = (0..w * h)
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % w, i / w);
            m.sample((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32)
        })
        .collect();
    let scale = h as f32 / 1080.0;
    if cut.refine {
        let guide: Vec<f32> = img.px.iter().map(|p| crate::img::luma(&[p[0], p[1], p[2]])).collect();
        let r = ((6.0 * scale).round() as usize).max(2);
        guided(&mut a, &guide, w, h, r, 1e-3);
    }
    // choke / grow: blur, then move the threshold
    if cut.choke.abs() > 0.01 {
        let r = ((cut.choke.abs() * 0.4 * scale).round() as usize).max(1);
        box_blur(&mut a, w, h, r);
        let shift = if cut.choke > 0.0 { -0.35 } else { 0.35 };
        a.par_iter_mut().for_each(|v| *v = ((*v - 0.5 - shift) * 2.5 + 0.5).clamp(0.0, 1.0));
    }
    if cut.feather > 0.5 {
        let r = ((cut.feather * 0.12 * scale).round() as usize).max(1);
        box_blur(&mut a, w, h, r);
    }
    a
}

/// Remove (or restyle) the background of `img` using matte `m`.
pub fn apply(img: &mut Img, m: &Matte, cut: &Cutout) {
    let a = alpha_for(img, m, cut);
    if cut.show_matte {
        img.px.par_iter_mut().zip(a.par_iter()).for_each(|(p, &k)| *p = [k, k, k, 1.0]);
        return;
    }
    match cut.background {
        Background::Transparent => {
            img.px.par_iter_mut().zip(a.par_iter()).for_each(|(p, &k)| *p = [p[0] * k, p[1] * k, p[2] * k, p[3] * k]);
        }
        Background::Color => {
            let c = crate::img::premul(cut.color);
            img.px.par_iter_mut().zip(a.par_iter()).for_each(|(p, &k)| {
                for i in 0..4 {
                    p[i] = p[i] * k + c[i] * (1.0 - k);
                }
            });
        }
        Background::Greyscale => {
            img.px.par_iter_mut().zip(a.par_iter()).for_each(|(p, &k)| {
                let l = crate::img::luma(&[p[0], p[1], p[2]]);
                for i in 0..3 {
                    p[i] = p[i] * k + l * (1.0 - k);
                }
            });
        }
        Background::Blur => {
            let mut bg = img.clone();
            let s = cut.blur.max(1.0) * 0.25 * img.h as f32 / 1080.0;
            crate::img::gaussian_blur(&mut bg, s, s);
            img.px.par_iter_mut().zip(a.par_iter()).zip(bg.px.par_iter()).for_each(|((p, &k), b)| {
                for i in 0..4 {
                    p[i] = p[i] * k + b[i] * (1.0 - k);
                }
            });
        }
    }
}

// ------------------------------------------------------------------ analysis

/// Analysis frames are this tall at most (mattes are scaled up with edge
/// refinement when rendering).
const ANALYSIS_H: usize = 432;

/// Connected regions (8-neighbour) of `bin`, as a label per pixel (0 = none).
fn components(bin: &[bool], w: usize, h: usize) -> (Vec<u32>, u32) {
    let mut lab = vec![0u32; w * h];
    let mut n = 0;
    let mut stack = Vec::new();
    for s in 0..w * h {
        if !bin[s] || lab[s] != 0 {
            continue;
        }
        n += 1;
        lab[s] = n;
        stack.push(s);
        while let Some(i) = stack.pop() {
            let (x, y) = ((i % w) as isize, (i / w) as isize);
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let (nx, ny) = (x + dx, y + dy);
                    if nx < 0 || ny < 0 || nx >= w as isize || ny >= h as isize {
                        continue;
                    }
                    let j = ny as usize * w + nx as usize;
                    if bin[j] && lab[j] == 0 {
                        lab[j] = n;
                        stack.push(j);
                    }
                }
            }
        }
    }
    (lab, n)
}

/// Grow a binary mask by `r` pixels (square).
fn dilate(m: &[bool], w: usize, h: usize, r: usize) -> Vec<bool> {
    let mut rows = vec![false; w * h];
    for y in 0..h {
        let mut last: isize = -(r as isize) - 10;
        for x in 0..w {
            if m[y * w + x] {
                last = x as isize;
            }
            rows[y * w + x] = x as isize - last <= r as isize;
        }
        let mut next: isize = (w + r + 10) as isize;
        for x in (0..w).rev() {
            if m[y * w + x] {
                next = x as isize;
            }
            rows[y * w + x] |= next - x as isize <= r as isize;
        }
    }
    let mut out = vec![false; w * h];
    for x in 0..w {
        let mut last: isize = -(r as isize) - 10;
        for y in 0..h {
            if rows[y * w + x] {
                last = y as isize;
            }
            out[y * w + x] = y as isize - last <= r as isize;
        }
        let mut next: isize = (h + r + 10) as isize;
        for y in (0..h).rev() {
            if rows[y * w + x] {
                next = y as isize;
            }
            out[y * w + x] |= next - y as isize <= r as isize;
        }
    }
    out
}

/// Follows the picked subject from frame to frame.
struct Follower {
    /// Subject box in analysis pixels (x0, y0, x1, y1); `None` = whole frame.
    bbox: Option<[f32; 4]>,
    /// The previous frame's kept subject (binary, analysis pixels).
    prev: Option<Vec<bool>>,
    lost: u32,
    /// Typical subject size (pixels), to spot frames where the model only
    /// found a sliver of it.
    area: f32,
}

impl Follower {
    fn new(pick: Option<[f32; 4]>, w: usize, h: usize) -> Self {
        let bbox = pick.map(|r| [r[0] * w as f32, r[1] * h as f32, (r[0] + r[2]) * w as f32, (r[1] + r[3]) * h as f32]);
        Follower { bbox, prev: None, lost: 0, area: 0.0 }
    }

    /// Where to run the model: around the subject, with a margin that lets
    /// it move for `ahead` frames and still be found whole.
    fn crop(&self, w: usize, h: usize, ahead: usize) -> [usize; 4] {
        match self.bbox {
            None => [0, 0, w, h],
            Some(b) => {
                let (bw, bh) = (b[2] - b[0], b[3] - b[1]);
                let m = (0.25 + 0.03 * ahead as f32) * bw.max(bh) + 12.0;
                let x0 = (b[0] - m).floor().clamp(0.0, w as f32 - 2.0) as usize;
                let y0 = (b[1] - m).floor().clamp(0.0, h as f32 - 2.0) as usize;
                let x1 = ((b[2] + m).ceil() as usize).clamp(x0 + 2, w);
                let y1 = ((b[3] + m).ceil() as usize).clamp(y0 + 2, h);
                [x0, y0, x1, y1]
            }
        }
    }

    /// Matte of one analysis frame.
    #[cfg(test)]
    fn step(&mut self, eng: &Engine, img: &Img) -> Result<Matte> {
        let soft = infer(eng, img, self.crop(img.w, img.h, 0))?;
        Ok(self.finish(soft, img.w, img.h))
    }

    /// Keep the regions of `soft` that continue the subject.
    fn finish(&mut self, soft: Vec<f32>, w: usize, h: usize) -> Matte {
        let bin: Vec<bool> = soft.iter().map(|v| *v > 0.5).collect();
        let keep: Vec<bool> = if self.bbox.is_none() && self.prev.is_none() {
            bin.clone()
        } else {
            // keep the regions that continue the subject
            let (lab, n) = components(&bin, w, h);
            let mut area = vec![0u32; n as usize + 1];
            let mut hit = vec![0u32; n as usize + 1];
            let in_box = |b: [f32; 4]| -> Vec<bool> {
                (0..w * h)
                    .map(|i| {
                        let (x, y) = ((i % w) as f32, (i / w) as f32);
                        x >= b[0] && x <= b[2] && y >= b[1] && y <= b[3]
                    })
                    .collect()
            };
            // where the subject should be: last frame's subject; after
            // losing it, also anywhere in its last box
            let reference: Vec<bool> = match (&self.prev, self.bbox) {
                (Some(p), Some(b)) if self.lost > 0 => {
                    let d = dilate(p, w, h, (h / 40).max(2));
                    in_box(b).into_iter().zip(d).map(|(a, b)| a || b).collect()
                }
                (Some(p), _) => dilate(p, w, h, (h / 40).max(2)),
                (None, Some(b)) => in_box(b),
                (None, None) => vec![true; w * h],
            };
            for i in 0..w * h {
                let l = lab[i] as usize;
                if l > 0 {
                    area[l] += 1;
                    if reference[i] {
                        hit[l] += 1;
                    }
                }
            }
            let kept: Vec<bool> = (0..=n as usize).map(|l| l > 0 && hit[l] as f32 >= 0.3 * area[l] as f32 && area[l] > 3).collect();
            lab.iter().map(|&l| kept[l as usize]).collect()
        };
        let count = keep.iter().filter(|k| **k).count();
        let mut a = vec![0u8; w * h];
        // a sudden collapse is the model missing most of the subject this
        // frame (motion blur, occlusion): use the matte, but don't let it
        // shrink the box the next frames are searched in
        let sliver = self.area > 0.0 && (count as f32) < 0.35 * self.area;
        if count > 0 {
            // soft edges around the kept regions only
            let near = dilate(&keep, w, h, 3);
            for i in 0..w * h {
                if near[i] {
                    a[i] = (soft[i].clamp(0.0, 1.0) * 255.0).round() as u8;
                }
            }
            if self.bbox.is_some() && !sliver {
                let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
                for i in 0..w * h {
                    if keep[i] {
                        let (x, y) = (i % w, i / w);
                        x0 = x0.min(x);
                        y0 = y0.min(y);
                        x1 = x1.max(x + 1);
                        y1 = y1.max(y + 1);
                    }
                }
                let nb = [x0 as f32, y0 as f32, x1 as f32, y1 as f32];
                // smooth the box a little so the crop doesn't jitter
                self.bbox = Some(match self.bbox {
                    Some(o) => std::array::from_fn(|k| o[k] * 0.25 + nb[k] * 0.75),
                    None => nb,
                });
            }
            if !sliver {
                self.area = if self.area == 0.0 { count as f32 } else { self.area * 0.8 + count as f32 * 0.2 };
                self.prev = Some(keep);
                self.lost = 0;
            } else {
                self.lost += 1;
            }
        } else {
            // subject gone (or hidden): keep looking where it was
            self.lost += 1;
        }
        Matte { w, h, a }
    }
}

/// Foreground probability over the whole frame, from the model run on `crop`.
fn infer(eng: &Engine, img: &Img, crop: [usize; 4]) -> Result<Vec<f32>> {
    let (w, h) = (img.w, img.h);
    let [cx0, cy0, cx1, cy1] = crop;
    let (cw, ch) = (cx1 - cx0, cy1 - cy0);
    let mut c = Img::new(cw, ch);
    for y in 0..ch {
        c.px[y * cw..(y + 1) * cw].copy_from_slice(&img.px[(cy0 + y) * w + cx0..(cy0 + y) * w + cx1]);
    }
    let prob = eng.segment(&c)?;
    let mut soft = vec![0.0f32; w * h];
    for y in 0..ch {
        for x in 0..cw {
            let (u, v) = ((x as f32 + 0.5) / cw as f32 * SIZE as f32 - 0.5, (y as f32 + 0.5) / ch as f32 * SIZE as f32 - 0.5);
            let (x0, y0) = (u.floor().clamp(0.0, SIZE as f32 - 1.0) as usize, v.floor().clamp(0.0, SIZE as f32 - 1.0) as usize);
            let (x1, y1) = ((x0 + 1).min(SIZE - 1), (y0 + 1).min(SIZE - 1));
            let (fx, fy) = ((u - x0 as f32).clamp(0.0, 1.0), (v - y0 as f32).clamp(0.0, 1.0));
            let g = |x: usize, y: usize| prob[y * SIZE + x];
            let top = g(x0, y0) + (g(x1, y0) - g(x0, y0)) * fx;
            let bot = g(x0, y1) + (g(x1, y1) - g(x0, y1)) * fx;
            soft[(cy0 + y) * w + cx0 + x] = top + (bot - top) * fy;
        }
    }
    Ok(soft)
}

/// Frames analysed at once (each batch shares one crop box).
const BATCH: usize = 8;

/// Mattes for `frames` (in playing order), following the subject.
fn follow_batch(fol: &mut Follower, eng: &Engine, frames: &[Img]) -> Result<Vec<Matte>> {
    let Some(f0) = frames.first() else { return Ok(Vec::new()) };
    let (w, h) = (f0.w, f0.h);
    let crop = fol.crop(w, h, frames.len());
    let soft: Vec<Vec<f32>> = frames.par_iter().map(|img| infer(eng, img, crop)).collect::<Result<_>>()?;
    Ok(soft.into_iter().map(|s| fol.finish(s, w, h)).collect())
}

#[derive(Default)]
pub struct JobState {
    pub progress: f32,
    pub stage: String,
    pub done: bool,
    pub error: Option<String>,
    /// Matte key on success.
    pub result: Option<u64>,
}

pub struct CutoutJob {
    pub clip: crate::model::Id,
    pub state: Arc<Mutex<JobState>>,
    pub cancel: Arc<AtomicBool>,
}

impl CutoutJob {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// Analyse `path` between source times `range` (frame rate `fps`).
    pub fn start(clip: crate::model::Id, path: PathBuf, still: bool, fps: f64, range: (f64, f64), cut: Cutout) -> CutoutJob {
        let state = Arc::new(Mutex::new(JobState { stage: "Starting…".into(), ..Default::default() }));
        let cancel = Arc::new(AtomicBool::new(false));
        let (st, cn) = (state.clone(), cancel.clone());
        std::thread::Builder::new()
            .name("cutout".into())
            .spawn(move || {
                let r = analyse(&path, still, fps, range, &cut, &|f, s| {
                    let mut g = st.lock();
                    g.progress = f;
                    g.stage = s.to_string();
                }, &cn);
                let mut g = st.lock();
                match r {
                    Ok(k) => g.result = Some(k),
                    Err(e) => g.error = Some(format!("{e:#}")),
                }
                g.done = true;
            })
            .expect("spawn cutout thread");
        CutoutJob { clip, state, cancel }
    }
}

/// Analyse a clip; returns the key of the stored mattes.
pub fn analyse(path: &Path, still: bool, fps: f64, range: (f64, f64), cut: &Cutout, progress: &dyn Fn(f32, &str), cancel: &AtomicBool) -> Result<u64> {
    progress(0.0, "Getting the model…");
    cut.model.ensure(&|f| progress(f * 0.05, "Downloading the model…"))?;
    let eng = Engine::load(&cut.model.path())?;
    let mut dec = crate::media::VideoDecoder::open(path, still)?;
    let fps = if still { 1.0 } else { fps.clamp(1.0, 120.0) };
    let (t0, t1) = if still { (0.0, 0.0) } else { range };
    let n = if still { 1 } else { (((t1 - t0) * fps).ceil() as usize).max(1) };
    let time = |i: usize| t0 + (i as f64 + 0.5) / fps;
    let frame = |dec: &mut crate::media::VideoDecoder, i: usize| -> Option<Img> {
        let f = dec.frame_at(time(i), 1)?;
        let h = f.h.min(ANALYSIS_H);
        let w = ((f.w as f64 * h as f64 / f.h as f64).round() as usize).max(1);
        Some(if (w, h) == (f.w, f.h) { (*f).clone() } else { f.resized(w, h) })
    };
    let first = frame(&mut dec, 0).ok_or_else(|| anyhow!("can't read the video"))?;
    let (w, h) = (first.w, first.h);
    let start = if still { 0 } else { (((cut.pick_t - t0) * fps).floor().max(0.0) as usize).min(n - 1) };
    let mut out: Vec<Option<Matte>> = vec![None; n];
    let mut done = 0usize;
    let tick = |done: usize| progress(0.05 + 0.95 * done as f32 / n as f32, "Finding the subject…");
    // forward from the picked frame (the first one alone, to lock on)
    let mut fol = Follower::new(cut.pick, w, h);
    let mut i = start;
    while i < n {
        if cancel.load(Ordering::Relaxed) {
            return Err(anyhow!("cancelled"));
        }
        let b = if i == start { 1 } else { BATCH.min(n - i) };
        let frames: Vec<Img> = (i..i + b).map(|k| frame(&mut dec, k).map(|f| f.resized(w, h)).unwrap_or_else(|| Img::new(w, h))).collect();
        for (k, m) in follow_batch(&mut fol, &eng, &frames)?.into_iter().enumerate() {
            out[i + k] = Some(m);
        }
        i += b;
        done += b;
        tick(done);
    }
    // backward, decoding a batch at a time
    let mut fol = Follower::new(cut.pick, w, h);
    let mut end = start;
    while end > 0 {
        if cancel.load(Ordering::Relaxed) {
            return Err(anyhow!("cancelled"));
        }
        let begin = end.saturating_sub(BATCH);
        let mut frames: Vec<Img> = (begin..end).map(|k| frame(&mut dec, k).map(|f| f.resized(w, h)).unwrap_or_else(|| Img::new(w, h))).collect();
        frames.reverse();
        for (k, m) in follow_batch(&mut fol, &eng, &frames)?.into_iter().enumerate() {
            out[end - 1 - k] = Some(m);
        }
        done += end - begin;
        tick(done);
        end = begin;
    }
    let seq = MatteSeq { t0, fps, frames: out.into_iter().map(|m| m.unwrap_or_else(|| Matte::empty(w, h))).collect() };
    let key = loop {
        let k = crate::model::new_id() ^ 0x5EED_0000_0000;
        if k != 0 {
            break k;
        }
    };
    store(key, seq)?;
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mattes_round_trip_through_the_cache_format() {
        let mut a = Matte::empty(37, 11);
        for (i, v) in a.a.iter_mut().enumerate() {
            *v = if i % 13 < 6 { 255 } else { (i * 7 % 256) as u8 };
        }
        let seq = MatteSeq { t0: 1.5, fps: 25.0, frames: vec![a.clone(), Matte::empty(37, 11)] };
        let dir = std::env::temp_dir().join(format!("ms-matte-{}", std::process::id()));
        let p = dir.join("x.msmatte");
        seq.save(&p).unwrap();
        assert_eq!(MatteSeq::load(&p).unwrap(), seq);
        assert_eq!(seq.at(1.5).unwrap(), &a);
        assert_eq!(seq.at(1.5 + 1.0 / 25.0).unwrap().a[0], 0);
        assert!(seq.at(-3.0).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn components_split_and_dilate_grows() {
        let (w, h) = (10, 5);
        let mut b = vec![false; w * h];
        b[11] = true;
        b[12] = true;
        b[18] = true;
        let (lab, n) = components(&b, w, h);
        assert_eq!(n, 2);
        assert_eq!(lab[11], lab[12]);
        assert_ne!(lab[11], lab[18]);
        let d = dilate(&b, w, h, 1);
        assert!(d[0] && d[2 * w + 3] && !d[4 * w]);
    }

    #[test]
    fn transparent_background_keeps_only_the_subject() {
        let mut img = Img::filled(64, 36, [0.8, 0.2, 0.2, 1.0]);
        let mut m = Matte::empty(32, 18);
        for y in 4..14 {
            for x in 10..22 {
                m.a[y * 32 + x] = 255;
            }
        }
        let cut = Cutout { refine: false, feather: 0.0, ..Default::default() };
        apply(&mut img, &m, &cut);
        assert!(img.get(32, 18)[3] > 0.99, "subject stays");
        assert!(img.get(2, 2)[3] < 0.01, "background goes");
    }

    /// Follow a picked subject through a clip:
    /// `CUTOUT_VIDEO=clip.mp4 CUTOUT_PICK=x,y,w,h CUTOUT_RANGE=a,b cargo test cutout_follow -- --ignored`
    #[test]
    #[ignore]
    fn cutout_follow() {
        crate::media::init();
        let Ok(video) = std::env::var("CUTOUT_VIDEO") else { return };
        let out = PathBuf::from(std::env::var("FX_OUT").unwrap_or_else(|_| "/tmp".into()));
        let nums = |k: &str| -> Vec<f64> { std::env::var(k).map(|v| v.split(',').filter_map(|x| x.trim().parse().ok()).collect()).unwrap_or_default() };
        let pick = nums("CUTOUT_PICK");
        let range = nums("CUTOUT_RANGE");
        let (a, b) = (range.first().copied().unwrap_or(0.0), range.get(1).copied().unwrap_or(3.0));
        let cut = Cutout {
            pick: (pick.len() == 4).then(|| [pick[0] as f32, pick[1] as f32, pick[2] as f32, pick[3] as f32]),
            pick_t: a,
            background: Background::Color,
            color: [0.0, 0.7, 0.2, 1.0],
            ..Default::default()
        };
        let m = crate::media::probe(Path::new(&video)).unwrap();
        let t = std::time::Instant::now();
        let key = analyse(Path::new(&video), false, m.fps, (a, b), &cut, &|_, _| {}, &AtomicBool::new(false)).unwrap();
        let n = ((b - a) * m.fps).ceil();
        eprintln!("{n} frames in {:.1} s ({:.0} ms per frame)", t.elapsed().as_secs_f64(), t.elapsed().as_secs_f64() * 1000.0 / n);
        let seq = mattes(key).unwrap();
        let mut dec = crate::media::VideoDecoder::open(Path::new(&video), false).unwrap();
        for (k, f) in [0.0, 0.5, 0.999].into_iter().enumerate() {
            let tt = a + (b - a) * f;
            let img = dec.frame_at(tt, 2).unwrap();
            let mut res = (*img).clone();
            apply(&mut res, seq.at(tt).unwrap(), &cut);
            std::fs::write(out.join(format!("follow-{k}.rgba")), res.to_rgba8_premul()).unwrap();
            eprintln!("{}x{}", res.w, res.h);
        }
    }

    /// Needs the models in the scratch models folder and a test video:
    /// `CUTOUT_VIDEO=clip.mp4 cargo test cutout_speed -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn cutout_speed_and_gallery() {
        crate::media::init();
        let Ok(video) = std::env::var("CUTOUT_VIDEO") else { return };
        let out = PathBuf::from(std::env::var("FX_OUT").unwrap_or_else(|_| "/tmp".into()));
        let mut dec = crate::media::VideoDecoder::open(Path::new(&video), false).unwrap();
        let f = dec.frame_at(2.0, 1).unwrap();
        let img = f.resized(f.w * ANALYSIS_H / f.h, ANALYSIS_H);
        for m in CutModel::ALL {
            if !m.ready() {
                eprintln!("{:?} not downloaded", m);
                continue;
            }
            let eng = Engine::load(&m.path()).unwrap();
            for (name, e) in [("as set", &eng), ("CPU", &Engine::load_cpu(&m.path()).unwrap())] {
                e.segment(&img).unwrap();
                let t = std::time::Instant::now();
                for _ in 0..3 {
                    e.segment(&img).unwrap();
                }
                eprintln!("{:?} {name} (GPU: {}): {:.0} ms per frame", m, e.model.on_gpu(), t.elapsed().as_secs_f64() * 1000.0 / 3.0);
            }
            let mut fol = Follower::new(None, img.w, img.h);
            let matte = fol.step(&eng, &img).unwrap();
            let mut res = (*f).clone();
            apply(&mut res, &matte, &Cutout { background: Background::Color, color: [0.0, 0.7, 0.2, 1.0], ..Default::default() });
            std::fs::write(out.join(format!("cut-{:?}.rgba", m)), res.to_rgba8_premul()).unwrap();
            eprintln!("{}x{}", res.w, res.h);
        }
    }
}
