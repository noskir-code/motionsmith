//! Audio mixing (shared by playback and export) and the cpal playback engine,
//! which also provides the master clock during playback.

use crate::audio_fx::{self, AudioFx, AudioFxKind, FxState};
use crate::media::AudioBuffer;
use crate::model::*;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

pub type AudioMap = HashMap<Id, Arc<AudioBuffer>>;

/// Gain envelope of a clip at timeline time `t`, including fades and
/// transition crossfades. Returns 0 outside the clip's (extended) range.
pub(crate) fn clip_envelope(p: &Project, c: &Clip, t: f64) -> f32 {
    let mut g = 1.0f32;
    let local = t - c.start;
    // crossfade with previous clip (centred on cut)
    let prev = p.adjacent_prev(c);
    let mut in_ext = 0.0;
    if let (Some(tr), Some(pr)) = (&c.transition_in, prev) {
        let half = (tr.duration / 2.0).min(c.duration).min(pr.duration);
        in_ext = half;
        if local < half {
            let x = ((local + half) / (2.0 * half)).clamp(0.0, 1.0) as f32;
            g *= (x * std::f32::consts::FRAC_PI_2).sin();
        }
    } else if let Some(tr) = &c.transition_in {
        let d = tr.duration.min(c.duration);
        if local < d {
            g *= (local / d).clamp(0.0, 1.0) as f32;
        }
    }
    let next = p.adjacent_next(c);
    let mut out_ext = 0.0;
    if let Some(n) = next
        && let Some(tr) = &n.transition_in {
            let half = (tr.duration / 2.0).min(c.duration).min(n.duration);
            out_ext = half;
            let to_end = c.duration - local;
            if to_end < half {
                let x = ((half - to_end) / (2.0 * half)).clamp(0.0, 1.0) as f32;
                g *= (x * std::f32::consts::FRAC_PI_2).cos();
            }
        }
    if out_ext == 0.0
        && let Some(tr) = &c.transition_out {
            let d = tr.duration.min(c.duration);
            let to_end = c.duration - local;
            if to_end < d {
                g *= (to_end / d).clamp(0.0, 1.0) as f32;
            }
        }
    if local < -in_ext || local >= c.duration + out_ext {
        return 0.0;
    }
    if c.audio.fade_in > 0.0 && local < c.audio.fade_in {
        g *= (local / c.audio.fade_in).clamp(0.0, 1.0) as f32;
    }
    if c.audio.fade_out > 0.0 && c.duration - local < c.audio.fade_out {
        g *= ((c.duration - local) / c.audio.fade_out).clamp(0.0, 1.0) as f32;
    }
    let lc = local.clamp(0.0, c.duration);
    g * db_to_gain(c.audio.volume.eval(lc))
}

/// Stateful mixer: keeps audio-effect state (filters, reverb tails…) between
/// consecutive calls. States reset automatically when playback jumps.
#[derive(Default)]
pub struct Mixer {
    states: HashMap<(Id, usize), FxState>,
    /// Pitch shifters of clips with Pitch / Keep pitch.
    pitch: HashMap<Id, Box<crate::pitch::PitchShifter>>,
    expect: Option<f64>,
    clip_buf: Vec<f32>,
    track_buf: Vec<f32>,
    /// Peak level per audio track from the last call.
    pub track_peaks: HashMap<Id, [f32; 2]>,
}

impl Mixer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.states.clear();
        self.pitch.clear();
        self.expect = None;
    }

    fn run_chain(&mut self, owner: Id, chain: &[AudioFx], rate: u32, buf: &mut [f32]) {
        for (i, fx) in chain.iter().enumerate() {
            if !fx.enabled {
                continue;
            }
            let st = self.states.entry((owner, i)).or_insert_with(|| audio_fx::new_state(fx.kind, rate as f32));
            if !st.matches(fx.kind) {
                *st = audio_fx::new_state(fx.kind, rate as f32);
            }
            audio_fx::process(fx, st, rate as f32, buf);
        }
    }

    /// Mix the project's audio into `out` (stereo interleaved) starting at
    /// timeline time `t0`, at sample rate `rate`, advancing `speed` seconds of
    /// timeline per second of output.
    pub fn mix(&mut self, p: &Project, audio: &AudioMap, t0: f64, rate: u32, speed: f64, out: &mut [f32]) {
        out.fill(0.0);
        let frames = out.len() / 2;
        if frames == 0 || speed <= 0.0 {
            return;
        }
        let dt = speed / rate as f64;
        if let Some(e) = self.expect {
            if (e - t0).abs() > dt * 4.0 {
                self.reset();
            }
        }
        let t1 = t0 + frames as f64 * dt;
        self.expect = Some(t1);
        let any_solo = p.audio_tracks().any(|t| t.solo);
        const BLOCK: usize = 64;
        let mut track_buf = std::mem::take(&mut self.track_buf);
        let mut clip_buf = std::mem::take(&mut self.clip_buf);
        track_buf.resize(frames * 2, 0.0);
        clip_buf.resize(frames * 2, 0.0);
        self.track_peaks.clear();
        for track in p.audio_tracks() {
            if track.muted || (any_solo && !track.solo) {
                self.track_peaks.insert(track.id, [0.0; 2]);
                continue;
            }
            track_buf.fill(0.0);
            let mut any = false;
            for c in p.clips.iter().filter(|c| c.track == track.id) {
                if c.disabled || c.audio.muted {
                    continue;
                }
                let Some(mid) = c.media_id() else { continue };
                let Some(buf) = audio.get(&mid) else { continue };
                // generous range check including crossfade extensions
                let ext = c.transition_in.as_ref().map(|t| t.duration).unwrap_or(0.0) + 5.0;
                if c.end() + ext < t0 || c.start - ext > t1 {
                    continue;
                }
                any = true;
                let ratio = c.pitch_ratio();
                let shift = (ratio - 1.0).abs() > 1e-4;
                let has_fx = c.audio_fx.iter().any(|f| f.enabled) || shift;
                let target: &mut Vec<f32> = if has_fx {
                    clip_buf.fill(0.0);
                    &mut clip_buf
                } else {
                    &mut track_buf
                };
                let br = buf.rate as f64;
                // look-ahead repair tools delay their output: feed them early
                let lead = if has_fx { (crate::audio_repair::chain_latency(&c.audio_fx) + if shift { crate::pitch::LATENCY } else { 0 }) as f64 * dt } else { 0.0 };
                let mut i = 0;
                while i < frames {
                    let n = BLOCK.min(frames - i);
                    let tb = t0 + i as f64 * dt + lead;
                    let tm = tb + n as f64 * dt * 0.5;
                    let env = clip_envelope(p, c, tm);
                    if env > 0.0 {
                        let local = (tm - c.start).clamp(0.0, c.duration);
                        let pan = (c.audio.pan.eval(local) / 100.0).clamp(-1.0, 1.0);
                        let gl = env * (1.0 - pan).min(1.0);
                        let gr = env * (1.0 + pan).min(1.0);
                        for k in 0..n {
                            let t = tb + k as f64 * dt;
                            let st = c.source_time(t);
                            if st < 0.0 {
                                continue;
                            }
                            let (l, r) = buf.sample(st * br);
                            target[(i + k) * 2] += l * gl;
                            target[(i + k) * 2 + 1] += r * gr;
                        }
                    }
                    i += n;
                }
                if has_fx {
                    if shift {
                        self.pitch.entry(c.id).or_default().process(&mut clip_buf, ratio, 1.0);
                    }
                    self.run_chain(c.id, &c.audio_fx, rate, &mut clip_buf);
                    for (d, s) in track_buf.iter_mut().zip(clip_buf.iter()) {
                        *d += *s;
                    }
                }
            }
            if any || track.audio_fx.iter().any(|f| f.enabled && matches!(f.kind, AudioFxKind::Reverb | AudioFxKind::Echo)) {
                self.run_chain(track.id, &track.audio_fx, rate, &mut track_buf);
            }
            let tg = db_to_gain(track.volume_db);
            let tpan = (track.pan / 100.0).clamp(-1.0, 1.0);
            let (gl, gr) = (tg * (1.0 - tpan).min(1.0), tg * (1.0 + tpan).min(1.0));
            let mut pk = [0f32; 2];
            for (o, s) in out.chunks_exact_mut(2).zip(track_buf.chunks_exact(2)) {
                let (l, r) = (s[0] * gl, s[1] * gr);
                pk[0] = pk[0].max(l.abs());
                pk[1] = pk[1].max(r.abs());
                o[0] += l;
                o[1] += r;
            }
            self.track_peaks.insert(track.id, pk);
        }
        self.track_buf = track_buf;
        self.clip_buf = clip_buf;
        let mg = db_to_gain(p.master_volume_db);
        for s in out.iter_mut() {
            // soft clip
            let v = *s * mg;
            *s = if v.abs() <= 0.9 { v } else { v.signum() * (0.9 + (1.0 - (-(v.abs() - 0.9) * 10.0).exp()) * 0.1) };
        }
    }
}

/// One-shot mix with a fresh mixer (no effect state carried over).
#[cfg(test)]
pub fn mix(p: &Project, audio: &AudioMap, t0: f64, rate: u32, speed: f64, out: &mut [f32]) {
    Mixer::new().mix(p, audio, t0, rate, speed, out);
}

// ------------------------------------------------------------------ engine

pub struct Shared {
    pub project: Arc<Project>,
    pub audio: AudioMap,
    pub playing: bool,
    pub start_time: f64,
    pub frames_played: u64,
    /// When the device last asked for audio and how many frames it took:
    /// the clock moves smoothly between callbacks instead of in buffer-sized steps.
    pub last_cb: Option<(Instant, u64)>,
    /// The playback clock handed to the picture: (when, seconds played, last
    /// value returned). Follows the wall clock and leans toward the audio clock.
    pub clock: Option<(Instant, f64, f64)>,
    pub rate: u32,
    pub speed: f64,
    pub started_at: Instant,
    pub peak: [f32; 2],
    pub mix_buf: Vec<f32>,
    pub mixer: Mixer,
    /// Monitor (preview) volume multiplier — not part of the project mix.
    pub monitor_gain: f32,
    pub track_peaks: HashMap<Id, [f32; 2]>,
    /// Audio scrubbing: timeline position of the current grain and frames left.
    pub scrub_pos: f64,
    pub scrub_left: usize,
    pub scrub_len: usize,
    /// Library preview ("audition"): a buffer at the output rate and the next frame.
    pub audition: Option<(Arc<crate::media::AudioBuffer>, usize)>,
    /// Timeline audio cache: block keys of the project as it is now…
    pub cached_keys: Option<Arc<crate::timeline_cache::AudioKeys>>,
    /// …and the blocks loaded so far (block → key, samples).
    pub cached_blocks: HashMap<i64, (u64, Arc<Vec<f32>>)>,
    /// The last buffer came from the cache.
    pub played_cached: bool,
}

impl Shared {
    /// Fill `out` (stereo) from the audio cache, if every sample it needs is
    /// loaded and still matches the project.
    fn from_cache(&self, t0: f64, rate: u32, out: &mut [f32]) -> bool {
        use crate::timeline_cache::{AUDIO_SEG, AudioKeys};
        let Some(keys) = &self.cached_keys else { return false };
        if keys.rate != rate || self.speed != 1.0 || t0 < 0.0 {
            return false;
        }
        let frames = out.len() / 2;
        let t1 = t0 + frames as f64 / rate as f64;
        let (b0, b1) = (AudioKeys::block_of(t0), AudioKeys::block_of(t1));
        let ok = (b0..=b1).all(|b| match (self.cached_blocks.get(&b), keys.key(b)) {
            (Some((k, _)), Some(want)) => *k == want,
            // past the end of the timeline: silence
            (None, None) => b > 0,
            _ => false,
        });
        if !ok {
            return false;
        }
        let per = (AUDIO_SEG * rate as f64).round() as i64;
        let first = (t0 * rate as f64).round() as i64;
        for i in 0..frames {
            let n = first + i as i64;
            let (b, off) = (n.div_euclid(per), n.rem_euclid(per) as usize);
            let (l, r) = self.cached_blocks.get(&b).and_then(|(_, d)| d.get(off * 2..off * 2 + 2)).map(|v| (v[0], v[1])).unwrap_or((0.0, 0.0));
            out[i * 2] = l;
            out[i * 2 + 1] = r;
        }
        true
    }
}

pub struct AudioEngine {
    pub shared: Arc<Mutex<Shared>>,
    stream: Option<cpal::Stream>,
    pub device_name: String,
    pub error: Option<String>,
}

/// Seconds of audio played. The device takes audio in buffers (often 10–20 ms),
/// so `frames_played` jumps a buffer at a time; between callbacks, count on
/// from the start of the last buffer with the wall clock (at most one buffer),
/// so the playhead lands on every video frame even at 120 fps. Continuous:
/// just before a callback it reaches what the callback sets it to.
fn smooth_clock(frames_played: u64, last_cb: Option<(f64, u64)>, rate: u32) -> f64 {
    let rate = rate.max(1) as f64;
    match last_cb {
        Some((since, n)) => frames_played.saturating_sub(n) as f64 / rate + since.clamp(0.0, n as f64 / rate),
        None => frames_played as f64 / rate,
    }
}

/// The clock the picture follows. The device takes buffers unevenly (two at
/// once, then a late one), so even the smoothed audio clock jumps by a buffer
/// now and then, skipping a frame at high frame rates. This one runs on the
/// wall clock and leans toward the audio clock (time constant 150 ms), and
/// never goes back unless it is more than 50 ms off, when it snaps to it.
/// `prev` = (seconds since the last call, clock value then, value returned then);
/// returns (clock value, value to show).
fn slew_clock(prev: Option<(f64, f64, f64)>, raw: f64) -> (f64, f64) {
    let Some((dt, v, out)) = prev else { return (raw, raw) };
    let predicted = v + dt.max(0.0);
    let err = raw - predicted;
    if err.abs() > 0.05 {
        return (raw, raw);
    }
    let k = 1.0 - (-dt.max(0.0) / 0.15).exp();
    let v = predicted + err * k;
    (v, v.max(out))
}

impl AudioEngine {
    pub fn new() -> Self {
        let shared = Arc::new(Mutex::new(Shared {
            project: Arc::new(Project::default()),
            audio: HashMap::new(),
            playing: false,
            start_time: 0.0,
            frames_played: 0,
            last_cb: None,
            clock: None,
            rate: 48000,
            speed: 1.0,
            started_at: Instant::now(),
            peak: [0.0; 2],
            mix_buf: Vec::new(),
            mixer: Mixer::new(),
            monitor_gain: 1.0,
            track_peaks: HashMap::new(),
            scrub_pos: 0.0,
            scrub_left: 0,
            scrub_len: 0,
            audition: None,
            cached_keys: None,
            cached_blocks: HashMap::new(),
            played_cached: false,
        }));
        let mut eng = Self { shared, stream: None, device_name: "none".into(), error: None };
        if let Err(e) = eng.open() {
            eprintln!("audio output unavailable: {e}");
            eng.error = Some(e.to_string());
        }
        eng
    }

    fn open(&mut self) -> anyhow::Result<()> {
        let host = cpal::default_host();
        let device = host.default_output_device().ok_or_else(|| anyhow::anyhow!("no output device"))?;
        self.device_name = device.id().map(|d| d.to_string()).unwrap_or_else(|_| "default".into());
        let supported = device.default_output_config()?;
        let fmt = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();
        self.shared.lock().rate = config.sample_rate;
        let stream = match fmt {
            cpal::SampleFormat::F32 => self.build::<f32>(&device, &config)?,
            cpal::SampleFormat::I16 => self.build::<i16>(&device, &config)?,
            cpal::SampleFormat::U16 => self.build::<u16>(&device, &config)?,
            cpal::SampleFormat::I32 => self.build::<i32>(&device, &config)?,
            cpal::SampleFormat::F64 => self.build::<f64>(&device, &config)?,
            other => anyhow::bail!("unsupported sample format {other}"),
        };
        stream.play()?;
        self.stream = Some(stream);
        Ok(())
    }

    fn build<T>(&self, device: &cpal::Device, config: &cpal::StreamConfig) -> anyhow::Result<cpal::Stream>
    where
        T: cpal::SizedSample + cpal::FromSample<f32>,
    {
        let shared = self.shared.clone();
        let channels = config.channels as usize;
        let stream = device.build_output_stream(
            *config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                let frames = data.len() / channels.max(1);
                let mut s = shared.lock();
                if !s.playing && s.audition.is_some() {
                    let g = s.monitor_gain;
                    let (buf, pos) = s.audition.as_mut().unwrap();
                    let mut pk = [0f32; 2];
                    for frame in data.chunks_mut(channels) {
                        let (l, r) = match buf.data.get(*pos * 2..*pos * 2 + 2) {
                            Some(v) => (v[0] * g, v[1] * g),
                            None => (0.0, 0.0),
                        };
                        *pos += 1;
                        pk = [pk[0].max(l.abs()), pk[1].max(r.abs())];
                        for (c, d) in frame.iter_mut().enumerate() {
                            let v = match (channels, c) {
                                (1, _) => (l + r) * 0.5,
                                (_, 0) => l,
                                (_, 1) => r,
                                _ => 0.0,
                            };
                            *d = T::from_sample(v);
                        }
                    }
                    if *pos >= buf.frames() {
                        s.audition = None;
                    }
                    s.peak = [pk[0].max(s.peak[0] * 0.85), pk[1].max(s.peak[1] * 0.85)];
                    return;
                }
                if !s.playing && s.scrub_left > 0 {
                    // short "grain" at the scrub position, with a smooth envelope
                    let rate = s.rate;
                    let n = frames.min(s.scrub_left);
                    let mut buf = std::mem::take(&mut s.mix_buf);
                    buf.resize(frames * 2, 0.0);
                    let st = &mut *s;
                    let project = st.project.clone();
                    st.mixer.mix(&project, &st.audio, st.scrub_pos, rate, 1.0, &mut buf[..n * 2]);
                    buf[n * 2..].fill(0.0);
                    let (len, done) = (st.scrub_len.max(1), st.scrub_len - st.scrub_left);
                    let fade = (rate as usize / 200).max(1); // 5 ms
                    for i in 0..n {
                        let k = done + i;
                        let env = (k as f32 / fade as f32).min(1.0) * ((len - k) as f32 / (fade * 2) as f32).min(1.0);
                        buf[i * 2] *= env * st.monitor_gain;
                        buf[i * 2 + 1] *= env * st.monitor_gain;
                    }
                    for (i, frame) in data.chunks_mut(channels).enumerate() {
                        let (l, r) = (buf[i * 2], buf[i * 2 + 1]);
                        for (c, d) in frame.iter_mut().enumerate() {
                            let v = match (channels, c) {
                                (1, _) => (l + r) * 0.5,
                                (_, 0) => l,
                                (_, 1) => r,
                                _ => 0.0,
                            };
                            *d = T::from_sample(v);
                        }
                    }
                    st.scrub_pos += n as f64 / rate as f64;
                    st.scrub_left -= n;
                    st.mix_buf = buf;
                    return;
                }
                if !s.playing {
                    for d in data.iter_mut() {
                        *d = T::from_sample(0.0f32);
                    }
                    s.peak = [s.peak[0] * 0.9, s.peak[1] * 0.9];
                    for v in s.track_peaks.values_mut() {
                        *v = [v[0] * 0.9, v[1] * 0.9];
                    }
                    return;
                }
                let rate = s.rate;
                let t0 = s.start_time + s.frames_played as f64 / rate as f64 * s.speed;
                let mut buf = std::mem::take(&mut s.mix_buf);
                buf.resize(frames * 2, 0.0);
                let shared_state = &mut *s;
                // the cached mix when it's there, else mix live
                shared_state.played_cached = shared_state.from_cache(t0, rate, &mut buf);
                if shared_state.played_cached {
                    for v in shared_state.track_peaks.values_mut() {
                        *v = [v[0] * 0.9, v[1] * 0.9];
                    }
                } else {
                    let (project, audio_map, speed) = (shared_state.project.clone(), &shared_state.audio, shared_state.speed);
                    shared_state.mixer.mix(&project, audio_map, t0, rate, speed, &mut buf);
                    for (id, pk) in shared_state.mixer.track_peaks.iter() {
                        let e = shared_state.track_peaks.entry(*id).or_insert([0.0; 2]);
                        *e = [pk[0].max(e[0] * 0.85), pk[1].max(e[1] * 0.85)];
                    }
                }
                let mg = shared_state.monitor_gain;
                for v in buf.iter_mut() {
                    *v *= mg;
                }
                let mut pk = [0f32; 2];
                for (i, frame) in data.chunks_mut(channels).enumerate() {
                    let l = buf[i * 2];
                    let r = buf[i * 2 + 1];
                    pk[0] = pk[0].max(l.abs());
                    pk[1] = pk[1].max(r.abs());
                    for (c, d) in frame.iter_mut().enumerate() {
                        let v = match (channels, c) {
                            (1, _) => (l + r) * 0.5,
                            (_, 0) => l,
                            (_, 1) => r,
                            _ => 0.0,
                        };
                        *d = T::from_sample(v);
                    }
                }
                s.peak = [pk[0].max(s.peak[0] * 0.85), pk[1].max(s.peak[1] * 0.85)];
                s.frames_played += frames as u64;
                s.last_cb = Some((Instant::now(), frames as u64));
                s.mix_buf = buf;
            },
            |err: cpal::Error| eprintln!("audio stream error: {err}"),
            None,
        )?;
        Ok(stream)
    }

    pub fn has_device(&self) -> bool {
        self.stream.is_some()
    }

    pub fn play(&self, from: f64, speed: f64) {
        let mut s = self.shared.lock();
        s.audition = None;
        s.mixer.reset();
        s.start_time = from;
        s.frames_played = 0;
        s.last_cb = None;
        s.clock = None;
        s.speed = speed;
        s.started_at = Instant::now();
        s.playing = true;
    }

    pub fn stop(&self) {
        self.shared.lock().playing = false;
    }

    /// Current playback position (audio clock, or wall clock without a device).
    pub fn position(&self) -> f64 {
        let mut s = self.shared.lock();
        if self.stream.is_some() {
            let raw = smooth_clock(s.frames_played, s.last_cb.map(|(at, n)| (at.elapsed().as_secs_f64(), n)), s.rate);
            let now = Instant::now();
            let (v, out) = slew_clock(s.clock.map(|(at, v, out)| ((now - at).as_secs_f64(), v, out)), raw);
            s.clock = Some((now, v, out));
            s.start_time + out * s.speed
        } else {
            s.start_time + s.started_at.elapsed().as_secs_f64() * s.speed
        }
    }

    pub fn set_project(&self, p: Arc<Project>) {
        self.shared.lock().project = p;
    }

    pub fn set_audio(&self, a: AudioMap) {
        self.shared.lock().audio = a;
    }

    pub fn peaks(&self) -> [f32; 2] {
        self.shared.lock().peak
    }

    pub fn track_peak(&self, id: Id) -> [f32; 2] {
        self.shared.lock().track_peaks.get(&id).copied().unwrap_or([0.0; 2])
    }

    /// Play a short audio "grain" at timeline time `t` (for scrubbing).
    pub fn scrub(&self, t: f64, grain_ms: f32) {
        let mut s = self.shared.lock();
        if s.playing {
            return;
        }
        let len = (s.rate as f32 * grain_ms / 1000.0) as usize;
        s.scrub_pos = t.max(0.0);
        s.scrub_len = len;
        s.scrub_left = len;
    }

    /// Play a sound outside the project (library preview) from `from` seconds.
    /// The buffer must be at the output rate (see [`Self::rate`]).
    pub fn audition(&self, buf: Arc<crate::media::AudioBuffer>, from: f64) {
        let mut s = self.shared.lock();
        let pos = (from.max(0.0) * buf.rate as f64) as usize;
        s.audition = Some((buf, pos));
    }

    pub fn stop_audition(&self) {
        self.shared.lock().audition = None;
    }

    /// Position of the running audition in seconds.
    pub fn audition_pos(&self) -> Option<f64> {
        let s = self.shared.lock();
        s.audition.as_ref().map(|(b, p)| *p as f64 / b.rate.max(1) as f64)
    }

    pub fn rate(&self) -> u32 {
        self.shared.lock().rate
    }

    pub fn set_monitor_gain(&self, g: f32) {
        self.shared.lock().monitor_gain = g;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_clock_rides_over_uneven_audio_callbacks() {
        // 512-frame buffers, but the device takes them in bursts (two at once,
        // then a gap): read at 180 Hz, a 120 fps playhead still shows every frame
        let (rate, n) = (48_000u32, 512u64);
        let buf = n as f64 / rate as f64;
        let mut calls: Vec<f64> = Vec::new();
        let mut t = 0.0;
        while t < 4.0 {
            calls.push(t);
            if (calls.len() / 7) % 2 == 0 && calls.len() % 7 == 3 {
                calls.push(t + 0.0003); // a burst
                t += 2.0 * buf;
            } else {
                t += buf;
            }
        }
        let mut clock = None;
        let mut frames = std::collections::BTreeSet::new();
        let mut prev_out = 0.0;
        let mut worst = 0.0f64;
        for i in 0..(3.5 * 180.0) as usize {
            let now = i as f64 / 180.0;
            let done = calls.iter().filter(|c| **c <= now).count() as u64;
            let last = calls.iter().copied().filter(|c| *c <= now).last().unwrap();
            let raw = smooth_clock(done * n, Some((now - last, n)), rate);
            let (v, out) = slew_clock(clock.map(|(at, v, o): (f64, f64, f64)| (now - at, v, o)), raw);
            clock = Some((now, v, out));
            assert!(out >= prev_out);
            prev_out = out;
            if now > 0.5 {
                worst = worst.max((out - raw).abs());
                frames.insert((out * 120.0).floor() as i64);
            }
        }
        let (lo, hi) = (*frames.first().unwrap(), *frames.last().unwrap());
        assert_eq!(frames.len() as i64, hi - lo + 1, "a 120 fps frame was skipped");
        assert!(worst < 0.02, "{worst} s away from the audio");
        // far off (a seek, a stall): snap
        assert_eq!(slew_clock(Some((0.01, 1.0, 1.0)), 2.0), (2.0, 2.0));
    }

    #[test]
    fn playback_clock_is_smooth_between_audio_callbacks() {
        // 1024-frame buffers at 48 kHz (21 ms): sampled every 2 ms, a 120 fps
        // playhead must step through every frame, never back and never by two
        let (rate, n) = (48_000u32, 1024u64);
        let buf = n as f64 / rate as f64;
        let mut prev = 0.0;
        let mut frames = std::collections::BTreeSet::new();
        for i in 0..2000 {
            let now = i as f64 * 0.002;
            let calls = (now / buf).floor() as u64 + 1;
            let since = now - (calls - 1) as f64 * buf;
            let t = smooth_clock(calls * n, Some((since, n)), rate);
            assert!(t >= prev - 1e-9, "clock went back at {now}");
            assert!((t - now).abs() < 1e-6, "{t} vs {now}");
            prev = t;
            frames.insert((t * 120.0).floor() as i64);
        }
        let (lo, hi) = (*frames.first().unwrap(), *frames.last().unwrap());
        assert_eq!(frames.len() as i64, hi - lo + 1, "a 120 fps frame was skipped");
        // late callback: never more than one buffer past what was played
        assert!((smooth_clock(2 * n, Some((1.0, n)), rate) - 2.0 * buf).abs() < 1e-9);
        assert_eq!(smooth_clock(n, None, rate), buf);
    }

    #[test]
    fn mixes_clip_audio_with_gain() {
        let mut p = Project::default();
        let a = p.tracks.iter().find(|t| t.kind == TrackKind::Audio).unwrap().id;
        let mid = 42;
        p.media.push(MediaItem {
            id: mid,
            path: "x.wav".into(),
            name: "x".into(),
            kind: MediaKind::Audio,
            duration: 1.0,
            width: 0,
            height: 0,
            fps: 0.0,
            has_video: false,
            has_audio: true,
            audio_rate: 1000,
            audio_channels: 2,
            codec: String::new(),
        });
        let mut c = Clip::new(a, "a", ClipSource::Media(mid), 0.0, 1.0);
        c.audio.volume = crate::keyframe::Anim::new(-6.0206);
        p.clips.push(c);
        let mut map = AudioMap::new();
        map.insert(mid, Arc::new(AudioBuffer { rate: 1000, data: vec![0.5; 2000] }));
        let mut out = vec![0.0; 200];
        mix(&p, &map, 0.2, 1000, 1.0, &mut out);
        assert!((out[10] - 0.25).abs() < 0.01, "{}", out[10]);
        // outside the clip it's silent
        mix(&p, &map, 2.0, 1000, 1.0, &mut out);
        assert_eq!(out[10], 0.0);
    }

    /// Speed 2× sounds an octave higher unless *Keep pitch* is on; the Pitch
    /// setting shifts without changing speed. Checked through the real mixer
    /// (with latency compensation).
    #[test]
    fn pitch_and_keep_pitch() {
        let rate = 48000u32;
        let mut p = Project::default();
        let a = p.tracks.iter().find(|t| t.kind == TrackKind::Audio).unwrap().id;
        let mid = 7;
        p.media.push(MediaItem {
            id: mid,
            path: "t.wav".into(),
            name: "t".into(),
            kind: MediaKind::Audio,
            duration: 8.0,
            width: 0,
            height: 0,
            fps: 0.0,
            has_video: false,
            has_audio: true,
            audio_rate: rate,
            audio_channels: 2,
            codec: String::new(),
        });
        let tone: Vec<f32> = (0..rate as usize * 8).flat_map(|i| {
            let v = (i as f32 / rate as f32 * 300.0 * std::f32::consts::TAU).sin() * 0.4;
            [v, v]
        }).collect();
        let mut map = AudioMap::new();
        map.insert(mid, Arc::new(AudioBuffer { rate, data: tone }));
        let freq = |p: &Project| {
            let mut m = Mixer::new();
            let mut out = vec![0.0; rate as usize]; // 0.5 s, mixed in blocks like playback
            for (i, chunk) in out.chunks_mut(2048).enumerate() {
                m.mix(p, &map, 1.0 + (i * 1024) as f64 / rate as f64, rate, 1.0, chunk);
            }
            let l: Vec<f32> = out.chunks_exact(2).map(|c| c[0]).collect();
            l.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count() as f32 * rate as f32 / l.len() as f32
        };
        let mut c = Clip::new(a, "t", ClipSource::Media(mid), 0.0, 4.0);
        c.speed = 2.0;
        c.audio.keep_pitch = false;
        p.clips = vec![c.clone()];
        let f = freq(&p);
        assert!((f - 600.0).abs() < 12.0, "tape-style speed-up: {f}");
        c.audio.keep_pitch = true;
        p.clips = vec![c.clone()];
        let f = freq(&p);
        assert!((f - 300.0).abs() < 8.0, "pitch kept at 2x: {f}");
        c.speed = 1.0;
        c.audio.pitch = -12.0;
        p.clips = vec![c.clone()];
        let f = freq(&p);
        assert!((f - 150.0).abs() < 5.0, "an octave down: {f}");
    }
}
