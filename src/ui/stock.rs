//! Stock room: search free online libraries (Pexels, Pixabay, public-domain
//! works via Openverse), preview results in the Monitor, and download them
//! straight into the project. Sites without an API (Mixkit, Public Work) open
//! in the browser, and their downloads can be imported from here in one click.

use super::library::{Payload, fit_rect};
use super::{App, theme, widgets};
use crate::model::{Id, TrackKind};
use crate::stock::{self, Item, Kind, Orientation, Page, Provider, Query};
use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui::{self, Color32, RichText, TextureHandle, pos2, vec2};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

enum Thumb {
    Loading,
    Ready(TextureHandle, f32),
    Failed,
}

pub struct Download {
    pub item: Item,
    pub progress: Arc<AtomicU32>,
    rx: Receiver<Result<PathBuf, String>>,
    place: Option<(Id, f64)>,
}

pub struct StockState {
    pub provider: Option<Provider>,
    pub kind: Kind,
    pub query: String,
    pub orientation: Orientation,
    pub allow_attribution: bool,
    pub items: Vec<Item>,
    pub total: u64,
    page: u32,
    searching: Option<(Receiver<Result<Page, String>>, bool)>,
    pub error: Option<String>,
    thumbs: HashMap<String, Thumb>,
    thumb_jobs: Option<Sender<(String, egui::Context, Sender<(String, Option<egui::ColorImage>)>)>>,
    thumb_tx: Sender<(String, Option<egui::ColorImage>)>,
    thumb_rx: Receiver<(String, Option<egui::ColorImage>)>,
    pub downloads: Vec<Download>,
    show_keys: bool,
    recent: Option<Vec<(PathBuf, std::time::SystemTime)>>,
}

impl Default for StockState {
    fn default() -> Self {
        let (thumb_tx, thumb_rx) = unbounded();
        Self {
            provider: None,
            kind: Kind::Video,
            query: String::new(),
            orientation: Orientation::Any,
            allow_attribution: false,
            items: Vec::new(),
            total: 0,
            page: 1,
            searching: None,
            error: None,
            thumbs: HashMap::new(),
            thumb_jobs: None,
            thumb_tx,
            thumb_rx,
            downloads: Vec::new(),
            show_keys: false,
            recent: None,
        }
    }
}

pub fn open_url(url: &str) {
    crate::platform::open_url(url);
}

fn key_for(app: &App, p: Provider) -> String {
    match p {
        Provider::Pexels => app.config.stock.pexels_key.clone(),
        Provider::Pixabay => app.config.stock.pixabay_key.clone(),
        Provider::Openverse => String::new(),
    }
}

fn needs_key(app: &App, p: Provider) -> bool {
    p.key_url().is_some() && key_for(app, p).trim().is_empty()
}

/// Start a search (page 1) or load the next page.
pub fn search(app: &mut App, ctx: &egui::Context, more: bool) {
    let Some(provider) = app.stock.provider else { return };
    if needs_key(app, provider) {
        app.stock.error = None;
        app.stock.show_keys = true;
        return;
    }
    let st = &mut app.stock;
    if !provider.kinds().contains(&st.kind) {
        st.kind = provider.kinds()[0];
    }
    st.page = if more { st.page + 1 } else { 1 };
    let q = Query {
        provider: Some(provider),
        kind: Some(st.kind),
        text: st.query.clone(),
        page: st.page,
        key: key_for(app, provider),
        orientation: app.stock.orientation,
        allow_attribution: app.stock.allow_attribution,
    };
    let (tx, rx) = unbounded();
    let c = ctx.clone();
    std::thread::spawn(move || {
        let _ = tx.send(stock::search(&q).map_err(|e| format!("{e:#}")));
        c.request_repaint();
    });
    app.stock.searching = Some((rx, more));
    app.stock.error = None;
    if !more {
        app.lib_preview = None;
    }
}

fn request_thumb(st: &mut StockState, ctx: &egui::Context, url: &str) {
    if url.is_empty() || st.thumbs.contains_key(url) {
        return;
    }
    st.thumbs.insert(url.to_string(), Thumb::Loading);
    let jobs = st.thumb_jobs.get_or_insert_with(|| {
        let (tx, rx) = unbounded::<(String, egui::Context, Sender<(String, Option<egui::ColorImage>)>)>();
        for _ in 0..6 {
            let rx = rx.clone();
            std::thread::spawn(move || {
                while let Ok((url, ctx, done)) = rx.recv() {
                    let img = load_thumb(&url);
                    let _ = done.send((url, img));
                    ctx.request_repaint();
                }
            });
        }
        tx
    });
    let _ = jobs.send((url.to_string(), ctx.clone(), st.thumb_tx.clone()));
}

fn url_hash(url: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut h);
    h.finish()
}

fn load_thumb(url: &str) -> Option<egui::ColorImage> {
    let dir = stock::cache_dir();
    let path = dir.join(format!("thumb-{:016x}", url_hash(url)));
    if !path.exists() {
        let bytes = stock::fetch(url).ok()?;
        std::fs::create_dir_all(&dir).ok()?;
        std::fs::write(&path, bytes).ok()?;
    }
    let (w, h, px) = stock::decode_thumb(&path, 360)?;
    Some(egui::ColorImage::from_rgba_unmultiplied([w, h], &px))
}

/// Cached copy of an item's preview file (downloads it when needed).
pub fn preview_file(item: &Item, progress: &dyn Fn(f32)) -> Result<PathBuf, String> {
    let url = if item.preview.is_empty() { &item.download } else { &item.preview };
    let path = stock::cache_dir().join(format!("preview-{:016x}.{}", url_hash(url), if item.kind == Kind::Photo { "img" } else { &item.ext }));
    if !path.exists() {
        stock::download(url, &path, 400 << 20, progress).map_err(|e| format!("{e:#}"))?;
    }
    Ok(path)
}

/// Where downloads are saved.
pub fn download_dir(app: &App) -> PathBuf {
    if let Some(d) = &app.config.stock.folder {
        return d.clone();
    }
    if let Some(dir) = app.path.as_ref().and_then(|p| p.parent()) {
        return dir.join("Stock media");
    }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let videos = home.join("Videos");
    let base = if videos.is_dir() { videos } else { home };
    // keep using a folder made by versions spelled "MotionSmith" (case-sensitive file systems)
    let old = base.join("MotionSmith Stock");
    if old.is_dir() { old } else { base.join("Motionsmith Stock") }
}

/// Track + time for "add at playhead" of an item of this kind.
fn place_for(app: &App, kind: Kind) -> Option<(Id, f64)> {
    let want = if kind == Kind::Audio { TrackKind::Audio } else { TrackKind::Video };
    let track = app
        .selected_tracks
        .iter()
        .copied()
        .find(|id| app.project.track(*id).map(|t| t.kind == want).unwrap_or(false))
        .or_else(|| app.project.tracks.iter().find(|t| t.kind == want).map(|t| t.id))?;
    Some((track, app.playhead))
}

/// Download item `i` (full quality) and import it; `place` puts it on the
/// timeline as well. `at_playhead` picks the place automatically.
pub fn fetch(app: &mut App, ctx: &egui::Context, i: usize, place: Option<(Id, f64)>, at_playhead: bool) {
    let Some(item) = app.stock.items.get(i).cloned() else { return };
    let place = place.or_else(|| if at_playhead { place_for(app, item.kind) } else { None });
    if app.stock.downloads.iter().any(|d| d.item == item) {
        app.notify(format!("“{}” is already downloading", item.title));
        return;
    }
    let dir = download_dir(app);
    let dest = dir.join(item.file_name());
    let progress = Arc::new(AtomicU32::new(0));
    let (tx, rx) = unbounded();
    let (p2, c, it) = (progress.clone(), ctx.clone(), item.clone());
    std::thread::spawn(move || {
        let r = if dest.exists() {
            Ok(dest.clone())
        } else {
            stock::download(&it.download, &dest, 4 << 30, &|f| {
                p2.store(f.to_bits(), Ordering::Relaxed);
                c.request_repaint_after(std::time::Duration::from_millis(100));
            })
            .map(|_| dest.clone())
            .map_err(|e| format!("{e:#}"))
        };
        if r.is_ok() {
            stock::add_credit(&dir, &it, &dest);
        }
        let _ = tx.send(r);
        c.request_repaint();
    });
    app.notify(format!("Downloading “{}” from {}…", item.title, item.provider.label()));
    app.stock.downloads.push(Download { item, progress, rx, place });
}

/// Called every frame: finish searches, thumbnails and downloads.
pub fn poll(app: &mut App, ctx: &egui::Context) {
    if let Some((rx, more)) = &app.stock.searching {
        if let Ok(r) = rx.try_recv() {
            let more = *more;
            app.stock.searching = None;
            match r {
                Ok(page) => {
                    if !more {
                        app.stock.items.clear();
                    }
                    for it in page.items {
                        if !app.stock.items.contains(&it) {
                            app.stock.items.push(it);
                        }
                    }
                    app.stock.total = page.total;
                }
                Err(e) => app.stock.error = Some(e),
            }
        }
    }
    while let Ok((url, img)) = app.stock.thumb_rx.try_recv() {
        let t = match img {
            Some(ci) => {
                let aspect = ci.resolution()[0] as f32 / ci.resolution()[1].max(1) as f32;
                Thumb::Ready(ctx.load_texture(format!("stock-{url}"), ci, egui::TextureOptions::LINEAR), aspect)
            }
            None => Thumb::Failed,
        };
        app.stock.thumbs.insert(url, t);
    }
    let mut done = Vec::new();
    app.stock.downloads.retain(|d| match d.rx.try_recv() {
        Ok(r) => {
            done.push((d.item.clone(), d.place, r));
            false
        }
        Err(_) => true,
    });
    for (item, place, r) in done {
        match r {
            Ok(path) => {
                app.notify(format!("Downloaded “{}” → {}", item.title, path.display()));
                if app.mode == super::Mode::Launcher {
                    app.mode = super::Mode::Edit;
                }
                app.proxies.stock_files.insert(path.clone());
                app.import(path, place);
            }
            Err(e) => app.notify_err(format!("Download of “{}” failed: {e}", item.title)),
        }
    }
}


pub fn room(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    if app.stock.provider.is_none() {
        // start with a library that works without a key, unless one is set
        let p = if !app.config.stock.pexels_key.is_empty() {
            Provider::Pexels
        } else if !app.config.stock.pixabay_key.is_empty() {
            Provider::Pixabay
        } else {
            Provider::Openverse
        };
        app.stock.provider = Some(p);
        app.stock.kind = p.kinds()[0];
        search(app, &ctx, false);
    }
    let provider = app.stock.provider.unwrap_or(Provider::Openverse);

    ui.horizontal(|ui| {
        ui.label(RichText::new("Stock Media").size(16.0).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.menu_button("More…", |ui| {
                ui.label(RichText::new("Sites without a public API: download in your browser, then import below.").small().color(theme::text_dim()));
                if ui.button("Mixkit (free videos, music, sound effects)…").clicked() {
                    open_url("https://mixkit.co/");
                    ui.close();
                }
                if ui.button("Public Work (public-domain images)…").clicked() {
                    open_url("https://public.work/");
                    ui.close();
                }
                for p in Provider::ALL {
                    if ui.button(format!("{} website…", if p == Provider::Openverse { "Openverse" } else { p.label() })).clicked() {
                        open_url(p.site());
                        ui.close();
                    }
                }
                ui.separator();
                if ui.button("📂 Import from Downloads…").clicked() {
                    app.stock.recent = Some(stock::recent_downloads(30));
                    ui.close();
                }
                if ui.button("API keys & download folder…").clicked() {
                    app.stock.show_keys = true;
                    ui.close();
                }
            });
        });
    });

    // provider chips
    ui.horizontal_wrapped(|ui| {
        for p in Provider::ALL {
            let label = if needs_key(app, p) { format!("{} ⚠", p.label()) } else { p.label().to_string() };
            if widgets::tab(ui, provider == p, &label).on_hover_text(p.about()).clicked() && provider != p {
                app.stock.provider = Some(p);
                if !p.kinds().contains(&app.stock.kind) {
                    app.stock.kind = p.kinds()[0];
                }
                app.stock.items.clear();
                search(app, &ctx, false);
            }
        }
    });
    // media type + filters
    ui.horizontal_wrapped(|ui| {
        for k in provider.kinds() {
            if widgets::tab(ui, app.stock.kind == *k, k.label()).clicked() && app.stock.kind != *k {
                app.stock.kind = *k;
                app.stock.items.clear();
                search(app, &ctx, false);
            }
        }
        if app.stock.kind != Kind::Audio && !(provider == Provider::Pixabay && app.stock.kind == Kind::Video) {
            let before = app.stock.orientation;
            egui::ComboBox::from_id_salt("stock-orient").width(96.0).selected_text(app.stock.orientation.label()).show_ui(ui, |ui| {
                for o in Orientation::ALL {
                    ui.selectable_value(&mut app.stock.orientation, o, o.label());
                }
            });
            if before != app.stock.orientation {
                search(app, &ctx, false);
            }
        }
        if provider == Provider::Openverse
            && ui
                .checkbox(&mut app.stock.allow_attribution, "Include CC BY")
                .on_hover_text("Also show works that are free to use but need a credit (CC BY / BY-SA). Credits are saved to CREDITS.txt next to the downloads.")
                .changed()
        {
            search(app, &ctx, false);
        }
    });
    // search box
    ui.horizontal(|ui| {
        let hint = match app.stock.kind {
            Kind::Audio => "🔍 Search music & sounds (e.g. rain, piano, whoosh)",
            Kind::Video => "🔍 Search videos (e.g. city night, ocean)",
            Kind::Photo => "🔍 Search photos",
        };
        let w = (ui.available_width() - 70.0).max(80.0);
        let r = ui.add(egui::TextEdit::singleline(&mut app.stock.query).hint_text(hint).desired_width(w));
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if ui.add_enabled(app.stock.searching.is_none(), egui::Button::new("Search")).clicked() || enter {
            search(app, &ctx, false);
        }
    });

    if app.stock.show_keys || needs_key(app, provider) {
        keys_box(app, ui, provider, &ctx);
    }
    if let Some(list) = app.stock.recent.clone() {
        recent_box(app, ui, &list);
    }

    // status
    ui.horizontal(|ui| {
        if app.stock.searching.is_some() {
            ui.spinner();
            ui.label(RichText::new("Searching…").color(theme::text_dim()));
        } else if let Some(e) = &app.stock.error {
            ui.label(RichText::new(format!("⚠ {e}")).color(theme::ORANGE));
        } else if !app.stock.items.is_empty() {
            ui.label(RichText::new(format!("{} results · click to preview, double-click or drag to add", app.stock.total)).small().color(theme::text_dim()));
        }
    });
    downloads_box(app, ui);
    ui.separator();

    // results
    let mut fetch_req: Option<(usize, bool)> = None;
    let mut more = false;
    egui::ScrollArea::vertical().id_salt("stock-results").auto_shrink([false, false]).show(ui, |ui| {
        if app.stock.items.is_empty() && app.stock.searching.is_none() && app.stock.error.is_none() && !needs_key(app, provider) {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| ui.label(RichText::new("No results — try other words.").color(theme::text_dim())));
        }
        let urls: Vec<String> = app.stock.items.iter().map(|i| i.thumb.clone()).collect();
        for u in &urls {
            request_thumb(&mut app.stock, &ctx, u);
        }
        ui.horizontal_wrapped(|ui| {
            for (i, it) in app.stock.items.iter().enumerate() {
                let sub = match it.kind {
                    Kind::Video | Kind::Audio if it.duration > 0.0 => super::widgets::fmt_dur(it.duration, app.project.settings.fps()),
                    Kind::Photo if it.width >= 3840 => "4K+".to_string(),
                    _ => String::new(),
                };
                let thumb = app.stock.thumbs.get(&it.thumb);
                let downloading = app.stock.downloads.iter().any(|d| d.item == *it);
                let resp = super::library::tile(ui, egui::Id::unique(("stock", it.provider, it.id.as_str())), Payload::Stock(i), false, &it.title, (!sub.is_empty()).then_some(sub.as_str()), |p, r| {
                    match thumb {
                        Some(Thumb::Ready(tex, a)) => {
                            p.image(tex.id(), fit_rect(r, *a), egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                        }
                        Some(Thumb::Loading) => {
                            p.text(r.center(), egui::Align2::CENTER_CENTER, "…", egui::FontId::proportional(20.0), theme::text_dim());
                        }
                        _ => {
                            let icon = match it.kind {
                                Kind::Audio => "🎵",
                                Kind::Video => "🎞",
                                Kind::Photo => "🖼",
                            };
                            p.text(r.center(), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(26.0), theme::text_dim());
                        }
                    }
                    if downloading {
                        p.rect_filled(r, 4.0, Color32::from_black_alpha(140));
                        p.text(r.center(), egui::Align2::CENTER_CENTER, "⬇", egui::FontId::proportional(22.0), Color32::WHITE);
                    }
                    if it.kind == Kind::Video {
                        p.text(r.left_top() + vec2(5.0, 3.0), egui::Align2::LEFT_TOP, "▶", egui::FontId::proportional(11.0), Color32::WHITE);
                    }
                });
                let resp = resp.on_hover_text(format!(
                    "{}\n{}{}{}\nLicence: {}",
                    it.title,
                    if it.author.is_empty() { String::new() } else { format!("by {} · ", it.author) },
                    it.provider.label(),
                    if it.width > 0 { format!(" · {}×{}", it.width, it.height) } else { String::new() },
                    it.license
                ));
                if resp.double_clicked() {
                    fetch_req = Some((i, true));
                }
                resp.context_menu(|ui| {
                    if ui.button("⬇ Download & add at playhead").clicked() {
                        fetch_req = Some((i, true));
                        ui.close();
                    }
                    if ui.button("⬇ Download to the library").clicked() {
                        fetch_req = Some((i, false));
                        ui.close();
                    }
                    if !it.page.is_empty() && ui.button("Open web page…").clicked() {
                        open_url(&it.page);
                        ui.close();
                    }
                    if ui.button("Copy credit").clicked() {
                        ui.ctx().copy_text(it.credit());
                        ui.close();
                    }
                });
            }
        });
        if !app.stock.items.is_empty() && (app.stock.items.len() as u64) < app.stock.total {
            ui.add_space(6.0);
            ui.vertical_centered(|ui| {
                if app.stock.searching.is_some() {
                    ui.spinner();
                } else if ui.button("Load more").clicked() {
                    more = true;
                }
            });
        }
        ui.add_space(6.0);
        ui.label(RichText::new(provider.about()).small().color(theme::text_dim()));
    });
    if let Some((i, at_playhead)) = fetch_req {
        fetch(app, &ctx, i, None, at_playhead);
    }
    if more {
        search(app, &ctx, true);
    }
}

fn keys_box(app: &mut App, ui: &mut egui::Ui, provider: Provider, ctx: &egui::Context) {
    egui::Frame::group(ui.style()).fill(theme::bg2()).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("API keys").strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if app.stock.show_keys && ui.small_button("✖").clicked() {
                    app.stock.show_keys = false;
                }
            });
        });
        if needs_key(app, provider) {
            ui.label(format!("{} needs a free API key. Create a free account, copy your key and paste it here.", provider.label()));
        }
        ui.label(RichText::new("Keys are stored in your Motionsmith settings file. Only your searches and the key are sent to the service.").small().color(theme::text_dim()));
        let mut search_now = false;
        for p in [Provider::Pexels, Provider::Pixabay] {
            ui.horizontal(|ui| {
                ui.label(format!("{:8}", p.label()));
                let key = match p {
                    Provider::Pexels => &mut app.config.stock.pexels_key,
                    _ => &mut app.config.stock.pixabay_key,
                };
                let r = ui.add(egui::TextEdit::singleline(key).password(true).hint_text("paste key").desired_width(170.0));
                if r.lost_focus() && !key.trim().is_empty() && p == provider {
                    search_now = true;
                }
                if let Some(u) = p.key_url()
                    && ui.small_button("Get a free key…").clicked()
                {
                    open_url(u);
                }
            });
        }
        ui.horizontal(|ui| {
            let dir = download_dir(app);
            ui.label("Save to:");
            ui.label(RichText::new(dir.display().to_string()).small().monospace()).on_hover_text("Default: a “Stock media” folder next to the project file");
        });
        ui.horizontal(|ui| {
            if ui.small_button("Change folder…").clicked()
                && let Some(d) = rfd::FileDialog::new().set_title("Folder for stock downloads").pick_folder()
            {
                app.config.stock.folder = Some(d);
            }
            if app.config.stock.folder.is_some() && ui.small_button("Use the default").clicked() {
                app.config.stock.folder = None;
            }
            if ui.small_button("Open folder").clicked() {
                let d = download_dir(app);
                let _ = std::fs::create_dir_all(&d);
                open_url(&d.display().to_string());
            }
        });
        if search_now {
            app.config.save();
            search(app, ctx, false);
        }
    });
}

fn recent_box(app: &mut App, ui: &mut egui::Ui, list: &[(PathBuf, std::time::SystemTime)]) {
    egui::Frame::group(ui.style()).fill(theme::bg2()).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("📂 Recent downloads").strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("✖").clicked() {
                    app.stock.recent = None;
                }
                if ui.small_button("Refresh").clicked() {
                    app.stock.recent = Some(stock::recent_downloads(30));
                }
            });
        });
        if list.is_empty() {
            ui.label(RichText::new("No media files in your Downloads folder.").color(theme::text_dim()));
        }
        egui::ScrollArea::vertical().id_salt("stock-recent").max_height(140.0).show(ui, |ui| {
            for (p, t) in list {
                ui.horizontal(|ui| {
                    let in_project = app.project.media.iter().any(|m| m.path == *p);
                    if ui.add_enabled(!in_project, egui::Button::new(if in_project { "✔" } else { "Import" }).small()).clicked() {
                        app.import(p.clone(), None);
                    }
                    let age = t.elapsed().map(|d| d.as_secs()).unwrap_or(0);
                    let age = if age < 3600 { format!("{} min ago", age / 60) } else if age < 86400 { format!("{} h ago", age / 3600) } else { format!("{} d ago", age / 86400) };
                    ui.label(file_name(p)).on_hover_text(p.display().to_string());
                    ui.label(RichText::new(age).small().color(theme::text_dim()));
                });
            }
        });
    });
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default()
}

fn downloads_box(app: &mut App, ui: &mut egui::Ui) {
    for d in &app.stock.downloads {
        let f = f32::from_bits(d.progress.load(Ordering::Relaxed));
        ui.horizontal(|ui| {
            ui.label(RichText::new("⬇").color(theme::accent()));
            let bar = if f >= 0.0 { egui::ProgressBar::new(f).show_percentage() } else { egui::ProgressBar::new(0.0).animate(true) };
            ui.add(bar.desired_width(120.0).desired_height(12.0));
            ui.label(RichText::new(&d.item.title).small()).on_hover_text(d.item.download.as_str());
        });
    }
}
