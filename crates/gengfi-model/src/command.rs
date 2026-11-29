//! Commands accepted by the daemon (from the GUI, CLI, hotkeys, extensions, the
//! local API and the Deadlock companion). Commands are fire-and-forget: the
//! dispatcher validates them synchronously and reports asynchronous failures
//! through [`crate::Event::Error`].

use crate::ids::{AlbumId, ArtistId, PlaylistId, VideoId};
use crate::media::{LikeStatus, Track};
use crate::player::RepeatMode;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnqueuePosition {
    /// Right after the current track.
    Next,
    /// At the end of the queue.
    #[default]
    End,
}

/// Overlay (in-game mini player) actions, handled by the desktop shell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum OverlayAction {
    Show,
    Hide,
    Toggle,
    /// Interactive = accepts mouse input (buttons, dragging). Otherwise click-through.
    SetInteractive {
        interactive: bool,
    },
    ToggleInteractive,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    // ---- transport -------------------------------------------------------
    Play,
    Pause,
    TogglePlay,
    Stop,
    Next,
    /// Restarts the current track if more than a few seconds in, else goes back.
    Previous,
    Seek {
        position_ms: u64,
    },
    SeekBy {
        delta_ms: i64,
    },

    // ---- volume & modes --------------------------------------------------
    /// 0..=100 perceptual volume.
    SetVolume {
        volume: u8,
    },
    ChangeVolume {
        delta: i8,
    },
    SetMuted {
        muted: bool,
    },
    ToggleMute,
    SetShuffle {
        enabled: bool,
    },
    ToggleShuffle,
    SetRepeat {
        mode: RepeatMode,
    },
    CycleRepeat,
    SetAutoplay {
        enabled: bool,
    },

    // ---- starting playback ----------------------------------------------
    /// Replace the queue with `tracks` and start at `start_index`.
    PlayTracks {
        tracks: Vec<Track>,
        #[serde(default)]
        start_index: usize,
        /// Optional "playing from" label.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin_title: Option<String>,
    },
    /// Load a whole playlist (all pages) into the queue.
    PlayPlaylist {
        playlist_id: PlaylistId,
        #[serde(default)]
        start_index: usize,
        #[serde(default)]
        shuffle: bool,
    },
    PlayAlbum {
        album_id: AlbumId,
        #[serde(default)]
        start_index: usize,
        #[serde(default)]
        shuffle: bool,
    },
    /// Play an artist's songs (shuffled or in order).
    PlayArtist {
        artist_id: ArtistId,
        #[serde(default)]
        shuffle: bool,
    },
    /// Play a single video id (metadata fetched by the daemon).
    PlayVideo {
        video_id: VideoId,
    },
    /// Start a radio (endless recommendations) seeded by a track.
    StartRadio {
        video_id: VideoId,
    },

    // ---- queue -----------------------------------------------------------
    Enqueue {
        tracks: Vec<Track>,
        #[serde(default)]
        position: EnqueuePosition,
    },
    RemoveFromQueue {
        item_id: u64,
    },
    MoveInQueue {
        item_id: u64,
        to_index: usize,
    },
    /// Clear the queue (optionally keeping the current track playing).
    ClearQueue {
        #[serde(default)]
        keep_current: bool,
    },
    /// Jump to a queue entry.
    PlayQueueItem {
        item_id: u64,
    },

    // ---- library ---------------------------------------------------------
    /// Rate a track (`None` = the current track).
    Rate {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        video_id: Option<VideoId>,
        rating: LikeStatus,
    },
    /// Like the current track, or remove the like if already liked.
    ToggleLikeCurrent,

    // ---- desktop shell ---------------------------------------------------
    Overlay(OverlayAction),
    /// Ask the GUI (if running) to show itself; the shell may launch it.
    ShowWindow,
    /// Stop playback, save the session and exit the daemon.
    Shutdown,
}

impl Command {
    /// Stable short name, used for logging, hotkey bindings and script APIs.
    pub fn name(&self) -> &'static str {
        match self {
            Command::Play => "play",
            Command::Pause => "pause",
            Command::TogglePlay => "toggle_play",
            Command::Stop => "stop",
            Command::Next => "next",
            Command::Previous => "previous",
            Command::Seek { .. } => "seek",
            Command::SeekBy { .. } => "seek_by",
            Command::SetVolume { .. } => "set_volume",
            Command::ChangeVolume { .. } => "change_volume",
            Command::SetMuted { .. } => "set_muted",
            Command::ToggleMute => "toggle_mute",
            Command::SetShuffle { .. } => "set_shuffle",
            Command::ToggleShuffle => "toggle_shuffle",
            Command::SetRepeat { .. } => "set_repeat",
            Command::CycleRepeat => "cycle_repeat",
            Command::SetAutoplay { .. } => "set_autoplay",
            Command::PlayTracks { .. } => "play_tracks",
            Command::PlayPlaylist { .. } => "play_playlist",
            Command::PlayAlbum { .. } => "play_album",
            Command::PlayArtist { .. } => "play_artist",
            Command::PlayVideo { .. } => "play_video",
            Command::StartRadio { .. } => "start_radio",
            Command::Enqueue { .. } => "enqueue",
            Command::RemoveFromQueue { .. } => "remove_from_queue",
            Command::MoveInQueue { .. } => "move_in_queue",
            Command::ClearQueue { .. } => "clear_queue",
            Command::PlayQueueItem { .. } => "play_queue_item",
            Command::Rate { .. } => "rate",
            Command::ToggleLikeCurrent => "toggle_like_current",
            Command::Overlay(_) => "overlay",
            Command::ShowWindow => "show_window",
            Command::Shutdown => "shutdown",
        }
    }

    /// Parses the simple, argument-less command names used by hotkey bindings and
    /// the CLI (`"toggle_play"`, `"next"`, `"volume_up"`, `"overlay_toggle"`, ...).
    pub fn from_action_name(name: &str) -> Option<Command> {
        Some(match name {
            "play" => Command::Play,
            "pause" => Command::Pause,
            "toggle_play" | "play_pause" => Command::TogglePlay,
            "stop" => Command::Stop,
            "next" => Command::Next,
            "previous" | "prev" => Command::Previous,
            "seek_forward" => Command::SeekBy { delta_ms: 10_000 },
            "seek_backward" => Command::SeekBy { delta_ms: -10_000 },
            "volume_up" => Command::ChangeVolume { delta: 5 },
            "volume_down" => Command::ChangeVolume { delta: -5 },
            "toggle_mute" | "mute" => Command::ToggleMute,
            "toggle_shuffle" | "shuffle" => Command::ToggleShuffle,
            "cycle_repeat" | "repeat" => Command::CycleRepeat,
            "toggle_like" | "like" => Command::ToggleLikeCurrent,
            "overlay_toggle" => Command::Overlay(OverlayAction::Toggle),
            "overlay_show" => Command::Overlay(OverlayAction::Show),
            "overlay_hide" => Command::Overlay(OverlayAction::Hide),
            "overlay_interactive" => Command::Overlay(OverlayAction::ToggleInteractive),
            "show_window" => Command::ShowWindow,
            "shutdown" | "quit" => Command::Shutdown,
            _ => return None,
        })
    }

    /// Names accepted by [`Command::from_action_name`] (for docs, config validation
    /// and help screens).
    pub const ACTION_NAMES: &'static [&'static str] = &[
        "play",
        "pause",
        "toggle_play",
        "stop",
        "next",
        "previous",
        "seek_forward",
        "seek_backward",
        "volume_up",
        "volume_down",
        "toggle_mute",
        "toggle_shuffle",
        "cycle_repeat",
        "toggle_like",
        "overlay_toggle",
        "overlay_show",
        "overlay_hide",
        "overlay_interactive",
        "show_window",
        "shutdown",
    ];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_json_shape() {
        let c = Command::SetVolume { volume: 40 };
        assert_eq!(serde_json::to_string(&c).unwrap(), r#"{"type":"set_volume","volume":40}"#);
        let parsed: Command = serde_json::from_str(r#"{"type":"next"}"#).unwrap();
        assert_eq!(parsed, Command::Next);
        let ov: Command = serde_json::from_str(r#"{"type":"overlay","action":"toggle"}"#).unwrap();
        assert_eq!(ov, Command::Overlay(OverlayAction::Toggle));
        let pp: Command = serde_json::from_str(r#"{"type":"play_playlist","playlist_id":"PL1"}"#).unwrap();
        assert_eq!(pp, Command::PlayPlaylist { playlist_id: "PL1".into(), start_index: 0, shuffle: false });
    }

    #[test]
    fn every_action_name_parses() {
        for name in Command::ACTION_NAMES {
            assert!(Command::from_action_name(name).is_some(), "{name}");
        }
        assert!(Command::from_action_name("nope").is_none());
    }
}
