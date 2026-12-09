//! Valve Game State Integration (GSI) for Counter-Strike 2 and Dota 2.
//!
//! GSI is the official, documented way these games report their state: the
//! game reads `gamestate_integration_*.cfg` files from its `cfg` folder and
//! POSTs JSON to the URI they contain. Nothing reads the game's memory or
//! touches its process, so it is safe with VAC and the Trusted Mode.
//!
//! Geng-fi's cfg points the game at the local API
//! (`/api/v1/ext/game-companion/gsi`) and holds a GSI-only secret, never the
//! API token: the game sends it back in every post as `auth.token`, and
//! [`auth_ok`] checks it. That route is the only one the API serves without
//! its token, so a copy of the cfg (game folders are often readable by every
//! account of the PC) only lets someone post game states. [`parse`] turns each post into a
//! [`Moment`]: `action` (a live round and you are alive; a Dota 2 game in
//! progress and your hero is alive), `calm` (buy time, dead, round over,
//! warmup, pause, draft) or `idle` (not in a match).
//!
//! Dota 2 only reads these files when started with `-gamestateintegration`
//! (Steam → Dota 2 → Properties → Launch options).

use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Name of the cfg file Geng-fi writes into the game.
pub const CFG_FILE: &str = "gamestate_integration_gengfi.cfg";

/// A game with Game State Integration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GsiGame {
    Cs2,
    Dota2,
}

impl GsiGame {
    pub const ALL: [GsiGame; 2] = [GsiGame::Cs2, GsiGame::Dota2];

    pub fn id(self) -> &'static str {
        match self {
            GsiGame::Cs2 => "cs2",
            GsiGame::Dota2 => "dota2",
        }
    }

    pub fn from_id(id: &str) -> Option<GsiGame> {
        GsiGame::ALL.into_iter().find(|g| g.id().eq_ignore_ascii_case(id.trim()))
    }

    pub fn name(self) -> &'static str {
        match self {
            GsiGame::Cs2 => "Counter-Strike 2",
            GsiGame::Dota2 => "Dota 2",
        }
    }

    /// Steam application id.
    pub fn appid(self) -> u32 {
        match self {
            GsiGame::Cs2 => 730,
            GsiGame::Dota2 => 570,
        }
    }

    /// `installdir` used when the Steam manifest cannot be read.
    fn default_installdir(self) -> &'static str {
        match self {
            GsiGame::Cs2 => "Counter-Strike Global Offensive",
            GsiGame::Dota2 => "dota 2 beta",
        }
    }

    /// Folder (relative to the game folder) the game reads GSI files from.
    fn cfg_dir(self) -> &'static [&'static str] {
        match self {
            GsiGame::Cs2 => &["game", "csgo", "cfg"],
            GsiGame::Dota2 => &["game", "dota", "cfg", "gamestate_integration"],
        }
    }

    /// Where Geng-fi's cfg goes for a game installed in `game_dir`.
    pub fn cfg_path(self, game_dir: &Path) -> PathBuf {
        let mut p = game_dir.to_path_buf();
        p.extend(self.cfg_dir());
        p.join(CFG_FILE)
    }

    /// The cfg file content: post to `uri` with `secret` as `auth.token`,
    /// with only what [`parse`] reads.
    pub fn cfg_text(self, uri: &str, secret: Option<&str>) -> String {
        let data = match self {
            GsiGame::Cs2 => &["provider", "map", "round", "player_id", "player_state"][..],
            GsiGame::Dota2 => &["provider", "map", "player", "hero"][..],
        };
        let mut out = String::from("\"Geng-fi\"\n{\n");
        out.push_str(&format!(" \"uri\" \"{uri}\"\n"));
        out.push_str(" \"timeout\" \"1.0\"\n \"buffer\" \"0.1\"\n \"throttle\" \"0.5\"\n \"heartbeat\" \"10.0\"\n");
        if let Some(secret) = secret {
            out.push_str(&format!(" \"auth\"\n {{\n   \"token\" \"{secret}\"\n }}\n"));
        }
        out.push_str(" \"data\"\n {\n");
        for d in data {
            out.push_str(&format!("   \"{d}\" \"1\"\n"));
        }
        out.push_str(" }\n}\n");
        out
    }
}

/// What a game post means for the music.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Moment {
    /// A live round / fight while alive: music lower.
    Action,
    /// Buy time, dead, between rounds, paused, draft: music back.
    Calm,
    /// Not in a match (main menu).
    Idle,
}

/// `true` when the post carries `secret` as `auth.token` (compared in
/// constant time). An empty secret matches nothing.
pub fn auth_ok(payload: &Value, secret: &str) -> bool {
    let sent = payload["auth"]["token"].as_str().unwrap_or_default();
    !secret.is_empty() && constant_time_eq(sent.as_bytes(), secret.as_bytes())
}

/// Compares two secrets in time independent of where they differ.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// The `uri` of a cfg file's text.
pub fn cfg_uri(text: &str) -> Option<String> {
    vdf_values(text, "uri").into_iter().next()
}

/// The game and moment of a GSI post, `None` for other games.
pub fn parse(payload: &Value) -> Option<(GsiGame, Moment)> {
    match payload["provider"]["appid"].as_u64()? {
        730 => Some((GsiGame::Cs2, cs2_moment(payload))),
        570 => Some((GsiGame::Dota2, dota_moment(payload))),
        _ => None,
    }
}

fn cs2_moment(p: &Value) -> Moment {
    let Some(map_phase) = p["map"]["phase"].as_str() else { return Moment::Idle };
    if matches!(map_phase, "warmup" | "intermission" | "gameover") {
        return Moment::Calm;
    }
    // After death the game reports the spectated player instead of you.
    let me = p["provider"]["steamid"].as_str();
    let shown = p["player"]["steamid"].as_str();
    if me.is_some() && shown.is_some() && me != shown {
        return Moment::Calm;
    }
    if p["player"]["state"]["health"].as_u64() == Some(0) {
        return Moment::Calm;
    }
    match p["round"]["phase"].as_str() {
        Some("live") => Moment::Action,
        _ => Moment::Calm,
    }
}

fn dota_moment(p: &Value) -> Moment {
    let Some(state) = p["map"]["game_state"].as_str() else { return Moment::Idle };
    if p["map"]["paused"].as_bool() == Some(true) {
        return Moment::Calm;
    }
    match state {
        "DOTA_GAMERULES_STATE_GAME_IN_PROGRESS" if p["hero"]["alive"].as_bool() != Some(false) => Moment::Action,
        _ => Moment::Calm,
    }
}

/// Quoted strings of a Valve KeyValues (VDF/ACF) text, unescaped.
fn vdf_tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '"' {
            continue;
        }
        let mut s = String::new();
        while let Some(c) = chars.next() {
            match c {
                '\\' => {
                    if let Some(n) = chars.next() {
                        s.push(n);
                    }
                }
                '"' => break,
                _ => s.push(c),
            }
        }
        out.push(s);
    }
    out
}

/// Values following `key` in a VDF text.
fn vdf_values(text: &str, key: &str) -> Vec<String> {
    let tokens = vdf_tokens(text);
    tokens.windows(2).filter(|w| w[0].eq_ignore_ascii_case(key)).map(|w| w[1].clone()).collect()
}

/// Steam's install folder (registry, then the default location).
pub fn steam_root() -> Option<PathBuf> {
    let from_registry = gengfi_win::user_registry_string(r"Software\Valve\Steam", "SteamPath").map(PathBuf::from);
    from_registry
        .into_iter()
        .chain([PathBuf::from(r"C:\Program Files (x86)\Steam")])
        .find(|p| p.join("steamapps").is_dir())
}

/// Every Steam library folder (the Steam folder first).
pub fn library_folders(steam_root: &Path) -> Vec<PathBuf> {
    let mut libs = vec![steam_root.to_path_buf()];
    if let Ok(text) = std::fs::read_to_string(steam_root.join("steamapps").join("libraryfolders.vdf")) {
        for path in vdf_values(&text, "path") {
            let p = PathBuf::from(path);
            if !libs.iter().any(|l| same_dir(l, &p)) {
                libs.push(p);
            }
        }
    }
    libs
}

fn same_dir(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    norm(a) == norm(b)
}

/// The game's folder in one of `libraries`, if installed.
pub fn find_game(game: GsiGame, libraries: &[PathBuf]) -> Option<PathBuf> {
    find_app(game.appid(), game.default_installdir(), libraries)
}

/// The folder of Steam app `appid` in one of `libraries`, if installed
/// (`default_installdir` when its manifest has no `installdir`).
pub fn find_app(appid: u32, default_installdir: &str, libraries: &[PathBuf]) -> Option<PathBuf> {
    libraries.iter().find_map(|lib| {
        let apps = lib.join("steamapps");
        let manifest = std::fs::read_to_string(apps.join(format!("appmanifest_{appid}.acf"))).ok()?;
        let installdir =
            vdf_values(&manifest, "installdir").into_iter().next().unwrap_or_else(|| default_installdir.into());
        let dir = apps.join("common").join(installdir);
        dir.is_dir().then_some(dir)
    })
}

/// Writes the cfg for `game` installed in `game_dir`; returns its path.
pub fn install(game: GsiGame, game_dir: &Path, uri: &str, secret: &str) -> std::io::Result<PathBuf> {
    let path = game.cfg_path(game_dir);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, game.cfg_text(uri, Some(secret)))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cs2(map: &str, round: Option<&str>, health: u64, spectating: bool) -> Value {
        let mut p = json!({
            "provider": { "appid": 730, "steamid": "76561190000000001" },
            "map": { "phase": map },
            "player": { "steamid": if spectating { "76561190000000002" } else { "76561190000000001" },
                        "activity": "playing", "state": { "health": health } },
        });
        if let Some(r) = round {
            p["round"] = json!({ "phase": r });
        }
        p
    }

    #[test]
    fn cs2_moments() {
        assert_eq!(parse(&cs2("live", Some("live"), 100, false)), Some((GsiGame::Cs2, Moment::Action)));
        assert_eq!(parse(&cs2("live", Some("freezetime"), 100, false)).unwrap().1, Moment::Calm, "buy time");
        assert_eq!(parse(&cs2("live", Some("over"), 100, false)).unwrap().1, Moment::Calm);
        assert_eq!(parse(&cs2("live", Some("live"), 0, false)).unwrap().1, Moment::Calm, "dead");
        assert_eq!(parse(&cs2("live", Some("live"), 100, true)).unwrap().1, Moment::Calm, "spectating");
        assert_eq!(parse(&cs2("warmup", None, 100, false)).unwrap().1, Moment::Calm);
        assert_eq!(parse(&cs2("gameover", Some("over"), 100, false)).unwrap().1, Moment::Calm);
        // Main menu: provider and player only.
        let menu = json!({ "provider": { "appid": 730 }, "player": { "activity": "menu" } });
        assert_eq!(parse(&menu), Some((GsiGame::Cs2, Moment::Idle)));
        assert_eq!(parse(&json!({ "provider": { "appid": 440 } })), None);
        assert_eq!(parse(&json!({ "hello": 1 })), None);
    }

    #[test]
    fn dota_moments() {
        let game = |state: &str, alive: bool, paused: bool| json!({ "provider": { "appid": 570 }, "map": { "game_state": state, "paused": paused }, "hero": { "alive": alive } });
        let in_progress = "DOTA_GAMERULES_STATE_GAME_IN_PROGRESS";
        assert_eq!(parse(&game(in_progress, true, false)), Some((GsiGame::Dota2, Moment::Action)));
        assert_eq!(parse(&game(in_progress, false, false)).unwrap().1, Moment::Calm, "dead");
        assert_eq!(parse(&game(in_progress, true, true)).unwrap().1, Moment::Calm, "paused");
        assert_eq!(parse(&game("DOTA_GAMERULES_STATE_HERO_SELECTION", true, false)).unwrap().1, Moment::Calm);
        assert_eq!(parse(&json!({ "provider": { "appid": 570 } })).unwrap().1, Moment::Idle);
    }

    #[test]
    fn cfg_files() {
        let uri = "http://127.0.0.1:1234/api/v1/ext/game-companion/gsi";
        let text = GsiGame::Cs2.cfg_text(uri, Some("s3cret"));
        assert!(text.starts_with("\"Geng-fi\"\n{\n \"uri\" \"http://127.0.0.1:1234/"));
        assert!(text.contains("\"round\" \"1\"") && text.contains("\"player_state\" \"1\""));
        assert!(GsiGame::Dota2.cfg_text("u", None).contains("\"hero\" \"1\""));
        assert!(!GsiGame::Dota2.cfg_text("u", None).contains("auth"));
        // The file parses back as KeyValues.
        assert_eq!(vdf_values(&text, "heartbeat"), ["10.0"]);
        assert_eq!(vdf_values(&text, "token"), ["s3cret"]);
        assert_eq!(cfg_uri(&text).as_deref(), Some(uri));
        let dir = Path::new("steamapps").join("common").join("dota 2 beta");
        let expected: PathBuf = ["game", "dota", "cfg", "gamestate_integration", CFG_FILE].iter().collect();
        assert!(GsiGame::Dota2.cfg_path(&dir).ends_with(expected));
        assert_eq!(GsiGame::from_id(" CS2 "), Some(GsiGame::Cs2));
        assert_eq!(GsiGame::from_id("valorant"), None);
    }

    #[test]
    fn steam_libraries_and_manifests() {
        let root = std::env::temp_dir().join(format!("gengfi-gsi-steam-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let steam = root.join("Steam");
        let lib2 = root.join("Library 2");
        std::fs::create_dir_all(steam.join("steamapps")).unwrap();
        std::fs::create_dir_all(lib2.join("steamapps").join("common").join("CS2 Folder")).unwrap();
        let escaped = |p: &Path| p.display().to_string().replace('\\', "\\\\");
        let vdf = format!(
            "\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n\t\"1\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t\t\"apps\"\n\t\t{{\n\t\t\t\"730\"\t\t\"1\"\n\t\t}}\n\t}}\n}}\n",
            escaped(&steam),
            escaped(&lib2)
        );
        std::fs::write(steam.join("steamapps").join("libraryfolders.vdf"), vdf).unwrap();
        std::fs::write(
            lib2.join("steamapps").join("appmanifest_730.acf"),
            "\"AppState\"\n{\n\t\"appid\"\t\t\"730\"\n\t\"installdir\"\t\t\"CS2 Folder\"\n}\n",
        )
        .unwrap();
        let libs = library_folders(&steam);
        assert_eq!(libs.len(), 2, "{libs:?}");
        let cs2 = find_game(GsiGame::Cs2, &libs).expect("found in the second library");
        assert!(cs2.ends_with("CS2 Folder"));
        assert_eq!(find_game(GsiGame::Dota2, &libs), None);
        let written = install(GsiGame::Cs2, &cs2, "http://x", "k").unwrap();
        let text = std::fs::read_to_string(&written).unwrap();
        assert!(text.contains("\"uri\" \"http://x\"") && text.contains("\"token\" \"k\""));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn posts_carry_the_secret() {
        let post = |token: Value| json!({ "provider": { "appid": 730 }, "auth": { "token": token } });
        assert!(auth_ok(&post(json!("s3cret")), "s3cret"));
        assert!(!auth_ok(&post(json!("s3cre")), "s3cret"));
        assert!(!auth_ok(&post(json!("s3creT")), "s3cret"));
        assert!(!auth_ok(&post(json!("s3crets")), "s3cret"));
        assert!(!auth_ok(&post(json!(1)), "s3cret"));
        assert!(!auth_ok(&json!({ "provider": { "appid": 730 } }), "s3cret"));
        assert!(!auth_ok(&post(json!("")), ""), "no secret, no post");
    }

    /// This PC's Steam (read-only): where CS2 / Dota 2 would get the cfg.
    #[test]
    #[ignore = "reads this PC's Steam installation"]
    fn live_steam_discovery() {
        let steam = steam_root().expect("Steam installed");
        let libs = library_folders(&steam);
        for game in GsiGame::ALL {
            eprintln!("{}: {:?}", game.name(), find_game(game, &libs).map(|d| game.cfg_path(&d)));
        }
    }
}
