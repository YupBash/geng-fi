//! `[extensions.deadlock]` configuration.

use serde::{Deserialize, Serialize};

/// Companion settings. Every field has a default, so an absent table works.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CompanionConfig {
    /// Watched games (first match wins).
    pub games: Vec<GameDef>,
    /// What to do when a watched game starts.
    pub on_start: OnStart,
    /// What to do when it stops.
    pub on_stop: OnStop,
    /// Process poll period in seconds (minimum 1).
    pub poll_secs: u64,
}

impl Default for CompanionConfig {
    fn default() -> Self {
        Self { games: vec![GameDef::deadlock()], on_start: OnStart::default(), on_stop: OnStop::default(), poll_secs: 3 }
    }
}

/// A game and the executable names that identify it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameDef {
    pub name: String,
    /// Executable names, case-insensitive, `.exe` optional (`deadlock.exe`).
    pub processes: Vec<String>,
}

impl GameDef {
    /// Valve's Deadlock (`deadlock.exe`).
    pub fn deadlock() -> Self {
        Self { name: "Deadlock".into(), processes: vec!["deadlock.exe".into()] }
    }

    /// Whether one of `running` (lower-cased exe names) belongs to this game.
    pub fn matches(&self, running: &[String]) -> bool {
        self.processes.iter().map(|p| normalize_exe(p)).any(|p| !p.is_empty() && running.iter().any(|r| normalize_exe(r) == p))
    }
}

/// Lower-cases and appends `.exe` when no extension is given.
pub fn normalize_exe(name: &str) -> String {
    let n = name.trim().to_lowercase();
    if n.is_empty() || n.contains('.') { n } else { format!("{n}.exe") }
}

/// Actions applied when a game starts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OnStart {
    /// Absolute volume (0..=100). Takes precedence over `duck_percent`.
    pub volume: Option<u8>,
    /// Lower the current volume by this percentage (30 = 70 % of the volume).
    pub duck_percent: Option<u8>,
    /// Show the in-game overlay.
    pub show_overlay: bool,
    /// Start playback if paused/stopped with a track loaded.
    pub resume_playback: bool,
}

impl Default for OnStart {
    fn default() -> Self {
        Self { volume: None, duck_percent: Some(30), show_overlay: true, resume_playback: false }
    }
}

impl OnStart {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_partial_tables() {
        let c: CompanionConfig = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(c, CompanionConfig::default());
        assert_eq!(c.games[0].processes, vec!["deadlock.exe"]);
        assert_eq!(c.on_start.duck_percent, Some(30));
        let c: CompanionConfig = serde_json::from_value(serde_json::json!({
            "games": [{"name": "Roblox", "processes": ["RobloxPlayerBeta"]}],
            "on_start": {"volume": 25},
            "on_stop": {"pause": true}
        }))
        .unwrap();
        assert_eq!(c.games[0].name, "Roblox");
        assert_eq!(c.on_start.volume, Some(25));
        assert!(c.on_start.show_overlay);
        assert!(c.on_stop.pause && c.on_stop.restore_volume);
    }

    #[test]
    fn matching_is_case_insensitive_and_exe_optional() {
        let g = GameDef { name: "Roblox".into(), processes: vec!["RobloxPlayerBeta".into()] };
        assert!(g.matches(&["robloxplayerbeta.exe".into()]));
        assert!(!g.matches(&["roblox.exe".into()]));
        assert!(GameDef::deadlock().matches(&["DEADLOCK.EXE".into()]));
        assert!(!GameDef { name: "x".into(), processes: vec![" ".into()] }.matches(&[".exe".into(), String::new()]));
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
}
