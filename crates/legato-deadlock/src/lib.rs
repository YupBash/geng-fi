//! # legato-deadlock — game companion
//!
//! [`DeadlockCompanion`] is a Legato extension (id `deadlock`) that notices when
//! a watched game (Valve's Deadlock by default, any executable by config) starts
//! or stops, and applies a "game mode" policy: duck or set the volume, show the
//! in-game overlay, optionally resume or pause playback. Everything it changed
//! is restored when the game exits, unless the user changed it meanwhile.
//!
//! ## Why it is anti-cheat safe
//! Detection only lists process **names** with a ToolHelp snapshot (the same
//! information Task Manager shows). The companion never opens the game process,
//! never reads its memory, never injects code and never hooks input. Deadlock
//! has no Game State Integration, so nothing else is needed. The overlay is a
//! separate window owned by Legato (see `legato-win::overlay`).
//!
//! HTTP: `GET /api/v1/ext/deadlock/status` returns [`CompanionStatus`] as JSON.

pub mod config;

pub use config::{CompanionConfig, GameDef, OnStart, OnStop};

use legato_model::{Command, Event, OverlayAction, PlaybackStatus, Result, time};
use legato_plugin::{ExtHttpRequest, ExtHttpResponse, Extension, ExtensionContext, ExtensionManifest};
use serde::Serialize;
use std::time::Duration;

/// Extension id (also the config table name `[extensions.deadlock]`).
pub const ID: &str = "deadlock";

/// Returns lower-cased executable names of running processes.
pub type ProcessProbe = Box<dyn Fn() -> Vec<String> + Send>;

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
    pub games: &'a [GameDef],
    pub policy: Policy<'a>,
    pub poll_secs: u64,
}

/// The start/stop policy (part of [`CompanionStatus`]).
#[derive(Clone, Debug, Serialize)]
pub struct Policy<'a> {
    pub on_start: &'a OnStart,
    pub on_stop: &'a OnStop,
}

/// The game companion extension.
pub struct DeadlockCompanion {
    config: CompanionConfig,
    probe: ProcessProbe,
    active: Option<ActiveGame>,
}

impl Default for DeadlockCompanion {
    fn default() -> Self {
        Self::new()
    }
}

impl DeadlockCompanion {
    /// Companion using the real process list (`legato_win::running_process_names`).
    pub fn new() -> Self {
        Self::with_probe(default_probe())
    }

    /// Companion with an injected process probe (tests, other platforms).
    pub fn with_probe(probe: ProcessProbe) -> Self {
        Self { config: CompanionConfig::default(), probe, active: None }
    }

    /// Factory for the built-in extension registry.
    pub fn factory() -> Box<dyn Extension> {
        Box::new(Self::new())
    }

    /// The currently detected game, if any.
    pub fn active(&self) -> Option<&ActiveGame> {
        self.active.as_ref()
    }

    /// Polls the process list once and applies start/stop transitions.
    pub fn poll(&mut self, ctx: &ExtensionContext) {
        let running = (self.probe)();
        let detected = self.config.games.iter().find(|g| g.matches(&running)).map(|g| g.name.clone());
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
            games: &self.config.games,
            policy: Policy { on_start: &self.config.on_start, on_stop: &self.config.on_stop },
            poll_secs: self.config.poll_secs.max(1),
        }
    }
}

impl Extension for DeadlockCompanion {
    fn manifest(&self) -> ExtensionManifest {
        ExtensionManifest::new(ID, "Game companion", env!("CARGO_PKG_VERSION"))
            .description("Detects Deadlock (or other configured games) and applies a game-mode policy: volume, overlay, playback")
            .author("Legato")
    }

    fn start(&mut self, ctx: &ExtensionContext) -> Result<()> {
        self.config = ctx.config_as::<CompanionConfig>()?;
        self.config.games.retain(|g| !g.name.trim().is_empty() && !g.processes.is_empty());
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

    fn on_http(&mut self, _ctx: &ExtensionContext, req: &ExtHttpRequest) -> Option<ExtHttpResponse> {
        match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/status" | "/") => Some(ExtHttpResponse::json(&self.status())),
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
        match legato_win::running_process_names() {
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
    use legato_plugin::Host;
    use legato_plugin::testing::{MockHost, sample_track};
    use std::sync::{Arc, Mutex};

    struct Fixture {
        host: Arc<MockHost>,
        ctx: ExtensionContext,
        procs: Arc<Mutex<Vec<String>>>,
        ext: DeadlockCompanion,
        events: legato_plugin::EventReceiver,
    }

    fn fixture(config: serde_json::Value) -> Fixture {
        let host = MockHost::new();
        let events = host.subscribe();
        let _ = events.try_recv(); // initial snapshot
        let ctx = ExtensionContext::new(host.clone(), ID, config, std::env::temp_dir());
        let procs = Arc::new(Mutex::new(vec!["explorer.exe".to_string()]));
        let p = procs.clone();
        let ext = DeadlockCompanion::with_probe(Box::new(move || p.lock().unwrap().clone()));
        Fixture { host, ctx, procs, ext, events }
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
            vec![Command::SetVolume { volume: 49 }, Command::Overlay(OverlayAction::Show)]
        );
        assert_eq!(f.game_events(), vec![("Deadlock".to_string(), true)]);
        // Still running: nothing new.
        f.ext.on_tick(&f.ctx);
        assert!(f.host.take_commands().is_empty());

        f.set_procs(&["explorer.exe"]);
        f.ext.on_tick(&f.ctx);
        assert_eq!(
            f.host.take_commands(),
            vec![Command::SetVolume { volume: 70 }, Command::Overlay(OverlayAction::Hide)]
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
        assert_eq!(f.host.take_commands(), vec![Command::Overlay(OverlayAction::Hide)]);
        assert_eq!(f.host.snapshot().volume, 80);
    }

    #[test]
    fn custom_games_and_playback_policy() {
        let mut f = fixture(serde_json::json!({
            "games": [{"name": "Roblox", "processes": ["RobloxPlayerBeta"]}],
            "on_start": {"volume": 20, "show_overlay": false, "resume_playback": true},
            "on_stop": {"restore_volume": false, "pause": true},
            "poll_secs": 5
        }));
        {
            let mut s = f.host.snapshot.lock();
            s.current = Some(legato_model::QueueItem { id: 1, track: sample_track("aaaaaaaaaaa", "T", "A"), origin: None });
            s.status = PlaybackStatus::Paused;
        }
        f.ext.start(&f.ctx).unwrap();
        assert_eq!(f.ext.tick_interval(), Some(Duration::from_secs(5)));
        f.set_procs(&["deadlock.exe"]);
        f.ext.on_tick(&f.ctx);
        assert!(f.host.take_commands().is_empty(), "deadlock is not watched in this config");
        f.set_procs(&["robloxplayerbeta.exe"]);
        f.ext.on_tick(&f.ctx);
        assert_eq!(f.host.take_commands(), vec![Command::SetVolume { volume: 20 }, Command::Play]);
        f.set_procs(&[]);
        f.ext.on_tick(&f.ctx);
        assert_eq!(f.host.take_commands(), vec![Command::Pause]);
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
            vec![Command::SetVolume { volume: 70 }, Command::Overlay(OverlayAction::Hide)]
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
        assert_eq!(f.host.take_commands(), vec![Command::SetVolume { volume: 70 }]);
    }

    #[test]
    fn invalid_config_fails_start() {
        let mut f = fixture(serde_json::json!({"games": "nope"}));
        assert!(f.ext.start(&f.ctx).is_err());
    }
}
