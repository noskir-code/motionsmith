//! Motion Tracker window: place a tracker on a video clip in the Monitor,
//! track forward / backward, then attach another clip or stabilise.

use super::{App, theme};
use crate::model::*;
use crate::tracking::{TrackJob, Tracker};
use eframe::egui::{self, Color32, Pos2, RichText, Stroke};

#[derive(Default)]
pub struct TrackerPanel {
    pub open: bool,
    /// Selected tracker index on the clip.
    pub sel: usize,
    pub job: Option<TrackJob>,
    attach: Option<Id>,
    stab_zoom: f32,
    /// Apply the tracked motion mirrored on X / Y (attach and stabilize).
    invert: [bool; 2],
    msg: Option<(String, bool)>,
}

/// The clip the tracker works on: the selected video media clip.
pub fn tracked_clip(app: &App) -> Option<Clip> {
    let c = app.selected_clip()?;
    match &c.source {
        ClipSource::Media(id) if app.project.media(*id).map(|m| m.has_video).unwrap_or(false) => Some(c.clone()),
        _ => None,
    }
}

/// Pull results from a running job into the clip.
pub fn poll(app: &mut App) {
    let Some(job) = &app.tracker.job else { return };
    let (pts, done, msg) = {
        let mut s = job.state.lock();
        (std::mem::take(&mut s.points), s.done, s.message.take())
    };
    let (cid, ti) = (job.clip, job.tracker);
    if let Some(tr) = app.project.clip_mut(cid).and_then(|c| c.trackers.get_mut(ti)) {
        for p in pts {
            tr.set(p.t, p.x, p.y, p.score);
        }
    }
    if done {
        app.tracker.msg = Some(match msg {
            Some(m) => (m, true),
            None => ("Tracking finished".into(), false),
        });
        app.tracker.job = None;
    }
}

pub fn tracker_window(app: &mut App, ctx: &egui::Context) {
    poll(app);
    if app.tracker.job.is_some() {
        ctx.request_repaint();
    }
    if !app.tracker.open {
        return;
    }
    if app.tracker.stab_zoom == 0.0 {
        app.tracker.stab_zoom = 108.0;
    }
    let mut open = true;
    let clip = tracked_clip(app);
    let local = clip.as_ref().map(|c| (app.playhead - c.start).clamp(0.0, c.duration)).unwrap_or(0.0);
    enum Act {
        New,
        Delete,
        Track(bool),
        Stop,
        ClearAhead,
        ClearBehind,
        Center,
        Attach,
        Stabilize,
    }
    let mut act: Option<Act> = None;
    egui::Window::new("🎯 Motion Tracker").open(&mut open).default_size([420.0, 520.0]).resizable(true).show(ctx, |ui| {
        let Some(c) = &clip else {
            ui.label(RichText::new("Select a video clip on the timeline to track it.").color(theme::text_dim()));
            ui.label(RichText::new("Then drag the tracker box in the Monitor onto a detailed spot (a corner, a logo, an eye) and press Track forward.").small().color(theme::text_dim()));
            return;
        };
        let tp = &mut app.tracker;
        ui.label(RichText::new(format!("Clip: {}", c.name)).strong());
        ui.horizontal(|ui| {
            if c.trackers.is_empty() {
                ui.label(RichText::new("No tracker yet").color(theme::text_dim()));
            } else {
                tp.sel = tp.sel.min(c.trackers.len() - 1);
                egui::ComboBox::from_id_salt("trk-sel").selected_text(c.trackers[tp.sel].name.clone()).show_ui(ui, |ui| {
                    for (i, t) in c.trackers.iter().enumerate() {
                        ui.selectable_value(&mut tp.sel, i, &t.name);
                    }
                });
            }
            if ui.button("➕ New tracker").clicked() {
                act = Some(Act::New);
            }
            if !c.trackers.is_empty() && ui.button("🗑").on_hover_text("Delete this tracker").clicked() {
                act = Some(Act::Delete);
            }
        });
        let Some(tr) = c.trackers.get(tp.sel) else {
            ui.add_space(8.0);
            ui.label(RichText::new("Create a tracker, then position its box in the Monitor.").color(theme::text_dim()));
            return;
        };
        ui.separator();
        ui.label(RichText::new("1. Place").strong());
        ui.label(RichText::new("Drag the yellow box in the Monitor onto a high-contrast feature at the current frame.").small().color(theme::text_dim()));
        if ui.button("Put the box in the centre here").clicked() {
            act = Some(Act::Center);
        }
        ui.separator();
        ui.label(RichText::new("2. Track").strong());
        let running = tp.job.is_some();
        ui.horizontal(|ui| {
            ui.add_enabled_ui(!running, |ui| {
                if ui.button("◀ Track backward").clicked() {
                    act = Some(Act::Track(false));
                }
                if ui.button(RichText::new("Track forward ▶").strong()).clicked() {
                    act = Some(Act::Track(true));
                }
            });
            if running && ui.button("⏹ Stop").clicked() {
                act = Some(Act::Stop);
            }
        });
        if let Some(job) = &tp.job {
            let p = job.state.lock().progress;
            ui.add(egui::ProgressBar::new(p).show_percentage().animate(true));
        }
        if let Some((m, err)) = &tp.msg {
            ui.colored_label(if *err { theme::ORANGE } else { theme::accent() }, m);
        }
        match tr.range() {
            Some((a, b)) => {
                let low = tr.points.iter().filter(|p| p.score < 0.7).count();
                ui.label(RichText::new(format!("{} points, {:.2}s – {:.2}s{}", tr.points.len(), a, b, if low > 0 { format!(" · {low} uncertain") } else { String::new() })).color(theme::text_dim()));
            }
            None => {
                ui.label(RichText::new("No points yet").color(theme::text_dim()));
            }
        }
        ui.horizontal(|ui| {
            if ui.small_button("Clear ahead of playhead").clicked() {
                act = Some(Act::ClearAhead);
            }
            if ui.small_button("Clear behind").clicked() {
                act = Some(Act::ClearBehind);
            }
        });
        ui.separator();
        ui.label(RichText::new("3. Use the track").strong());
        ui.horizontal(|ui| {
            ui.label("Inverted coordinates");
            ui.checkbox(&mut tp.invert[0], "Invert X").on_hover_text("Horizontal motion is applied mirrored: the point goes right, the clip goes left");
            ui.checkbox(&mut tp.invert[1], "Invert Y").on_hover_text("Vertical motion is applied mirrored: the point goes down, the clip goes up");
        });
        // other video clips that can follow the tracker
        let others: Vec<(Id, String)> = app
            .project
            .clips
            .iter()
            .filter(|o| o.id != c.id && o.start < c.end() && o.end() > c.start && app.project.track(o.track).map(|t| t.kind == TrackKind::Video).unwrap_or(false))
            .map(|o| (o.id, o.name.clone()))
            .collect();
        ui.horizontal(|ui| {
            let cur = tp.attach.and_then(|id| others.iter().find(|o| o.0 == id)).map(|o| o.1.clone()).unwrap_or_else(|| "choose a clip…".into());
            egui::ComboBox::from_id_salt("trk-attach").selected_text(cur).width(180.0).show_ui(ui, |ui| {
                for (id, name) in &others {
                    ui.selectable_value(&mut tp.attach, Some(*id), name);
                }
            });
            if ui.add_enabled(tp.attach.is_some() && !tr.points.is_empty(), egui::Button::new("📌 Attach")).on_hover_text("The chosen clip (title, graphic, sticker…) follows the tracked point").clicked() {
                act = Some(Act::Attach);
            }
        });
        if others.is_empty() {
            ui.label(RichText::new("Add a title, graphic or image on a track above to attach it.").small().color(theme::text_dim()));
        }
        ui.horizontal(|ui| {
            if ui.add_enabled(!tr.points.is_empty(), egui::Button::new("🎯 Stabilize this clip")).on_hover_text("Moves the clip against the tracked motion").clicked() {
                act = Some(Act::Stabilize);
            }
            ui.label("Zoom");
            ui.add(egui::DragValue::new(&mut tp.stab_zoom).range(100.0..=200.0).suffix(" %"));
        });
        ui.separator();
        ui.collapsing("Tracker settings", |ui| {
            let mut pat = tr.pattern * 100.0;
            let mut sr = tr.search * 100.0;
            let a = ui.add(egui::Slider::new(&mut pat, 1.0..=25.0).text("Pattern size % of width")).changed();
            let b = ui.add(egui::Slider::new(&mut sr, 0.5..=15.0).text("Search range % of width")).changed();
            if a || b {
                if let Some(t) = app.project.clip_mut(c.id).and_then(|cc| cc.trackers.get_mut(app.tracker.sel)) {
                    t.pattern = pat / 100.0;
                    t.search = sr / 100.0;
                }
            }
            ui.label(RichText::new("Bigger search ranges follow fast motion but are slower.").small().color(theme::text_dim()));
        });
    });
    // ---- actions
    if let (Some(a), Some(c)) = (act, clip) {
        let sel = app.tracker.sel;
        match a {
            Act::New => {
                if let Some(cm) = app.project.clip_mut(c.id) {
                    let mut t = Tracker { name: format!("Tracker {}", cm.trackers.len() + 1), ..Default::default() };
                    t.set(local, 0.5, 0.5, 1.0);
                    cm.trackers.push(t);
                    app.tracker.sel = cm.trackers.len() - 1;
                }
            }
            Act::Delete => {
                if let Some(cm) = app.project.clip_mut(c.id) {
                    if sel < cm.trackers.len() {
                        cm.trackers.remove(sel);
                    }
                }
                app.tracker.sel = 0;
            }
            Act::Center => {
                if let Some(t) = app.project.clip_mut(c.id).and_then(|cm| cm.trackers.get_mut(sel)) {
                    t.set(local, 0.5, 0.5, 1.0);
                }
            }
            Act::Track(forward) => {
                let Some(m) = c.media_id().and_then(|id| app.project.media(id)).cloned() else { return };
                if let Some(t) = app.project.clip_mut(c.id).and_then(|cm| cm.trackers.get_mut(sel)) {
                    // the point at the playhead is the start; recompute the rest
                    if let Some(p) = t.at(local) {
                        t.set(local, p[0], p[1], 1.0);
                    }
                    if forward { t.clear_after(local) } else { t.clear_before(local) }
                }
                let cc = app.project.clip(c.id).cloned().unwrap();
                let dt = 1.0 / app.fps();
                app.tracker.job = TrackJob::start(&cc, &m, sel, local, forward, dt);
                app.tracker.msg = None;
            }
            Act::Stop => {
                if let Some(j) = &app.tracker.job {
                    j.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
            Act::ClearAhead => {
                if let Some(t) = app.project.clip_mut(c.id).and_then(|cm| cm.trackers.get_mut(sel)) {
                    t.clear_after(local);
                }
            }
            Act::ClearBehind => {
                if let Some(t) = app.project.clip_mut(c.id).and_then(|cm| cm.trackers.get_mut(sel)) {
                    t.clear_before(local);
                }
            }
            Act::Attach => {
                if let Some(target) = app.tracker.attach {
                    match attach(&mut app.project, c.id, sel, target, app.playhead, app.tracker.invert) {
                        Ok(n) => app.notify(format!("Attached: {n} position keyframes")),
                        Err(e) => app.notify_err(e),
                    }
                }
            }
            Act::Stabilize => match stabilize(&mut app.project, c.id, sel, app.playhead, app.tracker.stab_zoom, app.tracker.invert) {
                Ok(n) => app.notify(format!("Stabilized with {n} keyframes")),
                Err(e) => app.notify_err(e),
            },
        }
    }
    app.tracker.open = open;
}

/// +1, or -1 on an inverted axis.
fn signs(invert: [bool; 2]) -> [f32; 2] {
    invert.map(|i| if i { -1.0 } else { 1.0 })
}

/// Make `target` follow tracker `ti` of clip `src`: position keyframes keep
/// the offset the target has at timeline time `t_ref`. `invert` mirrors the
/// motion on X / Y (the target moves the other way on that axis).
pub fn attach(p: &mut Project, src: Id, ti: usize, target: Id, t_ref: f64, invert: [bool; 2]) -> Result<usize, String> {
    let sg = signs(invert);
    let c = p.clip(src).cloned().ok_or("Clip not found")?;
    let tr = c.trackers.get(ti).ok_or("Tracker not found")?.clone();
    let tg = p.clip(target).cloned().ok_or("Target clip not found")?;
    let t_ref = t_ref.clamp(tg.start.max(c.start), tg.end().min(c.end()));
    let at = |t: f64| tr.at(t - c.start).and_then(|q| crate::tracking::to_project(p, &c, t, q));
    let p_ref = at(t_ref).ok_or("Tracker has no points")?;
    let tl = tg.local(t_ref);
    let (x0, y0) = (tg.transform.x.eval(tl), tg.transform.y.eval(tl));
    let mut keys = Vec::new();
    for pt in &tr.points {
        let t = c.start + pt.t;
        if t < tg.start - 1e-6 || t > tg.end() + 1e-6 {
            continue;
        }
        if let Some(q) = at(t) {
            keys.push((t - tg.start, x0 + (q[0] - p_ref[0]) * sg[0], y0 + (q[1] - p_ref[1]) * sg[1]));
        }
    }
    if keys.is_empty() {
        return Err("The tracked range doesn't overlap the target clip".into());
    }
    let tgm = p.clip_mut(target).unwrap();
    tgm.transform.x.keys.clear();
    tgm.transform.y.keys.clear();
    for (t, x, y) in &keys {
        tgm.transform.x.set_key(*t, *x);
        tgm.transform.y.set_key(*t, *y);
    }
    Ok(keys.len())
}

/// Stabilise clip `src` with its own tracker: counter-move against the
/// motion relative to timeline time `t_ref`, zoomed to hide the edges.
/// `invert` flips an axis (the clip moves with the motion on it instead).
pub fn stabilize(p: &mut Project, src: Id, ti: usize, t_ref: f64, zoom: f32, invert: [bool; 2]) -> Result<usize, String> {
    let sg = signs(invert);
    let mut c = p.clip(src).cloned().ok_or("Clip not found")?;
    let tr = c.trackers.get(ti).ok_or("Tracker not found")?.clone();
    if tr.points.is_empty() {
        return Err("Track the clip first".into());
    }
    // measure in the un-stabilised geometry
    c.transform.x.keys.clear();
    c.transform.y.keys.clear();
    let (x0, y0) = (c.transform.x.value, c.transform.y.value);
    let base = { let mut q = p.clone(); if let Some(m) = q.clip_mut(src) { m.transform = c.transform.clone(); } q };
    let at = |t: f64| tr.at(t - c.start).and_then(|q| crate::tracking::to_project(&base, &c, t, q));
    let p_ref = at(t_ref.clamp(c.start, c.end())).ok_or("Tracker has no points")?;
    let k = zoom / 100.0 * 100.0 / c.transform.scale.value.max(1.0);
    let mut keys = Vec::new();
    for pt in &tr.points {
        let t = c.start + pt.t;
        if let Some(q) = at(t) {
            keys.push((pt.t, x0 - (q[0] - p_ref[0]) * k * sg[0], y0 - (q[1] - p_ref[1]) * k * sg[1]));
        }
    }
    let m = p.clip_mut(src).unwrap();
    m.transform.x.keys.clear();
    m.transform.y.keys.clear();
    for (t, x, y) in &keys {
        m.transform.x.set_key(*t, *x);
        m.transform.y.set_key(*t, *y);
    }
    m.transform.scale.keys.clear();
    m.transform.scale.value = zoom;
    Ok(keys.len())
}

/// Monitor overlay: draw the tracker path / box and let the user drag it.
pub fn monitor_overlay(app: &mut App, ui: &mut egui::Ui, resp: &egui::Response, painter: &egui::Painter, map: &super::designers::LayerMap, c: &Clip, local: f64) {
    let sel = app.tracker.sel;
    let Some(tr) = c.trackers.get(sel) else { return };
    let path: Vec<Pos2> = tr.points.iter().map(|p| map.to_screen([p.x, p.y])).collect();
    if path.len() >= 2 {
        painter.add(egui::Shape::line(path.clone(), Stroke::new(3.5, Color32::from_black_alpha(140))));
        painter.add(egui::Shape::line(path.clone(), Stroke::new(1.5, Color32::from_rgb(255, 210, 60))));
    }
    for (p, pt) in path.iter().zip(tr.points.iter()) {
        let col = if pt.score < 0.7 { Color32::from_rgb(255, 90, 60) } else { Color32::from_rgb(255, 210, 60) };
        painter.circle_filled(*p, 1.6, col);
    }
    let q = tr.at(local).unwrap_or([0.5, 0.5]);
    let center = map.to_screen(q);
    // box sizes in source-relative units → screen via two mapped points
    let half = tr.pattern / 2.0;
    let sw = map.to_screen([q[0] + half, q[1]]).distance(center);
    let srch = (tr.pattern / 2.0 + tr.search) / tr.pattern * sw * 2.0;
    let pat = egui::Rect::from_center_size(center, egui::vec2(sw * 2.0, sw * 2.0));
    let search = egui::Rect::from_center_size(center, egui::vec2(srch, srch));
    let yellow = Color32::from_rgb(255, 210, 60);
    let shadow = Stroke::new(4.0, Color32::from_black_alpha(170));
    painter.rect_stroke(pat, 0.0, shadow, egui::StrokeKind::Middle);
    painter.add(egui::Shape::dashed_line(&[search.left_top(), search.right_top(), search.right_bottom(), search.left_bottom(), search.left_top()], Stroke::new(3.0, Color32::from_black_alpha(120)), 5.0, 4.0));
    painter.rect_stroke(pat, 0.0, Stroke::new(2.0, yellow), egui::StrokeKind::Middle);
    let dashed = [search.left_top(), search.right_top(), search.right_bottom(), search.left_bottom(), search.left_top()];
    painter.add(egui::Shape::dashed_line(&dashed, Stroke::new(1.0, yellow.gamma_multiply(0.7)), 5.0, 4.0));
    painter.line_segment([center - egui::vec2(6.0, 0.0), center + egui::vec2(6.0, 0.0)], Stroke::new(1.0, yellow));
    painter.line_segment([center - egui::vec2(0.0, 6.0), center + egui::vec2(0.0, 6.0)], Stroke::new(1.0, yellow));
    let label = pat.left_top() - egui::vec2(0.0, 3.0);
    painter.text(label + egui::vec2(1.0, 1.0), egui::Align2::LEFT_BOTTOM, &tr.name, egui::FontId::proportional(12.0), Color32::BLACK);
    painter.text(label, egui::Align2::LEFT_BOTTOM, &tr.name, egui::FontId::proportional(12.0), yellow);
    if app.tracker.job.is_some() {
        return;
    }
    if let Some(hp) = resp.hover_pos() {
        if search.contains(hp) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Move);
        }
    }
    if resp.dragged() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let q = map.to_layer(pos);
            let q = [q[0].clamp(0.0, 1.0), q[1].clamp(0.0, 1.0)];
            if let Some(t) = app.project.clip_mut(c.id).and_then(|cm| cm.trackers.get_mut(sel)) {
                t.set(local, q[0], q[1], 1.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attached_clip_follows_and_stabilize_counters() {
        let mut p = Project::default();
        let m = MediaItem {
            id: 7,
            path: "x.mp4".into(),
            name: "x".into(),
            kind: MediaKind::Video,
            duration: 2.0,
            width: 1920,
            height: 1080,
            fps: 30.0,
            has_video: true,
            has_audio: false,
            audio_rate: 0,
            audio_channels: 0,
            codec: String::new(),
        };
        p.media.push(m);
        let (v1, v2) = (p.tracks[0].id, p.tracks[1].id);
        let mut c = Clip::new(v1, "v", ClipSource::Media(7), 0.0, 2.0);
        let mut tr = Tracker::default();
        tr.set(0.0, 0.5, 0.5, 1.0);
        tr.set(1.0, 0.6, 0.5, 1.0); // moves 192 px right
        c.trackers.push(tr);
        let cid = c.id;
        p.clips.push(c);
        let title = Clip::new(v2, "t", ClipSource::Color([1.0; 4]), 0.0, 2.0);
        let tid = title.id;
        p.clips.push(title);
        attach(&mut p, cid, 0, tid, 0.0, [false; 2]).unwrap();
        let x = &p.clip(tid).unwrap().transform.x;
        assert!((x.eval(1.0) - x.eval(0.0) - 192.0).abs() < 0.5, "{} {}", x.eval(0.0), x.eval(1.0));
        // inverted X: the same distance the other way; Y untouched
        attach(&mut p, cid, 0, tid, 0.0, [true, false]).unwrap();
        let x = &p.clip(tid).unwrap().transform.x;
        assert!((x.eval(1.0) - x.eval(0.0) + 192.0).abs() < 0.5, "{} {}", x.eval(0.0), x.eval(1.0));
        stabilize(&mut p, cid, 0, 0.0, 100.0, [false; 2]).unwrap();
        let sx = &p.clip(cid).unwrap().transform.x;
        assert!((sx.eval(1.0) + 192.0).abs() < 0.5, "{}", sx.eval(1.0));
        stabilize(&mut p, cid, 0, 0.0, 100.0, [true, true]).unwrap();
        let sx = &p.clip(cid).unwrap().transform.x;
        assert!((sx.eval(1.0) - 192.0).abs() < 0.5, "{}", sx.eval(1.0));
    }
}
