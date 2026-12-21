//! Media I/O: probing, frame-accurate video decoding (with in-house YUV→RGB
//! conversion), full audio decoding + resampling (rubato), thumbnails and
//! waveform peaks.

use crate::img::Img;
use crate::model::{Id, MediaItem, MediaKind, new_id};
use anyhow::{Context as _, Result, anyhow, bail};
use ffmpeg_the_third as ff;
use ff::format::Pixel;
use ff::util::frame;
use parking_lot::RwLock;
use rayon::prelude::*;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub fn init() {
    let _ = ff::init();
    ff::util::log::set_level(ff::util::log::Level::Error);
}

pub const IMAGE_DEFAULT_DURATION: f64 = 5.0;

// ------------------------------------------------------------------ probe

pub fn probe(path: &Path) -> Result<MediaItem> {
    if crate::assets::is_svg(path) {
        let data = std::fs::read(path)?;
        let (w, h) = crate::assets::svg_size(&data).ok_or_else(|| anyhow!("{}: not a valid SVG", path.display()))?;
        // store a high-resolution raster size (long side 2048) so it scales cleanly
        let k = 2048.0 / w.max(h).max(1.0);
        return Ok(MediaItem {
            id: new_id(),
            path: path.to_path_buf(),
            name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            kind: MediaKind::Image,
            duration: IMAGE_DEFAULT_DURATION,
            width: (w * k).round().max(1.0) as u32,
            height: (h * k).round().max(1.0) as u32,
            fps: 30.0,
            has_video: true,
            has_audio: false,
            audio_rate: 0,
            audio_channels: 0,
            codec: "svg (vector)".into(),
        });
    }
    let ictx = ff::format::input(path).with_context(|| format!("cannot open {}", path.display()))?;
    let fmt_name = ictx.format().name().to_string();
    let mut item = MediaItem {
        id: new_id(),
        path: path.to_path_buf(),
        name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        kind: MediaKind::Video,
        duration: 0.0,
        width: 0,
        height: 0,
        fps: 0.0,
        has_video: false,
        has_audio: false,
        audio_rate: 0,
        audio_channels: 0,
        codec: String::new(),
    };
    let container_dur = if ictx.duration() > 0 { ictx.duration() as f64 / 1_000_000.0 } else { 0.0 };

    let video = ictx.streams().filter(|s| s.parameters().medium() == ff::media::Type::Video).find(|s| {
        !s.disposition().contains(ff::format::stream::Disposition::ATTACHED_PIC)
    });
    if let Some(s) = video {
        let ctx = ff::codec::context::Context::from_parameters(s.parameters())?;
        let dec = ctx.decoder().video()?;
        item.width = dec.width();
        item.height = dec.height();
        item.has_video = item.width > 0;
        let r = s.avg_frame_rate();
        let r2 = s.rate();
        item.fps = if r.denominator() != 0 && r.numerator() > 0 {
            f64::from(r)
        } else if r2.denominator() != 0 && r2.numerator() > 0 {
            f64::from(r2)
        } else {
            30.0
        };
        item.codec = s.parameters().id().name().to_string();
        let sd = if s.duration() > 0 { s.duration() as f64 * f64::from(s.time_base()) } else { 0.0 };
        item.duration = if sd > 0.0 { sd } else { container_dur };
        let is_image = fmt_name.contains("image2")
            || fmt_name.ends_with("_pipe")
            || fmt_name == "webp_pipe"
            || (s.frames() <= 1 && item.duration <= 0.1);
        if is_image {
            item.kind = MediaKind::Image;
            item.duration = IMAGE_DEFAULT_DURATION;
        }
    }
    if let Some(s) = ictx.streams().best(ff::media::Type::Audio) {
        let ctx = ff::codec::context::Context::from_parameters(s.parameters())?;
        let dec = ctx.decoder().audio()?;
        item.has_audio = true;
        item.audio_rate = dec.rate();
        item.audio_channels = dec.ch_layout().channels() as u16;
        if !item.has_video {
            item.kind = MediaKind::Audio;
            item.codec = s.parameters().id().name().to_string();
            let sd = if s.duration() > 0 { s.duration() as f64 * f64::from(s.time_base()) } else { 0.0 };
            item.duration = if sd > 0.0 { sd } else { container_dur };
        }
    }
    if !item.has_video && !item.has_audio {
        bail!("{}: no audio or video streams", path.display());
    }
    if item.kind == MediaKind::Image {
        item.has_audio = false;
    }
    if item.duration <= 0.0 {
        item.duration = IMAGE_DEFAULT_DURATION;
    }
    Ok(item)
}

pub fn is_media_file(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).map(|e| {
        let e = e.to_ascii_lowercase();
        VIDEO_EXT.contains(&e.as_str()) || IMAGE_EXT.contains(&e.as_str()) || AUDIO_EXT.contains(&e.as_str())
    }).unwrap_or(false)
}

/// File extensions offered in the import dialog (everything FFmpeg commonly reads, plus SVG).
pub const VIDEO_EXT: &[&str] = &[
    "mp4", "m4v", "mov", "qt", "mkv", "webm", "avi", "divx", "xvid", "flv", "f4v", "wmv", "asf", "mpg", "mpeg", "mpe", "m1v",
    "m2v", "vob", "ts", "mts", "m2ts", "tod", "3gp", "3g2", "ogv", "ogm", "mxf", "dv", "rm", "rmvb", "nut", "y4m", "h264",
    "264", "h265", "265", "hevc", "ivf", "mjpeg", "mjpg", "gif", "apng", "swf", "bik", "nsv", "amv",
];
pub const IMAGE_EXT: &[&str] = &[
    "png", "jpg", "jpeg", "jpe", "jfif", "bmp", "dib", "tif", "tiff", "webp", "tga", "dds", "exr", "hdr", "dpx", "psd",
    "ppm", "pgm", "pbm", "pam", "pcx", "sgi", "rgb", "xbm", "xwd", "qoi", "jp2", "j2k", "jxl", "avif", "heic", "heif",
    "ico", "cur", "svg", "svgz",
];
pub const AUDIO_EXT: &[&str] = &[
    "mp3", "wav", "wave", "flac", "ogg", "oga", "opus", "m4a", "m4b", "aac", "adts", "wma", "aiff", "aif", "aifc", "caf",
    "ac3", "eac3", "dts", "mka", "mp2", "mpa", "amr", "awb", "au", "snd", "wv", "ape", "tta", "spx", "alac", "w64", "voc",
    "mid", "gsm", "ra",
];

// ------------------------------------------------------------------ colour conversion

#[derive(Clone, Copy)]
enum Layout {
    /// Planar YUV with chroma subsampling shifts and bit depth.
    Planar { ssx: u32, ssy: u32, depth: u32, alpha: bool },
    /// Semi-planar (NV12/NV21/P010).
    Semi { vu: bool, depth16: bool },
    /// Packed 8-bit RGB(A): byte offsets of r,g,b,(a), bytes per pixel.
    Packed { r: usize, g: usize, b: usize, a: Option<usize>, bpp: usize },
    Gray,
    /// Packed 4:2:2 (YUYV / UYVY): offsets of Y0, U, Y1, V.
    Yuyv { y0: usize, u: usize, y1: usize, v: usize },
    Gbrp,
}

fn layout_of(fmt: Pixel) -> Option<(Layout, bool)> {
    use Pixel::*;
    // (layout, forced full range)
    Some(match fmt {
        YUV420P => (Layout::Planar { ssx: 1, ssy: 1, depth: 8, alpha: false }, false),
        YUVJ420P => (Layout::Planar { ssx: 1, ssy: 1, depth: 8, alpha: false }, true),
        YUV422P => (Layout::Planar { ssx: 1, ssy: 0, depth: 8, alpha: false }, false),
        YUVJ422P => (Layout::Planar { ssx: 1, ssy: 0, depth: 8, alpha: false }, true),
        YUV444P => (Layout::Planar { ssx: 0, ssy: 0, depth: 8, alpha: false }, false),
        YUVJ444P => (Layout::Planar { ssx: 0, ssy: 0, depth: 8, alpha: false }, true),
        YUVA420P => (Layout::Planar { ssx: 1, ssy: 1, depth: 8, alpha: true }, false),
        YUV420P10LE => (Layout::Planar { ssx: 1, ssy: 1, depth: 10, alpha: false }, false),
        YUV422P10LE => (Layout::Planar { ssx: 1, ssy: 0, depth: 10, alpha: false }, false),
        YUV444P10LE => (Layout::Planar { ssx: 0, ssy: 0, depth: 10, alpha: false }, false),
        NV12 => (Layout::Semi { vu: false, depth16: false }, false),
        NV21 => (Layout::Semi { vu: true, depth16: false }, false),
        P010LE => (Layout::Semi { vu: false, depth16: true }, false),
        RGB24 => (Layout::Packed { r: 0, g: 1, b: 2, a: Option::None, bpp: 3 }, true),
        BGR24 => (Layout::Packed { r: 2, g: 1, b: 0, a: Option::None, bpp: 3 }, true),
        RGBA => (Layout::Packed { r: 0, g: 1, b: 2, a: Some(3), bpp: 4 }, true),
        BGRA => (Layout::Packed { r: 2, g: 1, b: 0, a: Some(3), bpp: 4 }, true),
        ARGB => (Layout::Packed { r: 1, g: 2, b: 3, a: Some(0), bpp: 4 }, true),
        ABGR => (Layout::Packed { r: 3, g: 2, b: 1, a: Some(0), bpp: 4 }, true),
        RGBZ => (Layout::Packed { r: 0, g: 1, b: 2, a: Option::None, bpp: 4 }, true),
        BGRZ => (Layout::Packed { r: 2, g: 1, b: 0, a: Option::None, bpp: 4 }, true),
        ZRGB => (Layout::Packed { r: 1, g: 2, b: 3, a: Option::None, bpp: 4 }, true),
        GRAY8 => (Layout::Gray, true),
        YUYV422 => (Layout::Yuyv { y0: 0, u: 1, y1: 2, v: 3 }, false),
        UYVY422 => (Layout::Yuyv { y0: 1, u: 0, y1: 3, v: 2 }, false),
        GBRP => (Layout::Gbrp, true),
        _ => return Option::None,
    })
}

/// YCbCr → RGB matrix coefficients (Kr, Kb).
fn matrix(space: ff::util::color::Space, height: u32) -> (f32, f32) {
    use ff::util::color::Space;
    match space {
        Space::BT709 => (0.2126, 0.0722),
        Space::BT2020NCL | Space::BT2020CL => (0.2627, 0.0593),
        Space::BT470BG | Space::SMPTE170M | Space::FCC => (0.299, 0.114),
        Space::SMPTE240M => (0.212, 0.087),
        _ => {
            if height >= 720 {
                (0.2126, 0.0722)
            } else {
                (0.299, 0.114)
            }
        }
    }
}

#[inline]
fn rd16(d: &[u8], i: usize) -> u32 {
    u16::from_le_bytes([d[i], d[i + 1]]) as u32
}

/// Convert a decoded frame to an image, decimating by `step` (1 = full res).
pub fn convert_frame(f: &frame::Video, step: usize) -> Option<Img> {
    let fmt = f.format();
    let (w, h) = (f.width() as usize, f.height() as usize);
    if w == 0 || h == 0 {
        return None;
    }
    let step = step.max(1);
    let (ow, oh) = (w.div_ceil(step), h.div_ceil(step));
    let mut out = Img::new(ow, oh);

    if fmt == Pixel::PAL8 {
        let idx = f.data(0);
        let pal = f.data(1);
        let s0 = f.stride(0);
        out.px.par_chunks_mut(ow).enumerate().for_each(|(oy, row)| {
            let y = oy * step;
            for (ox, p) in row.iter_mut().enumerate() {
                let i = idx[y * s0 + ox * step] as usize * 4;
                // palette is BGRA in native-endian u32
                let a = pal[i + 3] as f32 / 255.0;
                *p = [pal[i + 2] as f32 / 255.0 * a, pal[i + 1] as f32 / 255.0 * a, pal[i] as f32 / 255.0 * a, a];
            }
        });
        return Some(out);
    }

    let Some((layout, forced_full)) = layout_of(fmt) else {
        return convert_generic(f, step);
    };
    let full = forced_full || f.color_range() == ff::util::color::Range::JPEG;
    let (kr, kb) = matrix(f.color_space(), h as u32);
    let kg = 1.0 - kr - kb;
    let yuv = move |y: f32, cb: f32, cr: f32, max: f32| -> [f32; 3] {
        // y, cb, cr are raw code values with `max` = 2^depth - 1
        let k = (max + 1.0) / 256.0;
        let (yn, cbn, crn) = if full {
            (y / max, (cb - 128.0 * k) / max, (cr - 128.0 * k) / max)
        } else {
            ((y - 16.0 * k) / (219.0 * k), (cb - 128.0 * k) / (224.0 * k), (cr - 128.0 * k) / (224.0 * k))
        };
        let r = yn + 2.0 * (1.0 - kr) * crn;
        let b = yn + 2.0 * (1.0 - kb) * cbn;
        let g = (yn - kr * r - kb * b) / kg;
        [r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0)]
    };

    match layout {
        Layout::Planar { ssx, ssy, depth, alpha } => {
            let (py, pu, pv) = (f.data(0), f.data(1), f.data(2));
            let (sy, su, sv) = (f.stride(0), f.stride(1), f.stride(2));
            let pa = if alpha { Some((f.data(3), f.stride(3))) } else { None };
            let max = ((1u32 << depth) - 1) as f32;
            let wide = depth > 8;
            out.px.par_chunks_mut(ow).enumerate().for_each(|(oy, row)| {
                let y = oy * step;
                let cy = y >> ssy;
                for (ox, p) in row.iter_mut().enumerate() {
                    let x = ox * step;
                    let cx = x >> ssx;
                    let (yy, uu, vv) = if wide {
                        (
                            rd16(py, y * sy + x * 2) as f32,
                            rd16(pu, cy * su + cx * 2) as f32,
                            rd16(pv, cy * sv + cx * 2) as f32,
                        )
                    } else {
                        (py[y * sy + x] as f32, pu[cy * su + cx] as f32, pv[cy * sv + cx] as f32)
                    };
                    let c = yuv(yy, uu, vv, max);
                    let a = pa.map(|(d, s)| d[y * s + x] as f32 / 255.0).unwrap_or(1.0);
                    *p = [c[0] * a, c[1] * a, c[2] * a, a];
                }
            });
        }
        Layout::Semi { vu, depth16 } => {
            let (py, puv) = (f.data(0), f.data(1));
            let (sy, suv) = (f.stride(0), f.stride(1));
            out.px.par_chunks_mut(ow).enumerate().for_each(|(oy, row)| {
                let y = oy * step;
                let cy = y >> 1;
                for (ox, p) in row.iter_mut().enumerate() {
                    let x = ox * step;
                    let cx = x >> 1;
                    let c = if depth16 {
                        let yy = (rd16(py, y * sy + x * 2) >> 6) as f32;
                        let u = (rd16(puv, cy * suv + cx * 4) >> 6) as f32;
                        let v = (rd16(puv, cy * suv + cx * 4 + 2) >> 6) as f32;
                        yuv(yy, u, v, 1023.0)
                    } else {
                        let yy = py[y * sy + x] as f32;
                        let a = puv[cy * suv + cx * 2] as f32;
                        let b = puv[cy * suv + cx * 2 + 1] as f32;
                        if vu { yuv(yy, b, a, 255.0) } else { yuv(yy, a, b, 255.0) }
                    };
                    *p = [c[0], c[1], c[2], 1.0];
                }
            });
        }
        Layout::Packed { r, g, b, a, bpp } => {
            let d = f.data(0);
            let s = f.stride(0);
            out.px.par_chunks_mut(ow).enumerate().for_each(|(oy, row)| {
                let y = oy * step;
                for (ox, p) in row.iter_mut().enumerate() {
                    let i = y * s + ox * step * bpp;
                    let al = a.map(|o| d[i + o] as f32 / 255.0).unwrap_or(1.0);
                    *p = [
                        d[i + r] as f32 / 255.0 * al,
                        d[i + g] as f32 / 255.0 * al,
                        d[i + b] as f32 / 255.0 * al,
                        al,
                    ];
                }
            });
        }
        Layout::Gray => {
            let d = f.data(0);
            let s = f.stride(0);
            out.px.par_chunks_mut(ow).enumerate().for_each(|(oy, row)| {
                let y = oy * step;
                for (ox, p) in row.iter_mut().enumerate() {
                    let v = d[y * s + ox * step] as f32 / 255.0;
                    *p = [v, v, v, 1.0];
                }
            });
        }
        Layout::Yuyv { y0, u, y1, v } => {
            let d = f.data(0);
            let s = f.stride(0);
            out.px.par_chunks_mut(ow).enumerate().for_each(|(oy, row)| {
                let y = oy * step;
                for (ox, p) in row.iter_mut().enumerate() {
                    let x = ox * step;
                    let base = y * s + (x / 2) * 4;
                    let yy = if x.is_multiple_of(2) { d[base + y0] } else { d[base + y1] } as f32;
                    let c = yuv(yy, d[base + u] as f32, d[base + v] as f32, 255.0);
                    *p = [c[0], c[1], c[2], 1.0];
                }
            });
        }
        Layout::Gbrp => {
            let (pg, pb, pr) = (f.data(0), f.data(1), f.data(2));
            let (sg, sb, sr) = (f.stride(0), f.stride(1), f.stride(2));
            out.px.par_chunks_mut(ow).enumerate().for_each(|(oy, row)| {
                let y = oy * step;
                for (ox, p) in row.iter_mut().enumerate() {
                    let x = ox * step;
                    *p = [
                        pr[y * sr + x] as f32 / 255.0,
                        pg[y * sg + x] as f32 / 255.0,
                        pb[y * sb + x] as f32 / 255.0,
                        1.0,
                    ];
                }
            });
        }
    }
    Some(out)
}

/// Fallback converter for any pixel format, driven by FFmpeg's pixel format
/// descriptor (bit depth, packing, plane layout, chroma subsampling, endianness).
/// Slower than the specialised paths above but handles 12/16-bit, float,
/// packed RGB variants, 4:1:1, gray+alpha, etc.
pub fn convert_generic(f: &frame::Video, step: usize) -> Option<Img> {
    use ff::ffi::{AV_PIX_FMT_FLAG_ALPHA, AV_PIX_FMT_FLAG_BAYER, AV_PIX_FMT_FLAG_BE, AV_PIX_FMT_FLAG_BITSTREAM, AV_PIX_FMT_FLAG_FLOAT, AV_PIX_FMT_FLAG_HWACCEL, AV_PIX_FMT_FLAG_RGB};
    let desc = f.format().descriptor()?;
    let d = unsafe { &*desc.as_ptr() };
    let flags = d.flags;
    let has = |flag: i32| flags & flag as u64 != 0;
    if has(AV_PIX_FMT_FLAG_HWACCEL) || has(AV_PIX_FMT_FLAG_BAYER) || d.nb_components == 0 {
        return None;
    }
    let (w, h) = (f.width() as usize, f.height() as usize);
    let step = step.max(1);
    let (ow, oh) = (w.div_ceil(step), h.div_ceil(step));
    let nb = d.nb_components as usize;
    let rgb = has(AV_PIX_FMT_FLAG_RGB);
    let alpha = has(AV_PIX_FMT_FLAG_ALPHA);
    let be = has(AV_PIX_FMT_FLAG_BE);
    let float = has(AV_PIX_FMT_FLAG_FLOAT);
    let bits = has(AV_PIX_FMT_FLAG_BITSTREAM);
    let (lw, lh) = (d.log2_chroma_w as usize, d.log2_chroma_h as usize);
    let comps: Vec<(usize, usize, usize, u32, u32)> = (0..nb)
        .map(|i| {
            let c = d.comp[i];
            (c.plane as usize, c.step as usize, c.offset as usize, c.shift as u32, c.depth as u32)
        })
        .collect();
    let planes: Vec<(&[u8], usize)> = (0..4).map(|p| if p < f.planes() { (f.data(p), f.stride(p)) } else { (&[][..], 0) }).collect();
    // returns the component value normalised to 0..1
    let read = |ci: usize, x: usize, y: usize| -> f32 {
        let (plane, st, off, shift, depth) = comps[ci];
        let chroma = !rgb && nb >= 3 && (ci == 1 || ci == 2);
        let (x, y) = if chroma { (x >> lw, y >> lh) } else { (x, y) };
        let (data, ls) = planes[plane];
        if bits {
            let bit = x * st + off;
            let i = y * ls + bit / 8;
            return data.get(i).map(|b| ((b >> (7 - bit % 8)) & 1) as f32).unwrap_or(0.0);
        }
        let i = y * ls + x * st + off;
        if float {
            let b = if depth > 16 { 4 } else { 2 };
            let Some(s) = data.get(i..i + b) else { return 0.0 };
            return if b == 4 {
                let a = [s[0], s[1], s[2], s[3]];
                if be { f32::from_be_bytes(a) } else { f32::from_le_bytes(a) }
            } else {
                let v = if be { u16::from_be_bytes([s[0], s[1]]) } else { u16::from_le_bytes([s[0], s[1]]) };
                half_to_f32(v)
            };
        }
        let need = shift + depth;
        let raw: u32 = if need <= 8 {
            *data.get(i).unwrap_or(&0) as u32
        } else if need <= 16 {
            let Some(s) = data.get(i..i + 2) else { return 0.0 };
            if be { u16::from_be_bytes([s[0], s[1]]) as u32 } else { u16::from_le_bytes([s[0], s[1]]) as u32 }
        } else {
            let Some(s) = data.get(i..i + 4) else { return 0.0 };
            let a = [s[0], s[1], s[2], s[3]];
            if be { u32::from_be_bytes(a) } else { u32::from_le_bytes(a) }
        };
        let max = if depth >= 32 { u32::MAX } else { (1u32 << depth) - 1 };
        ((raw >> shift) & max) as f32 / max as f32
    };
    let full = f.color_range() == ff::util::color::Range::JPEG;
    let (kr, kb) = matrix(f.color_space(), h as u32);
    let kg = 1.0 - kr - kb;
    let depth0 = comps[0].4.max(1);
    let k8 = ((1u64 << depth0) as f32) / 256.0;
    let maxc = ((1u64 << depth0) - 1) as f32;
    let mut out = Img::new(ow, oh);
    out.px.par_chunks_mut(ow).enumerate().for_each(|(oy, row)| {
        let y = oy * step;
        for (ox, p) in row.iter_mut().enumerate() {
            let x = ox * step;
            let a = if alpha { read(nb - 1, x, y) } else { 1.0 };
            let (r, g, b) = if rgb {
                (read(0, x, y), read(1, x, y), read(2, x, y))
            } else if nb >= 3 {
                let (yy, cb, cr) = (read(0, x, y) * maxc, read(1, x, y) * maxc, read(2, x, y) * maxc);
                let (yn, cbn, crn) = if full || float {
                    (yy / maxc, (cb - 128.0 * k8) / maxc, (cr - 128.0 * k8) / maxc)
                } else {
                    ((yy - 16.0 * k8) / (219.0 * k8), (cb - 128.0 * k8) / (224.0 * k8), (cr - 128.0 * k8) / (224.0 * k8))
                };
                let r = yn + 2.0 * (1.0 - kr) * crn;
                let b = yn + 2.0 * (1.0 - kb) * cbn;
                (r, (yn - kr * r - kb * b) / kg, b)
            } else {
                let v = read(0, x, y);
                (v, v, v)
            };
            let a = a.clamp(0.0, 1.0);
            *p = [r.clamp(0.0, 1.0) * a, g.clamp(0.0, 1.0) * a, b.clamp(0.0, 1.0) * a, a];
        }
    });
    Some(out)
}

fn half_to_f32(h: u16) -> f32 {
    let s = ((h >> 15) & 1) as u32;
    let e = ((h >> 10) & 0x1F) as i32;
    let m = (h & 0x3FF) as u32;
    let v = if e == 0 {
        (m as f32) * 2f32.powi(-24)
    } else if e == 31 {
        if m == 0 { f32::INFINITY } else { f32::NAN }
    } else {
        (1.0 + m as f32 / 1024.0) * 2f32.powi(e - 15)
    };
    if s == 1 { -v } else { v }
}

// ------------------------------------------------------------------ video decoder

pub struct VideoDecoder {
    input: ff::format::context::Input,
    stream: usize,
    dec: ff::decoder::Video,
    tb: f64,
    start: f64,
    fps: f64,
    pending: VecDeque<(f64, frame::Video)>,
    last: Option<(f64, frame::Video)>,
    cache: Option<(f64, usize, Arc<Img>)>,
    eof_sent: bool,
    still: bool,
}

impl VideoDecoder {
    pub fn open(path: &Path, still: bool) -> Result<Self> {
        let input = ff::format::input(path)?;
        let s = input
            .streams()
            .filter(|s| s.parameters().medium() == ff::media::Type::Video)
            .find(|s| !s.disposition().contains(ff::format::stream::Disposition::ATTACHED_PIC))
            .ok_or_else(|| anyhow!("no video stream"))?;
        let stream = s.index();
        let tb = f64::from(s.time_base());
        let start = if s.start_time() != i64::MIN && s.start_time() > 0 { s.start_time() as f64 * tb } else { 0.0 };
        let r = s.avg_frame_rate();
        let fps = if r.numerator() > 0 && r.denominator() > 0 { f64::from(r) } else { 30.0 };
        let mut ctx = ff::codec::context::Context::from_parameters(s.parameters())?;
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(8);
        ctx.set_threading(ff::codec::threading::Config {
            kind: ff::codec::threading::Type::Frame,
            count: threads,
            ..Default::default()
        });
        let dec = ctx.decoder().video()?;
        Ok(Self {
            input,
            stream,
            dec,
            tb,
            start,
            fps,
            pending: VecDeque::new(),
            last: None,
            cache: None,
            eof_sent: false,
            still,
        })
    }

    fn seek(&mut self, t: f64) {
        let ts = ((t + self.start).max(0.0) * 1_000_000.0) as i64;
        if self.input.seek(ts, ..=ts).is_err() {
            let _ = self.input.seek(0, ..=0);
        }
        self.dec.flush();
        self.pending.clear();
        self.last = None;
        self.eof_sent = false;
    }

    /// Decode the next frame into `pending`. Returns false at end of stream.
    fn decode_one(&mut self) -> bool {
        let mut errors = 0;
        loop {
            let mut f = frame::Video::empty();
            match self.dec.receive_frame(&mut f) {
                Ok(()) => {
                    let pts = f.timestamp().or(f.pts());
                    let sec = match pts {
                        Some(p) => p as f64 * self.tb - self.start,
                        None => self
                            .pending
                            .back()
                            .map(|p| p.0)
                            .or(self.last.as_ref().map(|l| l.0))
                            .map(|p| p + 1.0 / self.fps)
                            .unwrap_or(0.0),
                    };
                    self.pending.push_back((sec, f));
                    return true;
                }
                Err(ff::Error::Eof) => return false,
                Err(_) if self.eof_sent => return false,
                Err(_) => {}
            }
            // need more input
            let mut pkt = ff::Packet::empty();
            loop {
                match pkt.read(&mut self.input) {
                    Ok(()) => {
                        if pkt.stream() == self.stream {
                            let _ = self.dec.send_packet(&pkt);
                            break;
                        }
                    }
                    Err(ff::Error::Eof) => {
                        let _ = self.dec.send_eof();
                        self.eof_sent = true;
                        break;
                    }
                    Err(_) => {
                        errors += 1;
                        if errors > 64 {
                            let _ = self.dec.send_eof();
                            self.eof_sent = true;
                            break;
                        }
                    }
                }
            }
        }
    }

    /// Get the frame displayed at source time `t`, decimated by `step`.
    pub fn frame_at(&mut self, t: f64, step: usize) -> Option<Arc<Img>> {
        let fd = 1.0 / self.fps;
        if self.still {
            if let Some((_, s, img)) = &self.cache
                && *s == step {
                    return Some(img.clone());
                }
            if self.last.is_none() {
                self.seek(0.0);
                if self.decode_one() {
                    self.last = self.pending.pop_front();
                }
            }
            let img = Arc::new(convert_frame(&self.last.as_ref()?.1, step)?);
            self.cache = Some((0.0, step, img.clone()));
            return Some(img);
        }

        if let Some((p, s, img)) = &self.cache {
            let next = self.pending.front().map(|f| f.0).unwrap_or(p + fd);
            if *s == step && t >= p - 1e-6 && t < next.max(p + 1e-4) - 1e-6 {
                return Some(img.clone());
            }
        }

        let need_seek = match &self.last {
            None => self.pending.is_empty() || self.pending.front().map(|f| t < f.0 - fd).unwrap_or(true),
            Some((p, _)) => t < p - 1e-6 || t > p + 2.5,
        };
        if need_seek {
            self.seek(t);
        }
        loop {
            if self.pending.is_empty() && !self.decode_one() {
                break;
            }
            let Some((p, _)) = self.pending.front() else { break };
            if *p <= t + fd * 0.01 {
                self.last = self.pending.pop_front();
            } else {
                break;
            }
        }
        let (pts, fr) = match (&self.last, self.pending.front()) {
            (Some(l), _) => (l.0, &l.1),
            (None, Some(p)) => (p.0, &p.1),
            _ => return self.cache.as_ref().map(|c| c.2.clone()),
        };
        let img = Arc::new(convert_frame(fr, step)?);
        self.cache = Some((pts, step, img.clone()));
        Some(img)
    }
}

/// Pool of decoders keyed by clip id (so two clips from the same file can
/// play simultaneously, e.g. during a transition).
pub struct DecoderPool {
    decoders: HashMap<Id, (VideoDecoder, u64)>,
    failed: HashMap<Id, PathBuf>,
    /// Rasterised vector images (SVG), keyed by media id.
    stills: HashMap<Id, Arc<Img>>,
    tick: u64,
}

impl Default for DecoderPool {
    fn default() -> Self {
        Self::new()
    }
}

impl DecoderPool {
    pub fn new() -> Self {
        Self { decoders: HashMap::new(), failed: HashMap::new(), stills: HashMap::new(), tick: 0 }
    }

    pub fn frame(&mut self, key: Id, media: &MediaItem, t: f64, step: usize) -> Option<Arc<Img>> {
        self.tick += 1;
        if self.failed.get(&key) == Some(&media.path) {
            return None;
        }
        if crate::assets::is_svg(&media.path) {
            if let Some(img) = self.stills.get(&media.id) {
                return Some(img.clone());
            }
            let long = media.width.max(media.height).max(256);
            return match crate::assets::load_svg_image(&media.path, long) {
                Some(img) => {
                    let img = Arc::new(img);
                    self.stills.insert(media.id, img.clone());
                    Some(img)
                }
                None => {
                    self.failed.insert(key, media.path.clone());
                    None
                }
            };
        }
        let entry = match self.decoders.entry(key) {
            std::collections::hash_map::Entry::Occupied(o) => o.into_mut(),
            std::collections::hash_map::Entry::Vacant(v) => {
                match VideoDecoder::open(&media.path, media.kind == MediaKind::Image) {
                    Ok(d) => v.insert((d, 0)),
                    Err(e) => {
                        eprintln!("decoder open failed for {}: {e}", media.path.display());
                        self.failed.insert(key, media.path.clone());
                        return None;
                    }
                }
            }
        };
        entry.1 = self.tick;
        let max_t = (media.duration - 1.0 / media.fps.max(1.0)).max(0.0);
        entry.0.frame_at(t.clamp(0.0, max_t), step)
    }

    /// Drop decoders not used in the last `age` requests.
    pub fn gc(&mut self, age: u64) {
        let tick = self.tick;
        self.decoders.retain(|_, (_, last)| tick - *last < age);
    }

}

// ------------------------------------------------------------------ audio

/// Stereo interleaved f32 audio at `rate`.
pub struct AudioBuffer {
    pub rate: u32,
    pub data: Vec<f32>,
}

impl AudioBuffer {
    pub fn frames(&self) -> usize {
        self.data.len() / 2
    }

    /// Linear-interpolated stereo sample at fractional frame index.
    #[inline]
    pub fn sample(&self, pos: f64) -> (f32, f32) {
        if pos < 0.0 {
            return (0.0, 0.0);
        }
        let i = pos as usize;
        let n = self.frames();
        if i + 1 >= n {
            if i < n {
                return (self.data[i * 2], self.data[i * 2 + 1]);
            }
            return (0.0, 0.0);
        }
        let f = (pos - i as f64) as f32;
        let l = self.data[i * 2] + (self.data[i * 2 + 2] - self.data[i * 2]) * f;
        let r = self.data[i * 2 + 1] + (self.data[i * 2 + 3] - self.data[i * 2 + 1]) * f;
        (l, r)
    }
}

fn read_samples(f: &frame::Audio, ch: usize, out: &mut Vec<f32>) {
    use ff::format::Sample as S;
    use ff::format::sample::Type as T;
    let n = f.samples();
    let chans = f.ch_layout().channels() as usize;
    let fmt = f.format();
    let planar = matches!(
        fmt,
        S::U8(T::Planar) | S::I16(T::Planar) | S::I32(T::Planar) | S::I64(T::Planar) | S::F32(T::Planar) | S::F64(T::Planar)
    );
    let bytes = match fmt {
        S::U8(_) => 1,
        S::I16(_) => 2,
        S::I32(_) | S::F32(_) => 4,
        S::I64(_) | S::F64(_) => 8,
        S::None => return,
    };
    let (data, idx_of): (&[u8], Box<dyn Fn(usize) -> usize>) = if planar {
        (f.data(ch), Box::new(move |i| i * bytes))
    } else {
        (f.data(0), Box::new(move |i| (i * chans + ch) * bytes))
    };
    out.reserve(n);
    for i in 0..n {
        let o = idx_of(i);
        if o + bytes > data.len() {
            out.push(0.0);
            continue;
        }
        let d = &data[o..o + bytes];
        let v = match fmt {
            S::U8(_) => (d[0] as f32 - 128.0) / 128.0,
            S::I16(_) => i16::from_ne_bytes([d[0], d[1]]) as f32 / 32768.0,
            S::I32(_) => i32::from_ne_bytes([d[0], d[1], d[2], d[3]]) as f32 / 2147483648.0,
            S::F32(_) => f32::from_ne_bytes([d[0], d[1], d[2], d[3]]),
            S::I64(_) => i64::from_ne_bytes(d.try_into().unwrap()) as f32 / 9.223372e18,
            S::F64(_) => f64::from_ne_bytes(d.try_into().unwrap()) as f32,
            S::None => 0.0,
        };
        out.push(v);
    }
}

/// Decode the whole audio track of a file to stereo f32 at `out_rate`.
pub fn decode_audio(path: &Path, out_rate: u32) -> Result<AudioBuffer> {
    let mut ictx = ff::format::input(path)?;
    let s = ictx.streams().best(ff::media::Type::Audio).ok_or_else(|| anyhow!("no audio"))?;
    let idx = s.index();
    let tb = f64::from(s.time_base());
    let start = if s.start_time() != i64::MIN && s.start_time() > 0 { s.start_time() as f64 * tb } else { 0.0 };
    let ctx = ff::codec::context::Context::from_parameters(s.parameters())?;
    let mut dec = ctx.decoder().audio()?;
    let mut rate = dec.rate().max(1);
    let mut left: Vec<f32> = Vec::new();
    let mut right: Vec<f32> = Vec::new();
    let mut tmp_l = Vec::new();
    let mut tmp_r = Vec::new();
    let mut first_pts: Option<f64> = None;

    let mut handle = |f: &frame::Audio, left: &mut Vec<f32>, right: &mut Vec<f32>, rate: &mut u32| {
        if f.samples() == 0 {
            return;
        }
        *rate = f.rate().max(1);
        if first_pts.is_none()
            && let Some(p) = f.timestamp().or(f.pts()) {
                let sec = p as f64 * tb - start;
                first_pts = Some(sec);
                // pad leading silence if the audio stream starts late
                if sec > 0.0 && sec < 10.0 {
                    let pad = (sec * *rate as f64) as usize;
                    left.extend(std::iter::repeat_n(0.0, pad));
                    right.extend(std::iter::repeat_n(0.0, pad));
                }
            }
        let ch = f.ch_layout().channels() as usize;
        tmp_l.clear();
        tmp_r.clear();
        read_samples(f, 0, &mut tmp_l);
        if ch >= 2 {
            read_samples(f, 1, &mut tmp_r);
            if ch >= 3 {
                // fold centre into both sides for 5.1 etc.
                let mut c = Vec::new();
                read_samples(f, 2, &mut c);
                for i in 0..tmp_l.len().min(c.len()) {
                    tmp_l[i] += c[i] * 0.707;
                    tmp_r[i] += c[i] * 0.707;
                }
            }
        } else {
            tmp_r.extend_from_slice(&tmp_l);
        }
        left.extend_from_slice(&tmp_l);
        right.extend_from_slice(&tmp_r);
    };

    let mut fr = frame::Audio::empty();
    for res in ictx.packets() {
        let Ok((stream, pkt)) = res else { continue };
        if stream.index() != idx {
            continue;
        }
        if dec.send_packet(&pkt).is_err() {
            continue;
        }
        while dec.receive_frame(&mut fr).is_ok() {
            handle(&fr, &mut left, &mut right, &mut rate);
        }
    }
    let _ = dec.send_eof();
    while dec.receive_frame(&mut fr).is_ok() {
        handle(&fr, &mut left, &mut right, &mut rate);
    }

    let n = left.len().min(right.len());
    let mut inter = Vec::with_capacity(n * 2);
    for i in 0..n {
        inter.push(left[i]);
        inter.push(right[i]);
    }
    if rate == out_rate || n == 0 {
        return Ok(AudioBuffer { rate: out_rate, data: inter });
    }
    let data = resample(&inter, rate, out_rate)?;
    Ok(AudioBuffer { rate: out_rate, data })
}

/// High-quality sinc resampling of stereo interleaved audio.
pub fn resample(input: &[f32], from: u32, to: u32) -> Result<Vec<f32>> {
    use rubato::audioadapter_buffers::direct::InterleavedSlice;
    use rubato::{Async, FixedAsync, Resampler, SincInterpolationParameters, SincInterpolationType, WindowFunction};
    let frames = input.len() / 2;
    let ratio = to as f64 / from as f64;
    let params = SincInterpolationParameters::new(64, WindowFunction::BlackmanHarris2)
        .oversampling_factor(128)
        .interpolation(SincInterpolationType::Linear);
    let mut rs = Async::<f32>::new_sinc(ratio, 1.1, &params, 2048, 2, FixedAsync::Input)
        .map_err(|e| anyhow!("resampler: {e}"))?;
    let cap = rs.process_all_needed_output_len(frames);
    let mut out = vec![0f32; cap * 2];
    let inp = InterleavedSlice::new(input, 2, frames).map_err(|e| anyhow!("{e}"))?;
    let mut outa = InterleavedSlice::new_mut(&mut out, 2, cap).map_err(|e| anyhow!("{e}"))?;
    let (_, nout) = rs.process_all_into_buffer(&inp, &mut outa, frames, None).map_err(|e| anyhow!("{e}"))?;
    out.truncate(nout * 2);
    Ok(out)
}

pub const PEAKS_PER_SEC: f64 = 200.0;

/// Min/max peaks (mono) for waveform display.
pub fn compute_peaks(buf: &AudioBuffer) -> Vec<[f32; 2]> {
    let per = (buf.rate as f64 / PEAKS_PER_SEC).max(1.0) as usize;
    buf.data
        .par_chunks(per * 2)
        .map(|c| {
            let mut mn = 0f32;
            let mut mx = 0f32;
            for s in c.chunks(2) {
                let v = (s[0] + s.get(1).copied().unwrap_or(s[0])) * 0.5;
                mn = mn.min(v);
                mx = mx.max(v);
            }
            [mn, mx]
        })
        .collect()
}

// ------------------------------------------------------------------ thumbnails & store

#[derive(Clone)]
pub struct Thumb {
    pub w: usize,
    pub h: usize,
    pub rgba: Arc<Vec<u8>>,
}

pub fn make_thumbs(item: &MediaItem, count: usize, height: usize) -> Vec<Thumb> {
    if crate::assets::is_svg(&item.path) {
        let Some(img) = crate::assets::load_svg_image(&item.path, (height * 4) as u32) else { return vec![] };
        let th = height;
        let tw = ((img.w as f32 / img.h.max(1) as f32) * th as f32).round().max(1.0) as usize;
        let small = img.resized(tw, th);
        return vec![Thumb { w: tw, h: th, rgba: Arc::new(small.to_rgba8()) }];
    }
    let Ok(mut dec) = VideoDecoder::open(&item.path, item.kind == MediaKind::Image) else { return vec![] };
    let mut out = Vec::new();
    let count = if item.kind == MediaKind::Image { 1 } else { count.max(1) };
    let th = height;
    let tw = ((item.width as f64 / item.height.max(1) as f64) * th as f64).round().max(1.0) as usize;
    let step = ((item.height as usize) / (th * 2)).max(1);
    for i in 0..count {
        let t = if count == 1 { (item.duration * 0.1).min(1.0) } else { item.duration * (i as f64 + 0.5) / count as f64 };
        if let Some(img) = dec.frame_at(t, step) {
            let small = img.resized(tw, th);
            out.push(Thumb { w: tw, h: th, rgba: Arc::new(small.to_rgba8()) });
        }
    }
    out
}

#[derive(Clone, Default)]
pub struct MediaData {
    pub thumbs: Vec<Thumb>,
    pub peaks: Option<Arc<Vec<[f32; 2]>>>,
    pub audio: Option<Arc<AudioBuffer>>,
    pub error: Option<String>,
    pub audio_loading: bool,
    pub thumbs_loading: bool,
}

/// Shared analysis data for media items (thumbnails, waveforms, PCM audio).
#[derive(Default)]
pub struct MediaStore {
    pub map: RwLock<HashMap<Id, MediaData>>,
    /// Bumped whenever analysis data changes.
    pub version: std::sync::atomic::AtomicU64,
}

impl MediaStore {
    pub fn snapshot_audio(&self) -> HashMap<Id, Arc<AudioBuffer>> {
        self.map.read().iter().filter_map(|(k, v)| v.audio.clone().map(|a| (*k, a))).collect()
    }

    /// Analyse a media item in the background: thumbnails then audio.
    pub fn analyse(self: &Arc<Self>, item: MediaItem, rate: u32, on_update: impl Fn() + Send + Sync + 'static) {
        {
            let mut m = self.map.write();
            let e = m.entry(item.id).or_default();
            e.thumbs_loading = item.has_video;
            e.audio_loading = item.has_audio;
        }
        let store = self.clone();
        let on_update = Arc::new(on_update);
        if item.has_video {
            let store = store.clone();
            let item = item.clone();
            let cb = on_update.clone();
            std::thread::spawn(move || {
                let n = ((item.duration / 2.0).ceil() as usize).clamp(1, 48);
                let thumbs = make_thumbs(&item, n, 72);
                let mut m = store.map.write();
                let e = m.entry(item.id).or_default();
                e.thumbs = thumbs;
                e.thumbs_loading = false;
                drop(m);
                store.version.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                cb();
            });
        }
        if item.has_audio {
            let cb = on_update.clone();
            std::thread::spawn(move || {
                let res = decode_audio(&item.path, rate);
                let mut m = store.map.write();
                let e = m.entry(item.id).or_default();
                match res {
                    Ok(buf) => {
                        e.peaks = Some(Arc::new(compute_peaks(&buf)));
                        e.audio = Some(Arc::new(buf));
                    }
                    Err(err) => e.error = Some(format!("audio: {err}")),
                }
                e.audio_loading = false;
                drop(m);
                store.version.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                cb();
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encodes frame N with luma 16+2N so the decoded brightness tells us which
    /// frame we got; checks forward decode, backward seeks and long jumps.
    #[test]
    fn decoder_is_frame_accurate() {
        init();
        let dir = std::env::temp_dir().join(format!("ms-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("count.mp4");
        let ok = std::process::Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i"])
            .arg("color=black:s=64x64:r=25:d=4,geq=lum='16+N*2':cb=128:cr=128")
            .args(["-c:v", "libx264", "-g", "12", "-bf", "2", "-pix_fmt", "yuv420p", "-qp", "0"])
            .arg(&path)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            eprintln!("ffmpeg/libx264 unavailable; skipping");
            return;
        }
        let item = probe(&path).unwrap();
        assert_eq!(item.kind, MediaKind::Video);
        assert!((item.fps - 25.0).abs() < 0.01);
        assert!((item.duration - 4.0).abs() < 0.1, "duration {}", item.duration);
        let mut dec = VideoDecoder::open(&path, false).unwrap();
        let frame_index = |img: &Img| {
            let p = img.px[img.w * 32 + 32];
            // limited-range luma back to code value
            let y = (p[1] * 219.0 + 16.0).round();
            ((y - 16.0) / 2.0).round() as i64
        };
        for &f in &[0i64, 1, 2, 3, 10, 11, 12, 30, 29, 5, 60, 99, 50, 51, 52, 13] {
            let t = f as f64 / 25.0 + 0.004;
            let img = dec.frame_at(t, 1).unwrap();
            assert_eq!(frame_index(&img), f, "requested frame {f}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Formats without a fast path go through the descriptor-driven converter.
    #[test]
    fn exotic_pixel_formats_decode() {
        init();
        let dir = std::env::temp_dir().join(format!("ms-fmt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (pix, ext, codec) in [("yuv420p12le", "mkv", "ffv1"), ("yuv411p", "mkv", "ffv1"), ("gbrp16le", "mkv", "ffv1"), ("rgb48le", "png", "png"), ("ya8", "png", "png"), ("yuva444p", "mkv", "ffv1")] {
            let path = dir.join(format!("{pix}.{ext}"));
            let ok = std::process::Command::new("ffmpeg")
                .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "color=c=0xFF8000:s=32x32:d=1", "-frames:v", "1", "-c:v", codec, "-pix_fmt", pix])
                .arg(&path)
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !ok {
                eprintln!("skip {pix}");
                continue;
            }
            let item = probe(&path).unwrap();
            let mut dec = VideoDecoder::open(&path, item.kind == MediaKind::Image).unwrap();
            let img = dec.frame_at(0.0, 1).unwrap_or_else(|| panic!("{pix} did not convert"));
            let p = img.px[16 * img.w + 16];
            if pix == "ya8" {
                // gray: luma of orange
                assert!(p[0] > 0.3 && (p[0] - p[2]).abs() < 0.02, "{pix}: {p:?}");
            } else {
                assert!(p[0] > 0.9 && (p[1] - 0.5).abs() < 0.08 && p[2] < 0.08, "{pix}: {p:?}");
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
