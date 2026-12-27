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
mod glass;
mod i18n;
mod import;
mod links;
mod lru;
mod messages;
mod nav;
mod net;
mod offline;
mod page_scroll;
mod paging;
#[cfg(all(test, windows))]
mod pecheck;
mod places;
mod prefs;
mod recent;
mod shortcut;
mod shortcuts;
mod state;
mod sysmem;
#[cfg(test)]
mod testing;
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
    match run(rest.next().as_deref().and_then(links::from_arg)) {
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
    // After an update the old version lets go before starting this one, but
    // may still be closing: wait for it (generously: giving up here would
    // leave no window open at all).
    let tries = if std::env::var_os(updater::RELAUNCH_ENV).is_some() { 150 } else { 1 };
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

/// `link`: the "Listen on Geng-fi" link this was started with, if any.
fn run(link: Option<gengfi_model::listen::ListenLink>) -> eframe::Result {
    let Some(instance) = single_instance() else {
        gengfi_win::ShowSignal::send(SHOW_SIGNAL);
        if let Some(link) = link {
            links::hand_over(&link);
        }
        return Ok(());
    };
    // Someone who just clicked a song isn't waiting for an update.
    let song_first = link.is_some();
    if let Some(link) = link.or_else(|| links::from_arg(&std::env::var_os(links::LINK_ENV)?)) {
        links::opened(link);
    }
    // SAFETY: still single-threaded, before any other thread exists.
    unsafe { std::env::remove_var(links::LINK_ENV) };
    links::listen();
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
    let startup = if song_first { Startup::Open(updater::UpdateState::Idle) } else { startup_update(&prefs) };
    match startup {
        // The update hands the one-window lock over to the new version.
        Startup::Update(exe, release) => update_window::run(exe, release, &prefs, instance),
        Startup::Open(state) => {
            let _instance = instance;
            run_app(prefs, prefs_path, state)
        }
    }
}

/// Opens a window with eframe. macOS draws it with Metal (wgpu): with
/// OpenGL, macOS keeps three more copies of the window, about 35 MB more on a
/// Retina screen, 50 MB with the window hidden. Windows draws it with
/// DirectX 12 (wgpu), or with OpenGL when `directx` is off: with OpenGL, some
/// NVIDIA drivers show frames before they are finished. Should Metal or DirectX fail to start, it opens with OpenGL
/// instead; `GENGFI_RENDERER=glow` forces OpenGL.
pub fn run_native<'app>(
    mut options: eframe::NativeOptions,
    directx: bool,
    app: eframe::AppCreator<'app>,
) -> eframe::Result {
    #[cfg(windows)]
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
        setup.instance_descriptor.backends = eframe::wgpu::Backends::DX12;
        // The chip that draws the desktop: a music player needs no more.
        setup.power_preference = eframe::wgpu::PowerPreference::LowPower;
    }
    options.renderer = preferred_renderer(directx);
    let first = options.renderer;
    let app = std::rc::Rc::new(std::cell::RefCell::new(Some(app)));
    let run = |renderer| {
        let app = app.clone();
        eframe::run_native(
            gengfi_model::DISPLAY_NAME,
            eframe::NativeOptions { renderer, ..options.clone() },
            Box::new(move |cc| match app.borrow_mut().take() {
                Some(create) => create(cc),
                None => Err("the app was already created".into()),
            }),
        )
    };
    match run(first) {
        // The renderer failed before the app was created: try OpenGL.
        Err(e) if first != eframe::Renderer::Glow && app.borrow().is_some() => {
            eprintln!("geng-fi: {e}; opening with OpenGL");
            run(eframe::Renderer::Glow)
        }
        result => result,
    }
}

#[cfg_attr(not(windows), allow(unused_variables))]
fn preferred_renderer(directx: bool) -> eframe::Renderer {
    #[cfg(any(windows, target_os = "macos"))]
    if (cfg!(target_os = "macos") || directx) && std::env::var_os("GENGFI_RENDERER").is_none_or(|v| v != "glow") {
        return eframe::Renderer::Wgpu;
    }
    eframe::Renderer::Glow
}

/// What the app waits for while its window is closed.
enum Wake {
    Show,
    Quit,
}

/// The service stopped ("Quit" in the tray): closing the window ends the app.
pub static QUITTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The window is hidden (closed with the music still playing, on Windows).
pub static HIDDEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The open window's context, if any.
type Window = Arc<std::sync::Mutex<Option<egui::Context>>>;

/// Brings the window up, or asks the main loop to open it again.
fn show(window: &Window, wake: &std::sync::mpsc::Sender<Wake>) {
    match window.lock().ok().and_then(|w| w.clone()) {
        Some(ctx) => {
            HIDDEN.store(false, std::sync::atomic::Ordering::Relaxed);
            gengfi_win::mac_app::show();
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            ctx.request_repaint();
        }
        None => {
            let _ = wake.send(Wake::Show);
        }
    }
}

/// One process: the player service runs on a thread here, and the window
/// comes and goes. Closing the window keeps the music and the tray icon;
/// "Quit" in the tray ends everything.
fn run_app(
    mut prefs: prefs::GuiPrefs,
    prefs_path: Option<std::path::PathBuf>,
    mut update: updater::UpdateState,
) -> eframe::Result {
    let (wake_tx, wake_rx) = std::sync::mpsc::channel();
    let window = Window::default();
    start_service(&window, &wake_tx);
    // macOS ends the process right after Cmd+Q (or the Dock's Quit): save first.
    gengfi_win::mac_app::on_terminate(stop_service);
    if let Ok(signal) = gengfi_win::ShowSignal::create(SHOW_SIGNAL) {
        let (window, wake_tx) = (window.clone(), wake_tx.clone());
        std::thread::spawn(move || {
            while signal.wait() {
                show(&window, &wake_tx);
            }
        });
    }
    {
        let (window, wake_tx) = (window.clone(), wake_tx.clone());
        links::on_arrival(move || show(&window, &wake_tx));
    }
    loop {
        run_window(prefs, prefs_path.clone(), update, &window)?;
        if let Ok(mut w) = window.lock() {
            *w = None;
        }
        // Without a tray icon (other systems) nothing could bring it back.
        if !cfg!(windows) {
            break;
        }
        match wake_rx.recv() {
            Ok(Wake::Show) => {}
            Ok(Wake::Quit) | Err(_) => break,
        }
        prefs = prefs_path.as_deref().map(prefs::GuiPrefs::load).unwrap_or_default();
        update = updater::UpdateState::Idle;
    }
    stop_service();
    Ok(())
}

/// Stops a player service left by an older version (it ran as a second
/// process), then runs ours on a thread of this one.
fn start_service(window: &Window, wake: &std::sync::mpsc::Sender<Wake>) {
    if let Ok(client) = gengfi_model::paths::AppPaths::discover().and_then(|p| gengfi_client::Client::discover_in(&p)) {
        let _ = client.command(&gengfi_model::Command::Shutdown);
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while !gengfi_daemon::service_slot_free() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let failed = wake.clone();
    let (window, wake) = (window.clone(), wake.clone());
    let spawned = std::thread::Builder::new().name("gengfi-service".into()).stack_size(8 << 20).spawn(move || {
        {
            let (window, wake) = (window.clone(), wake.clone());
            gengfi_daemon::set_show_window(move || show(&window, &wake));
        }
        let _ = gengfi_daemon::run_main_from(["geng-fi"]);
        // Stopped ("Quit" in the tray, or Windows shutting down): close too.
        QUITTING.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(ctx) = window.lock().ok().and_then(|w| w.clone()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        let _ = wake.send(Wake::Quit);
    });
    if spawned.is_err() {
        let _ = failed.send(Wake::Quit);
    }
}

/// Asks the service to stop and gives it a moment to save its state.
fn stop_service() {
    if let Ok(client) = gengfi_model::paths::AppPaths::discover().and_then(|p| gengfi_client::Client::discover_in(&p)) {
        let _ = client.command(&gengfi_model::Command::Shutdown);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !gengfi_daemon::service_slot_free() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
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
    let Some(exe) = updater::updatable_exe() else {
        // A macOS or Linux copy Geng-fi can't replace (a read-only folder, the
        // app run from Downloads): told about a new version, installed again
        // by install.sh.
        if !cfg!(windows) && !cfg!(debug_assertions) {
            return Startup::Open(match updater::check_latest(UPDATE_CHECK_TIMEOUT) {
                Ok(Some(release)) => UpdateState::Done(Outcome::Available(release.version)),
                Ok(None) => UpdateState::Done(Outcome::UpToDate),
                Err(e) => UpdateState::Failed(e),
            });
        }
        return Startup::Open(UpdateState::Done(Outcome::Skipped));
    };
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
    window: &Window,
) -> eframe::Result {
    let window = window.clone();
    let size = prefs.window_size.map_or(app::DEFAULT_SIZE, egui::Vec2::from).max(app::MIN_SIZE);
    let options = eframe::NativeOptions {
        viewport: theme::with_window_icon(egui::ViewportBuilder::default())
            .with_title(app::window_title(None))
            .with_app_id("gengfi")
            .with_inner_size(size)
            .with_min_inner_size(app::MIN_SIZE),
        centered: true,
        ..Default::default()
    };
    run_native(
        options,
        prefs.directx,
        Box::new(move |cc| {
            if let Ok(mut w) = window.lock() {
                *w = Some(cc.egui_ctx.clone());
            }
            Ok(Box::new(app::GengfiApp::new(cc, prefs, prefs_path, update)))
        }),
    )
}
