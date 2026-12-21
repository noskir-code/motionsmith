//! The compositor: renders a timeline frame at any resolution.
//! Used both for the preview monitor and for export.

use crate::effects::{self, FxCtx};
use crate::img::{self, BlendMode, Img};
use crate::media::DecoderPool;
use crate::model::*;
use crate::text;
use crate::transitions;
use rayon::prelude::*;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

pub struct Renderer {
    pub pool: DecoderPool,
    cache: HashMap<u64, Arc<Img>>,
    cache_order: VecDeque<u64>,
    frames: u64,
}

impl Default for Renderer {
    fn default() -> Self {
        Self::new()
    }
}

/// Information about where a clip's layer lands on screen (for preview handles).
#[derive(Clone, Copy, Debug)]
pub struct LayerGeom {
    /// Corners in project pixels (top-left origin).
    pub corners: [[f32; 2]; 4],
}

impl Renderer {
    pub fn new() -> Self {
        Self { pool: DecoderPool::new(), cache: HashMap::new(), cache_order: VecDeque::new(), frames: 0 }
    }

    fn cached(&mut self, key: u64, make: impl FnOnce() -> Img) -> Arc<Img> {
        if let Some(i) = self.cache.get(&key) {
            return i.clone();
        }
        let img = Arc::new(make());
        self.cache.insert(key, img.clone());
        self.cache_order.push_back(key);
        while self.cache_order.len() > 24 {
            if let Some(k) = self.cache_order.pop_front() {
                self.cache.remove(&k);
            }
        }
        img
    }

    /// Render the composition at timeline time `t` into a `w`×`h` image.
    pub fn render(&mut self, p: &Project, t: f64, w: usize, h: usize) -> Img {
        self.frames += 1;
        if self.frames.is_multiple_of(60) {
            self.pool.gc(600);
        }
        let scale = w as f32 / p.settings.width as f32;
        let mut canvas = Img::filled(w, h, p.settings.background);
        // Bottom track first: tracks are stored V1, V2, ... (V1 is the bottom layer).
        let video_tracks: Vec<Track> = p.video_tracks().cloned().collect();
        let mut consumed: Vec<Id> = Vec::new();
        for (ti, track) in video_tracks.iter().enumerate() {
            if track.muted || consumed.contains(&track.id) {
                continue;
            }
            let clips: Vec<Clip> = p.track_clips(track.id).into_iter().cloned().collect();
            // Adjustment layers act on the canvas so far.
            if let Some(c) = clips.iter().find(|c| c.contains(t) && matches!(c.source, ClipSource::Adjustment)) {
                if !c.disabled {
                    let local = c.local(t);
                    let mut fx = canvas.clone();
                    for e in &c.effects {
                        effects::apply_full(e, &mut fx, &FxCtx { local_t: local, time: t, scale });
                    }
                    let op = (c.transform.opacity.eval(local) / 100.0).clamp(0.0, 1.0);
                    canvas.lerp_from(&fx, op);
                }
                continue;
            }
            // Track matte: the active clip uses the track above as its matte.
            let matte = clips.iter().find(|c| c.contains(t)).map(|c| c.matte).unwrap_or(MatteMode::None);
            let matte_track = if matte != MatteMode::None { video_tracks.get(ti + 1).cloned() } else { None };
            if let Some(mt) = &matte_track {
                consumed.push(mt.id);
            }
            if let Some((mut layer, blend)) = self.render_track(p, &clips, t, w, h, scale) {
                if let Some(mt) = matte_track {
                    let mclips: Vec<Clip> = p.track_clips(mt.id).into_iter().cloned().collect();
                    let mlayer = self.render_track(p, &mclips, t, w, h, scale).map(|(l, _)| l);
                    apply_matte(&mut layer, mlayer.as_ref(), matte);
                }
                // track-level effects (keyframes are in timeline time)
                for e in &track.effects {
                    effects::apply_full(e, &mut layer, &FxCtx { local_t: t, time: t, scale });
                }
                let mode = if track.blend != img::BlendMode::Normal { track.blend } else { blend };
                img::composite(&mut canvas, &layer, mode, (track.opacity / 100.0).clamp(0.0, 1.0));
            }
        }
        canvas
    }

    fn render_track(
        &mut self,
        p: &Project,
        clips: &[Clip],
        t: f64,
        w: usize,
        h: usize,
        scale: f32,
    ) -> Option<(Img, BlendMode)> {
        // Cross transitions centred on cuts.
        for (i, b) in clips.iter().enumerate() {
            let Some(tr) = &b.transition_in else { continue };
            if i == 0 {
                continue;
            }
            let a = &clips[i - 1];
            if (a.end() - b.start).abs() > TIME_EPS {
                continue;
            }
            let half = (tr.duration / 2.0).min(a.duration).min(b.duration);
            let (s, e) = (b.start - half, b.start + half);
            if t >= s && t < e {
                let la = self.layer(p, a, t, w, h, scale).unwrap_or_else(|| Img::new(w, h));
                let lb = self.layer(p, b, t, w, h, scale).unwrap_or_else(|| Img::new(w, h));
                let prog = ((t - s) / (e - s).max(1e-6)) as f32;
                return Some((transitions::apply(tr, &la, &lb, prog), b.blend));
            }
        }
        let c = clips.iter().find(|c| c.contains(t))?;
        let mut layer = self.layer(p, c, t, w, h, scale)?;
        let local = c.local(t);
        let has_prev = clips.iter().any(|o| o.id != c.id && (o.end() - c.start).abs() < TIME_EPS);
        let next = clips.iter().find(|o| o.id != c.id && (o.start - c.end()).abs() < TIME_EPS);
        if let Some(tr) = &c.transition_in {
            let d = tr.duration.min(c.duration);
            if !has_prev && local < d {
                layer = transitions::apply(tr, &Img::new(w, h), &layer, (local / d) as f32);
            }
        }
        if let Some(tr) = &c.transition_out {
            let d = tr.duration.min(c.duration);
            let next_has_in = next.map(|n| n.transition_in.is_some()).unwrap_or(false);
            if !next_has_in && t > c.end() - d {
                let prog = ((t - (c.end() - d)) / d) as f32;
                layer = transitions::apply(tr, &layer, &Img::new(w, h), prog);
            }
        }
        Some((layer, c.blend))
    }

    /// Source image for a clip with its natural size (project pixels).
    fn source(&mut self, p: &Project, c: &Clip, t: f64, w: usize, h: usize, scale: f32) -> Option<(Arc<Img>, f32, f32)> {
        let (pw, ph) = (p.settings.width as f32, p.settings.height as f32);
        match &c.source {
            ClipSource::Media(id) => {
                let m = p.media(*id)?;
                if !m.has_video {
                    return None;
                }
                let (nw, nh) = m.natural_size();
                let (fx, fy) = fit_scale(c.fit, nw, nh, pw, ph);
                let local = c.local(t).clamp(0.0, c.duration);
                let s = c.transform.scale.eval(local) / 100.0
                    * (c.transform.scale_x.eval(local).max(c.transform.scale_y.eval(local)) / 100.0);
                let disp = nw * fx.max(fy) * s.abs() * scale;
                let step = ((nw / disp.max(1.0)).floor() as usize).clamp(1, 8);
                let src_t = c.source_time(t).clamp(0.0, m.duration);
                match self.pool.frame(c.id, m, src_t, step) {
                    Some(img) => Some((img, nw, nh)),
                    None => Some((Arc::new(Img::filled(16, 9, [0.45, 0.05, 0.08, 1.0])), nw, nh)),
                }
            }
            ClipSource::Title(td) => {
                let local = c.local(t).clamp(0.0, c.duration);
                let st = text::anim_state(td, local, c.duration, ph);
                let key = hash_key(&(format!("{td:?}"), w, h, st.key()));
                let img = self.cached(key, || text::render_title(td, w, h, scale, &st));
                Some((img, pw, ph))
            }
            ClipSource::Color(col) => {
                let key = hash_key(&("color", w, h, col.map(|x| (x * 1000.0) as i32)));
                Some((self.cached(key, || Img::filled(w, h, *col)), pw, ph))
            }
            ClipSource::Gradient { a, b, angle, radial } => {
                let key = hash_key(&("grad", w, h, a.map(|x| (x * 1000.0) as i32), b.map(|x| (x * 1000.0) as i32), (*angle * 10.0) as i32, *radial));
                let (a, b, angle, radial) = (*a, *b, *angle, *radial);
                Some((self.cached(key, || gradient(w, h, a, b, angle, radial)), pw, ph))
            }
            ClipSource::Shape { kind, w: sw, h: sh, fill, stroke, stroke_width, corner } => {
                let k = scale.max(0.05);
                let iw = ((sw * k).ceil() as usize).clamp(1, 8192);
                let ih = ((sh * k).ceil() as usize).clamp(1, 8192);
                let key = hash_key(&(
                    "shape",
                    *kind == ShapeKind::Ellipse,
                    iw,
                    ih,
                    fill.map(|x| (x * 1000.0) as i32),
                    stroke.map(|x| (x * 1000.0) as i32),
                    (*stroke_width * 10.0) as i32,
                    (*corner * 10.0) as i32,
                ));
                let (kind, fill, stroke, swd, corner) = (*kind, *fill, *stroke, *stroke_width * k, *corner * k);
                Some((self.cached(key, || shape(iw, ih, kind, fill, stroke, swd, corner)), *sw, *sh))
            }
            ClipSource::Adjustment => None,
            ClipSource::Particles(ps) => {
                let local = c.local(t) as f32;
                Some((Arc::new(ps.render(local, w, h, scale, pw, ph)), pw, ph))
            }
        }
    }

    /// Render a clip into a composition-sized transparent layer (with
    /// motion blur when enabled).
    pub fn layer(&mut self, p: &Project, c: &Clip, t: f64, w: usize, h: usize, scale: f32) -> Option<Img> {
        if c.disabled {
            return None;
        }
        if let Some(mb) = c.motion_blur.filter(|m| m.samples >= 2 && m.shutter > 0.0) {
            let n = mb.samples.clamp(2, 32);
            let span = p.settings.frame_dur() * (mb.shutter as f64 / 360.0);
            let mut acc: Option<Img> = None;
            for k in 0..n {
                let tt = t + span * (k as f64 / (n - 1) as f64 - 0.5);
                let Some(l) = self.layer_once(p, c, tt.clamp(c.start, c.end() - 1e-6), w, h, scale) else { continue };
                match &mut acc {
                    None => acc = Some(l),
                    Some(a) => a.px.par_iter_mut().zip(l.px.par_iter()).for_each(|(a, b)| {
                        for i in 0..4 {
                            a[i] += b[i];
                        }
                    }),
                }
            }
            return acc.map(|mut a| {
                let k = 1.0 / n as f32;
                a.px.par_iter_mut().for_each(|p| {
                    for c in p.iter_mut() {
                        *c *= k;
                    }
                });
                a
            });
        }
        self.layer_once(p, c, t, w, h, scale)
    }

    fn layer_once(&mut self, p: &Project, c: &Clip, t: f64, w: usize, h: usize, scale: f32) -> Option<Img> {
        let (src, nw, nh) = self.source(p, c, t, w, h, scale)?;
        let src = if c.crop.is_none() { src } else { Arc::new(apply_crop(&src, &c.crop)) };
        let src = if c.masks.is_empty() {
            src
        } else {
            let mut m = (*src).clone();
            let k = m.w as f32 / nw.max(1.0);
            crate::mask::apply(&c.masks, &mut m, c.local(t).clamp(0.0, c.duration), k);
            Arc::new(m)
        };
        let local = c.local(t).clamp(0.0, c.duration);
        let (pw, ph) = (p.settings.width as f32, p.settings.height as f32);
        let mut xf = XForm::of(c, local, nw, nh, pw, ph);
        if let ClipSource::Title(td) = &c.source {
            let st = text::anim_state(td, local, c.duration, ph);
            let ax = (td.pos_x - 0.5) * pw;
            let ay = (td.pos_y - 0.5) * ph;
            xf.anchor = [xf.anchor[0] + ax, xf.anchor[1] + ay];
            xf.pos = [xf.pos[0] + ax, xf.pos[1] + ay];
            xf.sx *= st.scale;
            xf.sy *= st.scale;
            xf.opacity *= st.alpha;
            xf.rot += st.rot.to_radians();
        }
        if xf.opacity <= 0.0 || xf.sx.abs() < 1e-5 || xf.sy.abs() < 1e-5 {
            return Some(Img::new(w, h));
        }
        let mut layer = Img::new(w, h);
        draw_transformed(&mut layer, &src, nw, nh, &xf, scale);
        for e in &c.effects {
            effects::apply_full(e, &mut layer, &FxCtx { local_t: local, time: t, scale });
        }
        Some(layer)
    }

    /// The resolved transform of a clip plus its natural size (for mask editing).
    pub fn layer_xform(p: &Project, c: &Clip, t: f64) -> Option<(XForm, f32, f32)> {
        let (pw, ph) = (p.settings.width as f32, p.settings.height as f32);
        let (nw, nh) = match &c.source {
            ClipSource::Media(id) => {
                let m = p.media(*id)?;
                if !m.has_video {
                    return None;
                }
                m.natural_size()
            }
            ClipSource::Shape { w, h, .. } => (*w, *h),
            ClipSource::Adjustment => return None,
            _ => (pw, ph),
        };
        let local = c.local(t).clamp(0.0, c.duration);
        Some((XForm::of(c, local, nw, nh, pw, ph), nw, nh))
    }

    /// Geometry of a clip on screen (for interactive handles in the preview).
    pub fn geometry(p: &Project, c: &Clip, t: f64) -> Option<LayerGeom> {
        let (pw, ph) = (p.settings.width as f32, p.settings.height as f32);
        let (nw, nh) = match &c.source {
            ClipSource::Media(id) => {
                let m = p.media(*id)?;
                if !m.has_video {
                    return None;
                }
                m.natural_size()
            }
            ClipSource::Shape { w, h, .. } => (*w, *h),
            ClipSource::Adjustment => return None,
            _ => (pw, ph),
        };
        let local = c.local(t).clamp(0.0, c.duration);
        let xf = XForm::of(c, local, nw, nh, pw, ph);
        let corners = [[-nw / 2.0, -nh / 2.0], [nw / 2.0, -nh / 2.0], [nw / 2.0, nh / 2.0], [-nw / 2.0, nh / 2.0]]
            .map(|l| xf.forward(l));
        Some(LayerGeom { corners })
    }
}

fn hash_key<T: Hash>(v: &T) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

pub fn fit_scale(fit: FitMode, nw: f32, nh: f32, pw: f32, ph: f32) -> (f32, f32) {
    match fit {
        FitMode::Fit => {
            let s = (pw / nw).min(ph / nh);
            (s, s)
        }
        FitMode::Fill => {
            let s = (pw / nw).max(ph / nh);
            (s, s)
        }
        FitMode::Stretch => (pw / nw, ph / nh),
        FitMode::Original => (1.0, 1.0),
    }
}

/// Resolved 2D transform for a layer at one instant (project pixel units).
#[derive(Clone, Copy, Debug)]
pub struct XForm {
    pub pos: [f32; 2],
    pub anchor: [f32; 2],
    pub sx: f32,
    pub sy: f32,
    pub rot: f32,
    pub opacity: f32,
    pub center: [f32; 2],
}

impl XForm {
    pub fn of(c: &Clip, local: f64, nw: f32, nh: f32, pw: f32, ph: f32) -> XForm {
        let tr = &c.transform;
        let (fx, fy) = fit_scale(c.fit, nw, nh, pw, ph);
        let s = tr.scale.eval(local) / 100.0;
        XForm {
            pos: [tr.x.eval(local), tr.y.eval(local)],
            anchor: [tr.anchor_x.eval(local), tr.anchor_y.eval(local)],
            sx: fx * s * tr.scale_x.eval(local) / 100.0,
            sy: fy * s * tr.scale_y.eval(local) / 100.0,
            rot: tr.rotation.eval(local).to_radians(),
            opacity: (tr.opacity.eval(local) / 100.0).clamp(0.0, 1.0),
            center: [pw / 2.0, ph / 2.0],
        }
    }

    /// Layer point (relative to layer centre, natural px) → project px.
    pub fn forward(&self, l: [f32; 2]) -> [f32; 2] {
        let x = (l[0] - self.anchor[0]) * self.sx;
        let y = (l[1] - self.anchor[1]) * self.sy;
        let (s, c) = self.rot.sin_cos();
        [x * c - y * s + self.center[0] + self.pos[0], x * s + y * c + self.center[1] + self.pos[1]]
    }

    /// Project px → layer point (relative to layer centre).
    pub fn inverse(&self, p: [f32; 2]) -> [f32; 2] {
        let x = p[0] - self.center[0] - self.pos[0];
        let y = p[1] - self.center[1] - self.pos[1];
        let (s, c) = (-self.rot).sin_cos();
        let rx = x * c - y * s;
        let ry = x * s + y * c;
        [rx / self.sx + self.anchor[0], ry / self.sy + self.anchor[1]]
    }
}

fn draw_transformed(dst: &mut Img, src: &Img, nw: f32, nh: f32, xf: &XForm, scale: f32) {
    let corners = [[-nw / 2.0, -nh / 2.0], [nw / 2.0, -nh / 2.0], [nw / 2.0, nh / 2.0], [-nw / 2.0, nh / 2.0]]
        .map(|l| xf.forward(l));
    let minx = corners.iter().map(|c| c[0]).fold(f32::INFINITY, f32::min) * scale;
    let maxx = corners.iter().map(|c| c[0]).fold(f32::NEG_INFINITY, f32::max) * scale;
    let miny = corners.iter().map(|c| c[1]).fold(f32::INFINITY, f32::min) * scale;
    let maxy = corners.iter().map(|c| c[1]).fold(f32::NEG_INFINITY, f32::max) * scale;
    let x0 = (minx.floor() as isize - 1).clamp(0, dst.w as isize) as usize;
    let x1 = (maxx.ceil() as isize + 1).clamp(0, dst.w as isize) as usize;
    let y0 = (miny.floor() as isize - 1).clamp(0, dst.h as isize) as usize;
    let y1 = (maxy.ceil() as isize + 1).clamp(0, dst.h as isize) as usize;
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let kx = src.w as f32 / nw;
    let ky = src.h as f32 / nh;
    let op = xf.opacity;
    let w = dst.w;
    let inv_scale = 1.0 / scale;
    // Fast path: axis-aligned, unscaled copy at 1:1.
    dst.px.par_chunks_mut(w).enumerate().skip(y0).take(y1 - y0).for_each(|(y, row)| {
        for x in x0..x1 {
            let pp = [(x as f32 + 0.5) * inv_scale, (y as f32 + 0.5) * inv_scale];
            let l = xf.inverse(pp);
            let sx = (l[0] + nw / 2.0) * kx;
            let sy = (l[1] + nh / 2.0) * ky;
            if sx < -1.0 || sy < -1.0 || sx > src.w as f32 + 1.0 || sy > src.h as f32 + 1.0 {
                continue;
            }
            let s = src.sample(sx, sy);
            if s[3] > 0.0 {
                row[x] = [s[0] * op, s[1] * op, s[2] * op, s[3] * op];
            }
        }
    });
}

fn apply_crop(src: &Img, crop: &Crop) -> Img {
    let mut out = src.clone();
    let (w, h) = (src.w as f32, src.h as f32);
    let l = (crop.left / 100.0 * w) as usize;
    let r = ((1.0 - crop.right / 100.0) * w).max(0.0) as usize;
    let t = (crop.top / 100.0 * h) as usize;
    let b = ((1.0 - crop.bottom / 100.0) * h).max(0.0) as usize;
    let wi = src.w;
    out.px.par_chunks_mut(wi).enumerate().for_each(|(y, row)| {
        let yin = y >= t && y < b;
        for (x, p) in row.iter_mut().enumerate() {
            if !(yin && x >= l && x < r) {
                *p = [0.0; 4];
            }
        }
    });
    out
}

fn gradient(w: usize, h: usize, a: [f32; 4], b: [f32; 4], angle: f32, radial: bool) -> Img {
    let mut img = Img::new(w, h);
    let (s, c) = angle.to_radians().sin_cos();
    let (fw, fh) = (w as f32, h as f32);
    let half = (fw * c.abs() + fh * s.abs()) / 2.0;
    let diag = (fw * fw + fh * fh).sqrt() / 2.0;
    img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            let dx = x as f32 + 0.5 - fw / 2.0;
            let dy = y as f32 + 0.5 - fh / 2.0;
            let t = if radial {
                ((dx * dx + dy * dy).sqrt() / diag).clamp(0.0, 1.0)
            } else {
                (0.5 + (dx * c + dy * s) / (2.0 * half.max(1.0))).clamp(0.0, 1.0)
            };
            let mut col = [0.0; 4];
            for i in 0..4 {
                col[i] = a[i] + (b[i] - a[i]) * t;
            }
            *p = img::premul(col);
        }
    });
    img
}

fn shape(w: usize, h: usize, kind: ShapeKind, fill: [f32; 4], stroke: [f32; 4], sw: f32, corner: f32) -> Img {
    let mut img = Img::new(w, h);
    let (hw, hh) = (w as f32 / 2.0, h as f32 / 2.0);
    let r = corner.min(hw).min(hh).max(0.0);
    img.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            let px = x as f32 + 0.5 - hw;
            let py = y as f32 + 0.5 - hh;
            // signed distance (negative inside)
            let d = match kind {
                ShapeKind::Rectangle => {
                    let qx = px.abs() - (hw - r);
                    let qy = py.abs() - (hh - r);
                    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
                    outside + qx.max(qy).min(0.0) - r
                }
                ShapeKind::Ellipse => {
                    let k = ((px / hw).powi(2) + (py / hh).powi(2)).sqrt();
                    (k - 1.0) * hw.min(hh)
                }
            };
            let fill_cov = (0.5 - d).clamp(0.0, 1.0);
            let stroke_cov = if sw > 0.0 { (0.5 - (d + sw / 2.0).abs() + sw / 2.0).clamp(0.0, 1.0) * fill_cov.max((0.5 - d).clamp(0.0, 1.0)) } else { 0.0 };
            let fa = fill[3] * fill_cov;
            let sa = stroke[3] * stroke_cov;
            let a = sa + fa * (1.0 - sa);
            if a > 0.0 {
                let mut c = [0.0; 4];
                for i in 0..3 {
                    c[i] = stroke[i] * sa + fill[i] * fa * (1.0 - sa);
                }
                c[3] = a;
                *p = c;
            }
        }
    });
    img
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_clip_renders() {
        let mut p = Project::default();
        p.settings.width = 64;
        p.settings.height = 36;
        let t = p.tracks[0].id;
        p.clips.push(Clip::new(t, "red", ClipSource::Color([1.0, 0.0, 0.0, 1.0]), 0.0, 2.0));
        let mut r = Renderer::new();
        let img = r.render(&p, 1.0, 64, 36);
        let px = img.get(32, 18);
        assert!(px[0] > 0.99 && px[1] < 0.01);
        // outside clip → background black
        let img = r.render(&p, 3.0, 64, 36);
        assert!(img.get(32, 18)[0] < 0.01);
    }

    #[test]
    fn cross_dissolve_midpoint() {
        let mut p = Project::default();
        p.settings.width = 32;
        p.settings.height = 18;
        let t = p.tracks[0].id;
        p.clips.push(Clip::new(t, "r", ClipSource::Color([1.0, 0.0, 0.0, 1.0]), 0.0, 2.0));
        let mut b = Clip::new(t, "b", ClipSource::Color([0.0, 0.0, 1.0, 1.0]), 2.0, 2.0);
        b.transition_in = Some(transitions::Transition::new(transitions::TransitionKind::CrossDissolve, 1.0));
        p.clips.push(b);
        let mut r = Renderer::new();
        let img = r.render(&p, 2.0, 32, 18);
        let px = img.get(16, 9);
        assert!((px[0] - 0.5).abs() < 0.05 && (px[2] - 0.5).abs() < 0.05, "{px:?}");
    }

    #[test]
    fn track_matte_cuts_layer() {
        let mut p = Project::default();
        p.settings.width = 32;
        p.settings.height = 18;
        let (v1, v2) = (p.tracks[0].id, p.tracks[1].id);
        let mut red = Clip::new(v1, "r", ClipSource::Color([1.0, 0.0, 0.0, 1.0]), 0.0, 2.0);
        red.matte = MatteMode::Alpha;
        p.clips.push(red);
        // matte: a small white box in the middle
        let shape = ClipSource::Shape { kind: ShapeKind::Rectangle, w: 10.0, h: 10.0, fill: [1.0; 4], stroke: [1.0; 4], stroke_width: 0.0, corner: 0.0 };
        let mut m = Clip::new(v2, "m", shape, 0.0, 2.0);
        m.fit = FitMode::Original;
        p.clips.push(m);
        let mut r = Renderer::new();
        let img = r.render(&p, 1.0, 32, 18);
        assert!(img.get(16, 9)[0] > 0.9, "inside matte shows red");
        assert!(img.get(1, 1)[0] < 0.05, "outside matte is background");
        assert!(img.get(16, 9)[2] < 0.05, "matte layer itself is hidden");
    }

    #[test]
    fn particles_render() {
        let mut p = Project::default();
        p.settings.width = 64;
        p.settings.height = 36;
        let t = p.tracks[0].id;
        p.clips.push(Clip::new(t, "p", ClipSource::Particles(crate::particles::ParticleSystem::default()), 0.0, 3.0));
        let mut r = Renderer::new();
        let img = r.render(&p, 2.0, 64, 36);
        assert!(img.px.iter().any(|q| q[0] > 0.2), "particles drew something");
    }

    #[test]
    fn title_renders_pixels() {
        let mut p = Project::default();
        p.settings.width = 320;
        p.settings.height = 180;
        let t = p.tracks[2].id;
        let mut td = TitleData::default();
        td.size = 40.0;
        td.animation = TextAnimation::None;
        p.clips.push(Clip::new(t, "title", ClipSource::Title(td), 0.0, 2.0));
        let mut r = Renderer::new();
        let img = r.render(&p, 1.0, 320, 180);
        let lit = img.px.iter().filter(|p| p[0] > 0.5).count();
        assert!(lit > 100, "title should draw white pixels, got {lit}");
    }
}

/// Multiply `layer` by the matte derived from `m` (None = empty matte).
fn apply_matte(layer: &mut Img, m: Option<&Img>, mode: MatteMode) {
    layer.px.par_iter_mut().enumerate().for_each(|(i, p)| {
        let (a, l) = match m {
            Some(m) => {
                let q = m.px[i];
                let l = if q[3] > 1e-6 { img::luma(&[q[0] / q[3], q[1] / q[3], q[2] / q[3]]) * q[3] } else { 0.0 };
                (q[3], l)
            }
            None => (0.0, 0.0),
        };
        let k = match mode {
            MatteMode::None => 1.0,
            MatteMode::Alpha => a,
            MatteMode::AlphaInverted => 1.0 - a,
            MatteMode::Luma => l,
            MatteMode::LumaInverted => 1.0 - l,
        };
        for c in p.iter_mut() {
            *c *= k;
        }
    });
}
