//! Optical flow on the graphics card: in-between frames for smooth slow
//! motion and motion-compensated noise reduction, the same steps as
//! `crate::flow` (pyramidal Lucas–Kanade on a 360-pixel-wide luma, warping
//! at full size), as compute shaders (`flow.wgsl`).
//!
//! Each frame size (and noise-reduction setting) gets a program recorded
//! once: buffers, bind groups and dispatches. A frame then costs an upload of
//! its source frames, one submission and a read-back. Used by the renderer
//! when it composites on the GPU; `None` means no device, and the CPU runs.

use super::nn;
use crate::flow::{Denoise, FLOW_W};
use crate::img::Img;
use eframe::egui_wgpu::wgpu;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

pub(super) struct Kernels {
    layout: wgpu::BindGroupLayout,
    pub(super) pipes: HashMap<&'static str, wgpu::ComputePipeline>,
}

const KERNELS: [&str; 39] = [
    "gray", "luma_img", "half", "upflow", "grad", "gt", "solve", "box_h", "box_v", "interp", "warp", "accumulate", "average", "edge_mix",
    // face blur and background removal (retouch.rs)
    "matte_up", "guide_prep", "guide_ab", "guide_out", "choke", "cut_apply", "take_patch", "cells", "face_put",
    // pictures drawn on the GPU (draw.rs)
    "gen_fill", "gen_gradient", "gen_shape", "part_sim", "part_scan", "particles",
    // titles (draw_title.rs)
    "t_place", "t_place4", "t_dilate", "t_box", "t_tint", "t_mul", "t_over", "t_fill",
    // point tracking (track.rs)
    "ncc",
    // motion graphics (draw_motion.rs)
    "mg",
];

/// The kernels on the AI device (`nn::gpu`), made once.
pub(super) fn kernels() -> Option<(&'static nn::Gpu, Arc<Kernels>)> {
    static K: OnceLock<Arc<Kernels>> = OnceLock::new();
    let g = nn::gpu()?;
    Some((g, K.get_or_init(|| make_kernels(&g.device)).clone()))
}

/// The kernels compiled for `dev`. (Kept by whoever owns the device: wgpu
/// tells devices apart by an id that devices of other instances can share,
/// so a cache by device could hand out another device's pipelines.)
pub(super) fn make_kernels(dev: &wgpu::Device) -> Arc<Kernels> {
    let entry = |binding, ty| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::COMPUTE, ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None }, count: None };
    let ro = wgpu::BufferBindingType::Storage { read_only: true };
    let layout = dev.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("flow"),
        entries: &[entry(0, wgpu::BufferBindingType::Uniform), entry(1, ro), entry(2, ro), entry(3, ro), entry(4, ro), entry(5, wgpu::BufferBindingType::Storage { read_only: false })],
    });
    let pl = dev.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("flow"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
    let module = dev.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("flow"), source: wgpu::ShaderSource::Wgsl(include_str!("flow.wgsl").into()) });
    let pipes = KERNELS
        .iter()
        .map(|&k| (k, dev.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some(k), layout: Some(&pl), module: &module, entry_point: Some(k), compilation_options: Default::default(), cache: None })))
        .collect();
    Arc::new(Kernels { layout, pipes })
}

/// A compositor's programs (the few last ones) and its device's kernels.
#[derive(Default)]
pub(super) struct Progs {
    kernels: Option<Arc<Kernels>>,
    list: Vec<(String, Arc<Prog>)>,
}

pub(super) const NO: usize = usize::MAX;

/// Records buffers (in floats) and dispatches.
#[derive(Default)]
pub(super) struct Builder {
    sizes: Vec<usize>,
    pub(super) steps: Vec<(&'static str, [u32; 32], [usize; 5], usize)>,
}

impl Builder {
    pub(super) fn buf(&mut self, floats: usize) -> usize {
        self.sizes.push(floats.max(4));
        self.sizes.len() - 1
    }

    /// `pipe` reading `ins` (A, B, W, X) into `out`, one thread per item.
    pub(super) fn step(&mut self, pipe: &'static str, p: &[u32], ins: [usize; 4], out: usize, threads: usize) -> usize {
        let mut pp = [0u32; 32];
        pp[..p.len()].copy_from_slice(p);
        pp[19] = threads as u32;
        self.steps.push((pipe, pp, [ins[0], ins[1], ins[2], ins[3], out], threads));
        self.steps.len() - 1
    }

    /// Separable box filter of `buf` (w × h × ch) in place, through `tmp`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn boxes(&mut self, buf: usize, tmp: usize, w: usize, h: usize, ch: usize, r: usize, repeat_edges: bool) {
        let p = [w as u32, h as u32, ch as u32, r as u32, repeat_edges as u32];
        self.step("box_h", &p, [buf, NO, NO, NO], tmp, w * h * ch);
        self.step("box_v", &p, [tmp, NO, NO, NO], buf, w * h * ch);
    }

    /// `img::gaussian_blur` of `buf` (w × h × ch) in place.
    pub(super) fn gauss(&mut self, buf: usize, tmp: usize, w: usize, h: usize, ch: usize, sigma: f32) {
        if sigma < 0.5 {
            return;
        }
        let radii = crate::img::boxes_for_gauss(sigma);
        for along_x in [true, false] {
            for &r in radii.iter().filter(|&&r| r > 0) {
                let p = [w as u32, h as u32, ch as u32, r as u32, 1];
                let pipe = if along_x { "box_h" } else { "box_v" };
                self.step(pipe, &p, [buf, NO, NO, NO], tmp, w * h * ch);
                // back into `buf`: copy through a 0-radius pass
                self.step(pipe, &[w as u32, h as u32, ch as u32, 0, 1], [tmp, NO, NO, NO], buf, w * h * ch);
            }
        }
    }

    /// The luma pyramid of the RGBA image `img` (w × h).
    fn pyramid(&mut self, img: usize, w: usize, h: usize, levels: &[(usize, usize)]) -> Vec<usize> {
        let mut out = vec![];
        let (fw, fh) = levels[0];
        let g0 = self.buf(fw * fh);
        self.step("gray", &[w as u32, h as u32, fw as u32, fh as u32], [img, NO, NO, NO], g0, fw * fh);
        out.push(g0);
        for l in 1..levels.len() {
            let (pw, ph) = levels[l - 1];
            let (lw, lh) = levels[l];
            let b = self.buf(lw * lh);
            self.step("half", &[pw as u32, ph as u32, lw as u32, lh as u32], [out[l - 1], NO, NO, NO], b, lw * lh);
            out.push(b);
        }
        out
    }

    /// Flow from pyramid `pa` to `pb` into `out` (level-0 size), as `flow::compute`.
    fn flow(&mut self, levels: &[(usize, usize)], pa: &[usize], pb: &[usize], s: &Scratch, out: usize) {
        let top = levels.len() - 1;
        for lvl in (0..=top).rev() {
            let (w, h) = levels[lvl];
            let n = w * h;
            let f = if lvl == 0 { out } else { s.fl[lvl] };
            if lvl == top {
                self.step("upflow", &[w as u32, h as u32, 1, 1, 1], [NO; 4], f, n);
            } else {
                let (cw, ch) = levels[lvl + 1];
                self.step("upflow", &[w as u32, h as u32, cw as u32, ch as u32, 0], [s.fl[lvl + 1], NO, NO, NO], f, n);
            }
            self.step("grad", &[w as u32, h as u32, 0], [pa[lvl], NO, NO, NO], s.g, n);
            self.step("grad", &[w as u32, h as u32, 1], [pa[lvl], NO, NO, NO], s.s, n);
            self.boxes(s.s, s.s2, w, h, 3, 3, false);
            let iters = if lvl == 0 { 3 } else { 4 };
            for _ in 0..iters {
                self.step("gt", &[w as u32, h as u32], [pa[lvl], pb[lvl], f, s.g], s.bt, n);
                self.boxes(s.bt, s.s2, w, h, 2, 3, false);
                self.step("solve", &[], [s.s, s.bt, NO, NO], f, n);
            }
            self.boxes(f, s.s2, w, h, 2, 1, false);
        }
    }
}

/// Work buffers of one flow computation (sized for level 0).
struct Scratch {
    fl: Vec<usize>,
    g: usize,
    s: usize,
    s2: usize,
    bt: usize,
}

impl Scratch {
    fn new(b: &mut Builder, levels: &[(usize, usize)]) -> Self {
        let n0 = levels[0].0 * levels[0].1;
        let fl = levels.iter().map(|(w, h)| b.buf(2 * w * h)).collect();
        Scratch { fl, g: b.buf(2 * n0), s: b.buf(3 * n0), s2: b.buf(3 * n0), bt: b.buf(2 * n0) }
    }
}

/// The pyramid sizes of `flow::compute` for a frame w × h.
fn levels(w: usize, h: usize) -> Vec<(usize, usize)> {
    let (fw, fh) = if w > FLOW_W { (FLOW_W, ((h * FLOW_W) as f32 / w as f32).round().max(1.0) as usize) } else { (w, h) };
    let mut v = vec![(fw, fh)];
    while v.len() < 5 && v.last().unwrap().0 >= 48 && v.last().unwrap().1 >= 32 {
        let (w, h) = *v.last().unwrap();
        v.push(((w / 2).max(1), (h / 2).max(1)));
    }
    v
}

/// A recorded program.
pub(super) struct Prog {
    w: usize,
    h: usize,
    device: wgpu::Device,
    queue: wgpu::Queue,
    kernels: Arc<Kernels>,
    pub(super) steps: Vec<(&'static str, wgpu::BindGroup, (u32, u32))>,
    pub(super) bufs: Vec<wgpu::Buffer>,
    pub(super) params: wgpu::Buffer,
    pub(super) inputs: Vec<usize>,
    pub(super) output: usize,
    /// The step whose parameter 4 is the in-between position.
    t_step: Option<usize>,
    /// For reading results back (made on first use).
    staging: OnceLock<wgpu::Buffer>,
    pub(super) lock: Mutex<()>,
}

pub(super) fn groups(threads: usize) -> (u32, u32) {
    let g = threads.div_ceil(256).max(1);
    let x = g.min(65535);
    (x as u32, g.div_ceil(x) as u32)
}

impl Prog {
    /// On the AI device.
    pub(super) fn build(b: Builder, w: usize, h: usize, inputs: Vec<usize>, output: usize, t_step: Option<usize>) -> Option<Prog> {
        let (g, k) = kernels()?;
        Some(Self::build_on(&g.device, &g.queue, k, b, w, h, inputs, output, t_step))
    }

    /// On the device `dev` (the compositor's, for work inside a frame).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_on(dev: &wgpu::Device, queue: &wgpu::Queue, k: Arc<Kernels>, b: Builder, w: usize, h: usize, inputs: Vec<usize>, output: usize, t_step: Option<usize>) -> Prog {
        let usage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC;
        let bufs: Vec<wgpu::Buffer> = b.sizes.iter().map(|&n| dev.create_buffer(&wgpu::BufferDescriptor { label: Some("flow"), size: (n * 4) as u64, usage, mapped_at_creation: false })).collect();
        let dummy = dev.create_buffer(&wgpu::BufferDescriptor { label: Some("flow dummy"), size: 16, usage, mapped_at_creation: false });
        let params = dev.create_buffer(&wgpu::BufferDescriptor { label: Some("flow params"), size: (b.steps.len().max(1) * 256) as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let mut steps = Vec::with_capacity(b.steps.len());
        for (i, (pipe, p, io, threads)) in b.steps.iter().enumerate() {
            queue.write_buffer(&params, (i * 256) as u64, bytemuck::cast_slice(p));
            let res = |j: usize| if io[j] == NO { dummy.as_entire_binding() } else { bufs[io[j]].as_entire_binding() };
            let bg = dev.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &k.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &params, offset: (i * 256) as u64, size: wgpu::BufferSize::new(128) }) },
                    wgpu::BindGroupEntry { binding: 1, resource: res(0) },
                    wgpu::BindGroupEntry { binding: 2, resource: res(1) },
                    wgpu::BindGroupEntry { binding: 3, resource: res(2) },
                    wgpu::BindGroupEntry { binding: 4, resource: res(3) },
                    wgpu::BindGroupEntry { binding: 5, resource: res(4) },
                ],
            });
            steps.push((*pipe, bg, groups(*threads)));
        }
        Prog { w, h, device: dev.clone(), queue: queue.clone(), kernels: k, steps, bufs, params, inputs, output, t_step, staging: OnceLock::new(), lock: Mutex::new(()) }
    }

    /// New parameters for every step (the same steps recorded with other
    /// numbers: one thread count each at 19). `false` when they don't fit.
    pub(super) fn set_params(&self, ps: &[[u32; 32]]) -> bool {
        if ps.len() != self.steps.len() {
            return false;
        }
        let mut all = vec![0u32; ps.len() * 64];
        for (i, p) in ps.iter().enumerate() {
            all[i * 64..i * 64 + 32].copy_from_slice(p);
        }
        self.queue.write_buffer(&self.params, 0, bytemuck::cast_slice(&all));
        true
    }

    /// The program's dispatches, into `pass` (thread counts from `params`
    /// when given).
    pub(super) fn encode(&self, pass: &mut wgpu::ComputePass<'_>, params: Option<&[[u32; 32]]>) {
        for (i, (pipe, bg, xy)) in self.steps.iter().enumerate() {
            let (x, y) = match params {
                Some(ps) => groups(ps[i][19] as usize),
                None => *xy,
            };
            pass.set_pipeline(&self.kernels.pipes[pipe]);
            pass.set_bind_group(0, bg, &[]);
            pass.dispatch_workgroups(x, y, 1);
        }
    }

    fn run(&self, frames: &[&Img], t: f32) -> Option<Img> {
        let ins: Vec<&[u8]> = frames.iter().map(|f| bytemuck::cast_slice(&f.px)).collect();
        self.run_bytes(&ins, t)
    }

    /// Run with the inputs as raw bytes (f32 data).
    pub(super) fn run_bytes(&self, inputs: &[&[u8]], t: f32) -> Option<Img> {
        self.run_with(inputs, t, None)
    }

    /// Run, with new parameters for every step when `params` is given (the
    /// same steps recorded with other numbers: one thread count each at 19).
    pub(super) fn run_with(&self, inputs: &[&[u8]], t: f32, params: Option<&[[u32; 32]]>) -> Option<Img> {
        self.run_sized(inputs, t, params, (self.w, self.h))
    }

    /// `run_with`, reading back only the first `size` pixels of the output
    /// (a smaller picture in the same buffers).
    pub(super) fn run_sized(&self, inputs: &[&[u8]], t: f32, params: Option<&[[u32; 32]]>, size: (usize, usize)) -> Option<Img> {
        let data = self.run_raw(inputs, t, params, size.0 * size.1 * 4)?;
        let mut out = Img::new(size.0, size.1);
        out.px.copy_from_slice(bytemuck::cast_slice(&data));
        Some(out)
    }

    /// Run and read back the first `floats` values of the output.
    pub(super) fn run_floats(&self, inputs: &[&[u8]], params: Option<&[[u32; 32]]>, floats: usize) -> Option<Vec<f32>> {
        self.run_raw(inputs, 0.0, params, floats).map(|d| d.to_vec())
    }

    fn run_raw(&self, inputs: &[&[u8]], t: f32, params: Option<&[[u32; 32]]>, floats: usize) -> Option<Vec<f32>> {
        if floats > self.w * self.h * 4 {
            return None;
        }
        let _l = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        for (&b, f) in self.inputs.iter().zip(inputs) {
            self.queue.write_buffer(&self.bufs[b], 0, f);
        }
        if let Some(s) = self.t_step {
            self.queue.write_buffer(&self.params, (s * 256 + 16) as u64, bytemuck::bytes_of(&t));
        }
        if let Some(ps) = params
            && !self.set_params(ps)
        {
            return None;
        }
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            self.encode(&mut pass, params);
        }
        let staging = self.staging.get_or_init(|| {
            self.device.create_buffer(&wgpu::BufferDescriptor { label: Some("flow readback"), size: (self.w * self.h * 16) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false })
        });
        let bytes = (floats.max(1) * 4).next_multiple_of(4) as u64;
        enc.copy_buffer_to_buffer(&self.bufs[self.output], 0, staging, 0, bytes);
        let index = self.queue.submit([enc.finish()]);
        staging.slice(..bytes).map_async(wgpu::MapMode::Read, |_| {});
        self.device.poll(wgpu::PollType::Wait { submission_index: Some(index), timeout: None }).ok()?;
        let out = {
            let data = staging.slice(..bytes).get_mapped_range().ok()?;
            bytemuck::cast_slice::<u8, f32>(&data)[..floats].to_vec()
        };
        staging.unmap();
        Some(out)
    }
}

/// A program ready to run inside a compositor frame: this frame's numbers,
/// what to upload, and where the picture goes in (from the layer's source
/// texture) and comes out (back into it).
pub(super) struct Job {
    pub(super) prog: Arc<Prog>,
    pub(super) params: Vec<[u32; 32]>,
    pub(super) input: Option<usize>,
    pub(super) output: usize,
    pub(super) uploads: Vec<(usize, Vec<f32>)>,
}

/// `bd` as a program from `cache` (by `key`), recorded on `dev` when new
/// (`fresh` is then called with it, for one-time uploads), with this run's
/// numbers.
#[allow(clippy::too_many_arguments)]
pub(super) fn job(
    dev: &wgpu::Device,
    queue: &wgpu::Queue,
    progs: &mut Progs,
    key: String,
    bd: Builder,
    (w, h): (usize, usize),
    input: Option<usize>,
    output: usize,
    uploads: Vec<(usize, Vec<f32>)>,
    fresh: impl FnOnce(&Prog),
) -> Job {
    let params: Vec<[u32; 32]> = bd.steps.iter().map(|s| s.1).collect();
    let cache = &mut progs.list;
    let prog = match cache.iter().position(|(k, _)| *k == key) {
        Some(i) => {
            // most recently used last
            let e = cache.remove(i);
            let p = e.1.clone();
            cache.push(e);
            p
        }
        None => {
            let k = progs.kernels.get_or_insert_with(|| make_kernels(dev)).clone();
            let p = Arc::new(Prog::build_on(dev, queue, k, bd, w, h, input.into_iter().collect(), output, None));
            fresh(&p);
            cache.push((key, p.clone()));
            if cache.len() > 8 {
                cache.remove(0);
            }
            p
        }
    };
    Job { prog, params, input, output, uploads }
}

/// Programs by what they were recorded for (the few last ones).
type Programs = Mutex<Vec<(String, Arc<Prog>)>>;

pub(super) fn program(key: String, make: impl FnOnce() -> Option<Prog>) -> Option<Arc<Prog>> {
    static CACHE: OnceLock<Programs> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(p) = cache.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(k, _)| *k == key) {
        return Some(p.1.clone());
    }
    let p = Arc::new(make()?);
    let mut c = cache.lock().unwrap_or_else(|e| e.into_inner());
    c.push((key, p.clone()));
    if c.len() > 6 {
        c.remove(0);
    }
    Some(p)
}

/// `flow::interpolate` on the GPU: the frame at `t` between `a` and `b`.
pub fn interpolate(a: &Img, b: &Img, t: f32) -> Option<Img> {
    if a.w != b.w || a.h != b.h || a.w == 0 || a.h == 0 {
        return None;
    }
    let (w, h) = (a.w, a.h);
    let prog = program(format!("interp {w}x{h}"), || {
        let lv = levels(w, h);
        let mut bd = Builder::default();
        let (ia, ib, out) = (bd.buf(4 * w * h), bd.buf(4 * w * h), bd.buf(4 * w * h));
        let pa = bd.pyramid(ia, w, h, &lv);
        let pb = bd.pyramid(ib, w, h, &lv);
        let n0 = lv[0].0 * lv[0].1;
        let (fab, fba) = (bd.buf(2 * n0), bd.buf(2 * n0));
        let s = Scratch::new(&mut bd, &lv);
        bd.flow(&lv, &pa, &pb, &s, fab);
        bd.flow(&lv, &pb, &pa, &s, fba);
        let ts = bd.step("interp", &[w as u32, h as u32, lv[0].0 as u32, lv[0].1 as u32, 0], [ia, ib, fab, fba], out, w * h);
        Prog::build(bd, w, h, vec![ia, ib], out, Some(ts))
    })?;
    prog.run(&[a, b], t)
}

/// `flow::denoise` on the GPU.
pub fn denoise(center: &Img, frames: &[&Img], d: &Denoise) -> Option<Img> {
    let (w, h) = (center.w, center.h);
    if w == 0 || h == 0 {
        return None;
    }
    let strength = (d.temporal / 100.0).clamp(0.0, 1.0);
    let frames: Vec<&Img> = if strength > 0.0 { frames.iter().copied().filter(|f| f.w == w && f.h == h).collect() } else { vec![] };
    let nf = frames.len();
    let key = format!("denoise {w}x{h} {nf} {:?} {} {} {} {}", d.motion_comp, d.temporal, d.spatial, d.detail, d.radius);
    let prog = program(key, || {
        let n = w * h;
        let lv = levels(w, h);
        let mut bd = Builder::default();
        let c = bd.buf(4 * n);
        let ins: Vec<usize> = (0..nf).map(|_| bd.buf(4 * n)).collect();
        let out = bd.buf(4 * n);
        let acc = bd.buf(5 * n);
        bd.step("accumulate", &[1], [c, NO, NO, NO], acc, n);
        if nf > 0 {
            let sigma = 0.015 + strength * 0.09;
            let tmp1 = bd.buf(n);
            // neighbours lined up with the centre
            let aligned: Vec<usize> = if d.motion_comp {
                let pc = bd.pyramid(c, w, h, &lv);
                let s = Scratch::new(&mut bd, &lv);
                let fl = bd.buf(2 * lv[0].0 * lv[0].1);
                ins.iter()
                    .map(|&f| {
                        let pf = bd.pyramid(f, w, h, &lv);
                        bd.flow(&lv, &pc, &pf, &s, fl);
                        let o = bd.buf(4 * n);
                        bd.step("warp", &[w as u32, h as u32, lv[0].0 as u32, lv[0].1 as u32], [f, NO, fl, NO], o, n);
                        o
                    })
                    .collect()
            } else {
                ins.clone()
            };
            let lc = bd.buf(n);
            bd.step("luma_img", &[], [c, NO, NO, NO], lc, n);
            bd.gauss(lc, tmp1, w, h, 1, 1.0);
            let ln = bd.buf(n);
            for &f in &aligned {
                bd.step("luma_img", &[], [f, NO, NO, NO], ln, n);
                bd.gauss(ln, tmp1, w, h, 1, 1.0);
                bd.step("accumulate", &[0, strength.to_bits(), sigma.to_bits()], [f, ln, lc, NO], acc, n);
            }
        }
        bd.step("average", &[], [acc, NO, NO, NO], out, n);
        let sp = (d.spatial / 100.0).clamp(0.0, 1.0);
        if sp > 0.0 {
            let (bl, tmp4) = (bd.buf(4 * n), bd.buf(4 * n));
            // blur a copy of the result
            bd.step("box_h", &[w as u32, h as u32, 4, 0, 1], [out, NO, NO, NO], bl, 4 * n);
            let sigma = 0.8 + sp * 2.2;
            bd.gauss(bl, tmp4, w, h, 4, sigma);
            let tol = 0.015 + (1.0 - d.detail / 100.0) * 0.08;
            bd.step("edge_mix", &[sp.to_bits(), tol.to_bits()], [NO, bl, NO, NO], out, n);
        }
        let mut inputs = vec![c];
        inputs.extend(&ins);
        Prog::build(bd, w, h, inputs, out, None)
    })?;
    let mut all = vec![center];
    all.extend(frames);
    prog.run(&all, 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texture(w: usize, h: usize, dx: f32, dy: f32) -> Img {
        let mut img = Img::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let (u, v) = (x as f32 - dx, y as f32 - dy);
                let c = 0.5 + 0.2 * (u * 0.13).sin() * (v * 0.09).cos() + 0.15 * ((u * 0.031 + v * 0.047).sin()) + 0.1 * (((u * 0.5).floor() + (v * 0.5).floor()) % 3.0 - 1.0) * 0.3;
                img.px[y * w + x] = [c, c * 0.8 + 0.1, 1.0 - c * 0.7, 1.0];
            }
        }
        img
    }

    fn diff(a: &Img, b: &Img) -> (f32, f32) {
        let mut worst = 0f32;
        let mut sum = 0f32;
        for (p, q) in a.px.iter().zip(&b.px) {
            for c in 0..4 {
                let d = (p[c] - q[c]).abs();
                worst = worst.max(d);
                sum += d;
            }
        }
        (worst * 255.0, sum * 255.0 / (a.px.len() * 4) as f32)
    }

    /// In-between frames and noise reduction match the CPU.
    #[test]
    fn gpu_flow_matches_the_cpu() {
        if kernels().is_none() {
            return;
        }
        for (w, h) in [(640, 360), (300, 200)] {
            let a = texture(w, h, 0.0, 0.0);
            let b = texture(w, h, 7.0, -4.0);
            for t in [0.25, 0.5, 0.8] {
                let cpu = crate::flow::interpolate(&a, &b, t);
                let t0 = std::time::Instant::now();
                let gpu = interpolate(&a, &b, t).expect("on the GPU");
                let el = t0.elapsed();
                let (worst, mean) = diff(&cpu, &gpu);
                eprintln!("interpolate {w}x{h} at {t}: worst {worst:.2}/255, mean {mean:.3} ({el:?})");
                assert!(mean < 0.5 && worst < 40.0);
            }
            let mut noisy = vec![];
            let mut seed = 1u32;
            for k in 0..5 {
                let mut f = texture(w, h, k as f32 * 1.5, 0.0);
                for p in &mut f.px {
                    for c in 0..3 {
                        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                        p[c] += ((seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 0.1;
                    }
                }
                noisy.push(f);
            }
            for d in [Denoise { motion_comp: true, ..Default::default() }, Denoise { motion_comp: false, spatial: 60.0, radius: 1, ..Default::default() }, Denoise { temporal: 0.0, spatial: 80.0, detail: 20.0, ..Default::default() }] {
                let refs: Vec<&Img> = [&noisy[1], &noisy[3], &noisy[0], &noisy[4]].into_iter().take(d.radius as usize * 2).collect();
                let cpu = crate::flow::denoise(&noisy[2], &refs, &d);
                let t0 = std::time::Instant::now();
                let gpu = denoise(&noisy[2], &refs, &d).expect("on the GPU");
                let el = t0.elapsed();
                let (worst, mean) = diff(&cpu, &gpu);
                eprintln!("denoise {w}x{h} {d:?}: worst {worst:.2}/255, mean {mean:.3} ({el:?})");
                assert!(mean < 0.5 && worst < 40.0);
            }
        }
        // timing at 1080p
        let (a, b) = (texture(1920, 1080, 0.0, 0.0), texture(1920, 1080, 5.0, 3.0));
        interpolate(&a, &b, 0.5);
        let t0 = std::time::Instant::now();
        interpolate(&a, &b, 0.5);
        let g = t0.elapsed();
        let t0 = std::time::Instant::now();
        crate::flow::interpolate(&a, &b, 0.5);
        eprintln!("1080p in-between frame: GPU {g:?}, CPU {:?}", t0.elapsed());
    }
}
