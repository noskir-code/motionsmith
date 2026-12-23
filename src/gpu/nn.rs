//! Neural networks on the graphics card.
//!
//! A small runner for the ONNX models the editor downloads (face detection
//! and recognition, cut-out). The graph is read with tract's protobuf types;
//! for the fixed input size its shape arithmetic is folded on the CPU and the
//! layers that remain become compute shaders (`nn.wgsl`), recorded once at
//! load and replayed on every run. Convolutions absorb the batch norm and
//! activation that follow them. Buffers are reused as soon as a tensor is no
//! longer needed.
//!
//! An operator it doesn't know makes `Net::load` fail; `Model` then keeps
//! tract on the CPU, which is also what runs when the CPU is chosen for AI
//! features in the preferences.

use anyhow::{Context, Result, anyhow, bail};
use eframe::egui_wgpu::wgpu;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use tract_onnx::pb;
use tract_onnx::prelude::*;

// ------------------------------------------------------------------ device

pub(super) struct Gpu {
    pub(super) device: wgpu::Device,
    pub(super) queue: wgpu::Queue,
    layout: wgpu::BindGroupLayout,
    pipes: HashMap<&'static str, wgpu::ComputePipeline>,
}

const KERNELS: [&str; 11] = ["conv4", "conv1", "maxpool", "unary", "binary", "transpose", "concat", "resize", "gemm", "minmax", "qparams"];

/// The device the networks run on (one for the process, made on first use).
pub(super) fn gpu() -> Option<&'static Gpu> {
    static G: OnceLock<Option<Gpu>> = OnceLock::new();
    G.get_or_init(|| {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() })).ok()?;
        if adapter.get_info().device_type == wgpu::DeviceType::Cpu {
            return None;
        }
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor { label: Some("nn"), required_limits: adapter.limits(), ..Default::default() })).ok()?;
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::COMPUTE, ty: wgpu::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None }, count: None };
        let ro = wgpu::BufferBindingType::Storage { read_only: true };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("nn"),
            entries: &[entry(0, wgpu::BufferBindingType::Uniform), entry(1, ro), entry(2, ro), entry(3, ro), entry(4, wgpu::BufferBindingType::Storage { read_only: false })],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("nn"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("nn"), source: wgpu::ShaderSource::Wgsl(include_str!("nn.wgsl").into()) });
        let pipes = KERNELS
            .iter()
            .map(|&k| {
                let p = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some(k), layout: Some(&pl), module: &module, entry_point: Some(k), compilation_options: Default::default(), cache: None });
                (k, p)
            })
            .collect();
        Some(Gpu { device, queue, layout, pipes })
    })
    .as_ref()
}

// ------------------------------------------------------------------ model

/// A network on the GPU when AI features use it (and it can run there), else
/// on the CPU with tract.
pub enum Model {
    Cpu(Arc<TypedRunnableModel>),
    Gpu(Net),
}

impl Model {
    /// Load `path` for a `[1, 3, h, w]` input.
    pub fn load(path: &Path, input: [usize; 4]) -> Result<Model> {
        if crate::hwaccel::ai_on_gpu() {
            match Net::load(path, &input) {
                Ok(n) => return Ok(Model::Gpu(n)),
                Err(e) => eprintln!("{}: on the CPU ({e:#})", path.display()),
            }
        }
        Self::load_cpu(path, input)
    }

    pub fn load_cpu(path: &Path, input: [usize; 4]) -> Result<Model> {
        let m = tract_onnx::onnx()
            .model_for_path(path)
            .map_err(|e| anyhow!("{e:?}"))
            .with_context(|| format!("loading {}", path.display()))?
            .with_input_fact(0, f32::fact(input).into())
            .map_err(|e| anyhow!("{e:?}"))?
            .into_optimized()
            .map_err(|e| anyhow!("{e:?}"))?
            .into_runnable()
            .map_err(|e| anyhow!("{e:?}"))?;
        Ok(Model::Cpu(m))
    }

    #[cfg(test)]
    pub fn on_gpu(&self) -> bool {
        matches!(self, Model::Gpu(_))
    }

    /// Run on `input` (NCHW, the shape given at load): every output, flat.
    pub fn run(&self, shape: [usize; 4], input: &[f32]) -> Result<Vec<Vec<f32>>> {
        match self {
            Model::Gpu(n) => n.run(input),
            Model::Cpu(m) => {
                let t = Tensor::from_shape(&shape, input).map_err(|e| anyhow!("{e:?}"))?;
                let out = m.run(tvec!(t.into())).map_err(|e| anyhow!("{e:?}"))?;
                out.iter().map(|o| Ok(o.to_plain_array_view::<f32>().map_err(|e| anyhow!("{e:?}"))?.iter().copied().collect())).collect()
            }
        }
    }
}

// ------------------------------------------------------------------ plan

/// A tensor known at load time (weights, shapes); integers are exact in f32
/// for the sizes these graphs compute.
#[derive(Clone, Debug)]
struct Cst {
    shape: Vec<usize>,
    v: Vec<f32>,
}

#[derive(Clone, Debug)]
enum Val {
    C(Cst),
    /// On the GPU: buffer slot and shape.
    G(usize, Vec<usize>),
}

impl Val {
    fn shape(&self) -> &[usize] {
        match self {
            Val::C(c) => &c.shape,
            Val::G(_, s) => s,
        }
    }
}

#[derive(Clone, Copy)]
enum Buf {
    None,
    Slot(usize),
    Const(usize),
}

struct Step {
    pipe: &'static str,
    p: [u32; 32],
    bufs: [Buf; 4],
    /// Workgroups in x and y.
    groups: (u32, u32),
}

/// A network ready to run on the GPU.
pub struct Net {
    gpu: &'static Gpu,
    steps: Vec<(&'static str, wgpu::BindGroup, (u32, u32))>,
    input: wgpu::Buffer,
    input_len: usize,
    /// Output: (slot buffer index, element count) or a constant.
    outputs: Vec<Result<(usize, usize), Vec<f32>>>,
    slots: Vec<wgpu::Buffer>,
    staging: wgpu::Buffer,
    lock: Mutex<()>,
    // keeps the parameter and constant buffers alive with the bind groups
    _keep: Vec<wgpu::Buffer>,
}

fn numel(s: &[usize]) -> usize {
    s.iter().product()
}

fn strides(s: &[usize]) -> Vec<usize> {
    let mut st = vec![1; s.len()];
    for i in (0..s.len().saturating_sub(1)).rev() {
        st[i] = st[i + 1] * s[i + 1];
    }
    st
}

/// Visit every index of `shape` in order.
fn each_index(shape: &[usize], mut f: impl FnMut(&[usize])) {
    let n = numel(shape);
    let mut idx = vec![0usize; shape.len()];
    for _ in 0..n {
        f(&idx);
        for d in (0..shape.len()).rev() {
            idx[d] += 1;
            if idx[d] < shape[d] {
                break;
            }
            idx[d] = 0;
        }
    }
}

fn broadcast(a: &[usize], b: &[usize]) -> Result<Vec<usize>> {
    let r = a.len().max(b.len());
    let get = |s: &[usize], i: usize| if i + s.len() >= r { s[i + s.len() - r] } else { 1 };
    (0..r)
        .map(|i| {
            let (x, y) = (get(a, i), get(b, i));
            if x == y || y == 1 {
                Ok(x)
            } else if x == 1 {
                Ok(y)
            } else {
                Err(anyhow!("shapes {a:?} and {b:?} don't broadcast"))
            }
        })
        .collect()
}

/// Strides of `s` read as `out` (0 along broadcast dimensions), right-aligned.
fn broadcast_strides(s: &[usize], out: &[usize]) -> Vec<usize> {
    let st = strides(s);
    let off = out.len() - s.len();
    (0..out.len()).map(|i| if i < off || s[i - off] == 1 { 0 } else { st[i - off] }).collect()
}

fn tensor(t: &pb::TensorProto) -> Result<Cst> {
    let shape: Vec<usize> = t.dims.iter().map(|&d| d.max(0) as usize).collect();
    let raw = &t.raw_data;
    let v: Vec<f32> = match t.data_type {
        1 if raw.is_empty() => t.float_data.clone(),
        1 => raw.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect(),
        2 | 9 if raw.is_empty() => t.int32_data.iter().map(|&x| x as f32).collect(),
        2 | 9 => raw.iter().map(|&x| x as f32).collect(),
        3 if raw.is_empty() => t.int32_data.iter().map(|&x| x as f32).collect(),
        3 => raw.iter().map(|&x| x as i8 as f32).collect(),
        6 if raw.is_empty() => t.int32_data.iter().map(|&x| x as f32).collect(),
        6 => raw.as_chunks::<4>().0.iter().map(|c| i32::from_le_bytes(*c) as f32).collect(),
        7 if raw.is_empty() => t.int64_data.iter().map(|&x| x as f32).collect(),
        7 => raw.as_chunks::<8>().0.iter().map(|c| i64::from_le_bytes(*c) as f32).collect(),
        11 if raw.is_empty() => t.double_data.iter().map(|&x| x as f32).collect(),
        11 => raw.as_chunks::<8>().0.iter().map(|c| f64::from_le_bytes(*c) as f32).collect(),
        d => bail!("tensor {} of data type {d}", t.name),
    };
    if v.len() != numel(&shape) {
        bail!("tensor {}: {} values for {:?}", t.name, v.len(), shape);
    }
    Ok(Cst { shape, v })
}

struct Attrs<'a>(&'a pb::NodeProto);

impl Attrs<'_> {
    fn get(&self, n: &str) -> Option<&pb::AttributeProto> {
        self.0.attribute.iter().find(|a| a.name == n)
    }
    fn i(&self, n: &str, d: i64) -> i64 {
        self.get(n).map_or(d, |a| a.i)
    }
    fn f(&self, n: &str, d: f32) -> f32 {
        self.get(n).map_or(d, |a| a.f)
    }
    fn ints(&self, n: &str) -> Option<Vec<i64>> {
        self.get(n).map(|a| a.ints.clone())
    }
    fn s(&self, n: &str, d: &str) -> String {
        self.get(n).map_or(d.to_string(), |a| String::from_utf8_lossy(&a.s).into_owned())
    }
}

fn axis(a: i64, rank: usize) -> usize {
    if a < 0 { (a + rank as i64).max(0) as usize } else { a as usize }
}

struct Planner {
    vals: HashMap<String, Val>,
    slot_cap: Vec<usize>,
    slot_refs: Vec<usize>,
    free: Vec<usize>,
    consts: Vec<Vec<f32>>,
    uploaded: HashMap<String, usize>,
    steps: Vec<Step>,
}

/// Thread count → (workgroups x, y) of 256 threads.
fn groups(threads: usize) -> (u32, u32) {
    let g = threads.div_ceil(256).max(1);
    let x = g.min(65535);
    (x as u32, g.div_ceil(x) as u32)
}

impl Planner {
    fn alloc(&mut self, n: usize) -> usize {
        let n = n.max(4);
        let best = self.free.iter().enumerate().filter(|(_, s)| self.slot_cap[**s] >= n).min_by_key(|(_, s)| self.slot_cap[**s]).map(|(i, _)| i);
        match best {
            Some(i) => self.free.swap_remove(i),
            None => {
                // grow the largest free buffer rather than adding one
                if let Some((i, _)) = self.free.iter().enumerate().max_by_key(|(_, s)| self.slot_cap[**s]) {
                    let s = self.free.swap_remove(i);
                    self.slot_cap[s] = n;
                    s
                } else {
                    self.slot_cap.push(n);
                    self.slot_refs.push(0);
                    self.slot_cap.len() - 1
                }
            }
        }
    }

    /// A new GPU tensor of `shape` (one reference: its name).
    fn new_val(&mut self, shape: Vec<usize>) -> (usize, Val) {
        let s = self.alloc(numel(&shape));
        self.slot_refs[s] += 1;
        (s, Val::G(s, shape))
    }

    fn define(&mut self, name: &str, v: Val) {
        if !name.is_empty() {
            self.vals.insert(name.to_string(), v);
        }
    }

    fn release(&mut self, name: &str) {
        if let Some(Val::G(s, _)) = self.vals.remove(name) {
            self.slot_refs[s] -= 1;
            if self.slot_refs[s] == 0 {
                self.free.push(s);
            }
        }
    }

    /// The same data under another shape (reshape, flatten…).
    fn view(&mut self, v: &Val, shape: Vec<usize>) -> Val {
        match v {
            Val::C(c) => Val::C(Cst { shape, v: c.v.clone() }),
            Val::G(s, _) => {
                self.slot_refs[*s] += 1;
                Val::G(*s, shape)
            }
        }
    }

    fn get(&self, n: &pb::NodeProto, i: usize) -> Result<Val> {
        let name = n.input.get(i).filter(|s| !s.is_empty()).ok_or_else(|| anyhow!("{}: input {i} missing", n.op_type))?;
        self.vals.get(name).cloned().ok_or_else(|| anyhow!("{}: unknown input {name}", n.op_type))
    }

    fn opt(&self, n: &pb::NodeProto, i: usize) -> Option<Val> {
        n.input.get(i).filter(|s| !s.is_empty()).and_then(|s| self.vals.get(s).cloned())
    }

    fn cst(&self, n: &pb::NodeProto, i: usize) -> Result<Cst> {
        match self.get(n, i)? {
            Val::C(c) => Ok(c),
            Val::G(..) => bail!("{}: input {i} is not constant", n.op_type),
        }
    }

    fn upload(&mut self, v: Vec<f32>) -> usize {
        self.consts.push(if v.is_empty() { vec![0.0] } else { v });
        self.consts.len() - 1
    }

    /// A value as a buffer binding (constants uploaded once per name).
    fn buf(&mut self, n: &pb::NodeProto, i: usize) -> Result<Buf> {
        Ok(match self.get(n, i)? {
            Val::G(s, _) => Buf::Slot(s),
            Val::C(c) => {
                let name = n.input[i].clone();
                if let Some(&k) = self.uploaded.get(&name) {
                    Buf::Const(k)
                } else {
                    let k = self.upload(c.v);
                    self.uploaded.insert(name, k);
                    Buf::Const(k)
                }
            }
        })
    }

    fn step(&mut self, pipe: &'static str, p: &[u32], bufs: [Buf; 4], threads: usize) {
        let mut pp = [0u32; 32];
        pp[..p.len()].copy_from_slice(p);
        pp[19] = threads as u32;
        self.steps.push(Step { pipe, p: pp, bufs, groups: groups(threads) });
    }
}

fn f(x: f32) -> u32 {
    x.to_bits()
}

impl Net {
    /// Plan `path` for an input of `input_shape`; fails on anything it can't run.
    pub fn load(path: &Path, input_shape: &[usize]) -> Result<Net> {
        let gpu = gpu().ok_or_else(|| anyhow!("no graphics card for compute"))?;
        let model = tract_onnx::onnx().proto_model_for_path(path).map_err(|e| anyhow!("{e:?}")).with_context(|| format!("reading {}", path.display()))?;
        let graph = model.graph.ok_or_else(|| anyhow!("no graph"))?;
        let mut pl = Planner { vals: HashMap::new(), slot_cap: vec![], slot_refs: vec![], free: vec![], consts: vec![], uploaded: HashMap::new(), steps: vec![] };
        for t in &graph.initializer {
            pl.vals.insert(t.name.clone(), Val::C(tensor(t)?));
        }
        let input_name = graph.input.iter().map(|i| i.name.clone()).find(|n| !pl.vals.contains_key(n)).ok_or_else(|| anyhow!("no input"))?;
        let (input_slot, v) = pl.new_val(input_shape.to_vec());
        pl.vals.insert(input_name.clone(), v);
        let outputs: Vec<String> = graph.output.iter().map(|o| o.name.clone()).collect();
        let keep: HashSet<&str> = outputs.iter().map(|s| s.as_str()).collect();

        let nodes = &graph.node;
        let mut consumers: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut last_use: HashMap<&str, usize> = HashMap::new();
        for (i, n) in nodes.iter().enumerate() {
            for inp in n.input.iter().filter(|s| !s.is_empty()) {
                consumers.entry(inp.as_str()).or_default().push(i);
                last_use.insert(inp.as_str(), i);
            }
        }
        // the single node reading `name` (when nothing else does)
        let only_reader = |name: &str| -> Option<usize> {
            if keep.contains(name) {
                return None;
            }
            match consumers.get(name).map(|v| v.as_slice()) {
                Some([k]) => Some(*k),
                _ => None,
            }
        };
        let mut skip = HashSet::new();
        for (i, n) in nodes.iter().enumerate() {
            if skip.contains(&i) {
                continue;
            }
            let at = Attrs(n);
            let out0 = n.output.first().cloned().unwrap_or_default();
            let op = n.op_type.as_str();
            // constant folding: every input known
            let all_const = n.input.iter().filter(|s| !s.is_empty()).all(|s| matches!(pl.vals.get(s), Some(Val::C(_))));
            match op {
                "Constant" => {
                    let t = at.get("value").and_then(|a| a.t.as_ref()).ok_or_else(|| anyhow!("Constant without a tensor value"))?;
                    pl.define(&out0, Val::C(tensor(t)?));
                }
                "Shape" => {
                    let s = pl.get(n, 0)?.shape().to_vec();
                    pl.define(&out0, Val::C(Cst { shape: vec![s.len()], v: s.iter().map(|&x| x as f32).collect() }));
                }
                "Identity" | "Dropout" | "Cast" => {
                    let v = pl.get(n, 0)?;
                    let v = match (op, v) {
                        ("Cast", Val::C(mut c)) => {
                            if matches!(at.i("to", 1), 2..=7 | 9 | 12 | 13) {
                                c.v.iter_mut().for_each(|x| *x = x.trunc());
                            }
                            Val::C(c)
                        }
                        (_, v) => {
                            let s = v.shape().to_vec();
                            pl.view(&v, s)
                        }
                    };
                    pl.define(&out0, v);
                }
                "Reshape" | "Flatten" | "Unsqueeze" | "Squeeze" => {
                    let v = pl.get(n, 0)?;
                    let s = v.shape().to_vec();
                    let shape = match op {
                        "Reshape" => {
                            let want = pl.cst(n, 1)?.v;
                            let mut out: Vec<i64> = want.iter().enumerate().map(|(k, &d)| if d == 0.0 { s.get(k).copied().unwrap_or(1) as i64 } else { d as i64 }).collect();
                            if let Some(k) = out.iter().position(|&d| d == -1) {
                                let known: i64 = out.iter().filter(|&&d| d != -1).product();
                                out[k] = numel(&s) as i64 / known.max(1);
                            }
                            out.iter().map(|&d| d.max(0) as usize).collect()
                        }
                        "Flatten" => {
                            let a = axis(at.i("axis", 1), s.len());
                            vec![numel(&s[..a]), numel(&s[a..])]
                        }
                        "Unsqueeze" => {
                            let axes = at.ints("axes").map(Ok).unwrap_or_else(|| pl.cst(n, 1).map(|c| c.v.iter().map(|&x| x as i64).collect()))?;
                            let r = s.len() + axes.len();
                            let mut axes: Vec<usize> = axes.iter().map(|&a| axis(a, r)).collect();
                            axes.sort();
                            let mut out = s.clone();
                            for a in axes {
                                out.insert(a.min(out.len()), 1);
                            }
                            out
                        }
                        _ => {
                            let axes = at.ints("axes").map(|v| v.iter().map(|&a| axis(a, s.len())).collect::<Vec<_>>());
                            s.iter().enumerate().filter(|(k, d)| !(**d == 1 && axes.as_ref().is_none_or(|a| a.contains(k)))).map(|(_, d)| *d).collect()
                        }
                    };
                    if numel(&shape) != numel(&s) {
                        bail!("{op} from {s:?} to {shape:?}");
                    }
                    let v = pl.view(&v, shape);
                    pl.define(&out0, v);
                }
                "Gather" | "Slice" | "Concat" | "Transpose" | "Add" | "Sub" | "Mul" | "Div" | "Relu" | "Sigmoid" if all_const => {
                    let ins: Vec<Cst> = (0..n.input.len()).filter(|&k| !n.input[k].is_empty()).map(|k| pl.cst(n, k)).collect::<Result<_>>()?;
                    pl.define(&out0, Val::C(fold(op, &at, &ins)?));
                }
                "Concat" => {
                    let ins: Vec<Val> = (0..n.input.len()).map(|k| pl.get(n, k)).collect::<Result<_>>()?;
                    let r = ins[0].shape().len();
                    let a = axis(at.i("axis", 0), r);
                    let mut shape = ins[0].shape().to_vec();
                    shape[a] = ins.iter().map(|v| v.shape()[a]).sum();
                    let inner = numel(&shape[a + 1..]);
                    let (s, v) = pl.new_val(shape.clone());
                    let mut off = 0;
                    for (k, iv) in ins.iter().enumerate() {
                        let b = pl.buf(n, k)?;
                        let len = iv.shape()[a];
                        pl.step("concat", &[(len * inner) as u32, (shape[a] * inner) as u32, (off * inner) as u32], [b, Buf::None, Buf::None, Buf::Slot(s)], numel(iv.shape()));
                        off += len;
                    }
                    pl.define(&out0, v);
                }
                "Transpose" => {
                    let x = pl.get(n, 0)?;
                    let s = x.shape().to_vec();
                    if s.len() > 6 {
                        bail!("Transpose of rank {}", s.len());
                    }
                    let perm: Vec<usize> = at.ints("perm").map(|p| p.iter().map(|&a| a as usize).collect()).unwrap_or_else(|| (0..s.len()).rev().collect());
                    let st = strides(&s);
                    let out: Vec<usize> = perm.iter().map(|&p| s[p]).collect();
                    let mut p = [1u32; 13];
                    p[0] = 0;
                    for (k, &pp) in perm.iter().enumerate() {
                        let d = 6 - perm.len() + k;
                        p[1 + d] = out[k] as u32;
                        p[7 + d] = st[pp] as u32;
                    }
                    for d in 0..6 - perm.len() {
                        p[7 + d] = 0;
                    }
                    let b = pl.buf(n, 0)?;
                    let (o, v) = pl.new_val(out.clone());
                    pl.step("transpose", &p, [b, Buf::None, Buf::None, Buf::Slot(o)], numel(&out));
                    pl.define(&out0, v);
                }
                "Add" | "Sub" | "Mul" | "Div" | "PRelu" => {
                    let (a, b) = (pl.get(n, 0)?, pl.get(n, 1)?);
                    let out = broadcast(a.shape(), b.shape())?;
                    if out.len() > 6 {
                        bail!("{op} of rank {}", out.len());
                    }
                    let (sa, sb) = (broadcast_strides(a.shape(), &out), broadcast_strides(b.shape(), &out));
                    let kind = ["Add", "Sub", "Mul", "Div", "PRelu"].iter().position(|&k| k == op).unwrap() as u32;
                    let mut p = [0u32; 19];
                    p[0] = kind;
                    for d in 0..6 {
                        let k = d as isize - (6 - out.len()) as isize;
                        p[1 + d] = if k >= 0 { out[k as usize] as u32 } else { 1 };
                        p[7 + d] = if k >= 0 { sa[k as usize] as u32 } else { 0 };
                        p[13 + d] = if k >= 0 { sb[k as usize] as u32 } else { 0 };
                    }
                    let (ba, bb) = (pl.buf(n, 0)?, pl.buf(n, 1)?);
                    let (o, v) = pl.new_val(out.clone());
                    pl.step("binary", &p, [ba, bb, Buf::None, Buf::Slot(o)], numel(&out));
                    pl.define(&out0, v);
                }
                "Relu" | "Sigmoid" => {
                    let s = pl.get(n, 0)?.shape().to_vec();
                    let b = pl.buf(n, 0)?;
                    let (o, v) = pl.new_val(s.clone());
                    pl.step("unary", &[if op == "Relu" { 1 } else { 2 }], [b, Buf::None, Buf::None, Buf::Slot(o)], numel(&s));
                    pl.define(&out0, v);
                }
                "BatchNormalization" => {
                    let s = pl.get(n, 0)?.shape().to_vec();
                    let (scale, bias) = bn_affine(&pl, n)?;
                    let c = scale.len();
                    let w = pl.upload([scale, bias].concat());
                    let b = pl.buf(n, 0)?;
                    let (o, v) = pl.new_val(s.clone());
                    pl.step("unary", &[3, c as u32, numel(&s[2.min(s.len())..]) as u32], [b, Buf::None, Buf::Const(w), Buf::Slot(o)], numel(&s));
                    pl.define(&out0, v);
                }
                "Conv" | "ConvInteger" => {
                    let x = pl.get(n, 0)?;
                    let s = x.shape().to_vec();
                    if s.len() != 4 || s[0] != 1 {
                        bail!("{op} on {s:?}");
                    }
                    let wt = pl.cst(n, 1)?;
                    let (cout, cin_g, kh, kw) = (wt.shape[0], wt.shape[1], wt.shape[2], wt.shape[3]);
                    let group = at.i("group", 1) as usize;
                    if at.s("auto_pad", "NOTSET") != "NOTSET" || cin_g * group != s[1] || cout % group != 0 {
                        bail!("{op}: unsupported layout");
                    }
                    let st = at.ints("strides").unwrap_or(vec![1, 1]);
                    let dl = at.ints("dilations").unwrap_or(vec![1, 1]);
                    let pads = at.ints("pads").unwrap_or(vec![0, 0, 0, 0]);
                    let oh = (s[2] as i64 + pads[0] + pads[2] - (dl[0] * (kh as i64 - 1) + 1)) / st[0] + 1;
                    let ow = (s[3] as i64 + pads[1] + pads[3] - (dl[1] * (kw as i64 - 1) + 1)) / st[1] + 1;
                    let mut w = wt.v;
                    let mut bias: Option<Vec<f32>> = None;
                    let mut sub = Buf::None;
                    if op == "Conv" {
                        if n.input.get(2).is_some_and(|s| !s.is_empty()) {
                            bias = Some(pl.cst(n, 2)?.v);
                        }
                    } else {
                        if let Some(zp) = n.input.get(3).filter(|s| !s.is_empty()) {
                            let zp = match pl.vals.get(zp) {
                                Some(Val::C(c)) => c.v.clone(),
                                _ => bail!("ConvInteger with a computed weight zero point"),
                            };
                            let per = w.len() / cout;
                            for (k, x) in w.iter_mut().enumerate() {
                                *x -= zp[if zp.len() == cout { k / per } else { 0 }];
                            }
                        }
                        if pl.opt(n, 2).is_some() {
                            sub = pl.buf(n, 2)?;
                        }
                    }
                    // absorb what follows: batch norm, then an activation
                    let mut out_name = out0.clone();
                    let mut act = 0u32;
                    let mut slope: Vec<f32> = vec![];
                    let mut fused = vec![];
                    while let Some(k) = only_reader(&out_name) {
                        let next = &nodes[k];
                        let nop = next.op_type.as_str();
                        if nop == "BatchNormalization" && act == 0 && op == "Conv" {
                            let Ok((sc, bb)) = bn_affine(&pl, next) else { break };
                            let per = w.len() / cout;
                            for (j, x) in w.iter_mut().enumerate() {
                                *x *= sc[j / per];
                            }
                            let b0 = bias.take().unwrap_or(vec![0.0; cout]);
                            bias = Some((0..cout).map(|c| b0[c] * sc[c] + bb[c]).collect());
                        } else if act == 0 && (nop == "Relu" || nop == "Sigmoid") {
                            act = if nop == "Relu" { 1 } else { 3 };
                        } else if act == 0 && nop == "PRelu" && next.input[0] == out_name {
                            match pl.vals.get(&next.input[1]) {
                                Some(Val::C(c)) if c.v.len() == cout || c.v.len() == 1 => {
                                    slope = if c.v.len() == 1 { vec![c.v[0]; cout] } else { c.v.clone() };
                                    act = 2;
                                }
                                _ => break,
                            }
                        } else {
                            break;
                        }
                        skip.insert(k);
                        fused.push(k);
                        out_name = next.output[0].clone();
                    }
                    let nw = w.len();
                    let bias_off = if bias.is_some() { nw as u32 } else { u32::MAX };
                    let slope_off = (nw + bias.as_ref().map_or(0, |b| b.len())) as u32;
                    let wb = pl.upload([w, bias.unwrap_or_default(), slope].concat());
                    let xb = pl.buf(n, 0)?;
                    let (oh, ow) = (oh.max(1) as usize, ow.max(1) as usize);
                    let (o, v) = pl.new_val(vec![1, cout, oh, ow]);
                    let p = [
                        s[1] as u32,
                        s[2] as u32,
                        s[3] as u32,
                        cout as u32,
                        oh as u32,
                        ow as u32,
                        kh as u32,
                        kw as u32,
                        st[0] as u32,
                        st[1] as u32,
                        pads[0] as u32,
                        pads[1] as u32,
                        dl[0] as u32,
                        dl[1] as u32,
                        group as u32,
                        act,
                        bias_off,
                        slope_off,
                        !matches!(sub, Buf::None) as u32,
                    ];
                    if (cout / group).is_multiple_of(4) {
                        pl.step("conv4", &p, [xb, sub, Buf::Const(wb), Buf::Slot(o)], oh * ow * cout / 4);
                    } else {
                        pl.step("conv1", &p, [xb, sub, Buf::Const(wb), Buf::Slot(o)], oh * ow * cout);
                    }
                    pl.define(&out_name, v);
                    // what the fused nodes read is released with them
                    for k in fused {
                        for inp in &nodes[k].input {
                            if last_use.get(inp.as_str()) == Some(&k) && !keep.contains(inp.as_str()) {
                                pl.release(inp);
                            }
                        }
                    }
                }
                "MaxPool" => {
                    let s = pl.get(n, 0)?.shape().to_vec();
                    let k = at.ints("kernel_shape").ok_or_else(|| anyhow!("MaxPool without kernel"))?;
                    let st = at.ints("strides").unwrap_or(vec![1, 1]);
                    let pads = at.ints("pads").unwrap_or(vec![0, 0, 0, 0]);
                    if s.len() != 4 || at.ints("dilations").is_some_and(|d| d.iter().any(|&x| x != 1)) || at.s("auto_pad", "NOTSET") != "NOTSET" || n.output.len() > 1 {
                        bail!("MaxPool: unsupported");
                    }
                    let ceil = at.i("ceil_mode", 0) != 0;
                    let size = |inn: usize, d: usize| {
                        let span = inn as i64 + pads[d] + pads[d + 2] - k[d];
                        let mut o = if ceil { (span + st[d] - 1).div_euclid(st[d]) + 1 } else { span.div_euclid(st[d]) + 1 };
                        if ceil && (o - 1) * st[d] >= inn as i64 + pads[d] {
                            o -= 1;
                        }
                        o.max(1) as usize
                    };
                    let (oh, ow) = (size(s[2], 0), size(s[3], 1));
                    let b = pl.buf(n, 0)?;
                    let out = vec![s[0], s[1], oh, ow];
                    let (o, v) = pl.new_val(out.clone());
                    let p = [(s[0] * s[1]) as u32, s[2] as u32, s[3] as u32, oh as u32, ow as u32, k[0] as u32, k[1] as u32, st[0] as u32, st[1] as u32, pads[0] as u32, pads[1] as u32];
                    pl.step("maxpool", &p, [b, Buf::None, Buf::None, Buf::Slot(o)], numel(&out));
                    pl.define(&out0, v);
                }
                "Resize" | "Upsample" => {
                    let s = pl.get(n, 0)?.shape().to_vec();
                    if s.len() != 4 {
                        bail!("Resize of rank {}", s.len());
                    }
                    let scales = if op == "Upsample" { pl.opt(n, 1) } else { pl.opt(n, 2) };
                    let sizes = if op == "Upsample" { None } else { pl.opt(n, 3) };
                    let (oh, ow, sy, sx) = match (sizes, scales) {
                        (Some(Val::C(z)), _) if z.v.len() == 4 => {
                            let (oh, ow) = (z.v[2] as usize, z.v[3] as usize);
                            (oh, ow, oh as f32 / s[2] as f32, ow as f32 / s[3] as f32)
                        }
                        (_, Some(Val::C(c))) if c.v.len() == 4 => ((s[2] as f32 * c.v[2]).floor() as usize, (s[3] as f32 * c.v[3]).floor() as usize, c.v[2], c.v[3]),
                        _ => bail!("Resize without constant sizes"),
                    };
                    let mode = match at.s("mode", "nearest").as_str() {
                        "nearest" => 0,
                        "linear" | "bilinear" => 1,
                        m => bail!("Resize mode {m}"),
                    };
                    let coord = match at.s("coordinate_transformation_mode", "half_pixel").as_str() {
                        "half_pixel" => 0,
                        "pytorch_half_pixel" => 1,
                        "asymmetric" => 2,
                        "align_corners" => 3,
                        m => bail!("Resize coordinates {m}"),
                    };
                    let coord = if op == "Upsample" { 2 } else { coord };
                    let near = match at.s("nearest_mode", "round_prefer_floor").as_str() {
                        "round_prefer_floor" => 0,
                        "round_prefer_ceil" => 1,
                        "floor" => 2,
                        "ceil" => 3,
                        m => bail!("Resize nearest mode {m}"),
                    };
                    let b = pl.buf(n, 0)?;
                    let out = vec![s[0], s[1], oh, ow];
                    let (o, v) = pl.new_val(out.clone());
                    pl.step("resize", &[(s[0] * s[1]) as u32, s[2] as u32, s[3] as u32, oh as u32, ow as u32, mode, coord, near, f(sy), f(sx)], [b, Buf::None, Buf::None, Buf::Slot(o)], numel(&out));
                    pl.define(&out0, v);
                }
                "Gemm" | "MatMul" => {
                    let (a, bv) = (pl.get(n, 0)?, pl.get(n, 1)?);
                    let (ta, tb) = if op == "Gemm" { (at.i("transA", 0) != 0, at.i("transB", 0) != 0) } else { (false, false) };
                    if a.shape().len() != 2 || bv.shape().len() != 2 {
                        bail!("{op} on {:?} × {:?}", a.shape(), bv.shape());
                    }
                    let (m, k) = if ta { (a.shape()[1], a.shape()[0]) } else { (a.shape()[0], a.shape()[1]) };
                    let nn = if tb { bv.shape()[0] } else { bv.shape()[1] };
                    let (ba, bb) = (pl.buf(n, 0)?, pl.buf(n, 1)?);
                    let (mut has_c, mut cs, mut wc) = (0u32, [0u32, 0], Buf::None);
                    if op == "Gemm"
                        && let Some(c) = pl.opt(n, 2)
                    {
                        let st = broadcast_strides(c.shape(), &[m, nn]);
                        cs = [st[0] as u32, st[1] as u32];
                        has_c = 1;
                        wc = pl.buf(n, 2)?;
                    }
                    let (o, v) = pl.new_val(vec![m, nn]);
                    let p = [m as u32, nn as u32, k as u32, ta as u32, tb as u32, f(at.f("alpha", 1.0)), f(at.f("beta", 1.0)), has_c, cs[0], cs[1]];
                    pl.step("gemm", &p, [ba, bb, wc, Buf::Slot(o)], m * nn);
                    // a workgroup per output
                    pl.steps.last_mut().unwrap().groups = groups(m * nn * 256);
                    pl.define(&out0, v);
                }
                "DynamicQuantizeLinear" => {
                    let s = pl.get(n, 0)?.shape().to_vec();
                    let x = pl.buf(n, 0)?;
                    let tmp = pl.alloc(512);
                    pl.step("minmax", &[numel(&s) as u32], [x, Buf::None, Buf::None, Buf::Slot(tmp)], 256 * 256);
                    let (sc, scv) = pl.new_val(vec![]);
                    let (zp, zpv) = pl.new_val(vec![]);
                    pl.steps.push(Step { pipe: "qparams", p: [0; 32], bufs: [Buf::Slot(tmp), Buf::None, Buf::None, Buf::Slot(sc)], groups: (1, 1) });
                    let mut p1 = [0u32; 32];
                    p1[0] = 1;
                    pl.steps.push(Step { pipe: "qparams", p: p1, bufs: [Buf::Slot(tmp), Buf::None, Buf::None, Buf::Slot(zp)], groups: (1, 1) });
                    pl.free.push(tmp);
                    let (y, yv) = pl.new_val(s.clone());
                    pl.step("unary", &[4], [x, Buf::Slot(sc), Buf::Slot(zp), Buf::Slot(y)], numel(&s));
                    pl.define(&out0, yv);
                    pl.define(&n.output[1], scv);
                    pl.define(&n.output[2], zpv);
                }
                _ => bail!("operator {op} isn't supported on the GPU"),
            }
            // outputs nobody reads, and inputs read for the last time
            for o in &n.output {
                if !keep.contains(o.as_str()) && !consumers.contains_key(o.as_str()) {
                    pl.release(o);
                }
            }
            for inp in &n.input {
                if last_use.get(inp.as_str()) == Some(&i) && !keep.contains(inp.as_str()) {
                    pl.release(inp);
                }
            }
        }

        // ---- buffers and bind groups
        let dev = &gpu.device;
        let storage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC;
        let slots: Vec<wgpu::Buffer> = pl.slot_cap.iter().map(|&n| dev.create_buffer(&wgpu::BufferDescriptor { label: Some("nn tensor"), size: (n * 4) as u64, usage: storage, mapped_at_creation: false })).collect();
        let mk = |data: &[f32]| {
            let b = dev.create_buffer(&wgpu::BufferDescriptor { label: Some("nn const"), size: (data.len().max(4) * 4) as u64, usage: storage, mapped_at_creation: false });
            gpu.queue.write_buffer(&b, 0, bytemuck::cast_slice(data));
            b
        };
        let consts: Vec<wgpu::Buffer> = pl.consts.iter().map(|c| mk(c)).collect();
        let dummy = mk(&[0.0; 4]);
        let params = dev.create_buffer(&wgpu::BufferDescriptor { label: Some("nn params"), size: (pl.steps.len().max(1) * 256) as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let mut steps = Vec::with_capacity(pl.steps.len());
        for (k, s) in pl.steps.iter().enumerate() {
            gpu.queue.write_buffer(&params, (k * 256) as u64, bytemuck::cast_slice(&s.p));
            let bind = |b: Buf| -> &wgpu::Buffer {
                match b {
                    Buf::None => &dummy,
                    Buf::Slot(i) => &slots[i],
                    Buf::Const(i) => &consts[i],
                }
            };
            fn entry(binding: u32, b: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
                wgpu::BindGroupEntry { binding, resource: b.as_entire_binding() }
            }
            let bg = dev.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &gpu.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &params, offset: (k * 256) as u64, size: wgpu::BufferSize::new(128) }) },
                    entry(1, bind(s.bufs[0])),
                    entry(2, bind(s.bufs[1])),
                    entry(3, bind(s.bufs[2])),
                    entry(4, bind(s.bufs[3])),
                ],
            });
            steps.push((s.pipe, bg, s.groups));
        }
        let mut outs = vec![];
        let mut staged = 0usize;
        for o in &outputs {
            match pl.vals.get(o) {
                Some(Val::G(s, shape)) => {
                    outs.push(Ok((*s, numel(shape))));
                    staged += numel(shape);
                }
                Some(Val::C(c)) => outs.push(Err(c.v.clone())),
                None => bail!("output {o} not computed"),
            }
        }
        let staging = dev.create_buffer(&wgpu::BufferDescriptor { label: Some("nn readback"), size: (staged.max(1) * 4) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        let input = slots[input_slot].clone();
        let mut keep = consts;
        keep.push(dummy);
        keep.push(params);
        Ok(Net { gpu, steps, input, input_len: numel(input_shape), outputs: outs, slots, staging, lock: Mutex::new(()), _keep: keep })
    }

    /// Run on `input` (the shape given at load): every output, flat.
    pub fn run(&self, input: &[f32]) -> Result<Vec<Vec<f32>>> {
        if input.len() != self.input_len {
            bail!("input of {} values, the network takes {}", input.len(), self.input_len);
        }
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let (dev, queue) = (&self.gpu.device, &self.gpu.queue);
        queue.write_buffer(&self.input, 0, bytemuck::cast_slice(input));
        let mut enc = dev.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            for (pipe, bg, (x, y)) in &self.steps {
                pass.set_pipeline(&self.gpu.pipes[pipe]);
                pass.set_bind_group(0, bg, &[]);
                pass.dispatch_workgroups(*x, *y, 1);
            }
        }
        let mut off = 0u64;
        for o in self.outputs.iter().flatten() {
            enc.copy_buffer_to_buffer(&self.slots[o.0], 0, &self.staging, off, (o.1 * 4) as u64);
            off += (o.1 * 4) as u64;
        }
        let index = queue.submit([enc.finish()]);
        self.staging.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        dev.poll(wgpu::PollType::Wait { submission_index: Some(index), timeout: None }).map_err(|e| anyhow!("{e:?}"))?;
        let mut res = Vec::with_capacity(self.outputs.len());
        {
            let data = self.staging.slice(..).get_mapped_range().map_err(|e| anyhow!("{e:?}"))?;
            let all: &[f32] = bytemuck::cast_slice(&data);
            let mut at = 0;
            for o in &self.outputs {
                match o {
                    Ok((_, n)) => {
                        res.push(all[at..at + n].to_vec());
                        at += n;
                    }
                    Err(c) => res.push(c.clone()),
                }
            }
        }
        self.staging.unmap();
        Ok(res)
    }
}

/// Batch norm as a per-channel scale and bias.
fn bn_affine(pl: &Planner, n: &pb::NodeProto) -> Result<(Vec<f32>, Vec<f32>)> {
    let eps = Attrs(n).f("epsilon", 1e-5);
    let (g, b, m, v) = (pl.cst(n, 1)?.v, pl.cst(n, 2)?.v, pl.cst(n, 3)?.v, pl.cst(n, 4)?.v);
    let scale: Vec<f32> = g.iter().zip(&v).map(|(g, v)| g / (v + eps).sqrt()).collect();
    let bias = b.iter().zip(&m).zip(&scale).map(|((b, m), s)| b - m * s).collect();
    Ok((scale, bias))
}

/// An operator on constants (shape arithmetic), on the CPU.
fn fold(op: &str, at: &Attrs, ins: &[Cst]) -> Result<Cst> {
    let x = &ins[0];
    Ok(match op {
        "Gather" => {
            let a = axis(at.i("axis", 0), x.shape.len());
            let idx = &ins[1];
            let mut shape: Vec<usize> = x.shape[..a].to_vec();
            shape.extend(&idx.shape);
            shape.extend(&x.shape[a + 1..]);
            let (outer, inner, len) = (numel(&x.shape[..a]), numel(&x.shape[a + 1..]), x.shape[a]);
            let mut v = Vec::with_capacity(numel(&shape));
            for o in 0..outer {
                for &i in &idx.v {
                    let i = if i < 0.0 { (i as i64 + len as i64) as usize } else { i as usize };
                    v.extend_from_slice(&x.v[(o * len + i) * inner..(o * len + i + 1) * inner]);
                }
            }
            Cst { shape, v }
        }
        "Slice" => {
            let r = x.shape.len();
            let (starts, ends) = (&ins[1].v, &ins[2].v);
            let axes: Vec<usize> = ins.get(3).map_or((0..starts.len()).collect(), |c| c.v.iter().map(|&a| axis(a as i64, r)).collect());
            let steps: Vec<i64> = ins.get(4).map_or(vec![1; starts.len()], |c| c.v.iter().map(|&s| s as i64).collect());
            let mut lo = vec![0i64; r];
            let mut st = vec![1i64; r];
            let mut shape = x.shape.clone();
            for (k, &a) in axes.iter().enumerate() {
                let d = x.shape[a] as i64;
                let norm = |v: f32| {
                    let v = if v >= 9.0e18 { i64::MAX } else if v <= -9.0e18 { i64::MIN } else { v as i64 };
                    if v < 0 { v.saturating_add(d) } else { v }
                };
                let s = steps[k];
                let (b, e) = if s > 0 { (norm(starts[k]).clamp(0, d), norm(ends[k]).clamp(0, d)) } else { (norm(starts[k]).clamp(-1, d - 1), norm(ends[k]).clamp(-1, d - 1)) };
                let len = if s > 0 { (e - b + s - 1).div_euclid(s) } else { (b - e - s - 1).div_euclid(-s) };
                lo[a] = b;
                st[a] = s;
                shape[a] = len.max(0) as usize;
            }
            let xs = strides(&x.shape);
            let mut v = Vec::with_capacity(numel(&shape));
            each_index(&shape, |idx| {
                let src: usize = idx.iter().enumerate().map(|(d, &i)| (lo[d] + i as i64 * st[d]) as usize * xs[d]).sum();
                v.push(x.v[src]);
            });
            Cst { shape, v }
        }
        "Concat" => {
            let a = axis(at.i("axis", 0), x.shape.len());
            let mut shape = x.shape.clone();
            shape[a] = ins.iter().map(|c| c.shape[a]).sum();
            let outer = numel(&x.shape[..a]);
            let mut v = Vec::with_capacity(numel(&shape));
            for o in 0..outer {
                for c in ins {
                    let chunk = numel(&c.shape[a..]);
                    v.extend_from_slice(&c.v[o * chunk..(o + 1) * chunk]);
                }
            }
            Cst { shape, v }
        }
        "Transpose" => {
            let perm: Vec<usize> = at.ints("perm").map(|p| p.iter().map(|&a| a as usize).collect()).unwrap_or_else(|| (0..x.shape.len()).rev().collect());
            let shape: Vec<usize> = perm.iter().map(|&p| x.shape[p]).collect();
            let xs = strides(&x.shape);
            let mut v = Vec::with_capacity(x.v.len());
            each_index(&shape, |idx| v.push(x.v[idx.iter().zip(&perm).map(|(&i, &p)| i * xs[p]).sum::<usize>()]));
            Cst { shape, v }
        }
        "Relu" => Cst { shape: x.shape.clone(), v: x.v.iter().map(|v| v.max(0.0)).collect() },
        "Sigmoid" => Cst { shape: x.shape.clone(), v: x.v.iter().map(|v| 1.0 / (1.0 + (-v).exp())).collect() },
        _ => {
            let y = &ins[1];
            let shape = broadcast(&x.shape, &y.shape)?;
            let (sa, sb) = (broadcast_strides(&x.shape, &shape), broadcast_strides(&y.shape, &shape));
            let mut v = Vec::with_capacity(numel(&shape));
            each_index(&shape, |idx| {
                let a = x.v[idx.iter().zip(&sa).map(|(i, s)| i * s).sum::<usize>()];
                let b = y.v[idx.iter().zip(&sb).map(|(i, s)| i * s).sum::<usize>()];
                v.push(match op {
                    "Add" => a + b,
                    "Sub" => a - b,
                    "Mul" => a * b,
                    _ => a / b,
                });
            });
            Cst { shape, v }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same outputs as tract for every downloaded model
    /// (`XDG_CONFIG_HOME` pointing at a config with the models).
    #[test]
    fn gpu_networks_match_tract() {
        if gpu().is_none() {
            return;
        }
        let dir = crate::speech::models_dir();
        let models: [(&str, [usize; 4], f32); 4] = [
            ("face_detection_yunet_2023mar.onnx", [1, 3, 640, 640], 255.0),
            ("face_recognition_sface_2021dec.onnx", [1, 3, 112, 112], 255.0),
            ("u2netp.onnx", [1, 3, 320, 320], 2.0),
            ("silueta.onnx", [1, 3, 320, 320], 2.0),
        ];
        let mut ran = 0;
        for (file, shape, range) in models {
            let path = dir.join(file);
            if !path.exists() {
                eprintln!("{file}: not downloaded");
                continue;
            }
            // a smooth picture with edges: circles over gradients
            let (h, w) = (shape[2], shape[3]);
            let mut input = vec![0f32; numel(&shape)];
            for c in 0..3 {
                for y in 0..h {
                    for x in 0..w {
                        let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
                        let d = ((u - 0.45).powi(2) + (v - 0.4).powi(2)).sqrt();
                        let base = if d < 0.22 { 0.8 - c as f32 * 0.2 } else { 0.2 + 0.3 * u * (c as f32 + 1.0) / 3.0 + 0.2 * v };
                        input[(c * h + y) * w + x] = (base - 0.4) * range;
                    }
                }
            }
            let t = std::time::Instant::now();
            let net = Net::load(&path, &shape).unwrap_or_else(|e| panic!("{file}: {e:#}"));
            let load = t.elapsed();
            let cpu = Model::load_cpu(&path, shape).unwrap();
            let want = cpu.run(shape, &input).unwrap();
            let got = net.run(&input).unwrap();
            let t = std::time::Instant::now();
            for _ in 0..5 {
                net.run(&input).unwrap();
            }
            let gpu_ms = t.elapsed().as_secs_f64() * 200.0;
            let t = std::time::Instant::now();
            for _ in 0..2 {
                cpu.run(shape, &input).unwrap();
            }
            let cpu_ms = t.elapsed().as_secs_f64() * 500.0;
            assert_eq!(want.len(), got.len(), "{file}: outputs");
            for (k, (a, b)) in want.iter().zip(&got).enumerate() {
                assert_eq!(a.len(), b.len(), "{file}: output {k} size");
                let scale = a.iter().fold(0f32, |m, x| m.max(x.abs())).max(1e-3);
                let worst = a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0f32, f32::max);
                let mean = a.iter().zip(b).map(|(x, y)| (x - y).abs()).sum::<f32>() / a.len().max(1) as f32;
                // the quantized model rounds its activations: a few may tip over
                let tol = if file.starts_with("silueta") { 0.08 } else { 2e-3 };
                eprintln!("{file} output {k}: worst {:.2e}, mean {:.2e} of {scale:.2}", worst / scale, mean / scale);
                assert!(mean / scale < tol / 4.0 && worst / scale < tol * 4.0, "{file} output {k}: worst {worst} mean {mean} of {scale}");
            }
            eprintln!("{file}: GPU {gpu_ms:.1} ms, CPU {cpu_ms:.1} ms (planned in {:.0} ms, {} dispatches)", load.as_secs_f64() * 1000.0, net.steps.len());
            ran += 1;
        }
        eprintln!("{ran} networks checked");
    }
}
