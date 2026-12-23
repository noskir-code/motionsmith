//! RNNoise voice denoiser (Xiph's recurrent-network noise suppressor, via the
//! pure-Rust `nnnoiseless` port, so it runs the same on every platform).
//!
//! RNNoise works on 10 ms frames of 48 kHz audio. Samples are collected into
//! frames per channel, denoised, and played back with a fixed delay that the
//! mixer compensates (see [`LATENCY`]). The network also reports how likely the
//! frame contains speech, which drives an optional voice gate.

use nnnoiseless::DenoiseState;
use std::collections::VecDeque;

/// Samples per RNNoise frame.
pub const FRAME: usize = DenoiseState::FRAME_SIZE;

/// Total delay in samples: one frame of buffering plus RNNoise's own
/// overlap-add delay of one frame (checked by `latency_matches` below).
pub const LATENCY: usize = 2 * FRAME;

pub struct Rnn {
    st: [Box<DenoiseState<'static>>; 2],
    inq: [Vec<f32>; 2],
    outq: [VecDeque<f32>; 2],
    /// Dry signal delayed to line up with the denoised one (for the mix).
    dry: [VecDeque<f32>; 2],
    /// Speech probabilities of the frames waiting in `outq`, oldest first.
    vad: VecDeque<f32>,
    gate: f32,
    pos: usize,
}

impl Default for Rnn {
    fn default() -> Self {
        Self::new()
    }
}

impl Rnn {
    pub fn new() -> Self {
        let outq = || {
            let mut q = VecDeque::with_capacity(FRAME * 3);
            q.extend(std::iter::repeat_n(0.0, FRAME));
            q
        };
        let dry = || {
            let mut q = VecDeque::with_capacity(LATENCY + FRAME);
            q.extend(std::iter::repeat_n(0.0, LATENCY));
            q
        };
        Self {
            st: [DenoiseState::new(), DenoiseState::new()],
            inq: [Vec::with_capacity(FRAME), Vec::with_capacity(FRAME)],
            outq: [outq(), outq()],
            dry: [dry(), dry()],
            vad: VecDeque::from([1.0, 1.0]),
            gate: 1.0,
            pos: 0,
        }
    }

    /// Denoise a stereo interleaved buffer in place.
    /// `p` = [mix %, voice gate %, gate depth dB].
    pub fn process(&mut self, p: &[f32], rate: f32, buf: &mut [f32]) {
        let mix = (p.first().copied().unwrap_or(100.0) / 100.0).clamp(0.0, 1.0);
        let gate_thr = (p.get(1).copied().unwrap_or(0.0) / 100.0).clamp(0.0, 1.0);
        let floor = 10f32.powf(-p.get(2).copied().unwrap_or(30.0).abs() / 20.0);
        // ~5 ms attack, ~120 ms release
        let attack = 1.0 - (-1.0 / (0.005 * rate.max(1.0))).exp();
        let release = 1.0 - (-1.0 / (0.12 * rate.max(1.0))).exp();
        let mut out = [0.0f32; FRAME];
        for frame in buf.chunks_exact_mut(2) {
            let mut frame_done = false;
            let mut prob = 0f32;
            for ch in 0..2 {
                self.inq[ch].push(frame[ch] * 32768.0);
                self.dry[ch].push_back(frame[ch]);
                if self.inq[ch].len() == FRAME {
                    prob = prob.max(self.st[ch].process_frame(&mut out, &self.inq[ch]));
                    self.outq[ch].extend(out.iter().map(|v| v / 32768.0));
                    self.inq[ch].clear();
                    frame_done = true;
                }
            }
            if frame_done {
                self.vad.push_back(prob);
            }
            // the frame now being played: its speech probability
            let speech = self.vad.front().copied().unwrap_or(1.0);
            let target = if gate_thr <= 0.0 || speech >= gate_thr { 1.0 } else { floor };
            let k = if target > self.gate { attack } else { release };
            self.gate += (target - self.gate) * k;
            for ch in 0..2 {
                let wet = self.outq[ch].pop_front().unwrap_or(0.0) * self.gate;
                let dry = self.dry[ch].pop_front().unwrap_or(0.0);
                frame[ch] = wet * mix + dry * (1.0 - mix);
            }
            self.pos += 1;
            if self.pos == FRAME {
                self.pos = 0;
                if self.vad.len() > 1 {
                    self.vad.pop_front();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A voice-like signal: a 140 Hz glottal pulse train through two formant
    /// resonators, syllables every 0.25 s, plus some hiss.
    fn voice(n: usize, noise: f32) -> Vec<f32> {
        let rate = 48000.0;
        let mut out = Vec::with_capacity(n * 2);
        let (mut y1, mut y2, mut z1, mut z2) = (0f32, 0f32, 0f32, 0f32);
        let res = |f: f32, bw: f32| {
            let r = (-std::f32::consts::PI * bw / rate).exp();
            (2.0 * r * (std::f32::consts::TAU * f / rate).cos(), -r * r)
        };
        let (a1, a2) = res(700.0, 90.0);
        let (b1, b2) = res(1200.0, 110.0);
        let mut seed = 12345u32;
        for i in 0..n {
            let t = i as f32 / rate;
            let pulse = if (t * 140.0).fract() < 140.0 / rate { 1.0 } else { 0.0 };
            let env = ((t * 4.0).fract() * std::f32::consts::PI).sin().max(0.0);
            let y = pulse * env + a1 * y1 + a2 * y2;
            y2 = y1;
            y1 = y;
            let z = y + b1 * z1 + b2 * z2;
            z2 = z1;
            z1 = z;
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let hiss = ((seed >> 8) as f32 / 16_777_216.0 - 0.5) * noise;
            let v = z * 0.02 + hiss;
            out.push(v);
            out.push(v);
        }
        out
    }

    #[test]
    fn latency_matches() {
        let n = 48000;
        let input = voice(n, 0.0);
        let mut buf = input.clone();
        let mut r = Rnn::new();
        for chunk in buf.chunks_mut(512) {
            r.process(&[100.0, 0.0, 30.0], 48000.0, chunk);
        }
        // the delay with the best correlation between input and output
        let corr = |lag: usize| -> f64 { (lag..n).map(|i| input[(i - lag) * 2] as f64 * buf[i * 2] as f64).sum() };
        let best = (0..3 * FRAME).max_by(|a, b| corr(*a).partial_cmp(&corr(*b)).unwrap()).unwrap();
        assert_eq!(best, LATENCY, "measured delay {best}");
    }

    #[test]
    fn removes_steady_noise() {
        let n = 96000;
        let mut seed = 99u32;
        let noise: Vec<f32> = (0..n * 2)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((seed >> 8) as f32 / 16_777_216.0 - 0.5) * 0.1
            })
            .collect();
        let mut buf = noise.clone();
        let mut r = Rnn::new();
        for chunk in buf.chunks_mut(300) {
            r.process(&[100.0, 0.0, 30.0], 48000.0, chunk);
        }
        let e = |v: &[f32]| v[48000 * 2..].iter().map(|x| (*x as f64).powi(2)).sum::<f64>();
        assert!(e(&buf) < e(&noise) * 0.1, "hiss: {} → {}", e(&noise), e(&buf));
        assert!(buf.iter().all(|v| v.is_finite()));
        // mix 0 % passes the (delayed) input unchanged
        let mut dry = noise.clone();
        let mut r = Rnn::new();
        r.process(&[0.0, 0.0, 30.0], 48000.0, &mut dry);
        assert!((0..n - LATENCY).all(|i| (dry[(i + LATENCY) * 2] - noise[i * 2]).abs() < 1e-6));
    }

    /// Real speech (needs `espeak-ng`): `cargo test speech_survives -- --ignored`
    #[test]
    #[ignore]
    fn speech_survives() {
        let dir = std::env::temp_dir().join(format!("ms-rnn-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("s.wav");
        assert!(std::process::Command::new("espeak-ng").args(["-w"]).arg(&wav).arg("The quick brown fox jumps over the lazy dog, again and again.").status().unwrap().success());
        let speech = crate::media::decode_audio(&wav, 48000).unwrap().data;
        let n = speech.len() / 2;
        let mut seed = 7u32;
        let noisy: Vec<f32> = speech
            .iter()
            .map(|s| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                s * 0.5 + ((seed >> 8) as f32 / 16_777_216.0 - 0.5) * 0.05
            })
            .collect();
        let mut buf = noisy.clone();
        let mut r = Rnn::new();
        for chunk in buf.chunks_mut(512) {
            r.process(&[100.0, 0.0, 30.0], 48000.0, chunk);
        }
        let err = |sig: &[f32], lag: usize| -> f64 { (lag..n).map(|i| (sig[i * 2] as f64 - speech[(i - lag) * 2] as f64 * 0.5).powi(2)).sum() };
        let (before, after) = (err(&noisy, 0), err(&buf, LATENCY));
        eprintln!("error vs clean speech: {before:.2} → {after:.2}");
        assert!(after < before * 0.7);
        let _ = std::fs::remove_dir_all(dir);
    }
}
