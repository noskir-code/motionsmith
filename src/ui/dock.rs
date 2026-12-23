//! Dockable workspace (egui_dock): every panel is a tab that can be dragged
//! next to, above, below or into any other panel, floated as a window, or
//! popped out into its own OS window. The layout is saved between sessions.

use super::{App, theme};
use egui_dock::{DockArea, DockState, NodeIndex, Style, SurfaceIndex, TabViewer};
use eframe::egui::{self, RichText, WidgetText};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Pane {
    Library,
    Monitor,
    Properties,
    Timeline,
    Mixer,
    Scopes,
    Subtitles,
}

impl Pane {
    pub const ALL: [Pane; 7] = [Pane::Library, Pane::Monitor, Pane::Properties, Pane::Timeline, Pane::Mixer, Pane::Scopes, Pane::Subtitles];

    pub fn title(self) -> &'static str {
        match self {
            Pane::Library => "🎞  Library",
            Pane::Monitor => "▶  Monitor",
            Pane::Properties => "⚙  Properties",
            Pane::Timeline => "☰  Timeline",
            Pane::Mixer => "🔉  Audio Mixer",
            Pane::Scopes => "📊  Scopes",
            Pane::Subtitles => "💬  Subtitles",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Pane::Library => "Library",
            Pane::Monitor => "Monitor",
            Pane::Properties => "Properties",
            Pane::Timeline => "Timeline",
            Pane::Mixer => "Audio Mixer",
            Pane::Scopes => "Scopes",
            Pane::Subtitles => "Subtitles",
        }
    }

    /// The "pop out to an OS window" flag for this pane.
    pub fn popped(self, u: &mut crate::config::UiPrefs) -> &mut bool {
        match self {
            Pane::Library => &mut u.undock_library,
            Pane::Monitor => &mut u.undock_preview,
            Pane::Properties => &mut u.undock_inspector,
            Pane::Timeline => &mut u.undock_timeline,
            Pane::Mixer => &mut u.undock_mixer,
            Pane::Scopes => &mut u.undock_scopes,
            Pane::Subtitles => &mut u.undock_subtitles,
        }
    }
}

pub const LAYOUTS: [&str; 11] = [
    "Default (big timeline)",
    "Large monitor",
    "Huge timeline",
    "Mirrored (library right)",
    "Compact (laptop)",
    "Tabbed panels",
    "Premiere Pro style (Editing)",
    "After Effects style (Composition)",
    "Pinnacle Studio style (Classic)",
    "Color grading (with scopes)",
    "Audio mixing",
];

/// Named workspaces (top-bar switcher): layout, library room, Properties tab.
pub struct Workspace {
    pub name: &'static str,
    pub layout: usize,
    pub room: Option<super::Room>,
    pub hint: &'static str,
}

pub const WORKSPACES: [Workspace; 8] = [
    Workspace { name: "Editing", layout: 0, room: Some(super::Room::Media), hint: "Default Motionsmith workspace" },
    Workspace { name: "Premiere Pro", layout: 6, room: Some(super::Room::Media), hint: "Effect Controls & Program top, Project & Timeline bottom" },
    Workspace { name: "After Effects", layout: 7, room: Some(super::Room::Effects), hint: "Project left, Composition centre, Effects & Presets right, Timeline bottom" },
    Workspace { name: "Pinnacle Studio", layout: 8, room: Some(super::Room::Media), hint: "Big library and player on top, timeline below" },
    Workspace { name: "Color", layout: 9, room: Some(super::Room::Effects), hint: "Scopes, monitor and grading controls" },
    Workspace { name: "Effects", layout: 7, room: Some(super::Room::Effects), hint: "Effects, looks and transitions" },
    Workspace { name: "Motion", layout: 7, room: Some(super::Room::Animate), hint: "Animations and motion graphics" },
    Workspace { name: "Audio", layout: 10, room: Some(super::Room::Mixer), hint: "Mixer, audio effects and repair" },
];

/// Build one of the preset workspaces.
pub fn layout(preset: usize) -> DockState<Pane> {
    use Pane::*;
    let mut d = DockState::new(vec![Monitor]);
    let t = d.main_surface_mut();
    let root = NodeIndex::root();
    match preset {
        1 => {
            // big monitor: library+properties tabbed on the left
            let [top, _] = t.split_below(root, 0.64, vec![Timeline]);
            t.split_left(top, 0.30, vec![Library, Properties]);
        }
        2 => {
            let [top, _] = t.split_below(root, 0.36, vec![Timeline]);
            let [mon, _] = t.split_left(top, 0.30, vec![Library]);
            t.split_right(mon, 0.68, vec![Properties]);
        }
        3 => {
            let [top, _] = t.split_below(root, 0.50, vec![Timeline]);
            let [mon, _] = t.split_left(top, 0.24, vec![Properties]);
            t.split_right(mon, 0.66, vec![Library]);
        }
        4 => {
            let [top, _] = t.split_below(root, 0.55, vec![Timeline]);
            t.split_left(top, 0.38, vec![Library, Properties, Mixer]);
        }
        5 => {
            let [top, _] = t.split_below(root, 0.52, vec![Timeline, Mixer]);
            t.split_left(top, 0.4, vec![Library, Properties]);
        }
        6 => {
            // Premiere Pro: [Effect Controls | Program] over [Project | Timeline]
            let [top, bottom] = t.split_below(root, 0.52, vec![Timeline]);
            t.split_left(top, 0.36, vec![Properties, Scopes]);
            t.split_left(bottom, 0.30, vec![Library, Mixer]);
        }
        7 => {
            // After Effects: Project | Composition | Effects & Presets, timeline below
            let [top, _] = t.split_below(root, 0.58, vec![Timeline]);
            let [mon, _] = t.split_left(top, 0.22, vec![Library]);
            t.split_right(mon, 0.72, vec![Properties]);
        }
        8 => {
            // Pinnacle Studio: library and player side by side, timeline below
            let [top, _] = t.split_below(root, 0.55, vec![Timeline]);
            t.split_left(top, 0.5, vec![Library, Properties]);
        }
        9 => {
            // colour: monitor + scopes, grading controls on the right
            let [top, _] = t.split_below(root, 0.62, vec![Timeline]);
            let [mon, _] = t.split_right(top, 0.62, vec![Properties]);
            let [_, sc] = t.split_below(mon, 0.6, vec![Scopes]);
            t.split_left(sc, 0.5, vec![Library]);
        }
        10 => {
            let [top, _] = t.split_below(root, 0.45, vec![Timeline]);
            let [mon, _] = t.split_left(top, 0.32, vec![Library]);
            t.split_right(mon, 0.45, vec![Mixer, Properties]);
        }
        _ => {
            let [top, _] = t.split_below(root, 0.50, vec![Timeline]);
            let [mon, _] = t.split_left(top, 0.30, vec![Library]);
            t.split_right(mon, 0.66, vec![Properties]);
        }
    }
    d
}

fn layout_path() -> std::path::PathBuf {
    crate::config::config_dir().join("workspace.ron")
}

pub fn load() -> DockState<Pane> {
    std::fs::read_to_string(layout_path()).ok().and_then(|s| ron::from_str::<DockState<Pane>>(&s).ok()).filter(|d| d.iter_all_tabs().next().is_some()).unwrap_or_else(|| layout(0))
}

pub fn save(d: &DockState<Pane>) {
    if let Ok(s) = ron::ser::to_string(d) {
        let _ = std::fs::create_dir_all(crate::config::config_dir());
        let _ = std::fs::write(layout_path(), s);
    }
}

pub fn contains(d: &DockState<Pane>, p: Pane) -> bool {
    d.iter_all_tabs().any(|(_, t)| *t == p)
}

pub fn remove(d: &mut DockState<Pane>, p: Pane) {
    if let Some(path) = d.find_tab(&p) {
        d.remove_tab(path);
    }
}

/// Put a pane back into the workspace at its natural edge (the user can
/// then drag it anywhere).
pub fn insert(d: &mut DockState<Pane>, p: Pane) {
    if contains(d, p) {
        return;
    }
    let empty = d.main_surface_mut().is_empty();
    if empty {
        *d = DockState::new(vec![p]);
        return;
    }
    let t = d.main_surface_mut();
    let root = NodeIndex::root();
    match p {
        Pane::Timeline => {
            t.split_below(root, 0.55, vec![p]);
        }
        Pane::Library => {
            t.split_left(root, 0.26, vec![p]);
        }
        Pane::Properties => {
            t.split_right(root, 0.76, vec![p]);
        }
        Pane::Monitor => {
            t.split_above(root, 0.45, vec![p]);
        }
        Pane::Mixer | Pane::Scopes | Pane::Subtitles => {
            t.push_to_focused_leaf(p);
        }
    }
}

struct Viewer<'a> {
    app: &'a mut App,
    popout: Option<Pane>,
}

impl TabViewer for Viewer<'_> {
    type Tab = Pane;

    fn id(&mut self, tab: &mut Pane) -> egui::Id {
        egui::Id::unique(("ms-pane", *tab as u8))
    }

    fn title(&mut self, tab: &mut Pane) -> WidgetText {
        tab.title().into()
    }

    fn ui(&mut self, ui: &mut egui::Ui, tab: &mut Pane) {
        let app = &mut *self.app;
        match tab {
            Pane::Library => super::library::show(app, ui),
            Pane::Monitor => super::preview::show(app, ui),
            Pane::Properties => {
                egui::Frame::new().inner_margin(egui::Margin::same(8)).show(ui, |ui| super::inspector::show(app, ui));
            }
            Pane::Timeline => super::timeline::show(app, ui),
            Pane::Mixer => {
                egui::Frame::new().inner_margin(egui::Margin::same(8)).show(ui, |ui| super::library::mixer_room(app, ui));
            }
            Pane::Scopes => {
                egui::Frame::new().inner_margin(egui::Margin::same(6)).show(ui, |ui| super::scopes::show(app, ui));
            }
            Pane::Subtitles => {
                egui::Frame::new().inner_margin(egui::Margin::same(8)).show(ui, |ui| super::subtitles::show(app, ui));
            }
        }
    }

    fn context_menu(&mut self, ui: &mut egui::Ui, tab: &mut Pane, _path: egui_dock::NodePath) {
        if ui.button("🗗 Open in a separate window").clicked() {
            self.popout = Some(*tab);
            ui.close();
        }
    }

    fn scroll_bars(&self, _tab: &Pane) -> [bool; 2] {
        [false, false]
    }

    fn clear_background(&self, _tab: &Pane) -> bool {
        true
    }
}

fn style(ui: &egui::Ui) -> Style {
    let mut s = Style::from_egui(ui.style());
    s.tab_bar.bg_fill = theme::bg0();
    s.tab_bar.height = 26.0;
    s.tab.active.bg_fill = theme::bg1();
    s.tab.focused.bg_fill = theme::bg1();
    s.tab.inactive.bg_fill = theme::bg0();
    s.tab.tab_body.bg_fill = theme::bg1();
    s.tab.hovered.bg_fill = theme::bg2();
    s.tab.active.text_color = egui::Color32::WHITE;
    s.tab.focused.text_color = egui::Color32::WHITE;
    s.tab.active.outline_color = theme::accent_dim();
    s.tab.focused.outline_color = theme::accent();
    s.separator.width = 3.0;
    s.separator.color_idle = theme::bg0();
    s.separator.color_hovered = theme::accent_dim();
    s.separator.color_dragged = theme::accent();
    s.overlay.selection_color = theme::accent().gamma_multiply(0.35);
    s
}

/// Draw the whole workspace and apply pop-out / dock-back requests.
pub fn show(app: &mut App, ui: &mut egui::Ui) {
    // panes popped out to OS windows are not in the dock; panes docked back are re-inserted
    let mut dock = std::mem::replace(&mut app.dock, DockState::new(vec![]));
    for p in Pane::ALL {
        let popped = *p.popped(&mut app.config.ui);
        if popped {
            remove(&mut dock, p);
        } else if app.dock_closed.contains(&p) {
            // closed by the user with ✖ — stays hidden until reopened from the Window menu
        } else if !contains(&dock, p) && app.dock_popped_last.contains(&p) {
            insert(&mut dock, p);
        }
    }
    app.dock_popped_last = Pane::ALL.into_iter().filter(|p| *p.popped(&mut app.config.ui)).collect();
    let before: Vec<Pane> = dock.iter_all_tabs().map(|(_, t)| *t).collect();
    let mut viewer = Viewer { app, popout: None };
    DockArea::new(&mut dock)
        .id(egui::Id::unique("ms-dock"))
        .style(style(ui))
        .show_close_buttons(true)
        .show_add_buttons(false)
        .show_leaf_collapse_buttons(false)
        .show_leaf_close_all_buttons(false)
        .show_secondary_button_hint(true)
        .show_inside(ui, &mut viewer);
    let popout = viewer.popout;
    let app = viewer.app;
    // tabs closed with ✖ this frame
    let after: Vec<Pane> = dock.iter_all_tabs().map(|(_, t)| *t).collect();
    for p in before {
        if !after.contains(&p) && !app.dock_closed.contains(&p) {
            app.dock_closed.push(p);
        }
    }
    if let Some(p) = popout {
        *p.popped(&mut app.config.ui) = true;
        remove(&mut dock, p);
    }
    // A tab dragged out of the dock becomes a real OS window (movable to
    // another screen) instead of a window trapped inside the main one.
    let floating: Vec<Pane> = dock.iter_all_tabs().filter(|(path, _)| path.surface != SurfaceIndex::main()).map(|(_, t)| *t).collect();
    for p in &floating {
        *p.popped(&mut app.config.ui) = true;
        remove(&mut dock, *p);
    }
    if !floating.is_empty() {
        for i in (1..dock.surfaces_count()).rev() {
            dock.remove_surface(SurfaceIndex(i));
        }
    }
    if dock.iter_all_tabs().next().is_none() {
        ui.centered_and_justified(|ui| ui.label(RichText::new("All panels are closed — reopen them from the Window menu").color(theme::text_dim())));
    }
    app.dock = dock;
}

/// Show / hide a pane from the Window menu.
pub fn set_visible(app: &mut App, p: Pane, visible: bool) {
    if visible {
        app.dock_closed.retain(|x| *x != p);
        if !*p.popped(&mut app.config.ui) {
            insert(&mut app.dock, p);
        }
    } else {
        *p.popped(&mut app.config.ui) = false;
        remove(&mut app.dock, p);
        if !app.dock_closed.contains(&p) {
            app.dock_closed.push(p);
        }
    }
}

pub fn is_visible(app: &mut App, p: Pane) -> bool {
    *p.popped(&mut app.config.ui) || contains(&app.dock, p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_contain_core_panes_and_roundtrip() {
        for i in 0..LAYOUTS.len() {
            let d = layout(i);
            for p in [Pane::Library, Pane::Monitor, Pane::Properties, Pane::Timeline] {
                assert!(contains(&d, p), "preset {i} missing {p:?}");
            }
            let s = ron::ser::to_string(&d).unwrap();
            let back: DockState<Pane> = ron::from_str(&s).unwrap();
            assert_eq!(back.iter_all_tabs().count(), d.iter_all_tabs().count());
        }
        let mut d = layout(0);
        remove(&mut d, Pane::Timeline);
        assert!(!contains(&d, Pane::Timeline));
        insert(&mut d, Pane::Timeline);
        assert!(contains(&d, Pane::Timeline));
    }
}
