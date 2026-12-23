//! Selecting clips from the keyboard: step from clip to clip along a track
//! or across tracks, extend the selection, select everything before / after
//! the playhead or on a track, and invert the selection.

use super::App;
use crate::model::Id;

impl App {
    /// The clip keyboard moves start from: the last one reached from the
    /// keyboard while it is still selected, else the first selected clip.
    fn sel_focus(&self) -> Option<Id> {
        self.kb_focus
            .filter(|id| self.selection.contains(id))
            .or_else(|| self.selection.first().copied())
            .filter(|id| self.project.clip(*id).is_some())
    }

    /// Clips on `track`, in time order: (id, start, end).
    fn track_clips(&self, track: Id) -> Vec<(Id, f64, f64)> {
        let mut v: Vec<(Id, f64, f64)> = self.project.clips.iter().filter(|c| c.track == track).map(|c| (c.id, c.start, c.end())).collect();
        v.sort_by(|a, b| a.1.total_cmp(&b.1));
        v
    }

    /// Tracks top to bottom, as the timeline shows them.
    fn track_order(&self) -> Vec<Id> {
        super::timeline::display_rows(&self.project).iter().map(|t| t.id).collect()
    }

    /// Make `id` (and its linked clips) the selection, or add it to it.
    fn kb_pick(&mut self, id: Id, add: bool) {
        if add {
            for g in self.project.linked_group(id) {
                if !self.selection.contains(&g) {
                    self.selection.push(g);
                }
            }
            if let Some(c) = self.project.clip(id)
                && !self.selected_tracks.contains(&c.track)
            {
                self.selected_tracks.push(c.track);
            }
            self.sel_transition = None;
            self.sel_marker = None;
        } else {
            self.select_clip(id, false, true);
        }
        self.kb_focus = Some(id);
        self.reveal_clip(id);
    }

    /// Ask the timeline to scroll `id` into view.
    fn reveal_clip(&mut self, id: Id) {
        if let Some(c) = self.project.clip(id) {
            self.tl.reveal = Some((c.start, c.end(), c.track));
        }
    }

    /// Alt+→ / Alt+←: the next / previous clip on the focused clip's track.
    /// With nothing selected: the clip at (or else after / before) the
    /// playhead on the selected track, or the first track that has one.
    /// `extend` adds it to the selection; stepping back over clips added
    /// that way takes them out again.
    pub fn select_step(&mut self, forward: bool, extend: bool) {
        let Some(focus) = self.sel_focus() else {
            let t = self.playhead;
            let tracks: Vec<Id> = match self.selected_tracks.first() {
                Some(id) => vec![*id],
                None => self.track_order(),
            };
            for track in tracks {
                let clips = self.track_clips(track);
                let under = clips.iter().find(|c| c.1 <= t && t < c.2);
                let near = if forward { clips.iter().find(|c| c.1 >= t) } else { clips.iter().rev().find(|c| c.2 <= t) };
                if let Some(c) = under.or(near) {
                    self.kb_pick(c.0, false);
                    return;
                }
            }
            self.notify("No clip to select");
            return;
        };
        let Some(track) = self.project.clip(focus).map(|c| c.track) else { return };
        let clips = self.track_clips(track);
        let Some(i) = clips.iter().position(|c| c.0 == focus) else { return };
        let next = if forward { clips.get(i + 1) } else { i.checked_sub(1).and_then(|j| clips.get(j)) };
        let Some(&(next, _, _)) = next else {
            self.notify(if forward { "Last clip on the track" } else { "First clip on the track" });
            return;
        };
        if extend && self.selection.contains(&next) {
            // going back over the extension: shrink it
            let group = self.project.linked_group(focus);
            self.selection.retain(|x| !group.contains(x));
            self.kb_focus = Some(next);
            self.reveal_clip(next);
        } else {
            self.kb_pick(next, extend);
        }
    }

    /// Alt+↑ / Alt+↓: the clip on the nearest track above / below that has
    /// one at the focused clip's time (else the closest one in time).
    pub fn select_across(&mut self, up: bool) {
        let Some(focus) = self.sel_focus() else {
            self.move_track_selection(up);
            self.select_step(true, false);
            return;
        };
        let Some((track, mid)) = self.project.clip(focus).map(|c| (c.track, (c.start + c.end()) / 2.0)) else { return };
        // the playhead when it is on the clip, so the move stays at that moment
        let at = self.project.clip(focus).filter(|c| c.start <= self.playhead && self.playhead < c.end()).map(|_| self.playhead).unwrap_or(mid);
        let order = self.track_order();
        let Some(i) = order.iter().position(|t| *t == track) else { return };
        let others: Vec<Id> = if up { order[..i].iter().rev().copied().collect() } else { order[i + 1..].to_vec() };
        for t in others {
            let clips = self.track_clips(t);
            let dist = |c: &(Id, f64, f64)| if c.1 <= at && at < c.2 { 0.0 } else { (c.1 - at).abs().min((c.2 - at).abs()) };
            if let Some(c) = clips.iter().min_by(|a, b| dist(a).total_cmp(&dist(b))) {
                self.kb_pick(c.0, false);
                return;
            }
        }
        self.notify(if up { "No clip on the tracks above" } else { "No clip on the tracks below" });
    }

    /// Ctrl+Shift+→ / ←: every clip at or after (before) the playhead,
    /// including the one under it, on the selected tracks (all tracks when
    /// none is selected).
    pub fn select_from_playhead(&mut self, forward: bool) {
        let t = self.playhead;
        let tracks = self.selected_tracks.clone();
        let mut ids: Vec<(Id, f64)> = self
            .project
            .clips
            .iter()
            .filter(|c| tracks.is_empty() || tracks.contains(&c.track))
            .filter(|c| if forward { c.end() > t } else { c.start < t })
            .map(|c| (c.id, c.start))
            .collect();
        if ids.is_empty() {
            self.notify(if forward { "No clip after the playhead" } else { "No clip before the playhead" });
            return;
        }
        // nearest the playhead first: the inspector shows it
        ids.sort_by(|a, b| if forward { a.1.total_cmp(&b.1) } else { b.1.total_cmp(&a.1) });
        self.selection = ids.into_iter().map(|x| x.0).collect();
        self.kb_focus = self.selection.first().copied();
        self.sel_transition = None;
        self.sel_marker = None;
    }

    /// Ctrl+Shift+A: every clip on the selected tracks (or on the focused
    /// clip's track).
    pub fn select_track_clips(&mut self) {
        let mut tracks = self.selected_tracks.clone();
        if tracks.is_empty()
            && let Some(c) = self.sel_focus().and_then(|id| self.project.clip(id))
        {
            tracks.push(c.track);
        }
        if tracks.is_empty() {
            self.notify("Select a track first (Shift+↑ / Shift+↓)");
            return;
        }
        let mut ids: Vec<(Id, f64)> = self.project.clips.iter().filter(|c| tracks.contains(&c.track)).map(|c| (c.id, c.start)).collect();
        ids.sort_by(|a, b| a.1.total_cmp(&b.1));
        self.selection = ids.into_iter().map(|x| x.0).collect();
        self.kb_focus = self.selection.first().copied();
        self.sel_transition = None;
        self.sel_marker = None;
    }

    /// Ctrl+Shift+I: select the clips that aren't selected, and only those.
    pub fn invert_selection(&mut self) {
        let old = std::mem::take(&mut self.selection);
        self.selection = self.project.clips.iter().map(|c| c.id).filter(|id| !old.contains(id)).collect();
        self.kb_focus = self.selection.first().copied();
        self.sel_transition = None;
        self.sel_marker = None;
    }
}
