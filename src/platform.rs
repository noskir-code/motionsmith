//! Small differences between Windows, macOS and Linux in one place:
//! finding the ffmpeg program, starting helper processes without console
//! windows, opening files / web pages, and where fonts live.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// A command for `program` that never pops up a console window on Windows.
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn exe_name(name: &str) -> String {
    if cfg!(windows) { format!("{name}.exe") } else { name.to_string() }
}

/// The ffmpeg program used for export: `MOTIONSMITH_FFMPEG`, then one shipped
/// next to Motionsmith (or in the macOS app bundle), then the usual install
/// places (apps started from the macOS Finder don't get the shell's PATH),
/// then whatever `ffmpeg` is on the PATH.
pub fn ffmpeg_path() -> PathBuf {
    static P: OnceLock<PathBuf> = OnceLock::new();
    P.get_or_init(|| {
        if let Some(p) = std::env::var_os("MOTIONSMITH_FFMPEG").map(PathBuf::from).filter(|p| p.is_file()) {
            return p;
        }
        let name = exe_name("ffmpeg");
        let mut cands: Vec<PathBuf> = Vec::new();
        if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
            cands.push(dir.join(&name));
            cands.push(dir.join("ffmpeg").join("bin").join(&name));
            // Motionsmith.app/Contents/MacOS → Contents/Resources
            cands.push(dir.join("..").join("Resources").join(&name));
        }
        if cfg!(target_os = "macos") {
            for d in ["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin"] {
                cands.push(Path::new(d).join(&name));
            }
        }
        cands.into_iter().find(|p| p.is_file()).unwrap_or_else(|| PathBuf::from(name))
    })
    .clone()
}

/// `ffmpeg` command (see [`ffmpeg_path`]).
pub fn ffmpeg() -> Command {
    command(ffmpeg_path())
}

/// Open a file or folder with the system's default application.
pub fn open_path(p: &Path) {
    let r = if cfg!(target_os = "macos") {
        Command::new("open").arg(p).spawn()
    } else if cfg!(windows) {
        Command::new("explorer").arg(p).spawn()
    } else {
        Command::new("xdg-open").arg(p).spawn()
    };
    if let Err(e) = r {
        eprintln!("can't open {}: {e}", p.display());
    }
}

/// Open a web page in the default browser.
pub fn open_url(url: &str) {
    let r = if cfg!(target_os = "macos") {
        Command::new("open").arg(url).spawn()
    } else if cfg!(windows) {
        // `cmd /C start` would break on `&` in the query string
        command("rundll32").args(["url.dll,FileProtocolHandler", url]).spawn()
    } else {
        Command::new("xdg-open").arg(url).spawn()
    };
    if let Err(e) = r {
        eprintln!("can't open {url}: {e}");
    }
}

/// The user's home folder.
pub fn home() -> Option<PathBuf> {
    let vars: &[&str] = if cfg!(windows) { &["USERPROFILE", "HOME"] } else { &["HOME"] };
    vars.iter().filter_map(std::env::var_os).find(|v| !v.is_empty()).map(PathBuf::from)
}

/// Per-user cache folder for Motionsmith (proxies…): `$XDG_CACHE_HOME` /
/// `~/.cache` on Linux, `%LOCALAPPDATA%` on Windows, `~/Library/Caches` on macOS.
pub fn cache_dir() -> PathBuf {
    if let Some(x) = std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(x).join("motionsmith");
    }
    if cfg!(windows) {
        if let Some(l) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            return PathBuf::from(l).join("Motionsmith").join("cache");
        }
    }
    match home() {
        Some(h) if cfg!(target_os = "macos") => h.join("Library/Caches/Motionsmith"),
        Some(h) => h.join(".cache/motionsmith"),
        None => std::env::temp_dir().join("motionsmith-cache"),
    }
}

/// Folders that hold installed fonts.
pub fn font_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if cfg!(windows) {
        let win = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        dirs.push(win.join("Fonts"));
        if let Some(l) = std::env::var_os("LOCALAPPDATA") {
            dirs.push(PathBuf::from(l).join(r"Microsoft\Windows\Fonts"));
        }
    } else if cfg!(target_os = "macos") {
        dirs.push("/System/Library/Fonts".into());
        dirs.push("/Library/Fonts".into());
        if let Some(h) = home() {
            dirs.push(h.join("Library/Fonts"));
        }
    } else {
        dirs.push("/usr/share/fonts".into());
        dirs.push("/usr/local/share/fonts".into());
        if let Some(h) = home() {
            dirs.push(h.join(".fonts"));
            dirs.push(h.join(".local/share/fonts"));
        }
    }
    dirs
}

/// A bold sans-serif that's normally installed, for titles.
pub fn default_font_candidates() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        let fonts = font_dirs().into_iter().next().unwrap_or_default();
        for f in ["segoeuib.ttf", "arialbd.ttf", "tahomabd.ttf", "verdanab.ttf"] {
            v.push(fonts.join(f));
        }
    } else if cfg!(target_os = "macos") {
        for f in [
            "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
            "/Library/Fonts/Arial Bold.ttf",
            "/System/Library/Fonts/Supplemental/Verdana Bold.ttf",
            "/System/Library/Fonts/Supplemental/Tahoma Bold.ttf",
            "/System/Library/Fonts/Helvetica.ttc",
        ] {
            v.push(f.into());
        }
    } else {
        for f in [
            "/usr/share/fonts/google-noto-vf/NotoSans[wght].ttf",
            "/usr/share/fonts/google-noto/NotoSans-Bold.ttf",
            "/usr/share/fonts/noto/NotoSans-Bold.ttf",
            "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
            "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/liberation-sans/LiberationSans-Bold.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
        ] {
            v.push(f.into());
        }
    }
    v
}

/// Fonts that cover scripts Latin fonts lack (CJK, Korean, Arabic, Hebrew,
/// Thai, Indic…), most useful first. Missing files are skipped by the caller.
pub fn fallback_font_candidates() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        let fonts = font_dirs().into_iter().next().unwrap_or_default();
        for f in ["YuGothM.ttc", "msgothic.ttc", "msyh.ttc", "msjh.ttc", "malgun.ttf", "simsun.ttc", "Nirmala.ttc", "Nirmala.ttf", "LeelawUI.ttf", "segoeui.ttf", "arial.ttf", "seguisym.ttf"] {
            v.push(fonts.join(f));
        }
    } else if cfg!(target_os = "macos") {
        for f in [
            "/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc",
            "/System/Library/Fonts/Hiragino Sans GB.ttc",
            "/System/Library/Fonts/AppleSDGothicNeo.ttc",
            "/System/Library/Fonts/STHeiti Light.ttc",
            "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
            "/System/Library/Fonts/GeezaPro.ttc",
            "/System/Library/Fonts/ArialHB.ttc",
            "/System/Library/Fonts/Thonburi.ttc",
            "/System/Library/Fonts/Kohinoor.ttc",
        ] {
            v.push(f.into());
        }
    } else {
        for f in [
            "/usr/share/fonts/google-noto-sans-cjk-vf-fonts/NotoSansCJK-VF.ttc",
            "/usr/share/fonts/google-noto-sans-cjk-fonts/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/google-droid-sans-fonts/DroidSansFallbackFull.ttf",
            "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
            "/usr/share/fonts/wqy-microhei/wqy-microhei.ttc",
            "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
            "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        ] {
            v.push(f.into());
        }
    }
    v
}

/// Release builds on Windows are GUI programs (no console window). When
/// started from a terminal with command-line arguments, attach to that
/// terminal so `motionsmith render …` still prints its progress.
pub fn attach_console() {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn AttachConsole(pid: u32) -> i32;
        }
        const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
        unsafe {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn finds_ffmpeg_and_fonts() {
        let p = super::ffmpeg_path();
        assert!(p.file_name().unwrap().to_string_lossy().starts_with("ffmpeg"));
        assert!(!super::font_dirs().is_empty());
        assert!(!super::default_font_candidates().is_empty());
    }
}
