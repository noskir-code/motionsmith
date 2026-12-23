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

#[derive(Clone, Debug, PartialEq)]
pub enum Payload {
    Media(Id),
    Effect(EffectKind),
    Transition(TransitionKind),
    Title(usize),
    Generator(usize),
    /// Index into built-in + user particle presets.
    Particles(usize),
    /// Index into the user's custom transitions.
    /// The user's transitions, then the built-in stingers from [`STINGER_BASE`].
    CustomTransition(usize),
    /// Index into built-in motion presets + user templates.
    Motion(usize),
    /// Index into the user's saved effect chains.
    EffectPreset(usize),
    /// Index into the built-in looks (effects_pro::looks).
    Look(usize),
    /// Index into the animation presets (animations::PRESETS).
    Animation(usize),
    /// Index into the scanned OpenFX plugins (ofx::plugins()).
    Ofx(usize),
    /// Index into the current stock search results (app.stock.items).
    Stock(usize),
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
    stinger_thumbs: HashMap<usize, TextureHandle>,
    motion_thumbs: HashMap<usize, TextureHandle>,
    fx_preset_thumbs: HashMap<usize, TextureHandle>,
    look_thumbs: HashMap<usize, TextureHandle>,
    media_filter: MediaFilter,
    /// Length of in / out animations (s).
    pub anim_len: f64,
    /// Speed curve that replaces the animation presets' own (None = theirs).
    pub anim_ease: Option<crate::keyframe::Easing>,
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
        self.motion_thumbs.clear();
        self.fx_preset_thumbs.clear();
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
            text: "Directed by\nYOUR NAME\n\nEdited with\nMotionsmith\n\nMusic\nSomebody Great\n\nThanks for watching".into(),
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
            ..base.clone()
        },
        vec![],
    ));
    // ---- box shapes
    let boxed = |text: &str, shape: BoxShape, color: [f32; 4], size: f32, x: f32, y: f32| TitleData {
        text: text.into(),
        size,
        bold: true,
        shadow: false,
        box_shape: shape,
        box_color: color,
        box_padding: size * 0.3,
        pos_x: x,
        pos_y: y,
        animation: TextAnimation::Pop,
        ..base.clone()
    };
    v.push(("Breaking News", TitleData { italic: true, uppercase: true, align: TextAlign::Left, animation: TextAnimation::SlideLeft, ..boxed("Breaking news", BoxShape::Slanted, [0.85, 0.06, 0.1, 1.0], 64.0, 0.2, 0.78) }, vec![]));
    v.push(("Speech Bubble", TitleData { color: [0.08, 0.08, 0.1, 1.0], box_radius: 30.0, ..boxed("Hello there!", BoxShape::SpeechBubble, [1.0, 1.0, 1.0, 1.0], 60.0, 0.35, 0.3) }, vec![]));
    v.push(("Thought Bubble", TitleData { color: [0.1, 0.1, 0.14, 1.0], bold: false, italic: true, ..boxed("Hmm… what if?", BoxShape::ThoughtBubble, [0.95, 0.96, 1.0, 1.0], 56.0, 0.65, 0.3) }, vec![]));
    v.push(("Ribbon Banner", TitleData { uppercase: true, box_border: 4.0, box_border_color: [1.0, 0.85, 0.35, 1.0], ..boxed("Grand opening", BoxShape::Ribbon, [0.7, 0.08, 0.12, 1.0], 64.0, 0.5, 0.5) }, vec![]));
    v.push(("Price Tag", TitleData { color: [0.1, 0.07, 0.0, 1.0], ..boxed("−50 %", BoxShape::Tag, [1.0, 0.8, 0.1, 1.0], 80.0, 0.75, 0.25) }, vec![]));
    v.push(("Arrow Callout", TitleData { uppercase: true, align: TextAlign::Left, ..boxed("Look here", BoxShape::Arrow, [0.1, 0.55, 1.0, 1.0], 54.0, 0.25, 0.4) }, vec![]));
    v.push(("Hexagon Badge", TitleData { uppercase: true, box_border: 3.0, ..boxed("Level up", BoxShape::Hexagon, [0.15, 0.1, 0.35, 0.95], 56.0, 0.5, 0.2) }, vec![]));
    v.push(("Pill Label", TitleData { size: 44.0, box_padding: 14.0, ..boxed("New episode", BoxShape::Pill, [0.2, 0.75, 0.45, 1.0], 44.0, 0.15, 0.1) }, vec![]));
    v.push(("Tech Frame", TitleData { uppercase: true, letter_spacing: 6.0, box_border: 3.0, color: [0.6, 0.95, 1.0, 1.0], glow: 10.0, ..boxed("System online", BoxShape::Brackets, [0.4, 0.9, 1.0, 1.0], 52.0, 0.5, 0.5) }, vec![]));
    v.push(("Cut-corner Card", TitleData { align: TextAlign::Left, box_border: 3.0, box_border_color: [1.0, 0.45, 0.1, 1.0], ..boxed("Chapter 2\nThe journey", BoxShape::CutCorners, [0.05, 0.05, 0.08, 0.9], 50.0, 0.3, 0.75) }, vec![]));
    v.push(("Underlined Heading", TitleData { shadow: true, ..boxed("Top 5 tips", BoxShape::Underline, [1.0, 0.3, 0.45, 1.0], 90.0, 0.5, 0.45) }, vec![]));
    // ---- comic book
    let ink = [0.05, 0.04, 0.06, 1.0];
    let comic = |text: &str, shape: BoxShape, fill: [f32; 4], size: f32, x: f32, y: f32| TitleData {
        italic: true,
        uppercase: true,
        box_border: 6.0,
        box_border_color: ink,
        outline_width: 5.0,
        outline_color: ink,
        ..boxed(text, shape, fill, size, x, y)
    };
    v.push(("Comic POW!", TitleData { color: [1.0, 0.92, 0.1, 1.0], ..comic("Pow!", BoxShape::Burst, [0.92, 0.12, 0.1, 1.0], 120.0, 0.5, 0.45) }, vec![]));
    v.push(("Comic BAM!", TitleData { color: [0.95, 0.15, 0.1, 1.0], ..comic("Bam!", BoxShape::Burst, [1.0, 0.85, 0.1, 1.0], 120.0, 0.3, 0.35) }, vec![]));
    v.push(("Comic ZAP!", TitleData { color: [1.0, 1.0, 1.0, 1.0], ..comic("Zap!", BoxShape::Burst, [0.15, 0.45, 1.0, 1.0], 110.0, 0.7, 0.4) }, vec![]));
    v.push(("Comic Shout", TitleData { color: ink, outline_width: 0.0, ..comic("Watch out!", BoxShape::Shout, [1.0, 1.0, 1.0, 1.0], 64.0, 0.55, 0.3) }, vec![]));
    v.push(("Comic Speech", TitleData { color: ink, italic: false, outline_width: 0.0, box_border: 5.0, box_radius: 40.0, ..comic("Let's go!", BoxShape::SpeechBubble, [1.0, 1.0, 1.0, 1.0], 58.0, 0.35, 0.28) }, vec![]));
    v.push(("Comic Caption", TitleData { color: ink, italic: false, outline_width: 0.0, box_border: 4.0, box_radius: 0.0, align: TextAlign::Left, animation: TextAnimation::Fade, ..comic("Meanwhile…", BoxShape::Rectangle, [1.0, 0.88, 0.35, 1.0], 48.0, 0.2, 0.1) }, vec![]));
    v.push(("Bubble Ellipse", TitleData { color: [0.15, 0.05, 0.0, 1.0], ..boxed("WOW!", BoxShape::Ellipse, [1.0, 0.85, 0.15, 1.0], 100.0, 0.5, 0.5) }, vec![]));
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

/// Texture for a media item's first frame (its library tile).
pub fn poster_texture(app: &mut App, ctx: &egui::Context, media: Id) -> Option<(TextureId, f32)> {
    let key = (media, usize::MAX);
    if let Some(t) = app.thumbs.get(&key) {
        return Some((t.id(), t.aspect_ratio()));
    }
    let th = app.store.map.read().get(&media)?.poster.clone()?;
    let ci = egui::ColorImage::from_rgba_unmultiplied([th.w, th.h], &th.rgba);
    let tex = ctx.load_texture(format!("poster-{media}"), ci, egui::TextureOptions::LINEAR);
    let r = (tex.id(), tex.aspect_ratio());
    app.thumbs.insert(key, tex);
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

thread_local! {
    /// Tile clicked this frame (starts a Monitor preview).
    static PREVIEW_REQ: std::cell::RefCell<Option<Payload>> = const { std::cell::RefCell::new(None) };
    /// Item currently previewed (highlighted).
    static PREVIEWING: std::cell::RefCell<Option<Payload>> = const { std::cell::RefCell::new(None) };
}

pub(super) fn tile(
    ui: &mut egui::Ui,
    id: egui::Id,
    payload: Payload,
    selected: bool,
    label: &str,
    sub: Option<&str>,
    draw: impl FnOnce(&egui::Painter, Rect),
) -> egui::Response {
    // dnd_drag_source places its contents before horizontal_wrapped can wrap,
    // so wrap manually when the next tile would overflow the panel.
    // (the wrapping layout's max_rect grows with each tile, so measure
    // against the visible area instead)
    let (tile_w, _) = tile_size();
    let right = ui.clip_rect().max.x.min(ui.max_rect().max.x) - 4.0;
    if ui.cursor().min.x + tile_w.x > right && ui.cursor().min.x > ui.max_rect().min.x + 1.0 {
        ui.end_row();
    }
    let previewing = PREVIEWING.with(|p| p.borrow().as_ref() == Some(&payload));
    let selected = selected || previewing;
    // One widget senses both click and drag. (`ui.dnd_drag_source` puts a
    // drag-only widget on top that swallows single clicks, which broke
    // click-to-preview.)
    let (tile, thumb_h) = tile_size();
    let (_, rect) = ui.allocate_space(tile);
    let resp = ui.interact(rect, id, Sense::click_and_drag());
    if resp.dragged() || resp.drag_started() {
        egui::DragAndDrop::set_payload(ui.ctx(), payload.clone());
    }
    // `k` scales the tile (1 in the grid, smaller for the drag ghost)
    let paint = |p: &egui::Painter, rect: Rect, hovered: bool, k: f32| {
        let bg = if selected { theme::accent_dim() } else if hovered { theme::bg3() } else { theme::bg2() };
        p.rect_filled(rect, 6.0 * k, bg);
        let img_rect = Rect::from_min_size(rect.min + vec2(4.0, 4.0) * k, vec2(rect.width() - 8.0 * k, (thumb_h - 4.0) * k));
        p.rect_filled(img_rect, 4.0 * k, theme::bg0());
        draw(p, img_rect);
        let text_pos = pos2(rect.min.x + 6.0 * k, rect.min.y + (thumb_h + 3.0) * k);
        let galley = p.layout(label.to_string(), egui::FontId::proportional(12.0 * k), Color32::from_gray(225), rect.width() - 10.0 * k);
        p.galley(text_pos, galley, Color32::WHITE);
        if let Some(s) = sub {
            p.text(pos2(img_rect.max.x - 3.0 * k, img_rect.max.y - 2.0 * k), egui::Align2::RIGHT_BOTTOM, s, egui::FontId::monospace(10.0 * k), Color32::WHITE);
        }
    };
    if resp.dragged() {
        // the tile follows the pointer while dragging
        let layer = egui::LayerId::new(egui::Order::Tooltip, id);
        if let Some(pos) = ui.ctx().pointer_interact_pos() {
            // smaller, and below the pointer so the drop target stays visible
            const GHOST: f32 = 0.7;
            let size = rect.size() * GHOST;
            let ghost = Rect::from_min_size(pos2(pos.x - size.x * 0.5, pos.y + 22.0), size);
            let mut p = ui.ctx().layer_painter(layer).with_clip_rect(ghost.expand(4.0));
            p.set_opacity(0.85);
            paint(&p, ghost, true, GHOST);
        }
        ui.painter_at(rect.expand(2.0)).rect_filled(rect, 6.0, theme::bg1());
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    } else {
        paint(&ui.painter_at(rect.expand(2.0)), rect, resp.hovered(), 1.0);
    }
    if resp.clicked() {
        PREVIEW_REQ.with(|p| *p.borrow_mut() = Some(payload));
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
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
    PREVIEWING.with(|p| *p.borrow_mut() = app.lib_preview.as_ref().map(|lp| lp.payload.clone()));
    PREVIEW_REQ.with(|p| *p.borrow_mut() = None);
    // vertical room bar
    egui::Panel::left("rooms")
        .exact_size(66.0)
        .resizable(false)
        .frame(egui::Frame::new().fill(theme::bg0()).inner_margin(egui::Margin::symmetric(4, 8)))
        .show(ui, |ui| {
            let rail_h = ui.available_height();
            egui::ScrollArea::vertical().id_salt("room-rail").scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                for (room, icon, name) in [
                    (Room::Media, "🎞", "Media"),
                    (Room::Effects, "✨", "Effects"),
                    (Room::Transitions, "🔀", "Transitions"),
                    (Room::Titles, "T", "Titles"),
                    (Room::Generators, "■", "Color"),
                    (Room::Particles, "★", "Particles"),
                    (Room::Motion, "🎬", "Motion"),
                    (Room::Animate, "〰", "Animate"),
                    (Room::Stock, "⬇", "Stock"),
                    (Room::Create, "✏", "Create"),
                    (Room::Mixer, "🔉", "Mixer"),
                ] {
                    let sel = app.room == room;
                    // shrink to fit short panels: icon-only cells when there is no room for labels
                    let cell_h = ((rail_h - 40.0) / 11.0 - 2.0).clamp(24.0, 50.0);
                    let compact = cell_h < 40.0;
                    let (rect, resp) = ui.allocate_exact_size(vec2(58.0, cell_h), Sense::click());
                    let p = ui.painter();
                    if sel {
                        p.rect_filled(rect, 6.0, theme::accent_dim());
                    } else if resp.hovered() {
                        p.rect_filled(rect, 6.0, theme::bg2());
                    }
                    let col = if sel { Color32::WHITE } else { theme::text_dim() };
                    if compact {
                        p.text(rect.center(), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(18.0), col);
                    } else {
                        p.text(rect.center() - vec2(0.0, 8.0), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(20.0), col);
                        p.text(rect.center() + vec2(0.0, 14.0), egui::Align2::CENTER_CENTER, name, egui::FontId::proportional(9.5), col);
                    }
                    if resp.on_hover_text(name).clicked() {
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
        });
    egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(8, 6))).show(ui, |ui| match app.room {
        Room::Media => media_room(app, ui),
        Room::Effects => effects_room(app, ui),
        Room::Transitions => transitions_room(app, ui),
        Room::Titles => titles_room(app, ui),
        Room::Generators => generators_room(app, ui),
        Room::Mixer => mixer_room(app, ui),
        Room::Particles => particles_room(app, ui),
        Room::Motion => motion_room(app, ui),
        Room::Animate => animate_room(app, ui),
        Room::Stock => super::stock::room(app, ui),
        Room::Create => create_room(app, ui),
    });
    if let Some(p) = PREVIEW_REQ.with(|p| p.borrow_mut().take()) {
        let same = app.lib_preview.as_ref().map(|lp| lp.payload == p).unwrap_or(false);
        if !same {
            super::lib_preview::start(app, p);
            super::dock::set_visible(app, super::dock::Pane::Monitor, true);
        }
    }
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
            let wm = app.watermark(ui.ctx());
            ui.vertical_centered(|ui| {
                ui.add(egui::Image::new((wm.id(), egui::vec2(150.0, 150.0 / wm.aspect_ratio()))).tint(Color32::from_white_alpha(170)));
                ui.label(RichText::new("Import video, audio and images").size(15.0));
                ui.label(RichText::new("Click “Import Media” or drop files onto the window.").color(theme::text_dim()));
            });
            return;
        }
        let mut remove = None;
        let mut add_to_tl = None;
        let mut proxy_cmd: Option<(Id, bool)> = None;
        ui.horizontal_wrapped(|ui| {
            for m in &items {
                // the first frame; a sound file shows its waveform, never a video
                let n = thumb_count(app, m.id);
                let tex = poster_texture(app, &ctx, m.id).or_else(|| if n > 0 { thumb_texture(app, &ctx, m.id, 0) } else { None });
                let pictured = m.has_video || m.kind != MediaKind::Audio;
                let peaks = if pictured { None } else { app.store.map.read().get(&m.id).and_then(|d| d.peaks.clone()) };
                let used = app.project.clips.iter().any(|c| c.media_id() == Some(m.id));
                let offline = !m.path.exists();
                let proxy_ready = crate::proxy::is_ready(&m.path);
                let proxy_state = app.proxies.status(&m.path);
                let proxies_on = app.config.proxy.enabled;
                let sub = match m.kind {
                    MediaKind::Image => "IMG".to_string(),
                    // the file's own frame rate (the project's for sound files)
                    _ => widgets::fmt_dur(m.duration, if m.fps > 0.0 { m.fps } else { app.project.settings.fps() }),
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
                    // proxy badge: P (ready; dimmed when proxies are off), progress while building
                    let br = egui::Rect::from_min_size(r.right_top() + vec2(-22.0, 3.0), vec2(19.0, 14.0));
                    if proxy_ready {
                        let col = if proxies_on { Color32::from_rgb(60, 170, 90) } else { Color32::from_gray(90) };
                        p.rect_filled(br, 3.0, col);
                        p.text(br.center(), egui::Align2::CENTER_CENTER, "P", egui::FontId::proportional(11.0), Color32::WHITE);
                    } else if let Some(st) = &proxy_state {
                        match st {
                            crate::proxy::Status::Building(f) => {
                                p.rect_filled(br, 3.0, Color32::from_black_alpha(170));
                                let fill = egui::Rect::from_min_size(br.min, vec2(br.width() * f.clamp(0.0, 1.0), br.height()));
                                p.rect_filled(fill, 3.0, theme::accent_dim());
                                p.text(br.center(), egui::Align2::CENTER_CENTER, "P", egui::FontId::proportional(11.0), Color32::WHITE);
                            }
                            crate::proxy::Status::Queued => {
                                p.rect_stroke(br, 3.0, egui::Stroke::new(1.0, Color32::from_gray(150)), egui::StrokeKind::Inside);
                                p.text(br.center(), egui::Align2::CENTER_CENTER, "P", egui::FontId::proportional(11.0), Color32::from_gray(150));
                            }
                            crate::proxy::Status::Failed(_) => {}
                        }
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
                    if m.kind == MediaKind::Video {
                        ui.separator();
                        if proxy_ready {
                            if ui.button("Delete proxy").on_hover_text("Edit with the original file again").clicked() {
                                proxy_cmd = Some((m.id, false));
                                ui.close();
                            }
                        } else if !matches!(proxy_state, Some(crate::proxy::Status::Building(_) | crate::proxy::Status::Queued)) {
                            if ui.button("Create proxy").on_hover_text("A lighter copy for smooth editing; exports still use the original").clicked() {
                                proxy_cmd = Some((m.id, true));
                                ui.close();
                            }
                        }
                        if let Some(crate::proxy::Status::Failed(e)) = &proxy_state {
                            if e != "deleted" {
                                ui.label(RichText::new(format!("Proxy failed: {e}")).small().color(theme::ORANGE));
                            }
                        }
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
        if let Some((id, make)) = proxy_cmd {
            if let Some(m) = app.project.media(id).cloned() {
                if make {
                    if !app.config.proxy.enabled {
                        app.config.proxy.enabled = true;
                        app.config.save();
                        app.notify("Proxies turned on — the Monitor will use them when they are ready");
                    }
                    app.proxies.enqueue(&m);
                } else {
                    let prefs = app.config.proxy.clone();
                    app.proxies.delete(&m, &prefs);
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
    ui.horizontal_wrapped(|ui| {
        if ui.button(RichText::new("✏ Effects Creator…").strong()).on_hover_text("Build your own effect chains").clicked() {
            app.fxcreator.open = true;
        }
        if ui.button("🌈 LUT Creator…").clicked() {
            app.lut.open = true;
        }
        if ui.button("🔌 Plugins…").on_hover_text("OpenFX (DaVinci Resolve format) plugins").clicked() {
            app.plugins.open = true;
        }
        ui.label(RichText::new("Click to preview · double-click or drag onto a clip to apply.").color(theme::text_dim()).small());
    });
    ui.separator();
    let ctx = ui.ctx().clone();
    if app.lib.sample.is_none() {
        app.lib.sample = Some(sample_images());
    }
    let mut apply = None;
    let mut apply_preset: Option<usize> = None;
    let mut apply_look: Option<usize> = None;
    let mut apply_ofx: Option<usize> = None;
    let mut edit_preset: Option<usize> = None;
    let mut delete_preset: Option<usize> = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        if !app.config.effect_presets.is_empty() {
            widgets::section(ui, "My Effects", true, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let list = app.config.effect_presets.clone();
                    for (i, (name, chain)) in list.iter().enumerate() {
                        if !matches(&search, name) {
                            continue;
                        }
                        let tex = app.lib.fx_preset_thumbs.entry(i).or_insert_with(|| {
                            let (a, _) = app.lib.sample.as_ref().unwrap();
                            let mut im = a.clone();
                            for e in chain.iter().filter(|e| e.enabled) {
                                effects::apply_full(e, &mut im, &FxCtx { local_t: 0.0, time: 0.5, scale: 0.12 });
                            }
                            let mut bg = Img::filled(im.w, im.h, [0.15, 0.15, 0.17, 1.0]);
                            img::composite(&mut bg, &im, img::BlendMode::Normal, 1.0);
                            img_texture(&ctx, format!("fxp-{i}-{name}"), &bg)
                        });
                        let (tid, asp) = (tex.id(), tex.aspect_ratio());
                        let resp = tile(ui, egui::Id::unique(("fxp", i, name.as_str())), Payload::EffectPreset(i), false, name, Some("mine"), |p, r| draw_tex(p, r, tid, asp))
                            .on_hover_text(chain.iter().map(|e| e.kind.label()).collect::<Vec<_>>().join(" › "));
                        if resp.double_clicked() {
                            apply_preset = Some(i);
                        }
                        resp.context_menu(|ui| {
                            if ui.button("Edit in Effects Creator").clicked() {
                                edit_preset = Some(i);
                                ui.close();
                            }
                            if ui.button("Delete").clicked() {
                                delete_preset = Some(i);
                                ui.close();
                            }
                        });
                    }
                });
            });
        }
        let ofx = crate::ofx::plugins();
        if ofx.iter().any(|p| matches(&search, &p.label) || matches(&search, &p.group)) {
            widgets::section(ui, "OpenFX Plugins (Resolve format)", true, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (i, p) in ofx.iter().enumerate() {
                        if !matches(&search, &p.label) && !matches(&search, &p.group) {
                            continue;
                        }
                        let group = p.group.rsplit('/').next().unwrap_or("").to_string();
                        let resp = tile(ui, egui::Id::unique(("ofx", i, p.id.as_str())), Payload::Ofx(i), false, &p.label, Some("OFX"), |pt, r| {
                            pt.rect_filled(r, 4.0, Color32::from_rgb(30, 34, 46));
                            pt.text(r.center() - vec2(0.0, 8.0), egui::Align2::CENTER_CENTER, "🔌", egui::FontId::proportional(r.height() * 0.32), theme::accent());
                            pt.text(r.center() + vec2(0.0, r.height() * 0.28), egui::Align2::CENTER_CENTER, &group, egui::FontId::proportional(10.0), theme::text_dim());
                        })
                        .on_hover_text(format!("{}\n{}\n{}", p.label, p.group, p.description));
                        if resp.double_clicked() {
                            apply_ofx = Some(i);
                        }
                    }
                });
            });
        }
        let looks = crate::effects_pro::looks();
        if looks.iter().any(|(n, _, _)| matches(&search, n)) {
            widgets::section(ui, "Looks (one-click grades)", true, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (i, (name, desc, chain)) in looks.iter().enumerate() {
                        if !matches(&search, name) {
                            continue;
                        }
                        let tex = app.lib.look_thumbs.entry(i).or_insert_with(|| {
                            let (a, _) = app.lib.sample.as_ref().unwrap();
                            let mut im = a.clone();
                            for e in chain {
                                effects::apply_full(e, &mut im, &FxCtx { local_t: 0.0, time: 0.5, scale: 0.12 });
                            }
                            let mut bg = Img::filled(im.w, im.h, [0.15, 0.15, 0.17, 1.0]);
                            img::composite(&mut bg, &im, img::BlendMode::Normal, 1.0);
                            img_texture(&ctx, format!("look-{i}"), &bg)
                        });
                        let (tid, asp) = (tex.id(), tex.aspect_ratio());
                        let resp = tile(ui, egui::Id::unique(("look", i)), Payload::Look(i), false, name, Some("look"), |p, r| draw_tex(p, r, tid, asp))
                            .on_hover_text(format!("{desc}\n{}", chain.iter().map(|e| e.kind.label()).collect::<Vec<_>>().join(" › ")));
                        if resp.double_clicked() {
                            apply_look = Some(i);
                        }
                    }
                });
            });
        }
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
                        if resp.double_clicked() {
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
    if let Some(i) = apply_preset {
        match app.selection.first().copied() {
            Some(id) => app.apply_effect_preset(i, id),
            None => app.notify_err("Select a clip first, or drag the effect onto a clip"),
        }
    }
    if let Some(i) = apply_ofx {
        match app.selection.first().copied() {
            Some(id) => app.apply_ofx(i, id),
            None => app.notify_err("Select a clip first, or drag the plugin onto a clip"),
        }
    }
    if let Some(i) = apply_look {
        match app.selection.first().copied() {
            Some(id) => app.apply_look(i, id),
            None => app.notify_err("Select a clip first, or drag the look onto a clip"),
        }
    }
    if let Some(i) = edit_preset {
        if let Some((n, chain)) = app.config.effect_presets.get(i).cloned() {
            app.fxcreator.chain = chain;
            app.fxcreator.name = n;
            app.fxcreator.editing = Some(i);
            app.fxcreator.open = true;
        }
    }
    if let Some(i) = delete_preset {
        if i < app.config.effect_presets.len() {
            app.config.effect_presets.remove(i);
            app.config.save();
            app.lib.forget_custom_thumbs();
        }
    }
    app.lib.search = search;
}

/// Payload index of the first built-in stinger transition.
pub const STINGER_BASE: usize = 1 << 20;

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
    ui.label(RichText::new("Click to preview · drag onto the start or end of a clip (or double-click) to apply.").color(theme::text_dim()).small());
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
                if ui.button(RichText::new("⚡ Create stinger…").strong()).on_hover_text("Cut hidden behind a full-frame motion graphic or video").clicked() {
                    app.tcreator.open_stinger();
                }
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
                    if resp.double_clicked() {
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
        widgets::section(ui, "Stingers", true, |ui| {
            ui.label(RichText::new("A full-frame animation covers the cut: the next clip appears behind it.").color(theme::text_dim()).small());
            ui.horizontal_wrapped(|ui| {
                for (i, (name, design)) in crate::transitions::stinger_presets().into_iter().enumerate() {
                    let label = name.trim_start_matches("Stinger:").trim().to_string();
                    if !matches(&search, &name) {
                        continue;
                    }
                    let tex = app.lib.stinger_thumbs.entry(i).or_insert_with(|| {
                        let (a, b) = app.lib.sample.as_ref().unwrap();
                        let im = crate::transitions::apply_custom(&design, a, b, 0.42);
                        let mut bg = Img::filled(im.w, im.h, [0.1, 0.1, 0.12, 1.0]);
                        img::composite(&mut bg, &im, img::BlendMode::Normal, 1.0);
                        img_texture(&ctx, format!("stg-{i}-{name}"), &bg)
                    });
                    let (tid, asp) = (tex.id(), tex.aspect_ratio());
                    let resp = tile(ui, egui::Id::unique(("stg", i)), Payload::CustomTransition(STINGER_BASE + i), false, &label, Some("stinger"), |p, r| draw_tex(p, r, tid, asp));
                    if resp.double_clicked() {
                        apply_custom = Some(STINGER_BASE + i);
                    }
                    resp.context_menu(|ui| {
                        if ui.button("Edit a copy in the Stinger Creator").clicked() {
                            edit_custom = Some(STINGER_BASE + i);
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
                        if resp.double_clicked() {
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
        if let Some((name, d)) = app.custom_transition(i) {
            app.tcreator.design = d;
            app.tcreator.name = name;
            // a built-in stinger is saved as a new transition of your own
            app.tcreator.editing = (i < STINGER_BASE).then_some(i);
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
    ui.label(RichText::new("Click to preview · drag to a track or double-click to add. Edit text in Properties.").color(theme::text_dim()).small());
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
                if resp.double_clicked() {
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
                    r.pool.use_proxies = true;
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
                if resp.double_clicked() {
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
    ui.horizontal_wrapped(|ui| {
        if ui.button(RichText::new("💫 Particle Creator…").strong()).clicked() {
            app.pcreator.open = true;
        }
        ui.label(RichText::new("Click to preview · drag to a track or double-click to add.").color(theme::text_dim()).small());
    });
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
                    // a one-off burst (explosion) is over by 2 s: show it at its peak
                    let t = if ps.rate <= 0.0 && ps.burst_every <= 0.0 { 0.6 } else { 2.2 };
                    let im = ps.render(t, w, h, w as f32 / 1920.0, 1920.0, 1080.0);
                    img::composite(&mut bg, &im, img::BlendMode::Normal, 1.0);
                    img_texture(&ctx, format!("ps-{i}-{name}"), &bg)
                });
                let (tid, asp) = (tex.id(), tex.aspect_ratio());
                let sub = if i >= built.len() { Some("mine") } else { None };
                let resp = tile(ui, egui::Id::unique(("ps", i, name.as_str())), Payload::Particles(i), false, &name, sub, |p, r| draw_tex(p, r, tid, asp));
                if resp.double_clicked() {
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

pub fn add_motion(app: &mut App, idx: usize, track: Option<Id>, t: f64) {
    let Some((name, mg)) = super::motion_designer::motion_preset(idx, &app.config.motion_templates) else { return };
    let dur = (mg.duration as f64).max(1.0);
    if app.add_clip_source(&name, ClipSource::MotionGraphic(mg), track, t, dur).is_some() {
        app.insp.tab = super::inspector::Tab::Source;
    }
}

/// Draw a little card animated by an animation preset (tile thumbnail).
fn draw_anim_thumb(p: &egui::Painter, r: Rect, idx: usize, t: f64, ease: Option<crate::keyframe::Easing>) {
    p.rect_filled(r, 4.0, Color32::from_rgb(24, 26, 32));
    let mut c = crate::model::Clip::new(0, "a", crate::model::ClipSource::Color([1.0; 4]), 0.0, 2.0);
    crate::animations::apply_with(&mut c, idx, 0.7, 1920.0, 1080.0, ease);
    let tr = &c.transform;
    let k = r.width() / 1920.0;
    let center = r.center() + vec2(tr.x.eval(t) * k, tr.y.eval(t) * k);
    let s = tr.scale.eval(t) / 100.0;
    let (sx, sy) = (s * tr.scale_x.eval(t) / 100.0, s * tr.scale_y.eval(t) / 100.0);
    let rot = tr.rotation.eval(t).to_radians();
    let op = (tr.opacity.eval(t) / 100.0).clamp(0.0, 1.0);
    let blur = c.effects.first().map(|e| e.params[0].eval(t)).unwrap_or(0.0);
    let half = vec2(r.height() * 0.42 * sx, r.height() * 0.3 * sy);
    let (sn, cs) = rot.sin_cos();
    let pts: Vec<egui::Pos2> = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
        .iter()
        .map(|(x, y)| {
            let v = vec2(x * half.x, y * half.y);
            center + vec2(v.x * cs - v.y * sn, v.x * sn + v.y * cs)
        })
        .collect();
    let a = (op * (1.0 - (blur / 60.0).min(0.6)) * 255.0) as u8;
    let clip = p.with_clip_rect(r);
    clip.add(egui::Shape::convex_polygon(pts, Color32::from_rgba_unmultiplied(90, 160, 255, a), egui::Stroke::new(1.0, Color32::from_white_alpha(a))));
    if half.x.abs() > 8.0 && half.y.abs() > 6.0 {
        clip.text(center, egui::Align2::CENTER_CENTER, "Aa", egui::FontId::proportional((half.y.abs() * 0.9).clamp(6.0, 22.0)), Color32::from_white_alpha(a));
    }
}

fn animate_room(app: &mut App, ui: &mut egui::Ui) {
    let mut search = std::mem::take(&mut app.lib.search);
    room_header(ui, "Animations", &mut search);
    if app.lib.anim_len <= 0.0 {
        app.lib.anim_len = 0.6;
    }
    ui.horizontal_wrapped(|ui| {
        ui.label("In / out length");
        ui.add(egui::DragValue::new(&mut app.lib.anim_len).range(0.1..=5.0).speed(0.02).suffix(" s"));
        ui.label("Speed").on_hover_text("How the animations speed up and slow down. “Preset's own” keeps each preset's curves (a pop overshoots, a drop bounces).");
        widgets::curve_combo_opt(ui, "anim-ease", &mut app.lib.anim_ease, "Preset's own", 120.0);
        ui.label(RichText::new("Click to preview · double-click or drag onto any clip. Keyframes stay editable.").color(theme::text_dim()).small());
    });
    ui.separator();
    let mut apply = None;
    let now = ui.input(|i| i.time);
    let anim_ease = app.lib.anim_ease;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        for phase in [crate::animations::Phase::In, crate::animations::Phase::Out, crate::animations::Phase::Loop] {
            let items: Vec<usize> = crate::animations::PRESETS.iter().enumerate().filter(|(_, p)| p.phase == phase && matches(&search, p.name)).map(|(i, _)| i).collect();
            if items.is_empty() {
                continue;
            }
            widgets::section(ui, phase.label(), true, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for i in items {
                        let pr = &crate::animations::PRESETS[i];
                        let id = egui::Id::unique(("anim", i));
                        let hovered = ui.ctx().memory(|m| m.data.get_temp::<bool>(id.with("hov"))).unwrap_or(false);
                        // static pose (mid-way) unless hovered, then it plays
                        let t = if hovered { (now % 2.4) as f64 - 0.2 } else if phase == crate::animations::Phase::Out { 1.6 } else { 0.35 };
                        let resp = tile(ui, id, Payload::Animation(i), false, pr.name, None, |p, r| draw_anim_thumb(p, r, i, t.clamp(0.0, 2.0), anim_ease))
                            .on_hover_text(pr.desc);
                        let h = resp.hovered();
                        ui.ctx().memory_mut(|m| m.data.insert_temp(id.with("hov"), h));
                        if h {
                            ui.ctx().request_repaint();
                        }
                        if resp.double_clicked() {
                            apply = Some(i);
                        }
                    }
                });
            });
        }
    });
    if let Some(i) = apply {
        match app.selection.first().copied() {
            Some(id) => app.apply_animation(i, id),
            None => app.notify_err("Select a clip first, or drag the animation onto a clip"),
        }
    }
    app.lib.search = search;
}

fn motion_room(app: &mut App, ui: &mut egui::Ui) {
    let mut search = std::mem::take(&mut app.lib.search);
    room_header(ui, "Motion Graphics", &mut search);
    ui.horizontal_wrapped(|ui| {
        if ui.button(RichText::new("🎬 Motion Designer…").strong()).on_hover_text("Design animated shapes and text with keyframes and repeaters").clicked() {
            app.mdesigner.open = true;
        }
        ui.label(RichText::new("Click to preview · drag to a track or double-click to add. Stingers are in the Transitions room.").color(theme::text_dim()).small());
    });
    ui.separator();
    let ctx = ui.ctx().clone();
    let built = crate::motion::presets().len();
    let total = super::motion_designer::motion_preset_count(&app.config.motion_templates);
    let mut add = None;
    let mut edit = None;
    let mut delete = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            for i in 0..total {
                let Some((name, mg)) = super::motion_designer::motion_preset(i, &app.config.motion_templates) else { continue };
                // the built-in stingers are transitions (Transitions room)
                if i < built && name.starts_with("Stinger") {
                    continue;
                }
                if !matches(&search, &name) {
                    continue;
                }
                let tex = app.lib.motion_thumbs.entry(i).or_insert_with(|| {
                    let im = super::motion_designer::preview_img(&mg, mg.duration * 0.5, 192, 108, 0, None);
                    img_texture(&ctx, format!("mg-{i}-{name}"), &im)
                });
                let (tid, asp) = (tex.id(), tex.aspect_ratio());
                let sub = if i >= built { Some("mine") } else { None };
                let resp = tile(ui, egui::Id::unique(("mg", i, name.as_str())), Payload::Motion(i), false, &name, sub, |p, r| draw_tex(p, r, tid, asp));
                if resp.double_clicked() {
                    add = Some(i);
                }
                resp.context_menu(|ui| {
                    if ui.button("Edit in Motion Designer").clicked() {
                        edit = Some(i);
                        ui.close();
                    }
                    if i >= built && ui.button("Delete template").clicked() {
                        delete = Some(i - built);
                        ui.close();
                    }
                });
            }
        });
    });
    if let Some(i) = add {
        let (t, tr) = (app.playhead, app.selected_video_track());
        add_motion(app, i, tr, t);
    }
    if let Some(i) = edit {
        if let Some((_, mg)) = super::motion_designer::motion_preset(i, &app.config.motion_templates) {
            app.mdesigner.mg = mg;
            app.mdesigner.layer = 0;
            app.mdesigner.open = true;
        }
    }
    if let Some(i) = delete {
        app.config.motion_templates.remove(i);
        app.config.save();
        app.lib.forget_custom_thumbs();
    }
    app.lib.search = search;
}

/// All the creative tools in one place.
fn create_room(app: &mut App, ui: &mut egui::Ui) {
    ui.label(RichText::new("Create").size(16.0).strong());
    ui.label(RichText::new("Design your own effects, transitions, graphics and looks.").color(theme::text_dim()).small());
    ui.separator();
    #[derive(Clone, Copy)]
    enum Tool {
        Motion,
        Stinger,
        Transition,
        Effects,
        Lut,
        Particles,
        Keyframes,
        Masks,
        Tracker,
        Record,
        Comic,
    }
    let tools = [
        (Tool::Motion, "🎬", "Motion Designer", "Animated shapes & text: lower thirds, logo reveals, motion design"),
        (Tool::Stinger, "⚡", "Stinger Creator", "Hide a cut behind a full-frame animation or a video with alpha"),
        (Tool::Transition, "🔀", "Transition Creator", "Reveal patterns, clip motion, blur, flash and graphic overlays"),
        (Tool::Effects, "✏", "Effects Creator", "Combine effects into your own reusable looks"),
        (Tool::Lut, "🌈", "LUT Creator", "Grade with curves and wheels, export a .cube LUT"),
        (Tool::Particles, "💫", "Particle Creator", "Fire, snow, confetti, sparks and custom emitters"),
        (Tool::Keyframes, "📈", "Keyframe Editor", "After Effects-style lanes and value graph"),
        (Tool::Masks, "⬛", "Mask Creator", "Shape and bezier masks on the selected clip"),
        (Tool::Tracker, "🎯", "Motion Tracker", "Track a point in a video: attach titles and graphics, or stabilize"),
        (Tool::Record, "🎙", "Record Audio", "Record a voice-over from a microphone onto the timeline"),
        (Tool::Comic, "🗯", "Comic Page Layout", "Turn the selected clips into the panels of a comic page"),
    ];
    let mut picked = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        let w = ui.available_width();
        let cols = ((w / 230.0).floor() as usize).max(1);
        let card_w = (w - 8.0 * (cols as f32 - 1.0)) / cols as f32 - 1.0;
        egui::Grid::new("create-cards").num_columns(cols).spacing([8.0, 8.0]).show(ui, |ui| {
            for (i, (tool, icon, name, desc)) in tools.iter().enumerate() {
                let (rect, resp) = ui.allocate_exact_size(vec2(card_w, 70.0), Sense::click());
                let p = ui.painter();
                p.rect_filled(rect, 8.0, if resp.hovered() { theme::accent_dim() } else { theme::bg2() });
                p.text(rect.left_center() + vec2(24.0, 0.0), egui::Align2::CENTER_CENTER, *icon, egui::FontId::proportional(24.0), Color32::WHITE);
                p.text(rect.left_top() + vec2(48.0, 12.0), egui::Align2::LEFT_TOP, *name, egui::FontId::proportional(14.0), Color32::WHITE);
                let galley = p.layout(desc.to_string(), egui::FontId::proportional(11.0), theme::text_dim(), (card_w - 56.0).max(40.0));
                p.galley(rect.left_top() + vec2(48.0, 32.0), galley, theme::text_dim());
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    picked = Some(*tool);
                }
                if (i + 1) % cols == 0 {
                    ui.end_row();
                }
            }
        });
    });
    match picked {
        Some(Tool::Motion) => app.mdesigner.open = true,
        Some(Tool::Stinger) => app.tcreator.open_stinger(),
        Some(Tool::Transition) => {
            app.tcreator.open = true;
            app.tcreator.editing = None;
        }
        Some(Tool::Effects) => app.fxcreator.open = true,
        Some(Tool::Lut) => app.lut.open = true,
        Some(Tool::Particles) => app.pcreator.open = true,
        Some(Tool::Keyframes) => app.kf_editor.open = true,
        Some(Tool::Tracker) => app.tracker.open = true,
        Some(Tool::Record) => app.recorder.open = true,
        Some(Tool::Comic) => app.comic.open = true,
        Some(Tool::Masks) => {
            if app.selection.is_empty() {
                app.notify_err("Select a video clip first");
            } else {
                super::dock::set_visible(app, super::dock::Pane::Properties, true);
                app.insp.tab = super::inspector::Tab::Masks;
            }
        }
        None => {}
    }
}

#[cfg(test)]
mod gallery {
    /// `FX_OUT=dir cargo test title_gallery -- --ignored`: raw 640×360 RGBA per preset.
    #[test]
    #[ignore]
    fn title_gallery() {
        let Ok(out) = std::env::var("FX_OUT") else { return };
        for (i, (name, t, _)) in super::title_presets().into_iter().enumerate() {
            let st = crate::text::TitleAnimState { scale: 1.0, alpha: 1.0, ..Default::default() };
            let im = crate::text::render_title(&t, 640, 360, 640.0 / 1920.0, &st);
            let mut bg = crate::img::Img::filled(640, 360, [0.3, 0.33, 0.38, 1.0]);
            crate::img::composite(&mut bg, &im, crate::img::BlendMode::Normal, 1.0);
            std::fs::write(format!("{out}/title_{i:02}.rgba"), bg.to_rgba8()).unwrap();
            println!("{i:02} {name}");
        }
    }
}
