//! The editor UI (PowerDirector / Pinnacle-style layout):
//!
//! ```text
//! ┌ menu ───────────────────────── [ Edit | Produce ] ┐
//! │ Library rooms   │      Preview monitor  │ Inspector│
//! ├─ toolbar ──────────────────────────────────────────┤
//! │ Timeline (tracks, clips, transitions, keyframes)   │
//! └ status bar ────────────────────────────────────────┘
//! ```

mod designers;
mod paths;
pub mod dock;
mod inspector;
pub mod keymap;
mod kbselect;
mod launcher;
mod lib_preview;
mod effects_creator;
mod faces;
mod cutout;
mod recorder;
mod comic_layout;
mod tcache;
mod motion_designer;
mod palette;
mod plugins;
mod scopes;
mod stock;
mod subtitles;
mod tracker;
mod node_editor;
mod library;
mod prefs;
mod preview;
mod produce;
pub mod theme;
mod timeline;
pub mod widgets;
mod windows;

use crate::audio::AudioEngine;
use crate::config::{AppConfig, RecentProject};
use keymap::{Action, Keymap};
use crate::effects::{Effect, EffectKind};
use crate::img::Img;
use crate::media::{self, MediaStore};
use crate::model::*;
use crate::render::Renderer;
use crate::transitions::{Transition, TransitionKind};
use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui::{self, Color32, RichText, TextureHandle};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;


#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Room {
    Media,
    Effects,
    Transitions,
    Titles,
    Generators,
    Mixer,
    Particles,
    Motion,
    Animate,
    Stock,
    Create,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Launcher,
    Edit,
    Produce,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PreviewQuality {
    Auto,
    Full,
    Half,
    Quarter,
}

impl PreviewQuality {
    pub const ALL: [PreviewQuality; 4] = [PreviewQuality::Auto, PreviewQuality::Full, PreviewQuality::Half, PreviewQuality::Quarter];
    pub fn label(self) -> &'static str {
        match self {
            PreviewQuality::Auto => "Auto",
            PreviewQuality::Full => "Full",
            PreviewQuality::Half => "1/2",
            PreviewQuality::Quarter => "1/4",
        }
    }
}

// ------------------------------------------------------------------ preview worker

struct RenderReq {
    project: Arc<Project>,
    t: f64,
    w: usize,
    h: usize,
    /// A frame of the timeline cache to show instead of rendering: the
    /// segment video and the time inside it.
    cached: Option<(PathBuf, f64)>,
    /// Composite on the GPU (GPU mode).
    gpu: bool,
    /// The frame is needed in memory (paused, scopes): a GPU frame is read back.
    keep: bool,
    /// While playing: the next frame to render ahead (time, cached frame).
    next: Option<(f64, Option<(PathBuf, f64)>)>,
}

pub struct RenderRes {
    /// The frame in memory (CPU renders and cached frames).
    pub img: Option<Arc<Img>>,
    /// The frame on the GPU (GPU playback).
    pub gpu: Option<crate::gpu::GpuFrame>,
    /// Composited on the GPU (also when read back into `img`).
    pub on_gpu: bool,
    /// A frame of the timeline cache (not rendered).
    pub cached: bool,
    pub ms: f64,
}



struct PreviewWorker {
    tx: Sender<RenderReq>,
    rx: Receiver<RenderRes>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl PreviewWorker {
    /// Stop the thread and wait for it: its GPU compositor must be gone
    /// before the graphics driver shuts down at exit.
    fn shutdown(&mut self) {
        let (dummy, _) = unbounded();
        drop(std::mem::replace(&mut self.tx, dummy));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for PreviewWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// What the preview thread renders with.
struct PreviewRenderer {
    r: Renderer,
    compositor: Option<crate::gpu::Compositor>,
    /// The open cache segment (kept while playing through it).
    seg: Option<(PathBuf, crate::media::VideoDecoder)>,
}

impl PreviewRenderer {
    #[allow(clippy::too_many_arguments)]
    fn frame(&mut self, project: &Project, t: f64, w: usize, h: usize, cached: Option<&(PathBuf, f64)>, gpu: bool, keep: bool) -> RenderRes {
        let t0 = Instant::now();
        // a cached frame when there is one, else render
        let img = cached.and_then(|(path, t)| {
            if self.seg.as_ref().map(|(p, _)| p != path).unwrap_or(true) {
                self.seg = crate::media::VideoDecoder::open(path, false).ok().map(|d| (path.clone(), d));
            }
            self.seg.as_mut()?.1.frame_at(*t, 1)
        });
        let cached = img.is_some();
        let mut res = RenderRes { img, gpu: None, on_gpu: false, cached, ms: 0.0 };
        if res.img.is_none()
            && gpu
            && let Some(c) = self.compositor.as_mut()
        {
            // GPU playback: the CPU prepares the layers, the GPU puts them together
            let r = &mut self.r;
            res.gpu = crate::cpu::limited(|| r.plan(project, t, w, h)).and_then(|plan| c.draw(&plan));
            res.on_gpu = res.gpu.is_some();
            // paused or scopes: the same GPU picture, read back for the tools
            if keep && let Some(f) = res.gpu.take() {
                let mut px = Vec::new();
                c.read_back_into(&f, &mut px);
                let mut img = Img::new(w, h);
                for (p, q) in img.px.iter_mut().zip(px.as_chunks::<4>().0) {
                    *p = [q[0] as f32 / 255.0, q[1] as f32 / 255.0, q[2] as f32 / 255.0, q[3] as f32 / 255.0];
                }
                res.img = Some(Arc::new(img));
            }
        }
        if res.img.is_none() && res.gpu.is_none() {
            let r = &mut self.r;
            res.img = Some(Arc::new(crate::cpu::limited(|| r.render(project, t, w, h))));
        }
        res.ms = t0.elapsed().as_secs_f64() * 1000.0;
        res
    }
}

/// A frame rendered ahead of the playhead, waiting to be asked for.
struct Ahead {
    project: Arc<Project>,
    t: f64,
    w: usize,
    h: usize,
    gpu: bool,
    keep: bool,
    res: RenderRes,
}

impl PreviewWorker {
    fn new(ctx: egui::Context, gpu: Option<crate::gpu::GpuContext>) -> Self {
        let (tx, req_rx) = unbounded::<RenderReq>();
        let (res_tx, rx) = unbounded::<RenderRes>();
        let thread = std::thread::Builder::new()
            .name("preview-render".into())
            .spawn(move || {
                let compositor = gpu.and_then(|g| g.compositor());
                let mut pr = PreviewRenderer { r: Renderer::new(), compositor, seg: None };
                pr.r.pool.use_proxies = true;
                // the GPU converts video frames from YUV itself
                pr.r.yuv_sources = pr.compositor.is_some();
                let mut ahead: Option<Ahead> = None;
                while let Ok(mut req) = req_rx.recv() {
                    // always render the most recent request
                    while let Ok(newer) = req_rx.try_recv() {
                        req = newer;
                    }
                    // the frame rendered ahead, when it is the one asked for
                    let hit = ahead.take().filter(|a| Arc::ptr_eq(&a.project, &req.project) && a.t == req.t && a.w == req.w && a.h == req.h && a.gpu == req.gpu && a.keep == req.keep);
                    let res = match hit {
                        Some(a) => a.res,
                        None => pr.frame(&req.project, req.t, req.w, req.h, req.cached.as_ref(), req.gpu, req.keep),
                    };
                    if res_tx.send(res).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                    // while playing, render the next frame now (unless the monitor already asks for another)
                    if let Some((t, cached)) = &req.next
                        && req_rx.is_empty()
                    {
                        let res = pr.frame(&req.project, *t, req.w, req.h, cached.as_ref(), req.gpu, req.keep);
                        ahead = Some(Ahead { project: req.project.clone(), t: *t, w: req.w, h: req.h, gpu: req.gpu, keep: req.keep, res });
                    }
                }
            })
            .expect("spawn preview thread");
        Self { tx, rx, thread: Some(thread) }
    }
}

enum ImportMsg {
    Probed { item: MediaItem, place: Option<(Id, f64)> },
    Failed(String),
}

#[derive(Default)]
pub struct Dialogs {
    pub settings: bool,
    pub about: bool,
    pub confirm_new: bool,
    pub confirm_quit: bool,
    pub speed: bool,
    pub speed_value: f64,
}

pub struct App {
    pub project: Project,
    pub path: Option<PathBuf>,
    saved: Project,
    undo: Vec<Project>,
    redo: Vec<Project>,
    base: Project,
    last_change: Instant,
    project_arc: Arc<Project>,
    version: u64,

    pub store: Arc<MediaStore>,
    store_seen: u64,
    import_tx: Sender<ImportMsg>,
    import_rx: Receiver<ImportMsg>,
    pending_imports: usize,

    pub audio: AudioEngine,
    preview: PreviewWorker,
    preview_tex: Option<TextureHandle>,
    /// The device eframe draws with (for GPU playback).
    render_state: Option<eframe::egui_wgpu::RenderState>,
    /// Name of the graphics card, when GPU playback is possible.
    pub gpu_name: Option<String>,
    /// The graphics device (GPU playback and GPU timeline caching).
    pub gpu: Option<crate::gpu::GpuContext>,
    /// The GPU output slots registered with egui: texture id + generation.
    gpu_tex: [Option<(egui::TextureId, u64)>; 3],
    /// The monitor shows a GPU frame (this texture) instead of `preview_tex`.
    gpu_shown: Option<egui::TextureId>,
    /// The last frame shown was composited on the GPU.
    render_on_gpu: bool,
    /// When the scopes were last drawn (they need frames in memory).
    pub scopes_seen: Option<Instant>,
    pub last_frame: Option<Arc<Img>>,
    last_req: u64,
    pub render_ms: f64,
    /// Playback frame rate (shown over the preview, logged per playback).
    pub meter: crate::fps::PlaybackMeter,
    /// Size of the last preview frame asked for.
    last_req_size: (usize, usize),

    pub playhead: f64,
    pub playing: bool,
    pub play_speed: f64,
    pub loop_playback: bool,
    pub selection: Vec<Id>,
    pub sel_transition: Option<(Id, bool)>,
    pub sel_marker: Option<Id>,
    /// Where keyboard selection moves from (see kbselect.rs).
    pub kb_focus: Option<Id>,
    pub room: Room,
    pub mode: Mode,
    pub tl: timeline::TimelineState,
    pub insp: inspector::InspectorState,
    pub lib: library::LibraryState,
    pub produce: produce::ProduceState,
    pub tcreator: designers::TransitionCreator,
    pub kf_editor: windows::KeyframeEditor,
    pub lut: windows::LutCreator,
    pub pcreator: windows::ParticleCreator,
    pub mdesigner: motion_designer::MotionDesigner,
    pub fxcreator: effects_creator::EffectsCreator,
    pub lib_preview: Option<lib_preview::LibPreview>,
    pub tracker: tracker::TrackerPanel,
    pub palette: palette::Palette,
    pub plugins: plugins::PluginsWindow,
    pub stock: stock::StockState,
    pub subs: subtitles::SubsState,
    pub faces: faces::FacesState,
    pub cutout: cutout::CutoutState,
    pub recorder: recorder::RecorderState,
    pub comic: comic_layout::ComicLayoutState,
    pub tcache: tcache::TCacheState,
    pub proxies: crate::proxy::ProxyManager,
    discord: crate::discord::Discord,
    pub egui_ctx: egui::Context,
    pub scopes: scopes::ScopesState,
    pub workspace: usize,
    watermark: Option<TextureHandle>,
    pub dock: egui_dock::DockState<dock::Pane>,
    pub dock_closed: Vec<dock::Pane>,
    pub dock_popped_last: Vec<dock::Pane>,
    pub pending_layout: Option<usize>,
    dock_saved: String,
    logo_tex: Option<TextureHandle>,
    pub prev: preview::PreviewState,
    pub thumbs: HashMap<(Id, usize), TextureHandle>,
    pub clipboard: Vec<Clip>,
    pub status: Option<(String, Instant, bool)>,
    pub preview_quality: PreviewQuality,
    pub safe_areas: bool,
    pub dialogs: Dialogs,
    pub config: AppConfig,
    pub keymap: Keymap,
    pub prefs: prefs::PrefsState,
    pub launcher: launcher::LauncherState,
    /// Selected tracks (track headers clicked); target for playhead operations.
    pub selected_tracks: Vec<Id>,
    auto_sel_key: (i64, Vec<Id>),
    ui_applied: Option<crate::config::UiPrefs>,
    pending_clip_text: Option<String>,
    last_scrub: f64,
    title_set: String,
    allow_close: bool,
    /// Debug aid: `MOTIONSMITH_SCREENSHOT=out.png` saves a window capture and quits.
    shot: Option<(PathBuf, u32, Arc<std::sync::atomic::AtomicBool>)>,
}

impl App {
    /// The frame shown in the Monitor, for tools that preview on it; None
    /// while the timeline is empty (that frame is just black), so they fall
    /// back to the sample picture.
    pub(crate) fn current_frame(&self) -> Option<Arc<Img>> {
        if self.project.clips.is_empty() { None } else { self.last_frame.clone() }
    }

    pub fn new(cc: &eframe::CreationContext<'_>, open: Option<PathBuf>) -> Self {
        let config = AppConfig::load();
        theme::apply(&cc.egui_ctx, &config.ui);
        let project = Project::default();
        let (import_tx, import_rx) = unbounded();
        let gpu_device = cc.wgpu_render_state.as_ref().map(|rs| crate::gpu::GpuContext { adapter: rs.adapter.clone(), device: rs.device.clone(), queue: rs.queue.clone() });
        let audio = AudioEngine::new();
        let arc = Arc::new(project.clone());
        audio.set_project(arc.clone());
        let mut app = Self {
            saved: project.clone(),
            base: project.clone(),
            project,
            path: None,
            undo: Vec::new(),
            redo: Vec::new(),
            last_change: Instant::now(),
            project_arc: arc,
            version: 1,
            store: Arc::new(MediaStore::default()),
            store_seen: 0,
            import_tx,
            import_rx,
            pending_imports: 0,
            audio,
            preview: PreviewWorker::new(cc.egui_ctx.clone(), gpu_device.clone()),
            preview_tex: None,
            render_state: cc.wgpu_render_state.clone(),
            gpu_name: gpu_device.as_ref().map(|g| g.adapter.get_info().name),
            gpu: gpu_device.clone(),
            gpu_tex: [None; 3],
            gpu_shown: None,
            render_on_gpu: false,
            scopes_seen: None,
            last_frame: None,
            last_req: 0,
            render_ms: 0.0,
            meter: Default::default(),
            last_req_size: (0, 0),
            playhead: 0.0,
            playing: false,
            play_speed: 1.0,
            loop_playback: false,
            selection: Vec::new(),
            sel_transition: None,
            sel_marker: None,
            room: Room::Media,
            mode: Mode::Edit,
            tl: timeline::TimelineState::default(),
            insp: inspector::InspectorState::default(),
            lib: library::LibraryState::default(),
            produce: produce::ProduceState::default(),
            tcreator: designers::TransitionCreator::default(),
            kf_editor: windows::KeyframeEditor::default(),
            lut: windows::LutCreator::default(),
            pcreator: windows::ParticleCreator::default(),
            mdesigner: motion_designer::MotionDesigner::default(),
            fxcreator: effects_creator::EffectsCreator::default(),
            lib_preview: None,
            tracker: Default::default(),
            palette: Default::default(),
            plugins: Default::default(),
            stock: Default::default(),
            subs: Default::default(),
            faces: Default::default(),
            cutout: Default::default(),
            recorder: Default::default(),
            comic: Default::default(),
            tcache: Default::default(),
            proxies: Default::default(),
            discord: crate::discord::Discord::new(),
            egui_ctx: cc.egui_ctx.clone(),
            scopes: Default::default(),
            workspace: 0,
            watermark: None,
            dock: dock::load(),
            dock_closed: Vec::new(),
            dock_popped_last: Vec::new(),
            pending_layout: None,
            dock_saved: String::new(),
            logo_tex: None,
            prev: preview::PreviewState::default(),
            thumbs: HashMap::new(),
            clipboard: Vec::new(),
            status: None,
            preview_quality: PreviewQuality::Auto,
            safe_areas: false,
            dialogs: Dialogs::default(),
            keymap: Keymap::from_config(&config.keymap),
            prefs: prefs::PrefsState::default(),
            launcher: launcher::LauncherState::default(),
            selected_tracks: Vec::new(),
            kb_focus: None,
            auto_sel_key: (i64::MIN, Vec::new()),
            ui_applied: Some(config.ui.clone()),
            pending_clip_text: None,
            last_scrub: 0.0,
            config,
            title_set: String::new(),
            allow_close: false,
            shot: std::env::var_os("MOTIONSMITH_SCREENSHOT").map(|p| (PathBuf::from(p), 0, Default::default())),
        };
        app.tl.snapping = app.config.edit.snapping;
        app.tl.follow = app.config.edit.follow_playhead;
        app.tl.default_transition = app.config.edit.transition_duration;
        app.audio.set_monitor_gain(crate::model::db_to_gain(app.config.audio.monitor_db).max(0.0));
        app.project.settings.sample_rate = app.config.audio.default_sample_rate;
        app.saved = app.project.clone();
        app.base = app.project.clone();
        if app.config.ui.show_launcher {
            app.mode = Mode::Launcher;
        }
        if let Some(err) = &app.audio.error {
            app.notify_err(format!("Audio output unavailable ({err}); playback will be silent."));
        }
        if let Some(p) = open {
            app.mode = Mode::Edit;
            app.open_path(&p, &cc.egui_ctx);
        }
        if app.shot.is_some() {
            app.debug_setup();
        }
        if !app.config.ofx_no_autoscan {
            plugins::start_scan(&app, &cc.egui_ctx, false);
        }
        app
    }

    /// Optional state for scripted screenshots (env vars).
    fn debug_setup(&mut self) {
        if let Some(t) = std::env::var("MOTIONSMITH_SHOT_T").ok().and_then(|v| v.parse::<f64>().ok()) {
            self.playhead = t;
        }
        if std::env::var_os("MOTIONSMITH_SHOT_PLAY").is_some() {
            self.play(1.0);
        }
        if let Ok(kind) = std::env::var("MOTIONSMITH_SHOT_SELECT") {
            let id = self.project.clips.iter().find(|c| match kind.as_str() {
                "title" => matches!(c.source, ClipSource::Title(_)),
                "audio" => self.project.track(c.track).map(|t| t.kind == TrackKind::Audio).unwrap_or(false),
                "fx" => !c.effects.is_empty(),
                "mask" => !c.masks.is_empty(),
                "particles" => matches!(c.source, ClipSource::Particles(_)),
                "motion" => matches!(c.source, ClipSource::MotionGraphic(_)),
                "wheels" => c.effects.iter().any(|e| e.kind == EffectKind::ColorWheels),
                _ => matches!(c.source, ClipSource::Media(_)),
            }).map(|c| c.id);
            if let Some(id) = id {
                self.selection = vec![id];
            }
        }
        if let Ok(spec) = std::env::var("MOTIONSMITH_SHOT_APPLY") {
            let target = self.selection.first().copied().or_else(|| self.project.clips.iter().find(|c| matches!(c.source, ClipSource::Media(_)) && self.project.track(c.track).map(|t| t.kind == TrackKind::Video).unwrap_or(false)).map(|c| c.id));
            if let Some(id) = target {
                for item in spec.split(',') {
                    let (kind, arg) = item.split_once(':').unwrap_or((item, "0"));
                    let n: usize = arg.parse().unwrap_or(0);
                    match kind {
                        "look" => self.apply_look(n, id),
                        "anim" => self.apply_animation(n, id),
                        "ofx" => {
                            // synchronous scan so the screenshot sees the plugin
                            let bins = crate::ofx::find_binaries(&plugins::dirs(self));
                            let found: Vec<_> = bins.iter().flat_map(|b| crate::ofx::probe_in_process(b).plugins).collect();
                            crate::ofx::with_registry(|r| {
                                r.plugins = found;
                                r.scanned = true;
                            });
                            self.apply_ofx(n, id);
                        }
                        "denoise" => {
                            if let Some(c) = self.project.clip_mut(id) {
                                c.denoise = Some(Default::default());
                            }
                        }
                        "flow" => {
                            if let Some(c) = self.project.clip_mut(id) {
                                c.frame_interp = crate::flow::FrameInterp::OpticalFlow;
                                c.speed = 0.25;
                            }
                        }
                        "repair" => {
                            if let Some(c) = self.project.clip_mut(id) {
                                c.audio_fx.push(crate::audio_fx::AudioFx::new(crate::audio_fx::AudioFxKind::DeNoise));
                            }
                        }
                        _ => {}
                    }
                }
                self.selection = vec![id];
            }
        }
        if let Ok(tab) = std::env::var("MOTIONSMITH_SHOT_TAB") {
            self.insp.tab = match tab.as_str() {
                "effects" => inspector::Tab::Effects,
                "audio" => inspector::Tab::Audio,
                "source" => inspector::Tab::Source,
                "masks" => inspector::Tab::Masks,
                _ => inspector::Tab::Video,
            };
        }
        if let Ok(room) = std::env::var("MOTIONSMITH_SHOT_ROOM") {
            self.room = match room.as_str() {
                "effects" => Room::Effects,
                "transitions" => Room::Transitions,
                "titles" => Room::Titles,
                "generators" => Room::Generators,
                "mixer" => Room::Mixer,
                "particles" => Room::Particles,
                "motion" => Room::Motion,
                "animate" => Room::Animate,
                "stock" => Room::Stock,
                "create" => Room::Create,
                _ => Room::Media,
            };
        }
        self.mode = Mode::Edit;
        if std::env::var("MOTIONSMITH_SHOT_PRODUCE").is_ok() {
            self.mode = Mode::Produce;
        }
        if std::env::var("MOTIONSMITH_SHOT_LAUNCHER").is_ok() {
            self.mode = Mode::Launcher;
        }
        if std::env::var("MOTIONSMITH_SHOT_NEWPROJ").is_ok() {
            self.mode = Mode::Launcher;
            self.launcher.page = launcher::Page::New;
        }
        if let Ok(tab) = std::env::var("MOTIONSMITH_SHOT_PREFS") {
            self.prefs.open = true;
            self.prefs.tab = prefs::Tab::from_name(&tab);
        }
        if let Some(l) = std::env::var("MOTIONSMITH_SHOT_LAYOUT").ok().and_then(|v| v.parse().ok()) {
            self.pending_layout = Some(l);
        }
        if let Ok(v) = std::env::var("MOTIONSMITH_SHOT_PREVIEW") {
            use library::Payload;
            let (kind, idx) = v.split_once(':').unwrap_or((v.as_str(), "0"));
            let i: usize = idx.parse().unwrap_or(0);
            let p = match kind {
                "title" => Some(Payload::Title(i)),
                "effect" => crate::effects::EffectKind::ALL.get(i).map(|k| Payload::Effect(*k)),
                "transition" => crate::transitions::TransitionKind::ALL.get(i).map(|k| Payload::Transition(*k)),
                "particles" => Some(Payload::Particles(i)),
                "motion" => Some(Payload::Motion(i)),
                "generator" => Some(Payload::Generator(i)),
                "media" => self.project.media.get(i).map(|m| Payload::Media(m.id)),
                _ => None,
            };
            if let Some(p) = p {
                lib_preview::start(self, p);
            }
        }
        if let Ok(w) = std::env::var("MOTIONSMITH_SHOT_WINDOW") {
            match w.as_str() {
                "kf" => self.kf_editor.open = true,
                "lut" => {
                    self.lut.open = true;
                }
                "particles" => self.pcreator.open = true,
                "motion" => self.mdesigner.open = true,
                "effects" => {
                    self.fxcreator.open = true;
                    self.fxcreator.chain = vec![crate::effects::Effect::new(crate::effects::EffectKind::FilmEmulation), crate::effects::Effect::new(crate::effects::EffectKind::Halftone)];
                }
                "stinger" => self.tcreator.open_stinger(),
                "plugins" => self.plugins.open = true,
                "subtitles" => {
                    dock::set_visible(self, dock::Pane::Subtitles, true);
                    // MOTIONSMITH_SHOT_STT=<model id>: start speech to text right away
                    if let Ok(m) = std::env::var("MOTIONSMITH_SHOT_STT") {
                        subtitles::debug_start(self, &m);
                    }
                }
                "faces" => {
                    // select the first video clip, open Properties ▸ Faces, analyse
                    let vid = self.project.clips.iter().find(|c| c.media_id().and_then(|m| self.project.media(m)).map(|m| m.has_video).unwrap_or(false)).map(|c| c.id);
                    if let Some(id) = vid {
                        self.selection = vec![id];
                        self.insp.tab = inspector::Tab::Faces;
                        dock::set_visible(self, dock::Pane::Properties, true);
                        faces::analyse(self, id);
                    }
                }
                "cutout" => {
                    // select the first video clip and open Properties ▸ Background;
                    // MOTIONSMITH_SHOT_CUTOUT=x,y,w,h picks a subject and analyses
                    let vid = self.project.clips.iter().find(|c| c.media_id().and_then(|m| self.project.media(m)).map(|m| m.has_video).unwrap_or(false)).map(|c| c.id);
                    if let Some(id) = vid {
                        self.selection = vec![id];
                        self.insp.tab = inspector::Tab::Background;
                        dock::set_visible(self, dock::Pane::Properties, true);
                        if let Ok(v) = std::env::var("MOTIONSMITH_SHOT_CUTOUT") {
                            let n: Vec<f32> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                            let t = self.playhead;
                            if let Some(c) = self.project.clip_mut(id) {
                                let src_t = c.source_time(t);
                                let cut = c.cutout.get_or_insert_with(Default::default);
                                if n.len() == 4 {
                                    cut.pick = Some([n[0], n[1], n[2], n[3]]);
                                    cut.pick_t = src_t;
                                }
                            }
                            cutout::analyse(self, id);
                        }
                    }
                }
                "comic" => {
                    // select every video clip and open the layout window
                    self.selection = self.project.clips.iter().filter(|c| self.project.track(c.track).map(|t| t.kind == crate::model::TrackKind::Video).unwrap_or(false)).map(|c| c.id).collect();
                    self.comic.open = true;
                    if std::env::var("MOTIONSMITH_SHOT_COMIC").is_ok() {
                        self.comic.template = std::env::var("MOTIONSMITH_SHOT_COMIC").ok().and_then(|v| v.parse().ok()).unwrap_or(5);
                        self.comic.look = comic_layout::Look::Comic;
                        comic_layout::apply_selected(self);
                    }
                }
                "record" => {
                    // MOTIONSMITH_SHOT_REC=<stop frame>: record right away, stop at that frame
                    self.recorder.open = true;
                    if std::env::var("MOTIONSMITH_SHOT_REC").is_ok() {
                        recorder::debug_start(self);
                    }
                }
                "palette" => {
                    self.palette.show_palette();
                    if let Ok(q) = std::env::var("MOTIONSMITH_SHOT_QUERY") {
                        self.palette.set_query(&q);
                    }
                }
                "tracker" => {
                    self.tracker.open = true;
                    if let Some(id) = self.project.clips.iter().find(|c| matches!(c.source, ClipSource::Media(_)) && self.project.track(c.track).map(|t| t.kind == TrackKind::Video).unwrap_or(false)).map(|c| c.id) {
                        self.selection = vec![id];
                        let start = self.project.clip(id).map(|c| c.start).unwrap_or(0.0);
                        self.playhead = start + 0.5;
                        if let Some(c) = self.project.clip_mut(id) {
                            let mut t = crate::tracking::Tracker::default();
                            for i in 0..30 {
                                let f = i as f32 / 30.0;
                                t.set(f as f64 * 2.0, 0.3 + 0.3 * f, 0.4 + 0.1 * (f * 6.0).sin(), if i % 9 == 0 { 0.6 } else { 0.95 });
                            }
                            c.trackers = vec![t];
                        }
                    }
                }
                "graph" => {
                    let (n, g) = crate::graph::presets().remove(1);
                    self.fxcreator.open_graph(g, None);
                    self.fxcreator.graph_state.sel = Some(2);
                    self.fxcreator.name = n.into();
                }
                "undock" => {
                    self.config.ui.undock_inspector = true;
                    self.config.ui.undock_library = true;
                }
                _ => {}
            }
        }
        if std::env::var("MOTIONSMITH_SHOT_TCREATOR").is_ok() {
            self.tcreator.open = true;
            self.tcreator.design = crate::transitions::custom_presets()[0].1.clone();
        }
        if std::env::var("MOTIONSMITH_SHOT_DROPMENU").is_ok() {
            let track = self.project.video_tracks().next().map(|t| t.id).unwrap_or(0);
            let hovered = self.project.clips.iter().find(|c| c.track == track).map(|c| c.id);
            if let Some(m) = self.project.media.first() {
                self.tl.pending_drop = Some(timeline::PendingDrop {
                    src: timeline::DropSrc::Media(m.id),
                    track,
                    t: 1.0,
                    pos: egui::pos2(520.0, 520.0),
                    hovered,
                });
            }
        }
        if std::env::var("MOTIONSMITH_SHOT_TRACK").is_ok() {
            self.selection.clear();
            self.selected_tracks = self.project.tracks.iter().filter(|t| t.kind == TrackKind::Audio).map(|t| t.id).take(1).collect();
        }
        self.tl.fit_pending = true;
    }

    fn debug_screenshot(&mut self, ctx: &egui::Context) {
        let Some((path, n, done)) = self.shot.as_mut() else { return };
        *n += 1;
        let frames = std::env::var("MOTIONSMITH_SHOT_FRAMES").ok().and_then(|v| v.parse().ok()).unwrap_or(90);
        if std::env::var("MOTIONSMITH_SHOT_REC").ok().and_then(|v| v.parse::<u32>().ok()) == Some(*n) {
            recorder::toggle(self);
            ctx.request_repaint();
            return;
        }
        if *n == frames {
            let path = path.clone();
            let done = done.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                let [w, h] = img.resolution();
                let mut out = Img::new(w, h);
                for (p, c) in out.px.iter_mut().zip(img.pixels().iter()) {
                    *p = [c.r() as f32 / 255.0, c.g() as f32 / 255.0, c.b() as f32 / 255.0, 1.0];
                }
                if let Err(e) = crate::export::save_still(&out, &path) {
                    eprintln!("screenshot failed: {e}");
                }
                done.store(true, Ordering::Relaxed);
            })));
        }
        if done.load(Ordering::Relaxed) {
            self.allow_close = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        ctx.request_repaint();
    }

    // -------------------------------------------------------------- helpers

    /// Show or hide the playback FPS meter above the Monitor's picture (kept).
    pub fn toggle_fps_meter(&mut self) {
        self.config.ui.show_fps = !self.config.ui.show_fps;
        self.config.save();
        self.notify(if self.config.ui.show_fps { "FPS meter shown above the Monitor's picture" } else { "FPS meter hidden" });
    }

    pub fn notify(&mut self, msg: impl Into<String>) {
        self.status = Some((msg.into(), Instant::now(), false));
    }

    pub fn notify_err(&mut self, msg: impl Into<String>) {
        self.status = Some((msg.into(), Instant::now(), true));
    }

    pub fn fps(&self) -> f64 {
        self.project.settings.fps()
    }

    pub fn seek(&mut self, t: f64) {
        let t = t.max(0.0);
        self.playhead = self.project.settings.snap(t);
        if self.playing {
            self.audio.play(self.playhead, self.play_speed);
        }
    }

    pub fn toggle_play(&mut self) {
        if self.playing {
            self.stop();
        } else {
            self.play(1.0);
        }
    }

    pub fn play(&mut self, speed: f64) {
        let end = self.play_end();
        if self.playhead >= end - 1e-3 {
            self.playhead = self.play_start();
        }
        self.play_speed = speed;
        self.playing = true;
        let gpu = self.config.hw.gpu_playback && self.gpu_name.is_some();
        self.meter.begin(self.project.settings.fps() * speed.abs(), gpu, (0, 0));
        self.lib_preview = None;
        self.audio.play(self.playhead, speed);
    }

    pub fn stop(&mut self) {
        if self.playing {
            self.playing = false;
            self.meter.end();
            self.audio.stop();
            self.playhead = self.project.settings.snap(self.playhead);
        }
    }

    fn play_start(&self) -> f64 {
        match (self.loop_playback, self.project.work_area) {
            (true, Some((a, _))) => a,
            _ => 0.0,
        }
    }

    fn play_end(&self) -> f64 {
        match (self.loop_playback, self.project.work_area) {
            (true, Some((_, b))) => b,
            _ => self.project.duration(),
        }
    }

    pub fn selected_clip(&self) -> Option<&Clip> {
        self.selection.first().and_then(|id| self.project.clip(*id))
    }

    pub fn select_clip(&mut self, id: Id, add: bool, with_links: bool) {
        let group = if with_links { self.project.linked_group(id) } else { vec![id] };
        if add {
            if self.selection.contains(&id) {
                self.selection.retain(|x| !group.contains(x));
            } else {
                for g in group {
                    if !self.selection.contains(&g) {
                        self.selection.push(g);
                    }
                }
            }
        } else {
            // keep the clicked clip first so the inspector shows it
            self.selection = vec![id];
            for g in group {
                if g != id {
                    self.selection.push(g);
                }
            }
        }
        self.sel_transition = None;
        self.sel_marker = None;
        if let Some(c) = self.project.clip(id) {
            if add {
                if !self.selected_tracks.contains(&c.track) {
                    self.selected_tracks.push(c.track);
                }
            } else {
                self.selected_tracks = vec![c.track];
            }
        }
    }

    /// Clips under the playhead on the selected tracks (all unlocked tracks
    /// when no track is selected).
    pub fn selected_video_track(&self) -> Option<Id> {
        self.selected_tracks.iter().copied().find(|id| self.project.track(*id).map(|t| t.kind == TrackKind::Video).unwrap_or(false))
    }

    pub fn clips_at_playhead(&self, only_selected_tracks: bool) -> Vec<Id> {
        let t = self.playhead;
        let tracks: Vec<Id> = if !self.selected_tracks.is_empty() {
            self.selected_tracks.clone()
        } else if only_selected_tracks {
            return Vec::new();
        } else {
            self.project.tracks.iter().filter(|t| !t.locked).map(|t| t.id).collect()
        };
        self.project.clips.iter().filter(|c| tracks.contains(&c.track) && c.contains(t)).map(|c| c.id).collect()
    }

    pub fn select_at_playhead(&mut self) {
        let ids = self.clips_at_playhead(false);
        if ids.is_empty() {
            self.notify("No clip under the playhead on the selected track(s)");
            return;
        }
        self.selection = ids;
        self.sel_transition = None;
        self.sel_marker = None;
    }

    pub fn move_track_selection(&mut self, up: bool) {
        // display order: video tracks top-down (highest first), then audio
        let mut order: Vec<Id> = self.project.video_tracks().map(|t| t.id).collect();
        order.reverse();
        order.extend(self.project.audio_tracks().map(|t| t.id));
        if order.is_empty() {
            return;
        }
        let cur = self.selected_tracks.first().and_then(|id| order.iter().position(|x| x == id));
        let next = match cur {
            None => 0,
            Some(i) if up => i.saturating_sub(1),
            Some(i) => (i + 1).min(order.len() - 1),
        };
        self.selected_tracks = vec![order[next]];
        if self.config.edit.auto_select_at_playhead {
            self.auto_sel_key.0 = i64::MIN;
        } else {
            self.selection.clear();
        }
    }

    fn auto_select(&mut self) {
        if !self.config.edit.auto_select_at_playhead || self.selected_tracks.is_empty() || self.tl.is_dragging() {
            return;
        }
        let key = (self.project.settings.frame_of(self.playhead + 1e-6), self.selected_tracks.clone());
        if key != self.auto_sel_key {
            self.auto_sel_key = key;
            self.selection = self.clips_at_playhead(true);
            self.sel_transition = None;
        }
    }

    // -------------------------------------------------------------- history

    fn commit_pending(&mut self) {
        if self.project != self.base {
            self.undo.push(std::mem::replace(&mut self.base, self.project.clone()));
            if self.undo.len() > self.config.edit.undo_levels.max(10) {
                self.undo.remove(0);
            }
            self.redo.clear();
        }
    }

    pub fn undo(&mut self) {
        self.commit_pending();
        if let Some(prev) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.project, prev));
            self.base = self.project.clone();
            self.fix_selection();
            self.notify("Undo");
        }
    }

    pub fn redo(&mut self) {
        if let Some(next) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.project, next));
            self.base = self.project.clone();
            self.fix_selection();
            self.notify("Redo");
        }
    }

    fn fix_selection(&mut self) {
        let p = &self.project;
        self.selection.retain(|id| p.clip(*id).is_some());
        if let Some((id, _)) = self.sel_transition
            && p.clip(id).is_none() {
                self.sel_transition = None;
            }
    }

    fn sync_project(&mut self, ctx: &egui::Context) {
        if *self.project_arc != self.project {
            self.project_arc = Arc::new(self.project.clone());
            self.version += 1;
            self.audio.set_project(self.project_arc.clone());
            self.last_change = Instant::now();
        }
        let pointer_down = ctx.input(|i| i.pointer.any_down());
        if !pointer_down && self.tl.pending_drop.is_none() && self.project != self.base && self.last_change.elapsed().as_secs_f64() > 0.35 {
            self.commit_pending();
        }
        if self.project != self.base {
            ctx.request_repaint_after(std::time::Duration::from_millis(400));
        }
    }

    pub fn dirty(&self) -> bool {
        self.project != self.saved
    }

    // -------------------------------------------------------------- media import

    pub fn import_dialog(&mut self) {
        let files = rfd::FileDialog::new()
            .set_title("Import media")
            .add_filter("All media", &media::VIDEO_EXT.iter().chain(media::IMAGE_EXT).chain(media::AUDIO_EXT).copied().collect::<Vec<_>>())
            .add_filter("Video", media::VIDEO_EXT)
            .add_filter("Images (incl. SVG)", media::IMAGE_EXT)
            .add_filter("Audio", media::AUDIO_EXT)
            .add_filter("All files", &["*"])
            .pick_files();
        if let Some(files) = files {
            for f in files {
                self.import(f, None);
            }
        }
    }

    /// Probe a file in the background; optionally place it on the timeline.
    pub fn import(&mut self, path: PathBuf, place: Option<(Id, f64)>) {
        if let Some(existing) = self.project.media.iter().find(|m| m.path == path) {
            if let Some((track, t)) = place {
                let id = existing.id;
                self.add_media_to_timeline(id, track, t);
            } else {
                self.notify(format!("{} is already in the library", existing.name));
            }
            return;
        }
        let tx = self.import_tx.clone();
        self.pending_imports += 1;
        std::thread::spawn(move || {
            let msg = match media::probe(&path) {
                Ok(item) => ImportMsg::Probed { item, place },
                Err(e) => ImportMsg::Failed(format!("{e:#}")),
            };
            let _ = tx.send(msg);
        });
    }

    fn poll_imports(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.import_rx.try_recv() {
            self.pending_imports = self.pending_imports.saturating_sub(1);
            match msg {
                ImportMsg::Probed { item, place } => {
                    let c = ctx.clone();
                    self.store.analyse(item.clone(), self.project.settings.sample_rate, move || c.request_repaint());
                    let id = item.id;
                    self.notify(format!("Imported {}", item.name));
                    self.project.media.push(item);
                    if let Some((track, t)) = place {
                        self.add_media_to_timeline(id, track, t);
                    }
                }
                ImportMsg::Failed(e) => self.notify_err(format!("Import failed: {e}")),
            }
        }
        let v = self.store.version.load(Ordering::Relaxed);
        if v != self.store_seen {
            self.store_seen = v;
            self.audio.set_audio(self.store.snapshot_audio());
        }
    }

    fn reanalyse_all(&mut self, ctx: &egui::Context) {
        self.store.map.write().clear();
        self.thumbs.clear();
        for m in self.project.media.clone() {
            if !m.path.exists() {
                self.notify_err(format!("Media offline: {}", m.path.display()));
                continue;
            }
            let c = ctx.clone();
            self.store.analyse(m, self.project.settings.sample_rate, move || c.request_repaint());
        }
    }

    /// Place a media item at time `t` on `track` (with linked audio when relevant).
    pub fn add_media_to_timeline(&mut self, media_id: Id, track: Id, t: f64) -> Vec<Id> {
        let Some(m) = self.project.media(media_id).cloned() else { return vec![] };
        let Some(tr) = self.project.track(track).cloned() else { return vec![] };
        let t = self.project.settings.snap(t.max(0.0));
        let dur = if m.kind == MediaKind::Image { self.config.edit.image_duration } else { m.duration };
        let mut ids = Vec::new();
        let link = new_id();
        let (vtrack, atrack) = match (tr.kind, m.has_video) {
            (TrackKind::Video, true) => (Some(track), if m.has_audio { self.project.paired_audio_track(track) } else { None }),
            (TrackKind::Video, false) => (None, self.project.paired_audio_track(track)),
            (TrackKind::Audio, _) => (None, if m.has_audio { Some(track) } else { None }),
        };
        if vtrack.is_none() && atrack.is_none() {
            self.notify_err("That media can't go on this track");
            return ids;
        }
        let both = vtrack.is_some() && atrack.is_some();
        for (tid, is_video) in [(vtrack, true), (atrack, false)] {
            let Some(tid) = tid else { continue };
            if self.project.track(tid).map(|t| t.locked).unwrap_or(true) {
                continue;
            }
            self.project.clear_range(tid, t, t + dur, &[]);
            let mut c = Clip::new(tid, &m.name, ClipSource::Media(media_id), t, dur);
            if both {
                c.link = Some(link);
            }
            if !is_video {
                c.name = format!("{} (audio)", m.name);
            }
            ids.push(c.id);
            self.project.clips.push(c);
        }
        if !ids.is_empty() {
            self.selection = ids.clone();
        }
        ids
    }

    pub fn add_clip_source(&mut self, name: &str, source: ClipSource, track: Option<Id>, t: f64, dur: f64) -> Option<Id> {
        let track = track.or_else(|| {
            // topmost free video track at t
            let vids: Vec<Id> = self.project.video_tracks().map(|t| t.id).collect();
            vids.iter().rev().copied().find(|&id| self.project.is_free(id, t, t + dur, &[])).or(vids.last().copied())
        })?;
        if self.project.track(track)?.kind != TrackKind::Video {
            self.notify_err("Titles and generators go on video tracks");
            return None;
        }
        if self.project.track(track)?.locked {
            self.notify_err("Track is locked");
            return None;
        }
        let t = self.project.settings.snap(t.max(0.0));
        self.project.clear_range(track, t, t + dur, &[]);
        let c = Clip::new(track, name, source, t, dur);
        let id = c.id;
        self.project.clips.push(c);
        self.selection = vec![id];
        self.sel_transition = None;
        Some(id)
    }

    pub fn apply_effect(&mut self, kind: EffectKind, clip: Option<Id>) {
        let target = clip.or(self.selection.first().copied());
        let Some(id) = target else {
            self.notify_err("Select a clip first, or drag the effect onto a clip");
            return;
        };
        let on_audio = self.project.clip(id).and_then(|c| self.project.track(c.track)).map(|t| t.kind == TrackKind::Audio).unwrap_or(false);
        if on_audio {
            self.notify_err("Video effects can't be applied to audio clips");
            return;
        }
        if let Some(c) = self.project.clip_mut(id) {
            c.effects.push(Effect::new(kind));
            let name = c.name.clone();
            self.selection = vec![id];
            self.insp.tab = inspector::Tab::Effects;
            self.notify(format!("Added {} to {}", kind.label(), name));
        }
    }

    /// Append a saved effect chain (Effects Creator) to a clip.
    pub fn apply_effect_preset(&mut self, idx: usize, clip: Id) {
        let Some((name, chain)) = self.config.effect_presets.get(idx).cloned() else { return };
        let on_audio = self.project.clip(clip).and_then(|c| self.project.track(c.track)).map(|t| t.kind == TrackKind::Audio).unwrap_or(false);
        if on_audio {
            self.notify_err("Video effects can't be applied to audio clips");
            return;
        }
        if let Some(c) = self.project.clip_mut(clip) {
            c.effects.extend(chain);
            self.selection = vec![clip];
            self.insp.tab = inspector::Tab::Effects;
            self.notify(format!("Applied effect chain “{name}”"));
        }
    }

    pub fn apply_look(&mut self, idx: usize, clip: Id) {
        let Some((name, _, chain)) = crate::effects_pro::looks().into_iter().nth(idx) else { return };
        let on_audio = self.project.clip(clip).and_then(|c| self.project.track(c.track)).map(|t| t.kind == TrackKind::Audio).unwrap_or(false);
        if on_audio {
            self.notify_err("Looks can't be applied to audio clips");
            return;
        }
        if let Some(c) = self.project.clip_mut(clip) {
            c.effects.extend(chain);
            self.selection = vec![clip];
            self.insp.tab = inspector::Tab::Effects;
            self.notify(format!("Applied look “{name}”"));
        }
    }

    pub fn apply_ofx(&mut self, idx: usize, clip: Id) {
        plugins::apply_plugin(self, idx, clip);
    }

    pub fn apply_animation(&mut self, idx: usize, clip: Id) {
        let on_audio = self.project.clip(clip).and_then(|c| self.project.track(c.track)).map(|t| t.kind == TrackKind::Audio).unwrap_or(false);
        if on_audio {
            self.notify_err("Animations need a video, title or graphic clip");
            return;
        }
        let (pw, ph) = (self.project.settings.width as f32, self.project.settings.height as f32);
        let len = if self.lib.anim_len > 0.0 { self.lib.anim_len } else { 0.6 };
        if let Some(c) = self.project.clip_mut(clip)
            && crate::animations::apply_with(c, idx, len, pw, ph, self.lib.anim_ease) {
                self.selection = vec![clip];
                self.notify(format!("Animated with “{}” — edit the keyframes in Properties ▸ Motion", crate::animations::PRESETS[idx].name));
            }
    }

    pub fn apply_transition(&mut self, kind: TransitionKind, clip: Id, at_start: bool) {
        let dur = self.tl.default_transition;
        let group = self.project.linked_group(clip);
        for id in group {
            if let Some(c) = self.project.clip_mut(id) {
                let d = dur.min(c.duration);
                let tr = Transition::new(kind, d);
                if at_start {
                    c.transition_in = Some(tr);
                } else {
                    c.transition_out = Some(tr);
                }
            }
        }
        self.sel_transition = Some((clip, at_start));
        self.selection = vec![clip];
        self.notify(format!("Applied {}", kind.label()));
    }

    /// A custom transition by payload index: the user's own, or a built-in
    /// stinger (from [`library::STINGER_BASE`] on).
    pub fn custom_transition(&self, idx: usize) -> Option<(String, crate::transitions::CustomTransition)> {
        match idx.checked_sub(library::STINGER_BASE) {
            Some(i) => crate::transitions::stinger_presets().into_iter().nth(i),
            None => self.config.custom_transitions.get(idx).cloned(),
        }
    }

    pub fn apply_custom_transition(&mut self, idx: usize, clip: Id, at_start: bool) {
        let Some((name, design)) = self.custom_transition(idx) else { return };
        let dur = self.tl.default_transition;
        for id in self.project.linked_group(clip) {
            if let Some(c) = self.project.clip_mut(id) {
                let tr = Transition::custom(design.clone(), dur.min(c.duration));
                if at_start {
                    c.transition_in = Some(tr);
                } else {
                    c.transition_out = Some(tr);
                }
            }
        }
        self.sel_transition = Some((clip, at_start));
        self.selection = vec![clip];
        self.notify(format!("Applied {name}"));
    }

    // -------------------------------------------------------------- edit commands

    pub fn split_at_playhead(&mut self) {
        let t = self.playhead;
        let targets: Vec<Id> = if self.selection.is_empty() {
            let locked: Vec<Id> = self.project.tracks.iter().filter(|t| t.locked).map(|t| t.id).collect();
            self.project.clips.iter().filter(|c| c.contains(t) && !locked.contains(&c.track)).map(|c| c.id).collect()
        } else {
            self.selection.iter().copied().filter(|id| self.project.clip(*id).map(|c| c.contains(t)).unwrap_or(false)).collect()
        };
        let mut done: Vec<Id> = Vec::new();
        let mut n = 0;
        for id in targets {
            if done.contains(&id) {
                continue;
            }
            done.extend(self.project.linked_group(id));
            n += self.project.split_at(id, t).len();
        }
        if n > 0 {
            self.notify(format!("Split {n} clip(s)"));
        }
    }

    pub fn delete_selection(&mut self, ripple: bool) {
        if let Some((id, start)) = self.sel_transition.take() {
            for g in self.project.linked_group(id) {
                if let Some(c) = self.project.clip_mut(g) {
                    if start {
                        c.transition_in = None;
                    } else {
                        c.transition_out = None;
                    }
                }
            }
            self.notify("Transition removed");
            return;
        }
        if let Some(m) = self.sel_marker.take() {
            self.project.markers.retain(|x| x.id != m);
            return;
        }
        if self.selection.is_empty() {
            // nothing selected: act on the clip under the playhead of the selected track(s)
            let at = self.clips_at_playhead(true);
            if at.is_empty() {
                return;
            }
            self.selection = at;
        }
        let ids = self.unlocked(&self.selection.clone());
        if ripple {
            self.project.ripple_delete(&ids);
        } else {
            self.project.delete_clips(&ids);
        }
        self.selection.clear();
        self.notify(format!("Deleted {} clip(s){}", ids.len(), if ripple { " (ripple)" } else { "" }));
    }

    pub fn unlocked(&self, ids: &[Id]) -> Vec<Id> {
        ids.iter()
            .copied()
            .filter(|id| {
                self.project.clip(*id).and_then(|c| self.project.track(c.track)).map(|t| !t.locked).unwrap_or(false)
            })
            .collect()
    }

    pub fn copy(&mut self) {
        self.clipboard = self.selection.iter().filter_map(|id| self.project.clip(*id).cloned()).collect();
        if !self.clipboard.is_empty() {
            // put something on the system clipboard so Ctrl+V always produces a paste event
            self.pending_clip_text = Some(format!("Motionsmith: {} clip(s)", self.clipboard.len()));
            self.notify(format!("Copied {} clip(s)", self.clipboard.len()));
        }
    }

    pub fn cut(&mut self) {
        self.copy();
        self.delete_selection(false);
    }

    pub fn paste(&mut self) {
        if self.clipboard.is_empty() {
            return;
        }
        let min = self.clipboard.iter().map(|c| c.start).fold(f64::INFINITY, f64::min);
        let t = self.playhead;
        let mut link_map: HashMap<Id, Id> = HashMap::new();
        let mut new_ids = Vec::new();
        for c in self.clipboard.clone() {
            let mut n = c.clone();
            n.id = new_id();
            n.start = t + (c.start - min);
            n.link = c.link.map(|l| *link_map.entry(l).or_insert_with(new_id));
            if self.project.track(n.track).is_none() {
                continue;
            }
            self.project.clear_range(n.track, n.start, n.end(), &new_ids);
            new_ids.push(n.id);
            self.project.clips.push(n);
        }
        self.selection = new_ids;
        self.notify("Pasted");
    }

    pub fn duplicate(&mut self) {
        self.copy();
        if self.clipboard.is_empty() {
            return;
        }
        let end = self.clipboard.iter().map(|c| c.end()).fold(0.0, f64::max);
        let old = self.playhead;
        self.playhead = end;
        self.paste();
        self.playhead = old;
    }

    pub fn add_marker(&mut self) {
        let n = self.project.markers.len() + 1;
        let t = self.playhead;
        if self.project.markers.iter().any(|m| (m.time - t).abs() < 1e-3) {
            return;
        }
        let id = new_id();
        self.project.markers.push(Marker { id, time: t, name: format!("Marker {n}"), color: 0 });
        self.project.markers.sort_by(|a, b| a.time.partial_cmp(&b.time).unwrap());
        self.sel_marker = Some(id);
    }

    pub fn jump_edit(&mut self, forward: bool) {
        let pts = self.project.edit_points();
        let t = self.playhead;
        let target = if forward {
            pts.into_iter().find(|&p| p > t + 1e-4)
        } else {
            pts.into_iter().rev().find(|&p| p < t - 1e-4)
        };
        if let Some(p) = target {
            self.seek(p);
        }
    }

    pub fn step_frames(&mut self, n: i64) {
        self.stop();
        let f = self.project.settings.frame_of(self.playhead + 1e-6) + n;
        self.playhead = self.project.settings.time_of(f.max(0));
    }

    pub fn set_speed(&mut self, ids: &[Id], speed: f64) {
        let speed = speed.clamp(0.05, 16.0);
        for id in ids {
            if let Some(c) = self.project.clip_mut(*id) {
                let old = c.speed;
                let factor = old / speed;
                c.duration *= factor;
                c.speed = speed;
                c.scale_keys(factor);
            }
        }
    }

    // -------------------------------------------------------------- files

    /// Replace the current project (new or opened) and reset editor state.
    fn reset_project(&mut self, project: Project, path: Option<PathBuf>) {
        self.stop();
        self.project = project;
        self.saved = self.project.clone();
        self.base = self.project.clone();
        self.undo.clear();
        self.redo.clear();
        self.path = path;
        self.selection.clear();
        self.selected_tracks.clear();
        self.sel_transition = None;
        self.sel_marker = None;
        self.playhead = 0.0;
        self.thumbs.clear();
        self.store.map.write().clear();
        self.last_req = 0;
        self.produce = produce::ProduceState::default();
        self.tl.fit_pending = true;
    }

    /// Ask for confirmation if needed, then show the New Project page.
    pub fn request_new(&mut self) {
        if self.dirty() {
            self.dialogs.confirm_new = true;
        } else {
            self.show_new_project();
        }
    }

    pub fn show_new_project(&mut self) {
        self.stop();
        self.mode = Mode::Launcher;
        self.launcher.page = launcher::Page::New;
    }

    /// Keep the Discord Rich Presence in step with what the user is doing.
    fn update_discord(&mut self) {
        let prefs = &self.config.discord;
        if !prefs.enabled {
            self.discord.set(None);
            return;
        }
        let name = self.path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| self.project.name.clone());
        let details = match self.mode {
            Mode::Launcher => "In the launcher".to_string(),
            _ if prefs.show_project && !name.trim().is_empty() => format!("Editing “{}”", name.trim()),
            _ => "Editing a video".to_string(),
        };
        let exporting = self.produce.job.as_ref().filter(|j| !j.finished()).map(|j| {
            let s = j.status.lock();
            if s.total > 0 { (s.frame * 100 / s.total).min(100) } else { 0 }
        });
        let state = match (exporting, self.mode) {
            // round to 5 % steps: Discord limits how often the presence may change
            (Some(p), _) if prefs.show_export => format!("Exporting {} %", p / 5 * 5),
            (_, Mode::Launcher) => String::new(),
            (_, Mode::Produce) => "Preparing an export".into(),
            _ => {
                let secs = self.project.duration().max(0.0) as u64;
                format!("Timeline {}:{:02}", secs / 60, secs % 60)
            }
        };
        self.discord.set(Some(crate::discord::Presence { details, state, start: self.discord.session_start }));
    }

    pub fn go_launcher(&mut self) {
        self.stop();
        self.mode = Mode::Launcher;
        self.launcher.page = launcher::Page::Home;
    }

    /// Create a fresh project with the given settings (optionally saved at `path`).
    pub fn create_project(&mut self, name: String, settings: ProjectSettings, path: Option<PathBuf>) {
        let mut p = Project { name, settings, ..Project::default() };
        for t in &mut p.tracks {
            if t.kind == TrackKind::Video {
                t.height = self.config.ui.default_track_height;
            }
        }
        self.reset_project(p, None);
        self.mode = Mode::Edit;
        if let Some(path) = path {
            match self.project.save(&path) {
                Ok(()) => {
                    self.path = Some(path);
                    self.saved = self.project.clone();
                    self.remember_recent(false);
                }
                Err(e) => self.notify_err(format!("Could not create project file: {e:#}")),
            }
        }
        self.notify(format!("New project “{}”", self.project.name));
    }

    /// Record the current project in the recent list (and optionally save a thumbnail).
    fn remember_recent(&mut self, with_thumb: bool) {
        let Some(path) = self.path.clone() else { return };
        let s = &self.project.settings;
        self.config.push_recent(RecentProject {
            path: path.clone(),
            name: self.project.name.clone(),
            opened: crate::config::now_secs(),
            width: s.width,
            height: s.height,
            fps: s.fps(),
            duration: self.project.duration(),
        });
        if with_thumb {
            if let Some(img) = self.last_frame.clone() {
                let tw = 320usize;
                let th = (img.h * tw / img.w.max(1)).max(1);
                let small = img.resized(tw, th);
                let tp = AppConfig::thumb_path(&path);
                let _ = std::fs::create_dir_all(tp.parent().unwrap_or(Path::new(".")));
                let _ = crate::export::save_still(&small, &tp);
                self.launcher.forget_thumb(&path);
            }
        }
        self.config.save();
    }

    pub fn open_dialog(&mut self, ctx: &egui::Context) {
        if let Some(p) = rfd::FileDialog::new().add_filter("Motionsmith project", &["msproj"]).pick_file() {
            self.open_path(&p, ctx);
        }
    }

    pub fn open_path(&mut self, p: &Path, ctx: &egui::Context) {
        if media::is_media_file(p) {
            self.import(p.to_path_buf(), None);
            return;
        }
        match Project::load(p) {
            Ok(proj) => {
                self.reset_project(proj, Some(p.to_path_buf()));
                self.mode = Mode::Edit;
                self.reanalyse_all(ctx);
                self.remember_recent(false);
                self.notify(format!("Opened {}", p.display()));
            }
            Err(e) => self.notify_err(format!("Could not open project: {e:#}")),
        }
    }

    pub fn save(&mut self, save_as: bool) {
        let path = match (&self.path, save_as) {
            (Some(p), false) => Some(p.clone()),
            _ => rfd::FileDialog::new()
                .add_filter("Motionsmith project", &["msproj"])
                .set_file_name(format!("{}.msproj", self.project.name))
                .save_file()
                .map(|p| if p.extension().is_none() { p.with_extension("msproj") } else { p }),
        };
        let Some(path) = path else { return };
        if self.project.name == "Untitled Project"
            && let Some(stem) = path.file_stem() {
                self.project.name = stem.to_string_lossy().into_owned();
            }
        match self.project.save(&path) {
            Ok(()) => {
                self.saved = self.project.clone();
                self.path = Some(path.clone());
                self.remember_recent(true);
                self.notify(format!("Saved {}", path.display()));
            }
            Err(e) => self.notify_err(format!("Save failed: {e:#}")),
        }
    }

    pub fn snapshot(&mut self) {
        let Some(img) = self.last_frame.clone() else { return };
        let mut r = Renderer::new();
        let full = r.render(&self.project, self.playhead, self.project.settings.width as usize, self.project.settings.height as usize);
        drop(img);
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("PNG", &["png"])
            .add_filter("JPEG", &["jpg"])
            .set_file_name(format!("snapshot_{}.png", self.project.settings.timecode(self.playhead).replace(':', "-")))
            .save_file()
        {
            match crate::export::save_still(&full, &path) {
                Ok(()) => self.notify(format!("Saved snapshot {}", path.display())),
                Err(e) => self.notify_err(format!("Snapshot failed: {e:#}")),
            }
        }
    }

    // -------------------------------------------------------------- shortcuts

    pub fn shortcuts(&mut self, ctx: &egui::Context) {
        if self.prefs.capturing() {
            return;
        }
        // an open dropdown / menu owns the keyboard too (arrows, Enter, Esc, Space,
        // Delete): don't play, step frames or delete clips behind it
        // and so does the open "Find a tool" palette (Esc closes it, not deselects)
        let typing = ctx.egui_wants_keyboard_input() || egui::Popup::is_any_open(ctx) || self.palette.open;
        for a in self.keymap.poll(ctx, typing) {
            self.run_action(a, ctx);
        }
    }

    pub fn run_action(&mut self, a: Action, ctx: &egui::Context) {
        use Action::*;
        match a {
            Save => {
                if self.mode != Mode::Launcher {
                    self.save(false)
                }
            }
            SaveAs => {
                if self.mode != Mode::Launcher {
                    self.save(true)
                }
            }
            OpenProject => self.open_dialog(ctx),
            NewProject => self.request_new(),
            Import => {
                if self.mode == Mode::Launcher {
                    self.mode = Mode::Edit;
                }
                self.import_dialog();
            }
            Produce => {
                if self.mode != Mode::Launcher {
                    self.stop();
                    self.mode = Mode::Produce;
                }
            }
            Preferences => self.prefs.open = true,
            ProjectSettings => self.dialogs.settings = true,
            Launcher => self.go_launcher(),
            Fullscreen => {
                let fs = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!fs));
            }
            CommandPalette => {
                if self.mode == Mode::Edit {
                    // the shortcut opens it, and closes it again
                    self.palette.toggle(ctx.input(|i| i.time))
                }
            }
            Undo if self.mode != Mode::Launcher => self.undo(),
            Redo if self.mode != Mode::Launcher => self.redo(),
            _ if self.mode != Mode::Edit => {}
            ToggleLibrary => {
                let v = dock::is_visible(self, dock::Pane::Library);
                dock::set_visible(self, dock::Pane::Library, !v);
            }
            ToggleInspector => {
                let v = dock::is_visible(self, dock::Pane::Properties);
                dock::set_visible(self, dock::Pane::Properties, !v);
            }
            ToggleSafeAreas => self.safe_areas = !self.safe_areas,
            ToggleFpsMeter => self.toggle_fps_meter(),
            Copy => self.copy(),
            Cut => self.cut(),
            Paste => self.paste(),
            PlayPause => self.toggle_play(),
            Stop => self.stop(),
            PlayFaster => {
                let s = if self.playing { (self.play_speed * 2.0).min(8.0) } else { 1.0 };
                self.play(s);
            }
            BackOneSecondStop => {
                self.stop();
                self.seek(self.playhead - 1.0);
            }
            ToggleLoop => self.loop_playback = !self.loop_playback,
            PrevFrame => self.step_frames(-1),
            NextFrame => self.step_frames(1),
            BackSecond => self.step_frames(-(self.fps().round() as i64)),
            ForwardSecond => self.step_frames(self.fps().round() as i64),
            PrevEdit => self.jump_edit(false),
            NextEdit => self.jump_edit(true),
            GoStart => self.seek(0.0),
            GoEnd => self.seek(self.project.duration()),
            Duplicate => self.duplicate(),
            Delete => self.delete_selection(false),
            RippleDelete => self.delete_selection(true),
            Split => self.split_at_playhead(),
            SelectAll => self.selection = self.project.clips.iter().map(|c| c.id).collect(),
            Deselect => {
                self.selection.clear();
                self.sel_transition = None;
                self.sel_marker = None;
            }
            SelectAtPlayhead => self.select_at_playhead(),
            DeleteAtPlayhead => {
                let ids = self.clips_at_playhead(false);
                if !ids.is_empty() {
                    self.selection = ids;
                    self.delete_selection(false);
                }
            }
            TrackUp => self.move_track_selection(true),
            TrackDown => self.move_track_selection(false),
            SelectNextClip => self.select_step(true, false),
            SelectPrevClip => self.select_step(false, false),
            ExtendNextClip => self.select_step(true, true),
            ExtendPrevClip => self.select_step(false, true),
            SelectClipAbove => self.select_across(true),
            SelectClipBelow => self.select_across(false),
            SelectForward => self.select_from_playhead(true),
            SelectBackward => self.select_from_playhead(false),
            SelectTrackClips => self.select_track_clips(),
            InvertSelection => self.invert_selection(),
            AddTitle => {
                let t = self.playhead;
                let track = self.selected_tracks.iter().copied().find(|id| self.project.track(*id).map(|t| t.kind == TrackKind::Video).unwrap_or(false));
                library::add_title(self, 0, track, t);
            }
            SpeedDialog => {
                if !self.selection.is_empty() {
                    self.dialogs.speed_value = self.selected_clip().map(|c| c.speed * 100.0).unwrap_or(100.0);
                    self.dialogs.speed = true;
                }
            }
            ToggleClipEnabled => {
                for id in self.selection.clone() {
                    if let Some(c) = self.project.clip_mut(id) {
                        c.disabled = !c.disabled;
                    }
                }
            }
            AddMarker => self.add_marker(),
            SetIn => {
                let out = self.project.work_area.map(|w| w.1).unwrap_or(self.project.duration()).max(self.playhead + 0.1);
                self.project.work_area = Some((self.playhead, out));
            }
            SetOut => {
                let inn = self.project.work_area.map(|w| w.0).unwrap_or(0.0).min(self.playhead - 0.1).max(0.0);
                self.project.work_area = Some((inn, self.playhead));
            }
            ClearInOut => self.project.work_area = None,
            ToggleSnap => {
                self.tl.snapping = !self.tl.snapping;
                let s = if self.tl.snapping { "Snapping on" } else { "Snapping off" };
                self.notify(s);
            }
            ToggleRipple => {
                self.tl.ripple = !self.tl.ripple;
                let s = if self.tl.ripple { "Ripple editing on" } else { "Ripple editing off" };
                self.notify(s);
            }
            ZoomIn => self.tl.zoom_by(1.25),
            ZoomOut => self.tl.zoom_by(0.8),
            ZoomFit => self.tl.fit_pending = true,
            AddVideoTrack => {
                self.project.add_track(TrackKind::Video);
            }
            RecordAudio => recorder::toggle(self),
            CacheTimeline => tcache::start(self),
            AddAudioTrack => {
                self.project.add_track(TrackKind::Audio);
            }
            Snapshot => self.snapshot(),
            Undo | Redo => {}
        }
    }

    // -------------------------------------------------------------- frame

    fn request_preview(&mut self, ctx: &egui::Context) {
        // several results in one UI frame: only the last reaches the screen
        let mut shown = None;
        while let Ok(res) = self.preview.rx.try_recv() {
            self.render_ms = res.ms;
            self.render_on_gpu = res.on_gpu;
            if self.playing {
                let src = if res.cached { crate::fps::Source::Cache } else if res.on_gpu { crate::fps::Source::Gpu } else { crate::fps::Source::Cpu };
                let size = res.img.as_ref().map(|i| (i.w, i.h)).unwrap_or(self.last_req_size);
                shown = Some((res.ms, src, size));
            }
            if let Some(img) = res.img {
                let ci = egui::ColorImage::from_rgba_premultiplied([img.w, img.h], &premul_rgba8(&img));
                match &mut self.preview_tex {
                    Some(t) => t.set(ci, egui::TextureOptions::LINEAR),
                    None => self.preview_tex = Some(ctx.load_texture("preview", ci, egui::TextureOptions::LINEAR)),
                }
                self.last_frame = Some(img);
                self.gpu_shown = None;
            } else if let (Some(f), Some(rs)) = (res.gpu, &self.render_state) {
                // show the GPU frame as it is: register its texture once per slot
                let filter = eframe::egui_wgpu::wgpu::FilterMode::Linear;
                let mut renderer = rs.renderer.write();
                let id = match self.gpu_tex[f.slot] {
                    Some((id, g)) if g == f.generation => id,
                    Some((id, _)) => {
                        renderer.update_egui_texture_from_wgpu_texture(&rs.device, &f.view, filter, id);
                        id
                    }
                    None => renderer.register_native_texture(&rs.device, &f.view, filter),
                };
                self.gpu_tex[f.slot] = Some((id, f.generation));
                self.gpu_shown = Some(id);
            }
        }
        if let Some((ms, src, size)) = shown {
            self.meter.frame(ms, src, size);
        }
        let proxy = crate::proxy::active().then_some(self.config.proxy.size);
        let (w, h) = self.prev.render_size(&self.project.settings, self.preview_quality, self.playing, proxy);
        let frame = self.project.settings.frame_of(self.playhead + 1e-6);
        // proxies switched on/off or finished: the picture changes too
        // GPU mode: every frame is composited on the GPU; paused frames and
        // frames the scopes look at are read back into memory
        let scopes = self.scopes_seen.is_some_and(|t| t.elapsed().as_secs_f32() < 0.5);
        let gpu = self.config.hw.gpu_playback && self.gpu_name.is_some();
        let keep = !self.playing || scopes;
        let key = hash3(self.version.wrapping_add(crate::proxy::generation().wrapping_mul(0x9E37_79B9)), frame as u64, (w * 100000 + h) as u64 * 4 + gpu as u64 * 2 + keep as u64);
        if key != self.last_req {
            self.last_req = key;
            let t = self.project.settings.time_of(frame);
            let cached = tcache::lookup(self, frame, h);
            // render ahead: the frame playback reaches next
            let next = self.playing.then(|| {
                let step = (self.play_speed.abs().round() as i64).max(1) * if self.play_speed < 0.0 { -1 } else { 1 };
                let nf = frame + step;
                (self.project.settings.time_of(nf), tcache::lookup(self, nf, h))
            });
            self.last_req_size = (w, h);
            let _ = self.preview.tx.send(RenderReq { project: self.project_arc.clone(), t, w, h, cached, gpu, keep, next });
        }
    }

    /// The picture the monitor shows.
    pub fn preview_texture(&self) -> Option<egui::TextureId> {
        self.gpu_shown.or(self.preview_tex.as_ref().map(|t| t.id()))
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("menubar").frame(egui::Frame::new().fill(theme::bg0()).inner_margin(egui::Margin::symmetric(8, 4))).show(ui, |ui| {
            ui.horizontal(|ui| {
                let logo = self.brand_logo(ui.ctx());
                ui.add(egui::Image::new((logo.id(), egui::vec2(18.0 * logo.aspect_ratio(), 18.0))));
                ui.add_space(8.0);
                // MenuBar claims the whole remaining width; keep it to the width of its menus
                // so the mode switch and the right-hand buttons stay visible.
                let titles: &[&str] = if self.mode == Mode::Launcher { &["File", "Help"] } else { &["File", "Edit", "Clip", "Timeline", "Tools", "Window", "View", "Help"] };
                let font = egui::TextStyle::Button.resolve(ui.style());
                let pad = ui.spacing().button_padding.x * 2.0 + ui.spacing().item_spacing.x;
                let menu_w: f32 = ui.fonts_mut(|f| titles.iter().map(|t| f.layout_no_wrap(t.to_string(), font.clone(), Color32::WHITE).size().x + pad).sum::<f32>()) + 6.0;
                ui.allocate_ui(egui::vec2(menu_w, ui.spacing().interact_size.y), |ui| {
                    egui::MenuBar::new().ui(ui, |ui| self.menus(ui));
                });
                let avail = ui.available_width();
                ui.add_space((avail / 2.0 - 220.0).max(8.0));
                let modes: &[(Mode, &str)] = if self.mode == Mode::Launcher { &[] } else { &[(Mode::Edit, "  ✂  Edit  "), (Mode::Produce, "  ⬆  Produce  ")] };
                for &(m, label) in modes {
                    let sel = self.mode == m;
                    let b = egui::Button::new(RichText::new(label).size(14.0).strong().color(if sel { Color32::WHITE } else { theme::text_dim() }))
                        .fill(if sel { theme::accent_dim() } else { theme::bg2() })
                        .corner_radius(6);
                    if ui.add(b).clicked() {
                        self.mode = m;
                        if m == Mode::Produce {
                            self.stop();
                        }
                    }
                }
                if self.mode == Mode::Edit {
                    ui.add_space(10.0);
                    let cur = dock::WORKSPACES.get(self.workspace).map(|w| w.name).unwrap_or("Custom");
                    egui::ComboBox::from_id_salt("workspace")
                        .selected_text(RichText::new(format!("☰ {cur}")).color(theme::text_dim()))
                        .width(140.0)
                        .show_ui(ui, |ui| {
                            ui.label(RichText::new("Workspaces").small().color(theme::text_dim()));
                            for (i, w) in dock::WORKSPACES.iter().enumerate() {
                                if ui.selectable_label(self.workspace == i, w.name).on_hover_text(w.hint).clicked() {
                                    self.workspace = i;
                                    self.pending_layout = Some(w.layout);
                                    if let Some(r) = w.room {
                                        self.room = r;
                                    }
                                }
                            }
                        })
                        .response
                        .on_hover_text("Switch workspace (panel layout). Drag panel tabs to customise it.");
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("⚙").on_hover_text(format!("Preferences ({})", self.keymap.hint(Action::Preferences))).clicked() {
                        self.prefs.open = true;
                    }
                    if self.mode == Mode::Edit
                        && ui.button(RichText::new(format!("🔍 Find a tool  {}", self.keymap.hint(Action::CommandPalette))).color(theme::text_dim())).on_hover_text("Search every command, tool, effect, transition and title, or change the project's resolution and frame rate. Click again to close.").clicked() {
                            self.palette.toggle(ui.input(|i| i.time));
                        }
                    if self.mode != Mode::Launcher {
                        if ui.button("🏠").on_hover_text("Back to the launcher").clicked() {
                            self.go_launcher();
                        }
                        let name = format!("{}{}", self.project.name, if self.dirty() { " •" } else { "" });
                        ui.label(RichText::new(name).color(theme::text_dim()));
                    }
                });
            });
        });
    }

    /// Menu entry showing the action's current shortcut; runs the action when clicked.
    fn menu_item(&mut self, ui: &mut egui::Ui, a: Action, enabled: bool) {
        let hint = self.keymap.hint(a);
        let b = egui::Button::new(a.label()).shortcut_text(hint);
        if ui.add_enabled(enabled, b).clicked() {
            let ctx = ui.ctx().clone();
            self.run_action(a, &ctx);
            ui.close();
        }
    }

    /// The wordmark logo from `assets/` as a texture.
    pub fn brand_logo(&mut self, ctx: &egui::Context) -> TextureHandle {
        if self.logo_tex.is_none() {
            let (w, h, px) = crate::assets::rasterize(crate::assets::LOGO_ON_DARK, 720, 120, false).unwrap_or((1, 1, vec![0; 4]));
            let ci = egui::ColorImage::from_rgba_premultiplied([w as usize, h as usize], &px);
            self.logo_tex = Some(ctx.load_texture("brand-logo", ci, egui::TextureOptions::LINEAR));
        }
        self.logo_tex.clone().unwrap()
    }

    pub fn watermark(&mut self, ctx: &egui::Context) -> TextureHandle {
        if self.watermark.is_none() {
            let (w, h, px) = crate::assets::rasterize(crate::assets::WATERMARK_DARK_UI, 800, 570, false).unwrap_or((1, 1, vec![0; 4]));
            let ci = egui::ColorImage::from_rgba_premultiplied([w as usize, h as usize], &px);
            self.watermark = Some(ctx.load_texture("brand-watermark", ci, egui::TextureOptions::LINEAR));
        }
        self.watermark.clone().unwrap()
    }

    fn tools_menu(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Creators").small().color(theme::text_dim()));
        if ui.button("🎬 Motion Designer…").on_hover_text("Animated shape & text layers: motion graphics, lower thirds, stingers").clicked() {
            self.mdesigner.open = true;
            ui.close();
        }
        if ui.button("🎯 Motion Tracker…").on_hover_text("Track a point in a video, then attach titles/graphics or stabilize").clicked() {
            self.tracker.open = true;
            ui.close();
        }
        if ui.button("🎙 Record audio…").on_hover_text("Record a voice-over from a microphone at the playhead (Alt+R)").clicked() {
            self.recorder.open = true;
            ui.close();
        }
        if ui.button("🗯 Comic Page Layout…").on_hover_text("Turn the selected clips into the panels of a comic page").clicked() {
            self.comic.open = true;
            ui.close();
        }
        if ui.button("💬 Subtitles & speech to text…").on_hover_text("Caption tracks in any language, auto subtitles from speech, SRT / VTT").clicked() {
            dock::set_visible(self, dock::Pane::Subtitles, true);
            ui.close();
        }
        if ui.button("🔌 OpenFX Plugins…").on_hover_text("DaVinci Resolve–format (OFX) plugins: folders, scan, apply").clicked() {
            self.plugins.open = true;
            ui.close();
        }
        if ui.button("🔀 Node Graph Editor…").on_hover_text("Node-based effects and compositing (Effects Creator in graph mode)").clicked() {
            palette::open_tool(self, "graph");
            ui.close();
        }
        if ui.button("✏ Effects Creator…").on_hover_text("Build and save your own effect chains").clicked() {
            self.fxcreator.open = true;
            ui.close();
        }
        if ui.button("⚡ Stinger Creator…").on_hover_text("Transitions that cut behind a full-frame animation or video").clicked() {
            self.tcreator.open_stinger();
            ui.close();
        }
        if ui.button("💫 Particle Creator…").clicked() {
            self.pcreator.open = true;
            ui.close();
        }
        if ui.button("🌈 LUT Creator…").clicked() {
            self.lut.open = true;
            ui.close();
        }
        if ui.button("📈 Keyframe Editor…").on_hover_text("After Effects-style keyframe lanes and value graph").clicked() {
            self.kf_editor.open = true;
            ui.close();
        }
        ui.menu_button("✨ Quick particles", |ui| {
            let n = crate::particles::presets().len() + self.config.particle_presets.len();
            for i in 0..n {
                if let Some((name, _)) = designers::particle_preset(i, &self.config.particle_presets) {
                    if ui.button(&name).clicked() {
                        let t = self.playhead;
                        let tr = self.selected_video_track();
                        library::add_particles(self, i, tr, t);
                        ui.close();
                    }
                }
            }
        });
        if ui.button("⬛ Mask Creator").on_hover_text("Masks for the selected clip").clicked() {
            if self.selection.is_empty() {
                self.notify_err("Select a video clip first");
            } else {
                dock::set_visible(self, dock::Pane::Properties, true);
                self.insp.tab = inspector::Tab::Masks;
            }
            ui.close();
        }
        if ui.button("🔀 Transition Creator…").clicked() {
            self.tcreator.open = true;
            self.tcreator.editing = None;
            ui.close();
        }
        ui.separator();
        ui.label(RichText::new("Color (Resolve-style)").small().color(theme::text_dim()));
        if ui.button("🎨 Color Wheels on selected clip").clicked() {
            self.apply_effect(EffectKind::ColorWheels, None);
            ui.close();
        }
        if ui.button("📂 Apply LUT (.cube)…").clicked() {
            if self.selection.is_empty() {
                self.notify_err("Select a clip first");
            } else if let Some(p) = rfd::FileDialog::new().add_filter("3D LUT", &["cube", "CUBE"]).pick_file() {
                let id = self.selection[0];
                self.apply_effect(EffectKind::Lut, Some(id));
                if let Some(e) = self.project.clip_mut(id).and_then(|c| c.effects.last_mut()) {
                    e.file = Some(p);
                }
            }
            ui.close();
        }
        if ui.button("Adjustment layer at playhead").clicked() {
            let t = self.playhead;
            let d = self.config.edit.image_duration;
            self.add_clip_source("Adjustment Layer", ClipSource::Adjustment, None, t, d);
            ui.close();
        }
        ui.separator();
        ui.label(RichText::new("Compositing").small().color(theme::text_dim()));
        let has = !self.selection.is_empty();
        if ui.add_enabled(has, egui::Button::new("Toggle motion blur")).clicked() {
            for id in self.selection.clone() {
                if let Some(c) = self.project.clip_mut(id) {
                    c.motion_blur = if c.motion_blur.is_some() { None } else { Some(MotionBlur::default()) };
                }
            }
            ui.close();
        }
        ui.menu_button("Track matte", |ui| {
            for m in MatteMode::ALL {
                if ui.add_enabled(has, egui::Button::new(m.label())).clicked() {
                    for id in self.selection.clone() {
                        if let Some(c) = self.project.clip_mut(id) {
                            c.matte = m;
                        }
                    }
                    ui.close();
                }
            }
        });
        ui.separator();
        if ui.button("Install desktop icon / menu entry").clicked() {
            match crate::desktop::install() {
                Ok(p) => self.notify(format!("Installed {}", p.display())),
                Err(e) => self.notify_err(format!("{e:#}")),
            }
            ui.close();
        }
    }

    fn menus(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let editing = self.mode != Mode::Launcher;
        ui.menu_button("File", |ui| {
            self.menu_item(ui, Action::NewProject, true);
            self.menu_item(ui, Action::OpenProject, true);
            let recent = self.config.recent.clone();
            ui.menu_button("Recent Projects", |ui| {
                if recent.is_empty() {
                    ui.label(RichText::new("No recent projects").color(theme::text_dim()));
                }
                for r in recent.iter().take(12) {
                    if ui.button(format!("{}  —  {}", r.name, r.path.display())).clicked() {
                        let p = r.path.clone();
                        self.open_path(&p, &ctx);
                        ui.close();
                    }
                }
            });
            self.menu_item(ui, Action::Save, editing);
            self.menu_item(ui, Action::SaveAs, editing);
            ui.separator();
            self.menu_item(ui, Action::Import, true);
            self.menu_item(ui, Action::ProjectSettings, editing);
            ui.separator();
            self.menu_item(ui, Action::Produce, editing);
            self.menu_item(ui, Action::Snapshot, editing);
            ui.separator();
            self.menu_item(ui, Action::Launcher, editing);
            self.menu_item(ui, Action::Preferences, true);
            ui.separator();
            if ui.button("Quit").clicked() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        });
        if !editing {
            ui.menu_button("Help", |ui| {
                if ui.button(format!("🔍 Find a command or tool…  {}", self.keymap.hint(Action::CommandPalette))).clicked() {
                    self.palette.show_palette();
                    ui.close();
                }
                if ui.button(format!("About {}", crate::about::about().name)).clicked() {
                    self.dialogs.about = true;
                }
            });
            return;
        }
        ui.menu_button("Edit", |ui| {
            let can_undo = !self.undo.is_empty() || self.project != self.base;
            self.menu_item(ui, Action::Undo, can_undo);
            self.menu_item(ui, Action::Redo, !self.redo.is_empty());
            ui.separator();
            for a in [Action::Cut, Action::Copy, Action::Paste, Action::Duplicate] {
                self.menu_item(ui, a, true);
            }
            ui.separator();
            for a in [Action::Delete, Action::RippleDelete, Action::DeleteAtPlayhead] {
                self.menu_item(ui, a, true);
            }
            ui.separator();
            for a in [Action::SelectAll, Action::SelectAtPlayhead, Action::Deselect, Action::TrackUp, Action::TrackDown] {
                self.menu_item(ui, a, true);
            }
            ui.menu_button("Select with the keyboard", |ui| {
                use Action::*;
                for a in [SelectNextClip, SelectPrevClip, ExtendNextClip, ExtendPrevClip, SelectClipAbove, SelectClipBelow] {
                    self.menu_item(ui, a, true);
                }
                ui.separator();
                for a in [SelectForward, SelectBackward, SelectTrackClips, InvertSelection] {
                    self.menu_item(ui, a, true);
                }
            });
            ui.separator();
            self.menu_item(ui, Action::Preferences, true);
        });
        ui.menu_button("Clip", |ui| {
            let has = !self.selection.is_empty();
            self.menu_item(ui, Action::Split, true);
            self.menu_item(ui, Action::SpeedDialog, has);
            if ui.add_enabled(has, egui::Button::new("Reverse")).clicked() {
                for id in self.selection.clone() {
                    if let Some(c) = self.project.clip_mut(id) {
                        c.reverse = !c.reverse;
                    }
                }
            }
            self.menu_item(ui, Action::ToggleClipEnabled, has);
            if ui.add_enabled(has, egui::Button::new("Unlink Audio/Video")).clicked() {
                for id in self.selection.clone() {
                    if let Some(c) = self.project.clip_mut(id) {
                        c.link = None;
                    }
                }
            }
            if ui.add_enabled(self.selection.len() > 1, egui::Button::new("Link Selected")).clicked() {
                let l = new_id();
                for id in self.selection.clone() {
                    if let Some(c) = self.project.clip_mut(id) {
                        c.link = Some(l);
                    }
                }
            }
            ui.separator();
            self.menu_item(ui, Action::AddTitle, true);
            if ui.add_enabled(has, egui::Button::new("Remove All Effects")).clicked() {
                for id in self.selection.clone() {
                    if let Some(c) = self.project.clip_mut(id) {
                        c.effects.clear();
                        c.audio_fx.clear();
                    }
                }
            }
            if ui.add_enabled(has, egui::Button::new("Reset Motion")).clicked() {
                for id in self.selection.clone() {
                    if let Some(c) = self.project.clip_mut(id) {
                        c.transform = Transform::default();
                        c.crop = Crop::default();
                    }
                }
            }
        });
        ui.menu_button("Timeline", |ui| {
            self.menu_item(ui, Action::AddVideoTrack, true);
            self.menu_item(ui, Action::AddAudioTrack, true);
            ui.separator();
            for a in [Action::AddMarker, Action::SetIn, Action::SetOut, Action::ClearInOut] {
                self.menu_item(ui, a, true);
            }
            if ui.button("Insert 1s Gap at Playhead").clicked() {
                self.project.insert_space(self.playhead, 1.0);
            }
            ui.separator();
            if tcache::is_running(self) {
                if ui.button("✖ Stop caching the timeline").clicked() {
                    tcache::cancel(self);
                    ui.close();
                }
            } else {
                self.menu_item(ui, Action::CacheTimeline, true);
            }
            if ui.button("🗑 Delete timeline cache").on_hover_text("Delete the cache folder next to the project, so the next run renders every frame again").clicked() {
                tcache::delete(self);
                ui.close();
            }
            ui.separator();
            ui.checkbox(&mut self.tl.snapping, format!("Snapping  ({})", self.keymap.hint(Action::ToggleSnap)));
            ui.checkbox(&mut self.tl.ripple, format!("Ripple Editing  ({})", self.keymap.hint(Action::ToggleRipple)));
            ui.checkbox(&mut self.loop_playback, "Loop Playback (In/Out)");
            ui.checkbox(&mut self.config.edit.auto_select_at_playhead, "Auto-select clip at playhead");
            ui.separator();
            for a in [Action::ZoomIn, Action::ZoomOut, Action::ZoomFit] {
                self.menu_item(ui, a, true);
            }
        });
        ui.menu_button("Tools", |ui| self.tools_menu(ui));
        ui.menu_button("Window", |ui| windows::window_menu(self, ui));
        ui.menu_button("View", |ui| {
            ui.checkbox(&mut self.config.ui.show_status_bar, "Status Bar");
            if ui.checkbox(&mut self.config.ui.show_fps, format!("Playback FPS Meter  ({})", self.keymap.hint(Action::ToggleFpsMeter))).changed() {
                self.config.save();
            }
            ui.checkbox(&mut self.safe_areas, "Title / Action Safe Guides");
            ui.menu_button("Workspace layout", |ui| {
                for (i, name) in dock::LAYOUTS.iter().enumerate() {
                    if ui.button(*name).clicked() {
                        self.pending_layout = Some(i);
                        ui.close();
                    }
                }
            });
            ui.menu_button("Theme", |ui| {
                for t in crate::config::ThemeKind::ALL {
                    ui.selectable_value(&mut self.config.ui.theme, t, t.label());
                }
            });
            ui.menu_button("Preview Quality", |ui| {
                for q in PreviewQuality::ALL {
                    ui.selectable_value(&mut self.preview_quality, q, q.label());
                }
            });
            self.menu_item(ui, Action::Fullscreen, true);
            ui.separator();
            if ui.button("Interface Preferences…").clicked() {
                self.prefs.open = true;
                self.prefs.tab = prefs::Tab::Interface;
                ui.close();
            }
        });
        ui.menu_button("Help", |ui| {
            if ui.button(format!("🔍 Find a command or tool…  {}", self.keymap.hint(Action::CommandPalette))).clicked() {
                self.palette.show_palette();
                ui.close();
            }
            if ui.button(format!("About {}", crate::about::about().name)).clicked() {
                self.dialogs.about = true;
            }
        });
    }

    /// One line telling the user what they can do right now.
    fn context_hint(&self) -> String {
        let f1 = self.keymap.hint(Action::CommandPalette);
        if let Some(lp) = &self.lib_preview {
            return format!("Previewing “{}” — press Add / Apply, double-click its tile or drag it to the timeline · Esc returns to the program", lp.name);
        }
        if self.tracker.open {
            return "Motion Tracker: drag the yellow box in the Monitor onto a detailed spot, then Track forward".into();
        }
        if self.project.clips.is_empty() {
            return format!("Start here: import media (Ctrl+I) or drop files on the window, then drag them to the timeline · {f1} finds any tool");
        }
        match self.selection.len() {
            0 => format!("Click a library item to preview it, double-click or drag to use it · click a clip to edit it · {f1} finds any tool"),
            1 => format!(
                "Clip selected: drag to move, drag its edges to trim · {} split · {} delete · right-click for more · Properties shows its settings",
                self.keymap.hint(Action::Split),
                self.keymap.hint(Action::Delete)
            ),
            n => format!("{n} clips selected: drag to move them together · {} deletes · Ctrl+C copies", self.keymap.hint(Action::Delete)),
        }
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("status").frame(egui::Frame::new().fill(theme::bg0()).inner_margin(egui::Margin::symmetric(10, 3))).show(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some((msg, at, err)) = &self.status
                    && at.elapsed().as_secs_f64() < 6.0 {
                        let w = (ui.available_width() - 520.0).max(120.0);
                        ui.scope(|ui| {
                            ui.set_max_width(w);
                            ui.add(egui::Label::new(RichText::new(msg).color(if *err { Color32::from_rgb(255, 110, 110) } else { Color32::from_gray(200) })).truncate())
                                .on_hover_text(msg.as_str());
                        });
                    }
                if self.status.as_ref().map(|s| s.1.elapsed().as_secs_f64() >= 6.0).unwrap_or(true) && self.mode == Mode::Edit {
                    let w = (ui.available_width() - 520.0).max(120.0);
                    let hint = self.context_hint();
                    ui.scope(|ui| {
                        ui.set_max_width(w);
                        ui.add(egui::Label::new(RichText::new(format!("💡 {hint}")).color(theme::text_dim())).truncate());
                    });
                }
                if self.pending_imports > 0 {
                    ui.spinner();
                    ui.label(format!("Importing {}…", self.pending_imports));
                }
                let loading = self.store.map.read().values().filter(|d| d.audio_loading || d.thumbs_loading).count();
                if loading > 0 {
                    ui.spinner();
                    ui.label(format!("Analysing {loading} media…"));
                }
                tcache::status(self, ui);
                if !self.playing
                    && let Some(sum) = &self.meter.summary
                {
                    let short: String = sum.split(", 1 %").next().unwrap_or(sum).to_string();
                    ui.label(RichText::new(format!("Last playback: {short}")).color(theme::text_dim()).small())
                        .on_hover_text(format!("{sum}\n\nEvery playback is written to {}", crate::fps::log_path().display()));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let s = &self.project.settings;
                    ui.label(
                        RichText::new(format!(
                            "{}×{}  •  {:.3} fps  •  {} Hz  •  render {:.0} ms{}  •  🔊 {}",
                            s.width,
                            s.height,
                            s.fps(),
                            s.sample_rate,
                            self.render_ms,
                            if self.render_on_gpu { " (GPU)" } else { "" },
                            match (self.audio.has_device(), self.playing && self.audio.shared.lock().played_cached) {
                                (false, _) => "off",
                                (true, true) => "on (cached)",
                                (true, false) => "on",
                            }
                        ))
                        .color(theme::text_dim())
                        .small(),
                    );
                });
            });
        });
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        if self.dialogs.settings {
            let mut open = true;
            egui::Window::new("Project Settings").open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
                let s = &mut self.project.settings;
                egui::Grid::new("ps").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                    ui.label("Name");
                    ui.text_edit_singleline(&mut self.project.name);
                    ui.end_row();
                    ui.label("Preset");
                    egui::ComboBox::from_id_salt("preset").selected_text("Choose a preset…").width(260.0).height(420.0).show_ui(ui, |ui| {
                        for p in PRESETS {
                            if ui.selectable_label(false, p.name).clicked() {
                                s.width = p.w;
                                s.height = p.h;
                                s.fps_num = p.fps.0;
                                s.fps_den = p.fps.1;
                            }
                        }
                    });
                    ui.end_row();
                    ui.label("Resolution");
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut s.width).range(16..=8192).suffix(" px"));
                        ui.label("×");
                        ui.add(egui::DragValue::new(&mut s.height).range(16..=8192).suffix(" px"));
                    });
                    ui.end_row();
                    ui.label("Frame rate");
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut s.fps_num).range(1..=240000));
                        ui.label("/");
                        ui.add(egui::DragValue::new(&mut s.fps_den).range(1..=1001));
                        ui.label(format!("= {:.3} fps", s.fps()));
                    });
                    ui.end_row();
                    ui.label("Audio sample rate");
                    egui::ComboBox::from_id_salt("sr").selected_text(format!("{} Hz", s.sample_rate)).show_ui(ui, |ui| {
                        for r in [44100u32, 48000, 96000] {
                            ui.selectable_value(&mut s.sample_rate, r, format!("{r} Hz"));
                        }
                    });
                    ui.end_row();
                    ui.label("Background");
                    ui.color_edit_button_rgba_unmultiplied(&mut s.background);
                    ui.end_row();
                    ui.label("Master volume");
                    ui.add(egui::Slider::new(&mut self.project.master_volume_db, -40.0..=12.0).suffix(" dB"));
                    ui.end_row();
                });
                s.width &= !1;
                s.height &= !1;
                ui.label(RichText::new("Changing the sample rate re-analyses audio on next open.").small().color(theme::text_dim()));
            });
            self.dialogs.settings = open;
        }
        if self.dialogs.speed {
            let mut open = true;
            let mut apply = false;
            egui::Window::new("Speed / Duration").open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
                ui.add(egui::Slider::new(&mut self.dialogs.speed_value, 5.0..=1600.0).logarithmic(true).suffix(" %"));
                ui.horizontal(|ui| {
                    for v in [25.0, 50.0, 100.0, 200.0, 400.0] {
                        if ui.button(format!("{v}%")).clicked() {
                            self.dialogs.speed_value = v;
                        }
                    }
                });
                if ui.button("Apply").clicked() {
                    apply = true;
                }
            });
            if apply {
                let ids = self.selection.clone();
                self.set_speed(&ids, self.dialogs.speed_value / 100.0);
                open = false;
            }
            self.dialogs.speed = open;
        }
        if self.dialogs.about {
            let mut open = true;
            let a = crate::about::about();
            let _ = self.brand_logo(ctx);
            egui::Window::new(format!("About {}", a.name)).open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    if let Some(logo) = &self.logo_tex {
                        ui.add(egui::Image::new((logo.id(), egui::vec2(300.0, 300.0 / logo.aspect_ratio()))));
                    } else {
                        ui.heading(RichText::new(&a.name).size(24.0).strong());
                    }
                    let mut ver = format!("Version {}", a.version);
                    if !a.edition.is_empty() {
                        ver = format!("{} — {ver}", a.edition);
                    }
                    ui.label(RichText::new(ver).color(theme::accent()));
                    if !a.description.is_empty() {
                        ui.add_space(4.0);
                        ui.label(&a.description);
                    }
                });
                ui.add_space(8.0);
                egui::Grid::new("about").num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
                    for (k, v) in &a.fields {
                        ui.label(RichText::new(k).color(theme::text_dim()));
                        if v.starts_with("http://") || v.starts_with("https://") {
                            ui.hyperlink(v);
                        } else {
                            ui.add(egui::Label::new(v.as_str()).wrap());
                        }
                        ui.end_row();
                    }
                    ui.label(RichText::new("Audio device").color(theme::text_dim()));
                    ui.label(&self.audio.device_name);
                    ui.end_row();
                });
            });
            self.dialogs.about = open;
        }
        if self.dialogs.confirm_new {
            egui::Modal::new(egui::Id::unique("confirm_new")).show(ctx, |ui| {
                ui.heading("Discard unsaved changes?");
                ui.label("The current project has unsaved changes.");
                ui.horizontal(|ui| {
                    if ui.button("Save first").clicked() {
                        self.save(false);
                        if !self.dirty() {
                            self.show_new_project();
                        }
                        self.dialogs.confirm_new = false;
                    }
                    if ui.button("Discard").clicked() {
                        self.saved = self.project.clone();
                        self.show_new_project();
                        self.dialogs.confirm_new = false;
                    }
                    if ui.button("Cancel").clicked() {
                        self.dialogs.confirm_new = false;
                    }
                });
            });
        }
        if self.dialogs.confirm_quit {
            egui::Modal::new(egui::Id::unique("confirm_quit")).show(ctx, |ui| {
                ui.heading("Quit without saving?");
                ui.label("The current project has unsaved changes.");
                ui.horizontal(|ui| {
                    if ui.button("Save and quit").clicked() {
                        self.save(false);
                        if !self.dirty() {
                            self.allow_close = true;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        self.dialogs.confirm_quit = false;
                    }
                    if ui.button("Quit without saving").clicked() {
                        self.allow_close = true;
                        self.dialogs.confirm_quit = false;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    if ui.button("Cancel").clicked() {
                        self.dialogs.confirm_quit = false;
                    }
                });
            });
        }
    }
}

fn hash3(a: u64, b: u64, c: u64) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    (a, b, c).hash(&mut h);
    h.finish()
}

fn premul_rgba8(img: &Img) -> Vec<u8> {
    use rayon::prelude::*;
    let mut out = vec![0u8; img.w * img.h * 4];
    out.par_chunks_mut(4).zip(img.px.par_iter()).for_each(|(o, p)| {
        o[0] = crate::img::to8(p[0]);
        o[1] = crate::img::to8(p[1]);
        o[2] = crate::img::to8(p[2]);
        o[3] = crate::img::to8(p[3]);
    });
    out
}

impl eframe::App for App {
    fn on_exit(&mut self) {
        self.preview.shutdown();
        if let Some(job) = &self.tcache.job {
            job.stop_and_wait();
        }
        dock::save(&self.dock);
        self.config.keymap = self.keymap.to_config();
        self.config.save();
    }

    /// Debug aid: `MOTIONSMITH_SHOT_CLICKS="x,y@frame;r:x,y@frame"` injects real (right with `r:`)
    /// mouse clicks (logical points) so screenshots can test click handling.
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        let Some((_, n, _)) = self.shot.as_ref() else { return };
        // scripted runs ignore the real keyboard and mouse
        raw.events.retain(|e| {
            !matches!(
                e,
                egui::Event::Key { .. } | egui::Event::Text(_) | egui::Event::PointerMoved(_) | egui::Event::PointerButton { .. } | egui::Event::MouseWheel { .. } | egui::Event::PointerGone
            )
        });
        let Ok(spec) = std::env::var("MOTIONSMITH_SHOT_CLICKS") else { return };
        for item in spec.split(';') {
            let Some((xy, f)) = item.rsplit_once('@') else { continue };
            // typing: "type:text@frame"
            if let Some(text) = xy.strip_prefix("type:") {
                if f.trim().parse::<u32>().ok() == Some(*n) {
                    raw.events.push(egui::Event::Text(text.to_string()));
                }
                continue;
            }
            // key press: "key:Alt+ArrowRight@frame" (the keymap's key names)
            if let Some(name) = xy.strip_prefix("key:") {
                if f.trim().parse::<u32>().ok() == Some(*n)
                    && let Some(b) = keymap::Binding::parse(name)
                {
                    let modifiers = egui::Modifiers { alt: b.alt, ctrl: b.ctrl, shift: b.shift, command: b.ctrl, mac_cmd: false };
                    for pressed in [true, false] {
                        raw.events.push(egui::Event::Key { key: b.key, physical_key: None, pressed, repeat: false, modifiers });
                    }
                }
                continue;
            }
            // drag: "x,y>x2,y2@frame" presses, moves over 10 frames, releases
            if let Some((from, to)) = xy.split_once('>') {
                let parse = |v: &str| v.split_once(',').and_then(|(x, y)| Some(egui::pos2(x.trim().parse().ok()?, y.trim().parse().ok()?)));
                let (Some(a), Some(b), Ok(f)) = (parse(from), parse(to), f.trim().parse::<u32>()) else { continue };
                let btn = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
                if *n + 1 == f {
                    raw.events.push(egui::Event::PointerMoved(a));
                } else if *n == f {
                    raw.events.push(btn(a, true));
                } else if *n > f && *n <= f + 10 {
                    raw.events.push(egui::Event::PointerMoved(a + (b - a) * ((*n - f) as f32 / 10.0)));
                } else if *n == f + 12 {
                    raw.events.push(btn(b, false));
                }
                continue;
            }
            // right click: "r:x,y@frame"
            let (xy, which) = match xy.strip_prefix("r:") {
                Some(rest) => (rest, egui::PointerButton::Secondary),
                None => (xy, egui::PointerButton::Primary),
            };
            let Some((x, y)) = xy.split_once(',') else { continue };
            let (Ok(x), Ok(y), Ok(f)) = (x.trim().parse::<f32>(), y.trim().parse::<f32>(), f.trim().parse::<u32>()) else { continue };
            let pos = egui::pos2(x, y);
            let button = |pressed| egui::Event::PointerButton { pos, button: which, pressed, modifiers: Default::default() };
            if *n + 1 == f {
                raw.events.push(egui::Event::PointerMoved(pos));
            } else if *n == f {
                raw.events.push(button(true));
            } else if *n == f + 1 {
                raw.events.push(button(false));
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        // close confirmation
        if ctx.input(|i| i.viewport().close_requested()) && self.dirty() && !self.allow_close && self.mode != Mode::Launcher {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.dialogs.confirm_quit = true;
        }

        // interface preferences changed › re-apply theme / scale and persist
        if self.ui_applied.as_ref() != Some(&self.config.ui) {
            theme::apply(&ctx, &self.config.ui);
            self.ui_applied = Some(self.config.ui.clone());
            self.config.save();
        }
        if let Some(t) = self.pending_clip_text.take() {
            ctx.copy_text(t);
        }

        self.poll_imports(&ctx);
        stock::poll(self, &ctx);
        subtitles::poll(self);
        faces::poll(self);
        cutout::poll(self);
        tcache::poll(self);
        match self.proxies.tick(&self.project, &self.config.proxy) {
            Some(Ok(m)) => self.notify(m),
            Some(Err(e)) => self.notify_err(e),
            None => {}
        }
        crate::hwaccel::set_decode(self.config.hw.decode);
        crate::cpu::set_limit(self.config.hw.cpu_limit);
        crate::hwaccel::set_ai_device(self.config.hw.ai_device);
        self.proxies.device = self.config.hw.proxy_device;
        self.update_discord();
        if self.proxies.busy().is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        if self.lib_preview.is_none() {
            self.audio.stop_audition();
        }

        // dropped files from the OS
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        for p in dropped {
            if p.extension().map(|e| e == "msproj").unwrap_or(false) {
                self.open_path(&p, &ctx);
            } else {
                if self.mode == Mode::Launcher {
                    self.mode = Mode::Edit;
                }
                let place = self.tl.hover_drop;
                self.import(p, place);
            }
        }

        if self.playing {
            let pos = self.audio.position();
            let end = self.play_end();
            if pos >= end {
                if self.loop_playback && end > 0.0 {
                    let s = self.play_start();
                    self.playhead = s;
                    self.audio.play(s, self.play_speed);
                } else {
                    self.playhead = end;
                    self.stop();
                }
            } else {
                self.playhead = pos;
            }
            ctx.request_repaint();
        }

        self.shortcuts(&ctx);
        if self.mode == Mode::Edit {
            self.auto_select();
        }

        self.top_bar(ui);
        if self.config.ui.show_status_bar && self.mode != Mode::Launcher {
            self.status_bar(ui);
        }

        match self.mode {
            Mode::Launcher => {
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(theme::bg0()))
                    .show(ui, |ui| launcher::show(self, ui));
            }
            Mode::Edit => {
                if let Some(i) = self.pending_layout.take() {
                    self.dock = dock::layout(i);
                    self.dock_closed.clear();
                    for p in dock::Pane::ALL {
                        *p.popped(&mut self.config.ui) = false;
                    }
                }
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(theme::bg0()).inner_margin(egui::Margin::same(2)))
                    .show(ui, |ui| dock::show(self, ui));
                // persist the workspace every few seconds when it changed
                if ctx.input(|i| i.time) as u64 % 3 == 0 {
                    if let Ok(cur) = ron::ser::to_string(&self.dock) {
                        if cur != self.dock_saved {
                            dock::save(&self.dock);
                            self.dock_saved = cur;
                        }
                    }
                }
            }
            Mode::Produce => {
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(theme::bg1()).inner_margin(egui::Margin::same(16)))
                    .show(ui, |ui| produce::show(self, ui));
            }
        }

        // audio scrubbing: hear a short grain whenever the playhead is moved by hand
        if !self.playing && (self.playhead - self.last_scrub).abs() > 1e-6 {
            if self.config.audio.scrub_audio && self.mode == Mode::Edit {
                self.audio.scrub(self.playhead, self.config.audio.scrub_grain_ms);
            }
        }
        self.last_scrub = self.playhead;

        self.dialogs(&ctx);
        prefs::show(self, &ctx);
        designers::transition_creator(self, &ctx);
        windows::keyframe_editor(self, &ctx);
        windows::lut_creator(self, &ctx);
        windows::particle_creator(self, &ctx);
        motion_designer::motion_designer(self, &ctx);
        effects_creator::effects_creator(self, &ctx);
        tracker::tracker_window(self, &ctx);
        recorder::recorder_window(self, &ctx);
        comic_layout::window(self, &ctx);
        plugins::window(self, &ctx);
        palette::show(self, &ctx);
        windows::undocked_panels(self, &ctx);
        timeline::popups(self, &ctx);
        self.debug_screenshot(&ctx);
        self.sync_project(&ctx);
        if self.mode != Mode::Launcher {
            self.request_preview(&ctx);
        }

        let title = if self.mode == Mode::Launcher {
            "Motionsmith".to_string()
        } else {
            format!("{}{} — Motionsmith", self.project.name, if self.dirty() { " *" } else { "" })
        };
        if title != self.title_set {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title_set = title;
        }
        if self.produce.job.as_ref().map(|j| !j.finished()).unwrap_or(false) {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        if self.pending_imports > 0 || self.status.as_ref().map(|s| s.1.elapsed().as_secs_f64() < 6.5).unwrap_or(false) {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
    }
}
