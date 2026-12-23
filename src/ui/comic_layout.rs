//! Comic Page Layout: turn the selected clips into the panels of a comic page.
//! Each clip gets a Comic Panel effect with its panel rectangle; clips are
//! stacked on their own tracks over a paper-coloured board.

use super::{App, theme};
use crate::effects::{Effect, EffectKind};
use crate::keyframe::Anim;
use crate::model::*;
use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Stroke, vec2};

/// A panel in page units (0..1): left, top, right, bottom.
type Cell = [f32; 4];

pub struct Template {
    pub name: &'static str,
    pub cells: &'static [Cell],
    /// Lean of the vertical edges (Comic Panel "Slant", fraction of the panel height).
    pub slant: f32,
}

pub const TEMPLATES: &[Template] = &[
    Template { name: "Two side by side", cells: &[[0.0, 0.0, 0.5, 1.0], [0.5, 0.0, 1.0, 1.0]], slant: 0.0 },
    Template { name: "Two stacked", cells: &[[0.0, 0.0, 1.0, 0.5], [0.0, 0.5, 1.0, 1.0]], slant: 0.0 },
    Template { name: "Two slanted", cells: &[[0.0, 0.0, 0.5, 1.0], [0.5, 0.0, 1.0, 1.0]], slant: 0.16 },
    Template { name: "Three strip", cells: &[[0.0, 0.0, 0.333, 1.0], [0.333, 0.0, 0.667, 1.0], [0.667, 0.0, 1.0, 1.0]], slant: 0.0 },
    Template { name: "Three slanted", cells: &[[0.0, 0.0, 0.333, 1.0], [0.333, 0.0, 0.667, 1.0], [0.667, 0.0, 1.0, 1.0]], slant: 0.12 },
    Template { name: "Big + two", cells: &[[0.0, 0.0, 0.6, 1.0], [0.6, 0.0, 1.0, 0.5], [0.6, 0.5, 1.0, 1.0]], slant: 0.0 },
    Template { name: "Two + wide", cells: &[[0.0, 0.0, 0.5, 0.5], [0.5, 0.0, 1.0, 0.5], [0.0, 0.5, 1.0, 1.0]], slant: 0.0 },
    Template { name: "Wide + three", cells: &[[0.0, 0.0, 1.0, 0.55], [0.0, 0.55, 0.333, 1.0], [0.333, 0.55, 0.667, 1.0], [0.667, 0.55, 1.0, 1.0]], slant: 0.0 },
    Template { name: "Four grid", cells: &[[0.0, 0.0, 0.5, 0.5], [0.5, 0.0, 1.0, 0.5], [0.0, 0.5, 0.5, 1.0], [0.5, 0.5, 1.0, 1.0]], slant: 0.0 },
    Template { name: "Six grid", cells: &[[0.0, 0.0, 0.333, 0.5], [0.333, 0.0, 0.667, 0.5], [0.667, 0.0, 1.0, 0.5], [0.0, 0.5, 0.333, 1.0], [0.333, 0.5, 0.667, 1.0], [0.667, 0.5, 1.0, 1.0]], slant: 0.0 },
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Look {
    None,
    Comic,
    Manga,
    Cel,
}

impl Look {
    fn label(self) -> &'static str {
        match self {
            Look::None => "Keep the footage",
            Look::Comic => "Comic Book",
            Look::Manga => "Manga",
            Look::Cel => "Cel Shade",
        }
    }
    fn kind(self) -> Option<EffectKind> {
        match self {
            Look::None => None,
            Look::Comic => Some(EffectKind::ComicBook),
            Look::Manga => Some(EffectKind::Manga),
            Look::Cel => Some(EffectKind::CelShade),
        }
    }
}

pub struct ComicLayoutState {
    pub open: bool,
    pub template: usize,
    /// Page margin and gutter, percent of the frame height.
    pub margin: f32,
    pub gutter: f32,
    pub border: f32,
    pub border_color: [f32; 4],
    pub paper: bool,
    pub paper_color: [f32; 4],
    pub arrange: bool,
    pub look: Look,
}

impl Default for ComicLayoutState {
    fn default() -> Self {
        Self {
            open: false,
            template: 5,
            margin: 4.0,
            gutter: 2.5,
            border: 6.0,
            border_color: [0.05, 0.05, 0.05, 1.0],
            paper: true,
            paper_color: [0.97, 0.94, 0.86, 1.0],
            arrange: true,
            look: Look::None,
        }
    }
}

/// Panel rectangles in frame units for a template, with margin and gutter
/// (percent of the frame height) applied. `aspect` = width / height.
pub fn panel_rects(t: &Template, margin: f32, gutter: f32, aspect: f32) -> Vec<Cell> {
    let (my, mx) = (margin / 100.0, margin / 100.0 / aspect);
    let (gy, gx) = (gutter / 200.0, gutter / 200.0 / aspect);
    // slanted edges reach lean/2 past the cell: keep the outer ones on the page
    let lean = |c: &Cell| t.slant * (c[3] - c[1]) * (1.0 - 2.0 * my) / aspect * 0.5;
    t.cells
        .iter()
        .map(|c| {
            let ex = lean(c);
            let map_x = |x: f32| mx + ex + x * (1.0 - 2.0 * (mx + ex));
            let map_y = |y: f32| my + y * (1.0 - 2.0 * my);
            let inset = |v: f32, d: f32| if v > 0.001 && v < 0.999 { d } else { 0.0 };
            [
                map_x(c[0]) + inset(c[0], gx),
                map_y(c[1]) + inset(c[1], gy),
                map_x(c[2]) - inset(c[2], gx),
                map_y(c[3]) - inset(c[3], gy),
            ]
        })
        .collect()
}

/// Video and picture clips in the selection, in reading order (by start, then lower track first).
pub fn apply_selected(app: &mut App) {
    let clips = panel_clips(app);
    apply_layout(app, clips);
}

fn panel_clips(app: &App) -> Vec<Clip> {
    let track_pos = |id: Id| app.project.tracks.iter().position(|t| t.id == id).unwrap_or(0);
    let mut v: Vec<Clip> = app
        .selection
        .iter()
        .filter_map(|id| app.project.clip(*id))
        .filter(|c| app.project.track(c.track).map(|t| t.kind == TrackKind::Video).unwrap_or(false))
        .filter(|c| matches!(&c.source, ClipSource::Media(m) if app.project.media(*m).map(|m| m.has_video).unwrap_or(false)))
        .cloned()
        .collect();
    v.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap().then(track_pos(a.track).cmp(&track_pos(b.track))));
    v
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    if !app.comic.open {
        return;
    }
    let mut open = true;
    let clips = panel_clips(app);
    let aspect = app.project.settings.width as f32 / app.project.settings.height.max(1) as f32;
    let mut apply = false;
    egui::Window::new("🗯 Comic Page Layout").open(&mut open).default_width(460.0).resizable(false).show(ctx, |ui| {
        let st = &mut app.comic;
        ui.label(RichText::new("Select the clips to use as panels, pick a page, then Apply. Each clip gets a Comic Panel effect you can fine-tune in Properties ▸ Effects (zoom, pan, border).").small().color(theme::text_dim()));
        ui.add_space(6.0);
        egui::Grid::new("comic-templates").spacing([6.0, 6.0]).show(ui, |ui| {
            for (i, t) in TEMPLATES.iter().enumerate() {
                let size = vec2(82.0, 82.0 / aspect.max(0.5) + 16.0);
                let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
                let sel = st.template == i;
                let p = ui.painter();
                p.rect_filled(rect, 4.0, if sel { theme::accent_dim() } else if resp.hovered() { theme::bg3() } else { theme::bg2() });
                let page = Rect::from_min_size(rect.min + vec2(4.0, 4.0), vec2(size.x - 8.0, size.y - 22.0));
                let paper = st.paper_color;
                p.rect_filled(page, 1.0, Color32::from_rgb((paper[0] * 255.0) as u8, (paper[1] * 255.0) as u8, (paper[2] * 255.0) as u8));
                for (n, r) in panel_rects(t, st.margin, st.gutter, aspect).iter().enumerate() {
                    let lean = t.slant * (r[3] - r[1]) * page.height();
                    let at = |x: f32, y: f32| Pos2::new(page.left() + x * page.width(), page.top() + y * page.height());
                    let (a, b, c, d) = (at(r[0], r[1]), at(r[2], r[1]), at(r[2], r[3]), at(r[0], r[3]));
                    let pts = vec![a + vec2(lean * 0.5, 0.0), b + vec2(lean * 0.5, 0.0), c - vec2(lean * 0.5, 0.0), d - vec2(lean * 0.5, 0.0)];
                    let fill = if n < clips.len() { Color32::from_rgb(90, 130, 190) } else { Color32::from_rgb(170, 170, 170) };
                    p.add(egui::Shape::convex_polygon(pts, fill, Stroke::new(1.0, Color32::BLACK)));
                }
                p.text(rect.center_bottom() - vec2(0.0, 3.0), egui::Align2::CENTER_BOTTOM, t.name, egui::FontId::proportional(10.0), Color32::WHITE);
                if resp.on_hover_text(format!("{} panels", t.cells.len())).clicked() {
                    st.template = i;
                }
                if (i + 1) % 5 == 0 {
                    ui.end_row();
                }
            }
        });
        ui.add_space(6.0);
        egui::Grid::new("comic-opts").num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
            ui.label("Page margin");
            ui.add(egui::Slider::new(&mut st.margin, 0.0..=12.0).suffix(" %").fixed_decimals(1));
            ui.end_row();
            ui.label("Gutter");
            ui.add(egui::Slider::new(&mut st.gutter, 0.0..=10.0).suffix(" %").fixed_decimals(1));
            ui.end_row();
            ui.label("Border");
            ui.horizontal(|ui| {
                ui.add(egui::Slider::new(&mut st.border, 0.0..=30.0).suffix(" px").fixed_decimals(0));
                ui.color_edit_button_rgba_unmultiplied(&mut st.border_color);
            });
            ui.end_row();
            ui.label("Paper");
            ui.horizontal(|ui| {
                ui.checkbox(&mut st.paper, "Add a paper board below");
                ui.add_enabled_ui(st.paper, |ui| ui.color_edit_button_rgba_unmultiplied(&mut st.paper_color));
            });
            ui.end_row();
            ui.label("Look");
            egui::ComboBox::from_id_salt("comic-look").selected_text(st.look.label()).show_ui(ui, |ui| {
                for l in [Look::None, Look::Comic, Look::Manga, Look::Cel] {
                    ui.selectable_value(&mut st.look, l, l.label());
                }
            });
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut st.arrange, "Stack the clips so the panels play together")
                .on_hover_text("Moves the clips to start together, each on its own track (linked audio follows). Off: panels appear as their clips play.");
            ui.end_row();
        });
        ui.separator();
        let need = TEMPLATES[st.template].cells.len();
        let msg = match clips.len() {
            0 => ("No video or picture clips selected.".to_string(), true),
            n if n < need => (format!("{n} of {need} panels filled — select more clips to fill them all."), false),
            n if n > need => (format!("{n} clips selected — the last {} stay as they are.", n - need), false),
            n => (format!("{n} clips → {n} panels."), false),
        };
        ui.label(RichText::new(msg.0).color(if msg.1 { Color32::from_rgb(240, 170, 60) } else { theme::text_dim() }));
        ui.horizontal(|ui| {
            if ui.add_enabled(!clips.is_empty(), egui::Button::new(RichText::new("🗯 Apply layout").strong())).clicked() {
                apply = true;
            }
        });
    });
    if !open {
        app.comic.open = false;
    }
    if apply {
        apply_layout(app, clips);
    }
}

/// A new video track directly above `below`.
fn add_track_above(p: &mut Project, below: Id) -> Id {
    let id = p.add_track(TrackKind::Video);
    if let Some(from) = p.tracks.iter().position(|t| t.id == id) {
        let t = p.tracks.remove(from);
        let at = p.tracks.iter().position(|t| t.id == below).map(|i| i + 1).unwrap_or(p.tracks.len());
        p.tracks.insert(at, t);
    }
    id
}

fn set(e: &mut Effect, i: usize, v: f32) {
    if let Some(a) = e.params.get_mut(i) {
        *a = Anim::new(v);
    }
}

pub fn apply_layout(app: &mut App, mut clips: Vec<Clip>) {
    let st = &app.comic;
    let t = &TEMPLATES[st.template];
    let aspect = app.project.settings.width as f32 / app.project.settings.height.max(1) as f32;
    let rects = panel_rects(t, st.margin, st.gutter, aspect);
    clips.truncate(rects.len());
    if clips.is_empty() {
        return;
    }
    let (border, border_color, look, arrange, paper, paper_color) = (st.border, st.border_color, st.look, st.arrange, st.paper, st.paper_color);
    let start = clips.iter().map(|c| c.start).fold(f64::MAX, f64::min);
    let mut end = 0.0f64;
    for (i, c) in clips.iter_mut().enumerate() {
        let Some(clip) = app.project.clip_mut(c.id) else { continue };
        clip.effects.retain(|e| e.kind != EffectKind::ComicPanel);
        if let Some(k) = look.kind()
            && !clip.effects.iter().any(|e| e.kind == k)
        {
            clip.effects.push(Effect::new(k));
        }
        let mut e = Effect::new(EffectKind::ComicPanel);
        let r = rects[i];
        for (n, v) in [r[0], r[1], r[2], r[3]].iter().enumerate() {
            set(&mut e, n, v * 100.0);
        }
        set(&mut e, 4, t.slant * 100.0);
        set(&mut e, 5, border);
        e.color = border_color;
        clip.effects.push(e);
        clip.fit = FitMode::Fill;
        *c = clip.clone();
    }
    if arrange {
        // first clip keeps its place; each other one goes on a new track above, starting together
        let mut below = clips[0].track;
        for c in clips.iter().skip(1) {
            let delta = start - c.start;
            let track = add_track_above(&mut app.project, below);
            below = track;
            let linked: Vec<Id> = match c.link {
                Some(l) => app.project.clips.iter().filter(|o| o.link == Some(l) && o.id != c.id).map(|o| o.id).collect(),
                None => Vec::new(),
            };
            if let Some(cl) = app.project.clip_mut(c.id) {
                cl.track = track;
                cl.start += delta;
            }
            for id in linked {
                let atrack = app.project.add_track(TrackKind::Audio);
                if let Some(cl) = app.project.clip_mut(id) {
                    cl.track = atrack;
                    cl.start += delta;
                }
            }
        }
        for c in &clips {
            end = end.max(start + c.duration);
        }
    } else {
        for c in &clips {
            end = end.max(c.end());
        }
    }
    if paper {
        let track = Track::new(TrackKind::Video, "Comic page");
        let tid = track.id;
        app.project.tracks.insert(0, track);
        let board = Clip::new(tid, "Comic paper", ClipSource::Color(paper_color), start, (end - start).max(0.1));
        app.project.clips.push(board);
    }
    app.selection = clips.iter().map(|c| c.id).collect();
    app.notify(format!("Comic page: {} panels", clips.len()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panels_stay_on_the_page_and_leave_gutters() {
        for t in TEMPLATES {
            let r = panel_rects(t, 4.0, 2.5, 16.0 / 9.0);
            assert_eq!(r.len(), t.cells.len());
            for c in &r {
                assert!(c[0] > 0.0 && c[1] > 0.0 && c[2] < 1.0 && c[3] < 1.0, "{}: {c:?} leaves the page", t.name);
                assert!(c[2] - c[0] > 0.1 && c[3] - c[1] > 0.1, "{}: {c:?} too small", t.name);
                // slanted edges still on the page
                let lean = t.slant * (c[3] - c[1]) * 0.5 / (16.0 / 9.0);
                assert!(c[0] - lean > 0.0 && c[2] + lean < 1.0, "{}: slant leaves the page", t.name);
            }
            for (i, a) in r.iter().enumerate() {
                for b in &r[i + 1..] {
                    let overlap = a[0] < b[2] - 1e-4 && b[0] < a[2] - 1e-4 && a[1] < b[3] - 1e-4 && b[1] < a[3] - 1e-4;
                    assert!(!overlap, "{}: {a:?} overlaps {b:?}", t.name);
                }
            }
        }
    }
}
