//! The passes of the effects in `effects.wgsl` (kinds 20 and up): the same
//! maths as the CPU versions in effects*.rs, built from single passes,
//! the Gaussian blur and smaller working copies.

use super::{PassCmd, T, Temps, fx_cmd, gauss};
use crate::effects::EffectKind;
use crate::render::GpuFx;

/// Effects with passes here.
pub fn handles(kind: EffectKind) -> bool {
    use EffectKind::*;
    matches!(
        kind,
        FindEdges
            | Emboss
            | ChromaticAberration
            | OldFilm
            | ChromaKey
            | LumaKey
            | WaveWarp
            | Swirl
            | Glitch
            | Scanlines
            | LightLeak
            | NightVision
            | Cartoon
            | PencilSketch
            | Halftone
            | PixelArt
            | RadialBlur
            | SpinBlur
            | TiltShift
            | Fisheye
            | Kaleidoscope
            | Ripple
            | CameraShake
            | MirrorQuad
            | LensFlare
            | ShadowsHighlights
            | Clarity
            | Dehaze
            | LensDistortion
            | NeonEdges
            | Tile
            | PolarCoordinates
            | Strobe
            | Dither
            | FilmEmulation
            | Halation
            | Diffusion
            | LightRays
            | StarGlint
            | Prism
            | SkinSmooth
            | LensDefocus
            | Oversaturate
            | ComicBook
            | Manga
            | CelShade
            | SpeedLines
            | ComicPanel
            | WindowRain
            | WindowShower
            | Mist
            | Fog
    )
}

/// Builds one effect's passes.
pub(super) struct Fb<'a> {
    pub cmds: &'a mut Vec<PassCmd>,
    pub temps: &'a mut Temps,
    pub smalls: &'a mut Vec<(u32, u32)>,
    pub shapes: &'a mut Vec<[f32; 4]>,
    pub w: u32,
    pub h: u32,
    /// The effect's input: never given back.
    pub input: T,
}

const Z: [f32; 4] = [0.0; 4];

impl Fb<'_> {
    /// A frame-sized pass reading `a` and `b`.
    fn pass(&mut self, kind: u32, a: T, b: T, p: [[f32; 4]; 4]) -> T {
        let out = T::Tmp(self.temps.take());
        self.cmds.push(fx_cmd(out, a, b, kind, p));
        out
    }
    /// A frame-sized pass into a 32-bit float texture.
    fn pass_wide(&mut self, kind: u32, a: T, b: T, p: [[f32; 4]; 4]) -> T {
        let out = T::Wide(self.temps.take_wide());
        self.cmds.push(fx_cmd(out, a, b, kind, p));
        out
    }
    /// A pass into a new texture of size `w` × `h`.
    fn pass_small(&mut self, (w, h): (u32, u32), kind: u32, a: T, b: T, p: [[f32; 4]; 4]) -> T {
        if (w, h) == (self.w, self.h) {
            return self.pass(kind, a, b, p);
        }
        self.smalls.push((w, h));
        let out = T::Small(self.smalls.len() - 1);
        self.cmds.push(fx_cmd(out, a, b, kind, p));
        out
    }
    fn free(&mut self, t: T) {
        if t != self.input {
            self.temps.give(t);
        }
    }
    /// `img::gaussian_blur` of a frame-sized texture.
    fn blur(&mut self, t: T, sx: f32, sy: f32) -> T {
        let out = gauss(t, sx, sy, self.cmds, self.temps);
        if out != t {
            self.free(t);
        }
        out
    }
    /// `img::gaussian_blur` of a texture of size `size`.
    fn blur_sized(&mut self, t: T, size: (u32, u32), sx: f32, sy: f32) -> T {
        if size == (self.w, self.h) {
            return self.blur(t, sx, sy);
        }
        let mut cur = t;
        for (sigma, kind) in [(sx, super::fxk::BOX_H), (sy, super::fxk::BOX_V)] {
            if sigma < 0.5 {
                continue;
            }
            for r in crate::img::boxes_for_gauss(sigma) {
                if r == 0 {
                    continue;
                }
                cur = self.pass_small(size, kind, cur, cur, [[r as f32, 0.0, 0.0, 0.0], Z, Z, Z]);
            }
        }
        cur
    }
    /// Two box passes across and down, twice (effects_comic.rs `blur`), in
    /// 32-bit floats: the guided filter and the ink take differences.
    fn box2(&mut self, t: T, r: usize) -> T {
        if r == 0 {
            return t;
        }
        let mut cur = t;
        for _ in 0..2 {
            for kind in [super::fxk::BOX_H, super::fxk::BOX_V] {
                let out = self.pass_wide(kind, cur, cur, [[r as f32, 0.0, 0.0, 0.0], Z, Z, Z]);
                if cur != t {
                    self.free(cur);
                }
                cur = out;
            }
        }
        cur
    }
    /// Extra data for a pass; its index goes in p3.w.
    fn data(&mut self, v: impl IntoIterator<Item = [f32; 4]>) -> f32 {
        let at = self.shapes.len();
        self.shapes.extend(v);
        if self.shapes.len() == at {
            self.shapes.push(Z);
        }
        at as f32
    }
    /// `effects_pro.rs shrink`: a copy at most `max_w` wide, its size and factor.
    fn shrink(&mut self, t: T, max_w: u32) -> (T, (u32, u32), f32) {
        if self.w <= max_w {
            return (t, (self.w, self.h), 1.0);
        }
        let f = max_w as f32 / self.w as f32;
        let size = (max_w, ((self.h as f32 * f).round() as u32).max(1));
        (self.resized(t, size), size, f)
    }
    /// `Img::resized` from the frame size.
    fn resized(&mut self, t: T, (nw, nh): (u32, u32)) -> T {
        let (sx, sy) = (self.w as f32 / nw as f32, self.h as f32 / nh as f32);
        let area = (sx > 1.5 || sy > 1.5) as u32 as f32;
        self.pass_small((nw, nh), 61, t, t, [[sx, sy, area, 0.0], Z, Z, Z])
    }
    /// `effects_pro.rs add_glow` of `glow` (of size `gs`) onto `t`.
    fn add_glow(&mut self, t: T, glow: T, gs: (u32, u32), amount: f32) -> T {
        let same = (gs == (self.w, self.h)) as u32 as f32;
        self.pass(63, t, glow, [[amount, same, gs.0 as f32 / self.w as f32, gs.1 as f32 / self.h as f32], Z, Z, Z])
    }
    /// `effects_comic.rs flatten`: the self-guided filter.
    fn flatten(&mut self, t: T, r: usize, eps: f32) -> T {
        let sq = self.pass_wide(75, t, t, [Z; 4]);
        let mi = self.box2(t, r);
        let mii = self.box2(sq, r);
        self.free(sq);
        let a = self.pass_wide(76, mi, mii, [[eps, 0.0, 0.0, 0.0], Z, Z, Z]);
        self.free(mii);
        let b = self.pass_wide(77, a, mi, [Z; 4]);
        self.free(mi);
        let ma = self.box2(a, r);
        self.free(a);
        let mb = self.box2(b, r);
        self.free(b);
        let ai = self.pass_wide(78, t, ma, [Z; 4]);
        self.free(ma);
        let out = self.pass_wide(79, ai, mb, [Z; 4]);
        self.free(ai);
        self.free(mb);
        out
    }
    /// `effects_comic.rs ink`, or `None` when there are no outlines.
    fn ink(&mut self, t: T, width: f32, amount: f32) -> Option<T> {
        if width <= 0.05 || amount <= 0.0 {
            return None;
        }
        let l = self.pass_wide(80, t, t, [Z; 4]);
        let r1 = (width * 0.6).round().max(1.0) as usize;
        let r2 = (width * 1.3).round().max(2.0) as usize;
        let a = self.box2(l, r1);
        let b = self.box2(l, r2);
        self.free(l);
        let ab = self.pass_wide(81, a, b, [Z; 4]);
        self.free(a);
        self.free(b);
        let lc = self.box2(ab, r2 * 3);
        let sens = 0.012 * (1.2 - amount);
        let ink = self.pass(82, ab, lc, [[sens, amount, 0.0, 0.0], Z, Z, Z]);
        self.free(ab);
        self.free(lc);
        Some(ink)
    }
}

/// The passes of `fx` on `b.input`, or `None` for an effect not handled here.
/// Returns the input itself when the effect does nothing.
pub(super) fn passes(fx: &GpuFx, b: &mut Fb) -> Option<T> {
    use EffectKind::*;
    let v = &fx.v;
    let col = fx.col;
    let input = b.input;
    let (w, h) = (b.w as usize, b.h as usize);
    let (fw, fh) = (w as f32, h as f32);
    let t = fx.time as f32;
    let frame = (fx.time * 30.0) as u32;
    let bits = f32::from_bits;
    let single = |b: &mut Fb, kind: u32, p: [[f32; 4]; 4]| b.pass(kind, input, input, p);
    Some(match fx.kind {
        FindEdges => single(b, 20, [[v[0] / 100.0, (v[1] > 0.5) as u32 as f32, 0.0, 0.0], Z, Z, Z]),
        Emboss => single(b, 21, [[v[0], v[1] / 100.0, 0.0, 0.0], Z, Z, Z]),
        ChromaticAberration => {
            if v[0] < 0.1 {
                return Some(input);
            }
            single(b, 22, [[v[0], 0.0, 0.0, 0.0], Z, Z, Z])
        }
        OldFilm => {
            let Some(f) = crate::effects::old_film_frame(v, fx.time, fx.scale, w, h) else { return Some(input) };
            let soft = if f.soft > 0.3 { b.blur(input, f.soft, f.soft) } else { input };
            let lines = b.data(f.lines.iter().flat_map(|l| [[l.0, l.1, l.2, l.3 as u32 as f32], [bits(l.4), 0.0, 0.0, 0.0]]));
            let film = b.pass(
                23,
                soft,
                soft,
                [[f.amt, f.look as f32, f.grain, f.vign], [f.wx, f.wy, f.gain, f.gx], [f.gy, bits(f.gseed), f.lift, f.sc], [f.lines.len() as f32, 0.0, 0.0, lines]],
            );
            b.free(soft);
            if f.dust.is_empty() {
                return Some(film);
            }
            let dust = b.data(f.dust.iter().copied());
            let out = b.pass(24, film, film, [[f.dust.len() as f32, 0.0, 0.0, 0.0], Z, Z, [0.0, 0.0, 0.0, dust]]);
            b.free(film);
            out
        }
        ChromaKey => {
            let key_cb = -0.1146 * col[0] - 0.3854 * col[1] + 0.5 * col[2];
            let key_cr = 0.5 * col[0] - 0.4542 * col[1] - 0.0458 * col[2];
            let dom = if col[1] >= col[0] && col[1] >= col[2] { 1.0 } else if col[2] >= col[0] { 2.0 } else { 0.0 };
            single(b, 25, [[key_cb, key_cr, v[0] / 100.0 * 0.5, (v[1] / 100.0).max(0.001) * 0.4], [v[2] / 100.0, dom, 0.0, 0.0], Z, Z])
        }
        LumaKey => single(b, 26, [[v[0] / 100.0, (v[1] / 100.0).max(1e-3), (v[2] > 0.5) as u32 as f32, 0.0], Z, Z, Z]),
        WaveWarp => single(b, 27, [[v[0], v[1].max(1.0), t * v[2] * std::f32::consts::TAU, (v[3] > 0.5) as u32 as f32], Z, Z, Z]),
        Swirl => single(b, 28, [[v[0].to_radians(), (v[1] / 100.0) * fw.min(fh) * 0.5 * 1.4, 0.0, 0.0], Z, Z, Z]),
        Glitch => {
            let amt = v[0] / 100.0;
            single(b, 29, [[amt, v[1].max(1.0).floor(), v[2] * amt, bits((t * v[3]) as u32)], Z, Z, Z])
        }
        Scanlines => single(b, 30, [[v[0] / 100.0, v[1].max(2.0), v[2] / 100.0, 0.0], Z, Z, Z]),
        LightLeak => {
            let bl = crate::effects_extra::light_leak_blobs(v[0] / 100.0, v[1], v[2] / 100.0, t, fw, fh);
            single(b, 31, [col, bl[0], bl[1], bl[2]])
        }
        NightVision => single(b, 32, [[v[0] / 100.0, v[1] / 100.0, v[2], bits(frame)], Z, Z, Z]),
        Cartoon => {
            let smooth = if v[2] > 0.3 { b.blur(input, v[2], v[2]) } else { input };
            let out = b.pass(33, smooth, smooth, [[v[0].round().max(2.0) - 1.0, v[1] / 100.0, 0.0, 0.0], Z, Z, Z]);
            b.free(smooth);
            out
        }
        PencilSketch => {
            let inv = single(b, 34, [Z; 4]);
            let blurred = b.blur(inv, v[1], v[1]);
            let out = b.pass(35, input, blurred, [[v[0] / 100.0, v[2] / 100.0, 0.0, 0.0], Z, Z, Z]);
            b.free(blurred);
            out
        }
        Halftone => single(b, 36, [[v[0].max(2.0), (v[1] > 0.5) as u32 as f32, v[2].to_radians(), v[3] / 100.0], Z, Z, Z]),
        PixelArt => single(b, 37, [[v[0].max(1.0).floor(), v[1].round().max(2.0) - 1.0, 0.0, 0.0], Z, Z, Z]),
        RadialBlur => single(b, 38, [[v[0] / 100.0 * 0.4, v[1] / 100.0 * fw, v[2] / 100.0 * fh, 0.0], Z, Z, Z]),
        SpinBlur => single(b, 39, [[v[0].to_radians(), v[1] / 100.0 * fw, v[2] / 100.0 * fh, 0.0], Z, Z, Z]),
        TiltShift => {
            let blurred = b.blur(input, v[2] / 2.0, v[2] / 2.0);
            let out = b.pass(40, input, blurred, [[v[0] / 100.0 * fh, v[1] / 100.0 * fh / 2.0, v[3] / 100.0, 0.0], Z, Z, Z]);
            b.free(blurred);
            out
        }
        Fisheye => single(b, 41, [[v[0] / 100.0, v[1] / 100.0 * fw.min(fh) * 0.5, 0.0, 0.0], Z, Z, Z]),
        Kaleidoscope => single(b, 42, [[v[0].round().max(2.0), (v[1] + v[2] * t).to_radians(), 0.0, 0.0], Z, Z, Z]),
        Ripple => single(b, 43, [[v[0], v[1].max(1.0), t * v[2] * std::f32::consts::TAU, 0.0], Z, Z, Z]),
        CameraShake => {
            let sn = crate::effects_extra::smooth_noise;
            let (ox, oy) = (sn(t * v[1], 1) * v[0], sn(t * v[1], 2) * v[0]);
            let rot = sn(t * v[1], 3) * v[2].to_radians();
            let (s, c) = (-rot).sin_cos();
            single(b, 45, [[ox, oy, s, c], [v[3] / 100.0, 0.0, 0.0, 0.0], Z, Z])
        }
        MirrorQuad => single(b, 44, [[v[0].round(), 0.0, 0.0, 0.0], Z, Z, Z]),
        LensFlare => single(b, 46, [[v[0] / 100.0 * fw, v[1] / 100.0 * fh, v[2] / 100.0, v[3] / 100.0], col, Z, Z]),
        ShadowsHighlights | Clarity => {
            let sigma = if fx.kind == Clarity { v[1] * 0.5 } else { v[3] * 0.5 };
            let l = single(b, 47, [Z; 4]);
            let base = if sigma > 0.3 { b.blur(l, sigma, sigma) } else { l };
            let out = if fx.kind == Clarity {
                b.pass(49, input, base, [[v[0] / 100.0, 0.0, 0.0, 0.0], Z, Z, Z])
            } else {
                b.pass(48, input, base, [[v[0] / 100.0, v[1] / 100.0, v[2] / 100.0, 0.0], Z, Z, Z])
            };
            b.free(base);
            out
        }
        Dehaze => {
            let amt = v[0] / 100.0;
            if amt < 0.0 {
                return Some(single(b, 52, [[-amt, 0.0, 0.0, 0.0], Z, Z, Z]));
            }
            let dark = single(b, 50, [Z; 4]);
            let sig = v[1] * 0.5;
            let dark = if sig > 0.3 { b.blur(dark, sig, sig) } else { dark };
            let out = b.pass(51, input, dark, [[amt, 0.0, 0.0, 0.0], Z, Z, Z]);
            b.free(dark);
            out
        }
        LensDistortion => single(b, 53, [[v[0] / 100.0 * 0.5, 100.0 / v[1].max(1.0), v[2] * fx.scale, 0.0], Z, Z, Z]),
        NeonEdges => {
            let edges = single(b, 54, [[v[0] / 100.0, v[3], t, 0.0], col, Z, Z]);
            let kept = b.pass(55, input, edges, [[v[2] / 100.0, 0.0, 0.0, 0.0], Z, Z, Z]);
            let glow = if v[1] > 0.3 { b.blur(edges, v[1], v[1]) } else { edges };
            let out = b.pass(56, kept, glow, [Z; 4]);
            b.free(kept);
            b.free(glow);
            out
        }
        Tile => single(b, 57, [[v[0].max(1.0), v[1].max(1.0), (v[2] >= 0.5) as u32 as f32, v[3]], [v[4], 0.0, 0.0, 0.0], Z, Z]),
        PolarCoordinates => single(b, 58, [[v[0] / 100.0, (v[1] < 0.5) as u32 as f32, v[2].to_radians(), 0.0], Z, Z, Z]),
        Strobe => {
            let on = (t * v[0].max(0.01)).fract() < v[1] / 100.0;
            if !on {
                return Some(input);
            }
            single(b, 59, [[v[2].round(), v[3] / 100.0, 0.0, 0.0], col, Z, Z])
        }
        Dither => single(b, 60, [[v[0].round().max(2.0) - 1.0, v[1].max(1.0).round(), (v[2] >= 0.5) as u32 as f32, (v[3] >= 0.5) as u32 as f32], Z, Z, Z]),
        FilmEmulation => {
            let st = crate::effects_pro::STOCKS[(v[0].round() as usize).min(crate::effects_pro::STOCKS.len() - 1)];
            let hal = v[5] / 100.0;
            let mut cur = input;
            if hal > 0.0 {
                let (small, size, _) = b.shrink(input, 640);
                let hl = b.pass_small(size, 62, small, small, [[0.72, 0.0, 0.0, 0.0], [1.0, 0.3, 0.1, 1.0], Z, Z]);
                let sigma = size.0 as f32 * 0.012;
                let hl = b.blur_sized(hl, size, sigma, sigma);
                cur = b.add_glow(input, hl, size, hal * 1.2);
                b.free(small);
                b.free(hl);
            }
            let s = v[4].max(0.5);
            let (gw, gh) = (((fw / s).ceil() as usize + 2).max(2), ((fh / s).ceil() as usize + 2).max(2));
            let frame24 = (fx.time * 24.0).floor() as u32;
            let seed = frame24.wrapping_mul(2_654_435_761) ^ 0x51ed;
            let stock = b.data([
                [st.gamma[0], st.gamma[1], st.gamma[2], st.contrast],
                [st.gain[0], st.gain[1], st.gain[2], st.saturation],
                [st.lift[0], st.lift[1], st.lift[2], st.fade],
                [st.shadow_tint[0], st.shadow_tint[1], st.shadow_tint[2], st.mono as u32 as f32],
                [st.high_tint[0], st.high_tint[1], st.high_tint[2], st.chroma_grain],
            ]);
            let out = b.pass(64, cur, cur, [[v[1] / 100.0, v[2], v[3] / 100.0, v[4]], [bits(seed), gw as f32, gh as f32, 0.0], Z, [0.0, 0.0, 0.0, stock]]);
            b.free(cur);
            out
        }
        Halation => {
            let (small, size, f) = b.shrink(input, 800);
            let hl = b.pass_small(size, 62, small, small, [[v[0] / 100.0, 0.0, 0.0, 0.0], [col[0], col[1], col[2], 1.0], Z, Z]);
            b.free(small);
            let sigma = (v[1] * f * 0.6).max(0.5);
            let hl = b.blur_sized(hl, size, sigma, sigma);
            let out = b.add_glow(input, hl, size, v[2] / 100.0 * 1.5);
            b.free(hl);
            out
        }
        Diffusion => {
            let (small, size, f) = b.shrink(input, 800);
            let sigma = (v[1] * f * 0.6).max(0.5);
            let bl = b.blur_sized(small, size, sigma, sigma);
            let same = (size == (b.w, b.h)) as u32 as f32;
            let out = b.pass(65, input, bl, [[v[0] / 100.0, v[2] / 100.0, v[3] / 100.0 * 0.06, same], [size.0 as f32 / fw, size.1 as f32 / fh, 0.0, 0.0], Z, Z]);
            b.free(bl);
            b.free(small);
            out
        }
        LightRays => {
            let (small, size, _) = b.shrink(input, 480);
            let hl = b.pass_small(size, 62, small, small, [[v[4] / 100.0, 1.0, 0.0, 0.0], [col[0], col[1], col[2], 1.0], Z, Z]);
            b.free(small);
            let rays = b.pass_small(size, 66, hl, hl, [[v[0] / 100.0 * size.0 as f32, v[1] / 100.0 * size.1 as f32, v[2] / 100.0, 0.0], Z, Z, Z]);
            b.free(hl);
            let out = b.add_glow(input, rays, size, v[3] / 100.0 * 1.6);
            b.free(rays);
            out
        }
        StarGlint => {
            let (small, size, f) = b.shrink(input, 640);
            let hl = b.pass_small(size, 62, small, small, [[v[0] / 100.0, 1.0, 0.0, 0.0], [col[0], col[1], col[2], 1.0], Z, Z]);
            b.free(small);
            let star = b.pass_small(size, 67, hl, hl, [[(v[1] * f).max(1.0), v[2].round().clamp(1.0, 6.0), v[3].to_radians(), 0.0], Z, Z, Z]);
            b.free(hl);
            let out = b.add_glow(input, star, size, v[4] / 100.0);
            b.free(star);
            out
        }
        Prism => {
            if v[0] <= 0.01 {
                return Some(input);
            }
            let a = v[1].to_radians();
            let n = v[2].round().clamp(3.0, 12.0) as usize;
            let mut wts: Vec<[f32; 3]> = (0..n).map(|i| crate::effects::hsl_to_rgb(0.8 * i as f32 / (n - 1) as f32, 1.0, 0.5)).collect();
            let mut sum = [0.0f32; 3];
            for w in &wts {
                for c in 0..3 {
                    sum[c] += w[c];
                }
            }
            for w in wts.iter_mut() {
                for c in 0..3 {
                    w[c] /= sum[c].max(1e-4);
                }
            }
            let wd = b.data(wts.iter().map(|w| [w[0], w[1], w[2], 0.0]));
            single(b, 68, [[v[0], a.cos(), a.sin(), n as f32], [v[3] / 100.0, 0.0, 0.0, 0.0], Z, [0.0, 0.0, 0.0, wd]])
        }
        SkinSmooth => {
            let sigma = v[1].max(0.5);
            let bl = b.blur(input, sigma, sigma);
            let tol = 0.02 + (1.0 - v[2] / 100.0) * 0.12;
            let out = b.pass(69, input, bl, [[v[0] / 100.0, tol, (v[3] >= 0.5) as u32 as f32, v[4] / 100.0], Z, Z, Z]);
            b.free(bl);
            out
        }
        LensDefocus => {
            let radius = v[0];
            if radius < 0.4 {
                return Some(input);
            }
            let (sw, sh) = crate::effects_lens::defocus_size(w, h, radius);
            let size = (sw as u32, sh as u32);
            let small = if size == (b.w, b.h) { input } else { b.resized(input, size) };
            let r = (radius * sw as f32 / fw).max(0.5);
            let lin = b.pass_small(size, 72, small, small, [[v[2] / 100.0, 0.0, 0.0, 0.0], Z, Z, Z]);
            b.free(small);
            let taps = crate::effects_lens::defocus_taps(r, v[1].round() as u32);
            let total: f32 = taps.iter().map(|t| t.2).sum();
            let td = b.data(taps.iter().map(|t| [t.0 as f32, t.1 as f32, t.2, 0.0]));
            let fringe = v[4] / 100.0;
            let blurred = b.pass_small(size, 73, lin, lin, [[taps.len() as f32, fringe, 1.0 + fringe * 0.12, total], Z, Z, [0.0, 0.0, 0.0, td]]);
            b.free(lin);
            let same = (size == (b.w, b.h)) as u32 as f32;
            let out = b.pass(74, input, blurred, [[v[3] / 100.0, same, sw as f32 / fw, sh as f32 / fh], Z, Z, Z]);
            b.free(blurred);
            out
        }
        Oversaturate => {
            let chroma = single(b, 70, [Z; 4]);
            let bleed = v[1];
            let chroma = if bleed > 0.3 { b.blur(chroma, bleed, bleed * 0.5) } else { chroma };
            let out = b.pass(71, input, chroma, [[1.0 + v[0] / 100.0, v[2] / 100.0, (v[3] > 0.5) as u32 as f32, 0.0], Z, Z, Z]);
            b.free(chroma);
            out
        }
        ComicBook | Manga | CelShade => {
            if w < 2 || h < 2 {
                return Some(input);
            }
            let (r, eps, width, amount) = match fx.kind {
                ComicBook => (((fh / 270.0).round() as usize).clamp(2, 8), 0.004, v[1], v[2] / 100.0),
                Manga => (((fh / 270.0).round() as usize).clamp(2, 8), 0.003, v[1], v[2] / 100.0),
                _ => {
                    let smooth = v[1] / 100.0;
                    (((fh / 1080.0 * (2.0 + smooth * 10.0)).round() as usize).clamp(1, 14), 0.002 + smooth * 0.01, v[2], 0.8)
                }
            };
            let flat = b.flatten(input, r, eps);
            let ink = b.ink(flat, width, amount);
            let has = ink.is_some() as u32 as f32;
            let ink_t = ink.unwrap_or(flat);
            let out = match fx.kind {
                ComicBook => {
                    let style = v[0].round() as u32;
                    let (sat, cell) = if style == 2 { (v[6] / 100.0 * 1.25, v[5].max(2.0) * 1.6) } else { (v[6] / 100.0, v[5].max(2.0)) };
                    let shift = if style == 1 { (fh / 360.0).max(1.0) } else { 0.0 };
                    b.pass(83, flat, ink_t, [[style as f32, (v[3].round() as u32).max(2) as f32, v[4] / 100.0, cell], [sat, shift, has, 0.0], Z, Z])
                }
                Manga => {
                    let black = v[3] / 100.0;
                    let white = (v[4] / 100.0).max(black + 0.05);
                    b.pass(84, flat, ink_t, [[v[0].round(), black, white, v[5].max(2.0)], [0.0, 0.0, has, 0.0], Z, Z])
                }
                _ => {
                    let soft = (1.0 - v[4] / 100.0).clamp(0.0, 1.0) * 0.5 + 0.02;
                    b.pass(85, flat, ink_t, [[(v[0].round() as u32).max(2) as f32, soft, v[3] / 100.0, 0.0], [0.0, 0.0, has, 0.0], Z, Z])
                }
            };
            if let Some(i) = ink {
                b.free(i);
            }
            b.free(flat);
            out
        }
        SpeedLines => {
            if w < 2 || h < 2 {
                return Some(input);
            }
            let (cx, cy) = (v[0] / 100.0 * fw, v[1] / 100.0 * fh);
            let count = (v[3].round() as usize).max(3);
            let clear = v[2] / 100.0;
            let lines = crate::effects_comic::speed_line_list(clear, count, v[4], v[6], fx.time);
            let ld = b.data(lines.iter().map(|l| [l.0, l.1, l.2, 0.0]));
            let diag = (fw * fw + fh * fh).sqrt() * 0.5;
            single(b, 86, [[cx, cy, clear, count as f32], [diag, v[5] / 100.0, 0.0, 0.0], crate::img::premul([col[0], col[1], col[2], 1.0]), [0.0, 0.0, 0.0, ld]])
        }
        ComicPanel => {
            if w < 2 || h < 2 {
                return Some(input);
            }
            let r = [v[0] / 100.0, v[1] / 100.0, v[2] / 100.0, v[3] / 100.0];
            let (slant, border, zoom, pan) = (v[4] / 100.0, v[5], v[6] / 100.0, [v[7] / 100.0, v[8] / 100.0]);
            let (l, tp, rr, bt) = (r[0].min(r[2]) * fw, r[1].min(r[3]) * fh, r[0].max(r[2]) * fw, r[1].max(r[3]) * fh);
            if rr - l < 2.0 || bt - tp < 2.0 {
                return Some(single(b, 87, [Z, [0.0, 0.0, 1.0, 0.0], Z, Z]));
            }
            let (pw, ph) = (rr - l, bt - tp);
            let lean = slant * ph;
            let quad = [[l + lean * 0.5, tp], [rr + lean * 0.5, tp], [rr - lean * 0.5, bt], [l - lean * 0.5, bt]];
            let bw = pw + lean.abs();
            let k = (fw / bw).min(fh / ph) / zoom.max(0.05);
            let (pcx, pcy) = ((l + rr) * 0.5, (tp + bt) * 0.5);
            let (scx, scy) = (fw * 0.5 + pan[0] * (fw - bw * k).abs() * 0.5, fh * 0.5 + pan[1] * (fh - ph * k).abs() * 0.5);
            let qd = b.data([[quad[0][0], quad[0][1], quad[1][0], quad[1][1]], [quad[2][0], quad[2][1], quad[3][0], quad[3][1]]]);
            single(b, 87, [[scx, scy, pcx, pcy], [k, border, 0.0, 0.0], crate::img::premul(col), [0.0, 0.0, 0.0, qd]])
        }
        WindowRain | WindowShower => {
            if w < 2 || h < 2 {
                return Some(input);
            }
            let shower = fx.kind == WindowShower;
            let back = if v[4] > 0.3 { b.blur(input, v[4] * 0.5, v[4] * 0.5) } else { input };
            let sheet = if shower { v[6] / 100.0 } else { 0.0 };
            let out = b.pass(88, input, back, [[v[0] / 100.0, v[1], v[2] / 100.0, v[3]], [v[5] / 100.0, sheet, shower as u32 as f32, t], col, Z]);
            b.free(back);
            out
        }
        Mist => {
            if w < 2 || h < 2 {
                return Some(input);
            }
            let soft = v[4] / 100.0;
            let dx = t * v[3] * 18.0 * fx.scale.max(1e-3);
            let (gw, gh) = ((w / 4 + 2) as f32, (h / 4 + 2) as f32);
            single(b, 89, [[v[0] / 100.0, v[1] / 100.0, v[2].max(4.0), dx], [0.42 - soft * 0.3, 0.62 + soft * 0.3, gw, gh], col, Z])
        }
        Fog => {
            if w < 2 || h < 2 {
                return Some(input);
            }
            let glow = v[5] / 100.0;
            let bloom = if glow > 0.0 {
                let s = (fw.max(fh) * 0.012).max(1.0);
                Some(b.blur(input, s, s))
            } else {
                None
            };
            let dx = t * v[4] * 18.0 * fx.scale.max(1e-3);
            let (gw, gh) = ((w / 4 + 2) as f32, (h / 4 + 2) as f32);
            let out = b.pass(
                90,
                input,
                bloom.unwrap_or(input),
                [[v[0] / 100.0, v[1] / 100.0, v[2] / 100.0, v[3].max(4.0)], [dx, glow, t, v[4]], col, [gw, gh, bloom.is_some() as u32 as f32, 0.0]],
            );
            if let Some(bl) = bloom {
                b.free(bl);
            }
            out
        }
        _ => return None,
    })
}
