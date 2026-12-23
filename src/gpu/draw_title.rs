//! Titles drawn on the GPU (GPU mode): the same steps as
//! `text::render_title`. The CPU lays the letters out and rasterises them
//! into a coverage mask (fonts are read there); bold, outline, the box,
//! shadow, glow, gradient fill, blur and opacity are kernels in `flow.wgsl`.
//! A picture box (`BoxShape::Custom`) is drawn on the CPU, only its region.

use super::flow::{Builder, Job, NO, job};
use crate::img::Img;
use crate::model::{BoxShape, TitleData};
use crate::text::TitleAnimState;
use eframe::egui_wgpu::wgpu;

/// One state of a title, ready for the GPU.
pub struct TitleDraw {
    t: TitleData,
    scale: f32,
    /// Blur of the animation (`TitleAnimState::blur`).
    blur: f32,
    /// The letters' coverage in `bbox` (bw × bh).
    mask: Vec<f32>,
    bbox: (usize, usize, usize, usize),
    px_size: f32,
    left: f32,
    top: f32,
    block_w: f32,
    block_h: f32,
    /// A picture box drawn on the CPU: its region (x0, y0, w, h) and pixels.
    pic_box: Option<(usize, usize, usize, usize, Vec<f32>)>,
}

/// Where `draw_box` draws for a box `rect` (x0, x1, y0, y1).
fn box_region(t: &TitleData, rect: [f32; 4], scale: f32, (w, h): (usize, usize)) -> (usize, usize, usize, usize) {
    let [bxa, bya, bxb, byb] = rect;
    let (hw, hh) = (((bxb - bxa) / 2.0).max(1.0), ((byb - bya) / 2.0).max(1.0));
    let bw = t.box_border * scale;
    let ext = if matches!(t.box_shape, BoxShape::Burst | BoxShape::Shout) { hh * 2.4 + hw * 0.6 } else { hh * 2.4 } + bw + 2.0;
    let x0 = ((bxa - ext).floor().max(0.0)) as usize;
    let x1 = ((bxb + ext).ceil().max(0.0) as usize).min(w);
    let y0 = ((bya - ext).floor().max(0.0)) as usize;
    let y1 = ((byb + ext).ceil().max(0.0) as usize).min(h);
    (x0, x1, y0, y1)
}

impl TitleDraw {
    pub fn new(t: &TitleData, w: usize, h: usize, scale: f32, st: &TitleAnimState) -> TitleDraw {
        let m = crate::text::title_mask(t, w, h, scale, st);
        let (bx0, by0, bx1, by1) = m.bbox;
        let (bw, bh) = (bx1.saturating_sub(bx0), by1.saturating_sub(by0));
        let mut mask = Vec::with_capacity(bw * bh);
        for y in by0..by0 + bh {
            mask.extend_from_slice(&m.mask[y * w + bx0..y * w + bx0 + bw]);
        }
        let mut d = TitleDraw {
            t: t.clone(),
            scale,
            blur: st.blur,
            mask,
            bbox: m.bbox,
            px_size: m.px_size,
            left: m.left,
            top: m.top,
            block_w: m.block_w,
            block_h: m.block_h,
            pic_box: None,
        };
        if let Some(rect) = d.box_rect(w)
            && t.box_shape == BoxShape::Custom
            && t.box_image.is_some()
        {
            let (x0, x1, y0, y1) = box_region(t, rect, scale, (w, h));
            if x1 > x0 && y1 > y0 {
                let mut sub = Img::new(x1 - x0, y1 - y0);
                let r = [rect[0] - x0 as f32, rect[1] - y0 as f32, rect[2] - x0 as f32, rect[3] - y0 as f32];
                crate::text::draw_box(&mut sub, t, r, scale);
                d.pic_box = Some((x0, y0, sub.w, sub.h, bytemuck::cast_slice(&sub.px).to_vec()));
            }
        }
        d
    }

    /// The background box (xa, ya, xb, yb), when there is one.
    fn box_rect(&self, w: usize) -> Option<[f32; 4]> {
        let t = &self.t;
        let custom = t.box_shape == BoxShape::Custom && t.box_image.is_some();
        let has_box = (custom || t.box_color[3] > 0.0 || (t.box_border > 0.0 && t.box_border_color[3] > 0.0)) && self.block_w > 0.0;
        if !has_box {
            return None;
        }
        let pad = t.box_padding * self.scale;
        let (xa, xb) = if t.box_full_width { (0.0, w as f32) } else { (self.left - pad, self.left + self.block_w + pad) };
        Some([xa, self.top - pad, xb, self.top + self.block_h + pad])
    }
}

/// The burst / shout outlines of `text::box_sdf` (made here: their spikes
/// come from `sin` of large numbers, which the GPU rounds differently).
fn box_points(shape: BoxShape, hw: f32, hh: f32) -> Vec<f32> {
    let mut v = Vec::new();
    match shape {
        BoxShape::Burst => {
            const N: usize = 13;
            let (a, b) = (hw * 1.25 + hh * 0.5, hh * 1.9);
            for i in 0..2 * N {
                let ang = i as f32 / (2 * N) as f32 * std::f32::consts::TAU + 0.12;
                let jit = ((i as f32 * 12.9898).sin() * 43758.547).fract().abs();
                let k = if i % 2 == 0 { 1.18 + jit * 0.28 } else { 0.78 + jit * 0.08 };
                v.extend_from_slice(&[ang.cos() * a * k, ang.sin() * b * k]);
            }
        }
        BoxShape::Shout => {
            const N: usize = 18;
            let (a, b) = (hw * 1.15 + hh * 0.3, hh * 1.55);
            for i in 0..2 * N {
                let ang = i as f32 / (2 * N) as f32 * std::f32::consts::TAU;
                let k = if i % 2 == 0 { 1.12 } else { 0.94 };
                v.extend_from_slice(&[ang.cos() * a * k, ang.sin() * b * k]);
            }
            v.extend_from_slice(&[-a * 0.42, b * 0.55, -a * 0.12, b * 0.75, -a * 0.62, b * 1.45]);
        }
        _ => {}
    }
    v
}

/// The job drawing `d` (w × h) on `dev`.
pub(super) fn prepare(dev: &wgpu::Device, queue: &wgpu::Queue, cache: &mut super::flow::Progs, d: &TitleDraw, (w, h): (usize, usize)) -> Option<Job> {
    let t = &d.t;
    let scale = d.scale;
    let n = w * h;
    let (wu, hu) = (w as u32, h as u32);
    let fl = |v: f32| v.to_bits();
    let (bx0, by0, bx1, by1) = d.bbox;
    let bbox = [bx0 as u32, by0 as u32, bx1 as u32, by1 as u32];
    let (bw, bh) = (bx1.saturating_sub(bx0), by1.saturating_sub(by0));
    let mut bd = Builder::default();
    let mut uploads = Vec::new();
    let mut key = format!("title {w}x{h}");
    // the letters' mask over the frame
    let mcap = (bw * bh).max(64).next_power_of_two();
    let sub = bd.buf(mcap);
    let mut mask = bd.buf(n);
    bd.step("t_place", &[wu, bx0 as u32, by0 as u32, bw as u32, bh as u32], [sub, NO, NO, NO], mask, n);
    uploads.push((sub, d.mask.clone()));
    key += &format!(" m{mcap}");
    let dilate = |bd: &mut Builder, from: usize, r: f32| {
        let o = bd.buf(n);
        let mut p = vec![wu, hu];
        p.extend_from_slice(&bbox);
        p.push(fl(r));
        bd.step("t_dilate", &p, [from, NO, NO, NO], o, n);
        o
    };
    if t.bold {
        mask = dilate(&mut bd, mask, (d.px_size * 0.025).max(0.6));
        key += " bold";
    }
    let outline = (t.outline_width > 0.0).then(|| dilate(&mut bd, mask, t.outline_width * scale));
    let shape_mask = outline.unwrap_or(mask);
    // the picture so far: the box, or nothing
    let out = bd.buf(4 * n);
    match (d.box_rect(w), &d.pic_box) {
        (Some(_), Some((x0, y0, rw, rh, px))) => {
            let cap = (rw * rh * 4).max(64).next_power_of_two();
            let pb = bd.buf(cap);
            bd.step("t_place4", &[wu, *x0 as u32, *y0 as u32, *rw as u32, *rh as u32], [pb, NO, NO, NO], out, n);
            uploads.push((pb, px.clone()));
            key += &format!(" pic{cap}");
        }
        (Some(rect), None) => {
            let [bxa, bya, bxb, byb] = rect;
            let (ccx, ccy) = ((bxa + bxb) / 2.0, (bya + byb) / 2.0);
            let (hw, hh) = (((bxb - bxa) / 2.0).max(1.0), ((byb - bya) / 2.0).max(1.0));
            let r = (t.box_radius * scale).max(0.0);
            let bwd = t.box_border * scale;
            let line = (t.box_padding * scale * 0.35).max(bwd);
            let (x0, x1, y0, y1) = box_region(t, rect, scale, (w, h));
            let (f, b) = (t.box_color, t.box_border_color);
            let p = [
                wu, t.box_shape as u32, fl(ccx), fl(ccy), fl(hw), fl(hh), fl(r), fl(bwd), fl(line), fl(f[0]), fl(f[1]), fl(f[2]), fl(f[3]), fl(b[0]), fl(b[1]), fl(b[2]), fl(b[3]), x0 as u32, x1 as u32, 0,
                y0 as u32, y1 as u32,
            ];
            let pts = box_points(t.box_shape, hw, hh);
            let pb = if pts.is_empty() {
                NO
            } else {
                let pb = bd.buf(pts.len());
                uploads.push((pb, pts));
                pb
            };
            bd.step("t_box", &p, [pb, NO, NO, NO], out, n);
            key += &format!(" box{}", t.box_shape as u32);
        }
        _ => {
            bd.step("gen_fill", &[wu, 0, 0, 0, 0], [NO; 4], out, n);
        }
    }
    let tmp = bd.buf(4 * n);
    let tint = |bd: &mut Builder, off: i32, c: [f32; 4]| {
        let o = bd.buf(4 * n);
        let mut p = vec![wu, hu];
        p.extend_from_slice(&bbox);
        p.extend_from_slice(&[off as u32, fl(c[0]), fl(c[1]), fl(c[2]), fl(c[3])]);
        bd.step("t_tint", &p, [shape_mask, NO, NO, NO], o, n);
        o
    };
    let gauss_key = |s: f32| format!("{:?}", crate::img::boxes_for_gauss(s));
    if t.shadow && t.shadow_color[3] > 0.0 {
        let sh = tint(&mut bd, (t.shadow_offset * scale) as isize as i32, t.shadow_color);
        let blur = t.shadow_blur * scale / 2.0;
        if blur > 0.3 {
            bd.gauss(sh, tmp, w, h, 4, blur);
            key += &format!(" sh{}{}", blur >= 0.5, gauss_key(blur));
        }
        bd.step("t_over", &[0], [sh, NO, NO, NO], out, n);
        key += " shadow";
    }
    if t.glow > 0.0 {
        let gl = tint(&mut bd, 0, t.glow_color);
        let sigma = t.glow * scale / 2.0;
        bd.gauss(gl, tmp, w, h, 4, sigma);
        bd.step("t_mul", &[fl(2.2), fl(1.0)], [NO; 4], gl, 4 * n);
        bd.step("t_over", &[1], [gl, NO, NO, NO], out, n);
        key += &format!(" glow{}{}", sigma >= 0.5, gauss_key(sigma));
    }
    // outline then fill (solid or gradient)
    {
        let fc = t.color;
        let gc = t.gradient.unwrap_or(fc);
        let (gs, gcn) = t.gradient_angle.to_radians().sin_cos();
        let half_ext = ((d.block_w * gcn.abs() + d.block_h * gs.abs()) / 2.0).max(1.0);
        let (bcx, bcy) = (d.left + d.block_w / 2.0, d.top + d.block_h / 2.0);
        let oc = t.outline_color;
        let flags = t.gradient.is_some() as u32 | (outline.is_some() as u32) << 1;
        let mut p = vec![wu];
        p.extend_from_slice(&bbox);
        p.extend_from_slice(&[fl(fc[0]), fl(fc[1]), fl(fc[2]), fl(fc[3]), fl(gc[0]), fl(gc[1]), fl(gc[2]), fl(gc[3]), flags, fl(gs), fl(gcn), fl(half_ext), fl(bcx), fl(bcy), 0, fl(oc[0]), fl(oc[1]), fl(oc[2]), fl(oc[3])]);
        bd.step("t_fill", &p, [mask, outline.unwrap_or(NO), NO, NO], out, n);
        key += &format!(" fill{flags}");
    }
    if d.blur > 0.3 {
        let b = d.blur * scale;
        bd.gauss(out, tmp, w, h, 4, b);
        key += &format!(" blur{}{}", b >= 0.5, gauss_key(b));
    }
    let op = (t.opacity / 100.0).clamp(0.0, 1.0);
    if op < 0.999 {
        bd.step("t_mul", &[fl(op), fl(f32::MAX)], [NO; 4], out, 4 * n);
        key += " op";
    }
    Some(job(dev, queue, cache, key, bd, (w, h), None, out, uploads, |_| {}))
}
