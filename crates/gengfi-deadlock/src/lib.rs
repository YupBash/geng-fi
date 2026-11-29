//! # gengfi-deadlock — the Game companion
//!
//! [`GameCompanion`] is a Geng-fi extension (id `game-companion`, formerly
//! `deadlock`) that notices when a game starts or stops and applies a "game
//! mode" policy: duck or set the volume, show the in-game overlay, optionally
//! resume or pause playback. Everything it changed is restored when the game
//! exits, unless the user changed it meanwhile.
//!
//! Detection modes (see [`CompanionConfig`]):
//! * known games: built-in [`PRESETS`] (Deadlock, CS2, Dota 2, Valorant, ...)
//!   plus user-added executables, matched against the process list;
//! * "any fullscreen game": the shell's notification state
//!   (`SHQueryUserNotificationState`), reported as "Fullscreen app".
//!
//! ## Why it is anti-cheat safe
//! Detection only lists process **names** with a ToolHelp snapshot (the same
//! information Task Manager shows) and asks the shell whether a full-screen
//! app is in front. The companion never opens a game process, never reads its
//! memory, never injects code and never hooks input. The overlay is a separate
//! window owned by Geng-fi (see `gengfi-win::overlay`).
//!
//! HTTP (under `/api/v1/ext/game-companion`):
//! * `GET /status`: [`CompanionStatus`];
//! * `GET /config`: [`ConfigView`] (effective settings + the preset list);
//! * `PUT /config`: a [`CompanionConfig`] JSON body; saved to
//!   `<data>/extensions/game-companion/config.json`, which overrides the
//!   `config.toml` table, and applied immediately.

pub mod config;

pub use config::{CompanionConfig, FULLSCREEN_LABEL, GameDef, OnStart, OnStop, PRESETS, Preset, merge_json};

use gengfi_model::{Command, Event, GengfiError, OverlayAction, PlaybackStatus, Result, time};
use gengfi_plugin::{ExtHttpRequest, ExtHttpResponse, Extension, ExtensionContext, ExtensionManifest};
use serde::Serialize;
use std::path::Path;
use std::time::Duration;

/// Extension id (also the config table name `[extensions.game-companion]`).
pub const ID: &str = "game-companion";
/// Former id, still accepted in `extensions.enabled` and as `[extensions.deadlock]`.
pub const LEGACY_ID: &str = "deadlock";
/// File (in the extension's data directory) holding the settings saved from the GUI.
pub const OVERRIDE_FILE: &str = "config.json";
/// Largest accepted `PUT /config` body.
const MAX_CONFIG_BYTES: usize = 64 * 1024;

/// Returns lower-cased executable names of running processes.
pub type ProcessProbe = Box<dyn Fn() -> Vec<String> + Send>;
/// Returns `true` while a full-screen app owns the screen.
pub type FullscreenProbe = Box<dyn Fn() -> bool + Send>;

/// What the companion changed when the current game started.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct AppliedChanges {
    /// `(volume before, volume we set)`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume: Option<(u8, u8)>,
    /// The user changed the volume after we set it: do not restore.
    pub volume_overridden: bool,
    pub overlay_shown: bool,
    pub resumed_playback: bool,
    /// We switched the equalizer to the game preset.
    pub equalizer: bool,
}

/// The game currently detected.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ActiveGame {
    pub game: String,
    /// Unix ms at detection.
    pub since_ms: u64,
    pub applied: AppliedChanges,
}

/// Body of `GET /status`.
#[derive(Clone, Debug, Serialize)]
pub struct CompanionStatus<'a> {
    pub running: Option<&'a ActiveGame>,
    /// Seconds since the game was detected.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub running_for_secs: Option<u64>,
    /// Every watched game (enabled presets, then user games).
    pub games: Vec<GameDef>,
    pub detect_fullscreen: bool,
    pub policy: Policy<'a>,
    pub poll_secs: u64,
}

/// The start/stop policy (part of [`CompanionStatus`]).
#[derive(Clone, Debug, Serialize)]
pub struct Policy<'a> {
    pub on_start: &'a OnStart,
    pub on_stop: &'a OnStop,
}

/// One preset in [`ConfigView`].
#[derive(Clone, Debug, Serialize)]
pub struct PresetView {
    pub id: &'static str,
    pub name: &'static str,
    pub processes: &'static [&'static str],
    pub enabled: bool,
}

/// Body of `GET /config` and `PUT /config`.
#[derive(Clone, Debug, Serialize)]
pub struct ConfigView<'a> {
    pub config: &'a CompanionConfig,
    pub presets: Vec<PresetView>,
    /// Name of the game detected right now, if any.
    pub running: Option<&'a str>,
    /// `true` when settings saved from the GUI override `config.toml`.
    pub overridden: bool,
}

/// The game companion extension.
pub struct GameCompanion {
    config: CompanionConfig,
    probe: ProcessProbe,
    fullscreen: FullscreenProbe,
    active: Option<ActiveGame>,
    overridden: bool,
}

/// Former name of [`GameCompanion`].
pub type DeadlockCompanion = GameCompanion;

impl Default for GameCompanion {
    fn default() -> Self {
        Self::new()
    }
}

impl GameCompanion {
    /// Companion using the real process list and shell state (`gengfi_win`).
    pub fn new() -> Self {
        Self::with_probes(default_probe(), Box::new(|| gengfi_win::fullscreen_app_running().unwrap_or(false)))
    }

    /// Companion with an injected process probe (no full-screen detection).
    pub fn with_probe(probe: ProcessProbe) -> Self {
        Self::with_probes(probe, Box::new(|| false))
    }

    /// Companion with injected process and full-screen probes (tests).
    pub fn with_probes(probe: ProcessProbe, fullscreen: FullscreenProbe) -> Self {
        Self { config: CompanionConfig::default(), probe, fullscreen, active: None, overridden: false }
    }

    /// Factory for the built-in extension registry.
    pub fn factory() -> Box<dyn Extension> {
        Box::new(Self::new())
    }

    /// The currently detected game, if any.
    pub fn active(&self) -> Option<&ActiveGame> {
        self.active.as_ref()
    }

    /// The effective configuration.
    pub fn config(&self) -> &CompanionConfig {
        &self.config
    }

    /// What should be considered running right now.
    fn detect(&self) -> Option<String> {
        let watched = self.config.watched();
        if !watched.is_empty() {
            let running = (self.probe)();
            if let Some(game) = watched.iter().find(|g| g.matches(&running)) {
                return Some(game.name.clone());
            }
        }
        (self.config.detect_fullscreen && (self.fullscreen)()).then(|| FULLSCREEN_LABEL.to_owned())
    }

    /// Polls once and applies start/stop transitions.
    pub fn poll(&mut self, ctx: &ExtensionContext) {
        let detected = self.detect();
        match (&self.active, detected) {
            (None, Some(game)) => self.game_started(ctx, game),
            (Some(active), None) => {
                let game = active.game.clone();
                self.game_stopped(ctx, &game);
            }
            (Some(active), Some(game)) if active.game != game => {
                let old = active.game.clone();
                self.game_stopped(ctx, &old);
                self.game_started(ctx, game);
            }
            _ => {}
        }
    }

    fn game_started(&mut self, ctx: &ExtensionContext, game: String) {
        tracing::info!("game started: {game}");
        let policy = &self.config.on_start;
        let snap = ctx.snapshot();
        let mut applied = AppliedChanges::default();
        if let Some(target) = policy.target_volume(snap.volume)
            && target != snap.volume
            && ctx.dispatch(Command::SetVolume { volume: target }).is_ok()
        {
            applied.volume = Some((snap.volume, target));
        }
        if policy.show_overlay && ctx.dispatch(Command::Overlay(OverlayAction::Show)).is_ok() {
            applied.overlay_shown = true;
        }
        if let Some(preset) = &policy.equalizer
            && ctx.dispatch(Command::SetEqOverride { preset: Some(preset.clone()) }).is_ok()
        {
            applied.equalizer = true;
        }
        if policy.resume_playback
            && snap.current.is_some()
            && !snap.status.is_active()
            && ctx.dispatch(Command::Play).is_ok()
        {
            applied.resumed_playback = true;
        }
        self.active = Some(ActiveGame { game: game.clone(), since_ms: time::now_ms(), applied });
        ctx.host().emit(Event::GameState { game, running: true });
    }

    fn game_stopped(&mut self, ctx: &ExtensionContext, game: &str) {
        tracing::info!("game stopped: {game}");
        let Some(active) = self.active.take() else { return };
        let policy = &self.config.on_stop;
        let snap = ctx.snapshot();
        if policy.restore_volume
            && let Some((before, set)) = active.applied.volume
            && !active.applied.volume_overridden
            && snap.volume == set
        {
            let _ = ctx.dispatch(Command::SetVolume { volume: before });
        }
        if policy.hide_overlay && active.applied.overlay_shown {
            let _ = ctx.dispatch(Command::Overlay(OverlayAction::Hide));
        }
        if active.applied.equalizer {
            let _ = ctx.dispatch(Command::SetEqOverride { preset: None });
        }
        if policy.pause && snap.status == PlaybackStatus::Playing {
            let _ = ctx.dispatch(Command::Pause);
        }
        ctx.host().emit(Event::GameState { game: game.to_owned(), running: false });
    }

    /// Current status (for `GET /status`).
    pub fn status(&self) -> CompanionStatus<'_> {
        let now = time::now_ms();
        CompanionStatus {
            running: self.active.as_ref(),
            running_for_secs: self.active.as_ref().map(|a| now.saturating_sub(a.since_ms) / 1000),
            games: self.config.watched(),
            detect_fullscreen: self.config.detect_fullscreen,
            policy: Policy { on_start: &self.config.on_start, on_stop: &self.config.on_stop },
            poll_secs: self.config.poll_secs.max(1),
        }
    }

    /// Settings view (for `GET /config`).
    pub fn config_view(&self) -> ConfigView<'_> {
        ConfigView {
            config: &self.config,
            presets: PRESETS
                .iter()
                .map(|p| PresetView {
                    id: p.id,
                    name: p.name,
                    processes: p.processes,
                    enabled: self.config.preset_enabled(p.id),
                })
                .collect(),
            running: self.active.as_ref().map(|a| a.game.as_str()),
            overridden: self.overridden,
        }
    }

    /// Validates, saves and applies a `PUT /config` body.
    fn put_config(&mut self, ctx: &ExtensionContext, body: &[u8]) -> std::result::Result<(), String> {
        if body.len() > MAX_CONFIG_BYTES {
            return Err("The settings are too large.".into());
        }
        let mut config: CompanionConfig = serde_json::from_slice(body).map_err(|e| format!("Invalid settings: {e}"))?;
        config.sanitize();
        let json = serde_json::to_vec_pretty(&config).map_err(|e| e.to_string())?;
        gengfi_model::paths::write_atomic(&ctx.data_dir().join(OVERRIDE_FILE), &json)
            .map_err(|e| format!("Couldn't save the settings ({e}). Check that the data folder is writable."))?;
        self.config = config;
        self.overridden = true;
        self.poll(ctx);
        Ok(())
    }
}

/// A JSON error response the API clients understand (`ApiErrorBody`).
fn error_response(status: u16, message: &str) -> ExtHttpResponse {
    let mut resp = ExtHttpResponse::json(&gengfi_model::api::ApiErrorBody { error: GengfiError::invalid(message) });
    resp.status = status;
    resp
}

/// The `config.toml` table with the GUI-saved settings (if any) laid over it.
/// Returns the merged JSON and whether an override file was applied.
pub fn effective_config_json(toml_table: &serde_json::Value, data_dir: &Path) -> (serde_json::Value, bool) {
    let mut merged = if toml_table.is_null() { serde_json::json!({}) } else { toml_table.clone() };
    let saved = std::fs::read(data_dir.join(OVERRIDE_FILE)).ok().and_then(|b| {
        serde_json::from_slice::<serde_json::Value>(&b)
            .map_err(|e| tracing::warn!("game-companion: ignoring unreadable {OVERRIDE_FILE}: {e}"))
            .ok()
    });
    match saved {
        Some(patch) if patch.is_object() => {
            merge_json(&mut merged, &patch);
            (merged, true)
        }
        _ => (merged, false),
    }
}

impl Extension for GameCompanion {
    fn manifest(&self) -> ExtensionManifest {
        ExtensionManifest::new(ID, "Game companion", env!("CARGO_PKG_VERSION"))
            .description("Detects games (Deadlock, CS2, Valorant... or any fullscreen app) and switches to game mode: lower volume, overlay, pause or resume")
            .author("Geng-fi")
    }

    fn start(&mut self, ctx: &ExtensionContext) -> Result<()> {
        let (json, overridden) = effective_config_json(ctx.config(), ctx.data_dir());
        let mut config: CompanionConfig = serde_json::from_value(json)
            .map_err(|e| GengfiError::invalid(format!("invalid [extensions.{ID}] config: {e}")))?;
        config.sanitize();
        self.config = config;
        self.overridden = overridden;
        self.poll(ctx);
        Ok(())
    }

    fn on_event(&mut self, _ctx: &ExtensionContext, event: &Event) {
        let Some(active) = self.active.as_mut() else { return };
        match event {
            Event::VolumeChanged { volume, .. } => {
                if let Some((_, set)) = active.applied.volume
                    && *volume != set
                {
                    active.applied.volume_overridden = true;
                }
            }
            Event::OverlayChanged { visible: false, .. } => active.applied.overlay_shown = false,
            _ => {}
        }
    }

    fn tick_interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(self.config.poll_secs.max(1)))
    }

    fn on_tick(&mut self, ctx: &ExtensionContext) {
        self.poll(ctx);
    }

    fn on_http(&mut self, ctx: &ExtensionContext, req: &ExtHttpRequest) -> Option<ExtHttpResponse> {
        match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/status" | "/") => Some(ExtHttpResponse::json(&self.status())),
            ("GET", "/config") => Some(ExtHttpResponse::json(&self.config_view())),
            ("PUT" | "POST", "/config") => Some(match self.put_config(ctx, &req.body) {
                Ok(()) => ExtHttpResponse::json(&self.config_view()),
                Err(e) => error_response(400, &e),
            }),
            _ => None,
        }
    }

    fn stop(&mut self, ctx: &ExtensionContext) {
        // Restore what we changed if the daemon stops mid-game.
        if let Some(game) = self.active.as_ref().map(|a| a.game.clone()) {
            self.game_stopped(ctx, &game);
        }
    }
}

/// Real probe: the process list, keeping the last good list on errors so a
/// transient failure does not look like "the game exited".
fn default_probe() -> ProcessProbe {
    let last = std::sync::Mutex::new(Vec::<String>::new());
    Box::new(move || {
        let mut last = last.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        match gengfi_win::running_process_names() {
            Ok(names) => {
                *last = names;
            }
            Err(e) => tracing::debug!("process list unavailable: {e}"),
        }
        last.clone()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_plugin::Host;
    use gengfi_plugin::testing::{MockHost, sample_track};
    use std::sync::{Arc, Mutex};

    struct Fixture {
        host: Arc<MockHost>,
        ctx: ExtensionContext,
        procs: Arc<Mutex<Vec<String>>>,
        fullscreen: Arc<Mutex<bool>>,
        ext: GameCompanion,
        events: gengfi_plugin::EventReceiver,
    }

    fn fixture(config: serde_json::Value) -> Fixture {
        let host = MockHost::new();
        let events = host.subscribe();
        let _ = events.try_recv(); // initial snapshot
        let ctx = ExtensionContext::new(host.clone(), ID, config, fresh_dir());
        let procs = Arc::new(Mutex::new(vec!["explorer.exe".to_string()]));
        let fullscreen = Arc::new(Mutex::new(false));
        let (p, fs) = (procs.clone(), fullscreen.clone());
        let ext = GameCompanion::with_probes(
            Box::new(move || p.lock().unwrap().clone()),
            Box::new(move || *fs.lock().unwrap()),
        );
        Fixture { host, ctx, procs, fullscreen, ext, events }
    }

    fn eq_on() -> Command {
        Command::SetEqOverride { preset: Some("competitive".into()) }
    }

    fn eq_off() -> Command {
        Command::SetEqOverride { preset: None }
    }

    fn fresh_dir() -> std::path::PathBuf {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("gengfi-companion-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    impl Fixture {
        fn set_procs(&self, names: &[&str]) {
            *self.procs.lock().unwrap() = names.iter().map(|s| s.to_string()).collect();
        }
        fn game_events(&self) -> Vec<(String, bool)> {
            self.events
                .try_iter()
                .filter_map(|e| match e {
                    Event::GameState { game, running } => Some((game, running)),
                    _ => None,
                })
                .collect()
        }
    }

    #[test]
    fn ducks_shows_overlay_and_restores() {
        let mut f = fixture(serde_json::Value::Null);
        f.ext.start(&f.ctx).unwrap();
        assert!(f.host.take_commands().is_empty());
        assert_eq!(f.ext.tick_interval(), Some(Duration::from_secs(3)));

        f.set_procs(&["explorer.exe", "deadlock.exe"]);
        f.ext.on_tick(&f.ctx);
        assert_eq!(
            f.host.take_commands(),
            vec![Command::SetVolume { volume: 49 }, Command::Overlay(OverlayAction::Show), eq_on()]
        );
        assert_eq!(f.game_events(), vec![("Deadlock".to_string(), true)]);
        // Still running: nothing new.
        f.ext.on_tick(&f.ctx);
        assert!(f.host.take_commands().is_empty());

        f.set_procs(&["explorer.exe"]);
        f.ext.on_tick(&f.ctx);
        assert_eq!(
            f.host.take_commands(),
            vec![Command::SetVolume { volume: 70 }, Command::Overlay(OverlayAction::Hide), eq_off()]
        );
        assert_eq!(f.game_events(), vec![("Deadlock".to_string(), false)]);
        assert!(f.ext.active().is_none());
    }

    #[test]
    fn user_volume_change_is_not_overwritten() {
        let mut f = fixture(serde_json::Value::Null);
        f.set_procs(&["deadlock.exe"]);
        f.ext.start(&f.ctx).unwrap();
        f.host.take_commands();
        // The user turns the volume up during the match.
        f.host.dispatch(Command::SetVolume { volume: 80 }).unwrap();
        f.ext.on_event(&f.ctx, &Event::VolumeChanged { volume: 80, muted: false });
        f.host.take_commands();
        f.set_procs(&[]);
        f.ext.on_tick(&f.ctx);
        assert_eq!(f.host.take_commands(), vec![Command::Overlay(OverlayAction::Hide), eq_off()]);
        assert_eq!(f.host.snapshot().volume, 80);
    }

    #[test]
    fn custom_games_and_playback_policy() {
        let mut f = fixture(serde_json::json!({
            "detect_known_games": false,
            "games": [{"name": "Roblox", "processes": ["RobloxPlayerBeta"]}],
            "on_start": {"volume": 20, "show_overlay": false, "resume_playback": true},
            "on_stop": {"restore_volume": false, "pause": true},
            "poll_secs": 5
        }));
        {
            let mut s = f.host.snapshot.lock();
            s.current =
                Some(gengfi_model::QueueItem { id: 1, track: sample_track("aaaaaaaaaaa", "T", "A"), origin: None });
            s.status = PlaybackStatus::Paused;
        }
        f.ext.start(&f.ctx).unwrap();
        assert_eq!(f.ext.tick_interval(), Some(Duration::from_secs(5)));
        f.set_procs(&["deadlock.exe"]);
        f.ext.on_tick(&f.ctx);
        assert!(f.host.take_commands().is_empty(), "deadlock is not watched in this config");
        f.set_procs(&["robloxplayerbeta.exe"]);
        f.ext.on_tick(&f.ctx);
        assert_eq!(f.host.take_commands(), vec![Command::SetVolume { volume: 20 }, eq_on(), Command::Play]);
        f.set_procs(&[]);
        f.ext.on_tick(&f.ctx);
        assert_eq!(f.host.take_commands(), vec![eq_off(), Command::Pause]);
        assert_eq!(f.game_events(), vec![("Roblox".to_string(), true), ("Roblox".to_string(), false)]);
    }

    #[test]
    fn status_endpoint_and_stop_restores() {
        let mut f = fixture(serde_json::Value::Null);
        f.set_procs(&["deadlock.exe"]);
        f.ext.start(&f.ctx).unwrap();
        let req = ExtHttpRequest { method: "GET".into(), path: "/status".into(), ..Default::default() };
        let resp = f.ext.on_http(&f.ctx, &req).unwrap();
        assert_eq!(resp.status, 200);
        let v: serde_json::Value = serde_json::from_slice(&resp.body).unwrap();
        assert_eq!(v["running"]["game"], "Deadlock");
        assert_eq!(v["running"]["applied"]["volume"], serde_json::json!([70, 49]));
        assert_eq!(v["policy"]["on_start"]["duck_percent"], 30);
        assert_eq!(v["games"][0]["processes"][0], "deadlock.exe");
        let missing = ExtHttpRequest { method: "POST".into(), path: "/status".into(), ..Default::default() };
        assert!(f.ext.on_http(&f.ctx, &missing).is_none());

        f.host.take_commands();
        f.ext.stop(&f.ctx);
        assert_eq!(
            f.host.take_commands(),
            vec![Command::SetVolume { volume: 70 }, Command::Overlay(OverlayAction::Hide), eq_off()]
        );
    }

    #[test]
    fn manual_overlay_hide_is_respected() {
        let mut f = fixture(serde_json::Value::Null);
        f.set_procs(&["deadlock.exe"]);
        f.ext.start(&f.ctx).unwrap();
        f.ext.on_event(&f.ctx, &Event::OverlayChanged { visible: false, interactive: false });
        f.host.take_commands();
        f.set_procs(&[]);
        f.ext.on_tick(&f.ctx);
        assert_eq!(f.host.take_commands(), vec![Command::SetVolume { volume: 70 }, eq_off()]);
    }

    #[test]
    fn invalid_config_fails_start() {
        let mut f = fixture(serde_json::json!({"games": "nope"}));
        assert!(f.ext.start(&f.ctx).is_err());
    }

    fn http(f: &mut Fixture, method: &str, path: &str, body: serde_json::Value) -> (u16, serde_json::Value) {
        let req = ExtHttpRequest {
            method: method.into(),
            path: path.into(),
            body: serde_json::to_vec(&body).unwrap(),
            ..Default::default()
        };
        let resp = f.ext.on_http(&f.ctx, &req).expect("route exists");
        (resp.status, serde_json::from_slice(&resp.body).unwrap())
    }

    #[test]
    fn known_presets_are_detected() {
        let mut f = fixture(serde_json::Value::Null);
        f.ext.start(&f.ctx).unwrap();
        f.set_procs(&["explorer.exe", "valorant-win64-shipping.exe"]);
        f.ext.on_tick(&f.ctx);
        assert_eq!(f.game_events(), vec![("Valorant".to_string(), true)]);
        // Switching games stops the first and starts the second.
        f.set_procs(&["r5apex_dx12.exe"]);
        f.ext.on_tick(&f.ctx);
        assert_eq!(f.game_events(), vec![("Valorant".to_string(), false), ("Apex Legends".to_string(), true)]);
    }

    #[test]
    fn fullscreen_mode_uses_the_injected_probe() {
        let mut f = fixture(serde_json::Value::Null);
        f.ext.start(&f.ctx).unwrap();
        *f.fullscreen.lock().unwrap() = true;
        f.ext.on_tick(&f.ctx);
        assert!(f.game_events().is_empty(), "fullscreen detection is off by default");

        let mut f = fixture(serde_json::json!({"detect_fullscreen": true, "detect_known_games": false}));
        f.ext.start(&f.ctx).unwrap();
        f.host.take_commands();
        *f.fullscreen.lock().unwrap() = true;
        f.ext.on_tick(&f.ctx);
        assert_eq!(f.game_events(), vec![(FULLSCREEN_LABEL.to_string(), true)]);
        assert_eq!(
            f.host.take_commands(),
            vec![Command::SetVolume { volume: 49 }, Command::Overlay(OverlayAction::Show), eq_on()]
        );
        // A known game wins over the generic label.
        f.ext.config.detect_known_games = true;
        f.set_procs(&["cs2.exe"]);
        f.ext.on_tick(&f.ctx);
        assert_eq!(
            f.game_events(),
            vec![(FULLSCREEN_LABEL.to_string(), false), ("Counter-Strike 2".to_string(), true)]
        );
        f.set_procs(&[]);
        *f.fullscreen.lock().unwrap() = false;
        f.ext.on_tick(&f.ctx);
        assert_eq!(f.game_events(), vec![("Counter-Strike 2".to_string(), false)]);
    }

    #[test]
    fn config_routes_persist_and_override_the_toml_table() {
        let mut f = fixture(serde_json::json!({"on_start": {"duck_percent": 40}, "poll_secs": 7}));
        f.ext.start(&f.ctx).unwrap();
        let (status, view) = http(&mut f, "GET", "/config", serde_json::Value::Null);
        assert_eq!(status, 200);
        assert_eq!(view["config"]["on_start"]["duck_percent"], 40);
        assert_eq!(view["overridden"], false);
        assert_eq!(view["presets"].as_array().unwrap().len(), PRESETS.len());
        assert_eq!(view["presets"][0]["id"], "deadlock");
        assert_eq!(view["presets"][0]["enabled"], true);

        let mut config = view["config"].clone();
        config["on_start"]["duck_percent"] = serde_json::json!(60);
        config["on_start"]["show_overlay"] = serde_json::json!(false);
        config["disabled_presets"] = serde_json::json!(["deadlock"]);
        config["games"] = serde_json::json!([{"name": "My game", "processes": ["mygame.exe"]}]);
        let (status, saved) = http(&mut f, "PUT", "/config", config);
        assert_eq!(status, 200);
        assert_eq!(saved["overridden"], true);
        assert_eq!(saved["presets"][0]["enabled"], false);
        assert!(f.ctx.data_dir().join(OVERRIDE_FILE).is_file());

        // Applied live: deadlock is ignored, the custom game is watched.
        f.set_procs(&["deadlock.exe"]);
        f.ext.on_tick(&f.ctx);
        assert!(f.game_events().is_empty());
        f.set_procs(&["mygame.exe"]);
        f.ext.on_tick(&f.ctx);
        assert_eq!(f.game_events(), vec![("My game".to_string(), true)]);

        // A restart (same data dir, same toml table) keeps the saved settings.
        let mut again = GameCompanion::with_probe(Box::new(Vec::new));
        again.start(&f.ctx).unwrap();
        assert_eq!(again.config().on_start.duck_percent, Some(60));
        assert!(!again.config().on_start.show_overlay);
        assert_eq!(again.config().poll_secs, 7, "toml values not saved by the GUI survive");

        let (status, err) = http(&mut f, "PUT", "/config", serde_json::json!({"games": "nope"}));
        assert_eq!(status, 400);
        assert!(err["error"]["message"].as_str().unwrap().contains("Invalid settings"), "{err}");
        let _ = std::fs::remove_dir_all(f.ctx.data_dir());
    }

    #[test]
    fn legacy_id_and_name() {
        assert_eq!(ID, "game-companion");
        assert_eq!(LEGACY_ID, "deadlock");
        let ext = GameCompanion::with_probe(Box::new(Vec::new));
        assert_eq!(ext.manifest().name, "Game companion");
    }
}
