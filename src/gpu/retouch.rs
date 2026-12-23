//! Face blur and background removal on the graphics card: the same steps as
//! `faces::apply` and `cutout::apply` (with `cutout::alpha_for`), as compute
//! shaders in `flow.wgsl`.
//!
//! In GPU mode the compositor runs them on a video frame it has just
//! converted from YUV (`Compositor::retouch`), so the picture never leaves
//! the graphics card. `cutout` is the same work on a picture in memory (when
//! the frame was prepared on the CPU, e.g. with noise reduction).
//!
//! A program is recorded per frame size, number of faces and setting; each
//! frame then only writes the faces' positions and the matte.

use super::flow::{Builder, Job, NO, Prog, job, program};
use crate::cutout::{Background, Cutout, Matte, MatteSeq};
use crate::faces::{BlurStyle, FaceBlur};
use crate::img::Img;
use eframe::egui_wgpu::wgpu;
use std::sync::Arc;

/// What happens to one video frame before it is drawn (in its own pixels).
pub struct Retouch {
    /// Face boxes (relative) and how they are hidden.
    pub faces: Option<(Vec<[f32; 4]>, FaceBlur)>,
    /// The analysed mattes, the one for this frame, and the settings.
    pub cut: Option<(Arc<MatteSeq>, usize, Cutout)>,
}

impl Retouch {
    fn matte(&self) -> Option<(&Matte, &Cutout)> {
        self.cut.as_ref().and_then(|(seq, i, c)| seq.frames.get(*i).map(|m| (m, c)))
    }
}

/// The background-removal steps reading the picture `im` (w × h): the
/// matte's buffer and the result's.
fn cutout_steps(bd: &mut Builder, im: usize, (w, h): (usize, usize), m: &Matte, cut: &Cutout) -> (usize, usize) {
    let mode: u32 = if cut.show_matte {
        4
    } else {
        match cut.background {
            Background::Transparent => 0,
            Background::Color => 1,
            Background::Greyscale => 2,
            Background::Blur => 3,
        }
    };
    let n = w * h;
    let (wu, hu) = (w as u32, h as u32);
    let scale = h as f32 / 1080.0;
    let mt = bd.buf(m.w * m.h);
    let mut a = bd.buf(n);
    let t1 = bd.buf(n);
    bd.step("matte_up", &[wu, hu, m.w as u32, m.h as u32], [mt, NO, NO, NO], a, n);
    // snap to the picture's edges (guided filter on the luma)
    if cut.refine {
        let r = ((6.0 * scale).round() as usize).max(2);
        let guide = bd.buf(n);
        bd.step("luma_img", &[], [im, NO, NO, NO], guide, n);
        let (q, t4) = (bd.buf(4 * n), bd.buf(4 * n));
        bd.step("guide_prep", &[], [guide, a, NO, NO], q, n);
        for _ in 0..2 {
            bd.boxes(q, t4, w, h, 4, r, true);
        }
        let ab = bd.buf(2 * n);
        bd.step("guide_ab", &[1e-3f32.to_bits()], [q, NO, NO, NO], ab, n);
        for _ in 0..2 {
            bd.boxes(ab, t4, w, h, 2, r, true);
        }
        let out = bd.buf(n);
        bd.step("guide_out", &[], [ab, guide, NO, NO], out, n);
        a = out;
    }
    // choke / grow: blur, then move the threshold
    if cut.choke.abs() > 0.01 {
        let r = ((cut.choke.abs() * 0.4 * scale).round() as usize).max(1);
        for _ in 0..2 {
            bd.boxes(a, t1, w, h, 1, r, true);
        }
        let shift: f32 = if cut.choke > 0.0 { -0.35 } else { 0.35 };
        let out = bd.buf(n);
        bd.step("choke", &[shift.to_bits()], [a, NO, NO, NO], out, n);
        a = out;
    }
    if cut.feather > 0.5 {
        let r = ((cut.feather * 0.12 * scale).round() as usize).max(1);
        for _ in 0..2 {
            bd.boxes(a, t1, w, h, 1, r, true);
        }
    }
    // the blurred picture behind
    let bg = if mode == 3 {
        let (bg, tmp) = (bd.buf(4 * n), bd.buf(4 * n));
        bd.step("box_h", &[wu, hu, 4, 0, 1], [im, NO, NO, NO], bg, 4 * n);
        bd.gauss(bg, tmp, w, h, 4, cut.blur.max(1.0) * 0.25 * scale);
        bg
    } else {
        NO
    };
    let c = crate::img::premul(cut.color);
    let out = bd.buf(4 * n);
    bd.step("cut_apply", &[mode, c[0].to_bits(), c[1].to_bits(), c[2].to_bits(), c[3].to_bits()], [im, a, bg, NO], out, n);
    (mt, out)
}

fn cut_key(m: &Matte, cut: &Cutout) -> String {
    format!("{}x{} {} {} {} {:?} {} {} {:?}", m.w, m.h, cut.refine, cut.choke, cut.feather, cut.background, cut.show_matte, cut.blur, cut.color)
}

/// `cutout::apply` on the GPU (the AI device): `img` with its background
/// removed (or restyled) through matte `m`.
pub fn cutout(img: &Img, m: &Matte, cut: &Cutout) -> Option<Img> {
    let (w, h) = (img.w, img.h);
    if w == 0 || h == 0 || m.w == 0 || m.h == 0 || m.a.len() != m.w * m.h {
        return None;
    }
    let prog = program(format!("cutout {w}x{h} {}", cut_key(m, cut)), || {
        let mut bd = Builder::default();
        let im = bd.buf(4 * w * h);
        let (mt, out) = cutout_steps(&mut bd, im, (w, h), m, cut);
        Prog::build(bd, w, h, vec![im, mt], out, None)
    })?;
    let matte: Vec<f32> = m.a.iter().map(|&v| v as f32).collect();
    prog.run_bytes(&[bytemuck::cast_slice(&img.px), bytemuck::cast_slice(&matte)], 0.0)
}

/// One face as `faces::apply` places it.
struct Face {
    x0: usize,
    y0: usize,
    cw: usize,
    ch: usize,
    c: [f32; 2],
    r: [f32; 2],
    soft: f32,
    sigma: f32,
    cell: usize,
}

fn place(rects: &[[f32; 4]], fb: &FaceBlur, w: usize, h: usize) -> Vec<Face> {
    let (wf, hf) = (w as f32, h as f32);
    let k = fb.strength.clamp(0.0, 100.0) / 100.0;
    rects
        .iter()
        .filter_map(|r| {
            let (fw, fh) = (r[2] * wf, r[3] * hf);
            if fw < 1.0 || fh < 1.0 {
                return None;
            }
            let grow = 1.0 + fb.expand.max(0.0) / 100.0;
            let (cx, cy) = ((r[0] + r[2] / 2.0) * wf, (r[1] + r[3] / 2.0) * hf);
            let (rx, ry) = (fw * grow / 2.0, fh * grow * 1.1 / 2.0);
            let soft = (fb.feather.clamp(0.0, 100.0) / 100.0).max(0.02);
            let pad = (rx.max(ry) * 0.6).ceil();
            let x0 = ((cx - rx - pad).floor().max(0.0)) as usize;
            let y0 = ((cy - ry - pad).floor().max(0.0)) as usize;
            let x1 = ((cx + rx + pad).ceil().min(wf)) as usize;
            let y1 = ((cy + ry + pad).ceil().min(hf)) as usize;
            if x1 <= x0 || y1 <= y0 {
                return None;
            }
            let sigma = (fw.max(fh) * (0.04 + 0.22 * k)).max(1.0);
            let cell = ((fw.max(fh) * (0.04 + 0.16 * k)).round() as usize).max(2);
            Some(Face { x0, y0, cw: x1 - x0, ch: y1 - y0, c: [cx, cy], r: [rx, ry], soft, sigma, cell })
        })
        .collect()
}

/// The steps of a face blur over `faces` in a `w` × `h` picture, in place
/// (the same buffers and steps for any faces of that count: only the
/// numbers change). Buffers are sized for `cap` pixels. Returns the
/// picture's buffer.
fn face_steps(bd: &mut Builder, faces: &[Face], fb: &FaceBlur, (w, h): (usize, usize), cap: usize) -> usize {
    let (im, p, t) = (bd.buf(4 * cap), bd.buf(4 * cap), bd.buf(4 * cap));
    let c = crate::img::premul(fb.color);
    for f in faces {
        let (cw, ch) = (f.cw as u32, f.ch as u32);
        let np = f.cw * f.ch;
        let (style, src, cell, across) = match fb.style {
            BlurStyle::Blur => {
                bd.step("take_patch", &[w as u32, f.x0 as u32, f.y0 as u32, cw, ch], [im, NO, NO, NO], p, np);
                // `img::gaussian_blur` of the patch: 3 boxes across, 3 down,
                // back and forth between `p` and `t`, ending in `p`
                let radii = crate::img::boxes_for_gauss(f.sigma);
                let mut from = p;
                for pipe in ["box_h", "box_v"] {
                    for &r in &radii {
                        let to = if from == p { t } else { p };
                        bd.step(pipe, &[cw, ch, 4, r as u32, 1], [from, NO, NO, NO], to, 4 * np);
                        from = to;
                    }
                }
                (0u32, p, 0, 0)
            }
            BlurStyle::Pixelate => {
                bd.step("take_patch", &[w as u32, f.x0 as u32, f.y0 as u32, cw, ch], [im, NO, NO, NO], p, np);
                let (gw, gh) = (f.cw.div_ceil(f.cell), f.ch.div_ceil(f.cell));
                bd.step("cells", &[cw, ch, f.cell as u32, gw as u32], [p, NO, NO, NO], t, gw * gh);
                (1, t, f.cell as u32, gw as u32)
            }
            BlurStyle::Solid => (2, NO, 0, 0),
        };
        let fl = |v: f32| v.to_bits();
        bd.step(
            "face_put",
            &[w as u32, h as u32, f.x0 as u32, f.y0 as u32, cw, ch, style, cell, across, fl(f.c[0]), fl(f.c[1]), fl(f.r[0]), fl(f.r[1]), fl(f.soft), fl(c[0]), fl(c[1]), fl(c[2]), fl(c[3])],
            [src, src, NO, NO],
            im,
            np,
        );
    }
    im
}

/// `r` for a w × h frame on `dev`, with programs kept in `cache`.
pub(super) fn prepare(dev: &wgpu::Device, queue: &wgpu::Queue, cache: &mut super::flow::Progs, (w, h): (usize, usize), r: &Retouch) -> Option<Job> {
    if w == 0 || h == 0 {
        return None;
    }
    let faces = r.faces.as_ref().map(|(rects, fb)| (place(rects, fb, w, h), fb));
    let cut = r.matte().filter(|(m, _)| m.w > 0 && m.h > 0 && m.a.len() == m.w * m.h);
    let nf = faces.as_ref().map_or(0, |f| f.0.len());
    if nf == 0 && cut.is_none() {
        return None;
    }
    // the steps (and so this frame's numbers): faces in place, then the background
    let mut bd = Builder::default();
    let im = match &faces {
        Some((list, fb)) if !list.is_empty() => face_steps(&mut bd, list, fb, (w, h), w * h),
        _ => bd.buf(4 * w * h),
    };
    let (mt, out) = match cut {
        Some((m, c)) => {
            let (mt, out) = cutout_steps(&mut bd, im, (w, h), m, c);
            (Some(mt), out)
        }
        None => (None, im),
    };
    let key = format!("retouch {w}x{h} faces {nf} {:?} cut {}", faces.as_ref().map(|f| f.1.style), cut.map(|(m, c)| cut_key(m, c)).unwrap_or_default());
    let uploads = mt.zip(cut).map(|(b, (m, _))| (b, m.a.iter().map(|&v| v as f32).collect())).into_iter().collect();
    Some(job(dev, queue, cache, key, bd, (w, h), Some(im), out, uploads, |_| {}))
}

/// `faces::apply` on the GPU (the AI device): `img` with the faces at
/// `rects` blurred (for the tests: the compositor does this on its frames).
#[cfg(test)]
pub fn faces(img: &Img, rects: &[[f32; 4]], fb: &FaceBlur) -> Option<Img> {
    let (w, h) = (img.w, img.h);
    let faces = place(rects, fb, w, h);
    if faces.is_empty() {
        return Some(img.clone());
    }
    let mut bd = Builder::default();
    let im = face_steps(&mut bd, &faces, fb, (w, h), w * h);
    let params: Vec<[u32; 32]> = bd.steps.iter().map(|s| s.1).collect();
    let prog = program(format!("faces {w}x{h} {} {:?}", faces.len(), fb.style), move || Prog::build(bd, w, h, vec![im], im, None))?;
    prog.run_with(&[bytemuck::cast_slice(&img.px)], 0.0, Some(&params))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: usize, h: usize) -> Img {
        let mut im = Img::new(w, h);
        for (i, p) in im.px.iter_mut().enumerate() {
            let (x, y) = ((i % w) as f32, (i / w) as f32);
            let a = if (x as usize / 17 + y as usize / 13).is_multiple_of(5) { 0.6 } else { 1.0 };
            let c = [0.5 + 0.5 * (x * 0.031).sin(), 0.5 + 0.5 * (y * 0.047 + x * 0.01).cos(), ((x + y) * 0.013).fract(), a];
            *p = [c[0] * a, c[1] * a, c[2] * a, a];
        }
        im
    }

    fn compare(name: &str, cpu: &Img, gpu: &Img) -> (f32, f32) {
        let worst = cpu.px.iter().zip(&gpu.px).flat_map(|(a, b)| (0..4).map(move |i| (a[i] - b[i]).abs())).fold(0.0f32, f32::max);
        let mean = cpu.px.iter().zip(&gpu.px).flat_map(|(a, b)| (0..4).map(move |i| (a[i] - b[i]).abs())).sum::<f32>() / (cpu.px.len() * 4) as f32;
        eprintln!("{name}: worst {:.4} ({:.1}/255), mean {:.6}", worst, worst * 255.0, mean);
        (worst, mean)
    }

    #[test]
    fn gpu_cutout_and_face_blur_match_the_cpu() {
        if super::super::nn::gpu().is_none() {
            eprintln!("no GPU: skipped");
            return;
        }
        let mut failures = vec![];
        // background removal, every background and edge setting
        for (w, h) in [(640, 360), (301, 203)] {
            let img = picture(w, h);
            let (mw, mh) = (w * 432 / h.max(432), 432.min(h));
            let mut m = Matte::empty(mw, mh);
            for (i, a) in m.a.iter_mut().enumerate() {
                let (x, y) = ((i % mw) as f32 / mw as f32 - 0.5, (i / mw) as f32 / mh as f32 - 0.5);
                *a = if x * x + y * y * 1.4 < 0.09 { 255 } else if x * x + y * y < 0.11 { 128 } else { 0 };
            }
            for bg in [Background::Transparent, Background::Color, Background::Greyscale, Background::Blur] {
                for (refine, choke, feather, show) in [(true, 0.0, 15.0, false), (false, 30.0, 0.0, false), (true, -40.0, 60.0, false), (false, 0.0, 0.0, true)] {
                    let cut = Cutout { background: bg, refine, choke, feather, show_matte: show, key: 1, ..Default::default() };
                    let mut cpu = img.clone();
                    crate::cutout::apply(&mut cpu, &m, &cut);
                    let gpu = cutout(&img, &m, &cut).expect("ran on the GPU");
                    let name = format!("cutout {w}x{h} {bg:?} refine {refine} choke {choke} feather {feather} matte {show}");
                    let (worst, mean) = compare(&name, &cpu, &gpu);
                    if worst > 2.0 / 255.0 || mean > 1e-4 {
                        failures.push(name);
                    }
                }
            }
        }
        // face blur, each style, faces overlapping and at the edges
        let img = picture(640, 360);
        let rects = [[0.1, 0.1, 0.15, 0.25], [0.2, 0.15, 0.12, 0.2], [0.9, 0.8, 0.2, 0.3], [-0.05, 0.6, 0.1, 0.2]];
        for style in [BlurStyle::Blur, BlurStyle::Pixelate, BlurStyle::Solid] {
            for (strength, expand, feather) in [(50.0, 20.0, 30.0), (100.0, 0.0, 0.0), (5.0, 60.0, 100.0)] {
                let fb = FaceBlur { style, strength, expand, feather, color: [0.2, 0.3, 0.9, 0.8], ..Default::default() };
                let mut cpu = img.clone();
                crate::faces::apply(&mut cpu, &rects, &fb);
                let gpu = faces(&img, &rects, &fb).expect("ran on the GPU");
                let name = format!("faces {style:?} strength {strength} expand {expand} feather {feather}");
                let (worst, mean) = compare(&name, &cpu, &gpu);
                if worst > 2.0 / 255.0 || mean > 1e-4 {
                    failures.push(name);
                }
            }
        }
        // speed at 1080p (a picture in memory: there and back)
        let img = picture(1920, 1080);
        let mut m = Matte::empty(768, 432);
        m.a.iter_mut().enumerate().for_each(|(i, a)| *a = if (i % 768) > 300 && (i % 768) < 500 { 255 } else { 0 });
        let cut = Cutout { background: Background::Blur, key: 1, ..Default::default() };
        for _ in 0..3 {
            let t = std::time::Instant::now();
            let _ = cutout(&img, &m, &cut).unwrap();
            let g = t.elapsed().as_secs_f64() * 1000.0;
            let t = std::time::Instant::now();
            let mut c = img.clone();
            crate::cutout::apply(&mut c, &m, &cut);
            let cc = t.elapsed().as_secs_f64() * 1000.0;
            eprintln!("1080p picture in memory: background removal GPU {g:.1} ms, CPU {cc:.1} ms");
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }
}
