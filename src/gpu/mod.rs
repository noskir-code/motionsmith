//! GPU compositor used to play the preview and build the timeline cache.
//!
//! The CPU decodes and prepares what only it can do (see
//! [`crate::render::Renderer::plan`]); the GPU then
//! - converts video frames from YUV to RGB (when the plan hands over the
//!   decoded planes instead of a picture),
//! - draws every layer with its transform and runs its fused colour effects
//!   (one shader pass for the whole run, see [`crate::pixelops`]),
//! - runs its spatial effects (blur, sharpen, glow, drop shadow, mosaic,
//!   directional blur, vignette, letterbox, flip, noise, VHS), each in a
//!   few passes with the same maths as the CPU versions,
//! - and blends it onto the frame.
//!
//! The finished frame stays on the GPU for the monitor, or is read back
//! for the timeline cache.
//!
//! Textures are pooled: source textures are reused by size from frame to
//! frame, a source that did not change (a still, a title, a colour) is not
//! uploaded again, and the frame, effect and output textures live as long
//! as the frame size does.

mod fx;
pub mod nn;
pub mod flow;
pub mod retouch;
pub mod draw;
pub mod draw_title;
pub mod draw_motion;
pub mod track;
use crate::effects::EffectKind;
use crate::img::Img;
use crate::media::{YuvFrame, YuvKind};
use crate::pixelops::{PixelOp, Step};
use crate::render::{FramePlan, FxStage, GpuFx, Group, LayerSrc, PlanLayer};
use crate::model::MatteMode;
use crate::transitions::{Transition, TransitionKind};
use eframe::egui_wgpu::wgpu;
use half::slice::HalfFloatSliceExt;
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

/// The graphics device eframe draws with, shared by the preview and the
/// timeline cache.
#[derive(Clone)]
pub struct GpuContext {
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

impl GpuContext {
    /// A compositor on this device, if it can run one.
    pub fn compositor(&self) -> Option<Compositor> {
        Compositor::new(&self.adapter, &self.device, &self.queue)
    }

    /// A device of its own, without a window (command-line exports, tests).
    pub fn headless() -> Option<GpuContext> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() })).ok()?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()?;
        Some(GpuContext { adapter, device, queue })
    }
}

/// Source texture → RGBA f32 buffer, and back (for `Compositor::retouch`).
const RETOUCH_IO: &str = r#"
@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var<storage, read_write> buf_in: array<vec4<f32>>;
@group(0) @binding(2) var dst: texture_storage_2d<rgba16float, write>;
@group(0) @binding(3) var<storage, read> buf_out: array<vec4<f32>>;

@compute @workgroup_size(16, 16)
fn tex_in(@builtin(global_invocation_id) g: vec3<u32>) {
    let d = textureDimensions(src);
    if g.x >= d.x || g.y >= d.y { return; }
    buf_in[g.y * d.x + g.x] = textureLoad(src, vec2<i32>(g.xy), 0);
}

@compute @workgroup_size(16, 16)
fn tex_out(@builtin(global_invocation_id) g: vec3<u32>) {
    let d = textureDimensions(dst);
    if g.x >= d.x || g.y >= d.y { return; }
    textureStore(dst, vec2<i32>(g.xy), buf_out[g.y * d.x + g.x]);
}
"#;

/// The spatial effects the GPU runs (colour effects are fused runs).
pub fn runs_on_gpu(kind: EffectKind) -> bool {
    use EffectKind::*;
    matches!(kind, GaussianBlur | Sharpen | Glow | DropShadow | Mosaic | Vignette | Letterbox | DirectionalBlur | Flip | Noise | Vhs | Snow | Rain | Sparkles) || fx::handles(kind)
}

/// Transitions the GPU draws itself (`transition_passes`). The rest (those
/// built on CPU-only effects and user-designed ones) are rendered on the CPU.
pub fn runs_transition(t: &Transition) -> bool {
    use TransitionKind::*;
    trans_id(t.kind).is_some() || matches!(t.kind, Glitch | LightLeak | ZoomBlur | Twirl | Ripple | Custom)
}

/// The transition's number in `fs_fx` (case 17).
fn trans_id(k: TransitionKind) -> Option<u32> {
    use TransitionKind::*;
    Some(match k {
        CrossDissolve => 0,
        DipToBlack => 1,
        DipToWhite => 2,
        BlurDissolve => 3,
        Pixelate => 4,
        WipeLeft => 5,
        WipeRight => 6,
        WipeUp => 7,
        WipeDown => 8,
        BarnDoors => 9,
        Blinds => 10,
        Checkerboard => 11,
        IrisRound => 12,
        IrisDiamond => 13,
        ClockWipe => 14,
        SlideLeft => 15,
        SlideRight => 16,
        SlideUp => 17,
        SlideDown => 18,
        PushLeft => 19,
        PushRight => 20,
        PushUp => 21,
        PushDown => 22,
        CrossZoom => 23,
        ZoomIn => 24,
        Spin => 25,
        Flash => 26,
        FilmBurn => 27,
        LumaFade => 28,
        NoiseDissolve => 29,
        WhipLeft => 30,
        WhipRight => 31,
        Squeeze => 32,
        Flip => 33,
        RotateIn => 34,
        SplitHorizontal => 35,
        SplitVertical => 36,
        DiagonalWipe => 37,
        Heart => 38,
        Star => 39,
        MosaicTiles => 40,
        BandSlide => 41,
        Glitch | LightLeak | ZoomBlur | Twirl | Ripple | Custom => return None,
    })
}

/// Transitions made of an effect on one side or the cross-fade
/// (transitions.rs `apply_extra`), drawn with the effect's GPU passes.
fn extra_transition(kind: TransitionKind, p: f32, a: T, b: T, bd: &mut Build) -> Option<T> {
    use TransitionKind::*;
    use crate::effects::EffectKind as E;
    let e = p * p * (3.0 - 2.0 * p);
    let peak = 1.0 - (p * 2.0 - 1.0).abs();
    let z = [0.0f32; 4];
    let w = bd.w;
    // transitions.rs `fx`: the effect's defaults with the first values set
    let fx = |kind: E, vals: &[f32], time: f64| {
        let mut ef = crate::effects::Effect::new(kind);
        for (i, v) in vals.iter().enumerate() {
            if i < ef.params.len() {
                ef.params[i] = crate::keyframe::Anim::new(*v);
            }
        }
        let scale = w as f32 / 1920.0;
        let cx = crate::effects::FxCtx { local_t: 0.0, time, scale };
        GpuFx { kind, v: crate::effects::param_values(&ef, &cx), col: ef.color, mix: 1.0, local_t: 0.0, time, scale }
    };
    let cross = |bd: &mut Build| {
        let out = T::Tmp(bd.temps.take());
        bd.cmds.push(fx_cmd(out, a, b, fxk::MIX, [[e, 0.0, 0.0, 0.0], z, z, z]));
        out
    };
    let run = |f: &GpuFx, input: T, bd: &mut Build| {
        let out = effect_passes(f, input, (bd.w, bd.h), &mut bd.cmds, &mut bd.temps, &mut bd.smalls, &mut bd.shapes);
        if out != input && input != a && input != b {
            bd.temps.give(input);
        }
        out
    };
    let side = if p < 0.5 { a } else { b };
    Some(match kind {
        Glitch => run(&fx(E::Glitch, &[peak * 100.0, 30.0, 40.0 * peak, 30.0], p as f64 * 3.0), side, bd),
        LightLeak => {
            let c = cross(bd);
            run(&fx(E::LightLeak, &[peak * 220.0, 1.0, 110.0], p as f64 * 4.0), c, bd)
        }
        ZoomBlur => {
            let c = cross(bd);
            run(&fx(E::RadialBlur, &[peak * 100.0, 50.0, 50.0], 0.0), c, bd)
        }
        Ripple => {
            let c = cross(bd);
            run(&fx(E::Ripple, &[peak * 40.0, 90.0, 0.0], p as f64), c, bd)
        }
        Twirl => {
            let ang = if p < 0.5 { e * 2.0 * 540.0 } else { -(1.0 - e) * 2.0 * 540.0 };
            let o = run(&fx(E::Swirl, &[ang, 100.0], 0.0), side, bd);
            if !(0.4..0.6).contains(&p) {
                return Some(o);
            }
            let other = run(&fx(E::Swirl, &[-ang, 100.0], 0.0), if p < 0.5 { b } else { a }, bd);
            let k = 1.0 - (p - 0.5).abs() * 10.0;
            let out = T::Tmp(bd.temps.take());
            bd.cmds.push(fx_cmd(out, o, other, fxk::MIX, [[k * 0.5, 0.0, 0.0, 0.0], z, z, z]));
            for t in [o, other] {
                if t != a && t != b {
                    bd.temps.give(t);
                }
            }
            out
        }
        _ => return None,
    })
}

/// A user-designed transition (transitions.rs `apply_custom_with`, without
/// the overlay): both shots moved, the pattern reveal with its glowing
/// edge, blur and flash.
fn custom_transition(c: &crate::transitions::CustomTransition, p: f32, a: T, b: T, bd: &mut Build) -> T {
    use crate::transitions::WipePattern as W;
    let z = [0.0f32; 4];
    let (w, h) = (bd.w as f32, bd.h as f32);
    let e = c.easing.apply(p.clamp(0.0, 1.0)).clamp(-0.5, 1.5);
    let lin = |x0: f32, x1: f32, k: f32| x0 + (x1 - x0) * k;
    let peak = 1.0 - (p * 2.0 - 1.0).abs();
    let xform = |src: T, scale: f32, rot: f32, ox: f32, oy: f32, alpha: f32, bd: &mut Build| {
        let (s, co) = (-rot.to_radians()).sin_cos();
        let out = T::Tmp(bd.temps.take());
        bd.cmds.push(fx_cmd(out, src, src, 95, [[scale.max(1e-3), s, co, alpha], [ox * w, oy * h, 0.0, 0.0], z, z]));
        out
    };
    let identity_a = c.a_scale == 1.0 && c.a_rotate == 0.0 && c.a_x == 0.0 && c.a_y == 0.0 && c.a_opacity == 1.0;
    let identity_b = c.b_scale == 1.0 && c.b_rotate == 0.0 && c.b_x == 0.0 && c.b_y == 0.0 && c.b_opacity == 1.0;
    let la = if identity_a { a } else { xform(a, lin(1.0, c.a_scale, e), lin(0.0, c.a_rotate, e), lin(0.0, c.a_x, e), lin(0.0, c.a_y, e), lin(1.0, c.a_opacity, e).clamp(0.0, 1.0), bd) };
    let lb = if identity_b { b } else { xform(b, lin(c.b_scale, 1.0, e), lin(c.b_rotate, 0.0, e), lin(c.b_x, 0.0, e), lin(c.b_y, 0.0, e), lin(c.b_opacity, 1.0, e).clamp(0.0, 1.0), bd) };
    let soft = c.softness.clamp(0.001, 1.0) * 0.5;
    let edge_w = c.edge.clamp(0.0, 0.3);
    let (mode, mval) = match c.pattern {
        W::Cut => (0.0, if p >= c.cut { 1.0 } else { 0.0 }),
        W::Dissolve => (0.0, e.clamp(0.0, 1.0)),
        _ => (1.0, 0.0),
    };
    let id = match c.pattern {
        W::Linear => 0.0,
        W::Radial => 1.0,
        W::Diamond => 2.0,
        W::Box => 3.0,
        W::Clock => 4.0,
        W::Blinds => 5.0,
        W::Checker => 6.0,
        W::Noise => 7.0,
        W::Spiral => 8.0,
        W::Stripes => 9.0,
        W::Dissolve | W::Cut => 0.0,
    };
    let (s, co) = c.angle.to_radians().sin_cos();
    let th = e * (1.0 + 2.0 * soft + edge_w) - soft;
    let mut out = T::Tmp(bd.temps.take());
    bd.cmds.push(fx_cmd(
        out,
        la,
        lb,
        96,
        [[mode, mval, id, c.reverse as u32 as f32], [s, co, c.count.max(1) as f32, w / h], [th, soft, edge_w, peak.clamp(0.25, 1.0)], c.edge_color],
    ));
    for t in [la, lb] {
        if t != a && t != b {
            bd.temps.give(t);
        }
    }
    if c.blur > 0.0 {
        let sigma = c.blur * peak * w / 1920.0 / 2.0;
        if sigma > 0.3 {
            let bl = gauss(out, sigma, sigma, &mut bd.cmds, &mut bd.temps);
            if bl != out {
                bd.temps.give(out);
                out = bl;
            }
        }
    }
    if c.flash > 0.0 {
        let k = (peak.powf(1.5) * c.flash).clamp(0.0, 1.0);
        let f = T::Tmp(bd.temps.take());
        bd.cmds.push(fx_cmd(f, out, out, 97, [[k, 0.0, 0.0, 0.0], c.flash_color, z, z]));
        bd.temps.give(out);
        out = f;
    }
    out
}

/// A transition from `a` to `b` at progress `p`, as transitions.rs draws
/// it: one pass, plus a blur or mosaic for the kinds that end with one.
/// Returns a new texture (`a` and `b` stay taken).
fn transition_passes(kind: TransitionKind, p: f32, soft: f32, a: T, b: T, bd: &mut Build, custom: Option<&crate::transitions::CustomTransition>) -> T {
    use TransitionKind::*;
    if kind == Custom {
        return match custom {
            Some(c) => custom_transition(c, p, a, b, bd),
            None => {
                let out = T::Tmp(bd.temps.take());
                bd.cmds.push(fx_cmd(out, a, b, fxk::MIX, [[p, 0.0, 0.0, 0.0], [0.0; 4], [0.0; 4], [0.0; 4]]));
                out
            }
        };
    }
    if let Some(out) = extra_transition(kind, p, a, b, bd) {
        return out;
    }
    let id = trans_id(kind).unwrap_or(0);
    let z = [0.0; 4];
    let out = T::Tmp(bd.temps.take());
    bd.cmds.push(fx_cmd(out, a, b, fxk::TRANS, [[id as f32, p, soft.clamp(0.0, 1.0) * 0.25, 0.0], z, z, z]));
    let w = bd.w as f32;
    let peak = 1.0 - (p * 2.0 - 1.0).abs();
    let (bx, by) = match kind {
        BlurDissolve => (peak * w / 60.0, peak * w / 60.0),
        CrossZoom => (peak * w / 80.0, peak * w / 80.0),
        WhipLeft | WhipRight => (peak * w / 22.0, 0.0),
        Pixelate => {
            let block = (1.0 + peak * w / 25.0) as usize;
            if block <= 1 {
                return out;
            }
            let fx = GpuFx { kind: EffectKind::Mosaic, v: vec![block as f32], col: [0.0; 4], mix: 1.0, local_t: 0.0, time: 0.0, scale: 1.0 };
            let res = effect_passes(&fx, out, (bd.w, bd.h), &mut bd.cmds, &mut bd.temps, &mut bd.smalls, &mut bd.shapes);
            if res != out {
                bd.temps.give(out);
            }
            return res;
        }
        _ => return out,
    };
    let res = gauss(out, bx, by, &mut bd.cmds, &mut bd.temps);
    if res != out {
        bd.temps.give(out);
    }
    res
}

/// Parameters of one pass, as `Pass` in compose.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct PassU {
    m0: [f32; 4],
    m1: [f32; 4],
    bbox: [f32; 4],
    opacity: f32,
    track_opacity: f32,
    blend: u32,
    step0: u32,
    nsteps: u32,
    kind: u32,
    /// Clip masks of a drawn source: first record in `shapes`, mask count.
    mask0: u32,
    nmasks: u32,
    /// Effect passes: parameters. Layer passes: p[0] = crop rectangle.
    p: [[f32; 4]; 4],
}

/// `blend` value for drawing a layer into an empty texture (no blending).
const REPLACE: u32 = 99;

/// Effect pass kinds (`kind` in `fs_fx`).
mod fxk {
    pub const BOX_H: u32 = 1;
    pub const BOX_V: u32 = 2;
    pub const GLOW_BRIGHT: u32 = 3;
    pub const GLOW_ADD: u32 = 4;
    pub const SHADOW_MAKE: u32 = 5;
    pub const SHADOW_COMBINE: u32 = 6;
    pub const SHARPEN: u32 = 7;
    pub const MOSAIC_AVG: u32 = 8;
    pub const MOSAIC_EXPAND: u32 = 9;
    pub const VIGNETTE: u32 = 10;
    pub const LETTERBOX: u32 = 11;
    pub const DIRBLUR: u32 = 12;
    pub const FLIP: u32 = 13;
    pub const NOISE: u32 = 14;
    pub const VHS: u32 = 15;
    pub const MIX: u32 = 16;
    pub const TRANS: u32 = 17;
    pub const MATTE: u32 = 18;
    pub const SPLATS: u32 = 19;
}

/// One colour operation, as `Op` in compose.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct OpU {
    kind: u32,
    mix: f32,
    lut_off: u32,
    lut_size: u32,
    p: [f32; 16],
}

/// YUV conversion parameters, as `Yuv` in compose.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct YuvU {
    semi: u32,
    ssx: u32,
    ssy: u32,
    step: u32,
    vu: u32,
    depth16: u32,
    full: u32,
    _pad: u32,
    kr: f32,
    kb: f32,
    maxv: f32,
    _pad2: f32,
}

struct Tex {
    tex: wgpu::Texture,
    view: wgpu::TextureView,
    w: u32,
    h: u32,
}

/// What a source texture holds (kept alive so its identity stays unique).
enum Keep {
    Img(Arc<Img>),
    Yuv(Arc<YuvFrame>),
    Retouched(Arc<YuvFrame>, Arc<retouch::Retouch>),
    Gen(Arc<draw::Generated>),
}

impl Keep {
    fn same(&self, s: &LayerSrc) -> bool {
        match (self, s) {
            (Keep::Img(a), LayerSrc::Img(b)) => Arc::ptr_eq(a, b),
            (Keep::Yuv(a), LayerSrc::Yuv(b)) => Arc::ptr_eq(a, b),
            (Keep::Retouched(a, r), LayerSrc::Retouched(b, q)) => Arc::ptr_eq(a, b) && Arc::ptr_eq(r, q),
            (Keep::Gen(a), LayerSrc::Gen(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

struct Source {
    keep: Keep,
    tex: Tex,
    used: u64,
}

/// A frame drawn on the GPU, ready for the monitor.
#[derive(Clone)]
pub struct GpuFrame {
    pub view: wgpu::TextureView,
    /// Output slot (the ring of textures the monitor shows).
    pub slot: usize,
    /// Changes when the slot's texture is recreated (new preview size).
    pub generation: u64,
}

/// Make sure a buffer holds `size` bytes (grown to the next power of two).
fn grow(device: &wgpu::Device, buf: &mut wgpu::Buffer, size: u64, usage: wgpu::BufferUsages) {
    if buf.size() < size {
        let size = size.next_power_of_two().max(256);
        *buf = device.create_buffer(&wgpu::BufferDescriptor { label: Some("compose"), size, usage: usage | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
    }
}

/// The three box radii approximating a Gaussian (as `img::gaussian_blur`).
fn boxes_for_gauss(sigma: f32) -> [usize; 3] {
    let n = 3.0;
    let w_ideal = (12.0 * sigma * sigma / n + 1.0).sqrt();
    let mut wl = w_ideal.floor() as i32;
    if wl % 2 == 0 {
        wl -= 1;
    }
    let wu = wl + 2;
    let m_ideal = (12.0 * sigma * sigma - n * (wl * wl) as f32 - 4.0 * n * wl as f32 - 3.0 * n) / (-4.0 * wl as f32 - 4.0);
    let m = m_ideal.round() as i32;
    let mut out = [0usize; 3];
    for (i, o) in out.iter_mut().enumerate() {
        let size = if (i as i32) < m { wl } else { wu };
        *o = ((size - 1) / 2).max(0) as usize;
    }
    out
}

const OUT_SLOTS: usize = 3;
const FREE_MAX: usize = 8;

const CANVAS: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const WIDE: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;
/// Sources are uploaded as half floats: half the bytes of f32 and still
/// well below 1/255 of error for 0..1 values.
const SOURCE: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const OUTPUT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// A texture a pass reads or writes.
#[derive(Clone, Copy, PartialEq, Debug)]
enum T {
    Canvas(usize),
    Src(usize),
    Tmp(usize),
    Small(usize),
    Out(usize),
    /// Frame-sized 32-bit float texture, for steps that need the precision.
    Wide(usize),
}

#[derive(Clone, Copy, PartialEq)]
enum Pipe {
    Layer,
    Fx,
    Out,
}

struct PassCmd {
    pipe: Pipe,
    target: T,
    a: T,
    b: T,
    u: PassU,
}

/// What a frame's pass list is built into.
#[derive(Default)]
struct Build {
    w: u32,
    h: u32,
    ops: Vec<OpU>,
    shapes: Vec<[f32; 4]>,
    cmds: Vec<PassCmd>,
    temps: Temps,
    smalls: Vec<(u32, u32)>,
    yuv: Vec<(usize, Arc<YuvFrame>, Option<Arc<retouch::Retouch>>)>,
    gens: Vec<(usize, Arc<draw::Generated>)>,
}

/// Frame-sized effect textures handed out and taken back while a frame's
/// passes are listed.
#[derive(Default)]
struct Temps {
    busy: Vec<bool>,
    wide: Vec<bool>,
}

impl Temps {
    fn take(&mut self) -> usize {
        match self.busy.iter().position(|b| !b) {
            Some(i) => {
                self.busy[i] = true;
                i
            }
            None => {
                self.busy.push(true);
                self.busy.len() - 1
            }
        }
    }
    fn take_wide(&mut self) -> usize {
        match self.wide.iter().position(|b| !b) {
            Some(i) => {
                self.wide[i] = true;
                i
            }
            None => {
                self.wide.push(true);
                self.wide.len() - 1
            }
        }
    }
    fn give(&mut self, t: T) {
        match t {
            T::Tmp(i) => self.busy[i] = false,
            T::Wide(i) => self.wide[i] = false,
            _ => {}
        }
    }
}

pub struct Compositor {
    device: wgpu::Device,
    queue: wgpu::Queue,
    layout: wgpu::BindGroupLayout,
    yuv_layout: wgpu::BindGroupLayout,
    pipe_layer: wgpu::RenderPipeline,
    pipe_fx: wgpu::RenderPipeline,
    pipe_fx_wide: wgpu::RenderPipeline,
    pipe_out: wgpu::RenderPipeline,
    pipe_yuv: wgpu::RenderPipeline,
    align: u64,
    uniforms: wgpu::Buffer,
    yuv_uniforms: wgpu::Buffer,
    ops: wgpu::Buffer,
    luts: wgpu::Buffer,
    /// Mask records of this frame's layers.
    shapes: wgpu::Buffer,
    /// The LUTs in `luts`, by identity, with their offsets.
    lut_set: Vec<(usize, Arc<crate::grading::Lut3d>, u32)>,
    canvas: Vec<Tex>,
    tmp: Vec<Tex>,
    small: Vec<Tex>,
    wide: Vec<Tex>,
    outputs: Vec<Tex>,
    out_gen: u64,
    next_out: usize,
    sources: HashMap<usize, Source>,
    free: Vec<Tex>,
    /// YUV plane textures, reused by size and format.
    planes: Vec<(wgpu::TextureFormat, Tex)>,
    frame: u64,
    max_dim: u32,
    /// Reused buffer for the half-float conversion of uploads.
    half: Vec<half::f16>,
    /// Reused buffer for reading frames back.
    staging: Option<wgpu::Buffer>,
    /// Uploads made / skipped (the source was already on the GPU).
    pub uploads: u64,
    pub reused: u64,
    /// Video frames converted from YUV on the GPU.
    pub yuv_frames: u64,
    /// Frames whose faces were blurred / background removed here.
    pub retouched: u64,
    /// Pictures drawn here (colours, shapes, particles, titles).
    pub generated: u64,
    /// Compute programs run inside frames (retouch, gen; the last few).
    progs: flow::Progs,
    /// Source textures ⇄ the retouch programs' buffers.
    tex_in: wgpu::ComputePipeline,
    tex_out: wgpu::ComputePipeline,
}

impl Compositor {
    /// A compositor on the device, if the device can run it.
    pub fn new(adapter: &wgpu::Adapter, device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Self> {
        if !adapter.get_downlevel_capabilities().flags.contains(wgpu::DownlevelFlags::FRAGMENT_STORAGE) {
            return None;
        }
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("compose"),
            source: wgpu::ShaderSource::Wgsl(concat!(include_str!("compose.wgsl"), include_str!("effects.wgsl")).into()),
        });
        let tex_entry = |binding, sample_type| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture { sample_type, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
            count: None,
        };
        let float = wgpu::TextureSampleType::Float { filterable: false };
        let storage = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: true }, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        };
        let uniform = |size: usize| wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: true, min_binding_size: wgpu::BufferSize::new(size as u64) },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("compose"),
            entries: &[uniform(std::mem::size_of::<PassU>()), tex_entry(1, float), tex_entry(2, float), storage(3), storage(4), storage(5)],
        });
        let uint = wgpu::TextureSampleType::Uint;
        let yuv_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("yuv"),
            entries: &[uniform(std::mem::size_of::<YuvU>()), tex_entry(1, uint), tex_entry(2, uint), tex_entry(3, uint)],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("compose"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let yl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("yuv"), bind_group_layouts: &[Some(&yuv_layout)], immediate_size: 0 });
        let yuv_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("yuv"), source: wgpu::ShaderSource::Wgsl(include_str!("yuv.wgsl").into()) });
        let pipe = |entry: &str, format, layout: &wgpu::PipelineLayout, shader: &wgpu::ShaderModule| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(layout),
                vertex: wgpu::VertexState { module: shader, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let pipe_layer = pipe("fs_layer", CANVAS, &pl, &shader);
        let pipe_fx = pipe("fs_fx", CANVAS, &pl, &shader);
        let pipe_fx_wide = pipe("fs_fx", WIDE, &pl, &shader);
        let pipe_out = pipe("fs_out", OUTPUT, &pl, &shader);
        let pipe_yuv = pipe("fs_yuv", SOURCE, &yl, &yuv_shader);
        let align = (device.limits().min_uniform_buffer_offset_alignment as u64).max(std::mem::size_of::<PassU>() as u64);
        let io = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("retouch io"), source: wgpu::ShaderSource::Wgsl(RETOUCH_IO.into()) });
        let compute = |entry: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some(entry), layout: None, module: &io, entry_point: Some(entry), compilation_options: Default::default(), cache: None })
        };
        let (tex_in, tex_out) = (compute("tex_in"), compute("tex_out"));
        let buf = |label, size, usage| device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage: usage | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        Some(Self {
            uniforms: buf("passes", align * 8, wgpu::BufferUsages::UNIFORM),
            yuv_uniforms: buf("yuv", align * 2, wgpu::BufferUsages::UNIFORM),
            ops: buf("ops", 64 * std::mem::size_of::<OpU>() as u64, wgpu::BufferUsages::STORAGE),
            luts: buf("luts", 16, wgpu::BufferUsages::STORAGE),
            shapes: buf("shapes", 64, wgpu::BufferUsages::STORAGE),
            max_dim: device.limits().max_texture_dimension_2d,
            device: device.clone(),
            queue: queue.clone(),
            layout,
            yuv_layout,
            pipe_layer,
            pipe_fx,
            pipe_fx_wide,
            pipe_out,
            pipe_yuv,
            align,
            lut_set: Vec::new(),
            canvas: Vec::new(),
            tmp: Vec::new(),
            small: Vec::new(),
            wide: Vec::new(),
            outputs: Vec::new(),
            out_gen: 0,
            next_out: 0,
            sources: HashMap::new(),
            free: Vec::new(),
            planes: Vec::new(),
            frame: 0,
            half: Vec::new(),
            staging: None,
            uploads: 0,
            reused: 0,
            yuv_frames: 0,
            retouched: 0,
            generated: 0,
            progs: Default::default(),
            tex_in,
            tex_out,
        })
    }

    fn texture(&self, label: &str, w: u32, h: u32, format: wgpu::TextureFormat, usage: wgpu::TextureUsages) -> Tex {
        let tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        });
        let view = tex.create_view(&Default::default());
        Tex { tex, view, w, h }
    }

    fn write(&self, tex: &Tex, data: &[u8], bytes_per_row: u32) {
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &tex.tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            data,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bytes_per_row), rows_per_image: Some(tex.h) },
            wgpu::Extent3d { width: tex.w, height: tex.h, depth_or_array_layers: 1 },
        );
    }

    /// The source texture for a layer: the one already on the GPU when it
    /// is the same picture as before, else a pooled texture of that size
    /// filled with the picture (uploaded as half floats, or converted from
    /// the YUV planes on the GPU: `yuv` collects those conversions).
    fn source(&mut self, src: &LayerSrc, yuv: &mut Vec<(usize, Arc<YuvFrame>, Option<Arc<retouch::Retouch>>)>, gens: &mut Vec<(usize, Arc<draw::Generated>)>) -> usize {
        let key = match src {
            LayerSrc::Img(i) => Arc::as_ptr(i) as usize,
            LayerSrc::Yuv(f) => Arc::as_ptr(f) as usize,
            LayerSrc::Retouched(f, r) => (Arc::as_ptr(f) as usize).rotate_left(17) ^ Arc::as_ptr(r) as usize,
            LayerSrc::Gen(g) => Arc::as_ptr(g) as usize,
        };
        if let Some(s) = self.sources.get_mut(&key)
            && s.keep.same(src)
        {
            s.used = self.frame;
            self.reused += 1;
            return key;
        }
        let (w, h) = src.size();
        let (w, h) = (w as u32, h as u32);
        let tex = match self.free.iter().position(|t| t.w == w && t.h == h) {
            Some(i) => self.free.swap_remove(i),
            None => self.texture("source", w, h, SOURCE, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::STORAGE_BINDING),
        };
        let keep = match src {
            LayerSrc::Img(img) => {
                // f32 → f16 on all threads (with the F16C instructions where the processor has them)
                let mut half = std::mem::take(&mut self.half);
                half.clear();
                half.resize(img.px.len() * 4, half::f16::ZERO);
                let flat: &[f32] = bytemuck::cast_slice(&img.px);
                half.par_chunks_mut(1 << 16).zip(flat.par_chunks(1 << 16)).for_each(|(d, s)| d.convert_from_f32_slice(s));
                self.write(&tex, bytemuck::cast_slice::<u16, u8>(half.reinterpret_cast()), w * 8);
                self.half = half;
                Keep::Img(img.clone())
            }
            LayerSrc::Yuv(f) => {
                yuv.push((key, f.clone(), None));
                Keep::Yuv(f.clone())
            }
            LayerSrc::Retouched(f, r) => {
                yuv.push((key, f.clone(), Some(r.clone())));
                Keep::Retouched(f.clone(), r.clone())
            }
            LayerSrc::Gen(g) => {
                gens.push((key, g.clone()));
                Keep::Gen(g.clone())
            }
        };
        self.uploads += 1;
        if let Some(old) = self.sources.insert(key, Source { keep, tex, used: self.frame }) {
            self.free.push(old.tex);
        }
        key
    }

    /// A plane texture of this size and format (reused across frames).
    fn plane(&mut self, i: usize, w: u32, h: u32, format: wgpu::TextureFormat) -> usize {
        if let Some(p) = self.planes.get(i)
            && p.0 == format
            && p.1.w == w
            && p.1.h == h
        {
            return i;
        }
        let t = self.texture("plane", w, h, format, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST);
        if i < self.planes.len() {
            self.planes[i] = (format, t);
        } else {
            self.planes.push((format, t));
        }
        i
    }

    /// Encode a colour operation for the shader.
    fn op(&self, s: &Step) -> OpU {
        let mut o = OpU { mix: s.mix, ..Default::default() };
        let (kind, v): (u32, Vec<f32>) = match &s.op {
            PixelOp::BrightnessContrast { b, k } => (0, vec![*b, *k]),
            PixelOp::Exposure { gain, off, g } => (1, vec![*gain, *off, *g]),
            PixelOp::HueSaturation { hue, sat, light } => (2, vec![*hue, *sat, *light]),
            PixelOp::Vibrance { amt } => (3, vec![*amt]),
            PixelOp::Temperature { t, tint } => (4, vec![*t, *tint]),
            PixelOp::Levels { ib, iw, g, ob, ow } => (5, vec![*ib, *iw, *g, *ob, *ow]),
            PixelOp::LiftGammaGain { lift, gamma, gain } => (6, vec![*lift, *gamma, *gain]),
            PixelOp::Tint { amt, col } => (7, vec![*amt, 0.0, 0.0, 0.0, col[0], col[1], col[2]]),
            PixelOp::BlackWhite { amt } => (8, vec![*amt]),
            PixelOp::Sepia { amt } => (9, vec![*amt]),
            PixelOp::Invert { amt } => (10, vec![*amt]),
            PixelOp::Posterize { n } => (11, vec![*n]),
            PixelOp::Threshold { lv } => (12, vec![*lv]),
            PixelOp::Wheels { lift, exps, gain, offset, contrast, pivot, sat } => (
                13,
                vec![lift[0], lift[1], lift[2], *contrast, exps[0], exps[1], exps[2], *pivot, gain[0], gain[1], gain[2], *sat, offset[0], offset[1], offset[2]],
            ),
            PixelOp::Lut { lut, amount } => {
                o.lut_off = self.lut_set.iter().find(|(_, l, _)| Arc::ptr_eq(l, lut)).map(|x| x.2).unwrap_or(0);
                o.lut_size = lut.size as u32;
                (14, vec![*amount, 0.0, 0.0, 0.0, lut.min[0], lut.min[1], lut.min[2], 0.0, lut.max[0], lut.max[1], lut.max[2]])
            }
            PixelOp::Thermal { amt } => (15, vec![*amt]),
            PixelOp::FadeMatte { fade, warm, des } => (16, vec![*fade, *warm, *des]),
            PixelOp::Duotone { amt, k, hi, lo } => (17, vec![*amt, *k, 0.0, 0.0, hi[0], hi[1], hi[2], 0.0, lo[0], lo[1], lo[2]]),
            PixelOp::ColorSplash { kh, tol, soft } => (18, vec![*kh, *tol, *soft]),
            PixelOp::SelectiveColor { center, range, soft, shift, sat, light, show } => (19, vec![*center, *range, *soft, *shift, *sat, *light, *show as u32 as f32]),
            PixelOp::ColorReplace { tol, soft, amt, sh, ss, th, ts, tl } => (20, vec![*tol, *soft, *amt, *sh, *ss, *th, *ts, *tl]),
            PixelOp::OverContrast { amt, pivot, crush, blow, keep, slope } => (21, vec![*amt, *pivot, *crush, *blow, *keep as u32 as f32, *slope]),
            PixelOp::HueTint { hue, amt, keep, col, tl } => (22, vec![*hue, *amt, *keep as u32 as f32, *tl, col[0], col[1], col[2]]),
            PixelOp::ColorAdjust { hue, tint, light, sat, ck, col, tl } => (23, vec![*hue, *tint, *light, *sat, *ck, *tl, 0.0, 0.0, col[0], col[1], col[2]]),
        };
        o.kind = kind;
        o.p[..v.len()].copy_from_slice(&v);
        o
    }

    /// Draw a planned frame. `None` when the GPU cannot take it (a source
    /// larger than the device allows); the caller renders it on the CPU.
    pub fn draw(&mut self, plan: &FramePlan) -> Option<GpuFrame> {
        let (w, h) = (plan.w as u32, plan.h as u32);
        // every drawn layer, also inside transitions and motion blur
        let mut drawn: Vec<&PlanLayer> = Vec::new();
        for l in &plan.layers {
            l.visit(&mut |x| drawn.push(x));
        }
        let max = self.max_dim as usize;
        let too_big = |l: &PlanLayer| {
            let (sw, sh) = l.src.size();
            // a retouched frame goes through storage buffers of 16 bytes a pixel
            let buf_max = self.device.limits().max_storage_buffer_binding_size / 16;
            sw > max
                || sh > max
                || sw == 0
                || sh == 0
                || matches!(&l.src, LayerSrc::Yuv(f) | LayerSrc::Retouched(f, _) if f.planes.iter().any(|p| p.width > max || p.rows > max))
                || matches!(&l.src, LayerSrc::Retouched(f, _) if (f.w * f.h) as u64 > buf_max)
                || matches!(&l.src, LayerSrc::Gen(g) if (g.w * g.h) as u64 > buf_max)
        };
        if w == 0 || h == 0 || w > self.max_dim || h > self.max_dim || drawn.iter().any(|l| too_big(l)) {
            return None;
        }
        self.frame += 1;
        // frame-sized textures, kept while the frame size stays
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        if self.canvas.first().is_none_or(|c| c.w != w || c.h != h) {
            self.canvas = (0..2).map(|_| self.texture("canvas", w, h, CANVAS, usage)).collect();
            self.tmp.clear();
            self.wide.clear();
            self.outputs = (0..OUT_SLOTS).map(|_| self.texture("preview", w, h, OUTPUT, usage | wgpu::TextureUsages::COPY_SRC)).collect();
            self.out_gen += 1;
        }
        // the LUTs in use, uploaded again only when that set changes
        let mut in_use: Vec<Arc<crate::grading::Lut3d>> = Vec::new();
        fn stage_steps<'a>(st: &'a FxStage, out: &mut Vec<&'a crate::pixelops::Step>) {
            match st {
                FxStage::Fused(s) => out.extend(s.iter()),
                FxStage::Masked(inner, _) => stage_steps(inner, out),
                FxStage::Spatial(_) => {}
                FxStage::Graph(g, _) => {
                    for n in &g.nodes {
                        if let crate::render::GNode::Stages(_, st) = n {
                            for s in st {
                                stage_steps(s, out);
                            }
                        }
                    }
                }
            }
        }
        let mut all_steps: Vec<&crate::pixelops::Step> = Vec::new();
        for l in &drawn {
            all_steps.extend(l.steps.iter());
            for st in &l.fx {
                stage_steps(st, &mut all_steps);
            }
        }
        for s in all_steps {
            if let PixelOp::Lut { lut, .. } = &s.op
                && !in_use.iter().any(|l| Arc::ptr_eq(l, lut))
            {
                in_use.push(lut.clone());
            }
        }
        let same = in_use.len() == self.lut_set.len() && in_use.iter().zip(&self.lut_set).all(|(a, (_, b, _))| Arc::ptr_eq(a, b));
        if !same {
            let mut luts: Vec<[f32; 4]> = Vec::new();
            self.lut_set.clear();
            for l in in_use {
                let off = luts.len() as u32;
                luts.extend(l.data.iter().map(|c| [c[0], c[1], c[2], 0.0]));
                self.lut_set.push((Arc::as_ptr(&l) as usize, l, off));
            }
            if luts.is_empty() {
                luts.push([0.0; 4]);
            }
            grow(&self.device, &mut self.luts, (luts.len() * 16) as u64, wgpu::BufferUsages::STORAGE);
            self.queue.write_buffer(&self.luts, 0, bytemuck::cast_slice(&luts));
        }

        // the passes (sources uploaded as they are drawn, when they changed;
        // video planes converted below)
        let mut b = Build { w, h, ..Default::default() };
        let full = [0.0, 0.0, w as f32, h as f32];
        let mut cur = 0;
        for l in &plan.layers {
            if let Some(Group::Adjust { opacity }) = l.group.as_deref() {
                // the effects on the frame so far, then mixed in by the opacity
                let mut t = T::Canvas(cur);
                for st in &l.fx {
                    let out = self.stage(st, t, &mut b);
                    if out != t {
                        b.temps.give(t);
                        t = out;
                    }
                }
                if t != T::Canvas(cur) {
                    b.cmds.push(fx_cmd(T::Canvas(1 - cur), T::Canvas(cur), t, fxk::MIX, [[*opacity, 0.0, 0.0, 0.0], [0.0; 4], [0.0; 4], [0.0; 4]]));
                    b.temps.give(t);
                    cur = 1 - cur;
                }
                continue;
            }
            if l.group.is_none() && l.fx.is_empty() {
                // one pass: draw, colour, blend
                let (u, src) = self.layer_u(l, &mut b);
                b.cmds.push(PassCmd { pipe: Pipe::Layer, target: T::Canvas(1 - cur), a: T::Canvas(cur), b: src, u });
            } else {
                // drawn (or combined) on its own, its effects, then blended
                let t = self.alone(l, &mut b);
                let u = PassU { m0: [1.0, 0.0, 0.0, 0.0], m1: [0.0, 1.0, 0.0, 0.0], bbox: full, opacity: 1.0, blend: l.blend as u32, track_opacity: l.track_opacity, ..Default::default() };
                b.cmds.push(PassCmd { pipe: Pipe::Layer, target: T::Canvas(1 - cur), a: T::Canvas(cur), b: t, u });
                b.temps.give(t);
            }
            cur = 1 - cur;
        }
        let Build { mut ops, mut shapes, mut cmds, temps, smalls, yuv, gens, .. } = b;
        // into the 8-bit output
        let slot = self.next_out;
        self.next_out = (self.next_out + 1) % OUT_SLOTS;
        cmds.push(PassCmd { pipe: Pipe::Out, target: T::Out(slot), a: T::Canvas(cur), b: T::Canvas(cur), u: PassU::default() });

        // effect textures for this frame
        while self.tmp.len() < temps.busy.len() {
            let t = self.texture("effect", w, h, CANVAS, usage);
            self.tmp.push(t);
        }
        while self.wide.len() < temps.wide.len() {
            let t = self.texture("effect (f32)", w, h, WIDE, usage);
            self.wide.push(t);
        }
        for (i, (sw, sh)) in smalls.iter().enumerate() {
            if self.small.get(i).is_none_or(|t| t.w != *sw || t.h != *sh) {
                let t = self.texture("blocks", *sw, *sh, CANVAS, usage);
                if i < self.small.len() {
                    self.small[i] = t;
                } else {
                    self.small.push(t);
                }
            }
        }
        if ops.is_empty() {
            ops.push(OpU::default());
        }
        if shapes.is_empty() {
            shapes.push([0.0; 4]);
        }
        grow(&self.device, &mut self.shapes, (shapes.len() * 16) as u64, wgpu::BufferUsages::STORAGE);
        self.queue.write_buffer(&self.shapes, 0, bytemuck::cast_slice(&shapes));
        grow(&self.device, &mut self.uniforms, self.align * cmds.len() as u64, wgpu::BufferUsages::UNIFORM);
        grow(&self.device, &mut self.ops, (ops.len() * std::mem::size_of::<OpU>()) as u64, wgpu::BufferUsages::STORAGE);
        let mut ubytes = vec![0u8; self.align as usize * cmds.len()];
        for (i, c) in cmds.iter().enumerate() {
            let at = i * self.align as usize;
            ubytes[at..at + std::mem::size_of::<PassU>()].copy_from_slice(bytemuck::bytes_of(&c.u));
        }
        self.queue.write_buffer(&self.uniforms, 0, &ubytes);
        self.queue.write_buffer(&self.ops, 0, bytemuck::cast_slice(&ops));

        // video planes → their source textures, converted from YUV here
        let mut yuv_groups = Vec::new();
        if !yuv.is_empty() {
            grow(&self.device, &mut self.yuv_uniforms, self.align * yuv.len() as u64, wgpu::BufferUsages::UNIFORM);
            let mut yb = vec![0u8; self.align as usize * yuv.len()];
            let mut pi = 0;
            for (n, (key, f, _)) in yuv.iter().enumerate() {
                let semi = matches!(f.kind, YuvKind::Semi { .. });
                let mut idx = [0usize; 3];
                for (i, p) in f.planes.iter().enumerate() {
                    let comps = if semi && i == 1 { 2 } else { 1 };
                    let format = match (comps, p.texel / comps) {
                        (1, 1) => wgpu::TextureFormat::R8Uint,
                        (1, _) => wgpu::TextureFormat::R16Uint,
                        (_, 1) => wgpu::TextureFormat::Rg8Uint,
                        _ => wgpu::TextureFormat::Rg16Uint,
                    };
                    idx[i] = self.plane(pi, p.width as u32, p.rows as u32, format);
                    self.write(&self.planes[idx[i]].1, &p.data, (p.width * p.texel) as u32);
                    pi += 1;
                }
                if semi {
                    idx[2] = idx[1];
                }
                let u = match f.kind {
                    YuvKind::Planar { ssx, ssy, depth } => YuvU { semi: 0, ssx, ssy, maxv: ((1u32 << depth) - 1) as f32, ..Default::default() },
                    YuvKind::Semi { vu, depth16 } => YuvU { semi: 1, vu: vu as u32, depth16: depth16 as u32, maxv: if depth16 { 1023.0 } else { 255.0 }, ..Default::default() },
                };
                let u = YuvU { step: f.step as u32, full: f.full as u32, kr: f.kr, kb: f.kb, ..u };
                let at = n * self.align as usize;
                yb[at..at + std::mem::size_of::<YuvU>()].copy_from_slice(bytemuck::bytes_of(&u));
                yuv_groups.push((*key, idx, n));
            }
            self.queue.write_buffer(&self.yuv_uniforms, 0, &yb);
            self.yuv_frames += yuv.len() as u64;
        }

        let mut enc = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("compose") });
        fn pass<'e>(enc: &'e mut wgpu::CommandEncoder, view: &wgpu::TextureView, load: wgpu::LoadOp<wgpu::Color>) -> wgpu::RenderPass<'e> {
            enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("compose"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load, store: wgpu::StoreOp::Store } })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            })
        }
        for (key, idx, n) in &yuv_groups {
            let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("yuv"),
                layout: &self.yuv_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &self.yuv_uniforms, offset: 0, size: wgpu::BufferSize::new(std::mem::size_of::<YuvU>() as u64) }),
                    },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&self.planes[idx[0]].1.view) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&self.planes[idx[1]].1.view) },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&self.planes[idx[2]].1.view) },
                ],
            });
            let mut rp = pass(&mut enc, &self.sources[key].tex.view, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT));
            rp.set_pipeline(&self.pipe_yuv);
            rp.set_bind_group(0, &group, &[(*n as u64 * self.align) as u32]);
            rp.draw(0..3, 0..1);
        }
        // faces blurred and backgrounds removed, on the converted frames
        for (key, f, r) in &yuv {
            if let Some(r) = r
                && let Some(job) = retouch::prepare(&self.device, &self.queue, &mut self.progs, (f.w, f.h), r)
            {
                self.run_job(&mut enc, *key, (f.w, f.h), &job);
                self.retouched += 1;
            }
        }
        // pictures drawn here: colours, gradients, shapes, particles, titles
        for (key, g) in &gens {
            match draw::prepare(&self.device, &self.queue, &mut self.progs, g) {
                Some(job) => {
                    self.run_job(&mut enc, *key, (g.w, g.h), &job);
                    self.generated += 1;
                }
                None => {
                    drop(pass(&mut enc, &self.sources[key].tex.view, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)));
                }
            }
        }
        // the background
        let bg = plan.background;
        drop(pass(&mut enc, &self.canvas[0].view, wgpu::LoadOp::Clear(wgpu::Color { r: bg[0] as f64, g: bg[1] as f64, b: bg[2] as f64, a: bg[3] as f64 })));
        let view = |t: T| -> &wgpu::TextureView {
            match t {
                T::Canvas(i) => &self.canvas[i].view,
                T::Src(k) => &self.sources[&k].tex.view,
                T::Tmp(i) => &self.tmp[i].view,
                T::Small(i) => &self.small[i].view,
                T::Out(i) => &self.outputs[i].view,
                T::Wide(i) => &self.wide[i].view,
            }
        };
        for (i, c) in cmds.iter().enumerate() {
            debug_assert!(c.target != c.a && c.target != c.b, "a pass reads its own target");
            let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("compose"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &self.uniforms, offset: 0, size: wgpu::BufferSize::new(std::mem::size_of::<PassU>() as u64) }),
                    },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(view(c.a)) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(view(c.b)) },
                    wgpu::BindGroupEntry { binding: 3, resource: self.ops.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 4, resource: self.luts.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 5, resource: self.shapes.as_entire_binding() },
                ],
            });
            let mut rp = pass(&mut enc, view(c.target), wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT));
            rp.set_pipeline(match c.pipe {
                Pipe::Layer => &self.pipe_layer,
                Pipe::Fx if matches!(c.target, T::Wide(_)) => &self.pipe_fx_wide,
                Pipe::Fx => &self.pipe_fx,
                Pipe::Out => &self.pipe_out,
            });
            rp.set_bind_group(0, &group, &[(i as u64 * self.align) as u32]);
            rp.draw(0..3, 0..1);
        }
        self.queue.submit([enc.finish()]);

        // sources not used by this frame go back to the pool
        let frame = self.frame;
        let stale: Vec<usize> = self.sources.iter().filter(|(_, s)| s.used != frame).map(|(k, _)| *k).collect();
        for k in stale {
            if let Some(s) = self.sources.remove(&k) {
                self.free.push(s.tex);
            }
        }
        if self.free.len() > FREE_MAX {
            let n = self.free.len() - FREE_MAX;
            self.free.drain(..n);
        }
        Some(GpuFrame { view: self.outputs[slot].view.clone(), slot, generation: self.out_gen })
    }

    /// A drawn layer's pass parameters (its colour steps and masks
    /// recorded) and its source texture (uploaded when it changed).
    fn layer_u(&mut self, l: &PlanLayer, b: &mut Build) -> (PassU, T) {
        let step0 = b.ops.len() as u32;
        for s in &l.steps {
            b.ops.push(self.op(s));
        }
        let m = l.m;
        let u = PassU {
            m0: [m[0], m[1], m[2], 0.0],
            m1: [m[3], m[4], m[5], 0.0],
            bbox: l.bbox,
            opacity: l.opacity,
            track_opacity: l.track_opacity,
            blend: l.blend as u32,
            step0,
            nsteps: l.steps.len() as u32,
            mask0: b.shapes.len() as u32,
            nmasks: l.masks.0,
            p: [l.crop, [0.0; 4], [0.0; 4], [0.0; 4]],
            ..Default::default()
        };
        b.shapes.extend_from_slice(&l.masks.1);
        let key = self.source(&l.src, &mut b.yuv, &mut b.gens);
        (u, T::Src(key))
    }

    /// A layer drawn (or combined) into a texture of its own, its effects
    /// run: the texture, still taken.
    fn alone(&mut self, l: &PlanLayer, b: &mut Build) -> T {
        let mut layer = match l.group.as_deref() {
            None => {
                let (mut u, src) = self.layer_u(l, b);
                u.blend = REPLACE;
                u.track_opacity = 1.0;
                let t = T::Tmp(b.temps.take());
                b.cmds.push(PassCmd { pipe: Pipe::Layer, target: t, a: src, b: src, u });
                t
            }
            Some(g) => self.group(g, b),
        };
        for st in &l.fx {
            let out = self.stage(st, layer, b);
            if out != layer {
                b.temps.give(layer);
                layer = out;
            }
        }
        layer
    }

    /// A transparent texture.
    fn empty(&self, b: &mut Build) -> T {
        let t = T::Tmp(b.temps.take());
        let u = PassU { blend: REPLACE, ..Default::default() };
        b.cmds.push(PassCmd { pipe: Pipe::Layer, target: t, a: T::Canvas(0), b: T::Canvas(0), u });
        t
    }

    fn alone_or_empty(&mut self, l: Option<&PlanLayer>, b: &mut Build) -> T {
        match l {
            Some(l) => self.alone(l, b),
            None => self.empty(b),
        }
    }

    /// Layers combined into one texture (still taken).
    fn group(&mut self, g: &Group, b: &mut Build) -> T {
        match g {
            Group::Transition { a, b: inc, kind, p, soft, custom, overlay } => {
                let ta = self.alone_or_empty(a.as_deref(), b);
                let tb = self.alone_or_empty(inc.as_deref(), b);
                let mut out = transition_passes(*kind, *p, *soft, ta, tb, b, custom.as_deref());
                for t in [ta, tb] {
                    if t != out {
                        b.temps.give(t);
                    }
                }
                if let Some(o) = overlay {
                    // the stinger / motion graphic over the result
                    let top = self.alone(o, b);
                    let (w, h) = (b.w as f32, b.h as f32);
                    let u = PassU { m0: [1.0, 0.0, 0.0, 0.0], m1: [0.0, 1.0, 0.0, 0.0], bbox: [0.0, 0.0, w, h], opacity: 1.0, blend: crate::img::BlendMode::Normal as u32, track_opacity: 1.0, ..Default::default() };
                    let res = T::Tmp(b.temps.take());
                    b.cmds.push(PassCmd { pipe: Pipe::Layer, target: res, a: out, b: top, u });
                    b.temps.give(top);
                    b.temps.give(out);
                    out = res;
                }
                out
            }
            Group::Average(samples) => {
                // running mean: acc += (sample - acc) / (k + 1)
                let mut acc: Option<T> = None;
                for (k, s) in samples.iter().enumerate() {
                    let t = self.alone_or_empty(s.as_ref(), b);
                    acc = Some(match acc {
                        None => t,
                        Some(a) => {
                            let mixed = T::Tmp(b.temps.take());
                            b.cmds.push(fx_cmd(mixed, a, t, fxk::MIX, [[1.0 / (k as f32 + 1.0), 0.0, 0.0, 0.0], [0.0; 4], [0.0; 4], [0.0; 4]]));
                            b.temps.give(a);
                            b.temps.give(t);
                            mixed
                        }
                    });
                }
                acc.unwrap_or_else(|| self.empty(b))
            }
            Group::Matte { layer, matte, mode } => {
                let content = self.alone(layer, b);
                let m = self.alone_or_empty(matte.as_deref(), b);
                let out = T::Tmp(b.temps.take());
                let mode = match mode {
                    MatteMode::None => 0.0,
                    MatteMode::Alpha => 1.0,
                    MatteMode::AlphaInverted => 2.0,
                    MatteMode::Luma => 3.0,
                    MatteMode::LumaInverted => 4.0,
                };
                b.cmds.push(fx_cmd(out, content, m, fxk::MATTE, [[mode, 0.0, 0.0, 0.0], [0.0; 4], [0.0; 4], [0.0; 4]]));
                b.temps.give(content);
                b.temps.give(m);
                out
            }
            // handled on the frame itself (draw)
            Group::Adjust { .. } => self.empty(b),
        }
    }

    /// The passes of one effect stage on `layer`; returns the result (or
    /// `layer` when the stage changes nothing). `layer` stays taken.
    fn stage(&mut self, st: &FxStage, layer: T, b: &mut Build) -> T {
        let (w, h) = (b.w, b.h);
        match st {
            FxStage::Fused(steps) => {
                let step0 = b.ops.len() as u32;
                for s in steps {
                    b.ops.push(self.op(s));
                }
                let out = T::Tmp(b.temps.take());
                let u = PassU {
                    m0: [1.0, 0.0, 0.0, 0.0],
                    m1: [0.0, 1.0, 0.0, 0.0],
                    bbox: [0.0, 0.0, w as f32, h as f32],
                    opacity: 1.0,
                    track_opacity: 1.0,
                    step0,
                    nsteps: steps.len() as u32,
                    blend: REPLACE,
                    ..Default::default()
                };
                b.cmds.push(PassCmd { pipe: Pipe::Layer, target: out, a: layer, b: layer, u });
                out
            }
            FxStage::Spatial(fx) => {
                let out = effect_passes(fx, layer, (w, h), &mut b.cmds, &mut b.temps, &mut b.smalls, &mut b.shapes);
                if out != layer && fx.mix < 1.0 {
                    let mixed = T::Tmp(b.temps.take());
                    b.cmds.push(fx_cmd(mixed, layer, out, fxk::MIX, [[fx.mix, 0.0, 0.0, 0.0], [0.0; 4], [0.0; 4], [0.0; 4]]));
                    b.temps.give(out);
                    mixed
                } else {
                    out
                }
            }
            FxStage::Masked(inner, m) => {
                let out = self.stage(inner, layer, b);
                if out == layer {
                    return layer;
                }
                let mixed = T::Tmp(b.temps.take());
                let p = [[m.mix, 1.0, m.ellipse as u8 as f32, m.invert as u8 as f32], [m.c[0], m.c[1], m.half[0], m.half[1]], [m.feather, 0.0, 0.0, 0.0], [0.0; 4]];
                b.cmds.push(fx_cmd(mixed, layer, out, fxk::MIX, p));
                b.temps.give(out);
                mixed
            }
            FxStage::Graph(g, mix) => {
                let out = self.graph(g, layer, b);
                if out != layer && *mix < 1.0 {
                    let mixed = T::Tmp(b.temps.take());
                    b.cmds.push(fx_cmd(mixed, layer, out, fxk::MIX, [[*mix, 0.0, 0.0, 0.0], [0.0; 4], [0.0; 4], [0.0; 4]]));
                    b.temps.give(out);
                    mixed
                } else {
                    out
                }
            }
        }
    }

    /// A node graph's passes on `input` (graph.rs `eval`).
    fn graph(&mut self, g: &crate::render::GpuGraph, input: T, b: &mut Build) -> T {
        use crate::render::GNode;
        let z = [0.0f32; 4];
        let (w, h) = (b.w as f32, b.h as f32);
        let mut ts: Vec<T> = Vec::with_capacity(g.nodes.len());
        for n in &g.nodes {
            let one = |b: &mut Build, kind: u32, a: T, bb: T, p: [[f32; 4]; 4]| {
                let out = T::Tmp(b.temps.take());
                b.cmds.push(fx_cmd(out, a, bb, kind, p));
                out
            };
            let t = match n {
                GNode::Input => input,
                GNode::Empty => one(b, 91, input, input, [z; 4]),
                GNode::Solid(c) => one(b, 91, input, input, [*c, z, z, z]),
                GNode::Gradient(ca, cb, angle, radial) => {
                    let (s, c) = angle.to_radians().sin_cos();
                    one(b, 92, input, input, [crate::img::premul(*ca), crate::img::premul(*cb), [s, c, *radial as u32 as f32, w / h], z])
                }
                GNode::Stages(i, st) => {
                    let mut cur = ts[*i];
                    for s in st {
                        let next = self.stage(s, cur, b);
                        if next != cur && cur != ts[*i] {
                            b.temps.give(cur);
                        }
                        cur = next;
                    }
                    cur
                }
                GNode::Merge(bg, fg, mode, opacity) => {
                    let out = T::Tmp(b.temps.take());
                    let u = PassU { m0: [1.0, 0.0, 0.0, 0.0], m1: [0.0, 1.0, 0.0, 0.0], bbox: [0.0, 0.0, w, h], opacity: *opacity, blend: *mode as u32, track_opacity: 1.0, ..Default::default() };
                    b.cmds.push(PassCmd { pipe: Pipe::Layer, target: out, a: ts[*bg], b: ts[*fg], u });
                    out
                }
                GNode::Mix(a, bb, k) => one(b, fxk::MIX, ts[*a], ts[*bb], [[*k, 0.0, 0.0, 0.0], z, z, z]),
                GNode::Matte(a, m, kind) => one(b, 93, ts[*a], ts[*m], [[*kind as f32, 0.0, 0.0, 0.0], z, z, z]),
                GNode::Transform(i, [dx, dy, scale, rot, opacity]) => {
                    let (s, c) = rot.sin_cos();
                    one(b, 94, ts[*i], ts[*i], [[dx * w, dy * h, *scale, 0.0], [s, c, *opacity, 0.0], z, z])
                }
                GNode::Gen(g) => {
                    // drawn into a source texture with the frame's other pictures, then copied
                    let key = self.source(&LayerSrc::Gen(g.clone()), &mut b.yuv, &mut b.gens);
                    let out = T::Tmp(b.temps.take());
                    let u = PassU { m0: [1.0, 0.0, 0.0, 0.0], m1: [0.0, 1.0, 0.0, 0.0], bbox: [0.0, 0.0, w, h], opacity: 1.0, blend: REPLACE, track_opacity: 1.0, ..Default::default() };
                    b.cmds.push(PassCmd { pipe: Pipe::Layer, target: out, a: T::Src(key), b: T::Src(key), u });
                    out
                }
            };
            ts.push(t);
        }
        let out = ts[g.out];
        let mut done: Vec<T> = vec![input, out];
        for t in ts {
            if !done.contains(&t) {
                b.temps.give(t);
                done.push(t);
            }
        }
        out
    }

    /// Copy a drawn frame back to memory as premultiplied RGBA8 (the
    /// colour over black, as the timeline cache stores it). Waits for the GPU.
    /// Run `job` on the source texture `key`: the picture copied into the
    /// job's buffer (when it reads one), worked on, and written back.
    fn run_job(&mut self, enc: &mut wgpu::CommandEncoder, key: usize, size: (usize, usize), job: &flow::Job) {
        for (b, data) in &job.uploads {
            self.queue.write_buffer(&job.prog.bufs[*b], 0, bytemuck::cast_slice(data));
        }
        if !job.prog.set_params(&job.params) {
            return;
        }
        let view = &self.sources[&key].tex.view;
        let io = |pipe: &wgpu::ComputePipeline, entries: &[wgpu::BindGroupEntry]| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("gpu job io"), layout: &pipe.get_bind_group_layout(0), entries })
        };
        let input = job.input.map(|i| {
            io(&self.tex_in, &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) }, wgpu::BindGroupEntry { binding: 1, resource: job.prog.bufs[i].as_entire_binding() }])
        });
        let output = io(
            &self.tex_out,
            &[wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(view) }, wgpu::BindGroupEntry { binding: 3, resource: job.prog.bufs[job.output].as_entire_binding() }],
        );
        let groups = ((size.0 as u32).div_ceil(16), (size.1 as u32).div_ceil(16));
        let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("gpu job"), timestamp_writes: None });
        if let Some(input) = &input {
            pass.set_pipeline(&self.tex_in);
            pass.set_bind_group(0, input, &[]);
            pass.dispatch_workgroups(groups.0, groups.1, 1);
        }
        job.prog.encode(&mut pass, Some(&job.params));
        pass.set_pipeline(&self.tex_out);
        pass.set_bind_group(0, &output, &[]);
        pass.dispatch_workgroups(groups.0, groups.1, 1);
    }

    /// Wait until the GPU has finished the frames sent so far (timing).
    pub fn wait(&self) {
        let _ = self.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None });
    }

    pub fn read_back_into(&mut self, f: &GpuFrame, out: &mut Vec<u8>) {
        let (w, h) = (self.outputs[f.slot].w, self.outputs[f.slot].h);
        let row = (w * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let size = (row * h) as u64;
        // one staging buffer, kept while the size stays
        if self.staging.as_ref().is_none_or(|b| b.size() != size) {
            self.staging = Some(self.device.create_buffer(&wgpu::BufferDescriptor { label: Some("readback"), size, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false }));
        }
        let buf = self.staging.as_ref().unwrap();
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture: &self.outputs[f.slot].tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo { buffer: buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(h) } },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        let index = self.queue.submit([enc.finish()]);
        buf.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        let _ = self.device.poll(wgpu::PollType::Wait { submission_index: Some(index), timeout: None });
        out.clear();
        {
            let data = buf.slice(..).get_mapped_range().expect("mapped");
            if row == w * 4 {
                out.extend_from_slice(&data[..(w * h * 4) as usize]);
            } else {
                for y in 0..h as usize {
                    out.extend_from_slice(&data[y * row as usize..y * row as usize + w as usize * 4]);
                }
            }
        }
        buf.unmap();
    }

    #[cfg(test)]
    pub fn read_back(&mut self, f: &GpuFrame) -> Vec<u8> {
        let mut out = Vec::new();
        self.read_back_into(f, &mut out);
        out
    }
}

/// An effect pass reading `a` (and `b`) into `target`.
fn fx_cmd(target: T, a: T, b: T, kind: u32, p: [[f32; 4]; 4]) -> PassCmd {
    PassCmd { pipe: Pipe::Fx, target, a, b, u: PassU { kind, p, opacity: 1.0, track_opacity: 1.0, ..Default::default() } }
}

/// Gaussian blur as `img::gaussian_blur`: three box passes across, then
/// three down. Returns `input` when there is nothing to blur; never gives
/// `input` back to the pool.
fn gauss(input: T, sx: f32, sy: f32, cmds: &mut Vec<PassCmd>, temps: &mut Temps) -> T {
    let mut cur = input;
    for (sigma, kind) in [(sx, fxk::BOX_H), (sy, fxk::BOX_V)] {
        if sigma < 0.5 {
            continue;
        }
        for r in boxes_for_gauss(sigma) {
            if r == 0 {
                continue;
            }
            let out = T::Tmp(temps.take());
            cmds.push(fx_cmd(out, cur, cur, kind, [[r as f32, 0.0, 0.0, 0.0], [0.0; 4], [0.0; 4], [0.0; 4]]));
            if cur != input {
                temps.give(cur);
            }
            cur = out;
        }
    }
    cur
}

/// The passes of one spatial effect on `input` (a frame-sized layer).
/// Returns the result (`input` itself when the effect does nothing).
/// Soft dots (effects_extra.rs `splat`) over `input`, binned into tiles
/// so each pixel only visits the dots that can touch it, in order.
fn splats_pass(dots: &[[f32; 4]], col: [f32; 4], input: T, (w, h): (u32, u32), cmds: &mut Vec<PassCmd>, temps: &mut Temps, shapes: &mut Vec<[f32; 4]>) -> T {
    const TILE: u32 = 32;
    let (tx, ty) = (w.div_ceil(TILE), h.div_ceil(TILE));
    let mut bins: Vec<Vec<u32>> = vec![Vec::new(); (tx * ty) as usize];
    for (i, d) in dots.iter().enumerate() {
        let r = d[2].max(0.5);
        let (x0, x1) = ((d[0] - r - 1.0).floor().max(0.0), (d[0] + r + 1.0).ceil().min(w as f32));
        let (y0, y1) = ((d[1] - r - 1.0).floor().max(0.0), (d[1] + r + 1.0).ceil().min(h as f32));
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        for by in (y0 as u32 / TILE)..=((y1 as u32 - 1) / TILE).min(ty - 1) {
            for bx in (x0 as u32 / TILE)..=((x1 as u32 - 1) / TILE).min(tx - 1) {
                bins[(by * tx + bx) as usize].push(i as u32);
            }
        }
    }
    let base = shapes.len();
    shapes.extend(dots.iter().map(|d| [d[0], d[1], d[2].max(0.5), d[3]]));
    let table = shapes.len();
    let list = table + bins.len();
    let mut idx: Vec<f32> = Vec::new();
    for b in &bins {
        shapes.push([idx.len() as f32, b.len() as f32, 0.0, 0.0]);
        idx.extend(b.iter().map(|&i| i as f32));
    }
    shapes.extend(idx.chunks(4).map(|c| [c[0], *c.get(1).unwrap_or(&0.0), *c.get(2).unwrap_or(&0.0), *c.get(3).unwrap_or(&0.0)]));
    let out = T::Tmp(temps.take());
    cmds.push(fx_cmd(out, input, input, fxk::SPLATS, [[base as f32, table as f32, list as f32, TILE as f32], [tx as f32, 0.0, 0.0, 0.0], col, [0.0; 4]]));
    out
}

#[allow(clippy::too_many_arguments)]
fn effect_passes(fx: &GpuFx, input: T, (w, h): (u32, u32), cmds: &mut Vec<PassCmd>, temps: &mut Temps, smalls: &mut Vec<(u32, u32)>, shapes: &mut Vec<[f32; 4]>) -> T {
    let v = &fx.v;
    let col = fx.col;
    let z = [0.0f32; 4];
    let single = |cmds: &mut Vec<PassCmd>, temps: &mut Temps, kind: u32, p: [[f32; 4]; 4]| {
        let out = T::Tmp(temps.take());
        cmds.push(fx_cmd(out, input, input, kind, p));
        out
    };
    match fx.kind {
        EffectKind::Snow | EffectKind::Rain | EffectKind::Sparkles => {
            let dots = crate::effects_extra::dots(fx.kind, v, fx.time as f32, w as f32, h as f32);
            if dots.is_empty() {
                return input;
            }
            splats_pass(&dots, col, input, (w, h), cmds, temps, shapes)
        }
        EffectKind::GaussianBlur => {
            let sigma = v[0] / 2.0;
            gauss(input, sigma * v[1] / 100.0, sigma * v[2] / 100.0, cmds, temps)
        }
        EffectKind::Sharpen => {
            let blurred = gauss(input, v[1], v[1], cmds, temps);
            let out = T::Tmp(temps.take());
            cmds.push(fx_cmd(out, input, blurred, fxk::SHARPEN, [[v[0] / 100.0, 0.0, 0.0, 0.0], z, z, z]));
            if blurred != input {
                temps.give(blurred);
            }
            out
        }
        EffectKind::Glow => {
            let bright = single(cmds, temps, fxk::GLOW_BRIGHT, [[v[0] / 100.0, 0.0, 0.0, 0.0], col, z, z]);
            let blurred = gauss(bright, v[1] / 2.0, v[1] / 2.0, cmds, temps);
            if blurred != bright {
                temps.give(bright);
            }
            let out = T::Tmp(temps.take());
            cmds.push(fx_cmd(out, input, blurred, fxk::GLOW_ADD, [[v[2] / 100.0, 0.0, 0.0, 0.0], z, z, z]));
            temps.give(blurred);
            out
        }
        EffectKind::DropShadow => {
            let a = v[1].to_radians();
            let sh = single(cmds, temps, fxk::SHADOW_MAKE, [[a.cos() * v[0], a.sin() * v[0], v[3] / 100.0, 0.0], col, z, z]);
            let blurred = gauss(sh, v[2] / 2.0, v[2] / 2.0, cmds, temps);
            if blurred != sh {
                temps.give(sh);
            }
            let out = T::Tmp(temps.take());
            cmds.push(fx_cmd(out, input, blurred, fxk::SHADOW_COMBINE, [z; 4]));
            temps.give(blurred);
            out
        }
        EffectKind::Mosaic => {
            let block = v[0].max(1.0) as u32;
            if block <= 1 {
                return input;
            }
            let (bw, bh) = (w.div_ceil(block), h.div_ceil(block));
            smalls.push((bw, bh));
            let small = T::Small(smalls.len() - 1);
            cmds.push(fx_cmd(small, input, input, fxk::MOSAIC_AVG, [[block as f32, 0.0, 0.0, 0.0], z, z, z]));
            let out = T::Tmp(temps.take());
            cmds.push(fx_cmd(out, input, small, fxk::MOSAIC_EXPAND, [[block as f32, 0.0, 0.0, 0.0], z, z, z]));
            out
        }
        EffectKind::Vignette => single(cmds, temps, fxk::VIGNETTE, [[v[0] / 100.0, v[1] / 100.0, v[2] / 100.0, 0.0], col, z, z]),
        EffectKind::Letterbox => {
            let mut size = v[0] / 100.0;
            if v[1] > 0.01 {
                let k = (fx.local_t as f32 / v[1]).clamp(0.0, 1.0);
                size *= 1.0 - (1.0 - k).powi(3);
            }
            let bar = (size * h as f32 / 2.0).round();
            single(cmds, temps, fxk::LETTERBOX, [[bar, 0.0, 0.0, 0.0], crate::img::premul(col), z, z])
        }
        EffectKind::DirectionalBlur => {
            if v[0] < 0.5 {
                return input;
            }
            let a = v[1].to_radians();
            let n = (v[0].ceil() as usize).clamp(2, 64) as f32;
            single(cmds, temps, fxk::DIRBLUR, [[v[0], a.cos(), a.sin(), n], z, z, z])
        }
        EffectKind::Flip => {
            let (fh, fv) = (v[0] > 0.5, v[1] > 0.5);
            if !fh && !fv {
                return input;
            }
            single(cmds, temps, fxk::FLIP, [[fh as u32 as f32, fv as u32 as f32, 0.0, 0.0], z, z, z])
        }
        EffectKind::Noise => {
            let seed = (fx.time * 1000.0) as u32;
            single(cmds, temps, fxk::NOISE, [[v[0] / 100.0, (v[1] > 0.5) as u32 as f32, f32::from_bits(seed), 0.0], z, z, z])
        }
        EffectKind::Vhs => {
            let t = fx.time as f32;
            let frame = (fx.time * 30.0) as u32;
            let fh = h as f32;
            let band = (t * 0.23).fract() * fh * 1.2 - fh * 0.1;
            single(cmds, temps, fxk::VHS, [[v[0] / 100.0, v[1], v[2] / 100.0, v[3] / 100.0], [band, f32::from_bits(frame), fx.scale.max(0.3), 0.0], z, z])
        }
        _ => {
            let mut b = fx::Fb { cmds, temps, smalls, shapes, w, h, input };
            fx::passes(fx, &mut b).unwrap_or(input)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::{Effect, EffectKind};
    use crate::img::BlendMode;
    use crate::model::*;
    use crate::render::Renderer;

    fn device() -> Option<(wgpu::Adapter, wgpu::Device, wgpu::Queue)> {
        GpuContext::headless().map(|g| (g.adapter, g.device, g.queue))
    }

    fn fx(kind: EffectKind, vals: &[f32]) -> Effect {
        let mut e = Effect::new(kind);
        for (a, v) in e.params.iter_mut().zip(vals) {
            *a = crate::keyframe::Anim::new(*v);
        }
        e
    }

    fn scene() -> Project {
        let mut p = Project::default();
        p.settings.width = 320;
        p.settings.height = 180;
        p.settings.background = [0.1, 0.12, 0.2, 1.0];
        while p.video_tracks().count() < 4 {
            p.add_track(TrackKind::Video);
        }
        let v: Vec<Id> = p.video_tracks().map(|t| t.id).collect();
        // V1: a gradient with exposure, hue, wheels and a LUT
        let mut g = Clip::new(v[0], "g", ClipSource::Gradient { a: [0.9, 0.2, 0.1, 1.0], b: [0.1, 0.4, 0.9, 1.0], angle: 30.0, radial: false }, 0.0, 4.0);
        g.effects.push(fx(EffectKind::Exposure, &[0.3, 0.01, 1.1]));
        g.effects.push(fx(EffectKind::HueSaturation, &[25.0, 15.0, -5.0]));
        let mut vib = fx(EffectKind::Vibrance, &[50.0]);
        vib.mix = 60.0;
        g.effects.push(vib);
        g.effects.push(fx(EffectKind::ColorWheels, &[0.02, 0.0, -0.02, 0.0, 0.05, 0.0, -0.05, 0.0, 0.1, 0.0, 0.0, 0.05, 0.01, 0.0, -0.01, 1.2, 0.435, 0.9]));
        let cube = std::env::temp_dir().join(format!("gpu-test-{}.cube", std::process::id()));
        let mut s = String::from("LUT_3D_SIZE 3\n");
        for b in 0..3 {
            for gg in 0..3 {
                for r in 0..3 {
                    let f = |x: i32| x as f32 / 2.0;
                    s += &format!("{} {} {}\n", f(r).powf(0.8), f(gg), f(b) * 0.9 + 0.05);
                }
            }
        }
        std::fs::write(&cube, s).unwrap();
        let mut lut = fx(EffectKind::Lut, &[80.0]);
        lut.file = Some(cube);
        g.effects.push(lut);
        p.clips.push(g);
        // V2: a rotated, scaled ellipse in Screen with levels and sepia
        let mut sh = Clip::new(
            v[1],
            "s",
            ClipSource::Shape { kind: ShapeKind::Ellipse, w: 160.0, h: 90.0, fill: [0.2, 0.8, 0.4, 0.8], stroke: [1.0, 1.0, 1.0, 1.0], stroke_width: 4.0, corner: 0.0 },
            0.0,
            4.0,
        );
        sh.fit = FitMode::Original;
        sh.transform.rotation = crate::keyframe::Anim::new(23.0);
        sh.transform.scale = crate::keyframe::Anim::new(130.0);
        sh.transform.x = crate::keyframe::Anim::new(-40.0);
        sh.transform.opacity = crate::keyframe::Anim::new(85.0);
        sh.blend = BlendMode::Screen;
        sh.effects.push(fx(EffectKind::Levels, &[10.0, 240.0, 1.2, 5.0, 250.0]));
        sh.effects.push(fx(EffectKind::Sepia, &[40.0]));
        p.clips.push(sh);
        // V3: a blurred colour (not a colour effect: drawn on the CPU) in Overlay at 70 %
        let mut c = Clip::new(v[2], "c", ClipSource::Color([0.9, 0.7, 0.2, 1.0]), 0.0, 4.0);
        c.transform.scale = crate::keyframe::Anim::new(50.0);
        c.effects.push(fx(EffectKind::GaussianBlur, &[6.0]));
        p.clips.push(c);
        if let Some(t) = p.tracks.iter_mut().find(|t| t.id == v[2]) {
            t.blend = BlendMode::Overlay;
            t.opacity = 70.0;
        }
        // V4: a title in Soft Light with a track-level contrast
        let td = TitleData { size: 40.0, animation: TextAnimation::None, ..Default::default() };
        p.clips.push(Clip::new(v[3], "t", ClipSource::Title(td), 0.0, 4.0));
        if let Some(t) = p.tracks.iter_mut().find(|t| t.id == v[3]) {
            t.blend = BlendMode::SoftLight;
            t.effects.push(fx(EffectKind::BrightnessContrast, &[10.0, 30.0]));
        }
        p
    }

    #[test]
    fn gpu_frames_match_the_cpu_renderer() {
        let Some((adapter, device, queue)) = device() else {
            eprintln!("no GPU adapter: skipped");
            return;
        };
        let Some(mut gpu) = Compositor::new(&adapter, &device, &queue) else {
            eprintln!("adapter cannot run the compositor: skipped");
            return;
        };
        let p = scene();
        let (w, h) = (320, 180);
        let mut r = Renderer::new();
        let plan = r.plan(&p, 1.0, w, h).expect("plannable");
        // every layer goes straight to the GPU: three with colour steps, the
        // blurred colour with a spatial GPU effect
        assert_eq!(plan.layers.len(), 4);
        assert_eq!(plan.layers.iter().filter(|l| !l.steps.is_empty()).count(), 3);
        let frame = gpu.draw(&plan).expect("drawn");
        let got = gpu.read_back(&frame);
        let cpu = r.render(&p, 1.0, w, h);
        let mut worst = 0;
        let mut off = 0;
        for (i, px) in cpu.px.iter().enumerate() {
            for c in 0..4 {
                let d = (crate::img::to8(px[c]) as i32 - got[i * 4 + c] as i32).abs();
                if d > 40 && off < 6 && std::env::var_os("MS_DUMP").is_some() {
                    eprintln!("px {i} ({}, {}): cpu {:?} gpu {:?}", i % cpu.w, i / cpu.w, px, &got[i * 4..i * 4 + 4]);
                }
                worst = worst.max(d);
                if d > 1 {
                    off += 1;
                }
            }
        }
        let lit = got.chunks(4).filter(|p| p[0] > 120).count();
        eprintln!("GPU vs CPU: worst {worst}/255, {off} values off by more than 1, {lit} bright pixels, adapter {:?}", adapter.get_info().name);
        assert!(lit > 1000, "the GPU frame is nearly empty");
        assert!(worst <= 3 && off < w * h / 200, "GPU frame differs: worst {worst}/255, {off} values off by more than 1");
        // the same stills again: nothing is uploaded a second time
        let up = gpu.uploads;
        let plan = r.plan(&p, 1.0, w, h).unwrap();
        gpu.draw(&plan).unwrap();
        assert!(gpu.uploads - up <= 1, "stills were uploaded again ({} uploads)", gpu.uploads - up);
    }

    fn compare(cpu: &crate::img::Img, got: &[u8]) -> (i32, usize, f64) {
        let (mut worst, mut off, mut sum) = (0, 0, 0.0);
        for (i, px) in cpu.px.iter().enumerate() {
            for c in 0..4 {
                let d = (crate::img::to8(px[c]) as i32 - got[i * 4 + c] as i32).abs();
                if d > 40 && off < 6 && std::env::var_os("MS_DUMP").is_some() {
                    eprintln!("px {i} ({}, {}): cpu {:?} gpu {:?}", i % cpu.w, i / cpu.w, px, &got[i * 4..i * 4 + 4]);
                }
                worst = worst.max(d);
                sum += d as f64;
                if d > 2 {
                    off += 1;
                }
            }
        }
        (worst, off, sum / (cpu.px.len() * 4) as f64)
    }

    fn mean(px: impl Iterator<Item = f64>, n: usize) -> f64 {
        px.sum::<f64>() / n as f64
    }

    /// Every effect the GPU runs itself, on a clip and on a track, against the CPU.
    #[test]
    fn gpu_spatial_effects_match_the_cpu() {
        let Some((adapter, device, queue)) = device() else { return };
        let Some(mut gpu) = Compositor::new(&adapter, &device, &queue) else { return };
        let (w, h) = (320usize, 180usize);
        let kinds = [
            EffectKind::GaussianBlur,
            EffectKind::Sharpen,
            EffectKind::Glow,
            EffectKind::DropShadow,
            EffectKind::Mosaic,
            EffectKind::Vignette,
            EffectKind::Letterbox,
            EffectKind::DirectionalBlur,
            EffectKind::Flip,
            EffectKind::Noise,
            EffectKind::Vhs,
        ];
        let mut failures = vec![];
        for kind in kinds {
            for (where_, mix) in [("clip", 100.0), ("clip at 60 %", 60.0), ("track", 100.0)] {
                let mut p = Project::default();
                p.settings.width = w as u32;
                p.settings.height = h as u32;
                p.settings.background = [0.1, 0.12, 0.2, 1.0];
                while p.video_tracks().count() < 2 {
                    p.add_track(TrackKind::Video);
                }
                let v: Vec<Id> = p.video_tracks().map(|t| t.id).collect();
                p.clips.push(Clip::new(v[0], "g", ClipSource::Gradient { a: [0.9, 0.2, 0.1, 1.0], b: [0.1, 0.4, 0.9, 1.0], angle: 30.0, radial: false }, 0.0, 4.0));
                let mut sh = Clip::new(
                    v[1],
                    "s",
                    ClipSource::Shape { kind: ShapeKind::Ellipse, w: 160.0, h: 90.0, fill: [0.95, 0.9, 0.3, 1.0], stroke: [1.0, 1.0, 1.0, 1.0], stroke_width: 4.0, corner: 0.0 },
                    0.0,
                    4.0,
                );
                sh.fit = FitMode::Original;
                sh.transform.rotation = crate::keyframe::Anim::new(17.0);
                sh.transform.x = crate::keyframe::Anim::new(-30.0);
                let mut e = Effect::new(kind);
                e.mix = mix;
                if where_ == "track" {
                    p.clips.push(sh);
                    p.tracks.iter_mut().find(|t| t.id == v[1]).unwrap().effects.push(e);
                } else {
                    sh.effects.push(e);
                    p.clips.push(sh);
                }
                let mut r = Renderer::new();
                let plan = r.plan(&p, 1.0, w, h).expect("plannable");
                assert!(
                    plan.layers.iter().any(|l| l.fx.iter().any(|s| matches!(s, crate::render::FxStage::Spatial(_)))),
                    "{kind:?} on a {where_} did not go to the GPU"
                );
                let frame = gpu.draw(&plan).expect("drawn");
                let got = gpu.read_back(&frame);
                let cpu = r.render(&p, 1.0, w, h);
                let (worst, off, avg) = compare(&cpu, &got);
                let random = matches!(kind, EffectKind::Noise | EffectKind::Vhs);
                // random effects: compare the overall brightness only
                let mc = mean(cpu.px.iter().map(|p| (p[0] + p[1] + p[2]) as f64 * 255.0 / 3.0), w * h);
                let mg = mean(got.chunks(4).map(|p| (p[0] as f64 + p[1] as f64 + p[2] as f64) / 3.0), w * h);
                eprintln!("{kind:?} on a {where_}: worst {worst}/255, {off} values off by more than 2, mean diff {avg:.3}, brightness {mc:.1} / {mg:.1}");
                let ok = if random { (mc - mg).abs() < 4.0 } else { avg < 0.6 && off < w * h * 4 / 100 };
                if !ok {
                    failures.push(format!("{kind:?} on a {where_}"));
                }
            }
        }
        assert!(failures.is_empty(), "GPU effects differ from the CPU: {failures:?}");
    }

    /// Every effect the planner sends to the GPU (fused colour steps or
    /// shader passes), at its defaults and at two other settings, on a
    /// video clip converted from YUV: the frame must match the CPU's.
    #[test]
    fn every_gpu_effect_matches_the_cpu() {
        let Some((adapter, device, queue)) = device() else { return };
        let Some(mut gpu) = Compositor::new(&adapter, &device, &queue) else { return };
        let dir = std::env::temp_dir().join(format!("gpu-all-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("clip.mp4");
        let made = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=25:duration=1", "-pix_fmt", "yuv420p", "-c:v", "libx264", "-qp", "0"])
            .arg(&file)
            .status()
            .is_ok_and(|s| s.success());
        if !made {
            return;
        }
        let m = crate::media::probe(&file).unwrap();
        let (w, h) = (320usize, 180usize);
        let mut failures = vec![];
        let mut on_gpu = 0;
        for kind in EffectKind::ALL {
            for setting in 0..3 {
                let mut p = Project::default();
                p.settings.width = w as u32;
                p.settings.height = h as u32;
                p.media.push(m.clone());
                let v = p.video_tracks().next().unwrap().id;
                let mut c = Clip::new(v, "v", ClipSource::Media(m.id), 0.0, 1.0);
                c.transform.scale = crate::keyframe::Anim::new(80.0);
                c.transform.rotation = crate::keyframe::Anim::new(5.0);
                let mut e = Effect::new(kind);
                if setting > 0 {
                    let k = if setting == 1 { 0.3 } else { 0.8 };
                    for (a, d) in e.params.iter_mut().zip(kind.params()) {
                        *a = crate::keyframe::Anim::new(d.min + (d.max - d.min) * k);
                    }
                }
                c.effects.push(e);
                p.clips.push(c);
                let mut r = Renderer::new();
                r.yuv_sources = true;
                let Some(plan) = r.plan(&p, 0.5, w, h) else { continue };
                if !plan.layers.iter().any(|l| matches!(l.src, crate::render::LayerSrc::Yuv(_))) {
                    eprintln!("on the CPU: {kind:?}");
                    break; // not a GPU effect
                }
                on_gpu += (setting == 0) as usize;
                let frame = gpu.draw(&plan).expect("drawn");
                let got = gpu.read_back(&frame);
                let cpu = Renderer::new().render(&p, 0.5, w, h);
                let (worst, off, avg) = compare(&cpu, &got);
                let random = matches!(kind, EffectKind::Noise | EffectKind::Vhs);
                // a threshold flips the pixels sitting right on it; the comic's
                // posterised light does the same to whole flattened areas (the
                // GPU's float YUV conversion vs the CPU's 8-bit RGB)
                let edge = if matches!(kind, EffectKind::Threshold | EffectKind::ComicBook) { 3 } else { 1 };
                let ok = if random { avg < 3.0 } else { avg < 0.6 * edge as f64 && off < w * h * 4 * edge / 100 };
                if !ok {
                    eprintln!("{kind:?} setting {setting}: worst {worst}/255, {off} values off by more than 2, mean diff {avg:.3}");
                    failures.push(format!("{kind:?}/{setting}"));
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        eprintln!("{on_gpu} effects run on the GPU");
        assert!(on_gpu >= 20, "only {on_gpu} effects went to the GPU");
        assert!(failures.is_empty(), "GPU effects differ from the CPU: {failures:?}");
    }

    /// Node graphs (the presets and one using every kind of node) run on
    /// the GPU when none of their nodes needs the processor, and match it.
    /// A clip with an OpenFX plug-in between two GPU effects, under a
    /// title: the clip is drawn on the CPU up to the plug-in, the blur after
    /// it, the title and the compositing stay on the GPU.
    #[test]
    fn ofx_clips_keep_the_rest_of_the_frame_on_the_gpu() {
        if !cfg!(target_os = "linux") {
            return;
        }
        let Some((adapter, device, queue)) = device() else { return };
        let Some(mut gpu) = Compositor::new(&adapter, &device, &queue) else { return };
        let Some(dir) = crate::ofx::tests::build_test_plugin() else { return };
        let bins = crate::ofx::find_binaries(std::slice::from_ref(&dir));
        let info = crate::ofx::probe_in_process(&bins[0]).plugins.remove(0);
        let mut ofx = Effect::from_ofx(&info);
        let data = ofx.ofx.as_mut().unwrap();
        data.values[0].nums[0] = crate::keyframe::Anim::new(0.7);
        data.values[1].nums[0] = crate::keyframe::Anim::new(1.0);
        let file = dir.parent().unwrap().join("clip.mp4");
        let made = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=25:duration=1", "-pix_fmt", "yuv420p", "-c:v", "libx264", "-qp", "0"])
            .arg(&file)
            .status()
            .is_ok_and(|s| s.success());
        if !made {
            return;
        }
        let m = crate::media::probe(&file).unwrap();
        let (w, h) = (640usize, 360usize);
        let mut p = Project::default();
        p.settings.width = w as u32;
        p.settings.height = h as u32;
        p.media.push(m.clone());
        let v = p.video_tracks().next().unwrap().id;
        let mut c = Clip::new(v, "v", ClipSource::Media(m.id), 0.0, 1.0);
        c.transform.scale = crate::keyframe::Anim::new(80.0);
        c.transform.rotation = crate::keyframe::Anim::new(8.0);
        c.effects = vec![fx(EffectKind::HueSaturation, &[40.0, 10.0, 0.0]), ofx, fx(EffectKind::GaussianBlur, &[5.0])];
        p.clips.push(c);
        let top = p.add_track(crate::model::TrackKind::Video);
        p.clips.push(Clip::new(top, "t", ClipSource::Title(crate::model::TitleData { text: "Plug-in".into(), size: 60.0, ..Default::default() }), 0.0, 1.0));
        let mut r = Renderer::new();
        r.yuv_sources = true;
        let plan = r.plan(&p, 0.5, w, h).expect("planned");
        assert_eq!(r.cpu_heads, 1);
        let ofx_layer = plan.layers.iter().find(|l| matches!(l.src, crate::render::LayerSrc::Img(_))).expect("the plug-in clip as a picture");
        assert!(!ofx_layer.fx.is_empty(), "the blur after the plug-in runs on the GPU");
        assert!(plan.layers.iter().any(|l| matches!(l.src, crate::render::LayerSrc::Gen(_))), "the title is drawn on the GPU");
        let frame = gpu.draw(&plan).expect("drawn");
        let got = gpu.read_back(&frame);
        let cpu = Renderer::new().render(&p, 0.5, w, h);
        let (worst, off, avg) = compare(&cpu, &got);
        eprintln!("plug-in clip under a title: worst {worst}/255, {off} values off by more than 2, mean diff {avg:.3}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
        assert!(avg < 0.6 && off < w * h * 4 / 100);
    }

    /// Two videos on two tracks (the same file twice, and two files): the
    /// lower one must still show where the upper one doesn't cover it.
    #[test]
    fn two_stacked_videos_match_the_cpu() {
        let Some((adapter, device, queue)) = device() else { return };
        let Some(mut gpu) = Compositor::new(&adapter, &device, &queue) else { return };
        let dir = std::env::temp_dir().join(format!("gpu-two-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut files = vec![];
        for (name, src, fmt, codec) in [
            ("a.mp4", "testsrc2=size=640x360:rate=25:duration=2", "yuv420p", &["-c:v", "libx264", "-qp", "0"][..]),
            ("b.mp4", "mandelbrot=size=480x270:rate=25", "yuv420p", &["-c:v", "libx264", "-qp", "0"][..]),
            ("c.mkv", "smptebars=size=640x360:rate=30", "nv12", &["-c:v", "rawvideo"][..]),
            ("d.mp4", "testsrc=size=1280x720:rate=30", "yuv420p10le", &["-c:v", "libx265", "-x265-params", "log-level=error", "-crf", "20", "-tag:v", "hvc1"][..]),
            ("e.webm", "rgbtestsrc=size=640x360:rate=30", "yuv420p", &["-c:v", "libvpx-vp9", "-b:v", "1M"][..]),
        ] {
            let f = dir.join(name);
            let ok = std::process::Command::new("ffmpeg")
                .args(["-v", "error", "-y", "-f", "lavfi", "-i", src, "-t", "2", "-pix_fmt", fmt])
                .args(codec)
                .arg(&f)
                .status()
                .is_ok_and(|s| s.success());
            if !ok {
                return;
            }
            files.push(crate::media::probe(&f).unwrap());
        }
        let (w, h) = (640usize, 360usize);
        let mut failures = vec![];
        let cases = [
            ("same file twice, top at 50 %", 0, 0, 50.0),
            ("two files, top at 50 %", 0, 1, 50.0),
            ("two files, top full", 1, 0, 100.0),
            ("yuv420 under nv12", 0, 2, 60.0),
            ("nv12 under yuv420", 2, 1, 60.0),
            ("hevc 10-bit under h264", 3, 0, 50.0),
            ("h264 under hevc 10-bit", 0, 3, 50.0),
            ("hevc 10-bit twice", 3, 3, 50.0),
            ("vp9 under hevc 10-bit", 4, 3, 50.0),
        ];
        for hw in [false, true] {
        crate::hwaccel::set_decode(hw);
        for (name, lo, hi, scale) in cases {
            let name = format!("{name}{}", if hw { " (GPU decoding)" } else { "" });
            let name = name.as_str();
            let mut p = Project::default();
            p.settings.width = w as u32;
            p.settings.height = h as u32;
            p.media = files.clone();
            let v1 = p.video_tracks().next().unwrap().id;
            let v2 = p.add_track(crate::model::TrackKind::Video);
            p.clips.push(Clip::new(v1, "low", ClipSource::Media(files[lo].id), 0.0, 2.0));
            let mut r = Renderer::new();
            r.yuv_sources = true;
            // the first video alone for a while (as before adding the second)
            for t in [0.2, 0.24, 0.28] {
                let plan = r.plan(&p, t, w, h).expect("plan");
                let f = gpu.draw(&plan).expect("drawn");
                let _ = gpu.read_back(&f);
            }
            let mut top = Clip::new(v2, "high", ClipSource::Media(files[hi].id), 0.0, 2.0);
            top.transform.scale = crate::keyframe::Anim::new(scale);
            top.transform.x = crate::keyframe::Anim::new(0.7);
            p.clips.push(top);
            for t in [0.28, 0.2, 0.24, 1.0] {
                let plan = r.plan(&p, t, w, h).expect("plan");
                let frame = gpu.draw(&plan).expect("drawn");
                let got = gpu.read_back(&frame);
                let cpu = Renderer::new().render(&p, t, w, h);
                let (worst, off, avg) = compare(&cpu, &got);
                let dark = got.chunks_exact(4).filter(|c| c[0] < 4 && c[1] < 4 && c[2] < 4).count() as f32 / (w * h) as f32;
                eprintln!("{name} at {t}: {} layers, worst {worst}, {off} off, mean {avg:.3}, {:.0} % black", plan.layers.len(), dark * 100.0);
                if avg > 0.6 || off > w * h * 4 / 100 {
                    failures.push(format!("{name} at {t}"));
                }
            }
        }
        }
        crate::hwaccel::set_decode(false);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(failures.is_empty(), "{failures:?}");
    }

    #[test]
    fn gpu_node_graphs_match_the_cpu() {
        use crate::graph::{MatteKind, NodeGraph, NodeKind};
        let Some((adapter, device, queue)) = device() else { return };
        let Some(mut gpu) = Compositor::new(&adapter, &device, &queue) else { return };
        let dir = std::env::temp_dir().join(format!("gpu-graph-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("clip.mp4");
        let made = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=25:duration=1", "-pix_fmt", "yuv420p", "-c:v", "libx264", "-qp", "0"])
            .arg(&file)
            .status()
            .is_ok_and(|s| s.success());
        if !made {
            return;
        }
        let m = crate::media::probe(&file).unwrap();
        // every other node kind
        let mut g = NodeGraph { nodes: vec![] };
        let input = g.add(NodeKind::Input, [0.0; 2]);
        let blur = g.add(NodeKind::Effect(fx(EffectKind::GaussianBlur, &[12.0])), [0.0; 2]);
        let mut hue = fx(EffectKind::HueSaturation, &[90.0, 20.0, 0.0]);
        hue.mix = 60.0;
        let hue = g.add(NodeKind::Effect(hue), [0.0; 2]);
        let grad = g.add(NodeKind::Gradient { a: [1.0, 0.2, 0.1, 1.0], b: [0.1, 0.3, 1.0, 0.5], angle: 30.0, radial: false }, [0.0; 2]);
        let ring = g.add(NodeKind::Gradient { a: [1.0, 1.0, 1.0, 1.0], b: [0.0, 0.0, 0.0, 1.0], angle: 0.0, radial: true }, [0.0; 2]);
        let solid = g.add(NodeKind::Solid([0.2, 0.9, 0.3, 0.7]), [0.0; 2]);
        let merge = g.add(NodeKind::Merge { mode: BlendMode::Multiply, opacity: 80.0 }, [0.0; 2]);
        let mix = g.add(NodeKind::Mix { amount: 35.0 }, [0.0; 2]);
        let matte = g.add(NodeKind::Matte { kind: MatteKind::Luma }, [0.0; 2]);
        let tr = g.add(NodeKind::Transform { x: 10.0, y: -5.0, scale: 70.0, rotation: 15.0, opacity: 90.0 }, [0.0; 2]);
        let over = g.add(NodeKind::Merge { mode: BlendMode::Normal, opacity: 100.0 }, [0.0; 2]);
        let out = g.add(NodeKind::Output, [0.0; 2]);
        for (a, b, port) in [(input, blur, 0), (blur, hue, 0), (hue, merge, 0), (grad, merge, 1), (merge, mix, 0), (input, mix, 1), (mix, matte, 0), (ring, matte, 1), (matte, tr, 0), (solid, over, 0), (tr, over, 1), (over, out, 0)] {
            assert!(g.connect(a, b, port));
        }
        let mut graphs: Vec<(String, NodeGraph)> = crate::graph::presets().into_iter().map(|(n, g)| (n.to_string(), g)).collect();
        graphs.push(("every node".into(), g));
        // one node at a time
        let single = |kind: NodeKind, second: Option<NodeKind>| {
            let mut g = NodeGraph { nodes: vec![] };
            let input = g.add(NodeKind::Input, [0.0; 2]);
            let n = g.add(kind, [0.0; 2]);
            let out = g.add(NodeKind::Output, [0.0; 2]);
            if !g.node(n).unwrap().kind.input_names().is_empty() {
                g.connect(input, n, 0);
            }
            if let Some(k2) = second {
                let s2 = g.add(k2, [0.0; 2]);
                g.connect(s2, n, 1);
            }
            g.connect(n, out, 0);
            g
        };
        let grad = || NodeKind::Gradient { a: [1.0, 0.2, 0.1, 1.0], b: [0.1, 0.3, 1.0, 0.5], angle: 30.0, radial: false };
        graphs.push(("gradient".into(), single(grad(), None)));
        graphs.push(("radial".into(), single(NodeKind::Gradient { a: [1.0, 1.0, 1.0, 1.0], b: [0.0, 0.0, 0.0, 1.0], angle: 0.0, radial: true }, None)));
        graphs.push(("solid".into(), single(NodeKind::Solid([0.2, 0.9, 0.3, 0.7]), None)));
        graphs.push(("multiply".into(), single(NodeKind::Merge { mode: BlendMode::Multiply, opacity: 80.0 }, Some(grad()))));
        graphs.push(("mix".into(), single(NodeKind::Mix { amount: 35.0 }, Some(grad()))));
        graphs.push(("matte".into(), single(NodeKind::Matte { kind: MatteKind::Luma }, Some(grad()))));
        graphs.push(("transform".into(), single(NodeKind::Transform { x: 10.0, y: -5.0, scale: 70.0, rotation: 15.0, opacity: 90.0 }, None)));
        // motion graphics: alone, over the clip, and through other nodes
        for (name, mg) in crate::motion::presets().into_iter().take(8) {
            graphs.push((format!("motion {name} over the clip"), single(NodeKind::Merge { mode: BlendMode::Normal, opacity: 100.0 }, Some(NodeKind::Motion(mg)))));
        }
        let (_, mg) = crate::motion::presets().into_iter().find(|(n, _)| *n == "Like Button").unwrap();
        graphs.push(("motion alone".into(), single(NodeKind::Motion(mg.clone()), None)));
        let mut g = NodeGraph { nodes: vec![] };
        let input = g.add(NodeKind::Input, [0.0; 2]);
        let mo = g.add(NodeKind::Motion(mg), [0.0; 2]);
        let glow = g.add(NodeKind::Effect(fx(EffectKind::GaussianBlur, &[6.0])), [0.0; 2]);
        let tr = g.add(NodeKind::Transform { x: -10.0, y: 8.0, scale: 80.0, rotation: -10.0, opacity: 100.0 }, [0.0; 2]);
        let add = g.add(NodeKind::Merge { mode: BlendMode::Screen, opacity: 90.0 }, [0.0; 2]);
        let out = g.add(NodeKind::Output, [0.0; 2]);
        for (a, b, port) in [(mo, glow, 0), (glow, tr, 0), (input, add, 0), (tr, add, 1), (add, out, 0)] {
            assert!(g.connect(a, b, port));
        }
        graphs.push(("motion blurred, moved and screened".into(), g));
        let (w, h) = (320usize, 180usize);
        let (mut on_gpu, mut failures) = (0, vec![]);
        for (name, graph) in graphs {
            let mut p = Project::default();
            p.settings.width = w as u32;
            p.settings.height = h as u32;
            p.media.push(m.clone());
            let v = p.video_tracks().next().unwrap().id;
            let mut c = Clip::new(v, "v", ClipSource::Media(m.id), 0.0, 1.0);
            c.transform.scale = crate::keyframe::Anim::new(80.0);
            c.effects.push(Effect::from_graph(graph));
            p.clips.push(c);
            let mut r = Renderer::new();
            r.yuv_sources = true;
            let Some(plan) = r.plan(&p, 0.5, w, h) else { continue };
            if !plan.layers.iter().any(|l| matches!(l.src, crate::render::LayerSrc::Yuv(_))) {
                eprintln!("on the CPU: {name}");
                continue;
            }
            on_gpu += 1;
            let frame = gpu.draw(&plan).expect("drawn");
            let got = gpu.read_back(&frame);
            let cpu = Renderer::new().render(&p, 0.5, w, h);
            let (worst, off, avg) = compare(&cpu, &got);
            eprintln!("{name}: worst {worst}/255, {off} values off by more than 2, mean diff {avg:.3}");
            if avg > 0.6 || off > w * h * 4 / 100 {
                failures.push(name);
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(on_gpu >= 2, "only {on_gpu} graphs went to the GPU");
        assert!(failures.is_empty(), "graphs differ from the CPU: {failures:?}");
    }

    /// Crop and clip masks (every shape and mode, inverted, feathered,
    /// expanded) cut on the GPU, on a video and on a picture, with a blur
    /// after them: the same frame as the CPU.
    #[test]
    fn gpu_crop_and_masks_match_the_cpu() {
        use crate::mask::{Mask, MaskKind, MaskMode};
        let Some((adapter, device, queue)) = device() else { return };
        let Some(mut gpu) = Compositor::new(&adapter, &device, &queue) else { return };
        let dir = std::env::temp_dir().join(format!("gpu-mask-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("clip.mp4");
        let made = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=25:duration=1", "-pix_fmt", "yuv420p", "-c:v", "libx264", "-qp", "0"])
            .arg(&file)
            .status()
            .is_ok_and(|s| s.success());
        if !made {
            return;
        }
        let m = crate::media::probe(&file).unwrap();
        let anim = crate::keyframe::Anim::new;
        let mut ell = Mask::new(MaskKind::Ellipse);
        ell.feather = anim(30.0);
        let mut rect = Mask::new(MaskKind::Rectangle);
        rect.mode = MaskMode::Subtract;
        rect.w = anim(0.2);
        rect.h = anim(0.6);
        rect.rotation = anim(20.0);
        rect.roundness = 0.4;
        rect.feather = anim(8.0);
        let mut pen = Mask::new(MaskKind::Pen);
        pen.points = vec![[0.1, 0.1], [0.6, 0.15], [0.9, 0.7], [0.4, 0.9], [0.2, 0.6]];
        pen.mode = MaskMode::Add;
        pen.expansion = anim(6.0);
        pen.opacity = anim(70.0);
        let mut inv = Mask::new(MaskKind::Ellipse);
        inv.invert = true;
        inv.mode = MaskMode::Intersect;
        inv.w = anim(0.15);
        inv.h = anim(0.15);
        let mut diff = Mask::new(MaskKind::Rectangle);
        diff.mode = MaskMode::Difference;
        diff.x = anim(0.7);
        let cases: Vec<(&str, Vec<Mask>, bool)> = vec![
            ("crop only", vec![], true),
            ("ellipse", vec![ell.clone()], false),
            ("ellipse - rectangle + pen", vec![ell.clone(), rect.clone(), pen.clone()], true),
            ("subtract first, inverted intersect, difference", vec![rect.clone(), inv, diff], false),
            ("pen alone", vec![pen.clone()], false),
            ("recentred crop + pen", vec![pen], true),
        ];
        let (w, h) = (320usize, 180usize);
        let mut failures = vec![];
        for video in [true, false] {
            for (name, masks, crop) in &cases {
                let mut p = Project::default();
                p.settings.width = w as u32;
                p.settings.height = h as u32;
                p.settings.background = [0.1, 0.12, 0.2, 1.0];
                p.media.push(m.clone());
                let v = p.video_tracks().next().unwrap().id;
                let src = if video { ClipSource::Media(m.id) } else { ClipSource::Gradient { a: [0.9, 0.2, 0.1, 1.0], b: [0.1, 0.4, 0.9, 1.0], angle: 30.0, radial: true } };
                let mut c = Clip::new(v, "v", src, 0.0, 1.0);
                c.transform.scale = crate::keyframe::Anim::new(85.0);
                c.transform.rotation = crate::keyframe::Anim::new(-7.0);
                c.masks = masks.clone();
                if *crop {
                    c.crop = Crop { left: 10.0, right: 5.0, top: 12.5, bottom: 20.0, recenter: name.starts_with("recentred") };
                }
                c.effects.push(fx(EffectKind::GaussianBlur, &[3.0]));
                p.clips.push(c);
                let mut r = Renderer::new();
                r.yuv_sources = true;
                let plan = r.plan(&p, 0.5, w, h).expect("plannable");
                assert_eq!(plan.layers.len(), 1);
                assert_eq!(matches!(plan.layers[0].src, crate::render::LayerSrc::Yuv(_)), video, "{name}");
                assert!(!plan.layers[0].fx.is_empty(), "{name}: the blur is not on the GPU");
                let frame = gpu.draw(&plan).expect("drawn");
                let got = gpu.read_back(&frame);
                let cpu = Renderer::new().render(&p, 0.5, w, h);
                let (worst, off, avg) = compare(&cpu, &got);
                let what = format!("{} / {name}", if video { "video" } else { "picture" });
                eprintln!("{what}: worst {worst}/255, {off} values off by more than 2, mean diff {avg:.3}");
                if avg > 0.6 || off > w * h * 4 / 100 {
                    failures.push(what);
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(failures.is_empty(), "masks differ: {failures:?}");
    }

    /// Effects restricted by an effect mask run on the GPU and match the CPU.
    #[test]
    fn gpu_effect_masks_match_the_cpu() {
        use crate::effects::{EffectMask, MaskShape};
        let Some((adapter, device, queue)) = device() else { return };
        let Some(mut gpu) = Compositor::new(&adapter, &device, &queue) else { return };
        let (w, h) = (320usize, 180usize);
        let mut failures = vec![];
        for kind in [EffectKind::Exposure, EffectKind::BlackWhite, EffectKind::GaussianBlur, EffectKind::Mosaic, EffectKind::Glow] {
            for (shape, invert, mix, on_track) in [(MaskShape::Ellipse, false, 100.0, false), (MaskShape::Rectangle, true, 70.0, false), (MaskShape::Ellipse, true, 100.0, true)] {
                let mut p = Project::default();
                p.settings.width = w as u32;
                p.settings.height = h as u32;
                let v = p.video_tracks().next().unwrap().id;
                let mut c = Clip::new(v, "g", ClipSource::Gradient { a: [0.9, 0.2, 0.1, 1.0], b: [0.1, 0.4, 0.9, 1.0], angle: 30.0, radial: true }, 0.0, 4.0);
                c.transform.rotation = crate::keyframe::Anim::new(8.0);
                c.transform.scale = crate::keyframe::Anim::new(90.0);
                let mut e = Effect::new(kind);
                if kind == EffectKind::Exposure {
                    e.params[0] = crate::keyframe::Anim::new(1.5);
                }
                e.mix = mix;
                e.mask = Some(EffectMask { shape, invert, x: crate::keyframe::Anim::new(0.4), feather: 25.0, ..Default::default() });
                if on_track {
                    p.tracks.iter_mut().find(|t| t.id == v).unwrap().effects.push(e);
                } else {
                    c.effects.push(e);
                }
                p.clips.push(c);
                let mut r = Renderer::new();
                let plan = r.plan(&p, 1.0, w, h).expect("plannable");
                assert!(plan.layers[0].fx.iter().any(|s| matches!(s, crate::render::FxStage::Masked(..))), "{kind:?}: the masked effect is not on the GPU");
                let frame = gpu.draw(&plan).expect("drawn");
                let got = gpu.read_back(&frame);
                let cpu = Renderer::new().render(&p, 1.0, w, h);
                let (worst, off, avg) = compare(&cpu, &got);
                let what = format!("{kind:?} {shape:?} invert {invert} mix {mix} track {on_track}");
                eprintln!("{what}: worst {worst}/255, {off} values off by more than 2, mean diff {avg:.3}");
                if avg > 0.6 || off > w * h * 4 / 100 {
                    failures.push(what);
                }
            }
        }
        assert!(failures.is_empty(), "masked effects differ: {failures:?}");
    }

    /// Every transition the GPU draws, between a video and a picture (with
    /// effects on both and on the track), as a fade in and a fade out, and
    /// a clip with motion blur: the same frames as the CPU.
    #[test]
    fn gpu_transitions_and_motion_blur_match_the_cpu() {
        use crate::transitions::{Transition, TransitionKind};
        let Some((adapter, device, queue)) = device() else { return };
        let Some(mut gpu) = Compositor::new(&adapter, &device, &queue) else { return };
        let dir = std::env::temp_dir().join(format!("gpu-trans-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("clip.mp4");
        let made = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=25:duration=4", "-pix_fmt", "yuv420p", "-c:v", "libx264", "-qp", "0"])
            .arg(&file)
            .status()
            .is_ok_and(|s| s.success());
        if !made {
            return;
        }
        let m = crate::media::probe(&file).unwrap();
        let (w, h) = (320usize, 180usize);
        let base = || {
            let mut p = Project::default();
            p.settings.width = w as u32;
            p.settings.height = h as u32;
            p.settings.background = [0.1, 0.12, 0.2, 1.0];
            p.media.push(m.clone());
            p
        };
        let mut failures = vec![];
        let mut check = |p: &Project, t: f64, what: String, failures: &mut Vec<String>| {
            let mut r = Renderer::new();
            r.yuv_sources = true;
            let plan = r.plan(p, t, w, h).expect("plannable");
            assert!(plan.layers.iter().any(|l| l.group.is_some()), "{what}: not a GPU group ({} layers, src {:?})", plan.layers.len(), plan.layers.iter().map(|l| l.src.size()).collect::<Vec<_>>());
            let frame = gpu.draw(&plan).expect("drawn");
            let got = gpu.read_back(&frame);
            let cpu = Renderer::new().render(p, t, w, h);
            let (worst, off, avg) = compare(&cpu, &got);
            if avg > 0.6 || off > w * h * 4 / 100 {
                eprintln!("{what}: worst {worst}/255, {off} values off by more than 2, mean diff {avg:.3}");
                failures.push(what);
            }
        };
        let mut n = 0;
        let mut all: Vec<(String, Transition)> = TransitionKind::ALL.iter().map(|k| (format!("{k:?}"), Transition::new(*k, 1.0))).collect();
        for (name, design) in crate::transitions::custom_presets() {
            all.push((format!("custom {name}"), Transition::custom(design, 1.0)));
        }
        for (kind, tr) in all {
            if !runs_transition(&tr) {
                eprintln!("on the CPU: {kind}");
                continue;
            }
            n += 1;
            for prog in [0.2, 0.5, 0.8] {
                // a cross between two clips
                let mut p = base();
                let v = p.video_tracks().next().unwrap().id;
                let mut a = Clip::new(v, "a", ClipSource::Media(m.id), 0.0, 2.0);
                a.transform.rotation = crate::keyframe::Anim::new(6.0);
                a.effects.push(fx(EffectKind::Exposure, &[0.4, 0.0, 1.0]));
                let mut b = Clip::new(v, "b", ClipSource::Gradient { a: [0.9, 0.2, 0.1, 1.0], b: [0.1, 0.4, 0.9, 1.0], angle: 30.0, radial: false }, 2.0, 2.0);
                b.transform.scale = crate::keyframe::Anim::new(80.0);
                b.effects.push(fx(EffectKind::GaussianBlur, &[2.0]));
                b.transition_in = Some(tr.clone());
                p.clips.push(a);
                p.clips.push(b);
                p.tracks.iter_mut().find(|t| t.id == v).unwrap().effects.push(fx(EffectKind::Vignette, &[40.0, 50.0, 50.0]));
                check(&p, 1.5 + prog, format!("{kind} cross at {prog}"), &mut failures);
                // fade in / out of a lone clip
                let mut p = base();
                let v = p.video_tracks().next().unwrap().id;
                let mut c = Clip::new(v, "c", ClipSource::Media(m.id), 0.0, 3.0);
                c.transition_in = Some(tr.clone());
                c.transition_out = Some(tr.clone());
                p.clips.push(c);
                check(&p, prog, format!("{kind} in at {prog}"), &mut failures);
                check(&p, 2.0 + prog, format!("{kind} out at {prog}"), &mut failures);
            }
        }
        // motion blur on a moving, rotating clip
        let mut p = base();
        let v = p.video_tracks().next().unwrap().id;
        let mut c = Clip::new(v, "c", ClipSource::Media(m.id), 0.0, 3.0);
        c.transform.x = crate::keyframe::Anim::new(0.0);
        c.transform.x.set_key(0.0, -200.0);
        c.transform.x.set_key(3.0, 200.0);
        c.transform.scale = crate::keyframe::Anim::new(60.0);
        c.motion_blur = Some(crate::model::MotionBlur { samples: 6, shutter: 180.0 });
        p.clips.push(c);
        check(&p, 1.3, "motion blur".into(), &mut failures);
        let _ = std::fs::remove_dir_all(&dir);
        eprintln!("{n} transitions on the GPU");
        assert!(n >= 40);
        assert!(failures.is_empty(), "GPU transitions differ: {failures:?}");
    }

    /// Adjustment layers, track mattes (every mode, also over a transition)
    /// and burned-in subtitles on the GPU: the same frames as the CPU.
    #[test]
    fn gpu_adjustments_mattes_and_subtitles_match_the_cpu() {
        use crate::transitions::{Transition, TransitionKind};
        let Some((adapter, device, queue)) = device() else { return };
        let Some(mut gpu) = Compositor::new(&adapter, &device, &queue) else { return };
        let (w, h) = (320usize, 180usize);
        let scene = |matte: MatteMode, adjust: bool, subs: bool| {
            let mut p = Project::default();
            p.settings.width = w as u32;
            p.settings.height = h as u32;
            p.settings.background = [0.1, 0.12, 0.2, 1.0];
            while p.video_tracks().count() < 4 {
                p.add_track(TrackKind::Video);
            }
            let v: Vec<Id> = p.video_tracks().map(|t| t.id).collect();
            p.clips.push(Clip::new(v[0], "bg", ClipSource::Gradient { a: [0.2, 0.6, 0.3, 1.0], b: [0.9, 0.8, 0.2, 1.0], angle: 90.0, radial: false }, 0.0, 4.0));
            // V2: two clips with a wipe between them, cut by V3
            let mut a = Clip::new(v[1], "a", ClipSource::Gradient { a: [0.9, 0.2, 0.1, 1.0], b: [0.1, 0.4, 0.9, 1.0], angle: 30.0, radial: true }, 0.0, 2.0);
            a.matte = matte;
            let mut b = Clip::new(v[1], "b", ClipSource::Color([0.8, 0.3, 0.9, 1.0]), 2.0, 2.0);
            b.matte = matte;
            b.transition_in = Some(Transition::new(TransitionKind::WipeRight, 1.0));
            p.clips.push(a);
            p.clips.push(b);
            let mut sh = Clip::new(
                v[2],
                "m",
                ClipSource::Shape { kind: ShapeKind::Ellipse, w: 180.0, h: 120.0, fill: [0.7, 0.7, 0.7, 0.8], stroke: [1.0; 4], stroke_width: 6.0, corner: 0.0 },
                0.0,
                4.0,
            );
            sh.fit = FitMode::Original;
            sh.transform.x = crate::keyframe::Anim::new(-30.0);
            p.clips.push(sh);
            p.tracks.iter_mut().find(|t| t.id == v[1]).unwrap().effects.push(fx(EffectKind::Sharpen, &[]));
            if adjust {
                let mut adj = Clip::new(v[3], "adj", ClipSource::Adjustment, 0.0, 4.0);
                adj.effects.push(fx(EffectKind::Exposure, &[0.6, 0.0, 1.0]));
                adj.effects.push(fx(EffectKind::GaussianBlur, &[4.0]));
                adj.transform.opacity = crate::keyframe::Anim::new(70.0);
                p.clips.push(adj);
            }
            if subs {
                let mut st = crate::subtitles::SubtitleTrack { burn_in: true, ..Default::default() };
                st.cues.push(crate::subtitles::Cue { start: 0.0, end: 4.0, text: "Burned-in caption".into() });
                p.subtitles.push(st);
            }
            p
        };
        let mut failures = vec![];
        for (matte, adjust, subs) in [
            (MatteMode::Alpha, false, false),
            (MatteMode::AlphaInverted, true, false),
            (MatteMode::Luma, false, true),
            (MatteMode::LumaInverted, true, true),
            (MatteMode::None, true, false),
        ] {
            let p = scene(matte, adjust, subs);
            for t in [1.0, 2.2] {
                let mut r = Renderer::new();
                let plan = r.plan(&p, t, w, h).expect("plannable");
                let has = |f: &dyn Fn(&crate::render::Group) -> bool| plan.layers.iter().any(|l| l.group.as_deref().is_some_and(f));
                assert_eq!(has(&|g| matches!(g, crate::render::Group::Matte { .. })), matte != MatteMode::None, "{matte:?}: matte not on the GPU");
                assert_eq!(has(&|g| matches!(g, crate::render::Group::Adjust { .. })), adjust, "adjustment layer not on the GPU");
                let frame = gpu.draw(&plan).expect("drawn");
                let got = gpu.read_back(&frame);
                let cpu = Renderer::new().render(&p, t, w, h);
                let (worst, off, avg) = compare(&cpu, &got);
                let what = format!("matte {matte:?} adjust {adjust} subtitles {subs} at {t}");
                eprintln!("{what}: worst {worst}/255, {off} values off by more than 2, mean diff {avg:.3}");
                if avg > 0.6 || off > w * h * 4 / 100 {
                    failures.push(what);
                }
            }
        }
        // the caption frame is drawn once and reused
        let p = scene(MatteMode::None, false, true);
        let mut r = Renderer::new();
        let a = r.plan(&p, 1.0, w, h).unwrap();
        let b = r.plan(&p, 1.5, w, h).unwrap();
        let (la, lb) = (a.layers.last().unwrap(), b.layers.last().unwrap());
        assert!(matches!((&la.src, &lb.src), (crate::render::LayerSrc::Img(x), crate::render::LayerSrc::Img(y)) if Arc::ptr_eq(x, y)));
        assert!(failures.is_empty(), "differ: {failures:?}");
    }

    /// Video frames converted from YUV on the GPU against the CPU conversion.
    /// Face blur and background removal on video frames: on the GPU
    /// (converted from YUV, retouched by the compositor) as on the CPU.
    #[test]
    fn gpu_face_blur_and_cutout_match_the_cpu() {
        let Some((adapter, device, queue)) = device() else { return };
        let Some(mut gpu) = Compositor::new(&adapter, &device, &queue) else { return };
        let dir = std::env::temp_dir().join(format!("gpu-retouch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("v.mkv");
        let ok = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=25:duration=2", "-pix_fmt", "yuv444p", "-c:v", "libx264", "-qp", "0"])
            .arg(&file)
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            eprintln!("ffmpeg could not make the clip: skipped");
            return;
        }
        // a made-up matte: an ellipse with a soft ring
        let (mw, mh) = (768, 432);
        let mut m = crate::cutout::Matte::empty(mw, mh);
        for (i, a) in m.a.iter_mut().enumerate() {
            let (x, y) = ((i % mw) as f32 / mw as f32 - 0.45, (i / mw) as f32 / mh as f32 - 0.5);
            *a = if x * x + y * y * 1.4 < 0.06 { 255 } else if x * x + y * y < 0.08 { 120 } else { 0 };
        }
        let key = 0x5eed_0000_0000_0001;
        crate::cutout::insert_for_test(key, crate::cutout::MatteSeq { t0: 0.0, fps: 25.0, frames: vec![m; 50] });
        let person = |id: u32, r0: [f32; 4], r1: [f32; 4]| crate::faces::Person {
            id,
            name: String::new(),
            samples: vec![crate::faces::FaceSample { t: 0.0, r: r0 }, crate::faces::FaceSample { t: 2.0, r: r1 }],
            best: crate::faces::FaceSample { t: 0.0, r: r0 },
        };
        let people = vec![person(1, [0.1, 0.1, 0.15, 0.25], [0.3, 0.2, 0.15, 0.25]), person(2, [0.2, 0.15, 0.12, 0.2], [0.8, 0.7, 0.2, 0.3])];
        let mut failures = vec![];
        for style in crate::faces::BlurStyle::ALL {
            for bg in [crate::cutout::Background::Transparent, crate::cutout::Background::Blur, crate::cutout::Background::Greyscale] {
                for (faces_on, cut_on) in [(true, false), (false, true), (true, true)] {
                    let mut p = Project::default();
                    p.settings.width = 640;
                    p.settings.height = 360;
                    p.settings.background = [0.1, 0.5, 0.2, 1.0];
                    let mf = crate::media::probe(&file).expect("probed");
                    let mid = mf.id;
                    p.media.push(mf);
                    let v = p.video_tracks().next().unwrap().id;
                    let mut c = Clip::new(v, "v", ClipSource::Media(mid), 0.0, 2.0);
                    c.transform.rotation = crate::keyframe::Anim::new(3.0);
                    if faces_on {
                        c.face_blur = Some(crate::faces::FaceBlur { mode: crate::faces::FaceMode::AllExcept, style, strength: 60.0, feather: 40.0, color: [0.9, 0.2, 0.1, 1.0], step: 1.0, people: people.clone(), ..Default::default() });
                    }
                    if cut_on {
                        c.cutout = Some(crate::cutout::Cutout { key, background: bg, choke: 20.0, ..Default::default() });
                    }
                    p.clips.push(c);
                    let mut r = Renderer::new();
                    r.yuv_sources = true;
                    let t = 0.84;
                    let plan = r.plan(&p, t, 640, 360).expect("plannable");
                    assert!(plan.layers.iter().any(|l| matches!(l.src, crate::render::LayerSrc::Retouched(..))), "not retouched on the GPU");
                    let before = gpu.retouched;
                    let frame = gpu.draw(&plan).expect("drawn");
                    assert_eq!(gpu.retouched, before + 1);
                    let got = gpu.read_back(&frame);
                    let mut cpu_r = Renderer::new();
                    let cpu = cpu_r.render(&p, t, 640, 360);
                    let (worst, bad, mean) = compare(&cpu, &got);
                    let name = format!("{style:?} faces {faces_on} / {bg:?} cutout {cut_on}");
                    eprintln!("{name}: worst {worst}, mean {mean:.3}, {bad} pixels off by more than 3");
                    if mean > 0.6 || bad > 640 * 360 / 200 {
                        failures.push(name);
                    }
                }
            }
        }
        // speed at 1080p: the whole frame on the GPU against the CPU renderer
        let big = dir.join("big.mkv");
        let ok = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=1920x1080:rate=25:duration=1", "-pix_fmt", "yuv420p", "-c:v", "libx264", "-qp", "0"])
            .arg(&big)
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            let mut p = Project::default();
            p.settings.width = 1920;
            p.settings.height = 1080;
            let mf = crate::media::probe(&big).expect("probed");
            let mid = mf.id;
            p.media.push(mf);
            let v = p.video_tracks().next().unwrap().id;
            let mut c = Clip::new(v, "v", ClipSource::Media(mid), 0.0, 1.0);
            c.face_blur = Some(crate::faces::FaceBlur { mode: crate::faces::FaceMode::AllExcept, step: 1.0, people: people.clone(), ..Default::default() });
            c.cutout = Some(crate::cutout::Cutout { key, background: crate::cutout::Background::Blur, ..Default::default() });
            p.clips.push(c);
            let (mut r, mut cpu_r) = (Renderer::new(), Renderer::new());
            r.yuv_sources = true;
            let mut out = Vec::new();
            for i in 0..6 {
                let t = 0.1 + i as f64 * 0.12;
                let t0 = std::time::Instant::now();
                let plan = r.plan(&p, t, 1920, 1080).expect("plannable");
                let f = gpu.draw(&plan).expect("drawn");
                gpu.read_back_into(&f, &mut out);
                let g = t0.elapsed().as_secs_f64() * 1000.0;
                let t0 = std::time::Instant::now();
                let _ = cpu_r.render(&p, t, 1920, 1080);
                let c = t0.elapsed().as_secs_f64() * 1000.0;
                eprintln!("1080p frame with face blur + background removal: GPU {g:.1} ms, CPU {c:.1} ms");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// Colours, gradients, shapes, particles and titles drawn by the GPU
    /// itself (GPU mode) look as the CPU draws them.
    #[test]
    fn gpu_drawn_sources_match_the_cpu() {
        use crate::model::{BoxShape, TextAnimation, TitleData};
        let Some((adapter, device, queue)) = device() else { return };
        let Some(mut gpu) = Compositor::new(&adapter, &device, &queue) else { return };
        let mut failures = vec![];
        let mut cases: Vec<(String, ClipSource, f64)> = vec![
            ("colour".into(), ClipSource::Color([0.2, 0.6, 0.9, 0.7]), 0.5),
            ("gradient".into(), ClipSource::Gradient { a: [0.9, 0.2, 0.1, 1.0], b: [0.1, 0.4, 0.9, 0.5], angle: 30.0, radial: false }, 0.5),
            ("radial gradient".into(), ClipSource::Gradient { a: [0.9, 0.9, 0.1, 1.0], b: [0.1, 0.0, 0.3, 1.0], angle: 0.0, radial: true }, 0.5),
            ("ellipse".into(), ClipSource::Shape { kind: ShapeKind::Ellipse, w: 160.0, h: 90.0, fill: [0.2, 0.8, 0.4, 0.8], stroke: [1.0, 1.0, 1.0, 1.0], stroke_width: 4.0, corner: 0.0 }, 0.5),
            ("rounded box".into(), ClipSource::Shape { kind: ShapeKind::Rectangle, w: 201.0, h: 77.0, fill: [0.9, 0.3, 0.4, 1.0], stroke: [0.0, 0.0, 0.0, 0.6], stroke_width: 7.0, corner: 18.0 }, 0.5),
        ];
        for (name, ps) in crate::particles::presets() {
            for t in [0.3, 1.7, 4.1] {
                cases.push((format!("particles {name} at {t}"), ClipSource::Particles(ps.clone()), t));
            }
        }
        // particles on a path: born along it, flowing along it (streaks show
        // the direction), and from an emitter travelling it
        for (use_, shape, preset) in [
            (crate::particles::PathUse::EmitAlong, crate::particles::ParticleShape::Glow, crate::paths::PathPreset::Wave),
            (crate::particles::PathUse::Flow, crate::particles::ParticleShape::Spark, crate::paths::PathPreset::Spiral),
            (crate::particles::PathUse::Flow, crate::particles::ParticleShape::Circle, crate::paths::PathPreset::Heart),
            (crate::particles::PathUse::MoveEmitter, crate::particles::ParticleShape::Star, crate::paths::PathPreset::Infinity),
        ] {
            let ps = crate::particles::ParticleSystem {
                path: Some(crate::paths::PathSpec { rotation: 10.0, scale: 90.0, ..preset.spec() }),
                path_use: use_,
                shape,
                path_width: 20.0,
                turbulence: 15.0,
                rate: 120.0,
                ..Default::default()
            };
            for t in [0.6, 2.3] {
                cases.push((format!("particles {use_:?} {preset:?} at {t}"), ClipSource::Particles(ps.clone()), t));
            }
        }
        {
            let mut mg = crate::motion::MotionGraphic { duration: 4.0, ..Default::default() };
            mg.layers[0].shape = crate::motion::MgShape::Rect { w: 60.0, h: 30.0, radius: 6.0 };
            mg.layers[0].path = Some(crate::paths::MotionPath { path: crate::paths::PathPreset::Circle.spec(), orient: true, ..Default::default() });
            mg.layers[0].repeater = Some(crate::motion::Repeater { count: 5, dx: 0.0, dy: 0.0, delay: 0.15, ..Default::default() });
            for t in [0.5, 1.9] {
                cases.push((format!("motion layer on a path at {t}"), ClipSource::MotionGraphic(mg.clone()), t));
            }
        }
        let base = TitleData { text: "Motion\nTitles 123".into(), size: 46.0, ..Default::default() };
        let mut titles: Vec<(String, TitleData)> = vec![("plain".into(), base.clone())];
        titles.push(("bold outline shadow glow".into(), TitleData { bold: true, outline_width: 3.0, shadow: true, shadow_blur: 6.0, shadow_offset: 4.0, glow: 8.0, ..base.clone() }));
        titles.push(("gradient italic".into(), TitleData { gradient: Some([0.2, 0.3, 1.0, 1.0]), gradient_angle: 60.0, italic: true, opacity: 70.0, ..base.clone() }));
        for shape in BoxShape::ALL.into_iter().filter(|b| *b != BoxShape::Custom) {
            titles.push((format!("box {shape:?}"), TitleData { box_shape: shape, box_color: [0.1, 0.2, 0.5, 0.8], box_border: 3.0, box_border_color: [1.0, 0.8, 0.1, 1.0], box_padding: 14.0, box_radius: 8.0, ..base.clone() }));
        }
        for anim in [TextAnimation::Blur, TextAnimation::Typewriter, TextAnimation::Wave, TextAnimation::Pop] {
            titles.push((format!("animation {anim:?}"), TitleData { animation: anim, ..base.clone() }));
        }
        for (name, td) in titles {
            cases.push((format!("title {name}"), ClipSource::Title(td), 0.2));
        }
        for (name, mg) in crate::motion::presets() {
            for t in [0.15, 0.6, 1.4, 2.7] {
                cases.push((format!("motion {name} at {t}"), ClipSource::MotionGraphic(mg.clone()), t));
            }
        }
        for (name, src, t) in cases {
            let mut p = Project::default();
            p.settings.width = 640;
            p.settings.height = 360;
            p.settings.background = [0.05, 0.1, 0.2, 1.0];
            let v = p.video_tracks().next().unwrap().id;
            let mut c = Clip::new(v, "c", src, 0.0, 6.0);
            if matches!(c.source, ClipSource::Shape { .. }) {
                c.fit = FitMode::Original;
                c.transform.rotation = crate::keyframe::Anim::new(12.0);
            }
            p.clips.push(c);
            let mut r = Renderer::new();
            r.yuv_sources = true;
            let plan = r.plan(&p, t, 640, 360).expect("plannable");
            assert!(plan.layers.iter().any(|l| matches!(l.src, crate::render::LayerSrc::Gen(_))), "{name}: not drawn on the GPU");
            let before = gpu.generated;
            let frame = gpu.draw(&plan).expect("drawn");
            assert_eq!(gpu.generated, before + 1, "{name}");
            let got = gpu.read_back(&frame);
            let cpu = Renderer::new().render(&p, t, 640, 360);
            let (worst, bad, mean) = compare(&cpu, &got);
            eprintln!("{name}: worst {worst}, mean {mean:.3}, {bad} values off by more than 2");
            if mean > 0.3 || bad > 640 * 360 * 4 / 500 {
                failures.push(name);
            }
        }
        // speed: a busy particle system at 1080p
        let mut ps = crate::particles::presets().into_iter().find(|(n, _)| n.contains("ire")).map(|x| x.1).unwrap_or_default();
        ps.max_particles = 4000;
        ps.rate = 1500.0;
        let mut p = Project::default();
        let v = p.video_tracks().next().unwrap().id;
        p.clips.push(Clip::new(v, "p", ClipSource::Particles(ps), 0.0, 10.0));
        let (mut r, mut cr) = (Renderer::new(), Renderer::new());
        r.yuv_sources = true;
        let mut out = Vec::new();
        for i in 0..4 {
            let t = 2.0 + i as f64 * 0.04;
            let t0 = std::time::Instant::now();
            let plan = r.plan(&p, t, 1920, 1080).unwrap();
            let f = gpu.draw(&plan).unwrap();
            gpu.read_back_into(&f, &mut out);
            let g = t0.elapsed().as_secs_f64() * 1000.0;
            let t0 = std::time::Instant::now();
            let _ = cr.render(&p, t, 1920, 1080);
            eprintln!("1080p, 1500 particles/s: GPU {g:.1} ms, CPU {:.1} ms", t0.elapsed().as_secs_f64() * 1000.0);
        }
        // speed: a busy motion graphic (shapes and repeaters) at 1080p
        for name in ["Shape Burst", "Hexagon Row"] {
            let (_, mg) = crate::motion::presets().into_iter().find(|(n, _)| *n == name).unwrap();
            let mut p = Project::default();
            let v = p.video_tracks().next().unwrap().id;
            p.clips.push(Clip::new(v, "m", ClipSource::MotionGraphic(mg), 0.0, 10.0));
            let (mut r, mut cr) = (Renderer::new(), Renderer::new());
            r.yuv_sources = true;
            for i in 0..3 {
                let t = 0.8 + i as f64 * 0.04;
                let t0 = std::time::Instant::now();
                let plan = r.plan(&p, t, 1920, 1080).unwrap();
                let f = gpu.draw(&plan).unwrap();
                gpu.read_back_into(&f, &mut out);
                let g = t0.elapsed().as_secs_f64() * 1000.0;
                let t0 = std::time::Instant::now();
                let _ = cr.render(&p, t, 1920, 1080);
                eprintln!("1080p motion {name}: GPU {g:.1} ms, CPU {:.1} ms", t0.elapsed().as_secs_f64() * 1000.0);
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn gpu_yuv_frames_match_the_cpu() {
        let Some((adapter, device, queue)) = device() else { return };
        let Some(mut gpu) = Compositor::new(&adapter, &device, &queue) else { return };
        let dir = std::env::temp_dir().join(format!("gpu-yuv-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut failures = vec![];
        for (name, args) in [
            ("yuv420p", &["-pix_fmt", "yuv420p", "-c:v", "libx264", "-qp", "0"][..]),
            ("yuv444p", &["-pix_fmt", "yuv444p", "-c:v", "libx264", "-qp", "0"][..]),
            ("yuv422p10", &["-pix_fmt", "yuv422p10le", "-c:v", "libx264", "-qp", "0"][..]),
            ("nv12 full range", &["-pix_fmt", "nv12", "-color_range", "pc", "-c:v", "rawvideo"][..]),
        ] {
            let file = dir.join(format!("{}.mkv", name.replace(' ', "_")));
            let ok = std::process::Command::new("ffmpeg")
                .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=322x182:rate=25:duration=1"])
                .args(args)
                .arg(&file)
                .status()
                .is_ok_and(|s| s.success());
            if !ok {
                eprintln!("{name}: ffmpeg could not make the clip: skipped");
                continue;
            }
            let mut p = Project::default();
            p.settings.width = 320;
            p.settings.height = 180;
            let m = crate::media::probe(&file).expect("probed");
            let mid = m.id;
            p.media.push(m);
            let v = p.video_tracks().next().unwrap().id;
            let mut c = Clip::new(v, "v", ClipSource::Media(mid), 0.0, 1.0);
            c.transform.rotation = crate::keyframe::Anim::new(4.0);
            c.effects.push(Effect::new(EffectKind::GaussianBlur));
            p.clips.push(c);
            let mut r = Renderer::new();
            r.yuv_sources = true;
            let plan = r.plan(&p, 0.5, 320, 180).expect("plannable");
            assert!(plan.layers.iter().any(|l| matches!(l.src, crate::render::LayerSrc::Yuv(_))), "{name}: not drawn from YUV");
            let before = gpu.yuv_frames;
            let frame = gpu.draw(&plan).expect("drawn");
            assert_eq!(gpu.yuv_frames, before + 1);
            let got = gpu.read_back(&frame);
            let cpu = Renderer::new().render(&p, 0.5, 320, 180);
            let (worst, off, avg) = compare(&cpu, &got);
            eprintln!("{name}: worst {worst}/255, {off} values off by more than 2, mean diff {avg:.3}");
            if avg > 0.6 || off > 320 * 180 * 4 / 100 {
                failures.push(name);
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(failures.is_empty(), "YUV frames differ: {failures:?}");
    }

    /// Playback cost per frame on a real project (`MS_BENCH_PROJECT=…`):
    /// the CPU renderer against plan + GPU compositing (waiting for the GPU).
    #[test]
    #[ignore]
    fn playback_costs() {
        let Some(path) = std::env::var_os("MS_BENCH_PROJECT") else { return };
        let Some((adapter, device, queue)) = device() else { return };
        let mut gpu = Compositor::new(&adapter, &device, &queue).unwrap();
        let work = Project::load(std::path::Path::new(&path)).unwrap();
        // the same media as a grading timeline: the video with colour effects,
        // a rotated picture-in-picture of it and a title
        let mut grade = work.clone();
        let v: Vec<Id> = grade.video_tracks().map(|t| t.id).collect();
        let mut base = grade.clips.iter().find(|c| matches!(c.source, ClipSource::Media(id) if grade.media(id).is_some_and(|m| m.has_video))).cloned().unwrap();
        base.effects = vec![
            fx(EffectKind::Exposure, &[0.3, 0.01, 1.1]),
            fx(EffectKind::LiftGammaGain, &[0.03, 1.05, 0.97]),
            fx(EffectKind::HueSaturation, &[5.0, 15.0, 0.0]),
            fx(EffectKind::Temperature, &[15.0, -5.0]),
            fx(EffectKind::Levels, &[8.0, 245.0, 1.05, 0.0, 255.0]),
            fx(EffectKind::ColorWheels, &[0.02, 0.0, -0.02, 0.0, 0.05, 0.0, -0.05, 0.0, 0.1, 0.0, 0.0, 0.05, 0.01, 0.0, -0.01, 1.2, 0.435, 0.9]),
        ];
        base.track = v[0];
        base.start = 0.0;
        let mut pip = base.clone();
        pip.id = new_id();
        pip.track = v[1];
        pip.transform.scale = crate::keyframe::Anim::new(40.0);
        pip.transform.rotation = crate::keyframe::Anim::new(-8.0);
        pip.transform.x = crate::keyframe::Anim::new(500.0);
        pip.effects = vec![fx(EffectKind::BlackWhite, &[100.0]), fx(EffectKind::BrightnessContrast, &[5.0, 20.0])];
        let td = TitleData { animation: TextAnimation::None, ..Default::default() };
        let title = Clip::new(v[2], "t", ClipSource::Title(td), 0.0, base.duration);
        grade.clips = vec![base, pip, title];
        grade.tracks.iter_mut().for_each(|t| t.effects.clear());
        for (name, p) in [("work project", work), ("grading timeline", grade)] {
        for (label, div) in [("full", 1), ("half", 2)] {
            let (w, h) = ((p.settings.width / div) as usize, (p.settings.height / div) as usize);
            let frames: Vec<f64> = (0..90).map(|i| i as f64 * p.duration() / 90.0).collect();
            let mut r = Renderer::new();
            r.pool.use_proxies = true;
            r.render(&p, 0.0, w, h);
            let t0 = std::time::Instant::now();
            for t in &frames {
                r.render(&p, *t, w, h);
            }
            let cpu = t0.elapsed().as_secs_f64() * 1000.0 / frames.len() as f64;
            let mut r = Renderer::new();
            r.pool.use_proxies = true;
            r.yuv_sources = true;
            let mut planned = 0;
            let t0 = std::time::Instant::now();
            for t in &frames {
                if let Some(plan) = r.plan(&p, *t, w, h) {
                    planned += 1;
                    gpu.draw(&plan);
                } else {
                    r.render(&p, *t, w, h);
                }
                let _ = device.poll(wgpu::PollType::wait_indefinitely());
            }
            let g = t0.elapsed().as_secs_f64() * 1000.0 / frames.len() as f64;
            eprintln!("{name}, {label} {w}x{h}: CPU {cpu:.1} ms/frame, GPU {g:.1} ms/frame ({planned}/{} frames on the GPU; {} uploads, {} reused)", frames.len(), gpu.uploads, gpu.reused);
        }
        }
    }
}
