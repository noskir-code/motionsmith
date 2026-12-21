//! Export ("Produce"): renders frames with the compositor and pipes them to
//! the ffmpeg command-line encoder, with the mixed audio supplied as a WAV.

use crate::audio::{self, AudioMap};
use crate::img::Img;
use crate::model::Project;
use crate::render::Renderer;
use anyhow::{Context, Result, anyhow, bail};
use parking_lot::Mutex;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Mp4H264,
    Mp4H265,
    Mp4Av1,
    WebmVp9,
    MovProRes,
    MkvLossless,
    Gif,
    M4a,
    Mp3,
    Wav,
    Flac,
    PngSequence,
}

impl Format {
    pub const ALL: [Format; 12] = [
        Format::Mp4H264,
        Format::Mp4H265,
        Format::Mp4Av1,
        Format::WebmVp9,
        Format::MovProRes,
        Format::MkvLossless,
        Format::Gif,
        Format::PngSequence,
        Format::M4a,
        Format::Mp3,
        Format::Wav,
        Format::Flac,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Format::Mp4H264 => "MP4 — H.264 / AVC",
            Format::Mp4H265 => "MP4 — H.265 / HEVC",
            Format::Mp4Av1 => "MP4 — AV1",
            Format::WebmVp9 => "WebM — VP9 + Opus",
            Format::MovProRes => "MOV — Apple ProRes 422 HQ",
            Format::MkvLossless => "MKV — FFV1 Lossless",
            Format::Gif => "Animated GIF",
            Format::PngSequence => "PNG Image Sequence",
            Format::M4a => "Audio — AAC (.m4a)",
            Format::Mp3 => "Audio — MP3",
            Format::Wav => "Audio — WAV (PCM)",
            Format::Flac => "Audio — FLAC",
        }
    }

    pub fn blurb(self) -> &'static str {
        match self {
            Format::Mp4H264 => "Plays everywhere. Best for YouTube, social media and sharing.",
            Format::Mp4H265 => "Half the size of H.264 at the same quality. Modern devices.",
            Format::Mp4Av1 => "Next-gen open codec, smallest files, slower to encode.",
            Format::WebmVp9 => "Open web format, great for browsers.",
            Format::MovProRes => "Intermediate codec for further editing / grading.",
            Format::MkvLossless => "Mathematically lossless archive master. Huge files.",
            Format::Gif => "Short silent loops for chats and the web.",
            Format::PngSequence => "One PNG per frame for VFX pipelines.",
            Format::M4a => "Compressed audio only.",
            Format::Mp3 => "Universal compressed audio only.",
            Format::Wav => "Uncompressed audio only.",
            Format::Flac => "Lossless compressed audio only.",
        }
    }

    pub fn ext(self) -> &'static str {
        match self {
            Format::Mp4H264 | Format::Mp4H265 | Format::Mp4Av1 => "mp4",
            Format::WebmVp9 => "webm",
            Format::MovProRes => "mov",
            Format::MkvLossless => "mkv",
            Format::Gif => "gif",
            Format::PngSequence => "png",
            Format::M4a => "m4a",
            Format::Mp3 => "mp3",
            Format::Wav => "wav",
            Format::Flac => "flac",
        }
    }

    pub fn has_video(self) -> bool {
        !matches!(self, Format::M4a | Format::Mp3 | Format::Wav | Format::Flac)
    }

    pub fn has_audio(self) -> bool {
        !matches!(self, Format::Gif | Format::PngSequence)
    }

    pub fn uses_quality(self) -> bool {
        matches!(self, Format::Mp4H264 | Format::Mp4H265 | Format::Mp4Av1 | Format::WebmVp9 | Format::M4a | Format::Mp3)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    Draft,
    Good,
    High,
    Best,
}

impl Quality {
    pub const ALL: [Quality; 4] = [Quality::Draft, Quality::Good, Quality::High, Quality::Best];
    pub fn label(self) -> &'static str {
        match self {
            Quality::Draft => "Draft (small)",
            Quality::Good => "Good",
            Quality::High => "High",
            Quality::Best => "Best (large)",
        }
    }
    fn crf(self, f: Format) -> u32 {
        let base = match self {
            Quality::Draft => 30,
            Quality::Good => 24,
            Quality::High => 19,
            Quality::Best => 15,
        };
        match f {
            Format::Mp4H265 => base + 4,
            Format::WebmVp9 => base + 8,
            Format::Mp4Av1 => base + 8,
            _ => base,
        }
    }
    fn audio_kbps(self) -> u32 {
        match self {
            Quality::Draft => 96,
            Quality::Good => 160,
            Quality::High => 256,
            Quality::Best => 320,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ExportSettings {
    pub path: PathBuf,
    pub format: Format,
    pub width: u32,
    pub height: u32,
    pub quality: Quality,
    pub range: (f64, f64),
    pub hw_accel: bool,
}

#[derive(Clone, Default)]
pub struct Status {
    pub frame: u64,
    pub total: u64,
    pub stage: String,
    pub done: bool,
    pub error: Option<String>,
    pub preview: Option<(usize, usize, Arc<Vec<u8>>)>,
    pub elapsed: f64,
    pub output: Option<PathBuf>,
}

pub struct ExportJob {
    pub status: Arc<Mutex<Status>>,
    pub cancel: Arc<AtomicBool>,
    pub started: Instant,
}

impl ExportJob {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
    pub fn finished(&self) -> bool {
        self.status.lock().done
    }
}

pub fn ffmpeg_available() -> bool {
    static OK: OnceLock<bool> = OnceLock::new();
    *OK.get_or_init(|| Command::new("ffmpeg").arg("-version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok())
}

pub fn has_encoder(name: &str) -> bool {
    static LIST: OnceLock<String> = OnceLock::new();
    let list = LIST.get_or_init(|| {
        Command::new("ffmpeg")
            .args(["-hide_banner", "-encoders"])
            .stderr(Stdio::null())
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    });
    list.lines().any(|l| l.split_whitespace().nth(1) == Some(name))
}

fn video_args(s: &ExportSettings) -> Vec<String> {
    let crf = s.quality.crf(s.format).to_string();
    let v: Vec<&str> = match s.format {
        Format::Mp4H264 => {
            if s.hw_accel && has_encoder("h264_vaapi") {
                vec!["-vaapi_device", "/dev/dri/renderD128", "-vf", "format=nv12,hwupload", "-c:v", "h264_vaapi", "-qp", "REPLACE_CRF"]
            } else if has_encoder("libx264") {
                vec!["-c:v", "libx264", "-preset", "medium", "-crf", "REPLACE_CRF", "-pix_fmt", "yuv420p"]
            } else if has_encoder("libopenh264") {
                vec!["-c:v", "libopenh264", "-b:v", "12M", "-pix_fmt", "yuv420p"]
            } else {
                vec!["-c:v", "mpeg4", "-q:v", "3", "-pix_fmt", "yuv420p"]
            }
        }
        Format::Mp4H265 => {
            if s.hw_accel && has_encoder("hevc_vaapi") {
                vec!["-vaapi_device", "/dev/dri/renderD128", "-vf", "format=nv12,hwupload", "-c:v", "hevc_vaapi", "-qp", "REPLACE_CRF", "-tag:v", "hvc1"]
            } else {
                vec!["-c:v", "libx265", "-preset", "medium", "-crf", "REPLACE_CRF", "-pix_fmt", "yuv420p", "-tag:v", "hvc1"]
            }
        }
        Format::Mp4Av1 => {
            if has_encoder("libsvtav1") {
                vec!["-c:v", "libsvtav1", "-preset", "8", "-crf", "REPLACE_CRF", "-pix_fmt", "yuv420p"]
            } else {
                vec!["-c:v", "libaom-av1", "-cpu-used", "6", "-crf", "REPLACE_CRF", "-b:v", "0", "-pix_fmt", "yuv420p"]
            }
        }
        Format::WebmVp9 => vec!["-c:v", "libvpx-vp9", "-crf", "REPLACE_CRF", "-b:v", "0", "-row-mt", "1", "-deadline", "good", "-cpu-used", "2", "-pix_fmt", "yuv420p"],
        Format::MovProRes => vec!["-c:v", "prores_ks", "-profile:v", "3", "-pix_fmt", "yuv422p10le"],
        Format::MkvLossless => vec!["-c:v", "ffv1", "-level", "3", "-pix_fmt", "yuv444p"],
        Format::Gif => vec!["-vf", "split[s0][s1];[s0]palettegen=stats_mode=diff[p];[s1][p]paletteuse=dither=bayer:bayer_scale=4", "-loop", "0"],
        Format::PngSequence => vec!["-c:v", "png"],
        _ => vec![],
    };
    v.into_iter().map(|a| if a == "REPLACE_CRF" { crf.clone() } else { a.to_string() }).collect()
}

fn audio_args(s: &ExportSettings) -> Vec<String> {
    let kbps = format!("{}k", s.quality.audio_kbps());
    let v: Vec<String> = match s.format {
        Format::Mp4H264 | Format::Mp4H265 | Format::Mp4Av1 | Format::M4a => {
            vec!["-c:a".into(), "aac".into(), "-b:a".into(), kbps]
        }
        Format::WebmVp9 => vec!["-c:a".into(), "libopus".into(), "-b:a".into(), kbps],
        Format::MovProRes | Format::Wav => vec!["-c:a".into(), "pcm_s16le".into()],
        Format::MkvLossless | Format::Flac => vec!["-c:a".into(), "flac".into()],
        Format::Mp3 => vec!["-c:a".into(), "libmp3lame".into(), "-b:a".into(), kbps],
        Format::Gif | Format::PngSequence => vec![],
    };
    v
}

fn write_wav_f32(path: &Path, data: &[f32], rate: u32) -> Result<()> {
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    let bytes = (data.len() * 4) as u32;
    f.write_all(b"RIFF")?;
    f.write_all(&(36 + bytes).to_le_bytes())?;
    f.write_all(b"WAVEfmt ")?;
    f.write_all(&16u32.to_le_bytes())?;
    f.write_all(&3u16.to_le_bytes())?; // IEEE float
    f.write_all(&2u16.to_le_bytes())?;
    f.write_all(&rate.to_le_bytes())?;
    f.write_all(&(rate * 8).to_le_bytes())?;
    f.write_all(&8u16.to_le_bytes())?;
    f.write_all(&32u16.to_le_bytes())?;
    f.write_all(b"data")?;
    f.write_all(&bytes.to_le_bytes())?;
    for s in data {
        f.write_all(&s.to_le_bytes())?;
    }
    f.flush()?;
    Ok(())
}

pub fn start(project: Arc<Project>, audio: AudioMap, settings: ExportSettings) -> ExportJob {
    let status = Arc::new(Mutex::new(Status { stage: "Preparing…".into(), ..Default::default() }));
    let cancel = Arc::new(AtomicBool::new(false));
    let job = ExportJob { status: status.clone(), cancel: cancel.clone(), started: Instant::now() };
    std::thread::Builder::new()
        .name("export".into())
        .spawn(move || {
            let t0 = Instant::now();
            let res = run(&project, &audio, &settings, &status, &cancel, t0);
            let mut st = status.lock();
            st.elapsed = t0.elapsed().as_secs_f64();
            st.done = true;
            match res {
                Ok(()) => {
                    st.stage = "Finished".into();
                    st.output = Some(settings.path.clone());
                }
                Err(e) => {
                    if cancel.load(Ordering::Relaxed) {
                        st.stage = "Cancelled".into();
                    } else {
                        st.stage = "Failed".into();
                        st.error = Some(format!("{e:#}"));
                    }
                }
            }
        })
        .expect("spawn export thread");
    job
}

fn run(
    p: &Project,
    audio: &AudioMap,
    s: &ExportSettings,
    status: &Mutex<Status>,
    cancel: &AtomicBool,
    t0: Instant,
) -> Result<()> {
    if !ffmpeg_available() {
        bail!("The `ffmpeg` program was not found in PATH; it is required for exporting.");
    }
    let (start, end) = s.range;
    if end <= start {
        bail!("Nothing to export: the timeline is empty.");
    }
    let rate = p.settings.sample_rate.max(8000);
    let tmp_dir = std::env::temp_dir();
    let wav = tmp_dir.join(format!("motionsmith-{}-{}.wav", std::process::id(), t0.elapsed().as_nanos()));
    let need_audio = s.format.has_audio();
    if need_audio {
        status.lock().stage = "Mixing audio…".into();
        let frames = ((end - start) * rate as f64).ceil() as usize;
        let mut data = vec![0f32; frames * 2];
        // mix in chunks so cancel stays responsive
        let chunk = rate as usize * 2;
        let mut i = 0;
        let mut mixer = audio::Mixer::new();
        while i < frames {
            if cancel.load(Ordering::Relaxed) {
                bail!("cancelled");
            }
            let n = chunk.min(frames - i);
            mixer.mix(p, audio, start + i as f64 / rate as f64, rate, 1.0, &mut data[i * 2..(i + n) * 2]);
            i += n;
        }
        write_wav_f32(&wav, &data, rate).context("writing temporary audio")?;
    }
    let _cleanup = TempFile(wav.clone());

    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error", "-y"]);
    let (w, h) = (s.width.max(2) & !1, s.height.max(2) & !1);
    let fps = format!("{}/{}", p.settings.fps_num, p.settings.fps_den.max(1));
    if s.format.has_video() {
        cmd.args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-s", &format!("{w}x{h}"), "-r", &fps, "-i", "-"]);
    }
    if need_audio {
        cmd.arg("-i").arg(&wav);
    }
    if s.format.has_video() {
        cmd.args(["-map", "0:v"]);
        if need_audio {
            cmd.args(["-map", "1:a"]);
        }
        cmd.args(video_args(s));
    }
    if need_audio {
        cmd.args(audio_args(s));
    }
    if matches!(s.format, Format::Mp4H264 | Format::Mp4H265 | Format::Mp4Av1 | Format::M4a) {
        cmd.args(["-movflags", "+faststart"]);
    }
    let out_path = if s.format == Format::PngSequence {
        let stem = s.path.with_extension("");
        PathBuf::from(format!("{}_%05d.png", stem.display()))
    } else {
        s.path.clone()
    };
    cmd.arg(&out_path);
    cmd.stdin(if s.format.has_video() { Stdio::piped() } else { Stdio::null() });
    cmd.stdout(Stdio::null());
    cmd.stderr(Stdio::piped());
    let mut child = cmd.spawn().context("starting ffmpeg")?;
    let mut stderr = child.stderr.take().unwrap();
    let err_reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        s
    });

    if s.format.has_video() {
        let mut stdin = child.stdin.take().unwrap();
        let fd = p.settings.frame_dur();
        let total = ((end - start) / fd).round().max(1.0) as u64;
        {
            let mut st = status.lock();
            st.total = total;
            st.stage = "Rendering video…".into();
        }
        let mut renderer = Renderer::new();
        let mut rgb = Vec::new();
        for f in 0..total {
            if cancel.load(Ordering::Relaxed) {
                drop(stdin);
                let _ = child.kill();
                let _ = child.wait();
                bail!("cancelled");
            }
            let t = start + f as f64 * fd;
            let img = renderer.render(p, t, w as usize, h as usize);
            img.to_rgb8_over_black(&mut rgb);
            if let Err(e) = stdin.write_all(&rgb) {
                drop(stdin);
                let _ = child.wait();
                let msg = err_reader.join().unwrap_or_default();
                return Err(anyhow!("encoder stopped: {e}\n{msg}"));
            }
            let mut st = status.lock();
            st.frame = f + 1;
            st.elapsed = t0.elapsed().as_secs_f64();
            if f % 8 == 0 {
                let small = preview_of(&img);
                st.preview = Some(small);
            }
        }
        drop(stdin);
        status.lock().stage = "Finalizing…".into();
    } else {
        status.lock().stage = "Encoding audio…".into();
    }
    let code = child.wait()?;
    let msg = err_reader.join().unwrap_or_default();
    if !code.success() {
        bail!("ffmpeg failed ({code}):\n{msg}");
    }
    Ok(())
}

fn preview_of(img: &Img) -> (usize, usize, Arc<Vec<u8>>) {
    let w = 480usize.min(img.w);
    let h = (img.h * w / img.w.max(1)).max(1);
    let small = img.resized(w, h);
    (w, h, Arc::new(small.to_rgba8()))
}

struct TempFile(PathBuf);
impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Save a single image (snapshot) to PNG/JPG via ffmpeg.
pub fn save_still(img: &Img, path: &Path) -> Result<()> {
    if !ffmpeg_available() {
        bail!("ffmpeg not found");
    }
    let mut child = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgba", "-s"])
        .arg(format!("{}x{}", img.w, img.h))
        .args(["-i", "-", "-frames:v", "1"])
        .arg(path)
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child.stdin.take().unwrap().write_all(&img.to_rgba8())?;
    let out = child.wait_with_output()?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr));
    }
    Ok(())
}
