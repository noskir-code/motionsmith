//! Properties panel ("designer"): motion/keyframes, effect stack, audio,
//! title designer, generator settings and transition settings.

use super::widgets::{self, RowResult, anim_row, color_row, section, slider_row};
use super::{App, theme};
use crate::audio_fx::{AudioFx, AudioFxKind};
use crate::effects::{Effect, EffectCategory, EffectKind, EffectMask, MaskShape};
use crate::img::BlendMode;
use crate::keyframe::Easing;
use crate::model::*;
use crate::transitions::TransitionKind;
use eframe::egui::{self, Color32, RichText};

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Tab {
    #[default]
    Video,
    Effects,
    Audio,
    Source,
    Transition,
    Masks,
    Faces,
    Background,
}

#[derive(Default)]
pub struct InspectorState {
    pub tab: Tab,
    font_search: String,
    easing: Easing,
    pub sel_mask: usize,
    pub mask_draw: bool,
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            super::windows::undock_button(ui, &mut app.config.ui.undock_inspector, "properties");
            if ui.small_button("📈").on_hover_text("Keyframe Editor").clicked() {
                app.kf_editor.open = true;
            }
        });
    });
    ui.separator();
    if let Some((cid, is_in)) = app.sel_transition
        && app.project.clip(cid).is_some() {
            transition_panel(app, ui, cid, is_in);
            return;
        }
    let Some(id) = app.selection.first().copied() else {
        if let Some(tid) = app.selected_tracks.first().copied().filter(|t| app.project.track(*t).is_some()) {
            track_panel(app, ui, tid);
        } else {
            project_panel(app, ui);
        }
        return;
    };
    let Some(clip) = app.project.clip(id).cloned() else {
        project_panel(app, ui);
        return;
    };
    let track_kind = app.project.track(clip.track).map(|t| t.kind).unwrap_or(TrackKind::Video);
    let is_audio = track_kind == TrackKind::Audio;
    let is_media = matches!(clip.source, ClipSource::Media(_));
    let has_source_tab = !is_media;

    // header
    ui.horizontal(|ui| {
        let (icon, col) = match (&clip.source, is_audio) {
            (_, true) => ("🎵", theme::CLIP_AUDIO),
            (ClipSource::Media(_), _) => ("🎞", theme::CLIP_VIDEO),
            (ClipSource::Title(_), _) => ("T", theme::CLIP_TITLE),
            (ClipSource::Adjustment, _) => ("fx", theme::CLIP_ADJ),
            _ => ("■", theme::CLIP_GEN),
        };
        ui.label(RichText::new(icon).size(18.0).color(col));
        if let Some(c) = app.project.clip_mut(id) {
            ui.add(egui::TextEdit::singleline(&mut c.name).desired_width(f32::INFINITY));
        }
    });
    if app.selection.len() > 1 {
        ui.label(RichText::new(format!("{} clips selected — editing the first", app.selection.len())).small().color(theme::text_dim()));
    }
    timing(app, ui, id);
    ui.add_space(4.0);

    // tabs
    let mut tabs: Vec<(Tab, &str)> = Vec::new();
    if !is_audio {
        if has_source_tab {
            let name = match clip.source {
                ClipSource::Title(_) => "Title",
                ClipSource::Adjustment => "Layer",
                ClipSource::Particles(_) => "Particles",
                ClipSource::MotionGraphic(_) => "Motion",
                _ => "Generator",
            };
            tabs.push((Tab::Source, name));
        }
        if !matches!(clip.source, ClipSource::Adjustment) {
            tabs.push((Tab::Video, "Motion"));
        }
        tabs.push((Tab::Effects, "Effects"));
        if !matches!(clip.source, ClipSource::Adjustment) {
            tabs.push((Tab::Masks, "Masks"));
        }
        if is_media && app.project.media(clip.media_id().unwrap_or(0)).map(|m| m.has_video).unwrap_or(false) {
            tabs.push((Tab::Faces, "Faces"));
            tabs.push((Tab::Background, "Background"));
        }
    }
    if is_audio || (is_media && clip.link.is_none() && app.project.media(clip.media_id().unwrap_or(0)).map(|m| m.has_audio && !m.has_video).unwrap_or(false)) {
        tabs.push((Tab::Audio, "Audio"));
    }
    if is_audio {
        tabs.retain(|t| t.0 == Tab::Audio);
    }
    if !tabs.iter().any(|t| t.0 == app.insp.tab) {
        app.insp.tab = tabs.first().map(|t| t.0).unwrap_or(Tab::Video);
    }
    ui.horizontal(|ui| {
        for (t, name) in &tabs {
            if widgets::tab(ui, app.insp.tab == *t, name).clicked() {
                app.insp.tab = *t;
            }
        }
    });
    ui.separator();
    let local = (app.playhead - clip.start).clamp(0.0, clip.duration);
    if !clip.contains(app.playhead) {
        ui.label(RichText::new("⚠ Playhead is outside this clip — keyframes are set at the nearest edge.").small().color(theme::ORANGE));
    }
    let mut res = RowResult::default();
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        match app.insp.tab {
            Tab::Video => res.merge(motion_tab(app, ui, id, local)),
            Tab::Effects => res.merge(effects_tab(app, ui, id, local)),
            Tab::Audio => res.merge(audio_tab(app, ui, id, local)),
            Tab::Source => source_tab(app, ui, id),
            Tab::Masks => {
                let st = &mut app.insp;
                if let Some(c) = app.project.clip_mut(id) {
                    res.merge(super::designers::mask_panel(ui, &mut c.masks, &mut st.sel_mask, &mut st.mask_draw, local));
                }
            }
            Tab::Faces => super::faces::tab(app, ui, id),
            Tab::Background => super::cutout::tab(app, ui, id),
            Tab::Transition => {}
        }
    });
    if let Some(j) = res.jump {
        app.stop();
        app.seek(clip.start + j);
    }
}

fn timing(app: &mut App, ui: &mut egui::Ui, id: Id) {
    let fps = app.fps();
    let Some(c) = app.project.clip(id).cloned() else { return };
    egui::Grid::new("timing").num_columns(4).spacing([8.0, 4.0]).show(ui, |ui| {
        ui.label(RichText::new("Start").color(theme::text_dim()));
        ui.label(RichText::new(timecode(c.start, fps)).monospace());
        ui.label(RichText::new("Duration").color(theme::text_dim()));
        let mut dur = c.duration;
        let max_dur = c
            .media_id()
            .and_then(|m| app.project.media(m))
            .filter(|m| m.kind != MediaKind::Image)
            .map(|m| (m.duration - c.source_in) / c.speed)
            .unwrap_or(36000.0);
        if ui
            .add(egui::DragValue::new(&mut dur).range(1.0 / fps..=max_dur).speed(0.02).suffix(" s").max_decimals(2))
            .on_hover_text(timecode(c.duration, fps))
            .changed()
        {
            let next = app
                .project
                .clips
                .iter()
                .filter(|x| x.track == c.track && x.id != c.id && x.start >= c.end() - TIME_EPS)
                .map(|x| x.start)
                .fold(f64::INFINITY, f64::min);
            let dur = dur.min(next - c.start);
            for g in app.project.linked_group(id) {
                if let Some(x) = app.project.clip_mut(g) {
                    x.duration = dur;
                }
            }
        }
        ui.end_row();
        ui.label(RichText::new("Speed").color(theme::text_dim()));
        let mut sp = c.speed * 100.0;
        if ui.add(egui::DragValue::new(&mut sp).range(5.0..=1600.0).speed(1.0).suffix(" %")).changed() {
            let ids = app.project.linked_group(id);
            app.set_speed(&ids, sp / 100.0);
        }
        let mut rev = c.reverse;
        if ui.checkbox(&mut rev, "Reverse").changed() {
            for g in app.project.linked_group(id) {
                if let Some(x) = app.project.clip_mut(g) {
                    x.reverse = rev;
                }
            }
        }
        let mut en = !c.disabled;
        if ui.checkbox(&mut en, "Enabled").changed()
            && let Some(x) = app.project.clip_mut(id) {
                x.disabled = !en;
            }
        ui.end_row();
    });
}

fn motion_tab(app: &mut App, ui: &mut egui::Ui, id: Id, local: f64) -> RowResult {
    let mut res = RowResult::default();
    let (pw, ph) = (app.project.settings.width as f32, app.project.settings.height as f32);
    let is_video_media = app.project.clip(id).and_then(|c| c.media_id()).and_then(|m| app.project.media(m)).map(|m| m.has_video).unwrap_or(false);
    if is_video_media {
        let n = app.project.clip(id).map(|c| c.trackers.len()).unwrap_or(0);
        ui.horizontal(|ui| {
            if ui.button("🎯 Track motion…").on_hover_text("Motion Tracker: follow a point, attach graphics, stabilize").clicked() {
                app.tracker.open = true;
            }
            if n > 0 {
                ui.label(RichText::new(format!("{n} tracker(s)")).small().color(theme::text_dim()));
            }
        });
    }
    // this clip hidden as the track matte of the clip below it
    let owners: Vec<Id> = app.project.clip(id).map(|c| {
        let vids: Vec<Id> = app.project.video_tracks().map(|t| t.id).collect();
        match vids.iter().position(|&t| t == c.track).filter(|&i| i > 0) {
            Some(i) => app.project.clips.iter().filter(|o| o.track == vids[i - 1] && o.matte != MatteMode::None && !o.disabled && o.start < c.end() && c.start < o.end()).map(|o| o.id).collect(),
            None => vec![],
        }
    }).unwrap_or_default();
    if !owners.is_empty() {
        egui::Frame::new().fill(Color32::from_rgb(30, 60, 70)).corner_radius(4.0).inner_margin(6.0).show(ui, |ui| {
            ui.label(RichText::new("◐ This clip is used as the track matte of the clip on the track below, so it isn't shown itself: it only cuts that clip.").color(Color32::WHITE));
            if ui.button("Show both clips normally (remove the matte)").clicked() {
                for o in &owners {
                    if let Some(oc) = app.project.clip_mut(*o) {
                        oc.matte = MatteMode::None;
                    }
                }
            }
        });
    }
    let Some(c) = app.project.clip_mut(id) else { return res };
    section(ui, "Motion", true, |ui| {
        let t = &mut c.transform;
        res.merge(anim_row(ui, "Position X", &mut t.x, local, -pw * 3.0..=pw * 3.0, 1.0, " px"));
        res.merge(anim_row(ui, "Position Y", &mut t.y, local, -ph * 3.0..=ph * 3.0, 1.0, " px"));
        res.merge(anim_row(ui, "Scale", &mut t.scale, local, 0.0..=5000.0, 0.5, " %"));
        res.merge(anim_row(ui, "Scale Width", &mut t.scale_x, local, -1000.0..=1000.0, 0.5, " %"));
        res.merge(anim_row(ui, "Scale Height", &mut t.scale_y, local, -1000.0..=1000.0, 0.5, " %"));
        res.merge(anim_row(ui, "Rotation", &mut t.rotation, local, -3600.0..=3600.0, 0.5, "°"));
        res.merge(anim_row(ui, "Anchor X", &mut t.anchor_x, local, -pw * 2.0..=pw * 2.0, 1.0, " px"));
        res.merge(anim_row(ui, "Anchor Y", &mut t.anchor_y, local, -ph * 2.0..=ph * 2.0, 1.0, " px"));
        res.merge(anim_row(ui, "Opacity", &mut t.opacity, local, 0.0..=100.0, 0.5, " %"));
        ui.horizontal(|ui| {
            if ui.button("Reset").clicked() {
                c.transform = Transform::default();
                res.changed = true;
            }
            if ui.button("Center").clicked() {
                c.transform.x.set(local, 0.0);
                c.transform.y.set(local, 0.0);
            }
            if ui.button("Fill frame").clicked() {
                c.fit = FitMode::Fill;
            }
        });
    });
    section(ui, "Motion Path", c.transform.path.is_some(), |ui| {
        if super::paths::motion_path_editor(ui, &mut c.transform.path, "clip-path", "clip") {
            res.changed = true;
        }
        if c.transform.path.is_some() {
            ui.horizontal(|ui| {
                ui.add_space(22.0);
                ui.label(RichText::new("Position X / Y offset the clip from the path (0, 0 = right on it). The path is shown in the Monitor while the clip is selected.").small().color(theme::text_dim()));
            });
        }
    });
    section(ui, "Keyframe Interpolation", false, |ui| {
        ui.label(RichText::new("Applies to every keyframe at the playhead.").small().color(theme::text_dim()));
        ui.horizontal(|ui| {
            widgets::easing_combo(ui, "ease", &mut app.insp.easing);
            if ui.button("Apply").clicked() {
                for (_, a) in c.transform.anims_mut() {
                    a.set_easing_at(local, app.insp.easing);
                }
                for e in &mut c.effects {
                    for a in &mut e.params {
                        a.set_easing_at(local, app.insp.easing);
                    }
                }
                c.audio.volume.set_easing_at(local, app.insp.easing);
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Presets:");
            let d = c.duration;
            if ui.button("Zoom in").on_hover_text("Ken Burns 100% › 120%").clicked() {
                c.transform.scale.keys.clear();
                c.transform.scale.toggle_stopwatch(0.0);
                c.transform.scale.set_key(0.0, 100.0);
                c.transform.scale.set_key(d, 120.0);
            }
            if ui.button("Zoom out").clicked() {
                c.transform.scale.keys.clear();
                c.transform.scale.toggle_stopwatch(0.0);
                c.transform.scale.set_key(0.0, 120.0);
                c.transform.scale.set_key(d, 100.0);
            }
            if ui.button("Pan →").clicked() {
                c.transform.scale.set(0.0, c.transform.scale.eval(0.0).max(115.0));
                c.transform.x.keys.clear();
                c.transform.x.toggle_stopwatch(0.0);
                c.transform.x.set_key(0.0, -pw * 0.06);
                c.transform.x.set_key(d, pw * 0.06);
            }
            if ui.button("Fade in/out").clicked() {
                let f = (d / 4.0).min(1.0);
                c.transform.opacity.keys.clear();
                c.transform.opacity.toggle_stopwatch(0.0);
                c.transform.opacity.set_key(0.0, 0.0);
                c.transform.opacity.set_key(f, 100.0);
                c.transform.opacity.set_key(d - f, 100.0);
                c.transform.opacity.set_key(d, 0.0);
            }
            if ui.button("Spin").clicked() {
                c.transform.rotation.keys.clear();
                c.transform.rotation.toggle_stopwatch(0.0);
                c.transform.rotation.set_key(0.0, 0.0);
                c.transform.rotation.set_key(d, 360.0);
            }
            if ui.button("Picture in Picture").clicked() {
                c.transform.scale.keys.clear();
                c.transform.scale.value = 35.0;
                c.transform.x = crate::keyframe::Anim::new(pw * 0.29);
                c.transform.y = crate::keyframe::Anim::new(-ph * 0.27);
            }
        });
    });
    section(ui, "Compositing", true, |ui| {
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            ui.add_sized([96.0, 18.0], egui::Label::new("Blend mode"));
            egui::ComboBox::from_id_salt("blend").selected_text(c.blend.label()).show_ui(ui, |ui| {
                for b in BlendMode::ALL {
                    ui.selectable_value(&mut c.blend, b, b.label());
                }
            });
        });
        if matches!(c.source, ClipSource::Media(_)) {
            ui.horizontal(|ui| {
                ui.add_space(22.0);
                ui.add_sized([96.0, 18.0], egui::Label::new("Fit to frame"));
                egui::ComboBox::from_id_salt("fit").selected_text(c.fit.label()).show_ui(ui, |ui| {
                    for f in FitMode::ALL {
                        ui.selectable_value(&mut c.fit, f, f.label());
                    }
                });
            });
        }
    });
    if matches!(c.source, ClipSource::Media(_)) {
        let open = c.denoise.is_some() || c.frame_interp != crate::flow::FrameInterp::Nearest;
        section(ui, "Retiming & Noise Reduction", open, |ui| {
            ui.horizontal(|ui| {
                ui.add_space(22.0);
                ui.add_sized([96.0, 18.0], egui::Label::new("In-between frames"));
                egui::ComboBox::from_id_salt("finterp").selected_text(c.frame_interp.label()).width(210.0).show_ui(ui, |ui| {
                    for f in crate::flow::FrameInterp::ALL {
                        ui.selectable_value(&mut c.frame_interp, f, f.label());
                    }
                });
            });
            if c.frame_interp == crate::flow::FrameInterp::OpticalFlow {
                ui.label(RichText::new("Optical flow builds new frames from motion vectors — smooth slow motion at any speed (set the speed below 100 %). Slower to render.").small().color(theme::text_dim()));
            }
            let mut dn = c.denoise.is_some();
            ui.horizontal(|ui| {
                ui.add_space(22.0);
                if ui.checkbox(&mut dn, "Video noise reduction").on_hover_text("Temporal + spatial denoiser for low-light and high-ISO footage").changed() {
                    c.denoise = if dn { Some(crate::flow::Denoise::default()) } else { None };
                }
            });
            if let Some(d) = c.denoise.as_mut() {
                slider_row(ui, "Temporal", &mut d.temporal, 0.0..=100.0, " %");
                slider_row(ui, "Spatial", &mut d.spatial, 0.0..=100.0, " %");
                slider_row(ui, "Keep detail", &mut d.detail, 0.0..=100.0, " %");
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    ui.add_sized([96.0, 18.0], egui::Label::new("Frames each side"));
                    ui.add(egui::Slider::new(&mut d.radius, 1..=2));
                });
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    ui.checkbox(&mut d.motion_comp, "Motion compensation").on_hover_text("Aligns neighbouring frames with optical flow first: no ghosting on moving subjects");
                });
            }
        });
    }
    section(ui, "Track Matte & Motion Blur", false, |ui| {
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            ui.add_sized([96.0, 18.0], egui::Label::new("Track matte"));
            egui::ComboBox::from_id_salt("matte").selected_text(c.matte.label()).width(190.0).show_ui(ui, |ui| {
                for m in MatteMode::ALL {
                    ui.selectable_value(&mut c.matte, m, m.label());
                }
            });
        });
        if c.matte != MatteMode::None {
            ui.label(RichText::new("The clip on the track directly above is used as the matte and is hidden.").small().color(theme::text_dim()));
        }
        let mut mb = c.motion_blur.is_some();
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            if ui.checkbox(&mut mb, "Motion blur").on_hover_text("Renders several sub-frames per frame (slower)").changed() {
                c.motion_blur = if mb { Some(MotionBlur::default()) } else { None };
            }
        });
        if let Some(m) = c.motion_blur.as_mut() {
            ui.horizontal(|ui| {
                ui.add_space(22.0);
                ui.add_sized([96.0, 18.0], egui::Label::new("Samples"));
                ui.add(egui::Slider::new(&mut m.samples, 2..=16));
            });
            slider_row(ui, "Shutter angle", &mut m.shutter, 1.0..=720.0, "°");
        }
    });
    section(ui, "Crop", false, |ui| {
        slider_row(ui, "Left", &mut c.crop.left, 0.0..=100.0, " %");
        slider_row(ui, "Right", &mut c.crop.right, 0.0..=100.0, " %");
        slider_row(ui, "Top", &mut c.crop.top, 0.0..=100.0, " %");
        slider_row(ui, "Bottom", &mut c.crop.bottom, 0.0..=100.0, " %");
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            ui.checkbox(&mut c.crop.recenter, "Recenter after cropping").on_hover_text("Moves what's left after cropping to where the picture's centre was (and rotates / scales around it)");
            if ui.add_enabled(!c.crop.is_none(), egui::Button::new("Reset crop").small()).clicked() {
                c.crop = Crop { recenter: c.crop.recenter, ..Default::default() };
            }
        });
    });
    res
}

fn effects_tab(app: &mut App, ui: &mut egui::Ui, id: Id, local: f64) -> RowResult {
    let mut res = RowResult::default();
    let mut add: Option<EffectKind> = None;
    ui.horizontal(|ui| {
        ui.menu_button(RichText::new("➕ Add Effect").strong(), |ui| {
            for cat in EffectCategory::ALL {
                ui.menu_button(cat.label(), |ui| {
                    for k in EffectKind::ALL.iter().filter(|k| k.category() == cat) {
                        if ui.button(k.label()).on_hover_text(k.description()).clicked() {
                            add = Some(*k);
                            ui.close();
                        }
                    }
                });
            }
        });
        if ui.button("Browse effects…").clicked() {
            app.room = super::Room::Effects;
        }
        if ui.button("✏ Effects Creator").on_hover_text("Edit this clip's effect chain as a reusable preset").clicked() {
            if let Some(c) = app.project.clip(id) {
                if !c.effects.is_empty() {
                    app.fxcreator.chain = c.effects.clone();
                    app.fxcreator.editing = None;
                }
            }
            app.fxcreator.open = true;
        }
    });
    if let Some(k) = add {
        app.apply_effect(k, Some(id));
    }
    let Some(c) = app.project.clip_mut(id) else { return res };
    if c.effects.is_empty() {
        ui.add_space(12.0);
        ui.label(RichText::new("No effects yet. Drag one from the Effects room onto the clip, or use “Add Effect”.").color(theme::text_dim()));
        return res;
    }
    effect_stack(ui, &mut c.effects, local, &mut res);
    if let Some(i) = res.open_graph.take() {
        if let Some(g) = c.effects.get(i).and_then(|e| e.graph.clone()) {
            app.fxcreator.open_graph(g, Some((id, i)));
        }
    }
    res
}

pub(super) fn add_effect_menu(ui: &mut egui::Ui) -> Option<EffectKind> {
    let mut add = None;
    ui.menu_button(RichText::new("➕ Add Effect").strong(), |ui| {
        for cat in EffectCategory::ALL {
            ui.menu_button(cat.label(), |ui| {
                for k in EffectKind::ALL.iter().filter(|k| k.category() == cat) {
                    if ui.button(k.label()).on_hover_text(k.description()).clicked() {
                        add = Some(*k);
                        ui.close();
                    }
                }
            });
        }
    });
    add
}

/// Effect cards with parameters, mix and mask. Used for clips and tracks.
pub(super) fn effect_stack(ui: &mut egui::Ui, effects: &mut Vec<Effect>, local: f64, res: &mut RowResult) {
    let mut remove = None;
    let mut swap: Option<(usize, usize)> = None;
    let n = effects.len();
    for (i, e) in effects.iter_mut().enumerate() {
        egui::Frame::new().fill(theme::bg2()).corner_radius(6).inner_margin(egui::Margin::same(6)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut e.enabled, "");
                let title = RichText::new(e.title()).strong().color(if e.enabled { Color32::WHITE } else { theme::text_dim() });
                ui.label(title).on_hover_text(e.kind.description());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("✖").on_hover_text("Remove").clicked() {
                        remove = Some(i);
                    }
                    if i + 1 < n && ui.small_button("⬇").on_hover_text("Move down").clicked() {
                        swap = Some((i, i + 1));
                    }
                    if i > 0 && ui.small_button("⬆").on_hover_text("Move up").clicked() {
                        swap = Some((i, i - 1));
                    }
                    if ui.small_button("↺").on_hover_text("Reset parameters").clicked() {
                        let enabled = e.enabled;
                        *e = Effect::new(e.kind);
                        e.enabled = enabled;
                    }
                });
            });
            let defs = e.kind.params();
            match e.kind {
                EffectKind::NodeGraph => {
                    let n = e.graph.as_ref().map(|g| g.nodes.len()).unwrap_or(0);
                    ui.horizontal(|ui| {
                        ui.add_space(22.0);
                        ui.label(RichText::new(format!("{n} nodes")).color(theme::text_dim()));
                        if ui.button("🔀 Edit node graph…").clicked() {
                            res.open_graph = Some(i);
                        }
                    });
                }
                EffectKind::ColorWheels => res.merge(super::designers::color_wheels(ui, e, local)),
                EffectKind::OfxPlugin => res.merge(super::plugins::ofx_params(ui, e, local, i)),
                EffectKind::Lut => {
                    super::designers::lut_picker(ui, e);
                    res.merge(anim_row(ui, defs[0].name, &mut e.params[0], local, defs[0].min..=defs[0].max, 0.5, " %"));
                }
                _ => {
                    for (pi, d) in defs.iter().enumerate() {
                        if let Some(ch) = e.kind.choices(pi) {
                            res.merge(super::widgets::choice_row(ui, d.name, &mut e.params[pi], local, ch, ("fxch", i, pi)));
                            continue;
                        }
                        let speed = ((d.max - d.min) / 300.0).max(0.01);
                        res.merge(anim_row(ui, d.name, &mut e.params[pi], local, d.min..=d.max, speed, ""));
                    }
                }
            }
            if let Some((label, _)) = e.kind.color_param() {
                color_row(ui, label, &mut e.color);
                if e.kind == EffectKind::ChromaKey {
                    ui.horizontal(|ui| {
                        ui.add_space(22.0);
                        if ui.small_button("Green").clicked() {
                            e.color = [0.0, 1.0, 0.0, 1.0];
                        }
                        if ui.small_button("Blue").clicked() {
                            e.color = [0.0, 0.2, 1.0, 1.0];
                        }
                    });
                }
            }
            if let Some((label, _)) = e.kind.color_param2() {
                color_row(ui, label, &mut e.color2);
            }
            ui.add_space(2.0);
            slider_row(ui, "Effect mix", &mut e.mix, 0.0..=100.0, " %");
            egui::CollapsingHeader::new(RichText::new(if e.mask.is_some() { "Mask (on)" } else { "Mask" }).small())
                .id_salt(("mask", i))
                .default_open(e.mask.is_some())
                .show(ui, |ui| {
                    let mut on = e.mask.is_some();
                    if ui.checkbox(&mut on, "Limit the effect to a region").changed() {
                        e.mask = if on { Some(EffectMask::default()) } else { None };
                    }
                    if let Some(m) = e.mask.as_mut() {
                        ui.horizontal(|ui| {
                            ui.add_space(22.0);
                            ui.selectable_value(&mut m.shape, MaskShape::Ellipse, "○ Ellipse");
                            ui.selectable_value(&mut m.shape, MaskShape::Rectangle, "⬛ Rectangle");
                            ui.checkbox(&mut m.invert, "Invert");
                        });
                        res.merge(anim_row(ui, "Center X", &mut m.x, local, -0.5..=1.5, 0.002, ""));
                        res.merge(anim_row(ui, "Center Y", &mut m.y, local, -0.5..=1.5, 0.002, ""));
                        res.merge(anim_row(ui, "Width", &mut m.w, local, 0.0..=2.0, 0.002, ""));
                        res.merge(anim_row(ui, "Height", &mut m.h, local, 0.0..=2.0, 0.002, ""));
                        slider_row(ui, "Feather", &mut m.feather, 0.0..=400.0, " px");
                        ui.label(RichText::new("The mask outline is shown in the preview while this clip is selected.").small().color(theme::text_dim()));
                    }
                });
        });
        ui.add_space(4.0);
    }
    if let Some(i) = remove {
        effects.remove(i);
    }
    if let Some((a, b)) = swap {
        effects.swap(a, b);
    }
}

fn audio_presets() -> Vec<(&'static str, Vec<AudioFx>)> {
    let mk = |k: AudioFxKind, vals: &[f32]| {
        let mut f = AudioFx::new(k);
        for (i, v) in vals.iter().enumerate() {
            if i < f.params.len() {
                f.params[i] = *v;
            }
        }
        f
    };
    vec![
        (
            "🎤 Podcast voice",
            vec![mk(AudioFxKind::HighPass, &[90.0]), mk(AudioFxKind::VoiceEnhance, &[70.0]), mk(AudioFxKind::Compressor, &[-20.0, 3.5, 8.0, 160.0, 5.0]), mk(AudioFxKind::Limiter, &[-1.0, 80.0])],
        ),
        ("🩹 Dialogue repair (full)", vec![mk(AudioFxKind::HighPass, &[80.0]), mk(AudioFxKind::DeHum, &[]), mk(AudioFxKind::DeClick, &[]), mk(AudioFxKind::DeNoise, &[]), mk(AudioFxKind::DeReverb, &[40.0]), mk(AudioFxKind::DeEss, &[])]),
        ("🎙 Voice isolate (noisy location)", vec![mk(AudioFxKind::HighPass, &[100.0]), mk(AudioFxKind::DeNoise, &[24.0, 9.0, 60.0]), mk(AudioFxKind::VoiceEnhance, &[50.0])]),
        ("🔌 Remove hum + hiss", vec![mk(AudioFxKind::DeHum, &[]), mk(AudioFxKind::DeNoise, &[])]),
        ("📢 Fix clipped recording", vec![mk(AudioFxKind::DeClip, &[]), mk(AudioFxKind::Limiter, &[-1.0, 80.0])]),
        ("✨ Clean background noise", vec![mk(AudioFxKind::HighPass, &[120.0]), mk(AudioFxKind::NoiseGate, &[-48.0, 150.0])]),
        ("🎵 Music bed (under voice)", vec![mk(AudioFxKind::Equalizer, &[0.0, -4.0, 2500.0, -2.0]), mk(AudioFxKind::Gain, &[-8.0])]),
        ("🎼 Big hall", vec![mk(AudioFxKind::Reverb, &[90.0, 30.0, 45.0])]),
        ("📞 Phone call", vec![mk(AudioFxKind::Telephone, &[100.0])]),
        ("📻 Old radio", vec![mk(AudioFxKind::Telephone, &[80.0]), mk(AudioFxKind::Distortion, &[30.0, 40.0]), mk(AudioFxKind::Mono, &[])]),
        ("🔊 Loud & punchy", vec![mk(AudioFxKind::BassBoost, &[5.0, 100.0]), mk(AudioFxKind::Compressor, &[-24.0, 6.0, 5.0, 100.0, 8.0]), mk(AudioFxKind::Limiter, &[-0.5, 50.0])]),
    ]
}

/// Audio-effect chain editor. Returns true if something changed.
fn audio_fx_stack(ui: &mut egui::Ui, fxs: &mut Vec<AudioFx>, salt: &str) {
    ui.horizontal(|ui| {
        ui.menu_button(RichText::new("➕ Add Audio Effect").strong(), |ui| {
            for k in AudioFxKind::ALL.iter().copied().filter(|k| !k.is_repair()) {
                if ui.button(k.label()).on_hover_text(k.description()).clicked() {
                    fxs.push(AudioFx::new(k));
                    ui.close();
                }
            }
        });
        ui.menu_button(RichText::new("🩹 Repair").strong(), |ui| {
            ui.label(RichText::new("Dialogue repair").small().color(theme::text_dim()));
            for k in AudioFxKind::ALL.iter().copied().filter(|k| k.is_repair()) {
                if ui.button(k.label()).on_hover_text(k.description()).clicked() {
                    fxs.push(AudioFx::new(k));
                    ui.close();
                }
            }
        });
        ui.menu_button("Presets", |ui| {
            for (name, chain) in audio_presets() {
                if ui.button(name).on_hover_text("Replaces the current chain").clicked() {
                    *fxs = chain;
                    ui.close();
                }
            }
        });
        if !fxs.is_empty() && ui.small_button("Clear").clicked() {
            fxs.clear();
        }
    });
    if fxs.is_empty() {
        ui.label(RichText::new("No audio effects.").color(theme::text_dim()));
        return;
    }
    let n = fxs.len();
    let mut remove = None;
    let mut swap = None;
    for (i, f) in fxs.iter_mut().enumerate() {
        egui::Frame::new().fill(theme::bg2()).corner_radius(6).inner_margin(egui::Margin::same(6)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut f.enabled, "");
                ui.label(RichText::new(f.kind.label()).strong().color(if f.enabled { Color32::WHITE } else { theme::text_dim() })).on_hover_text(f.kind.description());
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
                    if ui.small_button("↺").on_hover_text("Reset").clicked() {
                        let en = f.enabled;
                        *f = AudioFx::new(f.kind);
                        f.enabled = en;
                    }
                });
            });
            for (pi, d) in f.kind.params().iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    ui.add_sized([96.0, 18.0], egui::Label::new(d.name).truncate());
                    let log = d.unit == " Hz";
                    ui.push_id((salt, i, pi), |ui| {
                        ui.add(egui::Slider::new(&mut f.params[pi], d.min..=d.max).logarithmic(log).suffix(d.unit));
                    });
                });
            }
        });
        ui.add_space(4.0);
    }
    if let Some(i) = remove {
        fxs.remove(i);
    }
    if let Some((a, b)) = swap {
        fxs.swap(a, b);
    }
}

fn track_panel(app: &mut App, ui: &mut egui::Ui, tid: Id) {
    let t_now = app.playhead;
    let n_clips = app.project.clips.iter().filter(|c| c.track == tid).count();
    let same_kind = app.project.track(tid).map(|t| app.project.tracks.iter().filter(|x| x.kind == t.kind).count()).unwrap_or(0);
    let mut delete = false;
    let mut select_at = false;
    let at_ph = app.project.clips.iter().find(|c| c.track == tid && c.contains(t_now)).map(|c| c.id);
    let Some(t) = app.project.track_mut(tid) else { return };
    let is_video = t.kind == TrackKind::Video;
    ui.horizontal(|ui| {
        ui.label(RichText::new(if is_video { "🎞" } else { "🎵" }).size(18.0));
        ui.add(egui::TextEdit::singleline(&mut t.name).desired_width(f32::INFINITY));
    });
    ui.label(RichText::new(format!("{} track • {} clip(s)", if is_video { "Video" } else { "Audio" }, n_clips)).color(theme::text_dim()));
    ui.horizontal(|ui| {
        ui.checkbox(&mut t.muted, if is_video { "Hidden" } else { "Muted" });
        ui.checkbox(&mut t.locked, "Locked");
        if !is_video {
            ui.checkbox(&mut t.solo, "Solo");
        }
    });
    ui.horizontal(|ui| {
        ui.label("Label");
        for (i, col) in theme::LABELS.iter().enumerate() {
            let (r, resp) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::click());
            if i == 0 {
                ui.painter().rect_stroke(r, 3.0, egui::Stroke::new(1.0, theme::text_dim()), egui::StrokeKind::Inside);
            } else {
                ui.painter().rect_filled(r, 3.0, *col);
            }
            if t.color as usize == i {
                ui.painter().rect_stroke(r.expand(1.5), 3.0, egui::Stroke::new(1.5, Color32::WHITE), egui::StrokeKind::Outside);
            }
            if resp.clicked() {
                t.color = i as u8;
            }
        }
    });
    slider_row(ui, "Track height", &mut t.height, 30.0..=200.0, " px");
    ui.separator();
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        if is_video {
            section(ui, "Track Compositing", true, |ui| {
                slider_row(ui, "Opacity", &mut t.opacity, 0.0..=100.0, " %");
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    ui.add_sized([96.0, 18.0], egui::Label::new("Blend mode"));
                    egui::ComboBox::from_id_salt("tblend").selected_text(t.blend.label()).show_ui(ui, |ui| {
                        for b in BlendMode::ALL {
                            ui.selectable_value(&mut t.blend, b, b.label());
                        }
                    });
                });
            });
            section(ui, "Track Effects (FX)", true, |ui| {
                ui.label(RichText::new("Applied to everything on this track. Keyframes use timeline time.").small().color(theme::text_dim()));
                if let Some(k) = add_effect_menu(ui) {
                    t.effects.push(Effect::new(k));
                }
                let mut res = RowResult::default();
                effect_stack(ui, &mut t.effects, t_now, &mut res);
            });
        } else {
            section(ui, "Track Audio", true, |ui| {
                slider_row(ui, "Volume", &mut t.volume_db, -60.0..=12.0, " dB");
                slider_row(ui, "Pan", &mut t.pan, -100.0..=100.0, "");
            });
            section(ui, "Track Audio Effects (FX)", true, |ui| {
                ui.label(RichText::new("Processed after the clips are mixed together on this track.").small().color(theme::text_dim()));
                audio_fx_stack(ui, &mut t.audio_fx, "trackfx");
            });
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.add_enabled(at_ph.is_some(), egui::Button::new("Select clip at playhead")).clicked() {
                select_at = true;
            }
            if ui.add_enabled(same_kind > 1, egui::Button::new("🗑 Delete track")).clicked() {
                delete = true;
            }
        });
    });
    if delete {
        app.project.remove_track(tid);
        app.selected_tracks.clear();
    } else if let (true, Some(cid)) = (select_at, at_ph) {
        app.select_clip(cid, false, true);
    }
}

fn audio_tab(app: &mut App, ui: &mut egui::Ui, id: Id, local: f64) -> RowResult {
    let mut res = RowResult::default();
    let Some(c) = app.project.clip_mut(id) else { return res };
    section(ui, "Volume & Pan", true, |ui| {
        res.merge(anim_row(ui, "Volume", &mut c.audio.volume, local, -60.0..=18.0, 0.1, " dB"));
        res.merge(anim_row(ui, "Pan", &mut c.audio.pan, local, -100.0..=100.0, 0.5, ""));
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            ui.checkbox(&mut c.audio.muted, "Mute clip");
            if ui.button("Normalize to 0 dB").clicked() {
                c.audio.volume = crate::keyframe::Anim::new(0.0);
            }
        });
    });
    section(ui, "Pitch", c.audio.pitch != 0.0 || (c.speed - 1.0).abs() > 1e-4, |ui| {
        let mut semis = c.audio.pitch.trunc();
        let mut cents = ((c.audio.pitch - semis) * 100.0).round();
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            ui.add_sized([96.0, 18.0], egui::Label::new("Semitones"));
            changed |= ui.add(egui::Slider::new(&mut semis, -24.0..=24.0).step_by(1.0).suffix(" st")).on_hover_text("12 semitones = one octave; the speed doesn't change").changed();
        });
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            ui.add_sized([96.0, 18.0], egui::Label::new("Fine tune"));
            changed |= ui.add(egui::Slider::new(&mut cents, -100.0..=100.0).step_by(1.0).suffix(" cents")).changed();
        });
        if changed {
            c.audio.pitch = semis + cents / 100.0;
        }
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            ui.checkbox(&mut c.audio.keep_pitch, "Keep pitch when the speed changes").on_hover_text("Off: faster clips sound higher and slower ones deeper, like a tape");
            if c.audio.pitch != 0.0 && ui.small_button("Reset").clicked() {
                c.audio.pitch = 0.0;
            }
        });
        if (c.speed - 1.0).abs() > 1e-4 {
            let note = if c.audio.keep_pitch { format!("Speed {:.0} %: pitch corrected", c.speed * 100.0) } else { format!("Speed {:.0} %: pitch follows the speed ({:+.1} st)", c.speed * 100.0, 12.0 * (c.speed as f32).log2()) };
            ui.label(RichText::new(note).small().color(theme::text_dim()));
        }
    });
    section(ui, "Fades", true, |ui| {
        let max = c.duration / 2.0;
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            ui.add_sized([96.0, 18.0], egui::Label::new("Fade in"));
            ui.add(egui::DragValue::new(&mut c.audio.fade_in).range(0.0..=max).speed(0.02).suffix(" s"));
        });
        ui.horizontal(|ui| {
            ui.add_space(22.0);
            ui.add_sized([96.0, 18.0], egui::Label::new("Fade out"));
            ui.add(egui::DragValue::new(&mut c.audio.fade_out).range(0.0..=max).speed(0.02).suffix(" s"));
        });
    });
    section(ui, "Audio Effects", true, |ui| {
        audio_fx_stack(ui, &mut c.audio_fx, "clipfx");
    });
    let mut duck = false;
    section(ui, "Ducking helper", false, |ui| {
        ui.label(RichText::new("Lower this clip by 12 dB wherever another audio track has sound — keyframes are created for you.").small().color(theme::text_dim()));
        duck = ui.button("Auto-duck under other clips").clicked();
    });
    if duck {
        let me = c.clone();
        let others: Vec<(f64, f64)> = app
            .project
            .clips
            .iter()
            .filter(|o| o.id != me.id && o.track != me.track)
            .filter(|o| app.project.track(o.track).map(|t| t.kind == TrackKind::Audio).unwrap_or(false))
            .map(|o| (o.start.max(me.start), o.end().min(me.end())))
            .filter(|(a, b)| b > a)
            .collect();
        if let Some(c) = app.project.clip_mut(id) {
            let base = c.audio.volume.eval(0.0);
            c.audio.volume.keys.clear();
            c.audio.volume.value = base;
            if !others.is_empty() {
                c.audio.volume.toggle_stopwatch(0.0);
                for (a, b) in others {
                    let (la, lb) = (a - c.start, b - c.start);
                    c.audio.volume.set_key((la - 0.3).max(0.0), base);
                    c.audio.volume.set_key(la, base - 12.0);
                    c.audio.volume.set_key(lb, base - 12.0);
                    c.audio.volume.set_key((lb + 0.3).min(c.duration), base);
                }
            }
        }
    }
    res
}

fn source_tab(app: &mut App, ui: &mut egui::Ui, id: Id) {
    let fonts = crate::text::system_fonts();
    let font_search = &mut app.insp.font_search;
    let Some(c) = app.project.clip_mut(id) else { return };
    match &mut c.source {
        ClipSource::Title(t) => {
            section(ui, "Text", true, |ui| {
                ui.add(egui::TextEdit::multiline(&mut t.text).desired_rows(3).desired_width(f32::INFINITY).font(egui::TextStyle::Body));
                ui.horizontal(|ui| {
                    ui.label("Font");
                    let current = t.font.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Default".into());
                    egui::ComboBox::from_id_salt("font").selected_text(current).width(190.0).height(360.0).show_ui(ui, |ui| {
                        ui.add(egui::TextEdit::singleline(font_search).hint_text("Search fonts"));
                        if ui.selectable_label(t.font.is_none(), "Default").clicked() {
                            t.font = None;
                        }
                        let q = font_search.to_lowercase();
                        for f in fonts.iter().filter(|f| q.is_empty() || f.to_string_lossy().to_lowercase().contains(&q)).take(300) {
                            let name = f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                            if ui.selectable_label(t.font.as_ref() == Some(f), name).clicked() {
                                t.font = Some(f.clone());
                            }
                        }
                    });
                });
                ui.horizontal(|ui| {
                    ui.label("Size");
                    ui.add(egui::DragValue::new(&mut t.size).range(4.0..=800.0).speed(0.5));
                    ui.toggle_value(&mut t.bold, RichText::new("B").strong());
                    ui.toggle_value(&mut t.italic, RichText::new("I").italics());
                    for (a, l) in [(TextAlign::Left, "⬅"), (TextAlign::Center, "↔"), (TextAlign::Right, "➡")] {
                        ui.selectable_value(&mut t.align, a, l);
                    }
                });
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    ui.checkbox(&mut t.uppercase, "ALL CAPS");
                });
                slider_row(ui, "Opacity", &mut t.opacity, 0.0..=100.0, " %");
                slider_row(ui, "Line spacing", &mut t.line_spacing, 0.6..=3.0, "×");
                slider_row(ui, "Letter spacing", &mut t.letter_spacing, -10.0..=60.0, " px");
            });
            section(ui, "Fill", true, |ui| {
                color_row(ui, if t.gradient.is_some() { "Color (start)" } else { "Color" }, &mut t.color);
                let mut grad = t.gradient.is_some();
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    if ui.checkbox(&mut grad, "Gradient fill").changed() {
                        t.gradient = if grad { Some([1.0, 0.3, 0.6, 1.0]) } else { None };
                    }
                });
                if let Some(g2) = t.gradient.as_mut() {
                    color_row(ui, "Color (end)", g2);
                    slider_row(ui, "Gradient angle", &mut t.gradient_angle, -180.0..=180.0, "°");
                }
            });
            section(ui, "Position", true, |ui| {
                slider_row(ui, "Horizontal", &mut t.pos_x, 0.0..=1.0, "");
                slider_row(ui, "Vertical", &mut t.pos_y, 0.0..=1.0, "");
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    for (name, x, y) in [("Top", 0.5, 0.15), ("Center", 0.5, 0.5), ("Lower third", 0.25, 0.82), ("Bottom", 0.5, 0.9)] {
                        if ui.small_button(name).clicked() {
                            t.pos_x = x;
                            t.pos_y = y;
                        }
                    }
                });
            });
            section(ui, "Outline, Glow, Shadow & Box", false, |ui| {
                slider_row(ui, "Glow size", &mut t.glow, 0.0..=80.0, " px");
                if t.glow > 0.0 {
                    color_row(ui, "Glow color", &mut t.glow_color);
                }
                slider_row(ui, "Outline width", &mut t.outline_width, 0.0..=40.0, " px");
                color_row(ui, "Outline color", &mut t.outline_color);
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    ui.checkbox(&mut t.shadow, "Drop shadow");
                });
                if t.shadow {
                    color_row(ui, "Shadow color", &mut t.shadow_color);
                    slider_row(ui, "Distance", &mut t.shadow_offset, 0.0..=60.0, " px");
                    slider_row(ui, "Blur", &mut t.shadow_blur, 0.0..=60.0, " px");
                }
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    ui.add_sized([96.0, 18.0], egui::Label::new("Box shape"));
                    egui::ComboBox::from_id_salt("tbox").selected_text(t.box_shape.label()).height(420.0).show_ui(ui, |ui| {
                        for s in crate::model::BoxShape::ALL {
                            if ui.selectable_value(&mut t.box_shape, s, s.label()).clicked() {
                                if t.box_color[3] <= 0.0 && s != crate::model::BoxShape::Custom {
                                    t.box_color = [0.08, 0.35, 0.8, 0.9];
                                }
                                if s == crate::model::BoxShape::Custom && t.box_image.is_none() {
                                    pick_box_image(t);
                                }
                            }
                        }
                    });
                });
                if t.box_shape == crate::model::BoxShape::Custom {
                    ui.horizontal(|ui| {
                        ui.add_space(22.0);
                        ui.add_sized([96.0, 18.0], egui::Label::new("Picture"));
                        let name = t.box_image.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "none".into());
                        if ui.button(format!("📂 {name}")).on_hover_text("PNG, JPG, WebP or SVG (a banner, a brush stroke, a sticker…)").clicked() {
                            pick_box_image(t);
                        }
                    });
                    slider_row(ui, "Keep ends", &mut t.box_slice, 0.0..=49.0, " %");
                    ui.horizontal(|ui| {
                        ui.add_space(22.0);
                        ui.label(RichText::new("Box color tints the picture; make it transparent to keep the picture's colours.").small().color(theme::text_dim()));
                    });
                }
                color_row(ui, if t.box_shape == crate::model::BoxShape::Custom { "Tint" } else { "Box color" }, &mut t.box_color);
                slider_row(ui, "Box padding", &mut t.box_padding, 0.0..=120.0, " px");
                if !matches!(t.box_shape, crate::model::BoxShape::Pill | crate::model::BoxShape::Ellipse | crate::model::BoxShape::Hexagon | crate::model::BoxShape::Arrow | crate::model::BoxShape::Ribbon | crate::model::BoxShape::Burst | crate::model::BoxShape::Shout) {
                    slider_row(ui, "Box corners", &mut t.box_radius, 0.0..=200.0, " px");
                }
                if t.box_shape != crate::model::BoxShape::Custom {
                    slider_row(ui, "Border", &mut t.box_border, 0.0..=30.0, " px");
                    if t.box_border > 0.0 {
                        color_row(ui, "Border color", &mut t.box_border_color);
                    }
                }
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    ui.checkbox(&mut t.box_full_width, "Full-width bar");
                });
            });
            section(ui, "Animation", true, |ui| {
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    ui.add_sized([96.0, 18.0], egui::Label::new("In"));
                    egui::ComboBox::from_id_salt("tanim").selected_text(t.animation.label()).height(400.0).show_ui(ui, |ui| {
                        for a in TextAnimation::ALL {
                            ui.selectable_value(&mut t.animation, a, a.label());
                        }
                    });
                });
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    ui.add_sized([96.0, 18.0], egui::Label::new("Out"));
                    let label = t.out_animation.map(|a| a.label()).unwrap_or("Same as In (reversed)");
                    egui::ComboBox::from_id_salt("tanim_out").selected_text(label).height(400.0).show_ui(ui, |ui| {
                        ui.selectable_value(&mut t.out_animation, None, "Same as In (reversed)");
                        for a in TextAnimation::ALL {
                            if a != TextAnimation::Credits {
                                ui.selectable_value(&mut t.out_animation, Some(a), a.label());
                            }
                        }
                    });
                });
                let mut ad = t.anim_duration as f32;
                if slider_row(ui, "In/Out length", &mut ad, 0.05..=5.0, " s") {
                    t.anim_duration = ad as f64;
                }
                ui.horizontal(|ui| {
                    ui.add_sized([96.0, 18.0], egui::Label::new("Speed")).on_hover_text("How the in/out animations speed up and slow down. “Animation's own” keeps each one's built-in curve (a pop overshoots, a drop bounces).");
                    super::widgets::curve_combo_opt(ui, "tanim_ease", &mut t.anim_ease, "Animation's own", 150.0);
                });
            });
        }
        ClipSource::Color(col) => {
            section(ui, "Color Matte", true, |ui| {
                color_row(ui, "Color", col);
            });
        }
        ClipSource::Gradient { a, b, angle, radial } => {
            section(ui, "Gradient", true, |ui| {
                color_row(ui, "Start color", a);
                color_row(ui, "End color", b);
                slider_row(ui, "Angle", angle, -180.0..=180.0, "°");
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    ui.checkbox(radial, "Radial");
                    if ui.small_button("⇄ Swap").clicked() {
                        std::mem::swap(a, b);
                    }
                });
            });
        }
        ClipSource::Shape { kind, w, h, fill, stroke, stroke_width, corner } => {
            section(ui, "Shape", true, |ui| {
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    ui.selectable_value(kind, ShapeKind::Rectangle, "⬛ Rectangle");
                    ui.selectable_value(kind, ShapeKind::Ellipse, "○ Ellipse");
                });
                slider_row(ui, "Width", w, 1.0..=4000.0, " px");
                slider_row(ui, "Height", h, 1.0..=4000.0, " px");
                if *kind == ShapeKind::Rectangle {
                    slider_row(ui, "Corner radius", corner, 0.0..=500.0, " px");
                }
                color_row(ui, "Fill", fill);
                color_row(ui, "Stroke", stroke);
                slider_row(ui, "Stroke width", stroke_width, 0.0..=100.0, " px");
            });
        }
        ClipSource::Adjustment => {
            ui.label("An adjustment layer applies its effects to every track below it while it is active.");
            ui.label(RichText::new("Use the Effects tab to add effects. Opacity is set in Motion › Opacity of the effects mix.").small().color(theme::text_dim()));
            let local = (app.playhead - c.start).clamp(0.0, c.duration);
            let r = anim_row(ui, "Mix (opacity)", &mut c.transform.opacity, local, 0.0..=100.0, 0.5, " %");
            let _ = r;
        }
        ClipSource::Media(_) => {}
        ClipSource::Particles(ps) => {
            let local = (app.playhead - c.start).clamp(0.0, c.duration);
            let r = super::designers::particle_designer(ui, ps, local, &mut app.config.particle_presets);
            if let Some(j) = r.jump {
                app.playhead = c.start + j;
            }
        }
        ClipSource::MotionGraphic(mg) => {
            let local = (app.playhead - c.start).clamp(0.0, c.duration);
            if ui.button("🎬 Open in Motion Designer").clicked() {
                app.mdesigner.mg = mg.clone();
                app.mdesigner.open = true;
            }
            let r = super::motion_designer::motion_editor(ui, mg, local, &mut app.mdesigner.layer, &mut app.config.motion_templates);
            if let Some(j) = r.jump {
                app.playhead = c.start + j;
            }
        }
    }
}

fn transition_panel(app: &mut App, ui: &mut egui::Ui, cid: Id, is_in: bool) {
    let Some(c) = app.project.clip(cid).cloned() else { return };
    let cross = is_in && app.project.adjacent_prev(&c).is_some();
    ui.label(RichText::new(if cross { "Cross transition" } else if is_in { "Transition in (from transparent)" } else { "Transition out (to transparent)" }).strong());
    ui.label(RichText::new(format!("on “{}”", c.name)).color(theme::text_dim()));
    ui.separator();
    let group = app.project.linked_group(cid);
    let Some(mut tr) = (if is_in { c.transition_in.clone() } else { c.transition_out.clone() }) else {
        app.sel_transition = None;
        return;
    };
    let mut changed = false;
    egui::Grid::new("trgrid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
        ui.label("Type");
        egui::ComboBox::from_id_salt("trk").selected_text(tr.kind.label()).height(400.0).show_ui(ui, |ui| {
            for k in TransitionKind::ALL {
                changed |= ui.selectable_value(&mut tr.kind, k, k.label()).changed();
            }
        });
        ui.end_row();
        ui.label("Duration");
        changed |= ui.add(egui::DragValue::new(&mut tr.duration).range(0.04..=c.duration.max(0.05)).speed(0.02).suffix(" s")).changed();
        ui.end_row();
        ui.label("Edge softness");
        changed |= ui.add(egui::Slider::new(&mut tr.softness, 0.0..=1.0)).changed();
        ui.end_row();
        ui.label("Speed").on_hover_text("How the transition speeds up and slows down");
        changed |= super::widgets::curve_combo(ui, "tr-ease", &mut tr.ease, 150.0);
        ui.end_row();
    });
    if changed {
        for g in &group {
            if let Some(x) = app.project.clip_mut(*g) {
                if is_in {
                    x.transition_in = Some(tr.clone());
                } else {
                    x.transition_out = Some(tr.clone());
                }
            }
        }
    }
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if ui.button("🗑 Remove transition").clicked() {
            app.delete_selection(false);
        }
        if ui.button("Apply to all clips").on_hover_text("Use this transition on every cut of this track").clicked() {
            let track = c.track;
            let ids: Vec<Id> = app.project.clips.iter().filter(|x| x.track == track).map(|x| x.id).collect();
            for id in ids {
                let has_prev = app.project.clip(id).and_then(|x| app.project.adjacent_prev(x)).is_some();
                if has_prev {
                    for g in app.project.linked_group(id) {
                        if let Some(x) = app.project.clip_mut(g) {
                            x.transition_in = Some(tr.clone());
                        }
                    }
                }
            }
        }
    });
    if ui.button("Back to clip properties").clicked() {
        app.sel_transition = None;
        app.insp.tab = Tab::Video;
    }
}

fn project_panel(app: &mut App, ui: &mut egui::Ui) {
    ui.label(RichText::new("No clip selected").color(theme::text_dim()));
    ui.add_space(6.0);
    let s = app.project.settings.clone();
    egui::Grid::new("pinfo").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
        ui.label("Project");
        ui.label(RichText::new(&app.project.name).strong());
        ui.end_row();
        ui.label("Resolution");
        ui.label(format!("{} × {}", s.width, s.height));
        ui.end_row();
        ui.label("Frame rate");
        ui.label(format!("{:.3} fps", s.fps()));
        ui.end_row();
        ui.label("Duration");
        ui.label(timecode(app.project.duration(), s.fps()));
        ui.end_row();
        ui.label("Clips");
        ui.label(app.project.clips.len().to_string());
        ui.end_row();
        ui.label("Media");
        ui.label(app.project.media.len().to_string());
        ui.end_row();
    });
    if ui.button("⚙ Project Settings…").clicked() {
        app.dialogs.settings = true;
    }
    ui.add_space(12.0);
    ui.label(RichText::new("Create").strong());
    ui.horizontal_wrapped(|ui| {
        if ui.button("🎬 Motion").on_hover_text("Motion Designer").clicked() {
            app.mdesigner.open = true;
        }
        if ui.button("⚡ Stinger").on_hover_text("Stinger Creator").clicked() {
            app.tcreator.open_stinger();
        }
        if ui.button("🔀 Transition").on_hover_text("Transition Creator").clicked() {
            app.tcreator.open = true;
            app.tcreator.editing = None;
        }
        if ui.button("✏ Effect").on_hover_text("Effects Creator").clicked() {
            app.fxcreator.open = true;
        }
        if ui.button("🌈 LUT").on_hover_text("LUT Creator").clicked() {
            app.lut.open = true;
        }
        if ui.button("💫 Particles").on_hover_text("Particle Creator").clicked() {
            app.pcreator.open = true;
        }
    });
    ui.add_space(16.0);
    ui.label(RichText::new("Getting started").strong());
    for tip in [
        "1. Import media in the Media room (or drop files on the window).",
        "2. Drag clips to the timeline. Video with sound gets a linked audio clip.",
        "3. Drop effects and transitions onto clips; add titles from the Titles room.",
        "4. Select a clip to animate it: click ⏱ to enable keyframes, move the playhead, change values.",
        "5. Drag the frame in the preview to position, the corners to scale, the orange dot to rotate.",
        "6. Press Produce to export.",
    ] {
        ui.label(RichText::new(tip).color(theme::text_dim()));
    }
    ui.add_space(10.0);
    if !app.project.markers.is_empty() {
        section(ui, "Markers", true, |ui| {
            let markers = app.project.markers.clone();
            for m in markers {
                ui.horizontal(|ui| {
                    let col = theme::MARKER_COLORS[m.color as usize % theme::MARKER_COLORS.len()];
                    ui.label(RichText::new("⚑").color(col));
                    if ui.link(timecode(m.time, s.fps())).clicked() {
                        app.seek(m.time);
                    }
                    ui.label(&m.name);
                });
            }
        });
    }
}

/// Choose the picture of a custom title box.
fn pick_box_image(t: &mut crate::model::TitleData) {
    if let Some(p) = rfd::FileDialog::new().add_filter("Pictures", &["png", "jpg", "jpeg", "webp", "svg", "bmp", "tif", "tiff"]).pick_file() {
        t.box_image = Some(p);
        t.box_shape = crate::model::BoxShape::Custom;
    }
}
