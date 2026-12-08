//! Riot's Live Client Data API for League of Legends.
//!
//! While a match runs, the League game client serves read-only JSON about the
//! match on `https://127.0.0.1:2999/liveclientdata/` (official and documented
//! by Riot: <https://developer.riotgames.com/docs/lol#game-client-api>). It
//! is on by default, so there is nothing to install. Nothing reads the game's
//! memory or touches its process: it is the same API that Riot-approved apps
//! use, safe with Vanguard.
//!
//! [`moment`] turns `/allgamedata` into a [`Moment`]: `action` while your
//! champion is alive, `calm` while you wait to respawn and once the nexus has
//! fallen, `idle` when you are spectating. Teamfight Tactics also runs in
//! `League of Legends.exe`; it is always `calm`.

use crate::gsi::Moment;
use serde_json::Value;
use std::time::Duration;

/// Name of the League preset in [`crate::config::PRESETS`]: the API is only
/// read while that game runs.
pub const GAME_NAME: &str = "League of Legends";

/// Everything about the running match, in one response.
pub const ALL_GAME_DATA_URL: &str = "https://127.0.0.1:2999/liveclientdata/allgamedata";

/// Largest response read (a 10-player match is about 40 KB).
const MAX_BYTES: u64 = 2 * 1024 * 1024;

/// Returns `/allgamedata`, or `None` when no match is running (loading
/// screen, client only, API unreachable).
pub type LiveProbe = Box<dyn Fn() -> Option<Value> + Send>;

/// What `/allgamedata` means for the music; `None` when it says nothing
/// usable (keep the current state).
pub fn moment(data: &Value) -> Option<Moment> {
    if !data.is_object() {
        return None;
    }
    if data["gameData"]["gameMode"].as_str().is_some_and(|m| m.eq_ignore_ascii_case("TFT")) {
        return Some(Moment::Calm);
    }
    // The nexus has fallen: the end screen is up until the game closes.
    let ended = data["events"]["Events"]
        .as_array()
        .is_some_and(|events| events.iter().any(|e| e["EventName"].as_str() == Some("GameEnd")));
    if ended {
        return Some(Moment::Calm);
    }
    let players = data["allPlayers"].as_array()?;
    let active = &data["activePlayer"];
    // Spectating (or a replay): there is no champion of yours.
    let Some(me) = players.iter().find(|p| same_player(active, p)) else {
        return Some(Moment::Idle);
    };
    if me["isDead"].as_bool() == Some(true) { Some(Moment::Calm) } else { Some(Moment::Action) }
}

/// Whether two player objects are the same player. Riot IDs (`Name#TAG`)
/// replaced summoner names in 2024; older clients only have `summonerName`.
fn same_player(a: &Value, b: &Value) -> bool {
    let same = |key: &str| matches!((a[key].as_str(), b[key].as_str()), (Some(x), Some(y)) if !x.is_empty() && x == y);
    if same("riotId") || same("summonerName") {
        return true;
    }
    same("riotIdGameName") && same("riotIdTagLine")
}

/// Real probe: a loopback-only HTTPS client with short timeouts.
///
/// The game serves a certificate signed by Riot's own authority, issued to
/// no public name, so certificate checks are off for this one address: the
/// request never leaves the PC, carries nothing secret and only reads.
pub fn default_probe() -> LiveProbe {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .disable_verification(true)
        .build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .proxy(None)
        .timeout_connect(Some(Duration::from_millis(500)))
        .timeout_global(Some(Duration::from_millis(1500)))
        .build()
        .into();
    Box::new(move || {
        let mut resp = agent.get(ALL_GAME_DATA_URL).call().ok()?;
        resp.body_mut().with_config().limit(MAX_BYTES).read_json::<Value>().ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn game(me_dead: bool, events: &[&str]) -> Value {
        json!({
            "activePlayer": {"riotId": "Ben#EUW", "riotIdGameName": "Ben", "riotIdTagLine": "EUW", "level": 6},
            "allPlayers": [
                {"riotId": "Other#EUW", "summonerName": "Other#EUW", "isDead": true, "respawnTimer": 12.0, "team": "CHAOS"},
                {"riotId": "Ben#EUW", "summonerName": "Ben#EUW", "isDead": me_dead, "respawnTimer": if me_dead { 9.5 } else { 0.0 }, "team": "ORDER"}
            ],
            "events": {"Events": events.iter().enumerate().map(|(i, e)| json!({"EventID": i, "EventName": e, "EventTime": i as f64})).collect::<Vec<_>>()},
            "gameData": {"gameMode": "CLASSIC", "gameTime": 312.5, "mapName": "Map11", "mapNumber": 11}
        })
    }

    #[test]
    fn alive_is_action_dead_is_calm() {
        assert_eq!(moment(&game(false, &["GameStart", "MinionsSpawning"])), Some(Moment::Action));
        assert_eq!(moment(&game(true, &["GameStart", "ChampionKill"])), Some(Moment::Calm));
    }

    #[test]
    fn the_end_screen_is_calm() {
        assert_eq!(moment(&game(false, &["GameStart", "GameEnd"])), Some(Moment::Calm));
    }

    #[test]
    fn spectators_and_tft() {
        let mut spectating = game(false, &["GameStart"]);
        spectating["activePlayer"] = json!({"errorCode": "RESOURCE_NOT_FOUND"});
        assert_eq!(moment(&spectating), Some(Moment::Idle));
        let mut tft = game(false, &["GameStart"]);
        tft["gameData"]["gameMode"] = json!("TFT");
        assert_eq!(moment(&tft), Some(Moment::Calm));
    }

    #[test]
    fn older_clients_match_on_summoner_name() {
        let data = json!({
            "activePlayer": {"summonerName": "Ben"},
            "allPlayers": [{"summonerName": "Ben", "isDead": true}],
            "events": {"Events": []}
        });
        assert_eq!(moment(&data), Some(Moment::Calm));
        let split = json!({
            "activePlayer": {"riotIdGameName": "Ben", "riotIdTagLine": "EUW"},
            "allPlayers": [{"riotIdGameName": "Ben", "riotIdTagLine": "NA1", "isDead": true},
                           {"riotIdGameName": "Ben", "riotIdTagLine": "EUW", "isDead": false}]
        });
        assert_eq!(moment(&split), Some(Moment::Action), "the tag line tells the two Bens apart");
    }

    #[test]
    fn nothing_usable_keeps_the_state() {
        assert_eq!(moment(&Value::Null), None);
        assert_eq!(moment(&json!({"errorCode": "RESOURCE_NOT_FOUND", "httpStatus": 404})), None);
        assert_eq!(moment(&json!({"activePlayer": {}, "allPlayers": "x"})), None);
    }

    #[test]
    fn the_api_is_read_for_the_league_preset() {
        assert!(crate::config::PRESETS.iter().any(|p| p.id == "league" && p.name == GAME_NAME));
    }
}
