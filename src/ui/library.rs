//! Library "rooms" (left panel): Media, Effects, Transitions, Titles,
//! Generators and the Audio Mixer. Tiles can be dragged to the timeline.

use super::{App, Room, theme, widgets};
use crate::effects::{self, Effect, EffectCategory, EffectKind, FxCtx};
use crate::img::{self, Img};
use crate::model::*;
use crate::text;
use crate::transitions::{self, Transition, TransitionGroup, TransitionKind};
use eframe::egui::{self, Color32, Rect, RichText, Sense, TextureHandle, TextureId, Vec2, pos2, vec2};
use std::collections::HashMap;

#[derive(Clone, Debug)]
pub enum Payload {
    Media(Id),
    Effect(EffectKind),
    Transition(TransitionKind),
    Title(usize),
    Generator(usize),
    /// Index into built-in + user particle presets.
    Particles(usize),
    /// Index into the user's custom transitions.
    CustomTransition(usize),
}

#[derive(Default)]
pub struct LibraryState {
    pub search: String,
    fx_thumbs: HashMap<EffectKind, TextureHandle>,
    tr_thumbs: HashMap<TransitionKind, TextureHandle>,
    title_thumbs: HashMap<usize, TextureHandle>,
    gen_thumbs: HashMap<usize, TextureHandle>,
    sample: Option<(Img, Img)>,
    particle_thumbs: HashMap<usize, TextureHandle>,
    custom_thumbs: HashMap<usize, TextureHandle>,
    media_filter: MediaFilter,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum MediaFilter {
    #[default]
    All,
    Video,
    Audio,
    Image,
}

thread_local! {
    static TILE_W: std::cell::Cell<f32> = const { std::cell::Cell::new(124.0) };
}

fn tile_size() -> (Vec2, f32) {
    let w = TILE_W.with(|c| c.get()).clamp(80.0, 260.0);
    let thumb_h = (w - 8.0) * 9.0 / 16.0 + 4.0;
    (vec2(w, thumb_h + 30.0), thumb_h)
}

impl LibraryState {
    pub fn forget_custom_thumbs(&mut self) {
        self.custom_thumbs.clear();
        self.particle_thumbs.clear();
    }
}

pub fn title_presets() -> Vec<(&'static str, TitleData, Vec<Effect>)> {
    let base = TitleData::default();
    let mut v = Vec::new();
    v.push(("Basic Title", base.clone(), vec![]));
    v.push((
        "Bold Outline",
        TitleData { size: 140.0, bold: true, outline_width: 6.0, animation: TextAnimation::Pop, text: "BIG NEWS".into(), ..base.clone() },
        vec![],
    ));
    v.push((
        "Lower Third",
        TitleData {
            text: "Jane Doe\nDirector of Photography".into(),
            size: 46.0,
            pos_x: 0.24,
            pos_y: 0.82,
            align: TextAlign::Left,
            box_color: [0.08, 0.35, 0.8, 0.9],
            box_padding: 20.0,
            shadow: false,
            animation: TextAnimation::SlideLeft,
            ..base.clone()
        },
        vec![],
    ));
    v.push((
        "Subtitle",
        TitleData {
            text: "This is a subtitle line".into(),
            size: 44.0,
            pos_y: 0.9,
            box_color: [0.0, 0.0, 0.0, 0.6],
            box_padding: 12.0,
            shadow: false,
            animation: TextAnimation::Fade,
            anim_duration: 0.2,
            ..base.clone()
        },
        vec![],
    ));
    v.push((
        "Typewriter",
        TitleData { text: "Once upon a time…".into(), size: 72.0, animation: TextAnimation::Typewriter, ..base.clone() },
        vec![],
    ));
    v.push((
        "Word by Word",
        TitleData { text: "One word at a time".into(), size: 84.0, bold: true, animation: TextAnimation::WordByWord, ..base.clone() },
        vec![],
    ));
    let mut glow = Effect::new(EffectKind::Glow);
    glow.params[0] = crate::keyframe::Anim::new(20.0);
    glow.params[2] = crate::keyframe::Anim::new(180.0);
    glow.color = [0.3, 0.9, 1.0, 1.0];
    v.push((
        "Neon Glow",
        TitleData { text: "NEON".into(), size: 160.0, color: [0.55, 0.95, 1.0, 1.0], shadow: false, animation: TextAnimation::Blur, ..base.clone() },
        vec![glow],
    ));
    v.push((
        "Cinematic",
        TitleData {
            text: "THE  JOURNEY".into(),
            size: 84.0,
            letter_spacing: 24.0,
            animation: TextAnimation::Blur,
            anim_duration: 1.2,
            ..base.clone()
        },
        vec![],
    ));
    v.push((
        "Rolling Credits",
        TitleData {
            text: "Directed by\nYOUR NAME\n\nEdited with\nMotionSmith\n\nMusic\nSomebody Great\n\nThanks for watching".into(),
            size: 54.0,
            line_spacing: 1.4,
            animation: TextAnimation::Credits,
            ..base.clone()
        },
        vec![],
    ));
    v.push((
        "Gradient Headline",
        TitleData {
            text: "GRADIENT".into(),
            size: 150.0,
            bold: true,
            color: [1.0, 0.85, 0.2, 1.0],
            gradient: Some([1.0, 0.2, 0.5, 1.0]),
            gradient_angle: 0.0,
            animation: TextAnimation::ZoomIn,
            shadow: true,
            ..base.clone()
        },
        vec![],
    ));
    v.push((
        "Glow Lower Third",
        TitleData {
            text: "Breaking Story".into(),
            size: 56.0,
            pos_x: 0.27,
            pos_y: 0.84,
            align: TextAlign::Left,
            glow: 18.0,
            glow_color: [0.2, 0.7, 1.0, 1.0],
            box_color: [0.02, 0.05, 0.12, 0.75],
            box_padding: 18.0,
            box_radius: 14.0,
            animation: TextAnimation::Rise,
            shadow: false,
            ..base.clone()
        },
        vec![],
    ));
    v.push((
        "News Ticker Bar",
        TitleData {
            text: "LIVE  •  Your headline scrolls in here".into(),
            size: 40.0,
            pos_y: 0.93,
            uppercase: true,
            box_color: [0.75, 0.05, 0.08, 0.95],
            box_full_width: true,
            box_padding: 14.0,
            animation: TextAnimation::SlideLeft,
            shadow: false,
            ..base.clone()
        },
        vec![],
    ));
    v.push((
        "Bouncy Letters",
        TitleData { text: "Hello World!".into(), size: 120.0, bold: true, color: [1.0, 0.95, 0.4, 1.0], outline_width: 5.0, animation: TextAnimation::Bounce, anim_duration: 1.2, ..base.clone() },
        vec![],
    ));
    v.push((
        "Wavy Text",
        TitleData { text: "good vibes".into(), size: 110.0, color: [0.6, 1.0, 0.9, 1.0], animation: TextAnimation::Wave, out_animation: Some(TextAnimation::Fade), ..base.clone() },
        vec![],
    ));
    v.push((
        "Letter Fade Quote",
        TitleData {
            text: "“Every frame tells a story.”".into(),
            size: 64.0,
            italic: true,
            animation: TextAnimation::LetterFade,
            anim_duration: 1.6,
            shadow: true,
            ..base.clone()
        },
        vec![],
    ));
    v.push((
        "Glitch Title",
        TitleData { text: "SYSTEM ERROR".into(), size: 120.0, bold: true, color: [0.4, 1.0, 0.6, 1.0], animation: TextAnimation::Glitch, uppercase: true, ..base.clone() },
        vec![],
    ));
    v.push((
        "Spin Badge",
        TitleData {
            text: "NEW!".into(),
            size: 90.0,
            bold: true,
            box_color: [1.0, 0.55, 0.0, 1.0],
            box_radius: 60.0,
            box_padding: 30.0,
            pos_x: 0.82,
            pos_y: 0.2,
            animation: TextAnimation::SpinIn,
            shadow: false,
            ..base.clone()
        },
        vec![],
    ));
    v.push((
        "Drop In",
        TitleData { text: "Chapter One".into(), size: 110.0, animation: TextAnimation::Drop, out_animation: Some(TextAnimation::Fade), ..base.clone() },
        vec![],
    ));
    v.push((
        "Minimal Caption",
        TitleData {
            text: "Lisbon, Portugal".into(),
            size: 40.0,
            pos_x: 0.12,
            pos_y: 0.9,
            align: TextAlign::Left,
            letter_spacing: 6.0,
            uppercase: true,
            shadow: false,
            animation: TextAnimation::Flicker,
            out_animation: Some(TextAnimation::Fade),
            ..base.clone()
        },
        vec![],
    ));
    v.push((
        "Sticker",
        TitleData {
            text: "SUBSCRIBE!".into(),
            size: 72.0,
            bold: true,
            color: [1.0, 1.0, 1.0, 1.0],
            box_color: [0.9, 0.1, 0.15, 1.0],
            box_padding: 22.0,
            pos_x: 0.8,
            pos_y: 0.15,
            animation: TextAnimation::Pop,
            italic: true,
            ..base
        },
        vec![],
    ));
    v
}

/// An effect with exaggerated settings so its thumbnail shows what it does.
fn demo_effect(k: EffectKind) -> Effect {
    let mut e = Effect::new(k);
    let defs = k.params();
    let demo: &[f32] = match k {
        EffectKind::BrightnessContrast => &[25.0, 60.0],
        EffectKind::Exposure => &[1.2, 0.0, 1.0],
        EffectKind::HueSaturation => &[120.0, 30.0, 0.0],
        EffectKind::Vibrance => &[100.0],
        EffectKind::Temperature => &[80.0, 0.0],
        EffectKind::Levels => &[60.0, 200.0, 1.0, 0.0, 255.0],
        EffectKind::LiftGammaGain => &[0.15, 1.6, 1.2],
        EffectKind::GaussianBlur => &[40.0, 100.0, 100.0],
        EffectKind::DirectionalBlur => &[90.0, 0.0],
        EffectKind::Sharpen => &[300.0, 3.0],
        EffectKind::Glow => &[50.0, 40.0, 250.0],
        EffectKind::DropShadow => &[60.0, 135.0, 30.0, 90.0],
        EffectKind::Mosaic => &[60.0],
        EffectKind::Noise => &[80.0, 1.0],
        EffectKind::ChromaticAberration => &[30.0],
        EffectKind::ChromaKey => &[40.0, 20.0, 50.0],
        EffectKind::LumaKey => &[55.0, 10.0, 0.0],
        EffectKind::WaveWarp => &[30.0, 160.0, 1.0, 0.0],
        EffectKind::Swirl => &[300.0, 80.0],
        _ => &[],
    };
    for (i, v) in demo.iter().enumerate().take(defs.len()) {
        e.params[i] = crate::keyframe::Anim::new(*v);
    }
    match k {
        EffectKind::ChromaKey => e.color = [0.3, 0.55, 0.75, 1.0],
        EffectKind::Tint => e.color = [1.0, 0.45, 0.2, 1.0],
        EffectKind::Vignette => e.params[0] = crate::keyframe::Anim::new(100.0),
        _ => {}
    }
    e
}

pub fn generators() -> Vec<(&'static str, ClipSource)> {
    vec![
        ("Black", ClipSource::Color([0.0, 0.0, 0.0, 1.0])),
        ("White", ClipSource::Color([1.0, 1.0, 1.0, 1.0])),
        ("Gray", ClipSource::Color([0.4, 0.4, 0.42, 1.0])),
        ("Red", ClipSource::Color([0.85, 0.12, 0.15, 1.0])),
        ("Chroma Green", ClipSource::Color([0.0, 0.85, 0.2, 1.0])),
        ("Royal Blue", ClipSource::Color([0.1, 0.25, 0.75, 1.0])),
        ("Sunset", ClipSource::Gradient { a: [0.98, 0.55, 0.2, 1.0], b: [0.55, 0.12, 0.5, 1.0], angle: 90.0, radial: false }),
        ("Ocean", ClipSource::Gradient { a: [0.0, 0.6, 0.7, 1.0], b: [0.02, 0.1, 0.35, 1.0], angle: 60.0, radial: false }),
        ("Purple Haze", ClipSource::Gradient { a: [0.45, 0.2, 0.85, 1.0], b: [0.95, 0.35, 0.6, 1.0], angle: 0.0, radial: false }),
        ("Spotlight", ClipSource::Gradient { a: [0.35, 0.35, 0.4, 1.0], b: [0.02, 0.02, 0.03, 1.0], angle: 0.0, radial: true }),
        (
            "Rectangle",
            ClipSource::Shape { kind: ShapeKind::Rectangle, w: 600.0, h: 340.0, fill: [0.1, 0.45, 0.95, 1.0], stroke: [1.0; 4], stroke_width: 0.0, corner: 0.0 },
        ),
        (
            "Rounded Box",
            ClipSource::Shape { kind: ShapeKind::Rectangle, w: 700.0, h: 160.0, fill: [0.0, 0.0, 0.0, 0.65], stroke: [1.0; 4], stroke_width: 0.0, corner: 40.0 },
        ),
        (
            "Circle",
            ClipSource::Shape { kind: ShapeKind::Ellipse, w: 400.0, h: 400.0, fill: [1.0, 0.75, 0.1, 1.0], stroke: [1.0; 4], stroke_width: 0.0, corner: 0.0 },
        ),
        (
            "Outline Frame",
            ClipSource::Shape { kind: ShapeKind::Rectangle, w: 1700.0, h: 900.0, fill: [0.0; 4], stroke: [1.0, 1.0, 1.0, 1.0], stroke_width: 10.0, corner: 24.0 },
        ),
        ("Adjustment Layer", ClipSource::Adjustment),
    ]
}

/// Texture for a media thumbnail (index into its thumbnail list).
pub fn thumb_texture(app: &mut App, ctx: &egui::Context, media: Id, idx: usize) -> Option<(TextureId, f32)> {
    if let Some(t) = app.thumbs.get(&(media, idx)) {
        return Some((t.id(), t.aspect_ratio()));
    }
    let map = app.store.map.read();
    let th = map.get(&media)?.thumbs.get(idx)?.clone();
    drop(map);
    let ci = egui::ColorImage::from_rgba_unmultiplied([th.w, th.h], &th.rgba);
    let tex = ctx.load_texture(format!("thumb-{media}-{idx}"), ci, egui::TextureOptions::LINEAR);
    let r = (tex.id(), tex.aspect_ratio());
    app.thumbs.insert((media, idx), tex);
    Some(r)
}

pub fn thumb_count(app: &App, media: Id) -> usize {
    app.store.map.read().get(&media).map(|d| d.thumbs.len()).unwrap_or(0)
}

fn img_texture(ctx: &egui::Context, name: String, img: &Img) -> TextureHandle {
    let ci = egui::ColorImage::from_rgba_unmultiplied([img.w, img.h], &img.to_rgba8());
    ctx.load_texture(name, ci, egui::TextureOptions::LINEAR)
}

fn sample_images() -> (Img, Img) {
    let (w, h) = (112usize, 63usize);
    let mut a = Img::new(w, h);
    let mut b = Img::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let u = x as f32 / w as f32;
            let v = y as f32 / h as f32;
            let d = ((u - 0.35).powi(2) + (v - 0.45).powi(2) * 0.4).sqrt();
            let sun = if d < 0.12 { 1.0 } else { 0.0 };
            a.px[y * w + x] = [0.1 + 0.3 * v + sun * 0.8, 0.35 + 0.3 * (1.0 - v) + sun * 0.6, 0.65 + sun * 0.1, 1.0].map(|c: f32| c.min(1.0));
            let stripe = if ((x + y) / 8) % 2 == 0 { 0.15 } else { 0.0 };
            b.px[y * w + x] = [0.95 - stripe, 0.5 + 0.3 * u - stripe, 0.3 + 0.4 * v, 1.0];
        }
    }
    (a, b)
}

fn tile(
    ui: &mut egui::Ui,
    id: egui::Id,
    payload: Payload,
    selected: bool,
    label: &str,
    sub: Option<&str>,
    draw: impl FnOnce(&egui::Painter, Rect),
) -> egui::Response {
    let mut out = None;
    // dnd_drag_source places its contents before horizontal_wrapped can wrap,
    // so wrap manually when the next tile would overflow the panel.
    // (the wrapping layout's max_rect grows with each tile, so measure
    // against the visible area instead)
    let (tile_w, _) = tile_size();
    let right = ui.clip_rect().max.x.min(ui.max_rect().max.x) - 4.0;
    if ui.cursor().min.x + tile_w.x > right && ui.cursor().min.x > ui.max_rect().min.x + 1.0 {
        ui.end_row();
    }
    ui.dnd_drag_source(id, payload, |ui| {
        let (tile, thumb_h) = tile_size();
        let (rect, resp) = ui.allocate_exact_size(tile, Sense::click());
        let p = ui.painter_at(rect.expand(2.0));
        let hovered = resp.hovered();
        let bg = if selected { theme::accent_dim() } else if hovered { theme::bg3() } else { theme::bg2() };
        p.rect_filled(rect, 6.0, bg);
        let img_rect = Rect::from_min_size(rect.min + vec2(4.0, 4.0), vec2(rect.width() - 8.0, thumb_h - 4.0));
        p.rect_filled(img_rect, 4.0, theme::bg0());
        draw(&p, img_rect);
        let text_pos = pos2(rect.min.x + 6.0, rect.min.y + thumb_h + 3.0);
        let galley = p.layout(label.to_string(), egui::FontId::proportional(12.0), Color32::from_gray(225), rect.width() - 10.0);
        p.galley(text_pos, galley, Color32::WHITE);
        if let Some(s) = sub {
            p.text(pos2(img_rect.max.x - 3.0, img_rect.max.y - 2.0), egui::Align2::RIGHT_BOTTOM, s, egui::FontId::monospace(10.0), Color32::WHITE);
        }
        out = Some(resp);
    });
    out.unwrap()
}

fn draw_tex(p: &egui::Painter, rect: Rect, tex: TextureId, aspect: f32) {
    let r = fit_rect(rect, aspect);
    p.image(tex, r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
}

pub fn fit_rect(rect: Rect, aspect: f32) -> Rect {
    let ra = rect.width() / rect.height();
    if aspect > ra {
        let h = rect.width() / aspect;
        Rect::from_center_size(rect.center(), vec2(rect.width(), h))
    } else {
        let w = rect.height() * aspect;
        Rect::from_center_size(rect.center(), vec2(w, rect.height()))
    }
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    TILE_W.with(|c| c.set(app.config.ui.tile_size));
    // vertical room bar
    egui::Panel::left("rooms")
        .exact_size(66.0)
        .resizable(false)
        .frame(egui::Frame::new().fill(theme::bg0()).inner_margin(egui::Margin::symmetric(4, 8)))
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                for (room, icon, name) in [
                    (Room::Media, "🎞", "Media"),
                    (Room::Effects, "✨", "Effects"),
                    (Room::Transitions, "🔀", "Transitions"),
                    (Room::Titles, "T", "Titles"),
                    (Room::Generators, "■", "Color"),
                    (Room::Particles, "★", "Particles"),
                    (Room::Mixer, "🔉", "Mixer"),
                ] {
                    let sel = app.room == room;
                    let (rect, resp) = ui.allocate_exact_size(vec2(58.0, 50.0), Sense::click());
                    let p = ui.painter();
                    if sel {
                        p.rect_filled(rect, 6.0, theme::accent_dim());
                    } else if resp.hovered() {
                        p.rect_filled(rect, 6.0, theme::bg2());
                    }
                    let col = if sel { Color32::WHITE } else { theme::text_dim() };
                    p.text(rect.center() - vec2(0.0, 8.0), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(20.0), col);
                    p.text(rect.center() + vec2(0.0, 14.0), egui::Align2::CENTER_CENTER, name, egui::FontId::proportional(9.5), col);
                    if resp.clicked() {
                        app.room = room;
                    }
                    ui.add_space(2.0);
                }
                ui.add_space(8.0);
                super::windows::undock_button(ui, &mut app.config.ui.undock_library, "library");
                if app.room == Room::Mixer {
                    super::windows::undock_button(ui, &mut app.config.ui.undock_mixer, "mixer");
                }
            });
        });
    egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(8, 6))).show(ui, |ui| match app.room {
        Room::Media => media_room(app, ui),
        Room::Effects => effects_room(app, ui),
        Room::Transitions => transitions_room(app, ui),
        Room::Titles => titles_room(app, ui),
        Room::Generators => generators_room(app, ui),
        Room::Mixer => mixer_room(app, ui),
        Room::Particles => particles_room(app, ui),
    });
}

fn room_header(ui: &mut egui::Ui, title: &str, search: &mut String) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).size(16.0).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(8.0);
            ui.add(egui::TextEdit::singleline(search).hint_text("🔍 Search").desired_width(140.0));
        });
    });
}

fn matches(search: &str, name: &str) -> bool {
    search.is_empty() || name.to_lowercase().contains(&search.to_lowercase())
}

fn media_room(app: &mut App, ui: &mut egui::Ui) {
    let mut search = std::mem::take(&mut app.lib.search);
    room_header(ui, "Media Library", &mut search);
    ui.horizontal(|ui| {
        if ui.button(RichText::new("📂 Import Media").strong()).clicked() {
            app.import_dialog();
        }
        for (f, l) in [(MediaFilter::All, "All"), (MediaFilter::Video, "Video"), (MediaFilter::Audio, "Audio"), (MediaFilter::Image, "Images")] {
            if widgets::tab(ui, app.lib.media_filter == f, l).clicked() {
                app.lib.media_filter = f;
            }
        }
    });
    ui.separator();
    let ctx = ui.ctx().clone();
    let items: Vec<MediaItem> = app
        .project
        .media
        .iter()
        .filter(|m| matches(&search, &m.name))
        .filter(|m| match app.lib.media_filter {
            MediaFilter::All => true,
            MediaFilter::Video => m.kind == MediaKind::Video,
            MediaFilter::Audio => m.kind == MediaKind::Audio,
            MediaFilter::Image => m.kind == MediaKind::Image,
        })
        .cloned()
        .collect();
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        if app.project.media.is_empty() {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("🎬").size(42.0).color(theme::text_dim()));
                ui.label(RichText::new("Import video, audio and images").size(15.0));
                ui.label(RichText::new("Click “Import Media” or drop files onto the window.").color(theme::text_dim()));
            });
            return;
        }
        let mut remove = None;
        let mut add_to_tl = None;
        ui.horizontal_wrapped(|ui| {
            for m in &items {
                let n = thumb_count(app, m.id);
                let tex = if n > 0 { thumb_texture(app, &ctx, m.id, n / 2) } else { None };
                let peaks = app.store.map.read().get(&m.id).and_then(|d| d.peaks.clone());
                let used = app.project.clips.iter().any(|c| c.media_id() == Some(m.id));
                let offline = !m.path.exists();
                let sub = match m.kind {
                    MediaKind::Image => "IMG".to_string(),
                    _ => widgets::fmt_dur(m.duration),
                };
                let resp = tile(ui, egui::Id::unique(("media", m.id)), Payload::Media(m.id), false, &m.name, Some(&sub), |p, r| {
                    if let Some((t, a)) = tex {
                        draw_tex(p, r, t, a);
                    } else if let Some(pk) = &peaks {
                        draw_mini_wave(p, r, pk);
                    } else {
                        let icon = match m.kind {
                            MediaKind::Audio => "🎵",
                            MediaKind::Image => "🖼",
                            MediaKind::Video => "🎞",
                        };
                        p.text(r.center(), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(26.0), theme::text_dim());
                    }
                    if used {
                        p.circle_filled(r.left_top() + vec2(8.0, 8.0), 4.0, theme::accent());
                    }
                    if offline {
                        p.rect_filled(r, 4.0, Color32::from_rgba_unmultiplied(120, 0, 0, 160));
                        p.text(r.center(), egui::Align2::CENTER_CENTER, "OFFLINE", egui::FontId::proportional(13.0), Color32::WHITE);
                    }
                });
                let resp = resp.on_hover_text(format!(
                    "{}\n{}{}\n{}",
                    m.path.display(),
                    if m.has_video { format!("{}×{} @ {:.2} fps  ", m.width, m.height, m.fps) } else { String::new() },
                    if m.has_audio { format!("audio {} Hz {}ch", m.audio_rate, m.audio_channels) } else { String::new() },
                    m.codec
                ));
                if resp.double_clicked() {
                    add_to_tl = Some(m.id);
                }
                resp.context_menu(|ui| {
                    if ui.button("Add to Timeline at Playhead").clicked() {
                        add_to_tl = Some(m.id);
                        ui.close();
                    }
                    if ui.button("Remove from Project").clicked() {
                        remove = Some(m.id);
                        ui.close();
                    }
                });
            }
        });
        if let Some(id) = add_to_tl {
            let m = app.project.media(id).cloned();
            if let Some(m) = m {
                let want = if m.has_video { TrackKind::Video } else { TrackKind::Audio };
                let track = app
                    .selected_tracks
                    .iter()
                    .copied()
                    .find(|id| app.project.track(*id).map(|t| t.kind == want).unwrap_or(false))
                    .or_else(|| app.project.tracks.iter().find(|t| t.kind == want).map(|t| t.id));
                if let Some(track) = track {
                    let t = app.playhead;
                    app.add_media_to_timeline(id, track, t);
                }
            }
        }
        if let Some(id) = remove {
            app.project.clips.retain(|c| c.media_id() != Some(id));
            app.project.media.retain(|m| m.id != id);
            app.store.map.write().remove(&id);
            app.selection.clear();
        }
    });
    app.lib.search = search;
}

fn draw_mini_wave(p: &egui::Painter, r: Rect, peaks: &[[f32; 2]]) {
    if peaks.is_empty() {
        return;
    }
    let n = r.width() as usize;
    let mid = r.center().y;
    let h = r.height() * 0.45;
    for i in 0..n {
        let a = i * peaks.len() / n;
        let b = ((i + 1) * peaks.len() / n).max(a + 1).min(peaks.len());
        let (mut mn, mut mx) = (0f32, 0f32);
        for pk in &peaks[a..b] {
            mn = mn.min(pk[0]);
            mx = mx.max(pk[1]);
        }
        let x = r.min.x + i as f32;
        p.line_segment([pos2(x, mid - mx * h), pos2(x, mid - mn * h)], egui::Stroke::new(1.0, theme::CLIP_AUDIO));
    }
}

fn effects_room(app: &mut App, ui: &mut egui::Ui) {
    let mut search = std::mem::take(&mut app.lib.search);
    room_header(ui, "Video Effects", &mut search);
    ui.label(RichText::new("Drag onto a clip, or click to apply to the selected clip.").color(theme::text_dim()).small());
    ui.separator();
    let ctx = ui.ctx().clone();
    if app.lib.sample.is_none() {
        app.lib.sample = Some(sample_images());
    }
    let mut apply = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        for cat in EffectCategory::ALL {
            let kinds: Vec<EffectKind> =
                EffectKind::ALL.iter().copied().filter(|k| k.category() == cat && matches(&search, k.label())).collect();
            if kinds.is_empty() {
                continue;
            }
            widgets::section(ui, cat.label(), true, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for k in kinds {
                        let tex = app.lib.fx_thumbs.entry(k).or_insert_with(|| {
                            let (a, _) = app.lib.sample.as_ref().unwrap();
                            let mut im = a.clone();
                            let e = demo_effect(k);
                            effects::apply(&e, &mut im, &FxCtx { local_t: 0.0, time: 0.5, scale: 0.12 });
                            let mut bg = Img::filled(im.w, im.h, [0.15, 0.15, 0.17, 1.0]);
                            img::composite(&mut bg, &im, img::BlendMode::Normal, 1.0);
                            img_texture(&ctx, format!("fx-{k:?}"), &bg)
                        });
                        let (tid, asp) = (tex.id(), tex.aspect_ratio());
                        let resp = tile(ui, egui::Id::unique(("fx", k)), Payload::Effect(k), false, k.label(), None, |p, r| draw_tex(p, r, tid, asp))
                            .on_hover_text(k.description());
                        if resp.clicked() {
                            apply = Some(k);
                        }
                    }
                });
            });
        }
    });
    if let Some(k) = apply {
        app.apply_effect(k, None);
    }
    app.lib.search = search;
}

fn transitions_room(app: &mut App, ui: &mut egui::Ui) {
    let mut search = std::mem::take(&mut app.lib.search);
    room_header(ui, "Transitions", &mut search);
    ui.horizontal(|ui| {
        ui.label("Default duration");
        ui.add(egui::DragValue::new(&mut app.tl.default_transition).range(0.1..=10.0).speed(0.05).suffix(" s"));
        if ui.button("Apply random to all cuts").on_hover_text("Adds a transition between every pair of adjacent clips on video tracks").clicked() {
            let mut n = 0;
            let ids: Vec<Id> = app.project.clips.iter().map(|c| c.id).collect();
            for (i, id) in ids.iter().enumerate() {
                let Some(c) = app.project.clip(*id) else { continue };
                if app.project.track(c.track).map(|t| t.kind != TrackKind::Video).unwrap_or(true) {
                    continue;
                }
                if app.project.adjacent_prev(c).is_some() {
                    let k = TransitionKind::ALL[(i * 7 + 3) % TransitionKind::ALL.len()];
                    let d = app.tl.default_transition;
                    for g in app.project.linked_group(*id) {
                        if let Some(c) = app.project.clip_mut(g) {
                            c.transition_in = Some(Transition::new(k, d.min(c.duration)));
                        }
                    }
                    n += 1;
                }
            }
            app.notify(format!("Added {n} transitions"));
        }
    });
    ui.label(RichText::new("Drag onto the start or end of a clip, or click to apply to the selected clip's start.").color(theme::text_dim()).small());
    ui.separator();
    let ctx = ui.ctx().clone();
    if app.lib.sample.is_none() {
        app.lib.sample = Some(sample_images());
    }
    let mut apply = None;
    let mut apply_custom: Option<usize> = None;
    let mut edit_custom: Option<usize> = None;
    let mut delete_custom: Option<usize> = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        widgets::section(ui, "My Transitions", true, |ui| {
            ui.horizontal(|ui| {
                if ui.button(RichText::new("✚ Create transition…").strong()).clicked() {
                    app.tcreator.open = true;
                    app.tcreator.editing = None;
                }
                ui.label(RichText::new("Design your own with the Transition Creator").small().color(theme::text_dim()));
            });
            ui.horizontal_wrapped(|ui| {
                let list = app.config.custom_transitions.clone();
                for (i, (name, design)) in list.iter().enumerate() {
                    if !matches(&search, name) {
                        continue;
                    }
                    let tex = app.lib.custom_thumbs.entry(i).or_insert_with(|| {
                        let (a, b) = app.lib.sample.as_ref().unwrap();
                        let im = crate::transitions::apply_custom(design, a, b, 0.45);
                        let mut bg = Img::filled(im.w, im.h, [0.1, 0.1, 0.12, 1.0]);
                        img::composite(&mut bg, &im, img::BlendMode::Normal, 1.0);
                        img_texture(&ctx, format!("ctr-{i}-{name}"), &bg)
                    });
                    let (tid, asp) = (tex.id(), tex.aspect_ratio());
                    let resp = tile(ui, egui::Id::unique(("ctr", i, name.as_str())), Payload::CustomTransition(i), false, name, Some("mine"), |p, r| draw_tex(p, r, tid, asp));
                    if resp.clicked() {
                        apply_custom = Some(i);
                    }
                    resp.context_menu(|ui| {
                        if ui.button("Edit in Transition Creator").clicked() {
                            edit_custom = Some(i);
                            ui.close();
                        }
                        if ui.button("Delete").clicked() {
                            delete_custom = Some(i);
                            ui.close();
                        }
                    });
                }
            });
        });
        for g in TransitionGroup::ALL {
            let kinds: Vec<TransitionKind> =
                TransitionKind::ALL.iter().copied().filter(|k| k.group() == g && matches(&search, k.label())).collect();
            if kinds.is_empty() {
                continue;
            }
            widgets::section(ui, g.label(), true, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for k in kinds {
                        let tex = app.lib.tr_thumbs.entry(k).or_insert_with(|| {
                            let (a, b) = app.lib.sample.as_ref().unwrap();
                            let im = transitions::apply(&Transition::new(k, 1.0), a, b, 0.42);
                            let mut bg = Img::filled(im.w, im.h, [0.1, 0.1, 0.12, 1.0]);
                            img::composite(&mut bg, &im, img::BlendMode::Normal, 1.0);
                            img_texture(&ctx, format!("tr-{k:?}"), &bg)
                        });
                        let (tid, asp) = (tex.id(), tex.aspect_ratio());
                        let resp = tile(ui, egui::Id::unique(("tr", k)), Payload::Transition(k), false, k.label(), None, |p, r| draw_tex(p, r, tid, asp));
                        if resp.clicked() {
                            apply = Some(k);
                        }
                    }
                });
            });
        }
    });
    if let Some(k) = apply {
        if let Some(id) = app.selection.first().copied() {
            app.apply_transition(k, id, true);
        } else {
            app.notify_err("Select a clip first, or drag the transition onto a clip edge");
        }
    }
    if let Some(i) = apply_custom {
        if let Some(id) = app.selection.first().copied() {
            app.apply_custom_transition(i, id, true);
        } else {
            app.notify_err("Select a clip first, or drag the transition onto a clip edge");
        }
    }
    if let Some(i) = edit_custom {
        if let Some((name, d)) = app.config.custom_transitions.get(i).cloned() {
            app.tcreator.design = d;
            app.tcreator.name = name;
            app.tcreator.editing = Some(i);
            app.tcreator.open = true;
        }
    }
    if let Some(i) = delete_custom {
        if i < app.config.custom_transitions.len() {
            app.config.custom_transitions.remove(i);
            app.config.save();
            app.lib.forget_custom_thumbs();
        }
    }
    app.lib.search = search;
}

fn titles_room(app: &mut App, ui: &mut egui::Ui) {
    let mut search = std::mem::take(&mut app.lib.search);
    room_header(ui, "Titles", &mut search);
    ui.label(RichText::new("Drag to a video track, or click to add at the playhead. Edit text in Properties.").color(theme::text_dim()).small());
    ui.separator();
    let ctx = ui.ctx().clone();
    let presets = title_presets();
    let mut add = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            for (i, (name, td, fx)) in presets.iter().enumerate() {
                if !matches(&search, name) {
                    continue;
                }
                let tex = app.lib.title_thumbs.entry(i).or_insert_with(|| {
                    let (w, h) = (224usize, 126usize);
                    let mut td = td.clone();
                    if td.animation == TextAnimation::Credits {
                        td.pos_y = 0.5;
                    }
                    let st = text::TitleAnimState { scale: 1.0, alpha: 1.0, ..Default::default() };
                    let mut im = text::render_title(&td, w, h, w as f32 / 1920.0, &st);
                    for e in fx {
                        effects::apply(e, &mut im, &FxCtx { local_t: 1.0, time: 1.0, scale: w as f32 / 1920.0 });
                    }
                    let mut bg = Img::filled(w, h, [0.16, 0.2, 0.28, 1.0]);
                    img::composite(&mut bg, &im, img::BlendMode::Normal, 1.0);
                    img_texture(&ctx, format!("title-{i}"), &bg)
                });
                let (tid, asp) = (tex.id(), tex.aspect_ratio());
                let resp = tile(ui, egui::Id::unique(("title", i)), Payload::Title(i), false, name, None, |p, r| draw_tex(p, r, tid, asp));
                if resp.clicked() {
                    add = Some(i);
                }
            }
        });
    });
    if let Some(i) = add {
        let t = app.playhead;
        let tr = app.selected_video_track();
        add_title(app, i, tr, t);
    }
    app.lib.search = search;
}

pub fn add_title(app: &mut App, idx: usize, track: Option<Id>, t: f64) {
    let presets = title_presets();
    let Some((name, td, fx)) = presets.get(idx).cloned() else { return };
    let dur = if td.animation == TextAnimation::Credits { 10.0 } else { app.config.edit.title_duration };
    if let Some(id) = app.add_clip_source(name, ClipSource::Title(td), track, t, dur) {
        if let Some(c) = app.project.clip_mut(id) {
            c.effects = fx;
        }
        app.insp.tab = super::inspector::Tab::Source;
    }
}

pub fn add_generator(app: &mut App, idx: usize, track: Option<Id>, t: f64) {
    let gens = generators();
    let Some((name, src)) = gens.get(idx).cloned() else { return };
    let dur = app.config.edit.image_duration;
    if app.add_clip_source(name, src, track, t, dur).is_some() {
        app.insp.tab = super::inspector::Tab::Source;
    }
}

fn generators_room(app: &mut App, ui: &mut egui::Ui) {
    let mut search = std::mem::take(&mut app.lib.search);
    room_header(ui, "Color Boards & Shapes", &mut search);
    ui.label(RichText::new("Solid colours, gradients, shapes and adjustment layers.").color(theme::text_dim()).small());
    ui.separator();
    let ctx = ui.ctx().clone();
    let gens = generators();
    let mut add = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            for (i, (name, src)) in gens.iter().enumerate() {
                if !matches(&search, name) {
                    continue;
                }
                let tex = app.lib.gen_thumbs.entry(i).or_insert_with(|| {
                    let mut p = Project::default();
                    p.settings.width = 1920;
                    p.settings.height = 1080;
                    let t = p.tracks[0].id;
                    p.clips.push(Clip::new(t, *name, src.clone(), 0.0, 1.0));
                    let mut r = crate::render::Renderer::new();
                    p.settings.background = [0.12, 0.12, 0.14, 1.0];
                    let im = r.render(&p, 0.5, 160, 90);
                    img_texture(&ctx, format!("gen-{i}"), &im)
                });
                let (tid, asp) = (tex.id(), tex.aspect_ratio());
                let resp = tile(ui, egui::Id::unique(("gen", i)), Payload::Generator(i), false, name, None, |p, r| {
                    draw_tex(p, r, tid, asp);
                    if matches!(src, ClipSource::Adjustment) {
                        p.text(r.center(), egui::Align2::CENTER_CENTER, "fx", egui::FontId::proportional(22.0), Color32::WHITE);
                    }
                });
                if resp.clicked() {
                    add = Some(i);
                }
            }
        });
    });
    if let Some(i) = add {
        let t = app.playhead;
        let tr = app.selected_video_track();
        add_generator(app, i, tr, t);
    }
    app.lib.search = search;
}

pub(super) fn mixer_room(app: &mut App, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("Audio Mixer").size(16.0).strong());
        ui.label(RichText::new("Click a track name for its audio effects").color(theme::text_dim()).small());
    });
    ui.separator();
    let peaks = app.audio.peaks();
    egui::ScrollArea::horizontal().auto_shrink([false, false]).show(ui, |ui| {
        ui.horizontal_top(|ui| {
            let ids: Vec<Id> = app.project.audio_tracks().map(|t| t.id).collect();
            for id in ids {
                let pk = app.audio.track_peak(id);
                let selected = app.selected_tracks.contains(&id);
                let Some(t) = app.project.track_mut(id) else { continue };
                let fx = t.audio_fx.iter().filter(|f| f.enabled).count();
                let name = t.name.clone();
                if strip(ui, &name, selected, fx, &mut t.volume_db, Some(&mut t.pan), Some((&mut t.muted, &mut t.solo)), Some(pk)) {
                    app.selected_tracks = vec![id];
                    app.selection.clear();
                    app.sel_transition = None;
                    super::dock::set_visible(app, super::dock::Pane::Properties, true);
                }
            }
            ui.separator();
            let mut mv = app.project.master_volume_db;
            strip(ui, "Master", false, 0, &mut mv, None, None, Some(peaks));
            app.project.master_volume_db = mv;
        });
    });
}

/// One mixer channel strip. Returns true when the name was clicked.
#[allow(clippy::too_many_arguments)]
fn strip(
    ui: &mut egui::Ui,
    name: &str,
    selected: bool,
    fx_count: usize,
    vol: &mut f32,
    pan: Option<&mut f32>,
    ms: Option<(&mut bool, &mut bool)>,
    meter: Option<[f32; 2]>,
) -> bool {
    let mut clicked = false;
    let fill = if selected { theme::accent_dim() } else { theme::bg2() };
    egui::Frame::new().fill(fill).corner_radius(6).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
        ui.set_width(86.0);
        ui.vertical_centered(|ui| {
            clicked = ui.add(egui::Label::new(RichText::new(name).strong()).sense(Sense::click())).on_hover_text("Track settings & audio effects").clicked();
            ui.label(RichText::new(if fx_count > 0 { format!("fx ×{fx_count}") } else { "no fx".into() }).small().color(if fx_count > 0 { theme::ORANGE } else { theme::text_dim() }));
            if let Some(pan) = pan {
                ui.add(egui::DragValue::new(pan).range(-100.0..=100.0).speed(1.0).prefix("Pan "));
            } else {
                ui.add_space(22.0);
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().slider_width = 180.0;
                ui.add(egui::Slider::new(vol, -60.0..=12.0).vertical().show_value(false));
                if let Some(m) = meter {
                    let (r, _) = ui.allocate_exact_size(vec2(14.0, 180.0), Sense::hover());
                    let p = ui.painter();
                    p.rect_filled(r, 2.0, theme::bg0());
                    for (i, v) in m.iter().enumerate() {
                        let db = 20.0 * v.max(1e-5).log10();
                        let k = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
                        let col = if db > -3.0 { Color32::from_rgb(240, 70, 60) } else if db > -12.0 { Color32::from_rgb(240, 200, 60) } else { Color32::from_rgb(70, 200, 110) };
                        let x0 = r.min.x + 1.0 + i as f32 * 6.0;
                        let bar = Rect::from_min_max(pos2(x0, r.max.y - k * r.height()), pos2(x0 + 5.0, r.max.y));
                        p.rect_filled(bar, 1.0, col);
                    }
                }
            });
            ui.label(format!("{:+.1} dB", vol));
            if ui.small_button("0 dB").clicked() {
                *vol = 0.0;
            }
            if let Some((m, s)) = ms {
                ui.horizontal(|ui| {
                    ui.toggle_value(m, "M").on_hover_text("Mute");
                    ui.toggle_value(s, "S").on_hover_text("Solo");
                });
            }
        });
    });
    clicked
}

pub fn add_particles(app: &mut App, idx: usize, track: Option<Id>, t: f64) {
    let Some((name, ps)) = super::designers::particle_preset(idx, &app.config.particle_presets) else { return };
    let dur = 6.0f64.max(app.config.edit.title_duration);
    if app.add_clip_source(&name, ClipSource::Particles(ps), track, t, dur).is_some() {
        app.insp.tab = super::inspector::Tab::Source;
    }
}

fn particles_room(app: &mut App, ui: &mut egui::Ui) {
    let mut search = std::mem::take(&mut app.lib.search);
    room_header(ui, "Particles", &mut search);
    ui.label(RichText::new("Particle generators — drag to a video track or click to add at the playhead. Design them in Properties.").color(theme::text_dim()).small());
    ui.separator();
    let ctx = ui.ctx().clone();
    let built = crate::particles::presets();
    let total = built.len() + app.config.particle_presets.len();
    let mut add = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            for i in 0..total {
                let Some((name, ps)) = super::designers::particle_preset(i, &app.config.particle_presets) else { continue };
                if !matches(&search, &name) {
                    continue;
                }
                let tex = app.lib.particle_thumbs.entry(i).or_insert_with(|| {
                    let (w, h) = (192usize, 108usize);
                    let mut bg = Img::filled(w, h, [0.05, 0.06, 0.1, 1.0]);
                    let im = ps.render(2.2, w, h, w as f32 / 1920.0, 1920.0, 1080.0);
                    img::composite(&mut bg, &im, img::BlendMode::Normal, 1.0);
                    img_texture(&ctx, format!("ps-{i}-{name}"), &bg)
                });
                let (tid, asp) = (tex.id(), tex.aspect_ratio());
                let sub = if i >= built.len() { Some("mine") } else { None };
                let resp = tile(ui, egui::Id::unique(("ps", i, name.as_str())), Payload::Particles(i), false, &name, sub, |p, r| draw_tex(p, r, tid, asp));
                if resp.clicked() {
                    add = Some(i);
                }
            }
        });
    });
    if let Some(i) = add {
        let t = app.playhead;
        let tr = app.selected_video_track();
        add_particles(app, i, tr, t);
    }
    app.lib.search = search;
}
