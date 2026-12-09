//! Client-side mirrors of daemon state, updated from events.

use crate::lru::Lru;
use gengfi_model::{Command, Event, LikeStatus, PlaybackStatus, PlayerSnapshot, Track, VideoId};

/// Data fetched from the daemon for one page or panel.
#[derive(Clone, Debug, Default)]
pub enum Loadable<T> {
    #[default]
    Idle,
    Loading,
    Ready(T),
    Failed(String),
}

impl<T> Loadable<T> {
    /// The loaded value, if any.
    pub fn ready(&self) -> Option<&T> {
        match self {
            Loadable::Ready(v) => Some(v),
            _ => None,
        }
    }

    /// Mutable access to the loaded value, if any.
    pub fn ready_mut(&mut self) -> Option<&mut T> {
        match self {
            Loadable::Ready(v) => Some(v),
            _ => None,
        }
    }

    /// `true` when nothing was requested yet or the last request failed.
    pub fn needs_load(&self) -> bool {
        matches!(self, Loadable::Idle | Loadable::Failed(_))
    }

    /// Builds the state from a request result.
    pub fn from_result(result: gengfi_model::Result<T>) -> Self {
        match result {
            Ok(v) => Loadable::Ready(v),
            Err(e) => Loadable::Failed(e.message),
        }
    }
}

/// The player as known by the GUI: the last snapshot patched by events.
#[derive(Clone, Debug, Default)]
pub struct PlayerState {
    pub snapshot: PlayerSnapshot,
}

impl PlayerState {
    /// Re-anchors the interpolated position at `now_ms` (before changing the status).
    fn anchor(&mut self, now_ms: u64) {
        self.snapshot.position_ms = self.snapshot.position_at(now_ms);
        self.snapshot.captured_at_ms = now_ms;
    }

    /// Applies one daemon event. Returns `true` when the queue listing is stale.
    pub fn apply(&mut self, event: &Event, now_ms: u64) -> bool {
        let s = &mut self.snapshot;
        match event {
            Event::Snapshot { snapshot } => {
                let queue_changed = snapshot.queue_version != s.queue_version;
                *s = (**snapshot).clone();
                return queue_changed;
            }
            Event::TrackChanged { item, index } => {
                s.current = item.clone();
                s.index = *index;
                s.position_ms = 0;
                s.captured_at_ms = now_ms;
                s.duration_ms = item.as_ref().and_then(|i| i.track.duration_ms);
                s.stream = None;
                s.error = None;
            }
            Event::StatusChanged { status } => {
                self.anchor(now_ms);
                self.snapshot.status = *status;
                if *status == PlaybackStatus::Playing {
                    self.snapshot.error = None;
                }
            }
            Event::Position { position_ms, duration_ms } => {
                s.position_ms = *position_ms;
                s.captured_at_ms = now_ms;
                if duration_ms.is_some() {
                    s.duration_ms = *duration_ms;
                }
            }
            Event::VolumeChanged { volume, muted } => {
                s.volume = *volume;
                s.muted = *muted;
            }
            Event::QueueChanged { version, len, current_index } => {
                let stale = *version != s.queue_version;
                s.queue_version = *version;
                s.queue_len = *len;
                s.index = *current_index;
                return stale;
            }
            Event::ModeChanged { shuffle, repeat, autoplay } => {
                s.shuffle = *shuffle;
                s.repeat = *repeat;
                s.autoplay = *autoplay;
            }
            Event::StreamResolved { video_id, stream } => {
                if self.current_video().is_some_and(|v| v == video_id) {
                    self.snapshot.stream = Some(stream.clone());
                }
            }
            Event::LikeChanged { video_id, status } => {
                if let Some(item) = s.current.as_mut().filter(|i| &i.track.video_id == video_id) {
                    item.track.like_status = Some(*status);
                }
            }
            Event::Error { error, video_id } if video_id.is_none() || video_id.as_ref() == self.current_video() => {
                self.snapshot.error = Some(error.message.clone());
            }
            Event::SleepTimerChanged { timer } => self.snapshot.sleep_timer = *timer,
            Event::SettingsChanged { settings, eq_override } => {
                self.snapshot.settings = settings.clone();
                self.snapshot.eq_override = eq_override.clone();
            }
            Event::BlocklistChanged { artists, tracks } => self.snapshot.blocked_count = artists + tracks,
            _ => {}
        }
        false
    }

    /// Optimistic update for a command just sent, so sliders do not jump back
    /// while the event is in flight.
    pub fn optimistic(&mut self, command: &Command) {
        let s = &mut self.snapshot;
        match command {
            Command::Seek { position_ms } => {
                s.position_ms = *position_ms;
                s.captured_at_ms = gengfi_model::time::now_ms();
            }
            Command::SetVolume { volume } => s.volume = (*volume).min(100),
            Command::SetMuted { muted } => s.muted = *muted,
            // Quick equalizer edits build on each other, not on the last event.
            Command::SetPlaybackSettings { settings } => s.settings = settings.clone(),
            Command::SetEqOverride { preset } => s.eq_override = preset.clone(),
            _ => {}
        }
    }

    /// Position extrapolated to `now_ms`.
    pub fn position(&self, now_ms: u64) -> u64 {
        self.snapshot.position_at(now_ms)
    }

    /// The current track, if any.
    pub fn current_track(&self) -> Option<&Track> {
        self.snapshot.current.as_ref().map(|i| &i.track)
    }

    /// Video id of the current track.
    pub fn current_video(&self) -> Option<&VideoId> {
        self.current_track().map(|t| &t.video_id)
    }

    /// `true` while audio is (or is about to be) playing.
    pub fn is_playing(&self) -> bool {
        self.snapshot.status.is_active()
    }
}

/// Like statuses learned from events, overriding the (possibly stale) value
/// embedded in already loaded track lists. Bounded.
pub struct LikeOverrides {
    map: Lru<VideoId, LikeStatus>,
}

impl Default for LikeOverrides {
    fn default() -> Self {
        Self { map: Lru::new(512) }
    }
}

impl LikeOverrides {
    /// Records a status change.
    pub fn set(&mut self, video_id: VideoId, status: LikeStatus) {
        self.map.insert(video_id, status);
    }

    /// Effective like status of a track.
    pub fn status_of(&self, track: &Track) -> LikeStatus {
        self.map.peek(&track.video_id).copied().or(track.like_status).unwrap_or_default()
    }

    /// The rating to send to toggle the like of `track`.
    pub fn toggled(&self, track: &Track) -> LikeStatus {
        match self.status_of(track) {
            LikeStatus::Like => LikeStatus::Indifferent,
            _ => LikeStatus::Like,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_model::{QueueItem, RepeatMode};

    fn item(id: &str) -> QueueItem {
        QueueItem {
            id: 7,
            track: Track { video_id: id.into(), title: "T".into(), duration_ms: Some(200_000), ..Default::default() },
            origin: None,
        }
    }

    #[test]
    fn events_patch_the_snapshot() {
        let mut p = PlayerState::default();
        let snap =
            PlayerSnapshot { status: PlaybackStatus::Paused, queue_version: 3, volume: 50, ..Default::default() };
        assert!(p.apply(&Event::Snapshot { snapshot: Box::new(snap) }, 0));
        p.apply(&Event::TrackChanged { item: Some(item("abc")), index: Some(0) }, 1_000);
        assert_eq!(p.snapshot.duration_ms, Some(200_000));
        p.apply(&Event::StatusChanged { status: PlaybackStatus::Playing }, 1_000);
        assert_eq!(p.position(3_500), 2_500);
        // Pausing freezes the interpolated position.
        p.apply(&Event::StatusChanged { status: PlaybackStatus::Paused }, 4_000);
        assert_eq!(p.position(10_000), 3_000);
        p.apply(&Event::Position { position_ms: 60_000, duration_ms: None }, 11_000);
        assert_eq!(p.position(12_000), 60_000);
        p.apply(&Event::VolumeChanged { volume: 80, muted: true }, 0);
        assert!(p.snapshot.muted && p.snapshot.volume == 80);
        p.apply(&Event::ModeChanged { shuffle: true, repeat: RepeatMode::One, autoplay: false }, 0);
        assert!(p.snapshot.shuffle && p.snapshot.repeat == RepeatMode::One);
    }

    #[test]
    fn game_equalizer_is_followed_live() {
        let mut p = PlayerState::default();
        p.apply(&Event::Snapshot { snapshot: Box::default() }, 0);
        let settings = gengfi_model::PlaybackSettings::default();
        // A game starts after the window connected: the Equalizer card must know.
        p.apply(&Event::SettingsChanged { settings: settings.clone(), eq_override: Some("competitive".into()) }, 0);
        assert_eq!(p.snapshot.eq_override.as_deref(), Some("competitive"));
        p.apply(&Event::SettingsChanged { settings, eq_override: None }, 0);
        assert_eq!(p.snapshot.eq_override, None);
    }

    #[test]
    fn quick_equalizer_edits_build_on_each_other() {
        let mut p = PlayerState::default();
        p.apply(&Event::Snapshot { snapshot: Box::default() }, 0);
        // A band is released, then the next one is moved before the event is back.
        let mut first = p.snapshot.settings.clone();
        first.equalizer.preset = "custom".into();
        first.equalizer.enabled = true;
        first.equalizer.bands_db[0] = 4.0;
        p.optimistic(&Command::SetPlaybackSettings { settings: first });
        let mut second = p.snapshot.settings.clone();
        second.equalizer.bands_db[9] = -3.0;
        assert_eq!(second.equalizer.bands_db[0], 4.0, "the first edit is not lost");
        // "Use my equalizer in game" hides the notice at once.
        p.snapshot.eq_override = Some("competitive".into());
        p.optimistic(&Command::SetEqOverride { preset: None });
        assert_eq!(p.snapshot.eq_override, None);
    }

    #[test]
    fn queue_staleness_and_likes() {
        let mut p = PlayerState::default();
        assert!(!p.apply(&Event::QueueChanged { version: 0, len: 0, current_index: None }, 0));
        assert!(p.apply(&Event::QueueChanged { version: 1, len: 4, current_index: Some(2) }, 0));
        assert_eq!(p.snapshot.queue_len, 4);
        p.apply(&Event::TrackChanged { item: Some(item("abc")), index: Some(2) }, 0);
        p.apply(&Event::LikeChanged { video_id: "abc".into(), status: LikeStatus::Like }, 0);
        assert_eq!(p.current_track().and_then(|t| t.like_status), Some(LikeStatus::Like));
        p.apply(&Event::LikeChanged { video_id: "zzz".into(), status: LikeStatus::Dislike }, 0);
        assert_eq!(p.current_track().and_then(|t| t.like_status), Some(LikeStatus::Like));
    }

    #[test]
    fn like_overrides() {
        let mut likes = LikeOverrides::default();
        let t = Track { video_id: "v".into(), like_status: Some(LikeStatus::Like), ..Default::default() };
        assert_eq!(likes.status_of(&t), LikeStatus::Like);
        assert_eq!(likes.toggled(&t), LikeStatus::Indifferent);
        likes.set("v".into(), LikeStatus::Indifferent);
        assert_eq!(likes.toggled(&t), LikeStatus::Like);
    }

    #[test]
    fn loadable_helpers() {
        let l: Loadable<u8> = Loadable::from_result(Ok(3));
        assert_eq!(l.ready(), Some(&3));
        let f: Loadable<u8> = Loadable::from_result(Err(gengfi_model::GengfiError::network("down")));
        assert!(f.needs_load());
    }
}
