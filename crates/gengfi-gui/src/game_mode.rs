//! Game mode feedback: what the Game companion did to the music volume, as
//! read from its `GET /ext/game-companion/status`, for the badge next to the
//! volume and the toasts when a game starts or stops.
//!
//! The status is fetched when the app connects, when a `GameState` event
//! arrives, shortly after the volume changes while a game runs (the companion
//! then decides whether the user took the volume back) and every few seconds
//! while a game runs.

use crate::i18n::trf;
use serde::Deserialize;
use std::time::{Duration, Instant};

/// Status refresh while a game runs.
const POLL_WHILE_RUNNING: Duration = Duration::from_secs(10);
/// Delay before refreshing after a volume change (lets the companion see it first).
const AFTER_VOLUME_CHANGE: Duration = Duration::from_millis(1500);

/// `GET /ext/game-companion/status` (the parts shown here).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct StatusDoc {
    pub running: Option<RunningDoc>,
    pub policy: PolicyDoc,
}

/// The game currently detected.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct RunningDoc {
    pub game: String,
    pub applied: AppliedDoc,
}

/// What the companion changed when the game started.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct AppliedDoc {
    /// `(volume before, volume set)`.
    pub volume: Option<(u8, u8)>,
    /// The user changed the volume since: it is not restored.
    pub volume_overridden: bool,
}

/// Start / stop policy.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct PolicyDoc {
    pub on_stop: OnStopDoc,
}

/// What happens when the game closes.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default)]
pub struct OnStopDoc {
    pub restore_volume: bool,
}

impl Default for OnStopDoc {
    fn default() -> Self {
        Self { restore_volume: true }
    }
}

/// The music is lowered by game mode right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lowered {
    pub game: String,
    /// Volume set by game mode.
    pub volume: u8,
    /// Volume restored when the game closes, if it will be.
    pub restore_to: Option<u8>,
}

impl Lowered {
    /// Tooltip of the badge next to the volume.
    pub fn tooltip(&self) -> String {
        match self.restore_to {
            Some(before) => trf(
                "Lowered by game mode ({game}): back to {volume} % when the game closes",
                &[("game", &self.game), ("volume", &before.to_string())],
            ),
            None => trf("Lowered by game mode ({game})", &[("game", &self.game)]),
        }
    }
}

impl StatusDoc {
    fn lowered(&self) -> Option<Lowered> {
        let running = self.running.as_ref()?;
        let (before, set) = running.applied.volume?;
        if running.applied.volume_overridden {
            return None;
        }
        Some(Lowered {
            game: running.game.clone(),
            volume: set,
            restore_to: self.policy.on_stop.restore_volume.then_some(before),
        })
    }
}

/// Game mode state of the window.
#[derive(Debug, Default)]
pub struct GameMode {
    status: Option<StatusDoc>,
    lowered: Option<Lowered>,
    in_flight: bool,
    /// Next status fetch.
    due: Option<Instant>,
    /// Game whose start is announced once its status arrives.
    announce: Option<String>,
}

impl GameMode {
    /// The music is lowered by game mode (badge next to the volume).
    pub fn lowered(&self) -> Option<&Lowered> {
        self.lowered.as_ref()
    }

    fn game_running(&self) -> bool {
        self.status.as_ref().is_some_and(|s| s.running.is_some())
    }

    /// Connected (again) to the service: read the status once.
    pub fn on_connected(&mut self, now: Instant) {
        self.due = Some(now);
    }

    /// A `GameState` event. Returns the toast for a game that closed; the
    /// toast for a game that started comes with its status.
    pub fn on_game_state(&mut self, game: &str, running: bool, now: Instant) -> Option<String> {
        if running {
            self.announce = Some(game.to_owned());
            self.due = Some(now);
            return None;
        }
        let toast = match self.status.as_ref().and_then(|s| s.running.as_ref().filter(|r| r.game == game)) {
            Some(_) => match self.lowered.as_ref().and_then(|l| l.restore_to) {
                Some(before) => {
                    trf("{game} closed: music back to {volume} %", &[("game", game), ("volume", &before.to_string())])
                }
                None => trf("{game} closed", &[("game", game)]),
            },
            None => trf("{game} closed", &[("game", game)]),
        };
        if let Some(status) = self.status.as_mut() {
            status.running = None;
        }
        self.lowered = None;
        if self.announce.as_deref() == Some(game) {
            self.announce = None;
        }
        Some(toast)
    }

    /// The player volume changed: while a game runs, read the status again
    /// soon to learn whether the user took the volume back.
    pub fn on_volume_changed(&mut self, now: Instant) {
        if self.game_running() {
            let soon = now + AFTER_VOLUME_CHANGE;
            self.due = Some(self.due.map_or(soon, |d| d.min(soon)));
        }
    }

    /// `true` when the status should be fetched now (the caller fetches it
    /// and hands the answer to [`Self::apply`]).
    pub fn poll(&mut self, now: Instant) -> bool {
        if self.in_flight || self.due.is_none_or(|d| d > now) {
            return false;
        }
        self.in_flight = true;
        self.due = None;
        true
    }

    /// When the next fetch is due (to wake the window up), unless one is running.
    pub fn next_due(&self) -> Option<Instant> {
        if self.in_flight { None } else { self.due }
    }

    /// The status answer. Returns the toast for a game that just started.
    pub fn apply<E>(&mut self, result: Result<StatusDoc, E>, now: Instant) -> Option<String> {
        self.in_flight = false;
        // The companion is off or unreachable: nothing to show.
        let status = result.ok();
        self.lowered = status.as_ref().and_then(StatusDoc::lowered);
        let running = status.as_ref().and_then(|s| s.running.as_ref()).map(|r| r.game.clone());
        self.status = status;
        if running.is_some() && self.due.is_none() {
            self.due = Some(now + POLL_WHILE_RUNNING);
        }
        let game = self.announce.take()?;
        Some(match &self.lowered {
            Some(l) if running.as_deref() == Some(game.as_str()) => trf(
                "{game} detected: music lowered to {volume} %",
                &[("game", &game), ("volume", &l.volume.to_string())],
            ),
            _ => trf("{game} detected", &[("game", &game)]),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the companion serves on `GET /status` while Counter-Strike 2 runs.
    fn cs2(applied: serde_json::Value, restore: bool) -> StatusDoc {
        serde_json::from_value(serde_json::json!({
            "running": {"game": "Counter-Strike 2", "since_ms": 1, "applied": applied},
            "running_for_secs": 3,
            "games": [],
            "detect_fullscreen": false,
            "policy": {"on_start": {"duck_percent": 30}, "on_stop": {"restore_volume": restore, "hide_overlay": true}},
            "poll_secs": 3
        }))
        .expect("parse")
    }

    fn lowered() -> serde_json::Value {
        serde_json::json!({"volume": [70, 49], "volume_overridden": false, "overlay_shown": false})
    }

    #[test]
    fn reads_the_companion_status() {
        let s = cs2(lowered(), true);
        let l = s.lowered().expect("lowered");
        assert_eq!(l, Lowered { game: "Counter-Strike 2".into(), volume: 49, restore_to: Some(70) });
        assert_eq!(l.tooltip(), "Lowered by game mode (Counter-Strike 2): back to 70 % when the game closes");
        let kept = cs2(lowered(), false).lowered().expect("lowered");
        assert_eq!(kept.restore_to, None);
        assert_eq!(kept.tooltip(), "Lowered by game mode (Counter-Strike 2)");
        let taken_back = serde_json::json!({"volume": [70, 49], "volume_overridden": true});
        assert_eq!(cs2(taken_back, true).lowered(), None, "the user took the volume back");
        assert_eq!(cs2(serde_json::json!({"overlay_shown": true}), true).lowered(), None, "volume untouched");
        let idle: StatusDoc = serde_json::from_value(serde_json::json!({"running": null, "games": []})).unwrap();
        assert_eq!(idle.lowered(), None);
    }

    #[test]
    fn start_and_stop_toasts() {
        let t0 = Instant::now();
        let mut gm = GameMode::default();
        assert_eq!(gm.on_game_state("Counter-Strike 2", true, t0), None);
        assert!(gm.poll(t0));
        assert!(!gm.poll(t0), "one fetch at a time");
        let toast = gm.apply::<()>(Ok(cs2(lowered(), true)), t0);
        assert_eq!(toast.as_deref(), Some("Counter-Strike 2 detected: music lowered to 49 %"));
        assert_eq!(gm.lowered().map(|l| l.volume), Some(49));
        // Refreshed while the game runs.
        assert!(!gm.poll(t0));
        assert!(gm.poll(t0 + POLL_WHILE_RUNNING));
        assert_eq!(gm.apply::<()>(Ok(cs2(lowered(), true)), t0), None, "announced once");
        let toast = gm.on_game_state("Counter-Strike 2", false, t0);
        assert_eq!(toast.as_deref(), Some("Counter-Strike 2 closed: music back to 70 %"));
        assert_eq!(gm.lowered(), None);
    }

    #[test]
    fn toasts_without_a_volume_change() {
        let t0 = Instant::now();
        let mut gm = GameMode::default();
        gm.on_game_state("Dota 2", true, t0);
        assert!(gm.poll(t0));
        // The companion could not be read: still say the game was seen.
        assert_eq!(gm.apply(Err("offline"), t0).as_deref(), Some("Dota 2 detected"));
        assert_eq!(gm.on_game_state("Dota 2", false, t0).as_deref(), Some("Dota 2 closed"));

        let mut gm = GameMode::default();
        gm.on_game_state("Counter-Strike 2", true, t0);
        gm.poll(t0);
        let taken_back = serde_json::json!({"volume": [70, 49], "volume_overridden": true});
        gm.apply::<()>(Ok(cs2(taken_back, true)), t0);
        assert_eq!(
            gm.on_game_state("Counter-Strike 2", false, t0).as_deref(),
            Some("Counter-Strike 2 closed"),
            "not restored: the user changed the volume"
        );
    }

    #[test]
    fn refresh_after_volume_changes_only_while_a_game_runs() {
        let t0 = Instant::now();
        let mut gm = GameMode::default();
        gm.on_volume_changed(t0);
        assert_eq!(gm.next_due(), None, "no game: nothing to refresh");
        gm.on_connected(t0);
        assert!(gm.poll(t0));
        gm.apply::<()>(Ok(cs2(lowered(), true)), t0);
        gm.on_volume_changed(t0);
        assert_eq!(gm.next_due(), Some(t0 + AFTER_VOLUME_CHANGE));
        assert!(gm.poll(t0 + AFTER_VOLUME_CHANGE));
        assert_eq!(gm.next_due(), None, "fetch in flight");
    }
}
