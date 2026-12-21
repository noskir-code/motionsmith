//! MotionSmith — a non-linear video editor.

mod about;
mod assets;
mod audio;
mod audio_fx;
mod config;
mod cli;
mod desktop;
mod effects;
mod effects_extra;
mod export;
mod grading;
mod img;
mod keyframe;
mod mask;
mod media;
mod model;
mod particles;
mod render;
mod text;
mod transitions;
mod ui;

use eframe::egui;
use std::path::PathBuf;

fn main() {
    media::init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(res) = cli::run(&args) {
        if let Err(e) = res {
            eprintln!("error: {e:#}");
            std::process::exit(1);
        }
        return;
    }
    let open = args.first().map(PathBuf::from);
    if config::AppConfig::load().ui.desktop_integration {
        desktop::ensure_installed();
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("MotionSmith")
            .with_app_id("motionsmith")
            .with_inner_size([1600.0, 960.0])
            .with_min_inner_size([1100.0, 700.0])
            .with_drag_and_drop(true)
            .with_icon(std::sync::Arc::new(desktop::icon_data(256))),
        ..Default::default()
    };
    if let Err(e) = eframe::run_native("MotionSmith", options, Box::new(move |cc| Ok(Box::new(ui::App::new(cc, open))))) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
