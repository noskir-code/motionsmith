//! Preferences window: general, editing, interface (theme, layout, scale),
//! keyboard shortcuts (rebindable) and audio.

use super::keymap::{Action, Binding, Category, Keymap};
use super::{App, theme};
use crate::config::{AppConfig, DropBehavior, ThemeKind, UiPrefs};
use eframe::egui::{self, Color32, RichText, Sense, Stroke, StrokeKind, vec2};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Tab {
    #[default]
    General,
    Editing,
    Interface,
    Shortcuts,
    Audio,
    Performance,
}

impl Tab {
    pub fn from_name(s: &str) -> Tab {
        match s {
            "editing" => Tab::Editing,
            "interface" => Tab::Interface,
            "shortcuts" => Tab::Shortcuts,
            "audio" => Tab::Audio,
            "performance" => Tab::Performance,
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
                        (Tab::Performance, "⚡  Performance"),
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
                        Tab::Performance => performance(app, ui),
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
    ui.checkbox(&mut app.config.ui.show_launcher, "Show the launcher (recent projects) when Motionsmith starts");
    ui.add_space(8.0);
    heading(ui, "Discord");
    ui.checkbox(&mut app.config.discord.enabled, "Show Motionsmith as my activity on Discord (Rich Presence)")
        .on_hover_text("Uses the Discord app running on this computer. Nothing is sent if Discord isn't running.");
    ui.add_enabled_ui(app.config.discord.enabled, |ui| {
        ui.checkbox(&mut app.config.discord.show_project, "Show the project name");
        ui.checkbox(&mut app.config.discord.show_export, "Show export progress");
    });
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

/// "Encode on" choice (GPU / CPU) for proxies or the timeline cache.
fn device_row(ui: &mut egui::Ui, id: &str, dev: &mut crate::hwaccel::Device, task: crate::hwaccel::Task) -> bool {
    use crate::hwaccel::Device;
    let mut changed = false;
    crate::hwaccel::probe_in_background();
    if *dev == Device::Auto {
        // older settings: Auto now always means the GPU
        *dev = Device::Gpu;
    }
    ui.label("Encode on");
    ui.vertical(|ui| {
        egui::ComboBox::from_id_salt(id).selected_text(dev.label()).width(260.0).show_ui(ui, |ui| {
            for d in Device::ALL {
                changed |= ui.selectable_value(dev, d, d.label()).changed();
            }
        });
        ui.label(RichText::new(crate::hwaccel::describe(*dev, task)).small().color(theme::text_dim()));
    });
    ui.end_row();
    changed
}

fn performance(app: &mut App, ui: &mut egui::Ui) {
    heading(ui, "Processor");
    ui.label(RichText::new("How much of the processor Motionsmith may use for rendering, caching, exports, proxies, background removal and speech to text. Lower it to keep the computer responsive for other programs.").color(theme::text_dim()));
    ui.add_space(4.0);
    egui::Grid::new("pcpu").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
        ui.label("CPU limit");
        ui.vertical(|ui| {
            ui.add(egui::Slider::new(&mut app.config.hw.cpu_limit, 10..=100).suffix(" %").step_by(5.0));
            let cores = crate::cpu::core_count();
            let n = crate::cpu::threads_for(cores, app.config.hw.cpu_limit);
            ui.label(RichText::new(format!("Up to {n} of {cores} threads (default {} %)", crate::cpu::DEFAULT_LIMIT)).small().color(theme::text_dim()));
        });
        ui.end_row();
    });
    ui.add_space(12.0);
    heading(ui, "Playback");
    ui.label(RichText::new("With the GPU preview on, the Monitor's frames are put together on the graphics card, playing or paused: video is converted from YUV there, each clip is drawn with its position, crop, masks, opacity and blend mode, and all its built-in effects, transitions, node graphs, adjustment layers, mattes and burned-in subtitles run as shader passes; optical-flow slow motion, noise reduction, face blur and background removal are computed there too, and colour boards, shapes, particles (simulated on the card), titles and motion graphics are drawn there. Exports are composited the same way. Paused frames are copied back for the scopes and colour pickers. OpenFX plug-ins run on the processor: only their clip is drawn there, up to the plug-in, and the rest of the frame stays on the card. The FPS meter (below) shows how fast it plays.").color(theme::text_dim()));
    ui.add_space(4.0);
    egui::Grid::new("pgpu").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
        ui.label("Preview");
        ui.vertical(|ui| {
            if ui.add_enabled(app.gpu_name.is_some(), egui::Checkbox::new(&mut app.config.hw.gpu_playback, "Play the preview on the GPU")).changed() {
                app.config.save();
            }
            let note = match &app.gpu_name {
                Some(n) => format!("Graphics card: {n}"),
                None => "Not available with this graphics driver: the processor renders the preview.".into(),
            };
            ui.label(RichText::new(note).small().color(theme::text_dim()));
        });
        ui.end_row();
        ui.label("FPS meter");
        ui.vertical(|ui| {
            if ui.checkbox(&mut app.config.ui.show_fps, "Show the playback FPS meter above the Monitor's picture").changed() {
                app.config.save();
            }
            let hint = app.keymap.hint(super::keymap::Action::ToggleFpsMeter);
            ui.label(RichText::new(format!("Frames per second, 1 % low, render time, dropped frames and the GPU/CPU share while playing. Also the FPS button under the Monitor, View ▸ Playback FPS Meter or {hint}. Every playback is written to {}.", crate::fps::log_path().display())).small().color(theme::text_dim()));
        });
        ui.end_row();
    });
    ui.add_space(12.0);
    heading(ui, "AI features");
    ui.label(RichText::new("Speech to text (Whisper), face detection and recognition, and background removal. On the graphics card they are much faster (background removal 15 to 50 times), so the heaviest speech model (Large v3) becomes the default. A change applies to the next analysis.").color(theme::text_dim()));
    ui.add_space(4.0);
    egui::Grid::new("pai").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
        ui.label("Run on");
        ui.vertical(|ui| {
            let dev = &mut app.config.hw.ai_device;
            if *dev == crate::hwaccel::Device::Auto {
                *dev = crate::hwaccel::Device::Gpu;
            }
            let mut changed = false;
            egui::ComboBox::from_id_salt("ai-dev").selected_text(dev.label()).width(260.0).show_ui(ui, |ui| {
                for d in crate::hwaccel::Device::ALL {
                    changed |= ui.selectable_value(dev, d, d.label()).changed();
                }
            });
            let dev = *dev;
            if changed {
                crate::hwaccel::set_ai_device(dev);
                app.config.save();
            }
            let mut note: String = match (&app.gpu_name, dev) {
                (_, crate::hwaccel::Device::Cpu) => "Everything runs on the processor.".into(),
                (Some(n), _) => format!("Graphics card: {n} (falls back to the processor if it can't be used)"),
                (None, _) => "No usable graphics card was found: the processor is used.".into(),
            };
            if dev != crate::hwaccel::Device::Cpu && !crate::speech::gpu_available() {
                note.push_str("\nThis build has no GPU speech backend: speech to text uses the processor.");
            }
            ui.label(RichText::new(note).small().color(theme::text_dim()));
        });
        ui.end_row();
    });
    ui.add_space(12.0);
    heading(ui, "Timeline cache");
    ui.label(RichText::new("The timeline is rendered once into short video files (and its sound into separate audio files) and playback uses them, so heavy effects, titles, graphics and audio effects play smoothly. A green line on the ruler marks cached picture, a blue line cached sound; editing a clip only re-renders the parts it touches. The ⚡ Cache, ⟳ and ⌫ buttons in the timeline toolbar turn the cache on/off, create it now and delete it.").color(theme::text_dim()));
    ui.add_space(4.0);
    let cache = super::tcache::cache(app);
    egui::Grid::new("ptc").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
        ui.label("Cache");
        let mut on = app.config.tcache.enabled;
        if ui.checkbox(&mut on, "Use the timeline cache (play cached parts in the Monitor)").changed() {
            super::tcache::set_enabled(app, on);
        }
        ui.end_row();
        ui.label("Automatic");
        ui.add_enabled(app.config.tcache.enabled, egui::Checkbox::new(&mut app.config.tcache.auto, "Cache the timeline automatically 2 seconds after each change"));
        ui.end_row();
        ui.label("Size");
        egui::ComboBox::from_id_salt("tc-size").selected_text(app.config.tcache.size.label()).show_ui(ui, |ui| {
            for s in crate::timeline_cache::CacheSize::ALL {
                ui.selectable_value(&mut app.config.tcache.size, s, s.label());
            }
        });
        ui.end_row();
        if device_row(ui, "tc-dev", &mut app.config.hw.cache_device, crate::hwaccel::Task::Cache) {
            app.config.save();
        }
        ui.label("Folder");
        ui.vertical(|ui| {
            ui.label(RichText::new(cache.dir.display().to_string()).monospace().small());
            ui.label(RichText::new(format!("{} video segments · {} audio blocks (in the audio sub-folder) · {:.1} MB. Delete the folder (or use the button) to render everything again.", cache.len(), cache.audio_len(), cache.bytes() as f64 / 1e6)).small().color(theme::text_dim()));
        });
        ui.end_row();
        ui.label("");
        ui.horizontal(|ui| {
            if super::tcache::is_running(app) {
                if ui.button("✖ Stop caching").clicked() {
                    super::tcache::cancel(app);
                }
            } else if ui.button("⟳ Cache the timeline now").clicked() {
                super::tcache::start(app);
            }
            if ui.add_enabled(cache.len() + cache.audio_len() > 0, egui::Button::new("⌫ Delete timeline cache")).clicked() {
                super::tcache::delete(app);
            }
        });
        ui.end_row();
    });
    ui.add_space(12.0);
    heading(ui, "Hardware acceleration");
    ui.label(RichText::new("Use the graphics card's video engine to decode clips while editing and to encode exports and proxies. Anything the card can't handle falls back to the processor automatically.").color(theme::text_dim()));
    ui.add_space(4.0);
    let mut hw_changed = false;
    egui::Grid::new("phw").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
        ui.label("Playback");
        ui.vertical(|ui| {
            hw_changed |= ui.checkbox(&mut app.config.hw.decode, "Decode video on the GPU (H.264, H.265, VP9, AV1…)").changed();
            if app.config.hw.decode {
                let n = crate::hwaccel::DOWNLOADED.load(std::sync::atomic::Ordering::Relaxed);
                let note = if n > 0 { format!("Working: {n} frames decoded on the GPU so far") } else { "Used for the next video that plays".to_string() };
                ui.label(RichText::new(note).small().color(theme::text_dim()));
            }
        });
        ui.end_row();
        ui.label("Export encoder");
        ui.vertical(|ui| {
            let cur = app.config.hw.encoder;
            crate::ui::produce::hw_encoder_combo(ui, "phw-enc", crate::hwaccel::Codec::H264, cur, |v| {
                app.config.hw.encoder = v;
                hw_changed = true;
            });
            ui.label(RichText::new("Default for MP4 (H.264 / H.265 / AV1) exports; the Produce screen can change it per export. Hardware encoding is much faster but needs a little more space for the same quality.").small().color(theme::text_dim()));
        });
        ui.end_row();
    });
    if hw_changed {
        app.config.save();
    }
    ui.add_space(10.0);
    heading(ui, "Proxies");
    ui.label(
        RichText::new("Proxies are lighter copies of big videos (4K, high bit-rate, long-GOP camera files). Editing with them keeps playback and scrubbing smooth; exports, face analysis and tracking always use the original files.")
            .color(theme::text_dim()),
    );
    ui.add_space(4.0);
    let mut changed = false;
    let pr = &mut app.config.proxy;
    changed |= ui.checkbox(&mut pr.enabled, RichText::new("Edit with proxies").strong()).changed();
    ui.add_enabled_ui(pr.enabled, |ui| {
        egui::Grid::new("pproxy").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            changed |= device_row(ui, "proxy-dev", &mut app.config.hw.proxy_device, crate::hwaccel::Task::Proxy);
            ui.label("Proxy size");
            egui::ComboBox::from_id_salt("psize").selected_text(pr.size.label()).show_ui(ui, |ui| {
                for s in crate::proxy::ProxySize::ALL {
                    changed |= ui.selectable_value(&mut pr.size, s, s.label()).changed();
                }
            });
            ui.end_row();
            ui.label("For videos larger than");
            egui::ComboBox::from_id_salt("pmin").selected_text(match pr.min_height { 0 => "any size".to_string(), h => format!("{h}p") }).show_ui(ui, |ui| {
                for (h, n) in [(0, "any size"), (720, "720p (HD and up)"), (1080, "1080p (above Full HD)"), (1440, "1440p (4K and up)")] {
                    changed |= ui.selectable_value(&mut pr.min_height, h, n).changed();
                }
            });
            ui.end_row();
            ui.label("Make them automatically for");
            ui.vertical(|ui| {
                changed |= ui.checkbox(&mut pr.auto_timeline, "Videos on the timeline").changed();
                changed |= ui.checkbox(&mut pr.auto_import, "Every imported video").changed();
                changed |= ui.checkbox(&mut pr.auto_stock, "Downloaded stock videos").changed();
            });
            ui.end_row();
            ui.label("Proxy folder");
            ui.horizontal(|ui| {
                let d = crate::proxy::dir(pr);
                ui.label(RichText::new(d.display().to_string()).small());
                if ui.small_button("Change…").clicked() {
                    if let Some(f) = rfd::FileDialog::new().pick_folder() {
                        pr.folder = Some(f);
                        changed = true;
                    }
                }
                if pr.folder.is_some() && ui.small_button("Default").clicked() {
                    pr.folder = None;
                    changed = true;
                }
            });
            ui.end_row();
        });
    });
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui.button("Create proxies for all videos in this project").clicked() {
            for m in app.project.media.clone() {
                if m.kind == crate::model::MediaKind::Video && m.has_video {
                    app.proxies.enqueue(&m);
                }
            }
            if !app.config.proxy.enabled {
                app.config.proxy.enabled = true;
                changed = true;
            }
        }
        if app.proxies.busy().is_some() && ui.button("Stop").clicked() {
            app.proxies.cancel_all();
        }
    });
    if let Some((n, f, name)) = app.proxies.busy() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(format!("Making the proxy of {name} ({:.0} %), {} in the queue", f * 100.0, n - 1));
        });
    }
    ui.label(RichText::new("Right-click a video in the Media library to create or delete its proxy. A green P marks videos that have one; the Proxy button under the Monitor switches them on and off.").small().color(theme::text_dim()));
    if changed {
        app.config.save();
    }
}
