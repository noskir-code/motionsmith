//! Audio effects (clip and track level): EQ, filters, dynamics, reverb,
//! echo, chorus, distortion and stereo tools. Each effect keeps DSP state
//! between calls so it can run in real time inside the playback callback.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AudioFxKind {
    Gain,
    Equalizer,
    BassBoost,
    VoiceEnhance,
    HighPass,
    LowPass,
    Telephone,
    Compressor,
    Limiter,
    NoiseGate,
    Reverb,
    Echo,
    Chorus,
    Distortion,
    StereoWidth,
    Mono,
    /// Phase-vocoder pitch shift (see pitch.rs).
    PitchShift,
    // ---- repair (see audio_repair.rs)
    DeNoise,
    DeReverb,
    DeHum,
    DeClick,
    DeClip,
    DeEss,
    /// Xiph RNNoise neural voice denoiser (see rnnoise.rs).
    RNNoise,
}

#[derive(Clone, Copy, Debug)]
pub struct AParam {
    pub name: &'static str,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    pub unit: &'static str,
}

const fn ap(name: &'static str, min: f32, max: f32, default: f32, unit: &'static str) -> AParam {
    AParam { name, min, max, default, unit }
}

macro_rules! aps {
    ($($e:expr),* $(,)?) => {{
        const P: &[AParam] = &[$($e),*];
        P
    }};
}

impl AudioFxKind {
    pub const ALL: [AudioFxKind; 24] = [
        AudioFxKind::Gain,
        AudioFxKind::Equalizer,
        AudioFxKind::BassBoost,
        AudioFxKind::VoiceEnhance,
        AudioFxKind::HighPass,
        AudioFxKind::LowPass,
        AudioFxKind::Telephone,
        AudioFxKind::Compressor,
        AudioFxKind::Limiter,
        AudioFxKind::NoiseGate,
        AudioFxKind::Reverb,
        AudioFxKind::Echo,
        AudioFxKind::Chorus,
        AudioFxKind::Distortion,
        AudioFxKind::StereoWidth,
        AudioFxKind::Mono,
        AudioFxKind::PitchShift,
        AudioFxKind::DeNoise,
        AudioFxKind::DeReverb,
        AudioFxKind::DeHum,
        AudioFxKind::DeClick,
        AudioFxKind::DeClip,
        AudioFxKind::DeEss,
        AudioFxKind::RNNoise,
    ];

    /// Dialogue repair tools (shown in their own group).
    pub fn is_repair(self) -> bool {
        use AudioFxKind::*;
        matches!(self, DeNoise | DeReverb | DeHum | DeClick | DeClip | DeEss | RNNoise)
    }

    pub fn label(self) -> &'static str {
        use AudioFxKind::*;
        match self {
            Gain => "Gain",
            Equalizer => "3-Band Equalizer",
            BassBoost => "Bass Boost",
            VoiceEnhance => "Voice Enhancer",
            HighPass => "High-Pass Filter",
            LowPass => "Low-Pass Filter",
            Telephone => "Telephone / Radio",
            Compressor => "Compressor",
            Limiter => "Limiter",
            NoiseGate => "Noise Gate",
            Reverb => "Reverb",
            Echo => "Echo / Delay",
            Chorus => "Chorus",
            Distortion => "Distortion",
            StereoWidth => "Stereo Width",
            Mono => "Mono",
            PitchShift => "Pitch Shift",
            DeNoise => "Voice De-noise",
            DeReverb => "De-reverb",
            DeHum => "De-hum",
            DeClick => "De-click",
            DeClip => "De-clip",
            DeEss => "De-esser",
            RNNoise => "RNNoise (AI voice denoise)",
        }
    }

    pub fn description(self) -> &'static str {
        use AudioFxKind::*;
        match self {
            Gain => "Simple volume change.",
            Equalizer => "Shape low, mid and high frequencies.",
            BassBoost => "Warm low-end boost.",
            VoiceEnhance => "Cleans rumble and adds presence to speech.",
            HighPass => "Removes low rumble below the cutoff.",
            LowPass => "Removes hiss above the cutoff.",
            Telephone => "Narrow-band phone / old radio sound.",
            Compressor => "Evens out loud and quiet parts.",
            Limiter => "Prevents peaks above the ceiling.",
            NoiseGate => "Silences background noise between phrases.",
            Reverb => "Room / hall ambience.",
            Echo => "Repeating delay.",
            Chorus => "Thickens the sound with modulated copies.",
            Distortion => "Saturation and grit.",
            StereoWidth => "Narrow or widen the stereo image.",
            Mono => "Sum both channels to mono.",
            PitchShift => "Raise or lower the pitch without changing the speed: deeper or higher voices, retuned music, chipmunk or monster effects.",
            DeNoise => "Adaptive spectral noise reduction: learns the background hiss, hum or room tone and removes it while keeping the voice.",
            DeReverb => "Reduces room echo / reverb tail on dialogue.",
            DeHum => "Removes mains hum (50 or 60 Hz) and its harmonics with narrow notch filters.",
            DeClick => "Detects and repairs clicks, pops and crackle.",
            DeClip => "Rebuilds peaks flattened by clipping (distorted, too-loud recordings).",
            DeEss => "Tames harsh 's' and 'sh' sounds.",
            RNNoise => "Xiph's RNNoise neural network: removes fans, traffic, keyboard and room noise from speech in real time. Its voice detector can also gate out everything between words. Works best on 48 kHz projects.",
        }
    }

    pub fn params(self) -> &'static [AParam] {
        use AudioFxKind::*;
        match self {
            Gain => aps![ap("Gain", -40.0, 24.0, 0.0, " dB")],
            Equalizer => aps![
                ap("Low (100 Hz)", -18.0, 18.0, 0.0, " dB"),
                ap("Mid", -18.0, 18.0, 0.0, " dB"),
                ap("Mid frequency", 200.0, 8000.0, 1000.0, " Hz"),
                ap("High (8 kHz)", -18.0, 18.0, 0.0, " dB"),
            ],
            BassBoost => aps![ap("Amount", 0.0, 18.0, 6.0, " dB"), ap("Frequency", 40.0, 300.0, 110.0, " Hz")],
            VoiceEnhance => aps![ap("Amount", 0.0, 100.0, 60.0, " %")],
            HighPass => aps![ap("Cutoff", 20.0, 3000.0, 100.0, " Hz")],
            LowPass => aps![ap("Cutoff", 300.0, 20000.0, 8000.0, " Hz")],
            Telephone => aps![ap("Amount", 0.0, 100.0, 100.0, " %")],
            Compressor => aps![
                ap("Threshold", -60.0, 0.0, -18.0, " dB"),
                ap("Ratio", 1.0, 20.0, 4.0, ":1"),
                ap("Attack", 0.1, 100.0, 10.0, " ms"),
                ap("Release", 10.0, 1000.0, 150.0, " ms"),
                ap("Makeup", 0.0, 24.0, 4.0, " dB"),
            ],
            Limiter => aps![ap("Ceiling", -12.0, 0.0, -1.0, " dB"), ap("Release", 10.0, 500.0, 80.0, " ms")],
            NoiseGate => aps![ap("Threshold", -80.0, -10.0, -45.0, " dB"), ap("Release", 10.0, 1000.0, 120.0, " ms")],
            Reverb => aps![
                ap("Room size", 0.0, 100.0, 60.0, " %"),
                ap("Damping", 0.0, 100.0, 40.0, " %"),
                ap("Wet", 0.0, 100.0, 30.0, " %"),
            ],
            Echo => aps![
                ap("Delay", 20.0, 2000.0, 350.0, " ms"),
                ap("Feedback", 0.0, 90.0, 35.0, " %"),
                ap("Mix", 0.0, 100.0, 35.0, " %"),
            ],
            Chorus => aps![ap("Rate", 0.1, 5.0, 0.8, " Hz"), ap("Depth", 0.0, 10.0, 3.0, " ms"), ap("Mix", 0.0, 100.0, 50.0, " %")],
            Distortion => aps![ap("Drive", 0.0, 100.0, 40.0, " %"), ap("Mix", 0.0, 100.0, 100.0, " %")],
            StereoWidth => aps![ap("Width", 0.0, 200.0, 140.0, " %")],
            Mono => aps![],
            PitchShift => aps![ap("Semitones", -24.0, 24.0, 0.0, " st"), ap("Fine", -100.0, 100.0, 0.0, " cents"), ap("Mix", 0.0, 100.0, 100.0, " %")],
            DeNoise => aps![ap("Reduction", 0.0, 40.0, 14.0, " dB"), ap("Threshold", -6.0, 18.0, 6.0, " dB"), ap("Smoothing", 0.0, 95.0, 50.0, " %")],
            DeReverb => aps![ap("Amount", 0.0, 100.0, 60.0, " %"), ap("Reverb time", 0.1, 4.0, 0.8, " s"), ap("Max reduction", 0.0, 30.0, 12.0, " dB")],
            DeHum => aps![ap("Mains (0 = 50 Hz, 1 = 60 Hz)", 0.0, 1.0, 0.0, ""), ap("Harmonics", 1.0, 12.0, 5.0, ""), ap("Q (narrowness)", 5.0, 80.0, 30.0, "")],
            DeClick => aps![ap("Sensitivity", 0.0, 100.0, 50.0, " %")],
            DeClip => aps![ap("Clip level", -12.0, 0.0, -0.3, " dB"), ap("Output", -12.0, 0.0, -3.0, " dB")],
            DeEss => aps![ap("Frequency", 3000.0, 10000.0, 6000.0, " Hz"), ap("Threshold", -60.0, 0.0, -30.0, " dB"), ap("Max reduction", 0.0, 24.0, 10.0, " dB")],
            RNNoise => aps![ap("Mix", 0.0, 100.0, 100.0, " %"), ap("Voice gate (0 = off)", 0.0, 100.0, 0.0, " %"), ap("Gate depth", 0.0, 60.0, 30.0, " dB")],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioFx {
    pub kind: AudioFxKind,
    pub enabled: bool,
    pub params: Vec<f32>,
}

impl AudioFx {
    pub fn new(kind: AudioFxKind) -> Self {
        Self { kind, enabled: true, params: kind.params().iter().map(|p| p.default).collect() }
    }

    pub fn normalize(&mut self) {
        let defs = self.kind.params();
        self.params.truncate(defs.len());
        while self.params.len() < defs.len() {
            self.params.push(defs[self.params.len()].default);
        }
    }

    fn p(&self, i: usize) -> f32 {
        let d = self.kind.params()[i];
        self.params.get(i).copied().unwrap_or(d.default).clamp(d.min, d.max)
    }
}

// ------------------------------------------------------------------ DSP blocks

#[derive(Clone, Copy, Default)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: [f32; 2],
    z2: [f32; 2],
}

#[derive(Clone, Copy)]
enum Shape {
    LowShelf,
    HighShelf,
    Peak,
    HighPass,
    LowPass,
}

impl Biquad {
    /// RBJ audio EQ cookbook coefficients.
    fn set(&mut self, shape: Shape, fs: f32, f: f32, q: f32, gain_db: f32) {
        let f = f.clamp(10.0, fs * 0.45);
        let a = 10f32.powf(gain_db / 40.0);
        let w0 = std::f32::consts::TAU * f / fs;
        let (sn, cs) = w0.sin_cos();
        let alpha = sn / (2.0 * q);
        let (b0, b1, b2, a0, a1, a2) = match shape {
            Shape::Peak => (1.0 + alpha * a, -2.0 * cs, 1.0 - alpha * a, 1.0 + alpha / a, -2.0 * cs, 1.0 - alpha / a),
            Shape::LowShelf => {
                let s = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) - (a - 1.0) * cs + s),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cs),
                    a * ((a + 1.0) - (a - 1.0) * cs - s),
                    (a + 1.0) + (a - 1.0) * cs + s,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cs),
                    (a + 1.0) + (a - 1.0) * cs - s,
                )
            }
            Shape::HighShelf => {
                let s = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) + (a - 1.0) * cs + s),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cs),
                    a * ((a + 1.0) + (a - 1.0) * cs - s),
                    (a + 1.0) - (a - 1.0) * cs + s,
                    2.0 * ((a - 1.0) - (a + 1.0) * cs),
                    (a + 1.0) - (a - 1.0) * cs - s,
                )
            }
            Shape::HighPass => ((1.0 + cs) / 2.0, -(1.0 + cs), (1.0 + cs) / 2.0, 1.0 + alpha, -2.0 * cs, 1.0 - alpha),
            Shape::LowPass => ((1.0 - cs) / 2.0, 1.0 - cs, (1.0 - cs) / 2.0, 1.0 + alpha, -2.0 * cs, 1.0 - alpha),
        };
        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }

    #[inline]
    fn run(&mut self, ch: usize, x: f32) -> f32 {
        let y = self.b0 * x + self.z1[ch];
        self.z1[ch] = self.b1 * x - self.a1 * y + self.z2[ch];
        self.z2[ch] = self.b2 * x - self.a2 * y;
        y
    }

    fn run_buf(&mut self, buf: &mut [f32]) {
        for fr in buf.chunks_exact_mut(2) {
            fr[0] = self.run(0, fr[0]);
            fr[1] = self.run(1, fr[1]);
        }
    }
}

struct Comb {
    buf: Vec<f32>,
    pos: usize,
    store: f32,
}

impl Comb {
    fn new(n: usize) -> Self {
        Self { buf: vec![0.0; n.max(1)], pos: 0, store: 0.0 }
    }
    #[inline]
    fn run(&mut self, x: f32, feedback: f32, damp: f32) -> f32 {
        let out = self.buf[self.pos];
        self.store = out * (1.0 - damp) + self.store * damp;
        self.buf[self.pos] = x + self.store * feedback;
        self.pos = (self.pos + 1) % self.buf.len();
        out
    }
}

struct Allpass {
    buf: Vec<f32>,
    pos: usize,
}

impl Allpass {
    fn new(n: usize) -> Self {
        Self { buf: vec![0.0; n.max(1)], pos: 0 }
    }
    #[inline]
    fn run(&mut self, x: f32) -> f32 {
        let b = self.buf[self.pos];
        let out = b - x;
        self.buf[self.pos] = x + b * 0.5;
        self.pos = (self.pos + 1) % self.buf.len();
        out
    }
}

struct ReverbState {
    combs: [Vec<Comb>; 2],
    alls: [Vec<Allpass>; 2],
}

impl ReverbState {
    fn new(rate: f32) -> Self {
        let k = rate / 44100.0;
        let tun = [1116, 1188, 1277, 1356, 1422, 1491];
        let ap = [556, 441, 341];
        let mk = |spread: usize| -> (Vec<Comb>, Vec<Allpass>) {
            (
                tun.iter().map(|&n| Comb::new(((n + spread) as f32 * k) as usize)).collect(),
                ap.iter().map(|&n| Allpass::new(((n + spread) as f32 * k) as usize)).collect(),
            )
        };
        let (c0, a0) = mk(0);
        let (c1, a1) = mk(23);
        Self { combs: [c0, c1], alls: [a0, a1] }
    }
}

pub struct FxState {
    kind: AudioFxKind,
    filters: Vec<Biquad>,
    env: f32,
    gain: f32,
    delay: Vec<f32>,
    pos: usize,
    phase: f32,
    reverb: Option<Box<ReverbState>>,
    repair: Option<Box<crate::audio_repair::RepairState>>,
    pitch: Option<Box<crate::pitch::PitchShifter>>,
}

impl FxState {
    fn new(kind: AudioFxKind, rate: f32) -> Self {
        let delay_len = match kind {
            AudioFxKind::Echo => (rate * 2.05) as usize * 2,
            AudioFxKind::Chorus => (rate * 0.06) as usize * 2,
            _ => 0,
        };
        Self {
            kind,
            filters: vec![Biquad::default(); 4],
            env: 0.0,
            gain: 1.0,
            delay: vec![0.0; delay_len],
            pos: 0,
            phase: 0.0,
            reverb: if kind == AudioFxKind::Reverb { Some(Box::new(ReverbState::new(rate))) } else { None },
            repair: if kind.is_repair() { Some(Box::new(crate::audio_repair::RepairState::new(kind))) } else { None },
            pitch: (kind == AudioFxKind::PitchShift).then(|| Box::new(crate::pitch::PitchShifter::new())),
        }
    }

    pub fn matches(&self, kind: AudioFxKind) -> bool {
        self.kind == kind
    }
}

fn db(v: f32) -> f32 {
    10f32.powf(v / 20.0)
}

fn coef(ms: f32, rate: f32) -> f32 {
    (-1.0 / (ms.max(0.01) * 0.001 * rate)).exp()
}

/// Run one effect over a stereo interleaved buffer.
pub fn process(fx: &AudioFx, st: &mut FxState, rate: f32, buf: &mut [f32]) {
    if !fx.enabled {
        return;
    }
    use AudioFxKind::*;
    if fx.kind.is_repair() {
        let p: Vec<f32> = (0..fx.kind.params().len()).map(|i| fx.p(i)).collect();
        if let Some(r) = st.repair.as_mut() {
            crate::audio_repair::process(fx.kind, &p, r, rate, buf);
        }
        return;
    }
    match fx.kind {
        Gain => {
            let g = db(fx.p(0));
            buf.iter_mut().for_each(|s| *s *= g);
        }
        Equalizer => {
            st.filters[0].set(Shape::LowShelf, rate, 100.0, 0.707, fx.p(0));
            st.filters[1].set(Shape::Peak, rate, fx.p(2), 0.9, fx.p(1));
            st.filters[2].set(Shape::HighShelf, rate, 8000.0, 0.707, fx.p(3));
            for f in st.filters.iter_mut().take(3) {
                f.run_buf(buf);
            }
        }
        BassBoost => {
            st.filters[0].set(Shape::LowShelf, rate, fx.p(1), 0.8, fx.p(0));
            st.filters[0].run_buf(buf);
        }
        VoiceEnhance => {
            let k = fx.p(0) / 100.0;
            st.filters[0].set(Shape::HighPass, rate, 60.0 + 40.0 * k, 0.707, 0.0);
            st.filters[1].set(Shape::Peak, rate, 300.0, 1.0, -3.0 * k);
            st.filters[2].set(Shape::Peak, rate, 3200.0, 0.8, 6.0 * k);
            st.filters[3].set(Shape::HighShelf, rate, 10000.0, 0.707, 2.0 * k);
            for f in st.filters.iter_mut() {
                f.run_buf(buf);
            }
            // gentle levelling
            let (a, r) = (coef(5.0, rate), coef(200.0, rate));
            let th = db(-24.0);
            for fr in buf.chunks_exact_mut(2) {
                let x = fr[0].abs().max(fr[1].abs());
                st.env = if x > st.env { a * st.env + (1.0 - a) * x } else { r * st.env + (1.0 - r) * x };
                let g = if st.env > th { (th / st.env).powf(1.0 - 1.0 / (1.0 + 2.0 * k)) } else { 1.0 } * db(3.0 * k);
                fr[0] *= g;
                fr[1] *= g;
            }
        }
        HighPass => {
            st.filters[0].set(Shape::HighPass, rate, fx.p(0), 0.707, 0.0);
            st.filters[1].set(Shape::HighPass, rate, fx.p(0), 0.707, 0.0);
            st.filters[0].run_buf(buf);
            st.filters[1].run_buf(buf);
        }
        LowPass => {
            st.filters[0].set(Shape::LowPass, rate, fx.p(0), 0.707, 0.0);
            st.filters[1].set(Shape::LowPass, rate, fx.p(0), 0.707, 0.0);
            st.filters[0].run_buf(buf);
            st.filters[1].run_buf(buf);
        }
        Telephone => {
            let k = fx.p(0) / 100.0;
            st.filters[0].set(Shape::HighPass, rate, 450.0, 0.9, 0.0);
            st.filters[1].set(Shape::HighPass, rate, 450.0, 0.9, 0.0);
            st.filters[2].set(Shape::LowPass, rate, 3000.0, 0.9, 0.0);
            st.filters[3].set(Shape::LowPass, rate, 3000.0, 0.9, 0.0);
            for fr in buf.chunks_exact_mut(2) {
                for ch in 0..2 {
                    let dry = fr[ch];
                    let mut w = dry;
                    for f in st.filters.iter_mut() {
                        w = f.run(ch, w);
                    }
                    w = (w * 3.0).tanh() * 0.6;
                    fr[ch] = dry + (w - dry) * k;
                }
            }
        }
        Compressor => {
            let th = fx.p(0);
            let ratio = fx.p(1);
            let (a, r) = (coef(fx.p(2), rate), coef(fx.p(3), rate));
            let makeup = db(fx.p(4));
            for fr in buf.chunks_exact_mut(2) {
                let x = fr[0].abs().max(fr[1].abs());
                st.env = if x > st.env { a * st.env + (1.0 - a) * x } else { r * st.env + (1.0 - r) * x };
                let lvl = 20.0 * st.env.max(1e-6).log10();
                let over = lvl - th;
                let gr = if over > 0.0 { over - over / ratio } else { 0.0 };
                let g = db(-gr) * makeup;
                fr[0] *= g;
                fr[1] *= g;
            }
        }
        Limiter => {
            let ceil = db(fx.p(0));
            let r = coef(fx.p(1), rate);
            for fr in buf.chunks_exact_mut(2) {
                let x = fr[0].abs().max(fr[1].abs());
                let target = if x * st.gain > ceil { ceil / x } else { 1.0 };
                st.gain = if target < st.gain { target } else { r * st.gain + (1.0 - r) * target };
                fr[0] *= st.gain;
                fr[1] *= st.gain;
            }
        }
        NoiseGate => {
            let th = db(fx.p(0));
            let (a, r) = (coef(1.0, rate), coef(fx.p(1), rate));
            let ga = coef(2.0, rate);
            for fr in buf.chunks_exact_mut(2) {
                let x = fr[0].abs().max(fr[1].abs());
                st.env = if x > st.env { a * st.env + (1.0 - a) * x } else { r * st.env + (1.0 - r) * x };
                let target = if st.env > th { 1.0 } else { 0.0 };
                let c = if target > st.gain { ga } else { r };
                st.gain = c * st.gain + (1.0 - c) * target;
                fr[0] *= st.gain;
                fr[1] *= st.gain;
            }
        }
        Reverb => {
            let room = 0.7 + fx.p(0) / 100.0 * 0.28;
            let damp = fx.p(1) / 100.0 * 0.4;
            let wet = fx.p(2) / 100.0;
            let Some(rv) = st.reverb.as_mut() else { return };
            for fr in buf.chunks_exact_mut(2) {
                let input = (fr[0] + fr[1]) * 0.5 * 0.03;
                for ch in 0..2 {
                    let mut acc = 0.0;
                    for c in rv.combs[ch].iter_mut() {
                        acc += c.run(input, room, damp);
                    }
                    for a in rv.alls[ch].iter_mut() {
                        acc = a.run(acc);
                    }
                    fr[ch] = fr[ch] * (1.0 - wet * 0.5) + acc * wet * 3.0;
                }
            }
        }
        Echo => {
            let len = st.delay.len() / 2;
            if len == 0 {
                return;
            }
            let d = ((fx.p(0) / 1000.0 * rate) as usize).clamp(1, len - 1);
            let fb = fx.p(1) / 100.0;
            let mix = fx.p(2) / 100.0;
            for fr in buf.chunks_exact_mut(2) {
                let rp = (st.pos + len - d) % len;
                for ch in 0..2 {
                    let delayed = st.delay[rp * 2 + ch];
                    st.delay[st.pos * 2 + ch] = fr[ch] + delayed * fb;
                    fr[ch] += delayed * mix;
                }
                st.pos = (st.pos + 1) % len;
            }
        }
        Chorus => {
            let len = st.delay.len() / 2;
            if len < 4 {
                return;
            }
            let rate_hz = fx.p(0);
            let depth = fx.p(1) / 1000.0 * rate;
            let mix = fx.p(2) / 100.0;
            let base = 0.015 * rate;
            for fr in buf.chunks_exact_mut(2) {
                st.phase = (st.phase + rate_hz / rate).fract();
                for ch in 0..2 {
                    st.delay[st.pos * 2 + ch] = fr[ch];
                    let ph = st.phase + ch as f32 * 0.25;
                    let d = base + depth * (0.5 + 0.5 * (ph * std::f32::consts::TAU).sin());
                    let rpos = (st.pos as f32 - d).rem_euclid(len as f32);
                    let i0 = rpos as usize % len;
                    let i1 = (i0 + 1) % len;
                    let t = rpos.fract();
                    let v = st.delay[i0 * 2 + ch] * (1.0 - t) + st.delay[i1 * 2 + ch] * t;
                    fr[ch] = fr[ch] * (1.0 - mix * 0.5) + v * mix;
                }
                st.pos = (st.pos + 1) % len;
            }
        }
        Distortion => {
            let drive = 1.0 + fx.p(0) / 100.0 * 30.0;
            let mix = fx.p(1) / 100.0;
            let norm = drive.tanh();
            for s in buf.iter_mut() {
                let w = (*s * drive).tanh() / norm * 0.8;
                *s += (w - *s) * mix;
            }
        }
        StereoWidth => {
            let w = fx.p(0) / 100.0;
            for fr in buf.chunks_exact_mut(2) {
                let m = (fr[0] + fr[1]) * 0.5;
                let s = (fr[0] - fr[1]) * 0.5 * w;
                fr[0] = m + s;
                fr[1] = m - s;
            }
        }
        Mono => {
            for fr in buf.chunks_exact_mut(2) {
                let m = (fr[0] + fr[1]) * 0.5;
                fr[0] = m;
                fr[1] = m;
            }
        }
        PitchShift => {
            let ratio = crate::pitch::ratio(fx.p(0) + fx.p(1) / 100.0);
            if let Some(ps) = st.pitch.as_mut() {
                ps.process(buf, ratio, fx.p(2) / 100.0);
            }
        }
        DeNoise | DeReverb | DeHum | DeClick | DeClip | DeEss | RNNoise => {}
    }
}

pub fn new_state(kind: AudioFxKind, rate: f32) -> FxState {
    FxState::new(kind, rate)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(f: f32, rate: f32, n: usize) -> Vec<f32> {
        (0..n).flat_map(|i| {
            let v = (i as f32 / rate * f * std::f32::consts::TAU).sin() * 0.5;
            [v, v]
        }).collect()
    }

    fn rms(b: &[f32]) -> f32 {
        (b.iter().map(|x| x * x).sum::<f32>() / b.len() as f32).sqrt()
    }

    #[test]
    fn highpass_removes_low_frequencies() {
        let rate = 48000.0;
        let mut buf = sine(50.0, rate, 48000);
        let fx = AudioFx { kind: AudioFxKind::HighPass, enabled: true, params: vec![1000.0] };
        let mut st = new_state(fx.kind, rate);
        process(&fx, &mut st, rate, &mut buf);
        assert!(rms(&buf[48000..]) < 0.01, "{}", rms(&buf[48000..]));
    }

    #[test]
    fn compressor_reduces_loud_signal() {
        let rate = 48000.0;
        let mut buf = sine(440.0, rate, 48000);
        let before = rms(&buf);
        let mut fx = AudioFx::new(AudioFxKind::Compressor);
        fx.params[4] = 0.0;
        let mut st = new_state(fx.kind, rate);
        process(&fx, &mut st, rate, &mut buf);
        assert!(rms(&buf[48000..]) < before * 0.8);
    }

    #[test]
    fn all_effects_are_finite() {
        let rate = 44100.0;
        for k in AudioFxKind::ALL {
            let mut buf = sine(330.0, rate, 8192);
            let fx = AudioFx::new(k);
            let mut st = new_state(k, rate);
            process(&fx, &mut st, rate, &mut buf);
            assert!(buf.iter().all(|x| x.is_finite() && x.abs() < 8.0), "{k:?}");
        }
    }
}
