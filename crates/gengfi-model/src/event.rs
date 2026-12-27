//! Events broadcast by the daemon to extensions, API subscribers (SSE) and the
//! desktop shell. Delivery is best-effort: slow subscribers drop events instead of
//! blocking the engine, so consumers that need full state should re-read a
//! [`crate::PlayerSnapshot`] after reconnecting.

use crate::error::GengfiError;
use crate::ids::VideoId;
use crate::media::LikeStatus;
use crate::player::{PlaybackStatus, PlayerSnapshot, QueueItem, RepeatMode, StreamSummary, Tempo};
use crate::search::SearchFilter;
use crate::service::AuthStatus;
use crate::settings::{PlaybackSettings, SleepTimer};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// Full state; sent first to every new subscriber and after large changes.
    Snapshot {
        snapshot: Box<PlayerSnapshot>,
    },
    /// The current track changed (`item == None` when the queue ended / stopped).
    TrackChanged {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<QueueItem>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<usize>,
    },
    /// The current entry ended and starts again from the beginning (repeat
    /// one, or a one-entry queue on repeat all). `TrackChanged` is not sent
    /// because the entry is the same: this marks a new play of it.
    TrackRestarted {
        item_id: u64,
        video_id: VideoId,
    },
    StatusChanged {
        status: PlaybackStatus,
    },
    /// Throttled (about 1 Hz while playing) plus on every seek.
    Position {
        position_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
    },
    VolumeChanged {
        volume: u8,
        muted: bool,
    },
    QueueChanged {
        version: u64,
        len: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current_index: Option<usize>,
    },
    ModeChanged {
        shuffle: bool,
        repeat: RepeatMode,
        autoplay: bool,
    },
    /// Stream details of the current track became known.
    StreamResolved {
        video_id: VideoId,
        stream: StreamSummary,
    },
    LikeChanged {
        video_id: VideoId,
        status: LikeStatus,
    },
    /// The tempo of the current song was found (or updated).
    TempoChanged {
        video_id: VideoId,
        tempo: Tempo,
    },
    /// A search was executed through the daemon (for extensions/analytics hooks).
    SearchPerformed {
        query: String,
        filter: SearchFilter,
        result_count: usize,
    },
    AuthChanged {
        status: AuthStatus,
    },
    /// User-facing error (playback failure, network outage, ...).
    Error {
        error: GengfiError,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        video_id: Option<VideoId>,
    },
    /// Informational message worth a toast ("Added 12 tracks to the queue").
    Notice {
        message: String,
    },
    /// The overlay was shown/hidden or its interactivity changed.
    OverlayChanged {
        visible: bool,
        interactive: bool,
    },
    /// A watched game started or stopped (emitted by game companions).
    GameState {
        game: String,
        running: bool,
    },
    /// The sleep timer was set, fired or cancelled (`None`).
    SleepTimerChanged {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timer: Option<SleepTimer>,
    },
    /// The blocklist changed.
    BlocklistChanged {
        artists: usize,
        tracks: usize,
    },
    /// Playback settings or the temporary equalizer changed (also visible in
    /// the snapshot).
    SettingsChanged {
        settings: PlaybackSettings,
        /// Temporary equalizer preset in effect (see `PlayerSnapshot::eq_override`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        eq_override: Option<String>,
    },
    /// A non-music segment of the current video was skipped.
    SegmentSkipped {
        video_id: VideoId,
        from_ms: u64,
        to_ms: u64,
    },
    /// A "Listen on Geng-fi" link was opened on this PC: ask what to do with it.
    ListenLink {
        link: crate::listen::ListenLink,
    },
    /// Custom event published by an extension.
    Extension {
        extension: String,
        name: String,
        payload: serde_json::Value,
    },
    /// The daemon is shutting down; subscribers should disconnect.
    Shutdown,
}

impl Event {
    /// Stable event name (the serde tag), used as SSE `event:` field and as script
    /// handler suffix (`on_track_changed`, ...).
    pub fn name(&self) -> &'static str {
        match self {
            Event::Snapshot { .. } => "snapshot",
            Event::TrackChanged { .. } => "track_changed",
            Event::TrackRestarted { .. } => "track_restarted",
            Event::StatusChanged { .. } => "status_changed",
            Event::Position { .. } => "position",
            Event::VolumeChanged { .. } => "volume_changed",
            Event::QueueChanged { .. } => "queue_changed",
            Event::ModeChanged { .. } => "mode_changed",
            Event::StreamResolved { .. } => "stream_resolved",
            Event::TempoChanged { .. } => "tempo_changed",
            Event::LikeChanged { .. } => "like_changed",
            Event::SearchPerformed { .. } => "search_performed",
            Event::AuthChanged { .. } => "auth_changed",
            Event::Error { .. } => "error",
            Event::Notice { .. } => "notice",
            Event::OverlayChanged { .. } => "overlay_changed",
            Event::GameState { .. } => "game_state",
            Event::SleepTimerChanged { .. } => "sleep_timer_changed",
            Event::BlocklistChanged { .. } => "blocklist_changed",
            Event::SettingsChanged { .. } => "settings_changed",
            Event::SegmentSkipped { .. } => "segment_skipped",
            Event::ListenLink { .. } => "listen_link",
            Event::Extension { .. } => "extension",
            Event::Shutdown => "shutdown",
        }
    }

    /// High-frequency events that subscribers may coalesce or drop first.
    pub fn is_high_frequency(&self) -> bool {
        matches!(self, Event::Position { .. })
    }

    pub const NAMES: &'static [&'static str] = &[
        "snapshot",
        "track_changed",
        "track_restarted",
        "status_changed",
        "position",
        "volume_changed",
        "queue_changed",
        "mode_changed",
        "stream_resolved",
        "like_changed",
        "search_performed",
        "auth_changed",
        "error",
        "notice",
        "overlay_changed",
        "game_state",
        "sleep_timer_changed",
        "blocklist_changed",
        "settings_changed",
        "segment_skipped",
        "listen_link",
        "extension",
        "shutdown",
    ];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_names_match_serde_tags() {
        let samples = vec![
            Event::StatusChanged { status: PlaybackStatus::Playing },
            Event::TrackRestarted { item_id: 7, video_id: VideoId::new("v1") },
            Event::Position { position_ms: 1, duration_ms: None },
            Event::VolumeChanged { volume: 3, muted: false },
            Event::Notice { message: "hi".into() },
            Event::GameState { game: "deadlock".into(), running: true },
            Event::ListenLink { link: crate::listen::ListenLink::song("dQw4w9WgXcQ").unwrap() },
            Event::Shutdown,
        ];
        for e in samples {
            let v = serde_json::to_value(&e).unwrap();
            assert_eq!(v["type"], e.name());
            assert!(Event::NAMES.contains(&e.name()));
            let back: Event = serde_json::from_value(v).unwrap();
            assert_eq!(back, e);
        }
    }

    #[test]
    fn settings_changed_carries_the_temporary_equalizer() {
        let e =
            Event::SettingsChanged { settings: PlaybackSettings::default(), eq_override: Some("competitive".into()) };
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v["eq_override"], "competitive");
        assert_eq!(serde_json::from_value::<Event>(v).unwrap(), e);
        // Older senders did not have the field: no override.
        let old: Event =
            serde_json::from_value(serde_json::json!({"type": "settings_changed", "settings": {}})).unwrap();
        assert_eq!(old, Event::SettingsChanged { settings: PlaybackSettings::default(), eq_override: None });
    }
}
