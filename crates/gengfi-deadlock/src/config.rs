//! `[extensions.game-companion]` configuration (the old `[extensions.deadlock]`
//! table is still accepted, see `gengfi-daemon`'s config loader).
//!
//! Effective watch list = the enabled built-in [`PRESETS`] (when
//! `detect_known_games`) + the enabled user `games`, plus the generic
//! "any fullscreen app" probe when `detect_fullscreen` is on.

use serde::{Deserialize, Serialize};

/// Companion settings. Every field has a default, so an absent table works.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CompanionConfig {
    /// Watch the built-in list of known games ([`PRESETS`]).
    pub detect_known_games: bool,
    /// Preset ids (see [`PRESETS`]) the user unchecked.
    pub disabled_presets: Vec<String>,
    /// User-added games (first match wins, checked after the presets).
    pub games: Vec<GameDef>,
    /// Treat any full-screen app as a game ("Fullscreen app").
    pub detect_fullscreen: bool,
    /// What to do when a watched game starts.
    pub on_start: OnStart,
    /// What to do when it stops.
    pub on_stop: OnStop,
    /// Process poll period in seconds (minimum 1).
    pub poll_secs: u64,
    /// Match-aware volume from Game State Integration (CS2, Dota 2).
    pub match_volume: MatchVolumeConfig,
    /// Lower the music while someone talks in a voice chat.
    pub voice: VoiceConfig,
}

/// `[extensions.game-companion.voice]`: lower only the music while someone
/// talks in Discord, TeamSpeak or Mumble (unlike Discord's own attenuation,
/// which lowers every other app, the game included).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceConfig {
    pub enabled: bool,
    /// Music level while someone talks, in percent of the volume (same
    /// perceptual scale as the volume slider).
    pub level_percent: u8,
    /// 0..=100: higher reacts to quieter voices (see [`VoiceConfig::threshold`]).
    pub sensitivity: u8,
    /// Executable names of the voice apps listened to (case-insensitive,
    /// `.exe` optional).
    pub apps: Vec<String>,
}

/// Voice apps watched by default.
pub const VOICE_APPS: &[&str] =
    &["Discord.exe", "DiscordPTB.exe", "DiscordCanary.exe", "ts3client_win64.exe", "TeamSpeak.exe", "mumble.exe"];

/// Most voice apps kept.
pub const MAX_VOICE_APPS: usize = 32;

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            level_percent: 35,
            sensitivity: 50,
            apps: VOICE_APPS.iter().map(|a| (*a).to_owned()).collect(),
        }
    }
}

impl VoiceConfig {
    /// Peak level (0..=1) above which a voice app counts as someone talking:
    /// -10 dBFS at sensitivity 0, -35 dBFS at 50, -60 dBFS at 100.
    pub fn threshold(&self) -> f32 {
        let db = -10.0 - 0.5 * f32::from(self.sensitivity.min(100));
        10f32.powf(db / 20.0)
    }

    /// Whether `exe` (any case) is one of the watched voice apps.
    pub fn watches(&self, exe: &str) -> bool {
        let exe = normalize_exe(exe);
        !exe.is_empty() && self.apps.iter().any(|a| normalize_exe(a) == exe)
    }

    fn sanitize(&mut self) {
        self.level_percent = self.level_percent.min(100);
        self.sensitivity = self.sensitivity.min(100);
        let mut seen = Vec::new();
        self.apps.retain_mut(|a| {
            *a = a.trim().to_owned();
            let key = normalize_exe(a);
            let keep = !key.is_empty() && !seen.contains(&key);
            seen.push(key);
            keep
        });
        self.apps.truncate(MAX_VOICE_APPS);
    }
}

/// `[extensions.game-companion.match_volume]`: what the CS2 / Dota 2 game
/// state does to the music (only once the GSI cfg is installed in the game).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MatchVolumeConfig {
    pub enabled: bool,
    /// How much lower the music plays during the action (live round, hero
    /// alive), in percent of the volume outside of it.
    pub duck_percent: u8,
    /// League of Legends: read Riot's Live Client Data API while the game
    /// runs (nothing to install), music back while dead and after the match.
    pub league: bool,
}

impl Default for MatchVolumeConfig {
    fn default() -> Self {
        Self { enabled: true, duck_percent: 50, league: true }
    }
}

impl MatchVolumeConfig {
    /// The volume during the action for a calm volume of `calm`.
    pub fn action_volume(&self, calm: u8) -> u8 {
        let pct = u32::from(self.duck_percent.min(100));
        (u32::from(calm) * (100 - pct) / 100) as u8
    }
}

impl Default for CompanionConfig {
    fn default() -> Self {
        Self {
            detect_known_games: true,
            disabled_presets: Vec::new(),
            games: Vec::new(),
            detect_fullscreen: false,
            on_start: OnStart::default(),
            on_stop: OnStop::default(),
            poll_secs: 3,
            match_volume: MatchVolumeConfig::default(),
            voice: VoiceConfig::default(),
        }
    }
}

/// Name reported for the generic full-screen detection.
pub const FULLSCREEN_LABEL: &str = "Fullscreen app";

/// Most user-added games kept.
pub const MAX_CUSTOM_GAMES: usize = 64;

/// A built-in known game.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub processes: &'static [&'static str],
}

impl Preset {
    pub fn to_game(self) -> GameDef {
        GameDef {
            name: self.name.into(),
            processes: self.processes.iter().map(|p| (*p).to_owned()).collect(),
            enabled: true,
        }
    }
}

/// Known games shipped with the companion. Process names only: nothing else
/// about a game is ever read.
pub const PRESETS: &[Preset] = &[
    Preset { id: "deadlock", name: "Deadlock", processes: &["deadlock.exe"] },
    Preset { id: "cs2", name: "Counter-Strike 2", processes: &["cs2.exe"] },
    Preset { id: "dota2", name: "Dota 2", processes: &["dota2.exe"] },
    Preset { id: "valorant", name: "Valorant", processes: &["VALORANT-Win64-Shipping.exe"] },
    Preset { id: "league", name: "League of Legends", processes: &["League of Legends.exe"] },
    Preset { id: "fortnite", name: "Fortnite", processes: &["FortniteClient-Win64-Shipping.exe"] },
    Preset { id: "apex", name: "Apex Legends", processes: &["r5apex.exe", "r5apex_dx12.exe"] },
    Preset { id: "overwatch", name: "Overwatch 2", processes: &["Overwatch.exe"] },
    Preset { id: "rocket-league", name: "Rocket League", processes: &["RocketLeague.exe"] },
    Preset { id: "roblox", name: "Roblox", processes: &["RobloxPlayerBeta.exe"] },
    Preset { id: "gta5", name: "GTA V", processes: &["GTA5.exe"] },
    Preset { id: "elden-ring", name: "Elden Ring", processes: &["eldenring.exe"] },
    Preset { id: "marvel-rivals", name: "Marvel Rivals", processes: &["Marvel-Win64-Shipping.exe"] },
    // Shooters
    Preset { id: "pubg", name: "PUBG: Battlegrounds", processes: &["TslGame.exe"] },
    Preset { id: "rainbow-six", name: "Rainbow Six Siege", processes: &["RainbowSix.exe", "RainbowSix_Vulkan.exe"] },
    Preset { id: "call-of-duty", name: "Call of Duty", processes: &["cod.exe"] },
    Preset { id: "battlefield-6", name: "Battlefield 6", processes: &["bf6.exe"] },
    Preset { id: "the-finals", name: "The Finals", processes: &["Discovery.exe"] },
    Preset { id: "tarkov", name: "Escape from Tarkov", processes: &["EscapeFromTarkov.exe"] },
    Preset { id: "rust", name: "Rust", processes: &["RustClient.exe"] },
    Preset { id: "destiny-2", name: "Destiny 2", processes: &["destiny2.exe"] },
    Preset { id: "helldivers-2", name: "Helldivers 2", processes: &["helldivers2.exe"] },
    Preset { id: "warframe", name: "Warframe", processes: &["Warframe.x64.exe"] },
    Preset { id: "tf2", name: "Team Fortress 2", processes: &["tf_win64.exe"] },
    Preset { id: "halo-infinite", name: "Halo Infinite", processes: &["HaloInfinite.exe"] },
    // Other genres
    Preset { id: "minecraft-bedrock", name: "Minecraft (Bedrock)", processes: &["Minecraft.Windows.exe"] },
    Preset { id: "wow", name: "World of Warcraft", processes: &["Wow.exe", "WowClassic.exe"] },
    Preset {
        id: "path-of-exile",
        name: "Path of Exile",
        processes: &["PathOfExile.exe", "PathOfExile_x64.exe", "PathOfExileSteam.exe", "PathOfExile_x64Steam.exe"],
    },
    Preset { id: "diablo-4", name: "Diablo IV", processes: &["Diablo IV.exe"] },
    Preset { id: "hearthstone", name: "Hearthstone", processes: &["Hearthstone.exe"] },
    Preset { id: "starcraft-2", name: "StarCraft II", processes: &["SC2_x64.exe"] },
    Preset { id: "osu", name: "osu!", processes: &["osu!.exe"] },
    Preset { id: "bg3", name: "Baldur's Gate 3", processes: &["bg3.exe", "bg3_dx11.exe"] },
    Preset { id: "cyberpunk-2077", name: "Cyberpunk 2077", processes: &["Cyberpunk2077.exe"] },
    Preset { id: "monster-hunter-wilds", name: "Monster Hunter Wilds", processes: &["MonsterHunterWilds.exe"] },
    Preset { id: "dead-by-daylight", name: "Dead by Daylight", processes: &["DeadByDaylight-Win64-Shipping.exe"] },
    Preset { id: "sea-of-thieves", name: "Sea of Thieves", processes: &["SoTGame.exe"] },
    Preset { id: "genshin", name: "Genshin Impact", processes: &["GenshinImpact.exe"] },
    Preset { id: "star-rail", name: "Honkai: Star Rail", processes: &["StarRail.exe"] },
    Preset { id: "ea-fc", name: "EA Sports FC", processes: &["FC25.exe", "FC26.exe"] },
];

impl CompanionConfig {
    /// Whether preset `id` is watched.
    pub fn preset_enabled(&self, id: &str) -> bool {
        self.detect_known_games && !self.disabled_presets.iter().any(|d| d.eq_ignore_ascii_case(id))
    }

    /// Every watched game, presets first, then the enabled user games.
    pub fn watched(&self) -> Vec<GameDef> {
        PRESETS
            .iter()
            .filter(|p| self.preset_enabled(p.id))
            .map(|p| p.to_game())
            .chain(self.games.iter().filter(|g| g.enabled).cloned())
            .collect()
    }

    /// Drops unusable entries and clamps values (applied to every loaded config).
    pub fn sanitize(&mut self) {
        for g in &mut self.games {
            g.name = g.name.trim().to_owned();
            g.processes = g.processes.iter().map(|p| p.trim().to_owned()).filter(|p| !p.is_empty()).collect();
            if g.name.is_empty()
                && let Some(first) = g.processes.first()
            {
                g.name = first.trim_end_matches(".exe").to_owned();
            }
        }
        self.games.retain(|g| !g.name.is_empty() && !g.processes.is_empty());
        self.games.truncate(MAX_CUSTOM_GAMES);
        self.disabled_presets.retain(|id| PRESETS.iter().any(|p| p.id.eq_ignore_ascii_case(id)));
        self.disabled_presets.sort();
        self.disabled_presets.dedup();
        self.poll_secs = self.poll_secs.clamp(1, 60);
        self.match_volume.duck_percent = self.match_volume.duck_percent.min(90);
        self.voice.sanitize();
        self.on_start.duck_percent = self.on_start.duck_percent.map(|p| p.min(100));
        self.on_start.volume = self.on_start.volume.map(|v| v.min(100));
        if self.on_start.equalizer.as_deref().is_some_and(|p| gengfi_model::settings::eq_preset(p).is_none()) {
            self.on_start.equalizer = None;
        }
    }
}

/// A game and the executable names that identify it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameDef {
    pub name: String,
    /// Executable names, case-insensitive, `.exe` optional (`deadlock.exe`).
    pub processes: Vec<String>,
    /// Unchecked entries are kept but not watched.
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

impl GameDef {
    /// Valve's Deadlock (`deadlock.exe`).
    pub fn deadlock() -> Self {
        PRESETS[0].to_game()
    }

    /// Whether one of `running` (lower-cased exe names) belongs to this game.
    pub fn matches(&self, running: &[String]) -> bool {
        self.processes
            .iter()
            .map(|p| normalize_exe(p))
            .any(|p| !p.is_empty() && running.iter().any(|r| normalize_exe(r) == p))
    }
}

/// Lower-cases and appends `.exe` when no extension is given.
pub fn normalize_exe(name: &str) -> String {
    let n = name.trim().to_lowercase();
    if n.is_empty()
        || n.ends_with(".exe")
        || n.rsplit_once('.').is_some_and(|(_, ext)| ext.len() <= 4 && !ext.contains(' '))
    {
        n
    } else {
        format!("{n}.exe")
    }
}

/// Actions applied when a game starts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OnStart {
    /// Absolute volume (0..=100). Takes precedence over `duck_percent`.
    pub volume: Option<u8>,
    /// Lower the current volume by this percentage (30 = 70 % of the volume).
    pub duck_percent: Option<u8>,
    /// Show the in-game overlay (off by default: the user opts in, from
    /// Settings or Extensions).
    pub show_overlay: bool,
    /// Start playback if paused/stopped with a track loaded.
    pub resume_playback: bool,
    /// Equalizer preset used while the game runs (`competitive` cuts the
    /// mids where footsteps are); `None` keeps the user's equalizer.
    pub equalizer: Option<String>,
    /// The preset only replaces an equalizer that is off: when the user turned
    /// theirs on, it stays on in game. On by default, also for configs saved
    /// before it existed.
    pub keep_my_equalizer: bool,
}

impl Default for OnStart {
    fn default() -> Self {
        Self {
            volume: None,
            duck_percent: Some(30),
            show_overlay: false,
            resume_playback: false,
            equalizer: Some("competitive".into()),
            keep_my_equalizer: true,
        }
    }
}

impl OnStart {
    /// Equalizer preset to use in game, given the user's own equalizer
    /// (`None`: the user's equalizer stays).
    pub fn game_equalizer(&self, mine: &gengfi_model::Equalizer) -> Option<&str> {
        if self.keep_my_equalizer && mine.enabled {
            return None;
        }
        self.equalizer.as_deref()
    }

    /// Volume to apply given the current one, if any change is configured.
    pub fn target_volume(&self, current: u8) -> Option<u8> {
        if let Some(v) = self.volume {
            return Some(v.min(100));
        }
        let pct = self.duck_percent.filter(|p| *p > 0)?.min(100);
        Some(((u16::from(current) * u16::from(100 - pct) + 50) / 100) as u8)
    }
}

/// Actions applied when the game stops.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OnStop {
    /// Restore the volume changed at start (skipped if the user changed it since).
    pub restore_volume: bool,
    /// Hide the overlay if the companion showed it.
    pub hide_overlay: bool,
    /// Pause playback.
    pub pause: bool,
}

impl Default for OnStop {
    fn default() -> Self {
        Self { restore_volume: true, hide_overlay: true, pause: false }
    }
}

/// Overlays `patch` onto `base` (objects merged key by key, recursively;
/// anything else replaced). Used to apply the GUI's saved settings over the
/// `config.toml` table.
pub fn merge_json(base: &mut serde_json::Value, patch: &serde_json::Value) {
    match (base, patch) {
        (serde_json::Value::Object(b), serde_json::Value::Object(p)) => {
            for (k, v) in p {
                merge_json(b.entry(k.clone()).or_insert(serde_json::Value::Null), v);
            }
        }
        (b, p) => *b = p.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_partial_tables() {
        let c: CompanionConfig = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(c, CompanionConfig::default());
        assert!(c.detect_known_games && !c.detect_fullscreen);
        assert_eq!(c.watched()[0].processes, vec!["deadlock.exe"]);
        assert_eq!(c.on_start.duck_percent, Some(30));
        let c: CompanionConfig = serde_json::from_value(serde_json::json!({
            "games": [{"name": "Minecraft", "processes": ["javaw"]}],
            "on_start": {"volume": 25},
            "on_stop": {"pause": true}
        }))
        .unwrap();
        assert_eq!(c.games[0].name, "Minecraft");
        assert!(c.games[0].enabled, "old entries without `enabled` are on");
        assert_eq!(c.on_start.volume, Some(25));
        assert!(!c.on_start.show_overlay, "the overlay is opt-in");
        assert!(c.on_stop.pause && c.on_stop.restore_volume);
    }

    #[test]
    fn old_deadlock_tables_still_work() {
        // A pre-rename [extensions.deadlock] table: Deadlock listed by hand.
        let c: CompanionConfig = serde_json::from_value(serde_json::json!({
            "games": [{"name": "Deadlock", "processes": ["deadlock.exe"]}],
            "poll_secs": 5
        }))
        .unwrap();
        let watched = c.watched();
        assert!(watched.iter().any(|g| g.matches(&["deadlock.exe".into()])));
        assert!(watched.iter().any(|g| g.name == "Valorant"), "presets now apply too");
        assert_eq!(c.poll_secs, 5);
    }

    #[test]
    fn presets_cover_the_shipped_games() {
        let all: Vec<&str> = PRESETS.iter().flat_map(|p| p.processes.iter().copied()).collect();
        for exe in [
            "deadlock.exe",
            "cs2.exe",
            "dota2.exe",
            "VALORANT-Win64-Shipping.exe",
            "League of Legends.exe",
            "FortniteClient-Win64-Shipping.exe",
            "r5apex.exe",
            "r5apex_dx12.exe",
            "Overwatch.exe",
            "RocketLeague.exe",
            "RobloxPlayerBeta.exe",
            "GTA5.exe",
            "eldenring.exe",
            "Marvel-Win64-Shipping.exe",
        ] {
            assert!(all.contains(&exe), "{exe}");
        }
        assert!(!all.iter().any(|e| e.eq_ignore_ascii_case("javaw.exe")), "too generic to ship");
        for generic in ["hl2.exe", "java.exe", "javaw.exe", "unity.exe", "game.exe", "launcher.exe"] {
            assert!(!all.iter().any(|e| e.eq_ignore_ascii_case(generic)), "{generic} is shared by many programs");
        }
        let mut exes: Vec<String> = all.iter().map(|e| normalize_exe(e)).collect();
        exes.sort_unstable();
        exes.dedup();
        assert_eq!(exes.len(), all.len(), "an executable belongs to one game only");
        assert!(PRESETS.iter().any(|p| p.id == "osu" && p.to_game().matches(&["osu!.exe".into()])));
        let mut ids: Vec<&str> = PRESETS.iter().map(|p| p.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), PRESETS.len(), "unique preset ids");
        let league = PRESETS.iter().find(|p| p.id == "league").unwrap().to_game();
        assert!(league.matches(&["league of legends.exe".into()]), "names with spaces");
    }

    #[test]
    fn disabling_presets_and_custom_games() {
        let mut c = CompanionConfig {
            disabled_presets: vec!["DEADLOCK".into(), "nope".into()],
            games: vec![
                GameDef { name: " ".into(), processes: vec!["MyGame".into()], enabled: true },
                GameDef { name: "Off".into(), processes: vec!["off.exe".into()], enabled: false },
                GameDef { name: "Empty".into(), processes: vec![" ".into()], enabled: true },
            ],
            poll_secs: 0,
            ..CompanionConfig::default()
        };
        c.sanitize();
        assert_eq!(c.disabled_presets, vec!["DEADLOCK"], "unknown ids dropped");
        assert_eq!(c.poll_secs, 1);
        assert_eq!(c.games.len(), 2);
        assert_eq!(c.games[0].name, "MyGame", "named after its exe");
        let watched = c.watched();
        assert!(!watched.iter().any(|g| g.name == "Deadlock"));
        assert!(watched.iter().any(|g| g.matches(&["mygame.exe".into()])));
        assert!(!watched.iter().any(|g| g.name == "Off"));
        c.detect_known_games = false;
        assert_eq!(c.watched().len(), 1, "only the custom game");
    }

    #[test]
    fn matching_is_case_insensitive_and_exe_optional() {
        let g = GameDef { name: "Roblox".into(), processes: vec!["RobloxPlayerBeta".into()], enabled: true };
        assert!(g.matches(&["robloxplayerbeta.exe".into()]));
        assert!(!g.matches(&["roblox.exe".into()]));
        assert!(GameDef::deadlock().matches(&["DEADLOCK.EXE".into()]));
        assert!(
            !GameDef { name: "x".into(), processes: vec![" ".into()], enabled: true }
                .matches(&[".exe".into(), String::new()])
        );
        assert_eq!(normalize_exe("League of Legends"), "league of legends.exe");
        assert_eq!(normalize_exe("r5apex_dx12"), "r5apex_dx12.exe");
    }

    #[test]
    fn target_volume_rules() {
        let mut s = OnStart::default();
        assert_eq!(s.target_volume(70), Some(49));
        assert_eq!(s.target_volume(0), Some(0));
        s.duck_percent = Some(0);
        assert_eq!(s.target_volume(70), None);
        s.duck_percent = None;
        assert_eq!(s.target_volume(70), None);
        s.volume = Some(150);
        assert_eq!(s.target_volume(70), Some(100));
    }

    #[test]
    fn json_merge_overrides_the_toml_table() {
        let mut base = serde_json::json!({"poll_secs": 5, "on_start": {"duck_percent": 30, "show_overlay": true}});
        merge_json(&mut base, &serde_json::json!({"on_start": {"duck_percent": 50}, "detect_fullscreen": true}));
        assert_eq!(
            base,
            serde_json::json!({"poll_secs": 5, "on_start": {"duck_percent": 50, "show_overlay": true}, "detect_fullscreen": true})
        );
        let mut null = serde_json::Value::Null;
        merge_json(&mut null, &serde_json::json!({"a": 1}));
        assert_eq!(null, serde_json::json!({"a": 1}));
    }

    #[test]
    fn voice_settings_default_clamp_and_old_configs() {
        let old: CompanionConfig = serde_json::from_value(serde_json::json!({"poll_secs": 5})).unwrap();
        assert_eq!(old.voice, VoiceConfig::default(), "configs without a voice table still load");
        assert!(!old.voice.enabled, "opt-in");
        assert_eq!(old.voice.level_percent, 35);
        assert!(old.voice.watches("discord.exe") && old.voice.watches("Mumble"));
        assert!(old.voice.watches("TS3CLIENT_WIN64.EXE") && old.voice.watches("TeamSpeak.exe"));
        assert!(!old.voice.watches("chrome.exe") && !old.voice.watches(""));

        let mut c: CompanionConfig = serde_json::from_value(serde_json::json!({
            "voice": {"enabled": true, "level_percent": 250, "sensitivity": 180,
                      "apps": [" Discord.exe ", "discord", "", "  ", "Vesktop.exe"]}
        }))
        .unwrap();
        c.sanitize();
        assert!(c.voice.enabled);
        assert_eq!((c.voice.level_percent, c.voice.sensitivity), (100, 100));
        assert_eq!(c.voice.apps, vec!["Discord.exe", "Vesktop.exe"], "trimmed, empty and duplicates dropped");
        c.voice.apps = (0..100).map(|i| format!("app{i}.exe")).collect();
        c.sanitize();
        assert_eq!(c.voice.apps.len(), MAX_VOICE_APPS);
    }

    #[test]
    fn voice_sensitivity_maps_to_a_threshold() {
        let at = |sensitivity| VoiceConfig { sensitivity, ..VoiceConfig::default() }.threshold();
        assert!((at(0) - 0.316).abs() < 0.001);
        assert!((at(50) - 0.0178).abs() < 0.0005);
        assert!((at(100) - 0.001).abs() < 0.0001);
        assert_eq!(at(200), at(100));
        assert!(at(30) > at(70), "more sensitive = lower threshold");
    }

    #[test]
    fn game_equalizer_defaults_to_competitive_and_is_validated() {
        assert_eq!(CompanionConfig::default().on_start.equalizer.as_deref(), Some("competitive"));
        let mut c: CompanionConfig =
            serde_json::from_value(serde_json::json!({"on_start": {"equalizer": "nope"}})).unwrap();
        c.sanitize();
        assert_eq!(c.on_start.equalizer, None, "unknown presets are dropped");
        let off: CompanionConfig =
            serde_json::from_value(serde_json::json!({"on_start": {"equalizer": null}})).unwrap();
        assert_eq!(off.on_start.equalizer, None);
    }

    #[test]
    fn game_equalizer_keeps_the_users_own() {
        use gengfi_model::Equalizer;
        let mine = Equalizer {
            enabled: true,
            preset: "custom".into(),
            bands_db: [4.0, 3.0, 0.0, 0.0, -2.0, 0.0, 0.0, 1.0, 2.0, 3.0],
            preamp_db: -4.0,
        };
        let off = Equalizer::default();
        // Default: the game preset only stands in for an equalizer that is off.
        let s = OnStart::default();
        assert!(s.keep_my_equalizer);
        assert_eq!(s.game_equalizer(&mine), None);
        assert_eq!(s.game_equalizer(&Equalizer::from_preset("flat")), None, "on, even flat, is a choice");
        assert_eq!(s.game_equalizer(&off), Some("competitive"));
        // Settings saved before the switch existed (the whole table, preset included) keep the user's too.
        let saved: CompanionConfig =
            serde_json::from_value(serde_json::json!({"on_start": {"equalizer": "competitive", "duck_percent": 30}}))
                .unwrap();
        assert_eq!(saved.on_start.game_equalizer(&mine), None);
        // "Always": the preset wins; "Keep my equalizer": never a preset.
        let always = OnStart { keep_my_equalizer: false, ..OnStart::default() };
        assert_eq!(always.game_equalizer(&mine), Some("competitive"));
        let keep = OnStart { equalizer: None, ..OnStart::default() };
        assert_eq!(keep.game_equalizer(&off), None);
    }
}
