//! Title rendering with ab_glyph: layout, outline, shadow, background box and
//! per-character / per-word reveal animations.

use crate::img::{self, Img};
use crate::model::{TextAlign, TextAnimation, TitleData};
use ab_glyph::{Font, FontArc, PxScale, ScaleFont, point};
use parking_lot::Mutex;
use rayon::prelude::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

static FONTS: OnceLock<Mutex<HashMap<PathBuf, FontArc>>> = OnceLock::new();
static DEFAULT_FONT: OnceLock<FontArc> = OnceLock::new();

const DEFAULT_CANDIDATES: &[&str] = &[
    "/usr/share/fonts/google-noto-vf/NotoSans[wght].ttf",
    "/usr/share/fonts/google-noto/NotoSans-Bold.ttf",
    "/usr/share/fonts/noto/NotoSans-Bold.ttf",
    "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
    "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans-Bold.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
    "/usr/share/fonts/liberation-sans/LiberationSans-Bold.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
];

pub fn default_font() -> FontArc {
    DEFAULT_FONT
        .get_or_init(|| {
            for c in DEFAULT_CANDIDATES {
                if let Ok(bytes) = std::fs::read(c)
                    && let Ok(f) = FontArc::try_from_vec(bytes) {
                        return f;
                    }
            }
            FontArc::try_from_slice(epaint_default_fonts::UBUNTU_LIGHT).expect("built-in font")
        })
        .clone()
}

pub fn load_font(path: Option<&Path>) -> FontArc {
    let Some(path) = path else { return default_font() };
    let map = FONTS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut m = map.lock();
    if let Some(f) = m.get(path) {
        return f.clone();
    }
    let f = std::fs::read(path).ok().and_then(|b| FontArc::try_from_vec(b).ok()).unwrap_or_else(default_font);
    m.insert(path.to_path_buf(), f.clone());
    f
}

/// Scan common font folders (cached).
pub fn system_fonts() -> Arc<Vec<PathBuf>> {
    static LIST: OnceLock<Arc<Vec<PathBuf>>> = OnceLock::new();
    LIST.get_or_init(|| {
        let mut out = Vec::new();
        let mut dirs: Vec<PathBuf> = vec!["/usr/share/fonts".into(), "/usr/local/share/fonts".into()];
        if let Some(home) = std::env::var_os("HOME") {
            dirs.push(PathBuf::from(&home).join(".fonts"));
            dirs.push(PathBuf::from(&home).join(".local/share/fonts"));
        }
        if cfg!(windows) {
            dirs.push("C:\\Windows\\Fonts".into());
        }
        if cfg!(target_os = "macos") {
            dirs.push("/System/Library/Fonts".into());
            dirs.push("/Library/Fonts".into());
        }
        fn walk(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
            if depth > 5 || out.len() > 3000 {
                return;
            }
            let Ok(rd) = std::fs::read_dir(dir) else { return };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out, depth + 1);
                } else if let Some(ext) = p.extension().and_then(|e| e.to_str())
                    && matches!(ext.to_ascii_lowercase().as_str(), "ttf" | "otf") {
                        out.push(p);
                    }
            }
        }
        for d in dirs {
            walk(&d, &mut out, 0);
        }
        out.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
        Arc::new(out)
    })
    .clone()
}

/// Animation state for a title at a given clip-local time.
#[derive(Clone, Copy, Debug, Default)]
pub struct TitleAnimState {
    pub dx: f32,
    pub dy: f32,
    pub scale: f32,
    pub alpha: f32,
    pub blur: f32,
    /// Extra rotation in degrees.
    pub rot: f32,
    /// Number of visible characters (None = all).
    pub visible_chars: Option<usize>,
    pub visible_words: Option<usize>,
    /// Per-letter entrance / exit animation and its progress (0 hidden → 1 shown).
    pub char_in: Option<(TextAnimation, f32)>,
    pub char_out: Option<(TextAnimation, f32)>,
    /// Continuous wave phase (seconds), when the wave animation is active.
    pub wave: Option<f32>,
}

impl TitleAnimState {
    /// Hashable key for caching rendered titles.
    pub fn key(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::hash::DefaultHasher::new();
        let q = |v: f32| (v * 100.0).round() as i64;
        (q(self.dx), q(self.dy), q(self.blur), self.visible_chars, self.visible_words).hash(&mut h);
        self.char_in.map(|(k, p)| (k as u8, q(p))).hash(&mut h);
        self.char_out.map(|(k, p)| (k as u8, q(p))).hash(&mut h);
        self.wave.map(q).hash(&mut h);
        h.finish()
    }
}

fn ease(x: f32) -> f32 {
    1.0 - (1.0 - x).powi(3)
}

fn back(x: f32) -> f32 {
    let c1 = 1.70158;
    let c3 = c1 + 1.0;
    1.0 + c3 * (x - 1.0).powi(3) + c1 * (x - 1.0).powi(2)
}

fn bounce_out(x: f32) -> f32 {
    crate::keyframe::Easing::Bounce.apply(x)
}

/// Apply one half (entrance or exit) of an animation with progress `p`
/// (0 = hidden, 1 = fully shown).
fn half(s: &mut TitleAnimState, anim: TextAnimation, p: f32, out: bool, frame_h: f32, local: f64) {
    let dir = if out { -1.0 } else { 1.0 };
    match anim {
        TextAnimation::None | TextAnimation::Credits | TextAnimation::Typewriter | TextAnimation::WordByWord => {}
        TextAnimation::Fade => s.alpha *= p,
        TextAnimation::SlideUp => {
            s.dy += (1.0 - ease(p)) * frame_h * 0.15 * dir;
            s.alpha *= p;
        }
        TextAnimation::SlideLeft => {
            s.dx += (1.0 - ease(p)) * frame_h * 0.6 * dir;
            s.alpha *= p;
        }
        TextAnimation::Pop => {
            s.scale *= if out { ease(p) } else { back(p).max(0.0) };
            s.alpha *= (p * 2.0).min(1.0);
        }
        TextAnimation::Blur => {
            s.blur += (1.0 - p) * 30.0;
            s.alpha *= p;
        }
        TextAnimation::ZoomIn => {
            s.scale *= 1.0 + (1.0 - ease(p)) * 2.0;
            s.alpha *= p;
        }
        TextAnimation::SpinIn => {
            s.rot += (1.0 - ease(p)) * 360.0 * -dir;
            s.scale *= 0.2 + 0.8 * ease(p);
            s.alpha *= (p * 1.5).min(1.0);
        }
        TextAnimation::Drop => {
            s.dy -= (1.0 - bounce_out(p)) * frame_h * 0.6;
            s.alpha *= (p * 4.0).min(1.0);
        }
        TextAnimation::Flicker => {
            if p < 1.0 {
                let r = crate::effects::rand01((local * 24.0) as u32, 3, 11);
                s.alpha *= if r < p { 1.0 } else { 0.08 };
            }
        }
        TextAnimation::Glitch => {
            if p < 1.0 {
                let f = (local * 24.0) as u32;
                s.dx += (crate::effects::rand01(f, 1, 2) - 0.5) * 60.0 * (1.0 - p);
                s.dy += (crate::effects::rand01(f, 3, 4) - 0.5) * 16.0 * (1.0 - p);
                s.alpha *= if crate::effects::rand01(f, 5, 6) < 0.25 * (1.0 - p) { 0.2 } else { p.max(0.6) };
            }
        }
        TextAnimation::Wave => s.alpha *= p,
        TextAnimation::LetterFade | TextAnimation::Rise | TextAnimation::Bounce => {
            if out {
                s.char_out = Some((anim, p));
            } else {
                s.char_in = Some((anim, p));
            }
        }
    }
}

pub fn anim_state(t: &TitleData, local: f64, duration: f64, frame_h: f32) -> TitleAnimState {
    let mut s = TitleAnimState { scale: 1.0, alpha: 1.0, ..Default::default() };
    let ad = t.anim_duration.max(0.01).min(duration / 2.0);
    let pin = (local / ad).clamp(0.0, 1.0) as f32;
    let pout = ((duration - local) / ad).clamp(0.0, 1.0) as f32;
    let out_anim = t.out_animation.unwrap_or(t.animation);
    let n_chars = t.text.chars().count();

    // entrance
    match t.animation {
        TextAnimation::Typewriter => {
            let reveal = (duration * 0.6).min(t.anim_duration.max(0.02) * n_chars as f64 / 4.0).max(0.05);
            s.visible_chars = Some(((local / reveal).clamp(0.0, 1.0) * n_chars as f64).round() as usize);
        }
        TextAnimation::WordByWord => {
            let n = t.text.split_whitespace().count();
            let reveal = (duration * 0.6).max(0.05);
            s.visible_words = Some(((local / reveal).clamp(0.0, 1.0) * n as f64).ceil() as usize);
        }
        TextAnimation::Credits => {
            let p = (local / duration.max(0.01)) as f32;
            s.dy = frame_h * (1.0 - 2.0 * p) * 1.2;
        }
        a => half(&mut s, a, pin, false, frame_h, local),
    }
    // exit
    match out_anim {
        TextAnimation::Typewriter => {
            if pout < 1.0 {
                let shown = (pout as f64 * n_chars as f64).round() as usize;
                s.visible_chars = Some(s.visible_chars.map(|v| v.min(shown)).unwrap_or(shown));
            }
        }
        TextAnimation::WordByWord => {
            if pout < 1.0 {
                let n = t.text.split_whitespace().count();
                let shown = (pout as f64 * n as f64).ceil() as usize;
                s.visible_words = Some(s.visible_words.map(|v| v.min(shown)).unwrap_or(shown));
            }
        }
        TextAnimation::Credits => {}
        a => half(&mut s, a, pout, true, frame_h, local),
    }
    if t.animation == TextAnimation::Wave || out_anim == TextAnimation::Wave {
        s.wave = Some(local as f32);
    }
    s
}

/// Per-letter alpha and vertical offset (in multiples of the font size).
fn char_fx(kind: TextAnimation, p: f32, i: usize, n: usize, out: bool) -> (f32, f32) {
    let n = n.max(1);
    let order = if out { n - 1 - i.min(n - 1) } else { i };
    let start = order as f32 / n as f32 * 0.6;
    let q = ((p - start) / 0.4).clamp(0.0, 1.0);
    match kind {
        TextAnimation::LetterFade => (q, 0.0),
        TextAnimation::Rise => (q, (1.0 - ease(q)) * 0.8),
        TextAnimation::Bounce => ((q * 3.0).min(1.0), -(1.0 - bounce_out(q)) * 1.5),
        _ => (1.0, 0.0),
    }
}

struct Line {
    glyphs: Vec<(ab_glyph::GlyphId, f32)>, // glyph + x offset
    width: f32,
}

/// Render a title into a composition-sized image (`w`×`h`), where `scale` is
/// output pixels per project pixel.
pub fn render_title(t: &TitleData, w: usize, h: usize, scale: f32, st: &TitleAnimState) -> Img {
    let font = load_font(t.font.as_deref());
    let px_size = (t.size * scale).max(1.0);
    let sf = font.as_scaled(PxScale::from(px_size));
    let line_h = (sf.ascent() - sf.descent() + sf.line_gap()) * t.line_spacing;
    let letter = t.letter_spacing * scale;
    let source: String = if t.uppercase { t.text.to_uppercase() } else { t.text.clone() };

    // Build visible text according to reveal animations.
    let text: String = match (st.visible_chars, st.visible_words) {
        (Some(n), _) => source.chars().take(n).collect(),
        (_, Some(n)) => {
            let mut out = String::new();
            let mut words = 0;
            let mut in_word = false;
            for ch in source.chars() {
                if ch.is_whitespace() {
                    in_word = false;
                } else if !in_word {
                    in_word = true;
                    words += 1;
                    if words > n {
                        break;
                    }
                }
                out.push(ch);
            }
            out
        }
        _ => source.clone(),
    };

    // Layout uses the *full* text so revealed text doesn't shift around.
    let layout = |s: &str| -> Vec<Line> {
        s.split('\n')
            .map(|line| {
                let mut x = 0.0;
                let mut prev: Option<ab_glyph::GlyphId> = None;
                let mut glyphs = Vec::new();
                for ch in line.chars() {
                    let id = sf.glyph_id(ch);
                    if let Some(p) = prev {
                        x += sf.kern(p, id);
                    }
                    glyphs.push((id, x));
                    x += sf.h_advance(id) + letter;
                    prev = Some(id);
                }
                Line { glyphs, width: (x - letter).max(0.0) }
            })
            .collect()
    };
    let full = layout(&source);
    let vis = layout(&text);
    let block_w = full.iter().map(|l| l.width).fold(0.0, f32::max);
    let block_h = line_h * full.len() as f32;

    let cx = t.pos_x * w as f32 + st.dx * scale;
    let cy = t.pos_y * h as f32 + st.dy * scale;
    let left = cx - block_w / 2.0;
    let top = cy - block_h / 2.0;

    // Coverage mask of the fill (with per-letter animation).
    let total_glyphs: usize = full.iter().map(|l| l.glyphs.len()).sum();
    let mut mask = vec![0f32; w * h];
    let italic = if t.italic { 0.2 } else { 0.0 };
    let mut gi = 0usize;
    for (li, line) in vis.iter().enumerate() {
        let full_w = full.get(li).map(|l| l.width).unwrap_or(line.width);
        let lx = match t.align {
            TextAlign::Left => left,
            TextAlign::Center => left + (block_w - full_w) / 2.0,
            TextAlign::Right => left + block_w - full_w,
        };
        let baseline = top + li as f32 * line_h + sf.ascent();
        for (gid, gx) in &line.glyphs {
            let (mut ga, mut gdy) = (1.0f32, 0.0f32);
            if let Some((k, p)) = st.char_in {
                let (a, d) = char_fx(k, p, gi, total_glyphs, false);
                ga *= a;
                gdy += d;
            }
            if let Some((k, p)) = st.char_out {
                let (a, d) = char_fx(k, p, gi, total_glyphs, true);
                ga *= a;
                gdy += d;
            }
            if let Some(ph) = st.wave {
                gdy += (ph * 5.0 - gi as f32 * 0.55).sin() * 0.12;
            }
            gi += 1;
            if ga <= 0.003 {
                continue;
            }
            let base_y = baseline + gdy * px_size;
            let g = gid.with_scale_and_position(PxScale::from(px_size), point(lx + gx, base_y));
            if let Some(og) = font.outline_glyph(g) {
                let b = og.px_bounds();
                og.draw(|x, y, c| {
                    let fy = b.min.y + y as f32;
                    let shear = (base_y - fy) * italic;
                    let px = (b.min.x + x as f32 + shear) as isize;
                    let py = fy as isize;
                    if px >= 0 && py >= 0 && (px as usize) < w && (py as usize) < h {
                        let m = &mut mask[py as usize * w + px as usize];
                        *m = (*m + c * ga).min(1.0);
                    }
                });
            }
        }
    }

    // Bounding box of interest (text block + effects margin).
    let margin = (t.outline_width * scale
        + t.shadow_offset.abs() * scale
        + t.shadow_blur * scale * 2.0
        + t.glow * scale * 2.5
        + t.box_padding * scale
        + px_size * 1.6
        + 8.0) as isize;
    let bx0 = ((left as isize) - margin).max(0) as usize;
    let by0 = ((top as isize) - margin).max(0) as usize;
    let bx1 = ((left + block_w) as isize + margin).clamp(0, w as isize) as usize;
    let by1 = ((top + block_h) as isize + margin).clamp(0, h as isize) as usize;

    if t.bold {
        mask = dilate(&mask, w, h, (px_size * 0.025).max(0.6), (bx0, by0, bx1, by1));
    }
    let outline_mask = if t.outline_width > 0.0 {
        Some(dilate(&mask, w, h, t.outline_width * scale, (bx0, by0, bx1, by1)))
    } else {
        None
    };
    let shape_mask = outline_mask.as_ref().unwrap_or(&mask);

    let mut out = Img::new(w, h);

    // Background box (optionally rounded / full width).
    if t.box_color[3] > 0.0 && block_w > 0.0 {
        let pad = t.box_padding * scale;
        let (bxa, bxb) = if t.box_full_width { (0.0, w as f32) } else { (left - pad, left + block_w + pad) };
        let (bya, byb) = (top - pad, top + block_h + pad);
        let r = (t.box_radius * scale).min((bxb - bxa) / 2.0).min((byb - bya) / 2.0).max(0.0);
        let (ccx, ccy) = ((bxa + bxb) / 2.0, (bya + byb) / 2.0);
        let (hw, hh) = ((bxb - bxa) / 2.0, (byb - bya) / 2.0);
        let c = t.box_color;
        let y0 = bya.max(0.0) as usize;
        let y1 = (byb.ceil() as usize).min(h);
        let x0 = bxa.max(0.0) as usize;
        let x1 = (bxb.ceil() as usize).min(w);
        out.px.par_chunks_mut(w).enumerate().skip(y0).take(y1.saturating_sub(y0)).for_each(|(y, row)| {
            for (x, o) in row.iter_mut().enumerate().take(x1).skip(x0) {
                let qx = (x as f32 + 0.5 - ccx).abs() - (hw - r);
                let qy = (y as f32 + 0.5 - ccy).abs() - (hh - r);
                let d = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r;
                let a = (0.5 - d).clamp(0.0, 1.0) * c[3];
                *o = [c[0] * a, c[1] * a, c[2] * a, a];
            }
        });
    }

    // Shadow.
    if t.shadow && t.shadow_color[3] > 0.0 {
        let off = (t.shadow_offset * scale) as isize;
        let mut sh = Img::new(w, h);
        let c = t.shadow_color;
        for y in by0..by1 {
            let sy = y as isize - off;
            if sy < 0 || sy >= h as isize {
                continue;
            }
            for x in bx0..bx1 {
                let sx = x as isize - off;
                if sx < 0 || sx >= w as isize {
                    continue;
                }
                let a = shape_mask[sy as usize * w + sx as usize] * c[3];
                sh.px[y * w + x] = [c[0] * a, c[1] * a, c[2] * a, a];
            }
        }
        let blur = t.shadow_blur * scale / 2.0;
        if blur > 0.3 {
            img::gaussian_blur(&mut sh, blur, blur);
        }
        img::composite(&mut out, &sh, img::BlendMode::Normal, 1.0);
    }

    // Glow.
    if t.glow > 0.0 {
        let c = t.glow_color;
        let mut gl = Img::new(w, h);
        for y in by0..by1 {
            for x in bx0..bx1 {
                let a = shape_mask[y * w + x] * c[3];
                gl.px[y * w + x] = [c[0] * a, c[1] * a, c[2] * a, a];
            }
        }
        let sigma = t.glow * scale / 2.0;
        img::gaussian_blur(&mut gl, sigma, sigma);
        gl.px.par_iter_mut().for_each(|p| {
            for ch in p.iter_mut() {
                *ch = (*ch * 2.2).min(1.0);
            }
        });
        img::composite(&mut out, &gl, img::BlendMode::Screen, 1.0);
    }

    // Outline then fill (solid or gradient).
    let mut layer = Img::new(w, h);
    let fc = t.color;
    let gc = t.gradient;
    let (gs, gcn) = t.gradient_angle.to_radians().sin_cos();
    let half_ext = ((block_w * gcn.abs() + block_h * gs.abs()) / 2.0).max(1.0);
    let (bcx, bcy) = (left + block_w / 2.0, top + block_h / 2.0);
    let oc = t.outline_color;
    layer.px.par_chunks_mut(w).enumerate().skip(by0).take(by1.saturating_sub(by0)).for_each(|(y, row)| {
        for x in bx0..bx1 {
            let i = y * w + x;
            let fill = match gc {
                Some(g2) => {
                    let tt = (0.5 + ((x as f32 - bcx) * gcn + (y as f32 - bcy) * gs) / (2.0 * half_ext)).clamp(0.0, 1.0);
                    let mut c = [0.0; 4];
                    for k in 0..4 {
                        c[k] = fc[k] + (g2[k] - fc[k]) * tt;
                    }
                    c
                }
                None => fc,
            };
            let f = mask[i] * fill[3];
            let o = outline_mask.as_ref().map(|m| m[i] * oc[3]).unwrap_or(0.0);
            // fill over outline
            let a = f + o * (1.0 - f);
            if a <= 0.0 {
                continue;
            }
            let mut p = [0.0f32; 4];
            for ch in 0..3 {
                p[ch] = fill[ch] * f + oc[ch] * o * (1.0 - f);
            }
            p[3] = a;
            row[x] = p;
        }
    });
    img::composite(&mut out, &layer, img::BlendMode::Normal, 1.0);

    if st.blur > 0.3 {
        let b = st.blur * scale;
        img::gaussian_blur(&mut out, b, b);
    }
    let op = (t.opacity / 100.0).clamp(0.0, 1.0);
    if op < 0.999 {
        out.px.par_iter_mut().for_each(|p| {
            for c in p.iter_mut() {
                *c *= op;
            }
        });
    }
    out
}

/// Morphological dilation of a coverage mask with a disc of radius `r`.
fn dilate(mask: &[f32], w: usize, h: usize, r: f32, bbox: (usize, usize, usize, usize)) -> Vec<f32> {
    let (bx0, by0, bx1, by1) = bbox;
    let ri = r.ceil() as isize;
    let offsets: Vec<(isize, isize, f32)> = (-ri..=ri)
        .flat_map(|dy| (-ri..=ri).map(move |dx| (dx, dy)))
        .filter_map(|(dx, dy)| {
            let d = ((dx * dx + dy * dy) as f32).sqrt();
            if d <= r + 1.0 {
                // soft edge on the last pixel
                Some((dx, dy, (r + 1.0 - d).clamp(0.0, 1.0)))
            } else {
                None
            }
        })
        .collect();
    let mut out = mask.to_vec();
    out.par_chunks_mut(w).enumerate().skip(by0).take(by1.saturating_sub(by0)).for_each(|(y, row)| {
        for x in bx0..bx1 {
            let mut m = mask[y * w + x];
            for &(dx, dy, k) in &offsets {
                let sx = x as isize + dx;
                let sy = y as isize + dy;
                if sx >= 0 && sy >= 0 && (sx as usize) < w && (sy as usize) < h {
                    let v = mask[sy as usize * w + sx as usize] * k;
                    if v > m {
                        m = v;
                        if m >= 1.0 {
                            break;
                        }
                    }
                }
            }
            row[x] = m;
        }
    });
    out
}
