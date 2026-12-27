//! Geng-fi for Android: the whole engine runs in the app (the same one as on
//! Windows, behind its local API) and a touch interface drives it, with a car
//! mode. What only Android can do (sign-in page, media notification, system
//! keyboard) lives in the Java part (`android/`), reached through [`platform`].

mod app;
mod art;
#[path = "../../gengfi-gui/src/widgets/buddy.rs"]
#[allow(dead_code)]
mod buddy;
mod i18n;
mod icons;
mod links;
mod look;
mod messages;
mod net;
mod offline;
mod perf;
pub mod platform;
mod playlists;
#[cfg(test)]
mod shots;
mod spectrum;
#[cfg(test)]
mod testing;
mod update;
mod views;
mod whats_new;

pub use app::MobileApp;

use std::path::PathBuf;
use std::sync::OnceLock;

/// Starts the engine once per process (the interface can come and go: the
/// music keeps playing in the background).
pub fn start_engine(home: PathBuf) {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        std::thread::Builder::new()
            .name("geng-fi-engine".into())
            .spawn(move || {
                let home = home.display().to_string();
                let _ = gengfi_daemon::run_main_from(["geng-fi-service", "--no-desktop", "--home", home.as_str()]);
            })
            .expect("engine thread");
    });
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    android_logger::init_once(android_logger::Config::default().with_max_level(log::LevelFilter::Info));
    // The built-in OpenSSL reads Android's root certificates (hashed PEM files).
    for dir in ["/apex/com.android.conscrypt/cacerts", "/system/etc/security/cacerts"] {
        if std::path::Path::new(dir).is_dir() {
            // SAFETY: first thing in the process's native code, before any thread starts.
            unsafe { std::env::set_var("SSL_CERT_DIR", dir) };
            break;
        }
    }
    let activity = app.activity_as_ptr();
    platform::set_activity(activity);
    let files = app.internal_data_path().unwrap_or_else(|| PathBuf::from("/data/local/tmp"));
    let home = files.join("geng-fi");
    start_engine(home.clone());
    let options = eframe::NativeOptions { android_app: Some(app), ..Default::default() };
    let _ = eframe::run_native("Geng-fi", options, Box::new(move |cc| Ok(Box::new(MobileApp::new(cc, home, files)))));
    platform::clear_activity(activity);
}
