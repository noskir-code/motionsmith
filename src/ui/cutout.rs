//! Background tab of the clip Properties: remove the background behind a
//! subject (like a green screen without the green screen).

use super::widgets::slider_row;
use super::{App, theme};
use crate::cutout::{Background, CutModel, Cutout, CutoutJob};
use crate::model::*;
use eframe::egui::{self, Color32, Pos2, RichText, Stroke};

#[derive(Default)]
pub struct CutoutState {
    pub job: Option<CutoutJob>,
    /// Drawing the subject box in the Monitor.
    pub picking: bool,
    /// Drag start (source-relative) while drawing.
    drag: Option<[f32; 2]>,
}

/// Move a finished analysis into its clip.
pub fn poll(app: &mut App) {
    let Some(job) = &app.cutout.job else { return };
    let (done, result, error) = {
        let mut s = job.state.lock();
        (s.done, s.result.take(), s.error.take())
    };
    if !done {
        app.egui_ctx.request_repaint_after(std::time::Duration::from_millis(100));
        return;
    }
    let cid = job.clip;
    app.cutout.job = None;
    match (result, error) {
        (Some(key), _) => {
            if let Some(c) = app.project.clip_mut(cid) {
                let cut = c.cutout.get_or_insert_with(Cutout::default);
                cut.key = key;
                cut.enabled = true;
            }
            app.notify("Background removed — change how it looks in Properties ▸ Background");
        }
        (_, Some(e)) if e == "cancelled" => app.notify("Background removal cancelled"),
        (_, e) => app.notify_err(format!("Background removal failed: {}", e.unwrap_or_default())),
    }
}

/// Start analysing clip `id` with its current settings.
pub fn analyse(app: &mut App, id: Id) {
    let Some(c) = app.project.clip(id) else { return };
    let Some(m) = c.media_id().and_then(|m| app.project.media(m)) else { return };
    if !m.has_video {
        return app.notify_err("Background removal needs a video or picture clip");
    }
    let still = m.kind == MediaKind::Image || m.fps <= 0.0;
    let (a, b) = (c.source_time(c.start), c.source_time(c.end()));
    let range = (a.min(b).max(0.0), a.max(b).min(m.duration.max(0.0)));
    let cut = c.cutout.clone().unwrap_or_default();
    app.cutout.picking = false;
    app.cutout.job = Some(CutoutJob::start(id, m.path.clone(), still, m.fps, range, cut));
}

/// Inspector tab.
pub fn tab(app: &mut App, ui: &mut egui::Ui, id: Id) {
    let Some(clip) = app.project.clip(id).cloned() else { return };
    let Some(media) = clip.media_id().and_then(|m| app.project.media(m)).cloned().filter(|m| m.has_video) else {
        ui.label(RichText::new("Background removal works on video and picture clips.").color(theme::text_dim()));
        return;
    };
    let still = media.kind == MediaKind::Image || media.fps <= 0.0;
    let mut cut = clip.cutout.clone().unwrap_or_default();
    ui.label(
        RichText::new("Cut the subject out of its background, like a green screen without the green screen. Put the clip on a track above the new background.")
            .small()
            .color(theme::text_dim()),
    );
    ui.add_space(4.0);

    // ------------------------------------------------ analysis job
    let running_here = app.cutout.job.as_ref().map(|j| j.clip == id).unwrap_or(false);
    if let Some(job) = &app.cutout.job {
        let (p, stage) = {
            let s = job.state.lock();
            (s.progress, s.stage.clone())
        };
        if running_here {
            ui.add(egui::ProgressBar::new(p).show_percentage().desired_width(ui.available_width() - 8.0));
            ui.horizontal(|ui| {
                ui.label(RichText::new(stage).small());
                if ui.button("Cancel").clicked() {
                    job.cancel();
                }
            });
        } else {
            ui.label(RichText::new("Another clip is being analysed…").small().color(theme::ORANGE));
        }
    }

    // ------------------------------------------------ subject
    ui.label(RichText::new("Subject").strong());
    ui.horizontal(|ui| {
        ui.add_space(22.0);
        if ui.radio(cut.pick.is_none(), "Main subject of the picture").clicked() {
            cut.pick = None;
            app.cutout.picking = false;
        }
    });
    ui.horizontal(|ui| {
        ui.add_space(22.0);
        if ui.radio(cut.pick.is_some() || app.cutout.picking, "The one I draw a box around").clicked() && cut.pick.is_none() {
            app.cutout.picking = true;
        }
    });
    if cut.pick.is_some() || app.cutout.picking {
        ui.horizontal(|ui| {
            ui.add_space(44.0);
            let label = if app.cutout.picking { "✏ Drawing… drag over the subject in the Monitor" } else { "✏ Draw the box again" };
            if ui.add(egui::Button::selectable(app.cutout.picking, label)).clicked() {
                app.cutout.picking = !app.cutout.picking;
            }
        });
        if let (Some(_), false) = (cut.pick, still) {
            ui.horizontal(|ui| {
                ui.add_space(44.0);
                let at = clip.start + (cut.pick_t - clip.source_time(clip.start)).max(0.0);
                ui.label(RichText::new(format!("Box drawn at {}", crate::model::timecode(at.max(clip.start), app.fps()))).small().color(theme::text_dim()));
                if ui.small_button("⏵ Go there").clicked() {
                    app.seek(at);
                }
            });
        }
        ui.horizontal(|ui| {
            ui.add_space(44.0);
            ui.label(RichText::new("It is followed through the whole clip, even in a crowd.").small().color(theme::text_dim()));
        });
    }
    ui.horizontal(|ui| {
        ui.add_space(22.0);
        ui.add_sized([96.0, 18.0], egui::Label::new("Model"));
        egui::ComboBox::from_id_salt("cut-model").selected_text(cut.model.label()).show_ui(ui, |ui| {
            for m in CutModel::ALL {
                ui.selectable_value(&mut cut.model, m, m.label());
            }
        });
    });
    let analysed = cut.key != 0 && crate::cutout::mattes(cut.key).is_some();
    ui.horizontal(|ui| {
        ui.add_space(22.0);
        let label = if analysed { "🔄 Remove background again" } else { "✂ Remove background" };
        let ready = !(app.cutout.picking && cut.pick.is_none());
        if ui.add_enabled(app.cutout.job.is_none() && ready, egui::Button::new(RichText::new(label).strong()).fill(theme::accent_dim())).clicked() {
            if let Some(c) = app.project.clip_mut(id) {
                c.cutout = Some(cut.clone());
            }
            analyse(app, id);
        }
    });
    let note = if cut.model.ready() {
        "Runs on this computer — nothing is uploaded.".to_string()
    } else {
        format!("Runs on this computer — nothing is uploaded. The model ({}) is downloaded once from GitHub.", if cut.model == CutModel::Fast { "4.6 MB" } else { "44 MB" })
    };
    ui.horizontal(|ui| {
        ui.add_space(22.0);
        ui.label(RichText::new(note).small().color(theme::text_dim()));
    });
    if cut.key != 0 && !analysed && !running_here {
        ui.label(RichText::new("The analysis isn't on this computer any more (cache cleared?). Remove the background again.").small().color(theme::ORANGE));
    }

    // ------------------------------------------------ look
    if analysed {
        ui.add_space(6.0);
        ui.checkbox(&mut cut.enabled, RichText::new("Remove background").strong());
        ui.add_enabled_ui(cut.enabled, |ui| {
            ui.horizontal(|ui| {
                ui.add_space(22.0);
                ui.add_sized([96.0, 18.0], egui::Label::new("Background"));
                egui::ComboBox::from_id_salt("cut-bg").width(220.0).selected_text(cut.background.label()).show_ui(ui, |ui| {
                    for b in Background::ALL {
                        ui.selectable_value(&mut cut.background, b, b.label());
                    }
                });
            });
            match cut.background {
                Background::Color => {
                    super::widgets::color_row(ui, "Colour", &mut cut.color);
                }
                Background::Blur => {
                    slider_row(ui, "Blur", &mut cut.blur, 1.0..=100.0, "");
                }
                _ => {}
            }
            ui.add_space(4.0);
            ui.label(RichText::new("Edges").strong());
            ui.horizontal(|ui| {
                ui.add_space(22.0);
                ui.checkbox(&mut cut.refine, "Snap to the picture (hair, fingers)");
            });
            slider_row(ui, "Shrink / grow", &mut cut.choke, -20.0..=20.0, "");
            slider_row(ui, "Soft edge", &mut cut.feather, 0.0..=100.0, " %");
            ui.horizontal(|ui| {
                ui.add_space(22.0);
                ui.checkbox(&mut cut.show_matte, "Show the matte (white = kept)");
            });
        });
        ui.add_space(8.0);
    }
    let mut remove = false;
    if (analysed || clip.cutout.is_some()) && ui.button("✖ Remove background removal").clicked() {
        remove = true;
        app.cutout.picking = false;
    }
    if let Some(c) = app.project.clip_mut(id) {
        if remove {
            c.cutout = None;
        } else if c.cutout.as_ref() != Some(&cut) && (clip.cutout.is_some() || cut != Cutout::default()) {
            c.cutout = Some(cut);
        }
    }
}

/// Subject box over the Monitor; drawing it while picking.
pub fn monitor_overlay(app: &mut App, ui: &mut egui::Ui, resp: &egui::Response, painter: &egui::Painter, map: &super::designers::LayerMap, c: &Clip, t: f64) {
    let src_t = c.source_time(t);
    let green = Color32::from_rgb(90, 220, 120);
    let draw_box = |r: [f32; 4], col: Color32, label: &str| {
        let pts: Vec<Pos2> = [[r[0], r[1]], [r[0] + r[2], r[1]], [r[0] + r[2], r[1] + r[3]], [r[0], r[1] + r[3]], [r[0], r[1]]].into_iter().map(|q| map.to_screen(q)).collect();
        painter.add(egui::Shape::line(pts.clone(), Stroke::new(3.5, Color32::from_black_alpha(150))));
        painter.add(egui::Shape::dashed_line(&pts, Stroke::new(1.8, col), 6.0, 4.0));
        let at = pts[0] - egui::vec2(0.0, 3.0);
        painter.text(at + egui::vec2(1.0, 1.0), egui::Align2::LEFT_BOTTOM, label, egui::FontId::proportional(12.0), Color32::BLACK);
        painter.text(at, egui::Align2::LEFT_BOTTOM, label, egui::FontId::proportional(12.0), col);
    };
    if app.cutout.picking {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        let pos = resp.interact_pointer_pos().map(|p| {
            let q = map.to_layer(p);
            [q[0].clamp(0.0, 1.0), q[1].clamp(0.0, 1.0)]
        });
        if resp.drag_started() {
            app.cutout.drag = pos;
        }
        if let (Some(a), Some(b)) = (app.cutout.drag, pos) {
            let r = [a[0].min(b[0]), a[1].min(b[1]), (a[0] - b[0]).abs(), (a[1] - b[1]).abs()];
            draw_box(r, Color32::WHITE, "Subject");
            if resp.drag_stopped() {
                app.cutout.drag = None;
                if r[2] > 0.01 && r[3] > 0.01 {
                    app.cutout.picking = false;
                    if let Some(cm) = app.project.clip_mut(c.id) {
                        let cut = cm.cutout.get_or_insert_with(Cutout::default);
                        cut.pick = Some(r);
                        cut.pick_t = src_t;
                    }
                    app.notify("Subject picked — press “Remove background” in Properties");
                }
            }
        } else {
            let hint = "Drag a box around the subject";
            let at = map.to_screen([0.5, 0.06]);
            painter.text(at + egui::vec2(1.0, 1.0), egui::Align2::CENTER_TOP, hint, egui::FontId::proportional(15.0), Color32::BLACK);
            painter.text(at, egui::Align2::CENTER_TOP, hint, egui::FontId::proportional(15.0), Color32::WHITE);
        }
        return;
    }
    // the picked box, at the frame it was drawn on
    if let Some(cut) = &c.cutout
        && let Some(r) = cut.pick
        && (src_t - cut.pick_t).abs() < 0.5 / app.fps().max(1.0)
    {
        draw_box(r, green, "Subject");
    }
}
