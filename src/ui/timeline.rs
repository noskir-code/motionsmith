//! Multi-track timeline: toolbar, ruler, track headers, clips (filmstrips,
//! waveforms, transitions, keyframes), move/trim with snapping, marquee
//! selection and drop targets for the library.

use super::library::{self, Payload};
use super::{App, theme};
use crate::media::PEAKS_PER_SEC;
use crate::model::*;
use crate::transitions::TransitionKind;
use eframe::egui::{self, Color32, CursorIcon, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, pos2, vec2};

const RULER_H: f32 = 26.0;
const HEADER_W: f32 = 178.0;
const EDGE: f32 = 7.0;
const SCROLLBAR_H: f32 = 12.0;

pub struct TimelineState {
    pub zoom: f32,
    pub scroll: f32,
    pub vscroll: f32,
    pub snapping: bool,
    pub ripple: bool,
    pub default_transition: f64,
    pub fit_pending: bool,
    pub hover_drop: Option<(Id, f64)>,
    drag: Option<Drag>,
    snap_line: Option<f64>,
    renaming: Option<(Id, String)>,
    pub follow: bool,
    /// Scroll so this (start, end, track) shows: set by keyboard selection.
    pub reveal: Option<(f64, f64, Id)>,
    /// PowerDirector-style "what should happen?" menu after a drop onto clips.
    pub pending_drop: Option<PendingDrop>,
}

#[derive(Clone, Debug)]
pub enum DropSrc {
    Media(Id),
    Title(usize),
    Generator(usize),
    Particles(usize),
    Motion(usize),
    /// Clips moved on the timeline: (id, original start, original track).
    Moved(Vec<(Id, f64, Id)>),
}

#[derive(Clone, Debug)]
pub struct PendingDrop {
    pub src: DropSrc,
    pub track: Id,
    pub t: f64,
    pub pos: Pos2,
    pub hovered: Option<Id>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DropChoice {
    Overwrite,
    Insert,
    InsertAll,
    Crossfade,
    Replace,
    Cancel,
}

impl Default for TimelineState {
    fn default() -> Self {
        Self {
            zoom: 60.0,
            scroll: 0.0,
            vscroll: 0.0,
            snapping: true,
            ripple: false,
            default_transition: 1.0,
            fit_pending: false,
            hover_drop: None,
            drag: None,
            snap_line: None,
            renaming: None,
            follow: true,
            reveal: None,
            pending_drop: None,
        }
    }
}

impl TimelineState {
    pub fn is_dragging(&self) -> bool {
        self.drag.is_some() || self.pending_drop.is_some()
    }

    pub fn zoom_by(&mut self, k: f32) {
        self.zoom = (self.zoom * k).clamp(2.0, 2000.0);
    }
}

#[derive(Clone)]
enum Drag {
    Scrub,
    Move { primary: Id, grab_t: f64, origs: Vec<(Id, f64, Id)>, primary_row: usize },
    Trim { left: bool, grab_t: f64, origs: Vec<Clip>, ripple: Vec<(Id, f64)> },
    Marquee { start: Pos2, add: bool },
    Marker { id: Id },
    WorkIn,
    WorkOut,
    Scrollbar { grab_x: f32, scroll0: f32 },
}

struct Geo {
    lanes: Rect,
    x0: f32,
    zoom: f32,
    scroll: f32,
}

impl Geo {
    fn x(&self, t: f64) -> f32 {
        self.x0 + t as f32 * self.zoom - self.scroll
    }
    fn t(&self, x: f32) -> f64 {
        ((x - self.x0 + self.scroll) / self.zoom) as f64
    }
}

/// A colour label's colour (`None` for "no label").
fn label_color(i: u8) -> Option<Color32> {
    let c = theme::LABELS[i as usize % theme::LABELS.len()];
    (c != Color32::TRANSPARENT).then_some(c)
}

fn lerp_color(a: Color32, b: Color32, k: f32) -> Color32 {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * k).round() as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

/// Black or white, whichever reads better on `bg`.
fn ink_on(bg: Color32) -> Color32 {
    let l = 0.299 * bg.r() as f32 + 0.587 * bg.g() as f32 + 0.114 * bg.b() as f32;
    if l > 150.0 { Color32::BLACK } else { Color32::WHITE }
}

fn clip_color(app: &App, c: &Clip) -> Color32 {
    match &c.source {
        ClipSource::Media(id) => match app.project.media(*id).map(|m| m.kind) {
            Some(MediaKind::Audio) => theme::CLIP_AUDIO,
            Some(MediaKind::Image) => theme::CLIP_IMAGE,
            _ => {
                if app.project.track(c.track).map(|t| t.kind == TrackKind::Audio).unwrap_or(false) {
                    theme::CLIP_AUDIO
                } else {
                    theme::CLIP_VIDEO
                }
            }
        },
        ClipSource::Title(_) => theme::CLIP_TITLE,
        ClipSource::Adjustment => theme::CLIP_ADJ,
        _ => theme::CLIP_GEN,
    }
}

pub(super) fn display_rows(p: &Project) -> Vec<Track> {
    let mut v: Vec<Track> = p.video_tracks().cloned().collect();
    v.reverse();
    v.extend(p.audio_tracks().cloned());
    v
}

fn tick_step(zoom: f32, fps: f64) -> (f64, f64) {
    let candidates = [
        1.0 / fps,
        2.0 / fps,
        5.0 / fps,
        10.0 / fps,
        0.5,
        1.0,
        2.0,
        5.0,
        10.0,
        15.0,
        30.0,
        60.0,
        120.0,
        300.0,
        600.0,
        1800.0,
    ];
    let major = candidates.iter().copied().find(|s| *s as f32 * zoom >= 100.0).unwrap_or(3600.0);
    let minor = if major <= 10.0 / fps + 1e-9 { 1.0 / fps } else { major / 5.0 };
    (major, minor)
}

/// Ruler labels: HH:MM:SS:FF, like the Monitor.
fn ruler_label(t: f64, _step: f64, fps: f64) -> String {
    // snap to the frame so 0:59.9999 doesn't read one frame early
    crate::model::timecode((t * fps).round() / fps, fps)
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    toolbar(app, ui);
    let body = ui.available_rect_before_wrap();
    if body.height() < 40.0 {
        return;
    }
    let ctx = ui.ctx().clone();
    let lanes = Rect::from_min_max(pos2(body.min.x + HEADER_W, body.min.y + RULER_H), pos2(body.max.x, body.max.y - SCROLLBAR_H));
    let ruler = Rect::from_min_max(pos2(lanes.min.x, body.min.y), pos2(lanes.max.x, body.min.y + RULER_H));
    let fps = app.fps();

    if app.tl.fit_pending {
        let d = app.project.duration().max(5.0);
        app.tl.zoom = (lanes.width() / (d as f32 * 1.04)).clamp(2.0, 2000.0);
        app.tl.scroll = 0.0;
        app.tl.fit_pending = false;
    }

    let rows = display_rows(&app.project);
    let total_h: f32 = rows.iter().map(|t| t.height + 2.0).sum::<f32>() + 40.0;
    app.tl.vscroll = app.tl.vscroll.clamp(0.0, (total_h - lanes.height()).max(0.0));

    // background interaction (must be created before clips so clips sit on top)
    let bg = ui.interact(lanes, ui.scope_id().with("tl-bg"), Sense::click_and_drag());
    let ruler_resp = ui.interact(ruler, ui.scope_id().with("tl-ruler"), Sense::click_and_drag());

    // wheel: zoom / scroll
    let hover = ctx.pointer_hover_pos();
    if let Some(hp) = hover
        && body.contains(hp) {
            let (scroll, cmd, shift, zoom_d) = ctx.input(|i| (i.smooth_scroll_delta, i.modifiers.command, i.modifiers.shift, i.zoom_delta()));
            if cmd || zoom_d != 1.0 {
                let k = if zoom_d != 1.0 { zoom_d } else { (scroll.y / 200.0).exp() };
                if k != 1.0 {
                    let t_at = (hp.x - lanes.min.x + app.tl.scroll) / app.tl.zoom;
                    app.tl.zoom_by(k);
                    app.tl.scroll = (t_at * app.tl.zoom - (hp.x - lanes.min.x)).max(0.0);
                }
            } else if shift {
                app.tl.scroll = (app.tl.scroll - scroll.y - scroll.x).max(0.0);
            } else {
                app.tl.scroll = (app.tl.scroll - scroll.x).max(0.0);
                app.tl.vscroll = (app.tl.vscroll - scroll.y).clamp(0.0, (total_h - lanes.height()).max(0.0));
            }
        }

    // follow playhead during playback
    if app.playing && app.tl.follow && app.tl.drag.is_none() {
        let x = app.playhead as f32 * app.tl.zoom - app.tl.scroll;
        if x > lanes.width() * 0.92 || x < 0.0 {
            app.tl.scroll = (app.playhead as f32 * app.tl.zoom - lanes.width() * 0.1).max(0.0);
        }
    }

    // bring a clip selected from the keyboard into view
    if let Some((t0, t1, track)) = app.tl.reveal.take() {
        let (w, margin) = (lanes.width(), 40.0f32);
        let (x0, x1) = (t0 as f32 * app.tl.zoom, t1 as f32 * app.tl.zoom);
        // off to the left, or longer than the view: show its start
        if x0 < app.tl.scroll || x1 - x0 > w - 2.0 * margin {
            app.tl.scroll = (x0 - margin).max(0.0);
        } else if x1 > app.tl.scroll + w {
            app.tl.scroll = (x1 - w + margin).max(0.0);
        }
        let mut y = 0.0;
        for t in &rows {
            if t.id == track {
                if y < app.tl.vscroll {
                    app.tl.vscroll = y;
                } else if y + t.height > app.tl.vscroll + lanes.height() {
                    app.tl.vscroll = (y + t.height - lanes.height()).clamp(0.0, (total_h - lanes.height()).max(0.0));
                }
                break;
            }
            y += t.height + 2.0;
        }
    }

    let g = Geo { lanes, x0: lanes.min.x, zoom: app.tl.zoom, scroll: app.tl.scroll };

    // row rects
    let mut row_rects: Vec<(Track, Rect)> = Vec::new();
    let mut y = lanes.min.y - app.tl.vscroll;
    for t in &rows {
        let r = Rect::from_min_size(pos2(lanes.min.x, y), vec2(lanes.width(), t.height));
        row_rects.push((t.clone(), r));
        y += t.height + 2.0;
    }
    let row_at = |py: f32| -> Option<usize> { row_rects.iter().position(|(_, r)| py >= r.min.y - 1.0 && py < r.max.y + 1.0) };

    let painter = ui.painter_at(body);
    painter.rect_filled(body, 0.0, theme::bg1());
    let lane_p = ui.painter_at(lanes);

    // lanes background
    let mut first_audio_drawn = false;
    for (t, r) in &row_rects {
        let mut fill = if t.kind == TrackKind::Video { Color32::from_rgb(30, 32, 37) } else { Color32::from_rgb(28, 33, 32) };
        if app.selected_tracks.contains(&t.id) {
            fill = Color32::from_rgb(fill.r() + 8, fill.g() + 12, fill.b() + 22);
        }
        lane_p.rect_filled(*r, 0.0, fill);
        // the track's colour label tints its whole lane
        if let Some(lc) = label_color(t.color) {
            lane_p.rect_filled(*r, 0.0, lc.gamma_multiply(0.10));
            lane_p.line_segment([r.left_bottom() - vec2(0.0, 0.5), r.right_bottom() - vec2(0.0, 0.5)], Stroke::new(1.0, lc.gamma_multiply(0.35)));
        }
        if t.locked {
            let mut x = r.min.x - (r.min.x % 14.0);
            while x < r.max.x {
                lane_p.line_segment([pos2(x, r.max.y), pos2(x + r.height(), r.min.y)], Stroke::new(1.0, Color32::from_white_alpha(10)));
                x += 14.0;
            }
        }
        if t.kind == TrackKind::Audio && !first_audio_drawn {
            first_audio_drawn = true;
            lane_p.line_segment([pos2(r.min.x, r.min.y - 1.5), pos2(r.max.x, r.min.y - 1.5)], Stroke::new(2.0, theme::bg3()));
        }
    }

    // work area shading
    if let Some((a, b)) = app.project.work_area {
        let ra = Rect::from_min_max(pos2(g.x(a), lanes.min.y), pos2(g.x(b), lanes.max.y));
        lane_p.rect_filled(ra, 0.0, Color32::from_rgba_unmultiplied(56, 140, 255, 14));
    }

    // grid lines
    let (major, minor) = tick_step(g.zoom, fps);
    {
        let t0 = g.t(lanes.min.x).max(0.0);
        let t1 = g.t(lanes.max.x);
        let mut t = (t0 / major).floor() * major;
        while t <= t1 {
            let x = g.x(t);
            lane_p.line_segment([pos2(x, lanes.min.y), pos2(x, lanes.max.y)], Stroke::new(1.0, Color32::from_white_alpha(6)));
            t += major;
        }
    }

    // ------------------------------------------------ clips
    let clips: Vec<Clip> = app.project.clips.clone();
    let mut clip_rects: Vec<(Id, Rect)> = Vec::new();
    let ctx_menu_target: std::cell::Cell<Option<Id>> = std::cell::Cell::new(None);
    let mut clicked_clip: Option<(Id, bool, bool)> = None;
    let mut dbl_clip: Option<Id> = None;
    let (cmd, shift, alt) = ctx.input(|i| (i.modifiers.command, i.modifiers.shift, i.modifiers.alt));

    for c in &clips {
        let Some((track, row)) = row_rects.iter().find(|(t, _)| t.id == c.track).cloned() else { continue };
        let x0 = g.x(c.start);
        let x1 = g.x(c.end());
        if x1 < lanes.min.x - 50.0 || x0 > lanes.max.x + 50.0 || row.max.y < lanes.min.y || row.min.y > lanes.max.y {
            continue;
        }
        let r = Rect::from_min_max(pos2(x0, row.min.y + 1.0), pos2(x1.max(x0 + 2.0), row.max.y - 1.0));
        clip_rects.push((c.id, r));
        let selected = app.selection.contains(&c.id);
        draw_clip(app, &ctx, &lane_p, c, &track, r, selected, &g);

        let resp = ui.interact(r.intersect(lanes), ui.scope_id().with(("clip", c.id)), Sense::click_and_drag());
        let hp = resp.hover_pos();
        let near_left = hp.map(|p| (p.x - r.min.x).abs() < EDGE && r.width() > EDGE * 3.0).unwrap_or(false);
        let near_right = hp.map(|p| (p.x - r.max.x).abs() < EDGE && r.width() > EDGE * 3.0).unwrap_or(false);
        if (near_left || near_right) && !track.locked && app.tl.drag.is_none() {
            ctx.set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        if resp.clicked() {
            clicked_clip = Some((c.id, cmd || shift, !alt));
        }
        if resp.double_clicked() {
            dbl_clip = Some(c.id);
        }
        if resp.secondary_clicked() && !app.selection.contains(&c.id) {
            app.select_clip(c.id, false, !alt);
        }
        resp.context_menu(|ui| {
            ctx_menu_target.set(Some(c.id));
            clip_menu(app, ui, c.id);
        });
        if resp.drag_started() && !track.locked {
            let pos = resp.interact_pointer_pos().unwrap_or_default();
            let grab_t = g.t(pos.x);
            if near_left || near_right {
                let group = if alt { vec![c.id] } else { app.project.linked_group(c.id) };
                let group = app.unlocked(&group);
                let origs: Vec<Clip> = group.iter().filter_map(|id| app.project.clip(*id).cloned()).collect();
                let mut ripple = Vec::new();
                if app.tl.ripple && near_right {
                    for o in &origs {
                        for other in app.project.clips.iter().filter(|x| x.track == o.track && x.start >= o.end() - TIME_EPS && !group.contains(&x.id)) {
                            ripple.push((other.id, other.start));
                        }
                    }
                }
                app.tl.drag = Some(Drag::Trim { left: near_left, grab_t, origs, ripple });
            } else {
                if !app.selection.contains(&c.id) {
                    app.select_clip(c.id, cmd || shift, !alt);
                }
                let ids = app.unlocked(&app.selection.clone());
                let origs = ids.iter().filter_map(|id| app.project.clip(*id).map(|x| (x.id, x.start, x.track))).collect();
                let primary_row = row_rects.iter().position(|(t, _)| t.id == c.track).unwrap_or(0);
                app.tl.drag = Some(Drag::Move { primary: c.id, grab_t, origs, primary_row });
            }
        }
    }

    // transitions & keyframe markers (on top of clips)
    for c in &clips {
        let Some((_, row)) = row_rects.iter().find(|(t, _)| t.id == c.track).cloned() else { continue };
        for (is_in, tr) in [(true, &c.transition_in), (false, &c.transition_out)] {
            let Some(tr) = tr else { continue };
            let cross = is_in && app.project.adjacent_prev(c).is_some();
            let (a, b) = if cross {
                let prev_dur = app.project.adjacent_prev(c).map(|p| p.duration).unwrap_or(0.0);
                let half = (tr.duration / 2.0).min(c.duration).min(prev_dur);
                (c.start - half, c.start + half)
            } else if is_in {
                (c.start, c.start + tr.duration.min(c.duration))
            } else {
                (c.end() - tr.duration.min(c.duration), c.end())
            };
            // Keep a readable minimum width when zoomed out: centred on the cut for
            // cross-fades, anchored to the clip edge for fade-ins/outs.
            const MIN_W: f32 = 14.0;
            let (mut x0, mut x1) = (g.x(a), g.x(b));
            if x1 - x0 < MIN_W {
                if cross {
                    let m = g.x(c.start);
                    (x0, x1) = (m - MIN_W / 2.0, m + MIN_W / 2.0);
                } else if is_in {
                    x1 = x0 + MIN_W;
                } else {
                    x0 = x1 - MIN_W;
                }
            }
            let y0 = row.min.y + 16.0;
            let y1 = (row.max.y - 3.0).max(y0 + 10.0);
            let r = Rect::from_min_max(pos2(x0, y0), pos2(x1, y1));
            let sel = app.sel_transition == Some((c.id, is_in));
            let fill = if sel { theme::ORANGE } else { Color32::from_rgb(225, 230, 245) };
            let ink = Color32::from_rgb(30, 34, 48);
            lane_p.rect_filled(r, 3.0, fill);
            lane_p.rect_stroke(r, 3.0, Stroke::new(1.5, ink), egui::StrokeKind::Inside);
            // bowtie: two triangles meeting in the middle
            let wide = r.width() > 70.0;
            let inner = r.shrink2(egui::vec2(3.0, 4.0));
            let isz = egui::vec2(inner.width().min(inner.height() * 1.6).min(18.0), inner.height().min(12.0));
            let ic = if wide {
                Rect::from_min_size(pos2(inner.left() + 2.0, inner.center().y - isz.y / 2.0), isz)
            } else {
                Rect::from_center_size(inner.center(), isz)
            };
            let ink_t = ink.gamma_multiply(0.75);
            for tri in [
                vec![ic.left_top(), ic.left_bottom(), ic.center()],
                vec![ic.right_top(), ic.right_bottom(), ic.center()],
            ] {
                lane_p.add(egui::Shape::convex_polygon(tri, ink_t, Stroke::NONE));
            }
            if wide {
                let tp = lane_p.with_clip_rect(r.shrink(2.0).intersect(lane_p.clip_rect()));
                tp.text(pos2(ic.right() + 5.0, r.center().y), egui::Align2::LEFT_CENTER, tr.kind.label(), egui::FontId::proportional(10.5), ink);
            }
            let resp = ui.interact(r, ui.scope_id().with(("tr", c.id, is_in)), Sense::click()).on_hover_text(format!("{} ({})", tr.kind.label(), app.project.settings.timecode(tr.duration)));
            if resp.clicked() {
                app.sel_transition = Some((c.id, is_in));
                app.selection = vec![c.id];
                app.insp.tab = super::inspector::Tab::Transition;
            }
        }
        // keyframes
        if c.has_keyframes() {
            for kt in c.keyframe_times() {
                let x = g.x(c.start + kt);
                let yk = row.max.y - 7.0;
                let kr = Rect::from_center_size(pos2(x, yk), vec2(8.0, 8.0));
                if !lanes.contains(kr.center()) {
                    continue;
                }
                let pts = vec![pos2(x, yk - 4.0), pos2(x + 4.0, yk), pos2(x, yk + 4.0), pos2(x - 4.0, yk)];
                lane_p.add(egui::Shape::convex_polygon(pts, theme::ORANGE, Stroke::new(1.0, Color32::BLACK)));
                if ui.interact(kr, ui.scope_id().with(("kf", c.id, (kt * 1000.0) as i64)), Sense::click()).on_hover_text("Keyframe — click to jump").clicked() {
                    app.stop();
                    app.seek(c.start + kt);
                }
            }
        }
    }

    if let Some((id, add, links)) = clicked_clip {
        app.select_clip(id, add, links);
    }
    if let Some(id) = dbl_clip {
        super::dock::set_visible(app, super::dock::Pane::Properties, true);
        if let Some(c) = app.project.clip(id) {
            app.insp.tab = if matches!(c.source, ClipSource::Media(_)) {
                super::inspector::Tab::Video
            } else {
                super::inspector::Tab::Source
            };
        }
    }

    // ------------------------------------------------ background interactions
    if bg.clicked() && !shift && !cmd {
        app.selection.clear();
        app.sel_transition = None;
        app.sel_marker = None;
    }
    if bg.drag_started()
        && let Some(p) = bg.interact_pointer_pos() {
            app.tl.drag = Some(Drag::Marquee { start: p, add: shift || cmd });
        }
    bg.context_menu(|ui| {
        let pos = ui.ctx().pointer_interact_pos().unwrap_or_default();
        let _ = pos;
        if ui.button("Paste at Playhead").clicked() {
            app.paste();
            ui.close();
        }
        if ui.button("Add Marker at Playhead").clicked() {
            app.add_marker();
            ui.close();
        }
        if ui.button("Close Gap at Playhead (all tracks)").clicked() {
            let t = app.playhead;
            let ids: Vec<Id> = app.project.tracks.iter().filter(|t| !t.locked).map(|t| t.id).collect();
            for id in ids {
                app.project.close_gap(id, t);
            }
            ui.close();
        }
        if ui.button("Insert 1s Gap at Playhead").clicked() {
            app.project.insert_space(app.playhead, 1.0);
            ui.close();
        }
    });

    // ruler scrub
    if ruler_resp.drag_started() || ruler_resp.clicked() {
        app.stop();
        if let Some(p) = ruler_resp.interact_pointer_pos() {
            // work area handles take priority
            let mut handled = false;
            if let Some((a, b)) = app.project.work_area {
                if (p.x - g.x(a)).abs() < 6.0 {
                    app.tl.drag = Some(Drag::WorkIn);
                    handled = true;
                } else if (p.x - g.x(b)).abs() < 6.0 {
                    app.tl.drag = Some(Drag::WorkOut);
                    handled = true;
                }
            }
            if !handled {
                for m in &app.project.markers {
                    if (p.x - g.x(m.time)).abs() < 6.0 && p.y > ruler.max.y - 14.0 {
                        app.tl.drag = Some(Drag::Marker { id: m.id });
                        app.sel_marker = Some(m.id);
                        handled = true;
                        break;
                    }
                }
            }
            if !handled {
                app.tl.drag = Some(Drag::Scrub);
                app.seek(g.t(p.x));
            }
        }
    }
    ruler_resp.context_menu(|ui| {
        if ui.button("Add Marker Here").clicked() {
            app.add_marker();
            ui.close();
        }
        if let Some(mid) = app.sel_marker
            && let Some(m) = app.project.markers.iter_mut().find(|m| m.id == mid) {
                ui.separator();
                ui.label("Marker name");
                ui.text_edit_singleline(&mut m.name);
                ui.horizontal(|ui| {
                    for (i, c) in theme::MARKER_COLORS.iter().enumerate() {
                        let (r, resp) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::click());
                        ui.painter().rect_filled(r, 3.0, *c);
                        if m.color as usize == i {
                            ui.painter().rect_stroke(r, 3.0, Stroke::new(2.0, Color32::WHITE), StrokeKind::Outside);
                        }
                        if resp.clicked() {
                            m.color = i as u8;
                        }
                    }
                });
                if ui.button("Delete Marker").clicked() {
                    app.project.markers.retain(|m| m.id != mid);
                    app.sel_marker = None;
                    ui.close();
                }
            }
        ui.separator();
        if ui.button("Set In Point Here").clicked() {
            let out = app.project.work_area.map(|w| w.1).unwrap_or(app.project.duration()).max(app.playhead + 0.1);
            app.project.work_area = Some((app.playhead, out));
            ui.close();
        }
        if ui.button("Set Out Point Here").clicked() {
            let inn = app.project.work_area.map(|w| w.0).unwrap_or(0.0).min(app.playhead - 0.1).max(0.0);
            app.project.work_area = Some((inn, app.playhead));
            ui.close();
        }
        if ui.button("Clear In/Out").clicked() {
            app.project.work_area = None;
            ui.close();
        }
    });

    // ------------------------------------------------ active drags
    let pointer = ctx.pointer_interact_pos();
    let released = ctx.input(|i| i.pointer.any_released());
    app.tl.snap_line = None;
    if let (Some(drag), Some(pos)) = (app.tl.drag.clone(), pointer) {
        let mouse_t = g.t(pos.x);
        match drag {
            Drag::Scrub => app.seek(mouse_t.max(0.0)),
            Drag::Marker { id } => {
                let t = snap_time(app, &g, mouse_t.max(0.0), &[]);
                if let Some(m) = app.project.markers.iter_mut().find(|m| m.id == id) {
                    m.time = t;
                }
            }
            Drag::WorkIn => {
                if let Some((_, b)) = app.project.work_area {
                    let t = snap_time(app, &g, mouse_t, &[]).clamp(0.0, b - 0.05);
                    app.project.work_area = Some((t, b));
                }
            }
            Drag::WorkOut => {
                if let Some((a, _)) = app.project.work_area {
                    let t = snap_time(app, &g, mouse_t, &[]).max(a + 0.05);
                    app.project.work_area = Some((a, t));
                }
            }
            Drag::Move { primary, grab_t, origs, primary_row } => {
                let ids: Vec<Id> = origs.iter().map(|o| o.0).collect();
                let mut dt = mouse_t - grab_t;
                let min_start = origs.iter().map(|o| o.1).fold(f64::INFINITY, f64::min);
                dt = dt.max(-min_start);
                // snapping on the left and right edge of every moving clip
                let mut snapped = false;
                if app.tl.snapping {
                    let pts = snap_points(app, &ids);
                    let thr = 8.0 / g.zoom as f64;
                    let mut best: Option<(f64, f64)> = None;
                    for (id, s, _) in &origs {
                        let dur = app.project.clip(*id).map(|c| c.duration).unwrap_or(0.0);
                        for edge in [s + dt, s + dt + dur] {
                            for &p in &pts {
                                let d = p - edge;
                                if d.abs() < thr && best.map(|b| d.abs() < b.0.abs()).unwrap_or(true) {
                                    best = Some((d, p));
                                }
                            }
                        }
                    }
                    if let Some((d, p)) = best {
                        dt += d;
                        app.tl.snap_line = Some(p);
                        snapped = true;
                    }
                }
                dt = dt.max(-min_start);
                // a snapped edge stays exactly on its point (rounding to frames
                // would pull a right edge off it when a clip isn't whole frames long)
                if !snapped {
                    dt = app.project.settings.snap(dt);
                }
                let hovered_row = row_at(pos.y).map(|r| r as i64).unwrap_or(primary_row as i64);
                let off = hovered_row - primary_row as i64;
                let primary_kind = app.project.clip(primary).and_then(|c| app.project.track(c.track)).map(|t| t.kind);
                for (id, s, tr) in &origs {
                    let orig_row = row_rects.iter().position(|(t, _)| t.id == *tr);
                    let kind = row_rects.iter().find(|(t, _)| t.id == *tr).map(|(t, _)| t.kind);
                    let mut new_track = *tr;
                    if let (Some(or), Some(k)) = (orig_row, kind)
                        && Some(k) == primary_kind {
                            let nr = or as i64 + off;
                            if nr >= 0 && (nr as usize) < row_rects.len() {
                                let (cand, _) = &row_rects[nr as usize];
                                if cand.kind == k && !cand.locked {
                                    new_track = cand.id;
                                }
                            }
                        }
                    if let Some(c) = app.project.clip_mut(*id) {
                        c.start = (s + dt).max(0.0);
                        c.track = new_track;
                    }
                }
                ctx.set_cursor_icon(CursorIcon::Grabbing);
                if released {
                    let overlap = ids.iter().any(|id| {
                        app.project.clip(*id).map(|c| !app.project.is_free(c.track, c.start, c.end(), &ids)).unwrap_or(false)
                    });
                    let moved = origs.iter().any(|(id, s0, tr)| {
                        app.project.clip(*id).map(|c| (c.start - s0).abs() > 1e-9 || c.track != *tr).unwrap_or(false)
                    });
                    if overlap && moved {
                        let (track, t) = app.project.clip(primary).map(|c| (c.track, c.start)).unwrap_or((0, 0.0));
                        let pd = PendingDrop { src: DropSrc::Moved(origs.clone()), track, t, pos, hovered: None };
                        match preset_choice(app) {
                            Some(c) => resolve_drop(app, pd, c),
                            None => app.tl.pending_drop = Some(pd),
                        }
                    }
                }
            }
            Drag::Trim { left, grab_t, origs, ripple } => {
                let mut dt = mouse_t - grab_t;
                let ids: Vec<Id> = origs.iter().map(|o| o.id).collect();
                if app.tl.snapping
                    && let Some(o) = origs.first() {
                        let edge = if left { o.start + dt } else { o.end() + dt };
                        let pts = snap_points(app, &ids);
                        let thr = 8.0 / g.zoom as f64;
                        if let Some(p) = pts.iter().copied().filter(|p| (p - edge).abs() < thr).min_by(|a, b| (a - edge).abs().partial_cmp(&(b - edge).abs()).unwrap()) {
                            dt += p - edge;
                            app.tl.snap_line = Some(p);
                        }
                    }
                let fd = app.project.settings.frame_dur();
                let (mut lo, mut hi) = (f64::NEG_INFINITY, f64::INFINITY);
                for o in &origs {
                    let media_len = o.media_id().and_then(|m| app.project.media(m)).filter(|m| m.kind != MediaKind::Image).map(|m| m.duration);
                    if left {
                        hi = hi.min(o.duration - fd);
                        lo = lo.max(-o.start);
                        if media_len.is_some() && !o.reverse {
                            lo = lo.max(-o.source_in / o.speed);
                        }
                        let prev_end = app
                            .project
                            .clips
                            .iter()
                            .filter(|x| x.track == o.track && !ids.contains(&x.id) && x.end() <= o.start + TIME_EPS)
                            .map(|x| x.end())
                            .fold(0.0, f64::max);
                        lo = lo.max(prev_end - o.start);
                    } else {
                        lo = lo.max(fd - o.duration);
                        if let Some(len) = media_len {
                            hi = hi.min((len - o.source_in) / o.speed - o.duration);
                        }
                        if ripple.is_empty() {
                            let next_start = app
                                .project
                                .clips
                                .iter()
                                .filter(|x| x.track == o.track && !ids.contains(&x.id) && x.start >= o.end() - TIME_EPS)
                                .map(|x| x.start)
                                .fold(f64::INFINITY, f64::min);
                            hi = hi.min(next_start - o.end());
                        }
                    }
                }
                if lo > hi {
                    dt = 0.0;
                } else {
                    dt = app.project.settings.snap(dt.clamp(lo, hi)).clamp(lo, hi);
                }
                for o in &origs {
                    if let Some(c) = app.project.clip_mut(o.id) {
                        *c = o.clone();
                        if left {
                            c.start = o.start + dt;
                            c.duration = o.duration - dt;
                            if !o.reverse {
                                c.source_in = o.source_in + dt * o.speed;
                            }
                            c.shift_keys(-dt);
                        } else {
                            c.duration = o.duration + dt;
                            if o.reverse {
                                c.source_in = o.source_in;
                            }
                        }
                    }
                }
                for (id, s) in &ripple {
                    if let Some(c) = app.project.clip_mut(*id) {
                        c.start = s + dt;
                    }
                }
                ctx.set_cursor_icon(CursorIcon::ResizeHorizontal);
            }
            Drag::Marquee { start, add } => {
                let r = Rect::from_two_pos(start, pos);
                lane_p.rect_filled(r, 0.0, Color32::from_rgba_unmultiplied(56, 140, 255, 30));
                lane_p.rect_stroke(r, 0.0, Stroke::new(1.0, theme::accent()), StrokeKind::Inside);
                if released {
                    let hit: Vec<Id> = clip_rects.iter().filter(|(_, cr)| cr.intersects(r)).map(|(id, _)| *id).collect();
                    if !add {
                        app.selection.clear();
                    }
                    for id in hit {
                        if !app.selection.contains(&id) {
                            app.selection.push(id);
                        }
                    }
                }
            }
            Drag::Scrollbar { grab_x, scroll0 } => {
                let content = (app.project.duration() as f32 * g.zoom + lanes.width()).max(lanes.width());
                let k = content / lanes.width();
                app.tl.scroll = (scroll0 + (pos.x - grab_x) * k).max(0.0);
            }
        }
    }
    if released {
        app.tl.drag = None;
    }

    // ------------------------------------------------ library drops
    app.tl.hover_drop = None;
    if let Some(pos) = hover.filter(|p| lanes.contains(*p)) {
        if let Some(ri) = row_at(pos.y) {
            app.tl.hover_drop = Some((row_rects[ri].0.id, g.t(pos.x).max(0.0)));
        }
        if let Some(payload) = egui::DragAndDrop::payload::<Payload>(&ctx) {
            let below = row_rects.last().map(|(_, r)| pos.y > r.max.y + 1.0).unwrap_or(true);
            if below && app.config.edit.auto_add_tracks && matches!(*payload, Payload::Media(_) | Payload::Title(_) | Payload::Generator(_) | Payload::Particles(_) | Payload::Motion(_)) {
                new_track_drop(app, &ctx, &lane_p, &g, &row_rects, pos, &payload, released);
            } else {
                handle_drop(app, &ctx, &lane_p, &g, &row_rects, &clip_rects, pos, &payload, released);
            }
        }
    }

    if app.project.clips.is_empty() {
        let msg = if egui::DragAndDrop::payload::<Payload>(&ctx).is_some() { "Release on a track to place it here" } else { "Drag media, titles, effects or motion graphics here from the library above — or drop files from your file manager" };
        ui.painter_at(lanes).text(lanes.center(), egui::Align2::CENTER_CENTER, msg, egui::FontId::proportional(14.0), theme::text_dim());
    }

    // ------------------------------------------------ ruler, markers, playhead
    let rp = ui.painter_at(ruler);
    rp.rect_filled(ruler, 0.0, theme::bg0());
    {
        let t0 = g.t(ruler.min.x).max(0.0);
        let t1 = g.t(ruler.max.x);
        let mut t = (t0 / minor).floor() * minor;
        while t <= t1 {
            let x = g.x(t);
            let is_major = ((t / major).round() * major - t).abs() < minor * 0.25;
            let h = if is_major { 10.0 } else { 4.0 };
            rp.line_segment([pos2(x, ruler.max.y - h), pos2(x, ruler.max.y)], Stroke::new(1.0, theme::text_dim()));
            if is_major {
                rp.text(pos2(x + 3.0, ruler.min.y + 3.0), egui::Align2::LEFT_TOP, ruler_label(t, major, fps), egui::FontId::monospace(10.0), theme::text_dim());
            }
            t += minor;
        }
    }
    if let Some((a, b)) = app.project.work_area {
        let r = Rect::from_min_max(pos2(g.x(a), ruler.max.y - 6.0), pos2(g.x(b), ruler.max.y));
        rp.rect_filled(r, 0.0, theme::accent());
        for x in [g.x(a), g.x(b)] {
            rp.rect_filled(Rect::from_center_size(pos2(x, ruler.max.y - 6.0), vec2(4.0, 12.0)), 1.0, Color32::WHITE);
        }
    }
    for m in &app.project.markers {
        let x = g.x(m.time);
        let col = theme::MARKER_COLORS[m.color as usize % theme::MARKER_COLORS.len()];
        let pts = vec![pos2(x - 5.0, ruler.max.y - 14.0), pos2(x + 5.0, ruler.max.y - 14.0), pos2(x + 5.0, ruler.max.y - 6.0), pos2(x, ruler.max.y - 1.0), pos2(x - 5.0, ruler.max.y - 6.0)];
        let stroke = if app.sel_marker == Some(m.id) { Stroke::new(1.5, Color32::WHITE) } else { Stroke::NONE };
        rp.add(egui::Shape::convex_polygon(pts, col, stroke));
        lane_p.line_segment([pos2(x, lanes.min.y), pos2(x, lanes.max.y)], Stroke::new(1.0, col.gamma_multiply(0.35)));
        if hover.map(|h| (h.x - x).abs() < 6.0 && ruler.contains(h)).unwrap_or(false) {
            egui::Tooltip::always_open(ctx.clone(), ui.layer_id(), egui::Id::unique(("mk", m.id)), egui::PopupAnchor::Pointer).show(|ui| {
                ui.label(format!("{} — {}", m.name, app.project.settings.timecode(m.time)));
            });
        }
    }
    if let Some(s) = app.tl.snap_line {
        let x = g.x(s);
        lane_p.line_segment([pos2(x, lanes.min.y), pos2(x, lanes.max.y)], Stroke::new(1.0, Color32::from_rgb(255, 230, 80)));
    }
    // frames in the timeline cache
    super::tcache::ruler_band(app, &rp, ruler, |t| g.x(t));
    // recording from the microphone: the part recorded so far
    if let Some((_, a, b)) = app.recorder.recording_region(app.playhead) {
        let (xa, xb) = (g.x(a).max(lanes.min.x), g.x(b).min(lanes.max.x).max(g.x(a) + 2.0));
        let red = Color32::from_rgb(220, 50, 45);
        rp.rect_filled(Rect::from_min_max(pos2(xa, ruler.max.y - 6.0), pos2(xb, ruler.max.y)), 0.0, red);
        lane_p.rect_filled(Rect::from_min_max(pos2(xa, lanes.min.y), pos2(xb, lanes.max.y)), 0.0, red.gamma_multiply(0.12));
        lane_p.text(pos2(xa + 4.0, lanes.min.y + 4.0), egui::Align2::LEFT_TOP, "● REC", egui::FontId::proportional(12.0), red);
        ctx.request_repaint();
    }
    let px = g.x(app.playhead);
    if px >= lanes.min.x - 1.0 && px <= lanes.max.x + 1.0 {
        lane_p.line_segment([pos2(px, lanes.min.y), pos2(px, lanes.max.y)], Stroke::new(1.5, theme::PLAYHEAD));
        let head = vec![pos2(px - 6.0, ruler.min.y + 12.0), pos2(px + 6.0, ruler.min.y + 12.0), pos2(px + 6.0, ruler.max.y - 6.0), pos2(px, ruler.max.y), pos2(px - 6.0, ruler.max.y - 6.0)];
        rp.add(egui::Shape::convex_polygon(head, theme::PLAYHEAD, Stroke::NONE));
    }

    // ------------------------------------------------ headers
    let header_rect = Rect::from_min_max(pos2(body.min.x, lanes.min.y), pos2(lanes.min.x, lanes.max.y));
    painter.rect_filled(Rect::from_min_max(body.min, pos2(lanes.min.x, body.min.y + RULER_H)), 0.0, theme::bg0());
    painter.text(
        pos2(body.min.x + 10.0, body.min.y + RULER_H / 2.0),
        egui::Align2::LEFT_CENTER,
        app.project.settings.timecode(app.playhead),
        egui::FontId::monospace(13.0),
        theme::accent(),
    );
    let mut hui = ui.new_child(egui::UiBuilder::new().max_rect(header_rect));
    hui.set_clip_rect(header_rect);
    for (t, r) in &row_rects {
        let hr = Rect::from_min_max(pos2(body.min.x, r.min.y), pos2(lanes.min.x - 2.0, r.max.y));
        if hr.max.y < header_rect.min.y || hr.min.y > header_rect.max.y {
            continue;
        }
        track_header(app, &mut hui, t, hr);
    }

    // ------------------------------------------------ horizontal scrollbar
    let sb = Rect::from_min_max(pos2(lanes.min.x, lanes.max.y + 2.0), pos2(lanes.max.x, body.max.y - 1.0));
    let content = (app.project.duration() as f32 * g.zoom + lanes.width()).max(lanes.width());
    let thumb_w = (lanes.width() / content * sb.width()).max(30.0);
    let thumb_x = sb.min.x + app.tl.scroll / content * sb.width();
    let thumb = Rect::from_min_size(pos2(thumb_x, sb.min.y), vec2(thumb_w, sb.height()));
    painter.rect_filled(sb, 4.0, theme::bg0());
    let sresp = ui.interact(thumb, ui.scope_id().with("tl-sb"), Sense::drag());
    painter.rect_filled(thumb, 4.0, if sresp.hovered() || sresp.dragged() { theme::bg3() } else { theme::bg2() });
    if sresp.drag_started()
        && let Some(p) = sresp.interact_pointer_pos() {
            app.tl.drag = Some(Drag::Scrollbar { grab_x: p.x, scroll0: app.tl.scroll });
        }
    ui.allocate_rect(body, Sense::hover());
}

fn snap_points(app: &App, ignore: &[Id]) -> Vec<f64> {
    let mut v = vec![0.0, app.playhead];
    for c in &app.project.clips {
        if ignore.contains(&c.id) {
            continue;
        }
        v.push(c.start);
        v.push(c.end());
    }
    for m in &app.project.markers {
        v.push(m.time);
    }
    if let Some((a, b)) = app.project.work_area {
        v.push(a);
        v.push(b);
    }
    v
}

fn snap_time(app: &mut App, g: &Geo, t: f64, ignore: &[Id]) -> f64 {
    if !app.tl.snapping {
        return app.project.settings.snap(t);
    }
    let thr = 8.0 / g.zoom as f64;
    let pts = snap_points(app, ignore);
    if let Some(p) = pts.iter().copied().filter(|p| (p - t).abs() < thr).min_by(|a, b| (a - t).abs().partial_cmp(&(b - t).abs()).unwrap()) {
        app.tl.snap_line = Some(p);
        p
    } else {
        app.project.settings.snap(t)
    }
}

/// The start of a `dur`-long item dropped at `t`, snapped on whichever of
/// its two edges (left or right) is nearer a snap point.
fn snap_span(app: &mut App, g: &Geo, t: f64, dur: f64, ignore: &[Id]) -> f64 {
    if !app.tl.snapping {
        return app.project.settings.snap(t);
    }
    let thr = 8.0 / g.zoom as f64;
    let mut best: Option<(f64, f64)> = None;
    for p in snap_points(app, ignore) {
        for edge in [t, t + dur] {
            let d = p - edge;
            if d.abs() < thr && best.is_none_or(|b| d.abs() < b.0.abs()) {
                best = Some((d, p));
            }
        }
    }
    match best {
        Some((d, p)) => {
            app.tl.snap_line = Some(p);
            (t + d).max(0.0)
        }
        None => app.project.settings.snap(t),
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_drop(
    app: &mut App,
    ctx: &egui::Context,
    p: &egui::Painter,
    g: &Geo,
    rows: &[(Track, Rect)],
    clip_rects: &[(Id, Rect)],
    pos: Pos2,
    payload: &Payload,
    released: bool,
) {
    let Some((track, row)) = rows.iter().find(|(_, r)| pos.y >= r.min.y - 1.0 && pos.y < r.max.y + 1.0).cloned() else { return };
    let t = g.t(pos.x).max(0.0);
    let ghost = |p: &egui::Painter, row: Rect, a: f64, b: f64, ok: bool| {
        let r = Rect::from_min_max(pos2(g.x(a), row.min.y + 1.0), pos2(g.x(b), row.max.y - 1.0));
        let c = if ok { theme::accent() } else { Color32::from_rgb(220, 60, 60) };
        p.rect_filled(r, 4.0, c.gamma_multiply(0.35));
        p.rect_stroke(r, 4.0, Stroke::new(1.5, c), StrokeKind::Inside);
    };
    let hovered_clip = clip_rects.iter().find(|(_, r)| r.contains(pos)).map(|(id, _)| *id);
    match payload {
        Payload::Media(mid) => {
            let Some(m) = app.project.media(*mid).cloned() else { return };
            let ok = match track.kind {
                TrackKind::Video => true,
                TrackKind::Audio => m.has_audio,
            };
            let dur = media_duration(app, &m);
            let t = snap_span(app, g, t, dur, &[]);
            let busy = !app.project.is_free(track.id, t, t + dur, &[]);
            ghost(p, row, t, t + dur, ok && !track.locked);
            draw_ghost_thumb(app, ctx, p, g, row, t, &m);
            if m.has_video && m.has_audio && track.kind == TrackKind::Video
                && let Some(at) = app.project.paired_audio_track(track.id)
                    && let Some((_, ar)) = rows.iter().find(|(tt, _)| tt.id == at) {
                        ghost(p, *ar, t, t + dur, true);
                    }
            drop_label(p, row, g.x(t), &app.project.settings.timecode(t), busy);
            if released && ok {
                let busy_any = busy
                    || (m.has_audio && track.kind == TrackKind::Video
                        && app.project.paired_audio_track(track.id).map(|at| !app.project.is_free(at, t, t + dur, &[])).unwrap_or(false));
                let pd = PendingDrop { src: DropSrc::Media(*mid), track: track.id, t, pos, hovered: hovered_clip };
                finish_library_drop(app, pd, busy_any);
            }
        }
        Payload::Title(i) | Payload::Generator(i) | Payload::Particles(i) | Payload::Motion(i) => {
            let ok = track.kind == TrackKind::Video && !track.locked;
            let dur = match payload {
                Payload::Title(_) => app.config.edit.title_duration,
                Payload::Particles(_) => 6.0f64.max(app.config.edit.title_duration),
                Payload::Motion(_) => src_duration(app, &DropSrc::Motion(*i)),
                _ => app.config.edit.image_duration,
            };
            let t = snap_span(app, g, t, dur, &[]);
            let busy = !app.project.is_free(track.id, t, t + dur, &[]);
            ghost(p, row, t, t + dur, ok);
            drop_label(p, row, g.x(t), &app.project.settings.timecode(t), busy);
            if released && ok {
                let src = match payload {
                    Payload::Title(_) => DropSrc::Title(*i),
                    Payload::Particles(_) => DropSrc::Particles(*i),
                    Payload::Motion(_) => DropSrc::Motion(*i),
                    _ => DropSrc::Generator(*i),
                };
                let pd = PendingDrop { src, track: track.id, t, pos, hovered: hovered_clip };
                finish_library_drop(app, pd, busy);
            }
        }
        Payload::Stock(i) => {
            let Some(item) = app.stock.items.get(*i).cloned() else { return };
            let audio = item.kind == crate::stock::Kind::Audio;
            let ok = !track.locked && (track.kind == TrackKind::Video) != audio;
            let dur = if item.kind == crate::stock::Kind::Photo { app.config.edit.image_duration } else { item.duration.max(1.0) };
            let t = snap_span(app, g, t, dur, &[]);
            ghost(p, row, t, t + dur, ok);
            let msg = if ok { format!("⬇ {}", app.project.settings.timecode(t)) } else if audio { "audio needs an audio track".into() } else { "needs a video track".into() };
            drop_label(p, row, g.x(t), &msg, false);
            if released && ok {
                super::stock::fetch(app, ctx, *i, Some((track.id, t)), false);
            }
        }
        Payload::Effect(k) => {
            if let Some(id) = hovered_clip
                && let Some((_, r)) = clip_rects.iter().find(|(c, _)| *c == id) {
                    let ok = track.kind == TrackKind::Video;
                    p.rect_stroke(*r, 4.0, Stroke::new(2.5, if ok { theme::ORANGE } else { Color32::RED }), StrokeKind::Inside);
                    if ok {
                        p.text(r.center(), egui::Align2::CENTER_CENTER, format!("+ {}", k.label()), egui::FontId::proportional(12.0), Color32::WHITE);
                    }
                    if released && ok {
                        app.apply_effect(*k, Some(id));
                    }
                }
        }
        Payload::EffectPreset(ei) => {
            if let Some(id) = hovered_clip
                && let Some((_, r)) = clip_rects.iter().find(|(c, _)| *c == id) {
                    let ok = track.kind == TrackKind::Video;
                    p.rect_stroke(*r, 4.0, Stroke::new(2.5, if ok { theme::ORANGE } else { Color32::RED }), StrokeKind::Inside);
                    if let Some((name, _)) = app.config.effect_presets.get(*ei).filter(|_| ok) {
                        p.text(r.center(), egui::Align2::CENTER_CENTER, format!("+ {name}"), egui::FontId::proportional(12.0), Color32::WHITE);
                    }
                    if released && ok {
                        app.apply_effect_preset(*ei, id);
                    }
                }
        }
        Payload::Look(_) | Payload::Animation(_) | Payload::Ofx(_) => {
            if let Some(id) = hovered_clip
                && let Some((_, r)) = clip_rects.iter().find(|(c, _)| *c == id) {
                    let ok = track.kind == TrackKind::Video;
                    p.rect_stroke(*r, 4.0, Stroke::new(2.5, if ok { theme::ORANGE } else { Color32::RED }), StrokeKind::Inside);
                    let name = match payload {
                        Payload::Look(i) => crate::effects_pro::looks().get(*i).map(|l| l.0.to_string()).unwrap_or_default(),
                        Payload::Animation(i) => crate::animations::PRESETS.get(*i).map(|p| p.name.to_string()).unwrap_or_default(),
                        Payload::Ofx(i) => crate::ofx::plugins().get(*i).map(|p| p.label.clone()).unwrap_or_default(),
                        _ => String::new(),
                    };
                    if ok {
                        p.text(r.center(), egui::Align2::CENTER_CENTER, format!("+ {name}"), egui::FontId::proportional(12.0), Color32::WHITE);
                    }
                    if released && ok {
                        match payload {
                            Payload::Look(i) => app.apply_look(*i, id),
                            Payload::Animation(i) => app.apply_animation(*i, id),
                            Payload::Ofx(i) => app.apply_ofx(*i, id),
                            _ => {}
                        }
                    }
                }
        }
        Payload::CustomTransition(ci) => {
            if let Some(id) = hovered_clip
                && let Some((_, r)) = clip_rects.iter().find(|(c, _)| *c == id) {
                    let at_start = pos.x < r.center().x;
                    let edge = if at_start {
                        Rect::from_min_max(r.min, pos2((r.min.x + 40.0).min(r.max.x), r.max.y))
                    } else {
                        Rect::from_min_max(pos2((r.max.x - 40.0).max(r.min.x), r.min.y), r.max)
                    };
                    p.rect_filled(edge, 4.0, theme::ORANGE.gamma_multiply(0.5));
                    if released {
                        app.apply_custom_transition(*ci, id, at_start);
                    }
                }
        }
        Payload::Transition(k) => {
            if let Some(id) = hovered_clip
                && let Some((_, r)) = clip_rects.iter().find(|(c, _)| *c == id) {
                    let at_start = pos.x < r.center().x;
                    let edge = if at_start {
                        Rect::from_min_max(r.min, pos2((r.min.x + 40.0).min(r.max.x), r.max.y))
                    } else {
                        Rect::from_min_max(pos2((r.max.x - 40.0).max(r.min.x), r.min.y), r.max)
                    };
                    p.rect_filled(edge, 4.0, theme::ORANGE.gamma_multiply(0.5));
                    p.text(edge.center(), egui::Align2::CENTER_CENTER, if at_start { "IN" } else { "OUT" }, egui::FontId::proportional(11.0), Color32::WHITE);
                    if released {
                        let kind: TransitionKind = *k;
                        app.apply_transition(kind, id, at_start);
                    }
                }
        }
    }
    ctx.set_cursor_icon(CursorIcon::Copy);
}

#[allow(clippy::too_many_arguments)]
fn draw_clip(app: &mut App, ctx: &egui::Context, p: &egui::Painter, c: &Clip, track: &Track, r: Rect, selected: bool, g: &Geo) {
    let kind_col = clip_color(app, c);
    let lab = label_color(c.label);
    // a colour label paints the clip's header and tints its body
    let base = lab.unwrap_or(kind_col);
    let vis = r.intersect(g.lanes);
    let cp = p.with_clip_rect(vis);
    let body_col = match lab {
        Some(l) => lerp_color(kind_col, l, 0.45).gamma_multiply(0.6),
        None => kind_col.gamma_multiply(0.55),
    };
    cp.rect_filled(r, 5.0, body_col);
    let head = Rect::from_min_max(r.min, pos2(r.max.x, r.min.y + 16.0));
    cp.rect_filled(head, egui::CornerRadius { nw: 5, ne: 5, sw: 0, se: 0 }, base);
    let head_ink = if lab.is_some() { ink_on(base) } else { Color32::WHITE };

    let body = Rect::from_min_max(pos2(r.min.x, head.max.y), r.max);
    let is_audio_track = track.kind == TrackKind::Audio;
    let media = c.media_id().and_then(|id| app.project.media(id)).cloned();

    // filmstrip
    if let (Some(m), false) = (&media, is_audio_track) {
        let n = library::thumb_count(app, m.id);
        if n > 0 && body.height() > 12.0 {
            let th = body.height();
            let aspect = m.width as f32 / m.height.max(1) as f32;
            let tw = (th * aspect).max(8.0);
            let mut x = r.min.x.max(vis.min.x - ((vis.min.x - r.min.x) % tw));
            while x < r.max.x.min(vis.max.x) {
                let t_tl = g.t(x + tw / 2.0);
                let src = c.source_time(t_tl.clamp(c.start, c.end()));
                let idx = if m.kind == MediaKind::Image { 0 } else { ((src / m.duration.max(0.01)) * n as f64).floor().clamp(0.0, (n - 1) as f64) as usize };
                if let Some((tex, _)) = library::thumb_texture(app, ctx, m.id, idx) {
                    let tr = Rect::from_min_size(pos2(x, body.min.y), vec2(tw, th));
                    cp.image(tex, tr, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::from_white_alpha(230));
                }
                x += tw;
            }
        }
    }
    // waveform
    if let (Some(m), true, true) = (&media, is_audio_track, app.config.audio.show_waveforms) {
        let peaks = app.store.map.read().get(&m.id).and_then(|d| d.peaks.clone());
        if let Some(peaks) = peaks {
            let mid = body.center().y;
            let h = body.height() * 0.48;
            let x_from = vis.min.x.max(r.min.x) as i32;
            let x_to = vis.max.x.min(r.max.x) as i32;
            let wave_col = Color32::from_rgb(140, 230, 180);
            for xi in x_from..x_to {
                let ta = g.t(xi as f32);
                let tb = g.t(xi as f32 + 1.0);
                let sa = c.source_time(ta);
                let sb = c.source_time(tb);
                let (s0, s1) = if sa <= sb { (sa, sb) } else { (sb, sa) };
                let i0 = (s0 * PEAKS_PER_SEC).max(0.0) as usize;
                let i1 = ((s1 * PEAKS_PER_SEC).ceil() as usize).max(i0 + 1).min(peaks.len());
                if i0 >= peaks.len() {
                    continue;
                }
                let (mut mn, mut mx) = (0f32, 0f32);
                for pk in &peaks[i0..i1] {
                    mn = mn.min(pk[0]);
                    mx = mx.max(pk[1]);
                }
                let local = (ta - c.start).clamp(0.0, c.duration);
                let gain = db_to_gain(c.audio.volume.eval(local)).min(2.0);
                let x = xi as f32;
                cp.line_segment([pos2(x, mid - mx * h * gain), pos2(x, mid - mn * h * gain)], Stroke::new(1.0, wave_col));
            }
            // fades
            let fs = Stroke::new(1.5, Color32::from_rgb(255, 220, 120));
            if c.audio.fade_in > 0.0 {
                cp.line_segment([pos2(r.min.x, body.max.y), pos2(g.x(c.start + c.audio.fade_in), body.min.y)], fs);
            }
            if c.audio.fade_out > 0.0 {
                cp.line_segment([pos2(g.x(c.end() - c.audio.fade_out), body.min.y), pos2(r.max.x, body.max.y)], fs);
            }
        }
    }
    // source preview for non-media
    match &c.source {
        ClipSource::Title(td) => {
            cp.text(
                body.left_center() + vec2(6.0, 0.0),
                egui::Align2::LEFT_CENTER,
                td.text.lines().next().unwrap_or(""),
                egui::FontId::proportional(13.0),
                Color32::from_white_alpha(200),
            );
        }
        ClipSource::Color(col) => {
            cp.rect_filled(body.shrink(3.0), 3.0, theme::rgba(*col));
        }
        ClipSource::Gradient { a, b, .. } => {
            let bl = body.shrink(3.0);
            let mid = pos2(bl.center().x, bl.max.y);
            cp.rect_filled(Rect::from_min_max(bl.min, mid), 3.0, theme::rgba(*a));
            cp.rect_filled(Rect::from_min_max(pos2(bl.center().x, bl.min.y), bl.max), 3.0, theme::rgba(*b));
        }
        _ => {}
    }

    // label
    let mut label = c.name.clone();
    if c.speed != 1.0 {
        label = format!("{label}  ⏩{:.0}%", c.speed * 100.0);
    }
    if c.reverse {
        label = format!("{label} ↺");
    }
    let tx = r.min.x.max(g.lanes.min.x) + 5.0;
    let mut lx = tx;
    if c.link.is_some() {
        cp.text(pos2(lx, head.center().y), egui::Align2::LEFT_CENTER, "🔗", egui::FontId::proportional(10.0), Color32::WHITE);
        lx += 14.0;
    }
    // badges: effects (with how many) and motion-tracking data
    let badge = |lx: &mut f32, text: String, fill: Color32| {
        let w = 8.0 + text.chars().count() as f32 * 6.0;
        let br = Rect::from_min_size(pos2(*lx, head.min.y + 2.0), vec2(w, 12.0));
        cp.rect_filled(br, 3.0, fill);
        // outlined so it still stands out on a header of the same colour label
        cp.rect_stroke(br, 3.0, Stroke::new(1.0, Color32::from_black_alpha(140)), StrokeKind::Inside);
        cp.text(br.center(), egui::Align2::CENTER_CENTER, text, egui::FontId::proportional(9.5), Color32::BLACK);
        *lx += w + 4.0;
    };
    let n_fx = if is_audio_track { c.audio_fx.len() } else { c.effects.len() };
    if n_fx > 0 {
        badge(&mut lx, if n_fx > 1 { format!("fx {n_fx}") } else { "fx".into() }, theme::ORANGE);
    }
    let n_trk = c.trackers.iter().filter(|t| !t.points.is_empty()).count();
    if n_trk > 0 && !is_audio_track {
        badge(&mut lx, if n_trk > 1 { format!("track {n_trk}") } else { "track".into() }, Color32::from_rgb(240, 220, 80));
    }
    // track mattes: the clip cut by the track above, and the clip used as its matte
    if c.matte != crate::model::MatteMode::None && !is_audio_track {
        let br = Rect::from_min_size(pos2(lx, head.min.y + 2.0), vec2(40.0, 12.0));
        cp.rect_filled(br, 3.0, Color32::from_rgb(90, 200, 230));
        cp.text(br.center(), egui::Align2::CENTER_CENTER, "◐ matte", egui::FontId::proportional(9.5), Color32::BLACK);
        lx += 44.0;
    }
    let used_as_matte = {
        let vids: Vec<crate::model::Id> = app.project.video_tracks().map(|t| t.id).collect();
        !is_audio_track && vids.iter().position(|&id| id == c.track).filter(|&i| i > 0).is_some_and(|i| {
            app.project.clips.iter().any(|o| o.track == vids[i - 1] && o.matte != crate::model::MatteMode::None && !o.disabled && o.start < c.end() && c.start < o.end())
        })
    };
    if used_as_matte {
        let br = Rect::from_min_size(pos2(lx, head.min.y + 2.0), vec2(78.0, 12.0));
        cp.rect_filled(br, 3.0, Color32::from_rgb(90, 200, 230));
        cp.text(br.center(), egui::Align2::CENTER_CENTER, "used as matte", egui::FontId::proportional(9.5), Color32::BLACK);
        lx += 82.0;
    }
    cp.text(pos2(lx, head.center().y), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(11.5), head_ink);
    if let Some(l) = lab {
        // a band down the left edge, readable even on short or narrow clips
        let band = Rect::from_min_size(pos2(r.min.x, head.max.y), vec2(5.0_f32.min(r.width() * 0.3), (r.max.y - head.max.y).max(0.0)));
        cp.rect_filled(band, egui::CornerRadius { nw: 0, ne: 0, sw: 5, se: 0 }, l);
    }

    if c.disabled {
        cp.rect_filled(r, 5.0, Color32::from_black_alpha(150));
        cp.text(r.center(), egui::Align2::CENTER_CENTER, "disabled", egui::FontId::proportional(11.0), theme::text_dim());
    }
    if c.audio.muted && is_audio_track {
        cp.text(pos2(r.max.x - 14.0, head.center().y), egui::Align2::CENTER_CENTER, "🔇", egui::FontId::proportional(11.0), Color32::WHITE);
    }
    let stroke = match (selected, lab) {
        (true, _) => Stroke::new(2.0, Color32::WHITE),
        (false, Some(l)) => Stroke::new(1.5, l),
        (false, None) => Stroke::new(1.0, Color32::from_black_alpha(160)),
    };
    cp.rect_stroke(r, 5.0, stroke, StrokeKind::Inside);
    // trim handles
    if selected && r.width() > 24.0 {
        for x in [r.min.x + 3.0, r.max.x - 3.0] {
            cp.line_segment([pos2(x, r.min.y + 18.0), pos2(x, r.max.y - 4.0)], Stroke::new(2.0, Color32::WHITE));
        }
    }
}

fn track_header(app: &mut App, ui: &mut egui::Ui, t: &Track, r: Rect) {
    let selected = app.selected_tracks.contains(&t.id);
    // whole header is a click target for selecting the track (widgets on top win)
    let hresp = ui.interact(r, ui.scope_id().with(("trk-hdr", t.id)), Sense::click());
    if hresp.clicked() {
        let add = ui.input(|i| i.modifiers.command || i.modifiers.shift);
        if add {
            if let Some(i) = app.selected_tracks.iter().position(|x| *x == t.id) {
                app.selected_tracks.remove(i);
            } else {
                app.selected_tracks.push(t.id);
            }
        } else {
            app.selected_tracks = vec![t.id];
            app.selection.clear();
            app.sel_transition = None;
        }
    }
    if hresp.secondary_clicked() && !selected {
        app.selected_tracks = vec![t.id];
    }
    hresp.context_menu(|ui| track_menu(app, ui, t));
    let p = ui.painter();
    p.rect_filled(r, 0.0, if selected { theme::accent_dim().gamma_multiply(0.55) } else { theme::bg2() });
    let tlab = label_color(t.color);
    if let Some(l) = tlab {
        // tint the header and put a wide band on its right edge
        p.rect_filled(r, 0.0, l.gamma_multiply(if selected { 0.12 } else { 0.22 }));
        p.rect_filled(Rect::from_min_size(pos2(r.max.x - 5.0, r.min.y), vec2(5.0, r.height())), 0.0, l);
    }
    if selected {
        p.rect_stroke(r.shrink(0.5), 0.0, Stroke::new(1.0, theme::accent()), StrokeKind::Inside);
    }
    if t.kind == TrackKind::Audio && app.config.audio.meters_in_headers {
        let pk = app.audio.track_peak(t.id);
        let mr = Rect::from_min_max(pos2(r.max.x - 12.0, r.min.y + 4.0), pos2(r.max.x - 6.0, r.max.y - 4.0));
        p.rect_filled(mr, 1.0, theme::bg0());
        let lvl = pk[0].max(pk[1]);
        let db = 20.0 * lvl.max(1e-5).log10();
        let k = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
        let col = if db > -3.0 { Color32::from_rgb(240, 70, 60) } else if db > -12.0 { Color32::from_rgb(240, 200, 60) } else { Color32::from_rgb(70, 200, 110) };
        p.rect_filled(Rect::from_min_max(pos2(mr.min.x, mr.max.y - k * mr.height()), mr.max), 1.0, col);
    }
    if !t.effects.is_empty() || !t.audio_fx.is_empty() {
        p.text(pos2(r.max.x - 18.0, r.min.y + 10.0), egui::Align2::RIGHT_CENTER, "fx", egui::FontId::proportional(10.0), theme::ORANGE);
    }
    let strip = Rect::from_min_size(r.min, vec2(4.0, r.height()));
    p.rect_filled(strip, 0.0, if t.kind == TrackKind::Video { theme::CLIP_VIDEO } else { theme::CLIP_AUDIO });
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink2(vec2(8.0, 4.0)).translate(vec2(4.0, 0.0))));
    child.horizontal(|ui| {
        let renaming = app.tl.renaming.as_ref().map(|(id, _)| *id == t.id).unwrap_or(false);
        if renaming {
            let mut done = false;
            if let Some((_, buf)) = app.tl.renaming.as_mut() {
                let resp = ui.add(egui::TextEdit::singleline(buf).desired_width(80.0));
                resp.request_focus();
                if resp.lost_focus() {
                    done = true;
                }
            }
            if done
                && let Some((id, name)) = app.tl.renaming.take()
                    && let Some(tr) = app.project.track_mut(id) {
                        tr.name = name;
                    }
        } else {
            let lr = ui.add(egui::Label::new(RichText::new(&t.name).strong().size(12.0)).truncate().sense(Sense::click()));
            if lr.double_clicked() {
                app.tl.renaming = Some((t.id, t.name.clone()));
            }
            lr.context_menu(|ui| track_menu(app, ui, t));
        }
    });
    let by = r.max.y - 24.0;
    let mut bui = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(pos2(r.min.x + 8.0, by.max(r.min.y + 18.0)), r.max)));
    bui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let Some(tr) = app.project.track_mut(t.id) else { return };
        let (on, off, tip) = if tr.kind == TrackKind::Video { ("👁", "🚫", "Show / hide track") } else { ("🔊", "🔇", "Mute track") };
        if ui.add(egui::Button::new(if tr.muted { off } else { on }).small().selected(tr.muted)).on_hover_text(tip).clicked() {
            tr.muted = !tr.muted;
        }
        if ui.add(egui::Button::new(if tr.locked { "🔒" } else { "🔓" }).small().selected(tr.locked)).on_hover_text("Lock track").clicked() {
            tr.locked = !tr.locked;
        }
        if tr.kind == TrackKind::Audio {
            if ui.add(egui::Button::new("S").small().selected(tr.solo)).on_hover_text("Solo").clicked() {
                tr.solo = !tr.solo;
            }
            ui.add(egui::DragValue::new(&mut tr.volume_db).range(-60.0..=12.0).speed(0.2).suffix("dB").max_decimals(1)).on_hover_text("Track volume");
        }
    });
}

/// Right-click menu of a track header.
fn track_menu(app: &mut App, ui: &mut egui::Ui, t: &Track) {
    let id = t.id;
    let video = t.kind == TrackKind::Video;
    let kind_name = if video { "Video" } else { "Audio" };
    ui.label(RichText::new(&t.name).strong());
    ui.separator();
    if ui.button("✏ Rename…").clicked() {
        app.tl.renaming = Some((id, t.name.clone()));
        ui.close();
    }
    ui.menu_button("➕ Add Track", |ui| {
        if ui.button(format!("{kind_name} track above")).clicked() {
            let n = app.project.insert_track_near(id, t.kind, true);
            app.selected_tracks = vec![n];
            ui.close();
        }
        if ui.button(format!("{kind_name} track below")).clicked() {
            let n = app.project.insert_track_near(id, t.kind, false);
            app.selected_tracks = vec![n];
            ui.close();
        }
        ui.separator();
        if ui.button("Video track (top)").clicked() {
            app.project.add_track(TrackKind::Video);
            ui.close();
        }
        if ui.button("Audio track (bottom)").clicked() {
            app.project.add_track(TrackKind::Audio);
            ui.close();
        }
    });
    if ui.button("⧉ Duplicate Track (with clips)").clicked() {
        if let Some(n) = app.project.duplicate_track(id) {
            app.selected_tracks = vec![n];
        }
        ui.close();
    }
    ui.horizontal(|ui| {
        if ui.button("⬆ Move Up").clicked() && !app.project.move_track(id, true) {
            app.notify("Already the top track of its kind");
        }
        if ui.button("⬇ Move Down").clicked() && !app.project.move_track(id, false) {
            app.notify("Already the bottom track of its kind");
        }
    });
    ui.separator();
    let Some(tr) = app.project.track_mut(id) else { return };
    ui.checkbox(&mut tr.muted, if video { "Hide track" } else { "Mute track" });
    ui.checkbox(&mut tr.locked, "Lock track");
    if !video {
        ui.checkbox(&mut tr.solo, "Solo");
    }
    ui.menu_button("🎨 Colour", |ui| {
        const NAMES: [&str; 8] = ["None", "Red", "Orange", "Yellow", "Green", "Blue", "Purple", "Pink"];
        for (i, name) in NAMES.iter().enumerate() {
            let c = theme::LABELS[i];
            let text = if c == Color32::TRANSPARENT { RichText::new(*name) } else { RichText::new(format!("■ {name}")).color(c) };
            if ui.selectable_label(tr.color as usize == i, text).clicked() {
                tr.color = i as u8;
                ui.close();
            }
        }
    });
    ui.menu_button("↕ Height", |ui| {
        for (name, h) in [("Small", 36.0), ("Medium", 56.0), ("Large", 84.0), ("Huge", 120.0)] {
            if ui.selectable_label((tr.height - h).abs() < 0.5, name).clicked() {
                tr.height = h;
                ui.close();
            }
        }
    });
    if video {
        ui.menu_button("◩ Blend Mode", |ui| {
            for m in crate::img::BlendMode::ALL {
                if ui.selectable_label(tr.blend == m, m.label()).clicked() {
                    tr.blend = m;
                    ui.close();
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label("Opacity");
            ui.add(egui::Slider::new(&mut tr.opacity, 0.0..=100.0).suffix(" %"));
        });
    } else {
        ui.horizontal(|ui| {
            ui.label("Volume");
            ui.add(egui::Slider::new(&mut tr.volume_db, -60.0..=12.0).suffix(" dB"));
        });
    }
    if ui.button(if video { "✨ Track Effects…" } else { "✨ Track Audio Effects…" }).on_hover_text("Effects on the whole track, in Properties").clicked() {
        app.selected_tracks = vec![id];
        app.selection.clear();
        super::dock::set_visible(app, super::dock::Pane::Properties, true);
        ui.close();
    }
    ui.separator();
    let clips: Vec<Id> = app.project.clips.iter().filter(|c| c.track == id).map(|c| c.id).collect();
    if ui.add_enabled(!clips.is_empty(), egui::Button::new(format!("Select All Clips on Track ({})", clips.len()))).clicked() {
        app.selection = clips.clone();
        ui.close();
    }
    if ui.add_enabled(!clips.is_empty() && !t.locked, egui::Button::new("Delete All Clips on Track")).clicked() {
        app.project.clips.retain(|c| c.track != id);
        app.selection.retain(|s| !clips.contains(s));
        ui.close();
    }
    let same_kind = app.project.tracks.iter().filter(|x| x.kind == t.kind).count();
    if ui.add_enabled(same_kind > 1, egui::Button::new(RichText::new("🗑 Delete Track").color(Color32::from_rgb(240, 110, 100)))).on_disabled_hover_text("A project keeps at least one track of each kind").clicked() {
        app.project.remove_track(id);
        app.selection.retain(|s| app.project.clip(*s).is_some());
        app.selected_tracks.retain(|s| *s != id);
        ui.close();
    }
}

fn clip_menu(app: &mut App, ui: &mut egui::Ui, id: Id) {
    if ui.button("Split at Playhead").clicked() {
        app.split_at_playhead();
        ui.close();
    }
    if ui.button("Copy").clicked() {
        app.copy();
        ui.close();
    }
    if ui.button("Cut").clicked() {
        app.cut();
        ui.close();
    }
    if ui.button("Duplicate").clicked() {
        app.duplicate();
        ui.close();
    }
    ui.separator();
    if ui.button("Delete").clicked() {
        app.delete_selection(false);
        ui.close();
    }
    if ui.button("Ripple Delete").clicked() {
        app.delete_selection(true);
        ui.close();
    }
    ui.separator();
    ui.menu_button("Speed", |ui| {
        for s in [0.25, 0.5, 0.75, 1.0, 1.5, 2.0, 4.0, 8.0] {
            if ui.button(format!("{:.0}%", s * 100.0)).clicked() {
                let ids = app.selection.clone();
                app.set_speed(&ids, s);
                ui.close();
            }
        }
        if ui.button("Custom…").clicked() {
            app.dialogs.speed_value = app.project.clip(id).map(|c| c.speed * 100.0).unwrap_or(100.0);
            app.dialogs.speed = true;
            ui.close();
        }
    });
    let (rev, dis, linked) = app.project.clip(id).map(|c| (c.reverse, c.disabled, c.link.is_some())).unwrap_or_default();
    if ui.button(if rev { "Play Forward" } else { "Reverse" }).clicked() {
        for s in app.selection.clone() {
            if let Some(c) = app.project.clip_mut(s) {
                c.reverse = !rev;
            }
        }
        ui.close();
    }
    if ui.button(if dis { "Enable Clip" } else { "Disable Clip" }).clicked() {
        for s in app.selection.clone() {
            if let Some(c) = app.project.clip_mut(s) {
                c.disabled = !dis;
            }
        }
        ui.close();
    }
    if linked && ui.button("Unlink Audio / Video").clicked() {
        for g in app.project.linked_group(id) {
            if let Some(c) = app.project.clip_mut(g) {
                c.link = None;
            }
        }
        ui.close();
    }
    ui.menu_button("Label Color", |ui| {
        ui.horizontal(|ui| {
            for (i, col) in theme::LABELS.iter().enumerate() {
                let (r, resp) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::click());
                if i == 0 {
                    ui.painter().rect_stroke(r, 3.0, Stroke::new(1.0, theme::text_dim()), StrokeKind::Inside);
                } else {
                    ui.painter().rect_filled(r, 3.0, *col);
                }
                if resp.clicked() {
                    for s in app.selection.clone() {
                        if let Some(c) = app.project.clip_mut(s) {
                            c.label = i as u8;
                        }
                    }
                    ui.close();
                }
            }
        });
    });
    ui.separator();
    if ui.button("Remove Effects").clicked() {
        for s in app.selection.clone() {
            if let Some(c) = app.project.clip_mut(s) {
                c.effects.clear();
            }
        }
        ui.close();
    }
    if ui.button("Remove Transitions").clicked() {
        for s in app.selection.clone() {
            if let Some(c) = app.project.clip_mut(s) {
                c.transition_in = None;
                c.transition_out = None;
            }
        }
        ui.close();
    }
    if ui.button("Properties…").clicked() {
        super::dock::set_visible(app, super::dock::Pane::Properties, true);
        ui.close();
    }
}

fn toolbar(app: &mut App, ui: &mut egui::Ui) {
    egui::Frame::new().fill(theme::bg2()).inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
        ui.horizontal(|ui| {
            let b = |ui: &mut egui::Ui, s: &str, tip: &str| ui.add(egui::Button::new(RichText::new(s).size(15.0)).min_size(vec2(30.0, 26.0))).on_hover_text(tip).clicked();
            if b(ui, "↺", "Undo (Ctrl+Z)") {
                app.undo();
            }
            if b(ui, "↻", "Redo (Ctrl+Shift+Z)") {
                app.redo();
            }
            ui.separator();
            if b(ui, "✂", "Split at playhead (S)") {
                app.split_at_playhead();
            }
            if b(ui, "🗑", "Delete (Del)") {
                app.delete_selection(false);
            }
            if b(ui, "🗑⏪", "Ripple delete (Shift+Del)") {
                app.delete_selection(true);
            }
            if b(ui, "⏩", "Speed / duration…") && !app.selection.is_empty() {
                app.dialogs.speed_value = app.selected_clip().map(|c| c.speed * 100.0).unwrap_or(100.0);
                app.dialogs.speed = true;
            }
            if b(ui, "T+", "Add a title at the playhead") {
                let t = app.playhead;
                library::add_title(app, 0, None, t);
            }
            if b(ui, "🚩", "Add marker (M)") {
                app.add_marker();
            }
            let rec = app.recorder.is_recording();
            let mic = if rec { RichText::new("🎙").size(15.0).color(Color32::from_rgb(235, 60, 50)) } else { RichText::new("🎙").size(15.0) };
            if ui.add(egui::Button::new(mic).frame(false)).on_hover_text(if rec { "Stop recording (Alt+R)" } else { "Record audio from a microphone at the playhead (Alt+R)" }).clicked() {
                if rec { super::recorder::toggle(app) } else { app.recorder.open = true }
            }
            super::tcache::toolbar(app, ui);
            ui.separator();
            ui.toggle_value(&mut app.tl.snapping, RichText::new("📌 Snap").size(13.0)).on_hover_text("Snap to edit points, markers and playhead (N)");
            ui.toggle_value(&mut app.tl.ripple, RichText::new("↪ Ripple").size(13.0)).on_hover_text("Ripple trimming shifts later clips");
            ui.toggle_value(&mut app.config.audio.scrub_audio, RichText::new("🔊 Scrub").size(13.0)).on_hover_text("Hear the audio while dragging the playhead");
            ui.separator();
            if b(ui, "➕V", "Add video track") {
                app.project.add_track(TrackKind::Video);
            }
            if b(ui, "➕A", "Add audio track") {
                app.project.add_track(TrackKind::Audio);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                super::windows::undock_button(ui, &mut app.config.ui.undock_timeline, "timeline");
                if ui.button("Fit").on_hover_text("Zoom to fit (\\)").clicked() {
                    app.tl.fit_pending = true;
                }
                let mut z = app.tl.zoom.ln();
                if ui.add(egui::Slider::new(&mut z, 2f32.ln()..=2000f32.ln()).show_value(false)).changed() {
                    app.tl.zoom = z.exp();
                }
                ui.label("🔍");
                ui.checkbox(&mut app.tl.follow, "Follow").on_hover_text("Scroll to keep the playhead visible during playback");
            });
        });
    });
}

// ------------------------------------------------------------------ drop resolution

fn media_duration(app: &App, m: &MediaItem) -> f64 {
    if m.kind == MediaKind::Image { app.config.edit.image_duration } else { m.duration }
}

fn preset_choice(app: &App) -> Option<DropChoice> {
    match app.config.edit.drop_behavior {
        crate::config::DropBehavior::Ask => None,
        crate::config::DropBehavior::Overwrite => Some(DropChoice::Overwrite),
        crate::config::DropBehavior::Insert => Some(DropChoice::Insert),
        crate::config::DropBehavior::InsertAll => Some(DropChoice::InsertAll),
    }
}

fn finish_library_drop(app: &mut App, pd: PendingDrop, busy: bool) {
    if !busy {
        resolve_drop(app, pd, DropChoice::Overwrite);
    } else {
        match preset_choice(app) {
            Some(c) => resolve_drop(app, pd, c),
            None => app.tl.pending_drop = Some(pd),
        }
    }
}

fn drop_label(p: &egui::Painter, row: Rect, x: f32, tc: &str, busy: bool) {
    let txt = if busy { format!("{tc}  •  drop for options") } else { tc.to_string() };
    let galley = p.layout_no_wrap(txt, egui::FontId::proportional(11.0), Color32::WHITE);
    let r = Rect::from_min_size(pos2(x + 4.0, row.min.y - 18.0), galley.size() + vec2(8.0, 4.0));
    p.rect_filled(r, 3.0, Color32::from_black_alpha(200));
    p.galley(r.min + vec2(4.0, 2.0), galley, Color32::WHITE);
    p.line_segment([pos2(x, row.min.y - 4.0), pos2(x, row.max.y)], Stroke::new(2.0, theme::ORANGE));
}

#[allow(clippy::too_many_arguments)]
fn draw_ghost_thumb(app: &mut App, ctx: &egui::Context, p: &egui::Painter, g: &Geo, row: Rect, t: f64, m: &MediaItem) {
    let n = library::thumb_count(app, m.id);
    if n == 0 {
        return;
    }
    if let Some((tex, aspect)) = library::thumb_texture(app, ctx, m.id, 0) {
        let h = row.height() - 4.0;
        let r = Rect::from_min_size(pos2(g.x(t) + 2.0, row.min.y + 2.0), vec2(h * aspect, h));
        p.image(tex, r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::from_white_alpha(170));
    }
}

/// Dropping below the last track creates a new track of the right kind.
#[allow(clippy::too_many_arguments)]
fn new_track_drop(app: &mut App, ctx: &egui::Context, p: &egui::Painter, g: &Geo, rows: &[(Track, Rect)], pos: Pos2, payload: &Payload, released: bool) {
    let y0 = rows.last().map(|(_, r)| r.max.y + 2.0).unwrap_or(g.lanes.min.y);
    let r = Rect::from_min_max(pos2(g.lanes.min.x, y0), pos2(g.lanes.max.x, y0 + 46.0));
    let kind = match payload {
        Payload::Media(id) => match app.project.media(*id) {
            Some(m) if !m.has_video => TrackKind::Audio,
            Some(_) => TrackKind::Video,
            None => return,
        },
        _ => TrackKind::Video,
    };
    p.rect_filled(r, 4.0, theme::accent().gamma_multiply(0.18));
    p.rect_stroke(r, 4.0, Stroke::new(1.5, theme::accent()), StrokeKind::Inside);
    let label = if kind == TrackKind::Video { "➕ Drop here to add a new video track" } else { "➕ Drop here to add a new audio track" };
    p.text(r.center(), egui::Align2::CENTER_CENTER, label, egui::FontId::proportional(13.0), Color32::WHITE);
    ctx.set_cursor_icon(CursorIcon::Copy);
    if released {
        let t = snap_time(app, g, g.t(pos.x).max(0.0), &[]);
        let id = if kind == TrackKind::Video {
            // new top video track
            let n = app.project.video_tracks().count() + 1;
            let mut tr = Track::new(TrackKind::Video, format!("Video {n}"));
            tr.height = app.config.ui.default_track_height;
            let id = tr.id;
            let pos_i = app.project.tracks.iter().rposition(|t| t.kind == TrackKind::Video).map(|i| i + 1).unwrap_or(0);
            app.project.tracks.insert(pos_i, tr);
            id
        } else {
            app.project.add_track(TrackKind::Audio)
        };
        let src = match payload {
            Payload::Media(m) => DropSrc::Media(*m),
            Payload::Title(i) => DropSrc::Title(*i),
            Payload::Generator(i) => DropSrc::Generator(*i),
            Payload::Particles(i) => DropSrc::Particles(*i),
            Payload::Motion(i) => DropSrc::Motion(*i),
            _ => return,
        };
        resolve_drop(app, PendingDrop { src, track: id, t, pos, hovered: None }, DropChoice::Overwrite);
        app.notify("Added a new track");
    }
}

/// Tracks that a library item will occupy when dropped on `track`.
fn target_tracks(app: &App, src: &DropSrc, track: Id) -> Vec<Id> {
    let mut v = vec![track];
    if let DropSrc::Media(mid) = src {
        if let Some(m) = app.project.media(*mid) {
            let tk = app.project.track(track).map(|t| t.kind);
            if tk == Some(TrackKind::Video) && m.has_audio {
                if let Some(a) = app.project.paired_audio_track(track) {
                    v.push(a);
                }
                if !m.has_video {
                    v.retain(|x| *x != track);
                }
            }
        }
    }
    v
}

fn src_duration(app: &App, src: &DropSrc) -> f64 {
    match src {
        DropSrc::Media(id) => app.project.media(*id).map(|m| media_duration(app, m)).unwrap_or(5.0),
        DropSrc::Title(i) => {
            if library::title_presets().get(*i).map(|p| p.1.animation == TextAnimation::Credits).unwrap_or(false) {
                10.0
            } else {
                app.config.edit.title_duration
            }
        }
        DropSrc::Generator(_) => app.config.edit.image_duration,
        DropSrc::Particles(_) => 6.0f64.max(app.config.edit.title_duration),
        DropSrc::Motion(i) => super::motion_designer::motion_preset(*i, &app.config.motion_templates).map(|(_, m)| (m.duration as f64).max(1.0)).unwrap_or(3.0),
        DropSrc::Moved(_) => 0.0,
    }
}

fn place(app: &mut App, src: &DropSrc, track: Id, t: f64) -> Vec<Id> {
    match src {
        DropSrc::Media(id) => app.add_media_to_timeline(*id, track, t),
        DropSrc::Title(i) => {
            library::add_title(app, *i, Some(track), t);
            app.selection.clone()
        }
        DropSrc::Generator(i) => {
            library::add_generator(app, *i, Some(track), t);
            app.selection.clone()
        }
        DropSrc::Particles(i) => {
            library::add_particles(app, *i, Some(track), t);
            app.selection.clone()
        }
        DropSrc::Motion(i) => {
            library::add_motion(app, *i, Some(track), t);
            app.selection.clone()
        }
        DropSrc::Moved(_) => vec![],
    }
}

pub fn resolve_drop(app: &mut App, pd: PendingDrop, choice: DropChoice) {
    let PendingDrop { src, track, t, hovered, .. } = pd;
    if let DropSrc::Moved(origs) = &src {
        let ids: Vec<Id> = origs.iter().map(|o| o.0).collect();
        match choice {
            DropChoice::Cancel => {
                for (id, s0, tr) in origs {
                    if let Some(c) = app.project.clip_mut(*id) {
                        c.start = *s0;
                        c.track = *tr;
                    }
                }
            }
            DropChoice::Insert => {
                let mut per_track: Vec<(Id, f64, f64)> = Vec::new();
                for id in &ids {
                    if let Some(c) = app.project.clip(*id) {
                        match per_track.iter_mut().find(|x| x.0 == c.track) {
                            Some(x) => {
                                x.1 = x.1.min(c.start);
                                x.2 = x.2.max(c.end());
                            }
                            None => per_track.push((c.track, c.start, c.end())),
                        }
                    }
                }
                for (tr, a, b) in per_track {
                    app.project.ripple_insert(tr, a, b - a, &ids);
                }
            }
            DropChoice::InsertAll => {
                let a = ids.iter().filter_map(|id| app.project.clip(*id)).map(|c| c.start).fold(f64::INFINITY, f64::min);
                let b = ids.iter().filter_map(|id| app.project.clip(*id)).map(|c| c.end()).fold(0.0, f64::max);
                if a.is_finite() {
                    app.project.ripple_insert_all(a, b - a, &ids);
                }
            }
            _ => {
                for id in &ids {
                    if let Some(c) = app.project.clip(*id).cloned() {
                        app.project.clear_range(c.track, c.start, c.end(), &ids);
                    }
                }
            }
        }
        return;
    }
    let dur = src_duration(app, &src);
    match choice {
        DropChoice::Cancel => {}
        DropChoice::Overwrite => {
            place(app, &src, track, t);
        }
        DropChoice::Insert => {
            for tr in target_tracks(app, &src, track) {
                app.project.ripple_insert(tr, t, dur, &[]);
            }
            place(app, &src, track, t);
        }
        DropChoice::InsertAll => {
            app.project.ripple_insert_all(t, dur, &[]);
            place(app, &src, track, t);
        }
        DropChoice::Crossfade => {
            let Some(h) = hovered.and_then(|id| app.project.clip(id).cloned()) else {
                place(app, &src, track, t);
                return;
            };
            let at = h.end();
            for tr in target_tracks(app, &src, h.track) {
                app.project.ripple_insert(tr, at, dur, &[]);
            }
            let ids = place(app, &src, h.track, at);
            let d = app.tl.default_transition;
            for id in ids {
                if let Some(c) = app.project.clip_mut(id) {
                    c.transition_in = Some(crate::transitions::Transition::new(TransitionKind::CrossDissolve, d.min(c.duration)));
                }
            }
        }
        DropChoice::Replace => {
            let Some(h) = hovered.and_then(|id| app.project.clip(id).cloned()) else { return };
            match &src {
                DropSrc::Media(mid) => {
                    let Some(m) = app.project.media(*mid).cloned() else { return };
                    let avail = if m.kind == MediaKind::Image { f64::INFINITY } else { m.duration / h.speed };
                    let group = app.project.linked_group(h.id);
                    let mut remove = Vec::new();
                    for gid in group {
                        let is_audio_track = app.project.clip(gid).and_then(|c| app.project.track(c.track)).map(|t| t.kind == TrackKind::Audio).unwrap_or(false);
                        if is_audio_track && !m.has_audio {
                            remove.push(gid);
                            continue;
                        }
                        if let Some(c) = app.project.clip_mut(gid) {
                            c.source = ClipSource::Media(*mid);
                            c.source_in = 0.0;
                            c.duration = c.duration.min(avail);
                            c.name = if is_audio_track { format!("{} (audio)", m.name) } else { m.name.clone() };
                        }
                    }
                    app.project.delete_clips(&remove);
                    app.selection = vec![h.id];
                    app.notify(format!("Replaced with {}", m.name));
                }
                DropSrc::Title(i) => {
                    if let Some((name, td, _)) = library::title_presets().get(*i).cloned() {
                        if let Some(c) = app.project.clip_mut(h.id) {
                            c.source = ClipSource::Title(td);
                            c.name = name.to_string();
                        }
                    }
                }
                DropSrc::Generator(i) => {
                    if let Some((name, gsrc)) = library::generators().get(*i).cloned() {
                        if let Some(c) = app.project.clip_mut(h.id) {
                            c.source = gsrc;
                            c.name = name.to_string();
                        }
                    }
                }
                DropSrc::Particles(i) => {
                    if let Some((name, ps)) = super::designers::particle_preset(*i, &app.config.particle_presets) {
                        if let Some(c) = app.project.clip_mut(h.id) {
                            c.source = ClipSource::Particles(ps);
                            c.name = name;
                        }
                    }
                }
                DropSrc::Motion(i) => {
                    if let Some((name, mg)) = super::motion_designer::motion_preset(*i, &app.config.motion_templates) {
                        if let Some(c) = app.project.clip_mut(h.id) {
                            c.source = ClipSource::MotionGraphic(mg);
                            c.name = name;
                        }
                    }
                }
                DropSrc::Moved(_) => {}
            }
        }
    }
}

/// The drop-options popup (shown after dropping onto existing clips).
pub fn popups(app: &mut App, ctx: &egui::Context) {
    let Some(pd) = app.tl.pending_drop.clone() else { return };
    let is_move = matches!(pd.src, DropSrc::Moved(_));
    let can_replace = !is_move && pd.hovered.is_some();
    let can_cross = matches!(pd.src, DropSrc::Media(_)) && pd.hovered.is_some();
    let mut choice: Option<DropChoice> = None;
    let area = egui::Area::new(egui::Id::unique("drop-menu")).order(egui::Order::Foreground).fixed_pos(pd.pos + vec2(6.0, 6.0)).show(ctx, |ui| {
        egui::Frame::popup(ui.style()).show(ui, |ui| {
            ui.set_min_width(250.0);
            ui.label(RichText::new(if is_move { "The clip overlaps other clips" } else { "Clips already occupy this spot" }).strong());
            ui.separator();
            let item = |ui: &mut egui::Ui, icon: &str, label: &str, tip: &str| {
                ui.add(egui::Button::new(format!("{icon}  {label}")).frame(false).min_size(vec2(240.0, 24.0))).on_hover_text(tip).clicked()
            };
            if item(ui, "⬇", "Overwrite", "Replace whatever is underneath.") {
                choice = Some(DropChoice::Overwrite);
            }
            if item(ui, "↪", "Insert", "Push the clips on this track to the right to make room.") {
                choice = Some(DropChoice::Insert);
            }
            if item(ui, "⏩", "Insert and move all clips", "Push clips on every unlocked track (and markers) to keep everything in sync.") {
                choice = Some(DropChoice::InsertAll);
            }
            if can_cross && item(ui, "🔀", "Crossfade", "Insert after the clip under the cursor with a cross dissolve.") {
                choice = Some(DropChoice::Crossfade);
            }
            if can_replace && item(ui, "🔄", "Replace", "Swap the clip under the cursor, keeping its position, length, effects and motion.") {
                choice = Some(DropChoice::Replace);
            }
            ui.separator();
            if item(ui, "✖", "Cancel", "") {
                choice = Some(DropChoice::Cancel);
            }
            ui.add_space(2.0);
            ui.label(RichText::new("Change the default in Preferences › Editing").small().color(theme::text_dim()));
        });
    });
    let clicked_outside = ctx.input(|i| i.pointer.any_pressed())
        && ctx.pointer_interact_pos().map(|p| !area.response.rect.contains(p)).unwrap_or(false);
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) || (clicked_outside && choice.is_none()) {
        choice = Some(DropChoice::Cancel);
    }
    if let Some(c) = choice {
        app.tl.pending_drop = None;
        resolve_drop(app, pd, c);
    }
}

/// Drop a library item at the playhead (used by the preview monitor):
/// goes to the selected track of the right kind, otherwise the first one.
pub fn drop_at_playhead(app: &mut App, src: DropSrc, pos: Pos2) {
    let want = match &src {
        DropSrc::Media(id) => match app.project.media(*id) {
            Some(m) if !m.has_video => TrackKind::Audio,
            Some(_) => TrackKind::Video,
            None => return,
        },
        _ => TrackKind::Video,
    };
    let track = app
        .selected_tracks
        .iter()
        .copied()
        .find(|id| app.project.track(*id).map(|t| t.kind == want && !t.locked).unwrap_or(false))
        .or_else(|| app.project.tracks.iter().find(|t| t.kind == want && !t.locked).map(|t| t.id));
    let Some(track) = track else {
        app.notify_err("No unlocked track to drop onto");
        return;
    };
    let t = app.playhead;
    let dur = src_duration(app, &src);
    let busy = target_tracks(app, &src, track).iter().any(|tr| !app.project.is_free(*tr, t, t + dur, &[]));
    let hovered = app.project.clips.iter().find(|c| c.track == track && c.contains(t)).map(|c| c.id);
    finish_library_drop(app, PendingDrop { src, track, t, pos, hovered }, busy);
}
