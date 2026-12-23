//! Node-based compositing (Fusion / Nuke style) used for effect creation and
//! motion design: images flow from the clip `Input` through effect, merge,
//! matte, transform and generator nodes (motion graphics, solids, gradients)
//! into the `Output`. A graph is applied to a clip as the "Node Graph" effect.

use crate::effects::{Effect, FxCtx};
use crate::img::{self, BlendMode, Img};
use crate::motion::MotionGraphic;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MatteKind {
    #[default]
    Alpha,
    InvertedAlpha,
    Luma,
    InvertedLuma,
}

impl MatteKind {
    pub const ALL: [MatteKind; 4] = [MatteKind::Alpha, MatteKind::InvertedAlpha, MatteKind::Luma, MatteKind::InvertedLuma];
    pub fn label(self) -> &'static str {
        match self {
            MatteKind::Alpha => "Alpha",
            MatteKind::InvertedAlpha => "Alpha inverted",
            MatteKind::Luma => "Luma",
            MatteKind::InvertedLuma => "Luma inverted",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum NodeKind {
    /// The clip's image.
    Input,
    /// What the graph returns.
    Output,
    Effect(Effect),
    /// Foreground over background with a blend mode.
    Merge { mode: BlendMode, opacity: f32 },
    /// Cross-fade between two inputs.
    Mix { amount: f32 },
    /// Keep the image where the matte is.
    Matte { kind: MatteKind },
    /// Move / scale / rotate (x, y in % of the frame).
    Transform { x: f32, y: f32, scale: f32, rotation: f32, opacity: f32 },
    /// Motion graphic generator (plays in clip time).
    Motion(MotionGraphic),
    Solid([f32; 4]),
    Gradient { a: [f32; 4], b: [f32; 4], angle: f32, radial: bool },
}

impl NodeKind {
    pub fn title(&self) -> String {
        match self {
            NodeKind::Input => "Clip In".into(),
            NodeKind::Output => "Output".into(),
            NodeKind::Effect(e) => e.kind.label().into(),
            NodeKind::Merge { .. } => "Merge".into(),
            NodeKind::Mix { .. } => "Mix".into(),
            NodeKind::Matte { .. } => "Matte".into(),
            NodeKind::Transform { .. } => "Transform".into(),
            NodeKind::Motion(_) => "Motion Graphic".into(),
            NodeKind::Solid(_) => "Solid Color".into(),
            NodeKind::Gradient { .. } => "Gradient".into(),
        }
    }

    pub fn input_names(&self) -> &'static [&'static str] {
        match self {
            NodeKind::Input | NodeKind::Motion(_) | NodeKind::Solid(_) | NodeKind::Gradient { .. } => &[],
            NodeKind::Output | NodeKind::Effect(_) | NodeKind::Transform { .. } => &["In"],
            NodeKind::Merge { .. } => &["Background", "Foreground"],
            NodeKind::Mix { .. } => &["A", "B"],
            NodeKind::Matte { .. } => &["Image", "Matte"],
        }
    }

    pub fn has_output(&self) -> bool {
        !matches!(self, NodeKind::Output)
    }

    pub fn default_transform() -> NodeKind {
        NodeKind::Transform { x: 0.0, y: 0.0, scale: 100.0, rotation: 0.0, opacity: 100.0 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: u32,
    pub kind: NodeKind,
    /// Position in the editor canvas.
    pub pos: [f32; 2],
    /// Source node for each input port.
    pub inputs: Vec<Option<u32>>,
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NodeGraph {
    pub nodes: Vec<Node>,
}

impl Default for NodeGraph {
    fn default() -> Self {
        let mut g = NodeGraph { nodes: vec![] };
        let i = g.add(NodeKind::Input, [30.0, 120.0]);
        let o = g.add(NodeKind::Output, [460.0, 120.0]);
        g.connect(i, o, 0);
        g
    }
}

impl NodeGraph {
    pub fn add(&mut self, kind: NodeKind, pos: [f32; 2]) -> u32 {
        let id = self.nodes.iter().map(|n| n.id).max().unwrap_or(0) + 1;
        let inputs = vec![None; kind.input_names().len()];
        self.nodes.push(Node { id, kind, pos, inputs, enabled: true });
        id
    }

    pub fn node(&self, id: u32) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    pub fn node_mut(&mut self, id: u32) -> Option<&mut Node> {
        self.nodes.iter_mut().find(|n| n.id == id)
    }

    /// Connect `from`'s output to input `port` of `to` (refuses cycles).
    pub fn connect(&mut self, from: u32, to: u32, port: usize) -> bool {
        if from == to || self.depends_on(from, to) {
            return false;
        }
        match self.node_mut(to) {
            Some(n) if port < n.inputs.len() => {
                n.inputs[port] = Some(from);
                true
            }
            _ => false,
        }
    }

    /// True if `a` (transitively) takes input from `b`.
    pub fn depends_on(&self, a: u32, b: u32) -> bool {
        let mut stack = vec![a];
        let mut seen = Vec::new();
        while let Some(x) = stack.pop() {
            if x == b {
                return true;
            }
            if seen.contains(&x) {
                continue;
            }
            seen.push(x);
            if let Some(n) = self.node(x) {
                stack.extend(n.inputs.iter().flatten().copied());
            }
        }
        false
    }

    pub fn remove(&mut self, id: u32) {
        if matches!(self.node(id).map(|n| &n.kind), Some(NodeKind::Input | NodeKind::Output)) {
            return;
        }
        // reconnect: whatever fed the node's first input feeds its consumers
        let upstream = self.node(id).and_then(|n| n.inputs.first().copied().flatten());
        self.nodes.retain(|n| n.id != id);
        for n in &mut self.nodes {
            for i in n.inputs.iter_mut() {
                if *i == Some(id) {
                    *i = upstream;
                }
            }
        }
    }

    /// Insert a node between the Output and whatever currently feeds it.
    pub fn insert_before_output(&mut self, kind: NodeKind) -> u32 {
        let out = self.nodes.iter().find(|n| matches!(n.kind, NodeKind::Output)).map(|n| (n.id, n.pos, n.inputs[0]));
        let Some((oid, opos, prev)) = out else { return self.add(kind, [200.0, 200.0]) };
        let id = self.add(kind, [opos[0], opos[1]]);
        if let Some(o) = self.node_mut(oid) {
            o.pos[0] += 200.0;
        }
        if let Some(p) = prev {
            self.connect(p, id, 0);
        }
        self.connect(id, oid, 0);
        id
    }

    /// Evaluate the graph for a clip image.
    pub fn eval(&self, input: &Img, cx: &FxCtx) -> Img {
        let Some(out) = self.nodes.iter().find(|n| matches!(n.kind, NodeKind::Output)) else { return input.clone() };
        let Some(src) = out.inputs[0] else { return input.clone() };
        let mut memo: HashMap<u32, Img> = HashMap::new();
        self.eval_node(src, input, cx, &mut memo, 0)
    }

    fn eval_node(&self, id: u32, input: &Img, cx: &FxCtx, memo: &mut HashMap<u32, Img>, depth: usize) -> Img {
        if let Some(i) = memo.get(&id) {
            return i.clone();
        }
        let (w, h) = (input.w, input.h);
        let Some(n) = self.node(id) else { return Img::new(w, h) };
        if depth > 64 {
            return Img::new(w, h);
        }
        let get = |port: usize, memo: &mut HashMap<u32, Img>| -> Img {
            match n.inputs.get(port).copied().flatten() {
                Some(src) => self.eval_node(src, input, cx, memo, depth + 1),
                None => Img::new(w, h),
            }
        };
        let out = if !n.enabled {
            // bypass: pass the first input through (generators go transparent)
            if n.inputs.is_empty() && !matches!(n.kind, NodeKind::Input) { Img::new(w, h) } else if matches!(n.kind, NodeKind::Input) { input.clone() } else { get(0, memo) }
        } else {
            match &n.kind {
                NodeKind::Input => input.clone(),
                NodeKind::Output => get(0, memo),
                NodeKind::Effect(e) => {
                    let mut im = get(0, memo);
                    crate::effects::apply_full(e, &mut im, cx);
                    im
                }
                NodeKind::Merge { mode, opacity } => {
                    let mut bg = get(0, memo);
                    let fg = get(1, memo);
                    img::composite(&mut bg, &fg, *mode, (opacity / 100.0).clamp(0.0, 1.0));
                    bg
                }
                NodeKind::Mix { amount } => {
                    let mut a = get(0, memo);
                    let b = get(1, memo);
                    a.lerp_from(&b, (amount / 100.0).clamp(0.0, 1.0));
                    a
                }
                NodeKind::Matte { kind } => {
                    let mut im = get(0, memo);
                    let m = get(1, memo);
                    let kind = *kind;
                    im.px.par_iter_mut().zip(m.px.par_iter()).for_each(|(p, q)| {
                        let v = match kind {
                            MatteKind::Alpha => q[3],
                            MatteKind::InvertedAlpha => 1.0 - q[3],
                            MatteKind::Luma => img::luma(&[q[0], q[1], q[2]]),
                            MatteKind::InvertedLuma => 1.0 - img::luma(&[q[0], q[1], q[2]]),
                        }
                        .clamp(0.0, 1.0);
                        for c in p.iter_mut() {
                            *c *= v;
                        }
                    });
                    im
                }
                NodeKind::Transform { x, y, scale, rotation, opacity } => {
                    let src = get(0, memo);
                    transform(&src, *x / 100.0, *y / 100.0, scale / 100.0, rotation.to_radians(), (opacity / 100.0).clamp(0.0, 1.0))
                }
                NodeKind::Motion(mg) => {
                    let k = w as f32 / crate::motion::REF_W;
                    mg.render(cx.local_t as f32, w, h, k, crate::motion::REF_W, h as f32 / k.max(1e-6))
                }
                NodeKind::Solid(c) => Img::filled(w, h, *c),
                NodeKind::Gradient { a, b, angle, radial } => gradient(w, h, *a, *b, *angle, *radial),
            }
        };
        memo.insert(id, out.clone());
        out
    }
}

impl NodeGraph {
    /// The graph as GPU passes (same evaluation as [`NodeGraph::eval`]),
    /// or `None` when a node only runs on the processor (CPU-only effects)
    /// or the graph loops. Motion graphic nodes are drawn on the GPU.
    pub fn gpu_plan(&self, cx: &FxCtx, size: (usize, usize)) -> Option<crate::render::GpuGraph> {
        use crate::render::{GNode, GpuGraph};
        let mut nodes: Vec<GNode> = vec![GNode::Input, GNode::Empty];
        let Some(out) = self.nodes.iter().find(|n| matches!(n.kind, NodeKind::Output)) else { return Some(GpuGraph { nodes, out: 0 }) };
        let Some(src) = out.inputs[0] else { return Some(GpuGraph { nodes, out: 0 }) };
        let mut memo: HashMap<u32, usize> = HashMap::new();
        let mut stack: Vec<u32> = Vec::new();
        let out = self.plan_node(src, cx, size, &mut nodes, &mut memo, &mut stack)?;
        Some(GpuGraph { nodes, out })
    }

    fn plan_node(&self, id: u32, cx: &FxCtx, size: (usize, usize), nodes: &mut Vec<crate::render::GNode>, memo: &mut HashMap<u32, usize>, stack: &mut Vec<u32>) -> Option<usize> {
        use crate::render::GNode;
        const INPUT: usize = 0;
        const EMPTY: usize = 1;
        if let Some(&i) = memo.get(&id) {
            return Some(i);
        }
        let Some(n) = self.node(id) else { return Some(EMPTY) };
        if stack.contains(&id) || stack.len() > 64 {
            return None; // a loop: the CPU's depth limit decides what it draws
        }
        stack.push(id);
        let mut get = |port: usize, nodes: &mut Vec<GNode>| -> Option<usize> {
            match n.inputs.get(port).copied().flatten() {
                Some(src) => self.plan_node(src, cx, size, nodes, memo, stack),
                None => Some(EMPTY),
            }
        };
        let node = if !n.enabled {
            if matches!(n.kind, NodeKind::Input) {
                Some(Err(INPUT))
            } else if n.inputs.is_empty() {
                Some(Err(EMPTY))
            } else {
                Some(Err(get(0, nodes)?))
            }
        } else {
            match &n.kind {
                NodeKind::Input => Some(Err(INPUT)),
                NodeKind::Output => Some(Err(get(0, nodes)?)),
                NodeKind::Effect(e) => {
                    let i = get(0, nodes)?;
                    let st = crate::render::gpu_stages(std::slice::from_ref(e), cx, size)?;
                    Some(Ok(GNode::Stages(i, st)))
                }
                NodeKind::Merge { mode, opacity } => {
                    let (a, b) = (get(0, nodes)?, get(1, nodes)?);
                    Some(Ok(GNode::Merge(a, b, *mode, (opacity / 100.0).clamp(0.0, 1.0))))
                }
                NodeKind::Mix { amount } => {
                    let (a, b) = (get(0, nodes)?, get(1, nodes)?);
                    Some(Ok(GNode::Mix(a, b, (amount / 100.0).clamp(0.0, 1.0))))
                }
                NodeKind::Matte { kind } => {
                    let (a, b) = (get(0, nodes)?, get(1, nodes)?);
                    Some(Ok(GNode::Matte(a, b, *kind as u32)))
                }
                NodeKind::Transform { x, y, scale, rotation, opacity } => {
                    let i = get(0, nodes)?;
                    if (scale / 100.0).abs() < 1e-4 {
                        Some(Err(EMPTY))
                    } else {
                        Some(Ok(GNode::Transform(i, [*x / 100.0, *y / 100.0, scale / 100.0, rotation.to_radians(), (opacity / 100.0).clamp(0.0, 1.0)])))
                    }
                }
                NodeKind::Motion(mg) => {
                    // as `eval`: the graphic over the whole image, drawn on the GPU
                    let (w, h) = size;
                    let k = w as f32 / crate::motion::REF_W;
                    let what = crate::gpu::draw::Gen::Motion(Box::new(crate::gpu::draw_motion::MotionDraw::new(mg, cx.local_t as f32, w, h, k, crate::motion::REF_W, h as f32 / k.max(1e-6))));
                    Some(Ok(GNode::Gen(std::sync::Arc::new(crate::gpu::draw::Generated { w, h, what }))))
                }
                NodeKind::Solid(c) => Some(Ok(GNode::Solid(img::premul(*c)))),
                NodeKind::Gradient { a, b, angle, radial } => Some(Ok(GNode::Gradient(*a, *b, *angle, *radial))),
            }
        }?;
        stack.pop();
        let i = match node {
            Err(alias) => alias,
            Ok(g) => {
                nodes.push(g);
                nodes.len() - 1
            }
        };
        memo.insert(id, i);
        Some(i)
    }
}

fn transform(src: &Img, dx: f32, dy: f32, scale: f32, rot: f32, opacity: f32) -> Img {
    let (w, h) = (src.w, src.h);
    let mut out = Img::new(w, h);
    if scale.abs() < 1e-4 {
        return out;
    }
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    let (s, c) = rot.sin_cos();
    let (tx, ty) = (dx * w as f32, dy * h as f32);
    out.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, o) in row.iter_mut().enumerate() {
            let px = x as f32 + 0.5 - cx - tx;
            let py = y as f32 + 0.5 - cy - ty;
            let sx = (px * c + py * s) / scale + cx;
            let sy = (-px * s + py * c) / scale + cy;
            let p = src.sample(sx, sy);
            *o = [p[0] * opacity, p[1] * opacity, p[2] * opacity, p[3] * opacity];
        }
    });
    out
}

fn gradient(w: usize, h: usize, a: [f32; 4], b: [f32; 4], angle: f32, radial: bool) -> Img {
    let mut out = Img::new(w, h);
    let (s, c) = angle.to_radians().sin_cos();
    let (pa, pb) = (img::premul(a), img::premul(b));
    out.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let v = (y as f32 + 0.5) / h as f32 - 0.5;
        for (x, o) in row.iter_mut().enumerate() {
            let u = (x as f32 + 0.5) / w as f32 - 0.5;
            let k = if radial { ((u * u * (w as f32 / h as f32).powi(2) + v * v).sqrt() * 1.4).clamp(0.0, 1.0) } else { ((u * c + v * s) + 0.5).clamp(0.0, 1.0) };
            for i in 0..4 {
                o[i] = pa[i] + (pb[i] - pa[i]) * k;
            }
        }
    });
    out
}

/// Starting graphs for the node editor.
pub fn presets() -> Vec<(&'static str, NodeGraph)> {
    use crate::effects::EffectKind as K;
    let mut v = Vec::new();
    v.push(("Empty (clip → output)", NodeGraph::default()));

    // Motion graphic with glow merged over the clip
    let mut g = NodeGraph { nodes: vec![] };
    let i = g.add(NodeKind::Input, [20.0, 40.0]);
    let mg = crate::motion::presets().into_iter().find(|(n, _)| *n == "Shape Burst").map(|(_, m)| m).unwrap_or_default();
    let m = g.add(NodeKind::Motion(mg), [20.0, 200.0]);
    let glow = g.add(NodeKind::Effect(Effect::new(K::Glow)), [220.0, 200.0]);
    let merge = g.add(NodeKind::Merge { mode: BlendMode::Screen, opacity: 100.0 }, [440.0, 90.0]);
    let o = g.add(NodeKind::Output, [660.0, 90.0]);
    g.connect(m, glow, 0);
    g.connect(i, merge, 0);
    g.connect(glow, merge, 1);
    g.connect(merge, o, 0);
    v.push(("Glowing motion graphic over clip", g));

    // Neon outline mixed with a graded clip
    let mut g = NodeGraph { nodes: vec![] };
    let i = g.add(NodeKind::Input, [20.0, 110.0]);
    let grade = g.add(NodeKind::Effect(Effect::new(K::Clarity)), [220.0, 20.0]);
    let neon = g.add(NodeKind::Effect(Effect::new(K::NeonEdges)), [220.0, 200.0]);
    let merge = g.add(NodeKind::Merge { mode: BlendMode::Add, opacity: 80.0 }, [440.0, 110.0]);
    let o = g.add(NodeKind::Output, [660.0, 110.0]);
    g.connect(i, grade, 0);
    g.connect(i, neon, 0);
    g.connect(grade, merge, 0);
    g.connect(neon, merge, 1);
    g.connect(merge, o, 0);
    v.push(("Neon outline + clarity", g));

    // Spotlight: radial gradient as a luma matte over a dark background
    let mut g = NodeGraph { nodes: vec![] };
    let i = g.add(NodeKind::Input, [20.0, 30.0]);
    let grad = g.add(NodeKind::Gradient { a: [1.0; 4], b: [0.0, 0.0, 0.0, 1.0], angle: 0.0, radial: true }, [20.0, 200.0]);
    let matte = g.add(NodeKind::Matte { kind: MatteKind::Luma }, [240.0, 100.0]);
    let dark = g.add(NodeKind::Effect(Effect::new(K::BlackWhite)), [240.0, 260.0]);
    let merge = g.add(NodeKind::Merge { mode: BlendMode::Normal, opacity: 100.0 }, [460.0, 180.0]);
    let o = g.add(NodeKind::Output, [680.0, 180.0]);
    g.connect(i, matte, 0);
    g.connect(grad, matte, 1);
    g.connect(i, dark, 0);
    g.connect(dark, merge, 0);
    g.connect(matte, merge, 1);
    g.connect(merge, o, 0);
    v.push(("Color spotlight (luma matte)", g));

    // Picture in picture with blurred background
    let mut g = NodeGraph { nodes: vec![] };
    let i = g.add(NodeKind::Input, [20.0, 110.0]);
    let blur = g.add(NodeKind::Effect(Effect::new(K::GaussianBlur)), [220.0, 20.0]);
    let tr = g.add(NodeKind::Transform { x: 0.0, y: 0.0, scale: 70.0, rotation: 0.0, opacity: 100.0 }, [220.0, 200.0]);
    let shadow = g.add(NodeKind::Effect(Effect::new(K::DropShadow)), [420.0, 200.0]);
    let merge = g.add(NodeKind::Merge { mode: BlendMode::Normal, opacity: 100.0 }, [620.0, 110.0]);
    let o = g.add(NodeKind::Output, [820.0, 110.0]);
    g.connect(i, blur, 0);
    g.connect(i, tr, 0);
    g.connect(tr, shadow, 0);
    g.connect(blur, merge, 0);
    g.connect(shadow, merge, 1);
    g.connect(merge, o, 0);
    v.push(("Framed picture over blurred copy", g));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn red() -> Img {
        Img::filled(32, 18, [1.0, 0.0, 0.0, 1.0])
    }

    #[test]
    fn default_graph_passes_through() {
        let cx = FxCtx { local_t: 0.0, time: 0.0, scale: 0.02 };
        assert_eq!(NodeGraph::default().eval(&red(), &cx).px, red().px);
    }

    #[test]
    fn cycles_are_refused_and_presets_run() {
        let mut g = NodeGraph::default();
        let a = g.insert_before_output(NodeKind::default_transform());
        let b = g.insert_before_output(NodeKind::Effect(Effect::new(crate::effects::EffectKind::Invert)));
        assert!(!g.connect(b, a, 0), "cycle must be refused");
        let cx = FxCtx { local_t: 0.5, time: 0.5, scale: 0.02 };
        let out = g.eval(&red(), &cx);
        assert!(out.px[9 * 32 + 16][0] < 0.05, "inverted red has no red");
        for (name, g) in presets() {
            let out = g.eval(&red(), &cx);
            assert!(out.px.iter().all(|p| p.iter().all(|c| c.is_finite())), "{name}");
        }
    }

    #[test]
    fn matte_and_merge() {
        let mut g = NodeGraph { nodes: vec![] };
        let i = g.add(NodeKind::Input, [0.0, 0.0]);
        let s = g.add(NodeKind::Solid([0.0, 0.0, 1.0, 1.0]), [0.0, 0.0]);
        let m = g.add(NodeKind::Merge { mode: BlendMode::Normal, opacity: 50.0 }, [0.0, 0.0]);
        let o = g.add(NodeKind::Output, [0.0, 0.0]);
        g.connect(i, m, 0);
        g.connect(s, m, 1);
        g.connect(m, o, 0);
        let out = g.eval(&red(), &FxCtx { local_t: 0.0, time: 0.0, scale: 0.02 });
        let p = out.px[0];
        assert!((p[0] - 0.5).abs() < 0.02 && (p[2] - 0.5).abs() < 0.02, "{p:?}");
        // removing the merge reconnects input → output
        g.remove(m);
        assert_eq!(g.eval(&red(), &FxCtx { local_t: 0.0, time: 0.0, scale: 0.02 }).px[0], [1.0, 0.0, 0.0, 1.0]);
    }
}
