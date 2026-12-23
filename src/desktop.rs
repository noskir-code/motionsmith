//! App icon (rendered from the SVGs in `assets/`), a tiny PNG encoder, and desktop integration so
//! the logo shows in the taskbar / app menu.
//!
//! On Wayland the compositor picks the taskbar icon from the `.desktop` file
//! whose name matches the window's app id ("motionsmith"), so we install
//! `~/.local/share/applications/motionsmith.desktop` and hicolor icons.

use std::io::Write;
use std::path::{Path, PathBuf};

pub const APP_ID: &str = "motionsmith";
/// MIME type of `.msproj` project files.
pub const PROJECT_MIME: &str = "application/x-motionsmith-project";
/// Icon name of project files (freedesktop: MIME type with '/' → '-').
const PROJECT_ICON: &str = "application-x-motionsmith-project";

fn mime_xml() -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<mime-info xmlns=\"http://www.freedesktop.org/standards/shared-mime-info\">\n  <mime-type type=\"{PROJECT_MIME}\">\n    <comment>Motionsmith project</comment>\n    <icon name=\"{PROJECT_ICON}\"/>\n    <generic-icon name=\"{PROJECT_ICON}\"/>\n    <glob pattern=\"*.msproj\"/>\n  </mime-type>\n</mime-info>\n"
    )
}

/// Straight-alpha RGBA app icon (from `assets/motionsmith-timeline-app-icon.svg`).
pub fn logo_rgba(size: u32) -> Vec<u8> {
    crate::assets::app_icon_rgba(size)
}

// ------------------------------------------------------------------ PNG

fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (i, t) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
        *t = c;
    }
    let mut c = 0xFFFF_FFFFu32;
    for b in data {
        c = table[((c ^ *b as u32) & 0xFF) as usize] ^ (c >> 8);
    }
    c ^ 0xFFFF_FFFF
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for x in data {
        a = (a + *x as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

/// Minimal PNG encoder (RGBA8, stored/uncompressed deflate blocks).
pub fn encode_png(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    let mut raw = Vec::with_capacity((w * h * 4 + h) as usize);
    for y in 0..h as usize {
        raw.push(0); // filter: none
        raw.extend_from_slice(&rgba[y * w as usize * 4..(y + 1) * w as usize * 4]);
    }
    let mut z = vec![0x78, 0x01];
    let chunks: Vec<&[u8]> = raw.chunks(65535).collect();
    for (i, c) in chunks.iter().enumerate() {
        z.push(if i + 1 == chunks.len() { 1 } else { 0 });
        let len = c.len() as u16;
        z.extend_from_slice(&len.to_le_bytes());
        z.extend_from_slice(&(!len).to_le_bytes());
        z.extend_from_slice(c);
    }
    z.extend_from_slice(&adler32(&raw).to_be_bytes());
    let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut chunk = |kind: &[u8; 4], data: &[u8]| {
        png.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut c = kind.to_vec();
        c.extend_from_slice(data);
        png.extend_from_slice(&c);
        png.extend_from_slice(&crc32(&c).to_be_bytes());
    };
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &z);
    chunk(b"IEND", &[]);
    png
}

pub fn write_logo_png(path: &Path, size: u32) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(path, encode_png(size, size, &logo_rgba(size)))
}

pub fn icon_data(size: u32) -> eframe::egui::IconData {
    eframe::egui::IconData { rgba: logo_rgba(size), width: size, height: size }
}

// ------------------------------------------------------------------ desktop integration

fn data_home() -> Option<PathBuf> {
    if let Some(x) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(x));
    }
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share"))
}

/// Install (or refresh) the `.desktop` entry and icons for the current
/// executable. Returns the desktop file path. Linux / BSD only.
pub fn install() -> anyhow::Result<PathBuf> {
    if !cfg!(unix) || cfg!(target_os = "macos") {
        anyhow::bail!("desktop integration is only needed on Linux");
    }
    let data = data_home().ok_or_else(|| anyhow::anyhow!("no home directory"))?;
    for size in [16u32, 24, 32, 48, 64, 128, 256, 512] {
        let p = data.join(format!("icons/hicolor/{size}x{size}/apps/{APP_ID}.png"));
        write_logo_png(&p, size)?;
    }
    let svg = data.join(format!("icons/hicolor/scalable/apps/{APP_ID}.svg"));
    std::fs::create_dir_all(svg.parent().unwrap())?;
    std::fs::write(&svg, crate::assets::APP_ICON)?;
    // project files (.msproj): MIME type + icon
    for size in [16u32, 24, 32, 48, 64, 128, 256, 512] {
        let p = data.join(format!("icons/hicolor/{size}x{size}/mimetypes/{PROJECT_ICON}.png"));
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(&p, encode_png(size, size, &crate::assets::file_icon_rgba(size)))?;
    }
    let fsvg = data.join(format!("icons/hicolor/scalable/mimetypes/{PROJECT_ICON}.svg"));
    std::fs::create_dir_all(fsvg.parent().unwrap())?;
    std::fs::write(&fsvg, crate::assets::FILE_ICON)?;
    let mime = data.join("mime/packages/motionsmith.xml");
    let mime_changed = std::fs::read_to_string(&mime).ok().as_deref() != Some(mime_xml().as_str());
    if mime_changed {
        std::fs::create_dir_all(mime.parent().unwrap())?;
        std::fs::write(&mime, mime_xml())?;
        let _ = std::process::Command::new("update-mime-database").arg(data.join("mime")).output();
    }
    let exe = std::env::current_exe()?;
    let about = crate::about::about();
    let desktop = format!(
        "[Desktop Entry]\nType=Application\nName={name}\nGenericName=Video Editor\nComment={comment}\nExec=\"{exe}\" %F\nIcon={APP_ID}\nMimeType={PROJECT_MIME};\nTerminal=false\nCategories=AudioVideo;Video;AudioVideoEditing;\nKeywords=video;editor;nle;montage;\nStartupWMClass={APP_ID}\nStartupNotify=true\n",
        name = about.name,
        comment = about.description.replace('\n', " "),
        exe = exe.display(),
    );
    let path = data.join(format!("applications/{APP_ID}.desktop"));
    if mime_changed || std::fs::read_to_string(&path).ok().as_deref() != Some(desktop.as_str()) {
        std::fs::create_dir_all(path.parent().unwrap())?;
        let mut f = std::fs::File::create(&path)?;
        f.write_all(desktop.as_bytes())?;
        // refresh caches when the tools exist; failures are harmless
        let _ = std::process::Command::new("update-desktop-database").arg(data.join("applications")).output();
        let _ = std::process::Command::new("gtk-update-icon-cache").args(["-q", "-t", "-f"]).arg(data.join("icons/hicolor")).output();
    }
    Ok(path)
}

/// Called at startup: keep the integration in sync (cheap when nothing changed).
pub fn ensure_installed() {
    #[cfg(windows)]
    if let Err(e) = windows::register() {
        eprintln!("file association: {e}");
    }
    if !cfg!(unix) || cfg!(target_os = "macos") {
        return;
    }
    let Some(data) = data_home() else { return };
    let icon = data.join(format!("icons/hicolor/256x256/apps/{APP_ID}.png"));
    let desktop = data.join(format!("applications/{APP_ID}.desktop"));
    let exe = std::env::current_exe().ok().map(|e| e.display().to_string()).unwrap_or_default();
    let stamp = data.join(format!("icons/hicolor/scalable/apps/{APP_ID}.svg"));
    let fstamp = data.join(format!("icons/hicolor/scalable/mimetypes/{PROJECT_ICON}.svg"));
    let same_icon = std::fs::read(&stamp).map(|d| d == crate::assets::APP_ICON).unwrap_or(false)
        && std::fs::read(&fstamp).map(|d| d == crate::assets::FILE_ICON).unwrap_or(false)
        && std::fs::read_to_string(data.join("mime/packages/motionsmith.xml")).map(|m| m == mime_xml()).unwrap_or(false);
    let up_to_date = icon.exists() && same_icon && std::fs::read_to_string(&desktop).map(|s| s.contains(&exe)).unwrap_or(false);
    if !up_to_date {
        if let Err(e) = install() {
            eprintln!("desktop integration: {e}");
        }
    }
}

/// Windows: associate `.msproj` with Motionsmith (per user, no admin rights)
/// and give project files the Motionsmith file icon.
#[cfg(windows)]
mod windows {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const PROG_ID: &str = "Motionsmith.Project";

    fn reg(args: &[&str]) -> std::io::Result<()> {
        let out = Command::new("reg").args(args).creation_flags(CREATE_NO_WINDOW).output()?;
        if out.status.success() { Ok(()) } else { Err(std::io::Error::other(String::from_utf8_lossy(&out.stderr).to_string())) }
    }

    pub fn register() -> anyhow::Result<()> {
        let dir = crate::config::config_dir();
        std::fs::create_dir_all(&dir)?;
        let ico = dir.join("motionsmith-project.ico");
        let exe = std::env::current_exe()?;
        // only touch the registry when something changed
        let stamp = dir.join("file-association.txt");
        let want = format!("{}\n{}", exe.display(), crate::assets::FILE_ICON_ICO.len());
        if ico.exists() && std::fs::read_to_string(&stamp).map(|s| s == want).unwrap_or(false) {
            return Ok(());
        }
        std::fs::write(&ico, crate::assets::FILE_ICON_ICO)?;
        let classes = r"HKCU\Software\Classes";
        let open = format!("\"{}\" \"%1\"", exe.display());
        let icon = format!("{},0", ico.display());
        reg(&["add", &format!(r"{classes}\.msproj"), "/ve", "/d", PROG_ID, "/f"])?;
        reg(&["add", &format!(r"{classes}\.msproj"), "/v", "Content Type", "/d", super::PROJECT_MIME, "/f"])?;
        reg(&["add", &format!(r"{classes}\{PROG_ID}"), "/ve", "/d", "Motionsmith project", "/f"])?;
        reg(&["add", &format!(r"{classes}\{PROG_ID}\DefaultIcon"), "/ve", "/d", &icon, "/f"])?;
        reg(&["add", &format!(r"{classes}\{PROG_ID}\shell\open\command"), "/ve", "/d", &open, "/f"])?;
        std::fs::write(&stamp, want)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_has_valid_structure() {
        let png = encode_png(2, 2, &[255; 16]);
        assert_eq!(&png[1..4], b"PNG");
        assert_eq!(crc32(b"IEND"), 0xAE42_6082);
        let file = crate::assets::file_icon_rgba(48);
        assert!(file.chunks(4).any(|p| p[3] == 255) && file.chunks(4).any(|p| p[3] == 0));
        assert!(mime_xml().contains("*.msproj") && mime_xml().contains(PROJECT_ICON));
        let logo = logo_rgba(64);
        assert!(logo.chunks(4).any(|p| p[3] == 255) && logo.chunks(4).any(|p| p[3] == 0));
    }
}
