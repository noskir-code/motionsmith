//! Rebindable keyboard shortcuts.

use eframe::egui::{self, Key};
use std::collections::{BTreeMap, HashMap};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub enum Action {
    // playback
    PlayPause,
    Stop,
    PlayFaster,
    BackOneSecondStop,
    ToggleLoop,
    // navigation
    PrevFrame,
    NextFrame,
    BackSecond,
    ForwardSecond,
    PrevEdit,
    NextEdit,
    GoStart,
    GoEnd,
    // editing
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    Duplicate,
    Delete,
    RippleDelete,
    Split,
    SelectAll,
    Deselect,
    SelectAtPlayhead,
    DeleteAtPlayhead,
    TrackUp,
    TrackDown,
    SelectNextClip,
    SelectPrevClip,
    ExtendNextClip,
    ExtendPrevClip,
    SelectClipAbove,
    SelectClipBelow,
    SelectForward,
    SelectBackward,
    SelectTrackClips,
    InvertSelection,
    AddTitle,
    SpeedDialog,
    ToggleClipEnabled,
    // timeline
    AddMarker,
    SetIn,
    SetOut,
    ClearInOut,
    ToggleSnap,
    ToggleRipple,
    ZoomIn,
    ZoomOut,
    ZoomFit,
    AddVideoTrack,
    AddAudioTrack,
    RecordAudio,
    CacheTimeline,
    // file
    NewProject,
    OpenProject,
    Save,
    SaveAs,
    Import,
    Produce,
    Snapshot,
    Preferences,
    ProjectSettings,
    Launcher,
    // view
    ToggleLibrary,
    ToggleInspector,
    ToggleSafeAreas,
    ToggleFpsMeter,
    Fullscreen,
    CommandPalette,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Category {
    Playback,
    Navigation,
    Editing,
    Timeline,
    File,
    View,
}

impl Category {
    pub const ALL: [Category; 6] = [Category::Playback, Category::Navigation, Category::Editing, Category::Timeline, Category::File, Category::View];
    pub fn label(self) -> &'static str {
        match self {
            Category::Playback => "Playback",
            Category::Navigation => "Navigation",
            Category::Editing => "Editing",
            Category::Timeline => "Timeline",
            Category::File => "File",
            Category::View => "View",
        }
    }
}

impl Action {
    pub const ALL: [Action; 70] = {
        use Action::*;
        [
            PlayPause, Stop, PlayFaster, BackOneSecondStop, ToggleLoop, PrevFrame, NextFrame, BackSecond, ForwardSecond, PrevEdit, NextEdit,
            GoStart, GoEnd, Undo, Redo, Cut, Copy, Paste, Duplicate, Delete, RippleDelete, Split, SelectAll, Deselect, SelectAtPlayhead,
            DeleteAtPlayhead, TrackUp, TrackDown, SelectNextClip, SelectPrevClip, ExtendNextClip, ExtendPrevClip, SelectClipAbove, SelectClipBelow, SelectForward, SelectBackward, SelectTrackClips, InvertSelection,
            AddTitle, SpeedDialog, ToggleClipEnabled, AddMarker, SetIn, SetOut, ClearInOut,
            ToggleSnap, ToggleRipple, ZoomIn, ZoomOut, ZoomFit, AddVideoTrack, AddAudioTrack, RecordAudio, CacheTimeline, NewProject, OpenProject, Save, SaveAs,
            Import, Produce, Snapshot, Preferences, ProjectSettings, Launcher, ToggleLibrary, ToggleInspector, ToggleSafeAreas,
            ToggleFpsMeter, Fullscreen, CommandPalette,
        ]
    };

    pub fn id(self) -> String {
        format!("{self:?}")
    }

    pub fn label(self) -> &'static str {
        use Action::*;
        match self {
            PlayPause => "Play / pause",
            Stop => "Stop",
            PlayFaster => "Play (press again for 2×, 4×)",
            BackOneSecondStop => "Stop and jump back 1 second",
            ToggleLoop => "Toggle loop playback",
            PrevFrame => "Previous frame",
            NextFrame => "Next frame",
            BackSecond => "Back 1 second",
            ForwardSecond => "Forward 1 second",
            PrevEdit => "Previous edit point",
            NextEdit => "Next edit point",
            GoStart => "Go to start",
            GoEnd => "Go to end",
            Undo => "Undo",
            Redo => "Redo",
            Cut => "Cut",
            Copy => "Copy",
            Paste => "Paste at playhead",
            Duplicate => "Duplicate",
            Delete => "Delete",
            RippleDelete => "Ripple delete",
            Split => "Split at playhead",
            SelectAll => "Select all",
            Deselect => "Deselect",
            SelectAtPlayhead => "Select clip(s) at playhead",
            DeleteAtPlayhead => "Delete clip at playhead (selected track)",
            TrackUp => "Select track above",
            TrackDown => "Select track below",
            SelectNextClip => "Select next clip on the track",
            SelectPrevClip => "Select previous clip on the track",
            ExtendNextClip => "Extend selection to the next clip",
            ExtendPrevClip => "Extend selection to the previous clip",
            SelectClipAbove => "Select clip on the track above",
            SelectClipBelow => "Select clip on the track below",
            SelectForward => "Select all from playhead forward",
            SelectBackward => "Select all from playhead backward",
            SelectTrackClips => "Select all clips on the track",
            InvertSelection => "Invert selection",
            AddTitle => "Add title at playhead",
            SpeedDialog => "Speed / duration…",
            ToggleClipEnabled => "Enable / disable clip",
            AddMarker => "Add marker",
            SetIn => "Set In point",
            SetOut => "Set Out point",
            ClearInOut => "Clear In / Out",
            ToggleSnap => "Toggle snapping",
            ToggleRipple => "Toggle ripple editing",
            ZoomIn => "Zoom timeline in",
            ZoomOut => "Zoom timeline out",
            ZoomFit => "Zoom timeline to fit",
            AddVideoTrack => "Add video track",
            AddAudioTrack => "Add audio track",
            RecordAudio => "Record audio (microphone) / stop",
            CacheTimeline => "Render the timeline cache (In/Out or all)",
            NewProject => "New project",
            OpenProject => "Open project…",
            Save => "Save project",
            SaveAs => "Save project as…",
            Import => "Import media…",
            Produce => "Produce (export)",
            Snapshot => "Save frame snapshot…",
            Preferences => "Preferences…",
            ProjectSettings => "Project settings…",
            Launcher => "Back to launcher",
            ToggleLibrary => "Show / hide library",
            ToggleInspector => "Show / hide properties",
            ToggleSafeAreas => "Show / hide safe-area guides",
            ToggleFpsMeter => "Show / hide the playback FPS meter",
            Fullscreen => "Toggle fullscreen",
            CommandPalette => "Find a command or tool…",
        }
    }

    pub fn category(self) -> Category {
        use Action::*;
        match self {
            PlayPause | Stop | PlayFaster | BackOneSecondStop | ToggleLoop => Category::Playback,
            PrevFrame | NextFrame | BackSecond | ForwardSecond | PrevEdit | NextEdit | GoStart | GoEnd => Category::Navigation,
            Undo | Redo | Cut | Copy | Paste | Duplicate | Delete | RippleDelete | Split | SelectAll | Deselect | SelectAtPlayhead
            | DeleteAtPlayhead | TrackUp | TrackDown | SelectNextClip | SelectPrevClip | ExtendNextClip | ExtendPrevClip
            | SelectClipAbove | SelectClipBelow | SelectForward | SelectBackward | SelectTrackClips | InvertSelection | AddTitle
            | SpeedDialog | ToggleClipEnabled => Category::Editing,
            AddMarker | SetIn | SetOut | ClearInOut | ToggleSnap | ToggleRipple | ZoomIn | ZoomOut | ZoomFit | AddVideoTrack
            | AddAudioTrack | RecordAudio | CacheTimeline => Category::Timeline,
            NewProject | OpenProject | Save | SaveAs | Import | Produce | Snapshot | Preferences | ProjectSettings | Launcher => {
                Category::File
            }
            ToggleLibrary | ToggleInspector | ToggleSafeAreas | ToggleFpsMeter | Fullscreen | CommandPalette => Category::View,
        }
    }

    /// Works even while a text field has keyboard focus.
    pub fn global(self) -> bool {
        use Action::*;
        matches!(self, Save | SaveAs | OpenProject | Import | Produce | Preferences | NewProject | Fullscreen | CommandPalette)
    }

    /// Keys added to the defaults after settings saved every action's keys:
    /// those settings hold the default without them.
    const ADDED: &'static [(Action, &'static str)] = &[(Action::Delete, "X"), (Action::RippleDelete, "Shift+X")];

    /// The default bindings as saved before the `ADDED` keys existed.
    fn defaults_before_additions(self) -> Vec<Binding> {
        self.defaults()
            .iter()
            .filter(|k| !Self::ADDED.iter().any(|(a, added)| *a == self && added == *k))
            .filter_map(|s| Binding::parse(s))
            .collect()
    }

    pub fn defaults(self) -> &'static [&'static str] {
        use Action::*;
        match self {
            PlayPause => &["Space"],
            Stop => &["K"],
            PlayFaster => &["L"],
            BackOneSecondStop => &["J"],
            ToggleLoop => &["Ctrl+L"],
            PrevFrame => &["ArrowLeft"],
            NextFrame => &["ArrowRight"],
            BackSecond => &["Shift+ArrowLeft"],
            ForwardSecond => &["Shift+ArrowRight"],
            PrevEdit => &["ArrowUp"],
            NextEdit => &["ArrowDown"],
            GoStart => &["Home"],
            GoEnd => &["End"],
            Undo => &["Ctrl+Z"],
            Redo => &["Ctrl+Shift+Z", "Ctrl+Y"],
            Cut => &["Ctrl+X"],
            Copy => &["Ctrl+C"],
            Paste => &["Ctrl+V"],
            Duplicate => &["Ctrl+D"],
            Delete => &["Delete", "Backspace", "X"],
            RippleDelete => &["Shift+Delete", "Shift+Backspace", "Shift+X"],
            Split => &["S", "Ctrl+K"],
            SelectAll => &["Ctrl+A"],
            Deselect => &["Escape"],
            SelectAtPlayhead => &["D"],
            DeleteAtPlayhead => &["Ctrl+Delete"],
            TrackUp => &["Shift+ArrowUp"],
            TrackDown => &["Shift+ArrowDown"],
            SelectNextClip => &["Alt+ArrowRight"],
            SelectPrevClip => &["Alt+ArrowLeft"],
            ExtendNextClip => &["Alt+Shift+ArrowRight"],
            ExtendPrevClip => &["Alt+Shift+ArrowLeft"],
            SelectClipAbove => &["Alt+ArrowUp"],
            SelectClipBelow => &["Alt+ArrowDown"],
            SelectForward => &["Ctrl+Shift+ArrowRight"],
            SelectBackward => &["Ctrl+Shift+ArrowLeft"],
            SelectTrackClips => &["Ctrl+Shift+A"],
            InvertSelection => &["Ctrl+Shift+I"],
            AddTitle => &["T"],
            SpeedDialog => &["Ctrl+R"],
            ToggleClipEnabled => &["Shift+E"],
            AddMarker => &["M"],
            SetIn => &["I"],
            SetOut => &["O"],
            ClearInOut => &["Alt+X"],
            ToggleSnap => &["N"],
            ToggleRipple => &["Shift+R"],
            ZoomIn => &["Equals", "Plus"],
            ZoomOut => &["Minus"],
            ZoomFit => &["Backslash"],
            AddVideoTrack => &[],
            AddAudioTrack => &[],
            RecordAudio => &["Alt+R"],
            CacheTimeline => &["Ctrl+Enter"],
            NewProject => &["Ctrl+N"],
            OpenProject => &["Ctrl+O"],
            Save => &["Ctrl+S"],
            SaveAs => &["Ctrl+Shift+S"],
            Import => &["Ctrl+I"],
            Produce => &["Ctrl+E"],
            Snapshot => &["Ctrl+Shift+P"],
            Preferences => &["Ctrl+Comma"],
            ProjectSettings => &["Ctrl+Shift+Comma"],
            Launcher => &[],
            ToggleLibrary => &["F2"],
            ToggleInspector => &["F3"],
            ToggleSafeAreas => &[],
            ToggleFpsMeter => &["Ctrl+Shift+F"],
            Fullscreen => &["F11"],
            CommandPalette => &["F1", "Ctrl+P"],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Binding {
    pub key: Key,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Binding {
    pub fn parse(s: &str) -> Option<Binding> {
        let mut b = Binding { key: Key::Space, ctrl: false, shift: false, alt: false };
        let parts: Vec<&str> = s.split('+').map(|p| p.trim()).filter(|p| !p.is_empty()).collect();
        let (last, mods) = parts.split_last()?;
        for m in mods {
            match m.to_ascii_lowercase().as_str() {
                "ctrl" | "cmd" | "command" | "control" => b.ctrl = true,
                "shift" => b.shift = true,
                "alt" | "option" => b.alt = true,
                _ => return None,
            }
        }
        b.key = Key::from_name(last)?;
        Some(b)
    }

    /// Stable text form used in the config file.
    pub fn to_config(self) -> String {
        let mut s = String::new();
        if self.ctrl {
            s.push_str("Ctrl+");
        }
        if self.alt {
            s.push_str("Alt+");
        }
        if self.shift {
            s.push_str("Shift+");
        }
        s.push_str(self.key.name());
        s
    }

    /// Human-friendly label.
    pub fn label(self) -> String {
        let mut s = String::new();
        if self.ctrl {
            s.push_str(if cfg!(target_os = "macos") { "⌘" } else { "Ctrl+" });
        }
        if self.alt {
            s.push_str("Alt+");
        }
        if self.shift {
            s.push_str("Shift+");
        }
        let k = match self.key {
            Key::ArrowLeft => "⬅",
            Key::ArrowRight => "➡",
            Key::ArrowUp => "⬆",
            Key::ArrowDown => "⬇",
            Key::Space => "Space",
            Key::Equals => "=",
            Key::Plus => "+",
            Key::Minus => "-",
            Key::Backslash => "\\",
            Key::Comma => ",",
            Key::Escape => "Esc",
            Key::Delete => "Del",
            k => k.name(),
        };
        s.push_str(k);
        s
    }

    fn mod_count(self) -> u8 {
        self.ctrl as u8 + self.shift as u8 + self.alt as u8
    }

    pub fn from_event(key: Key, m: egui::Modifiers) -> Binding {
        Binding { key, ctrl: m.command || m.ctrl, shift: m.shift, alt: m.alt }
    }
}

#[derive(Clone, Debug)]
pub struct Keymap {
    pub map: HashMap<Action, Vec<Binding>>,
}

impl Default for Keymap {
    fn default() -> Self {
        Self::defaults()
    }
}

impl Keymap {
    pub fn defaults() -> Self {
        let map = Action::ALL
            .iter()
            .map(|a| (*a, a.defaults().iter().filter_map(|s| Binding::parse(s)).collect()))
            .collect();
        Self { map }
    }

    pub fn from_config(cfg: &BTreeMap<String, Vec<String>>) -> Self {
        let mut km = Self::defaults();
        for a in Action::ALL {
            if let Some(list) = cfg.get(&a.id()) {
                let saved: Vec<Binding> = list.iter().filter_map(|s| Binding::parse(s)).collect();
                // settings from before keys were added to a default saved the
                // old default: that isn't a choice, so the new keys apply
                if saved == a.defaults_before_additions() {
                    continue;
                }
                km.map.insert(a, saved);
            }
        }
        km
    }

    /// Only the actions whose keys differ from the defaults, so later changes
    /// to the defaults reach everyone who didn't change them.
    pub fn to_config(&self) -> BTreeMap<String, Vec<String>> {
        let defaults = Self::defaults();
        Action::ALL
            .iter()
            .filter(|a| self.get(**a) != defaults.get(**a))
            .map(|a| (a.id(), self.get(*a).iter().map(|b| b.to_config()).collect()))
            .collect()
    }

    pub fn get(&self, a: Action) -> &[Binding] {
        self.map.get(&a).map(|v| v.as_slice()).unwrap_or(&[])
    }

    /// Text such as "Ctrl+Z" for menus (first binding).
    pub fn hint(&self, a: Action) -> String {
        self.get(a).first().map(|b| b.label()).unwrap_or_default()
    }

    pub fn owner_of(&self, b: Binding) -> Option<Action> {
        Action::ALL.iter().copied().find(|a| self.get(*a).contains(&b))
    }

    /// Assign `b` to `a`, removing it from any other action. Returns the
    /// action that previously owned the binding.
    pub fn assign(&mut self, a: Action, slot: Option<usize>, b: Binding) -> Option<Action> {
        let prev = self.owner_of(b).filter(|o| *o != a);
        if let Some(o) = prev {
            if let Some(v) = self.map.get_mut(&o) {
                v.retain(|x| *x != b);
            }
        }
        let v = self.map.entry(a).or_default();
        v.retain(|x| *x != b);
        match slot {
            Some(i) if i < v.len() => v[i] = b,
            _ => v.push(b),
        }
        prev
    }

    pub fn remove(&mut self, a: Action, i: usize) {
        if let Some(v) = self.map.get_mut(&a) {
            if i < v.len() {
                v.remove(i);
            }
        }
    }

    /// Return the actions triggered this frame and consume their key events so
    /// focused widgets don't react to them too.
    pub fn poll(&self, ctx: &egui::Context, typing: bool) -> Vec<Action> {
        // most specific bindings first
        let mut all: Vec<(Binding, Action)> =
            self.map.iter().flat_map(|(a, bs)| bs.iter().map(move |b| (*b, *a))).collect();
        all.sort_by_key(|(b, _)| std::cmp::Reverse(b.mod_count()));
        let events = ctx.input(|i| i.events.clone());
        let mut fired = Vec::new();
        let mut consumed = Vec::new();
        for (idx, ev) in events.iter().enumerate() {
            let combo = match ev {
                egui::Event::Key { key, pressed: true, modifiers, .. } => Binding::from_event(*key, *modifiers),
                egui::Event::Copy => Binding { key: Key::C, ctrl: true, shift: false, alt: false },
                egui::Event::Cut => Binding { key: Key::X, ctrl: true, shift: false, alt: false },
                egui::Event::Paste(_) => Binding { key: Key::V, ctrl: true, shift: false, alt: false },
                _ => continue,
            };
            if let Some((_, a)) = all.iter().find(|(b, _)| *b == combo) {
                if typing && !a.global() {
                    continue;
                }
                fired.push(*a);
                if matches!(ev, egui::Event::Key { .. }) {
                    consumed.push(idx);
                }
            }
        }
        if !consumed.is_empty() {
            ctx.input_mut(|i| {
                let mut k = 0;
                i.events.retain(|_| {
                    let keep = !consumed.contains(&k);
                    k += 1;
                    keep
                });
            });
        }
        fired
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bindings_roundtrip() {
        for a in Action::ALL {
            for s in a.defaults() {
                let b = Binding::parse(s).unwrap_or_else(|| panic!("{s}"));
                assert_eq!(Binding::parse(&b.to_config()), Some(b));
            }
        }
    }

    #[test]
    fn old_saved_defaults_get_the_new_keys() {
        // settings saved by an older version: every action, Delete without X
        let mut cfg = Keymap::defaults().to_config();
        assert!(cfg.is_empty(), "untouched keys aren't saved");
        cfg.insert(Action::Delete.id(), vec!["Delete".into(), "Backspace".into()]);
        cfg.insert(Action::RippleDelete.id(), vec!["Shift+Delete".into(), "Shift+Backspace".into()]);
        let km = Keymap::from_config(&cfg);
        assert!(km.get(Action::Delete).contains(&Binding::parse("X").unwrap()));
        assert!(km.get(Action::RippleDelete).contains(&Binding::parse("Shift+X").unwrap()));
        // a real choice is kept
        cfg.insert(Action::Delete.id(), vec!["Delete".into()]);
        assert_eq!(Keymap::from_config(&cfg).get(Action::Delete), &[Binding::parse("Delete").unwrap()]);
    }

    #[test]
    fn defaults_have_no_conflicts() {
        let km = Keymap::defaults();
        let mut seen = std::collections::HashSet::new();
        for a in Action::ALL {
            for b in km.get(a) {
                assert!(seen.insert(*b), "{:?} bound twice", b);
            }
        }
    }

    #[test]
    fn assign_steals_binding() {
        let mut km = Keymap::defaults();
        let b = Binding::parse("S").unwrap();
        let prev = km.assign(Action::AddMarker, None, b);
        assert_eq!(prev, Some(Action::Split));
        assert!(!km.get(Action::Split).contains(&b));
        assert!(km.get(Action::AddMarker).contains(&b));
    }
}
