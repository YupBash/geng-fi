//! Client-side mirrors of daemon state, updated from events.

use crate::lru::Lru;
use crate::messages;
use gengfi_model::{Command, Event, GengfiError, LikeStatus, PlaybackStatus, PlayerSnapshot, Track, VideoId};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Playing this long past the end of the displayed track means its change was
/// missed: the GUI asks the service where it is.
const STALE_AFTER_END_MS: u64 = 3_000;
/// Minimum delay between two catch-up requests.
const RESYNC_INTERVAL: Duration = Duration::from_secs(5);

/// Data fetched from the daemon for one page or panel.
#[derive(Clone, Debug, Default)]
pub enum Loadable<T> {
    #[default]
    Idle,
    Loading,
    Ready(T),
    Failed(GengfiError),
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
            Err(e) => Loadable::Failed(e),
        }
    }
}

/// The player as known by the GUI: the last snapshot patched by events.
#[derive(Clone, Debug, Default)]
pub struct PlayerState {
    pub snapshot: PlayerSnapshot,
    /// Events applied so far.
    applied: u64,
    /// Events the listener had to drop (the UI was far behind).
    dropped: Arc<AtomicU64>,
    /// `dropped` as covered by the last snapshot.
    dropped_seen: u64,
    /// When the last catch-up snapshot was requested.
    resync_at: Option<Instant>,
    /// The last error and its song: the snapshot only has the error's text.
    failure: Option<(GengfiError, Option<VideoId>)>,
    /// Since when (ms) the music asked for is awaited.
    waiting_since: Option<u64>,
    /// Something was asked that the service has not answered yet.
    asked: bool,
}

/// A wait shorter than this isn't shown.
const SHORT_WAIT_MS: u64 = 200;
/// Reading a long playlist on a slow network takes less than this.
const ANSWER_TIMEOUT_MS: u64 = 45_000;

/// What the GUI knew when it requested a catch-up snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResyncMark {
    applied: u64,
    dropped: u64,
}

impl PlayerState {
    /// Counter the event listener bumps for each event it drops.
    pub fn dropped_events(&self) -> Arc<AtomicU64> {
        self.dropped.clone()
    }

    /// `true` while playing well past the end of the displayed track.
    fn looks_stale(&self, now_ms: u64) -> bool {
        let s = &self.snapshot;
        let speed = u64::from(s.settings.sound.speed_permille());
        let position = s.position_ms + now_ms.saturating_sub(s.captured_at_ms) * speed / 1000;
        s.status == PlaybackStatus::Playing && s.duration_ms.is_some_and(|d| position > d + STALE_AFTER_END_MS)
    }

    /// Asks for a snapshot (at most every few seconds) when events were
    /// dropped or the displayed track looks stale; give the mark back to
    /// [`PlayerState::resync`] with the answer.
    pub fn resync_due(&mut self, now_ms: u64, now: Instant) -> Option<ResyncMark> {
        let dropped = self.dropped.load(Ordering::Acquire);
        if dropped == self.dropped_seen && !self.looks_stale(now_ms) {
            return None;
        }
        if self.resync_at.is_some_and(|at| now.saturating_duration_since(at) < RESYNC_INTERVAL) {
            return None;
        }
        self.resync_at = Some(now);
        Some(ResyncMark { applied: self.applied, dropped })
    }

    /// Adopts a snapshot requested at `mark`: the service's current track wins
    /// over the displayed one. Ignored when an event was applied or dropped
    /// meanwhile (it may be newer than the snapshot; the next check asks again).
    pub fn resync(&mut self, snapshot: PlayerSnapshot, mark: ResyncMark) -> bool {
        if mark.applied != self.applied || mark.dropped != self.dropped.load(Ordering::Acquire) {
            return false;
        }
        self.dropped_seen = mark.dropped;
        self.apply(&Event::Snapshot { snapshot: Box::new(snapshot) }, 0);
        true
    }

    /// Why the current song doesn't play, as a sentence.
    pub fn problem(&self) -> Option<String> {
        let text = self.snapshot.error.as_ref()?;
        Some(match &self.failure {
            Some((e, video_id)) if e.message == *text => self.explain(e, video_id.as_ref()),
            _ => text.clone(),
        })
    }

    /// An error of the service about `video_id`, as a sentence that names the
    /// song when it's the current one.
    pub fn explain(&self, error: &GengfiError, video_id: Option<&VideoId>) -> String {
        let Some(id) = video_id else { return messages::error(error) };
        let current = self.snapshot.current.as_ref().map(|c| &c.track).filter(|t| t.video_id == *id);
        messages::playback_error(error, current.map(|t| t.title.as_str()).filter(|t| !t.is_empty()))
    }

    /// Re-anchors the interpolated position at `now_ms` (before changing the status).
    fn anchor(&mut self, now_ms: u64) {
        self.snapshot.position_ms = self.snapshot.position_at(now_ms);
        self.snapshot.captured_at_ms = now_ms;
    }

    /// Applies one daemon event. Returns `true` when the queue listing is stale.
    pub fn apply(&mut self, event: &Event, now_ms: u64) -> bool {
        self.applied += 1;
        let stale_queue = self.patch(event, now_ms);
        match event {
            Event::Snapshot { snapshot } => self.answered(snapshot.captured_at_ms),
            Event::StatusChanged { .. } | Event::Error { .. } => self.answered(now_ms),
            _ => {}
        }
        stale_queue
    }

    /// The service answered the last request: only its status tells from now on
    /// whether music is awaited.
    fn answered(&mut self, now_ms: u64) {
        self.asked = false;
        if self.awaits_audio() {
            self.waiting_since.get_or_insert(now_ms);
        } else {
            self.waiting_since = None;
        }
    }

    fn awaits_audio(&self) -> bool {
        matches!(self.snapshot.status, PlaybackStatus::Loading | PlaybackStatus::Buffering)
    }

    fn patch(&mut self, event: &Event, now_ms: u64) -> bool {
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
                s.tempo = None;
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
            Event::TempoChanged { video_id, tempo } => {
                if self.current_video().is_some_and(|v| v == video_id) {
                    self.snapshot.tempo = Some(*tempo);
                }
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
                self.failure = Some((error.clone(), video_id.clone()));
            }
            Event::SleepTimerChanged { timer } => self.snapshot.sleep_timer = *timer,
            Event::SettingsChanged { settings, eq_override } => {
                // The speed may change: the position so far stays put.
                self.anchor(now_ms);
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
    pub fn optimistic(&mut self, command: &Command, now_ms: u64) {
        let s = &mut self.snapshot;
        match command {
            Command::Seek { position_ms } => {
                s.position_ms = *position_ms;
                s.captured_at_ms = now_ms;
            }
            Command::SetVolume { volume } => s.volume = (*volume).min(100),
            Command::SetMuted { muted } => s.muted = *muted,
            // Quick equalizer edits build on each other, not on the last event.
            Command::SetPlaybackSettings { settings } => {
                self.anchor(now_ms);
                self.snapshot.settings = settings.clone();
            }
            Command::SetEqOverride { preset } => self.snapshot.eq_override = preset.clone(),
            // The songs of a playlist are read first: no event until then.
            Command::PlayTracks { .. }
            | Command::PlayPlaylist { .. }
            | Command::PlayAlbum { .. }
            | Command::PlayArtist { .. }
            | Command::PlayVideo { .. }
            | Command::StartRadio { .. } => {
                self.asked = true;
                self.waiting_since.get_or_insert(now_ms);
            }
            _ => {}
        }
    }

    /// A command failed on its way to the service: nothing will come of it.
    pub fn not_answered(&mut self) {
        let since = self.waiting_since.unwrap_or_default();
        self.answered(since);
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

    /// `true` when the music asked for takes a noticeable time to come.
    pub fn is_loading(&self, now_ms: u64) -> bool {
        self.waiting_since.is_some_and(|since| {
            let waited = now_ms.saturating_sub(since);
            waited >= SHORT_WAIT_MS && (self.awaits_audio() || waited < ANSWER_TIMEOUT_MS)
        })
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

    fn play_playlist() -> Command {
        Command::PlayPlaylist { playlist_id: "PL1".into(), start_index: 0, shuffle: false }
    }

    #[test]
    fn a_song_that_is_slow_to_start_shows_as_loading() {
        let mut p = PlayerState::default();
        assert!(!p.is_loading(0));
        p.apply(&Event::StatusChanged { status: PlaybackStatus::Loading }, 1_000);
        p.apply(&Event::TrackChanged { item: Some(item("abc")), index: Some(0) }, 1_000);
        assert!(!p.is_loading(1_100), "nothing flashes when it starts at once");
        assert!(p.is_loading(1_500));
        p.apply(&Event::StatusChanged { status: PlaybackStatus::Playing }, 2_000);
        assert!(!p.is_loading(9_000));
        // The network is too slow: the music stops to wait for it.
        p.apply(&Event::StatusChanged { status: PlaybackStatus::Buffering }, 10_000);
        assert!(p.is_loading(10_500));
        p.apply(&Event::StatusChanged { status: PlaybackStatus::Paused }, 11_000);
        assert!(!p.is_loading(12_000));
    }

    #[test]
    fn a_playlist_loads_from_the_click_on() {
        let mut p = PlayerState::default();
        // Its songs are read first: no event comes until then.
        p.optimistic(&play_playlist(), 1_000);
        assert!(!p.is_loading(1_100));
        assert!(p.is_loading(1_500));
        p.apply(&Event::StatusChanged { status: PlaybackStatus::Loading }, 2_000);
        assert!(p.is_loading(2_010), "one wait, not two");
        p.apply(&Event::StatusChanged { status: PlaybackStatus::Playing }, 3_000);
        assert!(!p.is_loading(4_000));
        // Volume, pause and the like don't load anything.
        for command in [Command::TogglePlay, Command::SetVolume { volume: 3 }, Command::ToggleShuffle] {
            p.optimistic(&command, 5_000);
            assert!(!p.is_loading(6_000), "{command:?}");
        }
    }

    #[test]
    fn loading_ends_when_nothing_comes() {
        let refused = || Event::Error { error: GengfiError::network("offline"), video_id: None };
        let mut p = PlayerState::default();
        p.optimistic(&play_playlist(), 1_000);
        p.apply(&refused(), 2_000);
        assert!(!p.is_loading(3_000), "the playlist can't be read");
        // The queue goes on with its next song after one that fails.
        p.apply(&Event::StatusChanged { status: PlaybackStatus::Loading }, 4_000);
        p.apply(&refused(), 5_000);
        assert!(p.is_loading(5_000));
        p.apply(&Event::StatusChanged { status: PlaybackStatus::Stopped }, 6_000);
        // The command never reached the service.
        p.optimistic(&play_playlist(), 7_000);
        p.not_answered();
        assert!(!p.is_loading(8_000));
        // An answer that never comes doesn't leave it loading for ever.
        p.optimistic(&play_playlist(), 10_000);
        assert!(p.is_loading(20_000));
        assert!(!p.is_loading(60_000));
    }

    #[test]
    fn a_song_that_does_not_play_is_named() {
        let mut p = PlayerState::default();
        p.apply(&Event::TrackChanged { item: Some(item("abc")), index: Some(0) }, 0);
        assert_eq!(p.problem(), None);
        let gone = GengfiError::not_found("This video is unavailable");
        p.apply(&Event::Error { error: gone.clone(), video_id: Some("abc".into()) }, 0);
        assert_eq!(p.problem().as_deref(), Some("“T” isn't available on YouTube."));
        assert_eq!(p.explain(&gone, Some(&"abc".into())), "“T” isn't available on YouTube.");
        assert_eq!(p.explain(&gone, Some(&"other".into())), "This song isn't available on YouTube.");
        // The snapshot after the failure only carries the text of the error.
        let snapshot = p.snapshot.clone();
        p.apply(&Event::Snapshot { snapshot: Box::new(snapshot) }, 0);
        assert_eq!(p.problem().as_deref(), Some("“T” isn't available on YouTube."));
        p.apply(&Event::TrackChanged { item: Some(item("next")), index: Some(1) }, 0);
        assert_eq!(p.problem(), None);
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
        p.optimistic(&Command::SetPlaybackSettings { settings: first }, 0);
        let mut second = p.snapshot.settings.clone();
        second.equalizer.bands_db[9] = -3.0;
        assert_eq!(second.equalizer.bands_db[0], 4.0, "the first edit is not lost");
        // "Use my equalizer in game" hides the notice at once.
        p.snapshot.eq_override = Some("competitive".into());
        p.optimistic(&Command::SetEqOverride { preset: None }, 0);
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

    fn playing(item: QueueItem, captured_at_ms: u64) -> Event {
        let duration_ms = item.track.duration_ms;
        let snapshot = PlayerSnapshot {
            status: PlaybackStatus::Playing,
            current: Some(item),
            duration_ms,
            captured_at_ms,
            ..Default::default()
        };
        Event::Snapshot { snapshot: Box::new(snapshot) }
    }

    fn other_item() -> QueueItem {
        QueueItem { id: 8, ..item("def") }
    }

    #[test]
    fn a_missed_track_change_is_caught_up() {
        let t0 = Instant::now();
        let mut p = PlayerState::default();
        p.apply(&playing(item("abc"), 0), 0);
        assert_eq!(p.resync_due(150_000, t0), None, "not stale while the track plays");
        // The `TrackChanged` of the next track never arrived: the displayed one
        // plays on past its end (200 s).
        let mark = p.resync_due(204_000, t0).expect("stale: ask the service");
        assert_eq!(p.resync_due(205_000, t0 + Duration::from_secs(1)), None, "asked recently");
        let Event::Snapshot { snapshot } = playing(other_item(), 203_900) else { unreachable!() };
        assert!(p.resync(*snapshot, mark));
        assert_eq!(p.current_video().map(VideoId::as_str), Some("def"));
        assert_eq!(p.position(205_000), 1_100);
        assert_eq!(p.resync_due(205_000, t0 + Duration::from_secs(10)), None, "in sync again");
        // Still stale after an answer (the service has not moved on either):
        // asked again, at a slow pace.
        p.apply(&Event::Position { position_ms: 199_000, duration_ms: None }, 300_000);
        assert!(p.resync_due(305_000, t0 + Duration::from_secs(10)).is_some());
        assert_eq!(p.resync_due(306_000, t0 + Duration::from_secs(12)), None);
    }

    #[test]
    fn a_snapshot_older_than_the_events_is_ignored() {
        let t0 = Instant::now();
        let mut p = PlayerState::default();
        p.apply(&playing(item("abc"), 0), 0);
        let mark = p.resync_due(204_000, t0).unwrap();
        // The change arrived while the snapshot was in flight: it may be newer.
        p.apply(&Event::TrackChanged { item: Some(other_item()), index: Some(1) }, 204_000);
        let Event::Snapshot { snapshot } = playing(item("abc"), 203_000) else { unreachable!() };
        assert!(!p.resync(*snapshot, mark));
        assert_eq!(p.current_video().map(VideoId::as_str), Some("def"));
    }

    #[test]
    fn dropped_events_are_caught_up() {
        let t0 = Instant::now();
        let mut p = PlayerState::default();
        p.apply(&playing(item("abc"), 0), 0);
        let dropped = p.dropped_events();
        assert_eq!(p.resync_due(1_000, t0), None);
        dropped.fetch_add(3, Ordering::Relaxed);
        let mark = p.resync_due(1_000, t0).expect("events lost: ask the service");
        // One more is lost while the snapshot is in flight: it may be newer.
        dropped.fetch_add(1, Ordering::Relaxed);
        let Event::Snapshot { snapshot } = playing(other_item(), 1_000) else { unreachable!() };
        assert!(!p.resync(*snapshot.clone(), mark));
        assert_eq!(p.current_video().map(VideoId::as_str), Some("abc"));
        let mark = p.resync_due(7_000, t0 + Duration::from_secs(6)).expect("asked again");
        assert!(p.resync(*snapshot, mark));
        assert_eq!(p.current_video().map(VideoId::as_str), Some("def"));
        assert_eq!(p.resync_due(8_000, t0 + Duration::from_secs(20)), None, "in sync again");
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
