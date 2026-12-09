//! Geng-fi desktop GUI: an egui/eframe client of the Geng-fi daemon's local API.
//!
//! The window never uses the playback engine directly: everything goes through
//! [`gengfi_client::Client`] on background threads (see [`net`]). The same
//! executable also runs the daemon when started with `--service` (in its own
//! process), so a single `geng-fi.exe` is all users download.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod artwork;
mod color;
mod custom;
mod debounce;
mod format;
mod game_mode;
mod i18n;
mod import;
mod lru;
mod nav;
mod net;
mod offline;
#[cfg(all(test, windows))]
mod pecheck;
mod prefs;
mod shortcut;
mod shortcuts;
mod state;
mod sysmem;
mod theme;
mod update_window;
mod updater;
mod views;
mod widgets;

use std::sync::Arc;

fn main() -> std::process::ExitCode {
    let mut args = std::env::args_os();
    let program = args.next().unwrap_or_default();
    let mut rest = args.peekable();
    if rest.peek().is_some_and(|a| a == gengfi_client::launch::SERVICE_ARG) {
        rest.next();
        return gengfi_daemon::run_main_from(std::iter::once(program).chain(rest));
    }
    updater::cleanup_previous();
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(_) => std::process::ExitCode::FAILURE,
    }
}

/// Longest wait for GitHub before the window opens anyway.
const UPDATE_CHECK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(4);

/// One window: a second launch (Start menu, taskbar, shortcut) shows the
/// running one instead.
const INSTANCE: &str = "gengfi-gui";
const SHOW_SIGNAL: &str = "gengfi-gui-show";

fn single_instance() -> Option<Option<gengfi_win::SingleInstance>> {
    // After an update the old version may still be closing: wait for it.
    let tries = if std::env::var_os(updater::RELAUNCH_ENV).is_some() { 50 } else { 1 };
    for i in 0..tries {
        match gengfi_win::SingleInstance::acquire(INSTANCE) {
            Ok(Some(guard)) => return Some(Some(guard)),
            Ok(None) if i + 1 < tries => std::thread::sleep(std::time::Duration::from_millis(100)),
            Ok(None) => return None,
            Err(_) => return Some(None),
        }
    }
    None
}

fn run() -> eframe::Result {
    let Some(_instance) = single_instance() else {
        gengfi_win::ShowSignal::send(SHOW_SIGNAL);
        return Ok(());
    };
    let prefs_path = prefs::GuiPrefs::default_path();
    let mut prefs = prefs_path.as_deref().map(prefs::GuiPrefs::load).unwrap_or_default();
    if cfg!(windows) && !prefs.desktop_shortcut_done {
        prefs.desktop_shortcut_done = true;
        if let Some(path) = prefs_path.as_deref() {
            let _ = prefs.save(path);
        }
        std::thread::spawn(|| {
            let _ = shortcut::create_on_desktop();
        });
    }
    i18n::apply(prefs.language);
    match startup_update(&prefs) {
        Startup::Update(exe, release) => update_window::run(exe, release, &prefs),
        Startup::Open(state) => run_window(prefs, prefs_path, state),
    }
}

enum Startup {
    /// A newer version is out: install it, then start it.
    Update(std::path::PathBuf, updater::Release),
    /// Open the window, with this update status for Settings.
    Open(updater::UpdateState),
}

/// Checks for a new version before the window opens, so an update starts the
/// new version directly instead of showing the old one first.
fn startup_update(prefs: &prefs::GuiPrefs) -> Startup {
    use updater::{Outcome, UpdateState};
    if let Some(note) = std::env::var_os(updater::RELAUNCH_ENV) {
        // Started by the update window: the check was just done. The player
        // service started from here must not see the variable.
        // SAFETY: still single-threaded, before any other thread exists.
        unsafe { std::env::remove_var(updater::RELAUNCH_ENV) };
        let note = note.to_string_lossy().into_owned();
        return Startup::Open(match note.strip_prefix('!') {
            Some(error) => UpdateState::Failed(error.to_owned()),
            None => UpdateState::Done(Outcome::Installed(note)),
        });
    }
    if !prefs.auto_update {
        return Startup::Open(UpdateState::Idle);
    }
    let Some(exe) = updater::updatable_exe() else { return Startup::Open(UpdateState::Done(Outcome::Skipped)) };
    if let Some(manager) = updater::package_manager(&exe) {
        return Startup::Open(UpdateState::Done(Outcome::Managed(manager)));
    }
    match updater::check_latest(UPDATE_CHECK_TIMEOUT) {
        Ok(Some(release)) => Startup::Update(exe, release),
        Ok(None) => Startup::Open(UpdateState::Done(Outcome::UpToDate)),
        Err(e) => Startup::Open(UpdateState::Failed(e)),
    }
}

fn run_window(
    prefs: prefs::GuiPrefs,
    prefs_path: Option<std::path::PathBuf>,
    update: updater::UpdateState,
) -> eframe::Result {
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
        Box::new(move |cc| {
            if let Ok(signal) = gengfi_win::ShowSignal::create(SHOW_SIGNAL) {
                let ctx = cc.egui_ctx.clone();
                std::thread::spawn(move || {
                    while signal.wait() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                        ctx.request_repaint();
                    }
                });
            }
            Ok(Box::new(app::GengfiApp::new(cc, prefs, prefs_path, update)))
        }),
    )
}
