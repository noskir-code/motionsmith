//! Reusable widgets: keyframeable property rows, section headers, tiles.

use super::theme;
use crate::keyframe::{Anim, Easing};
use eframe::egui::{self, Color32, RichText, Ui};
use std::ops::RangeInclusive;

#[derive(Default)]
pub struct RowResult {
    pub changed: bool,
    /// Clip-local time to move the playhead to.
    pub jump: Option<f64>,
    /// Index of an effect whose node graph should be opened.
    pub open_graph: Option<usize>,
}

impl RowResult {
    pub fn merge(&mut self, o: RowResult) {
        self.changed |= o.changed;
        if o.jump.is_some() {
            self.jump = o.jump;
        }
        if o.open_graph.is_some() {
            self.open_graph = o.open_graph;
        }
    }
}

/// A parameter whose value is an index into `choices` (dropdown).
pub fn choice_row(ui: &mut Ui, label: &str, anim: &mut Anim, local: f64, choices: &[&str], id: impl std::hash::Hash + std::fmt::Debug) -> RowResult {
    let mut res = RowResult::default();
    ui.horizontal(|ui| {
        ui.add_space(22.0);
        ui.add_sized([96.0, 18.0], egui::Label::new(label).truncate());
        let cur = (anim.base(local).round().max(0.0) as usize).min(choices.len().saturating_sub(1));
        let mut sel = cur;
        egui::ComboBox::from_id_salt(id).selected_text(choices.get(cur).copied().unwrap_or("?")).width(170.0).show_ui(ui, |ui| {
            for (i, c) in choices.iter().enumerate() {
                ui.selectable_value(&mut sel, i, *c);
            }
        });
        if sel != cur {
            anim.set(local, sel as f32);
            res.changed = true;
        }
    });
    res
}

/// An After Effects–style property row:
/// `[⏱] Label  [value]  [◀][◆][▶]`
pub fn anim_row(
    ui: &mut Ui,
    label: &str,
    anim: &mut Anim,
    local: f64,
    range: RangeInclusive<f32>,
    speed: f32,
    suffix: &str,
) -> RowResult {
    let mut res = RowResult::default();
    ui.horizontal(|ui| {
        let animated = anim.animated();
        let sw = ui
            .add(
                egui::Button::new(RichText::new("⏱").color(if animated { theme::accent() } else { theme::text_dim() }))
                    .frame(false)
                    .min_size(egui::vec2(18.0, 18.0)),
            )
            .on_hover_text(if animated { "Stopwatch ON — click to remove all keyframes" } else { "Enable keyframes (stopwatch)" });
        if sw.clicked() {
            anim.toggle_stopwatch(local);
            res.changed = true;
        }
        let lab = if anim.wiggle.is_some() { RichText::new(format!("{label} ~")).color(theme::ORANGE) } else { RichText::new(label) };
        let lr = ui
            .add_sized([96.0, 18.0], egui::Label::new(lab).truncate().sense(egui::Sense::click()))
            .on_hover_text("Right-click for expressions (wiggle)");
        lr.context_menu(|ui| {
            let mut on = anim.wiggle.is_some();
            if ui.checkbox(&mut on, "wiggle(freq, amp) expression").changed() {
                let span = (range.end() - range.start()).abs();
                anim.wiggle = if on { Some(crate::keyframe::Wiggle { freq: 2.0, amp: (span * 0.02).max(0.5), seed: (local * 1000.0) as u32 ^ 77 }) } else { None };
                res.changed = true;
            }
            if let Some(w) = anim.wiggle.as_mut() {
                ui.horizontal(|ui| {
                    ui.label("Frequency");
                    res.changed |= ui.add(egui::DragValue::new(&mut w.freq).range(0.05..=30.0).speed(0.05).suffix(" /s")).changed();
                });
                ui.horizontal(|ui| {
                    ui.label("Amount");
                    res.changed |= ui.add(egui::DragValue::new(&mut w.amp).range(0.0..=10000.0).speed(0.2).suffix(suffix)).changed();
                });
                if ui.button("New random seed").clicked() {
                    w.seed = w.seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                    res.changed = true;
                }
            }
            ui.separator();
            if ui.button("Remove keyframes & expression").clicked() {
                anim.keys.clear();
                anim.wiggle = None;
                res.changed = true;
                ui.close();
            }
        });
        let mut v = anim.base(local);
        let r = ui.add(egui::DragValue::new(&mut v).range(range.clone()).speed(speed).suffix(suffix).max_decimals(2));
        if r.changed() {
            anim.set(local, v);
            res.changed = true;
        }
        if animated {
            let has_key = anim.key_index_at(local).is_some();
            if ui.add(egui::Button::new("◀").frame(false)).on_hover_text("Previous keyframe").clicked() {
                res.jump = anim.prev_key(local);
            }
            let diamond = if has_key { RichText::new("♦").color(theme::ORANGE) } else { RichText::new("◊").color(theme::text_dim()) };
            if ui.add(egui::Button::new(diamond).frame(false)).on_hover_text("Add / remove keyframe here").clicked() {
                anim.toggle_key(local);
                res.changed = true;
            }
            if ui.add(egui::Button::new("▶").frame(false)).on_hover_text("Next keyframe").clicked() {
                res.jump = anim.next_key(local);
            }
        }
    });
    res
}

/// A plain slider row for non-animated values.
pub fn slider_row(ui: &mut Ui, label: &str, v: &mut f32, range: RangeInclusive<f32>, suffix: &str) -> bool {
    ui.horizontal(|ui| {
        ui.add_space(22.0);
        ui.add_sized([96.0, 18.0], egui::Label::new(label).truncate());
        ui.add(egui::Slider::new(v, range).suffix(suffix)).changed()
    })
    .inner
}

pub fn color_row(ui: &mut Ui, label: &str, c: &mut [f32; 4]) -> bool {
    ui.horizontal(|ui| {
        ui.add_space(22.0);
        ui.add_sized([96.0, 18.0], egui::Label::new(label).truncate());
        ui.color_edit_button_rgba_unmultiplied(c).changed()
    })
    .inner
}

pub fn section(ui: &mut Ui, title: &str, default_open: bool, add: impl FnOnce(&mut Ui)) {
    egui::CollapsingHeader::new(RichText::new(title).strong().color(Color32::from_gray(225)))
        .default_open(default_open)
        .show(ui, add);
}

pub fn easing_combo(ui: &mut Ui, id: &str, e: &mut Easing) -> bool {
    let mut changed = false;
    egui::ComboBox::from_id_salt(id).selected_text(e.label()).width(110.0).show_ui(ui, |ui| {
        for opt in Easing::ALL {
            changed |= ui.selectable_value(e, opt, opt.label()).changed();
        }
    });
    changed
}

/// Pick a speed curve (Linear, Ease In, Ease Out, Easy Ease, Overshoot,
/// Bounce, Elastic) for a movement, each with a small drawing of its shape.
pub fn curve_combo(ui: &mut Ui, id: impl std::hash::Hash + std::fmt::Debug, e: &mut Easing, width: f32) -> bool {
    let mut changed = false;
    egui::ComboBox::from_id_salt(id).selected_text(e.label()).width(width).height(400.0).show_ui(ui, |ui| {
        for opt in Easing::CURVES {
            changed |= curve_item(ui, e == &opt, opt.label(), Some(opt)).on_hover_text(opt.hint()).clicked() && {
                *e = opt;
                true
            };
        }
    });
    changed
}

/// As `curve_combo`, with a first choice that keeps the item's own curves
/// (`None`), named `own`.
pub fn curve_combo_opt(ui: &mut Ui, id: impl std::hash::Hash + std::fmt::Debug, e: &mut Option<Easing>, own: &str, width: f32) -> bool {
    let mut changed = false;
    let text = e.map_or(own.to_string(), |x| x.label().to_string());
    egui::ComboBox::from_id_salt(id).selected_text(text).width(width).height(400.0).show_ui(ui, |ui| {
        if curve_item(ui, e.is_none(), own, None).clicked() {
            *e = None;
            changed = true;
        }
        for opt in Easing::CURVES {
            if curve_item(ui, *e == Some(opt), opt.label(), Some(opt)).on_hover_text(opt.hint()).clicked() {
                *e = Some(opt);
                changed = true;
            }
        }
    });
    changed
}

/// A menu row: a tiny graph of the curve, then its name.
fn curve_item(ui: &mut Ui, selected: bool, label: &str, curve: Option<Easing>) -> egui::Response {
    let resp = ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(egui::vec2(26.0, 16.0), egui::Sense::hover());
        if let Some(c) = curve {
            let p = ui.painter();
            let n = 24;
            let pts: Vec<egui::Pos2> = (0..=n)
                .map(|i| {
                    let x = i as f32 / n as f32;
                    // room above and below for overshoot
                    egui::pos2(r.min.x + x * r.width(), r.max.y - 3.0 - c.apply(x) * (r.height() - 6.0))
                })
                .collect();
            p.add(egui::Shape::line(pts, egui::Stroke::new(1.5, if selected { theme::accent() } else { theme::text_dim() })));
        }
        ui.add(egui::Button::selectable(selected, label))
    });
    resp.inner
}

/// Small rounded "tab" button used for room selection.
pub fn tab(ui: &mut Ui, selected: bool, text: &str) -> egui::Response {
    let rt = if selected { RichText::new(text).color(Color32::WHITE).strong() } else { RichText::new(text).color(theme::text_dim()) };
    let b = egui::Button::new(rt).fill(if selected { theme::accent_dim() } else { Color32::TRANSPARENT }).corner_radius(5);
    ui.add(b)
}

/// A length as HH:MM:SS:FF at `fps` frames per second.
pub fn fmt_dur(t: f64, fps: f64) -> String {
    crate::model::timecode(t, if fps > 0.0 { fps } else { 30.0 })
}
