//! Extra windows: undocked panels (as separate OS windows), the After
//! Effects–style Keyframe Editor, the LUT Creator, the Particle Creator and
//! the floating Audio Mixer.

use super::designers::wheel;
use super::widgets::{section, slider_row};
use super::{App, Mode, theme};
use crate::config::UiPrefs;
use crate::grading::{LutGrade, eval_curve, looks};
use crate::img::Img;
use crate::keyframe::{Anim, Easing};
use crate::model::*;
use crate::particles::ParticleSystem;
use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Stroke, TextureHandle, pos2, vec2};
use rayon::prelude::*;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

fn window_icon() -> Arc<egui::IconData> {
    static ICON: OnceLock<Arc<egui::IconData>> = OnceLock::new();
    ICON.get_or_init(|| Arc::new(crate::desktop::icon_data(128))).clone()
}

// ------------------------------------------------------------------ undocked panels

type Flag = fn(&mut UiPrefs) -> &mut bool;

/// Show a panel in its own native window. Closing the window (or "Dock")
/// puts the panel back into the main window.
fn panel_window(app: &mut App, ctx: &egui::Context, key: &str, title: &str, size: [f32; 2], flag: Flag, body: fn(&mut App, &mut egui::Ui)) {
    if !*flag(&mut app.config.ui) {
        return;
    }
    let vid = egui::ViewportId::from_hash_of(("motionsmith-panel", key));
    let builder = egui::ViewportBuilder::default()
        .with_title(format!("{title} — Motionsmith"))
        .with_app_id(crate::desktop::APP_ID)
        .with_inner_size(size)
        .with_min_inner_size([320.0, 200.0])
        .with_icon(window_icon());
    ctx.show_viewport_immediate(vid, builder, |ui, _class| {
        let mut dock = false;
        egui::Panel::top(("panel-head", key)).frame(egui::Frame::new().fill(theme::bg0()).inner_margin(egui::Margin::symmetric(8, 4))).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(title).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("🗖 Dock back").on_hover_text("Put this panel back into the main window").clicked() {
                        dock = true;
                    }
                });
            });
        });
        egui::CentralPanel::default().frame(egui::Frame::new().fill(theme::bg1()).inner_margin(egui::Margin::same(6))).show(ui, |ui| body(app, ui));
        // keyboard shortcuts also work while this window has focus
        let ctx2 = ui.ctx().clone();
        app.shortcuts(&ctx2);
        if dock || ui.ctx().input(|i| i.viewport().close_requested()) {
            *flag(&mut app.config.ui) = false;
        }
    });
}

pub fn undocked_panels(app: &mut App, ctx: &egui::Context) {
    if app.mode != Mode::Edit {
        return;
    }
    panel_window(app, ctx, "library", "Library", [520.0, 640.0], |u| &mut u.undock_library, |app, ui| super::library::show(app, ui));
    panel_window(app, ctx, "inspector", "Properties", [380.0, 720.0], |u| &mut u.undock_inspector, |app, ui| super::inspector::show(app, ui));
    panel_window(app, ctx, "preview", "Monitor", [960.0, 600.0], |u| &mut u.undock_preview, |app, ui| super::preview::show(app, ui));
    panel_window(app, ctx, "timeline", "Timeline", [1400.0, 520.0], |u| &mut u.undock_timeline, |app, ui| super::timeline::show(app, ui));
    panel_window(app, ctx, "mixer", "Audio Mixer", [640.0, 420.0], |u| &mut u.undock_mixer, |app, ui| super::library::mixer_room(app, ui));
    panel_window(app, ctx, "scopes", "Scopes", [520.0, 360.0], |u| &mut u.undock_scopes, |app, ui| super::scopes::show(app, ui));
    panel_window(app, ctx, "subtitles", "Subtitles", [520.0, 620.0], |u| &mut u.undock_subtitles, |app, ui| super::subtitles::show(app, ui));
}

/// Small "pop out" button for panel headers.
pub fn undock_button(ui: &mut egui::Ui, flag: &mut bool, what: &str) {
    let (icon, tip) = if *flag { ("🗖", format!("Dock the {what} back")) } else { ("🗗", format!("Open the {what} in its own window")) };
    if ui.add(egui::Button::new(icon).small()).on_hover_text(tip).clicked() {
        *flag = !*flag;
    }
}

// ------------------------------------------------------------------ keyframe editor

#[derive(Default)]
pub struct KeyframeEditor {
    pub open: bool,
    lanes: KfLanes,
}
/// State of a keyframe lanes + value graph widget.
#[derive(Default)]
pub struct KfLanes {
    pub animated_only: bool,
    sel: Option<(usize, usize)>,
    pub graph: bool,
    drag: Option<(usize, usize)>,
}

/// After Effects-style keyframe lanes with an optional value graph for a list
/// of properties. `local` / `dur` are in the properties' own time; returns a
/// time to seek to.
pub(super) fn kf_lanes(ui: &mut egui::Ui, st: &mut KfLanes, props: &mut [(String, &mut Anim)], local: f64, dur: f64, fps: f64) -> Option<f64> {
    let mut seek: Option<f64> = None;
    let dur = dur.max(1e-3);
    // selected key controls
    if let Some((pi, ki)) = st.sel {
        if let Some((name, a)) = props.get_mut(pi) {
            if ki < a.keys.len() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{name} — key at {:.2}s", a.keys[ki].t)).color(theme::ORANGE));
                    ui.label("Value");
                    ui.add(egui::DragValue::new(&mut a.keys[ki].v).speed(0.1));
                    ui.label("Interpolation");
                    egui::ComboBox::from_id_salt("kfe-ease").selected_text(a.keys[ki].easing.label()).show_ui(ui, |ui| {
                        for e in Easing::ALL {
                            ui.selectable_value(&mut a.keys[ki].easing, e, e.label());
                        }
                    });
                    if ui.button("🗑 Delete key").clicked() {
                        a.keys.remove(ki);
                        st.sel = None;
                    }
                });
            } else {
                st.sel = None;
            }
        }
    }
    ui.separator();
    let label_w = 260.0;
    let row_h = 22.0;
    let graph_h = if st.graph { 170.0 } else { 0.0 };
    egui::ScrollArea::vertical().max_height((ui.available_height() - graph_h - 8.0).max(80.0)).auto_shrink([false, false]).show(ui, |ui| {
        let full_w = ui.available_width();
        let lane_w = (full_w - label_w - 8.0).max(100.0);
        // ruler
        let (rr, rresp) = ui.allocate_exact_size(vec2(full_w, 20.0), Sense::click_and_drag());
        let lane_x0 = rr.min.x + label_w;
        let tx = |t: f64| lane_x0 + (t / dur) as f32 * lane_w;
        let p = ui.painter();
        p.rect_filled(Rect::from_min_max(pos2(lane_x0, rr.min.y), rr.max), 2.0, theme::bg0());
        let steps = 10;
        for i in 0..=steps {
            let t = dur * i as f64 / steps as f64;
            let x = tx(t);
            p.line_segment([pos2(x, rr.max.y - 6.0), pos2(x, rr.max.y)], Stroke::new(1.0, theme::text_dim()));
            p.text(pos2(x + 2.0, rr.min.y + 2.0), egui::Align2::LEFT_TOP, format!("{:.1}", t), egui::FontId::monospace(9.5), theme::text_dim());
        }
        if (rresp.clicked() || rresp.dragged()) && rresp.interact_pointer_pos().map(|p| p.x >= lane_x0).unwrap_or(false) {
            let px = rresp.interact_pointer_pos().unwrap().x;
            seek = Some(((px - lane_x0) / lane_w).clamp(0.0, 1.0) as f64 * dur);
        }
        let phx = tx(local);
        for (pi, (name, a)) in props.iter_mut().enumerate() {
            if st.animated_only && !a.animated() {
                continue;
            }
            let (row, _) = ui.allocate_exact_size(vec2(full_w, row_h), Sense::hover());
            let lane = Rect::from_min_max(pos2(lane_x0, row.min.y + 1.0), pos2(lane_x0 + lane_w, row.max.y - 1.0));
            let p = ui.painter().clone();
            let selected_row = st.sel.map(|s| s.0) == Some(pi);
            p.rect_filled(lane, 2.0, if selected_row { theme::bg3() } else { theme::bg0() });
            if a.animated() && a.keys.len() >= 2 {
                // span bar between first and last key, like AE
                let (k0, k1) = (a.keys[0].t, a.keys[a.keys.len() - 1].t);
                p.rect_filled(Rect::from_min_max(pos2(tx(k0), lane.center().y - 2.0), pos2(tx(k1), lane.center().y + 2.0)), 1.0, theme::accent_dim());
            }
            // label + stopwatch + value
            let mut lui = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(row.min, pos2(lane_x0 - 6.0, row.max.y))));
            lui.horizontal(|ui| {
                let sw = RichText::new("⏱").color(if a.animated() { theme::accent() } else { theme::text_dim() });
                if ui.add(egui::Button::new(sw).frame(false)).on_hover_text("Stopwatch").clicked() {
                    a.toggle_stopwatch(local);
                }
                ui.add_sized([150.0, 18.0], egui::Label::new(RichText::new(name.as_str()).size(11.5)).truncate());
                let mut v = a.base(local);
                if ui.add(egui::DragValue::new(&mut v).speed(0.1).max_decimals(2)).changed() {
                    a.set(local, v);
                }
            });
            // lane interaction
            let lresp = ui.interact(lane, ui.scope_id().with(("kfl", pi)), Sense::click_and_drag());
            for (ki, k) in a.keys.iter().enumerate() {
                let x = tx(k.t);
                let y = lane.center().y;
                let sel = st.sel == Some((pi, ki));
                let col = if sel { Color32::WHITE } else if k.easing == Easing::Hold { Color32::from_rgb(230, 80, 80) } else if k.easing == Easing::Linear { theme::ORANGE } else { Color32::from_rgb(120, 200, 255) };
                let pts = vec![pos2(x, y - 6.0), pos2(x + 6.0, y), pos2(x, y + 6.0), pos2(x - 6.0, y)];
                p.add(egui::Shape::convex_polygon(pts, col, Stroke::new(1.0, Color32::BLACK)));
            }
            if let Some(pos) = lresp.interact_pointer_pos() {
                let hit = a.keys.iter().position(|k| (tx(k.t) - pos.x).abs() < 7.0);
                if lresp.drag_started() {
                    if let Some(ki) = hit {
                        st.drag = Some((pi, ki));
                        st.sel = Some((pi, ki));
                    }
                }
                if lresp.dragged() {
                    if let Some((dpi, dki)) = st.drag {
                        if dpi == pi && dki < a.keys.len() {
                            let t = ((pos.x - lane_x0) / lane_w).clamp(0.0, 1.0) as f64 * dur;
                            let t = (t * fps).round() / fps;
                            a.keys[dki].t = t;
                            // keep keys sorted and follow the dragged one
                            let moved = a.keys[dki];
                            a.keys.sort_by(|x, y| x.t.partial_cmp(&y.t).unwrap());
                            let ni = a.keys.iter().position(|k| *k == moved).unwrap_or(dki);
                            st.drag = Some((pi, ni));
                            st.sel = Some((pi, ni));
                        }
                    }
                }
                if lresp.clicked() {
                    match hit {
                        Some(ki) => st.sel = Some((pi, ki)),
                        None => seek = Some(((pos.x - lane_x0) / lane_w).clamp(0.0, 1.0) as f64 * dur),
                    }
                }
                if lresp.double_clicked() && hit.is_none() {
                    let t = (((pos.x - lane_x0) / lane_w).clamp(0.0, 1.0) as f64 * dur * fps).round() / fps;
                    let v = a.eval(t);
                    a.set_key(t, v);
                }
                if lresp.secondary_clicked() {
                    if let Some(ki) = hit {
                        a.keys.remove(ki);
                        st.sel = None;
                    }
                }
            }
            if lresp.drag_stopped() {
                st.drag = None;
            }
            p.line_segment([pos2(phx, lane.min.y), pos2(phx, lane.max.y)], Stroke::new(1.0, theme::PLAYHEAD));
        }
    });
    // value graph of the selected property
    if st.graph {
        let (gr, gresp) = ui.allocate_exact_size(vec2(ui.available_width(), 160.0), Sense::click_and_drag());
        let p = ui.painter();
        p.rect_filled(gr, 4.0, theme::bg0());
        let Some((pi, _)) = st.sel.or_else(|| props.iter().position(|(_, a)| a.animated()).map(|i| (i, 0))) else {
            p.text(gr.center(), egui::Align2::CENTER_CENTER, "Select a keyframe to see its property graph", egui::FontId::proportional(13.0), theme::text_dim());
            return seek;
        };
        let (name, a) = &mut props[pi];
        let n = 200;
        let vals: Vec<f32> = (0..=n).map(|i| a.eval(dur * i as f64 / n as f64)).collect();
        let (mut lo, mut hi) = vals.iter().fold((f32::MAX, f32::MIN), |(l, h), v| (l.min(*v), h.max(*v)));
        for k in &a.keys {
            lo = lo.min(k.v);
            hi = hi.max(k.v);
        }
        if (hi - lo).abs() < 1e-3 {
            lo -= 1.0;
            hi += 1.0;
        }
        let pad = (hi - lo) * 0.1;
        let (lo, hi) = (lo - pad, hi + pad);
        let to = |t: f64, v: f32| pos2(gr.min.x + (t / dur) as f32 * gr.width(), gr.max.y - (v - lo) / (hi - lo) * gr.height());
        let line: Vec<Pos2> = vals.iter().enumerate().map(|(i, v)| to(dur * i as f64 / n as f64, *v)).collect();
        p.add(egui::Shape::line(line, Stroke::new(2.0, theme::accent())));
        for k in &a.keys {
            p.circle_filled(to(k.t, k.v), 5.0, theme::ORANGE);
        }
        p.text(gr.min + vec2(6.0, 4.0), egui::Align2::LEFT_TOP, format!("{name}   ({lo:.1} … {hi:.1})"), egui::FontId::proportional(11.0), theme::text_dim());
        let phx = to(local, 0.0).x;
        p.line_segment([pos2(phx, gr.min.y), pos2(phx, gr.max.y)], Stroke::new(1.0, theme::PLAYHEAD));
        // drag key values / times in the graph
        if let Some(pos) = gresp.interact_pointer_pos() {
            if gresp.drag_started() {
                if let Some(ki) = a.keys.iter().position(|k| to(k.t, k.v).distance(pos) < 9.0) {
                    st.drag = Some((pi, ki));
                    st.sel = Some((pi, ki));
                }
            }
            if gresp.dragged() {
                if let Some((dpi, dki)) = st.drag {
                    if dpi == pi && dki < a.keys.len() {
                        let v = lo + (gr.max.y - pos.y) / gr.height() * (hi - lo);
                        a.keys[dki].v = v;
                    }
                }
            }
        }
        if gresp.drag_stopped() {
            st.drag = None;
        }
    }
    seek
}


/// Every animatable property of a clip, in display order.
fn clip_props(c: &mut Clip) -> Vec<(String, &mut Anim)> {
    let mut v: Vec<(String, &mut Anim)> = Vec::new();
    for (name, a) in c.transform.anims_mut() {
        v.push((format!("Transform › {name}"), a));
    }
    for e in c.effects.iter_mut() {
        let label = e.kind.label();
        let defs = e.kind.params();
        for (i, a) in e.params.iter_mut().enumerate() {
            v.push((format!("{label} › {}", defs.get(i).map(|d| d.name).unwrap_or("?")), a));
        }
    }
    for (mi, m) in c.masks.iter_mut().enumerate() {
        let names = ["X", "Y", "Width", "Height", "Rotation", "Feather", "Expansion", "Opacity"];
        let mname = format!("Mask {} ({})", mi + 1, m.name);
        for (a, n) in m.anims_mut().into_iter().zip(names) {
            v.push((format!("{mname} › {n}"), a));
        }
    }
    v.push(("Audio › Volume (dB)".into(), &mut c.audio.volume));
    v.push(("Audio › Pan".into(), &mut c.audio.pan));
    v
}

pub fn keyframe_editor(app: &mut App, ctx: &egui::Context) {
    if !app.kf_editor.open {
        return;
    }
    let mut open = true;
    let fps = app.fps();
    let playhead = app.playhead;
    let mut seek: Option<f64> = None;
    egui::Window::new("📈 Keyframe Editor").open(&mut open).default_size([980.0, 420.0]).resizable(true).show(ctx, |ui| {
        let ed = &mut app.kf_editor;
        let Some(id) = app.selection.first().copied() else {
            ui.label(RichText::new("Select a clip on the timeline to see its keyframes.").color(theme::text_dim()));
            return;
        };
        let Some(c) = app.project.clip_mut(id) else { return };
        let (start, dur) = (c.start, c.duration.max(1e-3));
        let local = (playhead - start).clamp(0.0, dur);
        ui.horizontal(|ui| {
            ui.label(RichText::new(&c.name).strong());
            ui.label(RichText::new(format!("{} long • playhead {}", crate::model::timecode(dur, fps), crate::model::timecode(local, fps))).color(theme::text_dim()));
            ui.separator();
            ui.checkbox(&mut ed.lanes.animated_only, "Animated only");
            ui.toggle_value(&mut ed.lanes.graph, "📈 Value graph");
        });
        let mut props = clip_props(c);
        if let Some(t) = kf_lanes(ui, &mut ed.lanes, &mut props, local, dur, fps) {
            seek = Some(start + t);
        }
        ui.label(RichText::new("Click a lane to move the playhead, double-click to add a key, drag keys to retime, right-click a key to delete. Colours: orange = linear, blue = eased, red = hold.").small().color(theme::text_dim()));
    });
    if let Some(t) = seek {
        app.stop();
        app.seek(t);
    }
    app.kf_editor.open = open;
}

// ------------------------------------------------------------------ LUT creator

pub struct LutCreator {
    pub open: bool,
    grade: LutGrade,
    name: String,
    size: usize,
    split: f32,
    curve_ch: usize,
    source: Option<Arc<Img>>,
    tex: Option<TextureHandle>,
    last: Option<(LutGrade, usize, f32)>,
    msg: Option<String>,
    drag_pt: Option<usize>,
}

impl Default for LutCreator {
    fn default() -> Self {
        Self {
            open: false,
            grade: LutGrade::default(),
            name: "My Look".into(),
            size: 33,
            split: 0.5,
            curve_ch: 0,
            source: None,
            tex: None,
            last: None,
            msg: None,
            drag_pt: None,
        }
    }
}

fn lut_dir() -> std::path::PathBuf {
    crate::config::config_dir().join("luts")
}

fn sanitize(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' { c } else { '_' }).collect();
    let t = t.trim().to_string();
    if t.is_empty() { "look".into() } else { t }
}

fn curve_editor(ui: &mut egui::Ui, pts: &mut Vec<[f32; 2]>, col: Color32, drag: &mut Option<usize>) {
    let size = ui.available_width().min(260.0);
    let (r, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click_and_drag());
    let p = ui.painter();
    p.rect_filled(r, 4.0, theme::bg0());
    for i in 1..4 {
        let k = i as f32 / 4.0;
        p.line_segment([pos2(r.min.x + k * r.width(), r.min.y), pos2(r.min.x + k * r.width(), r.max.y)], Stroke::new(1.0, Color32::from_white_alpha(14)));
        p.line_segment([pos2(r.min.x, r.min.y + k * r.height()), pos2(r.max.x, r.min.y + k * r.height())], Stroke::new(1.0, Color32::from_white_alpha(14)));
    }
    p.line_segment([r.left_bottom(), r.right_top()], Stroke::new(1.0, Color32::from_white_alpha(30)));
    let to = |q: [f32; 2]| pos2(r.min.x + q[0] * r.width(), r.max.y - q[1] * r.height());
    let from = |s: Pos2| [((s.x - r.min.x) / r.width()).clamp(0.0, 1.0), ((r.max.y - s.y) / r.height()).clamp(0.0, 1.0)];
    let line: Vec<Pos2> = (0..=100).map(|i| {
        let x = i as f32 / 100.0;
        to([x, eval_curve(pts, x).clamp(0.0, 1.0)])
    }).collect();
    p.add(egui::Shape::line(line, Stroke::new(2.0, col)));
    for q in pts.iter() {
        p.circle_filled(to(*q), 5.0, Color32::WHITE);
        p.circle_stroke(to(*q), 5.0, Stroke::new(1.0, Color32::BLACK));
    }
    if let Some(pos) = resp.interact_pointer_pos() {
        let hit = pts.iter().position(|q| to(*q).distance(pos) < 9.0);
        if resp.drag_started() {
            *drag = hit.or_else(|| {
                let q = from(pos);
                let i = pts.partition_point(|p| p[0] < q[0]);
                pts.insert(i, q);
                Some(i)
            });
        }
        if resp.dragged() {
            if let Some(i) = *drag {
                if i < pts.len() {
                    let mut q = from(pos);
                    let n = pts.len();
                    // end points stay at the edges horizontally
                    if i == 0 {
                        q[0] = 0.0;
                    } else if i == n - 1 {
                        q[0] = 1.0;
                    } else {
                        q[0] = q[0].clamp(pts[i - 1][0] + 0.01, pts[i + 1][0] - 0.01);
                    }
                    pts[i] = q;
                }
            }
        }
        if resp.secondary_clicked() {
            if let Some(i) = hit {
                if i > 0 && i + 1 < pts.len() {
                    pts.remove(i);
                }
            }
        }
    }
    if resp.drag_stopped() {
        *drag = None;
    }
    resp.on_hover_text("Drag to add / move points, right-click a point to remove it");
}

pub fn lut_creator(app: &mut App, ctx: &egui::Context) {
    if !app.lut.open {
        return;
    }
    let mut open = true;
    let mut apply_to_clip: Option<std::path::PathBuf> = None;
    let frame_now = app.last_frame.clone();
    egui::Window::new("🌈 LUT Creator").open(&mut open).default_size([1040.0, 640.0]).resizable(true).show(ctx, |ui| {
        let lc = &mut app.lut;
        if lc.source.is_none() {
            lc.source = frame_now.clone().map(|f| {
                let w = 640usize.min(f.w);
                let h = (f.h * w / f.w.max(1)).max(1);
                Arc::new(f.resized(w, h))
            });
        }
        ui.horizontal_top(|ui| {
            // ---------------- controls
            ui.vertical(|ui| {
                ui.set_width(390.0);
                egui::ScrollArea::vertical().id_salt("lutc").max_height(560.0).show(ui, |ui| {
                    let g = &mut lc.grade;
                    ui.horizontal(|ui| {
                        ui.menu_button("Looks", |ui| {
                            for (n, l) in looks() {
                                if ui.button(n).clicked() {
                                    *g = l;
                                    lc.name = n.to_string();
                                    ui.close();
                                }
                            }
                        });
                        if ui.button("Reset").clicked() {
                            *g = LutGrade::default();
                        }
                    });
                    section(ui, "Basic", true, |ui| {
                        slider_row(ui, "Exposure", &mut g.exposure, -3.0..=3.0, " st");
                        slider_row(ui, "Contrast", &mut g.contrast, 0.3..=2.0, "");
                        slider_row(ui, "Pivot", &mut g.pivot, 0.0..=1.0, "");
                        slider_row(ui, "Saturation", &mut g.saturation, 0.0..=2.0, "");
                        slider_row(ui, "Vibrance", &mut g.vibrance, -100.0..=100.0, "");
                        slider_row(ui, "Temperature", &mut g.temperature, -100.0..=100.0, "");
                        slider_row(ui, "Tint", &mut g.tint, -100.0..=100.0, "");
                        slider_row(ui, "Hue rotate", &mut g.hue, -180.0..=180.0, "°");
                        slider_row(ui, "Fade", &mut g.fade, 0.0..=100.0, "");
                    });
                    section(ui, "Color Wheels", true, |ui| {
                        ui.horizontal(|ui| {
                            for (title, arr, m, range) in [("Lift", &mut g.lift, &mut g.lift_m, 0.5f32), ("Gamma", &mut g.gamma, &mut g.gamma_m, 0.5), ("Gain", &mut g.gain, &mut g.gain_m, 1.0)] {
                                ui.vertical(|ui| {
                                    if let Some(v) = wheel(ui, title, *arr, range, 110.0) {
                                        *arr = v;
                                    }
                                    ui.add(egui::DragValue::new(m).range(-range..=range).speed(0.002).prefix("master "));
                                });
                            }
                        });
                    });
                    section(ui, "Split Toning", false, |ui| {
                        ui.horizontal(|ui| {
                            if let Some(v) = wheel(ui, "Shadows", g.shadow_tint, 1.0, 120.0) {
                                g.shadow_tint = v;
                            }
                            if let Some(v) = wheel(ui, "Highlights", g.highlight_tint, 1.0, 120.0) {
                                g.highlight_tint = v;
                            }
                        });
                        slider_row(ui, "Balance", &mut g.split_balance, -100.0..=100.0, "");
                    });
                    section(ui, "Curves", true, |ui| {
                        ui.horizontal(|ui| {
                            for (i, n) in ["Master", "Red", "Green", "Blue"].iter().enumerate() {
                                ui.selectable_value(&mut lc.curve_ch, i, *n);
                            }
                            if ui.small_button("Reset curve").clicked() {
                                g.curves[lc.curve_ch] = vec![[0.0, 0.0], [1.0, 1.0]];
                            }
                        });
                        let col = [Color32::WHITE, Color32::from_rgb(255, 90, 90), Color32::from_rgb(90, 230, 120), Color32::from_rgb(90, 150, 255)][lc.curve_ch];
                        curve_editor(ui, &mut g.curves[lc.curve_ch], col, &mut lc.drag_pt);
                    });
                });
            });
            ui.separator();
            // ---------------- preview
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Preview").strong());
                    if ui.button("Use current frame").on_hover_text("Grab the frame shown in the monitor").clicked() {
                        lc.source = None;
                        lc.last = None;
                    }
                    ui.label("Before / after");
                    ui.add(egui::Slider::new(&mut lc.split, 0.0..=1.0).show_value(false));
                });
                let src = lc.source.clone().unwrap_or_else(|| Arc::new(sample_img()));
                let key = (lc.grade.clone(), src.w, lc.split);
                if lc.last.as_ref() != Some(&key) || lc.tex.is_none() {
                    let g = lc.grade.clone();
                    let split_x = (lc.split * src.w as f32) as usize;
                    let mut out = (*src).clone();
                    let w = out.w;
                    out.px.par_chunks_mut(w).for_each(|row| {
                        for (x, p) in row.iter_mut().enumerate() {
                            if x < split_x || p[3] <= 1e-6 {
                                continue;
                            }
                            let a = p[3];
                            let o = g.apply([p[0] / a, p[1] / a, p[2] / a]);
                            *p = [o[0] * a, o[1] * a, o[2] * a, a];
                        }
                    });
                    if split_x > 0 && split_x < w {
                        for y in 0..out.h {
                            out.px[y * w + split_x] = [1.0, 1.0, 1.0, 1.0];
                        }
                    }
                    let ci = egui::ColorImage::from_rgba_premultiplied([out.w, out.h], &out.to_rgba8_premul());
                    match &mut lc.tex {
                        Some(t) => t.set(ci, egui::TextureOptions::LINEAR),
                        None => lc.tex = Some(ui.ctx().load_texture("lut-preview", ci, egui::TextureOptions::LINEAR)),
                    }
                    lc.last = Some(key);
                }
                if let Some(t) = &lc.tex {
                    let w = ui.available_width().min(640.0);
                    ui.add(egui::Image::new((t.id(), vec2(w, w / t.aspect_ratio()))));
                }
                ui.label(RichText::new("Left of the line: original • right: graded").small().color(theme::text_dim()));
                ui.add_space(8.0);
                egui::Grid::new("lut-save").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                    ui.label("Name");
                    ui.text_edit_singleline(&mut lc.name);
                    ui.end_row();
                    ui.label("LUT size");
                    ui.horizontal(|ui| {
                        for s in [17usize, 33, 65] {
                            ui.selectable_value(&mut lc.size, s, format!("{s}³"));
                        }
                    });
                    ui.end_row();
                });
                ui.horizontal(|ui| {
                    let save_to = |lc: &mut LutCreator, path: &std::path::Path| -> bool {
                        let _ = std::fs::create_dir_all(path.parent().unwrap_or(std::path::Path::new(".")));
                        match std::fs::write(path, lc.grade.to_cube(lc.size, &lc.name)) {
                            Ok(()) => {
                                crate::grading::forget_lut(path);
                                lc.msg = Some(format!("✔ Saved {}", path.display()));
                                true
                            }
                            Err(e) => {
                                lc.msg = Some(format!("Save failed: {e}"));
                                false
                            }
                        }
                    };
                    if ui.add(egui::Button::new(RichText::new("Apply to selected clip").strong()).fill(theme::accent_dim())).clicked() {
                        let path = lut_dir().join(format!("{}.cube", sanitize(&lc.name)));
                        if save_to(lc, &path) {
                            apply_to_clip = Some(path);
                        }
                    }
                    if ui.button("💾 Save to my LUTs").clicked() {
                        let path = lut_dir().join(format!("{}.cube", sanitize(&lc.name)));
                        save_to(lc, &path);
                    }
                    if ui.button("Export .cube…").clicked() {
                        if let Some(p) = rfd::FileDialog::new().add_filter("3D LUT", &["cube"]).set_file_name(format!("{}.cube", sanitize(&lc.name))).save_file() {
                            save_to(lc, &p);
                        }
                    }
                });
                if let Some(m) = &lc.msg {
                    ui.label(RichText::new(m).small().color(theme::accent()));
                }
                // saved LUT library
                let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(lut_dir())
                    .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().map(|e| e == "cube").unwrap_or(false)).collect())
                    .unwrap_or_default();
                files.sort();
                if !files.is_empty() {
                    ui.add_space(6.0);
                    ui.label(RichText::new("My LUTs").strong());
                    egui::ScrollArea::vertical().id_salt("lutlib").max_height(110.0).show(ui, |ui| {
                        for f in files {
                            ui.horizontal(|ui| {
                                ui.label(f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
                                if ui.small_button("Apply to clip").clicked() {
                                    apply_to_clip = Some(f.clone());
                                }
                            });
                        }
                    });
                }
            });
        });
    });
    if let Some(path) = apply_to_clip {
        match app.selection.first().copied() {
            Some(id) => {
                // reuse an existing LUT effect with the same file, otherwise add one
                let existing = app.project.clip(id).and_then(|c| c.effects.iter().position(|e| e.kind == crate::effects::EffectKind::Lut && e.file.as_deref() == Some(path.as_path())));
                if existing.is_none() {
                    app.apply_effect(crate::effects::EffectKind::Lut, Some(id));
                    if let Some(e) = app.project.clip_mut(id).and_then(|c| c.effects.last_mut()) {
                        e.file = Some(path.clone());
                    }
                }
                app.last_req = 0; // force a re-render with the fresh LUT
                app.notify(format!("LUT applied: {}", path.display()));
            }
            None => app.notify_err("Select a clip to apply the LUT to"),
        }
    }
    app.lut.open = open;
}

// ------------------------------------------------------------------ particle creator window

pub struct ParticleCreator {
    pub open: bool,
    pub ps: ParticleSystem,
    playing: bool,
    t: f32,
    loop_len: f32,
    last: Option<Instant>,
    bg: usize,
    tex: Option<TextureHandle>,
}

impl Default for ParticleCreator {
    fn default() -> Self {
        Self { open: false, ps: crate::particles::presets()[0].1.clone(), playing: true, t: 0.0, loop_len: 5.0, last: None, bg: 0, tex: None }
    }
}

pub fn particle_creator(app: &mut App, ctx: &egui::Context) {
    if !app.pcreator.open {
        return;
    }
    let mut open = true;
    let mut add = false;
    let mut update_sel = false;
    let mut load_sel = false;
    let frame_now = app.last_frame.clone();
    egui::Window::new("💫 Particle Creator").open(&mut open).default_size([1060.0, 640.0]).resizable(true).show(ctx, |ui| {
        let pc = &mut app.pcreator;
        // advance time
        let now = Instant::now();
        if pc.playing {
            if let Some(l) = pc.last {
                pc.t += now.duration_since(l).as_secs_f32();
                if pc.t > pc.loop_len {
                    pc.t = 0.0;
                }
            }
            ui.ctx().request_repaint();
        }
        pc.last = Some(now);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                let w = 560usize;
                let h = 315usize;
                let mut bg = match pc.bg {
                    1 => frame_now.as_ref().map(|f| f.resized(w, h)).unwrap_or_else(|| Img::filled(w, h, [0.0, 0.0, 0.0, 1.0])),
                    2 => {
                        let mut c = Img::new(w, h);
                        for y in 0..h {
                            for x in 0..w {
                                let v = if ((x / 16) + (y / 16)) % 2 == 0 { 0.32 } else { 0.22 };
                                c.px[y * w + x] = [v, v, v, 1.0];
                            }
                        }
                        c
                    }
                    _ => Img::filled(w, h, [0.02, 0.02, 0.04, 1.0]),
                };
                let im = pc.ps.render(pc.t, w, h, w as f32 / 1920.0, 1920.0, 1080.0);
                crate::img::composite(&mut bg, &im, crate::img::BlendMode::Normal, 1.0);
                let ci = egui::ColorImage::from_rgba_premultiplied([w, h], &bg.to_rgba8_premul());
                match &mut pc.tex {
                    Some(t) => t.set(ci, egui::TextureOptions::LINEAR),
                    None => pc.tex = Some(ui.ctx().load_texture("pc-preview", ci, egui::TextureOptions::LINEAR)),
                }
                if let Some(t) = &pc.tex {
                    ui.add(egui::Image::new((t.id(), vec2(w as f32, h as f32))));
                }
                ui.horizontal(|ui| {
                    if ui.button(if pc.playing { "⏸" } else { "▶" }).clicked() {
                        pc.playing = !pc.playing;
                    }
                    if ui.button("⏮").on_hover_text("Restart").clicked() {
                        pc.t = 0.0;
                    }
                    ui.add(egui::Slider::new(&mut pc.t, 0.0..=pc.loop_len).suffix(" s"));
                    ui.label("Loop");
                    ui.add(egui::DragValue::new(&mut pc.loop_len).range(0.5..=60.0).speed(0.1).suffix(" s"));
                });
                ui.horizontal(|ui| {
                    ui.label("Background");
                    ui.selectable_value(&mut pc.bg, 0, "Dark");
                    ui.selectable_value(&mut pc.bg, 1, "Current frame");
                    ui.selectable_value(&mut pc.bg, 2, "Checker");
                    ui.label(RichText::new(format!("{} particles", pc.ps.simulate(pc.t, 1920.0, 1080.0).len())).color(theme::text_dim()));
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add(egui::Button::new(RichText::new("➕ Add to timeline at playhead").strong()).fill(theme::accent_dim())).clicked() {
                        add = true;
                    }
                    if ui.button("Update selected particle clip").clicked() {
                        update_sel = true;
                    }
                    if ui.button("Load from selected clip").clicked() {
                        load_sel = true;
                    }
                });
            });
            ui.separator();
            ui.vertical(|ui| {
                egui::ScrollArea::vertical().id_salt("pcs").max_height(580.0).show(ui, |ui| {
                    let t = pc.t as f64;
                    super::designers::particle_designer(ui, &mut pc.ps, t, &mut app.config.particle_presets);
                });
            });
        });
    });
    let sel_particles = app.selection.first().copied().filter(|id| matches!(app.project.clip(*id).map(|c| &c.source), Some(ClipSource::Particles(_))));
    if add {
        let t = app.playhead;
        let tr = app.selected_video_track();
        let ps = app.pcreator.ps.clone();
        let d = 6.0f64.max(app.config.edit.title_duration);
        app.add_clip_source("Particles", ClipSource::Particles(ps), tr, t, d);
    }
    if update_sel {
        match sel_particles {
            Some(id) => {
                if let Some(c) = app.project.clip_mut(id) {
                    c.source = ClipSource::Particles(app.pcreator.ps.clone());
                }
            }
            None => app.notify_err("Select a particle clip on the timeline first"),
        }
    }
    if load_sel {
        if let Some(ClipSource::Particles(ps)) = sel_particles.and_then(|id| app.project.clip(id)).map(|c| c.source.clone()) {
            app.pcreator.ps = ps;
        } else {
            app.notify_err("Select a particle clip on the timeline first");
        }
    }
    app.pcreator.open = open;
}

/// Window menu entries.
pub fn window_menu(app: &mut App, ui: &mut egui::Ui) {
    use super::dock::{self, Pane};
    ui.label(RichText::new("Panels").small().color(theme::text_dim()));
    for p in Pane::ALL {
        let mut v = dock::is_visible(app, p);
        if ui.checkbox(&mut v, p.name()).changed() {
            dock::set_visible(app, p, v);
        }
    }
    ui.separator();
    ui.label(RichText::new("Separate windows (movable to other screens)").small().color(theme::text_dim()));
    for p in Pane::ALL {
        let mut popped = *p.popped(&mut app.config.ui);
        if ui.checkbox(&mut popped, format!("🗗 {}", p.name())).changed() {
            if popped {
                app.dock_closed.retain(|x| *x != p);
            }
            *p.popped(&mut app.config.ui) = popped;
        }
    }
    if ui.button("🗖 Dock all windows back").clicked() {
        for p in Pane::ALL {
            *p.popped(&mut app.config.ui) = false;
        }
        ui.close();
    }
    ui.separator();
    ui.menu_button("Workspace layout", |ui| {
        for (i, name) in dock::LAYOUTS.iter().enumerate() {
            if ui.button(*name).clicked() {
                app.pending_layout = Some(i);
                ui.close();
            }
        }
    });
    ui.separator();
    ui.label(RichText::new("Tools").small().color(theme::text_dim()));
    ui.checkbox(&mut app.kf_editor.open, "📈 Keyframe Editor");
    ui.checkbox(&mut app.lut.open, "🌈 LUT Creator");
    ui.checkbox(&mut app.pcreator.open, "💫 Particle Creator");
    ui.checkbox(&mut app.tcreator.open, "🔀 Transition Creator");
    ui.separator();
    ui.label(RichText::new("Tip: drag a tab to any edge to dock it there, or out of the window to give it its own window.").small().color(theme::text_dim()));
}

pub(super) fn sample_img() -> Img {
    let (w, h) = (640usize, 360usize);
    let mut im = Img::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let u = x as f32 / w as f32;
            let v = y as f32 / h as f32;
            // sky, sun, hills and a skin-tone strip for judging colour
            let sun = ((u - 0.7).powi(2) * 3.2 + (v - 0.3).powi(2)).sqrt() < 0.12;
            let hill = v > 0.62 + 0.06 * (u * 8.0).sin();
            let mut c = [0.25 + 0.4 * v, 0.45 + 0.3 * (1.0 - v), 0.85 - 0.2 * v];
            if sun {
                c = [1.0, 0.85, 0.55];
            }
            if hill {
                c = [0.2 + 0.1 * u, 0.45 - 0.1 * v, 0.15];
            }
            if v > 0.9 {
                c = [u, u, u];
            }
            if (0.82..0.9).contains(&v) {
                c = [0.85 * (0.4 + u * 0.6), 0.62 * (0.4 + u * 0.6), 0.5 * (0.4 + u * 0.6)];
            }
            im.px[y * w + x] = [c[0], c[1], c[2], 1.0];
        }
    }
    im
}
