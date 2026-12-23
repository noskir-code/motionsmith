//! Headless command-line rendering (like After Effects' `aerender`).
//!
//! ```text
//! motionsmith render <project.msproj> <output> [--format mp4|hevc|av1|webm|prores|ffv1|gif|png|m4a|mp3|wav|flac]
//!                                              [--quality draft|good|high|best] [--size WxH] [--hw auto|…]
//! motionsmith slideshow <output> <media files...>   quick montage with transitions, titles and music
//! motionsmith bench-playback <project.msproj> [--from S] [--seconds N] [--size WxH] [--mode gpu|cpu|both]
//! ```

use crate::audio::AudioMap;
use crate::effects::{Effect, EffectKind};
use crate::export::{self, ExportSettings, Format, Quality};
use crate::keyframe::Anim;
use crate::media;
use crate::model::*;
use crate::transitions::{Transition, TransitionKind};
use anyhow::{Result, anyhow, bail};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub fn run(args: &[String]) -> Option<Result<()>> {
    match args.first().map(|s| s.as_str()) {
        Some("render") => Some(render_cmd(&args[1..])),
        Some("slideshow") => Some(slideshow_cmd(&args[1..])),
        Some("bench-playback") => Some(bench_playback(&args[1..])),
        Some("install-desktop") => Some(crate::desktop::install().map(|p| println!("Installed {}", p.display()))),
        Some("export-icon") => Some(match args.get(1) {
            Some(p) => {
                let size = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(512);
                let path = std::path::Path::new(p);
                if args.iter().any(|a| a == "--project") {
                    // project-file (document) icon, for packaging
                    std::fs::write(path, crate::desktop::encode_png(size, size, &crate::assets::file_icon_rgba(size))).map_err(Into::into)
                } else {
                    crate::desktop::write_logo_png(path, size).map_err(Into::into)
                }
            }
            None => Err(anyhow!("usage: motionsmith export-icon <file.png> [size] [--project]")),
        }),
        Some("--help") | Some("-h") => {
            println!(
                "Motionsmith video editor\n\n  motionsmith [project.msproj]          open the editor\n  motionsmith render <project> <out> [--format F] [--quality Q] [--size WxH] [--hw auto|nvenc|qsv|amf|vaapi|videotoolbox]\n  motionsmith slideshow <out> <files...>\n  motionsmith bench-playback <project> [--from S] [--seconds N] [--size WxH] [--mode gpu|cpu|both]   how fast playback runs\n  motionsmith install-desktop           add the app + icon to the desktop menu / taskbar\n  motionsmith export-icon <file.png> [size] [--project]"
            );
            Some(Ok(()))
        }
        _ => None,
    }
}

fn parse_format(s: &str) -> Result<Format> {
    Ok(match s {
        "mp4" | "h264" => Format::Mp4H264,
        "hevc" | "h265" => Format::Mp4H265,
        "av1" => Format::Mp4Av1,
        "webm" | "vp9" => Format::WebmVp9,
        "prores" | "mov" => Format::MovProRes,
        "ffv1" | "mkv" => Format::MkvLossless,
        "gif" => Format::Gif,
        "png" => Format::PngSequence,
        "m4a" | "aac" => Format::M4a,
        "mp3" => Format::Mp3,
        "wav" => Format::Wav,
        "flac" => Format::Flac,
        _ => bail!("unknown format {s}"),
    })
}

fn guess_format(out: &Path) -> Format {
    match out.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "webm" => Format::WebmVp9,
        "mov" => Format::MovProRes,
        "mkv" => Format::MkvLossless,
        "gif" => Format::Gif,
        "png" => Format::PngSequence,
        "m4a" => Format::M4a,
        "mp3" => Format::Mp3,
        "wav" => Format::Wav,
        "flac" => Format::Flac,
        _ => Format::Mp4H264,
    }
}

fn load_audio(p: &Project) -> AudioMap {
    let mut map = AudioMap::new();
    for m in &p.media {
        if m.has_audio {
            match media::decode_audio(&m.path, p.settings.sample_rate) {
                Ok(b) => {
                    map.insert(m.id, Arc::new(b));
                }
                Err(e) => eprintln!("warning: audio of {}: {e}", m.name),
            }
        }
    }
    map
}

pub fn export_blocking(p: Project, out: PathBuf, format: Format, quality: Quality, size: Option<(u32, u32)>, hw: crate::hwaccel::HwEncoder) -> Result<()> {
    let audio = load_audio(&p);
    let (w, h) = size.unwrap_or((p.settings.width, p.settings.height));
    let range = p.work_area.unwrap_or((0.0, p.duration()));
    let settings = ExportSettings { path: out.clone(), format, width: w, height: h, quality, range, hw, embed_subs: true, sidecar_subs: false };
    // GPU mode (the app's setting): frames put together on the graphics card
    let gpu = if crate::config::AppConfig::load().hw.gpu_playback { crate::gpu::GpuContext::headless() } else { None };
    let job = export::start(Arc::new(p), audio, settings, gpu);
    let mut last = String::new();
    loop {
        std::thread::sleep(std::time::Duration::from_millis(200));
        let st = job.status.lock().clone();
        let line = if st.total > 0 {
            format!("{} {}/{} frames ({:.0}%)", st.stage, st.frame, st.total, st.frame as f64 * 100.0 / st.total as f64)
        } else {
            st.stage.clone()
        };
        if line != last {
            eprint!("\r{line:<70}");
            last = line;
        }
        if st.done {
            eprintln!();
            if let Some(e) = st.error {
                bail!(e);
            }
            eprintln!("Wrote {} in {:.1}s", out.display(), st.elapsed);
            return Ok(());
        }
    }
}

fn render_cmd(args: &[String]) -> Result<()> {
    if args.len() < 2 {
        bail!("usage: motionsmith render <project.msproj> <output> [--format F] [--quality Q] [--size WxH] [--hw auto|nvenc|qsv|amf|vaapi|videotoolbox]");
    }
    let p = Project::load(Path::new(&args[0]))?;
    let out = PathBuf::from(&args[1]);
    let mut format = guess_format(&out);
    let mut quality = Quality::High;
    let mut size = None;
    let mut hw = crate::hwaccel::HwEncoder::Off;
    let mut i = 2;
    while i < args.len() {
        let v = args.get(i + 1).ok_or_else(|| anyhow!("missing value for {}", args[i]))?;
        match args[i].as_str() {
            "--format" => format = parse_format(v)?,
            "--quality" => {
                quality = match v.as_str() {
                    "draft" => Quality::Draft,
                    "good" => Quality::Good,
                    "high" => Quality::High,
                    "best" => Quality::Best,
                    _ => bail!("unknown quality {v}"),
                }
            }
            "--size" => {
                let (w, h) = v.split_once('x').ok_or_else(|| anyhow!("size must be WxH"))?;
                size = Some((w.parse()?, h.parse()?));
            }
            "--hw" => {
                use crate::hwaccel::HwEncoder as H;
                hw = match v.as_str() {
                    "off" => H::Off,
                    "auto" => H::Auto,
                    "nvenc" => H::Nvenc,
                    "qsv" => H::Qsv,
                    "amf" => H::Amf,
                    "vaapi" => H::Vaapi,
                    "videotoolbox" => H::VideoToolbox,
                    _ => bail!("unknown hardware encoder {v} (off, auto, nvenc, qsv, amf, vaapi, videotoolbox)"),
                }
            }
            other => bail!("unknown option {other}"),
        }
        i += 2;
    }
    export_blocking(p, out, format, quality, size, hw)
}

/// Build a quick montage: visuals on V1 with transitions, audio on A3,
/// an animated title and a lower-third.
pub fn build_slideshow(files: &[PathBuf]) -> Result<Project> {
    let mut p = Project::default();
    p.name = "Slideshow".into();
    let v1 = p.tracks[0].id;
    let v2 = p.tracks[1].id;
    let titles = p.tracks[2].id;
    let a1 = p.tracks[3].id;
    let music = p.tracks[5].id;
    let mut t = 0.0;
    let kinds = [TransitionKind::Glitch, TransitionKind::Heart, TransitionKind::FilmBurn, TransitionKind::WhipLeft];
    let mut n = 0;
    for f in files {
        let m = media::probe(f)?;
        p.media.push(m.clone());
        match m.kind {
            MediaKind::Audio => {
                let mut c = Clip::new(music, &m.name, ClipSource::Media(m.id), 0.0, m.duration);
                c.audio.fade_out = 1.0;
                c.audio_fx.push(crate::audio_fx::AudioFx::new(crate::audio_fx::AudioFxKind::Equalizer));
                c.audio_fx.push(crate::audio_fx::AudioFx::new(crate::audio_fx::AudioFxKind::Compressor));
                c.audio.volume = Anim::new(-6.0);
                p.clips.push(c);
            }
            _ => {
                let dur = if m.kind == MediaKind::Image { 3.0 } else { m.duration.min(4.0) };
                let mut c = Clip::new(v1, &m.name, ClipSource::Media(m.id), t, dur);
                if n > 0 {
                    c.transition_in = Some(Transition::new(kinds[n % kinds.len()], 0.8));
                }
                if m.kind == MediaKind::Image {
                    // Ken Burns zoom
                    c.transform.scale.toggle_stopwatch(0.0);
                    c.transform.scale.set_key(dur, 120.0);
                }
                if m.has_audio {
                    let link = new_id();
                    c.link = Some(link);
                    let mut a = Clip::new(a1, &m.name, ClipSource::Media(m.id), t, dur);
                    a.link = Some(link);
                    a.transition_in = c.transition_in.clone();
                    p.clips.push(a);
                }
                p.clips.push(c);
                t += dur;
                n += 1;
            }
        }
    }
    let total = p.duration().max(t);
    if let Some(tr) = p.track_mut(music) {
        tr.audio_fx.push(crate::audio_fx::AudioFx::new(crate::audio_fx::AudioFxKind::Reverb));
    }
    // snow on the last visual, blur masked to the centre of the first
    if let Some(last) = p.clips.iter_mut().filter(|c| c.track == v1).max_by(|a, b| a.start.partial_cmp(&b.start).unwrap()) {
        last.effects.push(Effect::new(EffectKind::Snow));
        last.effects.push(Effect::new(EffectKind::Letterbox));
    }
    // AE / Resolve style: masks on the still image, colour wheels + custom transition on the fractal
    let mut by_start: Vec<Id> = {
        let mut v: Vec<&Clip> = p.clips.iter().filter(|c| c.track == v1).collect();
        v.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap());
        v.iter().map(|c| c.id).collect()
    };
    if by_start.len() >= 3 {
        if let Some(c) = p.clip_mut(by_start[1]) {
            let mut pen = crate::mask::Mask::new(crate::mask::MaskKind::Pen);
            pen.points = vec![[0.05, 0.05], [0.95, 0.1], [0.8, 0.95], [0.15, 0.85]];
            pen.feather = Anim::new(30.0);
            c.masks.push(pen);
            let mut hole = crate::mask::Mask::new(crate::mask::MaskKind::Ellipse);
            hole.mode = crate::mask::MaskMode::Subtract;
            hole.w = Anim::new(0.25);
            hole.h = Anim::new(0.3);
            hole.x = Anim::new(0.62);
            c.masks.push(hole);
        }
        if let Some(c) = p.clip_mut(by_start[2]) {
            let mut wheels = Effect::new(EffectKind::ColorWheels);
            wheels.params[8] = Anim::new(0.25);
            wheels.params[2] = Anim::new(0.1);
            c.effects.insert(0, wheels);
            c.transition_in = Some(Transition::custom(crate::transitions::custom_presets()[0].1.clone(), 0.8));
        }
    }
    by_start.clear();
    // particle layer on its own track
    let ptrack = p.add_track(TrackKind::Video);
    let fw = crate::particles::presets()[0].1.clone();
    p.clips.push(Clip::new(ptrack, "Fireworks", ClipSource::Particles(fw), 0.0, total));
    if let Some(first) = p.clips.iter_mut().filter(|c| c.track == v1).min_by(|a, b| a.start.partial_cmp(&b.start).unwrap()) {
        let mut blur = Effect::new(EffectKind::Mosaic);
        blur.mask = Some(crate::effects::EffectMask::default());
        first.effects.push(blur);
    }
    let mut title = TitleData::default();
    title.text = "Motionsmith".into();
    title.animation = TextAnimation::ZoomIn;
    title.outline_width = 3.0;
    title.gradient = Some([1.0, 0.3, 0.6, 1.0]);
    title.gradient_angle = 0.0;
    title.color = [1.0, 0.9, 0.2, 1.0];
    title.glow = 16.0;
    p.clips.push(Clip::new(titles, "Title", ClipSource::Title(title), 0.3, 2.5));
    let mut lower = TitleData::default();
    lower.text = "Lower third caption".into();
    lower.size = 48.0;
    lower.pos_x = 0.3;
    lower.pos_y = 0.85;
    lower.animation = TextAnimation::Bounce;
    lower.box_radius = 16.0;
    lower.box_color = [0.05, 0.3, 0.7, 0.85];
    lower.box_padding = 16.0;
    p.clips.push(Clip::new(titles, "Lower third", ClipSource::Title(lower), 3.0, 3.0));
    // picture-in-picture with drop shadow on V2 using the first visual
    if let Some(first) = p.clips.iter().find(|c| c.track == v1).cloned() {
        let mut pip = first.clone();
        pip.id = new_id();
        pip.track = v2;
        pip.link = None;
        pip.transition_in = None;
        pip.start = (total * 0.5).min(total - 1.0).max(0.0);
        pip.duration = 2.0f64.min(total - pip.start).max(0.5);
        pip.transform = Transform::default();
        pip.transform.scale = Anim::new(30.0);
        pip.transform.x = Anim::new(p.settings.width as f32 * 0.3);
        pip.transform.y = Anim::new(-(p.settings.height as f32) * 0.28);
        pip.transform.rotation.toggle_stopwatch(0.0);
        pip.transform.rotation.set_key(pip.duration, 15.0);
        pip.effects.push(Effect::new(EffectKind::DropShadow));
        pip.effects.push(Effect::new(EffectKind::BlackWhite));
        if let Some(tr) = p.tracks.iter_mut().find(|t| t.id == v2) {
            tr.effects.push(Effect::new(EffectKind::Vhs));
        }
        pip.transition_in = Some(Transition::new(TransitionKind::ZoomIn, 0.5));
        p.clips.push(pip);
    }
    Ok(p)
}

fn slideshow_cmd(args: &[String]) -> Result<()> {
    if args.len() < 2 {
        bail!("usage: motionsmith slideshow <output> <files...>");
    }
    let out = PathBuf::from(&args[0]);
    let files: Vec<PathBuf> = args[1..].iter().map(PathBuf::from).collect();
    let p = build_slideshow(&files)?;
    let proj_path = out.with_extension("msproj");
    p.save(&proj_path)?;
    eprintln!("Saved project {}", proj_path.display());
    let fmt = guess_format(&out);
    export_blocking(p, out, fmt, Quality::Good, None, crate::hwaccel::HwEncoder::Off)
}

/// Render a stretch of the timeline as playback does (GPU mode: the frame
/// put together on the GPU, CPU mode: on the processor), frame after frame
/// as fast as possible, and say how many frames a second that makes.
fn bench_playback(args: &[String]) -> Result<()> {
    let usage = "usage: motionsmith bench-playback <project.msproj> [--from S] [--seconds N] [--size WxH] [--mode gpu|cpu|both]";
    let path = args.first().ok_or_else(|| anyhow!(usage))?;
    let p = Project::load(Path::new(path))?;
    let (mut from, mut secs, mut size, mut mode) = (0.0, 5.0, None, "both".to_string());
    let mut i = 1;
    while i < args.len() {
        let v = args.get(i + 1).ok_or_else(|| anyhow!(usage))?;
        match args[i].as_str() {
            "--from" => from = v.parse()?,
            "--seconds" => secs = v.parse()?,
            "--size" => {
                let (w, h) = v.split_once('x').ok_or_else(|| anyhow!("size must be WxH"))?;
                size = Some((w.parse::<usize>()?, h.parse::<usize>()?));
            }
            "--mode" => mode = v.clone(),
            _ => bail!(usage),
        }
        i += 2;
    }
    let (w, h) = size.unwrap_or((p.settings.width as usize, p.settings.height as usize));
    let fps = p.settings.fps();
    let frames = ((secs * fps).round() as i64).max(1);
    let start = p.settings.frame_of(from);
    let gpu_ctx = if mode != "cpu" { crate::gpu::GpuContext::headless() } else { None };
    if mode != "cpu" && gpu_ctx.is_none() {
        eprintln!("no GPU found: CPU mode only");
    }
    for gpu in [true, false] {
        if (gpu && mode == "cpu") || (!gpu && mode == "gpu") {
            continue;
        }
        let mut comp = if gpu { gpu_ctx.as_ref().and_then(|g| g.compositor()) } else { None };
        if gpu && comp.is_none() {
            continue;
        }
        let mut r = crate::render::Renderer::new();
        r.yuv_sources = comp.is_some();
        let (mut times, mut on_gpu) = (Vec::new(), 0);
        let t_all = std::time::Instant::now();
        for f in start..start + frames {
            let t = p.settings.time_of(f);
            let t0 = std::time::Instant::now();
            let drawn = comp.as_mut().and_then(|c| {
                let plan = crate::cpu::limited(|| r.plan(&p, t, w, h))?;
                let fr = c.draw(&plan)?;
                c.wait();
                Some(fr)
            });
            if drawn.is_some() {
                on_gpu += 1;
            } else {
                let _ = crate::cpu::limited(|| r.render(&p, t, w, h));
            }
            times.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        let total = t_all.elapsed().as_secs_f64();
        // the first frames open decoders: leave them out of the averages
        let warm = &times[(times.len() / 10).min(5)..];
        let avg = warm.iter().sum::<f64>() / warm.len().max(1) as f64;
        let mut sorted = warm.to_vec();
        sorted.sort_by(f64::total_cmp);
        let p95 = sorted.get(((sorted.len().max(1) - 1) as f64 * 0.95) as usize).copied().unwrap_or(0.0);
        let max = sorted.last().copied().unwrap_or(0.0);
        let line = format!(
            "bench {} mode {w}×{h}: {:.1} fps possible (project {:.2} fps), {:.1} ms average / {:.1} ms 95th / {:.1} ms max, {frames} frames in {:.1} s, {:.0} % put together on the GPU",
            if gpu { "GPU" } else { "CPU" },
            1000.0 / avg.max(1e-6),
            fps,
            avg,
            p95,
            max,
            total,
            on_gpu as f64 / frames as f64 * 100.0
        );
        println!("{line}");
        crate::fps::log(&format!("{line} ({})", Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
    }
    Ok(())
}

#[cfg(test)]
mod bench_project {
    use super::*;

    /// Writes a playback benchmark project (BENCH_VIDEO → BENCH_OUT): video
    /// with effects, an animated title and snow.
    #[test]
    #[ignore]
    fn make_bench_project() {
        let (Some(video), Some(out)) = (std::env::var_os("BENCH_VIDEO"), std::env::var_os("BENCH_OUT")) else { return };
        let mut p = Project::default();
        p.settings.width = 1920;
        p.settings.height = 1080;
        while p.video_tracks().count() < 3 {
            p.add_track(TrackKind::Video);
        }
        let v: Vec<Id> = p.video_tracks().map(|t| t.id).collect();
        let m = media::probe(Path::new(&video)).expect("probed");
        let (mid, dur) = (m.id, m.duration.min(10.0));
        p.media.push(m);
        let mut c = Clip::new(v[0], "street", ClipSource::Media(mid), 0.0, dur);
        for (k, vals) in [(EffectKind::Exposure, vec![0.2]), (EffectKind::HueSaturation, vec![10.0, 20.0, 0.0]), (EffectKind::GaussianBlur, vec![4.0]), (EffectKind::Vignette, vec![])] {
            let mut e = Effect::new(k);
            for (i, x) in vals.into_iter().enumerate() {
                e.params[i] = Anim::new(x);
            }
            c.effects.push(e);
        }
        p.clips.push(c);
        let td = TitleData { text: "Benchmark".into(), size: 120.0, shadow: true, shadow_blur: 8.0, glow: 10.0, outline_width: 3.0, animation: TextAnimation::Wave, ..Default::default() };
        p.clips.push(Clip::new(v[1], "title", ClipSource::Title(td), 0.0, dur));
        let snow = crate::particles::presets().into_iter().find(|(n, _)| n.contains("Snow")).map(|x| x.1).unwrap_or_default();
        p.clips.push(Clip::new(v[2], "snow", ClipSource::Particles(snow), 0.0, dur));
        p.save(Path::new(&out)).expect("saved");
    }
}
