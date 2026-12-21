//! Look & feel: switchable dark palettes, accent colour and UI scale.

use crate::config::{ThemeKind, UiPrefs};
use eframe::egui::{self, Color32, CornerRadius, Stroke, Visuals};
use std::sync::RwLock;

pub const ORANGE: Color32 = Color32::from_rgb(255, 150, 40);
pub const PLAYHEAD: Color32 = Color32::from_rgb(255, 70, 70);

pub const CLIP_VIDEO: Color32 = Color32::from_rgb(52, 98, 168);
pub const CLIP_AUDIO: Color32 = Color32::from_rgb(40, 132, 96);
pub const CLIP_TITLE: Color32 = Color32::from_rgb(140, 72, 170);
pub const CLIP_GEN: Color32 = Color32::from_rgb(178, 112, 40);
pub const CLIP_ADJ: Color32 = Color32::from_rgb(110, 110, 125);
pub const CLIP_IMAGE: Color32 = Color32::from_rgb(60, 120, 150);

pub const LABELS: [Color32; 8] = [
    Color32::TRANSPARENT,
    Color32::from_rgb(220, 70, 70),
    Color32::from_rgb(240, 160, 40),
    Color32::from_rgb(230, 210, 60),
    Color32::from_rgb(80, 190, 90),
    Color32::from_rgb(70, 170, 230),
    Color32::from_rgb(150, 100, 220),
    Color32::from_rgb(220, 110, 180),
];

pub const MARKER_COLORS: [Color32; 6] = [
    Color32::from_rgb(80, 200, 120),
    Color32::from_rgb(240, 180, 40),
    Color32::from_rgb(230, 80, 80),
    Color32::from_rgb(70, 160, 255),
    Color32::from_rgb(180, 110, 240),
    Color32::from_rgb(240, 240, 240),
];

pub const ACCENT_PRESETS: [(&str, [u8; 3]); 8] = [
    ("Blue", [56, 140, 255]),
    ("Orange", [255, 136, 30]),
    ("Green", [60, 190, 110]),
    ("Teal", [30, 190, 190]),
    ("Purple", [150, 100, 240]),
    ("Pink", [235, 80, 150]),
    ("Red", [230, 70, 70]),
    ("Gold", [220, 180, 50]),
];

#[derive(Clone, Copy)]
struct Palette {
    bg: [Color32; 4],
    accent: Color32,
    accent_dim: Color32,
    text_dim: Color32,
}

static PALETTE: RwLock<Palette> = RwLock::new(Palette {
    bg: [
        Color32::from_rgb(18, 19, 22),
        Color32::from_rgb(26, 27, 31),
        Color32::from_rgb(34, 36, 41),
        Color32::from_rgb(46, 48, 55),
    ],
    accent: Color32::from_rgb(56, 140, 255),
    accent_dim: Color32::from_rgb(34, 84, 156),
    text_dim: Color32::from_rgb(150, 154, 165),
});

fn pal() -> Palette {
    *PALETTE.read().unwrap()
}

pub fn bg0() -> Color32 {
    pal().bg[0]
}
pub fn bg1() -> Color32 {
    pal().bg[1]
}
pub fn bg2() -> Color32 {
    pal().bg[2]
}
pub fn bg3() -> Color32 {
    pal().bg[3]
}
pub fn accent() -> Color32 {
    pal().accent
}
pub fn accent_dim() -> Color32 {
    pal().accent_dim
}
pub fn text_dim() -> Color32 {
    pal().text_dim
}

fn backgrounds(kind: ThemeKind) -> [Color32; 4] {
    match kind {
        ThemeKind::Dark => [
            Color32::from_rgb(18, 19, 22),
            Color32::from_rgb(26, 27, 31),
            Color32::from_rgb(34, 36, 41),
            Color32::from_rgb(46, 48, 55),
        ],
        ThemeKind::Midnight => [
            Color32::from_rgb(12, 16, 28),
            Color32::from_rgb(18, 24, 40),
            Color32::from_rgb(26, 33, 54),
            Color32::from_rgb(38, 47, 72),
        ],
        ThemeKind::Graphite => [
            Color32::from_rgb(40, 41, 45),
            Color32::from_rgb(52, 54, 59),
            Color32::from_rgb(64, 66, 72),
            Color32::from_rgb(80, 83, 90),
        ],
        ThemeKind::Oled => [
            Color32::from_rgb(0, 0, 0),
            Color32::from_rgb(10, 10, 12),
            Color32::from_rgb(20, 20, 24),
            Color32::from_rgb(34, 34, 40),
        ],
    }
}

pub fn apply(ctx: &egui::Context, prefs: &UiPrefs) {
    let [r, g, b] = prefs.accent;
    let accent = Color32::from_rgb(r, g, b);
    let accent_dim = Color32::from_rgb((r as f32 * 0.6) as u8, (g as f32 * 0.6) as u8, (b as f32 * 0.6) as u8);
    let bg = backgrounds(prefs.theme);
    *PALETTE.write().unwrap() = Palette { bg, accent, accent_dim, text_dim: Color32::from_rgb(150, 154, 165) };

    let mut v = Visuals::dark();
    v.panel_fill = bg[1];
    v.window_fill = bg[2];
    v.extreme_bg_color = bg[0];
    v.faint_bg_color = bg[2];
    v.window_stroke = Stroke::new(1.0, bg[3]);
    v.window_corner_radius = CornerRadius::same(8);
    v.menu_corner_radius = CornerRadius::same(6);
    v.selection.bg_fill = accent_dim;
    v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    v.hyperlink_color = accent;
    let cr = CornerRadius::same(4);
    let lift = |c: Color32, k: u8| Color32::from_rgb(c.r().saturating_add(k), c.g().saturating_add(k), c.b().saturating_add(k));
    v.widgets.noninteractive.bg_fill = bg[1];
    v.widgets.noninteractive.weak_bg_fill = bg[1];
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, bg[3]);
    v.widgets.noninteractive.corner_radius = cr;
    v.widgets.inactive.bg_fill = bg[3];
    v.widgets.inactive.weak_bg_fill = bg[2];
    v.widgets.inactive.corner_radius = cr;
    v.widgets.hovered.bg_fill = lift(bg[3], 14);
    v.widgets.hovered.weak_bg_fill = lift(bg[3], 6);
    v.widgets.hovered.corner_radius = cr;
    v.widgets.active.bg_fill = accent_dim;
    v.widgets.active.weak_bg_fill = accent_dim;
    v.widgets.active.corner_radius = cr;
    v.widgets.open.corner_radius = cr;
    ctx.set_visuals(v);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = egui::vec2(6.0, 5.0);
        s.spacing.button_padding = egui::vec2(8.0, 4.0);
        s.spacing.interact_size.y = 22.0;
        s.spacing.slider_width = 130.0;
    });
    ctx.set_zoom_factor(prefs.scale.clamp(0.6, 2.5));
}

pub fn rgba(c: [f32; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(
        (c[0].clamp(0.0, 1.0) * 255.0) as u8,
        (c[1].clamp(0.0, 1.0) * 255.0) as u8,
        (c[2].clamp(0.0, 1.0) * 255.0) as u8,
        (c[3].clamp(0.0, 1.0) * 255.0) as u8,
    )
}
