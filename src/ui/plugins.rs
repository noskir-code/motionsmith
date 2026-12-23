//! OpenFX plugin manager window and the parameter panel for plugin effects.

use super::widgets::{RowResult, anim_row, choice_row};
use super::{App, theme};
use crate::effects::Effect;
use crate::model::Id;
use eframe::egui::{self, Color32, RichText};
use std::path::PathBuf;

#[derive(Default)]
pub struct PluginsWindow {
    pub open: bool,
    new_dir: String,
    filter: String,
}

/// Every folder that is searched for plugins.
pub fn dirs(app: &App) -> Vec<PathBuf> {
    let mut v = crate::ofx::default_dirs();
    v.extend(app.config.ofx_dirs.iter().cloned());
    v
}

pub fn start_scan(app: &App, ctx: &egui::Context, force: bool) {
    crate::ofx::reset_failures();
    let ctx = ctx.clone();
    crate::ofx::scan(dirs(app), force, move || ctx.request_repaint());
}

/// Apply registry plugin `idx` to a clip.
pub fn apply_plugin(app: &mut App, idx: usize, clip: Id) {
    let Some(info) = crate::ofx::plugins().get(idx).cloned() else { return };
    let on_audio = app.project.clip(clip).and_then(|c| app.project.track(c.track)).map(|t| t.kind == crate::model::TrackKind::Audio).unwrap_or(false);
    if on_audio {
        app.notify_err("Video plugins can't be applied to audio clips");
        return;
    }
    if let Some(c) = app.project.clip_mut(clip) {
        c.effects.push(Effect::from_ofx(&info));
        app.selection = vec![clip];
        app.insp.tab = super::inspector::Tab::Effects;
        app.notify(format!("Applied plugin “{}”", info.label));
    }
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    if !app.plugins.open {
        return;
    }
    let mut open = true;
    let mut rescan = None;
    let mut apply = None;
    egui::Window::new("🔌 OpenFX Plugins").open(&mut open).default_size([760.0, 620.0]).resizable(true).show(ctx, |ui| {
        ui.label(RichText::new("OpenFX is the plugin format of DaVinci Resolve (also Nuke, Vegas, Natron, Baselight). Most effect vendors ship an OFX version for Resolve — install its Linux version and Motionsmith loads it like a built-in effect.").small());
        ui.label(
            RichText::new("Premiere Pro / After Effects plugins (.prm, .aex) are Windows/macOS binaries made for Adobe's own SDK and can't be loaded; use the vendor's OFX (Resolve) edition instead.")
                .small()
                .color(theme::text_dim()),
        );
        ui.add_space(6.0);
        ui.label(RichText::new("Plugin folders").strong());
        let mut remove = None;
        for d in crate::ofx::default_dirs() {
            ui.horizontal(|ui| {
                let ok = d.is_dir();
                ui.label(RichText::new(if ok { "✔" } else { "·" }).color(if ok { theme::accent() } else { theme::text_dim() }));
                ui.label(RichText::new(d.display().to_string()).monospace().color(if ok { Color32::WHITE } else { theme::text_dim() }));
                ui.label(RichText::new("standard").small().color(theme::text_dim()));
            });
        }
        for (i, d) in app.config.ofx_dirs.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(if d.is_dir() { "✔" } else { "✖" }).color(if d.is_dir() { theme::accent() } else { Color32::RED }));
                ui.label(RichText::new(d.display().to_string()).monospace());
                if ui.small_button("Remove").clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            app.config.ofx_dirs.remove(i);
            app.config.save();
        }
        ui.horizontal(|ui| {
            let pw = &mut app.plugins;
            ui.add(egui::TextEdit::singleline(&mut pw.new_dir).hint_text("/path/to/OFX/Plugins").desired_width(320.0));
            let typed = pw.new_dir.trim().to_string();
            if ui.button("Add folder").clicked() && !typed.is_empty() {
                app.config.ofx_dirs.push(PathBuf::from(typed));
                app.plugins.new_dir.clear();
                app.config.save();
            }
            if ui.button("📂 Browse…").clicked() {
                if let Some(d) = rfd::FileDialog::new().set_title("Choose an OpenFX plugin folder").pick_folder() {
                    app.config.ofx_dirs.push(d);
                    app.config.save();
                }
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let (scanning, n, bins, scanned) = crate::ofx::with_registry(|r| (r.scanning, r.plugins.len(), r.binaries, r.scanned));
            if ui.add_enabled(!scanning, egui::Button::new("🔄 Rescan")).clicked() {
                rescan = Some(false);
            }
            if ui.add_enabled(!scanning, egui::Button::new("Rescan all (ignore cache)")).clicked() {
                rescan = Some(true);
            }
            let mut auto = !app.config.ofx_no_autoscan;
            if ui.checkbox(&mut auto, "Scan at start-up").changed() {
                app.config.ofx_no_autoscan = !auto;
                app.config.save();
            }
            if scanning {
                ui.spinner();
                ui.label("Scanning (each plugin is loaded in a separate process)…");
            } else if scanned {
                ui.label(RichText::new(format!("{n} plugin(s) in {bins} file(s)")).color(theme::text_dim()));
            } else {
                ui.label(RichText::new("Not scanned yet").color(theme::text_dim()));
            }
        });
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Installed plugins").strong());
            ui.add(egui::TextEdit::singleline(&mut app.plugins.filter).hint_text("🔍 Filter").desired_width(160.0));
        });
        let list = crate::ofx::plugins();
        let q = app.plugins.filter.to_lowercase();
        egui::ScrollArea::vertical().max_height(300.0).auto_shrink([false, true]).show(ui, |ui| {
            if list.is_empty() {
                ui.label(RichText::new("No OpenFX plugins found in the folders above.").color(theme::text_dim()));
            }
            let mut group = String::new();
            for (i, p) in list.iter().enumerate() {
                if !q.is_empty() && !p.label.to_lowercase().contains(&q) && !p.group.to_lowercase().contains(&q) {
                    continue;
                }
                if p.group != group {
                    group = p.group.clone();
                    ui.label(RichText::new(if group.is_empty() { "Other" } else { &group }).small().strong().color(theme::accent()));
                }
                ui.horizontal(|ui| {
                    ui.add_space(10.0);
                    ui.label(RichText::new(&p.label).strong()).on_hover_text(format!("{}\n{}\nv{}.{} · {} · {} parameters\n{}", p.id, p.binary.display(), p.version.0, p.version.1, p.context.trim_start_matches("OfxImageEffectContext"), p.params.len(), p.description));
                    if let Some(e) = crate::ofx::error_for(&p.id) {
                        ui.label(RichText::new("⚠").color(Color32::RED)).on_hover_text(e);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Apply to selected clip").clicked() {
                            apply = Some(i);
                        }
                    });
                });
            }
        });
        let errors = crate::ofx::with_registry(|r| r.errors.clone());
        if !errors.is_empty() {
            egui::CollapsingHeader::new(RichText::new(format!("⚠ {} file(s) could not be loaded", errors.len())).color(theme::ORANGE)).show(ui, |ui| {
                for (p, e) in &errors {
                    ui.label(RichText::new(format!("{} — {e}", p.display())).small());
                }
            });
        }
        let msgs = crate::ofx::messages();
        if !msgs.is_empty() {
            egui::CollapsingHeader::new(format!("Plugin messages ({})", msgs.len())).show(ui, |ui| {
                for m in msgs.iter().rev().take(40) {
                    ui.label(RichText::new(m).small().monospace());
                }
            });
        }
    });
    if let Some(force) = rescan {
        start_scan(app, ctx, force);
    }
    if let Some(i) = apply {
        match app.selection.first().copied() {
            Some(id) => apply_plugin(app, i, id),
            None => app.notify_err("Select a clip first"),
        }
    }
    app.plugins.open &= open;
}

/// Parameter controls of an OpenFX effect card.
pub fn ofx_params(ui: &mut egui::Ui, e: &mut Effect, local: f64, salt: usize) -> RowResult {
    let mut res = RowResult::default();
    let Some(o) = e.ofx.as_mut() else { return res };
    if let Some(err) = crate::ofx::error_for(&o.id) {
        ui.label(RichText::new(format!("⚠ {err}")).small().color(Color32::RED));
    } else if !o.binary.is_file() {
        ui.label(RichText::new(format!("⚠ Plugin not installed: {}", o.binary.display())).small().color(Color32::RED));
    }
    let infos = o.params.clone();
    for info in infos {
        if info.secret {
            continue;
        }
        if info.kind <= 0 {
            if info.ptype == "OfxParamTypeGroup" {
                ui.label(RichText::new(&info.label).small().strong().color(theme::text_dim()));
            }
            continue;
        }
        let Some(v) = o.values.iter_mut().find(|v| v.name == info.name) else { continue };
        let label = info.label.clone();
        let hover = if info.hint.is_empty() { label.clone() } else { info.hint.clone() };
        match info.ptype.as_str() {
            "OfxParamTypeBoolean" => {
                let mut b = v.nums.first().map(|a| a.base(local) >= 0.5).unwrap_or(false);
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    if ui.checkbox(&mut b, &label).on_hover_text(&hover).changed() {
                        if let Some(a) = v.nums.first_mut() {
                            a.set(local, b as i32 as f32);
                        }
                        res.changed = true;
                    }
                });
            }
            "OfxParamTypeChoice" if !info.options.is_empty() => {
                let opts: Vec<&str> = info.options.iter().map(|s| s.as_str()).collect();
                if let Some(a) = v.nums.first_mut() {
                    res.merge(choice_row(ui, &label, a, local, &opts, ("ofxch", salt, info.name.clone())));
                }
            }
            "OfxParamTypeRGB" | "OfxParamTypeRGBA" => {
                let mut c = [1.0f32; 4];
                for (k, a) in v.nums.iter().enumerate().take(4) {
                    c[k] = a.base(local).clamp(0.0, 1.0);
                }
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    ui.add_sized([96.0, 18.0], egui::Label::new(&label).truncate()).on_hover_text(&hover);
                    if ui.color_edit_button_rgba_unmultiplied(&mut c).changed() {
                        for (k, a) in v.nums.iter_mut().enumerate().take(4) {
                            a.set(local, c[k]);
                        }
                        res.changed = true;
                    }
                });
            }
            _ if info.kind == 8 => {
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    ui.add_sized([96.0, 18.0], egui::Label::new(&label).truncate()).on_hover_text(&hover);
                    res.changed |= ui.text_edit_singleline(&mut v.text).changed();
                });
            }
            _ => {
                let lo = info.min.max(-1.0e6) as f32;
                let hi = info.max.min(1.0e6) as f32;
                let (lo, hi) = if hi > lo { (lo, hi) } else { (-1000.0, 1000.0) };
                let speed = ((hi - lo) / 300.0).clamp(0.001, 10.0);
                let n = v.nums.len();
                for (k, a) in v.nums.iter_mut().enumerate() {
                    let l = if n > 1 { format!("{label} {}", ["X", "Y", "Z", "W"][k.min(3)]) } else { label.clone() };
                    res.merge(anim_row(ui, &l, a, local, lo..=hi, speed, ""));
                }
            }
        }
    }
    res
}
