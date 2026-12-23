//! Record audio window: record a voice-over from a microphone onto a new
//! (or chosen) audio track, starting at the playhead.

use super::{App, theme};
use crate::model::*;
use crate::record::Recorder;
use eframe::egui::{self, Color32, RichText, vec2};
use std::path::PathBuf;
use std::time::Instant;

#[derive(Default, PartialEq)]
enum Phase {
    #[default]
    Idle,
    CountIn(Instant),
    Recording,
}

pub struct RecorderState {
    pub open: bool,
    devices: Vec<String>,
    device: Option<String>,
    rec: Option<Recorder>,
    open_error: Option<String>,
    phase: Phase,
    /// 3-2-1 before recording starts.
    count_in: bool,
    /// Play the timeline while recording (narrate over the picture).
    play_along: bool,
    /// Target track: `None` = a new audio track.
    track: Option<Id>,
    /// Timeline position where the take started.
    start_at: f64,
    takes: u32,
}

impl Default for RecorderState {
    fn default() -> Self {
        RecorderState {
            open: false,
            devices: Vec::new(),
            device: None,
            rec: None,
            open_error: None,
            phase: Phase::Idle,
            count_in: true,
            play_along: true,
            track: None,
            start_at: 0.0,
            takes: 0,
        }
    }
}

impl RecorderState {
    /// Timeline region being recorded (for the red band on the timeline).
    pub fn recording_region(&self, playhead: f64) -> Option<(Option<Id>, f64, f64)> {
        (self.phase == Phase::Recording).then(|| (self.track, self.start_at, playhead.max(self.start_at)))
    }

    pub fn is_recording(&self) -> bool {
        self.phase != Phase::Idle
    }
}

/// Where takes are saved: "Recordings" next to the project.
fn take_path(app: &App) -> PathBuf {
    let dir = app
        .path
        .as_ref()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| dirs_videos().join("Motionsmith"))
        .join("Recordings");
    let base = app.path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Voice-over".into());
    (1..)
        .map(|n| dir.join(format!("{base} - take {n}.wav")))
        .find(|p| !p.exists())
        .unwrap()
}

fn dirs_videos() -> PathBuf {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let v = home.join("Videos");
    if v.is_dir() { v } else { home }
}

fn reopen(app: &mut App) {
    app.recorder.rec = None;
    match Recorder::open(app.recorder.device.as_deref()) {
        Ok(r) => {
            app.recorder.device = Some(r.device.clone());
            app.recorder.rec = Some(r);
            app.recorder.open_error = None;
        }
        Err(e) => app.recorder.open_error = Some(format!("{e:#}")),
    }
}

fn begin(app: &mut App) {
    app.recorder.start_at = app.playhead;
    if let Some(r) = &app.recorder.rec {
        r.start();
    }
    app.recorder.phase = Phase::Recording;
    if app.recorder.play_along {
        app.play(1.0);
    }
}

/// Stop recording and put the take on the timeline.
fn finish(app: &mut App) {
    let Some(r) = &app.recorder.rec else { return };
    let data = r.stop();
    let (rate, ch, clipped) = (r.rate, r.channels, r.clipped());
    app.recorder.phase = Phase::Idle;
    app.stop();
    if data.len() < (rate as usize / 4) * ch as usize {
        return app.notify("Recording too short — nothing was added");
    }
    let path = take_path(app);
    let (data, ch) = crate::record::fold_to_voice(data, ch);
    if let Err(e) = crate::record::write_wav(&path, &data, rate, ch) {
        return app.notify_err(format!("Couldn't save the recording: {e:#}"));
    }
    let track = match app.recorder.track.filter(|t| app.project.track(*t).map(|t| t.kind == TrackKind::Audio && !t.locked).unwrap_or(false)) {
        Some(t) => t,
        None => {
            let id = app.project.add_track(TrackKind::Audio);
            if let Some(t) = app.project.tracks.iter_mut().find(|t| t.id == id) {
                t.name = format!("Voice-over {}", app.recorder.takes + 1);
            }
            id
        }
    };
    app.recorder.takes += 1;
    let start = app.recorder.start_at;
    app.import(path.clone(), Some((track, start)));
    app.seek(start);
    if clipped > 0 {
        app.notify_err(format!("Saved {} — it clipped {clipped} times: lower the microphone gain", path.file_name().unwrap_or_default().to_string_lossy()));
    } else {
        app.notify(format!("Recorded {}", path.file_name().unwrap_or_default().to_string_lossy()));
    }
}

/// Record / stop from a shortcut or button.
pub fn toggle(app: &mut App) {
    app.recorder.open = true;
    match app.recorder.phase {
        Phase::Idle => {
            if app.recorder.rec.is_none() {
                reopen(app);
            }
            if app.recorder.rec.is_none() {
                return;
            }
            app.stop();
            if app.recorder.count_in {
                app.recorder.phase = Phase::CountIn(Instant::now());
            } else {
                begin(app);
            }
        }
        Phase::CountIn(_) => app.recorder.phase = Phase::Idle,
        Phase::Recording => finish(app),
    }
}

pub fn recorder_window(app: &mut App, ctx: &egui::Context) {
    if !app.recorder.open {
        if app.recorder.rec.is_some() && !app.recorder.is_recording() {
            // release the microphone
            app.recorder.rec = None;
        }
        return;
    }
    if app.recorder.devices.is_empty() {
        app.recorder.devices = crate::record::input_devices();
    }
    if app.recorder.rec.is_none() && app.recorder.open_error.is_none() {
        reopen(app);
    }
    // count-in → recording
    if let Phase::CountIn(t0) = app.recorder.phase
        && t0.elapsed().as_secs_f32() >= 3.0
    {
        begin(app);
    }
    let mut open = true;
    let mut do_toggle = false;
    let mut reopen_dev = false;
    egui::Window::new("🎙 Record audio").open(&mut open).default_size([380.0, 300.0]).resizable(false).show(ctx, |ui| {
        ctx.request_repaint_after(std::time::Duration::from_millis(33));
        let st = &mut app.recorder;
        let busy = st.phase != Phase::Idle;
        egui::Grid::new("rec-grid").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
            ui.label("Microphone");
            ui.add_enabled_ui(!busy, |ui| {
                let cur = st.device.clone().unwrap_or_else(|| "Default".into());
                egui::ComboBox::from_id_salt("rec-dev").width(240.0).selected_text(cur).show_ui(ui, |ui| {
                    for d in st.devices.clone() {
                        if ui.selectable_label(st.device.as_deref() == Some(&d), &d).clicked() {
                            st.device = Some(d);
                            reopen_dev = true;
                        }
                    }
                    if ui.button("🔄 Look for microphones again").clicked() {
                        st.devices = crate::record::input_devices();
                    }
                });
            });
            ui.end_row();
            ui.label("Level");
            let level = st.rec.as_mut().map(|r| r.level()).unwrap_or(0.0);
            let (rect, _) = ui.allocate_exact_size(vec2(240.0, 14.0), egui::Sense::hover());
            let p = ui.painter();
            p.rect_filled(rect, 3.0, theme::bg2());
            let db = 20.0 * level.max(1e-5).log10();
            let f = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
            let col = if db > -1.0 { Color32::from_rgb(230, 60, 50) } else if db > -9.0 { Color32::from_rgb(230, 190, 60) } else { Color32::from_rgb(80, 200, 110) };
            p.rect_filled(egui::Rect::from_min_size(rect.min, vec2(rect.width() * f, rect.height())), 3.0, col);
            // the -12 dB mark: a good voice level peaks around here
            let x = rect.left() + rect.width() * (48.0 / 60.0);
            p.vline(x, rect.y_range(), egui::Stroke::new(1.0, theme::text_dim()));
            ui.end_row();
            ui.label("Put it on");
            ui.add_enabled_ui(!busy, |ui| {
                let name = |id: Option<Id>| id.and_then(|t| app.project.track(t)).map(|t| t.name.clone()).unwrap_or_else(|| "A new audio track".into());
                egui::ComboBox::from_id_salt("rec-track").width(240.0).selected_text(name(st.track)).show_ui(ui, |ui| {
                    ui.selectable_value(&mut st.track, None, "A new audio track");
                    for t in app.project.tracks.iter().filter(|t| t.kind == TrackKind::Audio) {
                        ui.selectable_value(&mut st.track, Some(t.id), &t.name);
                    }
                });
            });
            ui.end_row();
            ui.label("");
            ui.vertical(|ui| {
                ui.add_enabled_ui(!busy, |ui| {
                    ui.checkbox(&mut st.count_in, "Count in 3 seconds");
                    ui.checkbox(&mut st.play_along, "Play the timeline while recording");
                });
                if st.play_along {
                    ui.label(RichText::new("Use headphones, so the microphone doesn't record the timeline's sound.").small().color(theme::text_dim()));
                }
            });
            ui.end_row();
        });
        if let Some(e) = &st.open_error {
            ui.label(RichText::new(format!("Microphone unavailable: {e}")).color(theme::ORANGE));
            if ui.button("Try again").clicked() {
                st.open_error = None;
                st.devices = crate::record::input_devices();
            }
        }
        if let Some(e) = st.rec.as_ref().and_then(|r| r.error()) {
            ui.label(RichText::new(format!("Microphone error: {e}")).color(theme::ORANGE));
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let (label, fill) = match st.phase {
                Phase::Idle => ("⏺ Record", Color32::from_rgb(190, 40, 40)),
                Phase::CountIn(_) => ("✖ Cancel", theme::bg2()),
                Phase::Recording => ("⏹ Stop", Color32::from_rgb(190, 40, 40)),
            };
            let enabled = st.rec.is_some();
            if ui.add_enabled(enabled, egui::Button::new(RichText::new(label).strong().size(16.0)).fill(fill).min_size(vec2(110.0, 32.0))).clicked() {
                do_toggle = true;
            }
            match st.phase {
                Phase::CountIn(t0) => {
                    let left = 3 - t0.elapsed().as_secs() as i32;
                    ui.label(RichText::new(format!("{}…", left.max(1))).size(26.0).strong().color(Color32::from_rgb(255, 210, 60)));
                }
                Phase::Recording => {
                    let secs = st.rec.as_ref().map(|r| r.seconds()).unwrap_or(0.0);
                    let blink = (ui.input(|i| i.time) * 2.0) as i64 % 2 == 0;
                    ui.label(RichText::new(if blink { "●" } else { " " }).size(20.0).color(Color32::from_rgb(230, 50, 50)));
                    ui.label(RichText::new(format!("REC {}:{:04.1}", (secs / 60.0) as u32, secs % 60.0)).size(18.0).strong());
                }
                Phase::Idle => {
                    ui.label(RichText::new(format!("Starts at {}", crate::model::timecode(app.playhead, app.project.settings.fps()))).color(theme::text_dim()));
                }
            }
        });
        ui.label(RichText::new("Saved as WAV in a “Recordings” folder next to the project. Shortcut: Alt+R.").small().color(theme::text_dim()));
    });
    if reopen_dev {
        reopen(app);
    }
    if do_toggle {
        toggle(app);
    }
    if !open {
        if app.recorder.phase == Phase::Recording {
            finish(app);
        }
        app.recorder.phase = Phase::Idle;
        app.recorder.open = false;
    }
}

/// Screenshot runs: record at once (no count-in).
pub fn debug_start(app: &mut App) {
    app.recorder.count_in = false;
    toggle(app);
}
