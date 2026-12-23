//! Real-time pitch shifting (phase vocoder).
//!
//! Each channel runs a short-time Fourier transform (2048-point frames, 8×
//! overlap). Every bin's true frequency is estimated from its phase advance,
//! moved to `ratio` × that frequency, and re-synthesised with accumulated
//! phases. The output is delayed by [`LATENCY`] samples, which the mixer
//! compensates.
//!
//! Used for the clip *Pitch* control, *Keep pitch* on speed changes, and the
//! *Pitch Shift* audio effect.

use rustfft::{Fft, FftPlanner, num_complex::Complex32};
use std::f32::consts::TAU;
use std::sync::Arc;

const N: usize = 2048;
const OSAMP: usize = 8;
const HOP: usize = N / OSAMP;
/// Input FIFO depth before the first frame.
const FIFO: usize = N - HOP;
/// Output delay in samples (measured by `latency_is_as_reported`).
pub const LATENCY: usize = N;

/// Pitch ratio for `semitones` (2^(s/12)).
pub fn ratio(semitones: f32) -> f32 {
    2f32.powf(semitones / 12.0)
}

struct Channel {
    in_fifo: Vec<f32>,
    out_fifo: Vec<f32>,
    accum: Vec<f32>,
    last_phase: Vec<f32>,
    sum_phase: Vec<f32>,
    ana_mag: Vec<f32>,
    ana_freq: Vec<f32>,
    syn_mag: Vec<f32>,
    syn_freq: Vec<f32>,
}

impl Channel {
    fn new() -> Self {
        let h = N / 2 + 1;
        Self {
            in_fifo: vec![0.0; N],
            out_fifo: vec![0.0; N],
            accum: vec![0.0; 2 * N],
            last_phase: vec![0.0; h],
            sum_phase: vec![0.0; h],
            ana_mag: vec![0.0; h],
            ana_freq: vec![0.0; h],
            syn_mag: vec![0.0; h],
            syn_freq: vec![0.0; h],
        }
    }
}

pub struct PitchShifter {
    ch: [Channel; 2],
    /// Samples in the input FIFO (shared by both channels).
    rover: usize,
    window: Vec<f32>,
    fwd: Arc<dyn Fft<f32>>,
    inv: Arc<dyn Fft<f32>>,
    buf: Vec<Complex32>,
    /// Dry signal delayed by LATENCY (for `mix`).
    dry: Vec<[f32; 2]>,
    dry_pos: usize,
}

impl Default for PitchShifter {
    fn default() -> Self {
        Self::new()
    }
}

impl PitchShifter {
    pub fn new() -> Self {
        let mut planner = FftPlanner::new();
        let window = (0..N).map(|i| 0.5 - 0.5 * (TAU * i as f32 / N as f32).cos()).collect();
        Self {
            ch: [Channel::new(), Channel::new()],
            rover: FIFO,
            window,
            fwd: planner.plan_fft_forward(N),
            inv: planner.plan_fft_inverse(N),
            buf: vec![Complex32::default(); N],
            dry: vec![[0.0; 2]; LATENCY],
            dry_pos: 0,
        }
    }

    /// Shift stereo interleaved `buf` in place by `ratio` (0.25 … 4); `mix`
    /// blends with the (equally delayed) dry signal.
    pub fn process(&mut self, buf: &mut [f32], ratio: f32, mix: f32) {
        let ratio = ratio.clamp(0.25, 4.0);
        let mix = mix.clamp(0.0, 1.0);
        for frame in buf.chunks_exact_mut(2) {
            let dry = std::mem::replace(&mut self.dry[self.dry_pos], [frame[0], frame[1]]);
            self.dry_pos = (self.dry_pos + 1) % LATENCY;
            for c in 0..2 {
                self.ch[c].in_fifo[self.rover] = frame[c];
                let wet = self.ch[c].out_fifo[self.rover - FIFO];
                frame[c] = dry[c] + (wet - dry[c]) * mix;
            }
            self.rover += 1;
            if self.rover >= N {
                self.rover = FIFO;
                for c in 0..2 {
                    self.frame(c, ratio);
                }
            }
        }
    }

    fn frame(&mut self, c: usize, ratio: f32) {
        let half = N / 2;
        let expct = TAU * HOP as f32 / N as f32;
        let ch = &mut self.ch[c];
        for i in 0..N {
            self.buf[i] = Complex32::new(ch.in_fifo[i] * self.window[i], 0.0);
        }
        self.fwd.process(&mut self.buf);
        // analysis: magnitude + true frequency (in bins) of each bin
        for k in 0..=half {
            let z = self.buf[k];
            let mag = 2.0 * z.norm();
            let phase = z.im.atan2(z.re);
            let mut d = phase - ch.last_phase[k];
            ch.last_phase[k] = phase;
            d -= k as f32 * expct;
            // wrap into [-π, π]
            d -= TAU * (d / TAU).round();
            ch.ana_mag[k] = mag;
            ch.ana_freq[k] = k as f32 + d * OSAMP as f32 / TAU;
        }
        // shift
        ch.syn_mag.iter_mut().for_each(|v| *v = 0.0);
        ch.syn_freq.iter_mut().for_each(|v| *v = 0.0);
        // level compensation (measured): shifting up leaves empty bins
        // between the partials, shifting down folds bins together
        let gain = if ratio >= 1.0 { ratio.powf(0.69) } else { ratio.powf(0.15) };
        for k in 0..=half {
            let j = (k as f32 * ratio).round() as usize;
            if j <= half {
                ch.syn_mag[j] += ch.ana_mag[k] * gain;
                ch.syn_freq[j] = ch.ana_freq[k] * ratio;
            }
        }
        // synthesis
        for k in 0..=half {
            let d = (ch.syn_freq[k] - k as f32) * TAU / OSAMP as f32 + k as f32 * expct;
            ch.sum_phase[k] = (ch.sum_phase[k] + d) % (TAU * 64.0);
            let (s, co) = ch.sum_phase[k].sin_cos();
            self.buf[k] = Complex32::new(ch.syn_mag[k] * co, ch.syn_mag[k] * s);
        }
        for k in 1..half {
            self.buf[N - k] = self.buf[k].conj();
        }
        self.inv.process(&mut self.buf);
        // window² overlap-add gain at this overlap, with the doubled magnitudes
        let norm = 4.0 / (3.0 * N as f32 * OSAMP as f32);
        for i in 0..N {
            ch.accum[i] += self.window[i] * self.buf[i].re * norm;
        }
        ch.out_fifo[..HOP].copy_from_slice(&ch.accum[..HOP]);
        ch.accum.copy_within(HOP.., 0);
        let l = ch.accum.len();
        ch.accum[l - HOP..].iter_mut().for_each(|v| *v = 0.0);
        ch.in_fifo.copy_within(HOP.., 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(f: f32, rate: f32, n: usize) -> Vec<f32> {
        (0..n)
            .flat_map(|i| {
                let v = (i as f32 / rate * f * TAU).sin() * 0.5;
                [v, v]
            })
            .collect()
    }

    /// Dominant frequency by zero crossings (left channel).
    fn freq(buf: &[f32], rate: f32) -> f32 {
        let l: Vec<f32> = buf.chunks_exact(2).map(|c| c[0]).collect();
        let z = l.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
        z as f32 * rate / l.len() as f32
    }

    fn rms(b: &[f32]) -> f32 {
        (b.iter().map(|x| x * x).sum::<f32>() / b.len().max(1) as f32).sqrt()
    }

    #[test]
    fn shifts_a_tone_by_an_octave_and_a_fifth() {
        let rate = 48000.0;
        for (semi, want) in [(12.0, 880.0), (-12.0, 220.0), (7.0, 440.0 * 1.4983), (0.0, 440.0)] {
            let mut b = tone(440.0, rate, 96000);
            let mut p = PitchShifter::new();
            p.process(&mut b, ratio(semi), 1.0);
            let steady = &b[(LATENCY + 4096) * 2..];
            let f = freq(steady, rate);
            assert!((f - want).abs() < want * 0.02, "{semi} st: {f} Hz, want {want}");
            // level kept (±1.5 dB)
            let r = rms(steady) / rms(&tone(440.0, rate, 4800));
            assert!((0.84..1.19).contains(&r), "{semi} st: level ratio {r}");
        }
    }

    #[test]
    fn latency_is_as_reported() {
        // ratio 1: the output is the input delayed by LATENCY
        // noise: no periodicity to confuse the lag search
        let mut x = 12345u32;
        let src: Vec<f32> = (0..24000)
            .flat_map(|_| {
                x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                let v = (x >> 8) as f32 / (1u32 << 24) as f32 - 0.5;
                [v, v]
            })
            .collect();
        let mut b = src.clone();
        PitchShifter::new().process(&mut b, 1.0, 1.0);
        let best = (0..N + 256)
            .map(|lag| {
                let e: f32 = (4000..18000).map(|i| (b[(i + lag) * 2] - src[i * 2]).powi(2)).sum();
                (lag, e)
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap()
            .0;
        println!("measured latency {best}");
        assert_eq!(best, LATENCY);
    }

    #[test]
    fn dry_mix_is_delayed_input() {
        let src = tone(500.0, 48000.0, 8000);
        let mut b = src.clone();
        PitchShifter::new().process(&mut b, 2.0, 0.0);
        for i in 0..8000 - LATENCY {
            assert!((b[(i + LATENCY) * 2] - src[i * 2]).abs() < 1e-6);
        }
    }
}
