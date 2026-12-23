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


pub fn default_font() -> FontArc {
    DEFAULT_FONT
        .get_or_init(|| {
            for c in crate::platform::default_font_candidates() {
                if let Ok(bytes) = std::fs::read(&c)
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
        let dirs = crate::platform::font_dirs();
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
    /// Speed curve replacing the animations' own (None = theirs).
    pub curve: Option<crate::keyframe::Easing>,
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

/// How much of the title shows at progress `p` (1 = all) under curve `e`.
/// Exits count `p` down, so their curve is mirrored to still run forward in
/// time (an ease-in exit starts slowly and speeds away).
fn shown(e: crate::keyframe::Easing, p: f32, out: bool) -> f32 {
    if out { 1.0 - e.apply(1.0 - p) } else { e.apply(p) }
}

/// Apply one half (entrance or exit) of an animation with progress `p`
/// (0 = hidden, 1 = fully shown).
fn half(s: &mut TitleAnimState, anim: TextAnimation, p: f32, out: bool, frame_h: f32, local: f64) {
    let dir = if out { -1.0 } else { 1.0 };
    // a chosen speed curve replaces each animation's own easing
    let curve = s.curve;
    let ease = |x: f32| curve.map_or_else(|| ease(x), |e| shown(e, x, out));
    let back = |x: f32| curve.map_or_else(|| back(x), |e| shown(e, x, out));
    let bounce_out = |x: f32| curve.map_or_else(|| bounce_out(x), |e| shown(e, x, out));
    // fades and blurs follow it too (clamped: some curves overshoot)
    let fp = curve.map_or(p, |e| shown(e, p, out).clamp(0.0, 1.0));
    match anim {
        TextAnimation::None | TextAnimation::Credits | TextAnimation::Typewriter | TextAnimation::WordByWord => {}
        TextAnimation::Fade => s.alpha *= fp,
        TextAnimation::SlideUp => {
            s.dy += (1.0 - ease(p)) * frame_h * 0.15 * dir;
            s.alpha *= fp;
        }
        TextAnimation::SlideLeft => {
            s.dx += (1.0 - ease(p)) * frame_h * 0.6 * dir;
            s.alpha *= fp;
        }
        TextAnimation::Pop => {
            s.scale *= if out { ease(p) } else { back(p).max(0.0) };
            s.alpha *= (p * 2.0).min(1.0);
        }
        TextAnimation::Blur => {
            s.blur += (1.0 - fp) * 30.0;
            s.alpha *= fp;
        }
        TextAnimation::ZoomIn => {
            s.scale *= 1.0 + (1.0 - ease(p)) * 2.0;
            s.alpha *= fp;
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
        TextAnimation::Wave => s.alpha *= fp,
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
    let mut s = TitleAnimState { scale: 1.0, alpha: 1.0, curve: t.anim_ease, ..Default::default() };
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
fn char_fx(kind: TextAnimation, p: f32, i: usize, n: usize, out: bool, curve: Option<crate::keyframe::Easing>) -> (f32, f32) {
    let n = n.max(1);
    let order = if out { n - 1 - i.min(n - 1) } else { i };
    let start = order as f32 / n as f32 * 0.6;
    let q = ((p - start) / 0.4).clamp(0.0, 1.0);
    let ease = |x: f32| curve.map_or_else(|| ease(x), |e| shown(e, x, out));
    let bounce_out = |x: f32| curve.map_or_else(|| bounce_out(x), |e| shown(e, x, out));
    match kind {
        TextAnimation::LetterFade => (q, 0.0),
        TextAnimation::Rise => (q, (1.0 - ease(q)) * 0.8),
        TextAnimation::Bounce => ((q * 3.0).min(1.0), -(1.0 - bounce_out(q)) * 1.5),
        _ => (1.0, 0.0),
    }
}

struct Line {
    glyphs: Vec<(FontArc, ab_glyph::GlyphId, f32)>, // font + glyph + x offset
    width: f32,
}

/// Fonts for characters the title font lacks (Japanese, Chinese, Korean,
/// Arabic, Hebrew, Thai, Indic scripts…): the system's usual fallback fonts,
/// loaded the first time they are needed.
pub fn fallback_for(ch: char) -> Option<FontArc> {
    use ab_glyph::Font;
    struct Fallbacks {
        cands: Vec<PathBuf>,
        loaded: Vec<Option<Option<FontArc>>>,
        by_char: HashMap<char, Option<usize>>,
    }
    static FB: OnceLock<Mutex<Fallbacks>> = OnceLock::new();
    let fb = FB.get_or_init(|| {
        let mut cands: Vec<PathBuf> = crate::platform::fallback_font_candidates().into_iter().filter(|p| p.is_file()).collect();
        // other script fonts installed on the system (Noto families etc.)
        const SCRIPTS: &[&str] = &[
            "cjk", "fallback", "arabic", "naskh", "hebrew", "thai", "devanagari", "bengali", "tamil", "gurmukhi", "gujarati", "telugu", "kannada", "malayalam",
            "sinhala", "khmer", "lao", "myanmar", "georgian", "armenian", "ethiopic",
        ];
        for p in system_fonts().iter() {
            let n = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
            let style_ok = n.contains("regular") || n.contains("-vf") || n.contains("[wght]") || !n.contains('-');
            if style_ok && !n.contains("mono") && !n.contains("serif") && SCRIPTS.iter().any(|k| n.contains(k)) && !cands.contains(p) {
                cands.push(p.clone());
            }
        }
        let n = cands.len();
        Mutex::new(Fallbacks { cands, loaded: vec![None; n], by_char: HashMap::new() })
    });
    let mut f = fb.lock();
    if let Some(i) = f.by_char.get(&ch).copied() {
        return i.and_then(|i| f.loaded[i].clone().flatten());
    }
    let mut found = None;
    for i in 0..f.cands.len() {
        if f.loaded[i].is_none() {
            let font = std::fs::read(&f.cands[i]).ok().and_then(|b| FontArc::try_from_vec(b).ok());
            f.loaded[i] = Some(font);
        }
        if let Some(Some(font)) = &f.loaded[i] {
            if font.glyph_id(ch).0 != 0 {
                found = Some(i);
                break;
            }
        }
    }
    f.by_char.insert(ch, found);
    found.and_then(|i| f.loaded[i].clone().flatten())
}

/// Render a title into a composition-sized image (`w`×`h`), where `scale` is
/// output pixels per project pixel.
/// A title's letters as a coverage mask (laid out and animated), with where
/// the text block is: the part of `render_title` done on the CPU in every
/// mode (the GPU does the rest in GPU mode, `gpu::draw_title`).
pub(crate) struct TitleMask {
    /// Coverage 0..1, w × h.
    pub mask: Vec<f32>,
    pub px_size: f32,
    pub left: f32,
    pub top: f32,
    pub block_w: f32,
    pub block_h: f32,
    /// Region of interest: the text block and the effects' margin.
    pub bbox: (usize, usize, usize, usize),
}

pub(crate) fn title_mask(t: &TitleData, w: usize, h: usize, scale: f32, st: &TitleAnimState) -> TitleMask {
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
                    if id.0 == 0 && !ch.is_whitespace() && !ch.is_control() {
                        if let Some(fb) = fallback_for(ch) {
                            let fs = fb.as_scaled(PxScale::from(px_size));
                            let fid = fs.glyph_id(ch);
                            glyphs.push((fb.clone(), fid, x));
                            x += fs.h_advance(fid) + letter;
                            prev = None;
                            continue;
                        }
                    }
                    if let Some(p) = prev {
                        x += sf.kern(p, id);
                    }
                    glyphs.push((font.clone(), id, x));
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
        for (gfont, gid, gx) in &line.glyphs {
            let (mut ga, mut gdy) = (1.0f32, 0.0f32);
            if let Some((k, p)) = st.char_in {
                let (a, d) = char_fx(k, p, gi, total_glyphs, false, st.curve);
                ga *= a;
                gdy += d;
            }
            if let Some((k, p)) = st.char_out {
                let (a, d) = char_fx(k, p, gi, total_glyphs, true, st.curve);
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
            if let Some(og) = gfont.outline_glyph(g) {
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

    TitleMask { mask, px_size, left, top, block_w, block_h, bbox: (bx0, by0, bx1, by1) }
}

pub fn render_title(t: &TitleData, w: usize, h: usize, scale: f32, st: &TitleAnimState) -> Img {
    let TitleMask { mut mask, px_size, left, top, block_w, block_h, bbox: (bx0, by0, bx1, by1) } = title_mask(t, w, h, scale, st);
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

    // Background box (shape, border or custom picture).
    let custom = t.box_shape == crate::model::BoxShape::Custom && t.box_image.is_some();
    let has_box = (custom || t.box_color[3] > 0.0 || (t.box_border > 0.0 && t.box_border_color[3] > 0.0)) && block_w > 0.0;
    if has_box {
        let pad = t.box_padding * scale;
        let (bxa, bxb) = if t.box_full_width { (0.0, w as f32) } else { (left - pad, left + block_w + pad) };
        let (bya, byb) = (top - pad, top + block_h + pad);
        draw_box(&mut out, t, [bxa, bya, bxb, byb], scale);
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Japanese / Korean text falls back to a system font instead of boxes
    /// (skipped where no such font is installed).
    #[test]
    fn cjk_falls_back_to_a_system_font() {
        if fallback_for('日').is_none() {
            eprintln!("no CJK font on this system: skipping");
            return;
        }
        let ink = |text: &str| {
            let td = TitleData { text: text.into(), size: 60.0, ..Default::default() };
            let img = render_title(&td, 400, 120, 1.0, &TitleAnimState { scale: 1.0, alpha: 1.0, ..Default::default() });
            img.px.iter().map(|p| p[3]).sum::<f32>()
        };
        // distinct glyphs: different ink; missing-glyph boxes would all look alike
        let (a, b) = (ink("日本語の字幕"), ink("一一一一一一"));
        assert!(a > 50.0 && b > 10.0, "{a} {b}");
        assert!((a - b).abs() > a * 0.2, "glyphs look identical: {a} {b}");
    }

    #[test]
    fn title_speed_curve_runs_forward_in_time() {
        use crate::keyframe::Easing;
        let t = |e| TitleData { animation: TextAnimation::SlideLeft, anim_duration: 1.0, anim_ease: e, ..Default::default() };
        let dx = |e, local| anim_state(&t(e), local, 4.0, 1000.0).dx.abs();
        // linear: a quarter in, three quarters of the way left to go
        assert!((dx(Some(Easing::Linear), 0.25) - 0.75 * 600.0).abs() < 1.0);
        // ease in starts slowly on the way in and on the way out
        assert!(dx(Some(Easing::EaseIn), 0.25) > dx(Some(Easing::Linear), 0.25));
        assert!(dx(Some(Easing::EaseIn), 3.25) < dx(Some(Easing::Linear), 3.25));
        // rest in the middle, and unchanged without a curve
        assert!(dx(Some(Easing::Elastic), 2.0) < 1e-3);
        assert!(dx(None, 0.25) < dx(Some(Easing::Linear), 0.25));
    }
}

/// Signed distance to a polygon (negative inside).
fn sd_polygon(v: &[(f32, f32)], x: f32, y: f32) -> f32 {
    let mut d = (x - v[0].0).powi(2) + (y - v[0].1).powi(2);
    let mut s = 1.0f32;
    let n = v.len();
    let mut j = n - 1;
    for i in 0..n {
        let (ex, ey) = (v[j].0 - v[i].0, v[j].1 - v[i].1);
        let (wx, wy) = (x - v[i].0, y - v[i].1);
        let k = ((wx * ex + wy * ey) / (ex * ex + ey * ey).max(1e-6)).clamp(0.0, 1.0);
        let (bx, by) = (wx - ex * k, wy - ey * k);
        d = d.min(bx * bx + by * by);
        let c1 = y >= v[i].1;
        let c2 = y < v[j].1;
        let c3 = ex * wy > ey * wx;
        if (c1 && c2 && c3) || (!c1 && !c2 && !c3) {
            s = -s;
        }
        j = i;
    }
    s * d.sqrt()
}

fn sd_round_rect(x: f32, y: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let r = r.min(hw).min(hh).max(0.0);
    let qx = x.abs() - (hw - r);
    let qy = y.abs() - (hh - r);
    (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r
}

fn sd_circle(x: f32, y: f32, cx: f32, cy: f32, r: f32) -> f32 {
    ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() - r
}

/// Distance to the box outline for shape `shape`, in pixels, relative to the
/// box centre; `hw`/`hh` = half size of the padded text box, `r` = corner radius.
fn box_sdf(shape: crate::model::BoxShape, x: f32, y: f32, hw: f32, hh: f32, r: f32, line: f32) -> f32 {
    use crate::model::BoxShape as B;
    match shape {
        B::Rectangle | B::Custom => sd_round_rect(x, y, hw, hh, r),
        B::Pill => sd_round_rect(x, y, hw + hh * 0.35, hh, hh),
        B::Slanted => {
            let k = 0.32;
            sd_round_rect(x + y * k, y, hw + hh * k * 0.5, hh, r) * 0.95
        }
        B::CutCorners => {
            let c = (hh * 0.4).max(r).min(hh);
            sd_polygon(&[(-hw + c, -hh), (hw, -hh), (hw, hh - c), (hw - c, hh), (-hw, hh), (-hw, -hh + c)], x, y)
        }
        B::Hexagon => {
            let e = hh * 0.6;
            sd_polygon(&[(-hw - e, 0.0), (-hw, -hh), (hw, -hh), (hw + e, 0.0), (hw, hh), (-hw, hh)], x, y)
        }
        B::Arrow => sd_polygon(&[(-hw, -hh), (hw, -hh), (hw + hh * 0.9, 0.0), (hw, hh), (-hw, hh)], x, y),
        B::Tag => {
            let tip = hh * 0.85;
            let body = sd_polygon(&[(-hw - tip, 0.0), (-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh)], x, y);
            // the hole of a price tag
            body.max(-sd_circle(x, y, -hw - tip * 0.35, 0.0, hh * 0.16))
        }
        B::Ribbon => {
            let (e, n) = (hh * 0.9, hh * 0.45);
            sd_polygon(&[(-hw - e, -hh), (hw + e, -hh), (hw + e - n, 0.0), (hw + e, hh), (-hw - e, hh), (-hw - e + n, 0.0)], x, y)
        }
        B::SpeechBubble => {
            let body = sd_round_rect(x, y, hw, hh, r.max(hh * 0.45));
            let tail = sd_polygon(&[(-hw * 0.55, hh * 0.5), (-hw * 0.2, hh * 0.5), (-hw * 0.65, hh + hh * 0.85)], x, y);
            body.min(tail)
        }
        B::ThoughtBubble => {
            let body = sd_round_rect(x, y, hw, hh, hh);
            let b1 = sd_circle(x, y, -hw * 0.6, hh * 1.45, hh * 0.32);
            let b2 = sd_circle(x, y, -hw * 0.75, hh * 2.1, hh * 0.18);
            body.min(b1).min(b2)
        }
        B::Ellipse => {
            // circumscribed ellipse (the text corners stay inside)
            let (a, b) = (hw * 1.2, hh * 1.45);
            let k0 = ((x / a).powi(2) + (y / b).powi(2)).sqrt();
            let k1 = ((x / (a * a)).powi(2) + (y / (b * b)).powi(2)).sqrt().max(1e-6);
            k0 * (k0 - 1.0) / k1
        }
        B::Underline => {
            let th = line.max(3.0);
            sd_round_rect(x, y - (hh - th / 2.0), hw, th / 2.0, r.min(th / 2.0))
        }
        B::Burst => {
            // jagged explosion star round an ellipse that holds the text
            const N: usize = 13;
            let (a, b) = (hw * 1.25 + hh * 0.5, hh * 1.9);
            let mut pts = [(0.0f32, 0.0f32); 2 * N];
            for (i, p) in pts.iter_mut().enumerate() {
                let ang = i as f32 / (2 * N) as f32 * std::f32::consts::TAU + 0.12;
                // deterministic irregular spikes
                let jit = ((i as f32 * 12.9898).sin() * 43758.547).fract().abs();
                let k = if i % 2 == 0 { 1.18 + jit * 0.28 } else { 0.78 + jit * 0.08 };
                *p = (ang.cos() * a * k, ang.sin() * b * k);
            }
            sd_polygon(&pts, x, y)
        }
        B::Shout => {
            // a spiky outline round the text, with a spiky tail
            const N: usize = 18;
            let (a, b) = (hw * 1.15 + hh * 0.3, hh * 1.55);
            let mut pts = [(0.0f32, 0.0f32); 2 * N];
            for (i, p) in pts.iter_mut().enumerate() {
                let ang = i as f32 / (2 * N) as f32 * std::f32::consts::TAU;
                let k = if i % 2 == 0 { 1.12 } else { 0.94 };
                *p = (ang.cos() * a * k, ang.sin() * b * k);
            }
            let body = sd_polygon(&pts, x, y);
            let tail = sd_polygon(&[(-a * 0.42, b * 0.55), (-a * 0.12, b * 0.75), (-a * 0.62, b * 1.45)], x, y);
            body.min(tail)
        }
        B::Brackets => {
            let th = line.max(3.0);
            let band = (sd_round_rect(x, y, hw, hh, r) + th / 2.0).abs() - th / 2.0;
            let l = hw.min(hh) * 0.55;
            band.max((hw - l - x.abs()).max(hh - l - y.abs()))
        }
    }
}

/// Draw a title's background box into `out` (premultiplied).
pub(crate) fn draw_box(out: &mut Img, t: &TitleData, rect: [f32; 4], scale: f32) {
    use crate::model::BoxShape as B;
    let (w, h) = (out.w, out.h);
    let [bxa, bya, bxb, byb] = rect;
    let (ccx, ccy) = ((bxa + bxb) / 2.0, (bya + byb) / 2.0);
    let (hw, hh) = (((bxb - bxa) / 2.0).max(1.0), ((byb - bya) / 2.0).max(1.0));
    let r = (t.box_radius * scale).max(0.0);
    let bw = t.box_border * scale;
    let line = (t.box_padding * scale * 0.35).max(bw);
    let shape = t.box_shape;
    let fill = t.box_color;
    let bc = t.box_border_color;
    // custom picture: stretched with its ends kept (3-slice), tinted by the box colour
    let pic = if shape == B::Custom { t.box_image.as_deref().and_then(crate::particles::sprite) } else { None };
    let pic_img = pic.as_ref().map(|sp| sp.level_for((2.0 * hh).max(2.0 * hw)));
    // generous bounds: some shapes stick out of the text box
    let ext = if matches!(shape, B::Burst | B::Shout) { hh * 2.4 + hw * 0.6 } else { hh * 2.4 } + bw + 2.0;
    let x0 = ((bxa - ext).floor().max(0.0)) as usize;
    let x1 = ((bxb + ext).ceil().max(0.0) as usize).min(w);
    let y0 = ((bya - ext).floor().max(0.0)) as usize;
    let y1 = ((byb + ext).ceil().max(0.0) as usize).min(h);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let slice = (t.box_slice / 100.0).clamp(0.0, 0.49);
    out.px.par_chunks_mut(w).enumerate().skip(y0).take(y1 - y0).for_each(|(y, row)| {
        for (x, o) in row.iter_mut().enumerate().take(x1).skip(x0) {
            let (lx, ly) = (x as f32 + 0.5 - ccx, y as f32 + 0.5 - ccy);
            if let Some(pi) = pic_img {
                // picture box: map the pixel into the picture
                if lx.abs() > hw || ly.abs() > hh {
                    continue;
                }
                let (bw_, bh_) = (2.0 * hw, 2.0 * hh);
                let (px_, py_) = (lx + hw, ly + hh);
                let v = py_ / bh_;
                // the ends keep the picture's aspect ratio (as tall as the box)
                let end = (slice * pi.w as f32 * bh_ / pi.h as f32).min(bw_ / 2.0);
                let u = if px_ < end {
                    px_ / end.max(1e-3) * slice
                } else if px_ > bw_ - end {
                    1.0 - slice + (px_ - (bw_ - end)) / end.max(1e-3) * slice
                } else {
                    slice + (px_ - end) / (bw_ - 2.0 * end).max(1e-3) * (1.0 - 2.0 * slice)
                };
                let s = pi.sample_clamped(u * pi.w as f32, v * pi.h as f32);
                // edge anti-aliasing
                let aa = (hw - lx.abs() + 0.5).clamp(0.0, 1.0) * (hh - ly.abs() + 0.5).clamp(0.0, 1.0);
                // the box colour tints the picture; a transparent box colour = the picture as it is
                let (k, tint) = if fill[3] > 0.0 { (fill[3] * aa, [fill[0], fill[1], fill[2]]) } else { (aa, [1.0; 3]) };
                *o = [s[0] * tint[0] * k, s[1] * tint[1] * k, s[2] * tint[2] * k, s[3] * k];
                continue;
            }
            let d = box_sdf(shape, lx, ly, hw, hh, r, line);
            let fa = if shape == B::Brackets { 0.0 } else { (0.5 - d).clamp(0.0, 1.0) * fill[3] };
            let (ba, bcol) = if shape == B::Brackets {
                ((0.5 - d).clamp(0.0, 1.0) * fill[3], fill)
            } else if bw > 0.0 {
                // border straddles the outline, drawn over the fill
                (((0.5 - ((d + bw / 2.0).abs() - bw / 2.0)).clamp(0.0, 1.0)) * bc[3], bc)
            } else {
                (0.0, bc)
            };
            if fa <= 0.0 && ba <= 0.0 {
                continue;
            }
            let a = ba + fa * (1.0 - ba);
            *o = [
                bcol[0] * ba + fill[0] * fa * (1.0 - ba),
                bcol[1] * ba + fill[1] * fa * (1.0 - ba),
                bcol[2] * ba + fill[2] * fa * (1.0 - ba),
                a,
            ];
        }
    });
}
