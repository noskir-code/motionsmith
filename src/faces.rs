//! Face detection, recognition and face blur.
//!
//! * Detection: YuNet (OpenCV model zoo, MIT licence), 640×640 input.
//! * Recognition: SFace (OpenCV model zoo, Apache-2.0), 128-d embeddings of
//!   faces aligned on five landmarks.
//!
//! Both run on the graphics card (`gpu::nn`) when AI features use it, else on
//! the CPU with `tract` (pure Rust, same on Windows / macOS / Linux). The
//! models are downloaded once into the config folder.
//!
//! A clip is analysed in the background: faces are followed from frame to
//! frame by overlap and grouped into people by their embeddings, so the same
//! person gets the same identity again after a cut. The result is stored in the
//! clip; rendering then blurs the chosen people.

use crate::img::{Img, Px};
use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use crate::gpu::nn::Model;

// ------------------------------------------------------------------ models

pub struct ModelFile {
    pub file: &'static str,
    pub url: &'static str,
}

pub const DETECTOR: ModelFile = ModelFile {
    file: "face_detection_yunet_2023mar.onnx",
    url: "https://huggingface.co/opencv/face_detection_yunet/resolve/main/face_detection_yunet_2023mar.onnx",
};
pub const RECOGNIZER: ModelFile = ModelFile {
    file: "face_recognition_sface_2021dec.onnx",
    url: "https://huggingface.co/opencv/face_recognition_sface/resolve/main/face_recognition_sface_2021dec.onnx",
};

pub fn model_path(m: &ModelFile) -> PathBuf {
    crate::speech::models_dir().join(m.file)
}

pub fn models_ready() -> bool {
    model_path(&DETECTOR).exists() && model_path(&RECOGNIZER).exists()
}

/// Download the models that are missing (progress 0..1 over both).
pub fn ensure_models(progress: &dyn Fn(f32)) -> Result<()> {
    for (i, m) in [&DETECTOR, &RECOGNIZER].into_iter().enumerate() {
        let path = model_path(m);
        if !path.exists() {
            let base = i as f32 * 0.5;
            crate::stock::download(m.url, &path, 200 << 20, &|f| progress(base + f * 0.5)).with_context(|| format!("downloading {}", m.file))?;
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ engine

const DET_SIZE: usize = 640;
const REC_SIZE: usize = 112;
/// Cosine similarity above which two faces are the same person (SFace).
pub const SAME_PERSON: f32 = 0.36;

/// One detected face, in pixels of the analysed image.
#[derive(Clone, Debug)]
pub struct Face {
    /// x, y, w, h
    pub rect: [f32; 4],
    /// right eye, left eye, nose, right mouth corner, left mouth corner
    /// (as seen on the image: the first eye is the one on the left).
    pub kps: [[f32; 2]; 5],
    pub score: f32,
}

pub struct Engine {
    det: Model,
    rec: Model,
}

impl Engine {
    pub fn load() -> Result<Self> {
        Self::load_from(&model_path(&DETECTOR), &model_path(&RECOGNIZER))
    }

    /// On the graphics card when AI features use it, else on the CPU.
    pub fn load_from(det: &Path, rec: &Path) -> Result<Self> {
        Ok(Engine { det: Model::load(det, [1, 3, DET_SIZE, DET_SIZE])?, rec: Model::load(rec, [1, 3, REC_SIZE, REC_SIZE])? })
    }

    /// Both networks on the CPU.
    #[cfg(test)]
    pub fn load_cpu(det: &Path, rec: &Path) -> Result<Self> {
        Ok(Engine { det: Model::load_cpu(det, [1, 3, DET_SIZE, DET_SIZE])?, rec: Model::load_cpu(rec, [1, 3, REC_SIZE, REC_SIZE])? })
    }

    #[cfg(test)]
pub fn on_gpu(&self) -> bool {
        self.det.on_gpu() && self.rec.on_gpu()
    }

    /// Find faces (score ≥ `thr`) in `img`.
    pub fn detect(&self, img: &Img, thr: f32) -> Result<Vec<Face>> {
        if img.w == 0 || img.h == 0 {
            return Ok(Vec::new());
        }
        // letterbox into 640×640 (top-left), BGR 0..255
        let s = DET_SIZE as f32 / img.w.max(img.h) as f32;
        let (nw, nh) = (((img.w as f32 * s).round() as usize).clamp(1, DET_SIZE), ((img.h as f32 * s).round() as usize).clamp(1, DET_SIZE));
        let small = img.resized(nw, nh);
        let n = DET_SIZE * DET_SIZE;
        let mut data = vec![0f32; 3 * n];
        for y in 0..nh {
            for x in 0..nw {
                let p = small.px[y * nw + x];
                let i = y * DET_SIZE + x;
                data[i] = to255(p[2]);
                data[n + i] = to255(p[1]);
                data[2 * n + i] = to255(p[0]);
            }
        }
        let out = self.det.run([1, 3, DET_SIZE, DET_SIZE], &data)?;
        if out.len() < 12 {
            return Err(anyhow!("unexpected face detector outputs"));
        }
        let view = |i: usize| -> Result<&[f32]> { Ok(&out[i]) };
        let mut faces = Vec::new();
        for (k, stride) in [8usize, 16, 32].into_iter().enumerate() {
            let (cls, obj, bbox, kps) = (view(k)?, view(3 + k)?, view(6 + k)?, view(9 + k)?);
            let cols = DET_SIZE / stride;
            let st = stride as f32;
            for (idx, (&c, &o)) in cls.iter().zip(obj.iter()).enumerate() {
                let score = (c.clamp(0.0, 1.0) * o.clamp(0.0, 1.0)).sqrt();
                if score < thr || idx * 4 + 3 >= bbox.len() || idx * 10 + 9 >= kps.len() {
                    continue;
                }
                let (r, cc) = ((idx / cols) as f32, (idx % cols) as f32);
                let b = &bbox[idx * 4..idx * 4 + 4];
                let cx = (cc + b[0]) * st;
                let cy = (r + b[1]) * st;
                let w = b[2].exp() * st;
                let h = b[3].exp() * st;
                let mut lm = [[0f32; 2]; 5];
                for (j, l) in lm.iter_mut().enumerate() {
                    *l = [(kps[idx * 10 + 2 * j] + cc) * st / s, (kps[idx * 10 + 2 * j + 1] + r) * st / s];
                }
                faces.push(Face { rect: [(cx - w / 2.0) / s, (cy - h / 2.0) / s, w / s, h / s], kps: lm, score });
            }
        }
        Ok(nms(faces, 0.3))
    }

    /// L2-normalised identity embedding of a detected face.
    pub fn embed(&self, img: &Img, f: &Face) -> Result<Vec<f32>> {
        let crop = align(img, &f.kps);
        let n = REC_SIZE * REC_SIZE;
        let mut data = vec![0f32; 3 * n];
        for (i, p) in crop.px.iter().enumerate() {
            data[i] = to255(p[0]);
            data[n + i] = to255(p[1]);
            data[2 * n + i] = to255(p[2]);
        }
        let mut v = self.rec.run([1, 3, REC_SIZE, REC_SIZE], &data)?.swap_remove(0);
        normalize(&mut v);
        Ok(v)
    }
}

fn to255(v: f32) -> f32 {
    v.clamp(0.0, 1.0) * 255.0
}

fn normalize(v: &mut [f32]) {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-6);
    v.iter_mut().for_each(|x| *x /= n);
}

pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn iou(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    let x0 = a[0].max(b[0]);
    let y0 = a[1].max(b[1]);
    let x1 = (a[0] + a[2]).min(b[0] + b[2]);
    let y1 = (a[1] + a[3]).min(b[1] + b[3]);
    let inter = (x1 - x0).max(0.0) * (y1 - y0).max(0.0);
    let uni = a[2] * a[3] + b[2] * b[3] - inter;
    if uni <= 0.0 { 0.0 } else { inter / uni }
}

fn nms(mut faces: Vec<Face>, thr: f32) -> Vec<Face> {
    faces.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut keep: Vec<Face> = Vec::new();
    for f in faces {
        if keep.iter().all(|k| iou(&k.rect, &f.rect) <= thr) {
            keep.push(f);
        }
    }
    keep
}

/// Warp the face to the 112×112 layout SFace was trained on (similarity
/// transform fitted to the five landmarks).
fn align(img: &Img, kps: &[[f32; 2]; 5]) -> Img {
    const DST: [[f32; 2]; 5] = [[38.2946, 51.6963], [73.5318, 51.5014], [56.0252, 71.7366], [41.5493, 92.3655], [70.7299, 92.2041]];
    let mean = |p: &[[f32; 2]; 5]| {
        let s = p.iter().fold([0f32; 2], |a, q| [a[0] + q[0], a[1] + q[1]]);
        [s[0] / 5.0, s[1] / 5.0]
    };
    let (ms, md) = (mean(kps), mean(&DST));
    let (mut num_a, mut num_b, mut den) = (0f32, 0f32, 0f32);
    for (p, q) in kps.iter().zip(DST.iter()) {
        let (px, py) = (p[0] - ms[0], p[1] - ms[1]);
        let (qx, qy) = (q[0] - md[0], q[1] - md[1]);
        num_a += px * qx + py * qy;
        num_b += px * qy - py * qx;
        den += px * px + py * py;
    }
    let (a, b) = if den > 1e-6 { (num_a / den, num_b / den) } else { (1.0, 0.0) };
    // q = [a -b; b a] p + t  →  p = M⁻¹ (q - t)
    let t = [md[0] - (a * ms[0] - b * ms[1]), md[1] - (b * ms[0] + a * ms[1])];
    let k = 1.0 / (a * a + b * b).max(1e-9);
    let mut out = Img::new(REC_SIZE, REC_SIZE);
    for v in 0..REC_SIZE {
        for u in 0..REC_SIZE {
            let (qx, qy) = (u as f32 - t[0], v as f32 - t[1]);
            let sx = k * (a * qx + b * qy);
            let sy = k * (-b * qx + a * qy);
            out.px[v * REC_SIZE + u] = img.sample_clamped(sx + 0.5, sy + 0.5);
        }
    }
    out
}

// ------------------------------------------------------------------ project data

/// Where a person's face is at one moment (source seconds, rect relative to
/// the source frame: 0..1).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FaceSample {
    pub t: f64,
    pub r: [f32; 4],
}

/// Everything known about one person in the clip.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Person {
    pub id: u32,
    pub name: String,
    pub samples: Vec<FaceSample>,
    /// Sample used for the thumbnail (biggest, most confident face).
    pub best: FaceSample,
}

impl Person {
    /// Face rect at source time `t`, if the person is on screen then.
    pub fn at(&self, t: f64, gap: f64, still: bool) -> Option<[f32; 4]> {
        let s = &self.samples;
        if s.is_empty() {
            return None;
        }
        if still {
            return Some(s[0].r);
        }
        let i = s.partition_point(|x| x.t <= t);
        let hold = gap * 0.75;
        match (i.checked_sub(1).map(|j| s[j]), s.get(i).copied()) {
            (Some(a), Some(b)) if b.t - a.t <= gap * 2.5 => {
                let f = ((t - a.t) / (b.t - a.t).max(1e-9)) as f32;
                Some(std::array::from_fn(|k| a.r[k] + (b.r[k] - a.r[k]) * f))
            }
            (Some(a), _) if t - a.t <= hold => Some(a.r),
            (_, Some(b)) if b.t - t <= hold => Some(b.r),
            _ => None,
        }
    }

    pub fn seconds(&self, gap: f64) -> f64 {
        self.samples.len() as f64 * gap
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FaceMode {
    /// Blur a single chosen person.
    #[default]
    One,
    /// Blur every chosen person.
    Selected,
    /// Blur everybody except the chosen people.
    AllExcept,
}

impl FaceMode {
    pub const ALL: [FaceMode; 3] = [FaceMode::One, FaceMode::Selected, FaceMode::AllExcept];
    pub fn label(self) -> &'static str {
        match self {
            FaceMode::One => "1 · Blur one face",
            FaceMode::Selected => "2 · Blur the faces I pick",
            FaceMode::AllExcept => "3 · Blur all faces except the ones I pick",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlurStyle {
    #[default]
    Blur,
    Pixelate,
    Solid,
}

impl BlurStyle {
    pub const ALL: [BlurStyle; 3] = [BlurStyle::Blur, BlurStyle::Pixelate, BlurStyle::Solid];
    pub fn label(self) -> &'static str {
        match self {
            BlurStyle::Blur => "Blur",
            BlurStyle::Pixelate => "Pixelate",
            BlurStyle::Solid => "Solid colour",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FaceBlur {
    pub enabled: bool,
    pub mode: FaceMode,
    /// Person blurred in mode One.
    pub one: Option<u32>,
    /// People ticked in modes Selected / AllExcept.
    pub picked: Vec<u32>,
    pub style: BlurStyle,
    /// 0..100
    pub strength: f32,
    /// Grow the face box (%).
    pub expand: f32,
    /// Soft edge (% of the face size).
    pub feather: f32,
    pub color: [f32; 4],
    /// Seconds between analysed frames.
    pub step: f64,
    pub still: bool,
    pub people: Vec<Person>,
    /// Changes on every analysis (cache key).
    pub rev: u64,
}

impl Default for FaceBlur {
    fn default() -> Self {
        FaceBlur {
            enabled: true,
            mode: FaceMode::Selected,
            one: None,
            picked: Vec::new(),
            style: BlurStyle::Blur,
            strength: 60.0,
            expand: 25.0,
            feather: 30.0,
            color: [0.0, 0.0, 0.0, 1.0],
            step: 0.1,
            still: false,
            people: Vec::new(),
            rev: 0,
        }
    }
}

impl FaceBlur {
    pub fn blurs(&self, id: u32) -> bool {
        match self.mode {
            FaceMode::One => self.one == Some(id),
            FaceMode::Selected => self.picked.contains(&id),
            FaceMode::AllExcept => !self.picked.contains(&id),
        }
    }

    /// Face rects (0..1) to hide at source time `t`.
    pub fn rects(&self, t: f64) -> Vec<[f32; 4]> {
        if !self.enabled {
            return Vec::new();
        }
        self.people.iter().filter(|p| self.blurs(p.id)).filter_map(|p| p.at(t, self.step, self.still)).collect()
    }

    /// Settings that change the picture (for render caching).
    pub fn key(&self) -> String {
        format!("{}:{:?}{:?}{:?}{:?}{:?}{}{}{}{:?}", self.rev, self.mode, self.one, self.picked, self.style, self.color, self.strength, self.expand, self.feather, self.enabled)
    }
}

/// Hide the faces at `rects` (relative 0..1) in `img`.
pub fn apply(img: &mut Img, rects: &[[f32; 4]], fb: &FaceBlur) {
    let (w, h) = (img.w as f32, img.h as f32);
    for r in rects {
        let (fw, fh) = (r[2] * w, r[3] * h);
        if fw < 1.0 || fh < 1.0 {
            continue;
        }
        let grow = 1.0 + fb.expand.max(0.0) / 100.0;
        let (cx, cy) = ((r[0] + r[2] / 2.0) * w, (r[1] + r[3] / 2.0) * h);
        // faces are taller than wide; an ellipse a bit taller than the box
        let (rx, ry) = (fw * grow / 2.0, fh * grow * 1.1 / 2.0);
        let soft = (fb.feather.clamp(0.0, 100.0) / 100.0).max(0.02);
        let pad = (rx.max(ry) * 0.6).ceil();
        let x0 = ((cx - rx - pad).floor().max(0.0)) as usize;
        let y0 = ((cy - ry - pad).floor().max(0.0)) as usize;
        let x1 = ((cx + rx + pad).ceil().min(w)) as usize;
        let y1 = ((cy + ry + pad).ceil().min(h)) as usize;
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        let (cw, ch) = (x1 - x0, y1 - y0);
        let mut patch = Img::new(cw, ch);
        for y in 0..ch {
            let row = (y0 + y) * img.w;
            patch.px[y * cw..(y + 1) * cw].copy_from_slice(&img.px[row + x0..row + x1]);
        }
        let k = fb.strength.clamp(0.0, 100.0) / 100.0;
        let fx: Box<dyn Fn(usize, usize) -> Px> = match fb.style {
            BlurStyle::Blur => {
                let mut b = patch.clone();
                let sigma = (fw.max(fh) * (0.04 + 0.22 * k)).max(1.0);
                crate::img::gaussian_blur(&mut b, sigma, sigma);
                Box::new(move |x, y| b.px[y * cw + x])
            }
            BlurStyle::Pixelate => {
                let cell = ((fw.max(fh) * (0.04 + 0.16 * k)).round() as usize).max(2);
                let (gw, gh) = (cw.div_ceil(cell), ch.div_ceil(cell));
                let mut avg = vec![[0f32; 4]; gw * gh];
                let mut cnt = vec![0f32; gw * gh];
                for y in 0..ch {
                    for x in 0..cw {
                        let g = (y / cell) * gw + x / cell;
                        let p = patch.px[y * cw + x];
                        for i in 0..4 {
                            avg[g][i] += p[i];
                        }
                        cnt[g] += 1.0;
                    }
                }
                for (a, n) in avg.iter_mut().zip(&cnt) {
                    a.iter_mut().for_each(|v| *v /= n.max(1.0));
                }
                Box::new(move |x, y| avg[(y / cell) * gw + x / cell])
            }
            BlurStyle::Solid => {
                let c = fb.color;
                let col = [c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]];
                Box::new(move |_, _| col)
            }
        };
        for y in 0..ch {
            for x in 0..cw {
                let dx = (x0 + x) as f32 + 0.5 - cx;
                let dy = (y0 + y) as f32 + 0.5 - cy;
                let d = ((dx / rx).powi(2) + (dy / ry).powi(2)).sqrt();
                // 1 inside, fading to 0 over `soft` beyond the ellipse
                let m = (1.0 - (d - 1.0) / soft).clamp(0.0, 1.0);
                if m <= 0.0 {
                    continue;
                }
                let m = m * m * (3.0 - 2.0 * m);
                let e = fx(x, y);
                let o = &mut img.px[(y0 + y) * img.w + x0 + x];
                for i in 0..4 {
                    o[i] += (e[i] - o[i]) * m;
                }
            }
        }
    }
}

// ------------------------------------------------------------------ analysis

#[derive(Default)]
pub struct JobState {
    pub progress: f32,
    pub status: String,
    pub done: bool,
    pub error: Option<String>,
    pub result: Option<(Vec<Person>, f64, bool)>,
}

pub struct FaceJob {
    pub clip: crate::model::Id,
    pub state: Arc<parking_lot::Mutex<JobState>>,
    pub cancel: Arc<AtomicBool>,
}

#[derive(Clone, Debug)]
pub struct AnalyseOptions {
    /// Analysed frames per second.
    pub rate: f64,
    /// Detection confidence 0..1.
    pub threshold: f32,
}

impl Default for AnalyseOptions {
    fn default() -> Self {
        AnalyseOptions { rate: 10.0, threshold: 0.6 }
    }
}

impl FaceJob {
    /// Analyse source seconds `range` of `path` in the background.
    pub fn start(clip: crate::model::Id, path: PathBuf, still: bool, range: (f64, f64), natural_w: f32, opt: AnalyseOptions) -> FaceJob {
        let state = Arc::new(parking_lot::Mutex::new(JobState { status: "Starting…".into(), ..Default::default() }));
        let cancel = Arc::new(AtomicBool::new(false));
        let (st, cn) = (state.clone(), cancel.clone());
        std::thread::spawn(move || {
            let r = (|| -> Result<(Vec<Person>, f64, bool)> {
                if !models_ready() {
                    st.lock().status = "Downloading the face models (38 MB, once)…".into();
                    ensure_models(&|f| st.lock().progress = f * 0.2)?;
                }
                st.lock().status = "Loading the face models…".into();
                let engine = Engine::load()?;
                let mut dec = crate::media::VideoDecoder::open(&path, still)?;
                let step_px = ((natural_w / 1280.0).floor() as usize).clamp(1, 4);
                let base = if models_ready() { st.lock().progress } else { 0.0 };
                let report = |f: f32, people: usize| {
                    let mut s = st.lock();
                    s.progress = base + (1.0 - base) * f;
                    s.status = format!("Looking for faces… {} {} found", people, if people == 1 { "person" } else { "people" });
                };
                let mut frames = |t: f64| dec.frame_at(t, step_px);
                analyse(&engine, &mut frames, range, still, &opt, &cn, &report)
            })();
            let mut s = st.lock();
            match r {
                Ok(v) => s.result = Some(v),
                Err(e) => s.error = Some(format!("{e:#}")),
            }
            s.done = true;
        });
        FaceJob { clip, state, cancel }
    }
}

struct Track {
    person: usize,
    rect: [f32; 4],
    last: usize,
    last_embed: f64,
}

struct Ident {
    sum: Vec<f32>,
    mean: Vec<f32>,
    samples: Vec<FaceSample>,
    best: (f32, FaceSample),
    score: f32,
}

impl Ident {
    fn add_embed(&mut self, e: &[f32]) {
        if self.sum.is_empty() {
            self.sum = vec![0.0; e.len()];
        }
        self.sum.iter_mut().zip(e).for_each(|(s, x)| *s += x);
        self.mean = self.sum.clone();
        normalize(&mut self.mean);
    }
}

/// Follow and recognise the faces of a clip. `frames(t)` returns the frame at
/// source second `t`. Returns (people, seconds between samples, still).
pub fn analyse(
    engine: &Engine,
    frames: &mut dyn FnMut(f64) -> Option<Arc<Img>>,
    range: (f64, f64),
    still: bool,
    opt: &AnalyseOptions,
    cancel: &AtomicBool,
    report: &dyn Fn(f32, usize),
) -> Result<(Vec<Person>, f64, bool)> {
    let step = 1.0 / opt.rate.clamp(1.0, 60.0);
    let (a, b) = (range.0.min(range.1), range.0.max(range.1));
    let count = if still { 1 } else { (((b - a) / step).ceil() as usize).max(1) };
    let mut ids: Vec<Ident> = Vec::new();
    let mut tracks: Vec<Track> = Vec::new();
    for i in 0..count {
        if cancel.load(Ordering::Relaxed) {
            return Err(anyhow!("cancelled"));
        }
        let t = if still { 0.0 } else { (a + (i as f64 + 0.5) * step).min(b) };
        let Some(img) = frames(t) else { continue };
        let (w, h) = (img.w as f32, img.h as f32);
        let faces = engine.detect(&img, opt.threshold)?;
        // match to the faces seen in the previous sample by overlap
        let mut pairs: Vec<(f32, usize, usize)> = Vec::new();
        for (fi, f) in faces.iter().enumerate() {
            for (ti, tr) in tracks.iter().enumerate() {
                if tr.last + 1 >= i {
                    let o = iou(&f.rect, &tr.rect);
                    if o > 0.25 {
                        pairs.push((o, fi, ti));
                    }
                }
            }
        }
        pairs.sort_by(|x, y| y.0.total_cmp(&x.0));
        let mut face_track: Vec<Option<usize>> = vec![None; faces.len()];
        let mut used = vec![false; tracks.len()];
        for (_, fi, ti) in pairs {
            if face_track[fi].is_none() && !used[ti] {
                face_track[fi] = Some(ti);
                used[ti] = true;
            }
        }
        // people already claimed in this frame
        let mut taken: Vec<usize> = face_track.iter().flatten().map(|&ti| tracks[ti].person).collect();
        for (fi, f) in faces.iter().enumerate() {
            let person = match face_track[fi] {
                Some(ti) => {
                    let tr = &mut tracks[ti];
                    tr.rect = f.rect;
                    tr.last = i;
                    if t - tr.last_embed >= 1.0 && f.rect[2] >= 24.0 {
                        tr.last_embed = t;
                        let e = engine.embed(&img, f)?;
                        ids[tr.person].add_embed(&e);
                    }
                    tr.person
                }
                None => {
                    let e = engine.embed(&img, f)?;
                    let best = ids
                        .iter()
                        .enumerate()
                        .filter(|(pi, id)| !taken.contains(pi) && !id.mean.is_empty())
                        .map(|(pi, id)| (pi, cosine(&id.mean, &e)))
                        .max_by(|x, y| x.1.total_cmp(&y.1));
                    let pi = match best {
                        Some((pi, sim)) if sim >= SAME_PERSON => pi,
                        _ => {
                            ids.push(Ident { sum: Vec::new(), mean: Vec::new(), samples: Vec::new(), best: (0.0, FaceSample { t, r: [0.0; 4] }), score: 0.0 });
                            ids.len() - 1
                        }
                    };
                    ids[pi].add_embed(&e);
                    taken.push(pi);
                    tracks.push(Track { person: pi, rect: f.rect, last: i, last_embed: t });
                    pi
                }
            };
            let s = FaceSample { t, r: [f.rect[0] / w, f.rect[1] / h, f.rect[2] / w, f.rect[3] / h] };
            let id = &mut ids[person];
            id.samples.push(s);
            id.score = id.score.max(f.score);
            let q = f.score * f.rect[2] * f.rect[3];
            if q > id.best.0 {
                id.best = (q, s);
            }
        }
        tracks.retain(|tr| tr.last + 2 >= i);
        report((i + 1) as f32 / count as f32, ids.len());
    }
    // drop one-off false detections
    let mut people: Vec<Person> = ids
        .into_iter()
        .filter(|id| still || id.samples.len() >= 3 || id.score >= 0.85)
        .map(|id| {
            let mut samples = id.samples;
            samples.sort_by(|x, y| x.t.total_cmp(&y.t));
            Person { id: 0, name: String::new(), samples, best: id.best.1 }
        })
        .collect();
    // order: most screen time first, then left to right
    people.sort_by(|x, y| y.samples.len().cmp(&x.samples.len()).then(x.best.r[0].total_cmp(&y.best.r[0])));
    for (i, p) in people.iter_mut().enumerate() {
        p.id = i as u32 + 1;
        p.name = format!("Person {}", i + 1);
    }
    Ok((people, step, still))
}

/// Square face thumbnails (RGBA8, `size`²) for the people of a clip.
pub fn thumbnails(path: &Path, still: bool, people: &[(u32, FaceSample)], size: usize) -> Vec<(u32, Vec<u8>)> {
    let Ok(mut dec) = crate::media::VideoDecoder::open(path, still) else { return Vec::new() };
    let mut out = Vec::new();
    for (id, s) in people {
        let Some(img) = dec.frame_at(s.t, 1) else { continue };
        let (w, h) = (img.w as f32, img.h as f32);
        let side = (s.r[2] * w).max(s.r[3] * h) * 1.5;
        let (cx, cy) = ((s.r[0] + s.r[2] / 2.0) * w, (s.r[1] + s.r[3] / 2.0) * h);
        let mut t = Img::new(size, size);
        for y in 0..size {
            for x in 0..size {
                let sx = cx - side / 2.0 + (x as f32 + 0.5) / size as f32 * side;
                let sy = cy - side / 2.0 + (y as f32 + 0.5) / size as f32 * side;
                t.px[y * size + x] = img.sample_clamped(sx, sy);
            }
        }
        out.push((*id, t.to_rgba8()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn models() -> Option<(PathBuf, PathBuf)> {
        let d = PathBuf::from(std::env::var("FACE_DIR").ok()?);
        Some((d.join(DETECTOR.file), d.join(RECOGNIZER.file)))
    }

    fn load(path: &str) -> Arc<Img> {
        crate::media::VideoDecoder::open(Path::new(path), true).unwrap().frame_at(0.0, 1).unwrap()
    }

    #[test]
    fn person_interpolates_and_disappears() {
        let s = |t: f64, x: f32| FaceSample { t, r: [x, 0.1, 0.1, 0.1] };
        let p = Person { id: 1, name: "a".into(), samples: vec![s(0.0, 0.0), s(0.1, 0.2), s(1.0, 0.5)], best: s(0.0, 0.0) };
        let r = p.at(0.05, 0.1, false).unwrap();
        assert!((r[0] - 0.1).abs() < 1e-4);
        assert!(p.at(0.5, 0.1, false).is_none(), "gap of 0.9 s: the face left");
        assert!(p.at(1.05, 0.1, false).is_some(), "held briefly after the last sample");
        assert!(p.at(2.0, 0.1, false).is_none());
    }

    #[test]
    fn modes_pick_the_right_people() {
        let s = FaceSample { t: 0.0, r: [0.1, 0.1, 0.2, 0.2] };
        let person = |id| Person { id, name: String::new(), samples: vec![s], best: s };
        let mut fb = FaceBlur { people: vec![person(1), person(2), person(3)], still: true, ..Default::default() };
        fb.mode = FaceMode::One;
        fb.one = Some(2);
        assert_eq!(fb.rects(0.0).len(), 1);
        fb.mode = FaceMode::Selected;
        fb.picked = vec![1, 3];
        assert_eq!(fb.rects(0.0).len(), 2);
        fb.mode = FaceMode::AllExcept;
        assert_eq!(fb.rects(0.0).len(), 1);
        fb.enabled = false;
        assert!(fb.rects(0.0).is_empty());
    }

    #[test]
    fn blur_stays_inside_the_face() {
        // checkerboard: blurring flattens it inside the ellipse only
        let mut img = Img::new(200, 200);
        for y in 0..200 {
            for x in 0..200 {
                let v = if (x / 2 + y / 2) % 2 == 0 { 1.0 } else { 0.0 };
                img.px[y * 200 + x] = [v, v, v, 1.0];
            }
        }
        let orig = img.clone();
        for style in BlurStyle::ALL {
            let mut im = orig.clone();
            let fb = FaceBlur { style, ..Default::default() };
            apply(&mut im, &[[0.4, 0.4, 0.2, 0.2]], &fb);
            let c = im.get(100, 100)[0];
            match style {
                BlurStyle::Solid => assert!(c < 0.01),
                _ => {
                    let var: f32 = (95..105).map(|x| (im.get(x, 100)[0] - 0.5).abs()).sum::<f32>() / 10.0;
                    assert!(var < 0.2, "{style:?} centre still sharp: {var}");
                }
            }
            assert_eq!(im.get(5, 5), orig.get(5, 5), "{style:?} touched the corner");
            assert_eq!(im.get(100, 20), orig.get(100, 20), "{style:?} leaked above the face");
        }
    }

    /// Needs FACE_DIR with both models and FACE_IMG (group photo) / FACE_IMG2.
    #[test]
    #[ignore]
    fn detects_and_recognises() {
        let Some((d, r)) = models() else { return };
        let e = Engine::load_from(&d, &r).unwrap();
        let img = load(&std::env::var("FACE_IMG").unwrap());
        let t = std::time::Instant::now();
        let faces = e.detect(&img, 0.6).unwrap();
        println!("detect {:?}: {} faces", t.elapsed(), faces.len());
        for f in &faces {
            println!("  {:?} {:.2}", f.rect.map(|v| v as i32), f.score);
        }
        let want: usize = std::env::var("FACE_COUNT").ok().and_then(|v| v.parse().ok()).unwrap_or(6);
        assert_eq!(faces.len(), want);
        // eyes above the mouth, inside the box
        for f in &faces {
            assert!(f.kps[0][1] < f.kps[3][1] && f.kps[0][0] < f.kps[1][0]);
        }
        let t = std::time::Instant::now();
        let embs: Vec<Vec<f32>> = faces.iter().map(|f| e.embed(&img, f).unwrap()).collect();
        println!("embed {:?} each", t.elapsed() / faces.len() as u32);
        // same person in a shifted + scaled copy of the photo
        let moved = img.resized(img.w * 3 / 4, img.h * 3 / 4);
        let faces2 = e.detect(&moved, 0.6).unwrap();
        assert_eq!(faces2.len(), want);
        for f in &faces2 {
            let em = e.embed(&moved, f).unwrap();
            let sims: Vec<f32> = embs.iter().map(|x| cosine(x, &em)).collect();
            let (bi, best) = sims.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap();
            let second = sims.iter().enumerate().filter(|(i, _)| *i != bi).map(|(_, s)| *s).fold(-1.0f32, f32::max);
            println!("  match {bi} {best:.2} (next {second:.2})");
            assert!(*best > 0.7 && second < SAME_PERSON, "best {best} second {second}");
            // matched the face at the same place
            let o = &faces[bi].rect;
            assert!((f.rect[0] / 0.75 - o[0]).abs() < 12.0);
        }
        // another photo: only the people really in both are matched
        // (FACE_SHARED, e.g. 1 for two crew portraits sharing one astronaut)
        if let Ok(p2) = std::env::var("FACE_IMG2") {
            let img2 = load(&p2);
            let mut matched = 0;
            for f in e.detect(&img2, 0.6).unwrap() {
                let em = e.embed(&img2, &f).unwrap();
                let best = embs.iter().map(|x| cosine(x, &em)).fold(-1.0f32, f32::max);
                println!("  other photo best {best:.2}");
                matched += (best >= SAME_PERSON) as usize;
            }
            let want: usize = std::env::var("FACE_SHARED").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
            assert_eq!(matched, want);
        }
    }

    /// The graphics card finds the same faces and the same identities as the
    /// CPU (`FACE_VIDEO`, a clip with people; `FACE_AT` seconds).
    #[test]
    fn gpu_and_cpu_find_the_same_faces() {
        let Some((d, r)) = models() else { return };
        let Ok(video) = std::env::var("FACE_VIDEO") else { return };
        crate::media::init();
        let mut dec = crate::media::VideoDecoder::open(Path::new(&video), false).unwrap();
        let at: f64 = std::env::var("FACE_AT").ok().and_then(|v| v.parse().ok()).unwrap_or(2.0);
        let mut img = dec.frame_at(at, 1).unwrap();
        // FACE_CROP=x,y,w,h: a part of the frame, enlarged to 640 wide
        if let Ok(c) = std::env::var("FACE_CROP") {
            let v: Vec<usize> = c.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            let (x0, y0, w, h) = (v[0], v[1], v[2], v[3]);
            let mut crop = Img::new(w, h);
            for y in 0..h {
                crop.px[y * w..(y + 1) * w].copy_from_slice(&img.px[(y0 + y) * img.w + x0..(y0 + y) * img.w + x0 + w]);
            }
            img = Arc::new(crop.resized(640, 640 * h / w));
        }
        let gpu = Engine::load_from(&d, &r).unwrap();
        if !gpu.on_gpu() {
            eprintln!("no graphics card: nothing to compare");
            return;
        }
        let cpu = Engine::load_cpu(&d, &r).unwrap();
        let time = |e: &Engine| {
            let t = std::time::Instant::now();
            let f = e.detect(&img, 0.5).unwrap();
            (f, t.elapsed())
        };
        let (fc, tc) = time(&cpu);
        let (fg, tg) = time(&gpu);
        eprintln!("{} faces; detection CPU {tc:?}, GPU {tg:?}", fc.len());
        assert!(!fc.is_empty(), "no face in the test frame");
        assert_eq!(fc.len(), fg.len());
        for (a, b) in fc.iter().zip(&fg) {
            assert!(a.rect.iter().zip(&b.rect).all(|(x, y)| (x - y).abs() < 0.5), "{:?} vs {:?}", a.rect, b.rect);
            assert!((a.score - b.score).abs() < 1e-3);
            let t = std::time::Instant::now();
            let ec = cpu.embed(&img, a).unwrap();
            let tc = t.elapsed();
            let t = std::time::Instant::now();
            let eg = gpu.embed(&img, b).unwrap();
            let tg = t.elapsed();
            let sim = cosine(&ec, &eg);
            eprintln!("  {:?}: same identity {sim:.5} (embed CPU {tc:?}, GPU {tg:?})", a.rect.map(|v| v as i32));
            assert!(sim > 0.999);
        }
    }

    /// A "video": photo A panning, a cut to photo B, back to A. The people of
    /// A must keep their identities after the cut.
    #[test]
    #[ignore]
    fn analysis_regroups_after_a_cut() {
        let Some((d, r)) = models() else { return };
        let e = Engine::load_from(&d, &r).unwrap();
        let a = load(&std::env::var("FACE_IMG").unwrap());
        let b = load(&std::env::var("FACE_IMG2").unwrap());
        let crop = |img: &Img, dx: usize| -> Arc<Img> {
            let (w, h) = (img.w - 80, img.h);
            let mut o = Img::new(w, h);
            for y in 0..h {
                o.px[y * w..(y + 1) * w].copy_from_slice(&img.px[y * img.w + dx..y * img.w + dx + w]);
            }
            Arc::new(o)
        };
        let mut frames = |t: f64| -> Option<Arc<Img>> {
            if t < 1.0 {
                Some(crop(&a, (t * 80.0) as usize))
            } else if t < 2.0 {
                Some(b.clone())
            } else {
                Some(crop(&a, 40))
            }
        };
        let opt = AnalyseOptions { rate: 5.0, threshold: 0.6 };
        let (people, step, _) = analyse(&e, &mut frames, (0.0, 3.0), false, &opt, &AtomicBool::new(false), &|_, _| {}).unwrap();
        let in_a: usize = std::env::var("FACE_COUNT").ok().and_then(|v| v.parse().ok()).unwrap_or(6);
        let both: Vec<&Person> = people.iter().filter(|p| p.samples.iter().any(|s| s.t < 1.0) && p.samples.iter().any(|s| s.t > 2.0)).collect();
        println!("{} people, {} seen before and after the cut", people.len(), both.len());
        assert_eq!(both.len(), in_a, "everyone in A is recognised after the cut");
        // only the people really in both photos show up during B
        let shared: usize = std::env::var("FACE_SHARED").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
        assert_eq!(both.iter().filter(|p| p.at(1.5, step, false).is_some()).count(), shared);
        let in_b = e.detect(&b, 0.6).unwrap().len();
        assert_eq!(people.len(), in_a + in_b - shared, "one identity per real person");
    }
}
