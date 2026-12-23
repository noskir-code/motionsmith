//! Effects Creator: build a reusable chain of effects (with masks, mix and
//! keyframes), preview it on the current frame and save it to "My Effects".

use super::widgets::RowResult;
use super::{App, theme};
use crate::effects::{Effect, FxCtx};
use crate::img::Img;
use eframe::egui::{self, RichText, TextureHandle, vec2};
use std::time::Instant;

pub struct EffectsCreator {
    pub open: bool,
    pub chain: Vec<Effect>,
    pub name: String,
    /// Index in `config.effect_presets` being edited.
    pub editing: Option<usize>,
    /// Preview on the current program frame (else a sample image).
    on_frame: bool,
    split: bool,
    animate: bool,
    t: f64,
    last: Option<Instant>,
    tex: Option<TextureHandle>,
    sample: Option<Img>,
    /// Node-graph mode (instead of a simple stack).
    pub graph_mode: bool,
    pub graph: crate::graph::NodeGraph,
    pub graph_state: super::node_editor::NodeEditorState,
    /// Clip + effect index whose node graph is being edited.
    pub target: Option<(crate::model::Id, usize)>,
}

impl EffectsCreator {
    /// Preview loop length: long enough for the longest motion graphic in the graph.
    fn loop_len(&self) -> f64 {
        if !self.graph_mode {
            return 6.0;
        }
        let mg = self.graph.nodes.iter().filter_map(|n| if let crate::graph::NodeKind::Motion(m) = &n.kind { Some(m.duration as f64 + 0.5) } else { None }).fold(0.0, f64::max);
        if mg > 0.0 { mg } else { 6.0 }
    }

    /// Open the node editor on a graph.
    pub fn open_graph(&mut self, g: crate::graph::NodeGraph, target: Option<(crate::model::Id, usize)>) {
        self.open = true;
        self.graph_mode = true;
        self.graph = g;
        self.graph_state = Default::default();
        self.target = target;
    }

    /// The effects this creator currently produces.
    fn result(&self) -> Vec<Effect> {
        if self.graph_mode { vec![Effect::from_graph(self.graph.clone())] } else { self.chain.clone() }
    }
}

impl Default for EffectsCreator {
    fn default() -> Self {
        Self {
            open: false,
            chain: Vec::new(),
            name: "My Effect".into(),
            editing: None,
            on_frame: true,
            split: false,
            animate: true,
            t: 0.0,
            last: None,
            tex: None,
            sample: None,
            graph_mode: false,
            graph: Default::default(),
            graph_state: Default::default(),
            target: None,
        }
    }
}

/// Ready-made chains to start from.
pub fn starter_chains() -> Vec<(&'static str, Vec<Effect>)> {
    use crate::effects::EffectKind as K;
    let with = |k: K, vals: &[(usize, f32)]| {
        let mut e = Effect::new(k);
        for (i, v) in vals {
            if let Some(a) = e.params.get_mut(*i) {
                *a = crate::keyframe::Anim::new(*v);
            }
        }
        e
    };
    vec![
        ("Punchy Detail", vec![with(K::Clarity, &[(0, 45.0)]), with(K::ShadowsHighlights, &[(0, 30.0), (1, -25.0)]), with(K::Vibrance, &[(0, 35.0)])]),
        ("Retro Console", vec![with(K::PixelArt, &[(0, 6.0)]), with(K::Dither, &[(0, 5.0)]), with(K::Scanlines, &[(0, 30.0)])]),
        ("Neon Night", vec![with(K::NeonEdges, &[]), with(K::Glow, &[]), with(K::Vignette, &[])]),
        ("Tiny Planet", vec![with(K::PolarCoordinates, &[]), with(K::Vignette, &[])]),
        ("Music Video Strobe", vec![with(K::Strobe, &[(0, 4.0), (3, 50.0)]), with(K::ChromaticAberration, &[]), with(K::CameraShake, &[(0, 10.0)])]),
        ("Clear Sky", vec![with(K::Dehaze, &[(0, 50.0)]), with(K::SelectiveColor, &[(0, 215.0), (1, 35.0), (4, 35.0), (5, -10.0)])]),
        ("Dream Lens", vec![with(K::LensDistortion, &[(0, 25.0), (2, 6.0)]), with(K::Glow, &[]), with(K::FadeMatte, &[])]),
    ]
}

pub fn effects_creator(app: &mut App, ctx: &egui::Context) {
    if !app.fxcreator.open {
        return;
    }
    let mut open = true;
    let (mut save, mut apply, mut load_sel, mut update_target) = (false, false, false, false);
    let frame_now = app.last_frame.clone();
    egui::Window::new("✏ Effects Creator").open(&mut open).default_size([1180.0, 700.0]).resizable(true).show(ctx, |ui| {
        let fc = &mut app.fxcreator;
        let now = Instant::now();
        if fc.animate {
            if let Some(l) = fc.last {
                fc.t = (fc.t + now.duration_since(l).as_secs_f64()) % fc.loop_len();
            }
            ui.ctx().request_repaint();
        }
        fc.last = Some(now);
        ui.horizontal(|ui| {
            ui.label("Mode");
            ui.selectable_value(&mut fc.graph_mode, false, "☰ Effect stack");
            ui.selectable_value(&mut fc.graph_mode, true, "🔀 Node graph");
            if fc.graph_mode {
                ui.menu_button("✨ Graph presets…", |ui| {
                    for (n, g) in crate::graph::presets() {
                        if ui.button(n).clicked() {
                            fc.graph = g;
                            fc.graph_state = Default::default();
                            fc.name = n.to_string();
                            ui.close();
                        }
                    }
                });
                if !fc.chain.is_empty() && ui.button("Stack → graph").on_hover_text("Turn the effect stack into a node chain").clicked() {
                    let mut g = crate::graph::NodeGraph::default();
                    for e in &fc.chain {
                        g.insert_before_output(crate::graph::NodeKind::Effect(e.clone()));
                    }
                    fc.graph = g;
                }
            }
            if let Some((_, _)) = fc.target {
                ui.separator();
                ui.label(RichText::new("Editing a clip's node graph").color(theme::ORANGE));
                if ui.add(egui::Button::new(RichText::new("✔ Update clip").strong()).fill(theme::accent_dim())).clicked() {
                    update_target = true;
                }
            }
        });
        ui.separator();
        ui.horizontal_top(|ui| {
            // ---------------- preview
            ui.vertical(|ui| {
                let (w, h) = if fc.graph_mode { (480usize, 270usize) } else { (576usize, 324usize) };
                // a fixed column width: otherwise the changing time read-out
                // resizes the column while playing and the right side jitters
                ui.set_width(576.0);
                let base = match (&frame_now, fc.on_frame) {
                    (Some(f), true) => f.resized(w, h),
                    _ => fc.sample.get_or_insert_with(|| super::windows::sample_img().resized(w, h)).clone(),
                };
                let mut im = base.clone();
                let cx = FxCtx { local_t: fc.t, time: fc.t, scale: w as f32 / 1920.0 };
                if fc.graph_mode {
                    im = fc.graph.eval(&im, &cx);
                } else {
                    for e in fc.chain.iter().filter(|e| e.enabled) {
                        crate::effects::apply_full(e, &mut im, &cx);
                    }
                }
                if fc.split {
                    let half = w / 2;
                    for y in 0..h {
                        im.px[y * w..y * w + half].copy_from_slice(&base.px[y * w..y * w + half]);
                    }
                }
                let mut bg = Img::filled(w, h, [0.0, 0.0, 0.0, 1.0]);
                crate::img::composite(&mut bg, &im, crate::img::BlendMode::Normal, 1.0);
                let ci = egui::ColorImage::from_rgba_premultiplied([w, h], &bg.to_rgba8_premul());
                match &mut fc.tex {
                    Some(t) => t.set(ci, egui::TextureOptions::LINEAR),
                    None => fc.tex = Some(ui.ctx().load_texture("fxc-preview", ci, egui::TextureOptions::LINEAR)),
                }
                if let Some(t) = &fc.tex {
                    let r = ui.add(egui::Image::new((t.id(), vec2(w as f32, h as f32))));
                    if fc.split {
                        let x = r.rect.center().x;
                        ui.painter().vline(x, r.rect.y_range(), egui::Stroke::new(1.5, egui::Color32::WHITE));
                        ui.painter().text(r.rect.left_top() + vec2(6.0, 4.0), egui::Align2::LEFT_TOP, "Before", egui::FontId::proportional(12.0), egui::Color32::WHITE);
                        ui.painter().text(r.rect.right_top() + vec2(-6.0, 4.0), egui::Align2::RIGHT_TOP, "After", egui::FontId::proportional(12.0), egui::Color32::WHITE);
                    }
                }
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut fc.on_frame, true, "Current frame");
                    ui.selectable_value(&mut fc.on_frame, false, "Sample image");
                    ui.checkbox(&mut fc.split, "Before / after");
                });
                ui.horizontal(|ui| {
                    let play = if fc.animate { "⏸" } else { "▶" };
                    if ui.button(play).on_hover_text("Play / pause the preview (loops)").clicked() {
                        fc.animate = !fc.animate;
                    }
                    let ll = fc.loop_len();
                    ui.spacing_mut().slider_width = 380.0;
                    if ui.add(egui::Slider::new(&mut fc.t, 0.0..=ll).fixed_decimals(2).suffix(" s")).dragged() {
                        fc.animate = false;
                    }
                });
                ui.add_space(8.0);
                egui::Grid::new("fxc-save").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                    ui.label("Name");
                    ui.text_edit_singleline(&mut fc.name);
                    ui.end_row();
                });
                ui.horizontal(|ui| {
                    let label = if fc.editing.is_some() { "💾 Update in My Effects" } else { "💾 Save to My Effects" };
                    if ui.add_enabled(fc.graph_mode || !fc.chain.is_empty(), egui::Button::new(RichText::new(label).strong()).fill(theme::accent_dim())).clicked() {
                        save = true;
                    }
                    if ui.add_enabled(fc.graph_mode || !fc.chain.is_empty(), egui::Button::new("Apply to selected clip")).clicked() {
                        apply = true;
                    }
                    if ui.button("Load from selected clip").clicked() {
                        load_sel = true;
                    }
                });
                ui.label(RichText::new("Saved chains appear in the Effects room under “My Effects” — drag them onto clips.").small().color(theme::text_dim()));
            });
            ui.separator();
            // ---------------- chain editor / node graph
            if fc.graph_mode {
                ui.vertical(|ui| {
                    let size = vec2(ui.available_width().max(300.0), 330.0);
                    super::node_editor::node_canvas(ui, &mut fc.graph, &mut fc.graph_state, size, &app.config.motion_templates);
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical().id_salt("fxc-node").max_height(300.0).show(ui, |ui| {
                        let r = super::node_editor::node_params(ui, &mut fc.graph, &mut fc.graph_state, fc.t, &mut app.config.motion_templates);
                        if let Some(j) = r.jump {
                            fc.t = j;
                            fc.animate = false;
                        }
                    });
                });
                return;
            }
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    if let Some(k) = super::inspector::add_effect_menu(ui) {
                        fc.chain.push(Effect::new(k));
                    }
                    ui.menu_button("✨ Start from…", |ui| {
                        for (n, chain) in starter_chains() {
                            if ui.button(n).clicked() {
                                fc.chain = chain;
                                fc.name = n.to_string();
                                fc.editing = None;
                                ui.close();
                            }
                        }
                    });
                    if !fc.chain.is_empty() && ui.button("Clear").clicked() {
                        fc.chain.clear();
                        fc.editing = None;
                    }
                });
                ui.label(RichText::new("Effects run top to bottom. Each has its own mix, mask and keyframes.").small().color(theme::text_dim()));
                egui::ScrollArea::vertical().id_salt("fxc-chain").max_height(560.0).show(ui, |ui| {
                    if fc.chain.is_empty() {
                        ui.add_space(20.0);
                        ui.label(RichText::new("Add effects to build your own look.").color(theme::text_dim()));
                    }
                    let mut res = RowResult::default();
                    super::inspector::effect_stack(ui, &mut fc.chain, fc.t, &mut res);
                    if let Some(j) = res.jump {
                        fc.t = j;
                        fc.animate = false;
                    }
                });
            });
        });
    });
    if save {
        let entry = (app.fxcreator.name.trim().to_string(), app.fxcreator.result());
        match app.fxcreator.editing {
            Some(i) if i < app.config.effect_presets.len() => app.config.effect_presets[i] = entry,
            _ => {
                app.config.effect_presets.push(entry);
                app.fxcreator.editing = Some(app.config.effect_presets.len() - 1);
            }
        }
        app.config.save();
        app.lib.forget_custom_thumbs();
        app.notify(format!("Saved effect “{}”", app.fxcreator.name));
    }
    if apply {
        match app.selection.first().copied() {
            Some(id) => {
                let chain = app.fxcreator.result();
                if let Some(c) = app.project.clip_mut(id) {
                    c.effects.extend(chain);
                    app.insp.tab = super::inspector::Tab::Effects;
                    app.notify("Effect chain applied");
                }
            }
            None => app.notify_err("Select a clip on the timeline first"),
        }
    }
    if load_sel {
        match app.selection.first().and_then(|id| app.project.clip(*id)).map(|c| c.effects.clone()) {
            Some(fx) if !fx.is_empty() => {
                if let [e] = fx.as_slice()
                    && let Some(g) = &e.graph {
                        app.fxcreator.graph = g.clone();
                        app.fxcreator.graph_mode = true;
                    } else {
                        app.fxcreator.chain = fx;
                        app.fxcreator.graph_mode = false;
                    }
                app.fxcreator.editing = None;
            }
            _ => app.notify_err("Select a clip with effects first"),
        }
    }
    if update_target {
        if let Some((cid, idx)) = app.fxcreator.target {
            let g = app.fxcreator.graph.clone();
            match app.project.clip_mut(cid).and_then(|c| c.effects.get_mut(idx)) {
                Some(e) if e.kind == crate::effects::EffectKind::NodeGraph => {
                    e.graph = Some(g);
                    app.notify("Node graph updated");
                }
                _ => app.notify_err("That clip effect no longer exists"),
            }
        }
    }
    if !open {
        app.fxcreator.target = None;
    }
    app.fxcreator.open = open;
}
