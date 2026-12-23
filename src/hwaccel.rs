//! Hardware acceleration.
//!
//! * **Decoding**: playback decoders use the GPU video engine (VA-API, CUDA,
//!   D3D11, VideoToolbox) when it can handle the file, and download the
//!   frames into memory for the compositor. Anything the GPU can't decode
//!   falls back to the normal software decoder, frame for frame.
//! * **Encoding**: export and proxies can use NVENC, Quick Sync, AMF, VA-API
//!   or VideoToolbox. Each encoder is test-run once (ffmpeg lists encoders
//!   it was built with, not the ones the computer can actually run).

use ffmpeg_the_third as ff;
use ff::ffi;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum HwEncoder {
    /// Software encoders (x264 / x265 / SVT-AV1): slowest, best quality per MB.
    #[default]
    Off,
    /// The first hardware encoder that works on this computer.
    Auto,
    Nvenc,
    Qsv,
    Amf,
    Vaapi,
    VideoToolbox,
}

impl HwEncoder {
    pub const ALL: [HwEncoder; 7] = [Self::Off, Self::Auto, Self::Nvenc, Self::Qsv, Self::Amf, Self::Vaapi, Self::VideoToolbox];
    /// Real devices, in the order Auto tries them.
    const DEVICES: [HwEncoder; 5] = [Self::Nvenc, Self::Vaapi, Self::Qsv, Self::Amf, Self::VideoToolbox];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off (software, best quality)",
            Self::Auto => "Auto (fastest available)",
            Self::Nvenc => "NVIDIA NVENC",
            Self::Qsv => "Intel Quick Sync",
            Self::Amf => "AMD AMF",
            Self::Vaapi => "VA-API (AMD / Intel on Linux)",
            Self::VideoToolbox => "Apple VideoToolbox",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Self::Off => "software",
            Self::Auto => "auto",
            Self::Nvenc => "NVENC",
            Self::Qsv => "Quick Sync",
            Self::Amf => "AMF",
            Self::Vaapi => "VA-API",
            Self::VideoToolbox => "VideoToolbox",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Codec {
    H264,
    Hevc,
    Av1,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HwPrefs {
    /// Decode video on the GPU for playback.
    pub decode: bool,
    /// Default encoder for exports (the Produce screen can change it).
    pub encoder: HwEncoder,
    /// Encoder for proxies: GPU, CPU or the faster of the two.
    pub proxy_device: Device,
    /// Encoder for the timeline cache: GPU, CPU or the faster of the two.
    pub cache_device: Device,
    /// Most of the processor Motionsmith may use, percent.
    pub cpu_limit: u8,
    /// Composite the preview on the GPU while playing.
    pub gpu_playback: bool,
    /// Where the AI features run (speech to text, faces, background removal).
    pub ai_device: Device,
}

impl Default for HwPrefs {
    fn default() -> Self {
        Self { decode: true, encoder: HwEncoder::Off, proxy_device: Device::Gpu, cache_device: Device::Gpu, cpu_limit: crate::cpu::DEFAULT_LIMIT, gpu_playback: true, ai_device: Device::Gpu }
    }
}

// ------------------------------------------------------------------ encoding

fn encoder_name(b: HwEncoder, c: Codec) -> Option<&'static str> {
    use Codec::*;
    use HwEncoder::*;
    Some(match (b, c) {
        (Nvenc, H264) => "h264_nvenc",
        (Nvenc, Hevc) => "hevc_nvenc",
        (Nvenc, Av1) => "av1_nvenc",
        (Qsv, H264) => "h264_qsv",
        (Qsv, Hevc) => "hevc_qsv",
        (Qsv, Av1) => "av1_qsv",
        (Amf, H264) => "h264_amf",
        (Amf, Hevc) => "hevc_amf",
        (Amf, Av1) => "av1_amf",
        (Vaapi, H264) => "h264_vaapi",
        (Vaapi, Hevc) => "hevc_vaapi",
        (Vaapi, Av1) => "av1_vaapi",
        (VideoToolbox, H264) => "h264_videotoolbox",
        (VideoToolbox, Hevc) => "hevc_videotoolbox",
        _ => return None,
    })
}

/// The first DRM render node (Linux VA-API device).
fn render_node() -> Option<String> {
    static NODE: OnceLock<Option<String>> = OnceLock::new();
    NODE.get_or_init(|| (128..136).map(|n| format!("/dev/dri/renderD{n}")).find(|p| std::path::Path::new(p).exists())).clone()
}

/// ffmpeg arguments for one hardware encoder.
#[derive(Clone, Debug, Default)]
pub struct EncArgs {
    /// Global options (before the inputs).
    pub global: Vec<String>,
    /// Filter to append to the video filter chain (uploading to the GPU).
    pub filter: Option<String>,
    /// Codec options (after the inputs).
    pub codec: Vec<String>,
    pub name: &'static str,
}

/// Arguments for `b` encoding `c` at a CRF-like quality `q` (0 best … 51).
pub fn args(b: HwEncoder, c: Codec, q: u32) -> Option<EncArgs> {
    let name = encoder_name(b, c)?;
    // AV1 on VA-API, Quick Sync and AMF uses a 0–255 quantiser
    let q = if c == Codec::Av1 && matches!(b, HwEncoder::Vaapi | HwEncoder::Qsv | HwEncoder::Amf) { (q.min(51) * 5).to_string() } else { q.min(51).to_string() };
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let mut a = EncArgs { name, ..Default::default() };
    match b {
        HwEncoder::Nvenc => a.codec = s(&["-c:v", name, "-preset", "p5", "-rc", "vbr", "-cq", &q, "-b:v", "0", "-pix_fmt", "yuv420p"]),
        HwEncoder::Qsv => a.codec = s(&["-c:v", name, "-preset", "medium", "-global_quality", &q, "-pix_fmt", "nv12"]),
        HwEncoder::Amf => a.codec = s(&["-c:v", name, "-quality", "quality", "-rc", "cqp", "-qp_i", &q, "-qp_p", &q, "-pix_fmt", "yuv420p"]),
        HwEncoder::Vaapi => {
            a.global = s(&["-vaapi_device", &render_node()?]);
            a.filter = Some("format=nv12,hwupload".into());
            a.codec = s(&["-c:v", name, "-qp", &q]);
        }
        HwEncoder::VideoToolbox => {
            // -q:v is 1 (worst) … 100 (best)
            let vq = (100.0 - q.parse::<f32>().unwrap_or(23.0).min(51.0) * 1.6).clamp(20.0, 95.0).round().to_string();
            a.codec = s(&["-c:v", name, "-q:v", &vq, "-pix_fmt", "yuv420p"]);
        }
        HwEncoder::Off | HwEncoder::Auto => return None,
    }
    if c == Codec::Hevc {
        a.codec.extend(s(&["-tag:v", "hvc1"]));
    }
    Some(a)
}

fn tested() -> &'static Mutex<HashMap<(HwEncoder, Codec), bool>> {
    static T: OnceLock<Mutex<HashMap<(HwEncoder, Codec), bool>>> = OnceLock::new();
    T.get_or_init(Default::default)
}

/// Does `b` really encode `c` here? Runs a three-frame test encode once.
pub fn works(b: HwEncoder, c: Codec) -> bool {
    if let Some(r) = tested().lock().get(&(b, c)) {
        return *r;
    }
    let ok = (|| {
        let a = args(b, c, 28)?;
        if !crate::export::has_encoder(a.name) {
            return Some(false);
        }
        let mut cmd = crate::platform::ffmpeg();
        cmd.args(["-hide_banner", "-nostdin", "-loglevel", "error"]).args(&a.global);
        cmd.args(["-f", "lavfi", "-i", "color=c=gray:s=320x240:r=25:d=0.4"]);
        if let Some(f) = &a.filter {
            cmd.args(["-vf", f]);
        }
        cmd.args(&a.codec).args(["-frames:v", "5", "-f", "null", "-"]);
        Some(cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false))
    })()
    .unwrap_or(false);
    tested().lock().insert((b, c), ok);
    ok
}

/// Has the background probe finished? (UI lists then show what works.)
pub fn probed() -> bool {
    PROBED.load(Ordering::Relaxed)
}
static PROBED: AtomicBool = AtomicBool::new(false);
/// The H.264 encoder and its full-GPU pipelines are known.
static PIPES_PROBED: AtomicBool = AtomicBool::new(false);

/// Test every encoder in the background so the UI never waits for it.
pub fn probe_in_background() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    std::thread::Builder::new()
        .name("hw-probe".into())
        .spawn(|| {
            // H.264 first (proxies and the cache use it), with its full-GPU pipelines
            if let Some(b) = resolve(HwEncoder::Auto, Codec::H264) {
                proxy_pipe(b, 960, 540);
                cache_pipe(b);
            }
            PIPES_PROBED.store(true, Ordering::Relaxed);
            for c in [Codec::H264, Codec::Hevc, Codec::Av1] {
                for b in HwEncoder::DEVICES {
                    works(b, c);
                }
            }
            PROBED.store(true, Ordering::Relaxed);
        })
        .ok();
}

/// Hardware encoders that work for `c` (empty until probed).
pub fn available(c: Codec) -> Vec<HwEncoder> {
    let t = tested().lock();
    HwEncoder::DEVICES.into_iter().filter(|b| t.get(&(*b, c)) == Some(&true)).collect()
}

/// The encoder to use for `pref`: `None` means software.
pub fn resolve(pref: HwEncoder, c: Codec) -> Option<HwEncoder> {
    match pref {
        HwEncoder::Off => None,
        HwEncoder::Auto => HwEncoder::DEVICES.into_iter().find(|b| works(*b, c)),
        b => works(b, c).then_some(b),
    }
}

// ------------------------------------------------------------------ CPU or GPU

/// Where proxies and the timeline cache are encoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum Device {
    /// Older settings: the same as `Gpu`.
    Auto,
    /// The graphics card does the whole job (falls back to the CPU if it has no encoder).
    #[default]
    Gpu,
    /// Software encoder on the processor.
    Cpu,
}

impl Device {
    pub const ALL: [Device; 2] = [Device::Gpu, Device::Cpu];
    pub fn label(self) -> &'static str {
        match self {
            Device::Auto | Device::Gpu => "GPU",
            Device::Cpu => "CPU",
        }
    }
}

static AI_GPU: AtomicBool = AtomicBool::new(true);

/// Run the AI features (speech to text, faces, background removal, point
/// tracking) on the GPU.
pub fn set_ai_device(d: Device) {
    AI_GPU.store(d != Device::Cpu, Ordering::Relaxed);
}

pub fn ai_on_gpu() -> bool {
    AI_GPU.load(Ordering::Relaxed)
}

/// The two encoding jobs that can run on either.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Task {
    /// Proxies: a camera file scaled down to an edit-friendly copy.
    Proxy,
    /// Timeline cache: rendered frames piped in, encoded next to the renderer.
    Cache,
}

/// Software H.264 arguments used by proxies and the cache.
pub fn cpu_h264(crf: u32) -> Vec<String> {
    let crf = crf.to_string();
    let v: &[&str] = if crate::export::has_encoder("libx264") { &["-c:v", "libx264", "-preset", "veryfast", "-tune", "fastdecode", "-crf", &crf] } else { &["-c:v", "mpeg4", "-q:v", "3"] };
    v.iter().map(|s| s.to_string()).collect()
}

/// Does this ffmpeg have the filter `name`?
pub fn has_filter(name: &str) -> bool {
    static LIST: OnceLock<String> = OnceLock::new();
    let list = LIST.get_or_init(|| {
        crate::platform::ffmpeg()
            .args(["-hide_banner", "-filters"])
            .stderr(Stdio::null())
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    });
    list.lines().any(|l| l.split_whitespace().nth(1) == Some(name))
}

/// A job done entirely on the graphics card: besides encoding, the frames
/// are decoded (or uploaded), scaled and converted to YUV there.
#[derive(Clone, Debug, Default)]
pub struct GpuPipe {
    /// Options before the input (hardware decoding / device).
    pub input: Vec<String>,
    /// The whole video filter chain.
    pub filter: String,
}

/// Proxies on the GPU: decode, scale to `w`×`h` and encode there.
pub fn proxy_pipe(b: HwEncoder, w: u32, h: u32) -> Option<GpuPipe> {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let (input, filter, name) = match b {
        HwEncoder::Vaapi => (s(&["-hwaccel", "vaapi", "-hwaccel_device", &render_node()?, "-hwaccel_output_format", "vaapi"]), format!("scale_vaapi=w={w}:h={h}:format=nv12"), "scale_vaapi"),
        HwEncoder::Qsv => (s(&["-hwaccel", "qsv", "-hwaccel_output_format", "qsv"]), format!("scale_qsv=w={w}:h={h}:format=nv12"), "scale_qsv"),
        HwEncoder::Nvenc => (s(&["-hwaccel", "cuda", "-hwaccel_output_format", "cuda"]), format!("scale_cuda=w={w}:h={h}:format=nv12"), "scale_cuda"),
        HwEncoder::VideoToolbox => (s(&["-hwaccel", "videotoolbox", "-hwaccel_output_format", "videotoolbox_vld"]), format!("scale_vt=w={w}:h={h}"), "scale_vt"),
        _ => return None,
    };
    has_filter(name).then_some(GpuPipe { input, filter })
}

/// Whether the driver converts RGB to YUV for the cache (tested once).
static CACHE_PIPE_OK: OnceLock<bool> = OnceLock::new();

/// The timeline cache on the GPU: rendered RGB frames are uploaded and
/// converted to YUV (BT.709, TV range) by the graphics card.
pub fn cache_pipe(b: HwEncoder) -> Option<GpuPipe> {
    if b != HwEncoder::Vaapi || !has_filter("scale_vaapi") {
        return None;
    }
    let pipe = GpuPipe {
        input: vec!["-vaapi_device".into(), render_node()?],
        filter: "format=rgb0,hwupload,scale_vaapi=format=nv12:out_color_matrix=bt709:out_range=tv".into(),
    };
    // the driver must convert RGB surfaces: tried once with a few frames
    let ok = *CACHE_PIPE_OK.get_or_init(|| {
        let Some(a) = args(b, Codec::H264, 28) else { return false };
        let mut cmd = crate::platform::ffmpeg();
        cmd.args(["-hide_banner", "-nostdin", "-loglevel", "error"]).args(&pipe.input);
        cmd.args(["-f", "lavfi", "-i", "testsrc2=s=320x240:r=25:d=0.4,format=rgb24", "-vf", &pipe.filter]);
        cmd.args(&a.codec).args(["-frames:v", "5", "-f", "null", "-"]);
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false)
    });
    ok.then_some(pipe)
}

/// The hardware encoder to use for `task` (`None` = the CPU).
pub fn pick(device: Device, _task: Task) -> Option<HwEncoder> {
    match device {
        Device::Cpu => None,
        Device::Auto | Device::Gpu => resolve(HwEncoder::Auto, Codec::H264),
    }
}

/// What `device` means for `task` right now, for the settings page.
pub fn describe(device: Device, task: Task) -> String {
    match device {
        Device::Cpu => "Software H.264 on the processor".into(),
        Device::Auto | Device::Gpu => match resolve_cached() {
            Some(Some(b)) => {
                let whole = match task {
                    Task::Proxy => PIPES_PROBED.load(Ordering::Relaxed) && proxy_pipe(b, 960, 540).is_some(),
                    // known after the background probe; never tested from the UI thread
                    Task::Cache => b == HwEncoder::Vaapi && CACHE_PIPE_OK.get() == Some(&true),
                };
                let what = match (task, whole) {
                    (Task::Proxy, true) => "decoded, scaled and encoded",
                    (Task::Cache, true) => "colour-converted and encoded",
                    _ => "encoded",
                };
                format!("{} on the graphics card: {what} there", b.short())
            }
            Some(None) => "No working GPU encoder: the CPU is used".into(),
            None => "Testing the GPU encoders…".into(),
        },
    }
}

/// The first working hardware H.264 encoder, if the probe already knows.
fn resolve_cached() -> Option<Option<HwEncoder>> {
    let t = tested().lock();
    if let Some(b) = HwEncoder::DEVICES.into_iter().find(|b| t.get(&(*b, Codec::H264)) == Some(&true)) {
        return Some(Some(b));
    }
    HwEncoder::DEVICES.iter().all(|b| t.contains_key(&(*b, Codec::H264))).then_some(None)
}

// ------------------------------------------------------------------ decoding

static DECODE: AtomicBool = AtomicBool::new(false);

/// Turn GPU decoding on or off for decoders opened from now on.
pub fn set_decode(on: bool) {
    DECODE.store(on, Ordering::Relaxed);
}

pub fn decode_enabled() -> bool {
    DECODE.load(Ordering::Relaxed)
}

struct HwDevice(*mut ffi::AVBufferRef);
// SAFETY: AVBufferRef reference counting is atomic; the device context is
// only read after creation and FFmpeg's hwcontexts are thread-safe to share.
unsafe impl Send for HwDevice {}

fn devices() -> &'static Mutex<HashMap<u32, HwDevice>> {
    static D: OnceLock<Mutex<HashMap<u32, HwDevice>>> = OnceLock::new();
    D.get_or_init(Default::default)
}

/// A shared device of type `t` (null if this computer has none).
fn device(t: ffi::AVHWDeviceType) -> *mut ffi::AVBufferRef {
    let mut map = devices().lock();
    map.entry(t.0)
        .or_insert_with(|| {
            let mut r: *mut ffi::AVBufferRef = std::ptr::null_mut();
            // SAFETY: plain FFI call; `r` is only kept on success
            let ok = unsafe { ffi::av_hwdevice_ctx_create(&mut r, t, std::ptr::null(), std::ptr::null_mut(), 0) } >= 0;
            HwDevice(if ok { r } else { std::ptr::null_mut() })
        })
        .0
}

/// Device types to try, in order, for this platform.
fn preferred() -> &'static [ffi::AVHWDeviceType] {
    if cfg!(target_os = "macos") {
        &[ffi::AVHWDeviceType::VIDEOTOOLBOX]
    } else if cfg!(windows) {
        if nvidia() { &[ffi::AVHWDeviceType::CUDA, ffi::AVHWDeviceType::D3D11VA, ffi::AVHWDeviceType::DXVA2] } else { &[ffi::AVHWDeviceType::D3D11VA, ffi::AVHWDeviceType::DXVA2] }
    } else if nvidia() {
        &[ffi::AVHWDeviceType::CUDA, ffi::AVHWDeviceType::VAAPI]
    } else {
        &[ffi::AVHWDeviceType::VAAPI]
    }
}

/// Is the NVIDIA driver installed? (Saves FFmpeg trying — and complaining
/// about — CUDA on AMD / Intel computers.)
fn nvidia() -> bool {
    static N: OnceLock<bool> = OnceLock::new();
    *N.get_or_init(|| {
        let lib = if cfg!(windows) { "nvcuda.dll" } else { "libcuda.so.1" };
        // SAFETY: loading the driver library only runs its initialisers
        unsafe { libloading::Library::new(lib) }.is_ok()
    })
}

/// Codecs worth sending to the GPU (still images and intra codecs decode
/// faster on the CPU than the round trip costs).
fn gpu_codec(id: ff::codec::Id) -> bool {
    use ff::codec::Id;
    matches!(id, Id::H264 | Id::HEVC | Id::VP9 | Id::AV1 | Id::MPEG2VIDEO | Id::VP8 | Id::VC1)
}

/// Attach a GPU device to a decoder context before it is opened. Returns
/// the device name on success.
pub fn attach(ctx: &mut ff::codec::context::Context) -> Option<&'static str> {
    if !decode_enabled() || !gpu_codec(ctx.id()) {
        return None;
    }
    let codec = ff::decoder::find(ctx.id())?;
    // SAFETY: walks the codec's static hw-config table; sets the context's
    // device before avcodec_open2 as the FFmpeg API requires.
    unsafe {
        let mut types = Vec::new();
        for i in 0.. {
            let cfg = ffi::avcodec_get_hw_config(codec.as_ptr(), i);
            if cfg.is_null() {
                break;
            }
            if (*cfg).methods & ffi::AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX.0 as i32 != 0 {
                types.push((*cfg).device_type);
            }
        }
        for t in preferred() {
            if !types.contains(t) {
                continue;
            }
            let dev = device(*t);
            if dev.is_null() {
                continue;
            }
            (*ctx.as_mut_ptr()).hw_device_ctx = ffi::av_buffer_ref(dev);
            return Some(match *t {
                ffi::AVHWDeviceType::CUDA => "CUDA",
                ffi::AVHWDeviceType::VAAPI => "VA-API",
                ffi::AVHWDeviceType::D3D11VA => "D3D11",
                ffi::AVHWDeviceType::DXVA2 => "DXVA2",
                _ => "VideoToolbox",
            });
        }
    }
    None
}

/// Frames downloaded from the GPU so far (diagnostics and tests).
pub static DOWNLOADED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Copy a GPU frame into memory. `Ok(None)` if `f` already is in memory.
pub fn download(f: &ff::frame::Video) -> Result<Option<ff::frame::Video>, ()> {
    // SAFETY: reads the frame's hw context pointer and uses the documented
    // transfer API into a freshly allocated frame.
    unsafe {
        if (*f.as_ptr()).hw_frames_ctx.is_null() {
            return Ok(None);
        }
        let mut sw = ff::frame::Video::empty();
        if ffi::av_hwframe_transfer_data(sw.as_mut_ptr(), f.as_ptr(), 0) < 0 {
            return Err(());
        }
        ffi::av_frame_copy_props(sw.as_mut_ptr(), f.as_ptr());
        DOWNLOADED.fetch_add(1, Ordering::Relaxed);
        Ok(Some(sw))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hevc_gets_the_apple_tag_and_vaapi_uploads() {
        if let Some(a) = args(HwEncoder::Nvenc, Codec::Hevc, 23) {
            assert!(a.codec.windows(2).any(|w| w == ["-tag:v", "hvc1"]));
        }
        assert!(args(HwEncoder::VideoToolbox, Codec::Av1, 23).is_none());
        assert!(args(HwEncoder::Off, Codec::H264, 23).is_none());
        if render_node().is_some() {
            let a = args(HwEncoder::Vaapi, Codec::H264, 23).unwrap();
            assert_eq!(a.filter.as_deref(), Some("format=nv12,hwupload"));
            assert_eq!(a.global[0], "-vaapi_device");
        }
    }
}
