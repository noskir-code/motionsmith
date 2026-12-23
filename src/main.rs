//! Motionsmith — a non-linear video editor.

// Windows release builds are GUI programs: no console window behind the editor.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod about;
mod assets;
mod audio;
mod audio_fx;
mod config;
mod cli;
mod desktop;
mod effects;
mod effects_extra;
mod effects_more;
mod effects_pro;
mod effects_lens;
mod effects_comic;
/// A faster allocator: the renderer makes and drops many full-frame images.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

mod cpu;
mod effects_weather;
mod timeline_cache;
mod animations;
mod flow;
mod fps;
mod audio_repair;
mod ofx;
mod stock;
mod rnnoise;
mod subtitles;
mod speech;
mod platform;
mod pitch;
mod pixelops;
mod gpu;
mod proxy;
mod hwaccel;
mod cutout;
mod record;
mod discord;
mod faces;
mod export;
mod grading;
mod graph;
mod img;
mod keyframe;
mod mask;
mod media;
mod model;
mod motion;
mod particles;
mod paths;
mod render;
mod text;
mod tracking;
mod transitions;
mod ui;

use eframe::egui;
use std::path::PathBuf;

fn main() {
    media::init();
    let config = config::AppConfig::load();
    cpu::set_limit(config.hw.cpu_limit);
    hwaccel::set_ai_device(config.hw.ai_device);
    cpu::init_global();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.is_empty() && !args[0].ends_with(".msproj") {
        // command-line use: print into the terminal that started us (Windows)
        platform::attach_console();
    }
    // plugin scanning runs each OFX binary in a child process
    if args.first().map(|a| a == "--ofx-probe").unwrap_or(false) {
        std::process::exit(ofx::probe_main(args.get(1).map(|s| s.as_str()).unwrap_or("")));
    }
    if let Some(res) = cli::run(&args) {
        if let Err(e) = res {
            eprintln!("error: {e:#}");
            std::process::exit(1);
        }
        return;
    }
    let open = args.first().map(PathBuf::from);
    if config.ui.desktop_integration {
        desktop::ensure_installed();
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Motionsmith")
            .with_app_id("motionsmith")
            .with_inner_size([1600.0, 960.0])
            .with_min_inner_size([1100.0, 700.0])
            .with_drag_and_drop(true)
            .with_icon(std::sync::Arc::new(desktop::icon_data(256))),
        ..Default::default()
    };
    if let Err(e) = eframe::run_native("Motionsmith", options, Box::new(move |cc| Ok(Box::new(ui::App::new(cc, open))))) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
