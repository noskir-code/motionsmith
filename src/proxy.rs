//! Proxy media: lighter copies of big videos for smooth editing.
//!
//! A proxy is a smaller H.264 file with a short GOP and no B-frames (fast to
//! decode and to seek), made in the background with the `ffmpeg` program and
//! kept in a cache folder. When proxies are on, the Monitor, timeline playback
//! and library previews decode the proxy; exports, face analysis and tracking
//! always use the original file.

use crate::model::{MediaItem, MediaKind, Project};
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

// ------------------------------------------------------------------ settings

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProxySize {
    /// 540 lines high.
    #[default]
    P540,
    P720,
    /// Half the original size.
    Half,
    /// A quarter of the original size.
    Quarter,
}

impl ProxySize {
    pub const ALL: [ProxySize; 4] = [ProxySize::P540, ProxySize::P720, ProxySize::Half, ProxySize::Quarter];
    pub fn label(self) -> &'static str {
        match self {
            ProxySize::P540 => "540p (fastest)",
            ProxySize::P720 => "720p",
            ProxySize::Half => "½ of the original",
            ProxySize::Quarter => "¼ of the original",
        }
    }
    fn tag(self) -> &'static str {
        match self {
            ProxySize::P540 => "540",
            ProxySize::P720 => "720",
            ProxySize::Half => "half",
            ProxySize::Quarter => "quarter",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProxyPrefs {
    /// Edit with proxies (exports always use the originals).
    pub enabled: bool,
    pub size: ProxySize,
    /// Only make proxies for videos taller than this (0 = every video).
    pub min_height: u32,
    /// Make proxies automatically for videos placed on the timeline…
    pub auto_timeline: bool,
    /// …for every video imported into the library…
    pub auto_import: bool,
    /// …and for downloaded stock videos.
    pub auto_stock: bool,
    /// Proxy folder (default: the system cache folder).
    pub folder: Option<PathBuf>,
}

impl Default for ProxyPrefs {
    fn default() -> Self {
        ProxyPrefs { enabled: false, size: ProxySize::P540, min_height: 720, auto_timeline: true, auto_import: false, auto_stock: true, folder: None }
    }
}

// ------------------------------------------------------------------ shared state

/// Proxies used for playback right now (prefs.enabled).
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// Bumped whenever which proxies are used changes (re-render the Monitor).
static GENERATION: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug)]
pub struct Ready {
    pub path: PathBuf,
    pub width: u32,
}

fn ready_map() -> &'static parking_lot::RwLock<HashMap<PathBuf, Ready>> {
    static M: OnceLock<parking_lot::RwLock<HashMap<PathBuf, Ready>>> = OnceLock::new();
    M.get_or_init(Default::default)
}

pub fn set_active(on: bool) {
    if ACTIVE.swap(on, Ordering::Relaxed) != on {
        GENERATION.fetch_add(1, Ordering::Relaxed);
    }
}

pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

/// The proxy to decode instead of `original`, when proxies are on.
pub fn for_playback(original: &Path) -> Option<Ready> {
    if !active() {
        return None;
    }
    ready_map().read().get(original).cloned()
}

pub fn is_ready(original: &Path) -> bool {
    ready_map().read().contains_key(original)
}

fn mark_ready(original: &Path, r: Ready) {
    ready_map().write().insert(original.to_path_buf(), r);
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

fn unmark(original: &Path) {
    if ready_map().write().remove(original).is_some() {
        GENERATION.fetch_add(1, Ordering::Relaxed);
    }
}

// ------------------------------------------------------------------ files

/// Default proxy folder: the system cache (Linux `~/.cache`, Windows
/// `%LOCALAPPDATA%`, macOS `~/Library/Caches`).
pub fn default_dir() -> PathBuf {
    crate::platform::cache_dir().join("proxies")
}

pub fn dir(prefs: &ProxyPrefs) -> PathBuf {
    prefs.folder.clone().unwrap_or_else(default_dir)
}

/// Proxy dimensions (even numbers) for a `w`×`h` source.
pub fn dims(w: u32, h: u32, size: ProxySize) -> (u32, u32) {
    let even = |v: f64| ((v / 2.0).round() as u32 * 2).max(2);
    let (w, h) = (w.max(2) as f64, h.max(2) as f64);
    let th = match size {
        ProxySize::P540 => 540f64.min(h),
        ProxySize::P720 => 720f64.min(h),
        ProxySize::Half => h / 2.0,
        ProxySize::Quarter => h / 4.0,
    };
    (even(w * th / h), even(th))
}

/// Where the proxy of `m` lives (the name changes when the file changes).
pub fn path_for(m: &MediaItem, prefs: &ProxyPrefs) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    m.path.hash(&mut h);
    if let Ok(md) = std::fs::metadata(&m.path) {
        md.len().hash(&mut h);
        md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).hash(&mut h);
    }
    let stem = m.path.file_stem().map(|s| s.to_string_lossy().chars().filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_').take(40).collect::<String>()).unwrap_or_default();
    dir(prefs).join(format!("{stem}-{:016x}-{}.mp4", h.finish(), prefs.size.tag()))
}

/// Is `m` worth a proxy under these settings?
pub fn wanted(m: &MediaItem, prefs: &ProxyPrefs) -> bool {
    m.has_video && m.kind == MediaKind::Video && m.fps > 0.0 && m.height.max(m.width.min(m.height)) > prefs.min_height && !crate::assets::is_svg(&m.path)
}

#[cfg(test)]
thread_local! {
    /// The last proxy was decoded, scaled and encoded on the GPU.
    static LAST_FULL_GPU: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Make a proxy of `src` at `dst` (`w`×`h`). `progress` gets 0..1.
pub fn build(src: &Path, dst: &Path, w: u32, h: u32, duration: f64, gpu: Option<crate::hwaccel::HwEncoder>, progress: &dyn Fn(f32), cancel: &AtomicBool) -> Result<()> {
    if let Some(d) = dst.parent() {
        std::fs::create_dir_all(d).with_context(|| format!("can't create {}", d.display()))?;
    }
    let tmp = dst.with_extension("part.mp4");
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    // (global options, extra filter, codec options)
    let cpu_scale = format!("scale={w}:{h}:flags=bilinear");
    // (options before the input, video filter chain, codec options), tried in order
    let mut encoders: Vec<(Vec<String>, String, Vec<String>)> = Vec::new();
    if let Some(b) = gpu
        && let Some(a) = crate::hwaccel::args(b, crate::hwaccel::Codec::H264, 23)
    {
        let mut c = a.codec;
        c.extend(s(&["-g", "15", "-bf", "0"]));
        // all on the graphics card: decode, scale, encode
        if let Some(pipe) = crate::hwaccel::proxy_pipe(b, w, h) {
            encoders.push((pipe.input, pipe.filter, c.clone()));
        }
        // files the card can't decode: decoded and scaled here, encoded there
        let vf = match a.filter {
            Some(f) => format!("{cpu_scale},{f}"),
            None => cpu_scale.clone(),
        };
        encoders.push((a.global, vf, c));
    }
    // fast-decoding H.264: every 15th frame a keyframe, no B-frames
    encoders.push((vec![], cpu_scale.clone(), s(&["-c:v", "libx264", "-preset", "veryfast", "-tune", "fastdecode", "-crf", "23", "-g", "15", "-bf", "0", "-pix_fmt", "yuv420p"])));
    // builds without libx264
    encoders.push((vec![], cpu_scale.clone(), s(&["-c:v", "mpeg4", "-q:v", "4", "-g", "15", "-bf", "0", "-pix_fmt", "yuv420p"])));
    let mut last_err = String::new();
    #[cfg(test)]
    let full_gpu = encoders.first().is_some_and(|e| !e.1.starts_with("scale="));
    for (_i, (global, vf, enc)) in encoders.into_iter().enumerate() {
        let mut cmd = crate::platform::ffmpeg();
        // keep the stored orientation: the editor's decoder doesn't rotate either
        cmd.args(["-hide_banner", "-nostdin", "-y", "-noautorotate"]).args(&global).arg("-i").arg(src);
        cmd.args(["-map", "0:v:0", "-an", "-sn", "-dn", "-vf", &vf, "-fps_mode", "passthrough"]);
        cmd.args(&enc);
        cmd.args(["-threads", &crate::cpu::threads().to_string()]);
        cmd.args(["-movflags", "+faststart", "-progress", "pipe:1", "-nostats", "-loglevel", "error"]).arg(&tmp);
        cmd.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        let mut child = cmd.spawn().with_context(|| format!("can't run {}", crate::platform::ffmpeg_path().display()))?;
        let stdout = child.stdout.take().ok_or_else(|| anyhow!("no ffmpeg output"))?;
        let mut cancelled = false;
        for line in std::io::BufReader::new(stdout).lines().map_while(Result::ok) {
            if cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                cancelled = true;
                break;
            }
            if let Some(us) = line.strip_prefix("out_time_us=").and_then(|v| v.trim().parse::<f64>().ok()) {
                progress((us / 1e6 / duration.max(0.01)).clamp(0.0, 1.0) as f32);
            }
        }
        let out = child.wait_with_output()?;
        if cancelled {
            let _ = std::fs::remove_file(&tmp);
            bail!("cancelled");
        }
        if out.status.success() && tmp.exists() {
            #[cfg(test)]
            LAST_FULL_GPU.with(|c| c.set(full_gpu && _i == 0));
            std::fs::rename(&tmp, dst).with_context(|| format!("can't write {}", dst.display()))?;
            return Ok(());
        }
        let _ = std::fs::remove_file(&tmp);
        last_err = String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("ffmpeg failed").to_string();
    }
    bail!("{last_err}")
}

// ------------------------------------------------------------------ manager

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Queued,
    Building(f32),
    Failed(String),
}

struct Job {
    media: PathBuf,
    progress: Arc<AtomicU32>,
    cancel: Arc<AtomicBool>,
    rx: crossbeam_channel::Receiver<Result<Ready, String>>,
}

/// Queue of proxies to make (one at a time, in the background).
#[derive(Default)]
pub struct ProxyManager {
    queue: VecDeque<MediaItem>,
    job: Option<Job>,
    status: HashMap<PathBuf, Status>,
    /// Files that came from the Stock room (for `auto_stock`).
    pub stock_files: HashSet<PathBuf>,
    /// Proxy files already looked for on disk.
    scanned: HashSet<PathBuf>,
    pub done: usize,
    /// Encode proxies on the GPU, the CPU or the faster of the two.
    pub device: crate::hwaccel::Device,
}

impl ProxyManager {
    pub fn status(&self, original: &Path) -> Option<Status> {
        if is_ready(original) {
            return None;
        }
        self.status.get(original).cloned()
    }

    /// (queued + building, progress of the current one).
    pub fn busy(&self) -> Option<(usize, f32, String)> {
        let job = self.job.as_ref()?;
        let p = f32::from_bits(job.progress.load(Ordering::Relaxed));
        let name = job.media.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        Some((self.queue.len() + 1, p, name))
    }

    pub fn enqueue(&mut self, m: &MediaItem) {
        if is_ready(&m.path) || self.queue.iter().any(|q| q.path == m.path) || self.job.as_ref().map(|j| j.media == m.path).unwrap_or(false) {
            return;
        }
        self.status.insert(m.path.clone(), Status::Queued);
        self.queue.push_back(m.clone());
    }

    pub fn cancel_all(&mut self) {
        for m in self.queue.drain(..) {
            self.status.remove(&m.path);
        }
        if let Some(j) = &self.job {
            j.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Delete the proxy of `m` (it is made again only on request / by the
    /// automatic rules).
    pub fn delete(&mut self, m: &MediaItem, prefs: &ProxyPrefs) {
        self.queue.retain(|q| q.path != m.path);
        if let Some(j) = self.job.as_ref().filter(|j| j.media == m.path) {
            j.cancel.store(true, Ordering::Relaxed);
        }
        if let Some(r) = ready_map().read().get(&m.path) {
            let _ = std::fs::remove_file(&r.path);
        }
        let _ = std::fs::remove_file(path_for(m, prefs));
        unmark(&m.path);
        // don't let the automatic rules rebuild it straight away
        self.status.insert(m.path.clone(), Status::Failed("deleted".into()));
    }

    /// Called often: pick up existing proxy files, apply the automatic
    /// rules, run the queue. Returns a message when a proxy finished/failed.
    pub fn tick(&mut self, p: &Project, prefs: &ProxyPrefs) -> Option<Result<String, String>> {
        set_active(prefs.enabled);
        // proxies made earlier (also by other projects)
        for m in &p.media {
            if !self.scanned.contains(&m.path) && m.has_video {
                self.scanned.insert(m.path.clone());
                let f = path_for(m, prefs);
                if f.exists() {
                    let (w, _) = dims(m.width, m.height, prefs.size);
                    mark_ready(&m.path, Ready { path: f, width: w });
                }
            }
        }
        if prefs.enabled {
            let used: HashSet<crate::model::Id> = p.clips.iter().filter_map(|c| c.media_id()).collect();
            for m in &p.media {
                if !wanted(m, prefs) || is_ready(&m.path) || self.status.contains_key(&m.path) {
                    continue;
                }
                let auto = prefs.auto_import || (prefs.auto_timeline && used.contains(&m.id)) || (prefs.auto_stock && self.stock_files.contains(&m.path));
                if auto {
                    self.enqueue(m);
                }
            }
        }
        // finished job?
        let mut msg = None;
        if let Some(job) = &self.job {
            if let Ok(r) = job.rx.try_recv() {
                let path = job.media.clone();
                self.job = None;
                match r {
                    Ok(ready) => {
                        self.status.remove(&path);
                        mark_ready(&path, ready);
                        self.done += 1;
                        msg = Some(Ok(format!("Proxy ready: {}", path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default())));
                    }
                    Err(e) if e == "cancelled" => {
                        self.status.remove(&path);
                    }
                    Err(e) => {
                        self.status.insert(path.clone(), Status::Failed(e.clone()));
                        msg = Some(Err(format!("Proxy failed for {}: {e}", path.display())));
                    }
                }
            } else {
                let pr = f32::from_bits(job.progress.load(Ordering::Relaxed));
                self.status.insert(job.media.clone(), Status::Building(pr));
            }
        }
        if self.job.is_none() {
            if let Some(m) = self.queue.pop_front() {
                self.start(m, prefs);
            }
        }
        msg
    }

    fn start(&mut self, m: MediaItem, prefs: &ProxyPrefs) {
        let progress = Arc::new(AtomicU32::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = crossbeam_channel::bounded(1);
        let (pr, cn) = (progress.clone(), cancel.clone());
        let dst = path_for(&m, prefs);
        let (w, h) = dims(m.width, m.height, prefs.size);
        let src = m.path.clone();
        let dur = m.duration;
        let device = self.device;
        self.status.insert(m.path.clone(), Status::Building(0.0));
        std::thread::Builder::new()
            .name("proxy".into())
            .spawn(move || {
                let gpu = crate::hwaccel::pick(device, crate::hwaccel::Task::Proxy);
                let r = build(&src, &dst, w, h, dur, gpu, &|f| pr.store(f.to_bits(), Ordering::Relaxed), &cn)
                    .map(|_| Ready { path: dst, width: w })
                    .map_err(|e| format!("{e:#}"));
                let _ = tx.send(r);
            })
            .expect("spawn proxy thread");
        self.job = Some(Job { media: m.path, progress, cancel, rx });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_sizes_are_even_and_keep_the_shape() {
        assert_eq!(dims(3840, 2160, ProxySize::P540), (960, 540));
        assert_eq!(dims(1920, 1080, ProxySize::P720), (1280, 720));
        assert_eq!(dims(1080, 1920, ProxySize::P540), (304, 540));
        assert_eq!(dims(1918, 1078, ProxySize::Quarter), (480, 270));
        // never upscaled
        assert_eq!(dims(640, 360, ProxySize::P720), (640, 360));
    }

    /// The proxy shows the same frame at the same time as the original
    /// (needs the ffmpeg program).
    #[test]
    fn proxy_is_frame_accurate() {
        crate::media::init();
        let dir = std::env::temp_dir().join(format!("ms-proxy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("count.mp4");
        // frame N has luma 16 + 4N
        let ok = crate::platform::ffmpeg()
            .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i"])
            .arg("color=black:s=320x240:r=25:d=2,geq=lum='16+N*4':cb=128:cr=128")
            .args(["-c:v", "libx264", "-g", "50", "-pix_fmt", "yuv420p"])
            .arg(&src)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            eprintln!("no ffmpeg: skipping");
            return;
        }
        let m = crate::media::probe(&src).unwrap();
        // software encoder, then the GPU encoder (if this computer has one)
        let hw = crate::hwaccel::resolve(crate::hwaccel::HwEncoder::Auto, crate::hwaccel::Codec::H264);
        for gpu in [None, hw] {
            let dst = dir.join(format!("proxy-{}.mp4", gpu.is_some()));
            let (w, h) = dims(m.width, m.height, ProxySize::Half);
            build(&src, &dst, w, h, m.duration, gpu, &|_| {}, &AtomicBool::new(false)).unwrap();
            let full = LAST_FULL_GPU.with(|c| c.get());
            eprintln!("gpu {gpu:?}: decoded, scaled and encoded on the GPU: {full}");
            // required only where the GPU really runs it: virtual machines
            // (CI) can list the filters without the video hardware behind them
            if let Some(b) = gpu
                && let Some(pipe) = crate::hwaccel::proxy_pipe(b, w, h)
            {
                let enc = crate::hwaccel::args(b, crate::hwaccel::Codec::H264, 28).unwrap();
                let works = crate::platform::ffmpeg()
                    .args(["-hide_banner", "-nostdin", "-loglevel", "error"])
                    .args(&pipe.input)
                    .arg("-i")
                    .arg(&src)
                    .args(["-vf", &pipe.filter])
                    .args(&enc.codec)
                    .args(["-frames:v", "3", "-f", "null", "-"])
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false);
                if works {
                    assert!(full, "the full-GPU proxy pipeline failed");
                } else {
                    eprintln!("{b:?}: the GPU can't run the pipeline here (virtual machine?): checked the fallback only");
                }
            }
            let mut a = crate::media::VideoDecoder::open(&src, false).unwrap();
            let mut b = crate::media::VideoDecoder::open(&dst, false).unwrap();
            for t in [0.02, 0.5, 1.23, 0.3, 1.9] {
                let fa = a.frame_at(t, 1).unwrap();
                let fb = b.frame_at(t, 1).unwrap();
                assert_eq!((fb.w, fb.h), (160, 120));
                let la = fa.get(10, 10)[1];
                let lb = fb.get(5, 5)[1];
                assert!((la - lb).abs() < 0.03, "gpu={gpu:?} t={t}: original {la} proxy {lb}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An HD file without colour tags reads as BT.709; its smaller proxy
    /// must show the same colours, not switch to the SD (BT.601) guess.
    #[test]
    fn proxy_keeps_the_colours_of_an_untagged_hd_file() {
        crate::media::init();
        let dir = std::env::temp_dir().join(format!("ms-proxy-col-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("bars.mp4");
        let ok = crate::platform::ffmpeg()
            .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "smptehdbars=s=1280x720:r=25:d=1,setparams=colorspace=unknown:color_primaries=unknown:color_trc=unknown"])
            .args(["-c:v", "libx264", "-qp", "0", "-pix_fmt", "yuv420p"])
            .arg(&src)
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            return;
        }
        let m = crate::media::probe(&src).unwrap();
        let hw = crate::hwaccel::resolve(crate::hwaccel::HwEncoder::Auto, crate::hwaccel::Codec::H264);
        for gpu in [None, hw] {
            let dst = dir.join(format!("proxy-{}.mp4", gpu.is_some()));
            let (w, h) = dims(m.width, m.height, ProxySize::Half);
            build(&src, &dst, w, h, m.duration, gpu, &|_| {}, &AtomicBool::new(false)).unwrap();
            let fa = crate::media::VideoDecoder::open(&src, false).unwrap().frame_at(0.5, 1).unwrap();
            // opened as the decoder pool opens a proxy
            let mut db = crate::media::VideoDecoder::open(&dst, false).unwrap();
            db.matrix_hint = Some(crate::media::guessed_space(m.height));
            let fb = db.frame_at(0.5, 1).unwrap();
            // the seven top bars
            for i in 0..7 {
                let x = (i * 2 + 1) as f32 / 14.0 * 0.75 + 0.125;
                let a = fa.get((x * fa.w as f32) as usize, fa.h / 4);
                let b = fb.get((x * fb.w as f32) as usize, fb.h / 4);
                let d = (0..3).map(|c| (a[c] - b[c]).abs()).fold(0.0, f32::max);
                assert!(d < 0.03, "gpu={gpu:?} bar {i}: original {a:?} proxy {b:?}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
