//! Timeline cache in the editor: the toolbar buttons (cache on/off, cache
//! now, delete), the automatic cache that runs a moment after each change,
//! the loading bar, the green (picture) and blue (sound) bands on the ruler,
//! the cached-frame lookup the Monitor uses and the loading of cached sound
//! blocks for playback.

use super::App;
use crate::timeline_cache::{AudioKeys, CacheJob, KeyCtx, TimelineCache};
use eframe::egui::{self, Color32, Rect, RichText, pos2};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Quiet time after an edit (or after playback) before the automatic cache starts.
const AUTO_DELAY: Duration = Duration::from_millis(750);

pub struct TCacheState {
    cache: Option<Arc<TimelineCache>>,
    pub job: Option<CacheJob>,
    /// Keys for the current project state: (version, size, keys).
    keys: Option<(u64, (usize, usize), Arc<KeyCtx>)>,
    /// Project version last seen, and since when nothing changed.
    seen: u64,
    idle_since: Instant,
    /// The project state the automatic cache last ran for (not again until it changes).
    auto_ran: Option<(u64, (usize, usize), PathBuf)>,
    /// Audio block keys for the current project state: (version, keys).
    akeys: Option<(u64, Arc<AudioKeys>)>,
    /// Audio blocks being read from disk.
    loading: Arc<parking_lot::Mutex<std::collections::HashSet<u64>>>,
}

impl Default for TCacheState {
    fn default() -> Self {
        Self { cache: None, job: None, keys: None, seen: u64::MAX, idle_since: Instant::now(), auto_ran: None, akeys: None, loading: Arc::default() }
    }
}

/// Cache frame size for the project.
fn size(app: &App) -> (usize, usize) {
    app.config.tcache.size.dims(app.project.settings.width, app.project.settings.height)
}

/// The project's cache folder, opened (and re-opened when the project moves).
pub fn cache(app: &mut App) -> Arc<TimelineCache> {
    let dir = crate::timeline_cache::dir_for(app.path.as_deref());
    match &app.tcache.cache {
        Some(c) if c.dir == dir => c.clone(),
        _ => {
            app.tcache.job = None;
            app.tcache.keys = None;
            app.tcache.akeys = None;
            app.audio.shared.lock().cached_blocks.clear();
            let c = Arc::new(TimelineCache::open(dir));
            app.tcache.cache = Some(c.clone());
            c
        }
    }
}

/// Segment keys for the project as it is now.
fn keys(app: &mut App) -> Arc<KeyCtx> {
    let size = size(app);
    match &app.tcache.keys {
        Some((v, s, k)) if *v == app.version && *s == size => k.clone(),
        _ => {
            let k = Arc::new(KeyCtx::new(&app.project, size));
            app.tcache.keys = Some((app.version, size, k.clone()));
            k
        }
    }
}

/// Audio block keys for the project as it is now.
fn audio_keys(app: &mut App) -> Arc<AudioKeys> {
    let rate = app.audio.rate();
    match &app.tcache.akeys {
        Some((v, k)) if *v == app.version && k.rate == rate => k.clone(),
        _ => {
            let k = Arc::new(AudioKeys::new(&app.project, rate));
            app.tcache.akeys = Some((app.version, k.clone()));
            k
        }
    }
}

/// The frames to cache: the In/Out range, or the whole timeline.
fn range(app: &App) -> (i64, i64) {
    let s = &app.project.settings;
    let (a, b) = app.project.work_area.filter(|(a, b)| b > a).unwrap_or((0.0, app.project.duration()));
    (s.frame_of(a + 1e-6), s.frame_of(b - 1e-6) + 1)
}

pub fn is_running(app: &App) -> bool {
    app.tcache.job.as_ref().map(|j| !j.is_finished()).unwrap_or(false)
}

fn is_auto_running(app: &App) -> bool {
    app.tcache.job.as_ref().map(|j| j.auto && !j.is_finished()).unwrap_or(false)
}

fn launch(app: &mut App, range: (i64, i64), auto: bool) {
    let cache = cache(app);
    let ctx = app.egui_ctx.clone();
    let device = app.config.hw.cache_device;
    let focus = app.project.settings.frame_of(app.playhead + 1e-6);
    let audio = Some((app.store.snapshot_audio(), app.audio.rate()));
    app.tcache.job = Some(CacheJob::start(app.project.clone(), cache, size(app), range, auto, device, app.gpu.clone(), focus, audio, move || ctx.request_repaint()));
}

/// Render the missing segments of the In/Out range (or the whole timeline) now.
pub fn start(app: &mut App) {
    if is_auto_running(app) {
        app.tcache.job = None; // replaced by the run asked for
    }
    if is_running(app) {
        return;
    }
    let (a, b) = range(app);
    if b <= a {
        app.notify_err("Nothing to cache: the timeline is empty");
        return;
    }
    launch(app, (a, b), false);
}

pub fn cancel(app: &mut App) {
    if is_running(app) {
        let auto = is_auto_running(app);
        app.tcache.job = None;
        if !auto {
            app.notify("Timeline caching stopped — the parts done so far are kept");
        }
    }
}

/// Delete the cache folder so the next run renders everything again.
pub fn delete(app: &mut App) {
    app.tcache.job = None;
    // the automatic cache waits for the next change before filling it again
    app.tcache.auto_ran = Some(auto_state(app));
    let c = cache(app);
    match c.clear() {
        Ok(()) => app.notify(format!("Deleted the timeline cache ({})", c.dir.display())),
        Err(e) => app.notify_err(format!("Couldn't delete the timeline cache: {e:#}")),
    }
}

/// Turn the cache on or off (playback from the cache and the automatic cache).
pub fn set_enabled(app: &mut App, on: bool) {
    app.config.tcache.enabled = on;
    if !on {
        cancel(app);
    }
    app.tcache.idle_since = Instant::now();
    app.last_req = 0; // show the live / cached picture right away
}

fn auto_state(app: &App) -> (u64, (usize, usize), PathBuf) {
    (app.version, size(app), crate::timeline_cache::dir_for(app.path.as_deref()))
}

/// Report finished runs and start the automatic cache once the project
/// has been left alone for a moment.
pub fn poll(app: &mut App) {
    poll_audio(app);
    // edits: stop an automatic run working on an old state, wait for quiet
    if app.tcache.seen != app.version {
        app.tcache.seen = app.version;
        app.tcache.idle_since = Instant::now();
        if is_auto_running(app) {
            app.tcache.job = None;
        }
    }
    // playback gets the processor: stop the automatic run, resume afterwards
    if app.playing {
        app.tcache.idle_since = Instant::now();
        if is_auto_running(app) {
            app.tcache.job = None;
            app.tcache.auto_ran = None;
        }
    }
    if let Some(job) = &app.tcache.job
        && job.is_finished()
    {
        let (done, total) = job.progress();
        let (secs, auto) = (job.started.elapsed().as_secs_f64(), job.auto);
        let err = job.error.lock().clone();
        app.tcache.job = None;
        match err {
            Some(e) => app.notify_err(format!("Timeline cache failed: {e}")),
            None if auto => {}
            None if total == 0 => app.notify("Timeline cache: everything was already cached"),
            None => app.notify(format!("Timeline cache: {done} frames rendered in {secs:.1} s")),
        }
    }
    let prefs = &app.config.tcache;
    if !prefs.enabled || !prefs.auto || app.tcache.job.is_some() || app.playing {
        return;
    }
    let state = auto_state(app);
    if app.tcache.auto_ran.as_ref() == Some(&state) {
        return;
    }
    let quiet = app.tcache.idle_since.elapsed();
    if quiet < AUTO_DELAY {
        // wake up when the quiet time is over
        app.egui_ctx.request_repaint_after(AUTO_DELAY - quiet + Duration::from_millis(20));
        return;
    }
    app.tcache.auto_ran = Some(state);
    let frames = keys(app).frames;
    if frames > 0 {
        launch(app, (0, frames), true);
    }
}

/// Hand the audio engine the cached sound around the playhead: blocks are
/// read from disk in the background a few seconds ahead and dropped behind.
fn poll_audio(app: &mut App) {
    if !app.config.tcache.enabled {
        let mut s = app.audio.shared.lock();
        s.cached_keys = None;
        s.cached_blocks.clear();
        return;
    }
    let cache = cache(app);
    if cache.audio_len() == 0 {
        let mut s = app.audio.shared.lock();
        s.cached_keys = None;
        s.cached_blocks.clear();
        return;
    }
    let keys = audio_keys(app);
    let cur = AudioKeys::block_of(app.playhead);
    let mut want = Vec::new();
    {
        let mut s = app.audio.shared.lock();
        if !s.cached_keys.as_ref().map(|k| Arc::ptr_eq(k, &keys)).unwrap_or(false) {
            s.cached_keys = Some(keys.clone());
        }
        // keep a little behind (scrubbing back) and well ahead
        s.cached_blocks.retain(|b, (k, _)| (cur - 2..=cur + 6).contains(b) && keys.key(*b) == Some(*k));
        for b in cur.max(0)..=cur + 3 {
            if let Some(k) = keys.key(b)
                && cache.has_audio(k)
                && !s.cached_blocks.contains_key(&b)
            {
                want.push((b, k));
            }
        }
    }
    for (b, k) in want {
        if !app.tcache.loading.lock().insert(k) {
            continue;
        }
        let (path, rate, shared, loading) = (cache.audio_path(k), keys.rate, app.audio.shared.clone(), app.tcache.loading.clone());
        std::thread::Builder::new()
            .name("audio-cache-read".into())
            .spawn(move || {
                if let Ok(buf) = crate::media::decode_audio(&path, rate) {
                    shared.lock().cached_blocks.insert(b, (k, Arc::new(buf.data)));
                }
                loading.lock().remove(&k);
            })
            .ok();
    }
}

/// A cached frame for the Monitor (segment video and time inside it), when
/// there is one good enough for the requested size.
pub fn lookup(app: &mut App, frame: i64, h: usize) -> Option<(PathBuf, f64)> {
    if !app.config.tcache.enabled {
        return None;
    }
    let cache = cache(app);
    if cache.len() == 0 {
        return None;
    }
    let (_, ch) = size(app);
    if (ch as f32) < h as f32 * 0.75 && !app.playing {
        return None;
    }
    cache.locate(&keys(app), frame)
}

/// Progress of a running cache: (fraction, label, details).
fn progress(app: &App) -> Option<(f32, String, String)> {
    let job = app.tcache.job.as_ref().filter(|j| !j.is_finished())?;
    let (done, total) = job.progress();
    let what = if job.auto { "Auto-caching the timeline" } else { "Caching the timeline" };
    if total == 0 {
        return Some((0.0, "Checking the cache…".into(), "Looking for parts that are already cached".into()));
    }
    let f = done as f32 / total as f32;
    let el = job.started.elapsed().as_secs_f64();
    let eta = if done > 0 { format!(" · {:.0} s left", el / done as f64 * (total - done) as f64) } else { String::new() };
    Some((f, format!("{what} {:.0}%{eta}", f * 100.0), format!("{done} of {total} frames")))
}

/// The cache buttons in the timeline toolbar: cache on/off, create now (its
/// percentage while caching: click to stop) and delete.
pub fn toolbar(app: &mut App, ui: &mut egui::Ui) {
    let on = app.config.tcache.enabled;
    let green = Color32::from_rgb(120, 220, 130);
    let tip = match (on, app.config.tcache.auto) {
        (true, true) => "Timeline cache ON: cached parts play in the Monitor and the timeline is cached automatically a moment after each change. Click to turn it off.",
        (true, false) => "Timeline cache ON: cached parts play in the Monitor (automatic caching is off in Preferences ▸ Performance). Click to turn it off.",
        (false, _) => "Timeline cache OFF: the Monitor always renders live and nothing is cached automatically. Click to turn it on.",
    };
    let label = RichText::new(if on { "⚡ Cache" } else { "⚡ Off" }).size(13.0);
    let mut t = on;
    if ui.toggle_value(&mut t, if on { label.color(green) } else { label }).on_hover_text(tip).changed() {
        set_enabled(app, t);
    }
    if let Some((f, label, detail)) = progress(app) {
        let b = egui::Button::new(RichText::new(format!("⟳ {:.0}%", f * 100.0)).size(13.0).color(green)).frame(false);
        if ui.add(b).on_hover_text(format!("{label} ({detail}). Click to stop — the parts done so far are kept.")).clicked() {
            cancel(app);
        }
    } else if ui
        .add(egui::Button::new(RichText::new("⟳").size(15.0)).frame(false))
        .on_hover_text("Create the timeline cache now (In/Out range, or the whole timeline) (Ctrl+Enter)")
        .clicked()
    {
        start(app);
    }
    let has = { let c = cache(app); c.len() + c.audio_len() > 0 };
    if ui
        .add_enabled(has || is_running(app), egui::Button::new(RichText::new("⌫").size(15.0)).frame(false))
        .on_hover_text("Delete the timeline cache (the .mscache folder next to the project)")
        .on_disabled_hover_text("No timeline cache to delete")
        .clicked()
    {
        delete(app);
    }
}

/// The loading bar in the status bar while caching.
pub fn status(app: &mut App, ui: &mut egui::Ui) {
    let Some((f, label, detail)) = progress(app) else { return };
    ui.add(egui::ProgressBar::new(f).desired_width(260.0).text(RichText::new(label).size(11.0)).animate(true)).on_hover_text(detail);
    if ui.small_button("✖").on_hover_text("Stop caching (the parts done so far are kept)").clicked() {
        cancel(app);
    }
}

/// Green band on the ruler where the timeline is cached.
pub fn ruler_band(app: &mut App, p: &egui::Painter, ruler: Rect, x_of: impl Fn(f64) -> f32) {
    if !app.config.tcache.enabled {
        return;
    }
    let cache = cache(app);
    if cache.len() == 0 && cache.audio_len() == 0 {
        return;
    }
    let akeys = audio_keys(app);
    let blue = Color32::from_rgb(80, 150, 240);
    for b in 0..akeys.blocks() {
        if !akeys.key(b).map(|k| cache.has_audio(k)).unwrap_or(false) {
            continue;
        }
        let t0 = b as f64 * crate::timeline_cache::AUDIO_SEG;
        let (a, e) = (x_of(t0).max(ruler.min.x), x_of((t0 + crate::timeline_cache::AUDIO_SEG).min(app.project.duration())).min(ruler.max.x));
        if e > a {
            p.rect_filled(Rect::from_min_max(pos2(a, ruler.max.y - 5.0), pos2(e, ruler.max.y - 3.0)), 0.0, blue);
        }
    }
    let keys = keys(app);
    let s = &app.project.settings;
    let green = Color32::from_rgb(70, 200, 90);
    for seg in 0..keys.segments() {
        if !cache.has(keys.segment_key(seg)) {
            continue;
        }
        let r = keys.segment_frames(seg);
        let (a, b) = (x_of(s.time_of(r.start)).max(ruler.min.x), x_of(s.time_of(r.end)).min(ruler.max.x));
        if b > a {
            p.rect_filled(Rect::from_min_max(pos2(a, ruler.max.y - 3.0), pos2(b, ruler.max.y)), 0.0, green);
        }
    }
}
