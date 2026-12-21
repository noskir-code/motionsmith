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
fn clip_envelope(p: &Project, c: &Clip, t: f64) -> f32 {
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
                let has_fx = c.audio_fx.iter().any(|f| f.enabled);
                let target: &mut Vec<f32> = if has_fx {
                    clip_buf.fill(0.0);
                    &mut clip_buf
                } else {
                    &mut track_buf
                };
                let br = buf.rate as f64;
                let mut i = 0;
                while i < frames {
                    let n = BLOCK.min(frames - i);
                    let tb = t0 + i as f64 * dt;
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
}

pub struct AudioEngine {
    pub shared: Arc<Mutex<Shared>>,
    stream: Option<cpal::Stream>,
    pub device_name: String,
    pub error: Option<String>,
}

impl AudioEngine {
    pub fn new() -> Self {
        let shared = Arc::new(Mutex::new(Shared {
            project: Arc::new(Project::default()),
            audio: HashMap::new(),
            playing: false,
            start_time: 0.0,
            frames_played: 0,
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
                let (project, audio_map, speed) = (shared_state.project.clone(), &shared_state.audio, shared_state.speed);
                shared_state.mixer.mix(&project, audio_map, t0, rate, speed, &mut buf);
                for (id, pk) in shared_state.mixer.track_peaks.iter() {
                    let e = shared_state.track_peaks.entry(*id).or_insert([0.0; 2]);
                    *e = [pk[0].max(e[0] * 0.85), pk[1].max(e[1] * 0.85)];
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
        s.mixer.reset();
        s.start_time = from;
        s.frames_played = 0;
        s.speed = speed;
        s.started_at = Instant::now();
        s.playing = true;
    }

    pub fn stop(&self) {
        self.shared.lock().playing = false;
    }

    /// Current playback position (audio clock, or wall clock without a device).
    pub fn position(&self) -> f64 {
        let s = self.shared.lock();
        if self.stream.is_some() {
            s.start_time + s.frames_played as f64 / s.rate as f64 * s.speed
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

    pub fn set_monitor_gain(&self, g: f32) {
        self.shared.lock().monitor_gain = g;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
