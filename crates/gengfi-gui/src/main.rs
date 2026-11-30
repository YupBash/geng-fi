//! Geng-fi desktop GUI: an egui/eframe client of the Geng-fi daemon's local API.
//!
//! The GUI never links the playback engine: everything goes through
//! [`gengfi_client::Client`] on background threads (see [`net`]).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod artwork;
mod color;
mod debounce;
mod format;
mod lru;
mod nav;
mod net;
mod offline;
#[cfg(all(test, windows))]
mod pecheck;
mod prefs;
mod shortcuts;
mod state;
mod sysmem;
mod theme;
mod views;
mod widgets;

use std::sync::Arc;

fn main() -> eframe::Result {
    let prefs_path = prefs::GuiPrefs::default_path();
    let prefs = prefs_path.as_deref().map(prefs::GuiPrefs::load).unwrap_or_default();
    let size = prefs.window_size.map_or(app::DEFAULT_SIZE, egui::Vec2::from).max(app::MIN_SIZE);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(app::window_title(None))
            .with_app_id("gengfi")
            .with_inner_size(size)
            .with_min_inner_size(app::MIN_SIZE)
            .with_icon(Arc::new(theme::window_icon())),
        renderer: eframe::Renderer::Glow,
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        gengfi_model::DISPLAY_NAME,
        options,
        Box::new(move |cc| Ok(Box::new(app::GengfiApp::new(cc, prefs, prefs_path)))),
    )
}
