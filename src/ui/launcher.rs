//! Start screen: recent projects, new project wizard, open project.

use super::{App, theme};
use crate::config::{AppConfig, ago};
use crate::model::ProjectSettings;
use eframe::egui::{self, Color32, Rect, RichText, Sense, Stroke, StrokeKind, TextureHandle, pos2, vec2};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Page {
    #[default]
    Home,
    New,
}

pub struct LauncherState {
    pub page: Page,
    name: String,
    aspect: usize,
    res: usize,
    fps: usize,
    location: String,
    save_now: bool,
    search: String,
    thumbs: HashMap<PathBuf, Option<TextureHandle>>,
}

impl Default for LauncherState {
    fn default() -> Self {
        Self {
            page: Page::Home,
            name: "My Video".into(),
            aspect: 0,
            res: 1,
            fps: 4,
            location: default_dir().display().to_string(),
            save_now: true,
            search: String::new(),
            thumbs: HashMap::new(),
        }
    }
}

impl LauncherState {
    pub fn forget_thumb(&mut self, p: &Path) {
        self.thumbs.remove(p);
    }
}

fn default_dir() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    // a folder made by versions spelled "MotionSmith" keeps being used
    if home.join("Videos/MotionSmith").is_dir() {
        return home.join("Videos/MotionSmith");
    }
    for d in ["Videos/Motionsmith", "Videos", "Documents"] {
        let p = home.join(d);
        if p.parent().map(|x| x.is_dir()).unwrap_or(false) {
            return p;
        }
    }
    home
}

/// (label, w:h ratio)
const ASPECTS: [(&str, u32, u32); 5] = [("16:9 Landscape", 16, 9), ("9:16 Vertical", 9, 16), ("1:1 Square", 1, 1), ("4:3 Classic", 4, 3), ("21:9 Cinema", 21, 9)];
/// (label, short side)
const RESOLUTIONS: [(&str, u32); 5] = [("720p HD", 720), ("1080p Full HD", 1080), ("1440p 2K QHD", 1440), ("2160p 4K UHD", 2160), ("2K DCI (2048 wide)", 0)];
const FPS: [(&str, u32, u32); 8] = [
    ("23.976", 24000, 1001),
    ("24", 24, 1),
    ("25 (PAL)", 25, 1),
    ("29.97 (NTSC)", 30000, 1001),
    ("30", 30, 1),
    ("50", 50, 1),
    ("59.94", 60000, 1001),
    ("60", 60, 1),
];

fn dims(aspect: usize, res: usize) -> (u32, u32) {
    let (_, aw, ah) = ASPECTS[aspect];
    let short = RESOLUTIONS[res].1;
    if short == 0 {
        // DCI 2K: 2048 on the long side
        let long = 2048.0;
        return if aw >= ah {
            (2048, ((long * ah as f64 / aw as f64).round() as u32) & !1)
        } else {
            (((long * aw as f64 / ah as f64).round() as u32) & !1, 2048)
        };
    }
    let s = short as f64;
    let (w, h) = if aw >= ah { (s * aw as f64 / ah as f64, s) } else { (s, s * ah as f64 / aw as f64) };
    ((w.round() as u32) & !1, (h.round() as u32) & !1)
}

fn load_thumb(ctx: &egui::Context, project: &Path) -> Option<TextureHandle> {
    let tp = AppConfig::thumb_path(project);
    if !tp.exists() {
        return None;
    }
    let mut dec = crate::media::VideoDecoder::open(&tp, true).ok()?;
    let img = dec.frame_at(0.0, 1)?;
    let ci = egui::ColorImage::from_rgba_unmultiplied([img.w, img.h], &img.to_rgba8());
    Some(ctx.load_texture(format!("recent-{}", tp.display()), ci, egui::TextureOptions::LINEAR))
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let full = ui.available_rect_before_wrap();
    // subtle accent gradient on the left
    let p = ui.painter();
    let left = Rect::from_min_size(full.min, vec2(320.0, full.height()));
    p.rect_filled(left, 0.0, theme::bg1());
    p.line_segment([left.right_top(), left.right_bottom()], Stroke::new(1.0, theme::bg3()));
    let mut lui = ui.new_child(egui::UiBuilder::new().max_rect(left.shrink(24.0)));
    side(app, &mut lui);
    let right = Rect::from_min_max(pos2(left.max.x + 28.0, full.min.y + 24.0), pos2(full.max.x - 28.0, full.max.y - 16.0));
    let mut rui = ui.new_child(egui::UiBuilder::new().max_rect(right));
    match app.launcher.page {
        Page::Home => recent(app, &mut rui),
        Page::New => new_project(app, &mut rui),
    }
}

fn big_button(ui: &mut egui::Ui, icon: &str, title: &str, sub: &str, primary: bool) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 58.0), Sense::click());
    let fill = if primary { theme::accent_dim() } else if resp.hovered() { theme::bg3() } else { theme::bg2() };
    let p = ui.painter();
    p.rect_filled(r, 8.0, if primary && resp.hovered() { theme::accent() } else { fill });
    p.text(r.left_center() + vec2(16.0, 0.0), egui::Align2::LEFT_CENTER, icon, egui::FontId::proportional(22.0), Color32::WHITE);
    p.text(r.left_top() + vec2(52.0, 10.0), egui::Align2::LEFT_TOP, title, egui::FontId::proportional(15.0), Color32::WHITE);
    p.text(r.left_top() + vec2(52.0, 32.0), egui::Align2::LEFT_TOP, sub, egui::FontId::proportional(11.0), Color32::from_gray(190));
    ui.add_space(8.0);
    resp.clicked()
}

fn side(app: &mut App, ui: &mut egui::Ui) {
    ui.add_space(12.0);
    let logo = app.brand_logo(ui.ctx());
    let w = ui.available_width().min(270.0);
    ui.add(egui::Image::new((logo.id(), vec2(w, w / logo.aspect_ratio()))));
    ui.add_space(4.0);
    ui.label(RichText::new("Video editor").color(theme::text_dim()));
    ui.add_space(26.0);
    let ctx = ui.ctx().clone();
    if big_button(ui, "➕", "New Project", "Choose size, aspect ratio and frame rate", true) {
        app.launcher.page = Page::New;
    }
    if big_button(ui, "📂", "Open Project…", "Browse for a .msproj file", false) {
        app.open_dialog(&ctx);
    }
    if big_button(ui, "🎞", "Quick Start", "Empty 1080p project, import media", false) {
        app.create_project("Untitled Project".into(), ProjectSettings { sample_rate: app.config.audio.default_sample_rate, ..Default::default() }, None);
        app.import_dialog();
    }
    let has_current = app.path.is_some() || !app.project.clips.is_empty() || !app.project.media.is_empty();
    if has_current && big_button(ui, "↩", "Back to Current Project", &app.project.name.clone(), false) {
        app.mode = super::Mode::Edit;
    }
    ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
        let ab = crate::about::about();
        let ed = if ab.edition.is_empty() { String::new() } else { format!("{} • ", ab.edition) };
        ui.label(RichText::new(format!("{ed}Version {}", ab.version)).small().color(theme::text_dim()));
        ui.checkbox(&mut app.config.ui.show_launcher, "Show this screen on startup");
        if ui.button("⚙ Preferences").clicked() {
            app.prefs.open = true;
        }
    });
}

fn recent(app: &mut App, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("Recent Projects").size(22.0).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if !app.config.recent.is_empty() && ui.button("Clear list").clicked() {
                app.config.recent.clear();
                app.config.save();
            }
            ui.add(egui::TextEdit::singleline(&mut app.launcher.search).hint_text("🔍 Search").desired_width(180.0));
        });
    });
    ui.add_space(10.0);
    if app.config.recent.is_empty() {
        ui.add_space(60.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new("No recent projects yet").size(18.0).color(theme::text_dim()));
            ui.label(RichText::new("Create a new project or open an existing one to get started.").color(theme::text_dim()));
        });
        return;
    }
    let ctx = ui.ctx().clone();
    let q = app.launcher.search.to_lowercase();
    let list: Vec<_> = app
        .config
        .recent
        .iter()
        .filter(|r| q.is_empty() || r.name.to_lowercase().contains(&q) || r.path.to_string_lossy().to_lowercase().contains(&q))
        .cloned()
        .collect();
    let mut open: Option<PathBuf> = None;
    let mut remove: Option<PathBuf> = None;
    // placeholder thumbnail: the watermark from assets/
    let placeholder = app.watermark(&ctx);
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(14.0, 14.0);
            for r in &list {
                let exists = r.path.exists();
                let tex = app.launcher.thumbs.entry(r.path.clone()).or_insert_with(|| load_thumb(&ctx, &r.path)).clone();
                let (rect, resp) = ui.allocate_exact_size(vec2(236.0, 196.0), Sense::click());
                let p = ui.painter_at(rect.expand(3.0));
                p.rect_filled(rect, 8.0, if resp.hovered() && exists { theme::bg3() } else { theme::bg2() });
                if resp.hovered() && exists {
                    p.rect_stroke(rect, 8.0, Stroke::new(1.5, theme::accent()), StrokeKind::Inside);
                }
                let th = Rect::from_min_size(rect.min + vec2(8.0, 8.0), vec2(220.0, 124.0));
                p.rect_filled(th, 5.0, Color32::BLACK);
                if let Some(t) = &tex {
                    let fr = super::library::fit_rect(th, t.aspect_ratio());
                    p.image(t.id(), fr, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                } else {
                    let fr = super::library::fit_rect(th.shrink(22.0), placeholder.aspect_ratio());
                    p.image(placeholder.id(), fr, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::from_white_alpha(150));
                }
                if !exists {
                    p.rect_filled(th, 5.0, Color32::from_rgba_unmultiplied(110, 0, 0, 170));
                    p.text(th.center(), egui::Align2::CENTER_CENTER, "File not found", egui::FontId::proportional(14.0), Color32::WHITE);
                }
                let name_g = p.layout(r.name.clone(), egui::FontId::proportional(14.0), Color32::WHITE, 220.0);
                p.galley(pos2(rect.min.x + 10.0, th.max.y + 6.0), name_g, Color32::WHITE);
                p.text(
                    pos2(rect.min.x + 10.0, th.max.y + 28.0),
                    egui::Align2::LEFT_TOP,
                    format!("{}×{} • {:.2} fps • {}", r.width, r.height, r.fps, crate::model::timecode(r.duration, r.fps.max(1.0)).trim_start_matches("00:")),
                    egui::FontId::proportional(11.0),
                    theme::text_dim(),
                );
                p.text(pos2(rect.min.x + 10.0, th.max.y + 44.0), egui::Align2::LEFT_TOP, ago(r.opened), egui::FontId::proportional(11.0), theme::text_dim());
                let resp = resp.on_hover_text(r.path.display().to_string());
                if resp.clicked() && exists {
                    open = Some(r.path.clone());
                }
                resp.context_menu(|ui| {
                    if ui.add_enabled(exists, egui::Button::new("Open")).clicked() {
                        open = Some(r.path.clone());
                        ui.close();
                    }
                    if ui.button("Show in folder").clicked() {
                        if let Some(d) = r.path.parent() {
                            crate::platform::open_path(d);
                        }
                        ui.close();
                    }
                    if ui.button("Remove from list").clicked() {
                        remove = Some(r.path.clone());
                        ui.close();
                    }
                });
            }
        });
    });
    if let Some(p) = remove {
        app.config.recent.retain(|r| r.path != p);
        app.config.save();
    }
    if let Some(p) = open {
        app.open_path(&p, &ctx);
    }
}

fn new_project(app: &mut App, ui: &mut egui::Ui) {
    let st = &mut app.launcher;
    ui.horizontal(|ui| {
        if ui.button("⬅ Back").clicked() {
            st.page = Page::Home;
        }
        ui.label(RichText::new("New Project").size(22.0).strong());
    });
    ui.add_space(12.0);
    let section = |ui: &mut egui::Ui, title: &str| {
        ui.add_space(10.0);
        ui.label(RichText::new(title).strong().size(14.0));
        ui.add_space(4.0);
    };
    section(ui, "Project name");
    ui.add(egui::TextEdit::singleline(&mut st.name).desired_width(360.0));

    section(ui, "Aspect ratio");
    ui.horizontal(|ui| {
        for (i, (label, aw, ah)) in ASPECTS.iter().enumerate() {
            let sel = st.aspect == i;
            let (r, resp) = ui.allocate_exact_size(vec2(112.0, 104.0), Sense::click());
            let p = ui.painter();
            p.rect_filled(r, 8.0, if sel { theme::accent_dim() } else if resp.hovered() { theme::bg3() } else { theme::bg2() });
            let box_area = Rect::from_center_size(r.center() - vec2(0.0, 14.0), vec2(64.0, 46.0));
            let k = (64.0 / *aw as f32).min(46.0 / *ah as f32);
            let shape = Rect::from_center_size(box_area.center(), vec2(*aw as f32 * k, *ah as f32 * k));
            p.rect_stroke(shape, 3.0, Stroke::new(2.0, if sel { Color32::WHITE } else { theme::text_dim() }), StrokeKind::Inside);
            let (ratio, name) = label.split_once(' ').unwrap_or((label, ""));
            p.text(pos2(r.center().x, r.max.y - 26.0), egui::Align2::CENTER_CENTER, ratio, egui::FontId::proportional(13.0), Color32::WHITE);
            p.text(pos2(r.center().x, r.max.y - 11.0), egui::Align2::CENTER_CENTER, name, egui::FontId::proportional(10.5), Color32::from_gray(200));
            if resp.clicked() {
                st.aspect = i;
            }
        }
    });

    section(ui, "Resolution");
    ui.horizontal_wrapped(|ui| {
        for (i, (label, _)) in RESOLUTIONS.iter().enumerate() {
            ui.selectable_value(&mut st.res, i, *label);
        }
    });

    section(ui, "Frame rate");
    ui.horizontal_wrapped(|ui| {
        for (i, (label, _, _)) in FPS.iter().enumerate() {
            ui.selectable_value(&mut st.fps, i, format!("{label} fps"));
        }
    });

    section(ui, "Location");
    ui.checkbox(&mut st.save_now, "Save the project file now");
    ui.add_enabled_ui(st.save_now, |ui| {
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut st.location).desired_width(360.0));
            if ui.button("Browse…").clicked() {
                if let Some(d) = rfd::FileDialog::new().set_directory(&st.location).pick_folder() {
                    st.location = d.display().to_string();
                }
            }
        });
    });
    let (w, h) = dims(st.aspect, st.res);
    let (_, fnum, fden) = FPS[st.fps];
    ui.add_space(10.0);
    ui.label(RichText::new(format!("{w} × {h} pixels  •  {:.3} fps  •  {} Hz audio", fnum as f64 / fden as f64, app.config.audio.default_sample_rate)).size(15.0).color(theme::accent()));
    let file = PathBuf::from(&st.location).join(format!("{}.msproj", sanitize(&st.name)));
    if st.save_now {
        ui.label(RichText::new(format!("Will be saved as {}", file.display())).small().color(theme::text_dim()));
        if file.exists() {
            ui.colored_label(theme::ORANGE, "⚠ A project with this name already exists there and will be overwritten.");
        }
    }
    ui.add_space(16.0);
    let create = ui.add(
        egui::Button::new(RichText::new("   Create Project   ").size(17.0).strong().color(Color32::WHITE)).fill(theme::accent()).min_size(vec2(200.0, 44.0)),
    );
    if create.clicked() {
        let name = if st.name.trim().is_empty() { "Untitled Project".to_string() } else { st.name.trim().to_string() };
        let settings = ProjectSettings { width: w, height: h, fps_num: fnum, fps_den: fden, sample_rate: app.config.audio.default_sample_rate, ..Default::default() };
        let path = if st.save_now {
            let dir = PathBuf::from(&st.location);
            if std::fs::create_dir_all(&dir).is_err() {
                app.notify_err(format!("Cannot create folder {}", dir.display()));
                return;
            }
            Some(file)
        } else {
            None
        };
        st.page = Page::Home;
        app.create_project(name, settings, path);
    }
}

fn sanitize(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' { c } else { '_' }).collect();
    let t = t.trim().to_string();
    if t.is_empty() { "Untitled".into() } else { t }
}

#[cfg(test)]
mod tests {
    use super::dims;

    #[test]
    fn resolution_math() {
        assert_eq!(dims(0, 0), (1280, 720));
        assert_eq!(dims(0, 1), (1920, 1080));
        assert_eq!(dims(0, 2), (2560, 1440));
        assert_eq!(dims(0, 3), (3840, 2160));
        assert_eq!(dims(0, 4), (2048, 1152));
        assert_eq!(dims(1, 1), (1080, 1920));
        assert_eq!(dims(2, 0), (720, 720));
    }
}
