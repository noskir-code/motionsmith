//! Clip masks (After Effects masks / Resolve power windows).
//!
//! Masks live in the clip's *source* space (0..1 of the layer), so they move,
//! scale and rotate with the layer. Several masks combine with Add / Subtract
//! / Intersect / Difference modes, each with feather, expansion and opacity.

use crate::img::Img;
use crate::keyframe::Anim;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum MaskKind {
    #[default]
    Rectangle,
    Ellipse,
    /// Free polygon drawn with the pen tool.
    Pen,
}

impl MaskKind {
    pub fn label(self) -> &'static str {
        match self {
            MaskKind::Rectangle => "Rectangle",
            MaskKind::Ellipse => "Ellipse",
            MaskKind::Pen => "Pen (polygon)",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum MaskMode {
    #[default]
    Add,
    Subtract,
    Intersect,
    Difference,
}

impl MaskMode {
    pub const ALL: [MaskMode; 4] = [MaskMode::Add, MaskMode::Subtract, MaskMode::Intersect, MaskMode::Difference];
    pub fn label(self) -> &'static str {
        match self {
            MaskMode::Add => "Add",
            MaskMode::Subtract => "Subtract",
            MaskMode::Intersect => "Intersect",
            MaskMode::Difference => "Difference",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mask {
    pub name: String,
    pub kind: MaskKind,
    pub mode: MaskMode,
    pub enabled: bool,
    pub invert: bool,
    /// Rectangle / ellipse centre, or pen-path offset (layer-relative 0..1).
    pub x: Anim,
    pub y: Anim,
    /// Rectangle / ellipse size, or pen-path scale (1 = as drawn).
    pub w: Anim,
    pub h: Anim,
    /// Degrees.
    pub rotation: Anim,
    /// Corner roundness for rectangles (0..1).
    pub roundness: f32,
    /// Pen path points, layer-relative (0..1).
    pub points: Vec<[f32; 2]>,
    /// Soft edge in layer pixels.
    pub feather: Anim,
    /// Grow (+) or shrink (−) the shape, layer pixels.
    pub expansion: Anim,
    /// Percent.
    pub opacity: Anim,
}

impl Default for Mask {
    fn default() -> Self {
        Self {
            name: "Mask".into(),
            kind: MaskKind::Ellipse,
            mode: MaskMode::Add,
            enabled: true,
            invert: false,
            x: Anim::new(0.5),
            y: Anim::new(0.5),
            w: Anim::new(0.5),
            h: Anim::new(0.5),
            rotation: Anim::new(0.0),
            roundness: 0.0,
            points: Vec::new(),
            feather: Anim::new(20.0),
            expansion: Anim::new(0.0),
            opacity: Anim::new(100.0),
        }
    }
}

impl Mask {
    pub fn new(kind: MaskKind) -> Self {
        let mut m = Self { kind, ..Default::default() };
        match kind {
            MaskKind::Rectangle => m.name = "Rectangle".into(),
            MaskKind::Ellipse => m.name = "Ellipse".into(),
            MaskKind::Pen => {
                m.name = "Pen".into();
                m.x = Anim::new(0.0);
                m.y = Anim::new(0.0);
                m.w = Anim::new(1.0);
                m.h = Anim::new(1.0);
            }
        }
        m
    }

    pub fn animated(&self) -> bool {
        [&self.x, &self.y, &self.w, &self.h, &self.rotation, &self.feather, &self.expansion, &self.opacity].iter().any(|a| a.animated())
    }

    pub fn anims_mut(&mut self) -> [&mut Anim; 8] {
        [&mut self.x, &mut self.y, &mut self.w, &mut self.h, &mut self.rotation, &mut self.feather, &mut self.expansion, &mut self.opacity]
    }

    /// Pen points transformed by offset / scale (layer-relative 0..1).
    pub fn path(&self, local: f64) -> Vec<[f32; 2]> {
        let (ox, oy, sx, sy) = (self.x.eval(local), self.y.eval(local), self.w.eval(local), self.h.eval(local));
        let rot = self.rotation.eval(local).to_radians();
        let (s, c) = rot.sin_cos();
        let n = self.points.len().max(1) as f32;
        let (cx, cy) = (self.points.iter().map(|p| p[0]).sum::<f32>() / n, self.points.iter().map(|p| p[1]).sum::<f32>() / n);
        self.points
            .iter()
            .map(|p| {
                let (dx, dy) = ((p[0] - cx) * sx, (p[1] - cy) * sy);
                [cx + dx * c - dy * s + ox, cy + dx * s + dy * c + oy]
            })
            .collect()
    }

    /// Outline in layer-relative coordinates (for drawing in the viewer).
    pub fn outline(&self, local: f64) -> Vec<[f32; 2]> {
        match self.kind {
            MaskKind::Pen => self.path(local),
            MaskKind::Rectangle | MaskKind::Ellipse => {
                let (cx, cy) = (self.x.eval(local), self.y.eval(local));
                let (hw, hh) = (self.w.eval(local) / 2.0, self.h.eval(local) / 2.0);
                let rot = self.rotation.eval(local).to_radians();
                let (s, c) = rot.sin_cos();
                let pts: Vec<[f32; 2]> = if self.kind == MaskKind::Rectangle {
                    vec![[-hw, -hh], [hw, -hh], [hw, hh], [-hw, hh]]
                } else {
                    (0..48).map(|i| {
                        let a = i as f32 / 48.0 * std::f32::consts::TAU;
                        [a.cos() * hw, a.sin() * hh]
                    }).collect()
                };
                pts.into_iter().map(|[x, y]| [cx + x * c - y * s, cy + x * s + y * c]).collect()
            }
        }
    }

    /// Coverage (0..1) of this mask alone for a `w`×`h` layer image.
    fn coverage(&self, w: usize, h: usize, local: f64, px_scale: f32) -> Vec<f32> {
        let (fw, fh) = (w as f32, h as f32);
        let feather = (self.feather.eval(local).max(0.0) * px_scale).max(0.6);
        let expand = self.expansion.eval(local) * px_scale;
        let opacity = (self.opacity.eval(local) / 100.0).clamp(0.0, 1.0);
        let kind = self.kind;
        let rot = self.rotation.eval(local).to_radians();
        let (rs, rc) = (-rot).sin_cos();
        let (cx, cy) = (self.x.eval(local) * fw, self.y.eval(local) * fh);
        let (hw, hh) = ((self.w.eval(local) * fw / 2.0).abs().max(0.5), (self.h.eval(local) * fh / 2.0).abs().max(0.5));
        let round = self.roundness.clamp(0.0, 1.0) * hw.min(hh);
        let poly: Vec<[f32; 2]> = if kind == MaskKind::Pen { self.path(local).iter().map(|p| [p[0] * fw, p[1] * fh]).collect() } else { Vec::new() };
        let invert = self.invert;
        let mut out = vec![0f32; w * h];
        out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for (x, o) in row.iter_mut().enumerate() {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let d = match kind {
                    MaskKind::Rectangle | MaskKind::Ellipse => {
                        let dx = px - cx;
                        let dy = py - cy;
                        let lx = dx * rc - dy * rs;
                        let ly = dx * rs + dy * rc;
                        if kind == MaskKind::Rectangle {
                            let qx = lx.abs() - (hw - round);
                            let qy = ly.abs() - (hh - round);
                            (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - round
                        } else {
                            let k = ((lx / hw).powi(2) + (ly / hh).powi(2)).sqrt();
                            (k - 1.0) * hw.min(hh)
                        }
                    }
                    MaskKind::Pen => poly_sdf(&poly, px, py),
                };
                let d = d - expand;
                let m = (0.5 - d / feather).clamp(0.0, 1.0);
                let mut c = m * m * (3.0 - 2.0 * m);
                if invert {
                    c = 1.0 - c;
                }
                *o = c * opacity;
            }
        });
        out
    }
}

/// Signed distance to a closed polygon (negative inside).
fn poly_sdf(poly: &[[f32; 2]], x: f32, y: f32) -> f32 {
    if poly.len() < 3 {
        return 1e6;
    }
    let mut d2 = f32::MAX;
    let mut inside = false;
    let n = poly.len();
    let mut j = n - 1;
    for i in 0..n {
        let (a, b) = (poly[i], poly[j]);
        let (ex, ey) = (b[0] - a[0], b[1] - a[1]);
        let (wx, wy) = (x - a[0], y - a[1]);
        let t = ((wx * ex + wy * ey) / (ex * ex + ey * ey).max(1e-9)).clamp(0.0, 1.0);
        let (dx, dy) = (wx - ex * t, wy - ey * t);
        d2 = d2.min(dx * dx + dy * dy);
        if (a[1] > y) != (b[1] > y) && x < (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]) + a[0] {
            inside = !inside;
        }
        j = i;
    }
    let d = d2.sqrt();
    if inside { -d } else { d }
}

/// Combine masks and multiply them into the image (premultiplied alpha).
/// `px_scale` converts layer pixels (natural size) to image pixels.
pub fn apply(masks: &[Mask], img: &mut Img, local: f64, px_scale: f32) {
    let active: Vec<&Mask> = masks.iter().filter(|m| m.enabled && (m.kind != MaskKind::Pen || m.points.len() >= 3)).collect();
    if active.is_empty() {
        return;
    }
    let (w, h) = (img.w, img.h);
    // AE behaviour: if the first mask subtracts, start from full coverage
    let start = if matches!(active[0].mode, MaskMode::Subtract | MaskMode::Intersect) { 1.0 } else { 0.0 };
    let mut acc = vec![start; w * h];
    for m in active {
        let c = m.coverage(w, h, local, px_scale);
        let mode = m.mode;
        acc.par_iter_mut().zip(c.par_iter()).for_each(|(a, c)| {
            *a = match mode {
                MaskMode::Add => *a + c - *a * c,
                MaskMode::Subtract => *a * (1.0 - c),
                MaskMode::Intersect => *a * c,
                MaskMode::Difference => (*a - c).abs(),
            };
        });
    }
    img.px.par_iter_mut().zip(acc.par_iter()).for_each(|(p, a)| {
        for ch in p.iter_mut() {
            *ch *= a;
        }
    });
}

/// The masks as records for the GPU compositor (`coverage` in
/// compose.wgsl), for a `w`×`h` layer image. Four `vec4`s per mask, then
/// the pen points two per `vec4`; point offsets are relative to the start.
/// Returns the number of masks (0 when none is active) and the records.
pub fn gpu_records(masks: &[Mask], w: usize, h: usize, local: f64, px_scale: f32) -> (u32, Vec<[f32; 4]>) {
    let active: Vec<&Mask> = masks.iter().filter(|m| m.enabled && (m.kind != MaskKind::Pen || m.points.len() >= 3)).collect();
    if active.is_empty() {
        return (0, Vec::new());
    }
    let start = if matches!(active[0].mode, MaskMode::Subtract | MaskMode::Intersect) { 1.0 } else { 0.0 };
    let (fw, fh) = (w as f32, h as f32);
    let mut out = Vec::with_capacity(active.len() * 4);
    let mut points: Vec<[f32; 4]> = Vec::new();
    let base = active.len() * 4;
    for m in &active {
        let feather = (m.feather.eval(local).max(0.0) * px_scale).max(0.6);
        let expand = m.expansion.eval(local) * px_scale;
        let opacity = (m.opacity.eval(local) / 100.0).clamp(0.0, 1.0);
        let rot = m.rotation.eval(local).to_radians();
        let (rs, rc) = (-rot).sin_cos();
        let (cx, cy) = (m.x.eval(local) * fw, m.y.eval(local) * fh);
        let (hw, hh) = ((m.w.eval(local) * fw / 2.0).abs().max(0.5), (m.h.eval(local) * fh / 2.0).abs().max(0.5));
        let round = m.roundness.clamp(0.0, 1.0) * hw.min(hh);
        let kind = match m.kind {
            MaskKind::Rectangle => 0.0,
            MaskKind::Ellipse => 1.0,
            MaskKind::Pen => 2.0,
        };
        let mode = match m.mode {
            MaskMode::Add => 0.0,
            MaskMode::Subtract => 1.0,
            MaskMode::Intersect => 2.0,
            MaskMode::Difference => 3.0,
        };
        let (off, n) = if m.kind == MaskKind::Pen {
            let off = base + points.len();
            let path: Vec<[f32; 2]> = m.path(local).iter().map(|p| [p[0] * fw, p[1] * fh]).collect();
            for pair in path.chunks(2) {
                let b = pair.get(1).copied().unwrap_or([0.0; 2]);
                points.push([pair[0][0], pair[0][1], b[0], b[1]]);
            }
            (off, path.len())
        } else {
            (0, 0)
        };
        out.push([kind, mode, m.invert as u8 as f32, opacity]);
        out.push([cx, cy, hw, hh]);
        out.push([rs, rc, round, feather]);
        out.push([expand, off as f32, n as f32, start]);
    }
    out.extend(points);
    (active.len() as u32, out)
}

/// Ready-made masks for the Mask creator.
pub fn presets() -> Vec<(&'static str, Vec<Mask>)> {
    let mut vignette = Mask::new(MaskKind::Ellipse);
    vignette.name = "Soft oval".into();
    vignette.w = Anim::new(0.9);
    vignette.h = Anim::new(0.9);
    vignette.feather = Anim::new(160.0);
    let mut circle = Mask::new(MaskKind::Ellipse);
    circle.name = "Circle crop".into();
    circle.w = Anim::new(0.5625);
    circle.h = Anim::new(1.0);
    circle.feather = Anim::new(2.0);
    let mut left = Mask::new(MaskKind::Rectangle);
    left.name = "Left half".into();
    left.x = Anim::new(0.25);
    left.w = Anim::new(0.5);
    left.h = Anim::new(1.0);
    left.feather = Anim::new(1.0);
    let mut rounded = Mask::new(MaskKind::Rectangle);
    rounded.name = "Rounded corners".into();
    rounded.w = Anim::new(1.0);
    rounded.h = Anim::new(1.0);
    rounded.roundness = 0.15;
    rounded.feather = Anim::new(1.0);
    let mut diag = Mask::new(MaskKind::Pen);
    diag.name = "Diagonal split".into();
    diag.points = vec![[0.0, 0.0], [0.65, 0.0], [0.35, 1.0], [0.0, 1.0]];
    diag.feather = Anim::new(2.0);
    let mut wipe = Mask::new(MaskKind::Rectangle);
    wipe.name = "Wipe reveal (animated)".into();
    wipe.x.toggle_stopwatch(0.0);
    wipe.x.set_key(0.0, -0.5);
    wipe.x.set_key(1.5, 0.5);
    wipe.w = Anim::new(1.0);
    wipe.h = Anim::new(1.0);
    wipe.feather = Anim::new(80.0);
    let mut spot = Mask::new(MaskKind::Ellipse);
    spot.name = "Spotlight cut-out".into();
    spot.invert = true;
    spot.w = Anim::new(0.35);
    spot.h = Anim::new(0.6);
    spot.feather = Anim::new(60.0);
    vec![
        ("Soft oval (vignette)", vec![vignette]),
        ("Circle crop", vec![circle]),
        ("Rounded corners", vec![rounded]),
        ("Split screen — left half", vec![left]),
        ("Diagonal split", vec![diag]),
        ("Wipe reveal (animated)", vec![wipe]),
        ("Spotlight cut-out (inverted)", vec![spot]),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_combine() {
        let mut img = Img::filled(40, 40, [1.0; 4]);
        let mut a = Mask::new(MaskKind::Rectangle);
        a.w = Anim::new(1.0);
        a.h = Anim::new(1.0);
        a.feather = Anim::new(0.0);
        let mut b = Mask::new(MaskKind::Ellipse);
        b.mode = MaskMode::Subtract;
        b.w = Anim::new(0.5);
        b.h = Anim::new(0.5);
        b.feather = Anim::new(0.0);
        apply(&[a, b], &mut img, 0.0, 1.0);
        assert!(img.get(20, 20)[3] < 0.05, "centre subtracted");
        assert!(img.get(2, 2)[3] > 0.95, "corner kept");
    }

    #[test]
    fn pen_polygon_inside() {
        let mut img = Img::filled(40, 40, [1.0; 4]);
        let mut p = Mask::new(MaskKind::Pen);
        p.points = vec![[0.1, 0.1], [0.9, 0.1], [0.9, 0.5], [0.1, 0.5]];
        p.feather = Anim::new(0.0);
        apply(&[p], &mut img, 0.0, 1.0);
        assert!(img.get(20, 10)[3] > 0.95);
        assert!(img.get(20, 35)[3] < 0.05);
    }
}
