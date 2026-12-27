//! Geng-fi daemon (geng-fi-service): wires the engine, backends, API, extensions and desktop shell.
//!
//! A library so the single `geng-fi.exe` download can also run it
//! (`geng-fi.exe --service`); `geng-fi-service.exe` is a thin wrapper.
//!
//! Start-up order: paths -> single instance -> logging -> config -> YouTube
//! backend -> audio -> engine -> extensions -> API (+ runtime file) -> desktop
//! shell. Shutdown runs in reverse once a shutdown is requested (API/CLI
//! `shutdown`, tray Quit, hotkey, Ctrl+C or console close).

mod audio;
mod config;
mod host;
mod logging;
#[cfg(test)]
mod pecheck;
pub mod room;
mod runtime;
mod secrets;
mod shell;
mod signals;

use crate::audio::SharedAudio;
use crate::config::{Config, ExtensionsConfig};
use crate::host::{DaemonHost, HostParts, ShutdownReason, ShutdownSignal};
use clap::Parser;
use gengfi_api::{ApiServer, ApiServerHandle};
use gengfi_audio::{AudioEngine, OutputKind};
use gengfi_core::{ArtworkCache, ArtworkConfig, Engine, EngineHandle, ExtensionHost, StatsRecorder, StatsStore};
use gengfi_model::paths::{AppPaths, HOME_ENV};
use gengfi_model::service::{AccountService, AuthMethod};
use gengfi_model::{Command, Event, GengfiError, Result};
use gengfi_plugin::{ExtensionFactory, Host};
use gengfi_ytm::YtMusic;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

/// Command-line options of geng-fi-service.
#[derive(Debug, Parser)]
#[command(
    name = "geng-fi-service",
    version,
    about = "Geng-fi daemon (music player lightweight): YouTube Music playback engine, local API and desktop integration"
)]
struct Args {
    /// Portable mode: keep config, data, cache and logs below DIR (sets GENGFI_HOME).
    #[arg(long, value_name = "DIR")]
    home: Option<PathBuf>,
    /// Use this config file instead of <config dir>/config.toml.
    #[arg(long, value_name = "FILE")]
    config: Option<PathBuf>,
    /// Local API port (0 = random free port). Overrides [api].port.
    #[arg(long, value_name = "N")]
    port: Option<u16>,
    /// Do not open an audio device (samples are consumed and discarded).
    #[arg(long)]
    null_audio: bool,
    /// No global hotkeys, tray icon or overlay window (headless).
    #[arg(long)]
    no_desktop: bool,
    /// Log to the console as well (attaches to the parent console or opens one).
    #[arg(long)]
    console: bool,
    /// Print the commented default config.toml and exit.
    #[arg(long)]
    print_default_config: bool,
}

/// Runs the daemon with the process arguments.
pub use runtime::set_show_window;

/// True when no other service is running for this profile.
pub fn service_slot_free() -> bool {
    AppPaths::discover()
        .ok()
        .and_then(|p| gengfi_win::SingleInstance::acquire(&runtime::instance_name(&p)).ok())
        .is_some_and(|guard| guard.is_some())
}

pub fn run_main() -> ExitCode {
    run_main_from(std::env::args_os())
}

/// Runs the daemon with `args` (the first one is the program name).
pub fn run_main_from<I, T>(args: I) -> ExitCode
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    let args = Args::parse_from(args);
    if args.print_default_config {
        signals::attach_console();
        print!("{}", config::default_config_text());
        return ExitCode::SUCCESS;
    }
    if args.console {
        signals::attach_console();
    }
    if let Some(home) = &args.home {
        let home = std::path::absolute(home).unwrap_or_else(|_| home.clone());
        // SAFETY: no other thread exists yet; children (the GUI) inherit it.
        unsafe { std::env::set_var(HOME_ENV, &home) };
    }
    let paths = match AppPaths::discover().and_then(|p| p.ensure().map(|()| p)) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("geng-fi-service: cannot prepare the data directories: {e}");
            return ExitCode::FAILURE;
        }
    };
    let _instance = match gengfi_win::SingleInstance::acquire(&runtime::instance_name(&paths)) {
        Ok(Some(guard)) => Some(guard),
        Ok(None) => return ExitCode::SUCCESS, // another daemon serves this profile
        Err(e) => {
            eprintln!("geng-fi-service: single-instance check failed ({e}); continuing");
            None
        }
    };
    // Android: stderr lands in logcat (the app's only readable log).
    let _log = logging::init(&paths.log_dir, args.console || cfg!(debug_assertions) || cfg!(target_os = "android"));
    tracing::info!(version = env!("CARGO_PKG_VERSION"), pid = std::process::id(), "geng-fi-service starting");
    let result = run(&args, &paths);
    signals::mark_done();
    match result {
        Ok(()) => {
            tracing::info!("geng-fi-service stopped");
            ExitCode::SUCCESS
        }
        Err(e) => {
            tracing::error!("geng-fi-service failed: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Loads the effective configuration (file + command-line overrides).
fn load_config(args: &Args, paths: &AppPaths) -> Config {
    let path = args.config.clone().unwrap_or_else(|| paths.config_file());
    if args.config.is_none() {
        match config::write_default_if_absent(&path) {
            Ok(true) => tracing::info!("wrote the default configuration to {}", path.display()),
            Ok(false) => {}
            Err(e) => tracing::warn!("cannot write the default configuration {}: {e}", path.display()),
        }
    }
    let loaded = config::load(&path);
    if !loaded.file_exists {
        tracing::warn!("config file {} not found; using defaults", path.display());
    }
    for w in &loaded.warnings {
        tracing::warn!("config: {w}");
    }
    let mut cfg = loaded.config;
    if let Some(port) = args.port {
        cfg.api.port = port;
    }
    if args.null_audio {
        cfg.audio.output = OutputKind::Null;
    }
    if cfg.audio.cache_dir.is_none() {
        cfg.audio.cache_dir = Some(paths.audio_cache_dir());
    }
    // The audio leaves through YouTube's proxy: stream URLs only work from
    // the address that asked for them.
    cfg.audio.proxy = cfg.youtube.proxy.clone();
    cfg
}

/// Starts the audio engine, falling back to the null output when no device works.
fn start_audio(cfg: &Config) -> Result<AudioEngine> {
    match AudioEngine::new(cfg.audio.clone()) {
        Ok(a) => Ok(a),
        Err(e) if cfg.audio.output != OutputKind::Null => {
            tracing::warn!("audio output unavailable ({e}); falling back to the null output");
            AudioEngine::new(gengfi_audio::AudioConfig { output: OutputKind::Null, ..cfg.audio.clone() })
        }
        Err(e) => Err(e),
    }
}

/// Registers every known extension (enabled or not) with its config table.
fn register_extensions(host: &ExtensionHost, cfg: &ExtensionsConfig) {
    let mut factories: Vec<(&'static str, ExtensionFactory)> =
        vec![(gengfi_deadlock::ID, gengfi_deadlock::GameCompanion::factory)];
    factories.extend(gengfi_extensions::builtin_extensions());
    for (id, factory) in &factories {
        if let Err(e) = host.register(factory(), cfg.settings_for(id), cfg.is_enabled(id)) {
            tracing::warn!("cannot register extension {id}: {e}");
        }
    }
    let known = |id: &str| factories.iter().any(|(k, _)| *k == id);
    for id in cfg.enabled.iter().filter(|id| !known(id)) {
        tracing::warn!("config: unknown extension {id:?} in extensions.enabled");
    }
    for id in cfg.settings.keys().filter(|id| !known(id)) {
        tracing::warn!("config: [extensions.{id}] does not match any extension");
    }
}

/// Re-validates stored credentials in the background (network), then
/// broadcasts the result. Later automatic checks (YouTube rejected a request)
/// broadcast theirs too.
fn refresh_account(ytm: &Arc<YtMusic>, host: &Arc<DaemonHost>) {
    let weak = Arc::downgrade(host);
    ytm.on_auth_change(Box::new(move |status| {
        if let Some(h) = weak.upgrade() {
            h.emit(Event::AuthChanged { status });
        }
    }));
    if ytm.status().method == AuthMethod::None {
        return;
    }
    let (ytm, host) = (ytm.clone(), Arc::downgrade(host));
    let spawned = std::thread::Builder::new().name("gengfi-auth-refresh".into()).spawn(move || match ytm.refresh() {
        Ok(status) => {
            if let Some(h) = host.upgrade() {
                h.emit(Event::AuthChanged { status });
            }
        }
        Err(e) => tracing::warn!("stored credentials could not be validated: {e}"),
    });
    if let Err(e) = spawned {
        tracing::warn!("cannot spawn the account refresh thread: {e}");
    }
}

/// Starts the API server and publishes the runtime file.
fn start_api(cfg: &Config, host: &Arc<DaemonHost>, paths: &AppPaths) -> Option<ApiServerHandle> {
    if !cfg.api.enabled {
        tracing::warn!("the local API is disabled: the GUI and geng-fi-cli cannot connect");
        return None;
    }
    let token = match runtime::load_or_create_token(paths) {
        Ok(t) => t,
        Err(e) => {
            tracing::error!("cannot create the API token: {e}");
            return None;
        }
    };
    let api = match ApiServer::start(cfg.api.clone(), host.clone(), token.clone()) {
        Ok(api) => api,
        Err(e) => {
            tracing::error!("cannot start the local API: {e}");
            return None;
        }
    };
    host.set_api(api.clone());
    let info = runtime::runtime_info(api.base_url(), api.port(), &token);
    if let Err(e) = info.write(&paths.runtime_file()) {
        tracing::error!("cannot write the runtime file {}: {e}", paths.runtime_file().display());
    }
    Some(api)
}

/// The language to ask YouTube's texts in. "auto" is the system's, which the
/// YouTube crate can't tell on a Mac: it reads `LANG`, and an app opened from
/// the Dock has none.
fn content_language(configured: &str, system: Option<String>) -> String {
    let auto = matches!(configured.trim().to_ascii_lowercase().as_str(), "" | "auto");
    system.filter(|_| auto).unwrap_or_else(|| configured.to_owned())
}

fn run(args: &Args, paths: &AppPaths) -> Result<()> {
    let cfg = load_config(args, paths);
    let (shutdown, shutdown_rx) = ShutdownSignal::new();
    signals::install(shutdown.clone());

    let mut youtube = cfg.youtube.clone();
    let system = if cfg!(target_os = "macos") { gengfi_win::user_ui_language() } else { None };
    youtube.language = content_language(&youtube.language, system);
    let ytm = YtMusic::new(youtube, paths, secrets::platform_store(paths.credentials_file()))?;
    let resolver = ytm.stream_resolver();
    tracing::info!(resolvers = ?resolver.names(), "YouTube Music backend ready");
    // Tracks kept offline (offline extension) play from disk.
    let resolver = gengfi_core::OfflineResolver::new(resolver, paths.offline_dir());
    // The user's own music files play from disk too.
    let local = Arc::new(gengfi_core::local::LocalLibrary::new(
        Some(&paths.data_dir),
        Arc::new(|path: &std::path::Path| {
            gengfi_audio::tags::read(path).map(|t| gengfi_core::local::FileInfo {
                title: t.title,
                artist: t.artist,
                album: t.album,
                duration_ms: t.duration_ms,
                has_cover: t.cover.is_some(),
            })
        }),
        Arc::new(|path: &std::path::Path| gengfi_audio::tags::read(path).and_then(|t| t.cover)),
    ));
    let resolver: Arc<dyn gengfi_model::service::StreamResolver> =
        Arc::new(gengfi_core::local::LocalResolver::new(resolver, local.clone()));
    let catalog: Arc<dyn gengfi_model::service::Catalog> =
        Arc::new(gengfi_core::local::LocalCatalog::new(ytm.clone(), local.clone()));
    let audio = SharedAudio::new(start_audio(&cfg)?);
    let engine = Engine::spawn(cfg.playback.clone(), catalog.clone(), resolver, Box::new(audio.clone()), paths.clone());
    if cfg!(target_os = "android") {
        full_volume(&engine)?;
    }
    let stats = StatsStore::new(paths.data_dir.join("stats"));
    let stats_thread =
        StatsRecorder::new(stats.clone(), Arc::new(gengfi_win::utc_offset_minutes)).spawn(engine.subscribe());
    let artwork = Arc::new(ArtworkCache::new(paths.artwork_cache_dir(), ArtworkConfig::default()));
    let extensions = Arc::new(ExtensionHost::new());
    extensions.use_engine_events(&engine);
    register_extensions(&extensions, &cfg.extensions);

    let host = DaemonHost::new(HostParts {
        engine: engine.clone(),
        ytm: ytm.clone(),
        artwork,
        extensions: extensions.clone(),
        audio: Some(audio),
        shutdown,
        paths: paths.clone(),
        stats,
        local,
        catalog,
    });
    extensions.start_all(host.clone() as Arc<dyn Host>);
    refresh_account(&ytm, &host);
    let api = start_api(&cfg, &host, paths);
    let desktop = if args.no_desktop { None } else { Some(shell::Desktop::start(&host, &cfg)) };
    tracing::info!(
        api = api.as_ref().map(|a| a.base_url().to_owned()),
        desktop = !args.no_desktop,
        "geng-fi-service ready"
    );

    let reason = shutdown_rx.recv().unwrap_or(ShutdownReason::Signal);
    tracing::info!(?reason, "shutting down");
    if let Some(d) = desktop {
        d.stop(&host);
    }
    extensions.stop_all();
    // Guests are told, and Cloudflare's program stops, while the engine still runs.
    host.room_leave();
    engine.shutdown();
    if let Some(t) = stats_thread {
        let _ = t.join();
    }
    if let Some(api) = &api {
        api.shutdown();
    }
    runtime::remove_runtime_file(&paths.runtime_file());
    if engine.is_stopped() { Ok(()) } else { Err(GengfiError::internal("the engine did not stop")) }
}

/// On a phone the volume keys set the system's volume and the app has no slider
/// of its own: the engine plays at full level, whatever the default volume or
/// the restored session says (60 % would be 13 dB below the other apps).
fn full_volume(engine: &EngineHandle) -> Result<()> {
    engine.dispatch(Command::SetVolume { volume: 100 })?;
    engine.dispatch(Command::SetMuted { muted: false })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_core::EngineConfig;
    use gengfi_core::testing::{MockAudio, MockResolver};
    use gengfi_ytm::{FileSecretStore, YtDlpMode, YtmConfig};
    use std::time::{Duration, Instant};

    #[test]
    fn a_phone_plays_at_full_level_even_after_a_quieter_session() {
        let root = std::env::temp_dir().join(format!("geng-fi-service-volume-{}", std::process::id()));
        let paths = AppPaths::portable(root.clone());
        paths.ensure().unwrap();
        std::fs::write(paths.session_file(), r#"{"volume": 60, "muted": true}"#).unwrap();
        let cfg = YtmConfig { use_ytdlp: YtDlpMode::Never, ..Default::default() };
        let catalog = YtMusic::new(cfg, &paths, Box::new(FileSecretStore::new(paths.credentials_file()))).unwrap();
        let (audio, _control) = MockAudio::new(true);
        let engine = Engine::spawn(EngineConfig::default(), catalog, MockResolver::new(), Box::new(audio), paths);
        assert_eq!((engine.snapshot().volume, engine.snapshot().muted), (60, true), "session restored");
        full_volume(&engine).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while (engine.snapshot().volume, engine.snapshot().muted) != (100, false) {
            assert!(Instant::now() < deadline, "still at {}", engine.snapshot().volume);
            std::thread::sleep(Duration::from_millis(5));
        }
        engine.shutdown();
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn cli_flags_parse() {
        let a = Args::try_parse_from([
            "geng-fi-service",
            "--home",
            "x",
            "--port",
            "0",
            "--null-audio",
            "--no-desktop",
            "--console",
        ])
        .unwrap();
        assert_eq!(a.port, Some(0));
        assert!(a.null_audio && a.no_desktop && a.console && !a.print_default_config);
        assert!(Args::try_parse_from(["geng-fi-service", "--port", "x"]).is_err());
    }

    #[test]
    fn youtube_speaks_the_language_of_the_mac() {
        assert_eq!(content_language("auto", Some("fr-BE".into())), "fr-BE");
        assert_eq!(content_language("de", Some("fr-BE".into())), "de", "chosen in the config file");
        assert_eq!(content_language("auto", None), "auto", "left to the YouTube crate");
    }

    #[test]
    fn config_overrides() {
        let root = std::env::temp_dir().join(format!("geng-fi-service-main-{}", std::process::id()));
        let paths = AppPaths::portable(root.clone());
        let args = Args::try_parse_from(["geng-fi-service", "--port", "0", "--null-audio"]).unwrap();
        let cfg = load_config(&args, &paths);
        assert!(paths.config_file().is_file(), "default config written");
        assert_eq!(cfg.api.port, 0);
        assert_eq!(cfg.audio.output, OutputKind::Null);
        assert_eq!(cfg.audio.cache_dir, Some(paths.audio_cache_dir()));
        assert_eq!(cfg.audio.proxy, cfg.youtube.proxy, "the audio goes through YouTube's proxy");
        std::fs::write(paths.config_file(), "[youtube]\nproxy = \"http://127.0.0.1:8899\"\n").unwrap();
        let cfg = load_config(&args, &paths);
        assert_eq!(cfg.audio.proxy.as_deref(), Some("http://127.0.0.1:8899"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn extensions_registration() {
        let host = ExtensionHost::new();
        register_extensions(&host, &ExtensionsConfig::default());
        let statuses = host.statuses();
        let ids: Vec<&str> = statuses.iter().map(|s| s.id.as_str()).collect();
        assert!(
            ids.contains(&"game-companion")
                && ids.contains(&"now-playing")
                && ids.contains(&"scripts")
                && ids.contains(&"hooks")
        );
        let hooks = statuses.iter().find(|s| s.id == "hooks").unwrap();
        assert_eq!(hooks.state, gengfi_model::diagnostics::ExtensionState::Disabled);
    }
}
