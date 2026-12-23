//! Creative designers: particle designer, mask creator panel, colour wheels,
//! LUT loader and the Transition Creator window.

use super::widgets::{RowResult, anim_row, color_row, section, slider_row};
use super::{App, theme};
use crate::effects::Effect;
use crate::img::Img;
use crate::keyframe::Easing;
use crate::mask::{Mask, MaskKind, MaskMode};
use crate::particles::{EmitterShape, ParticleShape, ParticleSystem};
use crate::transitions::{CustomTransition, WipePattern};
use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Stroke, TextureHandle, vec2};
use std::time::Instant;

fn drag(ui: &mut egui::Ui, label: &str, v: &mut f32, range: std::ops::RangeInclusive<f32>, speed: f32, suffix: &str) -> bool {
    ui.horizontal(|ui| {
        ui.add_space(22.0);
        ui.add_sized([96.0, 18.0], egui::Label::new(label).truncate());
        ui.add(egui::DragValue::new(v).range(range).speed(speed).suffix(suffix).max_decimals(2)).changed()
    })
    .inner
}

// ------------------------------------------------------------------ particles

pub fn particle_designer(ui: &mut egui::Ui, ps: &mut ParticleSystem, local: f64, user_presets: &mut Vec<(String, ParticleSystem)>) -> RowResult {
    let mut res = RowResult::default();
    ui.horizontal(|ui| {
        ui.menu_button(RichText::new("✨ Presets").strong(), |ui| {
            for (name, p) in crate::particles::presets() {
                if ui.button(name).clicked() {
                    *ps = p;
                    ui.close();
                }
            }
            if !user_presets.is_empty() {
                ui.separator();
                ui.label(RichText::new("My presets").small().color(theme::text_dim()));
                let mut remove = None;
                for (i, (name, p)) in user_presets.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if ui.button(name).clicked() {
                            *ps = p.clone();
                            ui.close();
                        }
                        if ui.small_button("✖").on_hover_text("Delete preset").clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    user_presets.remove(i);
                }
            }
        });
        ui.menu_button("💾 Save preset", |ui| {
            let id = ui.make_persistent_id("ps-name");
            let mut name: String = ui.data_mut(|d| d.get_temp(id)).unwrap_or_else(|| "My particles".into());
            ui.text_edit_singleline(&mut name);
            if ui.button("Save").clicked() {
                user_presets.retain(|(n, _)| *n != name);
                user_presets.push((name.clone(), ps.clone()));
                ui.close();
            }
            ui.data_mut(|d| d.insert_temp(id, name));
        });
        if ui.button("🎲 New seed").on_hover_text("Same settings, different random pattern").clicked() {
            ps.seed = ps.seed.wrapping_mul(747_796_405).wrapping_add(2_891_336_453) % 100_000;
        }
    });
    section(ui, "Emitter", true, |ui| {
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            ui.add_sized([96.0, 18.0], egui::Label::new("Shape"));
            egui::ComboBox::from_id_salt("emit").selected_text(ps.emitter.label()).show_ui(ui, |ui| {
                for e in EmitterShape::ALL {
                    ui.selectable_value(&mut ps.emitter, e, e.label());
                }
            });
        });
        res.merge(anim_row(ui, "Position X", &mut ps.x, local, -0.5..=1.5, 0.002, ""));
        res.merge(anim_row(ui, "Position Y", &mut ps.y, local, -0.5..=1.5, 0.002, ""));
        if matches!(ps.emitter, EmitterShape::Line | EmitterShape::Rectangle | EmitterShape::Circle) {
            slider_row(ui, "Width", &mut ps.width, 0.0..=1.5, "");
            if ps.emitter == EmitterShape::Rectangle {
                slider_row(ui, "Height", &mut ps.height, 0.0..=1.5, "");
            }
        }
        drag(ui, "Rate", &mut ps.rate, 0.0..=3000.0, 1.0, " /s");
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            ui.add_sized([96.0, 18.0], egui::Label::new("Burst"));
            ui.add(egui::DragValue::new(&mut ps.burst).range(0..=5000).speed(2.0));
            ui.label("every");
            ui.add(egui::DragValue::new(&mut ps.burst_every).range(0.0..=30.0).speed(0.05).suffix(" s"));
        });
        drag(ui, "Lifetime", &mut ps.lifetime, 0.05..=30.0, 0.02, " s");
        slider_row(ui, "Life variation", &mut ps.lifetime_var, 0.0..=1.0, "");
    });
    section(ui, "Path", ps.path.is_some(), |ui| {
        if super::paths::particle_path(ui, ps) {
            res.changed = true;
        }
    });
    section(ui, "Physics", true, |ui| {
        drag(ui, "Speed", &mut ps.speed, 0.0..=5000.0, 2.0, " px/s");
        slider_row(ui, "Speed variation", &mut ps.speed_var, 0.0..=1.0, "");
        slider_row(ui, "Direction", &mut ps.direction, -180.0..=180.0, "°");
        slider_row(ui, "Spread", &mut ps.spread, 0.0..=360.0, "°");
        drag(ui, "Gravity", &mut ps.gravity, -3000.0..=3000.0, 2.0, " px/s²");
        drag(ui, "Wind", &mut ps.wind, -3000.0..=3000.0, 2.0, " px/s²");
        slider_row(ui, "Air resistance", &mut ps.drag, 0.0..=5.0, "");
        drag(ui, "Turbulence", &mut ps.turbulence, 0.0..=1000.0, 1.0, " px");
        slider_row(ui, "Turbulence freq.", &mut ps.turbulence_freq, 0.05..=8.0, "");
    });
    section(ui, "Particle look", true, |ui| {
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            ui.add_sized([96.0, 18.0], egui::Label::new("Shape"));
            egui::ComboBox::from_id_salt("pshape").selected_text(ps.shape.label()).show_ui(ui, |ui| {
                for s in ParticleShape::ALL {
                    ui.selectable_value(&mut ps.shape, s, s.label());
                }
            });
        });
        if ps.shape == ParticleShape::Image {
            ui.horizontal(|ui| {
                ui.add_space(22.0);
                ui.add_sized([96.0, 18.0], egui::Label::new("Picture"));
                let name = ps.image.as_ref().and_then(|p| p.file_name()).map(|f| f.to_string_lossy().to_string()).unwrap_or_else(|| "none".into());
                let ok = ps.image.as_deref().map(|p| crate::particles::sprite(p).is_some()).unwrap_or(false);
                ui.label(RichText::new(&name).color(if ok { ui.visuals().text_color() } else { theme::ORANGE }))
                    .on_hover_text(ps.image.as_ref().map(|p| p.display().to_string()).unwrap_or_default());
                if ui.button("Choose…").on_hover_text("PNG, JPEG, WebP, GIF, BMP, TIFF or SVG — transparent PNG / SVG work best").clicked()
                    && let Some(p) = rfd::FileDialog::new()
                        .set_title("Particle picture")
                        .add_filter("Pictures", &["png", "jpg", "jpeg", "webp", "svg", "svgz", "gif", "bmp", "tif", "tiff", "tga"])
                        .pick_file()
                {
                    ps.image = Some(p);
                    res.changed = true;
                }
            });
            if ps.image.is_some() && !ps.image.as_deref().map(|p| crate::particles::sprite(p).is_some()).unwrap_or(false) {
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    ui.label(RichText::new("⚠ Can't read this picture — showing dots instead").small().color(theme::ORANGE));
                });
            }
            slider_row(ui, "Tint with colour", &mut ps.image_tint, 0.0..=1.0, "");
        }
        drag(ui, "Size start", &mut ps.size_start, 0.0..=1000.0, 0.5, " px");
        drag(ui, "Size end", &mut ps.size_end, 0.0..=1000.0, 0.5, " px");
        slider_row(ui, "Size variation", &mut ps.size_var, 0.0..=1.0, "");
        color_row(ui, "Color start", &mut ps.color_start);
        let mut mid = ps.color_mid.is_some();
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            if ui.checkbox(&mut mid, "Middle colour (3-colour gradient)").changed() {
                ps.color_mid = if mid {
                    let (a, b) = (ps.color_start, ps.color_end);
                    Some([(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0, (a[2] + b[2]) / 2.0, (a[3] + b[3]) / 2.0])
                } else {
                    None
                };
            }
        });
        if let Some(m) = ps.color_mid.as_mut() {
            color_row(ui, "Color middle", m);
        }
        color_row(ui, "Color end", &mut ps.color_end);
        slider_row(ui, "Hue variation", &mut ps.hue_var, 0.0..=1.0, "");
        slider_row(ui, "Opacity", &mut ps.opacity, 0.0..=100.0, " %");
        slider_row(ui, "Fade in", &mut ps.fade_in, 0.0..=1.0, "");
        slider_row(ui, "Fade out", &mut ps.fade_out, 0.0..=1.0, "");
        drag(ui, "Spin", &mut ps.spin, -2000.0..=2000.0, 2.0, " °/s");
        slider_row(ui, "Spin variation", &mut ps.spin_var, 0.0..=1.0, "");
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            ui.checkbox(&mut ps.additive, "Additive (glowing) blending");
        });
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            ui.add_sized([96.0, 18.0], egui::Label::new("Max particles"));
            ui.add(egui::DragValue::new(&mut ps.max_particles).range(10..=50_000).speed(10.0));
        });
    });
    res
}

// ------------------------------------------------------------------ mask creator

/// The "Masks" tab of the inspector for one clip.
pub fn mask_panel(ui: &mut egui::Ui, masks: &mut Vec<Mask>, sel: &mut usize, drawing: &mut bool, local: f64) -> RowResult {
    let mut res = RowResult::default();
    ui.label(RichText::new("Masks cut the clip to a shape. They move with the clip; edit them directly in the viewer.").small().color(theme::text_dim()));
    ui.horizontal_wrapped(|ui| {
        if ui.button("⬛ Rectangle").clicked() {
            masks.push(Mask::new(MaskKind::Rectangle));
            *sel = masks.len() - 1;
            *drawing = false;
        }
        if ui.button("○ Ellipse").clicked() {
            masks.push(Mask::new(MaskKind::Ellipse));
            *sel = masks.len() - 1;
            *drawing = false;
        }
        if ui.button("✏ Pen").on_hover_text("Click in the viewer to add points; click the first point to close the shape").clicked() {
            masks.push(Mask::new(MaskKind::Pen));
            *sel = masks.len() - 1;
            *drawing = true;
        }
        ui.menu_button("Presets", |ui| {
            for (name, list) in crate::mask::presets() {
                if ui.button(name).clicked() {
                    masks.extend(list);
                    *sel = masks.len() - 1;
                    *drawing = false;
                    ui.close();
                }
            }
        });
    });
    if *drawing {
        ui.colored_label(theme::ORANGE, "✏ Pen: click in the viewer to add points. Click the first point (or Finish) to close.");
        if ui.button("Finish path").clicked() {
            *drawing = false;
        }
    }
    if masks.is_empty() {
        ui.add_space(8.0);
        ui.label(RichText::new("No masks on this clip.").color(theme::text_dim()));
        return res;
    }
    *sel = (*sel).min(masks.len() - 1);
    ui.separator();
    let n = masks.len();
    let mut remove = None;
    let mut swap = None;
    for (i, m) in masks.iter_mut().enumerate() {
        let selected = *sel == i;
        egui::Frame::new().fill(if selected { theme::accent_dim().gamma_multiply(0.6) } else { theme::bg2() }).corner_radius(5).inner_margin(egui::Margin::same(4)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut m.enabled, "");
                if ui.add(egui::Label::new(RichText::new(format!("{}  ({})", m.name, m.kind.label())).strong()).sense(Sense::click())).clicked() {
                    *sel = i;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("✖").clicked() {
                        remove = Some(i);
                    }
                    if i + 1 < n && ui.small_button("⬇").clicked() {
                        swap = Some((i, i + 1));
                    }
                    if i > 0 && ui.small_button("⬆").clicked() {
                        swap = Some((i, i - 1));
                    }
                    egui::ComboBox::from_id_salt(("mmode", i)).selected_text(m.mode.label()).width(90.0).show_ui(ui, |ui| {
                        for md in MaskMode::ALL {
                            ui.selectable_value(&mut m.mode, md, md.label());
                        }
                    });
                });
            });
        });
    }
    if let Some(i) = remove {
        masks.remove(i);
        *drawing = false;
        if masks.is_empty() {
            return res;
        }
        *sel = (*sel).min(masks.len() - 1);
    }
    if let Some((a, b)) = swap {
        masks.swap(a, b);
        *sel = b;
    }
    let m = &mut masks[*sel];
    ui.add_space(6.0);
    section(ui, &format!("Mask: {}", m.name), true, |ui| {
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            ui.add_sized([96.0, 18.0], egui::Label::new("Name"));
            ui.text_edit_singleline(&mut m.name);
        });
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            ui.checkbox(&mut m.invert, "Inverted");
        });
        match m.kind {
            MaskKind::Pen => {
                res.merge(anim_row(ui, "Offset X", &mut m.x, local, -2.0..=2.0, 0.002, ""));
                res.merge(anim_row(ui, "Offset Y", &mut m.y, local, -2.0..=2.0, 0.002, ""));
                res.merge(anim_row(ui, "Scale X", &mut m.w, local, 0.0..=5.0, 0.005, "×"));
                res.merge(anim_row(ui, "Scale Y", &mut m.h, local, 0.0..=5.0, 0.005, "×"));
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    ui.label(format!("{} points", m.points.len()));
                    if ui.small_button("Clear points").clicked() {
                        m.points.clear();
                        *drawing = true;
                    }
                    if !*drawing && ui.small_button("Add points").clicked() {
                        *drawing = true;
                    }
                });
            }
            _ => {
                res.merge(anim_row(ui, "Center X", &mut m.x, local, -1.0..=2.0, 0.002, ""));
                res.merge(anim_row(ui, "Center Y", &mut m.y, local, -1.0..=2.0, 0.002, ""));
                res.merge(anim_row(ui, "Width", &mut m.w, local, 0.0..=3.0, 0.002, ""));
                res.merge(anim_row(ui, "Height", &mut m.h, local, 0.0..=3.0, 0.002, ""));
                if m.kind == MaskKind::Rectangle {
                    slider_row(ui, "Roundness", &mut m.roundness, 0.0..=1.0, "");
                }
            }
        }
        res.merge(anim_row(ui, "Rotation", &mut m.rotation, local, -3600.0..=3600.0, 0.5, "°"));
        res.merge(anim_row(ui, "Feather", &mut m.feather, local, 0.0..=1000.0, 0.5, " px"));
        res.merge(anim_row(ui, "Expansion", &mut m.expansion, local, -1000.0..=1000.0, 0.5, " px"));
        res.merge(anim_row(ui, "Opacity", &mut m.opacity, local, 0.0..=100.0, 0.5, " %"));
    });
    res
}

// ------------------------------------------------------------------ colour wheels

/// RGB offset ↔ wheel puck position (chroma plane, zero-sum RGB).
fn rgb_to_puck(r: f32, g: f32, b: f32) -> (f32, f32) {
    (r - (g + b) / 2.0, (g - b) * 0.866_025_4)
}

fn puck_to_rgb(u: f32, v: f32) -> [f32; 3] {
    let s3 = 3f32.sqrt();
    [2.0 * u / 3.0, -u / 3.0 + v / s3, -u / 3.0 - v / s3]
}

pub(super) fn wheel(ui: &mut egui::Ui, title: &str, rgb: [f32; 3], range: f32, size: f32) -> Option<[f32; 3]> {
    let mut out = None;
    ui.vertical(|ui| {
        ui.label(RichText::new(title).strong().size(12.0));
        let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click_and_drag());
        let p = ui.painter();
        let c = rect.center();
        let r = size / 2.0 - 3.0;
        p.circle_filled(c, r, theme::bg0());
        // hue ring
        let n = 72;
        for i in 0..n {
            let a0 = i as f32 / n as f32 * std::f32::consts::TAU;
            let a1 = (i + 1) as f32 / n as f32 * std::f32::consts::TAU;
            let col = puck_to_rgb(a0.cos(), -a0.sin());
            let m = col.iter().cloned().fold(f32::MIN, f32::max).max(1e-3);
            let cc = Color32::from_rgb(((0.5 + col[0] / m * 0.5) * 255.0) as u8, ((0.5 + col[1] / m * 0.5) * 255.0) as u8, ((0.5 + col[2] / m * 0.5) * 255.0) as u8);
            p.line_segment([c + vec2(a0.cos(), a0.sin()) * r, c + vec2(a1.cos(), a1.sin()) * r], Stroke::new(4.0, cc));
        }
        p.line_segment([c - vec2(r * 0.9, 0.0), c + vec2(r * 0.9, 0.0)], Stroke::new(1.0, Color32::from_white_alpha(25)));
        p.line_segment([c - vec2(0.0, r * 0.9), c + vec2(0.0, r * 0.9)], Stroke::new(1.0, Color32::from_white_alpha(25)));
        let (u, v) = rgb_to_puck(rgb[0], rgb[1], rgb[2]);
        let puck = c + vec2(u / range, -v / range) * (r - 6.0);
        p.circle_filled(puck, 5.0, Color32::WHITE);
        p.circle_stroke(puck, 5.0, Stroke::new(1.5, Color32::BLACK));
        if resp.dragged() || resp.clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let mut d = (pos - c) / (r - 6.0);
                if d.length() > 1.0 {
                    d = d.normalized();
                }
                out = Some(puck_to_rgb(d.x * range, -d.y * range));
            }
        }
        if resp.double_clicked() {
            out = Some([0.0; 3]);
        }
        resp.on_hover_text("Drag to tint, double-click to reset");
        ui.label(RichText::new(format!("R {:+.2}  G {:+.2}  B {:+.2}", rgb[0], rgb[1], rgb[2])).size(9.5).color(theme::text_dim()));
    });
    out
}

/// Custom editor for the Color Wheels effect (Resolve primaries).
pub fn color_wheels(ui: &mut egui::Ui, e: &mut Effect, local: f64) -> RowResult {
    let mut res = RowResult::default();
    let size = ((ui.available_width() - 30.0) / 2.0).clamp(90.0, 150.0);
    let wheels: [(&str, usize, f32, Option<usize>); 4] = [("Lift", 0, 0.5, Some(3)), ("Gamma", 4, 0.5, Some(7)), ("Gain", 8, 1.0, Some(11)), ("Offset", 12, 0.3, None)];
    for row in wheels.chunks(2) {
        ui.horizontal(|ui| {
            for (title, base, range, master) in row {
                ui.vertical(|ui| {
                    let rgb = [e.params[*base].base(local), e.params[base + 1].base(local), e.params[base + 2].base(local)];
                    if let Some(new) = wheel(ui, title, rgb, *range, size) {
                        for k in 0..3 {
                            e.params[base + k].set(local, new[k]);
                        }
                        res.changed = true;
                    }
                    if let Some(mi) = master {
                        let mut v = e.params[*mi].base(local);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Master").small());
                            if ui.add(egui::DragValue::new(&mut v).range(-range..=*range).speed(0.002).max_decimals(3)).changed() {
                                e.params[*mi].set(local, v);
                                res.changed = true;
                            }
                        });
                    }
                });
            }
        });
    }
    let defs = e.kind.params();
    for i in 15..18 {
        res.merge(anim_row(ui, defs[i].name, &mut e.params[i], local, defs[i].min..=defs[i].max, 0.005, ""));
    }
    if ui.small_button("Reset all wheels").clicked() {
        let en = e.enabled;
        *e = Effect::new(e.kind);
        e.enabled = en;
    }
    res
}

/// LUT file chooser.
pub fn lut_picker(ui: &mut egui::Ui, e: &mut Effect) {
    ui.horizontal(|ui| {
        ui.add_space(22.0);
        if ui.button("📂 Load .cube LUT…").clicked() {
            if let Some(p) = rfd::FileDialog::new().add_filter("3D LUT", &["cube", "CUBE"]).pick_file() {
                e.file = Some(p);
            }
        }
        if e.file.is_some() && ui.small_button("✖").on_hover_text("Remove LUT").clicked() {
            e.file = None;
        }
    });
    match &e.file {
        None => {
            ui.label(RichText::new("No LUT loaded").color(theme::text_dim()));
        }
        Some(p) => {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            match crate::grading::load_lut(p) {
                Ok(l) => ui.label(RichText::new(format!("✔ {name}  ({0}³)", l.size)).color(Color32::from_rgb(120, 220, 140))),
                Err(err) => ui.colored_label(Color32::from_rgb(255, 120, 120), format!("{name}: {err}")),
            };
        }
    }
}

// ------------------------------------------------------------------ transition creator

pub struct TransitionCreator {
    pub open: bool,
    pub design: CustomTransition,
    pub name: String,
    pub duration: f64,
    /// Index in the user library being edited.
    pub editing: Option<usize>,
    started: Option<Instant>,
    scrub: Option<f32>,
    tex: Option<TextureHandle>,
    samples: Option<(Img, Img)>,
    /// Decoder for video-stinger previews.
    renderer: Option<crate::render::Renderer>,
}

impl TransitionCreator {
    /// Open the creator on a stinger design.
    pub fn open_stinger(&mut self) {
        self.open = true;
        self.editing = None;
        if let Some((n, d)) = crate::transitions::stinger_presets().into_iter().next() {
            self.design = d;
            self.name = n.replace("Stinger: ", "My Stinger ");
        }
        self.duration = 1.0;
    }
}

impl Default for TransitionCreator {
    fn default() -> Self {
        Self {
            open: false,
            design: CustomTransition::default(),
            name: "My Transition".into(),
            duration: 1.0,
            editing: None,
            started: None,
            scrub: None,
            tex: None,
            samples: None,
            renderer: None,
        }
    }
}

fn sample_pair(w: usize, h: usize) -> (Img, Img) {
    let mut a = Img::new(w, h);
    let mut b = Img::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let u = x as f32 / w as f32;
            let v = y as f32 / h as f32;
            let sun = (((u - 0.3).powi(2) + (v - 0.4).powi(2) * 0.35).sqrt() < 0.1) as i32 as f32;
            let hill = (v > 0.7 + 0.08 * (u * 9.0).sin()) as i32 as f32;
            a.px[y * w + x] = [
                (0.15 + 0.35 * v + sun * 0.8 - hill * 0.1).min(1.0),
                (0.35 + 0.25 * (1.0 - v) + sun * 0.5 + hill * 0.25).min(1.0),
                (0.75 - hill * 0.5).min(1.0),
                1.0,
            ];
            let ring = ((((u - 0.65) * 1.78).powi(2) + (v - 0.5).powi(2)).sqrt() * 14.0) as i32 % 2;
            b.px[y * w + x] = [0.95, 0.45 + 0.3 * u + ring as f32 * 0.15, 0.25 + 0.35 * v, 1.0];
        }
    }
    (a, b)
}

pub fn transition_creator(app: &mut App, ctx: &egui::Context) {
    if !app.tcreator.open {
        return;
    }
    let mut open = true;
    let mut save = false;
    let mut apply = false;
    egui::Window::new("✨ Transition Creator").open(&mut open).default_size([860.0, 560.0]).resizable(true).show(ctx, |ui| {
        let tc = &mut app.tcreator;
        if tc.samples.is_none() {
            tc.samples = Some(sample_pair(384, 216));
        }
        ui.horizontal_top(|ui| {
            // ---------------- controls
            ui.vertical(|ui| {
                ui.set_width(380.0);
                egui::ScrollArea::vertical().max_height(500.0).show(ui, |ui| {
                    let d = &mut tc.design;
                    ui.horizontal(|ui| {
                        ui.label("Start from");
                        ui.menu_button("Presets…", |ui| {
                            for (name, p) in crate::transitions::custom_presets() {
                                if ui.button(name).clicked() {
                                    *d = p;
                                    tc.name = name.to_string();
                                    ui.close();
                                }
                            }
                        });
                        ui.menu_button("Stingers…", |ui| {
                            for (name, p) in crate::transitions::stinger_presets() {
                                if ui.button(&name).clicked() {
                                    *d = p;
                                    tc.name = name.replace("Stinger: ", "My Stinger ");
                                    ui.close();
                                }
                            }
                        });
                        if ui.button("Reset").clicked() {
                            *d = CustomTransition::default();
                        }
                    });
                    section(ui, "Reveal pattern", true, |ui| {
                        ui.horizontal(|ui| {
                            ui.add_space(22.0);
                            ui.add_sized([96.0, 18.0], egui::Label::new("Pattern"));
                            egui::ComboBox::from_id_salt("tc-pat").selected_text(d.pattern.label()).show_ui(ui, |ui| {
                                for p in WipePattern::ALL {
                                    ui.selectable_value(&mut d.pattern, p, p.label());
                                }
                            });
                        });
                        if d.pattern != WipePattern::Cut {
                            slider_row(ui, "Angle", &mut d.angle, -180.0..=180.0, "°");
                            ui.horizontal(|ui| {
                                ui.add_space(22.0);
                                ui.add_sized([96.0, 18.0], egui::Label::new("Bands / tiles"));
                                ui.add(egui::Slider::new(&mut d.count, 1..=40));
                            });
                            slider_row(ui, "Softness", &mut d.softness, 0.0..=1.0, "");
                            ui.horizontal(|ui| {
                                ui.add_space(22.0);
                                ui.checkbox(&mut d.reverse, "Reverse direction");
                            });
                            ui.horizontal(|ui| {
                                ui.add_space(22.0);
                                ui.add_sized([96.0, 18.0], egui::Label::new("Easing"));
                                egui::ComboBox::from_id_salt("tc-ease").selected_text(d.easing.label()).show_ui(ui, |ui| {
                                    for e in Easing::ALL {
                                        if e != Easing::Hold {
                                            ui.selectable_value(&mut d.easing, e, e.label());
                                        }
                                    }
                                });
                            });
                        }
                    });
                    section(ui, "Outgoing clip (A) at the end", false, |ui| {
                        slider_row(ui, "Scale", &mut d.a_scale, 0.0..=5.0, "×");
                        slider_row(ui, "Rotate", &mut d.a_rotate, -720.0..=720.0, "°");
                        slider_row(ui, "Move X", &mut d.a_x, -1.5..=1.5, "");
                        slider_row(ui, "Move Y", &mut d.a_y, -1.5..=1.5, "");
                        slider_row(ui, "Opacity", &mut d.a_opacity, 0.0..=1.0, "");
                    });
                    section(ui, "Incoming clip (B) at the start", false, |ui| {
                        slider_row(ui, "Scale", &mut d.b_scale, 0.0..=5.0, "×");
                        slider_row(ui, "Rotate", &mut d.b_rotate, -720.0..=720.0, "°");
                        slider_row(ui, "Move X", &mut d.b_x, -1.5..=1.5, "");
                        slider_row(ui, "Move Y", &mut d.b_y, -1.5..=1.5, "");
                        slider_row(ui, "Opacity", &mut d.b_opacity, 0.0..=1.0, "");
                    });
                    section(ui, "Extras", true, |ui| {
                        slider_row(ui, "Blur peak", &mut d.blur, 0.0..=120.0, " px");
                        slider_row(ui, "Flash", &mut d.flash, 0.0..=1.0, "");
                        if d.flash > 0.0 {
                            color_row(ui, "Flash color", &mut d.flash_color);
                        }
                        slider_row(ui, "Edge glow", &mut d.edge, 0.0..=0.2, "");
                        if d.edge > 0.0 {
                            color_row(ui, "Edge color", &mut d.edge_color);
                        }
                    });
                    section(ui, "Stinger (hard cut behind a graphic)", d.pattern == WipePattern::Cut || d.stinger_media.is_some(), |ui| {
                        ui.label(RichText::new("A stinger covers the frame with an animation and cuts to the next shot while hidden.").small().color(theme::text_dim()));
                        ui.horizontal(|ui| {
                            ui.add_space(22.0);
                            let mut is_cut = d.pattern == WipePattern::Cut;
                            if ui.checkbox(&mut is_cut, "Hard cut").changed() {
                                d.pattern = if is_cut { WipePattern::Cut } else { WipePattern::Dissolve };
                            }
                        });
                        slider_row(ui, "Cut point", &mut d.cut, 0.0..=1.0, "");
                        ui.horizontal(|ui| {
                            ui.add_space(22.0);
                            if ui.button("📂 Video stinger…").on_hover_text("A video file (with alpha, green screen or black background)").clicked() {
                                if let Some(path) = rfd::FileDialog::new().add_filter("Video", crate::media::VIDEO_EXT).add_filter("All files", &["*"]).pick_file() {
                                    let sm = d.stinger_media.get_or_insert_with(Default::default);
                                    sm.path = path;
                                    if d.pattern != WipePattern::Cut {
                                        d.pattern = WipePattern::Cut;
                                    }
                                }
                            }
                            if d.stinger_media.is_some() && ui.button("✖ Remove video").clicked() {
                                d.stinger_media = None;
                            }
                        });
                        if let Some(sm) = d.stinger_media.as_mut() {
                            let name = sm.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                            ui.horizontal(|ui| {
                                ui.add_space(22.0);
                                ui.label(RichText::new(format!("🎞 {name}")).strong());
                            });
                            ui.horizontal(|ui| {
                                ui.add_space(22.0);
                                ui.add_sized([96.0, 18.0], egui::Label::new("Background"));
                                egui::ComboBox::from_id_salt("tc-key").selected_text(sm.key.label()).show_ui(ui, |ui| {
                                    for k in crate::transitions::StingerKey::ALL {
                                        ui.selectable_value(&mut sm.key, k, k.label());
                                    }
                                });
                            });
                            if matches!(sm.key, crate::transitions::StingerKey::Green | crate::transitions::StingerKey::Blue) {
                                slider_row(ui, "Key tolerance", &mut sm.tolerance, 0.02..=1.0, "");
                            }
                            let rd = tc.renderer.get_or_insert_with(crate::render::Renderer::new);
                            match rd.stinger_duration(&sm.path) {
                                Some(len) => {
                                    ui.horizontal(|ui| {
                                        ui.add_space(22.0);
                                        ui.label(RichText::new(format!("Length {len:.2} s")).color(theme::text_dim()));
                                        if ui.small_button("Use as transition duration").clicked() {
                                            tc.duration = len;
                                        }
                                    });
                                }
                                None => {
                                    ui.colored_label(theme::ORANGE, "This file can't be decoded as video");
                                }
                            }
                        }
                    });
                    section(ui, "Motion graphic overlay", d.overlay.is_some(), |ui| {
                        ui.label(RichText::new("Animated shapes drawn over the transition, stretched to its duration.").small().color(theme::text_dim()));
                        ui.horizontal(|ui| {
                            ui.add_space(22.0);
                            ui.menu_button(if d.overlay.is_some() { "Change graphic…" } else { "➕ Add graphic…" }, |ui| {
                                for i in 0..super::motion_designer::motion_preset_count(&app.config.motion_templates) {
                                    if let Some((n, m)) = super::motion_designer::motion_preset(i, &app.config.motion_templates) {
                                        if ui.button(&n).clicked() {
                                            d.overlay = Some(m);
                                            ui.close();
                                        }
                                    }
                                }
                            });
                            if d.overlay.is_some() && ui.button("✖ Remove").clicked() {
                                d.overlay = None;
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.add_space(22.0);
                            if ui.button("Use Motion Designer graphic").on_hover_text("Takes the graphic currently open in the Motion Designer").clicked() {
                                d.overlay = Some(app.mdesigner.mg.clone());
                            }
                            if let Some(m) = &d.overlay {
                                if ui.button("🎬 Edit in Motion Designer").clicked() {
                                    app.mdesigner.mg = m.clone();
                                    app.mdesigner.open = true;
                                }
                            }
                        });
                    });
                });
            });
            ui.separator();
            // ---------------- preview
            ui.vertical(|ui| {
                let p = match tc.scrub {
                    Some(p) => p,
                    None => {
                        let t0 = *tc.started.get_or_insert_with(Instant::now);
                        let cycle = 2.4f32;
                        let x = (t0.elapsed().as_secs_f32() % cycle) / cycle;
                        // hold briefly at both ends
                        ((x - 0.15) / 0.7).clamp(0.0, 1.0)
                    }
                };
                let (a, b) = tc.samples.as_ref().unwrap();
                let stinger = match &tc.design.stinger_media {
                    Some(sm) => tc.renderer.get_or_insert_with(crate::render::Renderer::new).stinger_frame(sm, p, a.w, a.h),
                    None => None,
                };
                let frame = crate::transitions::apply_custom_with(&tc.design, a, b, p, stinger.as_ref());
                let mut bg = Img::filled(frame.w, frame.h, [0.0, 0.0, 0.0, 1.0]);
                crate::img::composite(&mut bg, &frame, crate::img::BlendMode::Normal, 1.0);
                let ci = egui::ColorImage::from_rgba_unmultiplied([bg.w, bg.h], &bg.to_rgba8());
                match &mut tc.tex {
                    Some(t) => t.set(ci, egui::TextureOptions::LINEAR),
                    None => tc.tex = Some(ui.ctx().load_texture("tc-preview", ci, egui::TextureOptions::LINEAR)),
                }
                let w = ui.available_width().clamp(300.0, 640.0);
                if let Some(t) = &tc.tex {
                    ui.add(egui::Image::new((t.id(), vec2(w, w * 9.0 / 16.0))));
                }
                ui.horizontal(|ui| {
                    let mut scrub = tc.scrub.is_some();
                    if ui.checkbox(&mut scrub, "Scrub manually").changed() {
                        tc.scrub = if scrub { Some(0.5) } else { None };
                    }
                    if let Some(s) = tc.scrub.as_mut() {
                        ui.add(egui::Slider::new(s, 0.0..=1.0).show_value(true));
                    } else {
                        ui.label(RichText::new(format!("progress {:.0}%", p * 100.0)).color(theme::text_dim()));
                    }
                });
                ui.add_space(10.0);
                egui::Grid::new("tc-save").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                    ui.label("Name");
                    ui.text_edit_singleline(&mut tc.name);
                    ui.end_row();
                    ui.label("Duration");
                    ui.add(egui::DragValue::new(&mut tc.duration).range(0.1..=10.0).speed(0.05).suffix(" s"));
                    ui.end_row();
                });
                ui.horizontal(|ui| {
                    let label = if tc.editing.is_some() { "💾 Update in My Transitions" } else { "💾 Save to My Transitions" };
                    if ui.add(egui::Button::new(RichText::new(label).strong()).fill(theme::accent_dim())).clicked() {
                        save = true;
                    }
                    if ui.button("Apply to selected clip").on_hover_text("Uses it as the selected clip's transition in").clicked() {
                        apply = true;
                    }
                });
                ui.label(RichText::new("Saved transitions appear in the Transitions room under “My Transitions”.").small().color(theme::text_dim()));
            });
        });
        ui.ctx().request_repaint();
    });
    if save {
        let entry = (app.tcreator.name.trim().to_string(), app.tcreator.design.clone());
        match app.tcreator.editing {
            Some(i) if i < app.config.custom_transitions.len() => app.config.custom_transitions[i] = entry,
            _ => {
                app.config.custom_transitions.push(entry);
                app.tcreator.editing = Some(app.config.custom_transitions.len() - 1);
            }
        }
        app.config.save();
        app.lib.forget_custom_thumbs();
        app.notify(format!("Saved transition “{}”", app.tcreator.name));
    }
    if apply {
        if let Some(id) = app.selection.first().copied() {
            let tr = crate::transitions::Transition::custom(app.tcreator.design.clone(), app.tcreator.duration);
            for g in app.project.linked_group(id) {
                if let Some(c) = app.project.clip_mut(g) {
                    let mut t = tr.clone();
                    t.duration = t.duration.min(c.duration);
                    c.transition_in = Some(t);
                }
            }
            app.notify("Custom transition applied");
        } else {
            app.notify_err("Select a clip on the timeline first");
        }
    }
    app.tcreator.open = open;
}

// ------------------------------------------------------------------ viewer mask editing

#[derive(Clone, Copy)]
pub enum MaskDrag {
    Point(usize),
    Move { q0: [f32; 2], x0: f32, y0: f32 },
    Corner,
}

/// Map layer-relative (0..1) coordinates to screen and back.
pub struct LayerMap {
    pub xf: crate::render::XForm,
    pub nw: f32,
    pub nh: f32,
    pub origin: Pos2,
    pub k: f32,
}

impl LayerMap {
    pub fn to_screen(&self, q: [f32; 2]) -> Pos2 {
        let l = [(q[0] - 0.5) * self.nw, (q[1] - 0.5) * self.nh];
        let p = self.xf.forward(l);
        self.origin + vec2(p[0] * self.k, p[1] * self.k)
    }
    pub fn to_layer(&self, s: Pos2) -> [f32; 2] {
        let p = [(s.x - self.origin.x) / self.k, (s.y - self.origin.y) / self.k];
        let l = self.xf.inverse(p);
        [l[0] / self.nw + 0.5, l[1] / self.nh + 0.5]
    }
}

pub fn draw_mask_outline(p: &egui::Painter, map: &LayerMap, m: &Mask, local: f64, selected: bool) {
    let pts: Vec<Pos2> = m.outline(local).iter().map(|q| map.to_screen(*q)).collect();
    if pts.len() < 2 {
        if let Some(pt) = pts.first() {
            p.circle_filled(*pt, 4.0, theme::ORANGE);
        }
        return;
    }
    let col = if selected { Color32::from_rgb(255, 210, 60) } else { Color32::from_rgb(255, 210, 60).gamma_multiply(0.45) };
    let mut closed = pts.clone();
    if m.kind != MaskKind::Pen || m.points.len() >= 3 {
        closed.push(pts[0]);
    }
    p.add(egui::Shape::line(closed, Stroke::new(if selected { 1.8 } else { 1.0 }, col)));
    if selected {
        if m.kind == MaskKind::Pen {
            for (i, pt) in pts.iter().enumerate() {
                p.rect_filled(Rect::from_center_size(*pt, vec2(8.0, 8.0)), 1.0, if i == 0 { theme::ORANGE } else { Color32::WHITE });
            }
        } else {
            let c = map.to_screen([m.x.eval(local), m.y.eval(local)]);
            p.circle_filled(c, 5.0, Color32::from_rgb(255, 210, 60));
            if m.kind == MaskKind::Rectangle {
                for pt in &pts {
                    p.rect_filled(Rect::from_center_size(*pt, vec2(8.0, 8.0)), 1.0, Color32::WHITE);
                }
            } else {
                for i in [0usize, 12, 24, 36] {
                    if let Some(pt) = pts.get(i) {
                        p.rect_filled(Rect::from_center_size(*pt, vec2(8.0, 8.0)), 1.0, Color32::WHITE);
                    }
                }
            }
        }
    }
}

/// Handle viewer interaction for the selected mask. Returns true when the
/// pointer interaction was used (so the transform tool stays inactive).
#[allow(clippy::too_many_arguments)]
pub fn edit_mask_in_viewer(
    resp: &egui::Response,
    map: &LayerMap,
    m: &mut Mask,
    local: f64,
    drawing: &mut bool,
    drag: &mut Option<MaskDrag>,
) -> bool {
    let hover = resp.hover_pos();
    let near = |a: Pos2, b: Option<Pos2>| b.map(|b| a.distance(b) < 9.0).unwrap_or(false);
    if m.kind == MaskKind::Pen && *drawing {
        if resp.clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let path: Vec<Pos2> = m.path(local).iter().map(|q| map.to_screen(*q)).collect();
                if m.points.len() >= 3 && near(path[0], Some(pos)) {
                    *drawing = false;
                } else {
                    // convert through the inverse of the pen offset/scale (identity for new paths)
                    let q = map.to_layer(pos);
                    let (ox, oy) = (m.x.eval(local), m.y.eval(local));
                    m.points.push([q[0] - ox, q[1] - oy]);
                }
            }
        }
        return true;
    }
    if resp.drag_started() {
        let Some(pos) = resp.interact_pointer_pos() else { return false };
        let outline: Vec<Pos2> = m.outline(local).iter().map(|q| map.to_screen(*q)).collect();
        if m.kind == MaskKind::Pen {
            if let Some(i) = outline.iter().position(|p| p.distance(pos) < 9.0) {
                *drag = Some(MaskDrag::Point(i));
                return true;
            }
        } else if outline.iter().any(|p| p.distance(pos) < 9.0) {
            *drag = Some(MaskDrag::Corner);
            return true;
        }
        if point_in(&outline, pos) || (m.kind != MaskKind::Pen && map.to_screen([m.x.eval(local), m.y.eval(local)]).distance(pos) < 10.0) {
            *drag = Some(MaskDrag::Move { q0: map.to_layer(pos), x0: m.x.eval(local), y0: m.y.eval(local) });
            return true;
        }
        return false;
    }
    if let (Some(d), Some(pos)) = (*drag, resp.interact_pointer_pos()) {
        if resp.dragged() {
            let q = map.to_layer(pos);
            match d {
                MaskDrag::Point(i) => {
                    if let Some(pt) = m.points.get_mut(i) {
                        // inverse of path(): undo offset (scale/rotation ignored while dragging points)
                        *pt = [q[0] - m.x.eval(local), q[1] - m.y.eval(local)];
                    }
                }
                MaskDrag::Move { q0, x0, y0 } => {
                    m.x.set(local, x0 + q[0] - q0[0]);
                    m.y.set(local, y0 + q[1] - q0[1]);
                }
                MaskDrag::Corner => {
                    let (cx, cy) = (m.x.eval(local), m.y.eval(local));
                    let rot = -m.rotation.eval(local).to_radians();
                    let (s, c) = rot.sin_cos();
                    let (dx, dy) = (q[0] - cx, q[1] - cy);
                    let (lx, ly) = (dx * c - dy * s, dx * s + dy * c);
                    m.w.set(local, (lx.abs() * 2.0).max(0.005));
                    m.h.set(local, (ly.abs() * 2.0).max(0.005));
                }
            }
            return true;
        }
    }
    if resp.drag_stopped() && drag.is_some() {
        *drag = None;
        return true;
    }
    if resp.secondary_clicked() && m.kind == MaskKind::Pen {
        if let Some(pos) = resp.interact_pointer_pos() {
            let path: Vec<Pos2> = m.path(local).iter().map(|q| map.to_screen(*q)).collect();
            if let Some(i) = path.iter().position(|p| p.distance(pos) < 9.0) {
                m.points.remove(i);
                return true;
            }
        }
    }
    let _ = hover;
    drag.is_some()
}

fn point_in(poly: &[Pos2], p: Pos2) -> bool {
    if poly.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Small helper for the Tools menu: a fresh particle system for a preset index.
pub fn particle_preset(i: usize, user: &[(String, ParticleSystem)]) -> Option<(String, ParticleSystem)> {
    let built = crate::particles::presets();
    if i < built.len() {
        let (n, p) = built[i].clone();
        return Some((n.to_string(), p));
    }
    user.get(i - built.len()).cloned()
}
