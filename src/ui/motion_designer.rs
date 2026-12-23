//! Motion Designer: build motion graphics from animated shape / text layers
//! (keyframes, trim paths, repeaters) with a live preview.

use super::widgets::{RowResult, anim_row, color_row, section, slider_row};
use super::{App, theme};
use crate::img::Img;
use crate::model::ClipSource;
use crate::motion::{MgLayer, MgShape, MotionGraphic, Repeater};
use eframe::egui::{self, RichText, TextureHandle, vec2};
use std::time::Instant;

/// Built-in presets followed by the user's templates.
pub fn motion_preset(i: usize, user: &[(String, MotionGraphic)]) -> Option<(String, MotionGraphic)> {
    let built = crate::motion::presets();
    if i < built.len() {
        let (n, m) = &built[i];
        return Some((n.to_string(), m.clone()));
    }
    user.get(i - built.len()).cloned()
}

pub fn motion_preset_count(user: &[(String, MotionGraphic)]) -> usize {
    crate::motion::presets().len() + user.len()
}

fn drag(ui: &mut egui::Ui, label: &str, v: &mut f32, range: std::ops::RangeInclusive<f32>, speed: f32, suffix: &str) -> bool {
    ui.horizontal(|ui| {
        ui.add_space(22.0);
        ui.add_sized([96.0, 18.0], egui::Label::new(label).truncate());
        ui.add(egui::DragValue::new(v).range(range).speed(speed).suffix(suffix).max_decimals(2)).changed()
    })
    .inner
}

fn shape_params(ui: &mut egui::Ui, shape: &mut MgShape) -> bool {
    let mut ch = false;
    match shape {
        MgShape::Rect { w, h, radius } => {
            ch |= drag(ui, "Width", w, 1.0..=8000.0, 2.0, " px");
            ch |= drag(ui, "Height", h, 1.0..=8000.0, 2.0, " px");
            ch |= drag(ui, "Corner radius", radius, 0.0..=2000.0, 0.5, " px");
        }
        MgShape::Ellipse { w, h } => {
            ch |= drag(ui, "Width", w, 1.0..=8000.0, 2.0, " px");
            ch |= drag(ui, "Height", h, 1.0..=8000.0, 2.0, " px");
        }
        MgShape::Star { points, inner, outer } => {
            ui.horizontal(|ui| {
                ui.add_space(22.0);
                ui.add_sized([96.0, 18.0], egui::Label::new("Points"));
                ch |= ui.add(egui::DragValue::new(points).range(2..=48)).changed();
            });
            ch |= drag(ui, "Inner radius", inner, 0.0..=4000.0, 1.0, " px");
            ch |= drag(ui, "Outer radius", outer, 1.0..=4000.0, 1.0, " px");
        }
        MgShape::Polygon { sides, radius } => {
            ui.horizontal(|ui| {
                ui.add_space(22.0);
                ui.add_sized([96.0, 18.0], egui::Label::new("Sides"));
                ch |= ui.add(egui::DragValue::new(sides).range(3..=24)).changed();
            });
            ch |= drag(ui, "Radius", radius, 1.0..=4000.0, 1.0, " px");
        }
        MgShape::Line { length, thickness } => {
            ch |= drag(ui, "Length", length, 1.0..=8000.0, 2.0, " px");
            ch |= drag(ui, "Thickness", thickness, 0.5..=500.0, 0.5, " px");
        }
        MgShape::Ring { radius, thickness } => {
            ch |= drag(ui, "Radius", radius, 1.0..=4000.0, 1.0, " px");
            ch |= drag(ui, "Thickness", thickness, 0.5..=1000.0, 0.5, " px");
        }
        MgShape::Icon { icon, size } => {
            ui.horizontal(|ui| {
                ui.add_space(22.0);
                ui.add_sized([96.0, 18.0], egui::Label::new("Icon"));
                egui::ComboBox::from_id_salt("mg-icon").selected_text(icon.label()).height(400.0).show_ui(ui, |ui| {
                    for i in crate::motion::MgIcon::ALL {
                        ch |= ui.selectable_value(icon, i, i.label()).changed();
                    }
                });
            });
            ch |= drag(ui, "Size", size, 4.0..=4000.0, 1.0, " px");
        }
        MgShape::Text { text, size, bold } => {
            ui.horizontal(|ui| {
                ui.add_space(22.0);
                ch |= ui.add(egui::TextEdit::singleline(text).desired_width(220.0)).changed();
            });
            ch |= drag(ui, "Size", size, 4.0..=800.0, 0.5, " px");
            ui.horizontal(|ui| {
                ui.add_space(22.0);
                ch |= ui.checkbox(bold, "Bold").changed();
            });
        }
    }
    ch
}

/// The full motion-graphic editor (used by the Motion Designer window and
/// the inspector's Source tab). `local` is the time inside the graphic.
pub fn motion_editor(ui: &mut egui::Ui, mg: &mut MotionGraphic, local: f64, sel: &mut usize, templates: &mut Vec<(String, MotionGraphic)>) -> RowResult {
    let mut res = RowResult::default();
    ui.horizontal(|ui| {
        ui.menu_button(RichText::new("✨ Presets").strong(), |ui| {
            for i in 0..motion_preset_count(templates) {
                if let Some((name, m)) = motion_preset(i, templates) {
                    if ui.button(&name).clicked() {
                        *mg = m;
                        *sel = 0;
                        res.changed = true;
                        ui.close();
                    }
                }
            }
        });
        if ui.button("💾 Save as template").clicked() {
            let n = format!("My Motion {}", templates.len() + 1);
            templates.push((n, mg.clone()));
        }
        if !templates.is_empty() {
            ui.menu_button("🗑 Templates", |ui| {
                let mut del = None;
                for (i, (n, _)) in templates.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(n).desired_width(140.0));
                        if ui.small_button("✖").clicked() {
                            del = Some(i);
                        }
                    });
                }
                if let Some(i) = del {
                    templates.remove(i);
                }
            });
        }
    });
    section(ui, "Composition", true, |ui| {
        res.changed |= slider_row(ui, "Length", &mut mg.duration, 0.2..=30.0, " s");
        res.changed |= color_row(ui, "Background", &mut mg.background);
        res.changed |= loop_row(ui, "mg-loop", "On the timeline", &mut mg.looping, "Loop: the graphic starts over every Length seconds for as long as the clip lasts.");
    });

    // ---- layer list
    section(ui, "Layers", true, |ui| {
        ui.horizontal(|ui| {
            ui.menu_button("➕ Add layer", |ui| {
                for s in MgShape::defaults() {
                    if ui.button(s.label()).clicked() {
                        let mut l = MgLayer::new(s);
                        l.end = mg.duration.max(60.0);
                        mg.layers.push(l);
                        *sel = mg.layers.len() - 1;
                        res.changed = true;
                        ui.close();
                    }
                }
            });
            let n = mg.layers.len();
            if n > 0 {
                *sel = (*sel).min(n - 1);
                if ui.small_button("⬆").on_hover_text("Move up (drawn later = on top)").clicked() && *sel + 1 < n {
                    mg.layers.swap(*sel, *sel + 1);
                    *sel += 1;
                    res.changed = true;
                }
                if ui.small_button("⬇").on_hover_text("Move down").clicked() && *sel > 0 {
                    mg.layers.swap(*sel, *sel - 1);
                    *sel -= 1;
                    res.changed = true;
                }
                if ui.small_button("Duplicate").clicked() {
                    let mut l = mg.layers[*sel].clone();
                    l.name = format!("{} copy", l.name);
                    mg.layers.insert(*sel + 1, l);
                    *sel += 1;
                    res.changed = true;
                }
                if ui.small_button("✖ Delete").clicked() {
                    mg.layers.remove(*sel);
                    *sel = sel.saturating_sub(1);
                    res.changed = true;
                }
            }
        });
        // top layer first, like After Effects
        for i in (0..mg.layers.len()).rev() {
            let l = &mut mg.layers[i];
            ui.horizontal(|ui| {
                res.changed |= ui.checkbox(&mut l.enabled, "").on_hover_text("Visible").changed();
                let txt = if l.name == l.shape.label() { l.name.clone() } else { format!("{}  ·  {}", l.name, l.shape.label()) };
                if ui.selectable_label(*sel == i, txt).clicked() {
                    *sel = i;
                }
            });
        }
    });

    let Some(l) = mg.layers.get_mut(*sel) else {
        ui.label(RichText::new("Add a layer to start designing.").color(theme::text_dim()));
        return res;
    };
    let ll = (local - l.start as f64).max(0.0);
    let start = l.start as f64;
    let mut sub = RowResult::default();
    section(ui, &format!("Layer: {}", l.name), true, |ui| {
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            ui.label("Name");
            ui.add(egui::TextEdit::singleline(&mut l.name).desired_width(160.0));
        });
        egui::ComboBox::from_id_salt("mg-shape").selected_text(l.shape.label()).show_ui(ui, |ui| {
            for s in MgShape::defaults() {
                let same = std::mem::discriminant(&s) == std::mem::discriminant(&l.shape);
                if ui.selectable_label(same, s.label()).clicked() && !same {
                    l.shape = s;
                    sub.changed = true;
                }
            }
        });
        sub.changed |= shape_params(ui, &mut l.shape);
    });
    section(ui, "Transform (keyframeable)", true, |ui| {
        if !matches!(l.shape, MgShape::Text { .. }) {
            sub.changed |= drag(ui, "Offset X", &mut l.offset[0], -4000.0..=4000.0, 1.0, " px");
            sub.changed |= drag(ui, "Offset Y", &mut l.offset[1], -4000.0..=4000.0, 1.0, " px");
        }
        sub.merge(anim_row(ui, "Position X", &mut l.x, ll, -2.0..=3.0, 0.002, ""));
        sub.merge(anim_row(ui, "Position Y", &mut l.y, ll, -2.0..=3.0, 0.002, ""));
        sub.merge(anim_row(ui, "Scale", &mut l.scale, ll, -2000.0..=2000.0, 0.5, " %"));
        sub.merge(anim_row(ui, "Rotation", &mut l.rotation, ll, -36000.0..=36000.0, 0.5, "°"));
        sub.merge(anim_row(ui, "Opacity", &mut l.opacity, ll, 0.0..=100.0, 0.5, " %"));
        sub.merge(anim_row(ui, "Trim / reveal", &mut l.trim, ll, 0.0..=100.0, 0.5, " %"));
        ui.label(RichText::new("Keyframe times are relative to the layer's start.").small().color(theme::text_dim()));
    });
    section(ui, "Fill & stroke", true, |ui| {
        sub.changed |= color_row(ui, "Fill", &mut l.fill);
        sub.changed |= color_row(ui, "Stroke", &mut l.stroke);
        sub.changed |= slider_row(ui, "Stroke width", &mut l.stroke_width, 0.0..=100.0, " px");
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            sub.changed |= ui.checkbox(&mut l.additive, "Additive blending (glow)").changed();
        });
    });
    section(ui, "Timing & loop", l.loop_keys != crate::motion::MgLoop::Off, |ui| {
        sub.changed |= drag(ui, "Start", &mut l.start, 0.0..=600.0, 0.01, " s");
        sub.changed |= drag(ui, "End", &mut l.end, 0.0..=600.0, 0.01, " s");
        sub.changed |= loop_row(ui, "mg-layer-loop", "Keyframes", &mut l.loop_keys, "Repeat this layer's animation (a bell that keeps ringing, a ticker that keeps scrolling).");
        if l.loop_keys != crate::motion::MgLoop::Off {
            let auto = l.last_key();
            sub.changed |= drag(ui, "Every", &mut l.loop_period, 0.0..=600.0, 0.01, " s");
            ui.horizontal(|ui| {
                ui.add_space(22.0);
                let msg = if l.loop_period > 0.0 { "0 s = until the last keyframe".to_string() } else { format!("0 s = until the last keyframe ({auto:.2} s)") };
                ui.label(RichText::new(msg).small().color(theme::text_dim()));
            });
        }
    });
    section(ui, "Motion path", l.path.is_some(), |ui| {
        sub.changed |= super::paths::motion_path_editor(ui, &mut l.path, "mg-layer-path", "layer");
        if l.path.is_some() {
            ui.horizontal(|ui| {
                ui.add_space(22.0);
                ui.label(RichText::new("Position 0.5, 0.5 puts the layer right on the path. With the Repeater's delay, the copies follow each other along it.").small().color(theme::text_dim()));
            });
        }
    });
    section(ui, "Repeater", l.repeater.is_some(), |ui| {
        let mut on = l.repeater.is_some();
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            if ui.checkbox(&mut on, "Repeat this layer").changed() {
                l.repeater = if on { Some(Repeater::default()) } else { None };
                sub.changed = true;
            }
        });
        if let Some(r) = l.repeater.as_mut() {
            ui.horizontal(|ui| {
                ui.add_space(22.0);
                ui.add_sized([96.0, 18.0], egui::Label::new("Copies"));
                sub.changed |= ui.add(egui::DragValue::new(&mut r.count).range(1..=200)).changed();
            });
            sub.changed |= drag(ui, "Offset X", &mut r.dx, -4000.0..=4000.0, 1.0, " px");
            sub.changed |= drag(ui, "Offset Y", &mut r.dy, -4000.0..=4000.0, 1.0, " px");
            sub.changed |= drag(ui, "Rotate each", &mut r.rotate, -360.0..=360.0, 0.5, "°");
            sub.changed |= drag(ui, "Scale each", &mut r.scale, 0.1..=3.0, 0.005, "×");
            sub.changed |= drag(ui, "Opacity each", &mut r.opacity, 0.0..=1.0, 0.005, "×");
            sub.changed |= drag(ui, "Delay each", &mut r.delay, 0.0..=5.0, 0.005, " s");
        }
    });
    if let Some(j) = sub.jump.as_mut() {
        *j += start;
    }
    res.merge(sub);
    res
}

/// Render a motion graphic onto a preview background (0 dark, 1 frame, 2 checker).
pub fn preview_img(mg: &MotionGraphic, t: f32, w: usize, h: usize, bg: usize, frame: Option<&Img>) -> Img {
    let mut out = match bg {
        1 => frame.map(|f| f.resized(w, h)).unwrap_or_else(|| crate::assets::transition_a().resized(w, h)),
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
    let im = mg.render(t, w, h, w as f32 / 1920.0, 1920.0, 1080.0);
    crate::img::composite(&mut out, &im, crate::img::BlendMode::Normal, 1.0);
    out
}

pub struct MotionDesigner {
    pub open: bool,
    pub mg: MotionGraphic,
    pub layer: usize,
    playing: bool,
    /// play the preview in a loop (otherwise it stops at the end)
    loop_preview: bool,
    t: f32,
    last: Option<Instant>,
    bg: usize,
    tex: Option<TextureHandle>,
    lanes: super::windows::KfLanes,
}

impl Default for MotionDesigner {
    fn default() -> Self {
        let mut lanes = super::windows::KfLanes::default();
        lanes.graph = true;
        Self { open: false, mg: crate::motion::presets()[0].1.clone(), layer: 0, playing: true, loop_preview: true, t: 0.0, last: None, bg: 0, tex: None, lanes }
    }
}

pub fn motion_designer(app: &mut App, ctx: &egui::Context) {
    if !app.mdesigner.open {
        return;
    }
    let mut open = true;
    let (mut add, mut update_sel, mut load_sel) = (false, false, false);
    let (mut send_tc, mut send_stinger, mut send_graph) = (false, false, false);
    let frame_now = app.current_frame();
    egui::Window::new("🎬 Motion Designer").open(&mut open).default_size([1120.0, 780.0]).resizable(true).show(ctx, |ui| {
        let md = &mut app.mdesigner;
        let now = Instant::now();
        let len = md.mg.duration.max(0.2);
        if md.playing {
            if let Some(l) = md.last {
                md.t += now.duration_since(l).as_secs_f32();
                if md.t >= len {
                    if md.loop_preview {
                        md.t %= len;
                    } else {
                        md.t = len;
                        md.playing = false;
                    }
                }
            }
            ui.ctx().request_repaint();
        }
        md.last = Some(now);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                let (w, h) = (576usize, 324usize);
                ui.set_width(w as f32);
                let im = preview_img(&md.mg, md.t, w, h, md.bg, frame_now.as_deref());
                let ci = egui::ColorImage::from_rgba_premultiplied([w, h], &im.to_rgba8_premul());
                match &mut md.tex {
                    Some(t) => t.set(ci, egui::TextureOptions::LINEAR),
                    None => md.tex = Some(ui.ctx().load_texture("md-preview", ci, egui::TextureOptions::LINEAR)),
                }
                if let Some(t) = &md.tex {
                    ui.add(egui::Image::new((t.id(), vec2(w as f32, h as f32))));
                }
                ui.horizontal(|ui| {
                    if ui.button(if md.playing { "⏸" } else { "▶" }).on_hover_text("Play / pause").clicked() {
                        if !md.playing && md.t >= len {
                            md.t = 0.0;
                        }
                        md.playing = !md.playing;
                    }
                    if ui.button("⏮").on_hover_text("Restart").clicked() {
                        md.t = 0.0;
                    }
                    ui.toggle_value(&mut md.loop_preview, "🔁 Loop").on_hover_text("Play the preview in a loop. Off: stop at the end.");
                    ui.spacing_mut().slider_width = 300.0;
                    if ui.add(egui::Slider::new(&mut md.t, 0.0..=len).fixed_decimals(2).suffix(" s")).dragged() {
                        md.playing = false;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Background");
                    ui.selectable_value(&mut md.bg, 0, "Dark");
                    ui.selectable_value(&mut md.bg, 1, "Current frame");
                    ui.selectable_value(&mut md.bg, 2, "Checker");
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add(egui::Button::new(RichText::new("➕ Add to timeline at playhead").strong()).fill(theme::accent_dim())).clicked() {
                        add = true;
                    }
                    if ui.button("Update selected clip").clicked() {
                        update_sel = true;
                    }
                    if ui.button("Load from selected clip").clicked() {
                        load_sel = true;
                    }
                });
                ui.horizontal(|ui| {
                    if ui.button("🔀 Use as transition overlay").on_hover_text("Opens the Transition Creator with this graphic drawn over the transition").clicked() {
                        send_tc = true;
                    }
                    if ui.button("🔀 Open in node graph").on_hover_text("Combine this graphic with effects, mattes and the clip in the node editor").clicked() {
                        send_graph = true;
                    }
                    if ui.button("⚡ Use as stinger").on_hover_text("Hard cut hidden behind this graphic (make sure it covers the frame at the cut point)").clicked() {
                        send_stinger = true;
                    }
                });
                ui.label(RichText::new("Tip: pause and scrub, then use ⏱ on a property to animate it at that time.").small().color(theme::text_dim()));
                ui.add_space(8.0);
                let lname = md.mg.layers.get(md.layer).map(|l| l.name.clone()).unwrap_or_default();
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("📈 Keyframes · {lname}")).strong());
                    ui.checkbox(&mut md.lanes.animated_only, "Animated only");
                    ui.toggle_value(&mut md.lanes.graph, "Value graph");
                });
                let total = md.mg.duration as f64;
                if let Some(l) = md.mg.layers.get_mut(md.layer) {
                    let start = l.start as f64;
                    let dur = (total - start).max(0.1);
                    let mut props: Vec<(String, &mut crate::keyframe::Anim)> = vec![
                        ("Position X".into(), &mut l.x),
                        ("Position Y".into(), &mut l.y),
                        ("Scale".into(), &mut l.scale),
                        ("Rotation".into(), &mut l.rotation),
                        ("Opacity".into(), &mut l.opacity),
                        ("Trim / reveal".into(), &mut l.trim),
                    ];
                    let cur = (md.t as f64 - start).max(0.0);
                    let lanes = &mut md.lanes;
                    let seek = ui
                        .allocate_ui(vec2(w as f32, 330.0), |ui| {
                            ui.set_width(w as f32);
                            super::windows::kf_lanes(ui, lanes, &mut props, cur, dur, 30.0)
                        })
                        .inner;
                    if let Some(t) = seek {
                        md.t = (start + t) as f32;
                        md.playing = false;
                    }
                }
            });
            ui.separator();
            ui.vertical(|ui| {
                egui::ScrollArea::vertical().id_salt("mds").max_height(600.0).show(ui, |ui| {
                    let r = motion_editor(ui, &mut md.mg, md.t as f64, &mut md.layer, &mut app.config.motion_templates);
                    if let Some(j) = r.jump {
                        md.t = j as f32;
                        md.playing = false;
                    }
                });
            });
        });
    });
    let sel = app.selection.first().copied().filter(|id| matches!(app.project.clip(*id).map(|c| &c.source), Some(ClipSource::MotionGraphic(_))));
    if add {
        let (t, tr) = (app.playhead, app.selected_video_track());
        let d = (app.mdesigner.mg.duration as f64).max(1.0);
        app.add_clip_source("Motion Graphic", ClipSource::MotionGraphic(app.mdesigner.mg.clone()), tr, t, d);
    }
    if update_sel {
        match sel.and_then(|id| app.project.clip_mut(id)) {
            Some(c) => c.source = ClipSource::MotionGraphic(app.mdesigner.mg.clone()),
            None => app.notify_err("Select a motion graphic clip on the timeline first"),
        }
    }
    if load_sel {
        match sel.and_then(|id| app.project.clip(id)).map(|c| c.source.clone()) {
            Some(ClipSource::MotionGraphic(mg)) => app.mdesigner.mg = mg,
            _ => app.notify_err("Select a motion graphic clip on the timeline first"),
        }
    }
    if send_tc || send_stinger {
        let tc = &mut app.tcreator;
        if send_stinger {
            tc.open_stinger();
        } else {
            tc.open = true;
            tc.editing = None;
        }
        tc.design.overlay = Some(app.mdesigner.mg.clone());
    }
    if send_graph {
        use crate::graph::{NodeGraph, NodeKind};
        let mut g = NodeGraph { nodes: vec![] };
        let i = g.add(NodeKind::Input, [20.0, 40.0]);
        let m = g.add(NodeKind::Motion(app.mdesigner.mg.clone()), [20.0, 200.0]);
        let merge = g.add(NodeKind::Merge { mode: crate::img::BlendMode::Normal, opacity: 100.0 }, [260.0, 110.0]);
        let o = g.add(NodeKind::Output, [480.0, 110.0]);
        g.connect(i, merge, 0);
        g.connect(m, merge, 1);
        g.connect(merge, o, 0);
        app.fxcreator.open_graph(g, None);
        app.fxcreator.graph_state.sel = Some(m);
        app.fxcreator.name = "Motion graphic graph".into();
    }
    app.mdesigner.open = open;
}

fn loop_row(ui: &mut egui::Ui, id: &str, label: &str, v: &mut crate::motion::MgLoop, hint: &str) -> bool {
    let mut ch = false;
    ui.horizontal(|ui| {
        ui.add_space(22.0);
        ui.add_sized([96.0, 18.0], egui::Label::new(label));
        egui::ComboBox::from_id_salt(id)
            .selected_text(v.label())
            .show_ui(ui, |ui| {
                for m in crate::motion::MgLoop::ALL {
                    ch |= ui.selectable_value(v, m, m.label()).changed();
                }
            })
            .response
            .on_hover_text(hint);
    });
    ch
}
