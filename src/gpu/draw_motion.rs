//! Motion graphics drawn on the GPU (as `motion::MotionGraphic::render`):
//! the CPU places each copy of each layer (keyframes, repeaters, loops) and
//! the GPU draws them all in one pass, shapes as distance fields and icons
//! from their (cached) pictures. Text copies are drawn as titles on the CPU
//! and blended in order on the GPU.

use super::flow::{Builder, Job, NO, job};
use crate::img::Img;
use crate::motion::{self, MgShape, MotionGraphic};
use eframe::egui_wgpu::wgpu;
use std::sync::Arc;

const REC: usize = 32;

/// One frame of a motion graphic, ready to draw.
pub struct MotionDraw {
    count: usize,
    recs: Vec<f32>,
    /// Icon and text pictures (premultiplied RGBA), one after another.
    atlas: Vec<f32>,
    bg: [f32; 4],
}

impl MotionDraw {
    /// `mg` at `t` into a w × h frame (`scale` output px per design px,
    /// design canvas pw × ph), as `MotionGraphic::render` gets them.
    pub fn new(mg: &MotionGraphic, t: f32, w: usize, h: usize, scale: f32, pw: f32, ph: f32) -> MotionDraw {
        let mut recs = vec![];
        let mut atlas: Vec<f32> = vec![];
        let mut icons: Vec<(*const Img, u32)> = vec![];
        let mut count = 0;
        for it in mg.instances(t, pw, ph) {
            let layer = it.layer;
            let mut r = [0f32; REC];
            let (cx, cy) = (it.pos[0] * scale, it.pos[1] * scale);
            let inv = 1.0 / (it.s * scale);
            r[5..16].copy_from_slice(&[cx, cy, it.rs, it.rc, inv, layer.offset[0], layer.offset[1], it.op, it.trim, layer.additive as u32 as f32, inv.abs()]);
            let (x0, y0, x1, y1) = match &layer.shape {
                MgShape::Text { .. } => {
                    let im = motion::text_layer(&it, w, h, scale, pw, ph);
                    let Some((x0, y0, x1, y1)) = opaque_box(&im) else { continue };
                    r[0] = 7.0;
                    r[25] = f32::from_bits((atlas.len() / 4) as u32);
                    for y in y0..y1 {
                        atlas.extend_from_slice(bytemuck::cast_slice(&im.px[y * w + x0..y * w + x1]));
                    }
                    (x0, y0, x1, y1)
                }
                MgShape::Icon { icon, size } => {
                    let Some((ras, half, rpx, ext)) = motion::icon_geom(layer, *icon, *size, it.s, scale) else { continue };
                    if it.s.abs() < 1e-5 {
                        continue;
                    }
                    let off = match icons.iter().find(|(p, _)| *p == Arc::as_ptr(&ras)) {
                        Some(&(_, o)) => o,
                        None => {
                            let o = (atlas.len() / 4) as u32;
                            atlas.extend_from_slice(bytemuck::cast_slice(&ras.px));
                            icons.push((Arc::as_ptr(&ras), o));
                            o
                        }
                    };
                    r[0] = 6.0;
                    r[25..30].copy_from_slice(&[f32::from_bits(off), ras.w as f32, ras.h as f32, half, rpx]);
                    motion::pixel_box(cx, cy, ext, w, h)
                }
                shape => {
                    let Some((kind, p)) = motion::shape_code(shape) else { continue };
                    r[0] = kind as f32;
                    r[16..20].copy_from_slice(&layer.fill);
                    r[20..24].copy_from_slice(&layer.stroke);
                    r[24] = layer.stroke_width;
                    r[25..28].copy_from_slice(&p);
                    motion::pixel_box(cx, cy, motion::shape_reach(layer, it.s, scale), w, h)
                }
            };
            if x0 >= x1 || y0 >= y1 {
                continue;
            }
            r[1..5].copy_from_slice(&[x0 as f32, y0 as f32, x1 as f32, y1 as f32]);
            recs.extend_from_slice(&r);
            count += 1;
        }
        let bg = if mg.background[3] > 0.0 { crate::img::premul(mg.background) } else { [0.0; 4] };
        MotionDraw { count, recs, atlas, bg }
    }
}

/// The box of `im`'s visible pixels.
fn opaque_box(im: &Img) -> Option<(usize, usize, usize, usize)> {
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
    for (i, p) in im.px.iter().enumerate() {
        if p[3] > 1e-6 {
            let (x, y) = (i % im.w, i / im.w);
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x + 1);
            y1 = y1.max(y + 1);
        }
    }
    (x0 < x1).then_some((x0, y0, x1, y1))
}

pub(super) fn prepare(dev: &wgpu::Device, queue: &wgpu::Queue, cache: &mut super::flow::Progs, m: &MotionDraw, (w, h): (usize, usize)) -> Option<Job> {
    let n = w * h;
    // buffers in size steps so a running animation keeps its program
    let rcap = m.count.max(16).next_power_of_two();
    let acap = (m.atlas.len() / 4).max(4096).next_power_of_two();
    if acap * 16 > 1 << 30 {
        return None;
    }
    let mut bd = Builder::default();
    let (rb, ab) = (bd.buf(rcap * REC), bd.buf(acap * 4));
    let out = bd.buf(4 * n);
    let b = |v: f32| v.to_bits();
    let p = [w as u32, h as u32, m.count as u32, b(m.bg[0]), b(m.bg[1]), b(m.bg[2]), b(m.bg[3])];
    bd.step("mg", &p, [rb, NO, ab, NO], out, n);
    let mut uploads = vec![(rb, m.recs.clone())];
    if !m.atlas.is_empty() {
        uploads.push((ab, m.atlas.clone()));
    }
    Some(job(dev, queue, cache, format!("motion {w}x{h} {rcap} {acap}"), bd, (w, h), None, out, uploads, |_| {}))
}
