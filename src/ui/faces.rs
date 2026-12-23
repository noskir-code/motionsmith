//! Faces tab of the clip Properties: find the people in a video clip, then
//! blur one of them, the ones you pick, or everybody except the ones you pick.

use super::widgets::slider_row;
use super::{App, theme};
use crate::faces::{AnalyseOptions, BlurStyle, FaceBlur, FaceJob, FaceMode};
use crate::model::*;
use eframe::egui::{self, Color32, RichText, Stroke, TextureHandle};
use std::collections::HashMap;
use std::sync::mpsc::Receiver;

const THUMB: usize = 64;

pub struct FacesState {
    pub job: Option<FaceJob>,
    rate: f64,
    threshold: f32,
    /// (clip, analysis rev, person) → thumbnail
    thumbs: HashMap<(Id, u64, u32), TextureHandle>,
    thumb_job: Option<((Id, u64), Receiver<Vec<(u32, Vec<u8>)>>)>,
    /// Draw the face boxes over the Monitor.
    pub boxes: bool,
    /// Person under the mouse in the list (highlighted in the Monitor).
    hovered: Option<u32>,
}

impl Default for FacesState {
    fn default() -> Self {
        FacesState { job: None, rate: 10.0, threshold: 0.6, thumbs: HashMap::new(), thumb_job: None, boxes: true, hovered: None }
    }
}

/// Move finished analysis results into their clip.
pub fn poll(app: &mut App) {
    if let Some((key, rx)) = &app.faces.thumb_job {
        if let Ok(v) = rx.try_recv() {
            let key = *key;
            for (pid, rgba) in v {
                let img = egui::ColorImage::from_rgba_unmultiplied([THUMB, THUMB], &rgba);
                let tex = app.egui_ctx.load_texture(format!("face-{}-{}-{pid}", key.0, key.1), img, egui::TextureOptions::LINEAR);
                app.faces.thumbs.insert((key.0, key.1, pid), tex);
            }
            app.faces.thumb_job = None;
        }
    }
    let Some(job) = &app.faces.job else { return };
    let (done, result, error) = {
        let mut s = job.state.lock();
        (s.done, s.result.take(), s.error.take())
    };
    if !done {
        app.egui_ctx.request_repaint_after(std::time::Duration::from_millis(100));
        return;
    }
    let cid = job.clip;
    app.faces.job = None;
    match (result, error) {
        (Some((people, step, still)), _) => {
            let n = people.len();
            if let Some(c) = app.project.clip_mut(cid) {
                let fb = c.face_blur.get_or_insert_with(FaceBlur::default);
                fb.people = people;
                fb.step = step;
                fb.still = still;
                fb.rev = new_id();
                fb.one = fb.people.first().map(|p| p.id);
                fb.picked.clear();
                if fb.mode == FaceMode::Selected && n == 1 {
                    fb.picked.push(1);
                }
                // screenshots: MOTIONSMITH_SHOT_FACES=<mode 1..3>:<ids>
                if let Ok(v) = std::env::var("MOTIONSMITH_SHOT_FACES") {
                    let (m, ids) = v.split_once(':').unwrap_or((&v, ""));
                    let ids: Vec<u32> = ids.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                    fb.mode = match m {
                        "1" => FaceMode::One,
                        "3" => FaceMode::AllExcept,
                        _ => FaceMode::Selected,
                    };
                    fb.one = ids.first().copied().or(fb.one);
                    fb.picked = ids;
                }
            }
            if n == 0 {
                app.notify_err("No faces found in this clip");
            } else {
                app.notify(format!("Found {n} {} — choose whose face to hide in the Faces tab", if n == 1 { "person" } else { "people" }));
            }
        }
        (_, Some(e)) if e == "cancelled" => app.notify("Face analysis cancelled"),
        (_, e) => app.notify_err(format!("Face analysis failed: {}", e.unwrap_or_default())),
    }
}

/// Start analysing the faces of clip `id`.
pub fn analyse(app: &mut App, id: Id) {
    let Some(c) = app.project.clip(id) else { return };
    let Some(m) = c.media_id().and_then(|m| app.project.media(m)) else { return };
    if !m.has_video {
        return app.notify_err("Face blur needs a video or picture clip");
    }
    let still = m.kind == MediaKind::Image || m.fps <= 0.0;
    let (a, b) = (c.source_time(c.start), c.source_time(c.end()));
    let range = (a.min(b).max(0.0), a.max(b).min(m.duration.max(0.0)));
    let opt = AnalyseOptions { rate: app.faces.rate, threshold: app.faces.threshold };
    app.faces.job = Some(FaceJob::start(id, m.path.clone(), still, range, m.natural_size().0, opt));
}

/// Inspector tab.
pub fn tab(app: &mut App, ui: &mut egui::Ui, id: Id) {
    let Some(clip) = app.project.clip(id).cloned() else { return };
    let media = clip.media_id().and_then(|m| app.project.media(m)).cloned();
    let Some(media) = media.filter(|m| m.has_video) else {
        ui.label(RichText::new("Face blur works on video and picture clips.").color(theme::text_dim()));
        return;
    };
    ui.label(RichText::new("Find the people in this clip, then choose whose face to hide. Faces are followed as they move and recognised again after cuts.").small().color(theme::text_dim()));
    ui.add_space(4.0);

    // ------------------------------------------------ analysis
    let running_here = app.faces.job.as_ref().map(|j| j.clip == id).unwrap_or(false);
    if let Some(job) = &app.faces.job {
        let (p, status) = {
            let s = job.state.lock();
            (s.progress, s.status.clone())
        };
        if running_here {
            ui.add(egui::ProgressBar::new(p).show_percentage().desired_width(ui.available_width() - 8.0));
            ui.horizontal(|ui| {
                ui.label(RichText::new(status).small());
                if ui.button("Cancel").clicked() {
                    job.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            });
        } else {
            ui.label(RichText::new("Another clip is being analysed…").small().color(theme::ORANGE));
        }
    }
    let has_people = clip.face_blur.as_ref().map(|f| !f.people.is_empty()).unwrap_or(false);
    let still = media.kind == MediaKind::Image || media.fps <= 0.0;
    egui::CollapsingHeader::new(RichText::new(if has_people { "Analysis" } else { "Find faces" }).strong()).id_salt("faces-analysis").default_open(!has_people).show(ui, |ui| {
        if !still {
            ui.horizontal(|ui| {
                ui.add_sized([96.0, 18.0], egui::Label::new("Precision"));
                for (r, name, tip) in [(5.0, "Fast", "5 looks per second"), (10.0, "Normal", "10 looks per second"), (25.0, "Precise", "25 looks per second — for fast motion")] {
                    if ui.selectable_label(app.faces.rate == r, name).on_hover_text(tip).clicked() {
                        app.faces.rate = r;
                    }
                }
            });
        }
        ui.horizontal(|ui| {
            ui.add_sized([96.0, 18.0], egui::Label::new("Sensitivity"));
            let mut s = (1.0 - app.faces.threshold) * 100.0;
            if ui.add(egui::Slider::new(&mut s, 10.0..=70.0).suffix(" %")).on_hover_text("Higher finds smaller / turned faces but may mistake other things for faces").changed() {
                app.faces.threshold = 1.0 - s / 100.0;
            }
        });
        ui.horizontal(|ui| {
            let label = if has_people { "🔄 Analyse again" } else { "🔍 Find faces" };
            if ui.add_enabled(app.faces.job.is_none(), egui::Button::new(RichText::new(label).strong())).clicked() {
                analyse(app, id);
            }
            if has_people {
                ui.label(RichText::new("resets the choices below").small().color(theme::text_dim()));
            }
        });
        let note = if crate::faces::models_ready() {
            "Runs on this computer — nothing is uploaded."
        } else {
            "Runs on this computer — nothing is uploaded. The face models (38 MB, OpenCV Zoo) are downloaded once from Hugging Face."
        };
        ui.label(RichText::new(note).small().color(theme::text_dim()));
    });

    let Some(mut fb) = clip.face_blur.clone() else { return };
    if fb.people.is_empty() {
        if !running_here {
            ui.label(RichText::new("No faces found. Try a higher sensitivity.").color(theme::ORANGE));
        }
        return;
    }
    ui.add_space(6.0);

    // ------------------------------------------------ mode
    ui.checkbox(&mut fb.enabled, RichText::new("Hide faces").strong());
    ui.add_enabled_ui(fb.enabled, |ui| {
        for m in FaceMode::ALL {
            ui.radio_value(&mut fb.mode, m, m.label());
        }
        let hint = match fb.mode {
            FaceMode::One => "Click the person to blur.",
            FaceMode::Selected => "Tick the people to blur. Everyone else stays visible.",
            FaceMode::AllExcept => "Tick the people to keep visible. Every other face is blurred — including people found later.",
        };
        ui.label(RichText::new(hint).small().color(theme::text_dim()));
        if fb.mode != FaceMode::One {
            ui.horizontal(|ui| {
                if ui.small_button("Tick all").clicked() {
                    fb.picked = fb.people.iter().map(|p| p.id).collect();
                }
                if ui.small_button("Untick all").clicked() {
                    fb.picked.clear();
                }
            });
        }
        ui.add_space(4.0);

        // ------------------------------------------------ people
        ensure_thumbs(app, &clip, &media, &fb);
        let local_now = app.playhead;
        let src_now = clip.source_time(local_now);
        let mut seek_to: Option<f64> = None;
        app.faces.hovered = None;
        for i in 0..fb.people.len() {
            let pid = fb.people[i].id;
            let blurred = fb.blurs(pid);
            let on_screen = clip.contains(local_now) && fb.people[i].at(src_now, fb.step, fb.still).is_some();
            let frame = egui::Frame::new()
                .fill(if blurred { Color32::from_rgba_unmultiplied(230, 80, 60, 28) } else { Color32::from_gray(34) })
                .stroke(Stroke::new(1.0, if on_screen { theme::accent() } else { Color32::from_gray(60) }))
                .corner_radius(4.0)
                .inner_margin(4.0);
            let r = frame.show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let key = (id, fb.rev, pid);
                    let resp = match app.faces.thumbs.get(&key) {
                        Some(t) => ui.add(egui::Image::new(t).fit_to_exact_size(egui::vec2(48.0, 48.0)).corner_radius(4.0).sense(egui::Sense::click())),
                        None => {
                            let (r, _) = ui.allocate_exact_size(egui::vec2(48.0, 48.0), egui::Sense::click());
                            ui.painter().rect_filled(r, 4.0, Color32::from_gray(45));
                            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, "…", egui::FontId::proportional(14.0), Color32::from_gray(140));
                            r_resp(ui, r)
                        }
                    };
                    if resp.clicked() {
                        toggle(&mut fb, pid);
                    }
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            match fb.mode {
                                FaceMode::One => {
                                    if ui.radio(fb.one == Some(pid), "").clicked() {
                                        fb.one = Some(pid);
                                    }
                                }
                                _ => {
                                    let mut t = fb.picked.contains(&pid);
                                    let label = if fb.mode == FaceMode::Selected { "Blur" } else { "Keep" };
                                    if ui.checkbox(&mut t, label).changed() {
                                        toggle(&mut fb, pid);
                                    }
                                }
                            }
                            ui.add(egui::TextEdit::singleline(&mut fb.people[i].name).desired_width(110.0));
                        });
                        ui.horizontal(|ui| {
                            let p = &fb.people[i];
                            ui.label(RichText::new(format!("{:.1} s on screen", p.seconds(fb.step).min(clip.duration * clip.speed.abs().max(0.01)))).small().color(theme::text_dim()));
                            if !fb.still && ui.small_button("⏵ Go to").on_hover_text("Move the playhead to this person's best shot").clicked() {
                                seek_to = Some(p.best.t);
                            }
                            ui.label(RichText::new(if blurred { "hidden" } else { "visible" }).small().color(if blurred { theme::ORANGE } else { theme::text_dim() }));
                        });
                    });
                });
            });
            if r.response.contains_pointer() {
                app.faces.hovered = Some(pid);
            }
        }
        if let Some(src_t) = seek_to {
            // source second → timeline
            let local = if clip.reverse { clip.duration - (src_t - clip.source_in) / clip.speed } else { (src_t - clip.source_in) / clip.speed };
            app.stop();
            app.seek(clip.start + local.clamp(0.0, (clip.duration - 1e-3).max(0.0)));
        }

        // ------------------------------------------------ look
        ui.add_space(6.0);
        ui.label(RichText::new("Look").strong());
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            ui.add_sized([96.0, 18.0], egui::Label::new("Style"));
            for s in BlurStyle::ALL {
                ui.selectable_value(&mut fb.style, s, s.label());
            }
        });
        if fb.style == BlurStyle::Solid {
            super::widgets::color_row(ui, "Colour", &mut fb.color);
        } else {
            slider_row(ui, "Strength", &mut fb.strength, 0.0..=100.0, " %");
        }
        slider_row(ui, "Grow", &mut fb.expand, 0.0..=150.0, " %");
        slider_row(ui, "Soft edge", &mut fb.feather, 0.0..=100.0, " %");
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            ui.checkbox(&mut app.faces.boxes, "Show face boxes in the Monitor");
        });
    });
    ui.add_space(8.0);
    let mut remove = false;
    if ui.button("✖ Remove face blur").clicked() {
        remove = true;
    }
    if let Some(c) = app.project.clip_mut(id) {
        if remove {
            c.face_blur = None;
        } else if c.face_blur.as_ref() != Some(&fb) {
            c.face_blur = Some(fb);
        }
    }
}

fn r_resp(ui: &egui::Ui, r: egui::Rect) -> egui::Response {
    ui.interact(r, ui.scope_id().with(("face-thumb", r.min.x as i32, r.min.y as i32)), egui::Sense::click())
}

fn toggle(fb: &mut FaceBlur, pid: u32) {
    match fb.mode {
        FaceMode::One => fb.one = Some(pid),
        _ => {
            if let Some(i) = fb.picked.iter().position(|&x| x == pid) {
                fb.picked.remove(i);
            } else {
                fb.picked.push(pid);
            }
        }
    }
}

fn ensure_thumbs(app: &mut App, clip: &Clip, media: &MediaItem, fb: &FaceBlur) {
    let key = (clip.id, fb.rev);
    if app.faces.thumb_job.is_some() || fb.people.iter().all(|p| app.faces.thumbs.contains_key(&(key.0, key.1, p.id))) {
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let path = media.path.clone();
    let still = fb.still;
    let want: Vec<(u32, crate::faces::FaceSample)> = fb.people.iter().map(|p| (p.id, p.best)).collect();
    let ctx = app.egui_ctx.clone();
    std::thread::spawn(move || {
        let _ = tx.send(crate::faces::thumbnails(&path, still, &want, THUMB));
        ctx.request_repaint();
    });
    app.faces.thumb_job = Some((key, rx));
}

/// Face boxes over the Monitor for the selected clip.
pub fn monitor_overlay(app: &App, painter: &egui::Painter, map: &super::designers::LayerMap, c: &Clip, t: f64) {
    let Some(fb) = &c.face_blur else { return };
    if !app.faces.boxes || !c.contains(t) {
        return;
    }
    let src_t = c.source_time(t);
    for p in &fb.people {
        let Some(r) = p.at(src_t, fb.step, fb.still) else { continue };
        let blurred = fb.enabled && fb.blurs(p.id);
        let hot = app.faces.hovered == Some(p.id);
        let col = if hot { Color32::WHITE } else if blurred { theme::ORANGE } else { Color32::from_rgb(90, 200, 120) };
        let pts = [[r[0], r[1]], [r[0] + r[2], r[1]], [r[0] + r[2], r[1] + r[3]], [r[0], r[1] + r[3]], [r[0], r[1]]].map(|q| map.to_screen(q));
        painter.add(egui::Shape::line(pts.to_vec(), Stroke::new(3.0, Color32::from_black_alpha(150))));
        painter.add(egui::Shape::line(pts.to_vec(), Stroke::new(if hot { 2.5 } else { 1.5 }, col)));
        let label = format!("{}{}", p.name, if blurred { " · hidden" } else { "" });
        let at = pts[0] - egui::vec2(0.0, 3.0);
        painter.text(at + egui::vec2(1.0, 1.0), egui::Align2::LEFT_BOTTOM, &label, egui::FontId::proportional(12.0), Color32::BLACK);
        painter.text(at, egui::Align2::LEFT_BOTTOM, &label, egui::FontId::proportional(12.0), col);
    }
}
