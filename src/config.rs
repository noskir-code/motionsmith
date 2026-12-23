//! Persistent application settings (not per-project): recent projects,
//! interface layout, editing preferences and keyboard shortcuts.
//! Stored as RON in the user's config directory.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RecentProject {
    pub path: PathBuf,
    pub name: String,
    /// Unix seconds of the last open/save.
    pub opened: u64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub duration: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Side {
    #[default]
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeKind {
    #[default]
    Dark,
    Midnight,
    Graphite,
    Oled,
}

impl ThemeKind {
    pub const ALL: [ThemeKind; 4] = [ThemeKind::Dark, ThemeKind::Midnight, ThemeKind::Graphite, ThemeKind::Oled];
    pub fn label(self) -> &'static str {
        match self {
            ThemeKind::Dark => "Dark (default)",
            ThemeKind::Midnight => "Midnight Blue",
            ThemeKind::Graphite => "Graphite (lighter)",
            ThemeKind::Oled => "OLED Black",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiPrefs {
    pub theme: ThemeKind,
    pub accent: [u8; 3],
    pub scale: f32,
    pub library_side: Side,
    pub inspector_side: Side,
    pub show_library: bool,
    pub show_inspector: bool,
    pub show_status_bar: bool,
    /// Frame-rate meter over the preview while playing.
    pub show_fps: bool,
    pub show_toolbar_labels: bool,
    pub timeline_height: f32,
    pub library_width: f32,
    pub inspector_width: f32,
    /// Library tile width in points.
    pub tile_size: f32,
    pub default_track_height: f32,
    pub show_launcher: bool,
    /// Bumped to force egui to forget stored panel sizes after a layout preset.
    pub layout_gen: u32,
    /// Install a .desktop entry + icon so the logo shows in the taskbar (Linux).
    pub desktop_integration: bool,
    /// Layout schema version (for migrating old defaults).
    pub layout_version: u32,
    /// Panels shown as separate windows.
    pub undock_library: bool,
    pub undock_inspector: bool,
    pub undock_preview: bool,
    pub undock_timeline: bool,
    pub undock_mixer: bool,
    #[serde(default)]
    pub undock_scopes: bool,
    #[serde(default)]
    pub undock_subtitles: bool,
}

pub const LAYOUT_VERSION: u32 = 2;
pub const BIG_TIMELINE: f32 = 480.0;

impl Default for UiPrefs {
    fn default() -> Self {
        Self {
            theme: ThemeKind::Dark,
            accent: [56, 140, 255],
            scale: 1.0,
            library_side: Side::Left,
            inspector_side: Side::Right,
            show_library: true,
            show_inspector: true,
            show_status_bar: true,
            show_fps: true,
            show_toolbar_labels: false,
            timeline_height: BIG_TIMELINE,
            library_width: 500.0,
            inspector_width: 330.0,
            tile_size: 124.0,
            default_track_height: 62.0,
            show_launcher: true,
            layout_gen: 0,
            desktop_integration: true,
            layout_version: LAYOUT_VERSION,
            undock_library: false,
            undock_inspector: false,
            undock_preview: false,
            undock_timeline: false,
            undock_mixer: false,
            undock_scopes: false,
            undock_subtitles: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum DropBehavior {
    /// Show the PowerDirector-style menu when dropping onto existing clips.
    #[default]
    Ask,
    Overwrite,
    Insert,
    InsertAll,
}

impl DropBehavior {
    pub const ALL: [DropBehavior; 4] = [DropBehavior::Ask, DropBehavior::Overwrite, DropBehavior::Insert, DropBehavior::InsertAll];
    pub fn label(self) -> &'static str {
        match self {
            DropBehavior::Ask => "Ask every time (menu)",
            DropBehavior::Overwrite => "Overwrite",
            DropBehavior::Insert => "Insert (move clips on this track)",
            DropBehavior::InsertAll => "Insert and move all clips",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditPrefs {
    pub image_duration: f64,
    pub title_duration: f64,
    pub transition_duration: f64,
    pub drop_behavior: DropBehavior,
    /// Keep the clip under the playhead (on the selected tracks) selected.
    pub auto_select_at_playhead: bool,
    pub snapping: bool,
    pub follow_playhead: bool,
    pub undo_levels: usize,
    /// Create a new track when dropping below the last track.
    pub auto_add_tracks: bool,
}

impl Default for EditPrefs {
    fn default() -> Self {
        Self {
            image_duration: 5.0,
            title_duration: 5.0,
            transition_duration: 1.0,
            drop_behavior: DropBehavior::Ask,
            auto_select_at_playhead: false,
            snapping: true,
            follow_playhead: true,
            undo_levels: 200,
            auto_add_tracks: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioPrefs {
    /// Monitor volume in dB (playback only, not exported).
    pub monitor_db: f32,
    pub default_sample_rate: u32,
    pub show_waveforms: bool,
    pub meters_in_headers: bool,
    /// Hear the audio while dragging the playhead.
    pub scrub_audio: bool,
    /// Length of each scrub grain in milliseconds.
    pub scrub_grain_ms: f32,
}

impl Default for AudioPrefs {
    fn default() -> Self {
        Self { monitor_db: 0.0, default_sample_rate: 48000, show_waveforms: true, meters_in_headers: true, scrub_audio: true, scrub_grain_ms: 90.0 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AppConfig {
    pub recent: Vec<RecentProject>,
    /// User-made transitions from the Transition Creator.
    pub custom_transitions: Vec<(String, crate::transitions::CustomTransition)>,
    /// User particle presets from the Particle designer.
    pub particle_presets: Vec<(String, crate::particles::ParticleSystem)>,
    /// User motion-graphic templates from the Motion Designer.
    pub motion_templates: Vec<(String, crate::motion::MotionGraphic)>,
    /// User effect chains from the Effects Creator.
    pub effect_presets: Vec<(String, Vec<crate::effects::Effect>)>,
    pub ui: UiPrefs,
    pub edit: EditPrefs,
    pub audio: AudioPrefs,
    /// Action id → key bindings ("Ctrl+Shift+Z"). Missing actions use defaults.
    pub keymap: BTreeMap<String, Vec<String>>,
    /// Extra OpenFX plugin folders (besides the standard ones).
    pub ofx_dirs: Vec<PathBuf>,
    /// Don't scan for OpenFX plugins at start-up.
    pub ofx_no_autoscan: bool,
    /// Online stock libraries.
    pub stock: StockPrefs,
    /// Proxy media for smooth editing.
    pub proxy: crate::proxy::ProxyPrefs,
    /// Discord Rich Presence.
    pub discord: crate::discord::DiscordPrefs,
    /// Hardware acceleration (GPU decoding and encoding).
    pub hw: crate::hwaccel::HwPrefs,
    /// Timeline cache (render preview) settings.
    pub tcache: crate::timeline_cache::CachePrefs,
}

/// Online stock media settings. The API keys are the user's own (free) keys.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct StockPrefs {
    pub pexels_key: String,
    pub pixabay_key: String,
    /// Where downloads go (default: "Stock media" next to the project).
    pub folder: Option<PathBuf>,
}

pub fn config_dir() -> PathBuf {
    if let Some(x) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(x).join("motionsmith");
    }
    if cfg!(windows) {
        if let Some(a) = std::env::var_os("APPDATA") {
            return PathBuf::from(a).join("Motionsmith");
        }
    }
    if let Some(h) = std::env::var_os("HOME") {
        if cfg!(target_os = "macos") {
            return PathBuf::from(h).join("Library/Application Support/Motionsmith");
        }
        return PathBuf::from(h).join(".config/motionsmith");
    }
    PathBuf::from(".motionsmith")
}

impl AppConfig {
    fn path() -> PathBuf {
        config_dir().join("config.ron")
    }

    pub fn load() -> AppConfig {
        let mut c: AppConfig = std::fs::read_to_string(Self::path()).ok().and_then(|s| ron::from_str(&s).ok()).unwrap_or_default();
        if c.ui.layout_version < LAYOUT_VERSION {
            // v2: the big timeline is the default layout
            c.ui.timeline_height = c.ui.timeline_height.max(BIG_TIMELINE);
            c.ui.layout_gen += 1;
            c.ui.layout_version = LAYOUT_VERSION;
        }
        c
    }

    pub fn save(&self) {
        let dir = config_dir();
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(s) = ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default()) {
            let tmp = dir.join("config.ron.tmp");
            if std::fs::write(&tmp, s).is_ok() {
                let _ = std::fs::rename(&tmp, Self::path());
            }
        }
    }

    pub fn thumb_path(project: &Path) -> PathBuf {
        use std::hash::{Hash, Hasher};
        let mut h = std::hash::DefaultHasher::new();
        project.hash(&mut h);
        config_dir().join("thumbs").join(format!("{:016x}.png", h.finish()))
    }

    pub fn push_recent(&mut self, entry: RecentProject) {
        self.recent.retain(|r| r.path != entry.path);
        self.recent.insert(0, entry);
        self.recent.truncate(24);
    }
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// "3 minutes ago" style label.
pub fn ago(secs: u64) -> String {
    let d = now_secs().saturating_sub(secs);
    match d {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", d / 60),
        3600..=86_399 => format!("{} h ago", d / 3600),
        86_400..=172_799 => "yesterday".into(),
        _ => format!("{} days ago", d / 86_400),
    }
}
