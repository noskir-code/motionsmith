//! Subtitles panel: caption tracks per language, a cue editor, SRT / WebVTT
//! import & export, and automatic subtitles from speech (Whisper).

use super::{App, theme};
use crate::speech;
use crate::subtitles::{self, Cue, SubtitleTrack};
use crossbeam_channel::{Receiver, unbounded};
use eframe::egui::{self, Color32, RichText, pos2, vec2};
use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Timeline,
    InOut,
    Selection,
}

pub struct SttJob {
    stage: Arc<Mutex<String>>,
    progress: Arc<AtomicU32>,
    cancel: Arc<AtomicBool>,
    rx: Receiver<Result<speech::Transcript, String>>,
    /// Replace the cues of this track instead of creating a new one.
    target: Option<crate::model::Id>,
    /// Regional tag for the result ("fr-CA").
    region: Option<String>,
}

pub struct SubsState {
    pub sel: usize,
    model: String,
    language: Option<String>,
    translate: bool,
    source: Source,
    max_chars: u32,
    replace: bool,
    job: Option<SttJob>,
    langs: Vec<(String, String)>,
    filter: String,
    follow: bool,
    /// Start speech to text as soon as the project's audio has loaded.
    pending: bool,
    /// New languages copy the timing of the selected track (translation).
    copy_timing: bool,
    /// Regional tag given to speech-to-text results ("fr-CA"…).
    region: Option<String>,
}

impl Default for SubsState {
    fn default() -> Self {
        Self {
            sel: 0,
            model: speech::default_model().into(),
            language: None,
            translate: false,
            source: Source::Timeline,
            max_chars: 42,
            replace: false,
            job: None,
            langs: Vec::new(),
            filter: String::new(),
            follow: true,
            pending: false,
            copy_timing: true,
            region: None,
        }
    }
}

fn ts(t: f64) -> String {
    let ms = (t.max(0.0) * 1000.0).round() as u64;
    format!("{:02}:{:02}:{:02}.{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

/// Language picker: every language followed by its regional variants.
fn language_combo(ui: &mut egui::Ui, id: &str, code: &mut String) {
    egui::ComboBox::from_id_salt(id).width(190.0).selected_text(subtitles::lang_name(code)).height(360.0).show_ui(ui, |ui| {
        for (c, name, region) in subtitles::language_list() {
            let label = if region { format!("    {name}") } else { name };
            ui.selectable_value(code, c.to_string(), label);
        }
    });
}

/// Filterable language list (menu body). Returns the chosen tag.
fn language_menu(ui: &mut egui::Ui, filter: &mut String) -> Option<String> {
    let mut out = None;
    ui.add(egui::TextEdit::singleline(filter).hint_text("🔍 filter (e.g. canada, fr-CA)").desired_width(200.0));
    let f = filter.to_lowercase();
    egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
        for (c, name, region) in subtitles::language_list() {
            if !f.is_empty() && !name.to_lowercase().contains(&f) && !c.to_lowercase().contains(&f) {
                continue;
            }
            let text = if region { RichText::new(format!("    {name}")).color(theme::text_dim()) } else { RichText::new(name) };
            if ui.button(text).clicked() {
                out = Some(c.to_string());
            }
        }
    });
    out
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    poll(app);
    if app.subs.sel >= app.project.subtitles.len() {
        app.subs.sel = app.project.subtitles.len().saturating_sub(1);
    }

    // ---------------------------------------------------- languages
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Subtitles").size(15.0).strong());
        let can_copy = app.project.subtitles.get(app.subs.sel).map(|t| !t.cues.is_empty()).unwrap_or(false);
        ui.menu_button("➕ Add language", |ui| {
            if can_copy {
                let src = app.project.subtitles[app.subs.sel].title();
                ui.checkbox(&mut app.subs.copy_timing, format!("Same timing as “{src}” (to translate it)"));
                ui.separator();
            }
            if let Some(code) = language_menu(ui, &mut app.subs.filter) {
                let tr = if can_copy && app.subs.copy_timing { app.project.subtitles[app.subs.sel].translation(&code) } else { SubtitleTrack::new(&code) };
                app.project.subtitles.push(tr);
                app.subs.sel = app.project.subtitles.len() - 1;
                app.subs.filter.clear();
                ui.close();
            }
        });
        if ui.button("📂 Import…").on_hover_text("SubRip (.srt) or WebVTT (.vtt); several files at once become several languages").clicked() {
            import(app);
        }
        let has = app.project.subtitles.get(app.subs.sel).map(|t| !t.cues.is_empty()).unwrap_or(false);
        let any = app.project.subtitles.iter().any(|t| !t.cues.is_empty());
        if !any {
            ui.disable();
        }
        ui.menu_button("💾 Export", |ui| {
            ui.add_enabled_ui(has, |ui| {
                if ui.button("This language as SubRip (.srt) — YouTube, VLC").clicked() {
                    export(app, false);
                    ui.close();
                }
                if ui.button("This language as WebVTT (.vtt)").clicked() {
                    export(app, true);
                    ui.close();
                }
            });
            ui.separator();
            if ui.button("All languages (.srt, one file each)…").on_hover_text("name.en.srt, name.fr-CA.srt… — VLC loads them with the video, YouTube takes one per language").clicked() {
                export_all(app, false);
                ui.close();
            }
            if ui.button("All languages (.vtt, one file each)…").clicked() {
                export_all(app, true);
                ui.close();
            }
        });
    });
    if !app.project.subtitles.is_empty() {
        language_table(app, ui);
    }

    // ---------------------------------------------------- speech to text
    egui::CollapsingHeader::new(RichText::new("⚡ Auto subtitles (speech to text)").strong()).id_salt("sub-stt").default_open(app.project.subtitles.is_empty()).show(ui, |ui| {
        stt_box(app, ui, &ctx);
    });

    let Some(ti) = (!app.project.subtitles.is_empty()).then_some(app.subs.sel) else {
        ui.add_space(12.0);
        ui.label(RichText::new("No subtitles yet. Add a language with ➕ Add language, import .srt / .vtt files, or generate them from speech above. A video can have as many languages as you like (for example English, French (Canada), Spanish and Japanese).").color(theme::text_dim()));
        return;
    };

    // ---------------------------------------------------- track settings
    egui::CollapsingHeader::new(format!("Settings & style — {}", app.project.subtitles[ti].title())).id_salt("sub-style").default_open(false).show(ui, |ui| {
        let tr = &mut app.project.subtitles[ti];
        egui::Grid::new("sub-grid").num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
            ui.label("Name");
            ui.add(egui::TextEdit::singleline(&mut tr.name).hint_text(subtitles::lang_name(&tr.language)).desired_width(190.0));
            ui.end_row();
            ui.label("Language");
            language_combo(ui, "sub-lang", &mut tr.language);
            ui.end_row();
            ui.label("Show");
            ui.vertical(|ui| {
                ui.checkbox(&mut tr.show, "In the Monitor while editing");
                ui.checkbox(&mut tr.burn_in, "Burn into the picture (always visible)");
                ui.checkbox(&mut tr.export, "Include when exporting (selectable track + .srt)");
            });
            ui.end_row();
            ui.label("Text size");
            ui.add(egui::Slider::new(&mut tr.style.size, 16.0..=140.0).suffix(" px"));
            ui.end_row();
            ui.label("Position");
            ui.add(egui::Slider::new(&mut tr.style.pos_y, 0.05..=0.97).custom_formatter(|v, _| if v > 0.5 { format!("{:.0}% from bottom", (1.0 - v) * 100.0) } else { format!("{:.0}% from top", v * 100.0) }));
            ui.end_row();
            ui.label("Text colour");
            ui.color_edit_button_rgba_unmultiplied(&mut tr.style.color);
            ui.end_row();
            ui.label("Outline");
            ui.add(egui::Slider::new(&mut tr.style.outline, 0.0..=8.0).suffix(" px"));
            ui.end_row();
            ui.label("Background");
            ui.color_edit_button_rgba_unmultiplied(&mut tr.style.box_color);
            ui.end_row();
        });
        ui.horizontal(|ui| {
            if ui.button("🗑 Delete this track").clicked() {
                app.project.subtitles.remove(ti);
                app.subs.sel = ti.saturating_sub(1);
            }
        });
    });
    if ti >= app.project.subtitles.len() {
        return;
    }

    // ---------------------------------------------------- cue list
    let t = app.playhead;
    ui.horizontal(|ui| {
        if ui.button("➕ Caption at playhead").on_hover_text("Adds a 2 s caption at the playhead").clicked() {
            let tr = &mut app.project.subtitles[ti];
            let end = tr.cues.iter().map(|c| c.start).filter(|s| *s > t + 0.2).fold(t + 2.0, f64::min);
            tr.cues.push(Cue { start: t, end, text: String::new() });
            tr.sort();
        }
        ui.checkbox(&mut app.subs.follow, "Follow playhead");
        let n = app.project.subtitles[ti].cues.len();
        ui.label(RichText::new(format!("{n} captions")).small().color(theme::text_dim()));
    });
    ui.separator();
    let mut seek = None;
    let mut delete = None;
    let mut resort = false;
    let fps = app.project.settings.fps();
    // translating: show the original text of the same moment as a guide
    let guide: Option<(String, Vec<Cue>)> = app.project.subtitles[ti]
        .translated_from
        .and_then(|id| app.project.subtitles.iter().find(|t| t.id == id))
        .map(|t| (t.title(), t.cues.clone()));
    if let Some((name, _)) = &guide {
        let tr = &app.project.subtitles[ti];
        let done = tr.cues.iter().filter(|c| !c.text.trim().is_empty()).count();
        ui.label(RichText::new(format!("Translation of {name}: {done} / {} captions done", tr.cues.len())).small().color(theme::text_dim()));
    }
    egui::ScrollArea::vertical().id_salt("sub-cues").auto_shrink([false, false]).show(ui, |ui| {
        let tr = &mut app.project.subtitles[ti];
        for (i, c) in tr.cues.iter_mut().enumerate() {
            let original = guide.as_ref().and_then(|(_, cues)| {
                let mid = (c.start + c.end) / 2.0;
                cues.iter().find(|o| mid >= o.start && mid < o.end).or_else(|| cues.iter().find(|o| o.end > c.start && o.start < c.end)).map(|o| o.text.clone())
            });
            let active = t >= c.start && t < c.end;
            let fill = if active { theme::accent_dim() } else { theme::bg2() };
            let r = egui::Frame::new().fill(fill).corner_radius(4.0).inner_margin(egui::Margin::same(4)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        if ui.add(egui::Label::new(RichText::new(ts(c.start)).monospace().small()).sense(egui::Sense::click())).on_hover_text("Go to the start").clicked() {
                            seek = Some(c.start);
                        }
                        ui.label(RichText::new(ts(c.end)).monospace().small().color(theme::text_dim()));
                    });
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            let step = 1.0 / fps.max(1.0);
                            let mut s = c.start;
                            let mut e = c.end;
                            if ui.add(egui::DragValue::new(&mut s).speed(step).range(0.0..=e - 0.05).suffix(" s").max_decimals(3)).on_hover_text("Start (drag or type)").changed() {
                                c.start = s;
                                resort = true;
                            }
                            if ui.add(egui::DragValue::new(&mut e).speed(step).range(s + 0.05..=f64::MAX).suffix(" s").max_decimals(3)).on_hover_text("End").changed() {
                                c.end = e;
                            }
                            if ui.small_button("⏵|").on_hover_text("Start at the playhead").clicked() && t < c.end {
                                c.start = t;
                                resort = true;
                            }
                            if ui.small_button("|⏴").on_hover_text("End at the playhead").clicked() && t > c.start {
                                c.end = t;
                            }
                            if ui.small_button("✖").on_hover_text("Delete caption").clicked() {
                                delete = Some(i);
                            }
                        });
                        if let Some(o) = &original {
                            ui.label(RichText::new(o).italics().small().color(theme::text_dim()));
                        }
                        ui.add(egui::TextEdit::multiline(&mut c.text).desired_rows(1).desired_width(ui.available_width()).hint_text(if original.is_some() { "translation" } else { "caption text" }));
                    });
                });
            });
            if active && app.subs.follow && app.playing {
                r.response.scroll_to_me(Some(egui::Align::Center));
            }
        }
        if tr.cues.is_empty() {
            ui.label(RichText::new("Empty track — add captions at the playhead or generate them from speech.").color(theme::text_dim()));
        }
    });
    let tr = &mut app.project.subtitles[ti];
    if let Some(i) = delete {
        tr.cues.remove(i);
    }
    if resort {
        tr.sort();
    }
    if let Some(s) = seek {
        app.seek(s);
    }
}

/// Language from a file name: "movie.fr-CA.srt", "movie.pt_BR.srt", "movie.fre.srt".
fn guess_language(stem: &str) -> Option<String> {
    stem.rsplit(['.', ' ', '_']).next().filter(|l| subtitles::is_known(l)).map(subtitles::normalize).or_else(|| {
        // "movie.pt_BR" split on '_' gives "BR": try the last two parts joined
        let parts: Vec<&str> = stem.rsplit('.').next()?.rsplitn(2, '_').collect();
        (parts.len() == 2).then(|| format!("{}-{}", parts[1], parts[0])).filter(|c| subtitles::is_known(c)).map(|c| subtitles::normalize(&c))
    })
}

fn import(app: &mut App) {
    let Some(paths) = rfd::FileDialog::new().add_filter("Subtitles", &["srt", "vtt"]).pick_files() else { return };
    let mut done = Vec::new();
    for path in paths {
        let text = match std::fs::read(&path) {
            Ok(b) => String::from_utf8(b.clone()).unwrap_or_else(|_| b.iter().map(|c| *c as char).collect()),
            Err(e) => {
                app.notify_err(format!("Can't read {}: {e}", path.display()));
                continue;
            }
        };
        match subtitles::parse(&text) {
            Ok(cues) => {
                let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                let lang = guess_language(&stem).unwrap_or_else(|| "en".into());
                let mut tr = SubtitleTrack::new(&lang);
                tr.cues = cues;
                // only one language visible in the Monitor at a time by default
                tr.show = !app.project.subtitles.iter().any(|t| t.show);
                done.push(subtitles::lang_name(&lang));
                app.project.subtitles.push(tr);
                app.subs.sel = app.project.subtitles.len() - 1;
            }
            Err(e) => app.notify_err(format!("{}: {e}", path.display())),
        }
    }
    if !done.is_empty() {
        app.notify(format!("Imported {} — check the languages in the list", done.join(", ")));
    }
}

fn export_all(app: &mut App, vtt: bool) {
    let base = app.path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| app.project.name.clone());
    let Some(dir) = rfd::FileDialog::new().set_title("Folder for the subtitle files").pick_folder() else { return };
    let ext = if vtt { "vtt" } else { "srt" };
    let mut used = std::collections::HashSet::new();
    let mut n = 0;
    for tr in app.project.subtitles.iter().filter(|t| !t.cues.is_empty()) {
        let mut tag = tr.language.clone();
        let mut k = 2;
        while !used.insert(tag.clone()) {
            tag = format!("{}.{k}", tr.language);
            k += 1;
        }
        let mut cues = tr.cues.clone();
        cues.sort_by(|a, b| a.start.total_cmp(&b.start));
        let text = if vtt { subtitles::to_vtt(&cues, &tr.language) } else { subtitles::to_srt(&cues) };
        let path = dir.join(format!("{base}.{tag}.{ext}"));
        if let Err(e) = std::fs::write(&path, text) {
            return app.notify_err(format!("Can't save {}: {e}", path.display()));
        }
        n += 1;
    }
    app.notify(format!("Saved {n} subtitle files in {}", dir.display()));
}

/// One row per language: edit / show in Monitor / export / delete.
fn language_table(app: &mut App, ui: &mut egui::Ui) {
    let mut delete = None;
    let mut solo = None;
    egui::Frame::new().fill(theme::bg2()).corner_radius(4.0).inner_margin(egui::Margin::same(4)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        egui::Grid::new("sub-langs").num_columns(5).spacing([8.0, 2.0]).show(ui, |ui| {
            ui.label(RichText::new("Language").small().color(theme::text_dim()));
            ui.label(RichText::new("Captions").small().color(theme::text_dim()));
            ui.label(RichText::new("Monitor").small().color(theme::text_dim())).on_hover_text("Show this language over the Monitor while editing");
            ui.label(RichText::new("Export").small().color(theme::text_dim())).on_hover_text("Selectable subtitle track in the exported video (+ .srt file)");
            ui.label("");
            ui.end_row();
            let sel = app.subs.sel;
            for (i, tr) in app.project.subtitles.iter_mut().enumerate() {
                let mut title = tr.title();
                if tr.burn_in {
                    title.push_str("  🔥");
                }
                if ui.selectable_label(i == sel, title).on_hover_text(format!("{} — click to edit", tr.language)).clicked() {
                    app.subs.sel = i;
                }
                let filled = tr.cues.iter().filter(|c| !c.text.trim().is_empty()).count();
                let count = if filled == tr.cues.len() { format!("{}", tr.cues.len()) } else { format!("{filled} / {}", tr.cues.len()) };
                ui.label(RichText::new(count).small());
                let was = tr.show;
                ui.checkbox(&mut tr.show, "").on_hover_text("Show in the Monitor (right-click: only this one)").context_menu(|ui| {
                    if ui.button("Show only this language").clicked() {
                        solo = Some(i);
                        ui.close();
                    }
                });
                if !was && tr.show {
                    // turning one on shows it alone, the common case
                    solo = Some(i);
                }
                ui.checkbox(&mut tr.export, "");
                if ui.small_button("🗑").on_hover_text("Delete this language").clicked() {
                    delete = Some(i);
                }
                ui.end_row();
            }
        });
    });
    if let Some(i) = solo {
        for (j, t) in app.project.subtitles.iter_mut().enumerate() {
            t.show = i == j;
        }
    }
    if let Some(i) = delete {
        let id = app.project.subtitles[i].id;
        app.project.subtitles.remove(i);
        for t in app.project.subtitles.iter_mut().filter(|t| t.translated_from == Some(id)) {
            t.translated_from = None;
        }
        app.subs.sel = app.subs.sel.min(app.project.subtitles.len().saturating_sub(1));
    }
}

fn export(app: &mut App, vtt: bool) {
    let Some(tr) = app.project.subtitles.get(app.subs.sel).cloned() else { return };
    let ext = if vtt { "vtt" } else { "srt" };
    let base = app.path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| app.project.name.clone());
    let Some(path) = rfd::FileDialog::new().add_filter(if vtt { "WebVTT" } else { "SubRip" }, &[ext]).set_file_name(format!("{base}.{}.{ext}", tr.language)).save_file() else { return };
    let mut cues = tr.cues.clone();
    cues.sort_by(|a, b| a.start.total_cmp(&b.start));
    let text = if vtt { subtitles::to_vtt(&cues, &tr.language) } else { subtitles::to_srt(&cues) };
    match std::fs::write(&path, text) {
        Ok(()) => app.notify(format!("Saved {}", path.display())),
        Err(e) => app.notify_err(format!("Can't save {}: {e}", path.display())),
    }
}

// ------------------------------------------------------------------ speech to text

fn stt_box(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context) {
    if app.subs.langs.is_empty() {
        app.subs.langs = speech::languages();
    }
    if app.subs.pending {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Waiting for the audio to load…");
            if ui.button("Cancel").clicked() {
                app.subs.pending = false;
            }
        });
        return;
    }
    if let Some(job) = &app.subs.job {
        let f = f32::from_bits(job.progress.load(Ordering::Relaxed));
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(job.stage.lock().clone());
        });
        ui.horizontal(|ui| {
            ui.add(egui::ProgressBar::new(f.clamp(0.0, 1.0)).show_percentage().desired_width(220.0));
            if ui.button("Cancel").clicked() {
                job.cancel.store(true, Ordering::Relaxed);
            }
        });
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
        return;
    }
    egui::Grid::new("stt-grid").num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
        ui.label("Spoken language");
        let cur = app.subs.language.as_ref().and_then(|c| app.subs.langs.iter().find(|l| &l.0 == c)).map(|l| l.1.clone()).unwrap_or_else(|| "Detect automatically".into());
        egui::ComboBox::from_id_salt("stt-lang").width(170.0).selected_text(cur).height(320.0).show_ui(ui, |ui| {
            ui.selectable_value(&mut app.subs.language, None, "Detect automatically");
            for (c, n) in &app.subs.langs {
                ui.selectable_value(&mut app.subs.language, Some(c.clone()), n);
            }
        });
        ui.end_row();
        let regions: Vec<(&str, &str)> = app.subs.language.as_deref().map(|l| subtitles::REGIONS.iter().filter(|r| subtitles::base(r.0) == l).copied().collect()).unwrap_or_default();
        if app.subs.region.as_deref().map(|r| !regions.iter().any(|x| x.0 == r)).unwrap_or(false) {
            app.subs.region = None;
        }
        if !regions.is_empty() && !app.subs.translate {
            ui.label("Variant");
            let cur = app.subs.region.as_deref().map(subtitles::lang_name).unwrap_or_else(|| "No region".into());
            egui::ComboBox::from_id_salt("stt-region").width(190.0).selected_text(cur).show_ui(ui, |ui| {
                ui.selectable_value(&mut app.subs.region, None, "No region");
                for (c, n) in &regions {
                    ui.selectable_value(&mut app.subs.region, Some(c.to_string()), *n);
                }
            })
            .response
            .on_hover_text("Labels the new subtitles, e.g. French (Canada) or English (Australia)");
            ui.end_row();
        }
        ui.label("Output");
        ui.vertical(|ui| {
            ui.radio_value(&mut app.subs.translate, false, "Same language as spoken");
            ui.radio_value(&mut app.subs.translate, true, "Translate to English");
        });
        ui.end_row();
        ui.label("Audio from");
        ui.vertical(|ui| {
            ui.radio_value(&mut app.subs.source, Source::Timeline, "Whole timeline");
            ui.add_enabled_ui(app.project.work_area.is_some(), |ui| ui.radio_value(&mut app.subs.source, Source::InOut, "In / Out range"));
            ui.add_enabled_ui(!app.selection.is_empty(), |ui| ui.radio_value(&mut app.subs.source, Source::Selection, "Selected clips only"));
        });
        ui.end_row();
        ui.label("Line length");
        ui.add(egui::Slider::new(&mut app.subs.max_chars, 20..=80).suffix(" chars")).on_hover_text("Longest caption; YouTube / broadcast use about 42");
        ui.end_row();
        ui.label("Accuracy");
        let m = speech::model(&app.subs.model);
        egui::ComboBox::from_id_salt("stt-model").width(260.0).selected_text(m.label).show_ui(ui, |ui| {
            for m in speech::MODELS {
                let have = speech::model_path(m).exists();
                let label = format!("{}{}", m.label, if have { "  ✔".to_string() } else { format!("  ({} MB download)", m.size_mb) });
                ui.selectable_value(&mut app.subs.model, m.id.to_string(), label);
            }
        });
        ui.end_row();
        ui.label("");
        let on = if speech::gpu_available() && crate::hwaccel::ai_on_gpu() { "Runs on the graphics card (Preferences › Performance › AI features)" } else { "Runs on the processor (Preferences › Performance › AI features)" };
        ui.label(RichText::new(on).small().color(theme::text_dim()));
        ui.end_row();
    });
    let have_target = !app.project.subtitles.is_empty();
    if have_target {
        ui.checkbox(&mut app.subs.replace, "Replace the captions of the selected track");
    }
    let m = speech::model(&app.subs.model);
    let have_model = speech::model_path(m).exists();
    ui.horizontal(|ui| {
        let label = if have_model { "⚡ Generate subtitles".to_string() } else { format!("⚡ Download model ({} MB) & generate", m.size_mb) };
        if ui.add(egui::Button::new(RichText::new(label).strong()).fill(theme::accent_dim())).clicked() {
            start(app, ctx);
        }
    });
    ui.label(
        RichText::new("Runs on this computer with OpenAI Whisper (whisper.cpp) — nothing is uploaded. The model is downloaded once from Hugging Face.")
            .small()
            .color(theme::text_dim()),
    );
}

fn start(app: &mut App, ctx: &egui::Context) {
    let (start, end) = match app.subs.source {
        Source::InOut => app.project.work_area.unwrap_or((0.0, app.project.duration())),
        Source::Selection => {
            let sel: Vec<_> = app.project.clips.iter().filter(|c| app.selection.contains(&c.id)).collect();
            let a = sel.iter().map(|c| c.start).fold(f64::INFINITY, f64::min);
            let b = sel.iter().map(|c| c.end()).fold(0.0, f64::max);
            if a.is_finite() { (a, b) } else { (0.0, app.project.duration()) }
        }
        Source::Timeline => (0.0, app.project.duration()),
    };
    if end - start < 0.5 {
        return app.notify_err("There is nothing to transcribe — add clips with sound first");
    }
    if app.store.map.read().values().any(|d| d.audio_loading) {
        app.subs.pending = true;
        return app.notify("Waiting for the audio to load — speech to text will start by itself");
    }
    app.subs.pending = false;
    let only = (app.subs.source == Source::Selection).then(|| app.selection.clone());
    let project = app.project.clone();
    let audio = app.store.snapshot_audio();
    let m = speech::model(&app.subs.model);
    let opt = speech::Options { language: app.subs.language.clone(), translate: app.subs.translate, max_chars: app.subs.max_chars };
    let stage = Arc::new(Mutex::new("Starting…".to_string()));
    let progress = Arc::new(AtomicU32::new(0));
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, rx) = unbounded();
    let (st2, pr2, ca2, c) = (stage.clone(), progress.clone(), cancel.clone(), ctx.clone());
    std::thread::Builder::new()
        .name("speech-to-text".into())
        .spawn(move || {
            let r = (|| -> anyhow::Result<speech::Transcript> {
                let path = speech::model_path(m);
                if !path.exists() {
                    *st2.lock() = format!("Downloading the {} speech model ({} MB)…", m.id, m.size_mb);
                    speech::download_model(m, &|f| pr2.store(f.max(0.0).to_bits(), Ordering::Relaxed))?;
                }
                *st2.lock() = "Preparing the audio…".into();
                pr2.store(0f32.to_bits(), Ordering::Relaxed);
                let pcm = speech::timeline_audio(&project, &audio, start, end, only.as_deref(), &ca2)?;
                *st2.lock() = "Recognising speech…".into();
                speech::transcribe(&path, &pcm, start, &opt, pr2.clone(), ca2.clone())
            })();
            let _ = tx.send(r.map_err(|e| format!("{e:#}")));
            c.request_repaint();
        })
        .expect("spawn speech thread");
    let target = (app.subs.replace && !app.project.subtitles.is_empty()).then(|| app.project.subtitles[app.subs.sel].id);
    let region = app.subs.region.clone().filter(|_| !app.subs.translate);
    app.subs.job = Some(SttJob { stage, progress, cancel, rx, target, region });
}

/// Debug aid for scripted screenshots.
pub fn debug_start(app: &mut App, model: &str) {
    app.subs.model = model.to_string();
    let ctx = app.egui_ctx.clone();
    start(app, &ctx);
}

/// Finish a speech-to-text job (called every frame).
pub fn poll(app: &mut App) {
    if app.subs.pending && app.subs.job.is_none() && !app.store.map.read().values().any(|d| d.audio_loading) {
        let ctx = app.egui_ctx.clone();
        start(app, &ctx);
    }
    let Some(job) = &app.subs.job else { return };
    let Ok(r) = job.rx.try_recv() else { return };
    let target = job.target;
    let region = job.region.clone();
    app.subs.job = None;
    match r {
        Ok(tr) if tr.cues.is_empty() => app.notify_err("No speech was found in that audio"),
        Ok(mut tr) => {
            if let Some(r) = region.filter(|r| subtitles::base(r) == tr.language) {
                tr.language = r;
            }
            let n = tr.cues.len();
            let lang = subtitles::lang_name(&tr.language);
            match target.and_then(|id| app.project.subtitles.iter().position(|t| t.id == id)) {
                Some(i) => {
                    let t = &mut app.project.subtitles[i];
                    t.cues = tr.cues;
                    t.language = tr.language;
                    app.subs.sel = i;
                }
                None => {
                    let mut t = SubtitleTrack::new(&tr.language);
                    t.show = true;
                    for o in app.project.subtitles.iter_mut() {
                        o.show = false;
                    }
                    t.name = format!("{lang} (auto)");
                    t.cues = tr.cues;
                    app.project.subtitles.push(t);
                    app.subs.sel = app.project.subtitles.len() - 1;
                }
            }
            app.notify(format!("Created {n} captions in {lang} — check them in the Subtitles panel"));
        }
        Err(e) if e.contains("cancelled") => app.notify("Speech to text cancelled"),
        Err(e) => app.notify_err(format!("Speech to text failed: {e}")),
    }
}

/// Draw shown (not burned-in) captions over the Monitor picture.
pub fn overlay(app: &App, painter: &egui::Painter, img_rect: egui::Rect) {
    let t = app.playhead;
    let k = img_rect.width() / app.project.settings.width.max(1) as f32;
    // several languages shown at once are stacked instead of overlapping
    let mut taken: Vec<egui::Rect> = Vec::new();
    // keep clear of captions burned into the picture (same stacking as burn())
    let ph = app.project.settings.height.max(1) as f32;
    let mut burned: Vec<(f32, f32)> = Vec::new();
    for tr in app.project.subtitles.iter().filter(|t| t.burn_in) {
        let Some(cue) = tr.cue_at(t) else { continue };
        let st = &tr.style;
        let lines = subtitles::wrap(&cue.text, 48);
        let h = lines.lines().count().max(1) as f32 * st.size * 1.25 + st.size * 0.6;
        let mut cy = st.pos_y * ph;
        for _ in 0..16 {
            let Some(o) = burned.iter().find(|o| cy - h / 2.0 < o.1 - 0.5 && cy + h / 2.0 > o.0 + 0.5) else { break };
            cy = if st.pos_y > 0.5 { o.0 - h / 2.0 } else { o.1 + h / 2.0 };
        }
        burned.push((cy - h / 2.0, cy + h / 2.0));
        let w = img_rect.width() * 0.8;
        taken.push(egui::Rect::from_center_size(pos2(img_rect.center().x, img_rect.min.y + cy * k), vec2(w, h * k)));
    }
    for tr in app.project.subtitles.iter().filter(|t| t.show && !t.burn_in) {
        let Some(cue) = tr.cue_at(t) else { continue };
        let text = subtitles::wrap(&cue.text, 48);
        let st = &tr.style;
        let size = (st.size * k).max(9.0);
        let to = |c: [f32; 4]| Color32::from_rgba_unmultiplied((c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8, (c[3] * 255.0) as u8);
        let galley = painter.layout(text, egui::FontId::proportional(size), to(st.color), img_rect.width() * 0.9);
        let center = pos2(img_rect.center().x, img_rect.min.y + img_rect.height() * st.pos_y);
        let mut r = egui::Rect::from_center_size(center, galley.size());
        let pad = size * 0.3;
        for _ in 0..16 {
            let Some(o) = taken.iter().find(|o| o.expand(pad).intersects(r.expand(pad * 0.9))) else { break };
            // move above (or below, near the top) the caption already there
            let dy = if st.pos_y > 0.5 { o.min.y - pad * 2.0 - r.max.y } else { o.max.y + pad * 2.0 - r.min.y };
            r = r.translate(vec2(0.0, dy));
        }
        taken.push(r);
        if st.box_color[3] > 0.0 {
            painter.rect_filled(r.expand(size * 0.3), size * 0.15, to(st.box_color));
        }
        if st.outline > 0.0 {
            let o = (st.outline * k).max(1.0);
            for d in [vec2(-o, 0.0), vec2(o, 0.0), vec2(0.0, -o), vec2(0.0, o)] {
                painter.galley_with_override_text_color(r.min + d, galley.clone(), Color32::BLACK);
            }
        }
        painter.galley(r.min, galley, to(st.color));
    }
}
