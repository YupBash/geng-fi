//! Legato desktop GUI: an egui/eframe client of the Legato daemon's local API.
//!
//! The GUI never links the playback engine: everything goes through
//! [`legato_client::Client`] on background threads (see [`net`]).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod artwork;
mod debounce;
mod format;
mod lru;
mod nav;
mod net;
#[cfg(all(test, windows))]
mod pecheck;
mod shortcuts;
mod state;
mod sysmem;
mod theme;
mod views;
mod widgets;

use std::sync::Arc;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(legato_model::APP_NAME)
            .with_app_id("legato")
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size(app::MIN_SIZE)
            .with_icon(Arc::new(theme::window_icon())),
        renderer: eframe::Renderer::Glow,
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        legato_model::APP_NAME,
        options,
        Box::new(|cc| Ok(Box::new(app::LegatoApp::new(cc)))),
    )
}
