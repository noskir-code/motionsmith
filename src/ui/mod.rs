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
pub mod dock;
mod inspector;
pub mod keymap;
mod launcher;
mod library;
mod prefs;
mod preview;
mod produce;
pub mod theme;
mod timeline;
pub mod widgets;
mod windows;

use crate::audio::AudioEngine;
use crate::config::{AppConfig, RecentProject, Side};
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
}

pub struct RenderRes {
    pub img: Arc<Img>,
    pub ms: f64,
}

struct PreviewWorker {
    tx: Sender<RenderReq>,
    rx: Receiver<RenderRes>,
}

impl PreviewWorker {
    fn new(ctx: egui::Context) -> Self {
        let (tx, req_rx) = unbounded::<RenderReq>();
        let (res_tx, rx) = unbounded::<RenderRes>();
        std::thread::Builder::new()
            .name("preview-render".into())
            .spawn(move || {
                let mut r = Renderer::new();
                while let Ok(mut req) = req_rx.recv() {
                    // always render the most recent request
                    while let Ok(newer) = req_rx.try_recv() {
                        req = newer;
                    }
                    let t0 = Instant::now();
                    let img = r.render(&req.project, req.t, req.w, req.h);
                    let ms = t0.elapsed().as_secs_f64() * 1000.0;
                    if res_tx.send(RenderRes { img: Arc::new(img), ms }).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            })
            .expect("spawn preview thread");
        Self { tx, rx }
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
    pub last_frame: Option<Arc<Img>>,
    last_req: u64,
    pub render_ms: f64,

    pub playhead: f64,
    pub playing: bool,
    pub play_speed: f64,
    pub loop_playback: bool,
    pub selection: Vec<Id>,
    pub sel_transition: Option<(Id, bool)>,
    pub sel_marker: Option<Id>,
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
    pub fn new(cc: &eframe::CreationContext<'_>, open: Option<PathBuf>) -> Self {
        let config = AppConfig::load();
        theme::apply(&cc.egui_ctx, &config.ui);
        let project = Project::default();
        let (import_tx, import_rx) = unbounded();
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
            preview: PreviewWorker::new(cc.egui_ctx.clone()),
            preview_tex: None,
            last_frame: None,
            last_req: 0,
            render_ms: 0.0,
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
        app
    }

    /// Optional state for scripted screenshots (env vars).
    fn debug_setup(&mut self) {
        if let Some(t) = std::env::var("MOTIONSMITH_SHOT_T").ok().and_then(|v| v.parse::<f64>().ok()) {
            self.playhead = t;
        }
        if let Ok(kind) = std::env::var("MOTIONSMITH_SHOT_SELECT") {
            let id = self.project.clips.iter().find(|c| match kind.as_str() {
                "title" => matches!(c.source, ClipSource::Title(_)),
                "audio" => self.project.track(c.track).map(|t| t.kind == TrackKind::Audio).unwrap_or(false),
                "fx" => !c.effects.is_empty(),
                "mask" => !c.masks.is_empty(),
                "particles" => matches!(c.source, ClipSource::Particles(_)),
                "wheels" => c.effects.iter().any(|e| e.kind == EffectKind::ColorWheels),
                _ => matches!(c.source, ClipSource::Media(_)),
            }).map(|c| c.id);
            if let Some(id) = id {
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
        if let Ok(w) = std::env::var("MOTIONSMITH_SHOT_WINDOW") {
            match w.as_str() {
                "kf" => self.kf_editor.open = true,
                "lut" => {
                    self.lut.open = true;
                }
                "particles" => self.pcreator.open = true,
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
        self.audio.play(self.playhead, speed);
    }

    pub fn stop(&mut self) {
        if self.playing {
            self.playing = false;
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

    pub fn apply_custom_transition(&mut self, idx: usize, clip: Id, at_start: bool) {
        let Some((name, design)) = self.config.custom_transitions.get(idx).cloned() else { return };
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
            self.pending_clip_text = Some(format!("MotionSmith: {} clip(s)", self.clipboard.len()));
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
        if let Some(p) = rfd::FileDialog::new().add_filter("MotionSmith project", &["msproj"]).pick_file() {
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
                .add_filter("MotionSmith project", &["msproj"])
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
        let typing = ctx.egui_wants_keyboard_input();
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
            AddAudioTrack => {
                self.project.add_track(TrackKind::Audio);
            }
            Snapshot => self.snapshot(),
            Undo | Redo => {}
        }
    }

    // -------------------------------------------------------------- frame

    fn request_preview(&mut self, ctx: &egui::Context) {
        while let Ok(res) = self.preview.rx.try_recv() {
            let img = &res.img;
            let ci = egui::ColorImage::from_rgba_premultiplied([img.w, img.h], &premul_rgba8(img));
            match &mut self.preview_tex {
                Some(t) => t.set(ci, egui::TextureOptions::LINEAR),
                None => self.preview_tex = Some(ctx.load_texture("preview", ci, egui::TextureOptions::LINEAR)),
            }
            self.render_ms = res.ms;
            self.last_frame = Some(res.img);
        }
        let (w, h) = self.prev.render_size(&self.project.settings, self.preview_quality, self.playing);
        let frame = self.project.settings.frame_of(self.playhead + 1e-6);
        let key = hash3(self.version, frame as u64, (w * 100000 + h) as u64);
        if key != self.last_req {
            self.last_req = key;
            let t = self.project.settings.time_of(frame);
            let _ = self.preview.tx.send(RenderReq { project: self.project_arc.clone(), t, w, h });
        }
    }

    pub fn preview_texture(&self) -> Option<&TextureHandle> {
        self.preview_tex.as_ref()
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("menubar").frame(egui::Frame::new().fill(theme::bg0()).inner_margin(egui::Margin::symmetric(8, 4))).show(ui, |ui| {
            ui.horizontal(|ui| {
                let logo = self.brand_logo(ui.ctx());
                ui.add(egui::Image::new((logo.id(), egui::vec2(18.0 * logo.aspect_ratio(), 18.0))));
                ui.add_space(8.0);
                egui::MenuBar::new().ui(ui, |ui| self.menus(ui));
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
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("⚙").on_hover_text(format!("Preferences ({})", self.keymap.hint(Action::Preferences))).clicked() {
                        self.prefs.open = true;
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
            if ui.button(format!("About {}", crate::about::about().name)).clicked() {
                self.dialogs.about = true;
            }
        });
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
                if self.pending_imports > 0 {
                    ui.spinner();
                    ui.label(format!("Importing {}…", self.pending_imports));
                }
                let loading = self.store.map.read().values().filter(|d| d.audio_loading || d.thumbs_loading).count();
                if loading > 0 {
                    ui.spinner();
                    ui.label(format!("Analysing {loading} media…"));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let s = &self.project.settings;
                    ui.label(
                        RichText::new(format!(
                            "{}×{}  •  {:.3} fps  •  {} Hz  •  render {:.0} ms  •  🔊 {}",
                            s.width,
                            s.height,
                            s.fps(),
                            s.sample_rate,
                            self.render_ms,
                            if self.audio.has_device() { "on" } else { "off" }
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
        dock::save(&self.dock);
        self.config.keymap = self.keymap.to_config();
        self.config.save();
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
        windows::undocked_panels(self, &ctx);
        timeline::popups(self, &ctx);
        self.debug_screenshot(&ctx);
        self.sync_project(&ctx);
        if self.mode != Mode::Launcher {
            self.request_preview(&ctx);
        }

        let title = if self.mode == Mode::Launcher {
            "MotionSmith".to_string()
        } else {
            format!("{}{} — MotionSmith", self.project.name, if self.dirty() { " *" } else { "" })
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
