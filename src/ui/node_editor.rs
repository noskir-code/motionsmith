//! Node graph editor (Fusion / Nuke style): drag nodes, wire outputs to
//! inputs, right-click the canvas to add nodes, select a node to edit it.

use super::theme;
use super::widgets::{RowResult, color_row, slider_row};
use crate::effects::{Effect, EffectCategory, EffectKind};
use crate::graph::{MatteKind, NodeGraph, NodeKind};
use crate::img::BlendMode;
use crate::motion::MotionGraphic;
use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Stroke, Vec2, pos2, vec2};

#[derive(Default)]
pub struct NodeEditorState {
    pub pan: Vec2,
    pub sel: Option<u32>,
    wire: Option<u32>,
    motion_layer: usize,
    /// Canvas zoom (1 = 100 %); 0 = not fitted yet.
    zoom: f32,
}

const NODE_W: f32 = 150.0;
const HEAD_H: f32 = 26.0;
const PORT_H: f32 = 22.0;

fn node_rect(origin: Pos2, pos: [f32; 2], inputs: usize, z: f32) -> Rect {
    let h = HEAD_H + PORT_H * inputs.max(1) as f32 + 6.0;
    Rect::from_min_size(origin + vec2(pos[0], pos[1]) * z, vec2(NODE_W, h) * z)
}

fn in_port(r: Rect, i: usize, z: f32) -> Pos2 {
    pos2(r.min.x, r.min.y + (HEAD_H + PORT_H * i as f32 + PORT_H / 2.0) * z)
}

fn out_port(r: Rect, z: f32) -> Pos2 {
    pos2(r.max.x, r.min.y + (HEAD_H / 2.0 + PORT_H / 2.0 + 2.0) * z)
}

/// Zoom and pan so every node is visible.
fn fit(g: &NodeGraph, st: &mut NodeEditorState, canvas: Rect) {
    if g.nodes.is_empty() {
        st.zoom = 1.0;
        st.pan = Vec2::ZERO;
        return;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for n in &g.nodes {
        let h = HEAD_H + PORT_H * n.inputs.len().max(1) as f32 + 6.0;
        x0 = x0.min(n.pos[0]);
        y0 = y0.min(n.pos[1]);
        x1 = x1.max(n.pos[0] + NODE_W);
        y1 = y1.max(n.pos[1] + h);
    }
    let (bw, bh) = (x1 - x0 + 40.0, y1 - y0 + 60.0);
    let z = (canvas.width() / bw).min(canvas.height() / bh).clamp(0.4, 1.0);
    st.zoom = z;
    let content = vec2(x1 - x0, y1 - y0) * z;
    st.pan = (canvas.size() - content) / 2.0 - vec2(x0, y0) * z - vec2(10.0, 18.0);
}

fn node_color(k: &NodeKind) -> Color32 {
    match k {
        NodeKind::Input | NodeKind::Output => Color32::from_rgb(70, 70, 80),
        NodeKind::Effect(_) => Color32::from_rgb(40, 95, 160),
        NodeKind::Merge { .. } | NodeKind::Mix { .. } | NodeKind::Matte { .. } => Color32::from_rgb(130, 80, 30),
        NodeKind::Transform { .. } => Color32::from_rgb(60, 120, 80),
        NodeKind::Motion(_) | NodeKind::Solid(_) | NodeKind::Gradient { .. } => Color32::from_rgb(120, 50, 130),
    }
}

fn wire(p: &egui::Painter, a: Pos2, b: Pos2, col: Color32) {
    let d = ((b.x - a.x).abs() * 0.5).max(40.0);
    let bez = egui::epaint::CubicBezierShape::from_points_stroke([a, a + vec2(d, 0.0), b - vec2(d, 0.0), b], false, Color32::TRANSPARENT, Stroke::new(2.5, col));
    p.add(bez);
}

/// The "add node" menu. Returns the chosen kind.
fn add_menu(ui: &mut egui::Ui, templates: &[(String, MotionGraphic)]) -> Option<NodeKind> {
    let mut out = None;
    ui.menu_button("Effect", |ui| {
        for cat in EffectCategory::ALL {
            ui.menu_button(cat.label(), |ui| {
                for k in EffectKind::ALL.iter().filter(|k| k.category() == cat && **k != EffectKind::NodeGraph) {
                    if ui.button(k.label()).on_hover_text(k.description()).clicked() {
                        out = Some(NodeKind::Effect(Effect::new(*k)));
                        ui.close();
                    }
                }
            });
        }
    });
    ui.menu_button("Composite", |ui| {
        if ui.button("Merge (over / blend modes)").clicked() {
            out = Some(NodeKind::Merge { mode: BlendMode::Normal, opacity: 100.0 });
            ui.close();
        }
        if ui.button("Mix (cross-fade A / B)").clicked() {
            out = Some(NodeKind::Mix { amount: 50.0 });
            ui.close();
        }
        if ui.button("Matte (alpha / luma)").clicked() {
            out = Some(NodeKind::Matte { kind: MatteKind::Alpha });
            ui.close();
        }
        if ui.button("Transform").clicked() {
            out = Some(NodeKind::default_transform());
            ui.close();
        }
    });
    ui.menu_button("Generate", |ui| {
        ui.menu_button("Motion graphic", |ui| {
            for i in 0..super::motion_designer::motion_preset_count(templates) {
                if let Some((n, m)) = super::motion_designer::motion_preset(i, templates) {
                    if ui.button(&n).clicked() {
                        out = Some(NodeKind::Motion(m));
                        ui.close();
                    }
                }
            }
        });
        if ui.button("Solid color").clicked() {
            out = Some(NodeKind::Solid([0.1, 0.4, 0.9, 1.0]));
            ui.close();
        }
        if ui.button("Gradient").clicked() {
            out = Some(NodeKind::Gradient { a: [1.0, 0.55, 0.2, 1.0], b: [0.3, 0.1, 0.6, 1.0], angle: 90.0, radial: false });
            ui.close();
        }
    });
    out
}

/// Draw the editable graph canvas. Returns true when the graph changed.
pub fn node_canvas(ui: &mut egui::Ui, g: &mut NodeGraph, st: &mut NodeEditorState, size: Vec2, templates: &[(String, MotionGraphic)]) -> bool {
    let mut changed = false;
    let (canvas, bg) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let p = ui.painter_at(canvas);
    p.rect_filled(canvas, 6.0, theme::bg0());
    // grid
    let step = 24.0;
    let off = vec2(st.pan.x.rem_euclid(step), st.pan.y.rem_euclid(step));
    let mut x = canvas.min.x + off.x;
    while x < canvas.max.x {
        p.line_segment([pos2(x, canvas.min.y), pos2(x, canvas.max.y)], Stroke::new(1.0, Color32::from_white_alpha(6)));
        x += step;
    }
    let mut y = canvas.min.y + off.y;
    while y < canvas.max.y {
        p.line_segment([pos2(canvas.min.x, y), pos2(canvas.max.x, y)], Stroke::new(1.0, Color32::from_white_alpha(6)));
        y += step;
    }
    if st.zoom <= 0.0 {
        fit(g, st, canvas);
    }
    // zoom with ctrl/cmd + wheel (or plain wheel) around the pointer
    if let Some(hp) = bg.hover_pos() {
        let dz = ui.input(|i| i.smooth_scroll_delta.y + i.zoom_delta().ln() * 300.0);
        if dz.abs() > 0.1 {
            let old = st.zoom;
            st.zoom = (st.zoom * (1.0 + dz * 0.0015)).clamp(0.3, 2.0);
            let o = canvas.min + st.pan + vec2(10.0, 10.0);
            st.pan += (hp - o) * (1.0 - st.zoom / old);
        }
    }
    let z = st.zoom;
    let origin = canvas.min + st.pan + vec2(10.0, 10.0);
    if bg.double_clicked() {
        fit(g, st, canvas);
    }

    // pan with the background (any button) and add nodes from its context menu
    if bg.dragged() {
        st.pan += bg.drag_delta();
    }
    if bg.clicked() {
        st.sel = None;
    }
    let menu_pos = bg.interact_pointer_pos().unwrap_or(canvas.center());
    bg.context_menu(|ui| {
        ui.label(RichText::new("Add node").small().color(theme::text_dim()));
        if let Some(k) = add_menu(ui, templates) {
            let at = (menu_pos - origin) / z;
            let id = g.add(k, [at.x, at.y]);
            st.sel = Some(id);
            changed = true;
        }
    });

    // wires
    let rects: Vec<(u32, Rect)> = g.nodes.iter().map(|n| (n.id, node_rect(origin, n.pos, n.inputs.len(), z))).collect();
    let rect_of = |id: u32| rects.iter().find(|(i, _)| *i == id).map(|(_, r)| *r);
    for n in &g.nodes {
        let r = rect_of(n.id).unwrap();
        for (pi, src) in n.inputs.iter().enumerate() {
            if let Some(sr) = src.and_then(rect_of) {
                wire(&p, out_port(sr, z), in_port(r, pi, z), if st.sel == Some(n.id) || Some(*src).flatten() == st.sel { theme::ORANGE } else { Color32::from_gray(170) });
            }
        }
    }

    // nodes
    let pointer = ui.input(|i| i.pointer.hover_pos());
    let released = ui.input(|i| i.pointer.any_released());
    let mut connect: Option<(u32, u32, usize)> = None;
    let mut disconnect: Option<(u32, usize)> = None;
    let mut delete: Option<u32> = None;
    for n in g.nodes.iter_mut() {
        let r = node_rect(origin, n.pos, n.inputs.len(), z);
        let sel = st.sel == Some(n.id);
        let head = Rect::from_min_size(r.min, vec2(r.width(), HEAD_H * z));
        let resp = ui.interact(r, ui.scope_id().with(("node", n.id)), Sense::click_and_drag());
        if resp.dragged() {
            n.pos[0] += resp.drag_delta().x / z;
            n.pos[1] += resp.drag_delta().y / z;
        }
        if resp.clicked() || resp.drag_started() {
            st.sel = Some(n.id);
        }
        let deletable = !matches!(n.kind, NodeKind::Input | NodeKind::Output);
        resp.context_menu(|ui| {
            if ui.checkbox(&mut n.enabled, "Enabled").changed() {
                changed = true;
            }
            if deletable && ui.button("Delete node").clicked() {
                delete = Some(n.id);
                ui.close();
            }
        });
        p.rect_filled(r.translate(vec2(2.0, 3.0)), 6.0, Color32::from_black_alpha(90));
        p.rect_filled(r, 6.0, theme::bg2());
        p.rect_filled(head, egui::CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 }, if n.enabled { node_color(&n.kind) } else { Color32::from_gray(60) });
        p.rect_stroke(r, 6.0, Stroke::new(if sel { 2.0 } else { 1.0 }, if sel { theme::ORANGE } else { Color32::from_gray(20) }), egui::StrokeKind::Outside);
        let title = n.kind.title();
        p.text(head.left_center() + vec2(8.0, 0.0), egui::Align2::LEFT_CENTER, if n.enabled { title } else { format!("{title} (off)") }, egui::FontId::proportional(12.5 * z), Color32::WHITE);
        // input ports
        for (pi, name) in n.kind.input_names().iter().enumerate() {
            let pp = in_port(r, pi, z);
            let hovered = pointer.map(|q| q.distance(pp) < 9.0).unwrap_or(false);
            p.circle_filled(pp, if hovered { 7.0 } else { 5.5 }, if n.inputs[pi].is_some() { theme::accent() } else { Color32::from_gray(120) });
            p.text(pp + vec2(10.0 * z, 0.0), egui::Align2::LEFT_CENTER, *name, egui::FontId::proportional(11.0 * z), theme::text_dim());
            let pr = ui.interact(Rect::from_center_size(pp, vec2(16.0, 16.0)), ui.scope_id().with(("in", n.id, pi)), Sense::click());
            if pr.clicked() && n.inputs[pi].is_some() {
                disconnect = Some((n.id, pi));
            }
            if let Some(from) = st.wire {
                if released && hovered {
                    connect = Some((from, n.id, pi));
                }
            }
        }
        // output port
        if n.kind.has_output() {
            let op = out_port(r, z);
            p.circle_filled(op, 6.0, theme::ORANGE);
            let orr = ui.interact(Rect::from_center_size(op, vec2(18.0, 18.0)), ui.scope_id().with(("out", n.id)), Sense::drag());
            if orr.drag_started() {
                st.wire = Some(n.id);
            }
        }
    }
    if let Some(from) = st.wire {
        if let (Some(fr), Some(q)) = (rect_of(from), pointer) {
            wire(&p, out_port(fr, z), q, theme::ORANGE);
        }
        if released {
            st.wire = None;
        }
    }
    if let Some((a, b, port)) = connect {
        if !g.connect(a, b, port) {
            // cycle → ignore
        }
        changed = true;
    }
    if let Some((id, port)) = disconnect {
        if let Some(n) = g.node_mut(id) {
            n.inputs[port] = None;
        }
        changed = true;
    }
    let busy = ui.ctx().egui_wants_keyboard_input() || egui::Popup::is_any_open(ui.ctx());
    if !busy && ui.input(|i| i.key_pressed(egui::Key::Delete)) && ui.rect_contains_pointer(canvas) {
        delete = delete.or(st.sel);
    }
    if let Some(id) = delete {
        g.remove(id);
        if st.sel == Some(id) {
            st.sel = None;
        }
        changed = true;
    }
    p.text(canvas.left_bottom() + vec2(8.0, -6.0), egui::Align2::LEFT_BOTTOM, "Right-click: add node · drag an orange dot onto a blue port to connect · click a port to unplug · Del removes · drag to pan · wheel zooms · double-click fits", egui::FontId::proportional(10.5), theme::text_dim());
    changed
}

/// Parameters of the selected node.
pub fn node_params(ui: &mut egui::Ui, g: &mut NodeGraph, st: &mut NodeEditorState, t: f64, templates: &mut Vec<(String, MotionGraphic)>) -> RowResult {
    let mut res = RowResult::default();
    let Some(id) = st.sel else {
        ui.label(RichText::new("Select a node to edit it.").color(theme::text_dim()));
        return res;
    };
    let mut remove_node = false;
    let Some(n) = g.node_mut(id) else { return res };
    ui.horizontal(|ui| {
        ui.label(RichText::new(n.kind.title()).strong().size(15.0));
        res.changed |= ui.checkbox(&mut n.enabled, "Enabled").changed();
    });
    match &mut n.kind {
        NodeKind::Input => {
            ui.label(RichText::new("The clip's own image (after its motion settings).").color(theme::text_dim()));
        }
        NodeKind::Output => {
            ui.label(RichText::new("The result shown on the timeline.").color(theme::text_dim()));
        }
        NodeKind::Effect(e) => {
            let mut v = vec![e.clone()];
            super::inspector::effect_stack(ui, &mut v, t, &mut res);
            match v.pop() {
                Some(ne) => *e = ne,
                None => remove_node = true,
            }
        }
        NodeKind::Merge { mode, opacity } => {
            ui.horizontal(|ui| {
                ui.add_space(22.0);
                ui.add_sized([96.0, 18.0], egui::Label::new("Blend mode"));
                egui::ComboBox::from_id_salt("ng-merge").selected_text(mode.label()).show_ui(ui, |ui| {
                    for m in BlendMode::ALL {
                        res.changed |= ui.selectable_value(mode, m, m.label()).changed();
                    }
                });
            });
            res.changed |= slider_row(ui, "Opacity", opacity, 0.0..=100.0, " %");
            ui.label(RichText::new("Foreground is drawn over Background.").small().color(theme::text_dim()));
        }
        NodeKind::Mix { amount } => {
            res.changed |= slider_row(ui, "Amount of B", amount, 0.0..=100.0, " %");
        }
        NodeKind::Matte { kind } => {
            ui.horizontal(|ui| {
                ui.add_space(22.0);
                ui.add_sized([96.0, 18.0], egui::Label::new("Use"));
                egui::ComboBox::from_id_salt("ng-matte").selected_text(kind.label()).show_ui(ui, |ui| {
                    for m in MatteKind::ALL {
                        res.changed |= ui.selectable_value(kind, m, m.label()).changed();
                    }
                });
            });
            ui.label(RichText::new("Keeps the Image where the Matte is opaque (or bright).").small().color(theme::text_dim()));
        }
        NodeKind::Transform { x, y, scale, rotation, opacity } => {
            res.changed |= slider_row(ui, "Position X", x, -100.0..=100.0, " %");
            res.changed |= slider_row(ui, "Position Y", y, -100.0..=100.0, " %");
            res.changed |= slider_row(ui, "Scale", scale, 0.0..=400.0, " %");
            res.changed |= slider_row(ui, "Rotation", rotation, -180.0..=180.0, "°");
            res.changed |= slider_row(ui, "Opacity", opacity, 0.0..=100.0, " %");
        }
        NodeKind::Motion(mg) => {
            let r = super::motion_designer::motion_editor(ui, mg, t, &mut st.motion_layer, templates);
            res.merge(r);
        }
        NodeKind::Solid(c) => {
            res.changed |= color_row(ui, "Color", c);
        }
        NodeKind::Gradient { a, b, angle, radial } => {
            res.changed |= color_row(ui, "Start", a);
            res.changed |= color_row(ui, "End", b);
            res.changed |= slider_row(ui, "Angle", angle, -180.0..=180.0, "°");
            ui.horizontal(|ui| {
                ui.add_space(22.0);
                res.changed |= ui.checkbox(radial, "Radial").changed();
            });
        }
    }
    if remove_node {
        g.remove(id);
        st.sel = None;
        res.changed = true;
    }
    res
}
