//! Point motion tracking (Mocha / AE tracker style): a pattern box is
//! followed from frame to frame with normalised cross-correlation and
//! sub-pixel refinement. Results drive other clips (attach) or stabilise.

use crate::img::Img;
use crate::model::{Clip, MediaItem, MediaKind};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TrackPoint {
    /// Clip-local time (s).
    pub t: f64,
    /// Position in the source frame, 0..1.
    pub x: f32,
    pub y: f32,
    /// Match confidence 0..1 (1 for points placed by hand).
    pub score: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tracker {
    pub name: String,
    /// Pattern box size, fraction of the source frame width.
    pub pattern: f32,
    /// Search radius, fraction of the source frame width.
    pub search: f32,
    pub points: Vec<TrackPoint>,
}

impl Default for Tracker {
    fn default() -> Self {
        Self { name: "Tracker 1".into(), pattern: 0.05, search: 0.05, points: Vec::new() }
    }
}

impl Tracker {
    /// Position at clip-local time `t` (linear between tracked frames, held at the ends).
    pub fn at(&self, t: f64) -> Option<[f32; 2]> {
        let pts = &self.points;
        let first = pts.first()?;
        if t <= first.t {
            return Some([first.x, first.y]);
        }
        let last = pts.last()?;
        if t >= last.t {
            return Some([last.x, last.y]);
        }
        let i = pts.partition_point(|p| p.t <= t);
        let (a, b) = (pts[i - 1], pts[i]);
        let k = ((t - a.t) / (b.t - a.t).max(1e-9)) as f32;
        Some([a.x + (b.x - a.x) * k, a.y + (b.y - a.y) * k])
    }

    /// Set (or replace) the point at `t`.
    pub fn set(&mut self, t: f64, x: f32, y: f32, score: f32) {
        let eps = 1e-4;
        if let Some(p) = self.points.iter_mut().find(|p| (p.t - t).abs() < eps) {
            *p = TrackPoint { t, x, y, score };
        } else {
            self.points.push(TrackPoint { t, x, y, score });
            self.points.sort_by(|a, b| a.t.partial_cmp(&b.t).unwrap());
        }
    }

    pub fn clear_after(&mut self, t: f64) {
        self.points.retain(|p| p.t <= t + 1e-4);
    }

    pub fn clear_before(&mut self, t: f64) {
        self.points.retain(|p| p.t >= t - 1e-4);
    }

    pub fn range(&self) -> Option<(f64, f64)> {
        Some((self.points.first()?.t, self.points.last()?.t))
    }
}

/// Grayscale analysis image.
pub struct Gray {
    pub w: usize,
    pub h: usize,
    pub px: Vec<f32>,
}

impl Gray {
    pub fn from_img(img: &Img, max_w: usize) -> Gray {
        let k = (max_w as f32 / img.w as f32).min(1.0);
        let (w, h) = (((img.w as f32 * k) as usize).max(8), ((img.h as f32 * k) as usize).max(8));
        let src = if w == img.w { img.clone() } else { img.resized(w, h) };
        let px = src.px.iter().map(|p| 0.299 * p[0] + 0.587 * p[1] + 0.114 * p[2]).collect();
        Gray { w, h, px }
    }

    fn get(&self, x: isize, y: isize) -> f32 {
        let x = x.clamp(0, self.w as isize - 1) as usize;
        let y = y.clamp(0, self.h as isize - 1) as usize;
        self.px[y * self.w + x]
    }
}

/// Find the template from `prev` (centred on `c`, half size `r`) inside `next`
/// within `search` pixels. Returns the new centre and the NCC score.
#[cfg(test)]
pub fn match_step(prev: &Gray, next: &Gray, c: [f32; 2], r: usize, search: usize) -> Option<([f32; 2], f32)> {
    match_step_on(prev, next, c, r, search, false)
}

/// `match_step`, scoring the offsets on the GPU when `gpu` (and it works).
pub fn match_step_on(prev: &Gray, next: &Gray, c: [f32; 2], r: usize, search: usize, gpu: bool) -> Option<([f32; 2], f32)> {
    let (cx, cy) = (c[0].round() as isize, c[1].round() as isize);
    let r = r.max(3) as isize;
    // template (mean-subtracted)
    let mut tpl = Vec::with_capacity(((2 * r + 1) * (2 * r + 1)) as usize);
    for dy in -r..=r {
        for dx in -r..=r {
            tpl.push(prev.get(cx + dx, cy + dy));
        }
    }
    let n = tpl.len() as f32;
    let mean = tpl.iter().sum::<f32>() / n;
    tpl.iter_mut().for_each(|v| *v -= mean);
    let tnorm = tpl.iter().map(|v| v * v).sum::<f32>().sqrt();
    if tnorm < 1e-3 {
        return None; // flat pattern: nothing to track
    }
    let s = search as isize;
    let side = (2 * s + 1) as usize;
    // small windows are quicker on the CPU than the round trip
    let work = side * side * tpl.len();
    let on_gpu = if gpu && work >= 4_000_000 { crate::gpu::track::scores(&tpl, tnorm, &next.px, next.w, next.h, (cx, cy), r as usize, search) } else { None };
    let scores: Vec<f32> = on_gpu.unwrap_or_else(|| {
        (0..side * side)
            .into_par_iter()
            .map(|i| {
                let ox = (i % side) as isize - s;
                let oy = (i / side) as isize - s;
                let (bx, by) = (cx + ox, cy + oy);
                let mut sum = 0.0;
                let mut win = Vec::with_capacity(tpl.len());
                for dy in -r..=r {
                    for dx in -r..=r {
                        let v = next.get(bx + dx, by + dy);
                        sum += v;
                        win.push(v);
                    }
                }
                let m = sum / n;
                let (mut num, mut den) = (0.0, 0.0);
                for (a, b) in tpl.iter().zip(win.iter()) {
                    let d = b - m;
                    num += a * d;
                    den += d * d;
                }
                if den < 1e-6 { -1.0 } else { num / (tnorm * den.sqrt()) }
            })
            .collect()
    });
    let (bi, best) = scores.iter().enumerate().fold((0, f32::MIN), |acc, (i, v)| if *v > acc.1 { (i, *v) } else { acc });
    let (bx, by) = ((bi % side) as isize, (bi / side) as isize);
    // sub-pixel: parabola through the neighbours
    let sub = |a: f32, b: f32, c: f32| {
        let d = a - 2.0 * b + c;
        if d.abs() < 1e-6 { 0.0 } else { (0.5 * (a - c) / d).clamp(-0.5, 0.5) }
    };
    let at = |x: isize, y: isize| -> f32 {
        if x < 0 || y < 0 || x >= side as isize || y >= side as isize { best } else { scores[y as usize * side + x as usize] }
    };
    let fx = sub(at(bx - 1, by), best, at(bx + 1, by));
    let fy = sub(at(bx, by - 1), best, at(bx, by + 1));
    let nx = cx as f32 + (bx - s) as f32 + fx + (c[0] - cx as f32);
    let ny = cy as f32 + (by - s) as f32 + fy + (c[1] - cy as f32);
    Some(([nx, ny], best))
}

/// Shared state of a running tracking job.
#[derive(Default)]
pub struct JobState {
    pub points: Vec<TrackPoint>,
    pub progress: f32,
    pub done: bool,
    pub message: Option<String>,
}

pub struct TrackJob {
    pub state: Arc<parking_lot::Mutex<JobState>>,
    pub cancel: Arc<AtomicBool>,
    pub clip: crate::model::Id,
    pub tracker: usize,
}

impl TrackJob {
    /// Track `tracker` of `clip` from clip-local time `t0` to the clip's end
    /// (or start when `forward` is false), one frame per `frame_dur`.
    pub fn start(clip: &Clip, media: &MediaItem, tracker_idx: usize, t0: f64, forward: bool, frame_dur: f64) -> Option<TrackJob> {
        let tr = clip.trackers.get(tracker_idx)?.clone();
        let p0 = tr.at(t0)?;
        let state = Arc::new(parking_lot::Mutex::new(JobState::default()));
        let cancel = Arc::new(AtomicBool::new(false));
        let (st, cn) = (state.clone(), cancel.clone());
        let clip_c = clip.clone();
        let media = media.clone();
        std::thread::spawn(move || {
            let msg = run(&clip_c, &media, &tr, p0, t0, forward, frame_dur, &st, &cn);
            let mut s = st.lock();
            s.done = true;
            s.message = msg;
        });
        Some(TrackJob { state, cancel, clip: clip.id, tracker: tracker_idx })
    }
}

#[allow(clippy::too_many_arguments)]
fn run(clip: &Clip, media: &MediaItem, tr: &Tracker, p0: [f32; 2], t0: f64, forward: bool, dt: f64, st: &parking_lot::Mutex<JobState>, cancel: &AtomicBool) -> Option<String> {
    if media.kind == MediaKind::Image {
        return Some("Still images don't move — nothing to track".into());
    }
    let mut dec = match crate::media::VideoDecoder::open(&media.path, false) {
        Ok(d) => d,
        Err(e) => return Some(format!("Can't open video: {e}")),
    };
    const AW: usize = 960;
    let step = ((media.width as usize) / AW).clamp(1, 4);
    let frame = |dec: &mut crate::media::VideoDecoder, local: f64| -> Option<Gray> {
        let src_t = clip.source_time(clip.start + local).clamp(0.0, media.duration);
        dec.frame_at(src_t, step).map(|f| Gray::from_img(&f, AW))
    };
    let mut prev = frame(&mut dec, t0)?;
    // the window scores on the GPU when it is chosen (falls back per frame)
    let gpu = crate::hwaccel::ai_on_gpu();
    let mut pos = [p0[0] * prev.w as f32, p0[1] * prev.h as f32];
    let r = ((tr.pattern * prev.w as f32) / 2.0).round().max(3.0) as usize;
    let search = (tr.search * prev.w as f32).round().clamp(2.0, 96.0) as usize;
    let end = if forward { clip.duration } else { 0.0 };
    let total = ((end - t0).abs() / dt).ceil().max(1.0);
    let mut t = t0;
    let mut i = 0.0;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Some("Tracking stopped".into());
        }
        t += if forward { dt } else { -dt };
        if (forward && t > end - 1e-6) || (!forward && t < -1e-6) {
            return None;
        }
        i += 1.0;
        let Some(next) = frame(&mut dec, t) else { return Some("Couldn't decode a frame".into()) };
        let Some((np, score)) = match_step_on(&prev, &next, pos, r, search, gpu) else {
            return Some("The pattern is too flat to track — pick a spot with detail".into());
        };
        if score < 0.45 {
            return Some(format!("Track lost at {t:.2}s (match {:.0}%) — adjust the box and track again", score * 100.0));
        }
        pos = np;
        {
            let mut s = st.lock();
            s.points.push(TrackPoint { t, x: pos[0] / next.w as f32, y: pos[1] / next.h as f32, score });
            s.progress = (i / total) as f32;
        }
        prev = next;
    }
}

/// Project-pixel position of a tracked source point for clip `c` at timeline time `t`.
pub fn to_project(p: &crate::model::Project, c: &Clip, t: f64, q: [f32; 2]) -> Option<[f32; 2]> {
    let (xf, nw, nh) = crate::render::Renderer::layer_xform(p, c, t)?;
    Some(xf.forward([(q[0] - 0.5) * nw, (q[1] - 0.5) * nh]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Clip;

    fn scene(ox: f32, oy: f32) -> Gray {
        let (w, h) = (160, 90);
        let mut px = vec![0.0; w * h];
        for y in 0..h {
            for x in 0..w {
                let (u, v) = (x as f32 - ox, y as f32 - oy);
                // textured blob + background texture
                let blob = (-((u - 60.0).powi(2) + (v - 40.0).powi(2)) / 40.0).exp();
                let tex = 0.1 * ((x as f32 * 0.7).sin() * (y as f32 * 0.5).cos());
                px[y * w + x] = blob + tex + 0.05 * ((u * 0.9).sin() + (v * 1.3).cos()) * blob;
            }
        }
        Gray { w, h, px }
    }

    #[test]
    fn follows_a_moving_pattern_with_subpixel_accuracy() {
        let a = scene(0.0, 0.0);
        let b = scene(3.4, -2.2);
        let (p, score) = match_step(&a, &b, [60.0, 40.0], 8, 8).unwrap();
        assert!(score > 0.8, "{score}");
        assert!((p[0] - 63.4).abs() < 0.6 && (p[1] - 37.8).abs() < 0.6, "{p:?}");
    }

    #[test]
    fn gpu_window_scores_match_the_cpu() {
        if !crate::gpu::track::available() {
            eprintln!("no GPU: skipped");
            return;
        }
        // a 960-wide frame of the stock clip when there, else the synthetic scene
        let video = std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Videos/mixkit-crowds-of-people-cross-a-street-junction-4401-hd-ready.mp4");
        let frames = crate::media::VideoDecoder::open(&video, false).ok().and_then(|mut d| Some((Gray::from_img(&*d.frame_at(2.0, 1)?, 960), Gray::from_img(&*d.frame_at(2.04, 1)?, 960))));
        let (a, b) = frames.unwrap_or_else(|| (scene(0.0, 0.0), scene(3.4, -2.2)));
        let pts = [[a.w as f32 * 0.4, a.h as f32 * 0.5], [a.w as f32 * 0.7, a.h as f32 * 0.3], [3.0, 2.0], [a.w as f32 - 2.0, a.h as f32 - 1.0]];
        for &(r, search) in &[(15usize, 48usize), (24, 96), (40, 96)] {
            for &c in &pts {
                let t0 = std::time::Instant::now();
                let cpu = match_step_on(&a, &b, c, r, search, false);
                let tc = t0.elapsed();
                let t0 = std::time::Instant::now();
                let gpu = match_step_on(&a, &b, c, r, search, true);
                let tg = t0.elapsed();
                match (cpu, gpu) {
                    (Some((pc, sc)), Some((pg, sg))) => {
                        eprintln!("r {r} search {search} at {c:?}: cpu {pc:?} {sc:.4} ({tc:?}) gpu {pg:?} {sg:.4} ({tg:?})");
                        assert!((sc - sg).abs() < 1e-3, "score {sc} vs {sg}");
                        assert!((pc[0] - pg[0]).abs() < 0.05 && (pc[1] - pg[1]).abs() < 0.05, "{pc:?} vs {pg:?}");
                    }
                    (None, None) => {}
                    other => panic!("cpu and gpu disagree: {other:?}"),
                }
            }
        }
    }

    /// End to end on a real video: a textured square moves 40 px/s to the right.
    #[test]
    fn tracks_a_generated_video() {
        let dir = std::env::temp_dir().join(format!("ms-track-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("moving.mp4");
        let ok = crate::platform::ffmpeg()
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "color=c=0x404040:s=320x180:d=2:r=25", "-f", "lavfi", "-i", "testsrc2=s=48x48:d=2:r=25"])
            .args(["-filter_complex", "[0][1]overlay=x='60+40*t':y=60,format=yuv420p", "-c:v", "libx264", "-crf", "12"])
            .arg(&path)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            eprintln!("ffmpeg not available; skipping");
            return;
        }
        crate::media::init();
        let media = crate::media::probe(&path).unwrap();
        let clip = Clip::new(1, "v", crate::model::ClipSource::Media(media.id), 0.0, media.duration);
        let mut tr = Tracker { pattern: 0.12, search: 0.04, ..Default::default() };
        // square centre at t=0: (60+24, 60+24) in a 320x180 frame
        tr.set(0.0, 84.0 / 320.0, 84.0 / 180.0, 1.0);
        let st = parking_lot::Mutex::new(JobState::default());
        let msg = run(&clip, &media, &tr, [84.0 / 320.0, 84.0 / 180.0], 0.0, true, 0.04, &st, &AtomicBool::new(false));
        let pts = std::mem::take(&mut st.lock().points);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(msg.is_none(), "{msg:?}");
        let last = pts.last().expect("tracked points");
        let expect_x = (84.0 + 40.0 * last.t) / 320.0;
        assert!((last.x - expect_x as f32).abs() * 320.0 < 1.5, "x {} vs {} at {}", last.x * 320.0, expect_x * 320.0, last.t);
        assert!((last.y * 180.0 - 84.0).abs() < 1.5, "y {}", last.y * 180.0);
    }

    #[test]
    fn interpolates_points() {
        let mut t = Tracker::default();
        t.set(0.0, 0.1, 0.1, 1.0);
        t.set(1.0, 0.3, 0.5, 1.0);
        let p = t.at(0.5).unwrap();
        assert!((p[0] - 0.2).abs() < 1e-5 && (p[1] - 0.3).abs() < 1e-5);
        assert_eq!(t.at(5.0).unwrap(), [0.3, 0.5]);
        t.clear_after(0.5);
        assert_eq!(t.points.len(), 1);
    }
}
