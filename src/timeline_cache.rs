//! Timeline cache ("render preview"): the timeline rendered once at preview
//! size and kept as short H.264 video segments in a folder next to the
//! project (`<project>.mscache/`), so heavy effects, titles and graphics play
//! back smoothly.
//!
//! The timeline is cut into segments of about one second. Each segment file
//! is named by a fingerprint of everything that decides how its frames look:
//! the clips under them (with their effects, transitions, keyframes…), the
//! video tracks, the project settings and the cache size. Editing a clip
//! therefore only re-renders the segments it touches; stale files are simply
//! never asked for. Deleting the folder (or *Delete timeline cache*) makes the
//! next run render everything again.

use crate::model::{Clip, ClipSource, Project};
use crate::render::Renderer;
use anyhow::{Context, Result};
use parking_lot::RwLock;
use rayon::prelude::*;
use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Segment files.
const EXT: &str = "mp4";

/// Cache resolution.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CacheSize {
    /// Half the project size (fast, small files).
    #[default]
    Half,
    /// 720 lines high.
    P720,
    /// The project size.
    Full,
}

impl CacheSize {
    pub const ALL: [CacheSize; 3] = [CacheSize::Half, CacheSize::P720, CacheSize::Full];
    pub fn label(self) -> &'static str {
        match self {
            CacheSize::Half => "½ of the project size (fastest)",
            CacheSize::P720 => "720p",
            CacheSize::Full => "Full project size",
        }
    }
    /// Frame size (even numbers) for a `w`×`h` project.
    pub fn dims(self, w: u32, h: u32) -> (usize, usize) {
        let k = match self {
            CacheSize::Half => 0.5,
            CacheSize::P720 => (720.0 / h.max(1) as f64).min(1.0),
            CacheSize::Full => 1.0,
        };
        let even = |v: f64| (((v / 2.0).round() as usize) * 2).max(16);
        (even(w as f64 * k), even(h as f64 * k))
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CachePrefs {
    /// The cache is on: cached segments play in the Monitor (and are made
    /// automatically when `auto` is on).
    pub enabled: bool,
    /// Cache the timeline by itself a moment after each change.
    pub auto: bool,
    pub size: CacheSize,
}

impl Default for CachePrefs {
    fn default() -> Self {
        Self { enabled: true, auto: true, size: CacheSize::Half }
    }
}

// ------------------------------------------------------------------ keys
//
// A frame's fingerprint describes what each clip *looks like* at that
// frame rather than the clip's raw data: the source frame it shows, its
// keyframes evaluated at that moment, the transition in progress… Cutting
// a clip in two (or moving its far end) leaves all of that unchanged, so
// the cache survives splits and trims. Sources that play in clip time
// (titles, particles, motion graphics) do restart after a split, and their
// fingerprint says so.

fn hash_of<T: serde::Serialize>(v: &T) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(v).unwrap_or_default().hash(&mut h);
    h.finish()
}

/// Values rounded so the same picture always gives the same key.
fn q(v: f64, h: &mut impl Hasher) {
    ((v * 1000.0).round() as i64).hash(h);
}

/// Does the clip's picture depend on time measured from its own start
/// (not only on the timeline time and the source frame)?
fn plays_in_clip_time(c: &Clip) -> bool {
    use crate::effects::EffectKind;
    matches!(c.source, ClipSource::Title(_) | ClipSource::Particles(_) | ClipSource::MotionGraphic(_))
        || c.motion_blur.is_some()
        || c.effects.iter().any(|e| matches!(e.kind, EffectKind::Letterbox | EffectKind::NodeGraph | EffectKind::OfxPlugin))
}

/// The parts of a clip that don't change over time (and don't depend on
/// where it starts or ends).
fn static_hash(c: &Clip, in_clip_time: bool) -> u64 {
    let Ok(mut v) = serde_json::to_value(c) else { return 0 };
    if let Some(o) = v.as_object_mut() {
        // names, links, audio and edges don't change the picture (transitions are hashed when they play)
        for k in ["id", "name", "link", "label", "audio", "audio_fx", "transition_in", "transition_out", "start", "duration", "source_in"] {
            o.remove(k);
        }
        if !in_clip_time {
            // animated values are hashed as evaluated at each frame
            o.remove("transform");
            if let Some(fx) = o.get_mut("effects").and_then(|e| e.as_array_mut()) {
                for e in fx.iter_mut().filter_map(|e| e.as_object_mut()) {
                    e.remove("params");
                    if let Some(m) = e.get_mut("mask").and_then(|m| m.as_object_mut()) {
                        for k in ["x", "y", "w", "h"] {
                            m.remove(k);
                        }
                    }
                }
            }
            if let Some(ms) = o.get_mut("masks").and_then(|m| m.as_array_mut()) {
                for m in ms.iter_mut().filter_map(|m| m.as_object_mut()) {
                    for k in ["x", "y", "w", "h", "rotation", "feather", "expansion", "opacity"] {
                        m.remove(k);
                    }
                }
            }
        }
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    v.to_string().hash(&mut h);
    h.finish()
}

/// A clip on a video track, ready for per-frame keys.
struct KClip {
    clip: Clip,
    in_clip_time: bool,
    stat: u64,
}

impl KClip {
    fn new(c: &Clip) -> KClip {
        let in_clip_time = plays_in_clip_time(c);
        KClip { stat: static_hash(c, in_clip_time), in_clip_time, clip: c.clone() }
    }

    /// What the clip looks like at timeline time `t`.
    fn look(&self, t: f64, h: &mut impl Hasher) {
        let c = &self.clip;
        self.stat.hash(h);
        let local = c.local(t);
        if self.in_clip_time {
            q(local, h);
            // titles time their out-animation from the clip's end
            if matches!(c.source, ClipSource::Title(_)) {
                q(c.duration, h);
            }
        } else {
            for a in c.transform.anims() {
                q(a.eval(local) as f64, h);
            }
            for e in &c.effects {
                for a in &e.params {
                    q(a.eval(local) as f64, h);
                }
                if let Some(m) = &e.mask {
                    for a in [&m.x, &m.y, &m.w, &m.h] {
                        q(a.eval(local) as f64, h);
                    }
                }
            }
            for m in &c.masks {
                for a in [&m.x, &m.y, &m.w, &m.h, &m.rotation, &m.feather, &m.expansion, &m.opacity] {
                    q(a.eval(local) as f64, h);
                }
            }
        }
        if matches!(c.source, ClipSource::Media(_)) {
            // the source frame on screen
            ((c.source_time(t) * 1e4).round() as i64).hash(h);
        }
    }
}

/// Hash what a video track shows at `t` (mirrors the renderer's choice of
/// clips and transitions).
fn track_look(clips: &[KClip], t: f64, h: &mut impl Hasher) {
    const EPS: f64 = 1e-6;
    if let Some(c) = clips.iter().find(|c| c.clip.contains(t) && matches!(c.clip.source, ClipSource::Adjustment)) {
        "adj".hash(h);
        c.look(t, h);
        return;
    }
    // cross transitions centred on cuts
    for i in 1..clips.len() {
        let (a, b) = (&clips[i - 1].clip, &clips[i].clip);
        let Some(tr) = &b.transition_in else { continue };
        if (a.end() - b.start).abs() > EPS {
            continue;
        }
        let half = (tr.duration / 2.0).min(a.duration).min(b.duration);
        let (s, e) = (b.start - half, b.start + half);
        if t >= s && t < e {
            "cross".hash(h);
            clips[i - 1].look(t, h);
            clips[i].look(t, h);
            hash_of(tr).hash(h);
            q((t - s) / (e - s).max(1e-6), h);
            return;
        }
    }
    let Some(k) = clips.iter().find(|c| c.clip.contains(t)) else {
        "empty".hash(h);
        return;
    };
    let c = &k.clip;
    k.look(t, h);
    let local = c.local(t);
    let has_prev = clips.iter().any(|o| o.clip.id != c.id && (o.clip.end() - c.start).abs() < EPS);
    let next = clips.iter().find(|o| o.clip.id != c.id && (o.clip.start - c.end()).abs() < EPS);
    if let Some(tr) = &c.transition_in {
        let d = tr.duration.min(c.duration);
        if !has_prev && local < d {
            ("in", hash_of(tr)).hash(h);
            q(local / d, h);
        }
    }
    if let Some(tr) = &c.transition_out {
        let d = tr.duration.min(c.duration);
        let next_has_in = next.map(|n| n.clip.transition_in.is_some()).unwrap_or(false);
        if !next_has_in && t > c.end() - d {
            ("out", hash_of(tr)).hash(h);
            q((t - (c.end() - d)) / d, h);
        }
    }
}

/// Cache keys for one state of the project.
pub struct KeyCtx {
    fps: f64,
    /// Frames in the timeline.
    pub frames: i64,
    /// Frames per segment (about a second).
    pub seg_len: i64,
    frame_keys: Vec<u64>,
    /// Fingerprint of every segment.
    seg_keys: Vec<u64>,
}

impl KeyCtx {
    pub fn new(p: &Project, size: (usize, usize)) -> KeyCtx {
        let mut g = std::collections::hash_map::DefaultHasher::new();
        size.hash(&mut g);
        hash_of(&p.settings).hash(&mut g);
        let video: Vec<_> = p.video_tracks().collect();
        for t in &video {
            hash_of(t).hash(&mut g);
        }
        for s in p.subtitles.iter().filter(|s| s.burn_in) {
            hash_of(s).hash(&mut g);
        }
        // the files behind the clips (a replaced file looks different)
        for m in &p.media {
            m.path.hash(&mut g);
            m.duration.to_bits().hash(&mut g);
            if let Ok(md) = std::fs::metadata(&m.path) {
                md.len().hash(&mut g);
                md.modified().ok().hash(&mut g);
            }
        }
        let global = g.finish();
        let tracks: Vec<Vec<KClip>> = video.iter().map(|t| p.track_clips(t.id).into_par_iter().map(KClip::new).collect()).collect();
        let fps = p.settings.fps();
        let frames = if p.duration() > 0.0 { p.settings.frame_of(p.duration() - 1e-6) + 1 } else { 0 };
        let frame_keys: Vec<u64> = (0..frames)
            .into_par_iter()
            .map(|f| {
                let t = p.settings.time_of(f);
                let mut h = std::collections::hash_map::DefaultHasher::new();
                global.hash(&mut h);
                // timeline-time effects (track effects, grain, rain…) move with the frame number
                f.hash(&mut h);
                for clips in &tracks {
                    track_look(clips, t, &mut h);
                }
                h.finish()
            })
            .collect();
        let seg_len = (fps.round() as i64).clamp(12, 60);
        let mut k = KeyCtx { fps, frames, seg_len, frame_keys, seg_keys: Vec::new() };
        let segs = (frames + seg_len - 1) / seg_len;
        k.seg_keys = (0..segs).into_par_iter().map(|s| k.compute_segment_key(s)).collect();
        k
    }

    /// Number of segments.
    pub fn segments(&self) -> i64 {
        self.seg_keys.len() as i64
    }

    /// The fingerprint of frame `frame`.
    pub fn key(&self, frame: i64) -> u64 {
        usize::try_from(frame).ok().and_then(|i| self.frame_keys.get(i).copied()).unwrap_or(0)
    }

    /// Segment holding frame `frame`.
    pub fn segment_of(&self, frame: i64) -> i64 {
        frame.div_euclid(self.seg_len)
    }

    /// Frames of segment `seg` (cut at the end of the timeline).
    pub fn segment_frames(&self, seg: i64) -> std::ops::Range<i64> {
        let a = seg * self.seg_len;
        a..(a + self.seg_len).min(self.frames)
    }

    /// The fingerprint of segment `seg`: all of its frames.
    pub fn segment_key(&self, seg: i64) -> u64 {
        usize::try_from(seg).ok().and_then(|i| self.seg_keys.get(i).copied()).unwrap_or(0)
    }

    fn compute_segment_key(&self, seg: i64) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let r = self.segment_frames(seg);
        (r.start, r.end).hash(&mut h);
        for f in r {
            self.key(f).hash(&mut h);
        }
        h.finish()
    }
}

// ------------------------------------------------------------------ storage

/// The cache folder of a project: `<project>.mscache` next to it, or one in
/// the app cache folder for an unsaved project.
pub fn dir_for(project_path: Option<&Path>) -> PathBuf {
    match project_path {
        Some(p) => {
            let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "project".into());
            p.with_file_name(format!("{stem}.mscache"))
        }
        None => crate::platform::cache_dir().join("timeline").join("unsaved"),
    }
}

pub struct TimelineCache {
    pub dir: PathBuf,
    index: RwLock<HashSet<u64>>,
    /// Audio blocks (in the `audio` sub-folder).
    audio_index: RwLock<HashSet<u64>>,
    bytes: AtomicUsize,
}

/// Keys of the files named `<hex>.<ext>` in `dir`, and their total size.
fn scan(dir: &Path, ext: &str) -> (HashSet<u64>, usize) {
    let mut index = HashSet::new();
    let mut bytes = 0;
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            if let Some(hex) = name.strip_suffix(&format!(".{ext}"))
                && let Ok(k) = u64::from_str_radix(hex, 16)
            {
                index.insert(k);
                bytes += e.metadata().map(|m| m.len() as usize).unwrap_or(0);
            }
        }
    }
    (index, bytes)
}

impl TimelineCache {
    /// Open (without creating) the cache folder and list what it holds.
    pub fn open(dir: PathBuf) -> TimelineCache {
        let (index, vb) = scan(&dir, EXT);
        let (audio, ab) = scan(&dir.join("audio"), "flac");
        TimelineCache { dir, index: RwLock::new(index), audio_index: RwLock::new(audio), bytes: AtomicUsize::new(vb + ab) }
    }

    pub fn audio_dir(&self) -> PathBuf {
        self.dir.join("audio")
    }

    pub fn audio_path(&self, key: u64) -> PathBuf {
        self.audio_dir().join(format!("{key:016x}.flac"))
    }

    pub fn has_audio(&self, key: u64) -> bool {
        self.audio_index.read().contains(&key)
    }

    /// Number of cached audio blocks.
    pub fn audio_len(&self) -> usize {
        self.audio_index.read().len()
    }

    fn add_audio(&self, key: u64, bytes: usize) {
        if self.audio_index.write().insert(key) {
            self.bytes.fetch_add(bytes, Ordering::Relaxed);
        }
    }

    pub fn path(&self, key: u64) -> PathBuf {
        self.dir.join(format!("{key:016x}.{EXT}"))
    }

    pub fn has(&self, key: u64) -> bool {
        self.index.read().contains(&key)
    }

    /// Number of cached segments.
    pub fn len(&self) -> usize {
        self.index.read().len()
    }

    pub fn bytes(&self) -> usize {
        self.bytes.load(Ordering::Relaxed)
    }

    /// The segment file and the time inside it for frame `frame`, if cached.
    pub fn locate(&self, keys: &KeyCtx, frame: i64) -> Option<(PathBuf, f64)> {
        if frame < 0 || frame >= keys.frames {
            return None;
        }
        let seg = keys.segment_of(frame);
        let k = keys.segment_key(seg);
        if !self.has(k) {
            return None;
        }
        let local = frame - keys.segment_frames(seg).start;
        // a quarter into the frame: never lands on the neighbour
        Some((self.path(k), (local as f64 + 0.25) / keys.fps))
    }

    fn add(&self, key: u64, bytes: usize) {
        if self.index.write().insert(key) {
            self.bytes.fetch_add(bytes, Ordering::Relaxed);
        }
    }

    /// Delete every cached segment (and the folder).
    pub fn clear(&self) -> Result<()> {
        self.index.write().clear();
        self.audio_index.write().clear();
        self.bytes.store(0, Ordering::Relaxed);
        if self.dir.exists() {
            std::fs::remove_dir_all(&self.dir).with_context(|| format!("deleting {}", self.dir.display()))?;
        }
        Ok(())
    }
}

// ------------------------------------------------------------------ encoding

/// Encoder arguments (global options, video filter, codec options): H.264
/// on the GPU or tuned for fast decoding on the CPU, one keyframe at the
/// start of the segment, BT.709 tagged so it decodes without a colour shift.
fn encoder_args(gpu: Option<crate::hwaccel::HwEncoder>) -> (Vec<String>, String, Vec<String>) {
    let mut vf = "scale=out_color_matrix=bt709:out_range=tv".to_string();
    let (global, mut codec) = match gpu.and_then(|b| crate::hwaccel::args(b, crate::hwaccel::Codec::H264, 18).map(|a| (b, a))) {
        // RGB → YUV on the graphics card too
        Some((b, a)) if let Some(pipe) = crate::hwaccel::cache_pipe(b) => {
            vf = pipe.filter;
            (pipe.input, a.codec)
        }
        Some((_, a)) => {
            vf.push_str(&a.filter.map(|f| format!(",{f}")).unwrap_or_else(|| ",format=yuv420p".into()));
            (a.global, a.codec)
        }
        None => {
            vf.push_str(",format=yuv420p");
            (Vec::new(), crate::hwaccel::cpu_h264(17))
        }
    };
    codec.extend(["-bf", "0", "-g", "600", "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709"].iter().map(|s| s.to_string()));
    (global, vf, codec)
}

// ------------------------------------------------------------------ audio
//
// The timeline's sound is cached apart from the picture: blocks of
// AUDIO_SEG seconds of the final mix (all tracks, effects, fades, master),
// stored as lossless FLAC files in `<project>.mscache/audio/`. Like the
// video, each block is named after what it sounds like (which source
// samples play, at what gain and pan), so cutting a clip keeps its sound.

/// Length of an audio block, seconds.
pub const AUDIO_SEG: f64 = 5.0;
/// Sound rendered (and dropped) before a block so echo / reverb tails and
/// effect filters are already running when it starts.
const AUDIO_PREROLL: f64 = 1.0;
/// How often the gain / pan / source position are sampled for the key.
const AUDIO_KEY_STEP: f64 = 0.01;

/// Keys of the audio blocks for one state of the project.
pub struct AudioKeys {
    pub rate: u32,
    keys: Vec<u64>,
}

impl AudioKeys {
    pub fn new(p: &Project, rate: u32) -> AudioKeys {
        let mut g = std::collections::hash_map::DefaultHasher::new();
        ("audio", rate, p.master_volume_db.to_bits()).hash(&mut g);
        let tracks: Vec<_> = p.audio_tracks().collect();
        for t in &tracks {
            // volume, pan, mute / solo, track effects
            hash_of(t).hash(&mut g);
        }
        for m in &p.media {
            m.path.hash(&mut g);
            if let Ok(md) = std::fs::metadata(&m.path) {
                md.len().hash(&mut g);
                md.modified().ok().hash(&mut g);
            }
        }
        let global = g.finish();
        // clips that make sound, with their unchanging part hashed once
        let per_track: Vec<Vec<(&Clip, u64, bool)>> = tracks
            .iter()
            .map(|t| {
                p.clips
                    .iter()
                    .filter(|c| c.track == t.id && c.media_id().is_some() && !c.disabled && !c.audio.muted)
                    .map(|c| {
                        let stateful = c.audio_fx.iter().any(|f| f.enabled) || (c.pitch_ratio() - 1.0).abs() > 1e-4;
                        let stat = hash_of(&(c.media_id(), c.speed.to_bits(), c.reverse, c.audio.pitch.to_bits(), c.audio.keep_pitch, &c.audio_fx));
                        (c, stat, stateful)
                    })
                    .collect()
            })
            .collect();
        let n = (p.duration() / AUDIO_SEG).ceil().max(0.0) as i64;
        let keys = (0..n)
            .into_par_iter()
            .map(|s| {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                (global, s).hash(&mut h);
                let (a, b) = (s as f64 * AUDIO_SEG - AUDIO_PREROLL, (s + 1) as f64 * AUDIO_SEG);
                for clips in &per_track {
                    let near: Vec<&(&Clip, u64, bool)> = clips.iter().filter(|(c, _, _)| c.end() + 10.0 > a && c.start - 10.0 < b).collect();
                    if near.is_empty() {
                        continue;
                    }
                    let mut t = a;
                    while t < b {
                        for (c, stat, stateful) in &near {
                            let env = crate::audio::clip_envelope(p, c, t);
                            if env <= 0.0 {
                                continue;
                            }
                            stat.hash(&mut h);
                            ((env * 1e4).round() as i32).hash(&mut h);
                            let local = (t - c.start).clamp(0.0, c.duration);
                            ((c.audio.pan.eval(local) * 100.0).round() as i32).hash(&mut h);
                            ((c.source_time(t) * 1e4).round() as i64).hash(&mut h);
                            if *stateful {
                                // effect state starts again at the clip's start
                                (c.start.to_bits(), c.duration.to_bits()).hash(&mut h);
                            }
                        }
                        t += AUDIO_KEY_STEP;
                    }
                }
                h.finish()
            })
            .collect();
        AudioKeys { rate, keys }
    }

    pub fn blocks(&self) -> i64 {
        self.keys.len() as i64
    }

    pub fn key(&self, block: i64) -> Option<u64> {
        usize::try_from(block).ok().and_then(|i| self.keys.get(i).copied())
    }

    /// Block holding timeline time `t`.
    pub fn block_of(t: f64) -> i64 {
        (t / AUDIO_SEG).floor() as i64
    }
}

/// Mix block `block` of the timeline (stereo interleaved, `rate` Hz).
pub fn mix_block(p: &Project, audio: &crate::audio::AudioMap, block: i64, rate: u32) -> Vec<f32> {
    let mut m = crate::audio::Mixer::new();
    let start = block as f64 * AUDIO_SEG;
    let pre = (AUDIO_PREROLL.min(start) * rate as f64).round() as usize;
    let len = (AUDIO_SEG * rate as f64).round() as usize;
    let mut t = start - pre as f64 / rate as f64;
    const CHUNK: usize = 1024;
    let mut out = Vec::with_capacity(len * 2);
    let mut buf = vec![0f32; CHUNK * 2];
    let mut left = pre + len;
    let mut skip = pre;
    while left > 0 {
        let n = CHUNK.min(left);
        m.mix(p, audio, t, rate, 1.0, &mut buf[..n * 2]);
        let drop = skip.min(n);
        out.extend_from_slice(&buf[drop * 2..n * 2]);
        skip -= drop;
        t += n as f64 / rate as f64;
        left -= n;
    }
    out
}

/// Save a mixed block as FLAC.
fn write_flac(samples: &[f32], rate: u32, out: &Path) -> Result<()> {
    let mut cmd = crate::platform::ffmpeg();
    cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-f", "f32le", "-ar", &rate.to_string(), "-ac", "2", "-i", "-", "-c:a", "flac", "-sample_fmt", "s32", "-f", "flac"])
        .arg(out)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().context("starting ffmpeg")?;
    let mut stdin = child.stdin.take().context("ffmpeg input")?;
    let bytes: Vec<u8> = samples.iter().flat_map(|v| v.to_le_bytes()).collect();
    stdin.write_all(&bytes).context("writing to ffmpeg")?;
    drop(stdin);
    let o = child.wait_with_output()?;
    anyhow::ensure!(o.status.success(), "ffmpeg: {}", String::from_utf8_lossy(&o.stderr).trim());
    Ok(())
}

/// Render the missing audio blocks (fast: the mix runs far faster than real time).
fn cache_audio(p: &Project, audio: &crate::audio::AudioMap, rate: u32, cache: &TimelineCache, cancel: &AtomicBool) -> Result<()> {
    let keys = AudioKeys::new(p, rate);
    let todo: Vec<(i64, u64)> = (0..keys.blocks()).filter_map(|b| keys.key(b).map(|k| (b, k))).filter(|(_, k)| !cache.has_audio(*k)).collect();
    if todo.is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(cache.audio_dir()).context("creating the audio cache folder")?;
    todo.par_iter().try_for_each(|(b, k)| -> Result<()> {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        let samples = mix_block(p, audio, *b, rate);
        let tmp = cache.audio_dir().join(format!("{k:016x}.part.flac"));
        write_flac(&samples, rate, &tmp).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })?;
        let path = cache.audio_path(*k);
        std::fs::rename(&tmp, &path)?;
        cache.add_audio(*k, std::fs::metadata(&path).map(|m| m.len() as usize).unwrap_or(0));
        Ok(())
    })
}

/// Encode rendered frames (RGB0: 4 bytes a pixel, in order) into the video file `out`.
fn encode_frames(project: &Project, frames: &[Vec<u8>], size: (usize, usize), gpu: Option<crate::hwaccel::HwEncoder>, out: &Path, cancel: &AtomicBool) -> Result<bool> {
    let s = &project.settings;
    let fps = format!("{}/{}", s.fps_num, s.fps_den.max(1));
    let (global, vf, codec) = encoder_args(gpu);
    let mut cmd = crate::platform::ffmpeg();
    cmd.args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(&global)
        .args(["-f", "rawvideo", "-pix_fmt", "rgb0", "-s", &format!("{}x{}", size.0, size.1), "-r", &fps, "-i", "-", "-vf", &vf])
        .args(&codec)
        .args(["-threads", &crate::cpu::threads().clamp(1, 8).to_string(), "-an", "-f", "mp4", "-movflags", "+faststart"])
        .arg(out)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().context("starting ffmpeg")?;
    let mut stdin = child.stdin.take().context("ffmpeg input")?;
    for rgb in frames {
        if cancel.load(Ordering::Relaxed) {
            drop(stdin);
            let _ = child.kill();
            let _ = child.wait();
            return Ok(false);
        }
        stdin.write_all(rgb).context("writing to ffmpeg")?;
    }
    drop(stdin);
    let out_ = child.wait_with_output()?;
    anyhow::ensure!(out_.status.success(), "ffmpeg: {}", String::from_utf8_lossy(&out_.stderr).trim());
    Ok(true)
}

// ------------------------------------------------------------------ job

/// A background run that renders the missing segments of a range.
///
/// All workers render the same segment together (each a slice of it), so
/// segments come out one after the other in order of importance (the
/// playhead first), while a separate thread encodes the previous one.
pub struct CacheJob {
    /// Frames rendered so far.
    pub done: Arc<AtomicUsize>,
    /// Frames to render (known once the missing segments are counted).
    pub total: Arc<AtomicUsize>,
    pub finished: Arc<AtomicBool>,
    pub cancel: Arc<AtomicBool>,
    pub error: Arc<parking_lot::Mutex<Option<String>>>,
    pub started: std::time::Instant,
    /// Started by itself (automatic cache) rather than by the user.
    pub auto: bool,
    /// The GPU encoder used (`None`: the CPU), once known.
    pub encoder: Arc<parking_lot::Mutex<Option<Option<crate::hwaccel::HwEncoder>>>>,
    /// Milliseconds (+1) until the first segment was ready; 0 = not yet.
    first: Arc<std::sync::atomic::AtomicU64>,
    thread: parking_lot::Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl CacheJob {
    /// Render the segments covering frames `range.0 .. range.1` into
    /// `cache`, starting at frame `focus` (the playhead).
    #[allow(clippy::too_many_arguments)]
    pub fn start(project: Project, cache: Arc<TimelineCache>, size: (usize, usize), range: (i64, i64), auto: bool, device: crate::hwaccel::Device, gpu_ctx: Option<crate::gpu::GpuContext>, focus: i64, audio: Option<(crate::audio::AudioMap, u32)>, on_progress: impl Fn() + Send + Sync + 'static) -> CacheJob {
        let job = CacheJob {
            done: Arc::default(),
            total: Arc::default(),
            finished: Arc::default(),
            cancel: Arc::default(),
            error: Arc::default(),
            started: std::time::Instant::now(),
            auto,
            encoder: Arc::default(),
            first: Arc::default(),
            thread: Default::default(),
        };
        let first = job.first.clone();
        let started = job.started;
        let (done, total, finished, cancel, error, encoder) = (job.done.clone(), job.total.clone(), job.finished.clone(), job.cancel.clone(), job.error.clone(), job.encoder.clone());
        let handle = std::thread::Builder::new()
            .name("timeline-cache".into())
            .spawn(move || {
                // the sound first: it takes a moment and plays right away
                if let Some((map, rate)) = &audio
                    && let Err(e) = cache_audio(&project, map, *rate, &cache, &cancel)
                {
                    *error.lock() = Some(format!("audio: {e:#}"));
                }
                let keys = KeyCtx::new(&project, size);
                let (a, b) = (range.0.max(0), range.1.min(keys.frames));
                let mut todo: Vec<(i64, std::ops::Range<i64>, u64)> = if b > a {
                    (keys.segment_of(a)..=keys.segment_of(b - 1)).map(|s| (s, keys.segment_frames(s), keys.segment_key(s))).filter(|(_, r, k)| !r.is_empty() && !cache.has(*k)).collect()
                } else {
                    Vec::new()
                };
                // where you are looking first: the playhead and what follows,
                // then (a third as fast) what comes before it
                let fs = keys.segment_of(focus.clamp(a, (b - 1).max(a)));
                todo.sort_by_key(|(s, _, _)| if *s >= fs { (s - fs) * 3 } else { (fs - s) * 9 - 1 });
                total.store(todo.iter().map(|(_, r, _)| (r.end - r.start) as usize).sum(), Ordering::Relaxed);
                let gpu = if todo.is_empty() { None } else { crate::hwaccel::pick(device, crate::hwaccel::Task::Cache) };
                *encoder.lock() = Some(gpu);
                on_progress();
                // worker count and their parallel work follow the CPU limit
                let workers: usize = std::env::var("MS_CACHE_WORKERS").ok().and_then(|v| v.parse().ok()).unwrap_or((crate::cpu::threads() / 4).clamp(1, 6));
                // on the GPU setting the frames are composited on the graphics card too
                let gpu_ctx = gpu_ctx.filter(|_| device != crate::hwaccel::Device::Cpu);
                let mut renderers: Vec<(Renderer, Option<crate::gpu::Compositor>)> = (0..workers.max(1))
                    .map(|_| {
                        let mut r = Renderer::new();
                        r.pool.use_proxies = true;
                        let comp = gpu_ctx.as_ref().and_then(|g| g.compositor());
                        r.yuv_sources = comp.is_some();
                        (r, comp)
                    })
                    .collect();
                // one segment encoding while the next renders
                let (tx, rx) = crossbeam_channel::bounded::<(u64, Vec<Vec<u8>>)>(0);
                let fail = |e: anyhow::Error| {
                    *error.lock() = Some(format!("{e:#}"));
                    cancel.store(true, Ordering::Relaxed);
                };
                std::thread::scope(|s| {
                    let (project, cache, cancel, first, on_progress, fail) = (&project, &cache, &cancel, &first, &on_progress, &fail);
                    s.spawn(move || {
                        // a GPU encoder that fails once: the CPU for the rest
                        let mut hw = gpu;
                        for (k, frames) in rx {
                            if cancel.load(Ordering::Relaxed) {
                                continue;
                            }
                            if let Err(e) = std::fs::create_dir_all(&cache.dir) {
                                fail(anyhow::anyhow!("creating the cache folder: {e}"));
                                continue;
                            }
                            let tmp = cache.dir.join(format!("{k:016x}.part.{EXT}"));
                            let mut res = encode_frames(project, &frames, size, hw, &tmp, cancel);
                            if hw.is_some() && res.is_err() && !cancel.load(Ordering::Relaxed) {
                                hw = None;
                                res = encode_frames(project, &frames, size, None, &tmp, cancel);
                            }
                            match res {
                                Ok(true) => {
                                    let path = cache.path(k);
                                    match std::fs::rename(&tmp, &path) {
                                        Ok(()) => {
                                            cache.add(k, std::fs::metadata(&path).map(|m| m.len() as usize).unwrap_or(0));
                                            let _ = first.compare_exchange(0, started.elapsed().as_millis() as u64 + 1, Ordering::Relaxed, Ordering::Relaxed);
                                            on_progress();
                                        }
                                        Err(e) => fail(e.into()),
                                    }
                                }
                                Ok(false) => {
                                    let _ = std::fs::remove_file(&tmp);
                                }
                                Err(e) => {
                                    let _ = std::fs::remove_file(&tmp);
                                    fail(e);
                                }
                            }
                        }
                    });
                    for (_, frames, k) in &todo {
                        if cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        // contiguous slices: each worker's decoders keep reading forward
                        let n = (frames.end - frames.start) as usize;
                        let chunks = renderers.len().min(n);
                        let parts: Vec<Vec<Vec<u8>>> = std::thread::scope(|s2| {
                            let hs: Vec<_> = renderers
                                .iter_mut()
                                .take(chunks)
                                .enumerate()
                                .map(|(i, (r, comp))| {
                                    let (fa, fb) = (frames.start + (n * i / chunks) as i64, frames.start + (n * (i + 1) / chunks) as i64);
                                    let (done, on_progress) = (&done, on_progress);
                                    s2.spawn(move || {
                                        let mut out = Vec::with_capacity((fb - fa) as usize);
                                        for f in fa..fb {
                                            if cancel.load(Ordering::Relaxed) {
                                                break;
                                            }
                                            let t = project.settings.time_of(f);
                                            let mut rgb0 = Vec::new();
                                            // the GPU puts the layers together; the CPU when it can't
                                            let gpu_frame = comp.as_mut().and_then(|c| {
                                                let plan = crate::cpu::limited(|| r.plan(project, t, size.0, size.1))?;
                                                let frame = c.draw(&plan)?;
                                                c.read_back_into(&frame, &mut rgb0);
                                                Some(())
                                            });
                                            if gpu_frame.is_none() {
                                                let img = crate::cpu::limited(|| r.render(project, t, size.0, size.1));
                                                img.to_rgb0_over_black(&mut rgb0);
                                            }
                                            out.push(rgb0);
                                            done.fetch_add(1, Ordering::Relaxed);
                                            on_progress();
                                        }
                                        out
                                    })
                                })
                                .collect();
                            hs.into_iter().map(|h| h.join().unwrap_or_default()).collect()
                        });
                        let all: Vec<Vec<u8>> = parts.into_iter().flatten().collect();
                        if cancel.load(Ordering::Relaxed) || all.len() != n {
                            break;
                        }
                        if tx.send((*k, all)).is_err() {
                            break;
                        }
                    }
                    drop(tx);
                });
                finished.store(true, Ordering::Relaxed);
                on_progress();
            })
            .ok();
        *job.thread.lock() = handle;
        job
    }

    /// Cancel and wait until the job has stopped (at exit: its GPU
    /// compositors must be gone before the graphics driver shuts down).
    pub fn stop_and_wait(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.lock().take() {
            let _ = t.join();
        }
    }

    pub fn progress(&self) -> (usize, usize) {
        (self.done.load(Ordering::Relaxed), self.total.load(Ordering::Relaxed))
    }

    /// Seconds until the first segment was ready.
    #[cfg(test)]
    pub fn first_done(&self) -> Option<f64> {
        match self.first.load(Ordering::Relaxed) {
            0 => None,
            ms => Some((ms - 1) as f64 / 1000.0),
        }
    }

    pub fn is_finished(&self) -> bool {
        self.finished.load(Ordering::Relaxed)
    }
}

impl Drop for CacheJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::*;

    fn two_clips() -> Project {
        let mut p = Project::default();
        let t = p.video_tracks().next().unwrap().id;
        p.clips.push(Clip::new(t, "a", ClipSource::Color([1.0, 0.0, 0.0, 1.0]), 0.0, 4.0));
        p.clips.push(Clip::new(t, "b", ClipSource::Color([0.0, 1.0, 0.0, 1.0]), 4.0, 4.0));
        p
    }

    /// Cache speed on a real project (`MS_BENCH_PROJECT=… cargo test cache_speed -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn cache_speed() {
        let Some(path) = std::env::var_os("MS_BENCH_PROJECT") else { return };
        let p = Project::load(Path::new(&path)).unwrap();
        let size = CacheSize::Half.dims(p.settings.width, p.settings.height);
        let t0 = std::time::Instant::now();
        let keys = KeyCtx::new(&p, size);
        eprintln!("keys: {} frames in {:.1} ms", keys.frames, t0.elapsed().as_secs_f64() * 1000.0);
        let dir = std::env::temp_dir().join(format!("ms-tcache-bench-{}", std::process::id()));
        let cache = Arc::new(TimelineCache::open(dir.clone()));
        cache.clear().unwrap();
        let dev = if std::env::var_os("MS_GPU").is_some() { crate::hwaccel::Device::Gpu } else { crate::hwaccel::Device::Cpu };
        let t0 = std::time::Instant::now();
        let gpu = if dev == crate::hwaccel::Device::Gpu { crate::gpu::GpuContext::headless() } else { None };
        let job = CacheJob::start(p.clone(), cache.clone(), size, (0, keys.frames), false, dev, gpu, 0, None, || {});
        while !job.is_finished() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let s = t0.elapsed().as_secs_f64();
        eprintln!("cache: {} frames in {s:.2} s = {:.0} fps (first segment after {:.2} s)", keys.frames, keys.frames as f64 / s, job.first_done().unwrap_or(0.0));
        cache.clear().unwrap();
    }

    /// Render time per video track on a real project (`MS_BENCH_PROJECT=…`).
    #[test]
    #[ignore]
    fn track_costs() {
        let Some(path) = std::env::var_os("MS_BENCH_PROJECT") else { return };
        let p = Project::load(Path::new(&path)).unwrap();
        let (w, h) = CacheSize::Half.dims(p.settings.width, p.settings.height);
        let ids: Vec<_> = p.video_tracks().map(|t| (t.id, t.name.clone())).collect();
        let frames: Vec<f64> = (0..60).map(|i| i as f64 * p.duration() / 60.0).collect();
        let time = |q: &Project| {
            let mut r = Renderer::new();
            r.pool.use_proxies = true;
            r.render(q, 0.0, w, h);
            let t0 = std::time::Instant::now();
            for t in &frames {
                r.render(q, *t, w, h);
            }
            t0.elapsed().as_secs_f64() * 1000.0 / frames.len() as f64
        };
        eprintln!("all tracks: {:.1} ms/frame", time(&p));
        for (id, name) in &ids {
            let mut q = p.clone();
            for t in q.tracks.iter_mut() {
                t.muted = t.id != *id && t.kind == crate::model::TrackKind::Video;
            }
            eprintln!("{name}: {:.1} ms/frame", time(&q));
            for c in q.clips.iter_mut() {
                c.effects.clear();
            }
            eprintln!("{name} without effects: {:.1} ms/frame", time(&q));
        }
        let mut q = p.clone();
        q.tracks.iter_mut().for_each(|t| t.muted = true);
        eprintln!("empty: {:.1} ms/frame", time(&q));
    }

    #[test]
    fn splitting_a_clip_keeps_its_cache() {
        let mut p = two_clips();
        // animated, with an effect: the look must still match after the cut
        p.clips[0].transform.opacity.set_key(0.0, 20.0);
        p.clips[0].transform.opacity.set_key(4.0, 100.0);
        p.clips[0].effects.push(crate::effects::Effect::new(crate::effects::EffectKind::GaussianBlur));
        let before = KeyCtx::new(&p, (64, 36));
        let id = p.clips[0].id;
        p.split_at(id, 1.7);
        let after = KeyCtx::new(&p, (64, 36));
        assert_eq!(p.clips.len(), 3);
        for f in 0..before.frames {
            assert_eq!(before.key(f), after.key(f), "frame {f} changed after a split");
        }
        // a title restarts its animation in each part: that is re-rendered
        let mut p = two_clips();
        let t = p.clips[1].track;
        p.clips.push(Clip::new(t, "t", ClipSource::Title(Default::default()), 8.0, 4.0));
        let before = KeyCtx::new(&p, (64, 36));
        let id = p.clips[2].id;
        p.split_at(id, 10.0);
        let after = KeyCtx::new(&p, (64, 36));
        assert_eq!(before.key(30), after.key(30));
        assert_ne!(before.key(320), after.key(320));
        // particles restart in the second part only; the first part is kept
        let mut p = two_clips();
        let t = p.clips[1].track;
        p.clips.push(Clip::new(t, "fx", ClipSource::Particles(Default::default()), 0.0, 8.0));
        let before = KeyCtx::new(&p, (64, 36));
        let id = p.clips[2].id;
        p.split_at(id, 5.0);
        let after = KeyCtx::new(&p, (64, 36));
        assert!((0..150).all(|f| before.key(f) == after.key(f)));
        assert_ne!(before.key(200), after.key(200));
    }

    #[test]
    fn a_cross_transition_follows_both_clips() {
        let mut p = two_clips();
        p.clips[1].transition_in = Some(crate::transitions::Transition::new(crate::transitions::TransitionKind::CrossDissolve, 1.0));
        let before = KeyCtx::new(&p, (64, 36));
        // the first clip shows through the first half second of the second one
        p.clips[0].source = ClipSource::Color([1.0, 1.0, 0.0, 1.0]);
        let after = KeyCtx::new(&p, (64, 36));
        assert_ne!(before.key(125), after.key(125), "inside the transition, after the cut");
        assert_eq!(before.key(140), after.key(140), "after the transition");
    }

    fn audio_project() -> (Project, crate::audio::AudioMap) {
        let mut p = Project::default();
        let existing = p.audio_tracks().next().map(|t| t.id);
        let t = existing.unwrap_or_else(|| p.add_track(crate::model::TrackKind::Audio));
        let rate = 48000;
        // a 12 s tone
        let data: Vec<f32> = (0..rate * 12).flat_map(|i| {
            let v = (i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin() * 0.3;
            [v, v * 0.5]
        }).collect();
        let mid = crate::model::new_id();
        let mut c = Clip::new(t, "tone", ClipSource::Media(mid), 0.0, 12.0);
        c.audio.volume.set_key(0.0, -12.0);
        c.audio.volume.set_key(9.0, 0.0);
        p.clips.push(c);
        let mut map = crate::audio::AudioMap::new();
        map.insert(mid, Arc::new(crate::media::AudioBuffer { rate, data }));
        (p, map)
    }

    #[test]
    fn audio_blocks_match_the_live_mix_and_survive_a_split() {
        let (mut p, map) = audio_project();
        let rate = 48000;
        let keys = AudioKeys::new(&p, rate);
        assert_eq!(keys.blocks(), 3);
        // block 1 (5..10 s) against one continuous live mix
        let block = mix_block(&p, &map, 1, rate);
        let mut live = vec![0f32; (12 * rate) as usize * 2];
        crate::audio::mix(&p, &map, 0.0, rate, 1.0, &mut live);
        let off = (5 * rate) as usize * 2;
        let err = block.iter().zip(&live[off..]).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(err < 1e-4, "block differs from the live mix by {err}");
        // stored losslessly
        let dir = std::env::temp_dir().join(format!("ms-acache-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("b.flac");
        write_flac(&block, rate, &f).unwrap();
        let back = crate::media::decode_audio(&f, rate).unwrap();
        assert_eq!(back.data.len(), block.len());
        let err = back.data.iter().zip(&block).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(err < 1e-5, "FLAC changed the sound by {err}");
        let _ = std::fs::remove_dir_all(&dir);
        // cutting the clip leaves the sound (and the keys) alone
        let id = p.clips[0].id;
        p.split_at(id, 6.3);
        let after = AudioKeys::new(&p, rate);
        for b in 0..3 {
            assert_eq!(keys.key(b), after.key(b), "audio block {b} changed after a split");
        }
        // a louder clip is a new sound
        p.clips[0].audio.volume = crate::keyframe::Anim::new(3.0);
        let louder = AudioKeys::new(&p, rate);
        assert_ne!(keys.key(0), louder.key(0));
        assert_eq!(keys.key(2), louder.key(2));
    }

    #[test]
    fn keys_change_only_where_a_clip_changes() {
        let mut p = two_clips();
        let k1 = KeyCtx::new(&p, (64, 36));
        p.clips[1].source = ClipSource::Color([0.0, 0.0, 1.0, 1.0]);
        let k2 = KeyCtx::new(&p, (64, 36));
        assert_eq!(k1.seg_len, 30);
        assert_eq!(k1.frames, 240);
        assert_eq!(k1.key(10), k2.key(10), "frames of the untouched clip stay cached");
        assert_ne!(k1.key(200), k2.key(200), "frames of the edited clip are rendered again");
        assert_eq!(k1.segment_key(0), k2.segment_key(0));
        assert_ne!(k1.segment_key(5), k2.segment_key(5));
        assert_ne!(k1.key(10), k1.key(11), "every frame has its own key");
        assert_ne!(k1.key(10), KeyCtx::new(&p, (128, 72)).key(10), "another size is another cache");
    }

    #[test]
    fn job_writes_video_segments_that_play_back() {
        let dir = std::env::temp_dir().join(format!("ms-tcache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = two_clips();
        let run = |cache: &Arc<TimelineCache>, device| {
            let gpu = if device == crate::hwaccel::Device::Gpu { crate::gpu::GpuContext::headless() } else { None };
            let job = CacheJob::start(p.clone(), cache.clone(), (256, 144), (0, 240), false, device, gpu, 0, None, || {});
            while !job.is_finished() {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert!(job.error.lock().is_none(), "{:?}", job.error.lock());
            job.progress()
        };
        let keys = KeyCtx::new(&p, (256, 144));
        // the GPU encoder (or the CPU when this computer has none), then the CPU
        for device in [crate::hwaccel::Device::Gpu, crate::hwaccel::Device::Cpu] {
            let cache = Arc::new(TimelineCache::open(dir.clone()));
            cache.clear().unwrap();
            assert_eq!(run(&cache, device), (240, 240));
            // reopened from disk: eight one-second videos, nothing left to do
            let cache = Arc::new(TimelineCache::open(dir.clone()));
            assert_eq!(cache.len(), 8);
            assert_eq!(run(&cache, device), (0, 0));
            // software x264 leaves its name in the file; a GPU encoder doesn't
            let gpu = crate::hwaccel::pick(device, crate::hwaccel::Task::Cache).is_some();
            let (path, _) = cache.locate(&keys, 0).unwrap();
            let x264 = std::fs::read(&path).unwrap().windows(4).any(|w| w == b"x264");
            eprintln!("{device:?}: gpu encoder {gpu}, x264 {x264}");
            if gpu {
                assert!(!x264, "the GPU encoder was not used");
            } else if crate::export::has_encoder("libx264") {
                assert!(x264);
            }
            for (f, want) in [(5, [1.0, 0.0, 0.0]), (130, [0.0, 1.0, 0.0]), (239, [0.0, 1.0, 0.0])] {
                let (path, t) = cache.locate(&keys, f).unwrap();
                let mut dec = crate::media::VideoDecoder::open(&path, false).unwrap();
                let img = dec.frame_at(t, 1).unwrap();
                let c = img.px[72 * 256 + 128];
                assert!((0..3).all(|i| (c[i] - want[i]).abs() < 0.08), "{device:?} frame {f}: {c:?}");
            }
        }
        let cache = Arc::new(TimelineCache::open(dir.clone()));
        assert!(cache.locate(&keys, 240).is_none());
        cache.clear().unwrap();
        assert!(!dir.exists());
    }
}
