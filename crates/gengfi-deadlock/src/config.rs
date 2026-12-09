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
    /// Relaxed games ([`Preset::chill`]) keep the music as it is: no volume
    /// change and no equalizer when they start.
    pub chill_keeps_music: bool,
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
    /// Rocket League: read the game's Stats API while it runs (set up once
    /// from the GUI), music back during goal replays, pauses and after the
    /// match.
    pub rocket_league: bool,
}

impl Default for MatchVolumeConfig {
    fn default() -> Self {
        Self { enabled: true, duck_percent: 50, league: true, rocket_league: true }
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
            chill_keeps_music: true,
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
    /// A relaxed game (driving, farming, building...): with
    /// [`CompanionConfig::chill_keeps_music`], game mode leaves the music alone.
    pub chill: bool,
}

/// A preset for a game you play with focus.
const fn game(id: &'static str, name: &'static str, processes: &'static [&'static str]) -> Preset {
    Preset { id, name, processes, chill: false }
}

/// A preset for a relaxed game (see [`Preset::chill`]).
const fn chill(id: &'static str, name: &'static str, processes: &'static [&'static str]) -> Preset {
    Preset { id, name, processes, chill: true }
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
    game("deadlock", "Deadlock", &["deadlock.exe"]),
    game("cs2", "Counter-Strike 2", &["cs2.exe"]),
    game("dota2", "Dota 2", &["dota2.exe"]),
    game("valorant", "Valorant", &["VALORANT-Win64-Shipping.exe"]),
    game("league", "League of Legends", &["League of Legends.exe"]),
    game("fortnite", "Fortnite", &["FortniteClient-Win64-Shipping.exe"]),
    game("apex", "Apex Legends", &["r5apex.exe", "r5apex_dx12.exe"]),
    game("overwatch", "Overwatch 2", &["Overwatch.exe"]),
    game("rocket-league", "Rocket League", &["RocketLeague.exe"]),
    game("roblox", "Roblox", &["RobloxPlayerBeta.exe"]),
    game("gta5", "GTA V", &["GTA5.exe", "GTA5_Enhanced.exe"]),
    game("elden-ring", "Elden Ring", &["eldenring.exe"]),
    game("marvel-rivals", "Marvel Rivals", &["Marvel-Win64-Shipping.exe"]),
    // Shooters
    game("pubg", "PUBG: Battlegrounds", &["TslGame.exe"]),
    game("rainbow-six", "Rainbow Six Siege", &["RainbowSix.exe", "RainbowSix_Vulkan.exe"]),
    game(
        "call-of-duty",
        "Call of Duty",
        &[
            "cod.exe",
            "mp24-cod.exe",
            "sp24-cod.exe",
            "cod25-cod.exe",
            "sp25-cod.exe",
            "cod23-cod.exe",
            "mp23-cod.exe",
            "sp23-cod.exe",
        ],
    ),
    game("battlefield-6", "Battlefield 6", &["bf6.exe"]),
    game("the-finals", "The Finals", &["Discovery.exe"]),
    game("tarkov", "Escape from Tarkov", &["EscapeFromTarkov.exe"]),
    game("rust", "Rust", &["RustClient.exe"]),
    game("destiny-2", "Destiny 2", &["destiny2.exe"]),
    game("helldivers-2", "Helldivers 2", &["helldivers2.exe"]),
    game("warframe", "Warframe", &["Warframe.x64.exe"]),
    game("tf2", "Team Fortress 2", &["tf_win64.exe"]),
    game("halo-infinite", "Halo Infinite", &["HaloInfinite.exe"]),
    // Other genres
    game("minecraft-bedrock", "Minecraft (Bedrock)", &["Minecraft.Windows.exe"]),
    game("wow", "World of Warcraft", &["Wow.exe", "WowClassic.exe"]),
    game(
        "path-of-exile",
        "Path of Exile 1 & 2",
        &[
            "PathOfExile.exe",
            "PathOfExile_x64.exe",
            "PathOfExileSteam.exe",
            "PathOfExile_x64Steam.exe",
            "PathOfExileEGS.exe",
        ],
    ),
    game("diablo-4", "Diablo IV", &["Diablo IV.exe"]),
    game("hearthstone", "Hearthstone", &["Hearthstone.exe"]),
    game("starcraft-2", "StarCraft II", &["SC2_x64.exe"]),
    game("osu", "osu!", &["osu!.exe"]),
    game("bg3", "Baldur's Gate 3", &["bg3.exe", "bg3_dx11.exe"]),
    game("cyberpunk-2077", "Cyberpunk 2077", &["Cyberpunk2077.exe"]),
    game("monster-hunter-wilds", "Monster Hunter Wilds", &["MonsterHunterWilds.exe"]),
    game(
        "dead-by-daylight",
        "Dead by Daylight",
        &["DeadByDaylight-Win64-Shipping.exe", "DeadByDaylight-EGS-Shipping.exe"],
    ),
    game("sea-of-thieves", "Sea of Thieves", &["SoTGame.exe"]),
    game("genshin", "Genshin Impact", &["GenshinImpact.exe"]),
    game("star-rail", "Honkai: Star Rail", &["StarRail.exe"]),
    game("ea-fc", "EA Sports FC", &["FC25.exe", "FC26.exe"]),
    // Added from Discord's list of detectable games; `chill` = relaxed games
    chill("ets2", "Euro Truck Simulator 2", &["eurotrucks2.exe"]),
    chill("ats", "American Truck Simulator", &["amtrucks.exe"]),
    chill("msfs-2020", "Microsoft Flight Simulator (2020)", &["FlightSimulator.exe"]),
    chill("msfs-2024", "Microsoft Flight Simulator 2024", &["FlightSimulator2024.exe"]),
    chill("elite-dangerous", "Elite Dangerous", &["EliteDangerous64.exe"]),
    chill("stardew-valley", "Stardew Valley", &["Stardew Valley.exe"]),
    chill("factorio", "Factorio", &["factorio.exe"]),
    chill(
        "satisfactory",
        "Satisfactory",
        &["FactoryGameSteam-Win64-Shipping.exe", "FactoryGameEGS-Win64-Shipping.exe", "FactoryGame-Win64-Shipping.exe"],
    ),
    chill("terraria", "Terraria", &["Terraria.exe"]),
    chill("palworld", "Palworld", &["Palworld-Win64-Shipping.exe", "Palworld-WinGDK-Shipping.exe"]),
    chill("valheim", "Valheim", &["valheim.exe"]),
    chill("no-mans-sky", "No Man's Sky", &["NMS.exe"]),
    chill("rimworld", "RimWorld", &["RimWorldWin64.exe"]),
    chill("cities-skylines-2", "Cities: Skylines II", &["Cities2.exe"]),
    chill("civ6", "Sid Meier's Civilization VI", &["CivilizationVI.exe"]),
    chill("civ7", "Sid Meier's Civilization VII", &["Civ7_Win64_DX12_FinalRelease.exe"]),
    chill("football-manager", "Football Manager (all editions)", &["fm.exe"]),
    chill("ffxiv", "Final Fantasy XIV Online", &["ffxiv_dx11.exe"]),
    chill("guild-wars-2", "Guild Wars 2", &["Gw2-64.exe"]),
    chill("lost-ark", "Lost Ark", &["LOSTARK.exe"]),
    chill("black-desert", "Black Desert", &["BlackDesert64.exe"]),
    chill("osrs", "Old School RuneScape", &["osclient.exe", "RuneLite.exe"]),
    chill("eso", "The Elder Scrolls Online", &["eso64.exe"]),
    game("lethal-company", "Lethal Company", &["Lethal Company.exe"]),
    game("phasmophobia", "Phasmophobia", &["Phasmophobia.exe"]),
    chill("deep-rock-galactic", "Deep Rock Galactic", &["FSD-Win64-Shipping.exe"]),
    game("arc-raiders", "ARC Raiders", &["PioneerGame.exe"]),
    game("delta-force", "Delta Force (2024)", &["DeltaForceClient-Win64-Shipping.exe"]),
    game("hades-2", "Hades II", &["Hades2.exe"]),
    game("silksong", "Hollow Knight: Silksong", &["Hollow Knight Silksong.exe"]),
    game(
        "clair-obscur",
        "Clair Obscur: Expedition 33",
        &["Sandfall-Win64-Shipping.exe", "Sandfall-WinGDK-Shipping.exe"],
    ),
    game("split-fiction", "Split Fiction", &["SplitFiction.exe"]),
    game("repo", "R.E.P.O.", &["REPO.exe"]),
    game("peak", "PEAK", &["PEAK.exe"]),
    chill("schedule-1", "Schedule I", &["Schedule I.exe"]),
    chill("forza-horizon-5", "Forza Horizon 5", &["ForzaHorizon5.exe"]),
    chill("iracing", "iRacing", &["iRacingSim64DX11.exe"]),
    chill("le-mans-ultimate", "Le Mans Ultimate", &["Le Mans Ultimate.exe"]),
    chill("acc", "Assetto Corsa Competizione", &["AC2-Win64-Shipping.exe"]),
    chill("ac-evo", "Assetto Corsa EVO", &["AssettoCorsaEVO.exe"]),
    chill("f1-25", "F1 25", &["F1_25.exe"]),
    chill("farming-sim-25", "Farming Simulator 25", &["FarmingSimulator2025Game.exe"]),
    chill("sims-4", "The Sims 4", &["TS4_x64.exe"]),
    chill("enshrouded", "Enshrouded", &["enshrouded.exe"]),
    chill("manor-lords", "Manor Lords", &["ManorLords-Win64-Shipping.exe"]),
    chill("planet-coaster-2", "Planet Coaster 2", &["PlanetCoaster2.exe"]),
    chill("once-human", "Once Human", &["once_human.exe"]),
    chill("dune-awakening", "Dune: Awakening", &["DuneSandbox-Win64-Shipping.exe"]),
    chill("sons-of-the-forest", "Sons of the Forest", &["SonsOfTheForest.exe"]),
    chill("vampire-survivors", "Vampire Survivors", &["VampireSurvivors.exe"]),
    chill("balatro", "Balatro", &["Balatro.exe"]),
];

impl CompanionConfig {
    /// Whether preset `id` is watched.
    pub fn preset_enabled(&self, id: &str) -> bool {
        self.detect_known_games && !self.disabled_presets.iter().any(|d| d.eq_ignore_ascii_case(id))
    }

    /// Whether `game` (a watched game's name) is a relaxed game whose music
    /// game mode leaves alone.
    pub fn leaves_music_alone(&self, game: &str) -> bool {
        self.chill_keeps_music && PRESETS.iter().any(|p| p.chill && p.name == game && self.preset_enabled(p.id))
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
        let has = |id: &str, exe: &str| PRESETS.iter().any(|p| p.id == id && p.to_game().matches(&[exe.into()]));
        assert!(has("gta5", "gta5_enhanced.exe"), "GTA V Enhanced");
        assert!(has("dead-by-daylight", "DeadByDaylight-EGS-Shipping.exe"), "Epic build");
        assert!(has("path-of-exile", "PathOfExileEGS.exe") && has("call-of-duty", "mp24-cod.exe"));
        assert!(has("ets2", "eurotrucks2.exe") && has("stardew-valley", "Stardew Valley.exe"));
    }

    #[test]
    fn relaxed_games_keep_the_music_by_default() {
        let chill: Vec<&str> = PRESETS.iter().filter(|p| p.chill).map(|p| p.id).collect();
        for id in ["ets2", "msfs-2024", "stardew-valley", "factorio", "elite-dangerous"] {
            assert!(chill.contains(&id), "{id}");
        }
        for id in ["cs2", "valorant", "rocket-league", "phasmophobia", "arc-raiders"] {
            assert!(!chill.contains(&id), "{id}");
        }
        let mut c = CompanionConfig::default();
        assert!(c.chill_keeps_music);
        assert!(c.leaves_music_alone("Euro Truck Simulator 2"));
        assert!(!c.leaves_music_alone("Counter-Strike 2") && !c.leaves_music_alone(FULLSCREEN_LABEL));
        c.disabled_presets = vec!["ets2".into()];
        assert!(!c.leaves_music_alone("Euro Truck Simulator 2"), "not a watched preset");
        let old: CompanionConfig = serde_json::from_value(serde_json::json!({"poll_secs": 5})).unwrap();
        assert!(old.chill_keeps_music, "older configs get the default");
        let off: CompanionConfig = serde_json::from_value(serde_json::json!({"chill_keeps_music": false})).unwrap();
        assert!(!off.leaves_music_alone("Euro Truck Simulator 2"));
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
