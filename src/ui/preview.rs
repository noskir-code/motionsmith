//! Preview monitor with transport controls and on-canvas transform handles.

use super::{App, PreviewQuality, theme};
use crate::model::*;
use crate::render::Renderer;
use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, pos2, vec2};

#[derive(Default)]
pub struct PreviewState {
    display_px: (f32, f32),
    drag: Option<Drag>,
    mask_drag: Option<super::designers::MaskDrag>,
    /// Height the transport bar needed last frame (it wraps on narrow monitors).
    transport_h: f32,
}

#[derive(Clone, Copy)]
enum DragKind {
    Move,
    Scale,
    Rotate,
}

#[derive(Clone, Copy)]
struct Drag {
    kind: DragKind,
    clip: Id,
    start: Pos2,
    x: f32,
    y: f32,
    scale: f32,
    rot: f32,
    center: Pos2,
}

impl PreviewState {
    /// Render resolution for the preview. With proxies on (`proxy`), Auto
    /// quality renders the whole picture (effects, titles, graphics) at the
    /// proxy size too, not only the video decoding.
    pub fn render_size(&self, s: &ProjectSettings, q: PreviewQuality, playing: bool, proxy: Option<crate::proxy::ProxySize>) -> (usize, usize) {
        let (pw, ph) = (s.width as f32, s.height as f32);
        let (dw, dh) = self.display_px;
        let fit = if dw > 1.0 && dh > 1.0 { (dw / pw).min(dh / ph).min(1.0) } else { 0.5 };
        let k = match q {
            PreviewQuality::Full => 1.0,
            PreviewQuality::Half => 0.5,
            PreviewQuality::Quarter => 0.25,
            PreviewQuality::Auto => {
                if playing {
                    fit.min(0.5)
                } else {
                    fit
                }
            }
        };
        let k = match (q, proxy) {
            (PreviewQuality::Auto, Some(size)) => k.min(crate::proxy::dims(s.width, s.height, size).1 as f32 / ph),
            (PreviewQuality::Auto, None) => k,
            _ => k.min(fit.max(0.25)),
        };
        let w = ((pw * k) as usize).max(16) & !1;
        let h = ((ph * k) as usize).max(16) & !1;
        (w, h)
    }
}

fn point_in_poly(p: Pos2, poly: &[Pos2; 4]) -> bool {
    let mut inside = false;
    let mut j = 3;
    for i in 0..4 {
        let (a, b) = (poly[i], poly[j]);
        if ((a.y > p.y) != (b.y > p.y)) && (p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x) {
            inside = !inside;
        }
        j = i;
    }
    inside
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let full = ui.available_rect_before_wrap();
    if app.lib_preview.is_some() {
        super::lib_preview::show(app, ui, full);
        return;
    }
    let transport_h = app.prev.transport_h.max(70.0);
    let view = Rect::from_min_max(full.min + vec2(8.0, 8.0), pos2(full.max.x - 8.0, full.max.y - transport_h));
    // the FPS meter gets a strip of its own above the frame, so it never covers it
    let meter_strip = app.config.ui.show_fps.then(|| Rect::from_min_max(view.min, pos2(view.max.x, view.min.y + FPS_STRIP_H)));
    let frame_area = match meter_strip {
        Some(m) => Rect::from_min_max(pos2(view.min.x, m.max.y + 2.0), view.max),
        None => view,
    };
    let s = app.project.settings.clone();
    let aspect = s.width as f32 / s.height as f32;
    let img_rect = super::library::fit_rect(frame_area, aspect);
    let ppp = ui.ctx().pixels_per_point();
    app.prev.display_px = (img_rect.width() * ppp, img_rect.height() * ppp);

    let painter = ui.painter_at(full);
    painter.rect_filled(view, 0.0, theme::bg0());
    painter.rect_filled(img_rect, 0.0, Color32::BLACK);
    if app.project.clips.is_empty() {
        // empty project: show the watermark instead of a black frame
        let wm = app.watermark(ui.ctx());
        let s = img_rect.width().min(img_rect.height() * wm.aspect_ratio()) * 0.55;
        let r = Rect::from_center_size(img_rect.center(), vec2(s, s / wm.aspect_ratio()));
        painter.image(wm.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    } else if let Some(tex) = app.preview_texture() {
        painter.image(tex, img_rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    }
    if !app.project.subtitles.is_empty() {
        super::subtitles::overlay(app, &painter, img_rect);
    }
    if let Some(strip) = meter_strip {
        fps_strip(&painter, strip, app.meter.live().as_ref(), app.meter.summary.as_deref(), app.render_on_gpu);
    }
    if app.safe_areas {
        for (k, a) in [(0.9, 90u8), (0.8, 140u8)] {
            let r = Rect::from_center_size(img_rect.center(), img_rect.size() * k);
            painter.rect_stroke(r, 0.0, Stroke::new(1.0, Color32::from_white_alpha(a)), StrokeKind::Inside);
        }
        let c = img_rect.center();
        painter.line_segment([c - vec2(10.0, 0.0), c + vec2(10.0, 0.0)], Stroke::new(1.0, Color32::from_white_alpha(120)));
        painter.line_segment([c - vec2(0.0, 10.0), c + vec2(0.0, 10.0)], Stroke::new(1.0, Color32::from_white_alpha(120)));
    }

    // ------------------------------------------------ transform overlay
    let k = img_rect.width() / s.width as f32;
    let to_screen = |p: [f32; 2]| img_rect.min + vec2(p[0] * k, p[1] * k);
    let resp = ui.interact(img_rect, ui.scope_id().with("preview-canvas"), Sense::click_and_drag());
    let t = app.playhead;
    let sel = app.selected_clip().filter(|c| c.contains(t)).cloned();
    // Mask creator: edit the selected clip's masks directly in the viewer.
    let mask_mode = app.insp.tab == super::inspector::Tab::Masks && super::dock::is_visible(app, super::dock::Pane::Properties) && sel.is_some();
    if mask_mode {
        let c = sel.clone().unwrap();
        if let Some((xf, nw, nh)) = Renderer::layer_xform(&app.project, &c, t) {
            let map = super::designers::LayerMap { xf, nw, nh, origin: img_rect.min, k };
            let local = c.local(t);
            // layer bounds
            let corners = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0], [0.0, 0.0]].map(|q| map.to_screen(q));
            painter.add(egui::Shape::dashed_line(&corners, Stroke::new(1.0, Color32::from_white_alpha(90)), 5.0, 4.0));
            let sel_i = app.insp.sel_mask;
            for (i, m) in c.masks.iter().enumerate() {
                super::designers::draw_mask_outline(&painter, &map, m, local, i == sel_i);
            }
            if app.insp.mask_draw {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
                painter.text(img_rect.left_top() + vec2(10.0, 10.0), egui::Align2::LEFT_TOP, "✏ Pen: click to add points, click the orange first point to close", egui::FontId::proportional(13.0), theme::ORANGE);
            }
            if let Some(cm) = app.project.clip_mut(c.id) {
                if let Some(m) = cm.masks.get_mut(sel_i) {
                    super::designers::edit_mask_in_viewer(&resp, &map, m, local, &mut app.insp.mask_draw, &mut app.prev.mask_drag);
                }
            }
        }
    }
    let track_mode = !mask_mode && app.tracker.open && sel.as_ref().map(|c| matches!(c.source, ClipSource::Media(_)) && !c.trackers.is_empty()).unwrap_or(false);
    if track_mode {
        let c = sel.clone().unwrap();
        if let Some((xf, nw, nh)) = Renderer::layer_xform(&app.project, &c, t) {
            let map = super::designers::LayerMap { xf, nw, nh, origin: img_rect.min, k };
            super::tracker::monitor_overlay(app, ui, &resp, &painter, &map, &c, c.local(t));
        }
    }
    let faces_mode = !mask_mode && !track_mode && app.insp.tab == super::inspector::Tab::Faces && sel.as_ref().map(|c| c.face_blur.is_some()).unwrap_or(false);
    if faces_mode {
        let c = sel.clone().unwrap();
        if let Some((xf, nw, nh)) = Renderer::layer_xform(&app.project, &c, t) {
            let map = super::designers::LayerMap { xf, nw, nh, origin: img_rect.min, k };
            super::faces::monitor_overlay(app, &painter, &map, &c, t);
        }
    }
    let cutout_mode = !mask_mode && !track_mode && !faces_mode && app.insp.tab == super::inspector::Tab::Background && sel.as_ref().map(|c| c.contains(t) && matches!(c.source, ClipSource::Media(_))).unwrap_or(false);
    if cutout_mode {
        let c = sel.clone().unwrap();
        if let Some((xf, nw, nh)) = Renderer::layer_xform(&app.project, &c, t) {
            let map = super::designers::LayerMap { xf, nw, nh, origin: img_rect.min, k };
            super::cutout::monitor_overlay(app, ui, &resp, &painter, &map, &c, t);
        }
    }
    let sel_geom = if mask_mode || track_mode || faces_mode || cutout_mode { None } else { sel.as_ref().and_then(|c| {
        if app.project.track(c.track).map(|tr| tr.kind) != Some(TrackKind::Video) {
            return None;
        }
        Renderer::geometry(&app.project, c, t).map(|g| g.corners.map(to_screen))
    }) };
    // the selected particle clip's path
    if sel_geom.is_some()
        && let Some(c) = sel.as_ref()
        && let ClipSource::Particles(ps) = &c.source
        && let Some(spec) = ps.path.as_ref().filter(|p| !p.is_empty())
    {
        let (pw, ph) = (app.project.settings.width as f32, app.project.settings.height as f32);
        let s = spec.sampler(pw, ph);
        let n = 240;
        let pts: Vec<Pos2> = (0..=n).map(|i| to_screen(s.at(i as f32 / n as f32).0)).collect();
        painter.add(egui::Shape::dashed_line(&pts, Stroke::new(1.5, Color32::from_rgb(120, 220, 255)), 6.0, 4.0));
    }
    // the selected clip's motion path (shifted by its position), and where it is on it
    if sel_geom.is_some()
        && let Some(c) = sel.as_ref()
        && let Some(mp) = c.transform.path.as_ref()
    {
        let (pw, ph) = (app.project.settings.width as f32, app.project.settings.height as f32);
        let local = c.local(t).clamp(0.0, c.duration);
        let off = [c.transform.x.eval(local), c.transform.y.eval(local)];
        let s = mp.path.sampler(pw, ph);
        let n = 240;
        let pts: Vec<Pos2> = (0..=n).map(|i| {
            let q = s.at(i as f32 / n as f32).0;
            to_screen([q[0] + off[0], q[1] + off[1]])
        }).collect();
        let col = Color32::from_rgb(255, 200, 60);
        for w in pts.windows(2) {
            if w[0].distance(w[1]) < img_rect.width() * 0.2 {
                painter.line_segment([w[0], w[1]], Stroke::new(1.5, col.gamma_multiply(0.8)));
            }
        }
        let (p, _) = mp.at(local as f32, c.duration as f32, pw, ph);
        painter.circle_stroke(to_screen([p[0] + off[0], p[1] + off[1]]), 6.0, Stroke::new(2.0, col));
    }
    if let Some(poly) = sel_geom {
        let stroke = Stroke::new(1.5, theme::accent());
        for i in 0..4 {
            painter.line_segment([poly[i], poly[(i + 1) % 4]], stroke);
        }
        for p in poly {
            painter.rect_filled(Rect::from_center_size(p, vec2(9.0, 9.0)), 1.0, Color32::WHITE);
            painter.rect_stroke(Rect::from_center_size(p, vec2(9.0, 9.0)), 1.0, stroke, StrokeKind::Middle);
        }
        let top_mid = Pos2::new((poly[0].x + poly[1].x) / 2.0, (poly[0].y + poly[1].y) / 2.0);
        let center = Pos2::new(poly.iter().map(|p| p.x).sum::<f32>() / 4.0, poly.iter().map(|p| p.y).sum::<f32>() / 4.0);
        let dir = (top_mid - center).normalized();
        let rot_handle = top_mid + dir * 24.0;
        painter.line_segment([top_mid, rot_handle], stroke);
        painter.circle_filled(rot_handle, 5.0, theme::ORANGE);
        painter.circle_filled(center, 3.0, theme::accent());

        if let Some(pos) = resp.hover_pos() {
            let near_corner = poly.iter().any(|c| c.distance(pos) < 10.0);
            if rot_handle.distance(pos) < 10.0 {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Alias);
            } else if near_corner {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeNwSe);
            } else if point_in_poly(pos, &poly) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Move);
            }
        }
        if resp.drag_started()
            && let (Some(pos), Some(c)) = (resp.interact_pointer_pos(), &sel) {
                let local = c.local(t);
                let kind = if rot_handle.distance(pos) < 10.0 {
                    Some(DragKind::Rotate)
                } else if poly.iter().any(|q| q.distance(pos) < 10.0) {
                    Some(DragKind::Scale)
                } else if point_in_poly(pos, &poly) {
                    Some(DragKind::Move)
                } else {
                    None
                };
                if let Some(kind) = kind {
                    let tr = &c.transform;
                    app.prev.drag = Some(Drag {
                        kind,
                        clip: c.id,
                        start: pos,
                        x: tr.x.eval(local),
                        y: tr.y.eval(local),
                        scale: tr.scale.eval(local),
                        rot: tr.rotation.eval(local),
                        center,
                    });
                }
            }
    }
    if let (Some(d), Some(pos)) = (app.prev.drag, resp.interact_pointer_pos())
        && resp.dragged() {
            let locked = app.project.clip(d.clip).and_then(|c| app.project.track(c.track)).map(|t| t.locked).unwrap_or(true);
            if let Some(c) = app.project.clip_mut(d.clip).filter(|_| !locked) {
                let local = (t - c.start).clamp(0.0, c.duration);
                match d.kind {
                    DragKind::Move => {
                        let dx = (pos.x - d.start.x) / k;
                        let dy = (pos.y - d.start.y) / k;
                        let shift = ui.input(|i| i.modifiers.shift);
                        let (mut nx, mut ny) = (d.x + dx, d.y + dy);
                        if shift {
                            if dx.abs() > dy.abs() { ny = d.y } else { nx = d.x }
                        }
                        // snap to centre
                        if nx.abs() < 8.0 / k {
                            nx = 0.0;
                        }
                        if ny.abs() < 8.0 / k {
                            ny = 0.0;
                        }
                        c.transform.x.set(local, nx.round());
                        c.transform.y.set(local, ny.round());
                    }
                    DragKind::Scale => {
                        let d0 = d.start.distance(d.center).max(1.0);
                        let d1 = pos.distance(d.center);
                        c.transform.scale.set(local, (d.scale * d1 / d0).clamp(1.0, 2000.0));
                    }
                    DragKind::Rotate => {
                        let a0 = (d.start - d.center).angle();
                        let a1 = (pos - d.center).angle();
                        let mut r = d.rot + (a1 - a0).to_degrees();
                        if ui.input(|i| i.modifiers.shift) {
                            r = (r / 15.0).round() * 15.0;
                        }
                        c.transform.rotation.set(local, r);
                    }
                }
            }
        }
    if resp.drag_stopped() {
        app.prev.drag = None;
    }
    if resp.clicked() && !mask_mode {
        // pick topmost visible clip under the cursor
        if let Some(pos) = resp.interact_pointer_pos() {
            let mut picked = None;
            let tracks: Vec<Id> = app.project.video_tracks().filter(|t| !t.muted).map(|t| t.id).collect();
            'outer: for tid in tracks.iter().rev() {
                for c in app.project.clips.iter().filter(|c| c.track == *tid && c.contains(t)) {
                    if let Some(g) = Renderer::geometry(&app.project, c, t)
                        && point_in_poly(pos, &g.corners.map(to_screen)) {
                            picked = Some(c.id);
                            break 'outer;
                        }
                }
            }
            match picked {
                Some(id) => app.select_clip(id, false, true),
                None => app.selection.clear(),
            }
        }
    }
    if resp.double_clicked() && !mask_mode {
        app.toggle_play();
    }

    // ------------------------------------------------ effect masks of the selected clip
    if let Some(c) = app.selected_clip().filter(|c| c.contains(t)).cloned() {
        let local = c.local(t);
        for e in c.effects.iter().filter(|e| e.enabled) {
            let Some(m) = &e.mask else { continue };
            let center = img_rect.min + vec2(m.x.eval(local) * img_rect.width(), m.y.eval(local) * img_rect.height());
            let half = vec2(m.w.eval(local) * img_rect.width() / 2.0, m.h.eval(local) * img_rect.height() / 2.0);
            let stroke = Stroke::new(1.5, theme::ORANGE);
            match m.shape {
                crate::effects::MaskShape::Ellipse => {
                    painter.add(egui::Shape::ellipse_stroke(center, half, stroke));
                }
                crate::effects::MaskShape::Rectangle => {
                    let r = Rect::from_center_size(center, half * 2.0);
                    let pts = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
                    painter.extend(egui::Shape::dashed_line(&pts, stroke, 6.0, 4.0));
                }
            }
            painter.text(center + vec2(0.0, -half.y - 8.0), egui::Align2::CENTER_BOTTOM, format!("mask: {}", e.kind.label()), egui::FontId::proportional(11.0), theme::ORANGE);
        }
    }

    // ------------------------------------------------ drops from the library onto the monitor
    if let Some(payload) = egui::DragAndDrop::payload::<super::library::Payload>(ui.ctx()) {
        if let Some(hp) = ui.ctx().pointer_hover_pos().filter(|p| img_rect.contains(*p)) {
            use super::library::Payload;
            let released = ui.input(|i| i.pointer.any_released());
            let msg = match &*payload {
                Payload::Effect(k) => format!("Apply {} to the clip under the cursor", k.label()),
                Payload::Transition(k) => format!("Apply {} to the selected clip", k.label()),
                Payload::CustomTransition(_) => "Apply your transition to the selected clip".to_string(),
                Payload::EffectPreset(_) => "Apply your effect chain to the clip under the cursor".to_string(),
                Payload::Look(i) => format!("Apply the look “{}” to the clip under the cursor", crate::effects_pro::looks().get(*i).map(|l| l.0).unwrap_or("?")),
                Payload::Animation(i) => format!("Animate the clip under the cursor: {}", crate::animations::PRESETS.get(*i).map(|p| p.name).unwrap_or("?")),
                Payload::Ofx(i) => format!("Apply the plugin “{}” to the clip under the cursor", crate::ofx::plugins().get(*i).map(|p| p.label.clone()).unwrap_or_default()),
                Payload::Stock(_) => "Drop to download and add at the playhead".to_string(),
                _ => "Drop to add at the playhead (selected track)".to_string(),
            };
            painter.rect_filled(img_rect, 0.0, theme::accent().gamma_multiply(0.18));
            painter.rect_stroke(img_rect, 0.0, Stroke::new(2.0, theme::accent()), StrokeKind::Inside);
            painter.text(img_rect.center(), egui::Align2::CENTER_CENTER, msg, egui::FontId::proportional(16.0), Color32::WHITE);
            if released {
                let under = {
                    let mut picked = None;
                    let tracks: Vec<Id> = app.project.video_tracks().filter(|t| !t.muted).map(|t| t.id).collect();
                    'o: for tid in tracks.iter().rev() {
                        for c in app.project.clips.iter().filter(|c| c.track == *tid && c.contains(t)) {
                            if let Some(g) = Renderer::geometry(&app.project, c, t) {
                                if point_in_poly(hp, &g.corners.map(to_screen)) {
                                    picked = Some(c.id);
                                    break 'o;
                                }
                            }
                        }
                    }
                    picked
                };
                match &*payload {
                    Payload::Effect(k) => app.apply_effect(*k, under.or(app.selection.first().copied())),
                    Payload::Transition(k) => {
                        if let Some(id) = app.selection.first().copied().or(under) {
                            app.apply_transition(*k, id, true);
                        }
                    }
                    Payload::Media(m) => super::timeline::drop_at_playhead(app, super::timeline::DropSrc::Media(*m), hp),
                    Payload::Title(i) => super::timeline::drop_at_playhead(app, super::timeline::DropSrc::Title(*i), hp),
                    Payload::Generator(i) => super::timeline::drop_at_playhead(app, super::timeline::DropSrc::Generator(*i), hp),
                    Payload::Particles(i) => super::timeline::drop_at_playhead(app, super::timeline::DropSrc::Particles(*i), hp),
                    Payload::Motion(i) => super::timeline::drop_at_playhead(app, super::timeline::DropSrc::Motion(*i), hp),
                    Payload::EffectPreset(ei) => {
                        if let Some(id) = under.or(app.selection.first().copied()) {
                            app.apply_effect_preset(*ei, id);
                        }
                    }
                    Payload::Look(i) => {
                        if let Some(id) = under.or(app.selection.first().copied()) {
                            app.apply_look(*i, id);
                        }
                    }
                    Payload::Animation(i) => {
                        if let Some(id) = under.or(app.selection.first().copied()) {
                            app.apply_animation(*i, id);
                        }
                    }
                    Payload::Ofx(i) => {
                        if let Some(id) = under.or(app.selection.first().copied()) {
                            app.apply_ofx(*i, id);
                        }
                    }
                    Payload::CustomTransition(ci) => {
                        if let Some(id) = app.selection.first().copied().or(under) {
                            app.apply_custom_transition(*ci, id, true);
                        }
                    }
                    Payload::Stock(i) => {
                        let ctx = ui.ctx().clone();
                        super::stock::fetch(app, &ctx, *i, None, true);
                    }
                }
            }
        }
    }

    // ------------------------------------------------ quick start (empty project)
    if app.project.clips.is_empty() && egui::DragAndDrop::payload::<super::library::Payload>(ui.ctx()).is_none() {
        let w = 520.0f32.min(img_rect.width() - 16.0);
        let r = Rect::from_center_size(pos2(img_rect.center().x, img_rect.max.y - 44.0), vec2(w, 60.0));
        if r.min.y > img_rect.center().y {
            let mut qs = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::top_down(egui::Align::Center)));
            qs.label(RichText::new("Start your project").color(Color32::from_white_alpha(200)).strong());
            qs.horizontal(|ui| {
                let f1 = app.keymap.hint(super::keymap::Action::CommandPalette);
                if ui.button("📂 Import media").on_hover_text("Or drop files anywhere on the window").clicked() {
                    app.import_dialog();
                }
                if ui.button("✏ Add a title").clicked() {
                    app.room = super::Room::Titles;
                }
                if ui.button("💫 Motion graphics").clicked() {
                    app.room = super::Room::Motion;
                }
                if ui.button(format!("🔍 Find a tool ({f1})")).clicked() {
                    app.palette.toggle(ui.input(|i| i.time));
                }
            });
        }
    }

    // ------------------------------------------------ transport
    let tr_rect = Rect::from_min_max(pos2(full.min.x + 8.0, full.max.y - transport_h + 4.0), pos2(full.max.x - 8.0, full.max.y));
    let mut tui = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(tr_rect.min, pos2(tr_rect.max.x, tr_rect.min.y + 400.0))).layout(egui::Layout::top_down(egui::Align::Min)));
    transport(app, &mut tui);
    let needed = tui.min_rect().height() + 10.0;
    if (needed - app.prev.transport_h).abs() > 1.0 {
        app.prev.transport_h = needed;
        ui.ctx().request_repaint();
    }
}

fn transport(app: &mut App, ui: &mut egui::Ui) {
    let dur = app.project.duration().max(0.01);
    // scrub bar
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 14.0), Sense::click_and_drag());
    let p = ui.painter();
    let track = Rect::from_center_size(r.center(), vec2(r.width(), 4.0));
    p.rect_filled(track, 2.0, theme::bg3());
    if let Some((a, b)) = app.project.work_area {
        let xa = r.min.x + (a / dur) as f32 * r.width();
        let xb = r.min.x + (b / dur) as f32 * r.width();
        p.rect_filled(Rect::from_min_max(pos2(xa, track.min.y), pos2(xb, track.max.y)), 2.0, theme::accent_dim());
    }
    let x = r.min.x + ((app.playhead / dur).clamp(0.0, 1.0) as f32) * r.width();
    p.rect_filled(Rect::from_min_max(track.min, pos2(x, track.max.y)), 2.0, theme::accent());
    p.circle_filled(pos2(x, r.center().y), 6.0, Color32::WHITE);
    if (resp.dragged() || resp.clicked())
        && let Some(pos) = resp.interact_pointer_pos() {
            app.stop();
            let t = ((pos.x - r.min.x) / r.width()).clamp(0.0, 1.0) as f64 * dur;
            app.seek(t);
        }
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        let btn = |ui: &mut egui::Ui, s: &str, tip: &str| ui.add(egui::Button::new(RichText::new(s).size(16.0)).min_size(vec2(32.0, 28.0))).on_hover_text(tip).clicked();
        if btn(ui, "⏮", "Go to start (Home)") {
            app.seek(0.0);
        }
        if btn(ui, "⏪", "Previous edit point (↑)") {
            app.jump_edit(false);
        }
        if btn(ui, "◀|", "Previous frame (←)") {
            app.step_frames(-1);
        }
        let play = if app.playing { "⏸" } else { "▶" };
        if ui
            .add(egui::Button::new(RichText::new(play).size(20.0).color(Color32::WHITE)).fill(theme::accent_dim()).min_size(vec2(46.0, 30.0)))
            .on_hover_text("Play / pause (Space)")
            .clicked()
        {
            app.toggle_play();
        }
        if btn(ui, "⏹", "Stop") {
            app.stop();
            app.seek(0.0);
        }
        if btn(ui, "|▶", "Next frame (→)") {
            app.step_frames(1);
        }
        if btn(ui, "⏩", "Next edit point (↓)") {
            app.jump_edit(true);
        }
        if btn(ui, "⏭", "Go to end (End)") {
            let d = app.project.duration();
            app.seek(d);
        }
        ui.toggle_value(&mut app.loop_playback, RichText::new("🔁").size(15.0)).on_hover_text("Loop the In/Out range");
        ui.add_space(10.0);
        let tc = app.project.settings.timecode(app.playhead);
        ui.label(RichText::new(tc).monospace().size(17.0).color(Color32::WHITE));
        ui.label(RichText::new(format!("/ {}", app.project.settings.timecode(app.project.duration()))).monospace().color(theme::text_dim()));
        if app.playing && app.play_speed != 1.0 {
            ui.label(RichText::new(format!("{}×", app.play_speed)).color(theme::ORANGE));
        }
        // right-aligned extras; they only go right-aligned when there is room,
        // otherwise they flow after the timecode instead of overlapping it
        let extras_w = 410.0;
        let draw_extras = |app: &mut App, ui: &mut egui::Ui| {
            ui.label(RichText::new("Quality").color(theme::text_dim()));
            egui::ComboBox::from_id_salt("pq").selected_text(app.preview_quality.label()).width(60.0).show_ui(ui, |ui| {
                for q in PreviewQuality::ALL {
                    ui.selectable_value(&mut app.preview_quality, q, q.label());
                }
            });
            let busy = app.proxies.busy();
            let label = match &busy {
                Some((n, f, _)) if app.config.proxy.enabled => format!("Proxy {:.0}%{}", f * 100.0, if *n > 1 { format!(" +{}", n - 1) } else { String::new() }),
                _ => "Proxy".to_string(),
            };
            let tip = "Edit with lighter proxy copies of big videos for smooth playback.\nExports always use the original files. Settings: Preferences ▸ Performance.";
            if ui.toggle_value(&mut app.config.proxy.enabled, label).on_hover_text(tip).changed() {
                app.config.save();
                app.notify(if app.config.proxy.enabled { "Proxies on: playback uses proxy copies (export uses originals)" } else { "Proxies off: playback uses the original files" });
            }
            ui.toggle_value(&mut app.safe_areas, "⊞").on_hover_text("Safe area guides");
            let mut fps = app.config.ui.show_fps;
            if ui.toggle_value(&mut fps, "FPS").on_hover_text(format!("Show / hide the playback FPS meter above the picture ({})", app.keymap.hint(super::keymap::Action::ToggleFpsMeter))).changed() {
                app.toggle_fps_meter();
            }
            if ui.button("📷").on_hover_text("Save snapshot of the current frame").clicked() {
                app.snapshot();
            }
            let undocked = app.config.ui.undock_preview;
            if ui.button(if undocked { "🗖" } else { "🗗" }).on_hover_text(if undocked { "Dock the monitor back" } else { "Open the monitor in its own window" }).clicked() {
                app.config.ui.undock_preview = !undocked;
            }
        };
        if ui.available_width() > extras_w {
            ui.add_space(ui.available_width() - extras_w);
        }
        draw_extras(app, ui);
    });
}

/// Height of the FPS meter's strip above the frame.
const FPS_STRIP_H: f32 = 18.0;

/// The playback FPS meter, one line in its strip above the frame: live
/// numbers while playing, else the last playback's result.
fn fps_strip(painter: &egui::Painter, strip: Rect, live: Option<&crate::fps::Live>, last: Option<&str>, gpu: bool) {
    let font = egui::FontId::monospace(12.0);
    let dim = theme::text_dim();
    let mut x = strip.min.x + 6.0;
    let y = strip.center().y;
    let mut put = |text: &str, c: Color32| {
        let r = painter.text(pos2(x, y), egui::Align2::LEFT_CENTER, text, font.clone(), c);
        x = r.max.x + 14.0;
    };
    match live {
        Some(l) => {
            let col = if l.fps >= l.target * 0.97 { Color32::from_rgb(110, 230, 120) } else if l.fps >= l.target * 0.75 { Color32::from_rgb(240, 200, 80) } else { Color32::from_rgb(240, 90, 80) };
            put(&format!("{:.1} / {:.2} fps", l.fps, l.target), col);
            put(&format!("1 % low {:.1}", l.low), Color32::from_gray(220));
            put(&format!("render {:.1} ms {}", l.render_ms, if gpu { "GPU" } else { "CPU" }), Color32::from_gray(220));
            put(&format!("dropped {}", l.dropped), Color32::from_gray(200));
            let cache = (1.0 - l.gpu_share - l.cpu_share).max(0.0);
            let share = if cache > 0.005 { format!("GPU {:.0} %  CPU {:.0} %  cache {:.0} %", l.gpu_share * 100.0, l.cpu_share * 100.0, cache * 100.0) } else { format!("GPU {:.0} %  CPU {:.0} %", l.gpu_share * 100.0, l.cpu_share * 100.0) };
            put(&share, Color32::from_gray(200));
        }
        None => match last {
            Some(sum) => put(&format!("Last playback: {}", sum.split(", 1 %").next().unwrap_or(sum)), dim),
            None => put("Playback FPS: press play to measure", dim),
        },
    }
}
