//! Extensions: status of every extension registered in the daemon, plus the
//! settings of the Game companion (with the CS2 / Dota 2 match-aware volume),
//! a how-to for the now-playing files, the Discord status setup and the
//! anonymous usage count switch.
//! Both read and write through the extensions' own HTTP routes.

use crate::i18n::{tr, trf};
use crate::messages;
use crate::net::{Msg, Net};
use crate::state::Loadable;
use crate::theme::{self, Icon, palette};
use crate::views::{Cx, Intent};
use crate::widgets::form::Form;
use crate::widgets::{buttons, common};
use egui::{RichText, Ui, vec2};
use gengfi_model::diagnostics::{ExtensionState, ExtensionStatus};
use serde::{Deserialize, Serialize};

/// Id of the Game companion extension.
pub const COMPANION_ID: &str = "game-companion";
/// Id of the now-playing files extension.
pub const NOW_PLAYING_ID: &str = "now-playing";
/// Id of the Discord status extension.
pub const DISCORD_ID: &str = "discord";
/// Id of the anonymous usage count extension.
pub const USAGE_PING_ID: &str = "usage-ping";
/// Where Discord applications are created.
const DISCORD_PORTAL: &str = "https://discord.com/developers/applications";
/// Texts and fields don't stretch across a wide window.
const DETAILS_WIDTH: f32 = 760.0;
/// Status re-check after a save (the service connects on its next tick).
const DISCORD_RECHECK_AFTER_SAVE: std::time::Duration = std::time::Duration::from_secs(3);
/// Refresh of the match-aware volume status while a game is set up.
const GSI_RECHECK: std::time::Duration = std::time::Duration::from_secs(5);
/// Largest extra duck offered for the match-aware volume.
const MAX_MATCH_DUCK: u8 = 90;
/// Status re-check while waiting for the Discord app.
const DISCORD_RECHECK_WHILE_WAITING: std::time::Duration = std::time::Duration::from_secs(5);
/// Largest duck percentage offered by the slider.
const MAX_DUCK: u8 = 90;
/// Refresh of the "someone is talking" line while voice-chat ducking is on.
const VOICE_RECHECK: std::time::Duration = std::time::Duration::from_secs(1);
/// Duck percentage set by "Lower the music when a game starts" (the
/// companion's own default).
const DEFAULT_DUCK: u8 = 30;

/// `on_start` of the companion settings (unknown fields are kept as is).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OnStartCfg {
    pub volume: Option<u8>,
    pub duck_percent: Option<u8>,
    pub show_overlay: bool,
    /// Equalizer preset while a game runs (`None` = the user's own).
    pub equalizer: Option<String>,
    /// The preset only replaces the user's equalizer when theirs is off.
    pub keep_my_equalizer: bool,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl Default for OnStartCfg {
    fn default() -> Self {
        Self {
            volume: None,
            duck_percent: None,
            show_overlay: false,
            equalizer: None,
            keep_my_equalizer: true,
            extra: serde_json::Map::new(),
        }
    }
}

/// A user-added game.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GameEntry {
    pub name: String,
    pub processes: Vec<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

/// The companion settings, as edited here (mirror of the extension's config).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CompanionCfg {
    pub detect_known_games: bool,
    pub disabled_presets: Vec<String>,
    pub games: Vec<GameEntry>,
    pub detect_fullscreen: bool,
    pub on_start: OnStartCfg,
    pub match_volume: MatchVolumeCfg,
    pub voice: VoiceCfg,
    /// Relaxed games keep the music as it is (no volume change, no equalizer).
    #[serde(default = "yes")]
    pub chill_keeps_music: bool,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// `voice` of the companion settings: lower only the music while someone
/// talks in Discord, TeamSpeak or Mumble.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceCfg {
    pub enabled: bool,
    /// Music level while someone talks, in percent of the volume.
    pub level_percent: u8,
    /// 0..=100: higher reacts to quieter voices.
    pub sensitivity: u8,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl Default for VoiceCfg {
    fn default() -> Self {
        Self { enabled: false, level_percent: 35, sensitivity: 50, extra: serde_json::Map::new() }
    }
}

/// `voice` of `GET /ext/game-companion/status`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct VoiceStatusDoc {
    pub enabled: bool,
    pub talking: bool,
    /// Who is talking ("Discord", "TeamSpeak", "Mumble"...).
    pub app: Option<String>,
}

/// `GET /ext/game-companion/status` (only the part shown here).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct CompanionStatusDoc {
    pub voice: VoiceStatusDoc,
}

/// The live voice-chat line.
pub fn voice_status_text(status: &VoiceStatusDoc) -> String {
    match (status.talking, &status.app) {
        (true, Some(app)) => trf("Someone is talking in {app}: music lowered.", &[("app", app)]),
        (true, None) => tr("Someone is talking: music lowered.").to_owned(),
        (false, _) if status.enabled => tr("Listening. Nobody is talking right now.").to_owned(),
        (false, _) => tr("Not listening.").to_owned(),
    }
}

/// `match_volume` of the companion settings (CS2 / Dota 2 game state,
/// League of Legends Live Client Data).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MatchVolumeCfg {
    pub enabled: bool,
    pub duck_percent: u8,
    pub league: bool,
    pub rocket_league: bool,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl Default for MatchVolumeCfg {
    fn default() -> Self {
        Self { enabled: true, duck_percent: 50, league: true, rocket_league: true, extra: serde_json::Map::new() }
    }
}

/// One install of `GET /ext/game-companion/rocket-league`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct RocketInstallDoc {
    pub ini_path: String,
    pub ready: bool,
}

/// Connection to the game's Stats API.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct RocketLinkDoc {
    pub connected: bool,
    pub port: u16,
}

/// `GET /ext/game-companion/rocket-league`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct RocketDoc {
    pub installs: Vec<RocketInstallDoc>,
    pub ready: bool,
    pub can_undo: bool,
    pub link: Option<RocketLinkDoc>,
}

/// State text and whether it is good news, for the Rocket League row.
pub fn rocket_state_text(doc: &RocketDoc) -> (&'static str, bool) {
    if doc.installs.is_empty() {
        (tr("Not installed on this PC"), false)
    } else if !doc.ready {
        (tr("Not set up"), false)
    } else if doc.link.as_ref().is_some_and(|l| l.connected) {
        (tr("Connected to the game"), true)
    } else {
        (tr("Set up"), true)
    }
}

/// One game of `GET /ext/game-companion/gsi`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct GsiGameDoc {
    pub id: String,
    pub name: String,
    pub found: bool,
    pub installed: bool,
    pub cfg_path: Option<String>,
    pub launch_option: Option<String>,
}

/// Last game state received.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct GsiLastDoc {
    pub game: String,
    /// Display name (sent since League of Legends joined CS2 and Dota 2).
    pub name: String,
    /// `action`, `calm` or `idle`.
    pub moment: String,
}

/// `GET /ext/game-companion/gsi`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct GsiDoc {
    pub games: Vec<GsiGameDoc>,
    pub last: Option<GsiLastDoc>,
    pub last_secs_ago: Option<u64>,
}

/// Sentence about the last game state received, if any.
pub fn gsi_last_text(doc: &GsiDoc) -> Option<String> {
    let last = doc.last.as_ref()?;
    let fallback = if last.name.is_empty() { last.game.as_str() } else { last.name.as_str() };
    let game = doc.games.iter().find(|g| g.id == last.game).map_or(fallback, |g| g.name.as_str());
    let what = match last.moment.as_str() {
        "action" => tr("in action, music lowered"),
        "calm" => tr("calm moment, music back"),
        _ => tr("not in a match"),
    };
    let ago = doc.last_secs_ago.unwrap_or(0);
    let when = if ago < 2 { tr("just now").to_owned() } else { trf("{ago} s ago", &[("ago", &ago.to_string())]) };
    Some(trf("Last news from {game}: {what} ({when}).", &[("game", game), ("what", what), ("when", &when.to_string())]))
}

impl CompanionCfg {
    fn preset_enabled(&self, id: &str) -> bool {
        !self.disabled_presets.iter().any(|d| d.eq_ignore_ascii_case(id))
    }

    fn set_preset(&mut self, id: &str, on: bool) {
        self.disabled_presets.retain(|d| !d.eq_ignore_ascii_case(id));
        if !on {
            self.disabled_presets.push(id.to_owned());
            self.disabled_presets.sort();
        }
    }

    /// Adds a game from an executable name typed by the user. Returns an
    /// error sentence when the name is unusable or already listed.
    pub fn add_game(&mut self, input: &str, presets: &[PresetInfo]) -> Result<String, String> {
        let exe = input.trim().trim_matches('"').rsplit(['\\', '/']).next().unwrap_or_default().trim().to_owned();
        if exe.is_empty() {
            return Err(tr("Type the game's executable name, for example mygame.exe.").into());
        }
        let exe = if exe.to_lowercase().ends_with(".exe") { exe } else { format!("{exe}.exe") };
        let lower = exe.to_lowercase();
        let known = |p: &String| p.to_lowercase() == lower;
        if let Some(preset) = presets.iter().find(|p| p.processes.iter().any(known)) {
            return Err(trf(
                "{exe} is already in the list as {name}.",
                &[("exe", &exe.to_string()), ("name", &preset.name.to_string())],
            ));
        }
        if self.games.iter().any(|g| g.processes.iter().any(known)) {
            return Err(trf("{exe} is already in the list.", &[("exe", &exe.to_string())]));
        }
        let name = exe[..exe.len() - 4].to_owned();
        self.games.push(GameEntry { name: name.clone(), processes: vec![exe], enabled: true });
        Ok(name)
    }

    /// Duck percentage shown by the slider (0 = volume unchanged).
    pub fn duck(&self) -> u8 {
        self.on_start.duck_percent.unwrap_or(0).min(MAX_DUCK)
    }

    pub fn set_duck(&mut self, pct: u8) {
        self.on_start.duck_percent = Some(pct.min(MAX_DUCK));
        // The slider replaces an absolute `volume` set in config.toml.
        self.on_start.volume = None;
    }

    /// The music changes when a game starts (lowered, or set to a fixed volume).
    pub fn lowers_music(&self) -> bool {
        self.on_start.volume.is_some() || self.duck() > 0
    }

    /// Turns the lowering on (by the companion's default amount) or off.
    /// Does nothing when it is already as asked.
    pub fn set_lowers_music(&mut self, on: bool) {
        if on == self.lowers_music() {
            return;
        }
        self.set_duck(if on { DEFAULT_DUCK } else { 0 });
    }
}

/// A built-in known game.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct PresetInfo {
    pub id: String,
    pub name: String,
    pub processes: Vec<String>,
}

/// `GET /ext/game-companion/config`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct CompanionDoc {
    pub config: CompanionCfg,
    pub presets: Vec<PresetInfo>,
    pub running: Option<String>,
    pub overridden: bool,
}

/// "Use my equalizer in game" (Equalizer card): saves "Keep my equalizer"
/// as the companion's in-game equalizer, keeping every other setting.
pub fn keep_my_equalizer_in_game(client: &gengfi_client::Client) -> gengfi_model::Result<CompanionDoc> {
    let mut doc: CompanionDoc = client.ext_get(COMPANION_ID, "/config")?;
    doc.config.on_start.equalizer = None;
    client.ext_put(COMPANION_ID, "/config", &doc.config)
}

/// `GET /ext/now-playing/status`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct NowPlayingDoc {
    pub folder: String,
    pub text_file: String,
    pub json_file: Option<String>,
    pub cover_file: Option<String>,
    pub template: String,
    pub paused_template: String,
    pub idle_text: String,
    pub current_text: String,
    pub custom_folder: bool,
}

/// Body of `PUT /ext/now-playing/config`.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct TextSettings {
    pub template: String,
    pub paused_template: String,
    pub idle_text: String,
}

impl TextSettings {
    fn from_doc(doc: &NowPlayingDoc) -> Self {
        Self {
            template: doc.template.clone(),
            paused_template: doc.paused_template.clone(),
            idle_text: doc.idle_text.clone(),
        }
    }
}

/// Settings of the Discord extension (body of `PUT /ext/discord/config`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscordSettings {
    pub enabled: bool,
    /// Empty: Geng-fi's own Discord application.
    pub client_id: String,
    pub show_when_paused: bool,
    pub show_cover: bool,
    pub show_button: bool,
    /// Anyone who sees the profile may listen along.
    pub listen_along: bool,
}

/// `GET /ext/discord/status`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct DiscordDoc {
    #[serde(flatten)]
    pub settings: DiscordSettings,
    /// `off`, `waiting`, `connected` or `error`.
    pub state: String,
    pub user: Option<String>,
    pub error: Option<String>,
}

/// `GET /ext/usage-ping/status`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct UsagePingDoc {
    pub enabled: bool,
    pub has_server: bool,
    /// `off`, `no-server`, `waiting`, `ok` or `error`.
    pub state: String,
    pub last_ok_secs: Option<u64>,
    pub error: Option<String>,
}

/// Body of `PUT /ext/usage-ping/config`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
struct UsagePingSwitch {
    enabled: bool,
}

/// An application id Discord could accept (empty = Geng-fi's own).
pub fn valid_app_id(id: &str) -> bool {
    let id = id.trim();
    id.is_empty() || ((17..=20).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit()))
}

/// Game companion section state.
#[derive(Debug, Default)]
struct CompanionUi {
    doc: Loadable<CompanionDoc>,
    draft: Option<CompanionCfg>,
    new_game: String,
    add_error: Option<String>,
    saving: bool,
    gsi: Loadable<GsiDoc>,
    /// An install / removal is in flight.
    gsi_busy: bool,
    gsi_recheck_at: Option<std::time::Instant>,
    rocket: Loadable<RocketDoc>,
    /// A Rocket League setup / undo is in flight.
    rocket_busy: bool,
    rocket_recheck_at: Option<std::time::Instant>,
    /// Live voice-chat state (polled while the setting is on).
    voice: Option<VoiceStatusDoc>,
    voice_loading: bool,
    voice_recheck_at: Option<std::time::Instant>,
}

/// Now-playing section state.
#[derive(Debug, Default)]
struct NowPlayingUi {
    doc: Loadable<NowPlayingDoc>,
    draft: Option<TextSettings>,
    saving: bool,
}

/// Discord section state.
#[derive(Debug, Default)]
struct DiscordUi {
    doc: Loadable<DiscordDoc>,
    draft: Option<DiscordSettings>,
    saving: bool,
    /// When to ask the service for the connection state again.
    recheck_at: Option<std::time::Instant>,
}

/// Anonymous usage count section state.
#[derive(Debug, Default)]
struct UsagePingUi {
    doc: Loadable<UsagePingDoc>,
    saving: bool,
}

/// Extensions page state.
#[derive(Debug, Default)]
pub struct ExtensionsPage {
    pub list: Loadable<Vec<ExtensionStatus>>,
    /// The extension opened from the list (its id), shown alone.
    open: Option<String>,
    companion: CompanionUi,
    now_playing: NowPlayingUi,
    discord: DiscordUi,
    usage_ping: UsagePingUi,
}

/// Label and color of an extension state.
pub fn state_badge(state: ExtensionState) -> (&'static str, egui::Color32) {
    match state {
        ExtensionState::Running => (tr("Running"), palette::success()),
        ExtensionState::Registered => (tr("Registered"), palette::text_dim()),
        ExtensionState::Stopped => (tr("Stopped"), palette::text_faint()),
        ExtensionState::Failed => (tr("Failed"), palette::danger()),
        ExtensionState::Disabled => (tr("Disabled"), palette::text_faint()),
    }
}

/// Rocket League's Stats API state, with Set up / Undo.
fn rocket_row(
    ui: &mut Ui,
    cx: &mut Cx<'_>,
    rocket: &Loadable<RocketDoc>,
    busy: &mut bool,
    recheck_at: Option<std::time::Instant>,
) {
    match rocket {
        Loadable::Ready(doc) => {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Rocket League").color(palette::text()));
                let (text, good) = rocket_state_text(doc);
                ui.label(RichText::new(text).color(if good { palette::success() } else { palette::text_dim() }));
                let action = if !doc.installs.is_empty() && !doc.ready {
                    Some((
                        tr("Set up"),
                        "/rocket-league/setup",
                        trf("{name} is set up: restart the game if it's running", &[("name", "Rocket League")]),
                    ))
                } else if doc.can_undo {
                    Some((
                        tr("Undo"),
                        "/rocket-league/undo",
                        tr("Rocket League's settings file is back as it was").to_owned(),
                    ))
                } else {
                    None
                };
                ui.add_enabled_ui(!*busy, |ui| {
                    if let Some((label, path, done)) = action
                        && buttons::pill_button(ui, None, label, false).clicked()
                    {
                        *busy = true;
                        cx.net.fetch(move |client| Msg::Rocket {
                            done: Some(done),
                            result: client.ext_put(COMPANION_ID, path, &serde_json::json!({})),
                        });
                    }
                });
            });
            if let Some(at) = recheck_at {
                ui.ctx().request_repaint_after(at.saturating_duration_since(std::time::Instant::now()));
            }
        }
        Loadable::Failed(e) => {
            caption_wrapped(ui, &trf("Couldn't check Rocket League: {e}", &[("e", &messages::error(e))]));
        }
        Loadable::Idle | Loadable::Loading => {}
    }
}

fn caption_wrapped(ui: &mut Ui, text: &str) {
    ui.add(
        egui::Label::new(RichText::new(text).font(theme::regular(theme::size::CAPTION)).color(palette::text_faint()))
            .wrap(),
    );
}

fn body_wrapped(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).color(palette::text_dim())).wrap());
}

fn subheading(ui: &mut Ui, text: &str) {
    ui.add_space(14.0);
    ui.label(RichText::new(text).font(theme::strong(theme::size::BODY)).color(palette::text()));
    ui.add_space(4.0);
}

/// A switch with a label and an optional caption; returns `true` when toggled.
fn switch_row(ui: &mut Ui, on: bool, label: &str, caption: &str) -> bool {
    let mut toggled = false;
    ui.horizontal(|ui| {
        toggled = buttons::switch(ui, on, label).clicked();
        ui.add_space(4.0);
        ui.vertical(|ui| {
            ui.label(RichText::new(label).color(palette::text()));
            if !caption.is_empty() {
                caption_wrapped(ui, caption);
            }
        });
    });
    toggled
}

impl ExtensionsPage {
    pub fn reload(&mut self, net: &Net) {
        if self.list.ready().is_none() {
            self.list = Loadable::Loading;
        }
        net.fetch(|c| Msg::Extensions(c.extensions()));
    }

    pub fn apply(&mut self, result: gengfi_model::Result<Vec<ExtensionStatus>>) {
        self.list = Loadable::from_result(result);
    }

    /// Result of a companion settings load (`saved` = answer to a save).
    /// Returns a toast for the user.
    pub fn apply_companion(
        &mut self,
        saved: bool,
        result: gengfi_model::Result<CompanionDoc>,
    ) -> Option<Result<String, String>> {
        let c = &mut self.companion;
        c.saving = false;
        match result {
            Ok(doc) => {
                c.draft = Some(doc.config.clone());
                c.doc = Loadable::Ready(doc);
                saved.then(|| Ok(tr("Game companion settings saved").to_owned()))
            }
            Err(e) if saved => Some(Err(trf(
                "Couldn't save the Game companion settings: {message}",
                &[("message", &messages::error(&e))],
            ))),
            Err(e) => {
                c.doc = Loadable::Failed(e);
                None
            }
        }
    }

    /// Result of a now-playing status load or save.
    pub fn apply_now_playing(
        &mut self,
        saved: bool,
        result: gengfi_model::Result<NowPlayingDoc>,
    ) -> Option<Result<String, String>> {
        let n = &mut self.now_playing;
        n.saving = false;
        match result {
            Ok(doc) => {
                n.draft = Some(TextSettings::from_doc(&doc));
                n.doc = Loadable::Ready(doc);
                saved.then(|| Ok(tr("Now playing text saved").to_owned()))
            }
            Err(e) if saved => {
                Some(Err(trf("Couldn't save the text: {message}", &[("message", &messages::error(&e))])))
            }
            Err(e) => {
                n.doc = Loadable::Failed(e);
                None
            }
        }
    }

    /// Result of a companion status load (the live voice-chat line).
    pub fn apply_companion_status(&mut self, result: gengfi_model::Result<CompanionStatusDoc>) {
        let c = &mut self.companion;
        c.voice_loading = false;
        c.voice = result.ok().map(|doc| doc.voice);
        c.voice_recheck_at = Some(std::time::Instant::now() + VOICE_RECHECK);
    }

    /// Result of a match-aware volume status load, install or removal
    /// (`done` = the toast for a successful action).
    pub fn apply_gsi(
        &mut self,
        done: Option<String>,
        result: gengfi_model::Result<GsiDoc>,
    ) -> Option<Result<String, String>> {
        let c = &mut self.companion;
        c.gsi_busy = false;
        match result {
            Ok(doc) => {
                c.gsi_recheck_at =
                    doc.games.iter().any(|g| g.installed).then(|| std::time::Instant::now() + GSI_RECHECK);
                c.gsi = Loadable::Ready(doc);
                done.map(Ok)
            }
            Err(e) if done.is_some() => Some(Err(messages::error(&e))),
            Err(e) => {
                c.gsi = Loadable::Failed(e);
                None
            }
        }
    }

    /// Result of a Rocket League status load, setup or undo (`done` = the
    /// toast for a successful action).
    pub fn apply_rocket(
        &mut self,
        done: Option<String>,
        result: gengfi_model::Result<RocketDoc>,
    ) -> Option<Result<String, String>> {
        let c = &mut self.companion;
        c.rocket_busy = false;
        match result {
            Ok(doc) => {
                c.rocket_recheck_at = doc.ready.then(|| std::time::Instant::now() + GSI_RECHECK);
                c.rocket = Loadable::Ready(doc);
                done.map(Ok)
            }
            Err(e) if done.is_some() => Some(Err(messages::error(&e))),
            Err(e) => {
                c.rocket = Loadable::Failed(e);
                None
            }
        }
    }

    /// Result of a Discord status load or save.
    pub fn apply_discord(
        &mut self,
        saved: bool,
        result: gengfi_model::Result<DiscordDoc>,
    ) -> Option<Result<String, String>> {
        let d = &mut self.discord;
        d.saving = false;
        match result {
            Ok(doc) => {
                let now = std::time::Instant::now();
                d.recheck_at = if saved {
                    Some(now + DISCORD_RECHECK_AFTER_SAVE)
                } else if doc.state == "waiting" {
                    Some(now + DISCORD_RECHECK_WHILE_WAITING)
                } else {
                    None
                };
                // A background re-check keeps what the user is typing.
                if saved || d.draft.is_none() || d.draft.as_ref() == d.doc.ready().map(|old| &old.settings) {
                    d.draft = Some(doc.settings.clone());
                }
                d.doc = Loadable::Ready(doc);
                saved.then(|| Ok(tr("Discord settings saved").to_owned()))
            }
            Err(e) if saved => {
                Some(Err(trf("Couldn't save the Discord settings: {message}", &[("message", &messages::error(&e))])))
            }
            Err(e) => {
                d.doc = Loadable::Failed(e);
                None
            }
        }
    }

    /// Result of a usage count status load or switch.
    pub fn apply_usage_ping(
        &mut self,
        saved: bool,
        result: gengfi_model::Result<UsagePingDoc>,
    ) -> Option<Result<String, String>> {
        let u = &mut self.usage_ping;
        u.saving = false;
        match result {
            Ok(doc) => {
                let on = doc.enabled;
                u.doc = Loadable::Ready(doc);
                saved.then(|| {
                    Ok(if on { tr("You're counted again, thanks") } else { tr("Geng-fi won't send anything") }
                        .to_owned())
                })
            }
            Err(e) if saved => {
                Some(Err(trf("Couldn't change the setting: {message}", &[("message", &messages::error(&e))])))
            }
            Err(e) => {
                u.doc = Loadable::Failed(e);
                None
            }
        }
    }

    /// The switches of the Game companion shown in Settings, saved as soon as
    /// they are flipped.
    pub fn game_options(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, form: &mut Form) {
        let c = &mut self.companion;
        if matches!(c.doc, Loadable::Idle) {
            c.doc = Loadable::Loading;
            cx.net.fetch(|c| Msg::Companion { saved: false, result: c.ext_get(COMPANION_ID, "/config") });
        }
        if matches!(c.doc, Loadable::Failed(_)) {
            return not_running(ui, cx, form, tr("Game companion"));
        }
        let ready = c.doc.ready().is_some() && !c.saving;
        let mut cfg = c.doc.ready().map(|doc| doc.config.clone()).unwrap_or_default();
        let mut set: Option<fn(&mut CompanionCfg)> = None;
        ui.add_enabled_ui(ready, |ui| {
            let help = tr("It goes back up when the game closes.");
            if form.switch(ui, tr("Lower the music when a game starts"), help, cfg.lowers_music()) {
                set = Some(|c| c.set_lowers_music(!c.lowers_music()));
            }
            let help = tr("In Counter-Strike 2, Dota 2, League of Legends and Rocket League.");
            if form.switch(ui, tr("Lower the music during rounds"), help, cfg.match_volume.enabled) {
                set = Some(|c| c.match_volume.enabled = !c.match_volume.enabled);
            }
            let help = tr("In Discord, TeamSpeak or Mumble. Only the music goes down, and nothing is recorded.");
            if form.switch(ui, tr("Lower the music while friends talk"), help, cfg.voice.enabled) {
                set = Some(|c| c.voice.enabled = !c.voice.enabled);
            }
            // The overlay is drawn by Windows only.
            if cfg!(windows) {
                let help = tr(
                    "A small now-playing card on top of the game. Ctrl+Shift+Alt+O shows or hides it, Ctrl+Shift+Alt+I lets you drag it.",
                );
                if form.switch(ui, tr("In-game overlay"), help, cfg.on_start.show_overlay) {
                    set = Some(|c| c.on_start.show_overlay = !c.on_start.show_overlay);
                }
            }
        });
        if let Some(set) = set.filter(|_| ready) {
            set(&mut cfg);
            c.saving = true;
            cx.net.fetch(move |client| Msg::Companion {
                saved: true,
                result: client.ext_put(COMPANION_ID, "/config", &cfg),
            });
        }
    }

    /// Discord's switch, in Settings.
    pub fn discord_option(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, form: &mut Form) {
        let d = &mut self.discord;
        if matches!(d.doc, Loadable::Idle) {
            d.doc = Loadable::Loading;
            cx.net.fetch(|c| Msg::Discord { saved: false, result: c.ext_get(DISCORD_ID, "/status") });
        }
        if matches!(d.doc, Loadable::Failed(_)) {
            return not_running(ui, cx, form, tr("Show on Discord"));
        }
        let settings = d.doc.ready().map(|doc| doc.settings.clone());
        let on = settings.as_ref().is_some_and(|s| s.enabled);
        let help =
            tr("Your Discord friends see \"Listening to Geng-fi\" with the song. Turn it off to keep it private.");
        ui.add_enabled_ui(settings.is_some() && !d.saving, |ui| {
            if form.switch(ui, tr("Show on Discord"), help, on)
                && let Some(mut body) = settings
            {
                body.enabled = !on;
                d.saving = true;
                cx.net.fetch(move |client| Msg::Discord {
                    saved: true,
                    result: client.ext_put(DISCORD_ID, "/config", &body),
                });
            }
        });
    }

    /// The switch of the usage count, in Settings.
    pub fn usage_option(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, form: &mut Form) {
        let u = &mut self.usage_ping;
        if matches!(u.doc, Loadable::Idle) {
            u.doc = Loadable::Loading;
            cx.net.fetch(|c| Msg::UsagePing { saved: false, result: c.ext_get(USAGE_PING_ID, "/status") });
        }
        if matches!(u.doc, Loadable::Failed(_)) {
            return not_running(ui, cx, form, tr("Count me"));
        }
        let on = u.doc.ready().is_some_and(|doc| doc.enabled);
        let help = tr("Tells the author that one more copy is in use. Never your account or what you listen to.");
        ui.add_enabled_ui(u.doc.ready().is_some() && !u.saving, |ui| {
            if form.switch(ui, tr("Count me"), help, on) {
                u.saving = true;
                let body = UsagePingSwitch { enabled: !on };
                cx.net.fetch(move |client| Msg::UsagePing {
                    saved: true,
                    result: client.ext_put(USAGE_PING_ID, "/config", &body),
                });
            }
        });
    }

    fn ensure_details(&mut self, net: &Net, list: &[ExtensionStatus]) {
        let running = |id: &str| list.iter().any(|e| e.id == id && e.state == ExtensionState::Running);
        if running(COMPANION_ID) && matches!(self.companion.doc, Loadable::Idle) {
            self.companion.doc = Loadable::Loading;
            net.fetch(|c| Msg::Companion { saved: false, result: c.ext_get(COMPANION_ID, "/config") });
        }
        let c = &mut self.companion;
        let gsi_due = c.gsi_recheck_at.is_some_and(|t| std::time::Instant::now() >= t) && !c.gsi_busy;
        if running(COMPANION_ID) && (matches!(c.gsi, Loadable::Idle) || gsi_due) {
            if matches!(c.gsi, Loadable::Idle) {
                c.gsi = Loadable::Loading;
            }
            c.gsi_recheck_at = None;
            net.fetch(|c| Msg::Gsi { done: None, result: c.ext_get(COMPANION_ID, "/gsi") });
        }
        let rocket_due = c.rocket_recheck_at.is_some_and(|t| std::time::Instant::now() >= t) && !c.rocket_busy;
        if running(COMPANION_ID) && (matches!(c.rocket, Loadable::Idle) || rocket_due) {
            if matches!(c.rocket, Loadable::Idle) {
                c.rocket = Loadable::Loading;
            }
            c.rocket_recheck_at = None;
            net.fetch(|c| Msg::Rocket { done: None, result: c.ext_get(COMPANION_ID, "/rocket-league") });
        }
        let voice_on = c.doc.ready().is_some_and(|d| d.config.voice.enabled);
        let voice_due = c.voice_recheck_at.is_none_or(|t| std::time::Instant::now() >= t);
        if running(COMPANION_ID) && voice_on && voice_due && !c.voice_loading {
            c.voice_loading = true;
            c.voice_recheck_at = None;
            net.fetch(|c| Msg::CompanionStatus(c.ext_get(COMPANION_ID, "/status")));
        }
        if running(NOW_PLAYING_ID) && matches!(self.now_playing.doc, Loadable::Idle) {
            self.now_playing.doc = Loadable::Loading;
            net.fetch(|c| Msg::NowPlaying { saved: false, result: c.ext_get(NOW_PLAYING_ID, "/status") });
        }
        let d = &mut self.discord;
        let due = d.recheck_at.is_some_and(|t| std::time::Instant::now() >= t) && !d.saving;
        if running(DISCORD_ID) && (matches!(d.doc, Loadable::Idle) || due) {
            if matches!(d.doc, Loadable::Idle) {
                d.doc = Loadable::Loading;
            }
            d.recheck_at = None;
            net.fetch(|c| Msg::Discord { saved: false, result: c.ext_get(DISCORD_ID, "/status") });
        }
        if running(USAGE_PING_ID) && matches!(self.usage_ping.doc, Loadable::Idle) {
            self.usage_ping.doc = Loadable::Loading;
            net.fetch(|c| Msg::UsagePing { saved: false, result: c.ext_get(USAGE_PING_ID, "/status") });
        }
    }

    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, overlay_url: &str) {
        common::page_title(ui, tr("Extensions"), Some(tr("Add-ons running inside the player service")));
        let list = match &self.list {
            Loadable::Idle | Loadable::Loading => {
                common::loading(ui, tr("Loading extensions…"));
                return;
            }
            Loadable::Failed(e) => {
                if common::error_state(ui, cx, e) {
                    cx.emit(Intent::Reload);
                }
                return;
            }
            Loadable::Ready(list) => list.clone(),
        };
        if list.is_empty() {
            common::empty_state(
                ui,
                Icon::Extensions,
                tr("No extensions"),
                tr(
                    "Turn extensions on in the config file ([extensions] enabled = [...]) and restart Geng-fi. The path is in Settings, under Help and tools.",
                ),
            );
            if buttons::pill_button(ui, Some(Icon::Refresh), tr("Refresh"), false).clicked() {
                cx.emit(Intent::Reload);
            }
            return;
        }
        self.ensure_details(cx.net, &list);
        // One extension open: it alone, full size, with a way back to the list.
        if let Some(ext) = self.open.as_ref().and_then(|id| list.iter().find(|e| &e.id == id)) {
            let back = ui.input(|i| i.pointer.button_clicked(egui::PointerButton::Extra1))
                || buttons::pill_button(ui, Some(Icon::Back), tr("All extensions"), false).clicked();
            ui.add_space(theme::space::L);
            ui.scope(|ui| {
                ui.set_max_width(DETAILS_WIDTH);
                self.extension_details(ui, cx, ext, overlay_url);
            });
            if back {
                self.open = None;
            }
            return;
        }
        self.open = None;
        for ext in &list {
            if extension_row(ui, ext).clicked() {
                self.open = Some(ext.id.clone());
                ui.scroll_to_cursor(Some(egui::Align::TOP));
            }
            ui.add_space(8.0);
        }
        ui.add_space(4.0);
        if buttons::pill_button(ui, Some(Icon::Refresh), tr("Refresh"), false).clicked() {
            self.companion.doc = Loadable::Idle;
            self.companion.gsi = Loadable::Idle;
            self.companion.rocket = Loadable::Idle;
            self.now_playing.doc = Loadable::Idle;
            self.discord.doc = Loadable::Idle;
            self.usage_ping.doc = Loadable::Idle;
            cx.emit(Intent::Reload);
        }
    }

    /// Everything about one extension: its header, then its settings.
    fn extension_details(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, ext: &ExtensionStatus, overlay_url: &str) {
        extension_header(ui, ext);
        if ext.state == ExtensionState::Running {
            match ext.id.as_str() {
                COMPANION_ID => self.companion_section(ui, cx),
                NOW_PLAYING_ID => self.now_playing_section(ui, cx, overlay_url),
                DISCORD_ID => self.discord_section(ui, cx),
                crate::offline::OFFLINE_ID => offline_section(ui, cx),
                USAGE_PING_ID => self.usage_ping_section(ui, cx),
                _ => {}
            }
        } else if matches!(
            ext.id.as_str(),
            COMPANION_ID | NOW_PLAYING_ID | DISCORD_ID | USAGE_PING_ID | crate::offline::OFFLINE_ID
        ) && ext.state != ExtensionState::Failed
        {
            ui.add_space(6.0);
            caption_wrapped(
                ui,
                &trf(
                    "Not running. Add \"{id}\" to [extensions] enabled in the config file, then restart Geng-fi.",
                    &[("id", &ext.id.to_string())],
                ),
            );
        }
    }

    fn companion_section(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let c = &mut self.companion;
        let doc = match &c.doc {
            Loadable::Idle | Loadable::Loading => {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(14.0).color(palette::text_dim()));
                    ui.label(RichText::new(tr("Loading the companion settings…")).color(palette::text_dim()));
                });
                return;
            }
            Loadable::Failed(e) => {
                ui.add_space(8.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(trf("Couldn't load the settings: {e}", &[("e", &messages::error(e))]))
                            .color(palette::danger()),
                    )
                    .wrap(),
                );
                if buttons::pill_button(ui, Some(Icon::Refresh), tr("Try again"), false).clicked() {
                    c.doc = Loadable::Idle;
                }
                return;
            }
            Loadable::Ready(doc) => doc.clone(),
        };
        let Some(draft) = c.draft.as_mut() else { return };

        ui.add_space(8.0);
        let status = match &doc.running {
            Some(game) => trf("Game mode is on: {game} detected.", &[("game", &game.to_string())]),
            None => tr("No game detected right now.").to_owned(),
        };
        ui.label(RichText::new(status).color(if doc.running.is_some() {
            palette::accent()
        } else {
            palette::text_dim()
        }));
        caption_wrapped(
            ui,
            tr(
                "Read-only and anti-cheat safe: it only looks at process names and whether a fullscreen app is in front.",
            ),
        );

        subheading(ui, tr("Detection"));
        if switch_row(
            ui,
            draft.detect_known_games,
            tr("Known games"),
            tr("Detects the games checked below, plus the ones you add."),
        ) {
            draft.detect_known_games = !draft.detect_known_games;
        }
        ui.add_space(6.0);
        if switch_row(
            ui,
            draft.detect_fullscreen,
            tr("Any fullscreen app"),
            tr("Treats any fullscreen app as a game (shown as \"Fullscreen app\"). Fullscreen videos count too."),
        ) {
            draft.detect_fullscreen = !draft.detect_fullscreen;
        }

        subheading(ui, tr("Games"));
        ui.add_enabled_ui(draft.detect_known_games, |ui| {
            let columns = if ui.available_width() > 620.0 { 3 } else { 2 };
            let col_w = (ui.available_width() / columns as f32 - 8.0).max(120.0);
            egui::Grid::new("companion-presets")
                .num_columns(columns)
                .spacing(vec2(8.0, 4.0))
                .min_col_width(col_w)
                .show(ui, |ui| {
                    for (i, preset) in doc.presets.iter().enumerate() {
                        let mut on = draft.preset_enabled(&preset.id);
                        if ui.checkbox(&mut on, &preset.name).on_hover_text(preset.processes.join(", ")).changed() {
                            draft.set_preset(&preset.id, on);
                        }
                        if (i + 1) % columns == 0 {
                            ui.end_row();
                        }
                    }
                });
            let mut remove = None;
            for (i, game) in draft.games.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut game.enabled, &game.name).on_hover_text(game.processes.join(", "));
                    ui.label(
                        RichText::new(game.processes.join(", "))
                            .font(theme::regular(theme::size::CAPTION))
                            .color(palette::text_faint()),
                    );
                    if buttons::icon_button(ui, Icon::Close, 10.0, tr("Remove this game")).clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                draft.games.remove(i);
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let response = ui.add(
                    egui::TextEdit::singleline(&mut c.new_game)
                        .hint_text(tr("Add a game: mygame.exe"))
                        .desired_width(240.0),
                );
                let submitted = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (buttons::pill_button(ui, Some(Icon::Add), tr("Add"), false).clicked() || submitted)
                    && !c.new_game.trim().is_empty()
                {
                    match draft.add_game(&c.new_game, &doc.presets) {
                        Ok(_) => {
                            c.new_game.clear();
                            c.add_error = None;
                        }
                        Err(e) => c.add_error = Some(e),
                    }
                }
            });
            match &c.add_error {
                Some(e) => {
                    ui.label(RichText::new(e).font(theme::regular(theme::size::CAPTION)).color(palette::danger()));
                }
                None => caption_wrapped(ui, tr("Find the name in Task Manager → Details while the game runs.")),
            }
        });

        subheading(ui, tr("While a game runs"));
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("Lower the volume by")).color(palette::text()));
            let mut duck = draft.duck();
            let slider = egui::Slider::new(&mut duck, 0..=MAX_DUCK).suffix(" %").show_value(true);
            if common::slider(ui, slider).changed() {
                draft.set_duck(duck);
            }
        });
        if let Some(volume) = draft.on_start.volume {
            caption_wrapped(
                ui,
                &trf(
                    "The config file sets the volume to {volume} % instead; moving the slider replaces that.",
                    &[("volume", &volume.to_string())],
                ),
            );
        } else {
            caption_wrapped(
                ui,
                tr("0 % keeps the volume as is. It's restored when the game closes, unless you changed it meanwhile."),
            );
        }
        ui.add_space(6.0);
        if switch_row(
            ui,
            draft.on_start.show_overlay,
            tr("Show the overlay"),
            tr(
                "Off by default. A small click-through now-playing card on top of the game, hidden again when it closes.",
            ),
        ) {
            draft.on_start.show_overlay = !draft.on_start.show_overlay;
        }
        ui.add_space(6.0);
        ui.label(RichText::new(tr("Equalizer")).color(palette::text()));
        ui.horizontal_wrapped(|ui| {
            let current = draft.on_start.equalizer.clone();
            if buttons::chip(ui, tr("Keep my equalizer"), current.is_none()).clicked() {
                draft.on_start.equalizer = None;
            }
            for id in ["competitive", "low_volume", "vocal"] {
                let Some(p) = gengfi_model::settings::eq_preset(id) else { continue };
                if buttons::chip(ui, tr(p.label), current.as_deref() == Some(id)).on_hover_text(tr(p.hint)).clicked() {
                    draft.on_start.equalizer = Some(id.to_owned());
                }
            }
        });
        if draft.on_start.equalizer.is_some() {
            ui.add_space(4.0);
            if switch_row(
                ui,
                draft.on_start.keep_my_equalizer,
                tr("Only when my equalizer is off"),
                tr("If you turned your own equalizer on, it stays on in game."),
            ) {
                draft.on_start.keep_my_equalizer = !draft.on_start.keep_my_equalizer;
            }
        }
        caption_wrapped(
            ui,
            tr(
                "Competitive turns down the music's mids, where footsteps and voice chat are. Your equalizer comes back when the game closes.",
            ),
        );

        if switch_row(
            ui,
            draft.chill_keeps_music,
            tr("Leave the music alone in relaxed games"),
            tr(
                "Driving, flight, farming and building games (Euro Truck Simulator, Stardew Valley…) keep your volume and equalizer.",
            ),
        ) {
            draft.chill_keeps_music = !draft.chill_keeps_music;
        }

        subheading(ui, tr("Match-aware volume (CS2, Dota 2, League of Legends, Rocket League)"));
        if switch_row(
            ui,
            draft.match_volume.enabled,
            tr("Lower the music during rounds"),
            tr(
                "The game tells Geng-fi when a round is live (or your hero is alive): the music goes down, then comes back during buy time, when you die, on pauses and between rounds.",
            ),
        ) {
            draft.match_volume.enabled = !draft.match_volume.enabled;
        }
        ui.add_enabled_ui(draft.match_volume.enabled, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("During the action, lower it by")).color(palette::text()));
                let mut duck = draft.match_volume.duck_percent.min(MAX_MATCH_DUCK);
                if common::slider(ui, egui::Slider::new(&mut duck, 0..=MAX_MATCH_DUCK).suffix(" %")).changed() {
                    draft.match_volume.duck_percent = duck;
                }
            });
            if switch_row(
                ui,
                draft.match_volume.league,
                tr("League of Legends: music back while you're dead"),
                tr(
                    "Read from Riot's official Live Client Data API while a match runs: the music goes down while your champion is alive and comes back while you wait to respawn and after the match. Nothing to set up.",
                ),
            ) {
                draft.match_volume.league = !draft.match_volume.league;
            }
            if switch_row(
                ui,
                draft.match_volume.rocket_league,
                tr("Rocket League: music back during goal replays"),
                tr(
                    "Read from the game's official Stats API: the music goes down while the ball is in play and comes back during goal replays, pauses and after the match. Click Set up once, then restart the game.",
                ),
            ) {
                draft.match_volume.rocket_league = !draft.match_volume.rocket_league;
            }
        });
        rocket_row(ui, cx, &c.rocket, &mut c.rocket_busy, c.rocket_recheck_at);
        ui.add_space(4.0);
        match &c.gsi {
            Loadable::Ready(gsi) => {
                for game in &gsi.games {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&game.name).color(palette::text()));
                        let (text, color) = match (game.installed, game.found) {
                            (true, _) => (tr("Set up"), palette::success()),
                            (false, true) => (tr("Not set up"), palette::text_dim()),
                            (false, false) => (tr("Not installed on this PC"), palette::text_faint()),
                        };
                        ui.label(RichText::new(text).color(color));
                        ui.add_enabled_ui(!c.gsi_busy, |ui| {
                            let (label, path, done) = if game.installed {
                                (
                                    tr("Remove"),
                                    "/gsi/uninstall",
                                    trf("Removed from {name}", &[("name", &game.name.to_string())]),
                                )
                            } else {
                                (
                                    tr("Set up"),
                                    "/gsi/install",
                                    trf(
                                        "{name} is set up: restart the game if it's running",
                                        &[("name", &game.name.to_string())],
                                    ),
                                )
                            };
                            if (game.found || game.installed) && buttons::pill_button(ui, None, label, false).clicked()
                            {
                                c.gsi_busy = true;
                                let body = serde_json::json!({ "game": game.id });
                                cx.net.fetch(move |client| Msg::Gsi {
                                    done: Some(done),
                                    result: client.ext_put(COMPANION_ID, path, &body),
                                });
                            }
                        });
                    });
                    if game.installed
                        && let Some(option) = &game.launch_option
                    {
                        caption_wrapped(
                            ui,
                            &trf(
                                "Also add {option} to {name}'s launch options (Steam → right-click the game → Properties).",
                                &[("option", &option.to_string()), ("name", &game.name.to_string())],
                            ),
                        );
                    }
                }
                if let Some(text) = gsi_last_text(gsi) {
                    caption_wrapped(ui, &text);
                }
                if let Some(at) = c.gsi_recheck_at {
                    ui.ctx().request_repaint_after(at.saturating_duration_since(std::time::Instant::now()));
                }
            }
            Loadable::Failed(e) => {
                caption_wrapped(ui, &trf("Couldn't check the games: {e}", &[("e", &messages::error(e))]))
            }
            Loadable::Idle | Loadable::Loading => caption_wrapped(ui, tr("Looking for the games…")),
        }
        caption_wrapped(
            ui,
            tr(
                "\"Set up\" puts a small text file in the game's cfg folder: Valve's official Game State Integration, which tools like SteelSeries GG also use. Nothing touches the game itself, so it's VAC-safe.",
            ),
        );

        subheading(ui, tr("Voice chat"));
        if switch_row(
            ui,
            draft.voice.enabled,
            tr("Lower the music while friends talk"),
            tr(
                "In Discord, TeamSpeak or Mumble. Only the music goes down, unlike Discord's attenuation, which lowers the game too. Nothing is recorded: Geng-fi only reads their output level, like the Windows volume mixer.",
            ),
        ) {
            draft.voice.enabled = !draft.voice.enabled;
        }
        ui.add_enabled_ui(draft.voice.enabled, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Music level while someone talks")).color(palette::text()));
                let mut level = draft.voice.level_percent.min(100);
                if common::slider(ui, egui::Slider::new(&mut level, 0..=100).suffix(" %")).changed() {
                    draft.voice.level_percent = level;
                }
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Sensitivity")).color(palette::text()));
                let mut sensitivity = draft.voice.sensitivity.min(100);
                if common::slider(ui, egui::Slider::new(&mut sensitivity, 0..=100).suffix(" %")).changed() {
                    draft.voice.sensitivity = sensitivity;
                }
            });
            caption_wrapped(ui, tr("Raise it if quiet voices don't lower the music, lower it if other sounds do."));
        });
        if doc.config.voice.enabled {
            ui.add_space(4.0);
            let (text, color) = match &c.voice {
                Some(status) => {
                    (voice_status_text(status), if status.talking { palette::accent() } else { palette::text_dim() })
                }
                None => (tr("Checking…").to_owned(), palette::text_faint()),
            };
            ui.label(RichText::new(text).color(color));
            if let Some(at) = c.voice_recheck_at {
                ui.ctx().request_repaint_after(at.saturating_duration_since(std::time::Instant::now()));
            }
        }

        ui.add_space(14.0);
        let dirty = c.draft.as_ref() != Some(&doc.config);
        ui.horizontal(|ui| {
            ui.add_enabled_ui(dirty && !c.saving, |ui| {
                if buttons::pill_button(ui, Some(Icon::Check), tr("Save"), true).clicked()
                    && let Some(cfg) = c.draft.clone()
                {
                    c.saving = true;
                    cx.net.fetch(move |client| Msg::Companion {
                        saved: true,
                        result: client.ext_put(COMPANION_ID, "/config", &cfg),
                    });
                }
                if buttons::pill_button(ui, None, tr("Revert"), false).clicked() {
                    c.draft = Some(doc.config.clone());
                    c.add_error = None;
                }
            });
            if c.saving {
                ui.add(egui::Spinner::new().size(14.0).color(palette::text_dim()));
            }
        });
        if doc.overridden {
            caption_wrapped(
                ui,
                tr("Saved here, these settings take priority over [extensions.game-companion] in the config file."),
            );
        }
    }

    fn now_playing_section(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, overlay_url: &str) {
        let n = &mut self.now_playing;
        ui.add_space(8.0);
        body_wrapped(
            ui,
            tr(
                "Writes what's playing into small files that OBS (or any streaming app) can show on stream. They update by themselves at every track change.",
            ),
        );
        ui.add_space(6.0);
        let file_row = |ui: &mut Ui, name: &str, what: &str| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(name).font(egui::TextStyle::Monospace.resolve(ui.style())).color(palette::text()),
                );
                ui.label(RichText::new(what).color(palette::text_dim()));
            });
        };
        let doc = match &n.doc {
            Loadable::Ready(doc) => Some(doc.clone()),
            _ => None,
        };
        let example = doc.as_ref().map_or_else(|| "{artist} - {title}".to_owned(), |d| d.template.clone());
        file_row(ui, "now_playing.txt", &trf("the text, like \"{example}\"", &[("example", &example.to_string())]));
        if doc.as_ref().is_none_or(|d| d.json_file.is_some()) {
            file_row(ui, "now_playing.json", tr("every detail, for scripts and custom widgets"));
        }
        if doc.as_ref().is_none_or(|d| d.cover_file.is_some()) {
            file_row(ui, "cover.jpg", tr("the album art"));
        }

        match &n.doc {
            Loadable::Idle | Loadable::Loading => {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(14.0).color(palette::text_dim()));
                    ui.label(RichText::new(tr("Finding the folder…")).color(palette::text_dim()));
                });
            }
            Loadable::Failed(e) => {
                ui.add_space(8.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(trf(
                            "Couldn't ask the player service for the folder: {e}",
                            &[("e", &messages::error(e))],
                        ))
                        .color(palette::danger()),
                    )
                    .wrap(),
                );
                if buttons::pill_button(ui, Some(Icon::Refresh), tr("Try again"), false).clicked() {
                    n.doc = Loadable::Idle;
                }
            }
            Loadable::Ready(_) => {}
        }
        if let Some(doc) = &doc {
            subheading(ui, tr("Folder"));
            ui.horizontal(|ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(&doc.folder)
                            .font(egui::TextStyle::Monospace.resolve(ui.style()))
                            .color(palette::text()),
                    )
                    .truncate(),
                );
            });
            ui.horizontal(|ui| {
                if buttons::pill_button(ui, None, tr("Open folder"), false).clicked() {
                    cx.emit(Intent::OpenFolder(doc.folder.clone()));
                }
                if buttons::pill_button(ui, Some(Icon::Copy), tr("Copy path"), false).clicked() {
                    cx.emit(Intent::Copy(doc.folder.clone()));
                }
            });
        }

        subheading(ui, tr("Show it in OBS"));
        for (i, step) in [
            tr("In OBS, under Sources, click + and choose Text (GDI+)."),
            tr("Tick \"Read from file\" and pick now_playing.txt in the folder above."),
            tr("For the cover: + → Image, then pick cover.jpg in the same folder."),
        ]
        .iter()
        .enumerate()
        {
            ui.horizontal_top(|ui| {
                ui.label(RichText::new(format!("{}.", i + 1)).color(palette::accent()));
                body_wrapped(ui, step);
            });
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(tr(
                    "Tip: for a ready-made animated card, add a Browser source with the overlay URL instead.",
                ))
                .color(palette::text_dim()),
            );
            ui.add_enabled_ui(!overlay_url.is_empty(), |ui| {
                if buttons::pill_button(ui, Some(Icon::Copy), tr("Copy overlay URL"), false).clicked() {
                    cx.emit(Intent::Copy(overlay_url.to_owned()));
                }
                if buttons::pill_button(ui, Some(Icon::Copy), tr("With lyrics"), false)
                    .on_hover_text(tr("The same card, showing the line being sung under the title"))
                    .clicked()
                {
                    let sep = if overlay_url.contains('?') { "&" } else { "?" };
                    cx.emit(Intent::Copy(format!("{overlay_url}{sep}lyrics=1")));
                }
            });
        });

        let (Some(doc), Some(draft)) = (doc, n.draft.as_mut()) else { return };
        subheading(ui, tr("Text"));
        egui::Grid::new("now-playing-text").num_columns(2).spacing(vec2(16.0, 8.0)).show(ui, |ui| {
            for (label, value, hint) in [
                (tr("Template"), &mut draft.template, "{artist} - {title}"),
                (tr("While paused"), &mut draft.paused_template, tr("Same as the template")),
                (tr("When nothing plays"), &mut draft.idle_text, tr("Empty")),
            ] {
                ui.label(RichText::new(label).color(palette::text_dim()));
                ui.add(
                    egui::TextEdit::singleline(value)
                        .hint_text(hint)
                        .desired_width((ui.available_width()).clamp(200.0, 420.0)),
                );
                ui.end_row();
            }
        });
        caption_wrapped(ui, tr("Placeholders: {title} {artist} {album} {status} {duration} {position} {url} {liked}"));
        if !doc.current_text.is_empty() {
            caption_wrapped(
                ui,
                &trf("Right now the file says: {current_text}", &[("current_text", &doc.current_text.to_string())]),
            );
        }
        ui.add_space(8.0);
        let dirty = Some(&*draft) != Some(&TextSettings::from_doc(&doc));
        let valid = !draft.template.trim().is_empty();
        ui.horizontal(|ui| {
            ui.add_enabled_ui(dirty && valid && !n.saving, |ui| {
                if buttons::pill_button(ui, Some(Icon::Check), tr("Save"), true).clicked() {
                    n.saving = true;
                    let body = draft.clone();
                    cx.net.fetch(move |client| Msg::NowPlaying {
                        saved: true,
                        result: client.ext_put(NOW_PLAYING_ID, "/config", &body),
                    });
                }
            });
            ui.add_enabled_ui(dirty && !n.saving, |ui| {
                if buttons::pill_button(ui, None, tr("Revert"), false).clicked() {
                    *draft = TextSettings::from_doc(&doc);
                }
            });
            if n.saving {
                ui.add(egui::Spinner::new().size(14.0).color(palette::text_dim()));
            }
        });
        if !valid {
            ui.label(
                RichText::new(tr("The template can't be empty. Try {artist} - {title}."))
                    .font(theme::regular(theme::size::CAPTION))
                    .color(palette::danger()),
            );
        }
    }

    fn discord_section(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let d = &mut self.discord;
        if let Some(at) = d.recheck_at {
            ui.ctx().request_repaint_after(at.saturating_duration_since(std::time::Instant::now()));
        }
        ui.add_space(8.0);
        body_wrapped(
            ui,
            tr(
                "Shows what you're listening to on your Discord profile, with the cover and a progress bar. Geng-fi only talks to the Discord app on this PC.",
            ),
        );
        let doc = match &d.doc {
            Loadable::Ready(doc) => doc.clone(),
            Loadable::Failed(e) => {
                ui.add_space(8.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(trf(
                            "Couldn't ask the player service about Discord: {e}",
                            &[("e", &messages::error(e))],
                        ))
                        .color(palette::danger()),
                    )
                    .wrap(),
                );
                if buttons::pill_button(ui, Some(Icon::Refresh), tr("Try again"), false).clicked() {
                    d.doc = Loadable::Idle;
                }
                return;
            }
            Loadable::Idle | Loadable::Loading => {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(14.0).color(palette::text_dim()));
                    ui.label(RichText::new(tr("Checking Discord…")).color(palette::text_dim()));
                });
                return;
            }
        };

        ui.add_space(8.0);
        let (dot, text) = match doc.state.as_str() {
            "connected" => (
                palette::success(),
                match &doc.user {
                    Some(user) => trf("Connected to Discord as {user}.", &[("user", &user.to_string())]),
                    None => tr("Connected to Discord.").to_owned(),
                },
            ),
            "waiting" => (palette::text_dim(), tr("Waiting for Discord: open the Discord app on this PC.").to_owned()),
            "error" => (palette::danger(), doc.error.clone().unwrap_or_else(|| "Couldn't reach Discord.".to_owned())),
            _ => (palette::text_faint(), tr("Off: nothing is shown on Discord.").to_owned()),
        };
        ui.horizontal_top(|ui| {
            ui.label(RichText::new("●").color(dot));
            ui.add(egui::Label::new(RichText::new(text).color(palette::text())).wrap());
        });

        let Some(draft) = d.draft.as_mut() else { return };
        ui.add_space(6.0);
        if switch_row(
            ui,
            draft.enabled,
            tr("Show on Discord"),
            tr("Your Discord friends see \"Listening to Geng-fi\" with the song. Turn it off to keep it private."),
        ) {
            draft.enabled = !draft.enabled;
        }

        subheading(ui, tr("Custom application (optional)"));
        ui.add(
            egui::TextEdit::singleline(&mut draft.client_id).hint_text(tr("Empty: Geng-fi's own")).desired_width(260.0),
        );
        let valid = valid_app_id(&draft.client_id);
        if valid {
            caption_wrapped(
                ui,
                tr(
                    "Leave it empty. To show another name after \"Listening to\", create an application in the Discord Developer Portal and paste its Application ID here.",
                ),
            );
            if buttons::pill_button(ui, None, tr("Open the Developer Portal"), false).clicked() {
                cx.emit(Intent::OpenUrl(DISCORD_PORTAL.to_owned()));
            }
        } else {
            ui.label(
                RichText::new(tr(
                    "The application ID is a long number (17 to 20 digits) from the General Information page.",
                ))
                .font(theme::regular(theme::size::CAPTION))
                .color(palette::danger()),
            );
        }

        subheading(ui, tr("On your profile"));
        if switch_row(
            ui,
            draft.show_when_paused,
            tr("While paused"),
            tr("Keep the status, marked paused, instead of clearing it."),
        ) {
            draft.show_when_paused = !draft.show_when_paused;
        }
        if switch_row(
            ui,
            draft.show_cover,
            tr("Album art"),
            tr("Discord downloads the cover from YouTube's image servers."),
        ) {
            draft.show_cover = !draft.show_cover;
        }
        if switch_row(
            ui,
            draft.show_button,
            tr("Buttons"),
            tr("\"Listen on Geng-fi\" opens the song in your friend's Geng-fi. \"What's Geng-fi?\" opens the website."),
        ) {
            draft.show_button = !draft.show_button;
        }
        if draft.show_button
            && switch_row(
                ui,
                draft.listen_along,
                tr("Friends can listen along from Discord"),
                tr(
                    "Anyone who sees your profile can join and follow what you play, whenever music is playing. It goes through Cloudflare, so your address stays hidden. The first time, Geng-fi downloads Cloudflare's program (20 to 55 MB).",
                ),
            )
        {
            draft.listen_along = !draft.listen_along;
        }
        ui.add_space(4.0);
        caption_wrapped(
            ui,
            tr(
                "Connected but nothing on your profile? In Discord, open User Settings → Activity Privacy and turn on \"Share your detected activities with others\".",
            ),
        );

        ui.add_space(8.0);
        let mut body = draft.clone();
        body.client_id = body.client_id.trim().to_owned();
        let dirty = body != doc.settings;
        ui.horizontal(|ui| {
            ui.add_enabled_ui(dirty && valid && !d.saving, |ui| {
                if buttons::pill_button(ui, Some(Icon::Check), tr("Save"), true).clicked() {
                    d.saving = true;
                    cx.net.fetch(move |client| Msg::Discord {
                        saved: true,
                        result: client.ext_put(DISCORD_ID, "/config", &body),
                    });
                }
            });
            ui.add_enabled_ui(dirty && !d.saving, |ui| {
                if buttons::pill_button(ui, None, tr("Revert"), false).clicked() {
                    *draft = doc.settings.clone();
                }
            });
            if d.saving {
                ui.add(egui::Spinner::new().size(14.0).color(palette::text_dim()));
            }
        });
    }
}

impl ExtensionsPage {
    fn usage_ping_section(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let u = &mut self.usage_ping;
        ui.add_space(8.0);
        body_wrapped(
            ui,
            tr(
                "Every few minutes Geng-fi tells its server that this copy is open, so the author knows how many people use it. It sends a random ID made on this PC, the Geng-fi version, and whether music is playing. Never your account, your name or what you listen to.",
            ),
        );
        let doc = match &u.doc {
            Loadable::Ready(doc) => doc.clone(),
            Loadable::Failed(e) => {
                ui.add_space(8.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(trf(
                            "Couldn't ask the player service about this: {e}",
                            &[("e", &messages::error(e))],
                        ))
                        .color(palette::danger()),
                    )
                    .wrap(),
                );
                if buttons::pill_button(ui, Some(Icon::Refresh), tr("Try again"), false).clicked() {
                    u.doc = Loadable::Idle;
                }
                return;
            }
            Loadable::Idle | Loadable::Loading => {
                ui.add_space(8.0);
                ui.add(egui::Spinner::new().size(14.0).color(palette::text_dim()));
                return;
            }
        };
        ui.add_space(8.0);
        let (dot, text) = match doc.state.as_str() {
            "ok" => (palette::success(), tr("On: this copy is counted.").to_owned()),
            "waiting" => (palette::text_dim(), tr("On: nothing sent yet.").to_owned()),
            "error" => (
                palette::text_dim(),
                trf(
                    "On, but the server didn't answer ({answer}). Geng-fi tries again in a few minutes.",
                    &[("answer", (doc.error.as_deref().unwrap_or(tr("no answer"))))],
                ),
            ),
            "no-server" => (palette::text_faint(), tr("This build has no stats server: nothing is sent.").to_owned()),
            _ => (palette::text_faint(), tr("Off: nothing is sent.").to_owned()),
        };
        ui.horizontal_top(|ui| {
            ui.label(RichText::new("●").color(dot));
            ui.add(egui::Label::new(RichText::new(text).color(palette::text())).wrap());
        });
        ui.add_space(6.0);
        ui.add_enabled_ui(!u.saving, |ui| {
            if switch_row(ui, doc.enabled, tr("Count me"), tr("Turn it off and Geng-fi sends nothing at all.")) {
                u.saving = true;
                let body = UsagePingSwitch { enabled: !doc.enabled };
                cx.net.fetch(move |client| Msg::UsagePing {
                    saved: true,
                    result: client.ext_put(USAGE_PING_ID, "/config", &body),
                });
            }
        });
    }
}

/// Name, version, state badge, id, description and errors of an extension.
/// Offline playlists: what is kept, progress, play / remove.
fn offline_section(ui: &mut Ui, cx: &mut Cx<'_>) {
    use crate::offline::{OfflineAction, progress_text, size_text};
    ui.add_space(8.0);
    body_wrapped(
        ui,
        tr(
            "Playlists you keep offline are downloaded in the background and play from your disk, even without a connection. Open a playlist and press Keep offline.",
        ),
    );
    let Some(doc) = cx.offline.doc.clone() else {
        ui.add_space(6.0);
        match &cx.offline.unavailable {
            Some(e) => caption_wrapped(ui, &trf("Couldn't read the offline playlists: {e}", &[("e", e)])),
            None => caption_wrapped(ui, tr("Loading…")),
        }
        return;
    };
    ui.add_space(8.0);
    if doc.playlists.is_empty() {
        caption_wrapped(ui, tr("No playlist kept offline yet."));
    }
    let busy = cx.offline.busy;
    for p in &doc.playlists {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                let title = if p.title.is_empty() { p.id.as_str() } else { p.title.as_str() };
                if buttons::text_link(ui, title, theme::strong(theme::size::BODY), palette::text()).clicked() {
                    cx.navigate(crate::nav::Route::Playlist(p.id.clone()));
                }
                common::caption(ui, &progress_text(p));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_enabled_ui(!busy, |ui| {
                    if buttons::pill_button(ui, None, tr("Remove"), false).clicked() {
                        cx.emit(Intent::Offline(OfflineAction::Unpin(p.id.clone())));
                    }
                    if p.downloaded > 0 && buttons::pill_button(ui, Some(Icon::Play), tr("Play"), true).clicked() {
                        cx.emit(Intent::Offline(OfflineAction::Play(p.id.clone())));
                    }
                });
            });
        });
        ui.add_space(6.0);
    }
    ui.add_space(4.0);
    let mut line = trf(
        "{total_bytes} used of {max_bytes}",
        &[
            ("total_bytes", &(size_text(doc.total_bytes)).to_string()),
            ("max_bytes", &(size_text(doc.max_bytes)).to_string()),
        ],
    );
    if let Some(current) = &doc.current {
        line.push_str(&format!(" · {current}"));
    } else if doc.pending > 0 {
        line.push_str(&trf(" · {pending} songs waiting", &[("pending", &doc.pending.to_string())]));
    }
    caption_wrapped(ui, &line);
    if let Some(e) = &doc.error {
        ui.add(egui::Label::new(RichText::new(e).color(palette::danger())).wrap());
    }
    if !doc.playlists.is_empty() {
        ui.add_space(6.0);
        ui.add_enabled_ui(!busy, |ui| {
            if buttons::pill_button(ui, Some(Icon::Refresh), tr("Check for new songs"), false).clicked() {
                cx.emit(Intent::Offline(OfflineAction::Sync));
            }
        });
        caption_wrapped(
            ui,
            tr(
                "Pinned playlists are checked every 6 hours: added songs are downloaded, removed ones deleted. The space limit is max_gb in [extensions.offline] of the config file (10 GB by default).",
            ),
        );
    }
}

/// One extension in the list: name, state and a line of description; a click
/// opens it.
/// The line of an option whose extension does not answer.
fn not_running(ui: &mut Ui, cx: &mut Cx<'_>, form: &mut Form, title: &str) {
    let help = tr("Its extension is not running. Its page says why.");
    form.row(ui, title, help, 160.0, |ui| {
        if buttons::pill_button(ui, None, tr("Extensions"), false).clicked() {
            cx.navigate(crate::nav::Route::Extensions);
        }
    });
}

fn extension_row(ui: &mut Ui, ext: &ExtensionStatus) -> egui::Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 64.0), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let p = palette::current();
        let hovered = response.hovered();
        let painter = ui.painter();
        painter.rect_filled(rect, theme::radius_control(), if hovered { p.active } else { p.surface });
        buttons::focus_ring(ui, &response, rect, theme::radius_control());
        let (label, color) = state_badge(ext.state);
        let badge = painter.layout_no_wrap(label.to_owned(), theme::regular(theme::size::SECONDARY), color);
        let badge_rect = egui::Rect::from_center_size(
            egui::pos2(rect.right() - 40.0 - badge.size().x / 2.0, rect.center().y),
            badge.size(),
        );
        painter.circle_filled(badge_rect.left_center() - egui::vec2(12.0, 0.0), 3.5, color);
        painter.galley(badge_rect.min, badge, color);
        painter.text(
            egui::pos2(rect.right() - 20.0, rect.center().y),
            egui::Align2::CENTER_CENTER,
            Icon::Forward.glyph(),
            theme::icon_font(12.0),
            if hovered { p.text } else { p.text_faint },
        );
        let left = rect.left() + 20.0;
        let text_w = (badge_rect.left() - 32.0 - left).max(20.0);
        let name = tr(&ext.name);
        let title = common::paint_elided(
            ui,
            egui::pos2(left, rect.top() + 22.0),
            name,
            theme::display(theme::size::BODY),
            p.text,
            text_w,
        );
        let version_w = text_w - title.width() - 8.0;
        if version_w > 20.0 {
            common::paint_elided(
                ui,
                egui::pos2(title.right() + 8.0, rect.top() + 23.0),
                &format!("v{}", ext.version),
                theme::regular(theme::size::CAPTION),
                p.text_faint,
                version_w,
            );
        }
        let (line, line_color) = match &ext.last_error {
            Some(err) => (err.as_str(), p.danger),
            None if !ext.description.is_empty() => (tr(&ext.description), p.text_dim),
            None => (ext.id.as_str(), p.text_faint),
        };
        common::paint_elided(
            ui,
            egui::pos2(left, rect.top() + 44.0),
            line,
            theme::regular(theme::size::SECONDARY),
            line_color,
            text_w,
        );
    }
    buttons::speak(&response, egui::Role::Button, &ext.name);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn extension_header(ui: &mut Ui, ext: &ExtensionStatus) {
    ui.horizontal(|ui| {
        ui.label(theme::title(tr(&ext.name), theme::size::SECTION));
        ui.label(
            RichText::new(format!("v{}", ext.version))
                .font(theme::regular(theme::size::SECONDARY))
                .color(palette::text_faint()),
        );
        let (label, color) = state_badge(ext.state);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(label).font(theme::regular(theme::size::SECONDARY)).color(color));
            let (dot, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
            ui.painter().circle_filled(dot.center(), 3.5, color);
        });
    });
    ui.label(RichText::new(&ext.id).font(theme::regular(theme::size::CAPTION)).color(palette::text_faint()));
    if !ext.description.is_empty() {
        ui.add(egui::Label::new(RichText::new(tr(&ext.description)).color(palette::text_dim())).wrap());
    }
    if ext.events_dropped > 0 {
        ui.label(
            RichText::new(trf(
                "{events_dropped} events dropped (the extension is too slow)",
                &[("events_dropped", &ext.events_dropped.to_string())],
            ))
            .color(palette::text_dim()),
        );
    }
    if let Some(err) = &ext.last_error {
        ui.add(
            egui::Label::new(
                RichText::new(trf("{err}. Check the config file, then restart Geng-fi.", &[("err", &err.to_string())]))
                    .color(palette::danger()),
            )
            .wrap(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn presets() -> Vec<PresetInfo> {
        vec![PresetInfo { id: "cs2".into(), name: "Counter-Strike 2".into(), processes: vec!["cs2.exe".into()] }]
    }

    #[test]
    fn lowering_the_music_on_game_start() {
        let mut cfg = CompanionCfg::default();
        assert!(!cfg.lowers_music());
        cfg.set_lowers_music(true);
        assert_eq!(cfg.on_start.duck_percent, Some(DEFAULT_DUCK));
        assert!(cfg.lowers_music());
        // An amount chosen in Extensions is kept when turned on again.
        cfg.set_duck(60);
        cfg.set_lowers_music(true);
        assert_eq!(cfg.duck(), 60);
        cfg.set_lowers_music(false);
        assert_eq!(cfg.on_start.duck_percent, Some(0));
        assert!(!cfg.lowers_music());
        // A fixed volume from the config file counts as lowering; off removes it.
        cfg.on_start.volume = Some(20);
        assert!(cfg.lowers_music());
        cfg.set_lowers_music(false);
        assert_eq!(cfg.on_start.volume, None);
        assert!(!cfg.lowers_music());
    }

    #[test]
    fn companion_config_round_trips_unknown_fields() {
        let json = serde_json::json!({
            "detect_known_games": true,
            "disabled_presets": ["deadlock"],
            "games": [{"name": "Mine", "processes": ["mine.exe"]}],
            "detect_fullscreen": false,
            "on_start": {"volume": null, "duck_percent": 30, "show_overlay": true, "resume_playback": true},
            "on_stop": {"restore_volume": true, "hide_overlay": true, "pause": false},
            "poll_secs": 3
        });
        let cfg: CompanionCfg = serde_json::from_value(json.clone()).expect("parse");
        assert!(cfg.games[0].enabled);
        assert!(!cfg.preset_enabled("deadlock") && cfg.preset_enabled("cs2"));
        let back = serde_json::to_value(&cfg).expect("ser");
        assert_eq!(back["on_stop"], json["on_stop"]);
        assert_eq!(back["poll_secs"], 3);
        assert_eq!(back["on_start"]["resume_playback"], true);
    }

    #[test]
    fn game_equalizer_settings_round_trip() {
        // As served by the companion: the preset plus "keep my equalizer".
        let json = serde_json::json!({"on_start": {"equalizer": "competitive", "keep_my_equalizer": true}});
        let mut cfg: CompanionCfg = serde_json::from_value(json).unwrap();
        assert!(cfg.on_start.keep_my_equalizer);
        cfg.on_start.keep_my_equalizer = false;
        cfg.on_start.equalizer = None;
        let back = serde_json::to_value(&cfg).unwrap();
        assert_eq!(back["on_start"]["keep_my_equalizer"], false);
        assert_eq!(back["on_start"]["equalizer"], serde_json::Value::Null, "null = keep my equalizer");
        assert!(OnStartCfg::default().keep_my_equalizer, "same default as the companion");
    }

    #[test]
    fn adding_games() {
        let mut cfg = CompanionCfg::default();
        assert_eq!(cfg.add_game("  \"C:\\Games\\My Game\\MyGame.exe\" ", &presets()), Ok("MyGame".into()));
        assert_eq!(cfg.games[0].processes, vec!["MyGame.exe"]);
        assert_eq!(cfg.add_game("other", &presets()), Ok("other".into()));
        assert_eq!(cfg.games[1].processes, vec!["other.exe"]);
        assert!(cfg.add_game("mygame.EXE", &presets()).unwrap_err().contains("already"));
        assert!(cfg.add_game("CS2", &presets()).unwrap_err().contains("Counter-Strike 2"));
        assert!(cfg.add_game("   ", &presets()).is_err());
    }

    #[test]
    fn presets_and_duck() {
        let mut cfg = CompanionCfg::default();
        cfg.set_preset("cs2", false);
        cfg.set_preset("cs2", false);
        assert_eq!(cfg.disabled_presets, vec!["cs2"]);
        cfg.set_preset("CS2", true);
        assert!(cfg.disabled_presets.is_empty());
        cfg.on_start.volume = Some(20);
        cfg.set_duck(200);
        assert_eq!(cfg.duck(), MAX_DUCK);
        assert_eq!(cfg.on_start.volume, None, "the slider replaces an absolute volume");
    }

    #[test]
    fn match_volume_settings_and_status() {
        // Older configs without match_volume get the extension's defaults.
        let cfg: CompanionCfg = serde_json::from_value(serde_json::json!({ "detect_known_games": true })).unwrap();
        assert!(cfg.match_volume.enabled);
        assert_eq!(cfg.match_volume.duck_percent, 50);
        let back = serde_json::to_value(&cfg).unwrap();
        assert_eq!(
            back["match_volume"],
            serde_json::json!({ "enabled": true, "duck_percent": 50, "league": true, "rocket_league": true })
        );
        assert!(cfg.chill_keeps_music, "relaxed games keep the music unless turned off");
        assert_eq!(back["chill_keeps_music"], true);

        // What the companion serves on GET /gsi.
        let doc: GsiDoc = serde_json::from_value(serde_json::json!({
            "config": { "enabled": true, "duck_percent": 50 },
            "games": [
                { "id": "cs2", "name": "Counter-Strike 2", "found": true, "installed": true,
                  "cfg_path": "C:/x/gamestate_integration_gengfi.cfg", "launch_option": null },
                { "id": "dota2", "name": "Dota 2", "found": false, "installed": false,
                  "cfg_path": null, "launch_option": "-gamestateintegration" }
            ],
            "last": { "game": "cs2", "moment": "action", "at_ms": 1 },
            "last_secs_ago": 4,
            "match": null
        }))
        .unwrap();
        assert!(doc.games[0].installed && !doc.games[1].found);
        assert_eq!(
            gsi_last_text(&doc).as_deref(),
            Some("Last news from Counter-Strike 2: in action, music lowered (4 s ago).")
        );
        assert_eq!(gsi_last_text(&GsiDoc::default()), None);
    }

    #[test]
    fn rocket_league_status() {
        // What the companion serves on GET /rocket-league.
        let mut doc: RocketDoc = serde_json::from_value(serde_json::json!({
            "installs": [{ "ini_path": "D:/rocketleague/TAGame/Config/TAStatsAPI.ini", "ready": false }],
            "ready": false,
            "can_undo": false,
            "link": null
        }))
        .unwrap();
        assert_eq!(rocket_state_text(&doc), ("Not set up", false));
        doc.ready = true;
        assert_eq!(rocket_state_text(&doc), ("Set up", true));
        doc.link = Some(RocketLinkDoc { connected: true, port: 49123 });
        assert_eq!(rocket_state_text(&doc), ("Connected to the game", true));
        assert_eq!(rocket_state_text(&RocketDoc::default()), ("Not installed on this PC", false));
    }

    #[test]
    fn voice_chat_settings_and_status() {
        // Older configs without voice get the extension's defaults (off, 35 %).
        let cfg: CompanionCfg = serde_json::from_value(serde_json::json!({ "detect_known_games": true })).unwrap();
        assert_eq!(cfg.voice, VoiceCfg::default());
        assert!(!cfg.voice.enabled);
        assert_eq!(cfg.voice.level_percent, 35);
        // The app list edited in the config file is kept on save.
        let cfg: CompanionCfg = serde_json::from_value(serde_json::json!({
            "voice": { "enabled": true, "level_percent": 20, "sensitivity": 70, "apps": ["Discord.exe", "Vesktop.exe"] }
        }))
        .unwrap();
        let back = serde_json::to_value(&cfg).unwrap();
        assert_eq!(
            back["voice"],
            serde_json::json!({ "enabled": true, "level_percent": 20, "sensitivity": 70, "apps": ["Discord.exe", "Vesktop.exe"] })
        );

        // What the companion serves on GET /status.
        let doc: CompanionStatusDoc = serde_json::from_value(serde_json::json!({
            "running": null, "games": [], "detect_fullscreen": false, "poll_secs": 3,
            "voice": { "enabled": true, "talking": true, "app": "Discord" }
        }))
        .unwrap();
        assert_eq!(voice_status_text(&doc.voice), "Someone is talking in Discord: music lowered.");
        let quiet = VoiceStatusDoc { enabled: true, ..VoiceStatusDoc::default() };
        assert_eq!(voice_status_text(&quiet), "Listening. Nobody is talking right now.");
        assert_eq!(voice_status_text(&VoiceStatusDoc::default()), "Not listening.");
    }

    #[test]
    fn discord_application_ids() {
        assert!(valid_app_id("") && valid_app_id(" 123456789012345678 "));
        assert!(!valid_app_id("1234") && !valid_app_id("my geng-fi app") && !valid_app_id("123456789012345678901"));
    }

    #[test]
    fn discord_status_matches_the_extension() {
        // What gengfi-extensions' `discord` serves on GET /status.
        let json = serde_json::json!({
            "enabled": true,
            "client_id": "123456789012345678",
            "show_when_paused": false,
            "show_cover": true,
            "show_button": true,
            "listen_along": false,
            "state": "connected",
            "user": "Ghost Fan",
            "error": null,
        });
        let doc: DiscordDoc = serde_json::from_value(json).unwrap();
        assert_eq!(doc.settings.client_id, "123456789012345678");
        assert!(doc.settings.show_cover && !doc.settings.show_when_paused);
        assert_eq!((doc.state.as_str(), doc.user.as_deref()), ("connected", Some("Ghost Fan")));
        // The save body has exactly the extension's settings fields.
        let body = serde_json::to_value(&doc.settings).unwrap();
        let keys: Vec<&String> = body.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["client_id", "enabled", "listen_along", "show_button", "show_cover", "show_when_paused"]);
    }
}
