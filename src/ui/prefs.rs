//! Preferences window: general, editing, interface (theme, layout, scale),
//! keyboard shortcuts (rebindable) and audio.

use super::keymap::{Action, Binding, Category, Keymap};
use super::{App, theme};
use crate::config::{AppConfig, DropBehavior, Side, ThemeKind, UiPrefs};
use eframe::egui::{self, Color32, RichText, Sense, Stroke, StrokeKind, vec2};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Tab {
    #[default]
    General,
    Editing,
    Interface,
    Shortcuts,
    Audio,
}

impl Tab {
    pub fn from_name(s: &str) -> Tab {
        match s {
            "editing" => Tab::Editing,
            "interface" => Tab::Interface,
            "shortcuts" => Tab::Shortcuts,
            "audio" => Tab::Audio,
            _ => Tab::General,
        }
    }
}

#[derive(Default)]
pub struct PrefsState {
    pub open: bool,
    pub tab: Tab,
    /// Action (and binding slot) waiting for a key press.
    capture: Option<(Action, Option<usize>)>,
    search: String,
    message: Option<String>,
    was_open: bool,
}

impl PrefsState {
    pub fn capturing(&self) -> bool {
        self.open && self.capture.is_some()
    }
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    if !app.prefs.open {
        if app.prefs.was_open {
            // closed: persist everything
            app.prefs.was_open = false;
            app.prefs.capture = None;
            app.config.keymap = app.keymap.to_config();
            app.config.save();
        }
        return;
    }
    app.prefs.was_open = true;
    capture_key(app, ctx);
    let mut open = true;
    egui::Window::new("Preferences")
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_size([760.0, 560.0])
        .min_size([600.0, 420.0])
        .show(ctx, |ui| {
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(130.0);
                    for (t, name) in [
                        (Tab::General, "⚙  General"),
                        (Tab::Editing, "✂  Editing"),
                        (Tab::Interface, "🎨  Interface"),
                        (Tab::Shortcuts, "⌨  Shortcuts"),
                        (Tab::Audio, "🔊  Audio"),
                    ] {
                        let sel = app.prefs.tab == t;
                        if ui
                            .add_sized([126.0, 30.0], egui::Button::new(RichText::new(name).size(14.0)).fill(if sel { theme::accent_dim() } else { Color32::TRANSPARENT }))
                            .clicked()
                        {
                            app.prefs.tab = t;
                            app.prefs.capture = None;
                        }
                    }
                });
                ui.separator();
                ui.vertical(|ui| {
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match app.prefs.tab {
                        Tab::General => general(app, ui),
                        Tab::Editing => editing(app, ui),
                        Tab::Interface => interface(app, ui),
                        Tab::Shortcuts => shortcuts(app, ui),
                        Tab::Audio => audio(app, ui),
                    });
                });
            });
        });
    app.prefs.open = open;
}

fn heading(ui: &mut egui::Ui, s: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(s).size(16.0).strong());
    ui.add_space(2.0);
}

fn general(app: &mut App, ui: &mut egui::Ui) {
    heading(ui, "Startup");
    ui.checkbox(&mut app.config.ui.show_launcher, "Show the launcher (recent projects) when MotionSmith starts");
    ui.add_space(8.0);
    heading(ui, "Recent projects");
    ui.horizontal(|ui| {
        ui.label(format!("{} project(s) in the list", app.config.recent.len()));
        if ui.button("Clear list").clicked() {
            app.config.recent.clear();
            app.config.save();
        }
        if ui.button("Remove missing files").clicked() {
            app.config.recent.retain(|r| r.path.exists());
            app.config.save();
        }
    });
    ui.add_space(8.0);
    heading(ui, "Settings file");
    ui.label(RichText::new(crate::config::config_dir().join("config.ron").display().to_string()).monospace().small());
    ui.add_space(8.0);
    if ui.button("Reset ALL preferences to defaults").clicked() {
        let recent = std::mem::take(&mut app.config.recent);
        app.config = AppConfig { recent, ..Default::default() };
        app.keymap = Keymap::defaults();
        app.config.ui.layout_gen += 1;
        app.prefs.message = Some("All preferences were reset.".into());
    }
    if let Some(m) = &app.prefs.message {
        ui.colored_label(theme::ORANGE, m);
    }
}

fn editing(app: &mut App, ui: &mut egui::Ui) {
    let e = &mut app.config.edit;
    heading(ui, "Drag & drop");
    egui::Grid::new("pe1").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
        ui.label("When dropping onto existing clips");
        egui::ComboBox::from_id_salt("dropb").selected_text(e.drop_behavior.label()).width(260.0).show_ui(ui, |ui| {
            for b in DropBehavior::ALL {
                ui.selectable_value(&mut e.drop_behavior, b, b.label());
            }
        });
        ui.end_row();
        ui.label("New tracks");
        ui.checkbox(&mut e.auto_add_tracks, "Create a track when dropping below the last track");
        ui.end_row();
    });
    heading(ui, "Default durations");
    egui::Grid::new("pe2").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
        ui.label("Images & colour boards");
        ui.add(egui::DragValue::new(&mut e.image_duration).range(0.1..=600.0).speed(0.1).suffix(" s"));
        ui.end_row();
        ui.label("Titles");
        ui.add(egui::DragValue::new(&mut e.title_duration).range(0.1..=600.0).speed(0.1).suffix(" s"));
        ui.end_row();
        ui.label("Transitions");
        if ui.add(egui::DragValue::new(&mut e.transition_duration).range(0.05..=10.0).speed(0.05).suffix(" s")).changed() {
            app.tl.default_transition = e.transition_duration;
        }
        ui.end_row();
    });
    heading(ui, "Timeline");
    if ui.checkbox(&mut e.snapping, "Snapping on by default").changed() {
        app.tl.snapping = e.snapping;
    }
    if ui.checkbox(&mut e.follow_playhead, "Scroll the timeline to follow the playhead").changed() {
        app.tl.follow = e.follow_playhead;
    }
    ui.checkbox(&mut e.auto_select_at_playhead, "Auto-select the clip under the playhead on the selected track")
        .on_hover_text("Click a track header to select a track; moving the playhead then selects the clip below it so you can edit or delete it right away.");
    ui.horizontal(|ui| {
        ui.label("Undo levels");
        ui.add(egui::DragValue::new(&mut e.undo_levels).range(10..=2000));
    });
}

fn interface(app: &mut App, ui: &mut egui::Ui) {
    let u = &mut app.config.ui;
    heading(ui, "Appearance");
    egui::Grid::new("pi1").num_columns(2).spacing([12.0, 10.0]).show(ui, |ui| {
        ui.label("Theme");
        egui::ComboBox::from_id_salt("theme").selected_text(u.theme.label()).show_ui(ui, |ui| {
            for t in ThemeKind::ALL {
                ui.selectable_value(&mut u.theme, t, t.label());
            }
        });
        ui.end_row();
        ui.label("Accent colour");
        ui.horizontal(|ui| {
            for (name, c) in theme::ACCENT_PRESETS {
                let (r, resp) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
                ui.painter().rect_filled(r, 5.0, Color32::from_rgb(c[0], c[1], c[2]));
                if u.accent == c {
                    ui.painter().rect_stroke(r, 5.0, Stroke::new(2.0, Color32::WHITE), StrokeKind::Outside);
                }
                if resp.on_hover_text(name).clicked() {
                    u.accent = c;
                }
            }
            let mut col = Color32::from_rgb(u.accent[0], u.accent[1], u.accent[2]);
            if ui.color_edit_button_srgba(&mut col).changed() {
                u.accent = [col.r(), col.g(), col.b()];
            }
        });
        ui.end_row();
        ui.label("Interface scale");
        ui.horizontal(|ui| {
            let mut sc = u.scale;
            let r = ui.add(egui::Slider::new(&mut sc, 0.7..=1.8).step_by(0.05).suffix("×"));
            // apply on release so the slider doesn't jump under the mouse
            if r.drag_stopped() || (r.changed() && !r.dragged()) {
                u.scale = sc;
            }
            for v in [0.9, 1.0, 1.25, 1.5] {
                if ui.small_button(format!("{:.0}%", v * 100.0)).clicked() {
                    u.scale = v;
                }
            }
        });
        ui.end_row();
        ui.label("Library tile size");
        ui.add(egui::Slider::new(&mut u.tile_size, 90.0..=220.0).suffix(" px"));
        ui.end_row();
        ui.label("New video track height");
        ui.add(egui::Slider::new(&mut u.default_track_height, 36.0..=140.0).suffix(" px"));
        ui.end_row();
    });
    heading(ui, "Workspace");
    ui.label(RichText::new("Drag a panel's tab onto any edge of another panel to dock it there, onto a tab bar to group it, or outside to float it. Right-click a tab to open it in its own window.").small().color(theme::text_dim()));
    ui.horizontal_wrapped(|ui| {
        for (i, name) in super::dock::LAYOUTS.iter().enumerate() {
            if ui.button(*name).clicked() {
                app.pending_layout = Some(i);
            }
        }
    });
    ui.add_space(4.0);
    ui.label("Panels");
    ui.horizontal_wrapped(|ui| {
        for p in super::dock::Pane::ALL {
            let mut v = super::dock::is_visible(app, p);
            if ui.checkbox(&mut v, p.name()).changed() {
                super::dock::set_visible(app, p, v);
            }
        }
    });
    let u = &mut app.config.ui;
    ui.checkbox(&mut u.show_status_bar, "Status bar");
    ui.add_space(8.0);
    if ui.button("Reset interface").clicked() {
        let launcher = u.show_launcher;
        *u = UiPrefs { show_launcher: launcher, layout_gen: u.layout_gen + 1, ..Default::default() };
        app.pending_layout = Some(0);
    }
}

/// While waiting for a new shortcut, grab the next key press.
fn capture_key(app: &mut App, ctx: &egui::Context) {
    let Some((action, slot)) = app.prefs.capture else { return };
    let events = ctx.input(|i| i.events.clone());
    for e in events {
        let b = match e {
            egui::Event::Key { key: egui::Key::Escape, pressed: true, modifiers, .. } if modifiers.is_none() => {
                app.prefs.capture = None;
                app.prefs.message = Some("Cancelled".into());
                break;
            }
            egui::Event::Key { key, pressed: true, modifiers, .. } => Binding::from_event(key, modifiers),
            egui::Event::Copy => Binding::parse("Ctrl+C").unwrap(),
            egui::Event::Cut => Binding::parse("Ctrl+X").unwrap(),
            egui::Event::Paste(_) => Binding::parse("Ctrl+V").unwrap(),
            _ => continue,
        };
        let prev = app.keymap.assign(action, slot, b);
        app.prefs.message = Some(match prev {
            Some(p) => format!("{} › {}  (removed from “{}”)", b.label(), action.label(), p.label()),
            None => format!("{} › {}", b.label(), action.label()),
        });
        app.prefs.capture = None;
        app.config.keymap = app.keymap.to_config();
        app.config.save();
        ctx.input_mut(|i| i.events.clear());
        break;
    }
}

fn shortcuts(app: &mut App, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(&mut app.prefs.search).hint_text("🔍 Search actions or keys").desired_width(220.0));
        if ui.button("Reset all to defaults").clicked() {
            app.keymap = Keymap::defaults();
            app.config.keymap = app.keymap.to_config();
            app.config.save();
            app.prefs.message = Some("Shortcuts reset to defaults".into());
        }
    });
    match (&app.prefs.capture, &app.prefs.message) {
        (Some((a, _)), _) => {
            ui.colored_label(theme::ORANGE, format!("Press the new shortcut for “{}”… (Esc to cancel)", a.label()));
        }
        (None, Some(m)) => {
            ui.label(RichText::new(m).color(theme::accent()));
        }
        _ => {
            ui.label(RichText::new("Click a shortcut to change it, ➕ to add another, ✖ to remove.").color(theme::text_dim()));
        }
    }
    ui.separator();
    let q = app.prefs.search.to_lowercase();
    for cat in Category::ALL {
        let actions: Vec<Action> = Action::ALL
            .iter()
            .copied()
            .filter(|a| a.category() == cat)
            .filter(|a| {
                q.is_empty() || a.label().to_lowercase().contains(&q) || app.keymap.get(*a).iter().any(|b| b.label().to_lowercase().contains(&q))
            })
            .collect();
        if actions.is_empty() {
            continue;
        }
        ui.add_space(4.0);
        ui.label(RichText::new(cat.label()).strong().color(theme::accent()));
        egui::Grid::new(("keys", cat as u8)).num_columns(2).striped(true).spacing([16.0, 4.0]).show(ui, |ui| {
            for a in actions {
                ui.label(a.label());
                ui.horizontal(|ui| {
                    let binds = app.keymap.get(a).to_vec();
                    for (i, b) in binds.iter().enumerate() {
                        let waiting = app.prefs.capture == Some((a, Some(i)));
                        let txt = if waiting { "press a key…".to_string() } else { b.label() };
                        let btn = egui::Button::new(RichText::new(txt)).fill(if waiting { theme::ORANGE.gamma_multiply(0.5) } else { theme::bg3() });
                        if ui.add(btn).on_hover_text("Click to change").clicked() {
                            app.prefs.capture = Some((a, Some(i)));
                            app.prefs.message = None;
                        }
                        if ui.small_button("✖").on_hover_text("Remove this shortcut").clicked() {
                            app.keymap.remove(a, i);
                            app.config.keymap = app.keymap.to_config();
                        }
                    }
                    let waiting_new = app.prefs.capture == Some((a, None));
                    if ui
                        .add(egui::Button::new(if waiting_new { "press a key…" } else { "➕" }).small())
                        .on_hover_text("Add a shortcut")
                        .clicked()
                    {
                        app.prefs.capture = Some((a, None));
                        app.prefs.message = None;
                    }
                    if binds.is_empty() && !waiting_new {
                        ui.label(RichText::new("unassigned").small().color(theme::text_dim()));
                    }
                    if a.global() {
                        ui.label(RichText::new("works while typing").small().color(theme::text_dim()));
                    }
                });
                ui.end_row();
            }
        });
    }
    ui.add_space(8.0);
    ui.label(RichText::new("Mouse: Ctrl+wheel zooms the timeline, Shift+wheel scrolls it, Alt+click selects a clip without its linked audio/video.").small().color(theme::text_dim()));
}

fn audio(app: &mut App, ui: &mut egui::Ui) {
    let a = &mut app.config.audio;
    heading(ui, "Monitoring");
    egui::Grid::new("pa").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
        ui.label("Output device");
        ui.label(if app.audio.has_device() { app.audio.device_name.clone() } else { "none (silent playback)".into() });
        ui.end_row();
        ui.label("Monitor volume");
        if ui.add(egui::Slider::new(&mut a.monitor_db, -40.0..=12.0).suffix(" dB")).on_hover_text("Playback volume only — exports are not affected").changed() {
            app.audio.set_monitor_gain(crate::model::db_to_gain(a.monitor_db));
        }
        ui.end_row();
        ui.label("Default sample rate");
        egui::ComboBox::from_id_salt("dsr").selected_text(format!("{} Hz", a.default_sample_rate)).show_ui(ui, |ui| {
            for r in [44100u32, 48000, 96000] {
                ui.selectable_value(&mut a.default_sample_rate, r, format!("{r} Hz"));
            }
        });
        ui.end_row();
    });
    heading(ui, "Display");
    ui.checkbox(&mut a.show_waveforms, "Show waveforms on audio clips");
    ui.checkbox(&mut a.meters_in_headers, "Level meters in audio track headers");
    heading(ui, "Scrubbing");
    ui.checkbox(&mut a.scrub_audio, "Play audio while dragging the playhead");
    ui.horizontal(|ui| {
        ui.label("Grain length");
        ui.add(egui::Slider::new(&mut a.scrub_grain_ms, 30.0..=250.0).suffix(" ms"));
    });
    heading(ui, "Effects");
    ui.label(RichText::new("Audio effects are added per clip (Properties › Audio) or per track (click a track header or a mixer strip). They are rendered live and in exports.").color(theme::text_dim()));
}
