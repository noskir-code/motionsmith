//! "Produce" screen: pick a format, resolution, quality and range, then export.

use super::{App, theme};
use crate::export::{self, ExportJob, ExportSettings, Format, Quality};
use eframe::egui::{self, Color32, RichText, Sense, TextureHandle, vec2};
use std::path::PathBuf;

pub struct ProduceState {
    pub format: Format,
    pub quality: Quality,
    pub res: usize,
    pub range_work: bool,
    /// Hardware encoder; `None` = the default from Preferences.
    pub hw: Option<crate::hwaccel::HwEncoder>,
    pub embed_subs: bool,
    pub sidecar_subs: bool,
    pub path: String,
    pub job: Option<ExportJob>,
    tex: Option<TextureHandle>,
}

impl Default for ProduceState {
    fn default() -> Self {
        Self {
            format: Format::Mp4H264,
            quality: Quality::High,
            res: 0,
            range_work: false,
            hw: None,
            embed_subs: true,
            sidecar_subs: true,
            path: String::new(),
            job: None,
            tex: None,
        }
    }
}

const RES: &[(&str, u32)] = &[("Project", 0), ("2160p (4K)", 2160), ("1440p", 1440), ("1080p", 1080), ("720p", 720), ("480p", 480), ("360p", 360)];

fn default_dir() -> PathBuf {
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Videos")).filter(|p| p.is_dir()).unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    if app.produce.path.is_empty() {
        let base = app.path.as_ref().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_else(default_dir);
        app.produce.path = base.join(format!("{}.{}", app.project.name, app.produce.format.ext())).display().to_string();
    }
    let running = app.produce.job.as_ref().map(|j| !j.finished()).unwrap_or(false);
    ui.horizontal(|ui| {
        ui.label(RichText::new("Produce").size(22.0).strong());
        ui.label(RichText::new("Export your movie to a file").color(theme::text_dim()));
    });
    if !export::ffmpeg_available() {
        ui.colored_label(Color32::from_rgb(255, 120, 120), "⚠ The `ffmpeg` program was not found in PATH. Install FFmpeg to export.");
    }
    ui.separator();
    ui.columns(3, |cols| {
        // ---------------- formats
        let ui = &mut cols[0];
        ui.label(RichText::new("1. Format").strong().size(15.0));
        egui::ScrollArea::vertical().id_salt("fmts").show(ui, |ui| {
            for f in Format::ALL {
                let sel = app.produce.format == f;
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::click());
                let p = ui.painter();
                p.rect_filled(rect, 6.0, if sel { theme::accent_dim() } else if resp.hovered() { theme::bg3() } else { theme::bg2() });
                p.text(rect.min + vec2(10.0, 8.0), egui::Align2::LEFT_TOP, f.label(), egui::FontId::proportional(14.0), Color32::WHITE);
                p.text(rect.min + vec2(10.0, 28.0), egui::Align2::LEFT_TOP, f.blurb(), egui::FontId::proportional(11.0), theme::text_dim());
                if resp.clicked() && !running {
                    app.produce.format = f;
                    let pb = PathBuf::from(&app.produce.path);
                    app.produce.path = pb.with_extension(f.ext()).display().to_string();
                }
                ui.add_space(3.0);
            }
        });

        // ---------------- settings
        let ui = &mut cols[1];
        ui.label(RichText::new("2. Settings").strong().size(15.0));
        let s = app.project.settings.clone();
        let fmt = app.produce.format;
        ui.add_enabled_ui(!running, |ui| {
            egui::Grid::new("exp").num_columns(2).spacing([10.0, 10.0]).show(ui, |ui| {
                if fmt.has_video() {
                    ui.label("Resolution");
                    let (w, h) = out_size(app);
                    egui::ComboBox::from_id_salt("res").selected_text(format!("{} — {w}×{h}", RES[app.produce.res].0)).width(200.0).show_ui(ui, |ui| {
                        for (i, (n, _)) in RES.iter().enumerate() {
                            ui.selectable_value(&mut app.produce.res, i, *n);
                        }
                    });
                    ui.end_row();
                    ui.label("Frame rate");
                    ui.label(format!("{:.3} fps (project)", s.fps()));
                    ui.end_row();
                }
                if fmt.uses_quality() {
                    ui.label("Quality");
                    egui::ComboBox::from_id_salt("q").selected_text(app.produce.quality.label()).show_ui(ui, |ui| {
                        for q in Quality::ALL {
                            ui.selectable_value(&mut app.produce.quality, q, q.label());
                        }
                    });
                    ui.end_row();
                }
                if let Some(codec) = match fmt {
                    Format::Mp4H264 => Some(crate::hwaccel::Codec::H264),
                    Format::Mp4H265 => Some(crate::hwaccel::Codec::Hevc),
                    Format::Mp4Av1 => Some(crate::hwaccel::Codec::Av1),
                    _ => None,
                } {
                    ui.label("Hardware encoder");
                    ui.vertical(|ui| {
                        let cur = app.produce.hw.unwrap_or(app.config.hw.encoder);
                        hw_encoder_combo(ui, "prod-hw", codec, cur, |v| app.produce.hw = Some(v));
                    });
                    ui.end_row();
                }
                let n_subs = app.project.subtitles.iter().filter(|t| t.export && !t.cues.is_empty()).count();
                if n_subs > 0 && fmt.has_video() && fmt != Format::PngSequence {
                    ui.label("Subtitles");
                    ui.vertical(|ui| {
                        if fmt.subtitle_codec().is_some() {
                            ui.checkbox(&mut app.produce.embed_subs, format!("Embed {n_subs} subtitle track(s) (selectable in VLC and players)"));
                        } else {
                            ui.label(RichText::new("This format can't hold subtitle tracks").small().color(theme::text_dim()));
                        }
                        ui.checkbox(&mut app.produce.sidecar_subs, "Also save .srt files next to the video (for YouTube uploads)");
                        let burned = app.project.subtitles.iter().filter(|t| t.burn_in).count();
                        if burned > 0 {
                            ui.label(RichText::new(format!("{burned} track(s) are burned into the picture")).small().color(theme::text_dim()));
                        }
                    });
                    ui.end_row();
                }
                ui.label("Range");
                ui.vertical(|ui| {
                    ui.radio_value(&mut app.produce.range_work, false, format!("Entire movie ({})", s.timecode(app.project.duration())));
                    let wa = app.project.work_area;
                    ui.add_enabled_ui(wa.is_some(), |ui| {
                        let label = wa.map(|(a, b)| format!("In/Out range ({} – {})", s.timecode(a), s.timecode(b))).unwrap_or_else(|| "In/Out range (set with I / O)".into());
                        ui.radio_value(&mut app.produce.range_work, true, label);
                    });
                });
                ui.end_row();
                ui.label("Output file");
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut app.produce.path).desired_width(220.0));
                    if ui.button("…").clicked() {
                        let pb = PathBuf::from(&app.produce.path);
                        let mut d = rfd::FileDialog::new().add_filter(fmt.label(), &[fmt.ext()]);
                        if let Some(dir) = pb.parent() {
                            d = d.set_directory(dir);
                        }
                        if let Some(name) = pb.file_name() {
                            d = d.set_file_name(name.to_string_lossy());
                        }
                        if let Some(p) = d.save_file() {
                            app.produce.path = p.with_extension(fmt.ext()).display().to_string();
                        }
                    }
                });
                ui.end_row();
            });
        });
        ui.add_space(8.0);
        if fmt.has_video() {
            let (w, h) = out_size(app);
            let secs = range(app).1 - range(app).0;
            ui.label(RichText::new(format!("{} frames will be rendered at {w}×{h}.", (secs * s.fps()).round() as i64)).color(theme::text_dim()));
        }
        ui.add_space(12.0);
        if !running {
            let empty = app.project.clips.is_empty();
            let start = ui.add_enabled(
                !empty && export::ffmpeg_available(),
                egui::Button::new(RichText::new("  ⬆  Start  ").size(18.0).strong().color(Color32::WHITE)).fill(theme::accent()).min_size(vec2(160.0, 44.0)),
            );
            if empty {
                ui.label(RichText::new("The timeline is empty.").color(theme::text_dim()));
            }
            if start.clicked() {
                start_export(app);
            }
            if ui.button("⬅ Back to editing").clicked() {
                app.mode = super::Mode::Edit;
            }
        }

        // ---------------- progress
        let ui = &mut cols[2];
        ui.label(RichText::new("3. Progress").strong().size(15.0));
        let Some(job) = &app.produce.job else {
            ui.label(RichText::new("Nothing exported yet.").color(theme::text_dim()));
            return;
        };
        let st = job.status.lock().clone();
        if let Some((w, h, data)) = &st.preview {
            let ci = egui::ColorImage::from_rgba_unmultiplied([*w, *h], data);
            match &mut app.produce.tex {
                Some(t) => t.set(ci, egui::TextureOptions::LINEAR),
                None => app.produce.tex = Some(ui.ctx().load_texture("export-preview", ci, egui::TextureOptions::LINEAR)),
            }
        }
        if let Some(t) = &app.produce.tex {
            let w = ui.available_width();
            let h = w / t.aspect_ratio();
            ui.add(egui::Image::new((t.id(), vec2(w, h))));
        }
        let frac = if st.total > 0 { st.frame as f32 / st.total as f32 } else if st.done { 1.0 } else { 0.0 };
        ui.add(egui::ProgressBar::new(frac).show_percentage().animate(!st.done));
        ui.label(RichText::new(&st.stage).strong());
        let el = if st.done { st.elapsed } else { job.started.elapsed().as_secs_f64() };
        if st.total > 0 {
            let fps = st.frame as f64 / el.max(0.001);
            let eta = if st.frame > 0 { (st.total - st.frame) as f64 / fps.max(0.001) } else { 0.0 };
            ui.label(format!("Frame {} / {}  •  {:.1} fps{}", st.frame, st.total, fps, if st.gpu { "  •  composited on the GPU" } else { "" }));
            ui.label(format!("Elapsed {}  •  Remaining {}", hms(el), if st.done { "—".into() } else { hms(eta) }));
        } else {
            ui.label(format!("Elapsed {}", hms(el)));
        }
        if let Some(e) = &st.error {
            egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                ui.colored_label(Color32::from_rgb(255, 120, 120), e);
            });
        }
        if running {
            if ui.button("✖ Cancel").clicked() {
                job.cancel();
            }
        } else if let Some(out) = &st.output {
            ui.colored_label(Color32::from_rgb(120, 220, 140), format!("✔ Saved to {}", out.display()));
            let size = std::fs::metadata(out).map(|m| m.len()).unwrap_or(0);
            if size > 0 {
                ui.label(format!("File size: {:.1} MB", size as f64 / 1_048_576.0));
            }
            ui.horizontal(|ui| {
                if ui.button("📂 Open folder").clicked()
                    && let Some(dir) = out.parent() {
                        open_path(dir);
                    }
                if ui.button("▶ Play file").clicked() {
                    open_path(out);
                }
            });
        }
    });
}

fn open_path(p: &std::path::Path) {
    crate::platform::open_path(p);
}

fn hms(s: f64) -> String {
    let s = s.max(0.0) as i64;
    format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

fn out_size(app: &App) -> (u32, u32) {
    let s = &app.project.settings;
    let target = RES[app.produce.res].1;
    if target == 0 {
        return (s.width & !1, s.height & !1);
    }
    // scale so the shorter side equals the target
    let short = s.width.min(s.height) as f64;
    let k = target as f64 / short;
    (((s.width as f64 * k).round() as u32) & !1, ((s.height as f64 * k).round() as u32) & !1)
}

fn range(app: &App) -> (f64, f64) {
    match (app.produce.range_work, app.project.work_area) {
        (true, Some(r)) => r,
        _ => (0.0, app.project.duration()),
    }
}

fn start_export(app: &mut App) {
    let mut path = PathBuf::from(app.produce.path.trim());
    if path.as_os_str().is_empty() {
        app.notify_err("Choose an output file");
        return;
    }
    if path.extension().is_none() {
        path = path.with_extension(app.produce.format.ext());
    }
    if let Some(dir) = path.parent()
        && !dir.as_os_str().is_empty() && !dir.exists()
            && let Err(e) = std::fs::create_dir_all(dir) {
                app.notify_err(format!("Cannot create folder: {e}"));
                return;
            }
    let (w, h) = out_size(app);
    let settings = ExportSettings {
        path: path.clone(),
        format: app.produce.format,
        width: w,
        height: h,
        quality: app.produce.quality,
        range: range(app),
        hw: app.produce.hw.unwrap_or(app.config.hw.encoder),
        embed_subs: app.produce.embed_subs,
        sidecar_subs: app.produce.sidecar_subs,
    };
    let loading = app.store.map.read().values().any(|d| d.audio_loading);
    if loading {
        app.notify_err("Audio is still being analysed; some audio may be missing from the export.");
    }
    app.produce.tex = None;
    // GPU mode: the frames are put together on the graphics card, as in playback
    let gpu = app.gpu.clone().filter(|_| app.config.hw.gpu_playback);
    app.produce.job = Some(export::start(std::sync::Arc::new(app.project.clone()), app.store.snapshot_audio(), settings, gpu));
}

/// Encoder picker: software, Auto, and the hardware encoders that work for
/// `codec` on this computer, with a note on what Auto / the choice resolves to.
pub fn hw_encoder_combo(ui: &mut egui::Ui, id: &str, codec: crate::hwaccel::Codec, cur: crate::hwaccel::HwEncoder, mut set: impl FnMut(crate::hwaccel::HwEncoder)) {
    use crate::hwaccel::{HwEncoder, available, probe_in_background, probed};
    probe_in_background();
    let avail = available(codec);
    egui::ComboBox::from_id_salt(id).width(260.0).selected_text(cur.label()).show_ui(ui, |ui| {
        for e in HwEncoder::ALL {
            let ok = matches!(e, HwEncoder::Off | HwEncoder::Auto) || avail.contains(&e);
            if ui.add_enabled(ok, egui::Button::selectable(cur == e, e.label())).on_disabled_hover_text("Not available on this computer").clicked() {
                set(e);
            }
        }
    });
    let note = if !probed() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
        "Checking which hardware encoders work…".to_string()
    } else {
        match cur {
            HwEncoder::Off => "Software encoding: slower, smallest files at a given quality".to_string(),
            HwEncoder::Auto => match avail.first() {
                Some(e) => format!("Uses {} (GPU)", e.short()),
                None => "No hardware encoder for this format here: software is used".to_string(),
            },
            e if avail.contains(&e) => format!("Encodes on the GPU with {}", e.short()),
            e => format!("{} isn't available here: software is used", e.short()),
        }
    };
    ui.label(RichText::new(note).small().color(theme::text_dim()));
}
