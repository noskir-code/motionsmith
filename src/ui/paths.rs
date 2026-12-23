//! Path editors: pick a ready-made path or an SVG's line named "path", place
//! it in the frame, and set how something travels along it.

use super::theme;
use super::widgets::slider_row;
use crate::paths::{MotionPath, PathPreset, PathSpec};
use eframe::egui::{self, Color32, RichText, Sense, Stroke, pos2, vec2};

fn row<R>(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.add_space(22.0);
        ui.add_sized([96.0, 18.0], egui::Label::new(label).truncate());
        add(ui)
    })
    .inner
}

/// Pick an SVG and read its path; the message says which line was used.
fn load_svg(spec: &mut PathSpec, file: &std::path::Path) -> Result<String, String> {
    let (mut s, used) = crate::paths::from_svg(file)?;
    // keep where it was placed
    (s.x, s.y, s.scale, s.rotation, s.reverse) = (spec.x, spec.y, spec.scale, spec.rotation, spec.reverse);
    *spec = s;
    Ok(format!("Using {used}."))
}

/// What the path editor's canvas does with the mouse.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Tool {
    /// Shows the path.
    #[default]
    View,
    /// Drag points, click to add, right-click to remove.
    Edit,
    /// Draw a new path freehand.
    Draw,
}

/// The editor's state between frames.
#[derive(Clone, Default)]
struct EditState {
    tool: Tool,
    /// The point being dragged.
    drag: Option<usize>,
    /// The line being drawn (canvas fractions).
    stroke: Vec<[f32; 2]>,
}

/// The path in a 16:9 frame (start ● green, end ■ red), editable: drag its
/// points, click to add one (on the line: inserted there; elsewhere: added at
/// the end), right-click a point to remove it, or draw a new path freehand.
/// Returns true when the path changed.
fn edit_canvas(ui: &mut egui::Ui, spec: &mut PathSpec, id: &str) -> bool {
    let sid = ui.make_persistent_id(("path-edit", id));
    let mut st: EditState = ui.data(|d| d.get_temp(sid)).unwrap_or_default();
    let mut changed = false;
    // tools
    ui.horizontal(|ui| {
        ui.add_space(22.0);
        let edit = ui.selectable_label(st.tool == Tool::Edit, "✎ Edit points").on_hover_text("Drag a point to move it · click on the line to add a point there, elsewhere to add one at the end · right-click a point to remove it");
        if edit.clicked() {
            st.tool = if st.tool == Tool::Edit { Tool::View } else { Tool::Edit };
            if st.tool == Tool::Edit && spec.nodes.is_empty() {
                spec.start_editing();
                changed = true;
            }
        }
        if ui.selectable_label(st.tool == Tool::Draw, "✏ Draw").on_hover_text("Draw a new path with the mouse (it replaces this one)").clicked() {
            st.tool = if st.tool == Tool::Draw { Tool::View } else { Tool::Draw };
        }
        if !spec.nodes.is_empty() {
            if ui.checkbox(&mut spec.smooth, "Smooth").on_hover_text("A smooth curve through the points (else straight lines)").changed() {
                spec.rebuild();
                changed = true;
            }
            if ui.checkbox(&mut spec.closed, "Closed").on_hover_text("The path goes back to its first point (a loop)").changed() {
                spec.rebuild();
                changed = true;
            }
        }
    });
    let w = (ui.available_width() - 44.0).clamp(200.0, 460.0);
    let h = w * 9.0 / 16.0;
    ui.horizontal(|ui| {
        ui.add_space(22.0);
        let sense = if st.tool == Tool::View { Sense::hover() } else { Sense::click_and_drag() };
        let (r, resp) = ui.allocate_exact_size(vec2(w, h), sense);
        let (pw, ph) = (1920.0f32, 1080.0f32);
        let k = r.width() / pw;
        let to_s = |q: [f32; 2]| pos2(r.min.x + q[0] * k, r.min.y + q[1] * k);
        let to_f = |p: egui::Pos2| [(p.x - r.min.x) / k, (p.y - r.min.y) / k];
        let nodes_s: Vec<egui::Pos2> = spec.nodes.iter().map(|n| to_s(spec.canvas_to_frame(*n, pw, ph))).collect();
        let pointer = resp.hover_pos().or(resp.interact_pointer_pos());
        let hovered = pointer.and_then(|p| nodes_s.iter().enumerate().map(|(i, q)| (i, q.distance(p))).filter(|(_, d)| *d <= 9.0).min_by(|a, b| a.1.total_cmp(&b.1)).map(|x| x.0));
        match st.tool {
            Tool::Draw => {
                if resp.drag_started() {
                    st.stroke.clear();
                    if let Some(o) = ui.input(|i| i.pointer.press_origin()) {
                        st.stroke.push(spec.frame_to_canvas(to_f(o), pw, ph));
                    }
                }
                if (resp.drag_started() || resp.dragged())
                    && let Some(p) = resp.interact_pointer_pos()
                {
                    let q = spec.frame_to_canvas(to_f(p), pw, ph);
                    let far = st.stroke.last().is_none_or(|l| to_s(spec.canvas_to_frame(*l, pw, ph)).distance(p) > 3.0);
                    if far {
                        st.stroke.push(q);
                    }
                }
                if resp.drag_stopped() && st.stroke.len() >= 2 {
                    let a = if spec.aspect > 0.0 { spec.aspect } else { 16.0 / 9.0 };
                    let mut tol = 0.004;
                    let mut n = crate::paths::simplify(&st.stroke, a, tol);
                    while n.len() > crate::paths::MAX_NODES {
                        tol *= 1.5;
                        n = crate::paths::simplify(&st.stroke, a, tol);
                    }
                    spec.nodes = n;
                    (spec.smooth, spec.closed, spec.source) = (true, false, None);
                    spec.name = "Drawn path".into();
                    spec.rebuild();
                    st.stroke.clear();
                    st.tool = Tool::Edit;
                    changed = true;
                }
            }
            Tool::Edit => {
                if resp.drag_started() {
                    // the point under where the button went down (the pointer has moved since)
                    let origin = ui.input(|i| i.pointer.press_origin()).or(pointer);
                    st.drag = origin.and_then(|o| nodes_s.iter().enumerate().map(|(i, q)| (i, q.distance(o))).filter(|(_, d)| *d <= 9.0).min_by(|a, b| a.1.total_cmp(&b.1)).map(|x| x.0));
                }
                if let (Some(i), true, Some(p)) = (st.drag, resp.dragged(), resp.interact_pointer_pos())
                    && i < spec.nodes.len()
                {
                    spec.nodes[i] = spec.frame_to_canvas(to_f(p), pw, ph);
                    spec.rebuild();
                    changed = true;
                }
                if resp.drag_stopped() {
                    st.drag = None;
                }
                if resp.secondary_clicked()
                    && let Some(i) = hovered
                    && spec.nodes.len() > 2
                {
                    spec.nodes.remove(i);
                    spec.rebuild();
                    changed = true;
                }
                if resp.clicked()
                    && hovered.is_none()
                    && let Some(p) = resp.interact_pointer_pos()
                {
                    let q = spec.frame_to_canvas(to_f(p), pw, ph);
                    // on the line: between the two points it runs through
                    let line: Vec<egui::Pos2> = spec.lines.first().map(|l| l.iter().map(|c| to_s(spec.canvas_to_frame(*c, pw, ph))).collect()).unwrap_or_default();
                    let per = if spec.smooth { 16 } else { 1 };
                    let near = line.windows(2).enumerate().map(|(i, w)| (i, seg_dist(p, w[0], w[1]))).filter(|(_, d)| *d <= 7.0).min_by(|a, b| a.1.total_cmp(&b.1)).map(|x| x.0);
                    match near {
                        Some(i) => spec.nodes.insert((i / per + 1).min(spec.nodes.len()), q),
                        None => spec.nodes.push(q),
                    }
                    spec.rebuild();
                    changed = true;
                }
                if hovered.is_some() {
                    ui.ctx().set_cursor_icon(if st.drag.is_some() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
                } else if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
                }
            }
            Tool::View => {}
        }
        // drawing
        let p = ui.painter_at(r);
        p.rect_filled(r, 3.0, theme::bg0());
        for f in [1.0 / 3.0, 2.0 / 3.0] {
            let g = Stroke::new(1.0, Color32::from_white_alpha(14));
            p.line_segment([pos2(r.min.x + r.width() * f, r.min.y), pos2(r.min.x + r.width() * f, r.max.y)], g);
            p.line_segment([pos2(r.min.x, r.min.y + r.height() * f), pos2(r.max.x, r.min.y + r.height() * f)], g);
        }
        p.rect_stroke(r, 3.0, Stroke::new(1.0, if st.tool == Tool::View { Color32::from_gray(70) } else { theme::accent() }), egui::StrokeKind::Inside);
        let s = spec.sampler(pw, ph);
        let n = 240;
        let pts: Vec<egui::Pos2> = (0..=n).map(|i| to_s(s.at(i as f32 / n as f32).0)).collect();
        for wd in pts.windows(2) {
            // the jump between two lines of a drawing isn't part of the path
            if wd[0].distance(wd[1]) < r.width() * 0.2 {
                p.line_segment([wd[0], wd[1]], Stroke::new(1.5, theme::accent()));
            }
        }
        if let (Some(a), Some(b)) = (pts.first(), pts.last()) {
            p.circle_filled(*a, 3.5, Color32::from_rgb(90, 220, 110));
            p.rect_filled(egui::Rect::from_center_size(*b, vec2(6.0, 6.0)), 1.0, Color32::from_rgb(240, 80, 70));
        }
        if st.tool == Tool::Edit {
            // the points, moved by the drag above already
            for (i, q) in spec.nodes.iter().map(|n| to_s(spec.canvas_to_frame(*n, pw, ph))).enumerate() {
                let hot = hovered == Some(i) || st.drag == Some(i);
                p.circle_filled(q, if hot { 5.5 } else { 4.0 }, if hot { theme::ORANGE } else { Color32::WHITE });
                p.circle_stroke(q, if hot { 5.5 } else { 4.0 }, Stroke::new(1.0, Color32::BLACK));
            }
        }
        if st.tool == Tool::Draw {
            let line: Vec<egui::Pos2> = st.stroke.iter().map(|c| to_s(spec.canvas_to_frame(*c, pw, ph))).collect();
            for wd in line.windows(2) {
                p.line_segment([wd[0], wd[1]], Stroke::new(2.0, theme::ORANGE));
            }
            if line.is_empty() {
                p.text(r.center(), egui::Align2::CENTER_CENTER, "Draw the path with the mouse", egui::FontId::proportional(13.0), theme::text_dim());
            }
        }
    });
    if st.tool == Tool::Edit {
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            ui.label(RichText::new(format!("{} points · drag to move · click to add · right-click to remove", spec.nodes.len())).small().color(theme::text_dim()));
        });
    }
    if changed && !spec.name.ends_with("(edited)") && spec.name != "Drawn path" {
        spec.name = format!("{} (edited)", spec.name);
    }
    ui.data_mut(|d| d.insert_temp(sid, st));
    changed
}

/// Distance from `p` to the segment `a`–`b`.
fn seg_dist(p: egui::Pos2, a: egui::Pos2, b: egui::Pos2) -> f32 {
    let ab = b - a;
    let t = if ab.length_sq() > 0.0 { ((p - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
    p.distance(a + ab * t)
}

/// Choose and place a path. Returns true when it changed.
pub fn path_picker(ui: &mut egui::Ui, spec: &mut PathSpec, id: &str) -> bool {
    let before = spec.clone();
    let msg_id = ui.make_persistent_id(("path-msg", id));
    row(ui, "Path", |ui| {
        let lab = ui.label(RichText::new(&spec.name).strong());
        if let Some(src) = &spec.source {
            lab.on_hover_text(src.display().to_string());
        }
        ui.menu_button("Shapes ▾", |ui| {
            for p in PathPreset::ALL {
                if ui.button(p.label()).clicked() {
                    let mut s = p.spec();
                    (s.x, s.y, s.scale, s.rotation, s.reverse) = (spec.x, spec.y, spec.scale, spec.rotation, spec.reverse);
                    *spec = s;
                    ui.data_mut(|d| d.remove::<String>(msg_id));
                    ui.close();
                }
            }
        });
        if ui
            .button("Load SVG…")
            .on_hover_text("Uses the line named “path” in the drawing (its id, Inkscape label or Illustrator layer name: path, path-1, motion_path…). Hidden guide lines work too. Without one, the drawing's first line is used.")
            .clicked()
            && let Some(f) = rfd::FileDialog::new().add_filter("SVG drawing", &["svg", "SVG"]).pick_file()
        {
            let m = load_svg(spec, &f).unwrap_or_else(|e| format!("⚠ {e}"));
            ui.data_mut(|d| d.insert_temp(msg_id, m));
        }
        if let Some(src) = spec.source.clone()
            && ui.small_button("⟳").on_hover_text("Read the SVG again (after editing it)").clicked()
        {
            let m = load_svg(spec, &src).unwrap_or_else(|e| format!("⚠ {e}"));
            ui.data_mut(|d| d.insert_temp(msg_id, m));
        }
    });
    if let Some(m) = ui.data(|d| d.get_temp::<String>(msg_id)) {
        let col = if m.starts_with('⚠') { theme::ORANGE } else { theme::text_dim() };
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            ui.label(RichText::new(m).small().color(col));
        });
    }
    edit_canvas(ui, spec, id);
    slider_row(ui, "Offset X", &mut spec.x, -1.0..=1.0, "");
    slider_row(ui, "Offset Y", &mut spec.y, -1.0..=1.0, "");
    slider_row(ui, "Size", &mut spec.scale, 5.0..=400.0, " %");
    slider_row(ui, "Turn", &mut spec.rotation, -180.0..=180.0, "°");
    ui.horizontal(|ui| {
        ui.add_space(22.0);
        ui.checkbox(&mut spec.reverse, "Reverse direction");
        if ui.small_button("Reset placement").clicked() {
            (spec.x, spec.y, spec.scale, spec.rotation, spec.reverse) = (0.0, 0.0, 100.0, 0.0, false);
        }
    });
    *spec != before
}

/// "Motion path" settings for a clip or a layer: off, or the path and how it
/// is travelled. `what` names the thing that moves ("clip", "layer").
pub fn motion_path_editor(ui: &mut egui::Ui, mp: &mut Option<MotionPath>, id: &str, what: &str) -> bool {
    let mut changed = false;
    let mut on = mp.is_some();
    ui.horizontal(|ui| {
        ui.add_space(22.0);
        if ui
            .checkbox(&mut on, "Follow a path")
            .on_hover_text(format!("The {what}'s centre travels along a path — a ready-made shape or a line named “path” in an SVG drawing. Position then offsets it from the path."))
            .changed()
        {
            *mp = on.then(MotionPath::default);
            changed = true;
        }
    });
    let Some(m) = mp.as_mut() else { return changed };
    changed |= path_picker(ui, &mut m.path, id);
    ui.separator();
    changed |= slider_row(ui, "From", &mut m.start, 0.0..=100.0, " %");
    changed |= slider_row(ui, "To", &mut m.end, 0.0..=100.0, " %");
    changed |= row(ui, "Delay", |ui| ui.add(egui::DragValue::new(&mut m.delay).range(0.0..=600.0).speed(0.02).suffix(" s")).changed());
    changed |= row(ui, "Travel time", |ui| {
        let c = ui.add(egui::DragValue::new(&mut m.duration).range(0.0..=600.0).speed(0.02).suffix(" s")).changed();
        if m.duration <= 0.0 {
            ui.label(RichText::new(format!("whole {what}")).small().color(theme::text_dim()));
        }
        c
    });
    changed |= row(ui, "Speed", |ui| super::widgets::curve_combo(ui, ("path-ease", id), &mut m.ease, 150.0));
    ui.horizontal(|ui| {
        ui.add_space(22.0);
        changed |= ui.checkbox(&mut m.orient, "Turn with the path").on_hover_text(format!("The {what} rotates to face the way it travels (Rotation adds to it)")).changed();
        changed |= ui.checkbox(&mut m.repeat, "Repeat").on_hover_text("Start again from the beginning after reaching the end").changed();
    });
    changed
}

/// The particle system's path section.
pub fn particle_path(ui: &mut egui::Ui, ps: &mut crate::particles::ParticleSystem) -> bool {
    use crate::particles::PathUse;
    let mut changed = false;
    let mut on = ps.path.is_some();
    ui.horizontal(|ui| {
        ui.add_space(22.0);
        if ui.checkbox(&mut on, "Use a path").on_hover_text("Particles are born along, flow along, or are emitted from something moving along a path — a ready-made shape or a line named “path” in an SVG drawing").changed() {
            ps.path = on.then(PathSpec::default);
            changed = true;
        }
    });
    let Some(spec) = ps.path.as_mut() else { return changed };
    changed |= path_picker(ui, spec, "particles");
    row(ui, "Particles", |ui| {
        egui::ComboBox::from_id_salt("path-use").selected_text(ps.path_use.label()).width(200.0).show_ui(ui, |ui| {
            for u in PathUse::ALL {
                changed |= ui.selectable_value(&mut ps.path_use, u, u.label()).on_hover_text(u.hint()).changed();
            }
        });
    });
    ui.indent("path-use-hint", |ui| {
        ui.add(egui::Label::new(RichText::new(ps.path_use.hint()).small().color(theme::text_dim())).wrap());
    });
    if ps.path_use != PathUse::EmitAlong {
        changed |= row(ui, "Speed", |ui| super::widgets::curve_combo(ui, "particle-path-ease", &mut ps.path_ease, 150.0));
    }
    if ps.path_use != PathUse::MoveEmitter {
        changed |= row(ui, "Path width", |ui| ui.add(egui::DragValue::new(&mut ps.path_width).range(0.0..=2000.0).speed(0.5).suffix(" px")).on_hover_text("How far from the line particles can be").changed());
    } else {
        changed |= row(ui, "Travel time", |ui| ui.add(egui::DragValue::new(&mut ps.path_travel).range(0.05..=600.0).speed(0.02).suffix(" s")).on_hover_text("Seconds for the emitter to go along the whole path").changed());
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            changed |= ui.checkbox(&mut ps.path_loop, "Repeat").on_hover_text("Start again from the beginning (else the emitter stays at the end)").changed();
        });
    }
    changed
}
