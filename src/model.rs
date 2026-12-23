//! Project data model: media bin, tracks, clips, markers and edit operations.

use crate::audio_fx::AudioFx;
use crate::effects::Effect;
use crate::img::BlendMode;
use crate::keyframe::Anim;
use crate::transitions::Transition;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub type Id = u64;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub fn new_id() -> Id {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

fn bump_ids(max: Id) {
    NEXT_ID.fetch_max(max + 1, Ordering::Relaxed);
}

/// Times closer than this are considered equal (well under one frame).
pub const TIME_EPS: f64 = 1e-3;

// ------------------------------------------------------------------ settings

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProjectSettings {
    pub width: u32,
    pub height: u32,
    pub fps_num: u32,
    pub fps_den: u32,
    pub sample_rate: u32,
    pub background: [f32; 4],
}

impl Default for ProjectSettings {
    fn default() -> Self {
        Self { width: 1920, height: 1080, fps_num: 30, fps_den: 1, sample_rate: 48000, background: [0.0, 0.0, 0.0, 1.0] }
    }
}

pub struct Preset {
    pub name: &'static str,
    pub w: u32,
    pub h: u32,
    pub fps: (u32, u32),
}

pub const PRESETS: &[Preset] = &[
    Preset { name: "1080p 30 fps (16:9)", w: 1920, h: 1080, fps: (30, 1) },
    Preset { name: "1080p 60 fps (16:9)", w: 1920, h: 1080, fps: (60, 1) },
    Preset { name: "1080p 24 fps (16:9)", w: 1920, h: 1080, fps: (24, 1) },
    Preset { name: "1080p 29.97 fps (16:9)", w: 1920, h: 1080, fps: (30000, 1001) },
    Preset { name: "1080p 25 fps PAL (16:9)", w: 1920, h: 1080, fps: (25, 1) },
    Preset { name: "4K UHD 30 fps", w: 3840, h: 2160, fps: (30, 1) },
    Preset { name: "4K UHD 60 fps", w: 3840, h: 2160, fps: (60, 1) },
    Preset { name: "720p HD 25 fps", w: 1280, h: 720, fps: (25, 1) },
    Preset { name: "720p HD 30 fps", w: 1280, h: 720, fps: (30, 1) },
    Preset { name: "720p HD 60 fps", w: 1280, h: 720, fps: (60, 1) },
    Preset { name: "2K QHD 1440p 30 fps", w: 2560, h: 1440, fps: (30, 1) },
    Preset { name: "2K QHD 1440p 60 fps", w: 2560, h: 1440, fps: (60, 1) },
    Preset { name: "2K DCI 24 fps (2048×1080)", w: 2048, h: 1080, fps: (24, 1) },
    Preset { name: "2K DCI 30 fps (2048×1080)", w: 2048, h: 1080, fps: (30, 1) },
    Preset { name: "Vertical 720×1280", w: 720, h: 1280, fps: (30, 1) },
    Preset { name: "Vertical 2K 1440×2560", w: 1440, h: 2560, fps: (30, 1) },
    Preset { name: "Vertical 9:16 (Shorts/Reels)", w: 1080, h: 1920, fps: (30, 1) },
    Preset { name: "Square 1:1", w: 1080, h: 1080, fps: (30, 1) },
    Preset { name: "Portrait 4:5", w: 1080, h: 1350, fps: (30, 1) },
    Preset { name: "Cinema 21:9", w: 2560, h: 1080, fps: (24, 1) },
];

impl ProjectSettings {
    pub fn fps(&self) -> f64 {
        self.fps_num as f64 / self.fps_den.max(1) as f64
    }
    pub fn frame_dur(&self) -> f64 {
        1.0 / self.fps()
    }
    /// Round a time to the nearest frame boundary.
    pub fn snap(&self, t: f64) -> f64 {
        let f = self.fps();
        (t * f).round() / f
    }
    pub fn frame_of(&self, t: f64) -> i64 {
        (t * self.fps() + 1e-6).floor() as i64
    }
    pub fn time_of(&self, frame: i64) -> f64 {
        frame as f64 / self.fps()
    }
    pub fn timecode(&self, t: f64) -> String {
        timecode(t, self.fps())
    }
}

pub fn timecode(t: f64, fps: f64) -> String {
    let t = t.max(0.0);
    let total_frames = (t * fps + 1e-6).floor() as i64;
    let fpsr = fps.round().max(1.0) as i64;
    let frames = total_frames % fpsr;
    let secs = total_frames / fpsr;
    format!("{:02}:{:02}:{:02}:{:02}", secs / 3600, (secs / 60) % 60, secs % 60, frames)
}

// ------------------------------------------------------------------ media

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MediaKind {
    Video,
    Audio,
    Image,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MediaItem {
    pub id: Id,
    pub path: PathBuf,
    pub name: String,
    pub kind: MediaKind,
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub has_video: bool,
    pub has_audio: bool,
    pub audio_rate: u32,
    pub audio_channels: u16,
    #[serde(default)]
    pub codec: String,
}

impl MediaItem {
    pub fn natural_size(&self) -> (f32, f32) {
        (self.width.max(1) as f32, self.height.max(1) as f32)
    }
}

// ------------------------------------------------------------------ tracks

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrackKind {
    Video,
    Audio,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub id: Id,
    pub kind: TrackKind,
    pub name: String,
    /// Video: hidden. Audio: muted.
    pub muted: bool,
    pub locked: bool,
    #[serde(default)]
    pub solo: bool,
    /// Track gain in dB (audio tracks).
    #[serde(default)]
    pub volume_db: f32,
    #[serde(default)]
    pub pan: f32,
    #[serde(default = "default_track_height")]
    pub height: f32,
    /// Track-level video effects (applied to the whole track) — video tracks.
    #[serde(default)]
    pub effects: Vec<Effect>,
    /// Track-level audio effects — audio tracks.
    #[serde(default)]
    pub audio_fx: Vec<AudioFx>,
    /// Track opacity in percent (video tracks).
    #[serde(default = "full_opacity")]
    pub opacity: f32,
    #[serde(default)]
    pub blend: BlendMode,
    /// Colour label index.
    #[serde(default)]
    pub color: u8,
}

fn full_opacity() -> f32 {
    100.0
}

fn default_track_height() -> f32 {
    56.0
}

impl Track {
    pub fn new(kind: TrackKind, name: impl Into<String>) -> Self {
        Self {
            id: new_id(),
            kind,
            name: name.into(),
            muted: false,
            locked: false,
            solo: false,
            volume_db: 0.0,
            pan: 0.0,
            height: if kind == TrackKind::Video { 62.0 } else { 48.0 },
            effects: Vec::new(),
            audio_fx: Vec::new(),
            opacity: 100.0,
            blend: BlendMode::Normal,
            color: 0,
        }
    }
}

// ------------------------------------------------------------------ clips

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum FitMode {
    #[default]
    Fit,
    Fill,
    Stretch,
    Original,
}

impl FitMode {
    pub const ALL: [FitMode; 4] = [FitMode::Fit, FitMode::Fill, FitMode::Stretch, FitMode::Original];
    pub fn label(self) -> &'static str {
        match self {
            FitMode::Fit => "Fit (letterbox)",
            FitMode::Fill => "Fill (crop)",
            FitMode::Stretch => "Stretch",
            FitMode::Original => "Original size",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transform {
    /// Offset from composition centre, project pixels.
    pub x: Anim,
    pub y: Anim,
    /// Percent.
    pub scale: Anim,
    /// Extra horizontal / vertical stretch, percent.
    #[serde(default = "hundred")]
    pub scale_x: Anim,
    #[serde(default = "hundred")]
    pub scale_y: Anim,
    /// Degrees, clockwise.
    pub rotation: Anim,
    /// Anchor point offset from layer centre (layer pixels).
    pub anchor_x: Anim,
    pub anchor_y: Anim,
    /// Percent.
    pub opacity: Anim,
    /// Travel along a path (a preset or an SVG's line named "path"): the
    /// clip's centre follows it, Position X / Y then offset it.
    #[serde(default)]
    pub path: Option<crate::paths::MotionPath>,
}

fn hundred() -> Anim {
    Anim::new(100.0)
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            x: Anim::new(0.0),
            y: Anim::new(0.0),
            scale: Anim::new(100.0),
            scale_x: Anim::new(100.0),
            scale_y: Anim::new(100.0),
            rotation: Anim::new(0.0),
            anchor_x: Anim::new(0.0),
            anchor_y: Anim::new(0.0),
            opacity: Anim::new(100.0),
            path: None,
        }
    }
}

impl Transform {
    pub fn anims_mut(&mut self) -> [(&'static str, &mut Anim); 9] {
        [
            ("Position X", &mut self.x),
            ("Position Y", &mut self.y),
            ("Scale", &mut self.scale),
            ("Scale Width", &mut self.scale_x),
            ("Scale Height", &mut self.scale_y),
            ("Rotation", &mut self.rotation),
            ("Anchor X", &mut self.anchor_x),
            ("Anchor Y", &mut self.anchor_y),
            ("Opacity", &mut self.opacity),
        ]
    }
    pub fn anims(&self) -> [&Anim; 9] {
        [
            &self.x,
            &self.y,
            &self.scale,
            &self.scale_x,
            &self.scale_y,
            &self.rotation,
            &self.anchor_x,
            &self.anchor_y,
            &self.opacity,
        ]
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Crop {
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub bottom: f32,
    /// Put the part left after cropping where the whole picture's centre was
    /// (it also becomes the centre for rotation and scale).
    #[serde(default)]
    pub recenter: bool,
}

impl Crop {
    pub fn is_none(&self) -> bool {
        self.left <= 0.0 && self.right <= 0.0 && self.top <= 0.0 && self.bottom <= 0.0
    }

    /// Centre of the part left after cropping, relative to the picture's
    /// centre, for a picture `nw` × `nh` (natural px).
    pub fn visible_center(&self, nw: f32, nh: f32) -> [f32; 2] {
        let l = self.left.clamp(0.0, 100.0) / 100.0;
        let r = self.right.clamp(0.0, 100.0) / 100.0;
        let t = self.top.clamp(0.0, 100.0) / 100.0;
        let b = self.bottom.clamp(0.0, 100.0) / 100.0;
        [(l - r) / 2.0 * nw, (t - b) / 2.0 * nh]
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioProps {
    /// Clip gain in dB (keyframeable "rubber band").
    pub volume: Anim,
    /// -100 (left) .. 100 (right).
    pub pan: Anim,
    pub fade_in: f64,
    pub fade_out: f64,
    pub muted: bool,
    /// Pitch change in semitones (fractions = cents), without changing speed.
    #[serde(default)]
    pub pitch: f32,
    /// Keep the original pitch when the clip's speed changes (otherwise it
    /// sounds higher / lower, like a tape).
    #[serde(default = "yes")]
    pub keep_pitch: bool,
}

fn yes() -> bool {
    true
}

impl Default for AudioProps {
    fn default() -> Self {
        Self { volume: Anim::new(0.0), pan: Anim::new(0.0), fade_in: 0.0, fade_out: 0.0, muted: false, pitch: 0.0, keep_pitch: true }
    }
}

impl Clip {
    /// Pitch-shift ratio the mixer applies to this clip's sound (1 = none):
    /// the Pitch setting, plus the correction for speed with *Keep pitch*.
    pub fn pitch_ratio(&self) -> f32 {
        let mut r = crate::pitch::ratio(self.audio.pitch);
        if self.audio.keep_pitch && (self.speed - 1.0).abs() > 1e-4 && self.speed > 0.0 {
            r /= self.speed as f32;
        }
        r.clamp(0.25, 4.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TextAlign {
    Left,
    #[default]
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TextAnimation {
    #[default]
    None,
    Fade,
    Typewriter,
    SlideUp,
    SlideLeft,
    Pop,
    Blur,
    Credits,
    WordByWord,
    ZoomIn,
    SpinIn,
    Drop,
    Flicker,
    Glitch,
    LetterFade,
    Rise,
    Wave,
    Bounce,
}

impl TextAnimation {
    pub const ALL: [TextAnimation; 18] = [
        TextAnimation::None,
        TextAnimation::Fade,
        TextAnimation::Typewriter,
        TextAnimation::WordByWord,
        TextAnimation::LetterFade,
        TextAnimation::Rise,
        TextAnimation::Bounce,
        TextAnimation::Wave,
        TextAnimation::SlideUp,
        TextAnimation::SlideLeft,
        TextAnimation::Pop,
        TextAnimation::ZoomIn,
        TextAnimation::SpinIn,
        TextAnimation::Drop,
        TextAnimation::Blur,
        TextAnimation::Flicker,
        TextAnimation::Glitch,
        TextAnimation::Credits,
    ];
    pub fn label(self) -> &'static str {
        match self {
            TextAnimation::None => "None",
            TextAnimation::Fade => "Fade",
            TextAnimation::Typewriter => "Typewriter",
            TextAnimation::WordByWord => "Word by Word",
            TextAnimation::SlideUp => "Slide Up",
            TextAnimation::SlideLeft => "Slide From Right",
            TextAnimation::Pop => "Pop (Overshoot)",
            TextAnimation::Blur => "Blur",
            TextAnimation::Credits => "Rolling Credits",
            TextAnimation::ZoomIn => "Zoom",
            TextAnimation::SpinIn => "Spin",
            TextAnimation::Drop => "Drop & Bounce",
            TextAnimation::Flicker => "Flicker",
            TextAnimation::Glitch => "Glitch",
            TextAnimation::LetterFade => "Letter Fade",
            TextAnimation::Rise => "Letters Rise",
            TextAnimation::Wave => "Wave (continuous)",
            TextAnimation::Bounce => "Letters Bounce",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TitleData {
    pub text: String,
    /// Font file; None = built-in font.
    pub font: Option<PathBuf>,
    pub size: f32,
    pub color: [f32; 4],
    pub outline_color: [f32; 4],
    pub outline_width: f32,
    pub shadow: bool,
    pub shadow_color: [f32; 4],
    pub shadow_offset: f32,
    pub shadow_blur: f32,
    pub align: TextAlign,
    pub line_spacing: f32,
    pub letter_spacing: f32,
    /// Background box colour (alpha 0 = none).
    pub box_color: [f32; 4],
    pub box_padding: f32,
    /// Position of text block within frame: 0..1 (0.5 = centre).
    pub pos_x: f32,
    pub pos_y: f32,
    pub animation: TextAnimation,
    /// In/out animation length in seconds.
    pub anim_duration: f64,
    /// Speed curve of the in/out animations (None = each animation's own).
    #[serde(default)]
    pub anim_ease: Option<crate::keyframe::Easing>,
    #[serde(default)]
    pub italic: bool,
    #[serde(default)]
    pub bold: bool,
    /// Second colour for a gradient fill (None = solid).
    #[serde(default)]
    pub gradient: Option<[f32; 4]>,
    #[serde(default = "ninety")]
    pub gradient_angle: f32,
    /// Outer glow size in px (0 = off).
    #[serde(default)]
    pub glow: f32,
    #[serde(default = "glow_color")]
    pub glow_color: [f32; 4],
    #[serde(default)]
    pub box_radius: f32,
    /// Stretch the background box across the full frame width.
    #[serde(default)]
    pub box_full_width: bool,
    #[serde(default)]
    pub uppercase: bool,
    /// Exit animation (None = mirror the entrance animation).
    #[serde(default)]
    pub out_animation: Option<TextAnimation>,
    /// Text opacity in percent.
    #[serde(default = "hundred_f")]
    pub opacity: f32,
    /// Shape of the background box.
    #[serde(default)]
    pub box_shape: BoxShape,
    /// Border around the box (px, 0 = none).
    #[serde(default)]
    pub box_border: f32,
    #[serde(default = "white4")]
    pub box_border_color: [f32; 4],
    /// Picture used as the box (BoxShape::Custom): PNG, JPG, WebP or SVG.
    #[serde(default)]
    pub box_image: Option<PathBuf>,
    /// Custom box: part of the picture's left / right ends kept unstretched (percent).
    #[serde(default = "twenty_five")]
    pub box_slice: f32,
}

fn white4() -> [f32; 4] {
    [1.0; 4]
}
fn twenty_five() -> f32 {
    25.0
}

/// Shape of a title's background box.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum BoxShape {
    #[default]
    Rectangle,
    Pill,
    Slanted,
    CutCorners,
    Hexagon,
    Arrow,
    Tag,
    Ribbon,
    SpeechBubble,
    ThoughtBubble,
    Ellipse,
    Underline,
    Brackets,
    /// Comic explosion star (POW! BAM!).
    Burst,
    /// Spiky comic shout bubble.
    Shout,
    /// A picture stretched behind the text.
    Custom,
}

impl BoxShape {
    pub const ALL: [BoxShape; 16] = [
        BoxShape::Rectangle,
        BoxShape::Pill,
        BoxShape::Slanted,
        BoxShape::CutCorners,
        BoxShape::Hexagon,
        BoxShape::Arrow,
        BoxShape::Tag,
        BoxShape::Ribbon,
        BoxShape::SpeechBubble,
        BoxShape::ThoughtBubble,
        BoxShape::Ellipse,
        BoxShape::Underline,
        BoxShape::Brackets,
        BoxShape::Burst,
        BoxShape::Shout,
        BoxShape::Custom,
    ];
    pub fn label(self) -> &'static str {
        match self {
            BoxShape::Rectangle => "Rectangle",
            BoxShape::Pill => "Pill",
            BoxShape::Slanted => "Slanted",
            BoxShape::CutCorners => "Cut corners",
            BoxShape::Hexagon => "Hexagon",
            BoxShape::Arrow => "Arrow",
            BoxShape::Tag => "Tag",
            BoxShape::Ribbon => "Ribbon banner",
            BoxShape::SpeechBubble => "Speech bubble",
            BoxShape::ThoughtBubble => "Thought bubble",
            BoxShape::Ellipse => "Ellipse",
            BoxShape::Underline => "Underline",
            BoxShape::Brackets => "Corner brackets",
            BoxShape::Burst => "Comic burst (POW!)",
            BoxShape::Shout => "Comic shout bubble",
            BoxShape::Custom => "Custom picture…",
        }
    }
}

fn ninety() -> f32 {
    90.0
}
fn glow_color() -> [f32; 4] {
    [0.3, 0.8, 1.0, 1.0]
}
fn hundred_f() -> f32 {
    100.0
}

impl Default for TitleData {
    fn default() -> Self {
        Self {
            text: "Your Title Here".into(),
            font: None,
            size: 96.0,
            color: [1.0, 1.0, 1.0, 1.0],
            outline_color: [0.0, 0.0, 0.0, 1.0],
            outline_width: 0.0,
            shadow: true,
            shadow_color: [0.0, 0.0, 0.0, 0.7],
            shadow_offset: 4.0,
            shadow_blur: 6.0,
            align: TextAlign::Center,
            line_spacing: 1.15,
            letter_spacing: 0.0,
            box_color: [0.0, 0.0, 0.0, 0.0],
            box_padding: 24.0,
            pos_x: 0.5,
            pos_y: 0.5,
            animation: TextAnimation::Fade,
            anim_duration: 0.6,
            anim_ease: None,
            italic: false,
            bold: false,
            gradient: None,
            gradient_angle: 90.0,
            glow: 0.0,
            glow_color: glow_color(),
            box_radius: 0.0,
            box_full_width: false,
            uppercase: false,
            out_animation: None,
            opacity: 100.0,
            box_shape: BoxShape::Rectangle,
            box_border: 0.0,
            box_border_color: white4(),
            box_image: None,
            box_slice: 25.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ShapeKind {
    #[default]
    Rectangle,
    Ellipse,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ClipSource {
    Media(Id),
    Title(TitleData),
    /// Solid colour matte.
    Color([f32; 4]),
    /// Linear (or radial) gradient matte.
    Gradient { a: [f32; 4], b: [f32; 4], angle: f32, radial: bool },
    /// Shape layer (sized in project pixels).
    Shape { kind: ShapeKind, w: f32, h: f32, fill: [f32; 4], stroke: [f32; 4], stroke_width: f32, corner: f32 },
    /// Adjustment layer: its effects apply to everything below it.
    Adjustment,
    /// Particle generator.
    Particles(crate::particles::ParticleSystem),
    /// Motion graphic (animated shape / text layers).
    MotionGraphic(crate::motion::MotionGraphic),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub id: Id,
    pub track: Id,
    pub name: String,
    pub source: ClipSource,
    /// Timeline start (s).
    pub start: f64,
    /// Timeline duration (s).
    pub duration: f64,
    /// Source in-point (s).
    pub source_in: f64,
    /// Playback speed multiplier.
    pub speed: f64,
    #[serde(default)]
    pub reverse: bool,
    /// Link group shared by a video clip and its audio.
    pub link: Option<Id>,
    pub transform: Transform,
    pub crop: Crop,
    pub fit: FitMode,
    pub blend: BlendMode,
    pub effects: Vec<Effect>,
    pub transition_in: Option<Transition>,
    pub transition_out: Option<Transition>,
    pub audio: AudioProps,
    /// Clip audio effects.
    #[serde(default)]
    pub audio_fx: Vec<AudioFx>,
    /// Masks in layer space (AE masks / Resolve windows).
    #[serde(default)]
    pub masks: Vec<crate::mask::Mask>,
    /// Use the clip on the track above as a matte.
    #[serde(default)]
    pub matte: MatteMode,
    /// Motion trackers (positions in the source frame).
    #[serde(default)]
    pub trackers: Vec<crate::tracking::Tracker>,
    #[serde(default)]
    pub motion_blur: Option<MotionBlur>,
    /// In-between frame synthesis for speed changes (optical flow etc.).
    #[serde(default)]
    pub frame_interp: crate::flow::FrameInterp,
    /// Video noise reduction.
    #[serde(default)]
    pub denoise: Option<crate::flow::Denoise>,
    /// Face recognition + blur (people found by the analysis).
    #[serde(default)]
    pub face_blur: Option<crate::faces::FaceBlur>,
    /// Background removal (subject cut-out).
    #[serde(default)]
    pub cutout: Option<crate::cutout::Cutout>,
    /// Colour label index for the timeline.
    #[serde(default)]
    pub label: u8,
    #[serde(default)]
    pub disabled: bool,
}

impl Clip {
    pub fn new(track: Id, name: impl Into<String>, source: ClipSource, start: f64, duration: f64) -> Self {
        Self {
            id: new_id(),
            track,
            name: name.into(),
            source,
            start,
            duration,
            source_in: 0.0,
            speed: 1.0,
            reverse: false,
            link: None,
            transform: Transform::default(),
            crop: Crop::default(),
            fit: FitMode::Fit,
            blend: BlendMode::Normal,
            effects: Vec::new(),
            transition_in: None,
            transition_out: None,
            audio: AudioProps::default(),
            audio_fx: Vec::new(),
            masks: Vec::new(),
            matte: MatteMode::None,
            motion_blur: None,
            frame_interp: Default::default(),
            denoise: None,
            face_blur: None,
            cutout: None,
            trackers: Vec::new(),
            label: 0,
            disabled: false,
        }
    }

    pub fn end(&self) -> f64 {
        self.start + self.duration
    }

    pub fn contains(&self, t: f64) -> bool {
        t >= self.start - 1e-9 && t < self.end() - 1e-9
    }

    pub fn media_id(&self) -> Option<Id> {
        match self.source {
            ClipSource::Media(id) => Some(id),
            _ => None,
        }
    }

    /// Source time for timeline time `t` (not clamped).
    pub fn source_time(&self, t: f64) -> f64 {
        let local = t - self.start;
        if self.reverse {
            self.source_in + (self.duration - local) * self.speed
        } else {
            self.source_in + local * self.speed
        }
    }

    pub fn local(&self, t: f64) -> f64 {
        t - self.start
    }

    pub fn has_keyframes(&self) -> bool {
        self.transform.anims().iter().any(|a| a.animated())
            || self.effects.iter().any(|e| e.animated())
            || self.masks.iter().any(|m| m.animated())
            || self.audio.volume.animated()
            || self.audio.pan.animated()
    }

    /// All keyframe times (clip-local) for timeline display.
    pub fn keyframe_times(&self) -> Vec<f64> {
        let mut v: Vec<f64> = Vec::new();
        let mut push = |a: &Anim| v.extend(a.keys.iter().map(|k| k.t));
        for a in self.transform.anims() {
            push(a);
        }
        for e in &self.effects {
            for a in &e.params {
                push(a);
            }
        }
        push(&self.audio.volume);
        push(&self.audio.pan);
        for m in &self.masks {
            for a in [&m.x, &m.y, &m.w, &m.h, &m.rotation, &m.feather, &m.expansion, &m.opacity] {
                push(a);
            }
        }
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v.dedup_by(|a, b| (*a - *b).abs() < 1e-4);
        v
    }

    fn for_each_anim(&mut self, mut f: impl FnMut(&mut Anim)) {
        for (_, a) in self.transform.anims_mut() {
            f(a);
        }
        for e in &mut self.effects {
            for a in &mut e.params {
                f(a);
            }
        }
        f(&mut self.audio.volume);
        f(&mut self.audio.pan);
        for m in &mut self.masks {
            for a in m.anims_mut() {
                f(a);
            }
        }
    }

    pub fn shift_keys(&mut self, dt: f64) {
        self.for_each_anim(|a| a.shift(dt));
    }

    pub fn scale_keys(&mut self, k: f64) {
        self.for_each_anim(|a| a.scale_time(k));
    }

}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum MatteMode {
    #[default]
    None,
    Alpha,
    AlphaInverted,
    Luma,
    LumaInverted,
}

impl MatteMode {
    pub const ALL: [MatteMode; 5] = [MatteMode::None, MatteMode::Alpha, MatteMode::AlphaInverted, MatteMode::Luma, MatteMode::LumaInverted];
    pub fn label(self) -> &'static str {
        match self {
            MatteMode::None => "No track matte",
            MatteMode::Alpha => "Alpha matte (track above)",
            MatteMode::AlphaInverted => "Alpha inverted matte",
            MatteMode::Luma => "Luma matte (track above)",
            MatteMode::LumaInverted => "Luma inverted matte",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MotionBlur {
    /// Sub-frame samples (2..16).
    pub samples: u32,
    /// Shutter angle in degrees (180 = film look).
    pub shutter: f32,
}

impl Default for MotionBlur {
    fn default() -> Self {
        Self { samples: 6, shutter: 180.0 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Marker {
    pub id: Id,
    pub time: f64,
    pub name: String,
    pub color: u8,
}

// ------------------------------------------------------------------ project

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub name: String,
    pub settings: ProjectSettings,
    pub media: Vec<MediaItem>,
    pub tracks: Vec<Track>,
    pub clips: Vec<Clip>,
    pub markers: Vec<Marker>,
    /// In/out work-area range for export.
    #[serde(default)]
    pub work_area: Option<(f64, f64)>,
    #[serde(default)]
    pub master_volume_db: f32,
    /// Subtitle tracks (one language each).
    #[serde(default)]
    pub subtitles: Vec<crate::subtitles::SubtitleTrack>,
}

impl Default for Project {
    fn default() -> Self {
        let tracks = vec![
            Track::new(TrackKind::Video, "Video 1"),
            Track::new(TrackKind::Video, "Video 2"),
            Track::new(TrackKind::Video, "Titles"),
            Track::new(TrackKind::Audio, "Audio 1"),
            Track::new(TrackKind::Audio, "Audio 2"),
            Track::new(TrackKind::Audio, "Music"),
        ];
        Self {
            name: "Untitled Project".into(),
            settings: ProjectSettings::default(),
            media: Vec::new(),
            tracks,
            clips: Vec::new(),
            markers: Vec::new(),
            work_area: None,
            master_volume_db: 0.0,
            subtitles: Vec::new(),
        }
    }
}

impl Project {
    pub fn duration(&self) -> f64 {
        self.clips.iter().map(|c| c.end()).fold(0.0, f64::max)
    }

    pub fn media(&self, id: Id) -> Option<&MediaItem> {
        self.media.iter().find(|m| m.id == id)
    }

    pub fn track(&self, id: Id) -> Option<&Track> {
        self.tracks.iter().find(|t| t.id == id)
    }

    pub fn track_mut(&mut self, id: Id) -> Option<&mut Track> {
        self.tracks.iter_mut().find(|t| t.id == id)
    }

    pub fn clip(&self, id: Id) -> Option<&Clip> {
        self.clips.iter().find(|c| c.id == id)
    }

    pub fn clip_mut(&mut self, id: Id) -> Option<&mut Clip> {
        self.clips.iter_mut().find(|c| c.id == id)
    }

    pub fn video_tracks(&self) -> impl Iterator<Item = &Track> {
        self.tracks.iter().filter(|t| t.kind == TrackKind::Video)
    }

    pub fn audio_tracks(&self) -> impl Iterator<Item = &Track> {
        self.tracks.iter().filter(|t| t.kind == TrackKind::Audio)
    }

    /// Clips on a track sorted by start.
    pub fn track_clips(&self, track: Id) -> Vec<&Clip> {
        let mut v: Vec<&Clip> = self.clips.iter().filter(|c| c.track == track).collect();
        v.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap());
        v
    }

    /// Clip immediately before `clip` on the same track that ends where it starts.
    pub fn adjacent_prev(&self, clip: &Clip) -> Option<&Clip> {
        self.clips
            .iter()
            .find(|c| c.track == clip.track && c.id != clip.id && (c.end() - clip.start).abs() < TIME_EPS)
    }

    pub fn adjacent_next(&self, clip: &Clip) -> Option<&Clip> {
        self.clips
            .iter()
            .find(|c| c.track == clip.track && c.id != clip.id && (c.start - clip.end()).abs() < TIME_EPS)
    }

    /// Ids of the clip and its linked partners.
    pub fn linked_group(&self, id: Id) -> Vec<Id> {
        match self.clip(id).and_then(|c| c.link) {
            Some(link) => self.clips.iter().filter(|c| c.link == Some(link)).map(|c| c.id).collect(),
            None => vec![id],
        }
    }

    /// Whether [start, end) on `track` is free, ignoring clips in `ignore`.
    pub fn is_free(&self, track: Id, start: f64, end: f64, ignore: &[Id]) -> bool {
        !self.clips.iter().any(|c| {
            c.track == track && !ignore.contains(&c.id) && c.start < end - TIME_EPS && c.end() > start + TIME_EPS
        })
    }

    /// Remove the parts of clips on `track` that overlap [start, end) (overwrite edit).
    pub fn clear_range(&mut self, track: Id, start: f64, end: f64, ignore: &[Id]) {
        let ids: Vec<Id> = self
            .clips
            .iter()
            .filter(|c| c.track == track && !ignore.contains(&c.id) && c.start < end - TIME_EPS && c.end() > start + TIME_EPS)
            .map(|c| c.id)
            .collect();
        for id in ids {
            let c = self.clip(id).unwrap().clone();
            if c.start >= start - TIME_EPS && c.end() <= end + TIME_EPS {
                self.clips.retain(|x| x.id != id);
            } else if c.start < start && c.end() > end {
                // punch a hole: split twice
                if let Some(right) = self.split_clip_single(id, end) {
                    let _ = right;
                }
                self.trim_end_to(id, start);
            } else if c.start < start {
                self.trim_end_to(id, start);
            } else {
                self.trim_start_to(id, end);
            }
        }
    }

    fn trim_end_to(&mut self, id: Id, t: f64) {
        if let Some(c) = self.clip_mut(id) {
            c.duration = (t - c.start).max(0.0);
        }
    }

    fn trim_start_to(&mut self, id: Id, t: f64) {
        if let Some(c) = self.clip_mut(id) {
            let d = t - c.start;
            c.start = t;
            c.duration -= d;
            if !c.reverse {
                c.source_in += d * c.speed;
            }
            c.shift_keys(-d);
        }
    }

    /// Split one clip at timeline time `t`; returns the id of the new right half.
    pub fn split_clip_single(&mut self, id: Id, t: f64) -> Option<Id> {
        let idx = self.clips.iter().position(|c| c.id == id)?;
        let c = &self.clips[idx];
        if t <= c.start + TIME_EPS || t >= c.end() - TIME_EPS {
            return None;
        }
        let local = t - c.start;
        let mut right = c.clone();
        right.id = new_id();
        right.start = t;
        right.duration = c.duration - local;
        if c.reverse {
            // reversed: left part shows the later source times
            right.source_in = c.source_in;
        } else {
            right.source_in = c.source_in + local * c.speed;
        }
        right.transition_in = None;
        right.audio.fade_in = 0.0;
        // keyframes
        {
            let left = &self.clips[idx];
            let mut r = right;
            split_anims(left, &mut r, local);
            right = r;
        }
        let left = &mut self.clips[idx];
        if left.reverse {
            left.source_in += right.duration * left.speed;
        }
        left.duration = local;
        left.transition_out = None;
        left.audio.fade_out = 0.0;
        let left_clone = left.clone();
        let mut left_new = left_clone;
        split_anims_head(&mut left_new, local);
        self.clips[idx] = left_new;
        let rid = right.id;
        self.clips.push(right);
        Some(rid)
    }

    /// Split a clip and its linked partners. Returns new right-hand ids.
    pub fn split_at(&mut self, id: Id, t: f64) -> Vec<Id> {
        let group = self.linked_group(id);
        let new_link = new_id();
        let mut out = Vec::new();
        for gid in group.iter().copied() {
            if let Some(r) = self.split_clip_single(gid, t) {
                out.push(r);
            }
        }
        if out.len() > 1 {
            for r in &out {
                if let Some(c) = self.clip_mut(*r) {
                    c.link = Some(new_link);
                }
            }
        }
        out
    }

    pub fn delete_clips(&mut self, ids: &[Id]) {
        self.clips.retain(|c| !ids.contains(&c.id));
    }

    /// Delete clips and close the gaps they leave on their tracks.
    pub fn ripple_delete(&mut self, ids: &[Id]) {
        let mut removed: Vec<(Id, f64, f64)> =
            self.clips.iter().filter(|c| ids.contains(&c.id)).map(|c| (c.track, c.start, c.duration)).collect();
        self.delete_clips(ids);
        // process right-to-left so shifts don't interfere
        removed.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
        for (track, start, dur) in removed {
            for c in self.clips.iter_mut().filter(|c| c.track == track && c.start >= start - TIME_EPS) {
                c.start -= dur;
            }
        }
    }

    /// Delete the empty space at `t` on `track` (close gap).
    pub fn close_gap(&mut self, track: Id, t: f64) -> bool {
        let prev_end = self
            .clips
            .iter()
            .filter(|c| c.track == track && c.end() <= t + TIME_EPS)
            .map(|c| c.end())
            .fold(0.0, f64::max);
        let next_start = self
            .clips
            .iter()
            .filter(|c| c.track == track && c.start >= t - TIME_EPS)
            .map(|c| c.start)
            .fold(f64::INFINITY, f64::min);
        if !next_start.is_finite() || next_start - prev_end < TIME_EPS {
            return false;
        }
        let gap = next_start - prev_end;
        for c in self.clips.iter_mut().filter(|c| c.track == track && c.start >= next_start - TIME_EPS) {
            c.start -= gap;
        }
        true
    }

    /// Insert empty space of `dur` at `t` on all unlocked tracks (insert edit).
    pub fn insert_space(&mut self, t: f64, dur: f64) {
        let ids: Vec<Id> = self.clips.iter().filter(|c| c.contains(t) && c.start < t - TIME_EPS).map(|c| c.id).collect();
        for id in ids {
            let track_locked = self.clip(id).and_then(|c| self.track(c.track)).map(|t| t.locked).unwrap_or(false);
            if !track_locked {
                self.split_clip_single(id, t);
            }
        }
        let locked: Vec<Id> = self.tracks.iter().filter(|t| t.locked).map(|t| t.id).collect();
        for c in self.clips.iter_mut() {
            if c.start >= t - TIME_EPS && !locked.contains(&c.track) {
                c.start += dur;
            }
        }
    }

    /// Open a gap of `dur` at `t` on one track (splitting a clip that straddles `t`).
    pub fn ripple_insert(&mut self, track: Id, t: f64, dur: f64, ignore: &[Id]) {
        let straddle: Vec<Id> = self
            .clips
            .iter()
            .filter(|c| c.track == track && !ignore.contains(&c.id) && c.start < t - TIME_EPS && c.end() > t + TIME_EPS)
            .map(|c| c.id)
            .collect();
        for id in straddle {
            self.split_clip_single(id, t);
        }
        for c in self.clips.iter_mut() {
            if c.track == track && !ignore.contains(&c.id) && c.start >= t - TIME_EPS {
                c.start += dur;
            }
        }
    }

    /// Ripple-insert on every unlocked track and shift markers.
    pub fn ripple_insert_all(&mut self, t: f64, dur: f64, ignore: &[Id]) {
        let tracks: Vec<Id> = self.tracks.iter().filter(|t| !t.locked).map(|t| t.id).collect();
        for tr in tracks {
            self.ripple_insert(tr, t, dur, ignore);
        }
        for m in &mut self.markers {
            if m.time >= t - TIME_EPS {
                m.time += dur;
            }
        }
    }

    pub fn add_track(&mut self, kind: TrackKind) -> Id {
        let n = self.tracks.iter().filter(|t| t.kind == kind).count() + 1;
        let name = match kind {
            TrackKind::Video => format!("Video {n}"),
            TrackKind::Audio => format!("Audio {n}"),
        };
        let t = Track::new(kind, name);
        let id = t.id;
        // keep video tracks together before audio tracks
        let pos = match kind {
            TrackKind::Video => self.tracks.iter().rposition(|t| t.kind == TrackKind::Video).map(|i| i + 1).unwrap_or(0),
            TrackKind::Audio => self.tracks.len(),
        };
        self.tracks.insert(pos, t);
        id
    }

    /// A new track of `kind` right above (or below) track `near`. Video
    /// tracks draw bottom first, so "above" is later in the list; audio
    /// tracks list top first, so "above" is earlier.
    pub fn insert_track_near(&mut self, near: Id, kind: TrackKind, above: bool) -> Id {
        let Some(i) = self.tracks.iter().position(|t| t.id == near) else { return self.add_track(kind) };
        if self.tracks[i].kind != kind {
            return self.add_track(kind);
        }
        let name = self.free_track_name(kind);
        let t = Track::new(kind, name);
        let id = t.id;
        let later = match kind {
            TrackKind::Video => above,
            TrackKind::Audio => !above,
        };
        self.tracks.insert(if later { i + 1 } else { i }, t);
        id
    }

    /// "Video N" / "Audio N" with the first number no track uses.
    fn free_track_name(&self, kind: TrackKind) -> String {
        let base = match kind {
            TrackKind::Video => "Video",
            TrackKind::Audio => "Audio",
        };
        (1..).map(|n| format!("{base} {n}")).find(|n| !self.tracks.iter().any(|t| &t.name == n)).unwrap_or_default()
    }

    /// Move a track one place up (or down) among the tracks of its kind, as
    /// the timeline shows them. False when it is already at that end.
    pub fn move_track(&mut self, id: Id, up: bool) -> bool {
        let Some(i) = self.tracks.iter().position(|t| t.id == id) else { return false };
        let kind = self.tracks[i].kind;
        let later = match kind {
            TrackKind::Video => up,
            TrackKind::Audio => !up,
        };
        let j = if later { (i + 1..self.tracks.len()).find(|&j| self.tracks[j].kind == kind) } else { (0..i).rev().find(|&j| self.tracks[j].kind == kind) };
        match j {
            Some(j) => {
                self.tracks.swap(i, j);
                true
            }
            None => false,
        }
    }

    /// A copy of a track with its settings and clips, right above it.
    pub fn duplicate_track(&mut self, id: Id) -> Option<Id> {
        let i = self.tracks.iter().position(|t| t.id == id)?;
        let src = self.tracks[i].clone();
        let new = self.insert_track_near(id, src.kind, true);
        if let Some(t) = self.tracks.iter_mut().find(|t| t.id == new) {
            let keep = t.id;
            *t = Track { id: keep, name: format!("{} copy", src.name), ..src };
        }
        let copies: Vec<Clip> = self
            .clips
            .iter()
            .filter(|c| c.track == id)
            .map(|c| {
                let mut c = c.clone();
                c.id = new_id();
                c.track = new;
                // links tie a clip to its sound on another track: not copied
                c.link = None;
                c
            })
            .collect();
        self.clips.extend(copies);
        Some(new)
    }

    pub fn remove_track(&mut self, id: Id) {
        self.clips.retain(|c| c.track != id);
        self.tracks.retain(|t| t.id != id);
    }

    /// All edit points (clip starts/ends + markers) for snapping and navigation.
    pub fn edit_points(&self) -> Vec<f64> {
        let mut v: Vec<f64> = Vec::with_capacity(self.clips.len() * 2 + self.markers.len() + 1);
        v.push(0.0);
        for c in &self.clips {
            v.push(c.start);
            v.push(c.end());
        }
        for m in &self.markers {
            v.push(m.time);
        }
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v.dedup_by(|a, b| (*a - *b).abs() < TIME_EPS);
        v
    }

    /// The audio-track sibling that sits in the same position as `video_track`.
    pub fn paired_audio_track(&self, video_track: Id) -> Option<Id> {
        let vi = self.video_tracks().position(|t| t.id == video_track)?;
        let audio: Vec<&Track> = self.audio_tracks().collect();
        audio.get(vi).or(audio.first()).map(|t| t.id)
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        let s = ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())?;
        std::fs::write(path, s)?;
        Ok(())
    }

    pub fn load(path: &Path) -> anyhow::Result<Project> {
        let s = std::fs::read_to_string(path)?;
        let mut p: Project = ron::from_str(&s)?;
        let mut max = 0;
        for m in &p.media {
            max = max.max(m.id);
        }
        for t in &mut p.tracks {
            max = max.max(t.id);
            for e in &mut t.effects {
                e.normalize();
            }
            for a in &mut t.audio_fx {
                a.normalize();
            }
        }
        for c in &mut p.clips {
            max = max.max(c.id).max(c.link.unwrap_or(0));
            for e in &mut c.effects {
                e.normalize();
            }
            for a in &mut c.audio_fx {
                a.normalize();
            }
        }
        for m in &p.markers {
            max = max.max(m.id);
        }
        for s in &p.subtitles {
            max = max.max(s.id);
        }
        bump_ids(max);
        Ok(p)
    }
}

fn split_anims(left: &Clip, right: &mut Clip, local: f64) {
    let lt = &left.transform;
    let rt = &mut right.transform;
    rt.x = lt.x.split_tail(local);
    rt.y = lt.y.split_tail(local);
    rt.scale = lt.scale.split_tail(local);
    rt.scale_x = lt.scale_x.split_tail(local);
    rt.scale_y = lt.scale_y.split_tail(local);
    rt.rotation = lt.rotation.split_tail(local);
    rt.anchor_x = lt.anchor_x.split_tail(local);
    rt.anchor_y = lt.anchor_y.split_tail(local);
    rt.opacity = lt.opacity.split_tail(local);
    for (re, le) in right.effects.iter_mut().zip(left.effects.iter()) {
        for (ra, la) in re.params.iter_mut().zip(le.params.iter()) {
            *ra = la.split_tail(local);
        }
    }
    right.audio.volume = left.audio.volume.split_tail(local);
    right.audio.pan = left.audio.pan.split_tail(local);
    // masks and effect masks keep their motion too
    for m in &mut right.masks {
        for a in m.anims_mut() {
            *a = a.split_tail(local);
        }
    }
    for e in &mut right.effects {
        if let Some(m) = &mut e.mask {
            for a in [&mut m.x, &mut m.y, &mut m.w, &mut m.h] {
                *a = a.split_tail(local);
            }
        }
    }
}

fn split_anims_head(c: &mut Clip, local: f64) {
    for (_, a) in c.transform.anims_mut() {
        *a = a.split_head(local);
    }
    for e in &mut c.effects {
        for a in &mut e.params {
            *a = a.split_head(local);
        }
    }
    c.audio.volume = c.audio.volume.split_head(local);
    c.audio.pan = c.audio.pan.split_head(local);
    for m in &mut c.masks {
        for a in m.anims_mut() {
            *a = a.split_head(local);
        }
    }
    for e in &mut c.effects {
        if let Some(m) = &mut e.mask {
            for a in [&mut m.x, &mut m.y, &mut m.w, &mut m.h] {
                *a = a.split_head(local);
            }
        }
    }
}

pub fn db_to_gain(db: f32) -> f32 {
    if db <= -60.0 { 0.0 } else { 10f32.powf(db / 20.0) }
}

#[cfg(test)]
mod tests {

    #[test]
    fn track_insert_move_duplicate() {
        let mut p = Project::default();
        let vids = |p: &Project| p.video_tracks().map(|t| t.name.clone()).collect::<Vec<_>>();
        let auds = |p: &Project| p.audio_tracks().map(|t| t.name.clone()).collect::<Vec<_>>();
        let v1 = p.video_tracks().next().unwrap().id;
        let before = vids(&p);
        // above Video 1 = right after it (video tracks draw bottom first)
        let n = p.insert_track_near(v1, TrackKind::Video, true);
        let after = vids(&p);
        assert_eq!(after.len(), before.len() + 1);
        assert_eq!(after[1], p.track(n).unwrap().name);
        assert!(!before.contains(&after[1]), "a new name: {after:?}");
        let below = p.insert_track_near(v1, TrackKind::Video, false);
        assert_eq!(p.video_tracks().next().unwrap().id, below);
        // audio: above = earlier in the list
        let a1 = p.audio_tracks().next().unwrap().id;
        let na = p.insert_track_near(a1, TrackKind::Audio, true);
        assert_eq!(p.audio_tracks().next().unwrap().id, na);
        assert!(p.tracks.iter().position(|t| t.kind == TrackKind::Audio).unwrap() > p.tracks.iter().rposition(|t| t.kind == TrackKind::Video).unwrap(), "videos stay before audio");
        // moves stay among tracks of the same kind
        let top_video = p.video_tracks().last().unwrap().id;
        assert!(!p.move_track(top_video, true));
        assert!(p.move_track(top_video, false));
        assert_ne!(p.video_tracks().last().unwrap().id, top_video);
        assert!(!p.move_track(na, true));
        let _ = auds(&p);
        // duplicate copies settings and clips, without links
        p.track_mut(v1).unwrap().opacity = 40.0;
        let mut c = Clip::new(v1, "c", ClipSource::Color([1.0; 4]), 1.0, 2.0);
        c.link = Some(new_id());
        p.clips.push(c);
        let d = p.duplicate_track(v1).unwrap();
        let dt = p.track(d).unwrap();
        assert_eq!(dt.opacity, 40.0);
        assert!(dt.name.ends_with("copy"));
        let copies: Vec<&Clip> = p.clips.iter().filter(|c| c.track == d).collect();
        assert_eq!(copies.len(), 1);
        assert!(copies[0].link.is_none() && copies[0].start == 1.0);
        let pos = |id| p.video_tracks().position(|t| t.id == id).unwrap();
        assert_eq!(pos(d), pos(v1) + 1, "the copy sits right above");
    }

    use super::*;

    fn project_with_clip() -> (Project, Id) {
        let mut p = Project::default();
        let t = p.tracks[0].id;
        let mut c = Clip::new(t, "c", ClipSource::Color([1.0; 4]), 1.0, 4.0);
        c.source_in = 2.0;
        let id = c.id;
        p.clips.push(c);
        (p, id)
    }

    #[test]
    fn split_keeps_source_continuity() {
        let (mut p, id) = project_with_clip();
        let r = p.split_clip_single(id, 3.0).unwrap();
        let l = p.clip(id).unwrap();
        let rc = p.clip(r).unwrap();
        assert!((l.duration - 2.0).abs() < 1e-9);
        assert!((rc.start - 3.0).abs() < 1e-9);
        assert!((rc.source_in - 4.0).abs() < 1e-9);
        assert!((l.source_time(2.999) - rc.source_time(3.0)).abs() < 0.01);
    }

    #[test]
    fn ripple_delete_closes_gap() {
        let (mut p, id) = project_with_clip();
        let t = p.tracks[0].id;
        let c2 = Clip::new(t, "c2", ClipSource::Color([1.0; 4]), 5.0, 2.0);
        let id2 = c2.id;
        p.clips.push(c2);
        p.ripple_delete(&[id]);
        assert!((p.clip(id2).unwrap().start - 1.0).abs() < 1e-9);
    }

    #[test]
    fn clear_range_punches_hole() {
        let (mut p, id) = project_with_clip();
        let t = p.tracks[0].id;
        p.clear_range(t, 2.0, 3.0, &[]);
        let clips = p.track_clips(t);
        assert_eq!(clips.len(), 2);
        assert!((p.clip(id).unwrap().end() - 2.0).abs() < 1e-9);
        assert!((clips[1].start - 3.0).abs() < 1e-9);
    }

    #[test]
    fn ripple_insert_splits_and_shifts() {
        let (mut p, id) = project_with_clip();
        let t = p.tracks[0].id;
        p.ripple_insert(t, 2.0, 3.0, &[]);
        let clips = p.track_clips(t);
        assert_eq!(clips.len(), 2);
        assert!((p.clip(id).unwrap().end() - 2.0).abs() < 1e-9);
        assert!((clips[1].start - 5.0).abs() < 1e-9);
        assert!(p.is_free(t, 2.0, 5.0, &[]));
    }

    #[test]
    fn roundtrip_ron() {
        let (p, _) = project_with_clip();
        let s = ron::ser::to_string(&p).unwrap();
        let q: Project = ron::from_str(&s).unwrap();
        assert_eq!(p, q);
    }
}
