//! Recording from a microphone (voice-overs, narration).
//!
//! The input stream opens as soon as the recorder window does, so the level
//! meter works before recording. Samples are only kept between `start` and
//! `stop`, then written to a WAV file next to the project.

use anyhow::{Result, anyhow};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use parking_lot::Mutex;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Names of the microphones / inputs (the default first).
pub fn input_devices() -> Vec<String> {
    let host = cpal::default_host();
    let default = host.default_input_device().and_then(|d| d.description().ok()).map(|d| d.name().to_string());
    let mut names: Vec<String> = host
        .input_devices()
        .map(|it| it.filter_map(|d| d.description().ok().map(|d| d.name().to_string())).collect())
        .unwrap_or_default();
    names.dedup();
    if let Some(d) = default {
        names.retain(|n| *n != d);
        names.insert(0, d);
    }
    names
}

#[derive(Default)]
struct Shared {
    /// Interleaved samples (only while recording).
    data: Mutex<Vec<f32>>,
    recording: AtomicBool,
    /// Peak level (f32 bits) since the meter last read it.
    peak: AtomicU32,
    /// Samples that clipped while recording.
    clipped: AtomicU32,
    error: Mutex<Option<String>>,
}

pub struct Recorder {
    _stream: cpal::Stream,
    shared: Arc<Shared>,
    pub rate: u32,
    pub channels: u16,
    pub device: String,
    /// Smoothed meter value.
    level: f32,
}

impl Recorder {
    /// Open `device` (by name; `None` = the default input).
    pub fn open(device: Option<&str>) -> Result<Recorder> {
        let host = cpal::default_host();
        let dev = match device {
            Some(n) => host
                .input_devices()?
                .find(|d| d.description().map(|x| x.name() == n).unwrap_or(false))
                .or_else(|| host.default_input_device()),
            None => host.default_input_device(),
        }
        .ok_or_else(|| anyhow!("no microphone found"))?;
        let name = dev.description().map(|d| d.name().to_string()).unwrap_or_else(|_| "Microphone".into());
        let supported = dev.default_input_config()?;
        let fmt = supported.sample_format();
        let mut config: cpal::StreamConfig = supported.into();
        // voices are mono or stereo; more channels (audio interfaces) keep the first two
        let channels = config.channels.max(1);
        config.buffer_size = cpal::BufferSize::Default;
        let shared = Arc::new(Shared::default());
        let stream = match fmt {
            cpal::SampleFormat::F32 => build::<f32>(&dev, &config, shared.clone())?,
            cpal::SampleFormat::I16 => build::<i16>(&dev, &config, shared.clone())?,
            cpal::SampleFormat::U16 => build::<u16>(&dev, &config, shared.clone())?,
            cpal::SampleFormat::I32 => build::<i32>(&dev, &config, shared.clone())?,
            cpal::SampleFormat::F64 => build::<f64>(&dev, &config, shared.clone())?,
            f => return Err(anyhow!("unsupported microphone format {f:?}")),
        };
        stream.play()?;
        Ok(Recorder { _stream: stream, shared, rate: config.sample_rate, channels, device: name, level: 0.0 })
    }

    pub fn start(&self) {
        self.shared.data.lock().clear();
        self.shared.clipped.store(0, Ordering::Relaxed);
        self.shared.recording.store(true, Ordering::Release);
    }


    /// Stop and hand over the recording (interleaved, `channels` wide).
    pub fn stop(&self) -> Vec<f32> {
        self.shared.recording.store(false, Ordering::Release);
        std::mem::take(&mut *self.shared.data.lock())
    }

    /// Seconds recorded so far.
    pub fn seconds(&self) -> f64 {
        self.shared.data.lock().len() as f64 / (self.rate.max(1) as f64 * self.channels.max(1) as f64)
    }

    /// Meter level 0..1 (peak, falling back smoothly).
    pub fn level(&mut self) -> f32 {
        let p = f32::from_bits(self.shared.peak.swap(0, Ordering::Relaxed));
        self.level = p.max(self.level * 0.9);
        self.level
    }

    pub fn clipped(&self) -> u32 {
        self.shared.clipped.load(Ordering::Relaxed)
    }

    pub fn error(&self) -> Option<String> {
        self.shared.error.lock().clone()
    }
}

fn build<T>(dev: &cpal::Device, config: &cpal::StreamConfig, shared: Arc<Shared>) -> Result<cpal::Stream>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    let err_shared = shared.clone();
    let stream = dev.build_input_stream(
        *config,
        move |data: &[T], _: &cpal::InputCallbackInfo| {
            let mut peak = 0.0f32;
            let rec = shared.recording.load(Ordering::Acquire);
            let mut clipped = 0;
            let mut buf = if rec { Some(shared.data.lock()) } else { None };
            for s in data {
                let v: f32 = cpal::Sample::from_sample(*s);
                let a = v.abs();
                peak = peak.max(a);
                if a >= 0.999 {
                    clipped += 1;
                }
                if let Some(b) = buf.as_mut() {
                    b.push(v);
                }
            }
            drop(buf);
            if rec && clipped > 0 {
                shared.clipped.fetch_add(clipped, Ordering::Relaxed);
            }
            let old = f32::from_bits(shared.peak.load(Ordering::Relaxed));
            if peak > old {
                shared.peak.store(peak.to_bits(), Ordering::Relaxed);
            }
        },
        move |e: cpal::Error| {
            *err_shared.error.lock() = Some(e.to_string());
        },
        None,
    )?;
    Ok(stream)
}

/// Microphones on an audio interface arrive as "stereo" with the voice on
/// one input and silence (or the same signal) on the other. Keep just the
/// voice, as mono, so it plays in the middle instead of in one ear.
pub fn fold_to_voice(data: Vec<f32>, channels: u16) -> (Vec<f32>, u16) {
    let ch = channels.max(1) as usize;
    if ch < 2 {
        return (data, channels.max(1));
    }
    let frames = data.len() / ch;
    let mut energy = vec![0.0f64; ch];
    let mut diff = 0.0f64;
    for f in data.chunks_exact(ch) {
        for (e, s) in energy.iter_mut().zip(f) {
            *e += (*s as f64) * (*s as f64);
        }
        diff += ((f[0] - f[1]) as f64).powi(2);
    }
    let (l, r) = (energy[0], energy[1]);
    let loud = l.max(r);
    if frames == 0 || loud <= 0.0 {
        return (data, 2);
    }
    let pick = |c: usize| -> Vec<f32> { data.chunks_exact(ch).map(|f| f[c]).collect() };
    if r < loud * 1e-3 {
        (pick(0), 1)
    } else if l < loud * 1e-3 {
        (pick(1), 1)
    } else if diff < loud * 1e-4 {
        // the same signal on both: a mono microphone
        (pick(0), 1)
    } else if ch > 2 {
        (data.chunks_exact(ch).flat_map(|f| [f[0], f[1]]).collect(), 2)
    } else {
        (data, 2)
    }
}

/// Write a 24-bit PCM WAV (`channels` interleaved, at most two kept).
pub fn write_wav(path: &Path, data: &[f32], rate: u32, channels: u16) -> Result<()> {
    let ch_in = channels.max(1) as usize;
    let ch = ch_in.min(2);
    let frames = data.len() / ch_in;
    let bytes = (frames * ch * 3) as u32;
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    f.write_all(b"RIFF")?;
    f.write_all(&(36 + bytes).to_le_bytes())?;
    f.write_all(b"WAVEfmt ")?;
    f.write_all(&16u32.to_le_bytes())?;
    f.write_all(&1u16.to_le_bytes())?; // PCM
    f.write_all(&(ch as u16).to_le_bytes())?;
    f.write_all(&rate.to_le_bytes())?;
    f.write_all(&(rate * ch as u32 * 3).to_le_bytes())?;
    f.write_all(&(ch as u16 * 3).to_le_bytes())?;
    f.write_all(&24u16.to_le_bytes())?;
    f.write_all(b"data")?;
    f.write_all(&bytes.to_le_bytes())?;
    for fr in data.chunks_exact(ch_in) {
        for s in &fr[..ch] {
            let v = (s.clamp(-1.0, 1.0) * 8_388_607.0).round() as i32;
            f.write_all(&v.to_le_bytes()[..3])?;
        }
    }
    f.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_is_readable_by_the_decoder() {
        crate::media::init();
        let dir = std::env::temp_dir().join(format!("ms-rec-{}", std::process::id()));
        let p = dir.join("take.wav");
        let rate = 48_000;
        // 0.5 s of a 440 Hz tone in the left channel, silence right, + a third channel
        let data: Vec<f32> = (0..rate / 2).flat_map(|i| [(i as f32 / rate as f32 * 440.0 * std::f32::consts::TAU).sin() * 0.5, 0.0, 0.9]).collect();
        write_wav(&p, &data, rate, 3).unwrap();
        let m = crate::media::probe(&p).unwrap();
        assert!(m.has_audio && !m.has_video);
        assert!((m.duration - 0.5).abs() < 0.01, "duration {}", m.duration);
        let buf = crate::media::decode_audio(&p, rate).unwrap();
        let peak_l = (0..buf.frames()).map(|i| buf.sample(i as f64).0.abs()).fold(0.0f32, f32::max);
        let peak_r = (0..buf.frames()).map(|i| buf.sample(i as f64).1.abs()).fold(0.0f32, f32::max);
        assert!((peak_l - 0.5).abs() < 0.01, "left {peak_l}");
        assert!(peak_r < 0.001, "right {peak_r}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn interface_inputs_fold_to_a_centred_voice() {
        let voice = |i: usize| (i as f32 * 0.05).sin() * 0.4;
        // voice on input 1, input 2 empty
        let (m, ch) = fold_to_voice((0..1000).flat_map(|i| [voice(i), 0.0]).collect(), 2);
        assert_eq!((ch, m.len()), (1, 1000));
        assert_eq!(m[10], voice(10));
        // voice on input 2 only
        let (m, ch) = fold_to_voice((0..1000).flat_map(|i| [0.0, voice(i)]).collect(), 2);
        assert_eq!((ch, m[10]), (1, voice(10)));
        // a mono microphone sent to both
        let (_, ch) = fold_to_voice((0..1000).flat_map(|i| [voice(i), voice(i)]).collect(), 2);
        assert_eq!(ch, 1);
        // real stereo stays stereo
        let (m, ch) = fold_to_voice((0..1000).flat_map(|i| [voice(i), voice(i + 7) * 0.8]).collect(), 2);
        assert_eq!((ch, m.len()), (2, 2000));
    }
}
