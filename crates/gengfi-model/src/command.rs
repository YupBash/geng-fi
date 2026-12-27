//! Commands accepted by the daemon (from the GUI, CLI, hotkeys, extensions, the
//! local API and the Deadlock companion). Commands are fire-and-forget: the
//! dispatcher validates them synchronously and reports asynchronous failures
//! through [`crate::Event::Error`].

use crate::ids::{AlbumId, ArtistId, PlaylistId, VideoId};
use crate::media::{LikeStatus, Track};
use crate::player::RepeatMode;
use crate::settings::{BlockTarget, PlaybackSettings};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnqueuePosition {
    /// Right after the current track.
    Next,
    /// At the end of the queue.
    #[default]
    End,
    /// After the current track and the songs the user added before, in the
    /// order they were added; what was already playing goes on afterwards.
    Added,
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
    /// Temporary music level while someone talks in a voice chat, in percent
    /// of the user's volume on the same perceptual scale (100 = normal, 30 =
    /// as if the volume slider were at 30 % of its position). Applied with a
    /// smooth fade; the volume itself and the saved session are unchanged.
    /// Not persisted: back to 100 at restart.
    SetDuck {
        percent: u8,
    },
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
    /// Replace everything after the current entry with `tracks`, without a
    /// message (a listening room's next song).
    SetUpNext {
        tracks: Vec<Track>,
        /// How many of the first ones were added by hand ([`EnqueuePosition::Added`]).
        #[serde(default)]
        added: usize,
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
    /// Shuffle the upcoming entries once (the current track keeps playing).
    ShuffleQueue,

    // ---- sleep timer, blocklist, settings ---------------------------------
    /// Pause after `minutes`, or at the end of the current track. Both unset
    /// cancels the timer.
    SetSleepTimer {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        minutes: Option<u32>,
        #[serde(default)]
        end_of_track: bool,
    },
    /// Never play this artist/track again in radio, autoplay and collections.
    /// Blocking the current track (or its artist) also skips it.
    Block {
        target: BlockTarget,
    },
    Unblock {
        target: BlockTarget,
    },
    /// Replace the playback settings (crossfade, equalizer, autoplay tuning...).
    SetPlaybackSettings {
        settings: PlaybackSettings,
    },
    /// Temporary equalizer preset (e.g. while a game runs); `None` restores the
    /// user's equalizer. Not persisted.
    SetEqOverride {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preset: Option<String>,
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
            Command::SetDuck { .. } => "set_duck",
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
            Command::SetUpNext { .. } => "set_up_next",
            Command::RemoveFromQueue { .. } => "remove_from_queue",
            Command::MoveInQueue { .. } => "move_in_queue",
            Command::ClearQueue { .. } => "clear_queue",
            Command::PlayQueueItem { .. } => "play_queue_item",
            Command::ShuffleQueue => "shuffle_queue",
            Command::SetSleepTimer { .. } => "set_sleep_timer",
            Command::Block { .. } => "block",
            Command::Unblock { .. } => "unblock",
            Command::SetPlaybackSettings { .. } => "set_playback_settings",
            Command::SetEqOverride { .. } => "set_eq_override",
            Command::Rate { .. } => "rate",
            Command::ToggleLikeCurrent => "toggle_like_current",
            Command::Overlay(_) => "overlay",
            Command::ShowWindow => "show_window",
            Command::Shutdown => "shutdown",
        }
    }

    /// It changes what plays or how: in a listening room, only the host's do.
    /// Volume, equalizer, other effects, sleep timer and likes stay each one's own.
    pub fn directs_music(&self, current: &PlaybackSettings) -> bool {
        match self {
            Command::Play
            | Command::Pause
            | Command::TogglePlay
            | Command::Stop
            | Command::Next
            | Command::Previous
            | Command::Seek { .. }
            | Command::SeekBy { .. }
            | Command::SetShuffle { .. }
            | Command::ToggleShuffle
            | Command::SetRepeat { .. }
            | Command::CycleRepeat
            | Command::SetAutoplay { .. }
            | Command::PlayTracks { .. }
            | Command::PlayPlaylist { .. }
            | Command::PlayAlbum { .. }
            | Command::PlayArtist { .. }
            | Command::PlayVideo { .. }
            | Command::StartRadio { .. }
            | Command::Enqueue { .. }
            | Command::SetUpNext { .. }
            | Command::RemoveFromQueue { .. }
            | Command::MoveInQueue { .. }
            | Command::ClearQueue { .. }
            | Command::PlayQueueItem { .. }
            | Command::ShuffleQueue
            // Blocking the song that plays skips it.
            | Command::Block { .. } => true,
            // Nightcore and slowed change the speed: the host sets them for all.
            Command::SetPlaybackSettings { settings } => !current.sound.guest_may_pick(settings.sound),
            Command::SetVolume { .. }
            | Command::ChangeVolume { .. }
            | Command::SetMuted { .. }
            | Command::ToggleMute
            | Command::SetDuck { .. }
            | Command::SetSleepTimer { .. }
            | Command::Unblock { .. }
            | Command::SetEqOverride { .. }
            | Command::Rate { .. }
            | Command::ToggleLikeCurrent
            | Command::Overlay(_)
            | Command::ShowWindow
            | Command::Shutdown => false,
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
            "shuffle_queue" => Command::ShuffleQueue,
            "sleep_timer_30" => Command::SetSleepTimer { minutes: Some(30), end_of_track: false },
            "sleep_timer_end_of_track" => Command::SetSleepTimer { minutes: None, end_of_track: true },
            "sleep_timer_cancel" => Command::SetSleepTimer { minutes: None, end_of_track: false },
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
        "shuffle_queue",
        "sleep_timer_30",
        "sleep_timer_end_of_track",
        "sleep_timer_cancel",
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
    fn the_host_directs_the_music_and_each_one_their_volume() {
        use crate::settings::SoundEffect;
        let now = PlaybackSettings::default();
        let nightcore = PlaybackSettings { sound: SoundEffect::Nightcore, ..now.clone() };
        let crossfade = PlaybackSettings { crossfade_secs: 4.0, ..now.clone() };
        assert!(Command::SetPlaybackSettings { settings: nightcore }.directs_music(&now));
        assert!(!Command::SetPlaybackSettings { settings: crossfade }.directs_music(&now));
        let bass = PlaybackSettings { sound: SoundEffect::BassBoost, ..now.clone() };
        let to_bass = Command::SetPlaybackSettings { settings: bass };
        assert!(!to_bass.directs_music(&now), "each one's own effect");
        let slowed = PlaybackSettings { sound: SoundEffect::SlowedReverb, ..now.clone() };
        assert!(to_bass.directs_music(&slowed), "it would leave the host's speed");
        assert!(Command::Pause.directs_music(&now) && Command::Seek { position_ms: 1 }.directs_music(&now));
        assert!(!Command::SetVolume { volume: 3 }.directs_music(&now) && !Command::ToggleMute.directs_music(&now));
    }

    #[test]
    fn command_json_shape() {
        let c = Command::SetVolume { volume: 40 };
        assert_eq!(serde_json::to_string(&c).unwrap(), r#"{"type":"set_volume","volume":40}"#);
        let parsed: Command = serde_json::from_str(r#"{"type":"next"}"#).unwrap();
        assert_eq!(parsed, Command::Next);
        let ov: Command = serde_json::from_str(r#"{"type":"overlay","action":"toggle"}"#).unwrap();
        assert_eq!(ov, Command::Overlay(OverlayAction::Toggle));
        let duck: Command = serde_json::from_str(r#"{"type":"set_duck","percent":30}"#).unwrap();
        assert_eq!(duck, Command::SetDuck { percent: 30 });
        assert_eq!(duck.name(), "set_duck");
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
