//! Resolve-style colour grading: primaries wheels and 3D LUTs (.cube).

use crate::img::{Img, luma};
use parking_lot::Mutex;
use rayon::prelude::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

/// Lift / gamma / gain / offset, contrast around a pivot, saturation.
/// `v` holds the 18 ColorWheels parameters in declaration order.
pub fn apply_wheels(v: &[f32], img: &mut Img) {
    if v.len() < 18 {
        return;
    }
    let lift = [v[0] + v[3], v[1] + v[3], v[2] + v[3]];
    let gamma = [v[4] + v[7], v[5] + v[7], v[6] + v[7]];
    let gain = [1.0 + v[8] + v[11], 1.0 + v[9] + v[11], 1.0 + v[10] + v[11]];
    let offset = [v[12], v[13], v[14]];
    let (contrast, pivot, sat) = (v[15], v[16], v[17]);
    let exps = gamma.map(|g| 2f32.powf(-g * 2.0));
    img.map_straight(|c, _, _| {
        for i in 0..3 {
            let mut x = c[i] + offset[i];
            x = x * (1.0 - lift[i]) + lift[i];
            x *= gain[i];
            x = x.max(0.0).powf(exps[i]);
            x = (x - pivot) * contrast + pivot;
            c[i] = x;
        }
        if (sat - 1.0).abs() > 1e-4 {
            let l = luma(c);
            for x in c.iter_mut() {
                *x = l + (*x - l) * sat;
            }
        }
    });
}

pub struct Lut3d {
    pub size: usize,
    /// r fastest, then g, then b.
    pub data: Vec<[f32; 3]>,
    pub min: [f32; 3],
    pub max: [f32; 3],
}

pub fn parse_cube(src: &str) -> Result<Lut3d, String> {
    let mut size = 0usize;
    let mut data = Vec::new();
    let mut min = [0.0; 3];
    let mut max = [1.0; 3];
    for line in src.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let mut it = l.split_whitespace();
        let head = it.next().unwrap_or("");
        let nums = |it: std::str::SplitWhitespace| -> Vec<f32> { it.filter_map(|x| x.parse().ok()).collect() };
        match head {
            "TITLE" => {}
            "LUT_1D_SIZE" => return Err("1D LUTs are not supported (use a 3D .cube)".into()),
            "LUT_3D_SIZE" => size = it.next().and_then(|x| x.parse().ok()).ok_or("bad LUT_3D_SIZE")?,
            "DOMAIN_MIN" => {
                let n = nums(it);
                if n.len() == 3 {
                    min = [n[0], n[1], n[2]];
                }
            }
            "DOMAIN_MAX" => {
                let n = nums(it);
                if n.len() == 3 {
                    max = [n[0], n[1], n[2]];
                }
            }
            _ => {
                let first: f32 = head.parse().map_err(|_| format!("unexpected line: {l}"))?;
                let n = nums(it);
                if n.len() != 2 {
                    return Err(format!("bad data line: {l}"));
                }
                data.push([first, n[0], n[1]]);
            }
        }
    }
    if size < 2 || data.len() != size * size * size {
        return Err(format!("expected {}³ entries, found {}", size, data.len()));
    }
    Ok(Lut3d { size, data, min, max })
}

impl Lut3d {
    #[inline]
    fn at(&self, r: usize, g: usize, b: usize) -> [f32; 3] {
        self.data[(b * self.size + g) * self.size + r]
    }

    pub fn lookup(&self, c: [f32; 3]) -> [f32; 3] {
        let n = (self.size - 1) as f32;
        let idx = |i: usize| ((c[i] - self.min[i]) / (self.max[i] - self.min[i]).max(1e-6)).clamp(0.0, 1.0) * n;
        let (fr, fg, fb) = (idx(0), idx(1), idx(2));
        let (r0, g0, b0) = (fr.floor() as usize, fg.floor() as usize, fb.floor() as usize);
        let (r1, g1, b1) = ((r0 + 1).min(self.size - 1), (g0 + 1).min(self.size - 1), (b0 + 1).min(self.size - 1));
        let (tr, tg, tb) = (fr - r0 as f32, fg - g0 as f32, fb - b0 as f32);
        let mut o = [0.0; 3];
        for k in 0..3 {
            let c00 = self.at(r0, g0, b0)[k] * (1.0 - tr) + self.at(r1, g0, b0)[k] * tr;
            let c10 = self.at(r0, g1, b0)[k] * (1.0 - tr) + self.at(r1, g1, b0)[k] * tr;
            let c01 = self.at(r0, g0, b1)[k] * (1.0 - tr) + self.at(r1, g0, b1)[k] * tr;
            let c11 = self.at(r0, g1, b1)[k] * (1.0 - tr) + self.at(r1, g1, b1)[k] * tr;
            let c0 = c00 * (1.0 - tg) + c10 * tg;
            let c1 = c01 * (1.0 - tg) + c11 * tg;
            o[k] = c0 * (1.0 - tb) + c1 * tb;
        }
        o
    }
}

type LutCache = Mutex<HashMap<PathBuf, Result<Arc<Lut3d>, String>>>;

fn lut_cache() -> &'static LutCache {
    static CACHE: OnceLock<LutCache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Drop a cached LUT (after the file was rewritten).
pub fn forget_lut(path: &Path) {
    lut_cache().lock().remove(path);
}

pub fn load_lut(path: &Path) -> Result<Arc<Lut3d>, String> {
    let cache = lut_cache();
    let mut c = cache.lock();
    if let Some(r) = c.get(path) {
        return r.clone();
    }
    let r = std::fs::read_to_string(path).map_err(|e| e.to_string()).and_then(|s| parse_cube(&s)).map(Arc::new);
    c.insert(path.to_path_buf(), r.clone());
    r
}

pub fn apply_lut(path: Option<&Path>, amount: f32, img: &mut Img) {
    let Some(path) = path else { return };
    let Ok(lut) = load_lut(path) else { return };
    let amount = amount.clamp(0.0, 1.0);
    img.px.par_iter_mut().for_each(|p| {
        let a = p[3];
        if a <= 1e-6 {
            return;
        }
        let c = [p[0] / a, p[1] / a, p[2] / a];
        let o = lut.lookup(c);
        for i in 0..3 {
            p[i] = (c[i] + (o[i] - c[i]) * amount).clamp(0.0, 1.0) * a;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_and_invert_cube() {
        let mut s = String::from("LUT_3D_SIZE 2\n");
        for b in 0..2 {
            for g in 0..2 {
                for r in 0..2 {
                    s.push_str(&format!("{} {} {}\n", 1 - r, 1 - g, 1 - b));
                }
            }
        }
        let lut = parse_cube(&s).unwrap();
        let o = lut.lookup([0.25, 0.5, 1.0]);
        assert!((o[0] - 0.75).abs() < 1e-5 && (o[1] - 0.5).abs() < 1e-5 && o[2].abs() < 1e-5);
    }

    #[test]
    fn neutral_wheels_do_nothing() {
        let mut img = Img::filled(4, 4, [0.3, 0.6, 0.2, 1.0]);
        let mut v = vec![0.0; 18];
        v[15] = 1.0;
        v[16] = 0.435;
        v[17] = 1.0;
        apply_wheels(&v, &mut img);
        let p = img.px[0];
        assert!((p[0] - 0.3).abs() < 1e-4 && (p[1] - 0.6).abs() < 1e-4);
    }
}

// ------------------------------------------------------------------ LUT Creator grade

use serde::{Deserialize, Serialize};

/// A complete colour grade that can be baked into a 3D LUT.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LutGrade {
    pub exposure: f32,
    pub contrast: f32,
    pub pivot: f32,
    pub saturation: f32,
    pub vibrance: f32,
    pub temperature: f32,
    pub tint: f32,
    pub hue: f32,
    /// RGB offsets for lift / gamma / gain (Resolve-style wheels) + masters.
    pub lift: [f32; 3],
    pub gamma: [f32; 3],
    pub gain: [f32; 3],
    pub lift_m: f32,
    pub gamma_m: f32,
    pub gain_m: f32,
    /// Curves: master, red, green, blue. Points in 0..1, sorted by x.
    pub curves: [Vec<[f32; 2]>; 4],
    pub shadow_tint: [f32; 3],
    pub highlight_tint: [f32; 3],
    pub split_balance: f32,
    pub fade: f32,
}

impl Default for LutGrade {
    fn default() -> Self {
        let line = vec![[0.0, 0.0], [1.0, 1.0]];
        Self {
            exposure: 0.0,
            contrast: 1.0,
            pivot: 0.435,
            saturation: 1.0,
            vibrance: 0.0,
            temperature: 0.0,
            tint: 0.0,
            hue: 0.0,
            lift: [0.0; 3],
            gamma: [0.0; 3],
            gain: [0.0; 3],
            lift_m: 0.0,
            gamma_m: 0.0,
            gain_m: 0.0,
            curves: [line.clone(), line.clone(), line.clone(), line],
            shadow_tint: [0.0; 3],
            highlight_tint: [0.0; 3],
            split_balance: 0.0,
            fade: 0.0,
        }
    }
}

/// Monotone cubic (Fritsch–Carlson) curve through sorted points.
pub fn eval_curve(pts: &[[f32; 2]], x: f32) -> f32 {
    let n = pts.len();
    if n == 0 {
        return x;
    }
    if n == 1 || x <= pts[0][0] {
        return pts[0][1] + (x - pts[0][0]).min(0.0) * 0.0;
    }
    if x >= pts[n - 1][0] {
        return pts[n - 1][1];
    }
    let d: Vec<f32> = (0..n - 1).map(|i| (pts[i + 1][1] - pts[i][1]) / (pts[i + 1][0] - pts[i][0]).max(1e-6)).collect();
    let mut m = vec![0f32; n];
    m[0] = d[0];
    m[n - 1] = d[n - 2];
    for i in 1..n - 1 {
        m[i] = if d[i - 1] * d[i] <= 0.0 { 0.0 } else { (d[i - 1] + d[i]) / 2.0 };
    }
    for i in 0..n - 1 {
        if d[i].abs() < 1e-9 {
            m[i] = 0.0;
            m[i + 1] = 0.0;
        } else {
            let a = m[i] / d[i];
            let b = m[i + 1] / d[i];
            let s = a * a + b * b;
            if s > 9.0 {
                let t = 3.0 / s.sqrt();
                m[i] = t * a * d[i];
                m[i + 1] = t * b * d[i];
            }
        }
    }
    let i = pts.partition_point(|p| p[0] <= x).saturating_sub(1).min(n - 2);
    let (x0, y0, x1, y1) = (pts[i][0], pts[i][1], pts[i + 1][0], pts[i + 1][1]);
    let h = (x1 - x0).max(1e-6);
    let t = (x - x0) / h;
    let (t2, t3) = (t * t, t * t * t);
    (2.0 * t3 - 3.0 * t2 + 1.0) * y0 + (t3 - 2.0 * t2 + t) * h * m[i] + (-2.0 * t3 + 3.0 * t2) * y1 + (t3 - t2) * h * m[i + 1]
}

impl LutGrade {
    /// Grade one straight RGB colour.
    pub fn apply(&self, c: [f32; 3]) -> [f32; 3] {
        let mut v = c;
        // exposure & white balance
        let g = 2f32.powf(self.exposure);
        let t = self.temperature / 100.0 * 0.2;
        let ti = self.tint / 100.0 * 0.15;
        v[0] = v[0] * g * (1.0 + t + ti * 0.5);
        v[1] = v[1] * g * (1.0 - ti);
        v[2] = v[2] * g * (1.0 - t + ti * 0.5);
        // wheels
        for i in 0..3 {
            let lift = self.lift[i] + self.lift_m;
            let gain = 1.0 + self.gain[i] + self.gain_m;
            let gamma = self.gamma[i] + self.gamma_m;
            let mut x = v[i] * (1.0 - lift) + lift;
            x *= gain;
            x = x.max(0.0).powf(2f32.powf(-gamma * 2.0));
            v[i] = (x - self.pivot) * self.contrast + self.pivot;
        }
        // hue / saturation / vibrance
        if self.hue.abs() > 1e-4 {
            let (h, s, l) = crate::effects::rgb_to_hsl([v[0].clamp(0.0, 1.0), v[1].clamp(0.0, 1.0), v[2].clamp(0.0, 1.0)]);
            v = crate::effects::hsl_to_rgb((h + self.hue / 360.0).rem_euclid(1.0), s, l);
        }
        let l = luma(&v);
        let mx = v[0].max(v[1]).max(v[2]);
        let mn = v[0].min(v[1]).min(v[2]);
        let vib = 1.0 + self.vibrance / 100.0 * (1.0 - (mx - mn)).clamp(0.0, 1.0);
        let sat = self.saturation * vib;
        for x in v.iter_mut() {
            *x = l + (*x - l) * sat;
        }
        // split toning
        let l = luma(&v).clamp(0.0, 1.0);
        let bal = (self.split_balance / 100.0).clamp(-1.0, 1.0);
        let sh = ((0.5 + bal * 0.4) - l).max(0.0) * 2.0;
        let hl = (l - (0.5 + bal * 0.4)).max(0.0) * 2.0;
        for i in 0..3 {
            v[i] += self.shadow_tint[i] * sh * 0.3 + self.highlight_tint[i] * hl * 0.3;
        }
        // curves
        for i in 0..3 {
            let x = eval_curve(&self.curves[0], v[i].clamp(0.0, 1.0));
            v[i] = eval_curve(&self.curves[i + 1], x.clamp(0.0, 1.0));
        }
        // fade (lifted blacks)
        let f = self.fade / 100.0;
        for x in v.iter_mut() {
            *x = (*x * (1.0 - f * 0.3) + f * 0.12).clamp(0.0, 1.0);
        }
        v
    }

    /// Bake into an Adobe/Resolve `.cube` 3D LUT.
    pub fn to_cube(&self, size: usize, title: &str) -> String {
        let size = size.clamp(2, 129);
        let mut s = String::with_capacity(size * size * size * 28 + 128);
        s.push_str(&format!("TITLE \"{}\"\n# Created with MotionSmith LUT Creator\nLUT_3D_SIZE {size}\nDOMAIN_MIN 0.0 0.0 0.0\nDOMAIN_MAX 1.0 1.0 1.0\n", title.replace('"', "'")));
        let n = (size - 1) as f32;
        for b in 0..size {
            for g in 0..size {
                for r in 0..size {
                    let o = self.apply([r as f32 / n, g as f32 / n, b as f32 / n]);
                    s.push_str(&format!("{:.6} {:.6} {:.6}\n", o[0], o[1], o[2]));
                }
            }
        }
        s
    }
}

/// Starting looks for the LUT Creator.
pub fn looks() -> Vec<(&'static str, LutGrade)> {
    let d = LutGrade::default();
    let s_curve = vec![[0.0, 0.0], [0.25, 0.19], [0.75, 0.82], [1.0, 1.0]];
    vec![
        ("Neutral", d.clone()),
        (
            "Teal & Orange",
            LutGrade { shadow_tint: [-0.4, 0.15, 0.5], highlight_tint: [0.5, 0.15, -0.35], saturation: 1.15, contrast: 1.1, curves: [s_curve.clone(), vec![[0.0, 0.0], [1.0, 1.0]], vec![[0.0, 0.0], [1.0, 1.0]], vec![[0.0, 0.0], [1.0, 1.0]]], ..d.clone() },
        ),
        ("Bleach Bypass", LutGrade { saturation: 0.45, contrast: 1.35, fade: 10.0, ..d.clone() }),
        ("Warm Sunset", LutGrade { temperature: 45.0, tint: 8.0, gain: [0.08, 0.02, -0.06], saturation: 1.15, ..d.clone() }),
        ("Cold Blue Night", LutGrade { temperature: -55.0, exposure: -0.3, lift: [0.0, 0.01, 0.05], saturation: 0.8, ..d.clone() }),
        ("Vintage Film", LutGrade { fade: 35.0, saturation: 0.75, shadow_tint: [0.15, 0.05, -0.1], highlight_tint: [0.2, 0.15, 0.0], temperature: 12.0, ..d.clone() }),
        ("Cross Process", LutGrade { curves: [vec![[0.0, 0.0], [1.0, 1.0]], vec![[0.0, 0.05], [0.5, 0.6], [1.0, 1.0]], vec![[0.0, 0.0], [0.5, 0.55], [1.0, 0.95]], vec![[0.0, 0.2], [1.0, 0.8]]], saturation: 1.2, ..d.clone() }),
        ("High-Contrast B&W", LutGrade { saturation: 0.0, contrast: 1.4, curves: [s_curve, vec![[0.0, 0.0], [1.0, 1.0]], vec![[0.0, 0.0], [1.0, 1.0]], vec![[0.0, 0.0], [1.0, 1.0]]], ..d.clone() }),
        ("Matrix Green", LutGrade { gain: [-0.12, 0.08, -0.1], lift: [0.0, 0.03, 0.0], saturation: 0.8, contrast: 1.15, ..d.clone() }),
        ("Pastel Dream", LutGrade { fade: 25.0, saturation: 0.85, exposure: 0.25, contrast: 0.85, highlight_tint: [0.15, 0.05, 0.2], ..d }),
    ]
}

#[cfg(test)]
mod grade_tests {
    use super::*;

    #[test]
    fn identity_grade_bakes_identity_lut() {
        let g = LutGrade::default();
        let cube = g.to_cube(5, "id");
        let lut = parse_cube(&cube).unwrap();
        let o = lut.lookup([0.2, 0.5, 0.8]);
        assert!((o[0] - 0.2).abs() < 0.01 && (o[1] - 0.5).abs() < 0.01 && (o[2] - 0.8).abs() < 0.01, "{o:?}");
    }

    #[test]
    fn curve_is_monotone() {
        let pts = vec![[0.0, 0.0], [0.3, 0.1], [0.6, 0.9], [1.0, 1.0]];
        let mut prev = -1.0;
        for i in 0..=100 {
            let v = eval_curve(&pts, i as f32 / 100.0);
            assert!(v >= prev - 1e-5);
            prev = v;
        }
    }
}
