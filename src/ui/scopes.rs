//! Video scopes (Lumetri / Resolve style): luma waveform, RGB parade,
//! vectorscope and histogram of the current program frame.

use super::{App, theme};
use crate::img::Img;
use eframe::egui::{self, Color32, ColorImage, Pos2, Rect, RichText, Stroke, TextureHandle, pos2, vec2};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Waveform,
    Parade,
    Vectorscope,
    Histogram,
}

impl Mode {
    const ALL: [Mode; 4] = [Mode::Waveform, Mode::Parade, Mode::Vectorscope, Mode::Histogram];
    fn label(self) -> &'static str {
        match self {
            Mode::Waveform => "Waveform",
            Mode::Parade => "RGB Parade",
            Mode::Vectorscope => "Vectorscope",
            Mode::Histogram => "Histogram",
        }
    }
}

#[derive(Default)]
pub struct ScopesState {
    pub mode: Mode,
    tex: Option<TextureHandle>,
    src: Option<Arc<Img>>,
    built_mode: Option<Mode>,
    gain: f32,
}

const W: usize = 360;
const H: usize = 256;

fn straight(p: &[f32; 4]) -> [f32; 3] {
    let a = p[3].max(1e-5);
    [(p[0] / a).clamp(0.0, 1.0), (p[1] / a).clamp(0.0, 1.0), (p[2] / a).clamp(0.0, 1.0)]
}

/// Accumulate hits into an RGB density image and tone-map it.
fn render(img: &Img, mode: Mode, gain: f32) -> ColorImage {
    let src = if img.w > 480 { img.resized(480, (img.h * 480 / img.w).max(1)) } else { img.clone() };
    let (w, h) = match mode {
        Mode::Vectorscope => (H, H),
        _ => (W, H),
    };
    let mut acc = vec![[0f32; 3]; w * h];
    let mut hit = |x: usize, y: usize, c: [f32; 3]| {
        if x < w && y < h {
            let a = &mut acc[y * w + x];
            for i in 0..3 {
                a[i] += c[i];
            }
        }
    };
    match mode {
        Mode::Waveform => {
            for (i, p) in src.px.iter().enumerate() {
                let s = straight(p);
                let l = 0.2126 * s[0] + 0.7152 * s[1] + 0.0722 * s[2];
                let x = (i % src.w) * w / src.w;
                let y = ((1.0 - l) * (h - 1) as f32) as usize;
                hit(x, y, [0.55, 1.0, 0.6]);
            }
        }
        Mode::Parade => {
            let third = w / 3;
            for (i, p) in src.px.iter().enumerate() {
                let s = straight(p);
                let x = (i % src.w) * third / src.w;
                for (c, col) in [[1.0, 0.25, 0.25], [0.3, 1.0, 0.3], [0.35, 0.5, 1.0]].iter().enumerate() {
                    let y = ((1.0 - s[c]) * (h - 1) as f32) as usize;
                    hit(x + c * third, y, *col);
                }
            }
        }
        Mode::Vectorscope => {
            for p in &src.px {
                let s = straight(p);
                let cb = -0.1146 * s[0] - 0.3854 * s[1] + 0.5 * s[2];
                let cr = 0.5 * s[0] - 0.4542 * s[1] - 0.0458 * s[2];
                let x = ((0.5 + cb * 0.95) * (w - 1) as f32) as usize;
                let y = ((0.5 - cr * 0.95) * (h - 1) as f32) as usize;
                hit(x, y, [0.4 + s[0] * 0.6, 0.4 + s[1] * 0.6, 0.4 + s[2] * 0.6]);
            }
        }
        Mode::Histogram => {
            let mut bins = [[0u32; 256]; 3];
            for p in &src.px {
                let s = straight(p);
                for c in 0..3 {
                    bins[c][(s[c] * 255.0) as usize] += 1;
                }
            }
            let mx = bins.iter().flat_map(|b| b.iter().skip(1).take(254)).copied().max().unwrap_or(1).max(1) as f32;
            for c in 0..3 {
                for (b, &n) in bins[c].iter().enumerate() {
                    let x = b * (w - 1) / 255;
                    let top = ((1.0 - (n as f32 / mx).min(1.0)) * (h - 1) as f32) as usize;
                    for y in top..h {
                        let mut col = [0.0; 3];
                        col[c] = 0.6;
                        hit(x, y, col);
                        hit(x + 1, y, col);
                    }
                }
            }
            return ColorImage::from_rgba_unmultiplied(
                [w, h],
                &acc.iter().flat_map(|a| [(a[0].min(1.0) * 255.0) as u8, (a[1].min(1.0) * 255.0) as u8, (a[2].min(1.0) * 255.0) as u8, 255]).collect::<Vec<_>>(),
            );
        }
    }
    let n = (src.w * src.h) as f32;
    let k = gain * (w * h) as f32 / n.max(1.0) * 0.9;
    let px: Vec<u8> = acc
        .iter()
        .flat_map(|a| {
            let f = |v: f32| ((1.0 - (-v * k).exp()) * 255.0) as u8;
            [f(a[0]), f(a[1]), f(a[2]), 255]
        })
        .collect();
    ColorImage::from_rgba_unmultiplied([w, h], &px)
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    // the scopes read frames in memory: keep playback on the processor while they are shown
    app.scopes_seen = Some(std::time::Instant::now());
    let st = &mut app.scopes;
    if st.gain <= 0.0 {
        st.gain = 1.0;
    }
    ui.horizontal(|ui| {
        for m in Mode::ALL {
            ui.selectable_value(&mut st.mode, m, m.label());
        }
        ui.add(egui::Slider::new(&mut st.gain, 0.2..=5.0).text("Brightness").show_value(false));
    });
    let Some(frame) = app.last_frame.clone() else {
        ui.label(RichText::new("No frame yet — the scopes follow the program monitor.").color(theme::text_dim()));
        return;
    };
    let gain_key = (st.gain * 100.0) as i32;
    let stale = st.src.as_ref().map(|s| !Arc::ptr_eq(s, &frame)).unwrap_or(true) || st.built_mode != Some(st.mode) || st.tex.as_ref().map(|t| t.name() != format!("scope-{gain_key}")).unwrap_or(true);
    if stale {
        let ci = render(&frame, st.mode, st.gain);
        st.tex = Some(ui.ctx().load_texture(format!("scope-{gain_key}"), ci, egui::TextureOptions::LINEAR));
        st.src = Some(frame);
        st.built_mode = Some(st.mode);
    }
    let Some(tex) = &st.tex else { return };
    let avail = ui.available_rect_before_wrap();
    let aspect = tex.aspect_ratio();
    let r = super::library::fit_rect(avail.shrink(4.0), aspect);
    let p = ui.painter_at(avail);
    p.rect_filled(r, 2.0, Color32::BLACK);
    p.image(tex.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    let grid = Stroke::new(1.0, Color32::from_white_alpha(40));
    let font = egui::FontId::proportional(10.0);
    match st.mode {
        Mode::Waveform | Mode::Parade => {
            for v in [0, 25, 50, 75, 100] {
                let y = r.max.y - r.height() * v as f32 / 100.0;
                p.line_segment([pos2(r.min.x, y), pos2(r.max.x, y)], grid);
                p.text(pos2(r.min.x + 2.0, y - 1.0), egui::Align2::LEFT_BOTTOM, format!("{v}"), font.clone(), Color32::from_white_alpha(120));
            }
            if st.mode == Mode::Parade {
                for i in 1..3 {
                    let x = r.min.x + r.width() * i as f32 / 3.0;
                    p.line_segment([pos2(x, r.min.y), pos2(x, r.max.y)], grid);
                }
            }
        }
        Mode::Vectorscope => {
            let c = r.center();
            let rad = r.width() * 0.475;
            for k in [0.25f32, 0.5, 0.75, 1.0] {
                p.circle_stroke(c, rad * k, grid);
            }
            // colour targets (75 % bars) and the skin-tone line
            let to = |rgb: [f32; 3]| -> Pos2 {
                let cb = -0.1146 * rgb[0] - 0.3854 * rgb[1] + 0.5 * rgb[2];
                let cr = 0.5 * rgb[0] - 0.4542 * rgb[1] - 0.0458 * rgb[2];
                pos2(r.min.x + (0.5 + cb * 0.95) * r.width(), r.min.y + (0.5 - cr * 0.95) * r.height())
            };
            for (n, rgb) in [("R", [0.75, 0.0, 0.0]), ("Mg", [0.75, 0.0, 0.75]), ("B", [0.0, 0.0, 0.75]), ("Cy", [0.0, 0.75, 0.75]), ("G", [0.0, 0.75, 0.0]), ("Yl", [0.75, 0.75, 0.0])] {
                let q = to(rgb);
                p.rect_stroke(Rect::from_center_size(q, vec2(9.0, 9.0)), 0.0, Stroke::new(1.0, Color32::from_white_alpha(140)), egui::StrokeKind::Middle);
                p.text(q + vec2(7.0, -7.0), egui::Align2::LEFT_BOTTOM, n, font.clone(), Color32::from_white_alpha(150));
            }
            let skin = to([0.8, 0.55, 0.4]);
            let dir = (skin - c).normalized();
            p.line_segment([c, c + dir * rad], Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 190, 120, 140)));
        }
        Mode::Histogram => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scopes_render_every_mode() {
        let mut im = Img::new(64, 36);
        for (i, p) in im.px.iter_mut().enumerate() {
            let u = (i % 64) as f32 / 63.0;
            *p = [u, 1.0 - u, 0.5, 1.0];
        }
        for m in Mode::ALL {
            let ci = render(&im, m, 1.0);
            assert!(ci.pixels().iter().any(|c| c.r() > 0 || c.g() > 0 || c.b() > 0), "{}", m.label());
        }
    }
}
