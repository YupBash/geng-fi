//! # gengfi-deadlock: the Game companion
//!
//! [`GameCompanion`] is a Geng-fi extension (id `game-companion`, formerly
//! `deadlock`) that notices when a game starts or stops and applies a "game
//! mode" policy: duck or set the volume, show the in-game overlay, use a game
//! equalizer preset (unless the user's own equalizer is on), optionally resume
//! or pause playback. Everything it changed is restored when the game exits,
//! unless the user changed it meanwhile.
//!
//! While game mode or a match has lowered the volume, the user's own volume is
//! kept in `<data>/extensions/game-companion/volume_restore.json`: if the
//! service is killed or crashes before restoring it, the next start puts it
//! back (unless the user picked another volume meanwhile).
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
//!   `config.toml` table, and applied immediately;
//! * `POST /gsi`: Game State Integration posts from CS2 / Dota 2 (see [`gsi`]),
//!   served by the API without its token and accepted only with the GSI
//!   secret (`<data>/extensions/game-companion/gsi_secret`) as `auth.token`;
//! * `GET /gsi`: [`GsiStatus`]; `PUT /gsi/install` and `PUT /gsi/uninstall`
//!   with `{"game": "cs2" | "dota2"}` write or remove Geng-fi's cfg in the game.
//!
//! ## Match-aware volume
//! With the GSI cfg installed, CS2 and Dota 2 tell Geng-fi when a round is
//! live (or your hero alive): the music goes down by `match_volume.duck_percent`
//! and comes back during buy time, when you die, on pauses and between rounds.
//! Moving the volume yourself during the action hands control back to you
//! until the match ends; moving it outside the action sets the new level.
//!
//! League of Legends needs nothing installed: while it runs, the companion
//! reads Riot's official Live Client Data API (see [`live`]) and the music
//! comes back while you wait to respawn and once the nexus has fallen.
//!
//! Rocket League reports its matches through its official Stats API once
//! `PUT /rocket-league/setup` has turned it on in the game's
//! `TAStatsAPI.ini` (see [`rocket`]; `GET /rocket-league` for the state,
//! `PUT /rocket-league/undo` to put the file back): the music comes back
//! during goal replays, pauses and after the match.
//!
//! ## Voice chat
//! With `voice.enabled`, a polling thread watches the output level of
//! Discord, TeamSpeak and Mumble and lowers only the music while someone
//! talks (see [`voice`]); `GET /status` tells who is talking.

pub mod config;
pub mod gsi;
pub mod live;
pub mod rocket;
pub mod voice;

pub use config::{
    CompanionConfig, FULLSCREEN_LABEL, GameDef, MatchVolumeConfig, OnStart, OnStop, PRESETS, Preset, VoiceConfig,
    merge_json,
};
pub use gsi::{GsiGame, Moment};
pub use live::LiveProbe;
pub use voice::{MeterFactory, VoiceStatus};

use gengfi_model::paths::{RuntimeInfo, write_atomic};
use gengfi_model::{Command, Event, GengfiError, OverlayAction, PlaybackStatus, Result, time};
use gengfi_plugin::{ExtHttpRequest, ExtHttpResponse, Extension, ExtensionContext, ExtensionManifest};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Extension id (also the config table name `[extensions.game-companion]`).
pub const ID: &str = "game-companion";
/// Former id, still accepted in `extensions.enabled` and as `[extensions.deadlock]`.
pub const LEGACY_ID: &str = "deadlock";
/// File (in the extension's data directory) holding the settings saved from the GUI.
pub const OVERRIDE_FILE: &str = "config.json";
/// Largest accepted `PUT /config` body.
const MAX_CONFIG_BYTES: usize = 64 * 1024;
/// Largest accepted GSI post.
const MAX_GSI_BYTES: usize = 256 * 1024;
/// No post from the game for this long ends the match (the heartbeat is 10 s).
const GSI_TIMEOUT: Duration = Duration::from_secs(30);
/// File (in the data directory) listing the GSI cfg files Geng-fi installed.
pub const GSI_INSTALLED_FILE: &str = "gsi_installed.json";
/// File (in the data directory) holding the secret games send back with
/// their posts. Only good for posting game states, unlike the API token.
pub const GSI_SECRET_FILE: &str = "gsi_secret";
/// Random bytes in the GSI secret (written as hex).
const GSI_SECRET_BYTES: usize = 32;
/// Period of [`Extension::on_tick`]: match news is applied this fast.
pub const TICK: Duration = Duration::from_millis(250);
/// How often League's Live Client Data API is read while League runs.
const LIVE_EVERY: Duration = Duration::from_secs(1);
/// File (in the data directory) with the Rocket League files changed by
/// `PUT /rocket-league/setup`, for the undo.
pub const ROCKET_BACKUP_FILE: &str = "rocket_league_backup.json";
/// File (in the data directory) holding the volume to put back after a crash.
pub const RESTORE_FILE: &str = "volume_restore.json";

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
    /// A relaxed game: game mode left the volume and equalizer alone.
    pub chill: bool,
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
    /// Voice-chat ducking: listening, and who is talking.
    pub voice: VoiceStatus,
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
    /// A relaxed game (see [`Preset::chill`]).
    pub chill: bool,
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

/// A game whose match drives the music: through Valve Game State Integration
/// (CS2, Dota 2) or Riot's Live Client Data API (League of Legends).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchGame {
    Cs2,
    Dota2,
    League,
    RocketLeague,
}

impl MatchGame {
    pub fn id(self) -> &'static str {
        match self {
            MatchGame::Cs2 => GsiGame::Cs2.id(),
            MatchGame::Dota2 => GsiGame::Dota2.id(),
            MatchGame::League => "league",
            MatchGame::RocketLeague => "rocket-league",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            MatchGame::Cs2 => GsiGame::Cs2.name(),
            MatchGame::Dota2 => GsiGame::Dota2.name(),
            MatchGame::League => live::GAME_NAME,
            MatchGame::RocketLeague => rocket::GAME_NAME,
        }
    }
}

impl From<GsiGame> for MatchGame {
    fn from(game: GsiGame) -> Self {
        match game {
            GsiGame::Cs2 => MatchGame::Cs2,
            GsiGame::Dota2 => MatchGame::Dota2,
        }
    }
}

/// The music volume while a match-aware game (GSI or League) runs.
#[derive(Clone, Debug, Serialize)]
pub struct MatchState {
    pub game: MatchGame,
    pub moment: Moment,
    /// Volume outside the action (restored on calm moments).
    pub calm_volume: u8,
    /// The user moved the volume during the action: hands off until the end.
    pub overridden: bool,
    /// Volumes we set in the last [`ECHO_WINDOW`] (their `VolumeChanged`
    /// events are ours; the same volume set by the user later is not).
    #[serde(skip)]
    ours: Vec<(u8, Instant)>,
    #[serde(skip)]
    last_post: Instant,
}

/// How long a `VolumeChanged` event equal to a volume we set counts as ours.
const ECHO_WINDOW: Duration = Duration::from_secs(3);

impl MatchState {
    fn is_ours(&self, volume: u8) -> bool {
        self.ours.iter().any(|(v, at)| *v == volume && at.elapsed() < ECHO_WINDOW)
    }

    fn remember(&mut self, volume: u8) {
        self.ours.retain(|(_, at)| at.elapsed() < ECHO_WINDOW);
        self.ours.push((volume, Instant::now()));
    }
}

/// The last match news received (a GSI post or a League API read).
#[derive(Clone, Copy, Debug, Serialize)]
pub struct GsiLast {
    pub game: MatchGame,
    /// Display name of `game`.
    pub name: &'static str,
    pub moment: Moment,
    /// Unix ms.
    pub at_ms: u64,
}

/// One game in [`GsiStatus`].
#[derive(Clone, Debug, Serialize)]
pub struct GsiGameStatus {
    pub id: &'static str,
    pub name: &'static str,
    /// Found in a Steam library on this PC.
    pub found: bool,
    /// Geng-fi's cfg is in the game folder.
    pub installed: bool,
    /// Path of the cfg (installed) or where it would go (found).
    pub cfg_path: Option<String>,
    /// The game must be started with this launch option (Dota 2).
    pub launch_option: Option<&'static str>,
}

/// Body of `GET /gsi`.
#[derive(Clone, Debug, Serialize)]
pub struct GsiStatus<'a> {
    pub config: &'a MatchVolumeConfig,
    pub games: Vec<GsiGameStatus>,
    pub last: Option<GsiLast>,
    /// Seconds since the last post.
    pub last_secs_ago: Option<u64>,
    #[serde(rename = "match")]
    pub matched: Option<&'a MatchState>,
}

/// One Rocket League install in [`RocketStatus`].
#[derive(Clone, Debug, Serialize)]
pub struct RocketInstall {
    /// The settings file the game reads.
    pub ini_path: String,
    /// The Stats API is on in it.
    pub ready: bool,
}

/// Body of `GET /rocket-league`.
#[derive(Clone, Debug, Serialize)]
pub struct RocketStatus {
    /// Installs found (Steam libraries, Epic Games launcher).
    pub installs: Vec<RocketInstall>,
    /// Found, and the API is on in every install.
    pub ready: bool,
    /// `PUT /rocket-league/undo` has files to put back.
    pub can_undo: bool,
    /// The reader, while the game runs.
    pub link: Option<rocket::LinkStatus>,
}

/// What a crash must not lose: the volume game mode or a match would put
/// back, saved in [`RESTORE_FILE`] while it differs from the user's own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct PendingRestore {
    /// The user's volume, to put back.
    volume: u8,
    /// Volumes the companion set meanwhile. The engine saves the volume every
    /// few seconds, so after a crash it restores one of these; any other value
    /// was chosen by the user and stays.
    ours: Vec<u8>,
}

/// The game companion extension.
pub struct GameCompanion {
    config: CompanionConfig,
    probe: ProcessProbe,
    fullscreen: FullscreenProbe,
    active: Option<ActiveGame>,
    overridden: bool,
    matched: Option<MatchState>,
    gsi_last: Option<GsiLast>,
    /// Installed cfg files were checked against the current API address.
    gsi_refreshed: bool,
    /// The GSI secret, once read or made.
    gsi_secret: Option<String>,
    /// Steam folder override (tests).
    steam_root: Option<PathBuf>,
    /// Reads League's Live Client Data API.
    live: LiveProbe,
    /// What [`RESTORE_FILE`] holds (as last written by this run).
    saved_restore: Option<PendingRestore>,
    /// The volume put back at start after a crash: the engine applies it a
    /// moment later, so it stands for the snapshot's until then.
    restored: Option<u8>,
    /// The volume put back at start, so its `VolumeChanged` is not taken for
    /// the user's.
    restore_echo: Option<(u8, Instant)>,
    /// Creates the voice apps' level meter (on the polling thread).
    meter: MeterFactory,
    /// Voice-chat polling thread, while `voice.enabled`.
    voice: Option<voice::VoiceWatch>,
    /// Rocket League Stats API reader, while the game runs.
    rocket: Option<rocket::RocketWatch>,
    /// Epic Games manifest folder override (tests).
    epic_dir: Option<PathBuf>,
    /// When the process list is due again (every `poll_secs`).
    next_poll: Option<Instant>,
    /// When League's API is due again (every [`LIVE_EVERY`]).
    next_live: Option<Instant>,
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
            .with_live_probe(live::default_probe())
    }

    /// Replaces the League Live Client Data probe (tests).
    pub fn with_live_probe(mut self, live: LiveProbe) -> Self {
        self.live = live;
        self
    }

    /// Replaces the voice apps' level meter (tests).
    pub fn with_meter(mut self, meter: MeterFactory) -> Self {
        self.meter = meter;
        self
    }

    /// Companion with an injected process probe (no full-screen detection).
    pub fn with_probe(probe: ProcessProbe) -> Self {
        Self::with_probes(probe, Box::new(|| false))
    }

    /// Companion with injected process and full-screen probes (tests).
    pub fn with_probes(probe: ProcessProbe, fullscreen: FullscreenProbe) -> Self {
        Self {
            config: CompanionConfig::default(),
            probe,
            fullscreen,
            active: None,
            overridden: false,
            matched: None,
            gsi_last: None,
            gsi_refreshed: false,
            gsi_secret: None,
            steam_root: None,
            live: Box::new(|| None),
            saved_restore: None,
            restored: None,
            restore_echo: None,
            meter: voice::default_meter(),
            voice: None,
            rocket: None,
            epic_dir: None,
            next_poll: None,
            next_live: None,
        }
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
        let chill = self.config.leaves_music_alone(&game);
        let keep_music = OnStart { volume: None, duck_percent: None, equalizer: None, ..self.config.on_start.clone() };
        let policy = if chill { &keep_music } else { &self.config.on_start };
        let mut snap = ctx.snapshot();
        if let Some(volume) = self.restored {
            snap.volume = volume;
        }
        let mut applied = AppliedChanges::default();
        // A match is already running (game detected late, "any fullscreen app"
        // after an alt-tab, a game enabled mid-match): game mode lowers its calm
        // level and the action follows, and the change is remembered as ours so
        // it is not taken for the user's.
        let running_match = self.matched.as_mut().filter(|m| !m.overridden);
        let base = running_match.as_ref().map_or(snap.volume, |m| m.calm_volume);
        if let Some(target) = policy.target_volume(base)
            && target != base
        {
            match running_match {
                Some(m) => {
                    m.calm_volume = target;
                    let now = match m.moment {
                        Moment::Action => self.config.match_volume.action_volume(target),
                        _ => target,
                    };
                    if now == snap.volume || ctx.dispatch(Command::SetVolume { volume: now }).is_ok() {
                        m.remember(now);
                        applied.volume = Some((base, target));
                    }
                }
                None => {
                    if ctx.dispatch(Command::SetVolume { volume: target }).is_ok() {
                        applied.volume = Some((base, target));
                    }
                }
            }
        }
        if policy.show_overlay && ctx.dispatch(Command::Overlay(OverlayAction::Show)).is_ok() {
            applied.overlay_shown = true;
        }
        if let Some(preset) = policy.game_equalizer(&snap.settings.equalizer)
            && ctx.dispatch(Command::SetEqOverride { preset: Some(preset.to_owned()) }).is_ok()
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
        self.active = Some(ActiveGame { game: game.clone(), chill, since_ms: time::now_ms(), applied });
        ctx.host().emit(Event::GameState { game, running: true });
    }

    fn game_stopped(&mut self, ctx: &ExtensionContext, game: &str) {
        tracing::info!("game stopped: {game}");
        let Some(active) = self.active.take() else { return };
        let matched = self.matched.take();
        let policy = &self.config.on_stop;
        let snap = ctx.snapshot();
        // During a match the game-mode volume is the one outside the action.
        let current = match &matched {
            Some(m) if !m.overridden => m.calm_volume,
            _ => snap.volume,
        };
        let mut restored = false;
        if policy.restore_volume
            && let Some((before, set)) = active.applied.volume
            && !active.applied.volume_overridden
            && current == set
        {
            restored = ctx.dispatch(Command::SetVolume { volume: before }).is_ok();
        }
        if !restored
            && let Some(m) = matched
            && !m.overridden
            && m.moment == Moment::Action
        {
            let _ = ctx.dispatch(Command::SetVolume { volume: m.calm_volume });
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

    /// The volume to put back if the service stopped right now without
    /// [`Extension::stop`] (a crash or a kill), or `None` when the volume is
    /// the user's own.
    fn pending_restore(&self) -> Option<PendingRestore> {
        let mut volume = None;
        let mut ours = Vec::new();
        if let Some(active) = &self.active
            && let Some((before, set)) = active.applied.volume
            && !active.applied.volume_overridden
            && self.config.on_stop.restore_volume
        {
            volume = Some(before);
            ours.push(set);
        }
        if let Some(m) = self.matched.as_ref().filter(|m| !m.overridden) {
            volume.get_or_insert(m.calm_volume);
            ours.extend([m.calm_volume, self.config.match_volume.action_volume(m.calm_volume)]);
        }
        let volume = volume?;
        ours.retain(|v| *v != volume);
        ours.sort_unstable();
        ours.dedup();
        (!ours.is_empty()).then_some(PendingRestore { volume, ours })
    }

    /// Keeps [`RESTORE_FILE`] in step with [`Self::pending_restore`]: written
    /// when game mode or a match changes the volume, deleted once it is back.
    fn save_restore(&mut self, ctx: &ExtensionContext) {
        let pending = self.pending_restore();
        if pending == self.saved_restore {
            return;
        }
        let path = ctx.data_dir().join(RESTORE_FILE);
        let saved = match &pending {
            Some(p) => serde_json::to_vec(p).map_err(GengfiError::from).and_then(|json| write_atomic(&path, &json)),
            None => match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
                _ => Ok(()),
            },
        };
        match saved {
            Ok(()) => self.saved_restore = pending,
            Err(e) => tracing::warn!("game-companion: can't update {RESTORE_FILE}: {e}"),
        }
    }

    /// At start: the previous run ended without restoring the volume (crash,
    /// kill, power cut). Puts the user's volume back unless it was changed
    /// since, i.e. unless the volume now is not one the companion had set.
    fn restore_after_crash(&mut self, ctx: &ExtensionContext) {
        let path = ctx.data_dir().join(RESTORE_FILE);
        let Ok(bytes) = std::fs::read(&path) else { return };
        let _ = std::fs::remove_file(&path);
        let Ok(pending) = serde_json::from_slice::<PendingRestore>(&bytes) else { return };
        let now = ctx.snapshot().volume;
        if now != pending.volume
            && pending.ours.contains(&now)
            && ctx.dispatch(Command::SetVolume { volume: pending.volume }).is_ok()
        {
            tracing::info!("game-companion: volume back to {} after an unexpected stop", pending.volume);
            self.restored = Some(pending.volume);
            self.restore_echo = Some((pending.volume, Instant::now()));
        }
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
            voice: self.voice.as_ref().map(voice::VoiceWatch::status).unwrap_or_default(),
        }
    }

    /// Starts, updates or stops the voice-chat polling thread to match the
    /// settings.
    fn apply_voice(&mut self, ctx: &ExtensionContext) {
        let config = &self.config.voice;
        match (&self.voice, config.enabled) {
            (Some(watch), true) => watch.set_config(config.clone()),
            (None, true) => match voice::VoiceWatch::start(ctx.host().clone(), config.clone(), self.meter.clone()) {
                Ok(watch) => self.voice = Some(watch),
                Err(e) => tracing::warn!("voice chat: cannot start listening: {e}"),
            },
            (Some(_), false) => {
                if let Some(watch) = self.voice.take() {
                    watch.stop();
                }
            }
            (None, false) => {}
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
                    chill: p.chill,
                })
                .collect(),
            running: self.active.as_ref().map(|a| a.game.as_str()),
            overridden: self.overridden,
        }
    }

    /// The music volume of the running GSI match, if any.
    pub fn match_state(&self) -> Option<&MatchState> {
        self.matched.as_ref()
    }

    /// Handles a GSI post from a game.
    fn on_gsi_post(&mut self, ctx: &ExtensionContext, body: &[u8]) -> ExtHttpResponse {
        if body.len() > MAX_GSI_BYTES {
            return error_response(413, "GSI payload too large");
        }
        let Ok(payload) = serde_json::from_slice::<serde_json::Value>(body) else {
            return error_response(400, "invalid GSI payload");
        };
        // No secret yet means no cfg was ever written: nothing to accept.
        if self.gsi_secret.is_none() {
            self.gsi_secret = load_gsi_secret(ctx.data_dir());
        }
        if !self.gsi_secret.as_deref().is_some_and(|secret| gsi::auth_ok(&payload, secret)) {
            return error_response(401, "missing or wrong GSI key");
        }
        if let Some((game, moment)) = gsi::parse(&payload) {
            self.match_news(ctx, game.into(), moment);
        }
        ExtHttpResponse::no_content()
    }

    /// Records news about a match and applies it to the music.
    fn match_news(&mut self, ctx: &ExtensionContext, game: MatchGame, moment: Moment) {
        if self.gsi_last.is_none_or(|l| l.game != game || l.moment != moment) {
            tracing::debug!("match: {} {moment:?}", game.name());
        }
        self.gsi_last = Some(GsiLast { game, name: game.name(), moment, at_ms: time::now_ms() });
        if self.config.match_volume.enabled {
            self.apply_moment(ctx, game, moment);
        } else {
            self.end_match(ctx);
        }
    }

    /// While League runs, reads Riot's Live Client Data API (no setup needed).
    fn poll_live(&mut self, ctx: &ExtensionContext) {
        let settings = &self.config.match_volume;
        if !settings.enabled || !settings.league || self.active.as_ref().is_none_or(|a| a.game != live::GAME_NAME) {
            return;
        }
        if let Some(moment) = (self.live)().as_ref().and_then(live::moment) {
            self.match_news(ctx, MatchGame::League, moment);
        }
    }

    /// While Rocket League runs, reads its Stats API and applies the news.
    fn poll_rocket(&mut self, ctx: &ExtensionContext) {
        let settings = &self.config.match_volume;
        let wanted = settings.enabled
            && settings.rocket_league
            && self.active.as_ref().is_some_and(|a| a.game == rocket::GAME_NAME);
        match (wanted, self.rocket.is_some()) {
            (true, false) => {
                let port = self
                    .rocket_installs()
                    .iter()
                    .find_map(|i| {
                        rocket::effective_ini(&rocket::config_dir(i)).as_deref().and_then(rocket::configured_port)
                    })
                    .unwrap_or(rocket::DEFAULT_PORT);
                match rocket::RocketWatch::start(port) {
                    Ok(watch) => self.rocket = Some(watch),
                    Err(e) => tracing::warn!("rocket league: cannot start the reader: {e}"),
                }
            }
            (false, true) => {
                if let Some(watch) = self.rocket.take() {
                    watch.stop();
                }
                return;
            }
            _ => {}
        }
        let news = self.rocket.as_ref().map(rocket::RocketWatch::drain).unwrap_or_default();
        if let Some(moment) = news.last() {
            self.match_news(ctx, MatchGame::RocketLeague, *moment);
        }
    }

    /// Rocket League's install folders (Steam, then Epic).
    fn rocket_installs(&self) -> Vec<PathBuf> {
        let mut installs: Vec<PathBuf> = rocket::steam_install(&self.steam_libraries()).into_iter().collect();
        let epic = self.epic_dir.clone().or_else(rocket::epic_manifest_dir);
        for dir in epic.map(|d| rocket::epic_installs(&d)).unwrap_or_default() {
            let key = |p: &Path| p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
            if !installs.iter().any(|i| key(i) == key(&dir)) {
                installs.push(dir);
            }
        }
        installs
    }

    /// Body of `GET /rocket-league`.
    pub fn rocket_status(&self, ctx: &ExtensionContext) -> RocketStatus {
        let installs: Vec<RocketInstall> = self
            .rocket_installs()
            .iter()
            .map(|i| {
                let dir = rocket::config_dir(i);
                RocketInstall {
                    ini_path: dir.join(rocket::INI_FILE).display().to_string(),
                    ready: rocket::effective_ini(&dir).as_deref().and_then(rocket::configured_port).is_some(),
                }
            })
            .collect();
        RocketStatus {
            ready: !installs.is_empty() && installs.iter().all(|i| i.ready),
            installs,
            can_undo: !rocket_backups(ctx.data_dir()).is_empty(),
            link: self.rocket.as_ref().map(rocket::RocketWatch::status),
        }
    }

    /// Turns the Stats API on in every install, keeping a backup for the undo.
    fn setup_rocket(&mut self, ctx: &ExtensionContext) -> std::result::Result<(), String> {
        let installs = self.rocket_installs();
        if installs.is_empty() {
            return Err("Rocket League wasn't found in your Steam libraries or the Epic Games launcher.".into());
        }
        let mut backups = rocket_backups(ctx.data_dir());
        let changed = rocket::setup(&installs);
        let (changed, error) = match changed {
            Ok(changed) => (changed, None),
            Err(e) => (Vec::new(), Some(e)),
        };
        for b in changed {
            // The first backup of a file is the one to go back to.
            if !backups.iter().any(|old| old.path == b.path) {
                backups.push(b);
            }
        }
        save_rocket_backups(ctx.data_dir(), &backups)?;
        error.map_or(Ok(()), Err)
    }

    /// Puts the files changed by [`Self::setup_rocket`] back.
    fn undo_rocket(&mut self, ctx: &ExtensionContext) -> std::result::Result<(), String> {
        rocket::undo(&rocket_backups(ctx.data_dir()))?;
        save_rocket_backups(ctx.data_dir(), &[])
    }

    fn apply_moment(&mut self, ctx: &ExtensionContext, game: MatchGame, moment: Moment) {
        if moment == Moment::Idle {
            return self.end_match(ctx);
        }
        // Posts arrive about twice a second: the snapshot is only read when
        // something changes.
        if self.matched.is_none() {
            self.matched = Some(MatchState {
                game,
                moment: Moment::Calm,
                calm_volume: ctx.snapshot().volume,
                overridden: false,
                ours: Vec::new(),
                last_post: Instant::now(),
            });
        }
        let settings = &self.config.match_volume;
        let Some(m) = self.matched.as_mut() else { return };
        m.last_post = Instant::now();
        m.game = game;
        if m.moment == moment {
            return;
        }
        m.moment = moment;
        if m.overridden {
            return;
        }
        let target = match moment {
            Moment::Action => settings.action_volume(m.calm_volume),
            _ => m.calm_volume,
        };
        if target != ctx.snapshot().volume && ctx.dispatch(Command::SetVolume { volume: target }).is_ok() {
            m.remember(target);
        }
    }

    /// The match is over: the music comes back to its calm level.
    fn end_match(&mut self, ctx: &ExtensionContext) {
        if let Some(m) = self.matched.take()
            && !m.overridden
            && m.moment == Moment::Action
        {
            let _ = ctx.dispatch(Command::SetVolume { volume: m.calm_volume });
        }
    }

    fn steam_libraries(&self) -> Vec<PathBuf> {
        self.steam_root.clone().or_else(gsi::steam_root).map(|root| gsi::library_folders(&root)).unwrap_or_default()
    }

    /// URI the games post to (needs the API to be up). It carries no token:
    /// the API serves this one route without it.
    fn gsi_uri(ctx: &ExtensionContext) -> Option<String> {
        let info = RuntimeInfo::read(&ctx.host().paths().runtime_file()).ok()?;
        (info.pid == std::process::id()).then(|| format!("{}/api/v1/ext/{ID}/gsi", info.base_url.trim_end_matches('/')))
    }

    /// The GSI secret, made (once, with the system's secure random generator)
    /// when missing.
    fn gsi_secret(&mut self, ctx: &ExtensionContext) -> std::result::Result<String, String> {
        if let Some(secret) = &self.gsi_secret {
            return Ok(secret.clone());
        }
        let secret = match load_gsi_secret(ctx.data_dir()) {
            Some(secret) => secret,
            None => create_gsi_secret(ctx.data_dir())?,
        };
        self.gsi_secret = Some(secret.clone());
        Ok(secret)
    }

    /// Body of `GET /gsi`.
    pub fn gsi_status(&self, ctx: &ExtensionContext) -> GsiStatus<'_> {
        let installed = installed_cfgs(ctx.data_dir());
        let libraries = self.steam_libraries();
        let games = GsiGame::ALL
            .into_iter()
            .map(|game| {
                let found = gsi::find_game(game, &libraries);
                let cfg = installed.get(game.id()).filter(|p| p.is_file()).cloned();
                GsiGameStatus {
                    id: game.id(),
                    name: game.name(),
                    found: found.is_some(),
                    installed: cfg.is_some(),
                    cfg_path: cfg.or_else(|| found.map(|d| game.cfg_path(&d))).map(|p| p.display().to_string()),
                    launch_option: (game == GsiGame::Dota2).then_some("-gamestateintegration"),
                }
            })
            .collect();
        GsiStatus {
            config: &self.config.match_volume,
            games,
            last: self.gsi_last,
            last_secs_ago: self.gsi_last.map(|l| time::now_ms().saturating_sub(l.at_ms) / 1000),
            matched: self.matched.as_ref(),
        }
    }

    fn gsi_game(body: &[u8]) -> std::result::Result<GsiGame, String> {
        let v: serde_json::Value = serde_json::from_slice(body).map_err(|e| format!("Invalid request: {e}"))?;
        let id = v["game"].as_str().unwrap_or_default();
        GsiGame::from_id(id).ok_or_else(|| format!("Unknown game \"{id}\" (cs2 or dota2)."))
    }

    fn install_gsi(&mut self, ctx: &ExtensionContext, body: &[u8]) -> std::result::Result<(), String> {
        let game = Self::gsi_game(body)?;
        let uri =
            Self::gsi_uri(ctx).ok_or("The player service isn't fully started yet. Try again in a few seconds.")?;
        let libraries = self.steam_libraries();
        if libraries.is_empty() {
            return Err("Steam wasn't found on this PC.".into());
        }
        let dir = gsi::find_game(game, &libraries)
            .ok_or_else(|| format!("{} isn't installed in your Steam libraries.", game.name()))?;
        let secret = self.gsi_secret(ctx)?;
        let path = gsi::install(game, &dir, &uri, &secret)
            .map_err(|e| format!("Couldn't write the file into {} ({e}).", dir.display()))?;
        tracing::info!("gsi: installed {}", path.display());
        let mut installed = installed_cfgs(ctx.data_dir());
        installed.insert(game.id().to_owned(), path);
        save_installed(ctx.data_dir(), &installed)
    }

    fn uninstall_gsi(&mut self, ctx: &ExtensionContext, body: &[u8]) -> std::result::Result<(), String> {
        let game = Self::gsi_game(body)?;
        let mut installed = installed_cfgs(ctx.data_dir());
        if let Some(path) = installed.remove(game.id()) {
            match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(format!("Couldn't remove {} ({e}).", path.display()));
                }
                _ => tracing::info!("gsi: removed {}", path.display()),
            }
        }
        save_installed(ctx.data_dir(), &installed)
    }

    /// Rewrites installed cfg files whose API address or secret is outdated
    /// (e.g. the API had to use another port), and files from older versions
    /// that carried the API token. Once per run, when the API is up; until
    /// then, the API token is still taken out of old files.
    fn refresh_installed(&mut self, ctx: &ExtensionContext) {
        let installed = installed_cfgs(ctx.data_dir());
        let uri = Self::gsi_uri(ctx);
        if uri.is_some() {
            self.gsi_refreshed = true;
        }
        if installed.is_empty() {
            return;
        }
        let secret = self.gsi_secret(ctx).map_err(|e| tracing::warn!("gsi: {e}")).ok();
        for (id, path) in installed {
            let Some(game) = GsiGame::from_id(&id) else { continue };
            let Ok(old) = std::fs::read_to_string(&path) else { continue };
            let uri = match (&uri, gsi::cfg_uri(&old)) {
                (Some(uri), _) => uri.clone(),
                // API not up: only drop the query (and the API token in it).
                (None, Some(old_uri)) => match old_uri.split_once('?') {
                    Some((uri, _)) => uri.to_owned(),
                    None => continue,
                },
                (None, None) => continue,
            };
            let text = game.cfg_text(&uri, secret.as_deref());
            if old != text {
                match std::fs::write(&path, text) {
                    Ok(()) => tracing::info!("gsi: updated {}", path.display()),
                    Err(e) => tracing::warn!("gsi: cannot update {}: {e}", path.display()),
                }
            }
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
        let (old, new) = (&self.config.on_start, &config.on_start);
        let equalizer_changed = (&old.equalizer, old.keep_my_equalizer) != (&new.equalizer, new.keep_my_equalizer);
        self.config = config;
        self.overridden = true;
        self.apply_voice(ctx);
        if equalizer_changed {
            self.apply_game_equalizer(ctx);
        }
        self.poll(ctx);
        Ok(())
    }

    /// The in-game equalizer setting changed while a game runs: applies it
    /// now instead of at the next game.
    fn apply_game_equalizer(&mut self, ctx: &ExtensionContext) {
        let Some(active) = self.active.as_mut() else { return };
        let preset = self.config.on_start.game_equalizer(&ctx.snapshot().settings.equalizer).map(str::to_owned);
        if (preset.is_some() || active.applied.equalizer)
            && ctx.dispatch(Command::SetEqOverride { preset: preset.clone() }).is_ok()
        {
            active.applied.equalizer = preset.is_some();
        }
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
        self.restore_after_crash(ctx);
        self.apply_voice(ctx);
        self.poll(ctx);
        self.restored = None;
        self.save_restore(ctx);
        Ok(())
    }

    fn on_event(&mut self, ctx: &ExtensionContext, event: &Event) {
        self.handle_event(event);
        if matches!(event, Event::VolumeChanged { .. }) {
            self.save_restore(ctx);
        }
    }

    fn tick_interval(&self) -> Option<Duration> {
        // Without a game there is only the process list to look at.
        let following = self.active.is_some() || self.matched.is_some() || self.rocket.is_some();
        Some(if following { TICK } else { Duration::from_secs(self.config.poll_secs.max(1)) })
    }

    fn on_tick(&mut self, ctx: &ExtensionContext) {
        let now = Instant::now();
        if self.next_poll.is_none_or(|t| now >= t) {
            self.poll(ctx);
            self.next_poll = Some(now + Duration::from_secs(self.config.poll_secs.max(1)));
        }
        if self.next_live.is_none_or(|t| now >= t) {
            self.poll_live(ctx);
            self.next_live = Some(now + LIVE_EVERY);
        }
        self.poll_rocket(ctx);
        if self.matched.as_ref().is_some_and(|m| m.last_post.elapsed() > GSI_TIMEOUT) {
            tracing::debug!("gsi: no news from the game, match over");
            self.end_match(ctx);
        }
        if !self.gsi_refreshed {
            self.refresh_installed(ctx);
        }
        self.save_restore(ctx);
    }

    fn on_http(&mut self, ctx: &ExtensionContext, req: &ExtHttpRequest) -> Option<ExtHttpResponse> {
        let resp = self.route(ctx, req);
        self.save_restore(ctx);
        resp
    }

    fn stop(&mut self, ctx: &ExtensionContext) {
        if let Some(watch) = self.voice.take() {
            watch.stop();
        }
        if let Some(watch) = self.rocket.take() {
            watch.stop();
        }
        // Restore what we changed if the daemon stops mid-game.
        if let Some(game) = self.active.as_ref().map(|a| a.game.clone()) {
            self.game_stopped(ctx, &game);
        }
        self.end_match(ctx);
        self.save_restore(ctx);
    }
}

impl GameCompanion {
    fn handle_event(&mut self, event: &Event) {
        match event {
            Event::VolumeChanged { volume, .. } => {
                if let Some((echo, at)) = self.restore_echo.take()
                    && echo == *volume
                    && at.elapsed() < ECHO_WINDOW
                {
                    return;
                }
                let ours = self.matched.as_ref().is_some_and(|m| m.is_ours(*volume));
                if ours {
                    return;
                }
                if let Some(m) = self.matched.as_mut() {
                    match m.moment {
                        Moment::Action => m.overridden = true,
                        _ => m.calm_volume = *volume,
                    }
                }
                if let Some(active) = self.active.as_mut()
                    && let Some((_, set)) = active.applied.volume
                    && *volume != set
                {
                    active.applied.volume_overridden = true;
                }
            }
            Event::OverlayChanged { visible: false, .. } => {
                if let Some(active) = self.active.as_mut() {
                    active.applied.overlay_shown = false;
                }
            }
            _ => {}
        }
    }

    fn route(&mut self, ctx: &ExtensionContext, req: &ExtHttpRequest) -> Option<ExtHttpResponse> {
        match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/status" | "/") => Some(ExtHttpResponse::json(&self.status())),
            ("GET", "/config") => Some(ExtHttpResponse::json(&self.config_view())),
            ("PUT" | "POST", "/config") => Some(match self.put_config(ctx, &req.body) {
                Ok(()) => ExtHttpResponse::json(&self.config_view()),
                Err(e) => error_response(400, &e),
            }),
            ("POST", "/gsi") => Some(self.on_gsi_post(ctx, &req.body)),
            ("GET", "/gsi") => Some(ExtHttpResponse::json(&self.gsi_status(ctx))),
            ("PUT" | "POST", "/gsi/install") => Some(match self.install_gsi(ctx, &req.body) {
                Ok(()) => ExtHttpResponse::json(&self.gsi_status(ctx)),
                Err(e) => error_response(400, &e),
            }),
            ("GET", "/rocket-league") => Some(ExtHttpResponse::json(&self.rocket_status(ctx))),
            ("PUT" | "POST", "/rocket-league/setup") => Some(match self.setup_rocket(ctx) {
                Ok(()) => ExtHttpResponse::json(&self.rocket_status(ctx)),
                Err(e) => error_response(400, &e),
            }),
            ("PUT" | "POST", "/rocket-league/undo") => Some(match self.undo_rocket(ctx) {
                Ok(()) => ExtHttpResponse::json(&self.rocket_status(ctx)),
                Err(e) => error_response(400, &e),
            }),
            ("PUT" | "POST", "/gsi/uninstall") => Some(match self.uninstall_gsi(ctx, &req.body) {
                Ok(()) => ExtHttpResponse::json(&self.gsi_status(ctx)),
                Err(e) => error_response(400, &e),
            }),
            _ => None,
        }
    }
}

/// The saved GSI secret, if valid.
fn load_gsi_secret(data_dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(data_dir.join(GSI_SECRET_FILE)).ok()?;
    let secret = text.trim();
    (secret.len() == 2 * GSI_SECRET_BYTES && secret.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
        .then(|| secret.to_owned())
}

/// Makes and saves a new GSI secret.
fn create_gsi_secret(data_dir: &Path) -> std::result::Result<String, String> {
    let secret =
        gengfi_win::random::hex(GSI_SECRET_BYTES).map_err(|e| format!("Couldn't make a key for the game ({e})."))?;
    let path = data_dir.join(GSI_SECRET_FILE);
    write_atomic(&path, secret.as_bytes()).map_err(|e| format!("Couldn't save the key for the game ({e})."))?;
    // The data folder is in the user's profile; on Unix also owner-only.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(secret)
}

/// GSI cfg files Geng-fi installed: game id -> path.
fn installed_cfgs(data_dir: &Path) -> BTreeMap<String, PathBuf> {
    std::fs::read(data_dir.join(GSI_INSTALLED_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save_installed(data_dir: &Path, installed: &BTreeMap<String, PathBuf>) -> std::result::Result<(), String> {
    let json = serde_json::to_vec_pretty(installed).map_err(|e| e.to_string())?;
    write_atomic(&data_dir.join(GSI_INSTALLED_FILE), &json)
        .map_err(|e| format!("Couldn't save the list of installed files ({e})."))
}

/// Rocket League files changed by the setup, with their content before.
fn rocket_backups(data_dir: &Path) -> Vec<rocket::Backup> {
    std::fs::read(data_dir.join(ROCKET_BACKUP_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save_rocket_backups(data_dir: &Path, backups: &[rocket::Backup]) -> std::result::Result<(), String> {
    let path = data_dir.join(ROCKET_BACKUP_FILE);
    if backups.is_empty() {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("Couldn't update {} ({e}).", path.display()))
            }
            _ => Ok(()),
        };
    }
    let json = serde_json::to_vec_pretty(backups).map_err(|e| e.to_string())?;
    write_atomic(&path, &json).map_err(|e| format!("Couldn't save the backup of the game's settings ({e})."))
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
        /// One tick with every poll due (no waiting for `poll_secs`).
        fn tick(&mut self) {
            self.ext.next_poll = None;
            self.ext.next_live = None;
            self.ext.on_tick(&self.ctx);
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
        let mut f = fixture(serde_json::json!({"on_start": {"show_overlay": true}}));
        f.ext.start(&f.ctx).unwrap();
        assert!(f.host.take_commands().is_empty());
        assert_eq!(f.ext.tick_interval(), Some(Duration::from_secs(3)), "only the process list to look at");

        f.set_procs(&["explorer.exe", "deadlock.exe"]);
        f.tick();
        assert_eq!(
            f.host.take_commands(),
            vec![Command::SetVolume { volume: 49 }, Command::Overlay(OverlayAction::Show), eq_on()]
        );
        assert_eq!(f.game_events(), vec![("Deadlock".to_string(), true)]);
        // Still running: nothing new.
        f.tick();
        assert!(f.host.take_commands().is_empty());

        f.set_procs(&["explorer.exe"]);
        f.tick();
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
        f.tick();
        // The overlay is off by default, so there is nothing to hide either.
        assert_eq!(f.host.take_commands(), vec![eq_off()]);
        assert_eq!(f.host.snapshot().volume, 80);
    }

    #[test]
    fn users_own_equalizer_stays_on_in_game() {
        let mut f = fixture(serde_json::Value::Null);
        f.host.snapshot.lock().settings.equalizer = gengfi_model::Equalizer {
            enabled: true,
            preset: "custom".into(),
            bands_db: [5.0, 3.0, 0.0, 0.0, 0.0, -2.0, 0.0, 0.0, 2.0, 4.0],
            preamp_db: -5.0,
        };
        f.ext.start(&f.ctx).unwrap();
        f.set_procs(&["deadlock.exe"]);
        f.tick();
        assert_eq!(f.host.take_commands(), vec![Command::SetVolume { volume: 49 }], "no game preset");
        assert!(!f.ext.active().unwrap().applied.equalizer);
        f.set_procs(&[]);
        f.tick();
        assert_eq!(f.host.take_commands(), vec![Command::SetVolume { volume: 70 }], "nothing to give back");
    }

    #[test]
    fn game_equalizer_setting_applies_during_the_game() {
        let mut f = fixture(serde_json::Value::Null);
        f.ext.start(&f.ctx).unwrap();
        f.set_procs(&["deadlock.exe"]);
        f.tick();
        assert_eq!(f.host.take_commands(), vec![Command::SetVolume { volume: 49 }, eq_on()]);
        let (_, view) = http(&mut f, "GET", "/config", serde_json::Value::Null);
        let mut config = view["config"].clone();

        // Saving something else does not bring back a preset the user dismissed.
        config["on_start"]["show_overlay"] = serde_json::json!(true);
        assert_eq!(http(&mut f, "PUT", "/config", config.clone()).0, 200);
        assert!(f.host.take_commands().is_empty());

        // "Keep my equalizer" chosen mid-game: the user's equalizer is back now.
        config["on_start"]["equalizer"] = serde_json::Value::Null;
        assert_eq!(http(&mut f, "PUT", "/config", config.clone()).0, 200);
        assert_eq!(f.host.take_commands(), vec![eq_off()]);
        assert!(!f.ext.active().unwrap().applied.equalizer);

        // Another preset chosen mid-game is heard now and given back at the end.
        config["on_start"]["equalizer"] = serde_json::json!("vocal");
        assert_eq!(http(&mut f, "PUT", "/config", config).0, 200);
        assert_eq!(f.host.take_commands(), vec![Command::SetEqOverride { preset: Some("vocal".into()) }]);
        f.set_procs(&[]);
        f.tick();
        assert_eq!(f.host.take_commands(), vec![Command::SetVolume { volume: 70 }, eq_off()]);
        let _ = std::fs::remove_dir_all(f.ctx.data_dir());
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
        f.tick();
        assert!(f.host.take_commands().is_empty(), "deadlock is not watched in this config");
        f.set_procs(&["robloxplayerbeta.exe"]);
        f.tick();
        assert_eq!(f.host.take_commands(), vec![Command::SetVolume { volume: 20 }, eq_on(), Command::Play]);
        assert_eq!(f.ext.tick_interval(), Some(TICK), "a game to follow");
        f.set_procs(&[]);
        f.tick();
        assert_eq!(f.host.take_commands(), vec![eq_off(), Command::Pause]);
        assert_eq!(f.game_events(), vec![("Roblox".to_string(), true), ("Roblox".to_string(), false)]);
    }

    #[test]
    fn status_endpoint_and_stop_restores() {
        let mut f = fixture(serde_json::json!({"on_start": {"show_overlay": true}}));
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
        let mut f = fixture(serde_json::json!({"on_start": {"show_overlay": true}}));
        f.set_procs(&["deadlock.exe"]);
        f.ext.start(&f.ctx).unwrap();
        f.ext.on_event(&f.ctx, &Event::OverlayChanged { visible: false, interactive: false });
        f.host.take_commands();
        f.set_procs(&[]);
        f.tick();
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
    fn fast_ticks_poll_processes_every_poll_secs_and_league_every_second() {
        let procs = Arc::new(Mutex::new(0u32));
        let counted = procs.clone();
        let mut f = fixture(serde_json::json!({"poll_secs": 2}));
        f.ext = GameCompanion::with_probe(Box::new(move || {
            *counted.lock().unwrap() += 1;
            vec!["league of legends.exe".to_string()]
        }));
        let reads = Arc::new(Mutex::new(0));
        with_league_api(&mut f, Arc::new(Mutex::new(None)), reads.clone());
        f.ext.start(&f.ctx).unwrap();
        assert_eq!(f.ext.tick_interval(), Some(Duration::from_millis(250)));
        let after_start = *procs.lock().unwrap();
        for _ in 0..4 {
            f.ext.on_tick(&f.ctx);
        }
        assert_eq!(*procs.lock().unwrap(), after_start + 1, "one process poll, then wait for poll_secs");
        assert_eq!(*reads.lock().unwrap(), 1, "League's API once per second at most");
        // Once the period has passed, both are read again.
        f.ext.next_poll = Some(Instant::now());
        f.ext.next_live = Some(Instant::now());
        f.ext.on_tick(&f.ctx);
        assert_eq!(*procs.lock().unwrap(), after_start + 2);
        assert_eq!(*reads.lock().unwrap(), 2);
    }

    #[test]
    fn relaxed_games_leave_the_music_alone() {
        let mut f = fixture(serde_json::Value::Null);
        f.ext.start(&f.ctx).unwrap();
        f.set_procs(&["eurotrucks2.exe"]);
        f.tick();
        assert_eq!(f.game_events(), vec![("Euro Truck Simulator 2".to_string(), true)]);
        assert!(f.host.take_commands().is_empty(), "no volume change, no equalizer");
        assert!(f.ext.active().unwrap().chill);
        f.set_procs(&[]);
        f.tick();
        assert!(f.host.take_commands().is_empty(), "nothing to undo");

        // The setting can be turned off: then they are games like any other.
        let mut f = fixture(serde_json::json!({"chill_keeps_music": false}));
        f.ext.start(&f.ctx).unwrap();
        f.set_procs(&["eurotrucks2.exe"]);
        f.tick();
        assert_eq!(f.host.take_commands(), vec![Command::SetVolume { volume: 49 }, eq_on()]);
    }

    #[test]
    fn known_presets_are_detected() {
        let mut f = fixture(serde_json::Value::Null);
        f.ext.start(&f.ctx).unwrap();
        f.set_procs(&["explorer.exe", "valorant-win64-shipping.exe"]);
        f.tick();
        assert_eq!(f.game_events(), vec![("Valorant".to_string(), true)]);
        // Switching games stops the first and starts the second.
        f.set_procs(&["r5apex_dx12.exe"]);
        f.tick();
        assert_eq!(f.game_events(), vec![("Valorant".to_string(), false), ("Apex Legends".to_string(), true)]);
    }

    #[test]
    fn fullscreen_mode_uses_the_injected_probe() {
        let mut f = fixture(serde_json::Value::Null);
        f.ext.start(&f.ctx).unwrap();
        *f.fullscreen.lock().unwrap() = true;
        f.tick();
        assert!(f.game_events().is_empty(), "fullscreen detection is off by default");

        let mut f = fixture(serde_json::json!({"detect_fullscreen": true, "detect_known_games": false}));
        f.ext.start(&f.ctx).unwrap();
        f.host.take_commands();
        *f.fullscreen.lock().unwrap() = true;
        f.tick();
        assert_eq!(f.game_events(), vec![(FULLSCREEN_LABEL.to_string(), true)]);
        assert_eq!(f.host.take_commands(), vec![Command::SetVolume { volume: 49 }, eq_on()], "no overlay by default");
        // A known game wins over the generic label.
        f.ext.config.detect_known_games = true;
        f.set_procs(&["cs2.exe"]);
        f.tick();
        assert_eq!(
            f.game_events(),
            vec![(FULLSCREEN_LABEL.to_string(), false), ("Counter-Strike 2".to_string(), true)]
        );
        f.set_procs(&[]);
        *f.fullscreen.lock().unwrap() = false;
        f.tick();
        assert_eq!(f.game_events(), vec![("Counter-Strike 2".to_string(), false)]);
    }

    fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !f() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn voice_chat_follows_the_setting_and_shows_in_status() {
        let mut f = fixture(serde_json::Value::Null);
        let discord = Arc::new(Mutex::new(0.0f32));
        let level = discord.clone();
        f.ext = std::mem::take(&mut f.ext).with_meter(Arc::new(move || {
            let level = level.clone();
            Box::new(move |wanted: &dyn Fn(&str) -> bool| {
                let peak = gengfi_win::SessionPeak { pid: 7, exe: "discord.exe".into(), peak: *level.lock().unwrap() };
                if wanted(&peak.exe) { vec![peak] } else { Vec::new() }
            })
        }));
        f.ext.start(&f.ctx).unwrap();
        let (_, status) = http(&mut f, "GET", "/status", serde_json::Value::Null);
        assert_eq!(status["voice"], serde_json::json!({"enabled": false, "talking": false}), "off by default");
        let (_, view) = http(&mut f, "GET", "/config", serde_json::Value::Null);
        assert_eq!(view["config"]["voice"]["level_percent"], 35);

        let mut config = view["config"].clone();
        config["voice"]["enabled"] = true.into();
        let (code, view) = http(&mut f, "PUT", "/config", config.clone());
        assert_eq!(code, 200);
        assert_eq!(view["config"]["voice"]["enabled"], true);
        f.host.take_commands();
        *discord.lock().unwrap() = 0.5;
        wait_for("duck", || f.host.take_commands().contains(&Command::SetDuck { percent: 35 }));
        let (_, status) = http(&mut f, "GET", "/status", serde_json::Value::Null);
        assert_eq!(status["voice"], serde_json::json!({"enabled": true, "talking": true, "app": "Discord"}));
        assert_eq!(f.host.snapshot().volume, 70, "the volume is untouched");

        // Turning it off brings the music back at once.
        config["voice"]["enabled"] = false.into();
        http(&mut f, "PUT", "/config", config.clone());
        assert_eq!(f.host.take_commands(), vec![Command::SetDuck { percent: 100 }]);
        let (_, status) = http(&mut f, "GET", "/status", serde_json::Value::Null);
        assert_eq!(status["voice"]["enabled"], false);

        // And so does stopping the extension.
        config["voice"]["enabled"] = true.into();
        http(&mut f, "PUT", "/config", config);
        wait_for("duck again", || f.host.take_commands().contains(&Command::SetDuck { percent: 35 }));
        f.ext.stop(&f.ctx);
        assert!(f.host.take_commands().contains(&Command::SetDuck { percent: 100 }));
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
        f.tick();
        assert!(f.game_events().is_empty());
        f.set_procs(&["mygame.exe"]);
        f.tick();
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

    // ---- Game State Integration --------------------------------------------

    fn cs2_post(f: &mut Fixture, round: Option<&str>) -> u16 {
        let mut payload = match round {
            Some(phase) => serde_json::json!({
                "provider": { "appid": 730, "steamid": "1" },
                "map": { "phase": "live" },
                "round": { "phase": phase },
                "player": { "steamid": "1", "state": { "health": 100 } },
            }),
            None => serde_json::json!({ "provider": { "appid": 730 }, "player": { "activity": "menu" } }),
        };
        payload["auth"] = serde_json::json!({ "token": f.ext.gsi_secret(&f.ctx).unwrap() });
        let req = ExtHttpRequest {
            method: "POST".into(),
            path: "/gsi".into(),
            body: serde_json::to_vec(&payload).unwrap(),
            ..Default::default()
        };
        f.ext.on_http(&f.ctx, &req).expect("route").status
    }

    /// What the engine would report after a volume change.
    fn volume_event(f: &mut Fixture, volume: u8) {
        f.ext.on_event(&f.ctx, &Event::VolumeChanged { volume, muted: false });
    }

    fn set_volume(volume: u8) -> Command {
        Command::SetVolume { volume }
    }

    #[test]
    fn match_volume_follows_the_round() {
        let mut f = fixture(serde_json::Value::Null);
        f.ext.start(&f.ctx).unwrap();
        assert_eq!(cs2_post(&mut f, Some("freezetime")), 204);
        assert!(f.host.take_commands().is_empty(), "buy time: the music stays");
        cs2_post(&mut f, Some("live"));
        assert_eq!(f.host.take_commands(), vec![set_volume(35)]);
        volume_event(&mut f, 35);
        cs2_post(&mut f, Some("live"));
        assert!(f.host.take_commands().is_empty(), "same moment: nothing to do");
        cs2_post(&mut f, Some("over"));
        assert_eq!(f.host.take_commands(), vec![set_volume(70)]);
        volume_event(&mut f, 70);
        cs2_post(&mut f, None);
        assert!(f.ext.match_state().is_none(), "back in the menu: match over");
        assert!(f.host.take_commands().is_empty());
    }

    #[test]
    fn the_user_keeps_control_of_the_volume() {
        let mut f = fixture(serde_json::json!({ "match_volume": { "duck_percent": 40 } }));
        f.ext.start(&f.ctx).unwrap();
        cs2_post(&mut f, Some("freezetime"));
        // Outside the action, the user's change is the new level.
        f.host.snapshot.lock().volume = 60;
        volume_event(&mut f, 60);
        cs2_post(&mut f, Some("live"));
        assert_eq!(f.host.take_commands(), vec![set_volume(36)]);
        volume_event(&mut f, 36);
        // During the action: hands off until the match ends.
        f.host.snapshot.lock().volume = 50;
        volume_event(&mut f, 50);
        assert!(f.ext.match_state().unwrap().overridden);
        cs2_post(&mut f, Some("freezetime"));
        cs2_post(&mut f, None);
        assert!(f.host.take_commands().is_empty());
    }

    #[test]
    fn match_and_game_mode_restore_together() {
        let mut f = fixture(serde_json::Value::Null);
        f.ext.start(&f.ctx).unwrap();
        f.set_procs(&["explorer.exe", "cs2.exe"]);
        f.tick();
        assert_eq!(f.host.take_commands()[0], set_volume(49), "game mode");
        volume_event(&mut f, 49);
        cs2_post(&mut f, Some("live"));
        assert_eq!(f.host.take_commands(), vec![set_volume(24)]);
        volume_event(&mut f, 24);
        assert!(!f.ext.active().unwrap().applied.volume_overridden, "our own change");
        // The game closes mid-round: straight back to the volume before the game.
        f.set_procs(&["explorer.exe"]);
        f.tick();
        let commands = f.host.take_commands();
        assert_eq!(commands.iter().filter(|c| matches!(c, Command::SetVolume { .. })).count(), 1, "{commands:?}");
        assert_eq!(commands[0], set_volume(70));
        assert!(f.ext.match_state().is_none());
    }

    #[test]
    fn a_silent_game_ends_the_match_and_posts_can_be_ignored() {
        let mut f = fixture(serde_json::Value::Null);
        f.ext.start(&f.ctx).unwrap();
        cs2_post(&mut f, Some("live"));
        assert_eq!(f.host.take_commands(), vec![set_volume(35)]);
        f.ext.matched.as_mut().unwrap().last_post = Instant::now() - GSI_TIMEOUT - Duration::from_secs(1);
        f.tick();
        assert_eq!(f.host.take_commands(), vec![set_volume(70)]);

        let mut f = fixture(serde_json::json!({ "match_volume": { "enabled": false } }));
        f.ext.start(&f.ctx).unwrap();
        cs2_post(&mut f, Some("live"));
        assert!(f.host.take_commands().is_empty());
        let (_, status) = http(&mut f, "GET", "/gsi", serde_json::Value::Null);
        assert_eq!(status["last"]["moment"], "action", "posts are still reported");
        assert_eq!(status["match"], serde_json::Value::Null);
    }

    /// Tests that write the runtime file, shared by every mock host of this process.
    fn runtime_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: Mutex<()> = Mutex::new(());
        LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[test]
    fn gsi_cfg_install_refresh_and_removal() {
        let _lock = runtime_lock();
        let mut f = fixture(serde_json::Value::Null);
        f.ext.start(&f.ctx).unwrap();
        let cs2_dir = fake_cs2(&mut f);
        let runtime_file = f.host.paths().runtime_file();
        let _ = std::fs::remove_file(&runtime_file);

        let (status, err) = http(&mut f, "POST", "/gsi/install", serde_json::json!({ "game": "cs2" }));
        assert_eq!(status, 400, "the API is not up yet: {err}");
        api_up(&f, 38411);

        let (status, body) = http(&mut f, "POST", "/gsi/install", serde_json::json!({ "game": "cs2" }));
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["games"][0]["installed"], true);
        assert_eq!(body["games"][1]["found"], false);
        assert_eq!(body["games"][1]["launch_option"], "-gamestateintegration");
        let cfg = GsiGame::Cs2.cfg_path(&cs2_dir);
        let text = std::fs::read_to_string(&cfg).unwrap();
        assert!(text.contains("\"http://127.0.0.1:38411/api/v1/ext/game-companion/gsi\""), "{text}");
        let (status, _) = http(&mut f, "POST", "/gsi/install", serde_json::json!({ "game": "dota2" }));
        assert_eq!(status, 400, "Dota 2 is not installed");

        // The API moved to another port: the cfg follows on the next tick.
        api_up(&f, 40000);
        f.tick();
        assert!(std::fs::read_to_string(&cfg).unwrap().contains(":40000/"));

        let (status, body) = http(&mut f, "POST", "/gsi/uninstall", serde_json::json!({ "game": "cs2" }));
        assert_eq!(status, 200);
        assert_eq!(body["games"][0]["installed"], false);
        assert!(!cfg.exists());
        let _ = std::fs::remove_file(&runtime_file);
        let _ = std::fs::remove_dir_all(f.ctx.data_dir());
    }

    const API_TOKEN: &str = "0123456789abcdef0123456789abcdef";

    /// A fake Steam library with CS2 only; returns the game folder.
    fn fake_cs2(f: &mut Fixture) -> PathBuf {
        let steam = f.ctx.data_dir().join("Steam");
        let cs2_dir = steam.join("steamapps").join("common").join("Counter-Strike Global Offensive");
        std::fs::create_dir_all(&cs2_dir).unwrap();
        std::fs::write(steam.join("steamapps").join("appmanifest_730.acf"), "\"AppState\" { \"appid\" \"730\" }")
            .unwrap();
        f.ext.steam_root = Some(steam);
        cs2_dir
    }

    /// A Steam library with Rocket League (shipped ini, API off) and an empty
    /// Epic manifest folder; returns the game's config folder.
    fn fake_rocket_league(f: &mut Fixture) -> PathBuf {
        let steam = f.ctx.data_dir().join("Steam");
        let game = steam.join("steamapps").join("common").join("rocketleague");
        let config = rocket::config_dir(&game);
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(steam.join("steamapps").join("appmanifest_252950.acf"), "\"AppState\" { \"appid\" \"252950\" }")
            .unwrap();
        std::fs::write(
            config.join(rocket::DEFAULT_INI_FILE),
            "[TAGame.MatchStatsExporter_TA]\nPacketSendRate=0\nPort=49123\n",
        )
        .unwrap();
        f.ext.steam_root = Some(steam);
        let epic = f.ctx.data_dir().join("Manifests");
        std::fs::create_dir_all(&epic).unwrap();
        f.ext.epic_dir = Some(epic);
        config
    }

    #[test]
    fn rocket_league_setup_and_undo() {
        let mut f = fixture(serde_json::Value::Null);
        f.ext.start(&f.ctx).unwrap();
        let (code, err) = http(&mut f, "PUT", "/rocket-league/setup", serde_json::Value::Null);
        assert_eq!(code, 400, "not installed");
        assert!(err["error"]["message"].as_str().unwrap().contains("wasn't found"), "{err}");

        let config = fake_rocket_league(&mut f);
        let (code, status) = http(&mut f, "GET", "/rocket-league", serde_json::Value::Null);
        assert_eq!(code, 200);
        assert_eq!(status["ready"], false);
        assert_eq!(status["can_undo"], false);
        assert_eq!(status["installs"][0]["ini_path"], config.join(rocket::INI_FILE).display().to_string());
        assert_eq!(status["link"], serde_json::Value::Null, "the game isn't running");

        let (code, status) = http(&mut f, "PUT", "/rocket-league/setup", serde_json::Value::Null);
        assert_eq!(code, 200, "{status}");
        assert_eq!(status["ready"], true);
        assert_eq!(status["can_undo"], true);
        let ini = std::fs::read_to_string(config.join(rocket::INI_FILE)).unwrap();
        assert!(ini.contains("PacketSendRate=30") && ini.contains("Port=49123"), "{ini}");
        // A second setup keeps the first backup (the file did not exist).
        http(&mut f, "PUT", "/rocket-league/setup", serde_json::Value::Null);
        let (code, status) = http(&mut f, "PUT", "/rocket-league/undo", serde_json::Value::Null);
        assert_eq!(code, 200);
        assert_eq!((status["ready"].as_bool(), status["can_undo"].as_bool()), (Some(false), Some(false)));
        assert!(!config.join(rocket::INI_FILE).exists());
        assert!(config.join(rocket::DEFAULT_INI_FILE).exists(), "the shipped file is never touched");
        let _ = std::fs::remove_dir_all(f.ctx.data_dir());
    }

    #[test]
    fn rocket_league_follows_the_stats_api() {
        use std::io::Write;
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut f = fixture(serde_json::Value::Null);
        let config = fake_rocket_league(&mut f);
        std::fs::write(
            config.join(rocket::INI_FILE),
            format!("[TAGame.MatchStatsExporter_TA]\nPacketSendRate=60\nPort={port}\n"),
        )
        .unwrap();
        f.ext.start(&f.ctx).unwrap();
        f.set_procs(&["RocketLeague.exe"]);
        f.tick();
        assert_eq!(f.host.take_commands()[0], set_volume(49), "game mode");
        volume_event(&mut f, 49);
        let (mut game, _) = listener.accept().unwrap();
        let mut step = |f: &mut Fixture, bytes: &[u8], expected: u8| {
            game.write_all(bytes).unwrap();
            wait_for("the volume", || {
                f.ext.on_tick(&f.ctx);
                f.host.take_commands().contains(&set_volume(expected))
            });
            volume_event(f, expected);
        };
        step(&mut f, br#"{"Event":"RoundStarted","Data":"{\"MatchGuid\":\"G\"}"}"#, 24);
        step(&mut f, br#"{"Event":"GoalScored","Data":{"MatchGuid":"G"}}{"Event":"GoalReplayStart","Data":{}}"#, 49);
        step(&mut f, br#"{"Event":"GoalReplayEnd","Data":{}}{"Event":"CountdownBegin","Data":{}}"#, 24);
        assert_eq!(f.ext.match_state().unwrap().game, MatchGame::RocketLeague);
        let (_, status) = http(&mut f, "GET", "/rocket-league", serde_json::Value::Null);
        assert_eq!(status["link"], serde_json::json!({"connected": true, "port": port}));
        step(&mut f, br#"{"Event":"MatchEnded","Data":{"WinnerTeamNum":0}}"#, 49);
        // The game closes: back to the volume from before, reader stopped.
        f.set_procs(&[]);
        f.tick();
        assert!(f.host.take_commands().contains(&set_volume(70)));
        assert!(f.ext.rocket.is_none() && f.ext.match_state().is_none());
        let _ = std::fs::remove_dir_all(f.ctx.data_dir());
    }

    #[test]
    fn rocket_league_reader_only_runs_when_wanted() {
        let mut f = fixture(serde_json::json!({ "match_volume": { "rocket_league": false } }));
        f.ext.start(&f.ctx).unwrap();
        f.set_procs(&["RocketLeague.exe"]);
        f.tick();
        assert!(f.ext.rocket.is_none(), "switched off");
        let mut f = fixture(serde_json::Value::Null);
        f.ext.start(&f.ctx).unwrap();
        f.set_procs(&["cs2.exe"]);
        f.tick();
        assert!(f.ext.rocket.is_none(), "another game");
        f.set_procs(&["RocketLeague.exe"]);
        f.tick();
        assert!(f.ext.rocket.is_some());
        f.ext.stop(&f.ctx);
        assert!(f.ext.rocket.is_none());
    }

    /// Writes the runtime file of an API listening on `port`.
    fn api_up(f: &Fixture, port: u16) -> PathBuf {
        let runtime_file = f.host.paths().runtime_file();
        std::fs::create_dir_all(runtime_file.parent().unwrap()).unwrap();
        let info = RuntimeInfo {
            pid: std::process::id(),
            base_url: format!("http://127.0.0.1:{port}"),
            port,
            token: API_TOKEN.into(),
            ..Default::default()
        };
        info.write(&runtime_file).unwrap();
        runtime_file
    }

    /// A CS2 post (live round) carrying `auth` and the query `query`.
    fn raw_cs2_post(f: &mut Fixture, auth: Option<&str>, query: &[(&str, &str)]) -> u16 {
        let mut payload = serde_json::json!({
            "provider": { "appid": 730, "steamid": "1" },
            "map": { "phase": "live" },
            "round": { "phase": "live" },
            "player": { "steamid": "1", "state": { "health": 100 } },
        });
        if let Some(token) = auth {
            payload["auth"] = serde_json::json!({ "token": token });
        }
        let req = ExtHttpRequest {
            method: "POST".into(),
            path: "/gsi".into(),
            query: query.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            body: serde_json::to_vec(&payload).unwrap(),
            ..Default::default()
        };
        f.ext.on_http(&f.ctx, &req).expect("route").status
    }

    fn saved_secret(f: &Fixture) -> String {
        std::fs::read_to_string(f.ctx.data_dir().join(GSI_SECRET_FILE)).expect("GSI secret saved")
    }

    #[test]
    fn the_gsi_cfg_holds_its_own_secret_not_the_api_token() {
        let _lock = runtime_lock();
        let mut f = fixture(serde_json::Value::Null);
        f.ext.start(&f.ctx).unwrap();
        let cs2_dir = fake_cs2(&mut f);
        let runtime_file = api_up(&f, 38411);
        let (status, body) = http(&mut f, "POST", "/gsi/install", serde_json::json!({ "game": "cs2" }));
        assert_eq!(status, 200, "{body}");
        let text = std::fs::read_to_string(GsiGame::Cs2.cfg_path(&cs2_dir)).unwrap();
        assert!(!text.contains(API_TOKEN) && !text.contains("token="), "{text}");
        assert!(text.contains("\"uri\" \"http://127.0.0.1:38411/api/v1/ext/game-companion/gsi\"\n"), "{text}");
        let secret = saved_secret(&f);
        assert_eq!(secret.len(), 64);
        assert!(secret.bytes().all(|b| b.is_ascii_hexdigit()) && secret != API_TOKEN);
        assert!(text.contains(&format!(" \"auth\"\n {{\n   \"token\" \"{secret}\"\n }}\n")), "{text}");
        // Made once: installing again (or in another game) reuses it.
        let mut again = fixture(serde_json::Value::Null);
        again.ctx = ExtensionContext::new(again.host.clone(), ID, serde_json::Value::Null, f.ctx.data_dir().into());
        again.ext.start(&again.ctx).unwrap();
        fake_cs2(&mut again);
        http(&mut again, "POST", "/gsi/install", serde_json::json!({ "game": "cs2" }));
        assert_eq!(saved_secret(&again), secret);
        let _ = std::fs::remove_file(&runtime_file);
        let _ = std::fs::remove_dir_all(f.ctx.data_dir());
    }

    #[test]
    fn gsi_posts_need_the_gsi_secret() {
        let _lock = runtime_lock();
        let mut f = fixture(serde_json::Value::Null);
        f.ext.start(&f.ctx).unwrap();
        fake_cs2(&mut f);
        let runtime_file = api_up(&f, 38412);
        http(&mut f, "POST", "/gsi/install", serde_json::json!({ "game": "cs2" }));
        let secret = saved_secret(&f);
        assert_eq!(raw_cs2_post(&mut f, None, &[]), 401, "no secret");
        assert_eq!(raw_cs2_post(&mut f, Some(""), &[]), 401, "empty secret");
        assert_eq!(raw_cs2_post(&mut f, Some(&secret[..63]), &[]), 401, "truncated secret");
        assert_eq!(raw_cs2_post(&mut f, Some(&secret.to_uppercase()), &[]), 401, "other secret");
        // The API token is neither needed nor accepted in place of the secret.
        assert_eq!(raw_cs2_post(&mut f, Some(API_TOKEN), &[("token", API_TOKEN)]), 401, "API token");
        assert_eq!(raw_cs2_post(&mut f, None, &[("token", API_TOKEN)]), 401, "API token in the uri");
        assert!(f.host.take_commands().is_empty());
        assert!(f.ext.gsi_last.is_none(), "rejected posts are ignored");
        assert_eq!(raw_cs2_post(&mut f, Some(&secret), &[]), 204);
        assert_eq!(f.host.take_commands(), vec![set_volume(35)]);
        let _ = std::fs::remove_file(&runtime_file);
        let _ = std::fs::remove_dir_all(f.ctx.data_dir());
    }

    /// A cfg written by an older version: the API token in the uri.
    fn old_cfg(port: u16) -> String {
        format!(
            "\"Geng-fi\"\n{{\n \"uri\" \"http://127.0.0.1:{port}/api/v1/ext/game-companion/gsi?token={API_TOKEN}\"\n \"timeout\" \"1.0\"\n}}\n"
        )
    }

    #[test]
    fn old_cfg_files_lose_the_api_token_at_the_next_start() {
        let _lock = runtime_lock();
        let mut f = fixture(serde_json::Value::Null);
        let cs2_dir = fake_cs2(&mut f);
        let cfg = GsiGame::Cs2.cfg_path(&cs2_dir);
        std::fs::create_dir_all(cfg.parent().unwrap()).unwrap();
        std::fs::write(&cfg, old_cfg(38413)).unwrap();
        save_installed(f.ctx.data_dir(), &BTreeMap::from([("cs2".to_owned(), cfg.clone())])).unwrap();
        let runtime_file = api_up(&f, 38413);
        f.ext.start(&f.ctx).unwrap();
        f.tick();
        let text = std::fs::read_to_string(&cfg).unwrap();
        assert!(!text.contains(API_TOKEN) && !text.contains("token="), "{text}");
        assert!(text.contains(&format!("\"token\" \"{}\"", saved_secret(&f))), "{text}");
        assert!(text.contains("\"uri\" \"http://127.0.0.1:38413/api/v1/ext/game-companion/gsi\"\n"), "{text}");
        let secret = saved_secret(&f);
        assert_eq!(raw_cs2_post(&mut f, Some(&secret), &[]), 204, "the new file works");
        let _ = std::fs::remove_file(&runtime_file);
        let _ = std::fs::remove_dir_all(f.ctx.data_dir());
    }

    #[test]
    fn old_cfg_files_lose_the_api_token_even_with_the_api_off() {
        let _lock = runtime_lock();
        let mut f = fixture(serde_json::Value::Null);
        let cs2_dir = fake_cs2(&mut f);
        let cfg = GsiGame::Cs2.cfg_path(&cs2_dir);
        std::fs::create_dir_all(cfg.parent().unwrap()).unwrap();
        std::fs::write(&cfg, old_cfg(38414)).unwrap();
        save_installed(f.ctx.data_dir(), &BTreeMap::from([("cs2".to_owned(), cfg.clone())])).unwrap();
        let _ = std::fs::remove_file(f.host.paths().runtime_file());
        f.ext.start(&f.ctx).unwrap();
        f.tick();
        let text = std::fs::read_to_string(&cfg).unwrap();
        assert!(!text.contains(API_TOKEN) && !text.contains("token="), "{text}");
        assert!(text.contains("\"uri\" \"http://127.0.0.1:38414/api/v1/ext/game-companion/gsi\"\n"), "{text}");
        let _ = std::fs::remove_dir_all(f.ctx.data_dir());
    }

    fn league_data(dead: bool, ended: bool) -> serde_json::Value {
        let events = if ended {
            serde_json::json!([{ "EventName": "GameEnd", "Result": "Win" }])
        } else {
            serde_json::json!([])
        };
        serde_json::json!({
            "activePlayer": { "riotId": "Me#EUW" },
            "allPlayers": [{ "riotId": "Other#EUW", "isDead": !dead }, { "riotId": "Me#EUW", "isDead": dead }],
            "events": { "Events": events },
            "gameData": { "gameMode": "CLASSIC" },
        })
    }

    /// The fixture with a fake League Live Client Data API.
    fn with_league_api(f: &mut Fixture, data: Arc<Mutex<Option<serde_json::Value>>>, reads: Arc<Mutex<u32>>) {
        let ext = std::mem::replace(&mut f.ext, GameCompanion::with_probe(Box::new(Vec::new)));
        f.ext = ext.with_live_probe(Box::new(move || {
            *reads.lock().unwrap() += 1;
            data.lock().unwrap().clone()
        }));
    }

    #[test]
    fn league_follows_the_live_client_api() {
        let mut f = fixture(serde_json::Value::Null);
        let data = Arc::new(Mutex::new(None));
        with_league_api(&mut f, data.clone(), Arc::default());
        f.ext.start(&f.ctx).unwrap();
        // Loading screen: the game runs, the API has nothing yet.
        f.set_procs(&["explorer.exe", "league of legends.exe"]);
        f.tick();
        assert_eq!(f.host.take_commands()[0], set_volume(49), "game mode");
        volume_event(&mut f, 49);
        assert!(f.ext.match_state().is_none());
        let step = |f: &mut Fixture, dead: bool, ended: bool, expected: u8| {
            *data.lock().unwrap() = Some(league_data(dead, ended));
            f.tick();
            assert_eq!(f.host.take_commands(), vec![set_volume(expected)], "dead {dead}, ended {ended}");
            volume_event(f, expected);
        };
        step(&mut f, false, false, 24); // alive: music down
        step(&mut f, true, false, 49); // dead: back while waiting to respawn
        step(&mut f, false, false, 24); // respawned
        step(&mut f, false, true, 49); // the nexus fell
        assert_eq!(f.ext.gsi_status(&f.ctx).last.map(|l| l.name), Some("League of Legends"));
        // The game closes: back to the volume from before the game.
        f.set_procs(&["explorer.exe"]);
        f.tick();
        assert!(f.host.take_commands().contains(&set_volume(70)));
        assert!(f.ext.match_state().is_none());
    }

    #[test]
    fn league_api_is_only_read_while_league_runs_and_can_be_off() {
        let data = Arc::new(Mutex::new(Some(league_data(false, false))));
        let reads = Arc::new(Mutex::new(0));
        let mut f = fixture(serde_json::Value::Null);
        with_league_api(&mut f, data.clone(), reads.clone());
        f.ext.start(&f.ctx).unwrap();
        f.set_procs(&["cs2.exe"]);
        f.tick();
        assert_eq!(*reads.lock().unwrap(), 0, "another game");
        let mut f = fixture(serde_json::json!({ "match_volume": { "league": false } }));
        with_league_api(&mut f, data, reads.clone());
        f.ext.start(&f.ctx).unwrap();
        f.set_procs(&["league of legends.exe"]);
        f.tick();
        assert_eq!(*reads.lock().unwrap(), 0, "switched off");
        assert!(f.ext.match_state().is_none());
    }

    #[test]
    fn game_mode_starting_mid_round_keeps_the_match_in_control() {
        let mut f = fixture(serde_json::Value::Null);
        f.ext.start(&f.ctx).unwrap();
        cs2_post(&mut f, Some("live"));
        assert_eq!(f.host.take_commands(), vec![set_volume(35)]);
        volume_event(&mut f, 35);
        // The game is only detected now: game mode lowers the calm level (70 -> 49)
        // and the live round follows (24).
        f.set_procs(&["cs2.exe"]);
        f.tick();
        let commands = f.host.take_commands();
        assert_eq!(commands[0], set_volume(24), "{commands:?}");
        volume_event(&mut f, 24);
        assert!(!f.ext.match_state().unwrap().overridden, "our own change");
        cs2_post(&mut f, Some("over"));
        assert_eq!(f.host.take_commands(), vec![set_volume(49)]);
        volume_event(&mut f, 49);
        f.set_procs(&["explorer.exe"]);
        f.tick();
        assert!(f.host.take_commands().contains(&set_volume(70)), "the volume from before the game");
    }

    // ---- Crash safety ---------------------------------------------------------

    /// The service is killed: no `stop()`, and the engine saved the volume
    /// playing at that moment. A new companion starts on the same data dir.
    fn crash_and_restart(f: &mut Fixture) {
        f.host.take_commands();
        f.ext = GameCompanion::with_probe({
            let p = f.procs.clone();
            Box::new(move || p.lock().unwrap().clone())
        });
        f.ext.start(&f.ctx).unwrap();
    }

    #[test]
    fn a_crash_during_game_mode_does_not_keep_the_lowered_volume() {
        let mut f = fixture(serde_json::Value::Null);
        f.set_procs(&["deadlock.exe"]);
        f.ext.start(&f.ctx).unwrap();
        assert_eq!(f.host.take_commands()[0], set_volume(49));
        volume_event(&mut f, 49);
        // Killed mid-game; the game is closed by the time the service is back.
        f.set_procs(&[]);
        crash_and_restart(&mut f);
        assert_eq!(f.host.take_commands(), vec![set_volume(70)], "the volume from before the game");
        assert!(!f.ctx.data_dir().join(RESTORE_FILE).exists());
        // Nothing left to do on the next start.
        crash_and_restart(&mut f);
        assert!(f.host.take_commands().is_empty());
    }

    #[test]
    fn a_crash_while_the_game_still_runs_lowers_from_the_real_volume() {
        let mut f = fixture(serde_json::Value::Null);
        f.set_procs(&["deadlock.exe"]);
        f.ext.start(&f.ctx).unwrap();
        volume_event(&mut f, 49);
        crash_and_restart(&mut f);
        assert_eq!(f.host.take_commands()[..2], [set_volume(70), set_volume(49)]);
        assert_eq!(f.ext.active().unwrap().applied.volume, Some((70, 49)), "not 49 -> 34");
        volume_event(&mut f, 70);
        volume_event(&mut f, 49);
        f.set_procs(&[]);
        f.tick();
        assert!(f.host.take_commands().contains(&set_volume(70)));
        assert!(!f.ctx.data_dir().join(RESTORE_FILE).exists(), "restored: nothing pending");
    }

    #[test]
    fn a_crash_during_a_live_round_brings_the_calm_volume_back() {
        let mut f = fixture(serde_json::Value::Null);
        f.ext.start(&f.ctx).unwrap();
        cs2_post(&mut f, Some("live"));
        assert_eq!(f.host.take_commands(), vec![set_volume(35)]);
        volume_event(&mut f, 35);
        crash_and_restart(&mut f);
        assert_eq!(f.host.take_commands(), vec![set_volume(70)]);
    }

    #[test]
    fn a_clean_stop_restores_and_leaves_nothing_pending() {
        let mut f = fixture(serde_json::Value::Null);
        f.ext.start(&f.ctx).unwrap();
        cs2_post(&mut f, Some("live"));
        volume_event(&mut f, 35);
        assert!(f.ctx.data_dir().join(RESTORE_FILE).is_file(), "saved while the music is down");
        f.host.take_commands();
        f.ext.stop(&f.ctx);
        assert_eq!(f.host.take_commands(), vec![set_volume(70)], "the match volume comes back too");
        assert!(!f.ctx.data_dir().join(RESTORE_FILE).exists());
    }

    #[test]
    fn after_a_crash_a_volume_the_user_chose_stays() {
        // The user took over during the game: their volume is kept.
        let mut f = fixture(serde_json::Value::Null);
        f.set_procs(&["deadlock.exe"]);
        f.ext.start(&f.ctx).unwrap();
        f.host.dispatch(Command::SetVolume { volume: 80 }).unwrap();
        volume_event(&mut f, 80);
        f.set_procs(&[]);
        crash_and_restart(&mut f);
        assert!(f.host.take_commands().is_empty());
        assert_eq!(f.host.snapshot().volume, 80);

        // The volume changed while the service was down (not one we set).
        let mut f = fixture(serde_json::Value::Null);
        f.set_procs(&["deadlock.exe"]);
        f.ext.start(&f.ctx).unwrap();
        volume_event(&mut f, 49);
        f.set_procs(&[]);
        f.host.snapshot.lock().volume = 55;
        crash_and_restart(&mut f);
        assert!(f.host.take_commands().is_empty());
        assert!(!f.ctx.data_dir().join(RESTORE_FILE).exists());
    }

    #[test]
    fn a_volume_we_set_long_ago_is_the_users_when_they_pick_it() {
        let mut f = fixture(serde_json::Value::Null);
        f.ext.start(&f.ctx).unwrap();
        cs2_post(&mut f, Some("live"));
        volume_event(&mut f, 35);
        cs2_post(&mut f, Some("over"));
        volume_event(&mut f, 70);
        f.host.take_commands();
        // Seconds later, in a calm moment, the user picks 35 themselves.
        for (_, at) in &mut f.ext.matched.as_mut().unwrap().ours {
            *at = Instant::now().checked_sub(Duration::from_secs(10)).unwrap();
        }
        f.host.snapshot.lock().volume = 35;
        volume_event(&mut f, 35);
        assert_eq!(f.ext.match_state().unwrap().calm_volume, 35, "the new calm level");
        cs2_post(&mut f, Some("live"));
        assert_eq!(f.host.take_commands(), vec![set_volume(17)], "half of the user's level");
    }
}
