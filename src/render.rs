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
    /// Probed video-stinger files.
    stingers: HashMap<std::path::PathBuf, Option<crate::model::MediaItem>>,
    /// Plans may hand video frames over as YUV planes (the GPU converts them).
    pub yuv_sources: bool,
    /// Clips drawn partly on the CPU (up to a processor-only effect) in GPU plans.
    pub cpu_heads: u64,
    /// Burned-in subtitles of the last planned frame, by content.
    subtitle_frame: Option<(u64, Arc<Img>)>,
    /// Pictures the GPU draws (GPU mode), kept by content so the compositor
    /// keeps their textures while they stay the same.
    gen_cache: Vec<(u64, Arc<crate::gpu::draw::Generated>)>,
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
        Self { pool: DecoderPool::new(), cache: HashMap::new(), cache_order: VecDeque::new(), frames: 0, stingers: HashMap::new(), yuv_sources: false, cpu_heads: 0, subtitle_frame: None, gen_cache: Vec::new() }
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
            let t = held_time(&track.effects, 0.0, t);
            // Adjustment layers act on the canvas so far.
            if let Some(c) = clips.iter().find(|c| c.contains(t) && matches!(c.source, ClipSource::Adjustment)) {
                if !c.disabled {
                    let local = c.local(t);
                    let mut fx = canvas.clone();
                    effects::apply_chain(&c.effects, &mut fx, &FxCtx { local_t: local, time: t, scale });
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
                effects::apply_chain(&track.effects, &mut layer, &FxCtx { local_t: t, time: t, scale });
                let mode = if track.blend != img::BlendMode::Normal { track.blend } else { blend };
                img::composite(&mut canvas, &layer, mode, (track.opacity / 100.0).clamp(0.0, 1.0));
            }
        }
        if p.subtitles.iter().any(|s| s.burn_in) {
            crate::subtitles::burn(p, &mut canvas, t, scale);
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
                return Some((self.transition(tr, &la, &lb, prog), b.blend));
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
                layer = self.transition(tr, &Img::new(w, h), &layer, (local / d) as f32);
            }
        }
        if let Some(tr) = &c.transition_out {
            let d = tr.duration.min(c.duration);
            let next_has_in = next.map(|n| n.transition_in.is_some()).unwrap_or(false);
            if !next_has_in && t > c.end() - d {
                let prog = ((t - (c.end() - d)) / d) as f32;
                layer = self.transition(tr, &layer, &Img::new(w, h), prog);
            }
        }
        Some((layer, c.blend))
    }

    /// Apply a transition, decoding the video stinger of custom transitions.
    pub fn transition(&mut self, tr: &transitions::Transition, a: &Img, b: &Img, p: f32) -> Img {
        let p = tr.eased(p);
        if let Some(c) = tr.custom.as_ref().filter(|_| tr.kind == transitions::TransitionKind::Custom)
            && let Some(sm) = &c.stinger_media {
                let frame = self.stinger_frame(sm, p, a.w, a.h);
                return transitions::apply_custom_with(c, a, b, p, frame.as_ref());
            }
        transitions::apply(tr, a, b, p)
    }

    /// Length of a video stinger in seconds (None if it can't be read).
    pub fn stinger_duration(&mut self, path: &std::path::Path) -> Option<f64> {
        self.stinger_item(path).map(|m| m.duration)
    }

    fn stinger_item(&mut self, path: &std::path::Path) -> Option<crate::model::MediaItem> {
        self.stingers.entry(path.to_path_buf()).or_insert_with(|| crate::media::probe(path).ok().filter(|m| m.has_video)).clone()
    }

    /// The keyed stinger frame at progress `p` (the stinger is stretched over the transition).
    pub fn stinger_frame(&mut self, sm: &transitions::StingerMedia, p: f32, w: usize, h: usize) -> Option<Img> {
        let item = self.stinger_item(&sm.path)?;
        let key = hash_key(&("stinger", sm.path.to_string_lossy().as_ref()));
        let step = ((item.width as usize / w.max(1)).max(1)).min(8);
        let t = (p.clamp(0.0, 1.0) as f64) * item.duration;
        let f = self.pool.frame(key, &item, t, step)?;
        let mut im = if f.w == w && f.h == h { (*f).clone() } else { f.resized(w, h) };
        transitions::key_stinger(&mut im, sm.key, sm.tolerance);
        Some(im)
    }

    /// Decode source frame `idx` of a clip. Each neighbour slot uses its own
    /// decoder so playback stays a forward read for all of them.
    fn frame_idx(&mut self, c: &Clip, m: &MediaItem, idx: i64, slot: u64, step: usize) -> Option<Arc<Img>> {
        let fps = m.fps.max(1.0);
        let last = ((m.duration * fps).floor() as i64 - 1).max(0);
        let i = idx.clamp(0, last);
        let key = c.id ^ (slot.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        self.pool.frame(key, m, (i as f64 + 0.5) / fps, step)
    }

    /// Frame interpolation (blend / optical flow) and noise reduction.
    fn clean_frame(&mut self, c: &Clip, m: &MediaItem, src_t: f64, step: usize) -> Option<Arc<Img>> {
        use crate::flow::FrameInterp;
        let fps = m.fps.max(1.0);
        let pos = src_t * fps - 0.5;
        let i0 = pos.floor() as i64;
        let frac = (pos - i0 as f64) as f32;
        if c.frame_interp == FrameInterp::Nearest {
            // the frame the decoder would show
            return self.denoised(c, m, (src_t * fps).floor() as i64, step);
        }
        if !(0.02..=0.98).contains(&frac) {
            // close enough to a real frame
            return self.denoised(c, m, if frac > 0.5 { i0 + 1 } else { i0 }, step);
        }
        let q = (frac * 32.0).round() as i32;
        let key = hash_key(&("interp", c.id, i0, q, step, c.frame_interp as u8, format!("{:?}", c.denoise)));
        if let Some(img) = self.cache.get(&key) {
            return Some(img.clone());
        }
        let a = self.denoised(c, m, i0, step)?;
        let b = self.denoised(c, m, i0 + 1, step)?;
        let out = match c.frame_interp {
            // on the graphics card when compositing there
            FrameInterp::OpticalFlow => self.yuv_sources.then(|| crate::gpu::flow::interpolate(&a, &b, frac)).flatten().unwrap_or_else(|| crate::flow::interpolate(&a, &b, frac)),
            _ => crate::flow::blend(&a, &b, frac),
        };
        Some(self.cached(key, || out))
    }

    /// Source frame `i`, denoised when the clip asks for it.
    fn denoised(&mut self, c: &Clip, m: &MediaItem, i: i64, step: usize) -> Option<Arc<Img>> {
        let Some(d) = c.denoise else { return self.frame_idx(c, m, i, 0, step) };
        let key = hash_key(&("denoise", c.id, i, step, format!("{d:?}")));
        if let Some(img) = self.cache.get(&key) {
            return Some(img.clone());
        }
        let center = self.frame_idx(c, m, i, 0, step)?;
        let r = d.radius.clamp(1, 2) as i64;
        let mut neigh = Vec::new();
        if d.temporal > 0.0 {
            for k in 1..=r {
                // slots: 1..=2 before, 3..=4 after (each its own decoder)
                if let Some(f) = self.frame_idx(c, m, i - k, k as u64, step) {
                    neigh.push(f);
                }
                if let Some(f) = self.frame_idx(c, m, i + k, 2 + k as u64, step) {
                    neigh.push(f);
                }
            }
        }
        let refs: Vec<&Img> = neigh.iter().map(|a| a.as_ref()).collect();
        let out = self.yuv_sources.then(|| crate::gpu::flow::denoise(&center, &refs, &d)).flatten().unwrap_or_else(|| crate::flow::denoise(&center, &refs, &d));
        Some(self.cached(key, || out))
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
                let (step, src_t) = media_step(c, m, t, pw, ph, scale);
                let still = m.kind == MediaKind::Image || m.fps <= 0.0;
                let mut img = None;
                if !still && (c.frame_interp != crate::flow::FrameInterp::Nearest || c.denoise.is_some()) {
                    img = self.clean_frame(c, m, src_t, step);
                }
                let Some(img) = img.or_else(|| self.pool.frame(c.id, m, src_t, step)) else {
                    return Some((Arc::new(Img::filled(16, 9, [0.45, 0.05, 0.08, 1.0])), nw, nh));
                };
                // the frame's identity: time (interpolated frames differ in between) + cleanup settings
                let fi = if still { 0 } else if c.frame_interp == crate::flow::FrameInterp::Nearest { (src_t * m.fps.max(1.0)).floor() as i64 } else { (src_t * 1000.0).round() as i64 };
                let mut img = img;
                let mut done = String::new();
                // face blur, in source pixels (before any transform or effect)
                if let Some(fb) = c.face_blur.as_ref().filter(|f| f.enabled && !f.people.is_empty()) {
                    let rects = fb.rects(src_t);
                    if !rects.is_empty() {
                        done = fb.key();
                        let key = hash_key(&("faces", c.id, fi, step, &done, c.frame_interp as u8, format!("{:?}", c.denoise)));
                        // (in GPU mode a video frame's faces are blurred by
                        // the compositor: see `yuv_parts`)
                        let src = img.clone();
                        img = self.cached(key, || {
                            let mut o = (*src).clone();
                            crate::faces::apply(&mut o, &rects, fb);
                            o
                        });
                    }
                }
                // background removal
                if let Some(cut) = c.cutout.as_ref().filter(|k| k.enabled && k.key != 0)
                    && let Some(seq) = crate::cutout::mattes(cut.key)
                    && let Some(matte) = if still { seq.frames.first() } else { seq.at(src_t) }
                {
                    let key = hash_key(&("cutout", c.id, fi, step, cut.render_key(), &done, c.frame_interp as u8, format!("{:?}", c.denoise)));
                    let src = img.clone();
                    let gpu = self.yuv_sources;
                    img = self.cached(key, || {
                        gpu.then(|| crate::gpu::retouch::cutout(&src, matte, cut)).flatten().unwrap_or_else(|| {
                            let mut o = (*src).clone();
                            crate::cutout::apply(&mut o, matte, cut);
                            o
                        })
                    });
                }
                Some((img, nw, nh))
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
            ClipSource::MotionGraphic(mg) => {
                // designed on a 1920-wide reference canvas, so it scales with the project
                let local = c.local(t) as f32;
                let k = pw / crate::motion::REF_W;
                Some((Arc::new(mg.render(local, w, h, scale * k, crate::motion::REF_W, ph / k)), pw, ph))
            }
        }
    }

    /// Render a clip into a composition-sized transparent layer (with
    /// motion blur when enabled).
    pub fn layer(&mut self, p: &Project, c: &Clip, t: f64, w: usize, h: usize, scale: f32) -> Option<Img> {
        if c.disabled {
            return None;
        }
        let t = held_time(&c.effects, c.start, t);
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
        let parts = self.layer_parts(p, c, t, w, h, scale, true)?;
        let mut layer = Img::new(w, h);
        if let Some((src, nw, nh, xf)) = &parts {
            draw_transformed(&mut layer, src, *nw, *nh, xf, scale);
        }
        effects::apply_chain(&c.effects, &mut layer, &FxCtx { local_t: c.local(t).clamp(0.0, c.duration), time: t, scale });
        Some(layer)
    }

    /// What a clip draws before its effects: the source (cropped and
    /// masked), its natural size and its transform. `Some(None)` when the
    /// layer is invisible (no opacity or no size).
    #[allow(clippy::type_complexity, clippy::too_many_arguments)]
    fn layer_parts(&mut self, p: &Project, c: &Clip, t: f64, w: usize, h: usize, scale: f32, shapes: bool) -> Option<Option<(Arc<Img>, f32, f32, XForm)>> {
        let (src, nw, nh) = self.source(p, c, t, w, h, scale)?;
        // crop and masks: here, or on the GPU (`shapes == false`)
        let src = if c.crop.is_none() || !shapes { src } else { Arc::new(apply_crop(&src, &c.crop)) };
        let src = if c.masks.is_empty() || !shapes {
            src
        } else {
            let mut m = (*src).clone();
            let k = m.w as f32 / nw.max(1.0);
            crate::mask::apply(&c.masks, &mut m, c.local(t).clamp(0.0, c.duration), k);
            Arc::new(m)
        };
        Some(Self::clip_xform(p, c, t, nw, nh).map(|xf| (src, nw, nh, xf)))
    }

    /// A clip's transform at `t` (with a title's animation). `None` when it
    /// draws nothing (no opacity or no size).
    fn clip_xform(p: &Project, c: &Clip, t: f64, nw: f32, nh: f32) -> Option<XForm> {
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
            return None;
        }
        Some(xf)
    }

    /// A picture the GPU draws itself (GPU mode): colours, gradients,
    /// shapes, particles and titles, with the clip's natural size and
    /// transform. `None` for other sources; `Some(None)` when it draws nothing.
    #[allow(clippy::type_complexity)]
    fn gen_parts(&mut self, p: &Project, c: &Clip, t: f64, w: usize, h: usize, scale: f32) -> Option<Option<(LayerSrc, f32, f32, XForm)>> {
        use crate::gpu::draw::{Gen, Generated, Particles};
        if !self.yuv_sources {
            return None;
        }
        let (pw, ph) = (p.settings.width as f32, p.settings.height as f32);
        let mut cache = |key: u64, make: &mut dyn FnMut() -> Generated| -> Arc<Generated> {
            if let Some(g) = self.gen_cache.iter().find(|(k, _)| *k == key) {
                return g.1.clone();
            }
            let g = Arc::new(make());
            self.gen_cache.push((key, g.clone()));
            if self.gen_cache.len() > 32 {
                self.gen_cache.remove(0);
            }
            g
        };
        let (g, nw, nh) = match &c.source {
            ClipSource::Color(col) => {
                let key = hash_key(&("gcolor", w, h, col.map(|x| x.to_bits())));
                (cache(key, &mut || Generated { w, h, what: Gen::Fill(*col) }), pw, ph)
            }
            ClipSource::Gradient { a, b, angle, radial } => {
                let key = hash_key(&("ggrad", w, h, a.map(|x| x.to_bits()), b.map(|x| x.to_bits()), angle.to_bits(), *radial));
                (cache(key, &mut || Generated { w, h, what: Gen::Gradient { a: *a, b: *b, angle: *angle, radial: *radial } }), pw, ph)
            }
            ClipSource::Shape { kind, w: sw, h: sh, fill, stroke, stroke_width, corner } => {
                let k = scale.max(0.05);
                let iw = ((sw * k).ceil() as usize).clamp(1, 8192);
                let ih = ((sh * k).ceil() as usize).clamp(1, 8192);
                let ellipse = *kind == ShapeKind::Ellipse;
                let key = hash_key(&("gshape", ellipse, iw, ih, fill.map(|x| x.to_bits()), stroke.map(|x| x.to_bits()), stroke_width.to_bits(), corner.to_bits(), k.to_bits()));
                let what = || Gen::Shape { ellipse, fill: *fill, stroke: *stroke, stroke_width: *stroke_width * k, corner: *corner * k };
                (cache(key, &mut || Generated { w: iw, h: ih, what: what() }), *sw, *sh)
            }
            ClipSource::Particles(ps) => {
                let sprite = if ps.shape == crate::particles::ParticleShape::Image { ps.image.as_deref().and_then(crate::particles::sprite) } else { None };
                let what = Gen::Particles(Box::new(Particles { system: ps.clone(), t: c.local(t) as f32, pw, ph, scale, sprite }));
                (Arc::new(Generated { w, h, what }), pw, ph)
            }
            ClipSource::Title(td) => {
                let local = c.local(t).clamp(0.0, c.duration);
                let st = text::anim_state(td, local, c.duration, ph);
                let key = hash_key(&("gtitle", format!("{td:?}"), w, h, st.key()));
                (cache(key, &mut || Generated { w, h, what: Gen::Title(Box::new(crate::gpu::draw_title::TitleDraw::new(td, w, h, scale, &st))) }), pw, ph)
            }
            ClipSource::MotionGraphic(mg) => {
                // designed on a 1920-wide reference canvas, so it scales with the project
                let local = c.local(t) as f32;
                let k = pw / crate::motion::REF_W;
                let what = Gen::Motion(Box::new(crate::gpu::draw_motion::MotionDraw::new(mg, local, w, h, scale * k, crate::motion::REF_W, ph / k)));
                (Arc::new(Generated { w, h, what }), pw, ph)
            }
            _ => return None,
        };
        Some(Self::clip_xform(p, c, t, nw, nh).map(|xf| (LayerSrc::Gen(g), nw, nh, xf)))
    }

    /// A plain video clip's frame as YUV planes (converted on the GPU, and
    /// its faces blurred and background removed there), with its natural
    /// size and transform. `None` when the frame needs work on the CPU first
    /// (frame blending, noise reduction) or the format has no GPU conversion.
    fn yuv_parts(&mut self, p: &Project, c: &Clip, t: f64, _w: usize, _h: usize, scale: f32) -> Option<(LayerSrc, f32, f32, XForm)> {
        if !self.yuv_sources || c.frame_interp != crate::flow::FrameInterp::Nearest || c.denoise.is_some() {
            return None;
        }
        let ClipSource::Media(id) = &c.source else { return None };
        let m = p.media(*id)?;
        if !m.has_video || m.kind != MediaKind::Video || m.fps <= 0.0 {
            return None;
        }
        let (pw, ph) = (p.settings.width as f32, p.settings.height as f32);
        let (nw, nh) = m.natural_size();
        let (step, src_t) = media_step(c, m, t, pw, ph, scale);
        let f = self.pool.frame_yuv(c.id, m, src_t, step)?;
        let xf = XForm::of(c, c.local(t).clamp(0.0, c.duration), nw, nh, pw, ph);
        if xf.opacity <= 0.0 || xf.sx.abs() < 1e-5 || xf.sy.abs() < 1e-5 {
            return None;
        }
        // face blur and background removal, as `source` does on the CPU
        let faces = c.face_blur.as_ref().filter(|f| f.enabled && !f.people.is_empty()).map(|fb| {
            let style = crate::faces::FaceBlur { style: fb.style, strength: fb.strength, expand: fb.expand, feather: fb.feather, color: fb.color, ..Default::default() };
            (fb.rects(src_t), style)
        });
        let faces = faces.filter(|(r, _)| !r.is_empty());
        let cut = c.cutout.as_ref().filter(|k| k.enabled && k.key != 0).and_then(|cut| {
            let seq = crate::cutout::mattes(cut.key)?;
            let m = seq.at(src_t)?;
            let i = seq.frames.iter().position(|x| std::ptr::eq(x, m))?;
            Some((seq.clone(), i, cut.clone()))
        });
        if faces.is_none() && cut.is_none() {
            return Some((LayerSrc::Yuv(f), nw, nh, xf));
        }
        let r = crate::gpu::retouch::Retouch { faces, cut };
        Some((LayerSrc::Retouched(f, Arc::new(r)), nw, nh, xf))
    }

    /// The frame as a list of layers for the GPU compositor: plain clips
    /// go as their source picture + transform + fused colour effects, the
    /// rest (transitions, motion blur, spatial effects) as a layer rendered
    /// here. `None` when the frame needs the whole CPU pipeline
    /// (adjustment layers, track mattes, burned-in subtitles).
    pub fn plan(&mut self, p: &Project, t: f64, w: usize, h: usize) -> Option<FramePlan> {
        self.frames += 1;
        if self.frames.is_multiple_of(60) {
            self.pool.gc(600);
        }
        let scale = w as f32 / p.settings.width as f32;
        let mut plan = FramePlan { w, h, background: img::premul(p.settings.background), layers: Vec::new() };
        let video_tracks: Vec<Track> = p.video_tracks().cloned().collect();
        let mut consumed: Vec<Id> = Vec::new();
        for (ti, track) in video_tracks.iter().enumerate() {
            if track.muted || consumed.contains(&track.id) {
                continue;
            }
            let clips: Vec<Clip> = p.track_clips(track.id).into_iter().cloned().collect();
            let t = held_time(&track.effects, 0.0, t);
            // an adjustment layer: its effects on the frame so far, mixed by its opacity
            if let Some(c) = clips.iter().find(|c| c.contains(t) && matches!(c.source, ClipSource::Adjustment)) {
                if !c.disabled {
                    let local = c.local(t);
                    let stages = gpu_stages(&c.effects, &FxCtx { local_t: local, time: t, scale }, (w, h))?;
                    let opacity = (c.transform.opacity.eval(local) / 100.0).clamp(0.0, 1.0);
                    plan.layers.push(PlanLayer::group(Group::Adjust { opacity }, stages, BlendMode::Normal, (w, h)));
                }
                continue;
            }
            let track_fx = FxCtx { local_t: t, time: t, scale };
            let track_stages = gpu_stages(&track.effects, &track_fx, (w, h));
            let track_opacity = (track.opacity / 100.0).clamp(0.0, 1.0);
            let blend_of = |b: BlendMode| if track.blend != BlendMode::Normal { track.blend } else { b };
            // a track matte: the active clip is cut by the track above it
            let matte = clips.iter().find(|c| c.contains(t)).map(|c| c.matte).unwrap_or(MatteMode::None);
            if matte != MatteMode::None
                && let Some(mt) = video_tracks.get(ti + 1)
            {
                consumed.push(mt.id);
                let mclips: Vec<Clip> = p.track_clips(mt.id).into_iter().cloned().collect();
                let gpu = match &track_stages {
                    Some(tst) => self.track_content(p, &clips, t, w, h, scale).zip(self.track_content(p, &mclips, t, w, h, scale)).map(|(c, m)| (c, m, tst)),
                    None => None,
                };
                match gpu {
                    Some((Some(content), m, tst)) => {
                        let blend = blend_of(content.blend);
                        let mut l = PlanLayer::group(Group::Matte { layer: Box::new(content), matte: m.map(Box::new), mode: matte }, tst.clone(), blend, (w, h));
                        l.track_opacity = track_opacity;
                        plan.layers.push(l);
                    }
                    Some((None, _, _)) => {}
                    None => {
                        // on the CPU, as `render`
                        if let Some((mut layer, blend)) = self.render_track(p, &clips, t, w, h, scale) {
                            let mlayer = self.render_track(p, &mclips, t, w, h, scale).map(|(l, _)| l);
                            apply_matte(&mut layer, mlayer.as_ref(), matte);
                            effects::apply_chain(&track.effects, &mut layer, &track_fx);
                            plan.layers.push(PlanLayer::image(Arc::new(layer), blend_of(blend), track_opacity));
                        }
                    }
                }
                continue;
            }
            if let Some(tst) = &track_stages {
                // a clip without a transition at this instant, or a transition
                // the GPU can do, with effects the GPU has
                let gpu = match plain_clip(&clips, t) {
                    Some(c) => self.clip_layer(p, c, t, w, h, scale, tst),
                    None => self.transition_layer(p, &clips, t, w, h, scale, tst),
                };
                if let Some(l) = gpu {
                    if let Some(mut l) = l {
                        l.blend = blend_of(l.blend);
                        l.track_opacity = track_opacity;
                        plan.layers.push(l);
                    }
                    continue;
                }
            }
            if let Some((mut layer, blend)) = self.render_track(p, &clips, t, w, h, scale) {
                let mut l = match &track_stages {
                    // track effects on the GPU
                    Some(tst) => {
                        let (steps, fx) = split_stages(tst.clone());
                        let mut l = PlanLayer::image(Arc::new(layer), blend_of(blend), track_opacity);
                        l.steps = steps;
                        l.fx = fx;
                        l
                    }
                    None => {
                        effects::apply_chain(&track.effects, &mut layer, &track_fx);
                        PlanLayer::image(Arc::new(layer), blend_of(blend), track_opacity)
                    }
                };
                l.track_opacity = track_opacity;
                plan.layers.push(l);
            }
        }
        // burned-in subtitles over everything, drawn again only when they change
        if let Some(subs) = self.burned_subtitles(p, t, w, h, scale) {
            plan.layers.push(PlanLayer::image(subs, BlendMode::Normal, 1.0));
        }
        Some(plan)
    }

    /// What a track draws at `t` as a GPU layer, before the track's own
    /// effects (as `render_track`). `None` when it needs the CPU.
    fn track_content(&mut self, p: &Project, clips: &[Clip], t: f64, w: usize, h: usize, scale: f32) -> Option<Option<PlanLayer>> {
        match plain_clip(clips, t) {
            Some(c) => self.clip_layer(p, c, t, w, h, scale, &[]),
            None if clips.iter().any(|c| c.contains(t)) => self.transition_layer(p, clips, t, w, h, scale, &[]),
            None => Some(None),
        }
    }

    /// The burned-in subtitles at `t` on a transparent frame (as
    /// `subtitles::burn` draws them), kept while the captions stay the same.
    fn burned_subtitles(&mut self, p: &Project, t: f64, w: usize, h: usize, scale: f32) -> Option<Arc<Img>> {
        let mut key = std::hash::DefaultHasher::new();
        let mut any = false;
        for (i, tr) in p.subtitles.iter().enumerate().filter(|(_, t)| t.burn_in) {
            if let Some(cue) = tr.cue_at(t) {
                any = true;
                (i, &cue.text, format!("{:?}", tr.style)).hash(&mut key);
            }
        }
        if !any {
            return None;
        }
        (w, h, scale.to_bits(), p.settings.height).hash(&mut key);
        let key = key.finish();
        if let Some((k, img)) = &self.subtitle_frame
            && *k == key
        {
            return Some(img.clone());
        }
        let mut img = Img::new(w, h);
        crate::subtitles::burn(p, &mut img, t, scale);
        let img = Arc::new(img);
        self.subtitle_frame = Some((key, img.clone()));
        Some(img)
    }

    /// A clip as a GPU layer: its source, transform, crop, masks and
    /// effects, then `extra` (the track's effects). Motion blur becomes an
    /// average of samples. `None` when part of it needs the CPU,
    /// `Some(None)` when it draws nothing.
    #[allow(clippy::too_many_arguments)]
    fn clip_layer(&mut self, p: &Project, c: &Clip, t: f64, w: usize, h: usize, scale: f32, extra: &[FxStage]) -> Option<Option<PlanLayer>> {
        if c.disabled {
            return Some(None);
        }
        let t = held_time(&c.effects, c.start, t);
        if let Some(mb) = c.motion_blur.filter(|m| m.samples >= 2 && m.shutter > 0.0) {
            // as `layer`: samples across the shutter, missing ones count as transparent
            let n = mb.samples.clamp(2, 32);
            let span = p.settings.frame_dur() * (mb.shutter as f64 / 360.0);
            let mut samples = Vec::with_capacity(n as usize);
            for k in 0..n {
                let tt = t + span * (k as f64 / (n - 1) as f64 - 0.5);
                samples.push(self.clip_once(p, c, tt.clamp(c.start, c.end() - 1e-6), w, h, scale, &[])?);
            }
            if samples.iter().all(Option::is_none) {
                return Some(None);
            }
            return Some(Some(PlanLayer::group(Group::Average(samples), extra.to_vec(), c.blend, (w, h))));
        }
        self.clip_once(p, c, t, w, h, scale, extra)
    }

    /// One drawing of a clip at `t` (no motion blur).
    #[allow(clippy::too_many_arguments)]
    fn clip_once(&mut self, p: &Project, c: &Clip, t: f64, w: usize, h: usize, scale: f32, extra: &[FxStage]) -> Option<Option<PlanLayer>> {
        let local = c.local(t).clamp(0.0, c.duration);
        let Some(mut stages) = gpu_stages(&c.effects, &FxCtx { local_t: local, time: t, scale }, (w, h)) else {
            return self.cpu_head(p, c, t, w, h, scale, extra);
        };
        stages.extend(extra.iter().cloned());
        let (steps, fx) = split_stages(stages);
        // video straight from the decoder as YUV, a picture the GPU draws, else the prepared picture
        let parts = match self.yuv_parts(p, c, t, w, h, scale) {
            Some(y) => Some(y),
            None => match self.gen_parts(p, c, t, w, h, scale) {
                Some(g) => g,
                None => match self.layer_parts(p, c, t, w, h, scale, false) {
                    Some(Some((src, nw, nh, xf))) => Some((LayerSrc::Img(src), nw, nh, xf)),
                    _ => None,
                },
            },
        };
        let Some((src, nw, nh, xf)) = parts else { return Some(None) };
        let Some(bbox) = layer_bbox(nw, nh, &xf, scale, w, h) else { return Some(None) };
        let m = src_matrix(src.size(), nw, nh, &xf, scale);
        let (crop, masks) = shape_parts(c, local, src.size(), nw);
        Some(Some(PlanLayer { src, m, bbox, opacity: xf.opacity, steps, fx, blend: c.blend, track_opacity: 1.0, crop, masks, group: None }))
    }

    /// A clip with effects only the processor runs (OpenFX plug-ins and
    /// the like) in GPU mode: drawn on the CPU up to its last such effect,
    /// the effects after it (and the track's) on the GPU, so the rest of
    /// the frame stays there. `None` when it can't be split (motion blur
    /// averages whole drawings).
    #[allow(clippy::too_many_arguments)]
    fn cpu_head(&mut self, p: &Project, c: &Clip, t: f64, w: usize, h: usize, scale: f32, extra: &[FxStage]) -> Option<Option<PlanLayer>> {
        if !self.yuv_sources || c.motion_blur.is_some_and(|m| m.samples >= 2 && m.shutter > 0.0) {
            return None;
        }
        let cx = FxCtx { local_t: c.local(t).clamp(0.0, c.duration), time: t, scale };
        let last = c.effects.iter().rposition(|e| e.enabled && e.mix > 0.0 && gpu_stages(std::slice::from_ref(e), &cx, (w, h)).is_none())?;
        let mut tail = gpu_stages(&c.effects[last + 1..], &cx, (w, h))?;
        tail.extend(extra.iter().cloned());
        let mut head = c.clone();
        head.effects.truncate(last + 1);
        let Some(img) = self.layer_once(p, &head, t, w, h, scale) else { return Some(None) };
        let mut l = PlanLayer::image(Arc::new(img), c.blend, 1.0);
        (l.steps, l.fx) = split_stages(tail);
        self.cpu_heads += 1;
        Some(Some(l))
    }

    /// The transition running on a track at `t` as a GPU layer (as
    /// `render_track` does it on the CPU), then the track's effects.
    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    fn transition_layer(&mut self, p: &Project, clips: &[Clip], t: f64, w: usize, h: usize, scale: f32, extra: &[FxStage]) -> Option<Option<PlanLayer>> {
        // (transition, outgoing, incoming, progress, blend)
        let mut found: Option<(&transitions::Transition, Option<&Clip>, Option<&Clip>, f32, BlendMode)> = None;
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
                found = Some((tr, Some(a), Some(b), ((t - s) / (e - s).max(1e-6)) as f32, b.blend));
                break;
            }
        }
        if found.is_none() {
            let c = clips.iter().find(|c| c.contains(t))?;
            let local = c.local(t);
            let has_prev = clips.iter().any(|o| o.id != c.id && (o.end() - c.start).abs() < TIME_EPS);
            let next = clips.iter().find(|o| o.id != c.id && (o.start - c.end()).abs() < TIME_EPS);
            let tin = c.transition_in.as_ref().filter(|tr| !has_prev && local < tr.duration.min(c.duration));
            let next_has_in = next.is_some_and(|n| n.transition_in.is_some());
            let tout = c.transition_out.as_ref().filter(|tr| !next_has_in && t > c.end() - tr.duration.min(c.duration));
            found = match (tin, tout) {
                // in and out at once (a very short clip): on the CPU
                (Some(_), Some(_)) => return None,
                (Some(tr), None) => Some((tr, None, Some(c), (local / tr.duration.min(c.duration)) as f32, c.blend)),
                (None, Some(tr)) => {
                    let d = tr.duration.min(c.duration);
                    Some((tr, Some(c), None, ((t - (c.end() - d)) / d) as f32, c.blend))
                }
                (None, None) => return None,
            };
        }
        let (tr, a, b, prog, blend) = found?;
        if !crate::gpu::runs_transition(tr) {
            return None;
        }
        let mut side = |c: Option<&Clip>| -> Option<Option<PlanLayer>> {
            match c {
                Some(c) => self.clip_layer(p, c, t, w, h, scale, &[]),
                None => Some(None),
            }
        };
        let la = side(a)?;
        let lb = side(b)?;
        let prog = prog.clamp(0.0, 1.0);
        let custom = tr.custom.as_ref().filter(|_| tr.kind == transitions::TransitionKind::Custom);
        // the stinger and the motion graphic, one image over the result
        let mut overlay: Option<Img> = None;
        if let Some(c) = custom {
            if let Some(sm) = &c.stinger_media {
                overlay = self.stinger_frame(sm, prog, w, h);
            }
            if let Some(mg) = &c.overlay {
                let sc = w as f32 / 1920.0;
                let im = mg.render(prog * mg.duration, w, h, sc, 1920.0, 1920.0 * h as f32 / w as f32);
                match &mut overlay {
                    Some(o) => crate::img::composite(o, &im, BlendMode::Normal, 1.0),
                    None => overlay = Some(im),
                }
            }
        }
        let overlay = overlay.map(|o| Box::new(PlanLayer::image(Arc::new(o), BlendMode::Normal, 1.0)));
        let g = Group::Transition { a: la.map(Box::new), b: lb.map(Box::new), kind: tr.kind, p: tr.eased(prog), soft: tr.softness, custom: custom.cloned().map(Box::new), overlay };
        Some(Some(PlanLayer::group(g, extra.to_vec(), blend, (w, h))))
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

/// Decimation step and source time for a media clip's frame.
fn media_step(c: &Clip, m: &MediaItem, t: f64, pw: f32, ph: f32, scale: f32) -> (usize, f64) {
    let (nw, nh) = m.natural_size();
    let (fx, fy) = fit_scale(c.fit, nw, nh, pw, ph);
    let local = c.local(t).clamp(0.0, c.duration);
    let s = c.transform.scale.eval(local) / 100.0 * (c.transform.scale_x.eval(local).max(c.transform.scale_y.eval(local)) / 100.0);
    let disp = nw * fx.max(fy) * s.abs() * scale;
    let step = ((nw / disp.max(1.0)).floor() as usize).clamp(1, 8);
    (step, c.source_time(t).clamp(0.0, m.duration))
}

/// The time a Low Frame Rate effect holds `t` at: the start of its held
/// frame, counted from `origin` (the clip's start, or 0 on a track).
/// Stutter moves each frame boundary by up to 45 % of a frame, so the holds
/// are uneven but still in order.
pub fn held_time(fx: &[effects::Effect], origin: f64, t: f64) -> f64 {
    let mut t = t;
    for e in fx.iter().filter(|e| e.enabled && e.kind == effects::EffectKind::LowFrameRate) {
        let local = (t - origin).max(0.0);
        let v = effects::param_values(e, &FxCtx { local_t: local, time: t, scale: 1.0 });
        let fps = v[0].clamp(0.1, 240.0) as f64;
        let stutter = (v[1] / 100.0).clamp(0.0, 1.0) as f64;
        let edge = |k: i64| -> f64 {
            let jitter = if stutter > 0.0 { (hash_key(&("lowfps", k)) % 10_000) as f64 / 10_000.0 * 2.0 - 1.0 } else { 0.0 };
            (k as f64 + 0.45 * stutter * jitter) / fps
        };
        // nudged so a time exactly on a frame boundary stays in its frame
        let mut k = ((local + 1e-9) * fps).floor() as i64;
        if local + 1e-9 < edge(k) {
            k -= 1;
        } else if local + 1e-9 >= edge(k + 1) {
            k += 1;
        }
        t = origin + edge(k).clamp(0.0, local);
    }
    t
}

fn hash_key<T: Hash>(v: &T) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

/// The frame for the GPU compositor (see [`Renderer::plan`]).
pub struct FramePlan {
    pub w: usize,
    pub h: usize,
    /// Premultiplied background colour.
    pub background: [f32; 4],
    /// Bottom layer first.
    pub layers: Vec<PlanLayer>,
}

/// A layer's picture: prepared on the CPU, or video frame planes the GPU
/// converts from YUV itself (then retouched there: face blur, background
/// removal).
#[derive(Clone)]
pub enum LayerSrc {
    Img(Arc<Img>),
    Yuv(Arc<crate::media::YuvFrame>),
    Retouched(Arc<crate::media::YuvFrame>, Arc<crate::gpu::retouch::Retouch>),
    /// Drawn by the GPU itself (colours, gradients, shapes, particles, titles).
    Gen(Arc<crate::gpu::draw::Generated>),
}

impl LayerSrc {
    pub fn size(&self) -> (usize, usize) {
        match self {
            LayerSrc::Img(i) => (i.w, i.h),
            LayerSrc::Yuv(f) | LayerSrc::Retouched(f, _) => (f.w, f.h),
            LayerSrc::Gen(g) => (g.w, g.h),
        }
    }
}

/// An effect run on the GPU after a layer is drawn.
#[derive(Clone, Debug)]
pub enum FxStage {
    /// A fused run of per-pixel colour operations.
    Fused(Vec<crate::pixelops::Step>),
    /// A spatial effect (blur, glow, shadow, mosaic…) with its evaluated parameters.
    Spatial(GpuFx),
    /// An effect restricted to a region: the stage runs on the whole
    /// layer, then blends in by `mix` × the mask's weight.
    Masked(Box<FxStage>, EffectMaskU),
    /// A node graph, mixed in by the effect's mix (0..1).
    Graph(Box<GpuGraph>, f32),
}

/// A node graph as GPU passes: nodes in evaluation order, each reading
/// earlier ones by index.
#[derive(Clone, Debug)]
pub struct GpuGraph {
    pub nodes: Vec<GNode>,
    pub out: usize,
}

#[derive(Clone, Debug)]
pub enum GNode {
    /// The image the graph runs on.
    Input,
    /// Transparent.
    Empty,
    /// Effects on a node's image.
    Stages(usize, Vec<FxStage>),
    /// Foreground over background: blend mode, opacity 0..1.
    Merge(usize, usize, crate::img::BlendMode, f32),
    /// Cross-fade from the first to the second by 0..1.
    Mix(usize, usize, f32),
    /// Image kept where the matte is: matte kind (graph.rs MatteKind order).
    Matte(usize, usize, u32),
    /// Move (fraction of the frame), scale, rotation (radians), opacity.
    Transform(usize, [f32; 5]),
    /// Premultiplied colour.
    Solid([f32; 4]),
    /// Two colours (straight), angle in degrees, radial.
    Gradient([f32; 4], [f32; 4], f32, bool),
    /// A picture the GPU draws (a motion graphic), frame-sized.
    Gen(Arc<crate::gpu::draw::Generated>),
}

/// An effect mask for the GPU, as `EffectMask::weights` sees it.
#[derive(Clone, Copy, Debug)]
pub struct EffectMaskU {
    pub mix: f32,
    pub ellipse: bool,
    pub invert: bool,
    /// Centre and half size in layer pixels.
    pub c: [f32; 2],
    pub half: [f32; 2],
    pub feather: f32,
}

#[derive(Clone, Debug)]
pub struct GpuFx {
    pub kind: effects::EffectKind,
    pub v: Vec<f32>,
    pub col: [f32; 4],
    /// Effect mix, 0..1 (1: the effect alone).
    pub mix: f32,
    pub local_t: f64,
    pub time: f64,
    pub scale: f32,
}

/// One layer: `src` drawn with an affine map, its opacity and a fused run
/// of colour operations; then its spatial effects (`fx`, each a few GPU
/// passes over the whole layer); then blended onto the frame.
pub struct PlanLayer {
    pub src: LayerSrc,
    /// Output pixel position (centre at +0.5) → source pixel position:
    /// `sx = m[0]*x + m[1]*y + m[2]`, `sy = m[3]*x + m[4]*y + m[5]`.
    pub m: [f32; 6],
    /// Output pixels drawn: x0, y0, x1, y1 (end exclusive).
    pub bbox: [f32; 4],
    pub opacity: f32,
    pub steps: Vec<crate::pixelops::Step>,
    pub fx: Vec<FxStage>,
    pub blend: BlendMode,
    pub track_opacity: f32,
    /// Source pixels kept (left, top, right, bottom; end exclusive), all
    /// when right <= left.
    pub crop: [f32; 4],
    /// Clip masks over the source: count and records ([`crate::mask::gpu_records`]).
    pub masks: (u32, Vec<[f32; 4]>),
    /// Layers combined into this one (its own `src`, `m`, `steps` unused);
    /// `fx` then runs on the result.
    pub group: Option<Box<Group>>,
}

/// Layers the GPU combines into one.
pub enum Group {
    /// A transition from `a` to `b` (an empty side is transparent).
    /// `custom`: a user-designed transition's design; `overlay`: its video
    /// stinger and motion graphic, drawn over the result.
    Transition { a: Option<Box<PlanLayer>>, b: Option<Box<PlanLayer>>, kind: transitions::TransitionKind, p: f32, soft: f32, custom: Option<Box<transitions::CustomTransition>>, overlay: Option<Box<PlanLayer>> },
    /// Motion blur: the average of the samples (an empty one is transparent).
    Average(Vec<Option<PlanLayer>>),
    /// A track cut by the track above it (`render.rs apply_matte`).
    Matte { layer: Box<PlanLayer>, matte: Option<Box<PlanLayer>>, mode: MatteMode },
    /// An adjustment layer: `fx` runs on the frame so far, which then
    /// changes by `opacity` towards the result.
    Adjust { opacity: f32 },
}

impl PlanLayer {
    /// A finished frame-sized layer, drawn 1:1.
    pub fn image(img: Arc<Img>, blend: BlendMode, track_opacity: f32) -> Self {
        let bbox = [0.0, 0.0, img.w as f32, img.h as f32];
        Self { src: LayerSrc::Img(img), m: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0], bbox, opacity: 1.0, steps: Vec::new(), fx: Vec::new(), blend, track_opacity, crop: [0.0; 4], masks: (0, Vec::new()), group: None }
    }

    /// A frame-sized layer made of other layers, with effects after them.
    pub fn group(g: Group, fx: Vec<FxStage>, blend: BlendMode, (w, h): (usize, usize)) -> Self {
        let mut l = Self::image(Arc::new(Img::new(1, 1)), blend, 1.0);
        l.bbox = [0.0, 0.0, w as f32, h as f32];
        l.fx = fx;
        l.group = Some(Box::new(g));
        l
    }

    /// This layer and every layer inside it.
    pub fn visit<'a>(&'a self, f: &mut dyn FnMut(&'a PlanLayer)) {
        f(self);
        match self.group.as_deref() {
            Some(Group::Transition { a, b, overlay, .. }) => {
                for l in [a, b, overlay].into_iter().flatten() {
                    l.visit(f);
                }
            }
            Some(Group::Average(v)) => {
                for l in v.iter().flatten() {
                    l.visit(f);
                }
            }
            Some(Group::Matte { layer, matte, .. }) => {
                layer.visit(f);
                if let Some(m) = matte {
                    m.visit(f);
                }
            }
            Some(Group::Adjust { .. }) | None => {}
        }
    }
}

/// A clip's crop rectangle and mask records for a source of `size`
/// (as `apply_crop` and `mask::apply` would cut it on the CPU).
fn shape_parts(c: &Clip, local: f64, size: (usize, usize), nw: f32) -> ([f32; 4], (u32, Vec<[f32; 4]>)) {
    let (w, h) = (size.0 as f32, size.1 as f32);
    let crop = if c.crop.is_none() {
        [0.0; 4]
    } else {
        let k = &c.crop;
        let l = (k.left / 100.0 * w) as usize as f32;
        let r = ((1.0 - k.right / 100.0) * w).max(0.0) as usize as f32;
        let t = (k.top / 100.0 * h) as usize as f32;
        let b = ((1.0 - k.bottom / 100.0) * h).max(0.0) as usize as f32;
        // nothing left: a rectangle outside the picture
        if r > l { [l, t, r, b] } else { [-2.0, -2.0, -1.0, -1.0] }
    };
    let masks = crate::mask::gpu_records(&c.masks, size.0, size.1, local, size.0 as f32 / nw.max(1.0));
    (crop, masks)
}

/// The effects as GPU stages, if the GPU can run every active one.
/// One effect at full strength, without its mask, as a GPU stage.
fn one_stage(e: &effects::Effect, cx: &FxCtx, size: (usize, usize)) -> Option<FxStage> {
    if let Some(step) = crate::pixelops::step_for(e, cx) {
        return Some(FxStage::Fused(vec![step]));
    }
    if e.kind == effects::EffectKind::NodeGraph {
        let g = e.graph.as_ref()?.gpu_plan(cx, size)?;
        return Some(FxStage::Graph(Box::new(g), 1.0));
    }
    crate::gpu::runs_on_gpu(e.kind).then(|| FxStage::Spatial(GpuFx { kind: e.kind, v: effects::param_values(e, cx), col: e.color, mix: 1.0, local_t: cx.local_t, time: cx.time, scale: cx.scale }))
}

pub(crate) fn gpu_stages(effects: &[effects::Effect], cx: &FxCtx, size: (usize, usize)) -> Option<Vec<FxStage>> {
    let mut out: Vec<FxStage> = Vec::new();
    for e in effects {
        if !e.enabled || e.mix <= 0.0 {
            continue;
        }
        if e.kind == effects::EffectKind::NodeGraph && e.graph.is_none() {
            continue; // nothing to run
        }
        if e.kind == effects::EffectKind::LowFrameRate {
            continue; // a time effect (`held_time`)
        }
        if let Some(mask) = &e.mask {
            // the effect alone, at full strength, then mixed in through the mask
            let mut whole = e.clone();
            whole.mask = None;
            whole.mix = 100.0;
            let inner = one_stage(&whole, cx, size)?;
            let (fw, fh) = (size.0 as f32, size.1 as f32);
            let mu = EffectMaskU {
                mix: (e.mix / 100.0).clamp(0.0, 1.0),
                ellipse: mask.shape == effects::MaskShape::Ellipse,
                invert: mask.invert,
                c: [mask.x.eval(cx.local_t) * fw, mask.y.eval(cx.local_t) * fh],
                half: [(mask.w.eval(cx.local_t) * fw / 2.0).max(1.0), (mask.h.eval(cx.local_t) * fh / 2.0).max(1.0)],
                feather: (mask.feather * cx.scale).max(0.5),
            };
            out.push(FxStage::Masked(Box::new(inner), mu));
            continue;
        }
        let mix = if e.mix >= 99.95 { 1.0 } else { (e.mix / 100.0).clamp(0.0, 1.0) };
        if let Some(step) = crate::pixelops::step_for(e, cx) {
            match out.last_mut() {
                Some(FxStage::Fused(run)) => run.push(step),
                _ => out.push(FxStage::Fused(vec![step])),
            }
        } else if e.kind == effects::EffectKind::NodeGraph {
            let g = e.graph.as_ref()?.gpu_plan(cx, size)?;
            out.push(FxStage::Graph(Box::new(g), mix));
        } else if crate::gpu::runs_on_gpu(e.kind) {
            out.push(FxStage::Spatial(GpuFx { kind: e.kind, v: effects::param_values(e, cx), col: e.color, mix, local_t: cx.local_t, time: cx.time, scale: cx.scale }));
        } else {
            return None;
        }
    }
    Some(out)
}

/// Leading colour operations (done while drawing the layer) and the rest.
fn split_stages(stages: Vec<FxStage>) -> (Vec<crate::pixelops::Step>, Vec<FxStage>) {
    // neighbouring fused runs (clip effects then track effects) join up
    let mut merged: Vec<FxStage> = Vec::new();
    for st in stages {
        match (merged.last_mut(), st) {
            (Some(FxStage::Fused(a)), FxStage::Fused(b)) => a.extend(b),
            (_, st) => merged.push(st),
        }
    }
    match merged.first() {
        Some(FxStage::Fused(_)) => {
            let FxStage::Fused(steps) = merged.remove(0) else { unreachable!() };
            (steps, merged)
        }
        _ => (Vec::new(), merged),
    }
}

/// The clip showing on a track at `t` when no transition is running
/// (the same tests as `render_track`).
fn plain_clip(clips: &[Clip], t: f64) -> Option<&Clip> {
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
        if t >= b.start - half && t < b.start + half {
            return None;
        }
    }
    let c = clips.iter().find(|c| c.contains(t))?;
    let local = c.local(t);
    let has_prev = clips.iter().any(|o| o.id != c.id && (o.end() - c.start).abs() < TIME_EPS);
    let next = clips.iter().find(|o| o.id != c.id && (o.start - c.end()).abs() < TIME_EPS);
    if let Some(tr) = &c.transition_in
        && !has_prev
        && local < tr.duration.min(c.duration)
    {
        return None;
    }
    if let Some(tr) = &c.transition_out {
        let d = tr.duration.min(c.duration);
        let next_has_in = next.map(|n| n.transition_in.is_some()).unwrap_or(false);
        if !next_has_in && t > c.end() - d {
            return None;
        }
    }
    Some(c)
}

/// Output pixels a transformed layer covers (as `draw_transformed`).
fn layer_bbox(nw: f32, nh: f32, xf: &XForm, scale: f32, w: usize, h: usize) -> Option<[f32; 4]> {
    let corners = [[-nw / 2.0, -nh / 2.0], [nw / 2.0, -nh / 2.0], [nw / 2.0, nh / 2.0], [-nw / 2.0, nh / 2.0]]
        .map(|l| xf.forward(l));
    let minx = corners.iter().map(|c| c[0]).fold(f32::INFINITY, f32::min) * scale;
    let maxx = corners.iter().map(|c| c[0]).fold(f32::NEG_INFINITY, f32::max) * scale;
    let miny = corners.iter().map(|c| c[1]).fold(f32::INFINITY, f32::min) * scale;
    let maxy = corners.iter().map(|c| c[1]).fold(f32::NEG_INFINITY, f32::max) * scale;
    let x0 = (minx.floor() as isize - 1).clamp(0, w as isize);
    let x1 = (maxx.ceil() as isize + 1).clamp(0, w as isize);
    let y0 = (miny.floor() as isize - 1).clamp(0, h as isize);
    let y1 = (maxy.ceil() as isize + 1).clamp(0, h as isize);
    (x0 < x1 && y0 < y1).then_some([x0 as f32, y0 as f32, x1 as f32, y1 as f32])
}

/// The affine map `draw_transformed` follows, from output pixels to
/// source pixels.
fn src_matrix(src: (usize, usize), nw: f32, nh: f32, xf: &XForm, scale: f32) -> [f32; 6] {
    let kx = src.0 as f32 / nw;
    let ky = src.1 as f32 / nh;
    let (s, c) = (-xf.rot).sin_cos();
    let ox = -xf.center[0] - xf.pos[0];
    let oy = -xf.center[1] - xf.pos[1];
    let (ax, ay) = (kx / xf.sx, ky / xf.sy);
    [
        ax * c / scale,
        -ax * s / scale,
        ax * (ox * c - oy * s) + kx * (xf.anchor[0] + nw / 2.0),
        ay * s / scale,
        ay * c / scale,
        ay * (ox * s + oy * c) + ky * (xf.anchor[1] + nh / 2.0),
    ]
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
        // recentred crop: the visible part's centre is the layer's centre
        let rc = if c.crop.recenter && !c.crop.is_none() { c.crop.visible_center(nw, nh) } else { [0.0; 2] };
        // motion path: the centre on the path (offset by the position), turned with it
        let (along, turn) = match &tr.path {
            Some(mp) => {
                let (p, a) = mp.at(local as f32, c.duration as f32, pw, ph);
                ([p[0] - pw / 2.0, p[1] - ph / 2.0], a)
            }
            None => ([0.0; 2], 0.0),
        };
        XForm {
            pos: [tr.x.eval(local) + along[0], tr.y.eval(local) + along[1]],
            anchor: [tr.anchor_x.eval(local) + rc[0], tr.anchor_y.eval(local) + rc[1]],
            sx: fx * s * tr.scale_x.eval(local) / 100.0,
            sy: fy * s * tr.scale_y.eval(local) / 100.0,
            rot: (tr.rotation.eval(local) + turn).to_radians(),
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
    fn low_frame_rate_holds_frames() {
        let mut e = effects::Effect::new(effects::EffectKind::LowFrameRate);
        e.params[0] = crate::keyframe::Anim::new(4.0);
        let fx = vec![e.clone()];
        // 4 fps from a clip starting at 10 s: held at 10, 10.25, 10.5…
        for (t, want) in [(10.0, 10.0), (10.1, 10.0), (10.249, 10.0), (10.25, 10.25), (10.6, 10.5), (11.0, 11.0)] {
            assert!((held_time(&fx, 10.0, t) - want).abs() < 1e-9, "{t} → {}", held_time(&fx, 10.0, t));
        }
        // with stutter the held times still only go forward and never pass `t`
        e.params[1] = crate::keyframe::Anim::new(100.0);
        let fx = vec![e];
        let mut last = 0.0;
        let mut distinct = std::collections::BTreeSet::new();
        for i in 0..2400 {
            let t = i as f64 / 240.0;
            let h = held_time(&fx, 0.0, t);
            assert!(h >= last - 1e-12 && h <= t + 1e-12, "{t}: {h} after {last}");
            last = h;
            distinct.insert((h * 1e6) as i64);
        }
        // about 4 frames a second over 10 s
        assert!((35..=45).contains(&distinct.len()), "{} frames", distinct.len());
    }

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
    fn motion_graphic_clip_and_stinger_render() {
        let mut p = Project::default();
        p.settings.width = 96;
        p.settings.height = 54;
        let t = p.tracks[0].id;
        p.clips.push(Clip::new(t, "r", ClipSource::Color([1.0, 0.0, 0.0, 1.0]), 0.0, 2.0));
        let mut b = Clip::new(t, "b", ClipSource::Color([0.0, 0.0, 1.0, 1.0]), 2.0, 2.0);
        let (_, st) = transitions::stinger_presets().remove(0);
        b.transition_in = Some(transitions::Transition::custom(st, 1.0));
        p.clips.push(b);
        let mut r = Renderer::new();
        // at the cut the stinger hides both shots
        let img = r.render(&p, 2.0, 96, 54);
        let shots = img.px.iter().filter(|q| (q[0] > 0.99 && q[2] < 0.01) || (q[2] > 0.99 && q[0] < 0.01 && q[1] < 0.01)).count();
        assert!(shots < img.px.len() / 10, "{shots}");
        // after the transition: plain blue
        assert!(r.render(&p, 2.9, 96, 54).get(48, 27)[2] > 0.99);

        // a motion graphic on its own track
        let mut q = Project::default();
        q.settings.width = 96;
        q.settings.height = 54;
        let t = q.tracks[0].id;
        let (_, mg) = crate::motion::presets().into_iter().find(|(n, _)| *n == "Spinning Star").unwrap();
        q.clips.push(Clip::new(t, "star", ClipSource::MotionGraphic(mg), 0.0, 2.0));
        let img = r.render(&q, 1.0, 96, 54);
        assert!(img.get(48, 27)[0] > 0.5, "star centre drawn: {:?}", img.get(48, 27));
        assert!(img.get(2, 2)[0] < 0.05);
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
    fn recentred_crop_moves_the_visible_part_to_the_centre() {
        let mut p = Project::default();
        p.settings.width = 64;
        p.settings.height = 36;
        p.settings.background = [0.0, 0.0, 0.0, 1.0];
        let v = p.video_tracks().next().unwrap().id;
        let mut c = Clip::new(v, "c", ClipSource::Color([1.0, 1.0, 1.0, 1.0]), 0.0, 1.0);
        c.crop = Crop { left: 50.0, ..Default::default() };
        p.clips.push(c);
        let lit = |p: &Project| {
            let img = Renderer::new().render(p, 0.5, 64, 36);
            let xs: Vec<usize> = (0..64).filter(|&x| img.get(x, 18)[0] > 0.5).collect();
            (*xs.first().unwrap(), *xs.last().unwrap())
        };
        // cropped: the right half stays where it was
        let (a, b) = lit(&p);
        assert!(a >= 31 && b == 63, "{a}..{b}");
        // recentred: the same 32 px, now in the middle
        p.clips[0].crop.recenter = true;
        let (a, b) = lit(&p);
        assert!((15..=17).contains(&a) && (46..=48).contains(&b), "{a}..{b}");
        // vertical too
        p.clips[0].crop = Crop { top: 50.0, recenter: true, ..Default::default() };
        let img = Renderer::new().render(&p, 0.5, 64, 36);
        let ys: Vec<usize> = (0..36).filter(|&y| img.get(32, y)[0] > 0.5).collect();
        assert!((8..=10).contains(ys.first().unwrap()) && (26..=28).contains(ys.last().unwrap()), "{ys:?}");
    }

    #[test]
    fn clips_travel_along_their_motion_path() {
        use crate::paths::{MotionPath, PathEase, PathSpec};
        let mut p = Project::default();
        p.settings.width = 200;
        p.settings.height = 100;
        p.settings.background = [0.0, 0.0, 0.0, 1.0];
        let v = p.video_tracks().next().unwrap().id;
        let shape = ClipSource::Shape { kind: ShapeKind::Rectangle, w: 10.0, h: 10.0, fill: [1.0; 4], stroke: [1.0; 4], stroke_width: 0.0, corner: 0.0 };
        let mut c = Clip::new(v, "s", shape, 0.0, 2.0);
        c.fit = FitMode::Original;
        // a straight line across the frame (on the frame itself), at even speed
        let line = PathSpec { lines: vec![vec![[0.1, 0.5], [0.9, 0.5]]], aspect: 0.0, ..PathSpec::default() };
        c.transform.path = Some(MotionPath { path: line, ease: PathEase::Linear, ..Default::default() });
        p.clips.push(c);
        let centre = |p: &Project, t: f64| {
            let img = Renderer::new().render(p, t, 200, 100);
            let (mut sx, mut sy, mut n) = (0.0, 0.0, 0.0);
            for y in 0..100 {
                for x in 0..200 {
                    if img.get(x, y)[0] > 0.5 {
                        sx += x as f32;
                        sy += y as f32;
                        n += 1.0;
                    }
                }
            }
            (sx / n + 0.5, sy / n + 0.5)
        };
        let (x0, y0) = centre(&p, 0.0);
        let (x1, _) = centre(&p, 1.0);
        let (x2, _) = centre(&p, 1.999);
        assert!((x0 - 20.0).abs() < 1.5 && (y0 - 50.0).abs() < 1.5, "{x0},{y0}");
        assert!((x1 - 100.0).abs() < 1.5, "{x1}");
        assert!((x2 - 180.0).abs() < 1.5, "{x2}");
        // Position offsets it from the path
        p.clips[0].transform.y = crate::keyframe::Anim::new(-30.0);
        let (x, y) = centre(&p, 1.0);
        assert!((x - 100.0).abs() < 1.5 && (y - 20.0).abs() < 1.5, "{x},{y}");
        // turning with a path going down: a wide box stands up
        let down = PathSpec { lines: vec![vec![[0.5, 0.1], [0.5, 0.9]]], aspect: 0.0, ..PathSpec::default() };
        let c = &mut p.clips[0];
        c.transform.y = crate::keyframe::Anim::new(0.0);
        c.source = ClipSource::Shape { kind: ShapeKind::Rectangle, w: 30.0, h: 6.0, fill: [1.0; 4], stroke: [1.0; 4], stroke_width: 0.0, corner: 0.0 };
        c.transform.path = Some(MotionPath { path: down, orient: true, ease: PathEase::Linear, ..Default::default() });
        let img = Renderer::new().render(&p, 1.0, 200, 100);
        let tall = (0..100).filter(|&y| img.get(100, y)[0] > 0.5).count();
        let wide = (0..200).filter(|&x| img.get(x, 50)[0] > 0.5).count();
        assert!(tall >= 26 && wide <= 9, "tall {tall}, wide {wide}");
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
