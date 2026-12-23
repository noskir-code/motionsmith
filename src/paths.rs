//! Paths: lines that particles flow along and that clips and motion-graphics
//! layers move along.
//!
//! A path comes from a ready-made shape (wave, circle, spiral…) or from an
//! SVG drawing: the line (or group of lines) named **path** is used, by its
//! `id`, Inkscape label or Illustrator layer name ("path", "path-1",
//! "motion_path"…; Inkscape's automatic `path1234` ids don't count). Its
//! points are stored in the project, so the SVG isn't needed afterwards.
//!
//! Points are fractions of the drawing's canvas; the canvas is fitted into the
//! frame (`aspect` = its width / height, kept), then the path is moved, scaled
//! and turned around the frame centre. Everything that follows a path goes by
//! distance along it (0 = start, 1 = end), so speed is even however the points
//! are spread.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// A path, ready to place in a frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PathSpec {
    /// Shown in the UI ("Wave", the SVG's file name…).
    pub name: String,
    /// The SVG it came from (for "Reload"), if any.
    pub source: Option<PathBuf>,
    /// The lines (a drawing can have several), each a list of points in
    /// fractions of the canvas.
    pub lines: Vec<Vec<[f32; 2]>>,
    /// Canvas width / height; 0 = the canvas is the frame (stretched to it).
    pub aspect: f32,
    /// Offset, fraction of the frame.
    pub x: f32,
    pub y: f32,
    /// Percent, around the frame centre.
    pub scale: f32,
    /// Degrees, clockwise, around the frame centre.
    pub rotation: f32,
    /// Go from the end to the start.
    pub reverse: bool,
    /// Points edited in the path editor (fractions of the canvas). When there
    /// are some, `lines` is made from them (`rebuild`).
    pub nodes: Vec<[f32; 2]>,
    /// Edited points joined by a smooth curve through them (else straight lines).
    pub smooth: bool,
    /// The edited path goes back to its first point.
    pub closed: bool,
    #[serde(skip)]
    pub(crate) cache: SamplerCache,
}

impl Default for PathSpec {
    fn default() -> Self {
        PathPreset::Wave.spec()
    }
}

/// The last sampler built (it depends on the frame size and the placement).
#[derive(Default)]
pub(crate) struct SamplerCache(Mutex<Option<(u64, Arc<Sampler>)>>);

impl Clone for SamplerCache {
    fn clone(&self) -> Self {
        SamplerCache(Mutex::new(self.0.lock().ok().and_then(|g| g.clone())))
    }
}
impl PartialEq for SamplerCache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl std::fmt::Debug for SamplerCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SamplerCache")
    }
}

/// A placed path in project pixels, looked up by distance.
#[derive(Debug)]
pub struct Sampler {
    pts: Vec<[f32; 2]>,
    /// Distance from the start at each point; a jump between two lines adds nothing.
    cum: Vec<f32>,
    total: f32,
}

impl Sampler {
    /// Length in project pixels.
    pub fn length(&self) -> f32 {
        self.total
    }

    /// Point and unit direction at `u` (0 = start, 1 = end; clamped).
    pub fn at(&self, u: f32) -> ([f32; 2], [f32; 2]) {
        match self.pts.len() {
            0 => return ([0.0; 2], [1.0, 0.0]),
            1 => return (self.pts[0], [1.0, 0.0]),
            _ => {}
        }
        if self.total <= 0.0 {
            return (self.pts[0], [1.0, 0.0]);
        }
        let d = u.clamp(0.0, 1.0) * self.total;
        // the first point past `d`: the segment before it has a length
        let j = self.cum.partition_point(|c| *c <= d).clamp(1, self.pts.len() - 1);
        let mut i = j - 1;
        // `d` at the very end: the last segment that has a length
        while i > 0 && self.cum[i + 1] - self.cum[i] <= 0.0 {
            i -= 1;
        }
        let (a, b) = (self.pts[i], self.pts[i + 1]);
        let seg = self.cum[i + 1] - self.cum[i];
        let k = if seg > 0.0 { ((d - self.cum[i]) / seg).clamp(0.0, 1.0) } else { 0.0 };
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let l = (dx * dx + dy * dy).sqrt();
        let dir = if l > 0.0 { [dx / l, dy / l] } else { [1.0, 0.0] };
        ([a[0] + dx * k, a[1] + dy * k], dir)
    }
}

impl PathSpec {
    pub fn is_empty(&self) -> bool {
        self.lines.iter().all(|l| l.len() < 2)
    }

    /// The path placed in a `pw` × `ph` frame (cached).
    pub fn sampler(&self, pw: f32, ph: f32) -> Arc<Sampler> {
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            for v in [pw, ph, self.x, self.y, self.scale, self.rotation, self.aspect] {
                v.to_bits().hash(&mut h);
            }
            self.reverse.hash(&mut h);
            // every point: the path editor moves points in the middle
            self.lines.len().hash(&mut h);
            for l in &self.lines {
                l.len().hash(&mut h);
                for p in l {
                    p[0].to_bits().hash(&mut h);
                    p[1].to_bits().hash(&mut h);
                }
            }
            h.finish()
        };
        if let Ok(g) = self.cache.0.lock()
            && let Some((k, s)) = g.as_ref()
            && *k == key
        {
            return s.clone();
        }
        let s = Arc::new(self.build(pw, ph));
        if let Ok(mut g) = self.cache.0.lock() {
            *g = Some((key, s.clone()));
        }
        s
    }

    /// The canvas inside a `pw` × `ph` frame: (left, top, width, height).
    fn canvas(&self, pw: f32, ph: f32) -> [f32; 4] {
        if self.aspect > 0.0 {
            let s = (pw / self.aspect).min(ph);
            let (cw, ch) = (self.aspect * s, s);
            [(pw - cw) / 2.0, (ph - ch) / 2.0, cw, ch]
        } else {
            [0.0, 0.0, pw, ph]
        }
    }

    /// A canvas point (fractions) → frame pixels: fitted in, then moved,
    /// resized and turned around the frame centre.
    pub fn canvas_to_frame(&self, p: [f32; 2], pw: f32, ph: f32) -> [f32; 2] {
        let [l, t, cw, ch] = self.canvas(pw, ph);
        let q = [l + p[0] * cw, t + p[1] * ch];
        let (c, k) = ([pw / 2.0, ph / 2.0], self.scale / 100.0);
        let (s, co) = self.rotation.to_radians().sin_cos();
        let (x, y) = ((q[0] - c[0]) * k, (q[1] - c[1]) * k);
        [c[0] + x * co - y * s + self.x * pw, c[1] + x * s + y * co + self.y * ph]
    }

    /// Frame pixels → a canvas point (the inverse of `canvas_to_frame`).
    pub fn frame_to_canvas(&self, q: [f32; 2], pw: f32, ph: f32) -> [f32; 2] {
        let c = [pw / 2.0, ph / 2.0];
        let k = (self.scale / 100.0).max(1e-4);
        let (x, y) = (q[0] - self.x * pw - c[0], q[1] - self.y * ph - c[1]);
        let (s, co) = (-self.rotation.to_radians()).sin_cos();
        let (rx, ry) = ((x * co - y * s) / k + c[0], (x * s + y * co) / k + c[1]);
        let [l, t, cw, ch] = self.canvas(pw, ph);
        [(rx - l) / cw.max(1e-4), (ry - t) / ch.max(1e-4)]
    }

    /// Turn the path into editable points (once): the drawn line, simplified
    /// to at most `MAX_NODES` points. A drawing with several lines keeps the first.
    pub fn start_editing(&mut self) {
        if !self.nodes.is_empty() {
            return;
        }
        let Some(line) = self.lines.iter().find(|l| l.len() >= 2).cloned() else { return };
        let a = self.edit_aspect();
        // a curve (many points in a row) is edited as a smooth curve through
        // a few points; corners (a zigzag, a line) keep every corner
        self.smooth = line.len() > simplify(&line, a, 0.002).len() * 2;
        let mut tol = if self.smooth { 0.015 } else { 0.002 };
        let mut nodes = simplify(&line, a, tol);
        while nodes.len() > MAX_NODES {
            tol *= 1.5;
            nodes = simplify(&line, a, tol);
        }
        self.closed = nodes.len() > 2 && dist(nodes[0], nodes[nodes.len() - 1], a) < 1e-3;
        if self.closed {
            nodes.pop();
        }
        self.nodes = nodes;
        self.rebuild();
    }

    /// Width / height used to measure the canvas while editing.
    fn edit_aspect(&self) -> f32 {
        if self.aspect > 0.0 { self.aspect } else { 16.0 / 9.0 }
    }

    /// Make `lines` from the edited points.
    pub fn rebuild(&mut self) {
        if self.nodes.len() < 2 {
            return;
        }
        let a = self.edit_aspect();
        let n = &self.nodes;
        let mut out = Vec::new();
        let segs = if self.closed { n.len() } else { n.len() - 1 };
        let at = |i: isize| -> [f32; 2] {
            let len = n.len() as isize;
            let j = if self.closed { i.rem_euclid(len) } else { i.clamp(0, len - 1) };
            let p = n[j as usize];
            [p[0] * a, p[1]]
        };
        for i in 0..segs as isize {
            let (p0, p1, p2, p3) = (at(i - 1), at(i), at(i + 1), at(i + 2));
            let steps = if self.smooth { 16 } else { 1 };
            for k in 0..steps {
                let t = k as f32 / steps as f32;
                let q = if self.smooth { catmull_rom(p0, p1, p2, p3, t) } else { p1 };
                out.push([q[0] / a, q[1]]);
            }
        }
        let last = at(if self.closed { 0 } else { n.len() as isize - 1 });
        out.push([last[0] / a, last[1]]);
        self.lines = vec![out];
    }

    fn build(&self, pw: f32, ph: f32) -> Sampler {
        let place = |p: [f32; 2]| self.canvas_to_frame(p, pw, ph);
        let mut lines: Vec<Vec<[f32; 2]>> = self.lines.iter().filter(|l| l.len() >= 2).map(|l| l.iter().map(|p| place(*p)).collect()).collect();
        if self.reverse {
            lines.reverse();
            for l in &mut lines {
                l.reverse();
            }
        }
        let mut pts = Vec::new();
        let mut cum = Vec::new();
        let mut total = 0.0f32;
        for l in lines {
            for (i, p) in l.into_iter().enumerate() {
                if i > 0
                    && let Some(q) = pts.last()
                {
                    let q: &[f32; 2] = q;
                    total += ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2)).sqrt();
                }
                pts.push(p);
                cum.push(total);
            }
        }
        Sampler { pts, cum, total }
    }
}

/// Most points the editor makes from a drawn line.
pub const MAX_NODES: usize = 48;

fn dist(a: [f32; 2], b: [f32; 2], aspect: f32) -> f32 {
    (((a[0] - b[0]) * aspect).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

/// Fewer points along the same line (Douglas–Peucker), within `tol` of it
/// (canvas heights; x is measured with the canvas' `aspect`).
pub fn simplify(pts: &[[f32; 2]], aspect: f32, tol: f32) -> Vec<[f32; 2]> {
    if pts.len() <= 2 {
        return pts.to_vec();
    }
    fn rec(p: &[[f32; 2]], a: f32, tol: f32, keep: &mut Vec<bool>, i0: usize, i1: usize) {
        let (s, e) = ([p[i0][0] * a, p[i0][1]], [p[i1][0] * a, p[i1][1]]);
        let (dx, dy) = (e[0] - s[0], e[1] - s[1]);
        let l2 = dx * dx + dy * dy;
        let (mut far, mut at) = (0.0, i0);
        for (i, q) in p.iter().enumerate().take(i1).skip(i0 + 1) {
            let q = [q[0] * a, q[1]];
            let d = if l2 > 0.0 {
                let t = (((q[0] - s[0]) * dx + (q[1] - s[1]) * dy) / l2).clamp(0.0, 1.0);
                ((q[0] - s[0] - t * dx).powi(2) + (q[1] - s[1] - t * dy).powi(2)).sqrt()
            } else {
                ((q[0] - s[0]).powi(2) + (q[1] - s[1]).powi(2)).sqrt()
            };
            if d > far {
                (far, at) = (d, i);
            }
        }
        if far > tol {
            keep[at] = true;
            rec(p, a, tol, keep, i0, at);
            rec(p, a, tol, keep, at, i1);
        }
    }
    let mut keep = vec![false; pts.len()];
    keep[0] = true;
    keep[pts.len() - 1] = true;
    rec(pts, aspect, tol, &mut keep, 0, pts.len() - 1);
    pts.iter().zip(keep).filter(|(_, k)| *k).map(|(p, _)| *p).collect()
}

/// A point on the Catmull–Rom curve from `p1` to `p2` (passes through every point).
fn catmull_rom(p0: [f32; 2], p1: [f32; 2], p2: [f32; 2], p3: [f32; 2], t: f32) -> [f32; 2] {
    let (t2, t3) = (t * t, t * t * t);
    let f = |a: f32, b: f32, c: f32, d: f32| 0.5 * (2.0 * b + (c - a) * t + (2.0 * a - 5.0 * b + 4.0 * c - d) * t2 + (3.0 * b - a - 3.0 * c + d) * t3);
    [f(p0[0], p1[0], p2[0], p3[0]), f(p0[1], p1[1], p2[1], p3[1])]
}

// ------------------------------------------------------------------ presets

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PathPreset {
    Line,
    Wave,
    Arc,
    Circle,
    Spiral,
    Infinity,
    Zigzag,
    Heart,
}

impl PathPreset {
    pub const ALL: [PathPreset; 8] =
        [PathPreset::Line, PathPreset::Wave, PathPreset::Arc, PathPreset::Circle, PathPreset::Spiral, PathPreset::Infinity, PathPreset::Zigzag, PathPreset::Heart];

    pub fn label(self) -> &'static str {
        match self {
            PathPreset::Line => "Line",
            PathPreset::Wave => "Wave",
            PathPreset::Arc => "Arc",
            PathPreset::Circle => "Circle",
            PathPreset::Spiral => "Spiral",
            PathPreset::Infinity => "Figure eight",
            PathPreset::Zigzag => "Zigzag",
            PathPreset::Heart => "Heart",
        }
    }

    /// The preset on a 16:9 canvas.
    pub fn spec(self) -> PathSpec {
        const A: f32 = 16.0 / 9.0;
        // canvas units (x 0..A, y 0..1) → fractions
        let pt = |x: f32, y: f32| [x / A, y];
        let curve = |n: usize, f: &dyn Fn(f32) -> (f32, f32)| -> Vec<[f32; 2]> {
            (0..=n).map(|i| {
                let (x, y) = f(i as f32 / n as f32);
                pt(x, y)
            }).collect()
        };
        use std::f32::consts::{PI, TAU};
        let line = match self {
            PathPreset::Line => vec![pt(0.1 * A, 0.5), pt(0.9 * A, 0.5)],
            PathPreset::Wave => curve(160, &|u| (A * (0.08 + 0.84 * u), 0.5 - 0.18 * (u * TAU * 2.0).sin())),
            PathPreset::Arc => curve(120, &|u| {
                let a = PI + u * PI;
                (A / 2.0 + a.cos() * 0.7, 0.8 + a.sin() * 0.55)
            }),
            PathPreset::Circle => curve(180, &|u| {
                let a = -PI / 2.0 + u * TAU;
                (A / 2.0 + a.cos() * 0.35, 0.5 + a.sin() * 0.35)
            }),
            PathPreset::Spiral => curve(300, &|u| {
                let a = u * TAU * 3.0;
                let r = 0.02 + 0.4 * u;
                (A / 2.0 + a.cos() * r, 0.5 + a.sin() * r)
            }),
            PathPreset::Infinity => curve(240, &|u| {
                let a = u * TAU;
                let d = 1.0 + a.sin().powi(2);
                (A / 2.0 + 0.7 * a.cos() / d, 0.5 + 0.7 * a.sin() * a.cos() / d)
            }),
            PathPreset::Zigzag => (0..=8).map(|i| pt(A * (0.08 + 0.84 * i as f32 / 8.0), if i % 2 == 0 { 0.62 } else { 0.38 })).collect(),
            PathPreset::Heart => curve(200, &|u| {
                let a = u * TAU;
                let x = 16.0 * a.sin().powi(3);
                let y = 13.0 * a.cos() - 5.0 * (2.0 * a).cos() - 2.0 * (3.0 * a).cos() - (4.0 * a).cos();
                (A / 2.0 + x * 0.022, 0.47 - y * 0.022)
            }),
        };
        PathSpec { name: self.label().into(), source: None, lines: vec![line], aspect: A, x: 0.0, y: 0.0, scale: 100.0, rotation: 0.0, reverse: false, nodes: vec![], smooth: true, closed: false, cache: SamplerCache::default() }
    }
}

// ---------------------------------------------------------------------- SVG

/// Whether an SVG name marks the guide line: "path", "path-2", "Path 1",
/// "motion_path", "particles.path"… but not Inkscape's own `path1234`.
pub fn is_path_name(s: &str) -> bool {
    let l = s.trim().to_lowercase();
    let sep = |c: char| matches!(c, '-' | '_' | ' ' | '.' | ':');
    l == "path" || l.strip_prefix("path").is_some_and(|r| r.starts_with(sep)) || l.strip_suffix("path").is_some_and(|r| r.ends_with(sep))
}

/// The ids of the elements named as the path, in document order.
fn named_ids(doc: &roxmltree::Document) -> Vec<String> {
    let mut out = Vec::new();
    for n in doc.descendants().filter(|n| n.is_element()) {
        let named = n.attributes().any(|a| matches!(a.name(), "id" | "label" | "data-name") && is_path_name(a.value()));
        let titled = n.children().any(|c| c.has_tag_name("title") && c.text().is_some_and(is_path_name));
        if (named || titled)
            && let Some(id) = n.attribute("id")
        {
            out.push(id.to_string());
        }
    }
    out
}

/// A path from an SVG drawing: the element named **path** (a line, a shape or
/// a group of them), else the drawing's first line. Also says which was used.
pub fn from_svg(file: &Path) -> Result<(PathSpec, String), String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("Can't read {}: {e}", file.display()))?;
    let doc = roxmltree::Document::parse(&text).map_err(|e| format!("Not a valid SVG: {e}"))?;
    let ids = named_ids(&doc);
    // a guide line is often hidden or has no stroke: make the named ones drawable
    // so the SVG reader keeps them
    let mut data = text.clone();
    if !ids.is_empty()
        && let Some(close) = {
            let svg = doc.root_element().range().start;
            data[svg..].find('>').map(|i| svg + i + 1)
        }
    {
        let sel: Vec<String> = ids.iter().map(|i| format!("#{}", css_escape(i))).collect();
        let css = format!("<style>{} {{ display: inline !important; visibility: visible !important; stroke: #000 !important; stroke-width: 1 !important; opacity: 1 !important; }}</style>", sel.join(", "));
        data.insert_str(close, &css);
    }
    let tree = resvg::usvg::Tree::from_data(data.as_bytes(), &resvg::usvg::Options::default(), &resvg::usvg::Resolvers::default()).map_err(|e| format!("Not a valid SVG: {e}"))?;
    let size = tree.size();
    let (sw, sh) = (size.width().max(1e-3), size.height().max(1e-3));
    let mut lines = Vec::new();
    let mut used = String::new();
    for id in &ids {
        if let Some(node) = tree.node_by_id(id) {
            collect(node, sw, sh, &mut lines);
            if !lines.is_empty() {
                used = format!("the line named “{id}”");
                break;
            }
        }
    }
    if lines.is_empty() {
        first_line(tree.root(), sw, sh, &mut lines);
        if lines.is_empty() {
            return Err("The SVG has no line to follow.".into());
        }
        used = "the drawing's first line (none is named “path”)".into();
    }
    let name = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "SVG path".into());
    let spec = PathSpec { name, source: Some(file.to_path_buf()), lines, aspect: sw / sh, ..PathPreset::Line.spec() };
    Ok((spec, used))
}

fn css_escape(id: &str) -> String {
    id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c.to_string() } else { format!("\\{:x} ", c as u32) }).collect()
}

fn first_line(g: &resvg::usvg::Group, sw: f32, sh: f32, out: &mut Vec<Vec<[f32; 2]>>) {
    for n in g.children() {
        if !out.is_empty() {
            return;
        }
        match n {
            resvg::usvg::Node::Group(g) => first_line(g, sw, sh, out),
            resvg::usvg::Node::Path(_) => collect(n, sw, sh, out),
            _ => {}
        }
    }
}

/// Every line of `node` (all the lines of a group), flattened, as fractions of the canvas.
fn collect(node: &resvg::usvg::Node, sw: f32, sh: f32, out: &mut Vec<Vec<[f32; 2]>>) {
    use resvg::tiny_skia::PathSegment;
    match node {
        resvg::usvg::Node::Group(g) => {
            for c in g.children() {
                collect(c, sw, sh, out);
            }
        }
        resvg::usvg::Node::Path(p) => {
            let ts = p.abs_transform();
            let map = |x: f32, y: f32| [(ts.sx * x + ts.kx * y + ts.tx) / sw, (ts.ky * x + ts.sy * y + ts.ty) / sh];
            let mut cur: Vec<[f32; 2]> = Vec::new();
            let mut start = [0.0f32; 2];
            let mut last = [0.0f32; 2];
            let flush = |cur: &mut Vec<[f32; 2]>, out: &mut Vec<Vec<[f32; 2]>>| {
                if cur.len() >= 2 {
                    out.push(std::mem::take(cur));
                } else {
                    cur.clear();
                }
            };
            for seg in p.data().segments() {
                match seg {
                    PathSegment::MoveTo(a) => {
                        flush(&mut cur, out);
                        start = [a.x, a.y];
                        last = start;
                        cur.push(map(a.x, a.y));
                    }
                    PathSegment::LineTo(a) => {
                        last = [a.x, a.y];
                        cur.push(map(a.x, a.y));
                    }
                    PathSegment::QuadTo(b, c) => {
                        let n = steps(&[last, [b.x, b.y], [c.x, c.y]]);
                        for i in 1..=n {
                            let t = i as f32 / n as f32;
                            let u = 1.0 - t;
                            let x = u * u * last[0] + 2.0 * u * t * b.x + t * t * c.x;
                            let y = u * u * last[1] + 2.0 * u * t * b.y + t * t * c.y;
                            cur.push(map(x, y));
                        }
                        last = [c.x, c.y];
                    }
                    PathSegment::CubicTo(b, c, d) => {
                        let n = steps(&[last, [b.x, b.y], [c.x, c.y], [d.x, d.y]]);
                        for i in 1..=n {
                            let t = i as f32 / n as f32;
                            let u = 1.0 - t;
                            let x = u * u * u * last[0] + 3.0 * u * u * t * b.x + 3.0 * u * t * t * c.x + t * t * t * d.x;
                            let y = u * u * u * last[1] + 3.0 * u * u * t * b.y + 3.0 * u * t * t * c.y + t * t * t * d.y;
                            cur.push(map(x, y));
                        }
                        last = [d.x, d.y];
                    }
                    PathSegment::Close => {
                        if last != start {
                            cur.push(map(start[0], start[1]));
                        }
                        last = start;
                    }
                }
            }
            flush(&mut cur, out);
        }
        _ => {}
    }
}

/// How many straight pieces a curve becomes (by its control polygon's length).
fn steps(p: &[[f32; 2]]) -> usize {
    let l: f32 = p.windows(2).map(|w| ((w[1][0] - w[0][0]).powi(2) + (w[1][1] - w[0][1]).powi(2)).sqrt()).sum();
    ((l / 4.0).ceil() as usize).clamp(4, 64)
}

// -------------------------------------------------------------- motion path

/// How progress along a path speeds up and slows down: the keyframe curves
/// (Linear, Ease In, Ease Out, Easy Ease, Overshoot, Bounce, Elastic). The
/// names match the earlier path-only list, so saved projects keep their curve.
pub use crate::keyframe::Easing as PathEase;

/// Something (a clip, a motion-graphics layer) travelling along a path.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MotionPath {
    pub path: PathSpec,
    /// Where along the path it starts and ends, percent.
    pub start: f32,
    pub end: f32,
    /// Seconds before it sets off.
    pub delay: f32,
    /// Seconds to get from start to end (0 = the clip's whole length).
    pub duration: f32,
    pub ease: PathEase,
    /// Turn with the path.
    pub orient: bool,
    /// Start again at the end (else it stays at the end).
    pub repeat: bool,
}

impl Default for MotionPath {
    fn default() -> Self {
        Self { path: PathSpec::default(), start: 0.0, end: 100.0, delay: 0.0, duration: 0.0, ease: PathEase::EaseInOut, orient: false, repeat: false }
    }
}

impl MotionPath {
    /// Distance along the path (0..1) at local time `t` of something `length` seconds long.
    pub fn progress(&self, t: f32, length: f32) -> f32 {
        let dur = if self.duration > 0.0 { self.duration } else { (length - self.delay).max(1e-3) };
        let mut k = (t - self.delay) / dur.max(1e-3);
        if self.repeat && k > 0.0 {
            k = k.fract();
        }
        let k = self.ease.apply(k.clamp(0.0, 1.0));
        let (a, b) = (self.start / 100.0, self.end / 100.0);
        (a + (b - a) * k).clamp(0.0, 1.0)
    }

    /// Position (project pixels) and, when it turns with the path, the angle
    /// to add (degrees), at local time `t`.
    pub fn at(&self, t: f32, length: f32, pw: f32, ph: f32) -> ([f32; 2], f32) {
        let s = self.path.sampler(pw, ph);
        let u = self.progress(t, length);
        let (p, d) = s.at(u);
        (p, if self.orient { d[1].atan2(d[0]).to_degrees() } else { 0.0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sampler_goes_by_distance() {
        // an L: 300 px right, then 100 px down, with uneven points
        let spec = PathSpec { lines: vec![vec![[0.0, 0.0], [0.1, 0.0], [0.3, 0.0], [0.3, 0.1]]], aspect: 0.0, ..PathPreset::Line.spec() };
        let s = spec.sampler(1000.0, 1000.0);
        assert!((s.length() - 400.0).abs() < 1e-3);
        let (p, d) = s.at(0.5);
        assert!((p[0] - 200.0).abs() < 1e-3 && p[1].abs() < 1e-3 && d == [1.0, 0.0]);
        let (p, d) = s.at(1.0);
        assert!((p[0] - 300.0).abs() < 1e-3 && (p[1] - 100.0).abs() < 1e-3 && (d[1] - 1.0).abs() < 1e-6);
        // two lines: the jump between them is not travelled
        let two = PathSpec { lines: vec![vec![[0.0, 0.0], [0.1, 0.0]], vec![[0.5, 0.5], [0.6, 0.5]]], aspect: 0.0, ..PathPreset::Line.spec() };
        let s = two.sampler(1000.0, 1000.0);
        assert!((s.length() - 200.0).abs() < 1e-3);
        assert!((s.at(0.75).0[0] - 550.0).abs() < 1e-3);
        // reversed, moved and turned
        let r = PathSpec { reverse: true, ..spec.clone() }.sampler(1000.0, 1000.0);
        assert!((r.at(0.0).0[1] - 100.0).abs() < 1e-3);
        let m = PathSpec { x: 0.1, rotation: 90.0, ..spec.clone() }.sampler(1000.0, 1000.0);
        // (0,0) turned 90° around (500,500) is (1000,0), then moved 100 px
        assert!((m.at(0.0).0[0] - 1100.0).abs() < 1e-2 && m.at(0.0).0[1].abs() < 1e-2);
    }

    #[test]
    fn presets_fit_the_frame() {
        for p in PathPreset::ALL {
            let s = p.spec().sampler(1920.0, 1080.0);
            assert!(s.length() > 100.0, "{p:?}");
            for i in 0..=20 {
                let (q, _) = s.at(i as f32 / 20.0);
                assert!((-1.0..=1921.0).contains(&q[0]) && (-1.0..=1081.0).contains(&q[1]), "{p:?} {q:?}");
            }
        }
    }

    #[test]
    fn path_names() {
        for n in ["path", "Path", "path-1", "path 2", "motion_path", "particles.path"] {
            assert!(is_path_name(n), "{n}");
        }
        for n in ["path1234", "mypath", "pathway", "", "line"] {
            assert!(!is_path_name(n), "{n}");
        }
    }

    #[test]
    fn svg_named_path_is_used() {
        let dir = std::env::temp_dir().join(format!("ms-paths-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("guide.svg");
        // a decoy shape first, then the guide: hidden, no stroke, in a moved
        // group, and named by its Inkscape label only
        std::fs::write(
            &f,
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:inkscape="http://www.inkscape.org/namespaces/inkscape" width="200" height="100" viewBox="0 0 200 100">
  <path id="path99" d="M 0 0 L 200 100" stroke="red"/>
  <g transform="translate(10 0)">
    <path id="path12" inkscape:label="path" d="M 0 50 C 50 0 100 100 150 50" fill="none" style="display:none"/>
  </g>
</svg>"#,
        )
        .unwrap();
        let (spec, used) = from_svg(&f).unwrap();
        assert!(used.contains("path12"), "{used}");
        assert!((spec.aspect - 2.0).abs() < 1e-6);
        let s = spec.sampler(400.0, 200.0);
        let (a, _) = s.at(0.0);
        let (b, _) = s.at(1.0);
        assert!((a[0] - 20.0).abs() < 0.5 && (a[1] - 100.0).abs() < 0.5, "{a:?}");
        assert!((b[0] - 320.0).abs() < 0.5 && (b[1] - 100.0).abs() < 0.5, "{b:?}");
        // the middle of the S-curve is on the centre line, the curve goes up first
        assert!((s.at(0.5).0[1] - 100.0).abs() < 2.0);
        assert!(s.at(0.2).0[1] < 95.0);
        // nothing named: the first line
        std::fs::write(&f, r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><line id="line1" x1="0" y1="0" x2="100" y2="100" stroke="black"/></svg>"#).unwrap();
        let (spec, used) = from_svg(&f).unwrap();
        assert!(used.contains("first"));
        assert!((spec.sampler(100.0, 100.0).length() - 141.42).abs() < 0.1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn edited_points_make_the_path() {
        let (pw, ph) = (1920.0, 1080.0);
        // placement round-trips
        let placed = PathSpec { x: 0.1, y: -0.05, scale: 70.0, rotation: 25.0, ..PathPreset::Wave.spec() };
        for p in [[0.2, 0.3], [0.9, 0.7], [0.5, 0.5]] {
            let q = placed.frame_to_canvas(placed.canvas_to_frame(p, pw, ph), pw, ph);
            assert!((q[0] - p[0]).abs() < 1e-4 && (q[1] - p[1]).abs() < 1e-4, "{p:?} → {q:?}");
        }
        // a preset becomes a few editable points that keep its shape
        let mut w = PathPreset::Wave.spec();
        let before = w.sampler(pw, ph);
        w.start_editing();
        assert!((3..=16).contains(&w.nodes.len()), "{}", w.nodes.len());
        assert!(w.smooth);
        let after = w.sampler(pw, ph);
        for i in 0..=20 {
            let (a, b) = (before.at(i as f32 / 20.0).0, after.at(i as f32 / 20.0).0);
            assert!(((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt() < 30.0, "{i}: {a:?} vs {b:?}");
        }
        for p in PathPreset::ALL {
            let mut e = p.spec();
            let s0 = e.sampler(pw, ph);
            e.start_editing();
            let s1 = e.sampler(pw, ph);
            let worst = (0..=100).map(|i| {
                let (a, b) = (s0.at(i as f32 / 100.0).0, s1.at(i as f32 / 100.0).0);
                ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
            }).fold(0.0f32, f32::max);
            eprintln!("{p:?}: {} points, {worst:.1} px", e.nodes.len());
            assert!(worst < 40.0 && e.nodes.len() <= 40, "{p:?}: {} points, {worst} px off", e.nodes.len());
        }
        // straight points: through each, in order
        let mut z = PathSpec { nodes: vec![[0.0, 0.0], [0.5, 0.0], [0.5, 1.0]], smooth: false, aspect: 0.0, ..PathPreset::Line.spec() };
        z.rebuild();
        assert_eq!(z.lines, vec![vec![[0.0, 0.0], [0.5, 0.0], [0.5, 1.0]]]);
        // moving a middle point moves the path (the cache sees it)
        let s1 = z.sampler(100.0, 100.0).at(0.25).0;
        z.nodes[1] = [0.5, 0.2];
        z.rebuild();
        assert_ne!(z.sampler(100.0, 100.0).at(0.25).0, s1);
        // closed: back to the start; smooth: passes through every point
        z.closed = true;
        z.smooth = true;
        z.rebuild();
        let l = &z.lines[0];
        assert_eq!(l.first(), l.last());
        for n in &z.nodes {
            assert!(l.iter().any(|p| (p[0] - n[0]).abs() < 1e-5 && (p[1] - n[1]).abs() < 1e-5));
        }
        // simplify keeps the corners of a zigzag and drops points on its straight runs
        let dense: Vec<[f32; 2]> = (0..=40).map(|i| [i as f32 / 40.0, if i <= 20 { i as f32 / 40.0 } else { (40 - i) as f32 / 40.0 }]).collect();
        let s = simplify(&dense, 1.0, 0.001);
        assert_eq!(s, vec![[0.0, 0.0], [0.5, 0.5], [1.0, 0.0]]);
    }

    #[test]
    fn motion_path_progress() {
        let mp = MotionPath { ease: PathEase::Linear, ..Default::default() };
        assert_eq!(mp.progress(0.0, 4.0), 0.0);
        assert!((mp.progress(1.0, 4.0) - 0.25).abs() < 1e-6);
        assert_eq!(mp.progress(9.0, 4.0), 1.0);
        let rep = MotionPath { ease: PathEase::Linear, duration: 2.0, repeat: true, start: 20.0, end: 60.0, delay: 1.0, ..Default::default() };
        assert!((rep.progress(0.5, 10.0) - 0.2).abs() < 1e-6);
        assert!((rep.progress(2.0, 10.0) - 0.4).abs() < 1e-6);
        assert!((rep.progress(4.0, 10.0) - 0.4).abs() < 1e-6);
    }
}
