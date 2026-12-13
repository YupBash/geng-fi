//! Engine configuration (`[engine]` table of `config.toml`).

use serde::{Deserialize, Serialize};

/// Tunables of the player engine. Every field has a default, so a partial (or
/// missing) config table deserializes into a working configuration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineConfig {
    /// Volume (0..=100) used when no session is restored.
    pub default_volume: u8,
    /// Attenuate-only loudness normalization based on YouTube's loudness metadata.
    pub normalize: bool,
    /// Append radio recommendations when the queue runs out.
    pub autoplay: bool,
    /// Resolve and preload the next entry when this many seconds remain.
    pub prefetch_secs: u64,
    /// Report plays to the account's history.
    pub report_history: bool,
    /// Seconds of real playback after which a play is reported.
    pub history_after_secs: u64,
    /// Restore the previous queue (paused) at startup.
    pub restore_session: bool,
    /// Upper bound on queue entries (playlists are truncated).
    pub max_queue_len: usize,
    /// "Previous" restarts the track when the position exceeds this.
    pub previous_restart_ms: u64,
    /// Minimum interval between two `Event::Position` while playing.
    pub position_event_ms: u64,
    /// Maximum number of resolved stream URLs kept in memory.
    pub stream_cache_entries: usize,
    /// A cached stream URL is reused only until `expires_at - margin`.
    pub stream_url_margin_secs: u64,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            default_volume: 60,
            normalize: true,
            autoplay: true,
            prefetch_secs: 25,
            report_history: true,
            history_after_secs: 30,
            restore_session: true,
            max_queue_len: 5000,
            previous_restart_ms: 3000,
            position_event_ms: 1000,
            stream_cache_entries: 128,
            stream_url_margin_secs: 300,
        }
    }
}

impl EngineConfig {
    /// Normalization for a stream whose loudness is `loudness_db` relative to
    /// the reference level: the gain in dB, and whether to measure the loudness
    /// while playing instead (YouTube did not report it). Loud songs are lowered
    /// by up to 15 dB, quiet ones raised by up to 6 dB (a limiter keeps the
    /// peaks from clipping).
    pub fn normalization(&self, loudness_db: Option<f32>) -> (f32, bool) {
        match loudness_db {
            _ if !self.normalize => (0.0, false),
            Some(l) if l.is_finite() => ((-l).clamp(-15.0, 6.0), false),
            _ => (0.0, true),
        }
    }
}

/// Maps a perceptual volume (0..=100) to a linear gain (0.0..=1.0) with a cubic
/// curve, which matches loudness perception much better than a linear ramp.
pub fn volume_to_gain(volume: u8, muted: bool) -> f32 {
    if muted {
        return 0.0;
    }
    let v = f32::from(volume.min(100)) / 100.0;
    v * v * v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_config_uses_defaults() {
        let cfg: EngineConfig = serde_json::from_str(r#"{"default_volume": 30}"#).unwrap();
        assert_eq!(cfg.default_volume, 30);
        assert_eq!(cfg.max_queue_len, 5000);
        assert!(cfg.autoplay);
    }

    #[test]
    fn normalization_lowers_loud_songs_and_raises_quiet_ones() {
        let cfg = EngineConfig::default();
        assert_eq!(cfg.normalization(Some(-4.0)), (4.0, false));
        assert_eq!(cfg.normalization(Some(-20.0)), (6.0, false));
        assert_eq!(cfg.normalization(Some(6.5)), (-6.5, false));
        assert_eq!(cfg.normalization(Some(40.0)), (-15.0, false));
        assert_eq!(cfg.normalization(None), (0.0, true), "unknown: measured");
        assert_eq!(cfg.normalization(Some(f32::NAN)), (0.0, true));
        let off = EngineConfig { normalize: false, ..cfg };
        assert_eq!(off.normalization(Some(6.5)), (0.0, false));
        assert_eq!(off.normalization(None), (0.0, false));
    }

    #[test]
    fn cubic_volume_curve() {
        assert_eq!(volume_to_gain(0, false), 0.0);
        assert_eq!(volume_to_gain(100, false), 1.0);
        assert!((volume_to_gain(50, false) - 0.125).abs() < 1e-6);
        assert_eq!(volume_to_gain(200, false), 1.0);
        assert_eq!(volume_to_gain(80, true), 0.0);
    }
}
