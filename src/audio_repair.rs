//! Audio repair tools (dialogue clean-up): spectral voice de-noise,
//! de-reverb, de-hum, de-click, de-clip and de-ess. They run in real time
//! inside the mixer; tools that need look-ahead report their latency so the
//! mixer can read the source early and keep picture and sound in sync.

use crate::audio_fx::AudioFxKind;
use std::collections::VecDeque;

const N: usize = 1024;
const HOP: usize = 256;

/// Latency in samples introduced by an effect.
pub fn latency(kind: AudioFxKind) -> usize {
    match kind {
        // a sample written into the last hop of a frame leaves the
        // overlap-add buffer four hops (one window) later
        AudioFxKind::DeNoise | AudioFxKind::DeReverb => N,
        AudioFxKind::DeClick => CLICK_DELAY,
        AudioFxKind::DeClip => CLIP_DELAY,
        AudioFxKind::RNNoise => crate::rnnoise::LATENCY,
        AudioFxKind::PitchShift => crate::pitch::LATENCY,
        _ => 0,
    }
}

/// Total latency of the enabled effects in a chain.
pub fn chain_latency(chain: &[crate::audio_fx::AudioFx]) -> usize {
    chain.iter().filter(|f| f.enabled).map(|f| latency(f.kind)).sum()
}

// ------------------------------------------------------------------ FFT

#[derive(Clone, Copy, Default)]
struct C {
    re: f32,
    im: f32,
}

struct Fft {
    tw: Vec<C>,
    rev: Vec<usize>,
}

impl Fft {
    fn new(n: usize) -> Self {
        let bits = n.trailing_zeros();
        let rev = (0..n).map(|i| i.reverse_bits() >> (usize::BITS - bits)).collect();
        let tw = (0..n / 2)
            .map(|k| {
                let a = -std::f32::consts::TAU * k as f32 / n as f32;
                C { re: a.cos(), im: a.sin() }
            })
            .collect();
        Self { tw, rev }
    }

    /// In-place FFT; `inverse` computes the unscaled inverse.
    fn run(&self, x: &mut [C], inverse: bool) {
        let n = x.len();
        for i in 0..n {
            let j = self.rev[i];
            if j > i {
                x.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= n {
            let step = n / len;
            for s in (0..n).step_by(len) {
                for k in 0..len / 2 {
                    let mut w = self.tw[k * step];
                    if inverse {
                        w.im = -w.im;
                    }
                    let a = x[s + k];
                    let b = x[s + k + len / 2];
                    let t = C { re: b.re * w.re - b.im * w.im, im: b.re * w.im + b.im * w.re };
                    x[s + k] = C { re: a.re + t.re, im: a.im + t.im };
                    x[s + k + len / 2] = C { re: a.re - t.re, im: a.im - t.im };
                }
            }
            len *= 2;
        }
    }
}

// ------------------------------------------------------------------ spectral engine

/// Streaming STFT with overlap-add (sqrt-Hann windows, 75 % overlap).
struct Stft {
    inp: Vec<f32>,
    out: Vec<f32>,
    cnt: usize,
    win: Vec<f32>,
    buf: Vec<C>,
}

impl Stft {
    fn new() -> Self {
        let win = (0..N).map(|i| (0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / N as f32).cos()).sqrt()).collect();
        Self { inp: vec![0.0; N], out: vec![0.0; N], cnt: 0, win, buf: vec![C::default(); N] }
    }

    /// Push one sample, get one (delayed) sample. `f` modifies a spectrum frame.
    #[inline]
    fn push(&mut self, x: f32, fft: &Fft, f: &mut impl FnMut(&mut [C])) -> f32 {
        self.inp[N - HOP + self.cnt] = x;
        let y = self.out[self.cnt];
        self.cnt += 1;
        if self.cnt == HOP {
            self.cnt = 0;
            for i in 0..N {
                self.buf[i] = C { re: self.inp[i] * self.win[i], im: 0.0 };
            }
            fft.run(&mut self.buf, false);
            f(&mut self.buf);
            // keep the spectrum conjugate-symmetric so the output is real
            for k in 1..N / 2 {
                let c = self.buf[k];
                self.buf[N - k] = C { re: c.re, im: -c.im };
            }
            fft.run(&mut self.buf, true);
            // sqrt-Hann² at 75 % overlap sums to 2
            let norm = 1.0 / (N as f32 * 2.0);
            self.out.copy_within(HOP.., 0);
            for v in &mut self.out[N - HOP..] {
                *v = 0.0;
            }
            for i in 0..N {
                self.out[i] += self.buf[i].re * self.win[i] * norm;
            }
            self.inp.copy_within(HOP.., 0);
        }
        y
    }
}

struct SpectralState {
    fft: Fft,
    stft: [Stft; 2],
    /// Smoothed power, noise floor estimate, smoothed gain (per channel, per bin).
    pow: [Vec<f32>; 2],
    noise: [Vec<f32>; 2],
    /// Slowly smoothed power used for the noise-floor tracker.
    slow: [Vec<f32>; 2],
    gain: [Vec<f32>; 2],
    /// Power history for de-reverb.
    hist: [VecDeque<Vec<f32>>; 2],
    frames: [u64; 2],
}

impl SpectralState {
    fn new() -> Self {
        let b = N / 2 + 1;
        Self {
            fft: Fft::new(N),
            stft: [Stft::new(), Stft::new()],
            pow: [vec![0.0; b], vec![0.0; b]],
            noise: [vec![f32::MAX; b], vec![f32::MAX; b]],
            slow: [vec![0.0; b], vec![0.0; b]],
            gain: [vec![1.0; b], vec![1.0; b]],
            hist: [VecDeque::new(), VecDeque::new()],
            frames: [0; 2],
        }
    }
}

// ------------------------------------------------------------------ time-domain helpers

#[derive(Clone, Copy, Default)]
struct Notch {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: [f32; 2],
    z2: [f32; 2],
}

impl Notch {
    fn notch(fs: f32, f: f32, q: f32) -> Self {
        let w0 = std::f32::consts::TAU * f.min(fs * 0.45) / fs;
        let (sn, cs) = w0.sin_cos();
        let alpha = sn / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self { b0: 1.0 / a0, b1: -2.0 * cs / a0, b2: 1.0 / a0, a1: -2.0 * cs / a0, a2: (1.0 - alpha) / a0, ..Default::default() }
    }
    fn highpass(fs: f32, f: f32) -> Self {
        let w0 = std::f32::consts::TAU * f.min(fs * 0.45) / fs;
        let (sn, cs) = w0.sin_cos();
        let alpha = sn / (2.0 * 0.707);
        let a0 = 1.0 + alpha;
        Self { b0: (1.0 + cs) / 2.0 / a0, b1: -(1.0 + cs) / a0, b2: (1.0 + cs) / 2.0 / a0, a1: -2.0 * cs / a0, a2: (1.0 - alpha) / a0, ..Default::default() }
    }
    #[inline]
    fn run(&mut self, ch: usize, x: f32) -> f32 {
        let y = self.b0 * x + self.z1[ch];
        self.z1[ch] = self.b1 * x - self.a1 * y + self.z2[ch];
        self.z2[ch] = self.b2 * x - self.a2 * y;
        y
    }
}

const CLICK_DELAY: usize = 64;
const CLICK_MAX: usize = 40;
const CLIP_DELAY: usize = 256;
const CLIP_MAX: usize = 200;

/// Look-ahead line used by de-click / de-clip: samples wait here so a bad
/// span can be rebuilt from good samples on both sides before playback.
struct Line {
    q: VecDeque<f32>,
    /// Start (index from the back) of the current bad span.
    bad: usize,
    hist: [f32; 2],
    env: f32,
    quiet: usize,
}

impl Line {
    fn new(delay: usize) -> Self {
        Self { q: VecDeque::from(vec![0.0; delay]), bad: 0, hist: [0.0; 2], env: 1e-3, quiet: 0 }
    }

    /// Rebuild the last `n` samples before the newest one by cubic
    /// interpolation between the good neighbours.
    fn repair(&mut self, n: usize, cubic: bool) {
        let len = self.q.len();
        if n == 0 || n + 3 > len {
            return;
        }
        // layout: ... p1 p0 [bad × n] g0(newest)
        let g0 = self.q[len - 1];
        let first_bad = len - 1 - n;
        let p0 = self.q[first_bad - 1];
        let p1 = self.q[first_bad.saturating_sub(2)];
        let m0 = p0 - p1;
        // slope after the span is unknown (only one good sample); mirror the entry slope
        let m1 = if cubic { -(m0) } else { g0 - p0 };
        for i in 0..n {
            let t = (i + 1) as f32 / (n + 1) as f32;
            let (t2, t3) = (t * t, t * t * t);
            let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
            let h10 = t3 - 2.0 * t2 + t;
            let h01 = -2.0 * t3 + 3.0 * t2;
            let h11 = t3 - t2;
            let span = (n + 1) as f32;
            let v = if cubic { h00 * p0 + h10 * m0 * span + h01 * g0 + h11 * m1 * span } else { p0 + (g0 - p0) * t };
            self.q[first_bad + i] = v;
        }
    }
}

pub struct RepairState {
    spectral: Option<Box<SpectralState>>,
    notches: Vec<Notch>,
    hp: Notch,
    /// Parameters the filters were built for.
    built: [f32; 3],
    lines: Option<[Line; 2]>,
    env: [f32; 2],
    gain: [f32; 2],
    rnn: Option<Box<crate::rnnoise::Rnn>>,
}

impl RepairState {
    pub fn new(kind: AudioFxKind) -> Self {
        let lines = match kind {
            AudioFxKind::DeClick => Some([Line::new(CLICK_DELAY), Line::new(CLICK_DELAY)]),
            AudioFxKind::DeClip => Some([Line::new(CLIP_DELAY), Line::new(CLIP_DELAY)]),
            _ => None,
        };
        let spectral = matches!(kind, AudioFxKind::DeNoise | AudioFxKind::DeReverb).then(|| Box::new(SpectralState::new()));
        let rnn = (kind == AudioFxKind::RNNoise).then(|| Box::new(crate::rnnoise::Rnn::new()));
        Self { spectral, notches: Vec::new(), hp: Notch::default(), built: [0.0; 3], lines, env: [0.0; 2], gain: [1.0; 2], rnn }
    }
}

fn db(v: f32) -> f32 {
    10f32.powf(v / 20.0)
}

/// Process a stereo interleaved buffer.
pub fn process(kind: AudioFxKind, p: &[f32], st: &mut RepairState, rate: f32, buf: &mut [f32]) {
    match kind {
        AudioFxKind::RNNoise => {
            if let Some(r) = st.rnn.as_mut() {
                r.process(p, rate, buf);
            }
        }
        AudioFxKind::DeNoise => {
            let reduction = db(-p[0]);
            let over = 10f32.powf(p[1] / 10.0);
            let smooth = (p[2] / 100.0).clamp(0.0, 0.95);
            // the floor estimate may rise by ~3 dB/s (faster during the first second)
            let Some(s) = st.spectral.as_mut() else { return };
            let frames_per_s = rate / HOP as f32;
            for ch in 0..2 {
                let SpectralState { fft, stft, pow, noise, slow, gain, frames, .. } = &mut **s;
                let (pw, nz, sl, gn) = (&mut pow[ch], &mut noise[ch], &mut slow[ch], &mut gain[ch]);
                let mut f = |spec: &mut [C]| {
                    frames[ch] += 1;
                    let nf = frames[ch];
                    let warm = (nf as f32) < frames_per_s;
                    let rise = 10f32.powf((if warm { 20.0 } else { 3.0 }) / 10.0 / frames_per_s);
                    let mut g = vec![1.0f32; N / 2 + 1];
                    for k in 0..=N / 2 {
                        let c = spec[k];
                        let pk = c.re * c.re + c.im * c.im;
                        pw[k] = 0.7 * pw[k] + 0.3 * pk;
                        sl[k] = if nf <= 1 { pk } else { 0.9 * sl[k] + 0.1 * pk };
                        nz[k] = (nz[k] * rise).min(sl[k].max(1e-12));
                        // minimum tracking underestimates the mean noise power: compensate
                        let noise_p = nz[k] * 1.8;
                        let r = 1.0 - over * noise_p / pw[k].max(1e-12);
                        g[k] = r.max(0.0).sqrt().max(reduction);
                    }
                    for k in 0..=N / 2 {
                        // a little smoothing across frequency and time against "musical noise"
                        let a = g[k.saturating_sub(1)];
                        let b = g[(k + 1).min(N / 2)];
                        let gf = 0.25 * a + 0.5 * g[k] + 0.25 * b;
                        gn[k] = smooth * gn[k] + (1.0 - smooth) * gf;
                        let gk = gn[k].max(reduction);
                        spec[k].re *= gk;
                        spec[k].im *= gk;
                    }
                };
                for fr in buf.chunks_exact_mut(2) {
                    fr[ch] = stft[ch].push(fr[ch], fft, &mut f);
                }
            }
        }
        AudioFxKind::DeReverb => {
            let amount = p[0] / 100.0 * 1.5;
            let rt60 = p[1].max(0.1);
            let floor = db(-p[2]);
            let Some(s) = st.spectral.as_mut() else { return };
            let d = ((0.05 * rate / HOP as f32).round() as usize).max(1);
            let td = d as f32 * HOP as f32 / rate;
            let decay = (-2.0 * 3.0 * std::f32::consts::LN_10 / rt60 * td).exp();
            for ch in 0..2 {
                let SpectralState { fft, stft, pow, hist, gain, .. } = &mut **s;
                let (pw, hs, gn) = (&mut pow[ch], &mut hist[ch], &mut gain[ch]);
                let mut f = |spec: &mut [C]| {
                    let mut cur = vec![0.0f32; N / 2 + 1];
                    for k in 0..=N / 2 {
                        let c = spec[k];
                        let pk = c.re * c.re + c.im * c.im;
                        pw[k] = 0.6 * pw[k] + 0.4 * pk;
                        cur[k] = pw[k];
                    }
                    let late = if hs.len() >= d { hs.front().cloned() } else { None };
                    for k in 0..=N / 2 {
                        let r = late.as_ref().map(|l| l[k] * decay).unwrap_or(0.0);
                        let g = (1.0 - amount * r / cur[k].max(1e-12)).max(0.0).sqrt().max(floor);
                        gn[k] = 0.5 * gn[k] + 0.5 * g;
                        spec[k].re *= gn[k];
                        spec[k].im *= gn[k];
                    }
                    hs.push_back(cur);
                    while hs.len() > d {
                        hs.pop_front();
                    }
                };
                for fr in buf.chunks_exact_mut(2) {
                    fr[ch] = stft[ch].push(fr[ch], fft, &mut f);
                }
            }
        }
        AudioFxKind::DeHum => {
            let base = if p[0] >= 0.5 { 60.0 } else { 50.0 };
            let harmonics = p[1].round().clamp(1.0, 12.0) as usize;
            let q = p[2];
            if st.notches.len() != harmonics || st.built != [base, q, 0.0] {
                st.built = [base, q, 0.0];
                st.notches = (1..=harmonics).map(|h| Notch::notch(rate, base * h as f32, q * (1.0 + h as f32 * 0.15))).collect();
            }
            for fr in buf.chunks_exact_mut(2) {
                for ch in 0..2 {
                    let mut x = fr[ch];
                    for n in st.notches.iter_mut() {
                        x = n.run(ch, x);
                    }
                    fr[ch] = x;
                }
            }
        }
        AudioFxKind::DeClick => {
            let sens = (p[0] / 100.0).clamp(0.0, 1.0);
            let factor = 14.0 - sens * 10.0;
            let Some(lines) = st.lines.as_mut() else { return };
            for fr in buf.chunks_exact_mut(2) {
                for (ch, l) in lines.iter_mut().enumerate() {
                    let x = fr[ch];
                    // residual of a 2nd-order linear predictor
                    let e = x - (2.0 * l.hist[0] - l.hist[1]);
                    let ae = e.abs();
                    let click = ae > factor * l.env && ae > 0.02;
                    if !click {
                        l.env = 0.995 * l.env + 0.005 * ae;
                    }
                    l.q.push_back(x);
                    if click {
                        l.bad += 1;
                        l.quiet = 0;
                    } else if l.bad > 0 {
                        l.quiet += 1;
                        if l.quiet >= 3 {
                            // span = bad samples + the quiet ones that were still settling
                            let n = (l.bad + l.quiet - 1).min(CLICK_MAX);
                            l.repair(n, false);
                            l.bad = 0;
                            l.quiet = 0;
                        }
                    }
                    if l.bad >= CLICK_MAX {
                        l.repair(CLICK_MAX, false);
                        l.bad = 0;
                    }
                    let out = l.q.pop_front().unwrap_or(0.0);
                    l.hist = [x, l.hist[0]];
                    fr[ch] = out;
                }
            }
        }
        AudioFxKind::DeClip => {
            let level = db(p[0]);
            let makeup = db(p[1]);
            let Some(lines) = st.lines.as_mut() else { return };
            for fr in buf.chunks_exact_mut(2) {
                for (ch, l) in lines.iter_mut().enumerate() {
                    let x = fr[ch];
                    let clipped = x.abs() >= level * 0.999;
                    l.q.push_back(x);
                    if clipped {
                        l.bad += 1;
                    } else if l.bad > 0 {
                        if l.bad >= 2 {
                            l.repair(l.bad.min(CLIP_MAX), true);
                        }
                        l.bad = 0;
                    }
                    if l.bad >= CLIP_MAX {
                        l.bad = 0;
                    }
                    fr[ch] = l.q.pop_front().unwrap_or(0.0) * makeup;
                }
            }
        }
        AudioFxKind::DeEss => {
            let freq = p[0];
            let thr = db(p[1]);
            let max_red = db(-p[2]);
            if st.built[0] != freq {
                st.built[0] = freq;
                st.hp = Notch::highpass(rate, freq);
            }
            let att = (-1.0 / (0.001 * rate)).exp();
            let rel = (-1.0 / (0.06 * rate)).exp();
            for fr in buf.chunks_exact_mut(2) {
                for ch in 0..2 {
                    let x = fr[ch];
                    let hi = st.hp.run(ch, x);
                    let a = hi.abs();
                    let c = if a > st.env[ch] { att } else { rel };
                    st.env[ch] = c * st.env[ch] + (1.0 - c) * a;
                    let target = if st.env[ch] > thr { (thr / st.env[ch]).max(max_red) } else { 1.0 };
                    st.gain[ch] = 0.995 * st.gain[ch] + 0.005 * target;
                    fr[ch] = x - hi * (1.0 - st.gain[ch]);
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_fx::{AudioFx, new_state, process as run};

    fn rms(b: &[f32]) -> f32 {
        (b.iter().map(|x| x * x).sum::<f32>() / b.len().max(1) as f32).sqrt()
    }

    fn noise(n: usize, amp: f32, seed: u32) -> Vec<f32> {
        (0..n).flat_map(|i| {
            let v = (crate::effects::rand01(i as u32, seed, 3) - 0.5) * 2.0 * amp;
            [v, v]
        }).collect()
    }

    #[test]
    fn denoise_lowers_steady_noise_and_keeps_tone() {
        let rate = 48000.0;
        let n = 48000 * 3;
        let tone: Vec<f32> = (0..n).flat_map(|i| {
            let on = (i / 12000) % 2 == 0; // tone bursts
            let v = if on { (i as f32 / rate * 440.0 * std::f32::consts::TAU).sin() * 0.3 } else { 0.0 };
            [v, v]
        }).collect();
        let hiss = noise(n, 0.03, 9);
        let mut buf: Vec<f32> = tone.iter().zip(&hiss).map(|(a, b)| a + b).collect();
        let fx = AudioFx::new(AudioFxKind::DeNoise);
        let mut st = new_state(fx.kind, rate);
        run(&fx, &mut st, rate, &mut buf);
        let lat = latency(AudioFxKind::DeNoise) * 2;
        // a silent gap in the last second (samples 2.25 s .. 2.5 s of input, shifted by latency)
        let gap = |b: &[f32], off: usize| rms(&b[(108000 + 1000) * 2 + off..(120000 - 1000) * 2 + off]);
        assert!(gap(&buf, lat) < gap(&hiss, 0) * 0.35, "noise {} vs {}", gap(&buf, lat), gap(&hiss, 0));
        // tone burst survives
        let burst = |b: &[f32], off: usize| rms(&b[(96000 + 2000) * 2 + off..(108000 - 2000) * 2 + off]);
        assert!(burst(&buf, lat) > burst(&tone, 0) * 0.8, "tone {} vs {}", burst(&buf, lat), burst(&tone, 0));
    }

    #[test]
    fn spectral_path_is_transparent_with_no_reduction() {
        let rate = 48000.0;
        let mut buf: Vec<f32> = (0..20000).flat_map(|i| {
            let v = (i as f32 * 0.05).sin() * 0.4;
            [v, v]
        }).collect();
        let orig = buf.clone();
        let mut fx = AudioFx::new(AudioFxKind::DeNoise);
        fx.params[0] = 0.0; // no reduction allowed
        let mut st = new_state(fx.kind, rate);
        run(&fx, &mut st, rate, &mut buf);
        let lat = latency(AudioFxKind::DeNoise);
        for i in 4000..16000 {
            assert!((buf[i * 2] - orig[(i - lat) * 2]).abs() < 1e-3, "sample {i}: {} vs {}", buf[i * 2], orig[(i - lat) * 2]);
        }
    }

    #[test]
    fn dehum_removes_50hz() {
        let rate = 48000.0;
        let mut buf: Vec<f32> = (0..96000).flat_map(|i| {
            let t = i as f32 / rate;
            let v = (t * 50.0 * std::f32::consts::TAU).sin() * 0.3 + (t * 150.0 * std::f32::consts::TAU).sin() * 0.1;
            [v, v]
        }).collect();
        let fx = AudioFx::new(AudioFxKind::DeHum);
        let mut st = new_state(fx.kind, rate);
        run(&fx, &mut st, rate, &mut buf);
        assert!(rms(&buf[96000..]) < 0.03, "{}", rms(&buf[96000..]));
    }

    #[test]
    fn declick_removes_an_impulse() {
        let rate = 48000.0;
        let mut buf: Vec<f32> = (0..9600).flat_map(|i| {
            let v = (i as f32 / rate * 300.0 * std::f32::consts::TAU).sin() * 0.2;
            [v, v]
        }).collect();
        let clean = buf.clone();
        buf[5000 * 2] += 0.8;
        buf[5000 * 2 + 1] += 0.8;
        buf[5001 * 2] -= 0.6;
        buf[5001 * 2 + 1] -= 0.6;
        let fx = AudioFx::new(AudioFxKind::DeClick);
        let mut st = new_state(fx.kind, rate);
        run(&fx, &mut st, rate, &mut buf);
        let lat = latency(AudioFxKind::DeClick);
        let err = (4990..5010).map(|i| (buf[(i + lat) * 2] - clean[i * 2]).abs()).fold(0.0f32, f32::max);
        assert!(err < 0.1, "click left: {err}");
    }

    #[test]
    fn declip_rebuilds_flattened_peaks() {
        let rate = 48000.0;
        let n = 4800;
        let clean: Vec<f32> = (0..n).flat_map(|i| {
            let v = (i as f32 / rate * 200.0 * std::f32::consts::TAU).sin() * 1.2;
            [v, v]
        }).collect();
        let mut buf: Vec<f32> = clean.iter().map(|v| v.clamp(-0.95, 0.95)).collect();
        let clipped = buf.clone();
        let mut fx = AudioFx::new(AudioFxKind::DeClip);
        fx.params[0] = 20.0 * 0.95f32.log10();
        fx.params[1] = 0.0;
        let mut st = new_state(fx.kind, rate);
        run(&fx, &mut st, rate, &mut buf);
        let lat = latency(AudioFxKind::DeClip);
        let err = |b: &[f32], off: usize| (600..4000).map(|i| (b[(i + off) * 2] - clean[i * 2]).abs()).sum::<f32>();
        assert!(err(&buf, lat) < err(&clipped, 0) * 0.5, "{} vs {}", err(&buf, lat), err(&clipped, 0));
    }

    #[test]
    fn repair_tools_are_finite() {
        let rate = 44100.0;
        for k in [AudioFxKind::DeNoise, AudioFxKind::DeReverb, AudioFxKind::DeHum, AudioFxKind::DeClick, AudioFxKind::DeClip, AudioFxKind::DeEss] {
            let mut buf = noise(20000, 0.5, 1);
            let fx = AudioFx::new(k);
            let mut st = new_state(k, rate);
            run(&fx, &mut st, rate, &mut buf);
            assert!(buf.iter().all(|x| x.is_finite() && x.abs() < 4.0), "{k:?}");
        }
    }
}
