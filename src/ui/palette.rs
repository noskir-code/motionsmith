//! Command palette (F1 / Ctrl+P): type to find any command, tool, panel,
//! effect, transition, title, motion graphic or particle preset, and the
//! current project's resolution and frame rate.

use super::keymap::Action;
use super::library::Payload;
use super::{App, Room, theme};
use eframe::egui::{self, Key, RichText};

#[derive(Default)]
pub struct Palette {
    pub open: bool,
    query: String,
    sel: usize,
    focus: bool,
    /// When a click outside last closed it (so the button that was
    /// clicked doesn't open it again).
    closed_at: f64,
}

#[derive(Clone)]
enum Cmd {
    Action(Action),
    Tool(&'static str),
    Room(Room),
    Item(Payload),
    /// Change the current project: resolution and / or frame rate.
    Project { size: Option<(u32, u32)>, fps: Option<(u32, u32)> },
}

struct Entry {
    label: String,
    kind: &'static str,
    hint: String,
    cmd: Cmd,
}

impl Palette {
    pub fn show_palette(&mut self) {
        self.open = true;
        self.query.clear();
        self.sel = 0;
        self.focus = true;
    }

    /// The "Find a tool" buttons: open it, or close it when it is open.
    pub fn toggle(&mut self, now: f64) {
        if self.open {
            self.open = false;
        } else if now - self.closed_at > 0.3 {
            self.show_palette();
        }
    }

    pub fn set_query(&mut self, q: &str) {
        self.query = q.to_string();
    }
}

/// Frame rates offered for the project (numerator, denominator, label).
const RATES: [(u32, u32, &str); 10] = [
    (24000, 1001, "23.976"),
    (24, 1, "24"),
    (25, 1, "25"),
    (30000, 1001, "29.97"),
    (30, 1, "30"),
    (48, 1, "48"),
    (50, 1, "50"),
    (60000, 1001, "59.94"),
    (60, 1, "60"),
    (120, 1, "120"),
];

/// Resolutions offered for the project.
const SIZES: [(u32, u32, &str); 13] = [
    (1280, 720, "720p HD"),
    (1920, 1080, "1080p Full HD"),
    (2560, 1440, "1440p QHD"),
    (3840, 2160, "4K UHD"),
    (2048, 1080, "2K DCI"),
    (4096, 2160, "4K DCI"),
    (2560, 1080, "Cinema 21:9"),
    (1080, 1920, "Vertical 9:16 (Shorts, Reels, TikTok)"),
    (720, 1280, "Vertical 720p"),
    (1080, 1080, "Square 1:1"),
    (1080, 1350, "Portrait 4:5"),
    (854, 480, "480p SD"),
    (640, 360, "360p"),
];

fn project_entries(app: &App, v: &mut Vec<Entry>) {
    let s = &app.project.settings;
    let now = format!("now {}×{} · {} fps", s.width, s.height, fps_text(s.fps_num, s.fps_den));
    v.push(Entry { label: "Project Settings…".into(), kind: "Project", hint: now.clone(), cmd: Cmd::Action(Action::ProjectSettings) });
    for (w, h, name) in SIZES {
        let cur = (s.width, s.height) == (w, h);
        v.push(Entry {
            label: format!("Resolution {w}×{h} — {name}"),
            kind: "Project",
            hint: if cur { "✓ current".into() } else { format!("keeps {} fps", fps_text(s.fps_num, s.fps_den)) },
            cmd: Cmd::Project { size: Some((w, h)), fps: None },
        });
    }
    for (n, d, name) in RATES {
        let cur = (s.fps_num, s.fps_den) == (n, d) || (s.fps_den > 0 && (n as u64 * s.fps_den as u64 == s.fps_num as u64 * d as u64));
        v.push(Entry {
            label: format!("Frame rate {name} fps"),
            kind: "Project",
            hint: if cur { "✓ current".into() } else { format!("keeps {}×{}", s.width, s.height) },
            cmd: Cmd::Project { size: None, fps: Some((n, d)) },
        });
    }
    for p in crate::model::PRESETS {
        let cur = (s.width, s.height, s.fps_num, s.fps_den) == (p.w, p.h, p.fps.0, p.fps.1);
        v.push(Entry {
            label: format!("Project preset {}", p.name),
            kind: "Project",
            hint: if cur { "✓ current".into() } else { format!("{}×{} · {} fps", p.w, p.h, fps_text(p.fps.0, p.fps.1)) },
            cmd: Cmd::Project { size: Some((p.w, p.h)), fps: Some(p.fps) },
        });
    }
}

fn fps_text(n: u32, d: u32) -> String {
    let f = n as f64 / d.max(1) as f64;
    if (f - f.round()).abs() < 1e-6 { format!("{}", f.round()) } else { format!("{f:.3}").trim_end_matches('0').to_string() }
}

/// Apply a project change from the palette (undoable like any edit).
fn apply_project(app: &mut App, size: Option<(u32, u32)>, fps: Option<(u32, u32)>) {
    let s = &mut app.project.settings;
    if let Some((w, h)) = size {
        s.width = w & !1;
        s.height = h & !1;
    }
    if let Some((n, d)) = fps {
        s.fps_num = n;
        s.fps_den = d;
    }
    let msg = format!("Project is now {}×{} at {} fps (Ctrl+Z to undo)", s.width, s.height, fps_text(s.fps_num, s.fps_den));
    app.notify(msg);
}

fn entries(app: &App) -> Vec<Entry> {
    let mut v = Vec::new();
    for (id, name, hint) in [
        ("motion", "Motion Designer", "animated shapes & text"),
        ("stinger", "Stinger Creator", "transition behind a full-frame graphic"),
        ("transition", "Transition Creator", "design your own transition"),
        ("effects", "Effects Creator", "effect stacks and node graphs"),
        ("graph", "Node Graph Editor", "node-based effects & motion design"),
        ("plugins", "OpenFX Plugins", "Resolve-format plugins: folders & scan"),
        ("scopes", "Video Scopes", "waveform, parade, vectorscope, histogram"),
        ("subtitles", "Subtitles / Captions", "speech to text, SRT / VTT, languages, burn-in"),
        ("tracker", "Motion Tracker", "track, attach, stabilize"),
        ("record", "Record audio", "voice-over from a microphone"),
        ("comic", "Comic Page Layout", "comic panels from the selected clips"),
        ("lut", "LUT Creator", "grade and export .cube"),
        ("particles", "Particle Creator", "fire, snow, confetti…"),
        ("keyframes", "Keyframe Editor", "lanes and value graph"),
        ("masks", "Mask Creator", "masks on the selected clip"),
    ] {
        v.push(Entry { label: name.into(), kind: "Tool", hint: hint.into(), cmd: Cmd::Tool(id) });
    }
    for (room, name) in [
        (Room::Media, "Media room"),
        (Room::Effects, "Effects room"),
        (Room::Transitions, "Transitions room"),
        (Room::Titles, "Titles room"),
        (Room::Generators, "Color boards room"),
        (Room::Particles, "Particles room"),
        (Room::Motion, "Motion graphics room"),
        (Room::Animate, "Animations room"),
        (Room::Stock, "Stock media (Pexels, Pixabay, public domain)"),
        (Room::Create, "Create room"),
        (Room::Mixer, "Audio mixer"),
    ] {
        v.push(Entry { label: name.into(), kind: "Go to", hint: String::new(), cmd: Cmd::Room(room) });
    }
    project_entries(app, &mut v);
    for a in Action::ALL {
        // (project settings are listed with the project's entries)
        if a == Action::CommandPalette || a == Action::ProjectSettings {
            continue;
        }
        v.push(Entry { label: a.label().into(), kind: "Command", hint: app.keymap.hint(a), cmd: Cmd::Action(a) });
    }
    for k in crate::effects::EffectKind::ALL {
        v.push(Entry { label: k.label().into(), kind: "Effect", hint: "preview · Enter applies".into(), cmd: Cmd::Item(Payload::Effect(k)) });
    }
    for k in crate::transitions::TransitionKind::ALL {
        v.push(Entry { label: k.label().into(), kind: "Transition", hint: "preview".into(), cmd: Cmd::Item(Payload::Transition(k)) });
    }
    for (i, (n, _, _)) in super::library::title_presets().iter().enumerate() {
        v.push(Entry { label: n.to_string(), kind: "Title", hint: "preview".into(), cmd: Cmd::Item(Payload::Title(i)) });
    }
    for i in 0..super::motion_designer::motion_preset_count(&app.config.motion_templates) {
        if let Some((n, _)) = super::motion_designer::motion_preset(i, &app.config.motion_templates)
            && !(i < crate::motion::presets().len() && n.starts_with("Stinger"))
        {
            v.push(Entry { label: n, kind: "Motion", hint: "preview".into(), cmd: Cmd::Item(Payload::Motion(i)) });
        }
    }
    for i in 0..(crate::particles::presets().len() + app.config.particle_presets.len()) {
        if let Some((n, _)) = super::designers::particle_preset(i, &app.config.particle_presets) {
            v.push(Entry { label: n, kind: "Particles", hint: "preview".into(), cmd: Cmd::Item(Payload::Particles(i)) });
        }
    }
    for (i, (n, _, _)) in crate::effects_pro::looks().iter().enumerate() {
        v.push(Entry { label: n.to_string(), kind: "Look", hint: "preview · Enter applies".into(), cmd: Cmd::Item(Payload::Look(i)) });
    }
    for (i, p) in crate::ofx::plugins().iter().enumerate() {
        v.push(Entry { label: p.label.clone(), kind: "OFX Plugin", hint: "preview · Enter applies".into(), cmd: Cmd::Item(Payload::Ofx(i)) });
    }
    for (i, p) in crate::animations::PRESETS.iter().enumerate() {
        v.push(Entry { label: p.name.to_string(), kind: "Animation", hint: "preview · Enter applies".into(), cmd: Cmd::Item(Payload::Animation(i)) });
    }
    for (i, (n, _)) in app.config.effect_presets.iter().enumerate() {
        v.push(Entry { label: n.clone(), kind: "My Effect", hint: "preview".into(), cmd: Cmd::Item(Payload::EffectPreset(i)) });
    }
    for (i, (n, _)) in crate::transitions::stinger_presets().iter().enumerate() {
        v.push(Entry { label: n.clone(), kind: "Transition", hint: "preview".into(), cmd: Cmd::Item(Payload::CustomTransition(super::library::STINGER_BASE + i)) });
    }
    for (i, (n, _)) in app.config.custom_transitions.iter().enumerate() {
        v.push(Entry { label: n.clone(), kind: "My Transition", hint: "preview".into(), cmd: Cmd::Item(Payload::CustomTransition(i)) });
    }
    v
}

/// Simple fuzzy score: all query words must appear; earlier / word-start matches rank higher.
fn score(label: &str, kind: &str, q: &str) -> Option<i32> {
    if q.is_empty() {
        return Some(0);
    }
    let l = label.to_lowercase();
    let k = kind.to_lowercase();
    let mut s = 0;
    for w in q.to_lowercase().split_whitespace() {
        if let Some(i) = l.find(w) {
            s += 100 - i.min(60) as i32;
            if i == 0 || l.as_bytes().get(i - 1) == Some(&b' ') {
                s += 40;
            }
        } else if k.contains(w) {
            s += 10;
        } else {
            return None;
        }
    }
    Some(s)
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    if !app.palette.open {
        return;
    }
    let all = entries(app);
    let q = app.palette.query.clone();
    let mut hits: Vec<(i32, usize)> = all.iter().enumerate().filter_map(|(i, e)| score(&e.label, e.kind, &q).map(|s| (s, i))).collect();
    // tools and commands first when the query is empty
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    hits.truncate(60);
    let n = hits.len();
    let (up, down, enter, esc) = ctx.input(|i| (i.key_pressed(Key::ArrowUp), i.key_pressed(Key::ArrowDown), i.key_pressed(Key::Enter), i.key_pressed(Key::Escape)));
    let p = &mut app.palette;
    if down && n > 0 {
        p.sel = (p.sel + 1) % n;
    }
    if up && n > 0 {
        p.sel = (p.sel + n - 1) % n;
    }
    p.sel = p.sel.min(n.saturating_sub(1));
    let mut run: Option<Cmd> = None;
    let mut close = esc;
    let screen = ctx.content_rect();
    let area = egui::Area::new(egui::Id::unique("command-palette"))
        .order(egui::Order::Foreground)
        .fixed_pos(egui::pos2(screen.center().x - 280.0, screen.min.y + 70.0))
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).fill(theme::bg1()).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                ui.set_width(560.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("🔍 Find a tool").strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(egui::Button::new("✕").frame(false)).on_hover_text("Close (Esc)").clicked() {
                            close = true;
                        }
                    });
                });
                let r = ui.add(egui::TextEdit::singleline(&mut p.query).hint_text("Type a command, tool, effect, transition, title…").desired_width(f32::INFINITY));
                if p.focus {
                    r.request_focus();
                    p.focus = false;
                }
                if r.changed() {
                    p.sel = 0;
                }
                ui.add_space(4.0);
                egui::ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
                    for (row, (_, i)) in hits.iter().enumerate() {
                        let e = &all[*i];
                        let selected = row == p.sel;
                        let resp = ui
                            .horizontal(|ui| {
                                let rt = RichText::new(&e.label).strong();
                                let r = ui.selectable_label(selected, rt);
                                ui.label(RichText::new(e.kind).small().color(theme::accent()));
                                if !e.hint.is_empty() {
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.label(RichText::new(&e.hint).small().color(theme::text_dim()));
                                    });
                                }
                                r
                            })
                            .inner;
                        if selected && (up || down) {
                            resp.scroll_to_me(None);
                        }
                        if resp.clicked() {
                            run = Some(e.cmd.clone());
                        }
                    }
                    if n == 0 {
                        ui.label(RichText::new("Nothing matches").color(theme::text_dim()));
                    }
                });
                ui.label(RichText::new("⬆⬇ choose · Enter run · Esc, ✕ or a click outside closes · try “resolution” or “fps”").small().color(theme::text_dim()));
            });
        });
    // a click anywhere else closes it
    let outside = ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !area.response.rect.contains(p)));
    if outside {
        close = true;
        app.palette.closed_at = ctx.input(|i| i.time);
    }
    if enter {
        if let Some((_, i)) = hits.get(app.palette.sel) {
            run = Some(all[*i].cmd.clone());
        }
    }
    if let Some(cmd) = run {
        close = true;
        match cmd {
            Cmd::Action(a) => app.run_action(a, ctx),
            Cmd::Room(r) => {
                app.room = r;
                super::dock::set_visible(app, super::dock::Pane::Library, true);
            }
            Cmd::Tool(t) => open_tool(app, t),
            Cmd::Project { size, fps } => apply_project(app, size, fps),
            Cmd::Item(p) => {
                super::lib_preview::start(app, p);
                super::dock::set_visible(app, super::dock::Pane::Monitor, true);
            }
        }
    }
    if close {
        app.palette.open = false;
    }
}

pub fn open_tool(app: &mut App, t: &str) {
    match t {
        "motion" => app.mdesigner.open = true,
        "stinger" => app.tcreator.open_stinger(),
        "transition" => {
            app.tcreator.open = true;
            app.tcreator.editing = None;
        }
        "effects" => app.fxcreator.open = true,
        "graph" => {
            app.fxcreator.open = true;
            app.fxcreator.graph_mode = true;
        }
        "tracker" => app.tracker.open = true,
        "record" => app.recorder.open = true,
        "comic" => app.comic.open = true,
        "plugins" => app.plugins.open = true,
        "scopes" => super::dock::set_visible(app, super::dock::Pane::Scopes, true),
        "subtitles" => super::dock::set_visible(app, super::dock::Pane::Subtitles, true),
        "lut" => app.lut.open = true,
        "particles" => app.pcreator.open = true,
        "keyframes" => app.kf_editor.open = true,
        "masks" => {
            if app.selection.is_empty() {
                app.notify_err("Select a video clip first");
            } else {
                super::dock::set_visible(app, super::dock::Pane::Properties, true);
                app.insp.tab = super::inspector::Tab::Masks;
            }
        }
        _ => {}
    }
}
