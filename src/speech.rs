//! Voice-to-text with whisper.cpp (OpenAI Whisper models, ~99 languages),
//! fully offline once a model has been downloaded.
//!
//! The timeline (or chosen clips) is mixed down to 16 kHz mono, transcribed on
//! a worker thread, and the result becomes subtitle cues in timeline time.

use crate::audio::{AudioMap, Mixer};
use crate::model::{Id, Project};
use crate::subtitles::Cue;
use anyhow::{Context, Result, bail};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Whisper wants 16 kHz mono.
pub const RATE: u32 = 16_000;

pub struct Model {
    pub id: &'static str,
    pub file: &'static str,
    pub label: &'static str,
    pub size_mb: u32,
}

pub const MODELS: &[Model] = &[
    Model { id: "tiny", file: "ggml-tiny.bin", label: "Tiny — fastest, rough", size_mb: 75 },
    Model { id: "base", file: "ggml-base.bin", label: "Base — fast, good for clear speech", size_mb: 142 },
    Model { id: "small", file: "ggml-small.bin", label: "Small — accurate (recommended)", size_mb: 466 },
    Model { id: "turbo", file: "ggml-large-v3-turbo-q5_0.bin", label: "Large v3 Turbo — best quality, slower", size_mb: 547 },
    Model { id: "medium", file: "ggml-medium.bin", label: "Medium — very accurate, slow", size_mb: 1500 },
    Model { id: "large", file: "ggml-large-v3.bin", label: "Large v3 — most accurate (best on the GPU)", size_mb: 3095 },
];

pub fn model(id: &str) -> &'static Model {
    MODELS.iter().find(|m| m.id == id).unwrap_or(&MODELS[2])
}

/// The heaviest model this build can run quickly: Large v3 when whisper.cpp
/// was built with a GPU backend and the AI features are set to the GPU.
pub fn default_model() -> &'static str {
    if gpu_available() && crate::hwaccel::ai_on_gpu() { "large" } else { "small" }
}

/// Whether whisper.cpp was built with a GPU backend (Vulkan, Metal).
pub fn gpu_available() -> bool {
    cfg!(any(feature = "gpu-speech", target_os = "macos"))
}

/// Where downloaded AI models live (speech, faces). On Windows they go to the
/// local (non-roaming) profile: they are big and can be downloaded again.
pub fn models_dir() -> PathBuf {
    if cfg!(windows) && std::env::var_os("XDG_CONFIG_HOME").is_none() {
        if let Some(l) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            return PathBuf::from(l).join("Motionsmith").join("models");
        }
    }
    crate::config::config_dir().join("models")
}

pub fn model_path(m: &Model) -> PathBuf {
    models_dir().join(m.file)
}

pub fn model_url(m: &Model) -> String {
    format!("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/{}", m.file)
}

/// Download a model (progress 0..1).
pub fn download_model(m: &Model, progress: &dyn Fn(f32)) -> Result<PathBuf> {
    let path = model_path(m);
    if !path.exists() {
        crate::stock::download(&model_url(m), &path, 4 << 30, progress).with_context(|| format!("downloading the {} speech model", m.id))?;
    }
    Ok(path)
}

/// Languages Whisper can recognise: (code, English name).
pub fn languages() -> Vec<(String, String)> {
    let mut v = Vec::new();
    for id in 0..=whisper_rs::get_lang_max_id() {
        if let (Some(code), Some(name)) = (whisper_rs::get_lang_str(id), whisper_rs::get_lang_str_full(id)) {
            let mut n = name.to_string();
            if let Some(f) = n.get_mut(0..1) {
                f.make_ascii_uppercase();
            }
            v.push((code.to_string(), n));
        }
    }
    v.sort_by(|a, b| a.1.cmp(&b.1));
    v
}

/// Streaming area-average resampler (good enough anti-aliasing for speech).
struct Down {
    step: f64,
    pos: f64,
    acc: f64,
    n: f64,
}

impl Down {
    fn new(from: u32, to: u32) -> Self {
        Self { step: to as f64 / from.max(1) as f64, pos: 0.0, acc: 0.0, n: 0.0 }
    }
    fn push(&mut self, x: f32, out: &mut Vec<f32>) {
        self.acc += x as f64;
        self.n += 1.0;
        self.pos += self.step;
        if self.pos >= 1.0 {
            self.pos -= 1.0;
            out.push((self.acc / self.n) as f32);
            self.acc = 0.0;
            self.n = 0.0;
        }
    }
}

/// Mix [start, end) of the timeline (optionally only some clips) to 16 kHz mono.
pub fn timeline_audio(p: &Project, audio: &AudioMap, start: f64, end: f64, only: Option<&[Id]>, cancel: &AtomicBool) -> Result<Vec<f32>> {
    let mut proj = p.clone();
    if let Some(ids) = only {
        proj.clips.retain(|c| ids.contains(&c.id) || c.link.map(|l| ids.contains(&l)).unwrap_or(false));
    }
    let rate = p.settings.sample_rate.max(8000);
    let frames = ((end - start).max(0.0) * rate as f64) as usize;
    let mut mixer = Mixer::new();
    let mut down = Down::new(rate, RATE);
    let mut out = Vec::with_capacity(frames / 3 + 16);
    let chunk = rate as usize;
    let mut buf = vec![0f32; chunk * 2];
    let mut i = 0;
    while i < frames {
        if cancel.load(Ordering::Relaxed) {
            bail!("cancelled");
        }
        let n = chunk.min(frames - i);
        let b = &mut buf[..n * 2];
        b.fill(0.0);
        mixer.mix(&proj, audio, start + i as f64 / rate as f64, rate, 1.0, b);
        for s in b.chunks_exact(2) {
            down.push((s[0] + s[1]) * 0.5, &mut out);
        }
        i += n;
    }
    Ok(out)
}

pub struct Options {
    /// None = detect automatically.
    pub language: Option<String>,
    /// Translate the speech to English.
    pub translate: bool,
    /// Longest caption line in characters (0 = whole sentences).
    pub max_chars: u32,
}

pub struct Transcript {
    pub cues: Vec<Cue>,
    /// Language that was used / detected (ISO 639-1).
    pub language: String,
}

fn quiet_logs() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    // route whisper.cpp / ggml logging to the (absent) `log` backend
    if std::env::var_os("MOTIONSMITH_WHISPER_LOG").is_none() {
        ONCE.call_once(whisper_rs::install_logging_hooks);
    }
}

/// Transcribe 16 kHz mono samples. `offset` is added to every timestamp.
pub fn transcribe(model: &std::path::Path, pcm: &[f32], offset: f64, opt: &Options, progress: Arc<AtomicU32>, cancel: Arc<AtomicBool>) -> Result<Transcript> {
    use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};
    quiet_logs();
    if pcm.len() < RATE as usize / 2 {
        bail!("there is no audio to transcribe");
    }
    let mut cp = WhisperContextParameters::default();
    // the GPU backend falls back to the processor when no device works
    cp.use_gpu(gpu_available() && crate::hwaccel::ai_on_gpu());
    let ctx = WhisperContext::new_with_params(model, cp).map_err(|e| anyhow::anyhow!("can't load the speech model: {e}"))?;
    let mut state = ctx.create_state().map_err(|e| anyhow::anyhow!("{e}"))?;
    let make = |strategy: SamplingStrategy| {
        let mut params = FullParams::new(strategy);
        let threads = crate::cpu::threads().min(16) as i32;
        params.set_n_threads(threads);
        params.set_language(Some(opt.language.as_deref().unwrap_or("auto")));
        params.set_translate(opt.translate);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_special(false);
        params.set_print_timestamps(false);
        params.set_suppress_blank(true);
        if opt.max_chars > 0 {
            // caption-sized pieces, cut between words
            params.set_token_timestamps(true);
            params.set_max_len(opt.max_chars as i32);
            params.set_split_on_word(true);
        }
        let p2 = progress.clone();
        params.set_progress_callback_safe(move |pct: i32| p2.store((pct.clamp(0, 100) as f32 / 100.0).to_bits(), Ordering::Relaxed));
        // whisper-rs 0.16's `set_abort_callback_safe` reads its boxed closure
        // with the wrong type and makes every encode fail: pass the flag itself
        unsafe extern "C" fn aborted(flag: *mut std::ffi::c_void) -> bool {
            // SAFETY: points at `cancel`'s AtomicBool, alive for the whole call
            unsafe { (*(flag as *const AtomicBool)).load(Ordering::Relaxed) }
        }
        // SAFETY: `cancel` outlives `state.full`, which is the only user
        unsafe {
            params.set_abort_callback(Some(aborted));
            params.set_abort_callback_user_data(Arc::as_ptr(&cancel) as *mut std::ffi::c_void);
        }
        params
    };
    let mut res = state.full(make(SamplingStrategy::BeamSearch { beam_size: 3, patience: -1.0 }), pcm);
    if res.is_err() && !cancel.load(Ordering::Relaxed) {
        // whisper.cpp occasionally fails a pass: retry once with plain decoding
        res = state.full(make(SamplingStrategy::Greedy { best_of: 2 }), pcm);
    }
    if cancel.load(Ordering::Relaxed) {
        bail!("cancelled");
    }
    res.map_err(|e| anyhow::anyhow!("speech recognition failed: {e}"))?;
    let mut cues: Vec<Cue> = Vec::new();
    for seg in state.as_iter() {
        let text = seg.to_str_lossy().map(|s| s.trim().to_string()).unwrap_or_default();
        // skip non-speech markers such as "[Music]" or "(applause)" alone
        if text.is_empty() || (text.starts_with(['[', '(']) && text.ends_with([']', ')']) && text.len() < 30) {
            continue;
        }
        let start = seg.start_timestamp() as f64 / 100.0 + offset;
        let end = (seg.end_timestamp() as f64 / 100.0 + offset).max(start + 0.3);
        cues.push(Cue { start, end, text });
    }
    refine(pcm, offset, &mut cues);
    // no overlaps, and a short gap so players switch cleanly
    for i in 1..cues.len() {
        let next = cues[i].start;
        if cues[i - 1].end > next {
            cues[i - 1].end = next.max(cues[i - 1].start + 0.1);
        }
    }
    let language = if opt.translate {
        "en".to_string()
    } else {
        opt.language.clone().or_else(|| whisper_rs::get_lang_str(state.full_lang_id_from_state()).map(str::to_string)).unwrap_or_else(|| "und".into())
    };
    progress.store(1f32.to_bits(), Ordering::Relaxed);
    Ok(Transcript { cues, language })
}

/// Whisper's segment times are coarse (a segment often "starts" in the
/// silence before it). Move each start / end onto the speech inside it.
fn refine(pcm: &[f32], offset: f64, cues: &mut [Cue]) {
    const HOP: usize = (RATE / 100) as usize; // 10 ms
    let rms: Vec<f32> = pcm.chunks(HOP).map(|c| (c.iter().map(|v| v * v).sum::<f32>() / c.len().max(1) as f32).sqrt()).collect();
    if rms.is_empty() {
        return;
    }
    let mut sorted = rms.clone();
    sorted.sort_by(f32::total_cmp);
    let floor = sorted[sorted.len() / 10];
    let peak = sorted[sorted.len() * 98 / 100];
    let thr = (floor * 4.0).max(peak * 0.06).max(1e-4);
    let frame = |t: f64| (((t - offset) * 100.0).max(0.0) as usize).min(rms.len());
    for c in cues.iter_mut() {
        let (a, b) = (frame(c.start), frame(c.end));
        if b <= a {
            continue;
        }
        let Some(first) = (a..b).find(|i| rms[*i] > thr) else { continue };
        let last = (a..b).rev().find(|i| rms[*i] > thr).unwrap_or(first);
        // a little lead-in / hang-over around the words
        c.start = offset + (first as f64 / 100.0 - 0.12).max(a as f64 / 100.0);
        c.end = (offset + (last as f64 + 1.0) / 100.0 + 0.35).min(offset + b as f64 / 100.0 + 0.35).max(c.start + 0.5);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downsamples_to_16k() {
        let mut d = Down::new(48000, RATE);
        let mut out = Vec::new();
        for i in 0..48000 {
            d.push(((i as f32) * 0.01).sin(), &mut out);
        }
        assert!((out.len() as i64 - 16000).abs() <= 1, "{}", out.len());
        let mut d = Down::new(44100, RATE);
        let mut out = Vec::new();
        for _ in 0..44100 {
            d.push(0.5, &mut out);
        }
        assert!((out.len() as i64 - 16000).abs() <= 1 && out.iter().all(|v| (v - 0.5).abs() < 1e-6));
    }

    /// End to end with real speech (downloads the tiny model, needs espeak-ng):
    /// `cargo test transcribes_speech -- --ignored --nocapture`
    /// (MS_STT_MODEL picks the model, MS_STT_CPU=1 keeps it off the GPU)
    #[test]
    #[ignore]
    fn transcribes_speech() {
        if std::env::var_os("MS_STT_CPU").is_some() {
            crate::hwaccel::set_ai_device(crate::hwaccel::Device::Cpu);
        }
        let dir = std::env::temp_dir().join(format!("ms-stt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let silence = vec![0f32; RATE as usize]; // 1 s before the speech
        let m = model(&std::env::var("MS_STT_MODEL").unwrap_or_else(|_| "base".into()));
        let path = download_model(m, &|_| {}).unwrap();
        for (voice, text) in [("en", "Hello everyone and welcome to my video about the mountains."), ("fr", "Bonjour à tous et bienvenue dans ma vidéo sur la montagne.")] {
            let wav = dir.join(format!("{voice}.wav"));
            assert!(std::process::Command::new("espeak-ng").args(["-v", voice, "-s", "140", "-w"]).arg(&wav).arg(text).status().unwrap().success());
            let buf = crate::media::decode_audio(&wav, 48000).unwrap();
            let mut d = Down::new(48000, RATE);
            let mut mono = Vec::new();
            for s in buf.data.chunks_exact(2) {
                d.push((s[0] + s[1]) * 0.5, &mut mono);
            }
            let mut input = silence.clone();
            input.extend(&mono);
            // espeak's robotic French fools language detection: choose it, as a user would
            let language = (voice != "en").then(|| voice.to_string());
            let t0 = std::time::Instant::now();
            let t = transcribe(&path, &input, 10.0, &Options { language, translate: false, max_chars: 0 }, Default::default(), Default::default()).unwrap();
            eprintln!("{voice}: {} in {:.2} s (GPU {})", m.id, t0.elapsed().as_secs_f64(), crate::hwaccel::ai_on_gpu());
            let all: String = t.cues.iter().map(|c| c.text.to_lowercase()).collect::<Vec<_>>().join(" ");
            eprintln!("{voice}: detected {} — {:?}", t.language, t.cues);
            assert_eq!(t.language, voice);
            assert!(all.contains(if voice == "en" { "welcome" } else { "à tous" }), "{all}");
            assert!(t.cues[0].start >= 10.5, "timestamps include the offset and the leading silence");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
