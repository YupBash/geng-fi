//! Player state as seen by clients and extensions.

use crate::media::Track;
use crate::settings::{PlaybackSettings, SleepTimer};
use crate::stream::AudioCodec;
use serde::{Deserialize, Serialize};

/// High level playback status.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackStatus {
    /// Nothing loaded (empty queue or explicit stop).
    #[default]
    Stopped,
    /// Resolving the stream URL / opening the decoder.
    Loading,
    /// Waiting for network data (playback stalled).
    Buffering,
    Playing,
    Paused,
}

impl PlaybackStatus {
    pub fn is_active(self) -> bool {
        matches!(self, PlaybackStatus::Playing | PlaybackStatus::Buffering | PlaybackStatus::Loading)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepeatMode {
    #[default]
    Off,
    /// Loop the whole queue.
    All,
    /// Loop the current track.
    One,
}

impl RepeatMode {
    pub fn cycle(self) -> Self {
        match self {
            RepeatMode::Off => RepeatMode::All,
            RepeatMode::All => RepeatMode::One,
            RepeatMode::One => RepeatMode::Off,
        }
    }
}

/// Where a queue entry came from (for "Playing from <playlist>" displays).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueOrigin {
    pub kind: OriginKind,
    /// Playlist / album / artist id, when relevant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OriginKind {
    Playlist,
    Album,
    Artist,
    Radio,
    Search,
    Autoplay,
    #[default]
    Manual,
}

/// One entry of the play queue. `id` is unique within a daemon session and stable
/// across reorders, so clients address entries by id rather than by index (no races).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QueueItem {
    pub id: u64,
    pub track: Track,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<QueueOrigin>,
}

/// Technical details of the stream being played (shown in diagnostics/UI).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StreamSummary {
    pub codec: AudioCodec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitrate: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_rate: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channels: Option<u16>,
    /// Name of the resolver that produced the URL (`native`, `yt-dlp`, `cache`).
    pub resolver: String,
    /// Normalization gain applied, in dB (0 when disabled/unknown).
    #[serde(default)]
    pub gain_db: f32,
    /// `true` when served from the local audio cache.
    #[serde(default)]
    pub cached: bool,
}

/// Tempo of the current song, found by listening to it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tempo {
    /// Beats per minute.
    pub bpm: f32,
    /// Track time (ms) of one beat: the others are whole periods away.
    pub beat_ms: u64,
}

impl Tempo {
    /// Where `position_ms` falls between two beats (0 on a beat, up to 1).
    pub fn phase(&self, position_ms: u64) -> f32 {
        let period = 60_000.0 / self.bpm.max(1.0);
        ((position_ms as f32 - self.beat_ms as f32) / period).rem_euclid(1.0)
    }

    /// Where `position_ms` falls in a cycle of `beats` beats (0 on the
    /// cycle's first beat, up to 1).
    pub fn phase_over(&self, position_ms: u64, beats: u32) -> f32 {
        let period = 60_000.0 / self.bpm.max(1.0) * beats.max(1) as f32;
        ((position_ms as f32 - self.beat_ms as f32) / period).rem_euclid(1.0)
    }
}

/// Complete, cheap-to-clone view of the player. Clients interpolate the position
/// between events using `position_ms` + `captured_at_ms` when `status == Playing`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlayerSnapshot {
    pub status: PlaybackStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<QueueItem>,
    /// Index of `current` in the queue's *playback order*.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
    pub position_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// 0..=100 (perceptual scale; the engine applies a curve).
    pub volume: u8,
    pub muted: bool,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    /// Append radio recommendations when the queue runs out.
    pub autoplay: bool,
    pub queue_len: usize,
    /// Incremented on every queue mutation.
    pub queue_version: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<StreamSummary>,
    /// Tempo of the current song, once heard for a few seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tempo: Option<Tempo>,
    /// Last playback error message, cleared when playback resumes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Active sleep timer, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sleep_timer: Option<SleepTimer>,
    /// Current playback settings.
    #[serde(default)]
    pub settings: PlaybackSettings,
    /// Temporary equalizer preset in effect (e.g. set by the game companion).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eq_override: Option<String>,
    /// Number of blocked artists + tracks.
    #[serde(default)]
    pub blocked_count: usize,
    /// Unix time (ms) at which this snapshot was taken.
    pub captured_at_ms: u64,
}

impl PlayerSnapshot {
    /// Position extrapolated to `now_ms` (unix ms) while playing, at the speed
    /// of the sound effect (nightcore runs through the song faster than the clock).
    pub fn position_at(&self, now_ms: u64) -> u64 {
        let base = self.position_ms;
        let pos = if self.status == PlaybackStatus::Playing {
            let elapsed = now_ms.saturating_sub(self.captured_at_ms);
            base + elapsed * u64::from(self.settings.sound.speed_permille()) / 1000
        } else {
            base
        };
        match self.duration_ms {
            Some(d) => pos.min(d),
            None => pos,
        }
    }
}

/// Full queue listing.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct QueueSnapshot {
    /// Entries in playback order (shuffled order when shuffle is on).
    pub items: Vec<QueueItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_index: Option<usize>,
    pub version: u64,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    /// How many entries right after the current one were added by hand.
    #[serde(default)]
    pub added: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn position_interpolation() {
        let s = PlayerSnapshot {
            status: PlaybackStatus::Playing,
            position_ms: 10_000,
            duration_ms: Some(12_000),
            captured_at_ms: 1_000,
            ..Default::default()
        };
        assert_eq!(s.position_at(2_000), 11_000);
        assert_eq!(s.position_at(9_000), 12_000); // clamped to duration
        let paused = PlayerSnapshot { status: PlaybackStatus::Paused, ..s.clone() };
        assert_eq!(paused.position_at(9_000), 10_000);
        // Nightcore runs through the song a quarter faster than the clock.
        let mut fast = PlayerSnapshot { duration_ms: Some(60_000), ..s };
        fast.settings.sound = crate::settings::SoundEffect::Nightcore;
        assert_eq!(fast.position_at(5_000), 15_000);
    }

    #[test]
    fn repeat_cycle() {
        assert_eq!(RepeatMode::Off.cycle(), RepeatMode::All);
        assert_eq!(RepeatMode::All.cycle(), RepeatMode::One);
        assert_eq!(RepeatMode::One.cycle(), RepeatMode::Off);
    }
}
