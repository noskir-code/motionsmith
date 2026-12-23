//! Motion graphics / motion design: animated shape & text layers with
//! keyframes, trim paths, in/out times and repeaters (copies with offset,
//! rotation, scale and time delay). Rendered on the CPU, deterministic.

use crate::img::{self, Img};
use crate::keyframe::{Anim, Easing};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::f32::consts::{PI, TAU};

/// Width of the reference canvas motion graphics are designed on (sizes are
/// in these pixels and scale with the project).
pub const REF_W: f32 = 1920.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum MgShape {
    Rect { w: f32, h: f32, radius: f32 },
    Ellipse { w: f32, h: f32 },
    Star { points: u32, inner: f32, outer: f32 },
    Polygon { sides: u32, radius: f32 },
    /// Horizontal line of `length` (trim draws part of it).
    Line { length: f32, thickness: f32 },
    /// Ring / arc; trim controls the swept angle.
    Ring { radius: f32, thickness: f32 },
    Text { text: String, size: f32, bold: bool },
    /// Built-in vector icon (`size` = its long side). Fill and stroke apply.
    Icon { icon: MgIcon, size: f32 },
}

/// Built-in vector icons for social / UI graphics.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum MgIcon {
    #[default]
    ThumbsUp,
    Bell,
    Heart,
    Play,
    Cursor,
    Check,
    Share,
    Comment,
    Fire,
    Lightning,
    Bookmark,
    MusicNote,
    Pin,
    ArrowUp,
    Star,
    Sparkle,
    Exclamation,
    Question,
    Lightbulb,
    Anger,
    SweatDrop,
    Zzz,
}

impl MgIcon {
    pub const ALL: [MgIcon; 22] = [
        MgIcon::ThumbsUp,
        MgIcon::Bell,
        MgIcon::Heart,
        MgIcon::Play,
        MgIcon::Cursor,
        MgIcon::Check,
        MgIcon::Share,
        MgIcon::Comment,
        MgIcon::Fire,
        MgIcon::Lightning,
        MgIcon::Bookmark,
        MgIcon::MusicNote,
        MgIcon::Pin,
        MgIcon::ArrowUp,
        MgIcon::Star,
        MgIcon::Sparkle,
        MgIcon::Exclamation,
        MgIcon::Question,
        MgIcon::Lightbulb,
        MgIcon::Anger,
        MgIcon::SweatDrop,
        MgIcon::Zzz,
    ];
    pub fn label(self) -> &'static str {
        match self {
            MgIcon::ThumbsUp => "Thumbs up (like)",
            MgIcon::Bell => "Bell",
            MgIcon::Heart => "Heart",
            MgIcon::Play => "Play",
            MgIcon::Cursor => "Mouse pointer",
            MgIcon::Check => "Check mark",
            MgIcon::Share => "Share arrow",
            MgIcon::Comment => "Comment bubble",
            MgIcon::Fire => "Flame",
            MgIcon::Lightning => "Lightning",
            MgIcon::Bookmark => "Bookmark",
            MgIcon::MusicNote => "Music note",
            MgIcon::Pin => "Location pin",
            MgIcon::ArrowUp => "Arrow up (swipe up)",
            MgIcon::Star => "Star",
            MgIcon::Sparkle => "Sparkle",
            MgIcon::Exclamation => "Exclamation mark",
            MgIcon::Question => "Question mark",
            MgIcon::Lightbulb => "Light bulb (idea)",
            MgIcon::Anger => "Anger mark (cartoon)",
            MgIcon::SweatDrop => "Sweat drop (cartoon)",
            MgIcon::Zzz => "Z (sleeping)",
        }
    }
    /// SVG shapes on a 24×24 grid.
    fn svg_body(self) -> &'static str {
        match self {
            MgIcon::ThumbsUp => r#"<path d="M2 10.5h4v10.5h-4z"/><path d="M7.5 10.5l4.2-7.2c.7-1.2 2.6-.8 2.6.7l-.6 4.9h5.6c1.3 0 2.2 1.2 1.9 2.4l-1.8 8c-.2.9-1 1.6-2 1.6h-9.9z"/>"#,
            MgIcon::Bell => r#"<path d="M12 3c-3.4 0-5.6 2.6-5.6 5.8v4.4l-2 3.3v1h15.2v-1l-2-3.3v-4.4c0-3.2-2.2-5.8-5.6-5.8z"/><circle cx="12" cy="19.6" r="2.2"/><circle cx="12" cy="2.6" r="1.3"/>"#,
            MgIcon::Heart => r#"<path d="M12 21c0 0-9-6-9-12.2 0-2.9 2.2-4.8 4.6-4.8 2 0 3.6 1.2 4.4 2.8.8-1.6 2.4-2.8 4.4-2.8 2.4 0 4.6 1.9 4.6 4.8 0 6.2-9 12.2-9 12.2z"/>"#,
            MgIcon::Play => r#"<path d="M7 4.2c0-.8.9-1.3 1.6-.9l11.4 7.8c.6.4.6 1.4 0 1.8l-11.4 7.8c-.7.4-1.6-.1-1.6-.9z"/>"#,
            MgIcon::Cursor => r#"<path d="M5 2.5v17l4.3-4 2.9 6.4 2.8-1.3-2.9-6.2h5.9z"/>"#,
            MgIcon::Check => r#"<path d="M3.5 12.5l2.5-2.5 4 4 8-8.5 2.5 2.5-10.5 11z"/>"#,
            MgIcon::Share => r#"<path d="M14 4l8 7.5-8 7.5v-4.3c-5.4 0-9 1.8-12 5.8 1-6.4 4.6-10.4 12-11.5z"/>"#,
            MgIcon::Comment => r#"<path d="M4 3.5h16c1.1 0 2 .9 2 2v9.5c0 1.1-.9 2-2 2h-10l-5 4.5v-4.5h-1c-1.1 0-2-.9-2-2v-9.5c0-1.1.9-2 2-2z"/>"#,
            MgIcon::Fire => r#"<path d="M12 22.5c-4.4 0-7.5-3-7.5-7.2 0-3.6 2.4-5.6 3.9-8.3.3 1.9 1.2 3.2 2.3 3.8.1-3.6 1.8-6.4 4.3-8.3-.3 2.9.9 4.6 2.3 6.4 1.3 1.6 2.2 3.4 2.2 6.2 0 4.3-3.1 7.4-7.5 7.4z"/>"#,
            MgIcon::Lightning => r#"<path d="M13.5 1.5l-9 12.5h6.5l-1.5 8.5 9-12.5h-6.5z"/>"#,
            MgIcon::Bookmark => r#"<path d="M6.5 2.5h11c.6 0 1 .4 1 1v18l-6.5-4.6-6.5 4.6v-18c0-.6.4-1 1-1z"/>"#,
            MgIcon::MusicNote => r#"<path d="M9 18.3a3.2 3.2 0 1 1-2-2.9v-11.9l13-2.2v13.3a3.2 3.2 0 1 1-2-2.9v-6.6l-9 1.6z"/>"#,
            MgIcon::Pin => r#"<path fill-rule="evenodd" d="M12 22.5s-7.2-7.4-7.2-12.8a7.2 7.2 0 0 1 14.4 0c0 5.4-7.2 12.8-7.2 12.8zM12 6.6a3 3 0 1 0 0 6 3 3 0 1 0 0-6z"/>"#,
            MgIcon::ArrowUp => r#"<path d="M12 2.5l8.5 9h-5.5v10h-6v-10h-5.5z"/>"#,
            MgIcon::Star => r#"<path d="M12 1.8l3.1 6.6 7.2.9-5.3 5 1.4 7.1-6.4-3.5-6.4 3.5 1.4-7.1-5.3-5 7.2-.9z"/>"#,
            MgIcon::Sparkle => r#"<path d="M12 1c.9 5.6 3.9 9.1 10 11-6.1 1.9-9.1 5.4-10 11-.9-5.6-3.9-9.1-10-11 6.1-1.9 9.1-5.4 10-11z"/>"#,
            MgIcon::Exclamation => r#"<path d="M9.3 2h5.4l-1.1 13.4h-3.2z"/><circle cx="12" cy="19.9" r="2.5"/>"#,
            MgIcon::Question => r#"<path d="M7.4 8.6c0-3.4 2.2-6.1 5.1-6.1 3 0 5.2 2.2 5.2 5.1 0 2.4-1.3 3.7-2.7 4.9-1.1.9-1.5 1.5-1.5 2.9v.8h-3.4v-1.3c0-2.3.9-3.5 2.3-4.6 1.1-.9 1.8-1.6 1.8-2.8 0-1.2-.7-2-1.7-2-1.1 0-1.8.9-1.9 3.1z"/><circle cx="12.2" cy="20" r="2.3"/>"#,
            MgIcon::Lightbulb => r#"<path d="M12 1.5c-4.1 0-7.2 3.1-7.2 7 0 2.7 1.3 4.3 2.7 5.8.8.9 1.3 1.6 1.3 2.7v.6h6.4v-.6c0-1.1.5-1.8 1.3-2.7 1.4-1.5 2.7-3.1 2.7-5.8 0-3.9-3.1-7-7.2-7z"/><path d="M8.8 18.8h6.4v1.7h-6.4z"/><path d="M9.7 21.4h4.6l-.7 1.5h-3.2z"/>"#,
            MgIcon::Anger => r#"<path id="q" d="M2.5 9.6c3.6 0 6.2-1.9 7-7.1h1.8c-.2 5.6-3.4 8.9-8.8 8.9z"/><path d="M2.5 9.6c3.6 0 6.2-1.9 7-7.1h1.8c-.2 5.6-3.4 8.9-8.8 8.9z" transform="rotate(90 12 12)"/><path d="M2.5 9.6c3.6 0 6.2-1.9 7-7.1h1.8c-.2 5.6-3.4 8.9-8.8 8.9z" transform="rotate(180 12 12)"/><path d="M2.5 9.6c3.6 0 6.2-1.9 7-7.1h1.8c-.2 5.6-3.4 8.9-8.8 8.9z" transform="rotate(270 12 12)"/>"#,
            MgIcon::SweatDrop => r#"<path d="M12 1.5c3.4 5.2 6.8 9.3 6.8 13.4a6.8 6.8 0 0 1-13.6 0c0-4.1 3.4-8.2 6.8-13.4z"/>"#,
            MgIcon::Zzz => r#"<path d="M4 3h16v3.4l-11 12.2h11v3.4h-16v-3.4l11-12.2h-11z"/>"#,
        }
    }
}

/// How keyframes (of a layer) or the whole graphic repeat.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum MgLoop {
    #[default]
    Off,
    /// Start over at the end.
    Loop,
    /// Play forwards, then backwards.
    PingPong,
}

impl MgLoop {
    pub const ALL: [MgLoop; 3] = [MgLoop::Off, MgLoop::Loop, MgLoop::PingPong];
    pub fn label(self) -> &'static str {
        match self {
            MgLoop::Off => "Play once",
            MgLoop::Loop => "Loop",
            MgLoop::PingPong => "Ping-pong",
        }
    }
    /// Map time `t` into one cycle of length `period`.
    pub fn map(self, t: f32, period: f32) -> f32 {
        if period <= 1e-3 || t <= period {
            return t;
        }
        match self {
            MgLoop::Off => t,
            MgLoop::Loop => t.rem_euclid(period),
            MgLoop::PingPong => {
                let c = t.rem_euclid(2.0 * period);
                if c > period { 2.0 * period - c } else { c }
            }
        }
    }
}

impl MgShape {
    pub fn label(&self) -> &'static str {
        match self {
            MgShape::Rect { .. } => "Rectangle",
            MgShape::Ellipse { .. } => "Ellipse",
            MgShape::Star { .. } => "Star",
            MgShape::Polygon { .. } => "Polygon",
            MgShape::Line { .. } => "Line",
            MgShape::Ring { .. } => "Ring / Arc",
            MgShape::Text { .. } => "Text",
            MgShape::Icon { .. } => "Icon",
        }
    }

    pub fn defaults() -> Vec<MgShape> {
        vec![
            MgShape::Rect { w: 400.0, h: 120.0, radius: 0.0 },
            MgShape::Ellipse { w: 240.0, h: 240.0 },
            MgShape::Star { points: 5, inner: 60.0, outer: 140.0 },
            MgShape::Polygon { sides: 6, radius: 120.0 },
            MgShape::Line { length: 600.0, thickness: 10.0 },
            MgShape::Ring { radius: 160.0, thickness: 16.0 },
            MgShape::Text { text: "MOTION".into(), size: 110.0, bold: true },
            MgShape::Icon { icon: MgIcon::ThumbsUp, size: 160.0 },
        ]
    }
}

/// Copies of a layer, each offset in space and time (AE repeater / Cinema 4D cloner-lite).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Repeater {
    pub count: u32,
    /// Offset per copy in project pixels.
    pub dx: f32,
    pub dy: f32,
    /// Degrees per copy (around the layer position).
    pub rotate: f32,
    /// Scale multiplier per copy (1 = same size).
    pub scale: f32,
    /// Opacity multiplier per copy.
    pub opacity: f32,
    /// Time delay per copy in seconds.
    pub delay: f32,
}

impl Default for Repeater {
    fn default() -> Self {
        Self { count: 4, dx: 120.0, dy: 0.0, rotate: 0.0, scale: 1.0, opacity: 1.0, delay: 0.08 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MgLayer {
    pub name: String,
    pub enabled: bool,
    pub shape: MgShape,
    /// Position (0..1 of the frame).
    pub x: Anim,
    pub y: Anim,
    /// Percent.
    pub scale: Anim,
    pub rotation: Anim,
    pub opacity: Anim,
    /// Trim path / reveal (0..100 %).
    pub trim: Anim,
    pub fill: [f32; 4],
    pub stroke: [f32; 4],
    pub stroke_width: f32,
    /// Layer in / out times (seconds, relative to the graphic).
    pub start: f32,
    pub end: f32,
    pub additive: bool,
    pub repeater: Option<Repeater>,
    /// Shape centre relative to the layer position (AE anchor point, inverted):
    /// rotation / scale / repeater pivot around the position, not the shape.
    pub offset: [f32; 2],
    /// Repeat this layer's keyframes (e.g. a bell that keeps ringing).
    pub loop_keys: MgLoop,
    /// Length of one cycle in seconds (0 = up to the last keyframe).
    pub loop_period: f32,
    /// Travel along a path: the layer follows it, X / Y then offset it from
    /// the frame centre (0.5, 0.5 = right on the path).
    pub path: Option<crate::paths::MotionPath>,
}

impl Default for MgLayer {
    fn default() -> Self {
        Self {
            name: "Layer".into(),
            enabled: true,
            shape: MgShape::Rect { w: 400.0, h: 120.0, radius: 0.0 },
            x: Anim::new(0.5),
            y: Anim::new(0.5),
            scale: Anim::new(100.0),
            rotation: Anim::new(0.0),
            opacity: Anim::new(100.0),
            trim: Anim::new(100.0),
            fill: [0.2, 0.6, 1.0, 1.0],
            stroke: [1.0, 1.0, 1.0, 1.0],
            stroke_width: 0.0,
            start: 0.0,
            end: 60.0,
            additive: false,
            repeater: None,
            offset: [0.0, 0.0],
            loop_keys: MgLoop::Off,
            loop_period: 0.0,
            path: None,
        }
    }
}

impl MgLayer {
    pub fn new(shape: MgShape) -> Self {
        Self { name: shape.label().into(), shape, ..Default::default() }
    }

    /// Time of the last keyframe of any property.
    pub fn last_key(&self) -> f32 {
        [&self.x, &self.y, &self.scale, &self.rotation, &self.opacity, &self.trim]
            .iter()
            .filter_map(|a| a.keys.last().map(|k| k.t as f32))
            .fold(0.0, f32::max)
    }

    /// Layer-local time after keyframe looping.
    fn key_time(&self, lt: f32) -> f32 {
        if self.loop_keys == MgLoop::Off {
            return lt;
        }
        let period = if self.loop_period > 0.0 { self.loop_period } else { self.last_key() };
        self.loop_keys.map(lt, period)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MotionGraphic {
    pub layers: Vec<MgLayer>,
    /// Natural length of the animation (seconds); used by stingers and previews.
    pub duration: f32,
    /// Optional solid background (alpha 0 = transparent).
    pub background: [f32; 4],
    /// Repeat the whole graphic every `duration` seconds on the timeline.
    pub looping: MgLoop,
}

impl Default for MotionGraphic {
    fn default() -> Self {
        Self { layers: vec![MgLayer::default()], duration: 3.0, background: [0.0; 4], looping: MgLoop::Off }
    }
}

/// Signed distance of a shape (project px, layer space; negative inside).
fn sdf(shape: &MgShape, x: f32, y: f32, trim: f32) -> f32 {
    match shape {
        MgShape::Rect { w, h, radius } => {
            // trim reveals the rectangle from left to right
            let hw = w / 2.0;
            let hh = h / 2.0;
            let r = radius.min(hw).min(hh).max(0.0);
            let qx = x.abs() - (hw - r);
            let qy = y.abs() - (hh - r);
            let d = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r;
            let reveal = -hw + w * trim;
            d.max(x - reveal)
        }
        MgShape::Ellipse { w, h } => {
            let (a, b) = ((w / 2.0).max(0.5), (h / 2.0).max(0.5));
            let k = ((x / a).powi(2) + (y / b).powi(2)).sqrt();
            let d = (k - 1.0) * a.min(b);
            if trim < 0.999 {
                let ang = (y.atan2(x) + PI) / TAU;
                if ang > trim {
                    return d.max(1.0);
                }
            }
            d
        }
        MgShape::Star { points, inner, outer } => {
            let n = (*points).max(2) as f32;
            let r = (x * x + y * y).sqrt();
            let a = y.atan2(x) + PI / 2.0;
            let f = ((a * n / TAU).rem_euclid(1.0) * 2.0 - 1.0).abs();
            r - (inner + (outer - inner) * f) * trim.max(0.0)
        }
        MgShape::Polygon { sides, radius } => {
            let n = (*sides).max(3) as f32;
            let a = y.atan2(x) + PI / 2.0;
            let seg = TAU / n;
            let k = (seg / 2.0).cos() / ((a.rem_euclid(seg)) - seg / 2.0).cos();
            (x * x + y * y).sqrt() - radius * k * trim.max(0.0)
        }
        MgShape::Line { length, thickness } => {
            let x0 = -length / 2.0;
            let x1 = x0 + length * trim;
            let cx = x.clamp(x0, x1.max(x0));
            ((x - cx).powi(2) + y * y).sqrt() - thickness / 2.0
        }
        MgShape::Ring { radius, thickness } => {
            let r = (x * x + y * y).sqrt();
            let d = (r - radius).abs() - thickness / 2.0;
            if trim < 0.999 {
                // clockwise from 12 o'clock
                let ang = ((x.atan2(-y)) / TAU).rem_euclid(1.0);
                if ang > trim {
                    return d.max(1.0);
                }
            }
            d
        }
        MgShape::Text { .. } | MgShape::Icon { .. } => 1e6,
    }
}

fn shape_extent(shape: &MgShape) -> f32 {
    match shape {
        MgShape::Rect { w, h, .. } => (w * w + h * h).sqrt() / 2.0,
        MgShape::Ellipse { w, h } => w.max(*h) / 2.0,
        MgShape::Star { outer, .. } => *outer,
        MgShape::Polygon { radius, .. } => *radius,
        MgShape::Line { length, thickness } => length / 2.0 + thickness,
        MgShape::Ring { radius, thickness } => radius + thickness,
        MgShape::Text { size, text, .. } => size * text.chars().count().max(1) as f32 * 0.4 + size,
        MgShape::Icon { size, .. } => size * 0.75,
    }
}

/// One drawn copy of a layer at a moment: where, how big, how visible.
pub(crate) struct Inst<'a> {
    pub layer: &'a MgLayer,
    /// Project px.
    pub pos: [f32; 2],
    pub s: f32,
    /// Sine and cosine of the copy's rotation.
    pub rs: f32,
    pub rc: f32,
    /// The copy's rotation in degrees (for text).
    pub rot: f32,
    pub op: f32,
    pub trim: f32,
}

impl MotionGraphic {
    /// The copies to draw at `t`, bottom first.
    pub(crate) fn instances(&self, t: f32, pw: f32, ph: f32) -> Vec<Inst<'_>> {
        let t = self.looping.map(t, self.duration);
        let mut out = vec![];
        for layer in self.layers.iter().filter(|l| l.enabled) {
            let rep = layer.repeater.clone().unwrap_or(Repeater { count: 1, dx: 0.0, dy: 0.0, rotate: 0.0, scale: 1.0, opacity: 1.0, delay: 0.0 });
            for i in 0..rep.count.clamp(1, 200) {
                let fi = i as f32;
                let lt = t - layer.start - fi * rep.delay;
                if lt < 0.0 || t > layer.end {
                    continue;
                }
                let lt64 = layer.key_time(lt) as f64;
                let mut base = [layer.x.eval(lt64) * pw, layer.y.eval(lt64) * ph];
                let mut turn = 0.0;
                if let Some(mp) = &layer.path {
                    let (p, a) = mp.at(layer.key_time(lt), layer.end.min(self.duration.max(layer.start + 0.01)) - layer.start, pw, ph);
                    base = [p[0] + base[0] - pw / 2.0, p[1] + base[1] - ph / 2.0];
                    turn = a;
                }
                let rot0 = (layer.rotation.eval(lt64) + turn).to_radians();
                // copies are laid out along the (rotated) repeater offset
                let rr = (rep.rotate * fi).to_radians();
                let (rs, rc) = (rot0 + rr).sin_cos();
                let off = [rep.dx * fi, rep.dy * fi];
                let (ors, orc) = rot0.sin_cos();
                let pos = [base[0] + off[0] * orc - off[1] * ors, base[1] + off[0] * ors + off[1] * orc];
                let s = layer.scale.eval(lt64) / 100.0 * rep.scale.powf(fi);
                let op = (layer.opacity.eval(lt64) / 100.0).clamp(0.0, 1.0) * rep.opacity.powf(fi);
                let trim = (layer.trim.eval(lt64) / 100.0).clamp(0.0, 1.0);
                if op <= 0.002 || s.abs() < 1e-4 {
                    continue;
                }
                let rot = layer.rotation.eval(lt64) + turn + rep.rotate * fi;
                out.push(Inst { layer, pos, s, rs, rc, rot, op, trim });
            }
        }
        out
    }

    /// Render at time `t` (seconds) into a `w`×`h` image; `scale` = output px per project px.
    pub fn render(&self, t: f32, w: usize, h: usize, scale: f32, pw: f32, ph: f32) -> Img {
        let mut out = if self.background[3] > 0.0 { Img::filled(w, h, self.background) } else { Img::new(w, h) };
        for it in self.instances(t, pw, ph) {
            let layer = it.layer;
            match &layer.shape {
                MgShape::Text { .. } => {
                    let im = text_layer(&it, w, h, scale, pw, ph);
                    img::composite(&mut out, &im, if layer.additive { img::BlendMode::Add } else { img::BlendMode::Normal }, 1.0);
                }
                MgShape::Icon { icon, size } => draw_icon(&mut out, layer, *icon, *size, it.pos, it.s, (it.rs, it.rc), it.op, it.trim, scale),
                _ => draw_shape(&mut out, layer, it.pos, it.s, it.rs, it.rc, it.op, it.trim, scale),
            }
        }
        out
    }
}

/// A text copy drawn as a title over the whole frame.
pub(crate) fn text_layer(it: &Inst, w: usize, h: usize, scale: f32, pw: f32, ph: f32) -> Img {
    let MgShape::Text { text, size, bold } = &it.layer.shape else { return Img::new(w, h) };
    let layer = it.layer;
    let n = text.chars().count();
    let shown: String = text.chars().take(((n as f32) * it.trim).round() as usize).collect();
    let td = crate::model::TitleData {
        text: shown,
        size: size * it.s,
        color: [layer.fill[0], layer.fill[1], layer.fill[2], layer.fill[3] * it.op],
        bold: *bold,
        shadow: false,
        outline_width: layer.stroke_width,
        outline_color: layer.stroke,
        pos_x: it.pos[0] / pw,
        pos_y: it.pos[1] / ph,
        animation: crate::model::TextAnimation::None,
        ..Default::default()
    };
    let st = crate::text::TitleAnimState { scale: 1.0, alpha: 1.0, rot: it.rot, ..Default::default() };
    crate::text::render_title(&td, w, h, scale, &st)
}

/// The output-pixel box (x0, y0, x1, y1) a copy of reach `ext` around (cx, cy) covers.
pub(crate) fn pixel_box(cx: f32, cy: f32, ext: f32, w: usize, h: usize) -> (usize, usize, usize, usize) {
    let x0 = ((cx - ext).floor() as isize).max(0) as usize;
    let x1 = ((cx + ext).ceil() as isize).clamp(0, w as isize) as usize;
    let y0 = ((cy - ext).floor() as isize).max(0) as usize;
    let y1 = ((cy + ext).ceil() as isize).clamp(0, h as isize) as usize;
    (x0, y0, x1, y1)
}

/// The reach of a shape copy around its position (output px).
pub(crate) fn shape_reach(layer: &MgLayer, s: f32, scale: f32) -> f32 {
    let off = layer.offset;
    (shape_extent(&layer.shape) + layer.stroke_width + (off[0] * off[0] + off[1] * off[1]).sqrt()) * s.abs() * scale + 2.0
}

/// How an icon copy is drawn: its picture, half its side in layer units,
/// raster px per layer unit, and its reach (output px).
pub(crate) fn icon_geom(layer: &MgLayer, icon: MgIcon, size: f32, s: f32, scale: f32) -> Option<(std::sync::Arc<Img>, f32, f32, f32)> {
    let long = (size * s.abs() * scale).max(1.0);
    // rasterise a bit larger than drawn (sizes rounded so animations reuse the cache)
    let px = ((long * 1.25 / 16.0).ceil() as u32 * 16).clamp(16, 2048);
    // stroke width in icon units (24 per side)
    let sw = layer.stroke_width / size.max(1.0) * 24.0;
    let ras = icon_raster(icon, px, layer.fill, layer.stroke, sw)?;
    let m = sw / 2.0 + 0.5;
    // icon units → layer units
    let half = (12.0 + m) * (size / 24.0);
    let off = layer.offset;
    let ext = (half * 1.42 + (off[0] * off[0] + off[1] * off[1]).sqrt()) * s.abs() * scale + 2.0;
    let rpx = ras.w as f32 / (2.0 * half); // raster px per layer unit
    Some((ras, half, rpx, ext))
}

/// The numbers of a plain shape for the GPU: kind and up to three sizes.
pub(crate) fn shape_code(shape: &MgShape) -> Option<(u32, [f32; 3])> {
    Some(match shape {
        MgShape::Rect { w, h, radius } => (0, [*w, *h, *radius]),
        MgShape::Ellipse { w, h } => (1, [*w, *h, 0.0]),
        MgShape::Star { points, inner, outer } => (2, [*points as f32, *inner, *outer]),
        MgShape::Polygon { sides, radius } => (3, [*sides as f32, *radius, 0.0]),
        MgShape::Line { length, thickness } => (4, [*length, *thickness, 0.0]),
        MgShape::Ring { radius, thickness } => (5, [*radius, *thickness, 0.0]),
        MgShape::Text { .. } | MgShape::Icon { .. } => return None,
    })
}

#[allow(clippy::too_many_arguments)]
fn draw_shape(out: &mut Img, layer: &MgLayer, pos: [f32; 2], s: f32, rs: f32, rc: f32, op: f32, trim: f32, scale: f32) {
    let off = layer.offset;
    let ext = shape_reach(layer, s, scale);
    let (cx, cy) = (pos[0] * scale, pos[1] * scale);
    let (x0, y0, x1, y1) = pixel_box(cx, cy, ext, out.w, out.h);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let inv = 1.0 / (s * scale);
    let fill = layer.fill;
    let stroke = layer.stroke;
    let sw = layer.stroke_width;
    let px_in_layer = inv.abs(); // one output pixel in layer units
    let shape = layer.shape.clone();
    let additive = layer.additive;
    let w = out.w;
    out.px.par_chunks_mut(w).enumerate().skip(y0).take(y1 - y0).for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate().take(x1).skip(x0) {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            // into layer space
            let lx = (dx * rc + dy * rs) * inv;
            let ly = (-dx * rs + dy * rc) * inv;
            let d = sdf(&shape, lx - off[0], ly - off[1], trim) / px_in_layer;
            let fa = fill[3] * (0.5 - d).clamp(0.0, 1.0);
            let sa = if sw > 0.0 { stroke[3] * (0.5 - ((d * px_in_layer).abs() - sw / 2.0) / px_in_layer).clamp(0.0, 1.0) } else { 0.0 };
            let a = (sa + fa * (1.0 - sa)) * op;
            if a <= 0.001 {
                continue;
            }
            let mut c = [0.0f32; 3];
            for i in 0..3 {
                c[i] = (stroke[i] * sa + fill[i] * fa * (1.0 - sa)) * op;
            }
            if additive {
                for i in 0..3 {
                    p[i] = (p[i] + c[i]).min(1.0);
                }
                p[3] = (p[3] + a).min(1.0);
            } else {
                for i in 0..3 {
                    p[i] = c[i] + p[i] * (1.0 - a);
                }
                p[3] = a + p[3] * (1.0 - a);
            }
        }
    });
}

/// An icon rasterised at `px` pixels with the given colours (premultiplied), cached.
fn icon_raster(icon: MgIcon, px: u32, fill: [f32; 4], stroke: [f32; 4], sw: f32) -> Option<std::sync::Arc<Img>> {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, OnceLock};
    type Key = (MgIcon, u32, [u32; 4], [u32; 4], u32);
    static CACHE: OnceLock<Mutex<HashMap<Key, Arc<Img>>>> = OnceLock::new();
    let bits = |c: [f32; 4]| c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u32);
    let key = (icon, px, bits(fill), bits(stroke), (sw * 100.0) as u32);
    let cache = CACHE.get_or_init(Default::default);
    if let Some(i) = cache.lock().ok()?.get(&key) {
        return Some(i.clone());
    }
    let hex = |c: [f32; 4]| format!("#{:02x}{:02x}{:02x}", (c[0].clamp(0.0, 1.0) * 255.0) as u8, (c[1].clamp(0.0, 1.0) * 255.0) as u8, (c[2].clamp(0.0, 1.0) * 255.0) as u8);
    // the stroke is drawn around the shape: leave room for it in the view box
    let m = sw / 2.0 + 0.5;
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{} {} {} {}" width="{}" height="{}"><g fill="{}" fill-opacity="{}" stroke="{}" stroke-opacity="{}" stroke-width="{}" stroke-linejoin="round" paint-order="stroke">{}</g></svg>"#,
        -m,
        -m,
        24.0 + 2.0 * m,
        24.0 + 2.0 * m,
        px,
        px,
        hex(fill),
        fill[3],
        hex(stroke),
        if sw > 0.0 { stroke[3] } else { 0.0 },
        sw,
        icon.svg_body()
    );
    let (w, h, rgba) = crate::assets::rasterize(svg.as_bytes(), px, px, false)?;
    let mut im = Img::new(w as usize, h as usize);
    for (p, c) in im.px.iter_mut().zip(rgba.chunks_exact(4)) {
        *p = [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0, c[3] as f32 / 255.0];
    }
    let im = Arc::new(im);
    let mut c = cache.lock().ok()?;
    if c.len() > 256 {
        c.clear();
    }
    c.insert(key, im.clone());
    Some(im)
}

#[allow(clippy::too_many_arguments)]
fn draw_icon(out: &mut Img, layer: &MgLayer, icon: MgIcon, size: f32, pos: [f32; 2], s: f32, (rs, rc): (f32, f32), op: f32, trim: f32, scale: f32) {
    let Some((ras, half, rpx, ext)) = icon_geom(layer, icon, size, s, scale) else { return };
    let off = layer.offset;
    let (cx, cy) = (pos[0] * scale, pos[1] * scale);
    let (x0, y0, x1, y1) = pixel_box(cx, cy, ext, out.w, out.h);
    if x0 >= x1 || y0 >= y1 || s.abs() < 1e-5 {
        return;
    }
    let inv = 1.0 / (s * scale);
    let additive = layer.additive;
    let w = out.w;
    out.px.par_chunks_mut(w).enumerate().skip(y0).take(y1 - y0).for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate().take(x1).skip(x0) {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            let lx = (dx * rc + dy * rs) * inv - off[0];
            let ly = (-dx * rs + dy * rc) * inv - off[1];
            let (u, v) = ((lx + half) * rpx, (ly + half) * rpx);
            if u < -1.0 || v < -1.0 || u > ras.w as f32 + 1.0 || v > ras.h as f32 + 1.0 {
                continue;
            }
            // trim reveals the icon from left to right
            let reveal = if trim < 0.999 { ((trim * ras.w as f32 - u) * 0.5 + 0.5).clamp(0.0, 1.0) } else { 1.0 };
            let c = ras.sample(u, v);
            let a = c[3] * op * reveal;
            if a <= 0.001 {
                continue;
            }
            let k = op * reveal;
            if additive {
                for i in 0..3 {
                    p[i] = (p[i] + c[i] * k).min(1.0);
                }
                p[3] = (p[3] + a).min(1.0);
            } else {
                for i in 0..3 {
                    p[i] = c[i] * k + p[i] * (1.0 - a);
                }
                p[3] = a + p[3] * (1.0 - a);
            }
        }
    });
}

fn key(a: &mut Anim, pts: &[(f64, f32)], easing: Easing) {
    a.keys.clear();
    for (t, v) in pts {
        a.set_key(*t, *v);
    }
    for k in &mut a.keys {
        k.easing = easing;
    }
    if let Some(k) = pts.first() {
        a.value = k.1;
    }
}

fn layer(shape: MgShape, fill: [f32; 4]) -> MgLayer {
    MgLayer { fill, ..MgLayer::new(shape) }
}

/// Ready-made motion graphics.
pub fn presets() -> Vec<(&'static str, MotionGraphic)> {
    let accent = [0.15, 0.6, 1.0, 1.0];
    let white = [1.0, 1.0, 1.0, 1.0];
    let pink = [1.0, 0.3, 0.55, 1.0];
    let mut v = Vec::new();

    // Shape burst: ring expands while 12 lines spin out
    let mut ring = layer(MgShape::Ring { radius: 120.0, thickness: 14.0 }, white);
    key(&mut ring.scale, &[(0.0, 0.0), (0.6, 160.0), (1.2, 220.0)], Easing::EaseOut);
    key(&mut ring.opacity, &[(0.0, 100.0), (0.8, 100.0), (1.2, 0.0)], Easing::Linear);
    let mut rays = layer(MgShape::Line { length: 140.0, thickness: 8.0 }, accent);
    rays.offset = [170.0, 0.0];
    rays.repeater = Some(Repeater { count: 12, dx: 0.0, dy: 0.0, rotate: 30.0, scale: 1.0, opacity: 1.0, delay: 0.0 });
    key(&mut rays.trim, &[(0.0, 0.0), (0.5, 100.0)], Easing::EaseOut);
    key(&mut rays.scale, &[(0.0, 60.0), (1.0, 140.0)], Easing::EaseOut);
    key(&mut rays.opacity, &[(0.6, 100.0), (1.1, 0.0)], Easing::Linear);
    v.push(("Shape Burst", MotionGraphic { layers: vec![ring, rays], duration: 1.3, ..Default::default() }));

    // Swipe bars across the frame
    let mut bars = layer(MgShape::Rect { w: 2400.0, h: 140.0, radius: 0.0 }, accent);
    bars.y = Anim::new(0.3);
    bars.repeater = Some(Repeater { count: 3, dx: 0.0, dy: 200.0, rotate: 0.0, scale: 1.0, opacity: 0.8, delay: 0.12 });
    key(&mut bars.x, &[(0.0, -0.8), (0.6, 0.5), (1.2, 1.8)], Easing::EaseInOut);
    v.push(("Swipe Bars", MotionGraphic { layers: vec![bars], duration: 1.6, ..Default::default() }));

    // Lower third: bar grows, text types in
    let mut bar = layer(MgShape::Rect { w: 700.0, h: 110.0, radius: 8.0 }, [0.05, 0.08, 0.14, 0.92]);
    bar.x = Anim::new(0.27);
    bar.y = Anim::new(0.84);
    key(&mut bar.trim, &[(0.0, 0.0), (0.5, 100.0)], Easing::EaseOut);
    let mut accent_bar = layer(MgShape::Rect { w: 14.0, h: 110.0, radius: 0.0 }, accent);
    accent_bar.x = Anim::new(0.085);
    accent_bar.y = Anim::new(0.84);
    key(&mut accent_bar.scale, &[(0.0, 0.0), (0.25, 100.0)], Easing::Back);
    let mut txt = layer(MgShape::Text { text: "Your Name Here".into(), size: 54.0, bold: true }, white);
    txt.x = Anim::new(0.27);
    txt.y = Anim::new(0.84);
    txt.start = 0.3;
    key(&mut txt.trim, &[(0.0, 0.0), (0.7, 100.0)], Easing::Linear);
    v.push(("Lower Third Bars", MotionGraphic { layers: vec![bar, accent_bar, txt], duration: 3.0, ..Default::default() }));

    // Pulse rings
    let mut pr = layer(MgShape::Ring { radius: 80.0, thickness: 6.0 }, white);
    pr.repeater = Some(Repeater { count: 5, dx: 0.0, dy: 0.0, rotate: 0.0, scale: 1.0, opacity: 1.0, delay: 0.25 });
    key(&mut pr.scale, &[(0.0, 10.0), (1.4, 400.0)], Easing::EaseOut);
    key(&mut pr.opacity, &[(0.0, 100.0), (1.4, 0.0)], Easing::Linear);
    v.push(("Pulse Rings", MotionGraphic { layers: vec![pr], duration: 2.5, ..Default::default() }));

    // Loading dots
    let mut dots = layer(MgShape::Ellipse { w: 36.0, h: 36.0 }, white);
    dots.x = Anim::new(0.45);
    dots.repeater = Some(Repeater { count: 5, dx: 50.0, dy: 0.0, rotate: 0.0, scale: 1.0, opacity: 1.0, delay: 0.12 });
    key(&mut dots.scale, &[(0.0, 40.0), (0.3, 130.0), (0.6, 40.0), (0.9, 130.0), (1.2, 40.0)], Easing::EaseInOut);
    v.push(("Loading Dots", MotionGraphic { layers: vec![dots], duration: 2.0, ..Default::default() }));

    // Spinning star
    let mut star = layer(MgShape::Star { points: 5, inner: 70.0, outer: 170.0 }, [1.0, 0.8, 0.2, 1.0]);
    star.stroke_width = 6.0;
    key(&mut star.rotation, &[(0.0, 0.0), (2.0, 360.0)], Easing::EaseInOut);
    key(&mut star.scale, &[(0.0, 0.0), (0.4, 110.0), (0.6, 100.0)], Easing::EaseOut);
    v.push(("Spinning Star", MotionGraphic { layers: vec![star], duration: 2.0, ..Default::default() }));

    // Circle timer (ring trims down)
    let mut timer = layer(MgShape::Ring { radius: 140.0, thickness: 18.0 }, pink);
    key(&mut timer.trim, &[(0.0, 100.0), (3.0, 0.0)], Easing::Linear);
    let mut track = layer(MgShape::Ring { radius: 140.0, thickness: 18.0 }, [1.0, 1.0, 1.0, 0.15]);
    track.name = "Track".into();
    v.push(("Circle Timer", MotionGraphic { layers: vec![track, timer], duration: 3.0, ..Default::default() }));

    // Hexagon grid reveal
    let mut hex = layer(MgShape::Polygon { sides: 6, radius: 60.0 }, [0.3, 0.9, 0.7, 0.85]);
    hex.x = Anim::new(0.3);
    hex.repeater = Some(Repeater { count: 7, dx: 110.0, dy: 0.0, rotate: 0.0, scale: 1.0, opacity: 0.95, delay: 0.07 });
    key(&mut hex.scale, &[(0.0, 0.0), (0.35, 100.0)], Easing::Back);
    v.push(("Hexagon Row", MotionGraphic { layers: vec![hex], duration: 2.0, ..Default::default() }));

    social_presets(&mut v);
    cartoon_presets(&mut v);

    // --- stingers: cover the whole frame around the middle
    let mut wipe = layer(MgShape::Rect { w: 1200.0, h: 2600.0, radius: 0.0 }, accent);
    wipe.rotation = Anim::new(15.0);
    wipe.repeater = Some(Repeater { count: 3, dx: 700.0, dy: 0.0, rotate: 0.0, scale: 1.0, opacity: 1.0, delay: 0.06 });
    key(&mut wipe.x, &[(0.0, -1.2), (0.5, -0.05), (1.0, 1.6)], Easing::EaseInOut);
    let mut wipe2 = wipe.clone();
    wipe2.fill = pink;
    wipe2.start = 0.08;
    v.push(("Stinger: Bar Wipe", MotionGraphic { layers: vec![wipe, wipe2], duration: 1.0, ..Default::default() }));

    let mut circ = layer(MgShape::Ellipse { w: 300.0, h: 300.0 }, accent);
    key(&mut circ.scale, &[(0.0, 0.0), (0.5, 900.0), (1.0, 0.0)], Easing::EaseInOut);
    let mut circ2 = layer(MgShape::Ring { radius: 150.0, thickness: 30.0 }, white);
    key(&mut circ2.scale, &[(0.0, 0.0), (0.5, 950.0), (1.0, 0.0)], Easing::EaseInOut);
    v.push(("Stinger: Circle Burst", MotionGraphic { layers: vec![circ, circ2], duration: 1.0, ..Default::default() }));

    v
}

// ------------------------------------------------------------------ social / news presets

const REF_H: f32 = 1080.0;

/// Frame-relative position from reference pixels.
fn at(l: &mut MgLayer, x: f32, y: f32) {
    l.x = Anim::new(x / REF_W);
    l.y = Anim::new(y / REF_H);
}

/// Pop in at `t0`, optional press at `click`, pop out at `t1` (graphic times).
fn pop(l: &mut MgLayer, t0: f64, click: Option<f64>, t1: f64) {
    let mut k = vec![(t0, 0.0), (t0 + 0.3, 112.0), (t0 + 0.45, 100.0)];
    if let Some(c) = click {
        k.extend([(c - 0.05, 100.0), (c + 0.05, 90.0), (c + 0.2, 104.0), (c + 0.3, 100.0)]);
    }
    k.extend([(t1 - 0.25, 100.0), (t1, 0.0)]);
    let k: Vec<(f64, f32)> = k.into_iter().map(|(t, v)| (t - l.start as f64, v)).collect();
    key(&mut l.scale, &k, Easing::EaseOut);
}

/// Crossfade a layer in at `t` (graphic time).
fn fade_in_at(l: &mut MgLayer, t: f64) {
    let s = l.start as f64;
    key(&mut l.opacity, &[(t - s - 0.01, 0.0), (t - s + 0.12, 100.0)], Easing::Linear);
}

/// A mouse pointer that glides to (x, y), clicks at `click` and leaves.
fn cursor_to(x: f32, y: f32, appear: f64, click: f64, leave: f64) -> MgLayer {
    let mut c = layer(MgShape::Icon { icon: MgIcon::Cursor, size: 74.0 }, [1.0, 1.0, 1.0, 1.0]);
    c.name = "Pointer".into();
    c.stroke = [0.0, 0.0, 0.0, 1.0];
    c.stroke_width = 5.0;
    // the tip of the arrow is the top-left of the icon: aim it at (x, y)
    let (tx, ty) = ((x + 22.0) / REF_W, (y + 30.0) / REF_H);
    key(&mut c.x, &[(appear, tx + 0.16), (click - 0.15, tx), (leave, tx), (leave + 0.5, tx + 0.2)], Easing::EaseInOut);
    key(&mut c.y, &[(appear, ty + 0.25), (click - 0.15, ty), (leave, ty), (leave + 0.5, ty + 0.3)], Easing::EaseInOut);
    key(&mut c.scale, &[(click - 0.05, 100.0), (click + 0.05, 82.0), (click + 0.2, 100.0)], Easing::EaseOut);
    key(&mut c.opacity, &[(appear, 0.0), (appear + 0.15, 100.0), (leave + 0.35, 100.0), (leave + 0.5, 0.0)], Easing::Linear);
    c
}

/// Expanding ring at a click.
fn click_ripple(x: f32, y: f32, t: f64) -> MgLayer {
    let mut r = layer(MgShape::Ring { radius: 40.0, thickness: 5.0 }, [1.0, 1.0, 1.0, 0.9]);
    r.name = "Click".into();
    at(&mut r, x, y);
    r.start = t as f32;
    r.end = t as f32 + 0.6;
    key(&mut r.scale, &[(0.0, 40.0), (0.55, 320.0)], Easing::EaseOut);
    key(&mut r.opacity, &[(0.0, 90.0), (0.55, 0.0)], Easing::Linear);
    r
}

/// A bell that keeps ringing (looped wiggle).
fn ringing_bell(x: f32, y: f32, size: f32, t0: f64, t1: f64) -> MgLayer {
    let mut b = layer(MgShape::Icon { icon: MgIcon::Bell, size }, [1.0, 1.0, 1.0, 1.0]);
    b.name = "Bell".into();
    at(&mut b, x, y);
    b.start = t0 as f32;
    b.end = t1 as f32;
    key(&mut b.scale, &[(0.0, 0.0), (0.3, 112.0), (0.45, 100.0)], Easing::EaseOut);
    key(&mut b.rotation, &[(0.0, 0.0), (0.45, 0.0), (0.55, 24.0), (0.65, -22.0), (0.75, 16.0), (0.85, -10.0), (0.95, 5.0), (1.05, 0.0)], Easing::EaseInOut);
    b.loop_keys = MgLoop::Loop;
    b.loop_period = 1.6;
    b
}

/// A rounded button with text and an optional icon; returns its layers.
#[allow(clippy::too_many_arguments)]
fn button(label: &str, icon: Option<MgIcon>, x: f32, y: f32, w: f32, fill: [f32; 4], text: [f32; 4], t0: f64, click: Option<f64>, t1: f64) -> Vec<MgLayer> {
    let h = 104.0;
    let mut bg = layer(MgShape::Rect { w, h, radius: h / 2.0 }, fill);
    bg.name = format!("{label} button");
    at(&mut bg, x, y);
    bg.start = t0 as f32;
    bg.end = t1 as f32;
    pop(&mut bg, t0, click, t1);
    let mut out = vec![bg];
    let text_x = if icon.is_some() { x + 34.0 } else { x };
    if let Some(ic) = icon {
        let mut i = layer(MgShape::Icon { icon: ic, size: 58.0 }, text);
        i.name = format!("{label} icon");
        at(&mut i, x - w / 2.0 + 62.0, y - 2.0);
        i.start = t0 as f32 + 0.1;
        i.end = t1 as f32;
        pop(&mut i, t0 + 0.1, click, t1);
        out.push(i);
    }
    let mut tx = layer(MgShape::Text { text: label.into(), size: 46.0, bold: true }, text);
    tx.name = format!("{label} text");
    at(&mut tx, text_x, y);
    tx.start = t0 as f32 + 0.1;
    tx.end = t1 as f32;
    pop(&mut tx, t0 + 0.1, click, t1);
    out.push(tx);
    out
}

/// Cartoon and comic elements: thought icons, emotions and comic sound effects.
fn cartoon_presets(v: &mut Vec<(&'static str, MotionGraphic)>) {
    let ink = [0.05, 0.04, 0.06, 1.0];
    let yellow = [1.0, 0.86, 0.12, 1.0];
    let red = [0.92, 0.12, 0.1, 1.0];
    let white = [1.0, 1.0, 1.0, 1.0];
    let icon = |ic: MgIcon, size: f32, fill: [f32; 4], x: f32, y: f32| {
        let mut l = layer(MgShape::Icon { icon: ic, size }, fill);
        l.name = ic.label().into();
        l.stroke = ink;
        l.stroke_width = 6.0;
        at(&mut l, x, y);
        l
    };
    let pop_in = |l: &mut MgLayer, t0: f64| key(&mut l.scale, &[(t0, 0.0), (t0 + 0.25, 118.0), (t0 + 0.4, 100.0)], Easing::EaseOut);
    // short lines bursting round a point (the "!" lines of cartoons)
    let rays = |x: f32, y: f32, r: f32, count: u32, col: [f32; 4], t0: f64| {
        let mut l = layer(MgShape::Line { length: r * 0.45, thickness: 9.0 }, col);
        l.name = "Rays".into();
        at(&mut l, x, y);
        l.offset = [r, 0.0];
        l.repeater = Some(Repeater { count, dx: 0.0, dy: 0.0, rotate: 360.0 / count as f32, scale: 1.0, opacity: 1.0, delay: 0.0 });
        l.start = t0 as f32;
        key(&mut l.trim, &[(0.0, 0.0), (0.25, 100.0)], Easing::EaseOut);
        key(&mut l.scale, &[(0.0, 70.0), (0.25, 100.0), (0.5, 108.0), (0.8, 100.0)], Easing::EaseInOut);
        l.loop_keys = MgLoop::PingPong;
        l.loop_period = 0.0;
        l
    };

    // Idea! — a light bulb lights up over someone's head
    {
        let (x, y) = (960.0, 420.0);
        let mut glow = layer(MgShape::Ellipse { w: 300.0, h: 300.0 }, [1.0, 0.95, 0.5, 0.45]);
        glow.name = "Glow".into();
        glow.additive = true;
        at(&mut glow, x, y);
        glow.start = 0.3;
        key(&mut glow.scale, &[(0.0, 0.0), (0.3, 100.0), (0.9, 115.0), (1.5, 100.0)], Easing::EaseInOut);
        glow.loop_keys = MgLoop::Loop;
        glow.loop_period = 1.2;
        let mut b = icon(MgIcon::Lightbulb, 220.0, yellow, x, y);
        pop_in(&mut b, 0.0);
        key(&mut b.y, &[(0.4, y / REF_H), (1.0, (y - 14.0) / REF_H), (1.6, y / REF_H)], Easing::EaseInOut);
        b.loop_keys = MgLoop::Loop;
        b.loop_period = 1.2;
        let r = rays(x, y - 10.0, 170.0, 8, yellow, 0.3);
        v.push(("Idea!", MotionGraphic { layers: vec![glow, r, b], duration: 3.0, ..Default::default() }));
    }

    // Surprise! — a red "!" jumps out with shock lines
    {
        let (x, y) = (960.0, 440.0);
        let mut e = icon(MgIcon::Exclamation, 240.0, red, x, y);
        pop_in(&mut e, 0.0);
        key(&mut e.rotation, &[(0.25, 0.0), (0.32, -10.0), (0.4, 8.0), (0.48, -5.0), (0.56, 0.0)], Easing::EaseInOut);
        let r = rays(x, y, 175.0, 7, ink, 0.12);
        v.push(("Surprise!", MotionGraphic { layers: vec![r, e], duration: 2.0, ..Default::default() }));
    }

    // Confused — question marks wobble
    {
        let mut q1 = icon(MgIcon::Question, 210.0, [0.2, 0.55, 1.0, 1.0], 930.0, 440.0);
        pop_in(&mut q1, 0.0);
        key(&mut q1.rotation, &[(0.0, -12.0), (0.6, 12.0), (1.2, -12.0)], Easing::EaseInOut);
        q1.loop_keys = MgLoop::Loop;
        q1.loop_period = 1.2;
        let mut q2 = icon(MgIcon::Question, 120.0, [0.2, 0.55, 1.0, 1.0], 1080.0, 360.0);
        q2.start = 0.25;
        pop_in(&mut q2, 0.0);
        key(&mut q2.rotation, &[(0.0, 14.0), (0.5, -10.0), (1.0, 14.0)], Easing::EaseInOut);
        q2.loop_keys = MgLoop::Loop;
        q2.loop_period = 1.0;
        v.push(("Confused ?", MotionGraphic { layers: vec![q1, q2], duration: 3.0, ..Default::default() }));
    }

    // Angry — a throbbing anger mark
    {
        let mut a = icon(MgIcon::Anger, 200.0, red, 1060.0, 380.0);
        a.stroke_width = 3.0;
        key(&mut a.scale, &[(0.0, 0.0), (0.2, 110.0), (0.35, 90.0), (0.5, 112.0), (0.65, 92.0), (0.8, 110.0)], Easing::EaseInOut);
        a.loop_keys = MgLoop::PingPong;
        a.loop_period = 0.0;
        v.push(("Angry 💢", MotionGraphic { layers: vec![a], duration: 2.5, ..Default::default() }));
    }

    // Sweat drop — slides down the side of a head
    {
        let mut d = icon(MgIcon::SweatDrop, 130.0, [0.55, 0.82, 1.0, 1.0], 1100.0, 380.0);
        d.stroke_width = 4.0;
        key(&mut d.y, &[(0.0, 360.0 / REF_H), (1.4, 450.0 / REF_H)], Easing::EaseIn);
        key(&mut d.scale, &[(0.0, 0.0), (0.25, 100.0)], Easing::EaseOut);
        key(&mut d.opacity, &[(0.0, 100.0), (1.1, 100.0), (1.4, 0.0)], Easing::Linear);
        d.loop_keys = MgLoop::Loop;
        d.loop_period = 1.6;
        v.push(("Sweat Drop", MotionGraphic { layers: vec![d], duration: 3.6, ..Default::default() }));
    }

    // Sleepy Zzz — Zs float up and fade, one after the other
    {
        let mut z = icon(MgIcon::Zzz, 110.0, white, 1000.0, 520.0);
        z.stroke_width = 5.0;
        z.repeater = Some(Repeater { count: 3, dx: 70.0, dy: -95.0, rotate: 8.0, scale: 0.8, opacity: 1.0, delay: 0.45 });
        key(&mut z.opacity, &[(0.0, 0.0), (0.25, 100.0), (1.1, 100.0), (1.5, 0.0)], Easing::Linear);
        key(&mut z.y, &[(0.0, 540.0 / REF_H), (1.5, 470.0 / REF_H)], Easing::EaseOut);
        key(&mut z.scale, &[(0.0, 50.0), (0.4, 100.0)], Easing::EaseOut);
        z.loop_keys = MgLoop::Loop;
        z.loop_period = 1.8;
        v.push(("Sleepy Zzz", MotionGraphic { layers: vec![z], duration: 3.6, looping: MgLoop::Loop, ..Default::default() }));
    }

    // Dizzy stars — circle round a head
    {
        let mut s = icon(MgIcon::Star, 80.0, yellow, 960.0, 380.0);
        s.stroke_width = 4.0;
        s.offset = [150.0, 0.0];
        s.repeater = Some(Repeater { count: 4, dx: 0.0, dy: 0.0, rotate: 90.0, scale: 1.0, opacity: 1.0, delay: 0.0 });
        key(&mut s.rotation, &[(0.0, 0.0), (1.2, 360.0)], Easing::Linear);
        s.loop_keys = MgLoop::Loop;
        s.loop_period = 1.2;
        key(&mut s.scale, &[(0.0, 100.0)], Easing::Linear);
        v.push(("Dizzy Stars", MotionGraphic { layers: vec![s], duration: 2.4, looping: MgLoop::Loop, ..Default::default() }));
    }

    // Sparkles — twinkling four-point stars
    {
        let mut s = icon(MgIcon::Sparkle, 110.0, white, 760.0, 420.0);
        s.stroke_width = 0.0;
        s.additive = true;
        s.repeater = Some(Repeater { count: 4, dx: 140.0, dy: 60.0, rotate: 25.0, scale: 0.78, opacity: 1.0, delay: 0.2 });
        key(&mut s.scale, &[(0.0, 0.0), (0.3, 110.0), (0.6, 0.0)], Easing::EaseInOut);
        key(&mut s.rotation, &[(0.0, 0.0), (0.6, 90.0)], Easing::Linear);
        s.loop_keys = MgLoop::Loop;
        s.loop_period = 1.2;
        v.push(("Sparkles ✨", MotionGraphic { layers: vec![s], duration: 3.6, looping: MgLoop::Loop, ..Default::default() }));
    }

    // Comic sound effects: a jagged burst and shaking lettering
    for (name, word, fill, txt) in [("Comic POW!", "POW!", red, yellow), ("Comic BOOM!", "BOOM!", [1.0, 0.55, 0.05, 1.0], white), ("Comic WHAM!", "WHAM!", [0.2, 0.5, 1.0, 1.0], yellow)] {
        let (x, y) = (960.0, 520.0);
        let mut b = layer(MgShape::Star { points: 12, inner: 190.0, outer: 330.0 }, fill);
        b.name = "Burst".into();
        b.stroke = ink;
        b.stroke_width = 12.0;
        at(&mut b, x, y);
        key(&mut b.scale, &[(0.0, 0.0), (0.18, 125.0), (0.32, 95.0), (0.45, 100.0), (1.6, 100.0), (1.8, 0.0)], Easing::EaseOut);
        key(&mut b.rotation, &[(0.0, -25.0), (0.3, 0.0), (1.6, 6.0)], Easing::EaseOut);
        let mut t = layer(MgShape::Text { text: word.into(), size: 150.0, bold: true }, txt);
        t.name = "Word".into();
        t.stroke = ink;
        t.stroke_width = 10.0;
        at(&mut t, x, y);
        key(&mut t.scale, &[(0.05, 0.0), (0.25, 130.0), (0.4, 100.0), (1.6, 100.0), (1.8, 0.0)], Easing::EaseOut);
        key(&mut t.rotation, &[(0.2, -8.0), (0.28, 6.0), (0.36, -4.0), (0.44, 2.0), (0.52, -6.0)], Easing::Linear);
        v.push((name, MotionGraphic { layers: vec![b, t], duration: 2.0, ..Default::default() }));
    }
}

fn social_presets(v: &mut Vec<(&'static str, MotionGraphic)>) {
    let white = [1.0, 1.0, 1.0, 1.0];
    let red = [0.9, 0.09, 0.12, 1.0];
    let grey = [0.27, 0.27, 0.3, 1.0];
    let dark = [0.12, 0.12, 0.14, 0.95];
    let blue = [0.16, 0.5, 1.0, 1.0];

    // Like button: pointer clicks, the button turns blue, the thumb bounces
    {
        let (x, y, click) = (960.0, 560.0, 1.3);
        let mut l = button("LIKE", Some(MgIcon::ThumbsUp), x, y, 300.0, dark, white, 0.0, Some(click), 3.4);
        let mut on = button("LIKED", Some(MgIcon::ThumbsUp), x, y, 300.0, blue, white, 0.0, Some(click), 3.4);
        for o in &mut on {
            fade_in_at(o, click);
        }
        // thumb wiggle after the click
        if let Some(i) = on.get_mut(1) {
            let s = i.start as f64;
            key(&mut i.rotation, &[(click - s, 0.0), (click - s + 0.12, -22.0), (click - s + 0.3, 8.0), (click - s + 0.45, 0.0)], Easing::EaseOut);
        }
        l.extend(on);
        l.push(click_ripple(x - 60.0, y, click));
        l.push(cursor_to(x - 40.0, y + 10.0, 0.5, click, 2.2));
        v.push(("Like Button", MotionGraphic { layers: l, duration: 3.5, ..Default::default() }));
    }

    // Subscribe button: red → grey "SUBSCRIBED", then the bell rings
    {
        let (x, y, click) = (900.0, 560.0, 1.4);
        let mut l = button("SUBSCRIBE", None, x, y, 420.0, red, white, 0.0, Some(click), 4.4);
        let mut on = button("SUBSCRIBED", None, x, y, 420.0, grey, [0.9, 0.9, 0.92, 1.0], 0.0, Some(click), 4.4);
        for o in &mut on {
            fade_in_at(o, click);
        }
        l.extend(on);
        l.push(click_ripple(x + 80.0, y, click));
        l.push(ringing_bell(x + 300.0, y, 92.0, click + 0.35, 4.4));
        l.push(cursor_to(x + 80.0, y + 10.0, 0.5, click, 2.3));
        v.push(("Subscribe Button", MotionGraphic { layers: l, duration: 4.5, ..Default::default() }));
    }

    // Like + subscribe + bell in a row
    {
        let y = 900.0;
        let (c1, c2) = (1.2, 2.3);
        let mut l = button("LIKE", Some(MgIcon::ThumbsUp), 560.0, y, 280.0, dark, white, 0.0, Some(c1), 5.4);
        let mut on = button("LIKED", Some(MgIcon::ThumbsUp), 560.0, y, 280.0, blue, white, 0.0, Some(c1), 5.4);
        for o in &mut on {
            fade_in_at(o, c1);
        }
        l.extend(on);
        l.extend(button("SUBSCRIBE", None, 1010.0, y, 420.0, red, white, 0.15, Some(c2), 5.4));
        let mut on2 = button("SUBSCRIBED", None, 1010.0, y, 420.0, grey, [0.9, 0.9, 0.92, 1.0], 0.15, Some(c2), 5.4);
        for o in &mut on2 {
            fade_in_at(o, c2);
        }
        l.extend(on2);
        l.push(ringing_bell(1320.0, y, 88.0, c2 + 0.3, 5.4));
        l.push(click_ripple(540.0, y, c1));
        l.push(click_ripple(1050.0, y, c2));
        // one pointer visits both buttons
        let mut c = cursor_to(540.0, y + 10.0, 0.5, c1, 3.4);
        let (ax, ay) = ((540.0 + 22.0) / REF_W, (y + 40.0) / REF_H);
        let (bx, by) = ((1050.0 + 22.0) / REF_W, (y + 40.0) / REF_H);
        key(&mut c.x, &[(0.5, ax + 0.16), (c1 - 0.15, ax), (c1 + 0.3, ax), (c2 - 0.15, bx), (3.4, bx), (3.9, bx + 0.2)], Easing::EaseInOut);
        key(&mut c.y, &[(0.5, ay + 0.25), (c1 - 0.15, ay), (c1 + 0.3, ay), (c2 - 0.15, by), (3.4, by), (3.9, by + 0.3)], Easing::EaseInOut);
        key(&mut c.scale, &[(c1 - 0.05, 100.0), (c1 + 0.05, 82.0), (c1 + 0.2, 100.0), (c2 - 0.05, 100.0), (c2 + 0.05, 82.0), (c2 + 0.2, 100.0)], Easing::EaseOut);
        l.push(c);
        v.push(("Like & Subscribe", MotionGraphic { layers: l, duration: 5.5, ..Default::default() }));
    }

    // Notification bell with a red badge
    {
        let mut l = vec![ringing_bell(960.0, 540.0, 200.0, 0.0, 60.0)];
        let mut badge = layer(MgShape::Ellipse { w: 78.0, h: 78.0 }, red);
        badge.name = "Badge".into();
        badge.stroke_width = 6.0;
        badge.stroke = [0.1, 0.1, 0.12, 1.0];
        at(&mut badge, 1030.0, 470.0);
        badge.start = 0.4;
        key(&mut badge.scale, &[(0.0, 0.0), (0.25, 125.0), (0.4, 100.0)], Easing::EaseOut);
        let mut n = layer(MgShape::Text { text: "1".into(), size: 50.0, bold: true }, white);
        at(&mut n, 1030.0, 470.0);
        n.start = 0.5;
        key(&mut n.scale, &[(0.0, 0.0), (0.2, 100.0)], Easing::EaseOut);
        l.push(badge);
        l.push(n);
        v.push(("Notification Bell", MotionGraphic { layers: l, duration: 2.0, ..Default::default() }));
    }

    // Breaking news lower third with a looping ticker
    {
        let y = 900.0;
        let mut bar = layer(MgShape::Rect { w: 1920.0, h: 96.0, radius: 0.0 }, [0.75, 0.04, 0.07, 1.0]);
        bar.name = "Red bar".into();
        at(&mut bar, 960.0, y);
        key(&mut bar.trim, &[(0.0, 0.0), (0.45, 100.0)], Easing::EaseOut);
        let mut tag = layer(MgShape::Rect { w: 470.0, h: 96.0, radius: 0.0 }, white);
        tag.name = "Label".into();
        at(&mut tag, 235.0, y);
        tag.start = 0.25;
        key(&mut tag.x, &[(0.0, -0.2), (0.4, 235.0 / REF_W)], Easing::Back);
        let mut lbl = layer(MgShape::Text { text: "BREAKING NEWS".into(), size: 50.0, bold: true }, [0.75, 0.04, 0.07, 1.0]);
        at(&mut lbl, 235.0, y);
        lbl.start = 0.25;
        key(&mut lbl.x, &[(0.0, -0.2), (0.4, 235.0 / REF_W)], Easing::Back);
        let mut head = layer(MgShape::Text { text: "Your headline goes here".into(), size: 52.0, bold: true }, white);
        head.name = "Headline".into();
        at(&mut head, 1180.0, y);
        head.start = 0.6;
        key(&mut head.trim, &[(0.0, 0.0), (0.8, 100.0)], Easing::Linear);
        let mut strip = layer(MgShape::Rect { w: 1920.0, h: 58.0, radius: 0.0 }, [0.06, 0.06, 0.09, 0.96]);
        strip.name = "Ticker bar".into();
        at(&mut strip, 960.0, y + 77.0);
        strip.start = 0.4;
        key(&mut strip.opacity, &[(0.0, 0.0), (0.3, 100.0)], Easing::Linear);
        let mut ticker = layer(MgShape::Text { text: "LIVE  •  More details at the top of the hour  •  Stay with us for updates  •  Weather and traffic next".into(), size: 34.0, bold: false }, white);
        ticker.name = "Ticker (loops)".into();
        ticker.start = 0.6;
        ticker.y = Anim::new((y + 77.0) / REF_H);
        key(&mut ticker.x, &[(0.0, 1.45), (12.0, -0.45)], Easing::Linear);
        ticker.loop_keys = MgLoop::Loop;
        let mut live = layer(MgShape::Rect { w: 120.0, h: 46.0, radius: 6.0 }, [0.75, 0.04, 0.07, 1.0]);
        live.name = "LIVE badge".into();
        at(&mut live, 1790.0, 80.0);
        live.start = 0.3;
        key(&mut live.scale, &[(0.0, 0.0), (0.3, 100.0)], Easing::Back);
        let mut live_t = layer(MgShape::Text { text: "LIVE".into(), size: 30.0, bold: true }, white);
        at(&mut live_t, 1790.0, 80.0);
        live_t.start = 0.4;
        key(&mut live_t.opacity, &[(0.0, 100.0), (0.5, 100.0), (0.6, 30.0), (1.0, 100.0)], Easing::EaseInOut);
        live_t.loop_keys = MgLoop::Loop;
        v.push(("Breaking News", MotionGraphic { layers: vec![bar, strip, ticker, tag, lbl, head, live, live_t], duration: 6.0, ..Default::default() }));
    }

    // Live badge with a blinking dot (the whole graphic loops)
    {
        let mut b = layer(MgShape::Rect { w: 190.0, h: 64.0, radius: 10.0 }, [0.88, 0.07, 0.1, 1.0]);
        at(&mut b, 170.0, 90.0);
        let mut dot = layer(MgShape::Ellipse { w: 22.0, h: 22.0 }, white);
        at(&mut dot, 113.0, 90.0);
        key(&mut dot.opacity, &[(0.0, 100.0), (0.5, 100.0), (0.6, 0.0), (0.95, 0.0), (1.0, 100.0)], Easing::Linear);
        let mut t = layer(MgShape::Text { text: "LIVE".into(), size: 40.0, bold: true }, white);
        at(&mut t, 188.0, 90.0);
        v.push(("Live Badge", MotionGraphic { layers: vec![b, dot, t], duration: 1.0, looping: MgLoop::Loop, ..Default::default() }));
    }

    // Heart burst: a heart pops and small hearts fly out
    {
        let mut heart = layer(MgShape::Icon { icon: MgIcon::Heart, size: 260.0 }, [1.0, 0.18, 0.35, 1.0]);
        key(&mut heart.scale, &[(0.0, 0.0), (0.3, 125.0), (0.45, 95.0), (0.6, 100.0), (1.6, 100.0), (1.9, 0.0)], Easing::EaseOut);
        let mut ring = layer(MgShape::Ring { radius: 140.0, thickness: 10.0 }, [1.0, 0.45, 0.6, 1.0]);
        ring.start = 0.2;
        ring.end = 1.0;
        key(&mut ring.scale, &[(0.0, 60.0), (0.6, 200.0)], Easing::EaseOut);
        key(&mut ring.opacity, &[(0.0, 100.0), (0.6, 0.0)], Easing::Linear);
        let mut small = layer(MgShape::Icon { icon: MgIcon::Heart, size: 46.0 }, [1.0, 0.55, 0.7, 1.0]);
        small.offset = [0.0, -150.0];
        small.start = 0.25;
        small.end = 1.4;
        small.repeater = Some(Repeater { count: 8, dx: 0.0, dy: 0.0, rotate: 45.0, scale: 1.0, opacity: 1.0, delay: 0.0 });
        key(&mut small.scale, &[(0.0, 40.0), (0.8, 180.0)], Easing::EaseOut);
        key(&mut small.opacity, &[(0.0, 100.0), (0.5, 100.0), (0.9, 0.0)], Easing::Linear);
        v.push(("Heart Burst", MotionGraphic { layers: vec![ring, small, heart], duration: 2.0, ..Default::default() }));
    }

    // Comment & share: two round buttons pop in turn
    {
        let mut l = Vec::new();
        for (i, (ic, word, col)) in [(MgIcon::Comment, "Comment", [0.2, 0.75, 0.45, 1.0]), (MgIcon::Share, "Share", [0.55, 0.35, 1.0, 1.0])].into_iter().enumerate() {
            let x = 820.0 + i as f32 * 280.0;
            let t0 = i as f64 * 0.35;
            let mut c = layer(MgShape::Ellipse { w: 170.0, h: 170.0 }, col);
            at(&mut c, x, 500.0);
            c.start = t0 as f32;
            pop(&mut c, t0, None, 3.0);
            let mut icon = layer(MgShape::Icon { icon: ic, size: 92.0 }, white);
            at(&mut icon, x, 500.0);
            icon.start = t0 as f32 + 0.1;
            pop(&mut icon, t0 + 0.1, None, 3.0);
            let mut t = layer(MgShape::Text { text: word.into(), size: 40.0, bold: true }, white);
            at(&mut t, x, 630.0);
            t.start = t0 as f32 + 0.25;
            key(&mut t.trim, &[(0.0, 0.0), (0.35, 100.0)], Easing::Linear);
            key(&mut t.opacity, &[(2.5 - t0 - 0.25, 100.0), (2.8 - t0 - 0.25, 0.0)], Easing::Linear);
            l.extend([c, icon, t]);
        }
        v.push(("Comment & Share", MotionGraphic { layers: l, duration: 3.0, ..Default::default() }));
    }

    // Swipe up: a bouncing arrow (looping keyframes)
    {
        let mut a = layer(MgShape::Icon { icon: MgIcon::ArrowUp, size: 120.0 }, white);
        at(&mut a, 960.0, 880.0);
        key(&mut a.y, &[(0.0, 880.0 / REF_H), (0.35, 830.0 / REF_H), (0.7, 880.0 / REF_H)], Easing::EaseInOut);
        a.loop_keys = MgLoop::Loop;
        let mut t = layer(MgShape::Text { text: "SWIPE UP".into(), size: 44.0, bold: true }, white);
        at(&mut t, 960.0, 980.0);
        key(&mut t.opacity, &[(0.0, 0.0), (0.3, 100.0)], Easing::Linear);
        v.push(("Swipe Up", MotionGraphic { layers: vec![a, t], duration: 2.0, ..Default::default() }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_render_and_stingers_cover_middle() {
        for (name, mg) in presets() {
            let img = mg.render(mg.duration * 0.5, 96, 54, 0.05, 1920.0, 1080.0);
            assert!(img.px.iter().all(|p| p.iter().all(|c| c.is_finite())), "{name}");
            assert!(img.px.iter().any(|p| p[3] > 0.1), "{name} draws nothing mid-way");
            if name.starts_with("Stinger") {
                let covered = img.px.iter().filter(|p| p[3] > 0.95).count();
                assert!(covered as f32 > img.px.len() as f32 * 0.9, "{name} covers only {covered}");
            }
        }
    }

    #[test]
    fn ring_trim_draws_partial_arc() {
        let mut l = MgLayer::new(MgShape::Ring { radius: 20.0, thickness: 6.0 });
        l.trim = Anim::new(50.0);
        let mg = MotionGraphic { layers: vec![l], duration: 1.0, background: [0.0; 4], looping: MgLoop::Off };
        let img = mg.render(0.0, 64, 64, 1.0, 64.0, 64.0);
        // right half drawn (clockwise from 12 to 6), left half empty
        assert!(img.get(32 + 20, 32)[3] > 0.5);
        assert!(img.get(32 - 20, 32)[3] < 0.05);
    }

    #[test]
    fn loops_repeat_time() {
        assert_eq!(MgLoop::Loop.map(2.5, 1.0), 0.5);
        assert!((MgLoop::PingPong.map(1.25, 1.0) - 0.75).abs() < 1e-6);
        assert_eq!(MgLoop::Off.map(7.0, 1.0), 7.0);
        // a looping layer looks the same one period later
        let mut l = MgLayer::new(MgShape::Ellipse { w: 10.0, h: 10.0 });
        key(&mut l.x, &[(0.0, 0.2), (1.0, 0.8)], Easing::Linear);
        l.loop_keys = MgLoop::Loop;
        let mg = MotionGraphic { layers: vec![l], duration: 5.0, ..Default::default() };
        let a = mg.render(0.3, 64, 16, 1.0, 64.0, 16.0);
        let b = mg.render(2.3, 64, 16, 1.0, 64.0, 16.0);
        assert_eq!(a.px, b.px);
    }

    #[test]
    fn icons_draw() {
        for ic in MgIcon::ALL {
            let mut l = MgLayer::new(MgShape::Icon { icon: ic, size: 40.0 });
            l.fill = [1.0, 0.0, 0.0, 1.0];
            let mg = MotionGraphic { layers: vec![l], duration: 1.0, ..Default::default() };
            let img = mg.render(0.0, 64, 64, 1.0, 64.0, 64.0);
            let n = img.px.iter().filter(|p| p[3] > 0.5).count();
            assert!(n > 100, "{ic:?} drew {n} px");
        }
    }

    /// `FX_OUT=dir cargo test motion_gallery -- --ignored`: frames of the social presets.
    #[test]
    #[ignore]
    fn motion_gallery() {
        let Ok(out) = std::env::var("FX_OUT") else { return };
        let shots: &[(&str, &[f32])] = &[
            ("Like Button", &[1.0, 1.75]),
            ("Subscribe Button", &[1.2, 2.5]),
            ("Like & Subscribe", &[2.0, 3.0]),
            ("Notification Bell", &[1.1]),
            ("Breaking News", &[2.0]),
            ("Live Badge", &[0.2]),
            ("Heart Burst", &[0.6]),
            ("Comment & Share", &[1.2]),
            ("Swipe Up", &[0.5]),
            ("Idea!", &[0.8]),
            ("Surprise!", &[0.6]),
            ("Confused ?", &[0.8]),
            ("Angry 💢", &[0.5]),
            ("Sweat Drop", &[0.7]),
            ("Sleepy Zzz", &[1.3]),
            ("Dizzy Stars", &[0.3]),
            ("Sparkles ✨", &[0.5]),
            ("Comic POW!", &[0.6]),
            ("Comic BOOM!", &[0.4]),
        ];
        let all = presets();
        for (name, times) in shots {
            let mg = &all.iter().find(|(n, _)| n == name).unwrap().1;
            for (i, t) in times.iter().enumerate() {
                let im = mg.render(*t, 640, 360, 640.0 / 1920.0, 1920.0, 1080.0);
                let mut bg = Img::filled(640, 360, [0.25, 0.3, 0.38, 1.0]);
                img::composite(&mut bg, &im, img::BlendMode::Normal, 1.0);
                std::fs::write(format!("{out}/mg_{}_{i}.rgba", name.replace([' ', '&'], "_")), bg.to_rgba8()).unwrap();
            }
        }
    }
}
