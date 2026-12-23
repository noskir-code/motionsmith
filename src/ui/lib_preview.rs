//! PowerDirector-style library preview: clicking a title, effect, transition,
//! particle, motion graphic, colour board or media tile plays it in the
//! Monitor (over the current frame where that makes sense) before you add it.

use super::library::Payload;
use super::{App, theme};
use crate::effects::{Effect, FxCtx};
use crate::img::{self, Img};
use crate::model::*;
use crate::render::Renderer;
use crate::transitions::Transition;
use eframe::egui::{self, Color32, Rect, RichText, TextureHandle, pos2, vec2};
use crate::media::AudioBuffer;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;

enum Kind {
    /// Effects applied to the frozen frame.
    Fx(Vec<Effect>),
    /// Transition from the frozen frame to a second shot.
    Tr(Transition),
    /// A clip rendered over the frozen frame (or over black for media).
    Source { project: Project, over_base: bool },
    /// A sound: waveform display + playback through the audio engine.
    Audio { peaks: Vec<[f32; 2]> },
    /// Waiting for a download / decode (stock items, audio files).
    Loading { progress: Arc<AtomicU32> },
    Failed(String),
}

/// Result of a background preview load.
enum Loaded {
    /// The picture is ready; its sound (if any) follows as `Sound`.
    Media(MediaItem),
    Sound(Arc<AudioBuffer>),
    Audio(Arc<AudioBuffer>, Vec<[f32; 2]>),
}

/// Longest stretch of sound decoded for a preview.
const PREVIEW_AUDIO_SECS: f64 = 600.0;

type LoadRx = crossbeam_channel::Receiver<Result<Loaded, String>>;

/// Download (stock) and decode a preview on a worker thread. Pictures are
/// sent as soon as they can be shown; the soundtrack follows when decoded.
fn load_async(ctx: &egui::Context, rate: u32, job: impl FnOnce(&dyn Fn(f32)) -> Result<(std::path::PathBuf, bool), String> + Send + 'static) -> (Kind, LoadRx) {
    let (tx, rx) = crossbeam_channel::unbounded();
    let progress = Arc::new(AtomicU32::new((-1.0f32).to_bits()));
    let (p2, c) = (progress.clone(), ctx.clone());
    std::thread::spawn(move || {
        let r = (|| {
            let (path, audio_only) = job(&|f| {
                p2.store(f.to_bits(), Ordering::Relaxed);
                c.request_repaint_after(std::time::Duration::from_millis(100));
            })?;
            if audio_only {
                let buf = crate::media::decode_audio_part(&path, rate, Some(PREVIEW_AUDIO_SECS)).map_err(|e| format!("{e:#}"))?;
                let peaks = crate::media::compute_peaks(&buf);
                return Ok(Loaded::Audio(Arc::new(buf), peaks));
            }
            let item = crate::media::probe(&path).map_err(|e| format!("{e:#}"))?;
            let sound = item.has_audio && item.kind != MediaKind::Image;
            let _ = tx.send(Ok(Loaded::Media(item)));
            c.request_repaint();
            if sound {
                if let Ok(buf) = crate::media::decode_audio_part(&path, rate, Some(PREVIEW_AUDIO_SECS)) {
                    let _ = tx.send(Ok(Loaded::Sound(Arc::new(buf))));
                }
            }
            Err(String::new()) // nothing more to send
        })();
        if let Err(e) = r {
            if !e.is_empty() {
                let _ = tx.send(Err(e));
            }
        } else if let Ok(v) = r {
            let _ = tx.send(Ok(v));
        }
        c.request_repaint();
    });
    (Kind::Loading { progress }, rx)
}

/// Decode only the soundtrack of a local video for its preview.
fn load_sound(ctx: &egui::Context, rate: u32, path: std::path::PathBuf) -> LoadRx {
    let (tx, rx) = crossbeam_channel::unbounded();
    let c = ctx.clone();
    std::thread::spawn(move || {
        if let Ok(buf) = crate::media::decode_audio_part(&path, rate, Some(PREVIEW_AUDIO_SECS)) {
            let _ = tx.send(Ok(Loaded::Sound(Arc::new(buf))));
            c.request_repaint();
        }
    });
    rx
}

pub struct LibPreview {
    pub payload: Payload,
    pub name: String,
    kind: Kind,
    base: Arc<Img>,
    second: Arc<Img>,
    renderer: Renderer,
    t: f64,
    dur: f64,
    playing: bool,
    last: Option<Instant>,
    tex: Option<TextureHandle>,
    /// Sound played along with the preview.
    audio: Option<Arc<AudioBuffer>>,
    audio_on: bool,
    /// Background load results (picture, then sound).
    rx: Option<LoadRx>,
    /// Rendered frames, reused while the preview loops.
    cache: FrameCache,
    /// Every frame rendered in the background before playing.
    pre: Option<Precache>,
    /// A video's soundtrack, drawn under the picture.
    wave: Option<Arc<Vec<[f32; 2]>>>,
}

/// Frames rendered ahead on worker threads (effects, transitions, titles,
/// particles, graphics). Playback starts once all of them are ready.
struct Precache {
    size: (usize, usize),
    fps: f64,
    total: usize,
    frames: Arc<parking_lot::Mutex<Vec<Option<Arc<egui::ColorImage>>>>>,
    done: Arc<std::sync::atomic::AtomicUsize>,
    cancel: Arc<std::sync::atomic::AtomicBool>,
    shown: Option<usize>,
}

impl Drop for Precache {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Precache {
    fn ready(&self) -> bool {
        self.done.load(Ordering::Relaxed) >= self.total
    }
}

/// A copy of a renderable preview for the worker threads.
fn kind_for_workers(k: &Kind) -> Option<Kind> {
    match k {
        Kind::Fx(c) => Some(Kind::Fx(c.clone())),
        Kind::Tr(t) => Some(Kind::Tr(t.clone())),
        Kind::Source { project, over_base } => Some(Kind::Source { project: project.clone(), over_base: *over_base }),
        _ => None,
    }
}

/// One preview frame (shared by the UI thread and the precache workers).
#[allow(clippy::too_many_arguments)]
fn render_kind(kind: &Kind, r: &mut Renderer, base: &Img, second: &Img, dur: f64, t: f64, w: usize, h: usize, pw: f32) -> Img {
    let scale = w as f32 / pw;
    match kind {
        Kind::Fx(chain) => {
            let mut im = base.resized(w, h);
            for e in chain.iter().filter(|e| e.enabled) {
                crate::effects::apply_full(e, &mut im, &FxCtx { local_t: t, time: t, scale });
            }
            im
        }
        Kind::Tr(tr) => {
            // hold on A, transition, hold on B
            let x = (t / dur) as f32;
            let p = ((x - 0.15) / 0.7).clamp(0.0, 1.0);
            let a = base.resized(w, h);
            let b = second.resized(w, h);
            r.transition(tr, &a, &b, p)
        }
        Kind::Source { project, over_base } => {
            let layer = r.render(project, t.min(dur - 1e-3), w, h);
            let mut out = if *over_base { base.resized(w, h) } else { Img::filled(w, h, [0.0, 0.0, 0.0, 1.0]) };
            img::composite(&mut out, &layer, img::BlendMode::Normal, 1.0);
            out
        }
        Kind::Audio { .. } | Kind::Loading { .. } | Kind::Failed(_) => Img::filled(w, h, [0.0, 0.0, 0.0, 1.0]),
    }
}

/// Opaque texture data for a rendered frame.
fn to_color_image(frame: &Img) -> egui::ColorImage {
    let mut bg = Img::filled(frame.w, frame.h, [0.0, 0.0, 0.0, 1.0]);
    img::composite(&mut bg, frame, img::BlendMode::Normal, 1.0);
    egui::ColorImage::from_rgba_premultiplied([frame.w, frame.h], &bg.to_rgba8_premul())
}

/// Preview frames are rendered at this rate and kept for the next loops.
const PREVIEW_FPS: f64 = 30.0;
/// Memory for cached preview frames.
const CACHE_BYTES: usize = 384 << 20;

#[derive(Default)]
struct FrameCache {
    /// Size the frames were rendered at (a resize starts over).
    size: (usize, usize),
    /// Some(true): the picture doesn't change over time, one frame is enough.
    still: Option<bool>,
    frames: std::collections::HashMap<u32, Arc<egui::ColorImage>>,
    bytes: usize,
    /// Frame now in the texture.
    shown: Option<u32>,
}

impl FrameCache {
    fn clear(&mut self) {
        *self = FrameCache::default();
    }
}

fn source_project(app: &App, name: &str, src: ClipSource, dur: f64, effects: Vec<Effect>) -> Project {
    let mut p = Project { settings: app.project.settings.clone(), ..Default::default() };
    p.settings.background = [0.0; 4];
    p.clips.clear();
    let track = p.video_tracks().next().map(|t| t.id).unwrap_or(0);
    let mut c = Clip::new(track, name, src, 0.0, dur);
    c.effects = effects;
    p.clips.push(c);
    p
}

/// Start previewing a library item in the Monitor.
pub fn start(app: &mut App, payload: Payload) {
    app.audio.stop_audition();
    let mut rx: Option<LoadRx> = None;
    let mut wave: Option<Arc<Vec<[f32; 2]>>> = None;
    let app_ctx = app.egui_ctx.clone();
    // transitions always run from the A sample to the B sample so it's clear
    // which shot is which; effects and overlays use the current frame when
    // there is one
    let sample_a = || Arc::new(crate::assets::transition_a().resized(960, 540));
    let base: Arc<Img> = match app.current_frame() {
        Some(f) if !matches!(payload, Payload::Transition(..) | Payload::CustomTransition(..)) => f,
        _ => sample_a(),
    };
    let second = Arc::new(crate::assets::transition_b().resized(960, 540));
    let (name, kind, dur) = match &payload {
        Payload::Effect(k) => (k.label().to_string(), Kind::Fx(vec![Effect::new(*k)]), 4.0),
        Payload::EffectPreset(i) => {
            let Some((n, chain)) = app.config.effect_presets.get(*i).cloned() else { return };
            (n, Kind::Fx(chain), 4.0)
        }
        Payload::Look(i) => {
            let Some((n, _, chain)) = crate::effects_pro::looks().into_iter().nth(*i) else { return };
            (n.to_string(), Kind::Fx(chain), 4.0)
        }
        Payload::Ofx(i) => {
            let Some(info) = crate::ofx::plugins().get(*i).cloned() else { return };
            (info.label.clone(), Kind::Fx(vec![Effect::from_ofx(&info)]), 4.0)
        }
        Payload::Animation(i) => {
            let Some(pr) = crate::animations::PRESETS.get(*i) else { return };
            let dur = 2.6;
            // animate the selected clip (picture, video, particles, graphic…);
            // with nothing selected, a title showing the animation's name
            let sel = app.selected_clip().filter(|c| !matches!(c.source, ClipSource::Adjustment) && app.project.track(c.track).map(|t| t.kind == TrackKind::Video).unwrap_or(false)).cloned();
            let mut over_base = true;
            let mut project = match sel {
                Some(c) => {
                    let mut p = source_project(app, &c.name, c.source.clone(), dur, c.effects.clone());
                    if let ClipSource::Media(m) = &c.source {
                        p.media = app.project.media(*m).cloned().into_iter().collect();
                        over_base = false;
                    }
                    if let Some(pc) = p.clips.first_mut() {
                        pc.source_in = c.source_in;
                        pc.speed = c.speed;
                        pc.reverse = c.reverse;
                        pc.crop = c.crop.clone();
                        pc.fit = c.fit;
                        pc.masks = c.masks.clone();
                    }
                    p
                }
                None => {
                    let Some((_, mut td, fx)) = super::library::title_presets().first().cloned() else { return };
                    td.text = pr.name.to_string();
                    source_project(app, pr.name, ClipSource::Title(td), dur, fx)
                }
            };
            let (pw, ph) = (project.settings.width as f32, project.settings.height as f32);
            let len = if app.lib.anim_len > 0.0 { app.lib.anim_len } else { 0.6 };
            if let Some(c) = project.clips.first_mut() {
                crate::animations::apply_with(c, *i, len, pw, ph, app.lib.anim_ease);
            }
            (pr.name.to_string(), Kind::Source { project, over_base }, dur)
        }
        Payload::Transition(k) => (k.label().to_string(), Kind::Tr(Transition::new(*k, 1.0)), 2.6),
        Payload::CustomTransition(i) => {
            let Some((n, d)) = app.custom_transition(*i) else { return };
            (n, Kind::Tr(Transition::custom(d, 1.0)), 2.6)
        }
        Payload::Title(i) => {
            let Some((n, td, fx)) = super::library::title_presets().get(*i).cloned() else { return };
            let dur = if td.animation == TextAnimation::Credits { 10.0 } else { app.config.edit.title_duration.max(2.0) };
            let project = source_project(app, n, ClipSource::Title(td), dur, fx);
            (n.to_string(), Kind::Source { project, over_base: true }, dur)
        }
        Payload::Generator(i) => {
            let Some((n, src)) = super::library::generators().get(*i).cloned() else { return };
            let project = source_project(app, n, src, 3.0, vec![]);
            (n.to_string(), Kind::Source { project, over_base: true }, 3.0)
        }
        Payload::Particles(i) => {
            let Some((n, ps)) = super::designers::particle_preset(*i, &app.config.particle_presets) else { return };
            let project = source_project(app, &n, ClipSource::Particles(ps), 6.0, vec![]);
            (n, Kind::Source { project, over_base: true }, 6.0)
        }
        Payload::Motion(i) => {
            let Some((n, mg)) = super::motion_designer::motion_preset(*i, &app.config.motion_templates) else { return };
            let dur = mg.duration as f64 + 0.6;
            let project = source_project(app, &n, ClipSource::MotionGraphic(mg), dur, vec![]);
            (n, Kind::Source { project, over_base: true }, dur)
        }
        Payload::Media(id) => {
            let Some(m) = app.project.media(*id).cloned() else { return };
            if m.has_video && m.has_audio && m.kind != MediaKind::Image {
                wave = app.store.map.read().get(id).and_then(|d| d.peaks.clone());
            }
            // decoded again at the output rate, for playback with the preview
            let (path, rate) = (m.path.clone(), app.audio.rate());
            let dur = if m.kind == MediaKind::Image { 3.0 } else { m.duration.max(0.1) };
            let kind = if m.has_audio && !m.has_video {
                let (k, r) = load_async(&app_ctx, rate, move |_| Ok((path, true)));
                rx = Some(r);
                k
            } else {
                // the picture plays at once; its sound joins when decoded
                if m.has_audio && m.kind != MediaKind::Image {
                    rx = Some(load_sound(&app_ctx, rate, path));
                }
                let mut project = source_project(app, &m.name, ClipSource::Media(m.id), dur, vec![]);
                project.media = vec![m.clone()];
                Kind::Source { project, over_base: false }
            };
            (m.name.clone(), kind, dur)
        }
        Payload::Stock(i) => {
            let Some(item) = app.stock.items.get(*i).cloned() else { return };
            let name = format!("{} — {}", item.title, item.provider.label());
            let audio_only = item.kind == crate::stock::Kind::Audio;
            let dur = if item.kind == crate::stock::Kind::Photo { 3.0 } else { item.duration.max(0.5) };
            let (kind, r) = load_async(&app_ctx, app.audio.rate(), move |progress| Ok((super::stock::preview_file(&item, progress)?, audio_only)));
            rx = Some(r);
            (name, kind, dur)
        }
    };
    app.lib_preview = Some(LibPreview { payload, name, kind, base, second, renderer: Renderer::new(), t: 0.0, dur, playing: true, last: None, tex: None, audio: None, audio_on: false, rx, cache: FrameCache::default(), pre: None, wave });
    if let Some(lp) = app.lib_preview.as_mut() {
        lp.renderer.pool.use_proxies = true;
    }
}

impl LibPreview {
    fn frame(&mut self, t: f64, w: usize, h: usize, pw: f32) -> Img {
        render_kind(&self.kind, &mut self.renderer, &self.base, &self.second, self.dur, t, w, h, pw)
    }

    /// Render every frame on worker threads (one frame for a still picture).
    fn start_precache(&mut self, ctx: &egui::Context, w: usize, h: usize, pw: f32, fps: f64, still: bool) {
        let Some(kind) = kind_for_workers(&self.kind) else { return };
        let total = if still { 1 } else { ((self.dur * fps).ceil() as usize).max(1) };
        let frames = Arc::new(parking_lot::Mutex::new(vec![None; total]));
        let done = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (base, second, dur) = (self.base.clone(), self.second.clone(), self.dur);
        let (f2, d2, c2, ctx) = (frames.clone(), done.clone(), cancel.clone(), ctx.clone());
        let t_still = self.t;
        std::thread::Builder::new()
            .name("preview-precache".into())
            .spawn(move || {
                let next = std::sync::atomic::AtomicUsize::new(0);
                let workers = total.min(3);
                std::thread::scope(|s| {
                    for _ in 0..workers {
                        s.spawn(|| {
                            let mut r = Renderer::new();
                            r.pool.use_proxies = true;
                            loop {
                                let i = next.fetch_add(1, Ordering::Relaxed);
                                if i >= total || c2.load(Ordering::Relaxed) {
                                    break;
                                }
                                let t = if still { t_still } else { i as f64 / fps };
                                let ci = Arc::new(crate::cpu::limited(|| to_color_image(&render_kind(&kind, &mut r, &base, &second, dur, t, w, h, pw))));
                                f2.lock()[i] = Some(ci);
                                d2.fetch_add(1, Ordering::Relaxed);
                                ctx.request_repaint();
                            }
                        });
                    }
                });
            })
            .ok();
        self.pre = Some(Precache { size: (w, h), fps, total, frames, done, cancel, shown: None });
    }

    /// Whether the picture stays the same over time: two tiny probe frames
    /// far apart are compared (animated effects, particles, titles differ).
    fn is_still(&mut self, pw: f32) -> bool {
        if matches!(self.kind, Kind::Audio { .. } | Kind::Loading { .. } | Kind::Failed(_)) {
            return true;
        }
        match &self.kind {
            Kind::Tr(_) => return false,
            // particles, graphics, titles and video move by nature (a burst can
            // be over before any probe would see it)
            Kind::Source { project, .. } => {
                if !project.clips.iter().all(|c| matches!(c.source, ClipSource::Color(_) | ClipSource::Gradient { .. } | ClipSource::Shape { .. })) {
                    return false;
                }
            }
            _ => {}
        }
        // effects: probe several times, including right at the start
        let (w, h) = (96, 54);
        let first = self.frame(0.0, w, h, pw);
        [0.04, 0.15, 0.37, 0.61, 0.83].iter().all(|f| {
            let b = self.frame(f * self.dur, w, h, pw);
            first.px.iter().zip(&b.px).all(|(p, q)| (0..4).all(|i| (p[i] - q[i]).abs() < 1e-4))
        })
    }

    /// Take finished background loads: the picture, then the sound.
    fn poll_loading(&mut self, app_settings: &ProjectSettings) {
        let Some(rx) = &self.rx else { return };
        while let Ok(r) = rx.try_recv() {
            self.cache.clear();
            self.pre = None;
            match r {
                Ok(Loaded::Audio(buf, peaks)) => {
                    self.dur = buf.frames() as f64 / buf.rate.max(1) as f64;
                    self.audio = Some(buf);
                    self.kind = Kind::Audio { peaks };
                    self.t = 0.0;
                    self.last = None;
                }
                Ok(Loaded::Sound(buf)) => {
                    // joins the picture where it is now
                    if self.wave.is_none() {
                        self.wave = Some(Arc::new(crate::media::compute_peaks(&buf)));
                    }
                    self.audio = Some(buf);
                    self.audio_on = false;
                }
                Ok(Loaded::Media(m)) => {
                    let still = m.kind == MediaKind::Image;
                    self.dur = if still { 3.0 } else { m.duration.max(0.1) };
                    let mut p = Project { settings: app_settings.clone(), ..Default::default() };
                    p.settings.background = [0.0; 4];
                    p.clips.clear();
                    let track = p.video_tracks().next().map(|t| t.id).unwrap_or(0);
                    let c = Clip::new(track, &m.name, ClipSource::Media(m.id), 0.0, self.dur);
                    p.media = vec![m];
                    p.clips.push(c);
                    self.kind = Kind::Source { project: p, over_base: false };
                    self.t = 0.0;
                    self.last = None;
                }
                Err(e) => {
                    if matches!(self.kind, Kind::Loading { .. }) {
                        self.kind = Kind::Failed(e);
                    }
                }
            }
        }
    }

    /// Length of the sound that can play along (None = no sound).
    fn sound_len(&self) -> Option<f64> {
        self.audio.as_ref().map(|b| b.frames() as f64 / b.rate.max(1) as f64)
    }
}

/// Draw the preview in the Monitor area. Returns false when it was closed.
pub fn show(app: &mut App, ui: &mut egui::Ui, full: Rect) {
    let settings = app.project.settings.clone();
    let Some(lp) = app.lib_preview.as_mut() else { return };
    lp.poll_loading(&settings);
    let loading = matches!(lp.kind, Kind::Loading { .. } | Kind::Failed(_));
    if loading {
        lp.t = 0.0;
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
    }
    // sound: the audio clock drives the preview while it plays
    let sound_len = lp.sound_len().unwrap_or(0.0);
    if let Some(buf) = lp.audio.clone().filter(|_| !loading) {
        if lp.playing && lp.t >= sound_len - 0.05 && !matches!(lp.kind, Kind::Audio { .. }) {
            // past the decoded sound of a long video: picture only
            if lp.audio_on {
                app.audio.stop_audition();
                lp.audio_on = false;
            }
        } else if lp.playing {
            match app.audio.audition_pos() {
                Some(p) if lp.audio_on => lp.t = p.min(lp.dur),
                _ => {
                    if lp.t >= lp.dur - 0.05 {
                        lp.t = 0.0;
                    }
                    app.audio.audition(buf, lp.t);
                    lp.audio_on = true;
                }
            }
        } else if lp.audio_on {
            app.audio.stop_audition();
            lp.audio_on = false;
        }
    }
    let now = Instant::now();
    if lp.playing && !loading {
        if let Some(l) = lp.last {
            lp.t += now.duration_since(l).as_secs_f64();
            if lp.t > lp.dur {
                lp.t = 0.0;
            }
        }
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(1.0 / PREVIEW_FPS));
    }
    lp.last = Some(now);

    let bar_h = 64.0;
    // a video's soundtrack goes under the picture
    let wave_h = if lp.wave.is_some() && matches!(lp.kind, Kind::Source { .. }) { 52.0 } else { 0.0 };
    let view = Rect::from_min_max(full.min + vec2(8.0, 30.0), pos2(full.max.x - 8.0, full.max.y - bar_h - wave_h));
    let s = &app.project.settings;
    let aspect = s.width as f32 / s.height as f32;
    let (pw, ph) = (s.width as f32, s.height as f32);
    let img_rect = super::library::fit_rect(view, aspect);
    let painter = ui.painter_at(full);
    painter.rect_filled(full, 0.0, theme::bg0());
    painter.text(full.min + vec2(12.0, 8.0), egui::Align2::LEFT_TOP, format!("Preview  ·  {}", lp.name), egui::FontId::proportional(14.0), theme::accent());

    // render at display resolution (capped for speed)
    let ppp = ui.ctx().pixels_per_point();
    let mut k = ((img_rect.width() * ppp) / pw).min(960.0 / pw).min(1.0);
    // with proxies on, effects, titles and graphics preview at the proxy size too
    if crate::proxy::active() {
        k = k.min(crate::proxy::dims(s.width, s.height, app.config.proxy.size).1 as f32 / ph);
    }
    let (w, h) = (((pw * k) as usize).max(16), ((ph * k) as usize).max(16));
    // each frame is rendered once and reused while the preview loops; a
    // picture that doesn't move (most effects on the frozen frame) once in all
    if lp.cache.size != (w, h) {
        lp.cache.clear();
        lp.cache.size = (w, h);
    }
    let cacheable = !loading;
    if cacheable && lp.cache.still.is_none() {
        lp.cache.still = Some(lp.is_still(pw));
    }
    // effects, transitions, titles, particles and graphics: render every
    // frame first, then play (media and stock videos stream with their sound)
    let precache_ok = cacheable && !matches!(lp.payload, Payload::Media(_) | Payload::Stock(_)) && kind_for_workers(&lp.kind).is_some();
    let still = lp.cache.still == Some(true);
    let fps = PREVIEW_FPS.min(CACHE_BYTES as f64 / ((w * h * 4) as f64 * lp.dur.max(0.1)));
    if precache_ok && (still || fps >= 10.0) && lp.pre.as_ref().map(|p| p.size != (w, h)).unwrap_or(true) {
        lp.start_precache(ui.ctx(), w, h, pw, fps, still);
    }
    let mut progress = None;
    if let Some(pre) = lp.pre.as_mut().filter(|p| p.size == (w, h)) {
        if !pre.ready() {
            // hold on the first frame until everything is ready
            lp.t = 0.0;
            progress = Some((pre.done.load(Ordering::Relaxed), pre.total));
        }
        let fi = if pre.total == 1 { 0 } else { ((lp.t * pre.fps) as usize).min(pre.total - 1) };
        if pre.shown != Some(fi) || lp.tex.is_none() {
            let ci = pre.frames.lock()[fi].clone();
            if let Some(ci) = ci {
                let ci = Arc::unwrap_or_clone(ci);
                match &mut lp.tex {
                    Some(t) => t.set(ci, egui::TextureOptions::LINEAR),
                    None => lp.tex = Some(ui.ctx().load_texture("lib-preview", ci, egui::TextureOptions::LINEAR)),
                }
                pre.shown = Some(fi);
            }
        }
    } else {
        let fi = if lp.cache.still == Some(true) { 0 } else { (lp.t * PREVIEW_FPS) as u32 };
        if lp.cache.shown != Some(fi) || lp.tex.is_none() || !cacheable {
            let ci = match lp.cache.frames.get(&fi).filter(|_| cacheable) {
                Some(ci) => ci.clone(),
                None => {
                    let t = if lp.cache.still == Some(true) { lp.t } else { fi as f64 / PREVIEW_FPS };
                    let ci = Arc::new(to_color_image(&lp.frame(t, w, h, pw)));
                    let bytes = w * h * 4;
                    if cacheable && lp.cache.bytes + bytes <= CACHE_BYTES {
                        lp.cache.frames.insert(fi, ci.clone());
                        lp.cache.bytes += bytes;
                    }
                    ci
                }
            };
            let ci = Arc::unwrap_or_clone(ci);
            match &mut lp.tex {
                Some(t) => t.set(ci, egui::TextureOptions::LINEAR),
                None => lp.tex = Some(ui.ctx().load_texture("lib-preview", ci, egui::TextureOptions::LINEAR)),
            }
            lp.cache.shown = cacheable.then_some(fi);
        }
    }
    if let Some(t) = &lp.tex {
        painter.image(t.id(), img_rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    }
    if let Some((done, total)) = progress {
        // loading bar while the preview is rendered
        let f = done as f32 / total.max(1) as f32;
        let bar = Rect::from_center_size(pos2(img_rect.center().x, img_rect.max.y - 34.0), vec2((img_rect.width() * 0.6).max(160.0), 10.0));
        painter.rect_filled(bar.expand2(vec2(14.0, 22.0)).translate(vec2(0.0, -8.0)), 8.0, Color32::from_black_alpha(170));
        painter.text(bar.center_top() - vec2(0.0, 6.0), egui::Align2::CENTER_BOTTOM, format!("Preparing preview…  {:.0}%", f * 100.0), egui::FontId::proportional(13.0), Color32::WHITE);
        painter.rect_filled(bar, 5.0, Color32::from_gray(60));
        painter.rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * f, bar.height())), 5.0, theme::accent());
    }
    painter.rect_stroke(img_rect, 0.0, egui::Stroke::new(1.5, theme::accent()), egui::StrokeKind::Outside);
    match &lp.kind {
        Kind::Audio { peaks } => {
            let r = img_rect.shrink2(vec2(16.0, img_rect.height() * 0.2));
            draw_wave(&painter, r, peaks, (lp.t / lp.dur.max(1e-3)) as f32);
            painter.text(pos2(img_rect.center().x, img_rect.min.y + 18.0), egui::Align2::CENTER_TOP, format!("🎵  {}", lp.name), egui::FontId::proportional(15.0), Color32::WHITE);
        }
        Kind::Loading { progress, .. } => {
            let f = f32::from_bits(progress.load(Ordering::Relaxed));
            let msg = if f >= 0.0 { format!("Loading preview…  {:.0}%", f * 100.0) } else { "Loading preview…".to_string() };
            painter.text(img_rect.center(), egui::Align2::CENTER_CENTER, msg, egui::FontId::proportional(16.0), Color32::WHITE);
        }
        Kind::Failed(e) => {
            painter.text(img_rect.center(), egui::Align2::CENTER_CENTER, format!("⚠ Preview failed: {e}"), egui::FontId::proportional(14.0), theme::ORANGE);
        }
        _ => {}
    }

    // the video's soundtrack: click or drag it to move through the clip
    if wave_h > 0.0
        && let Some(peaks) = lp.wave.clone()
    {
        let r = Rect::from_min_size(pos2(img_rect.min.x, img_rect.max.y + 8.0), vec2(img_rect.width(), wave_h - 12.0));
        painter.rect_filled(r, 3.0, Color32::from_gray(22));
        // the peaks cover the file; the preview plays its first `dur` seconds
        let n = ((lp.dur * crate::media::PEAKS_PER_SEC) as usize).clamp(1, peaks.len().max(1));
        draw_wave(&painter, r.shrink2(vec2(2.0, 3.0)), &peaks[..n.min(peaks.len())], (lp.t / lp.dur.max(1e-3)) as f32);
        let resp = ui.interact(r, ui.scope_id().with("lp-wave"), egui::Sense::click_and_drag()).on_hover_text("Sound — click or drag to move through the clip");
        if (resp.clicked() || resp.dragged())
            && let Some(p) = resp.interact_pointer_pos()
        {
            lp.t = (((p.x - r.min.x) / r.width()).clamp(0.0, 1.0) as f64 * lp.dur).min(lp.dur - 1e-3).max(0.0);
            lp.playing = false;
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
    }

    // controls
    let bar = Rect::from_min_max(pos2(full.min.x + 8.0, full.max.y - bar_h + 6.0), full.max - vec2(8.0, 0.0));
    let mut add = false;
    let mut close = false;
    ui.scope_builder(egui::UiBuilder::new().max_rect(bar), |ui| {
        ui.horizontal_wrapped(|ui| {
            if ui.button(if lp.playing { "⏸" } else { "▶" }).clicked() {
                lp.playing = !lp.playing;
            }
            let dur = lp.dur;
            if ui.add(egui::Slider::new(&mut lp.t, 0.0..=dur).show_value(false)).dragged() {
                lp.playing = false;
            }
            ui.label(RichText::new(format!("{:.1} / {:.1} s", lp.t, dur)).color(theme::text_dim()));
            let label = match lp.payload {
                Payload::Effect(_) | Payload::EffectPreset(_) | Payload::Look(_) | Payload::Animation(_) | Payload::Ofx(_) => "✔ Apply to selected clip",
                Payload::Transition(_) | Payload::CustomTransition(_) => "✔ Apply to selected clip",
                Payload::Stock(_) => "⬇ Download & add at playhead",
                _ => "➕ Add at playhead",
            };
            if ui.add(egui::Button::new(RichText::new(label).strong()).fill(theme::accent_dim())).clicked() {
                add = true;
            }
            if ui.button("✖ Back to timeline preview").clicked() {
                close = true;
            }
        });
        ui.label(RichText::new("Tip: double-click a tile or drag it to the timeline to use it. Esc closes the preview.").small().color(theme::text_dim()));
    });
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        close = true;
    }
    if add {
        let payload = lp.payload.clone();
        use_item(app, payload);
    }
    if close {
        app.lib_preview = None;
        app.audio.stop_audition();
    }
}

/// Add / apply a library item the same way a double-click does.
pub fn use_item(app: &mut App, payload: Payload) {
    let t = app.playhead;
    let tr = app.selected_video_track();
    match payload {
        Payload::Effect(k) => app.apply_effect(k, None),
        Payload::EffectPreset(i) => match app.selection.first().copied() {
            Some(id) => app.apply_effect_preset(i, id),
            None => app.notify_err("Select a clip first"),
        },
        Payload::Look(i) => match app.selection.first().copied() {
            Some(id) => app.apply_look(i, id),
            None => app.notify_err("Select a clip first"),
        },
        Payload::Ofx(i) => match app.selection.first().copied() {
            Some(id) => app.apply_ofx(i, id),
            None => app.notify_err("Select a clip first"),
        },
        Payload::Animation(i) => match app.selection.first().copied() {
            Some(id) => app.apply_animation(i, id),
            None => app.notify_err("Select a clip first"),
        },
        Payload::Transition(k) => match app.selection.first().copied() {
            Some(id) => app.apply_transition(k, id, true),
            None => app.notify_err("Select a clip first"),
        },
        Payload::CustomTransition(i) => match app.selection.first().copied() {
            Some(id) => app.apply_custom_transition(i, id, true),
            None => app.notify_err("Select a clip first"),
        },
        Payload::Title(i) => super::library::add_title(app, i, tr, t),
        Payload::Generator(i) => super::library::add_generator(app, i, tr, t),
        Payload::Particles(i) => super::library::add_particles(app, i, tr, t),
        Payload::Motion(i) => super::library::add_motion(app, i, tr, t),
        Payload::Stock(i) => {
            let ctx = app.egui_ctx.clone();
            super::stock::fetch(app, &ctx, i, None, true);
        }
        Payload::Media(id) => {
            if let Some(track) = tr.or_else(|| app.project.video_tracks().next().map(|t| t.id)) {
                app.add_media_to_timeline(id, track, t);
            }
        }
    }
}

/// A waveform in `r`: the played part (up to `played`, 0..1) in the accent
/// colour, with a playhead line.
fn draw_wave(painter: &egui::Painter, r: Rect, peaks: &[[f32; 2]], played: f32) {
    let n = peaks.len().max(1);
    let cols = (r.width() as usize).max(1);
    let mid = r.center().y;
    // scaled to the loudest moment, so quiet recordings still show their shape
    let top = peaks.iter().map(|p| p[0].abs().max(p[1].abs())).fold(0.0f32, f32::max);
    let gain = 1.0 / top.max(0.05);
    for x in 0..cols {
        let a = x * n / cols;
        let b = ((x + 1) * n / cols).max(a + 1).min(n);
        let (mut lo, mut hi) = (0f32, 0f32);
        for pk in peaks.get(a.min(n - 1)..b).unwrap_or(&[]) {
            lo = lo.min(pk[0] * gain);
            hi = hi.max(pk[1] * gain);
        }
        let xx = r.min.x + x as f32;
        let c = if (x as f32 / cols as f32) < played { theme::accent() } else { Color32::from_gray(110) };
        painter.line_segment([pos2(xx, mid - hi.abs().max(0.01) * r.height() * 0.5), pos2(xx, mid + lo.abs().max(0.01) * r.height() * 0.5)], egui::Stroke::new(1.0, c));
    }
    let px = r.min.x + r.width() * played.clamp(0.0, 1.0);
    painter.line_segment([pos2(px, r.min.y), pos2(px, r.max.y)], egui::Stroke::new(2.0, Color32::WHITE));
}
