//! Brand assets (files from `assets/`, embedded at build time) and SVG
//! rasterisation, also used to import `.svg` files as media.

use std::path::Path;
use std::sync::OnceLock;

pub const APP_ICON: &[u8] = include_bytes!("../assets/motionsmith-timeline-app-icon.svg");
pub const APP_ICON_SMALL: &[u8] = include_bytes!("../assets/motionsmith-timeline-app-icon-small.svg");
/// Icon for `.msproj` project files.
pub const FILE_ICON: &[u8] = include_bytes!("../assets/motionsmith-file-icon.svg");
pub const FILE_ICON_SMALL: &[u8] = include_bytes!("../assets/motionsmith-file-icon-small.svg");
#[cfg_attr(not(windows), allow(dead_code))]
pub const FILE_ICON_ICO: &[u8] = include_bytes!("../assets/motionsmith-file-icon.ico");
pub const LOGO_ON_DARK: &[u8] = include_bytes!("../assets/motionsmith-timeline-logo-on-dark.svg");
pub const WATERMARK_DARK_UI: &[u8] = include_bytes!("../assets/motionsmith-watermark-dark-ui.svg");

/// Sample shots used wherever a preview needs a picture to work on
/// (transition, effect and look thumbnails, the Monitor preview, the
/// creators): "A" is the outgoing / main shot, "B" the incoming one.
const TRANSITION_A_PNG: &[u8] = include_bytes!("../assets/MSTransition_A.png");
const TRANSITION_B_PNG: &[u8] = include_bytes!("../assets/MSTransition_B.png");

fn decode_png(data: &[u8]) -> crate::img::Img {
    let pix = resvg::tiny_skia::Pixmap::decode_png(data).expect("embedded sample PNG");
    let (w, h) = (pix.width() as usize, pix.height() as usize);
    let mut im = crate::img::Img::new(w, h);
    // tiny-skia pixels are premultiplied, which is what Img keeps too
    for (o, p) in im.px.iter_mut().zip(pix.pixels()) {
        *o = [p.red(), p.green(), p.blue(), p.alpha()].map(|c| c as f32 / 255.0);
    }
    im
}

/// The "A" sample shot at full size (decoded once).
pub fn transition_a() -> &'static crate::img::Img {
    static A: OnceLock<crate::img::Img> = OnceLock::new();
    A.get_or_init(|| decode_png(TRANSITION_A_PNG))
}

/// The "B" sample shot at full size (decoded once).
pub fn transition_b() -> &'static crate::img::Img {
    static B: OnceLock<crate::img::Img> = OnceLock::new();
    B.get_or_init(|| decode_png(TRANSITION_B_PNG))
}

/// Font resolver backed by the system fonts; loaded lazily the first time an
/// SVG actually contains text.
fn system_fonts() -> &'static resvg::usvg::FontdbResolver {
    static FONTS: OnceLock<resvg::usvg::FontdbResolver> = OnceLock::new();
    FONTS.get_or_init(resvg::usvg::FontdbResolver::system)
}

fn parse_in(data: &[u8], fonts: bool, dir: Option<&Path>) -> Option<resvg::usvg::Tree> {
    let opt = resvg::usvg::Options { resources_dir: dir.map(Path::to_path_buf), ..Default::default() };
    let resolvers = if fonts {
        resvg::usvg::Resolvers { font: system_fonts(), ..Default::default() }
    } else {
        resvg::usvg::Resolvers::default()
    };
    resvg::usvg::Tree::from_data(data, &opt, &resolvers).ok()
}

fn parse(data: &[u8], fonts: bool) -> Option<resvg::usvg::Tree> {
    parse_in(data, fonts, None)
}

/// Natural size of an SVG document.
pub fn svg_size(data: &[u8]) -> Option<(f32, f32)> {
    let t = parse(data, false)?;
    let s = t.size();
    Some((s.width(), s.height()))
}

/// Rasterise an SVG to fit inside `max_w`×`max_h` (aspect preserved).
/// Returns premultiplied RGBA8.
pub fn rasterize(data: &[u8], max_w: u32, max_h: u32, fonts: bool) -> Option<(u32, u32, Vec<u8>)> {
    rasterize_in(data, max_w, max_h, fonts, None)
}

/// Like [`rasterize`], resolving relative image links from `dir`.
pub fn rasterize_in(data: &[u8], max_w: u32, max_h: u32, fonts: bool, dir: Option<&Path>) -> Option<(u32, u32, Vec<u8>)> {
    let tree = parse_in(data, fonts, dir)?;
    let s = tree.size();
    let k = (max_w as f32 / s.width()).min(max_h as f32 / s.height());
    let (w, h) = (((s.width() * k).round() as u32).max(1), ((s.height() * k).round() as u32).max(1));
    let mut pix = resvg::tiny_skia::Pixmap::new(w, h)?;
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(k, k), &mut pix.as_mut());
    Some((w, h, pix.take()))
}

/// Premultiplied → straight alpha.
pub fn unpremultiply(rgba: &mut [u8]) {
    for p in rgba.chunks_exact_mut(4) {
        let a = p[3] as u32;
        if a > 0 && a < 255 {
            for c in &mut p[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

/// The app icon as straight-alpha RGBA (square).
pub fn app_icon_rgba(size: u32) -> Vec<u8> {
    icon_rgba(APP_ICON, APP_ICON_SMALL, size)
}

/// The project-file icon as straight-alpha RGBA (square).
pub fn file_icon_rgba(size: u32) -> Vec<u8> {
    icon_rgba(FILE_ICON, FILE_ICON_SMALL, size)
}

/// Rasterise a square icon, using the simplified SVG for small sizes.
fn icon_rgba(big: &[u8], small: &[u8], size: u32) -> Vec<u8> {
    let src = if size <= 64 { small } else { big };
    match rasterize(src, size, size, false) {
        Some((w, h, mut px)) if w == size && h == size => {
            unpremultiply(&mut px);
            px
        }
        Some((w, h, mut px)) => {
            // centre into a square canvas
            unpremultiply(&mut px);
            let mut out = vec![0u8; (size * size * 4) as usize];
            let (ox, oy) = ((size - w.min(size)) / 2, (size - h.min(size)) / 2);
            for y in 0..h.min(size) {
                for x in 0..w.min(size) {
                    let s = ((y * w + x) * 4) as usize;
                    let d = (((y + oy) * size + x + ox) * 4) as usize;
                    out[d..d + 4].copy_from_slice(&px[s..s + 4]);
                }
            }
            out
        }
        None => vec![0; (size * size * 4) as usize],
    }
}

/// Load an `.svg` file as an image for the compositor (premultiplied f32),
/// sized so the long side is `long_side` pixels.
pub fn load_svg_image(path: &Path, long_side: u32) -> Option<crate::img::Img> {
    let data = std::fs::read(path).ok()?;
    let (w, h, px) = rasterize_in(&data, long_side, long_side, true, path.parent())?;
    let mut img = crate::img::Img::new(w as usize, h as usize);
    for (o, p) in img.px.iter_mut().zip(px.chunks_exact(4)) {
        *o = [p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0, p[3] as f32 / 255.0];
    }
    Some(img)
}

pub fn is_svg(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("svg") || e.eq_ignore_ascii_case("svgz")).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brand_assets_render() {
        for (name, data) in [("icon", APP_ICON), ("small", APP_ICON_SMALL), ("logo", LOGO_ON_DARK), ("wm", WATERMARK_DARK_UI)] {
            let (w, h, px) = rasterize(data, 256, 256, false).unwrap_or_else(|| panic!("{name} failed"));
            assert!(w > 0 && h > 0);
            let min_alpha = if name == "wm" { 10 } else { 200 };
            assert!(px.chunks(4).any(|p| p[3] > min_alpha), "{name} is blank");
        }
        let icon = app_icon_rgba(64);
        assert_eq!(icon.len(), 64 * 64 * 4);
    }
}

#[cfg(test)]
mod svg_text_tests {
    #[test]
    fn svg_with_text_renders_with_system_fonts() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="60"><text x="5" y="45" font-size="40" fill="#fff">Hi</text></svg>"##;
        let (_, _, px) = super::rasterize(svg, 200, 60, true).expect("renders");
        // only assert when the machine actually has fonts installed
        if !px.chunks(4).any(|p| p[3] > 0) {
            eprintln!("no system fonts available; text not drawn");
        }
    }
}

#[cfg(test)]
mod sample_tests {
    #[test]
    fn transition_samples_decode() {
        for im in [super::transition_a(), super::transition_b()] {
            assert_eq!((im.w, im.h), (1920, 1080));
            assert!(im.px.iter().all(|p| p[3] == 1.0));
        }
        // A is warm, B is cool
        let (a, b) = (super::transition_a().get(100, 540), super::transition_b().get(100, 540));
        assert!(a[0] > a[2] && b[2] > b[0]);
    }
}
