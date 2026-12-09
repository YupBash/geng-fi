//! What a guest does to follow the host: the same song, at the same place,
//! playing or paused like the host.

use gengfi_model::{Command, PlaybackStatus, PlayerSnapshot, Track};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

/// Further apart than this, the guest seeks to the host's position.
pub const MAX_DRIFT_MS: u64 = 2_000;
/// After asking for a song, wait this long for it to load before asking again.
const LOAD_GRACE: Duration = Duration::from_secs(10);

/// The host's playback, as sent to guests.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RemoteState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<Track>,
    pub position_ms: u64,
    pub playing: bool,
}

impl RemoteState {
    pub fn of(s: &PlayerSnapshot) -> Self {
        Self {
            track: s.current.as_ref().map(|i| i.track.clone()),
            position_ms: s.position_ms,
            playing: matches!(s.status, PlaybackStatus::Playing | PlaybackStatus::Buffering | PlaybackStatus::Loading),
        }
    }

    /// A change worth telling guests at once (not just time passing).
    pub fn differs(&self, newer: &RemoteState) -> bool {
        let id = |s: &RemoteState| s.track.as_ref().map(|t| t.video_id.clone());
        if id(self) != id(newer) || self.playing != newer.playing {
            return true;
        }
        // A seek: the position moved by more than the time between checks.
        newer.position_ms.abs_diff(self.position_ms) > 3_000 + if self.playing { 1_000 } else { 0 }
    }
}

/// Keeps track of what a guest already asked for.
#[derive(Debug, Default)]
pub struct Follower {
    loading: Option<(String, Instant)>,
}

impl Follower {
    pub fn next(&mut self, local: &PlayerSnapshot, remote: &RemoteState, now: Instant) -> Vec<Command> {
        let loading =
            self.loading.as_ref().filter(|(_, at)| now.duration_since(*at) < LOAD_GRACE).map(|(id, _)| id.as_str());
        let out = plan(local, remote, loading);
        if let Some(Command::PlayTracks { tracks, .. }) = out.first() {
            self.loading = tracks.first().map(|t| (t.video_id.as_str().to_owned(), now));
        }
        out
    }
}

/// The commands that bring `local` to `remote`. `loading` is a song already
/// asked for and still loading.
pub fn plan(local: &PlayerSnapshot, remote: &RemoteState, loading: Option<&str>) -> Vec<Command> {
    let Some(track) = &remote.track else {
        return if local.status == PlaybackStatus::Playing { vec![Command::Pause] } else { Vec::new() };
    };
    let here = local.current.as_ref().map(|i| i.track.video_id.as_str());
    if here != Some(track.video_id.as_str()) {
        if loading == Some(track.video_id.as_str()) {
            return Vec::new();
        }
        let mut out = vec![
            Command::PlayTracks { tracks: vec![track.clone()], start_index: 0, origin_title: None },
            Command::Seek { position_ms: remote.position_ms },
        ];
        if !remote.playing {
            out.push(Command::Pause);
        }
        return out;
    }
    let mut out = Vec::new();
    match (remote.playing, local.status) {
        (true, PlaybackStatus::Paused | PlaybackStatus::Stopped) => out.push(Command::Play),
        (false, PlaybackStatus::Playing | PlaybackStatus::Buffering) => out.push(Command::Pause),
        _ => {}
    }
    // Only compare positions once the song actually plays here.
    if matches!(local.status, PlaybackStatus::Playing | PlaybackStatus::Paused)
        && local.position_ms.abs_diff(remote.position_ms) > MAX_DRIFT_MS
    {
        out.push(Command::Seek { position_ms: remote.position_ms });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_model::{VideoId, player::QueueItem};

    fn track(id: &str) -> Track {
        Track { video_id: VideoId::new(id), title: id.into(), ..Default::default() }
    }

    fn local(id: Option<&str>, status: PlaybackStatus, position_ms: u64) -> PlayerSnapshot {
        PlayerSnapshot {
            status,
            position_ms,
            current: id.map(|id| QueueItem { id: 1, track: track(id), origin: None }),
            ..Default::default()
        }
    }

    fn remote(id: &str, position_ms: u64, playing: bool) -> RemoteState {
        RemoteState { track: Some(track(id)), position_ms, playing }
    }

    #[test]
    fn a_new_song_is_loaded_at_the_hosts_position_once() {
        let cmds =
            plan(&local(Some("aaaaaaaaaaa"), PlaybackStatus::Playing, 0), &remote("bbbbbbbbbbb", 42_000, true), None);
        assert!(matches!(&cmds[0], Command::PlayTracks { tracks, .. } if tracks[0].video_id.as_str() == "bbbbbbbbbbb"));
        assert_eq!(cmds[1], Command::Seek { position_ms: 42_000 });
        assert_eq!(cmds.len(), 2);
        assert!(
            plan(&local(None, PlaybackStatus::Loading, 0), &remote("bbbbbbbbbbb", 43_000, true), Some("bbbbbbbbbbb"))
                .is_empty()
        );

        let mut f = Follower::default();
        let now = Instant::now();
        let r = remote("bbbbbbbbbbb", 1_000, true);
        assert_eq!(f.next(&local(None, PlaybackStatus::Stopped, 0), &r, now).len(), 2);
        assert!(f.next(&local(None, PlaybackStatus::Loading, 0), &r, now).is_empty(), "already asked");
        assert_eq!(f.next(&local(None, PlaybackStatus::Stopped, 0), &r, now + LOAD_GRACE).len(), 2, "asked again");
    }

    #[test]
    fn pause_play_and_drift_follow_the_host() {
        let id = "aaaaaaaaaaa";
        assert_eq!(
            plan(&local(Some(id), PlaybackStatus::Playing, 10_000), &remote(id, 10_500, false), None),
            [Command::Pause]
        );
        assert_eq!(
            plan(&local(Some(id), PlaybackStatus::Paused, 10_000), &remote(id, 10_000, true), None),
            [Command::Play]
        );
        assert!(plan(&local(Some(id), PlaybackStatus::Playing, 10_000), &remote(id, 11_900, true), None).is_empty());
        assert_eq!(
            plan(&local(Some(id), PlaybackStatus::Playing, 10_000), &remote(id, 30_000, true), None),
            [Command::Seek { position_ms: 30_000 }]
        );
        assert!(
            plan(&local(Some(id), PlaybackStatus::Loading, 0), &remote(id, 30_000, true), None).is_empty(),
            "wait for it to load"
        );
        let nothing = RemoteState::default();
        assert_eq!(plan(&local(Some(id), PlaybackStatus::Playing, 0), &nothing, None), [Command::Pause]);
    }

    #[test]
    fn only_real_changes_are_sent_at_once() {
        let a = remote("aaaaaaaaaaa", 10_000, true);
        assert!(!a.differs(&remote("aaaaaaaaaaa", 10_250, true)), "time passing");
        assert!(a.differs(&remote("aaaaaaaaaaa", 60_000, true)), "a seek");
        assert!(a.differs(&remote("aaaaaaaaaaa", 10_000, false)), "paused");
        assert!(a.differs(&remote("bbbbbbbbbbb", 0, true)), "another song");
    }
}
