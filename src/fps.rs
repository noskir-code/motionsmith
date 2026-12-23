//! Playback frame-rate meter: how many frames reach the screen while
//! playing, how long each took to render, how many the project's frame rate
//! asked for and didn't get (dropped), and where they were made (GPU, CPU
//! or the timeline cache). Shown over the preview, and each playback is
//! written as one line to `playback.log` in the settings folder so runs can
//! be compared (GPU mode against CPU mode).

use std::collections::VecDeque;
use std::time::Instant;

/// Where a shown frame came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Gpu,
    Cpu,
    Cache,
}

#[derive(Default)]
pub struct PlaybackMeter {
    start: Option<Instant>,
    /// The project's frame rate × playback speed.
    target: f64,
    gpu_mode: bool,
    size: (usize, usize),
    /// When frames were shown (the last two seconds).
    recent: VecDeque<(Instant, f64)>,
    last: Option<Instant>,
    /// Gaps between shown frames and render times, this playback (ms).
    gaps: Vec<f64>,
    renders: Vec<f64>,
    counts: [u64; 3],
    /// The last playback, summed up.
    pub summary: Option<String>,
}

/// What the meter shows while playing.
pub struct Live {
    pub fps: f64,
    pub target: f64,
    /// The slowest 1 % of frame gaps, as a frame rate.
    pub low: f64,
    pub render_ms: f64,
    pub dropped: u64,
    pub gpu_share: f64,
    pub cpu_share: f64,
}

fn percentile(v: &[f64], q: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    s[((s.len() - 1) as f64 * q).round() as usize]
}

impl PlaybackMeter {
    pub fn begin(&mut self, target: f64, gpu_mode: bool, size: (usize, usize)) {
        *self = PlaybackMeter { start: Some(Instant::now()), target: target.max(1e-3), gpu_mode, size, summary: self.summary.take(), ..Default::default() };
    }

    /// A new frame reached the screen.
    pub fn frame(&mut self, render_ms: f64, src: Source, size: (usize, usize)) {
        if self.start.is_none() {
            return;
        }
        self.size = size;
        let now = Instant::now();
        if let Some(l) = self.last {
            self.gaps.push((now - l).as_secs_f64() * 1000.0);
        }
        self.last = Some(now);
        self.recent.push_back((now, render_ms));
        while self.recent.front().is_some_and(|(t, _)| (now - *t).as_secs_f64() > 2.0) {
            self.recent.pop_front();
        }
        if src != Source::Cache {
            self.renders.push(render_ms);
        }
        self.counts[src as usize] += 1;
    }

    fn shown(&self) -> u64 {
        self.counts.iter().sum()
    }

    fn dropped(&self) -> u64 {
        let Some(s) = self.start else { return 0 };
        let expected = (s.elapsed().as_secs_f64() * self.target).floor() as u64;
        expected.saturating_sub(self.shown())
    }

    pub fn live(&self) -> Option<Live> {
        self.start?;
        let n = self.recent.len();
        let fps = if n >= 2 {
            let span = (self.recent[n - 1].0 - self.recent[0].0).as_secs_f64();
            if span > 0.0 { (n - 1) as f64 / span } else { 0.0 }
        } else {
            0.0
        };
        let tail: Vec<f64> = self.gaps.iter().rev().take(240).copied().collect();
        let low = match percentile(&tail, 0.99) {
            g if g > 0.0 => 1000.0 / g,
            _ => 0.0,
        };
        let render_ms = if n > 0 { self.recent.iter().map(|r| r.1).sum::<f64>() / n as f64 } else { 0.0 };
        let total = self.shown().max(1) as f64;
        Some(Live { fps, target: self.target, low, render_ms, dropped: self.dropped(), gpu_share: self.counts[0] as f64 / total, cpu_share: self.counts[1] as f64 / total })
    }

    /// Playback stopped: sum it up (kept in `summary` and written to the log).
    pub fn end(&mut self) {
        let Some(start) = self.start.take() else { return };
        let secs = start.elapsed().as_secs_f64();
        let shown = self.shown();
        if secs < 0.5 || shown < 3 {
            return;
        }
        let expected = (secs * self.target).floor() as u64;
        let fps = shown as f64 / secs;
        let low = match percentile(&self.gaps, 0.99) {
            g if g > 0.0 => 1000.0 / g,
            _ => 0.0,
        };
        let total = shown as f64;
        let line = format!(
            "{} mode {}×{}: {:.1} fps of {:.2} ({:.0} %), 1 % low {:.1} fps, render {:.1} ms average / {:.1} ms 95th / {:.1} ms max, {} dropped of {}, frames {:.0} % GPU / {:.0} % CPU / {:.0} % cache, {:.1} s",
            if self.gpu_mode { "GPU" } else { "CPU" },
            self.size.0,
            self.size.1,
            fps,
            self.target,
            fps / self.target * 100.0,
            low,
            if self.renders.is_empty() { 0.0 } else { self.renders.iter().sum::<f64>() / self.renders.len() as f64 },
            percentile(&self.renders, 0.95),
            self.renders.iter().copied().fold(0.0, f64::max),
            expected.saturating_sub(shown),
            expected,
            self.counts[0] as f64 / total * 100.0,
            self.counts[1] as f64 / total * 100.0,
            self.counts[2] as f64 / total * 100.0,
            secs,
        );
        log(&line);
        self.summary = Some(line);
    }
}

/// Where playbacks are logged.
pub fn log_path() -> std::path::PathBuf {
    crate::config::config_dir().join("playback.log")
}

/// Append a line (with the date and time) to `playback.log`.
pub fn log(line: &str) {
    use std::io::Write;
    let path = log_path();
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    // UTC date and time (days to a civil date, H. Hinnant's method)
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + (m <= 2) as i64;
    let stamp = format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC", rem / 3600, rem / 60 % 60, rem % 60);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{stamp} {line}");
    }
}
