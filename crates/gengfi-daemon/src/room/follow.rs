//! What a guest does to follow the host: the same song, at the same place,
//! playing or paused like the host.

use gengfi_model::api::{RoomStep, RoomSync};
use gengfi_model::listen::{clean_text, is_video_id};
use gengfi_model::{AlbumRef, ArtistRef, Command, PlaybackStatus, PlayerSnapshot, Thumbnail, Track, VideoId, time};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

/// A jump this far from where the song should be is a seek, told at once.
const SEEK_MS: u64 = 700;
/// How far apart guest and host may play before the guest seeks. Each seek is
/// heard, so every one in the same song needs a bigger reason than the last,
/// and after these it stops trying.
const DRIFTS_MS: [u64; 4] = [800, 1_200, 2_000, 4_000];
/// A song joined closer than this to its beginning is played from there.
const FROM_START_MS: u64 = 300;
/// This close to its end, a song is left to finish: the next one follows.
const ENDING_MS: u64 = 1_500;
/// The guest may reach the next song this much before the host does.
const AHEAD_MS: u64 = 5_000;
/// Times a song is asked for before it is said not to play here...
const TRIES: u32 = 3;
/// ...and how long until it is tried again after that.
const TRY_LATER: Duration = Duration::from_secs(30);
/// The corrections made in a song are forgotten after this long without one.
const FORGIVE: Duration = Duration::from_secs(120);
/// Guest and host this close are together.
const TOGETHER_MS: u64 = 1_500;
/// Time the player needs to show what it was told.
const REACTION: Duration = Duration::from_millis(600);
/// Time after a seek or a load before the result is looked at.
const SETTLE: Duration = Duration::from_millis(2_500);
/// Longest time a state is played on without news from the host.
const MAX_ELAPSED_MS: u64 = 60_000;
const MAX_MS: u64 = 86_400_000;
/// Image servers of YouTube, the only ones a host can send guests to.
const IMAGE_HOSTS: [&str; 3] = ["googleusercontent.com", "ggpht.com", "ytimg.com"];

fn normal_speed() -> u32 {
    1_000
}

/// The host's playback, as sent to guests. The fields after `playing` don't
/// exist in the first versions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RemoteState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<Track>,
    pub position_ms: u64,
    pub playing: bool,
    /// The host's clock when the song was at `position_ms`.
    #[serde(default)]
    pub at_ms: u64,
    /// Playing, but the sound isn't there yet (loading).
    #[serde(default)]
    pub waiting: bool,
    /// Playback speed in thousandths (nightcore, slowed).
    #[serde(default = "normal_speed")]
    pub speed: u32,
    /// The song after this one, for guests to load ahead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<Track>,
}

impl Default for RemoteState {
    fn default() -> Self {
        Self {
            track: None,
            position_ms: 0,
            playing: false,
            at_ms: 0,
            waiting: false,
            speed: normal_speed(),
            next: None,
        }
    }
}

impl RemoteState {
    /// The state of `s`: `unix_ms` is the time of this PC, `clock_ms` the
    /// room's clock at the same moment.
    pub fn of(s: &PlayerSnapshot, next: Option<&Track>, unix_ms: u64, clock_ms: u64) -> Self {
        Self {
            track: s.current.as_ref().and_then(|i| shared(&i.track)),
            position_ms: s.position_at(unix_ms),
            playing: matches!(s.status, PlaybackStatus::Playing | PlaybackStatus::Buffering | PlaybackStatus::Loading),
            at_ms: clock_ms,
            waiting: matches!(s.status, PlaybackStatus::Buffering | PlaybackStatus::Loading),
            speed: s.settings.sound.speed_permille(),
            next: next.and_then(shared),
        }
    }

    /// The same, with nothing in it a guest shouldn't believe.
    pub fn checked(self) -> Self {
        Self {
            track: self.track.as_ref().and_then(shared),
            next: self.next.as_ref().and_then(shared),
            position_ms: self.position_ms.min(MAX_MS),
            speed: if matches!(self.speed, 850 | 1_250) { self.speed } else { normal_speed() },
            ..self
        }
    }

    /// Where the host is `elapsed_ms` later.
    pub fn position_after(&self, elapsed_ms: u64) -> u64 {
        let position = if self.playing && !self.waiting {
            self.position_ms + elapsed_ms.min(MAX_ELAPSED_MS) * u64::from(self.speed) / 1_000
        } else {
            self.position_ms
        };
        self.track.as_ref().and_then(|t| t.duration_ms).map_or(position, |d| position.min(d))
    }

    /// A change worth telling guests at once (not just time passing).
    pub fn differs(&self, newer: &RemoteState) -> bool {
        id(&self.track) != id(&newer.track)
            || id(&self.next) != id(&newer.next)
            || (self.playing, self.waiting, self.speed) != (newer.playing, newer.waiting, newer.speed)
            || self.jumped(newer)
    }

    /// The position isn't where time alone would have brought it.
    fn jumped(&self, newer: &RemoteState) -> bool {
        self.position_after(newer.at_ms.saturating_sub(self.at_ms)).abs_diff(newer.position_ms) > SEEK_MS
    }
}

fn id(track: &Option<Track>) -> Option<&str> {
    track.as_ref().map(|t| t.video_id.as_str())
}

/// What is said of a song in a room, whichever side says it: nothing personal
/// (likes, playlist ids), nothing that isn't on YouTube (a file of the host's),
/// no text without an end, no picture from an unknown server.
pub fn shared(track: &Track) -> Option<Track> {
    if !is_video_id(track.video_id.as_str()) {
        return None;
    }
    let plain =
        |id: &str| (2..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b));
    let mut thumbnails: Vec<Thumbnail> =
        track.thumbnails.iter().filter(|t| from_youtube(&t.url)).take(6).cloned().collect();
    if thumbnails.is_empty() {
        let url = format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", track.video_id);
        thumbnails.push(Thumbnail { url, width: 480, height: 360 });
    }
    Some(Track {
        video_id: VideoId::new(track.video_id.as_str()),
        title: clean_text(&track.title, 200),
        artists: track
            .artists
            .iter()
            .take(8)
            .map(|a| ArtistRef { name: clean_text(&a.name, 100), id: a.id.clone().filter(|i| plain(i.as_str())) })
            .collect(),
        album: track
            .album
            .as_ref()
            .map(|a| AlbumRef { name: clean_text(&a.name, 200), id: a.id.clone().filter(|i| plain(i.as_str())) }),
        duration_ms: track.duration_ms.filter(|d| (1..=MAX_MS).contains(d)),
        thumbnails,
        explicit: track.explicit,
        kind: track.kind,
        available: true,
        ..Default::default()
    })
}

/// The same for a line of the queue: there may be many, so only what shows.
pub fn listed(track: &Track) -> Option<Track> {
    let mut track = shared(track)?;
    // The smallest cover that is sharp at this size.
    let best = track.thumbnails.iter().filter(|t| t.width >= 80).min_by_key(|t| t.width);
    track.thumbnails = best.or(track.thumbnails.first()).cloned().into_iter().collect();
    track.album = None;
    track.artists.truncate(3);
    Some(track)
}

pub fn from_youtube(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://").filter(|_| url.len() <= 1_000) else { return false };
    let host = rest.split('/').next().unwrap_or_default();
    // Letters, digits, dots: no user name nor port to hide another host behind.
    host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        && IMAGE_HOSTS.iter().any(|h| host.strip_suffix(h).is_some_and(|sub| sub.is_empty() || sub.ends_with('.')))
}

/// What was last corrected, to learn from the result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Measured {
    Load,
    Seek,
}

/// Keeps track of what a guest already asked for.
#[derive(Debug, Default)]
pub struct Follower {
    /// The state followed, to notice the host's seeks.
    remote: Option<RemoteState>,
    /// A song asked for and still loading.
    loading: Option<(String, Instant)>,
    /// Times the host's song was asked for without playing here.
    tries: u32,
    tried_at: Option<Instant>,
    /// The song after this one in our queue.
    queued: Option<String>,
    /// Seeks made in this song since the host's last one.
    seeks: usize,
    seek_at: Option<Instant>,
    /// Nothing is asked before this moment.
    quiet_until: Option<Instant>,
    /// The next comparison tells how long a load or a seek takes here: the
    /// time to add to the next ones.
    measure: Option<Measured>,
    load_ms: u64,
    seek_ms: u64,
    /// The guest was playing along at the last look.
    in_step: bool,
    /// The user paused here: stay so until they press play.
    held: bool,
    /// The pause was just asked for: the player may still say it plays.
    holding: Option<Instant>,
}

impl Follower {
    /// What plays here is the host's music.
    pub fn following(&self) -> bool {
        self.in_step || self.loading.is_some() || self.quiet_until.is_some()
    }

    /// Paused here while the host plays.
    pub fn held(&self) -> bool {
        self.held
    }

    /// The user pauses here, wherever the player is (a call comes in while a
    /// song loads): not taken for a song to start again.
    pub fn hold(&mut self, now: Instant) {
        (self.held, self.in_step, self.holding) = (true, false, Some(now + REACTION));
    }

    /// Still paused here, `status` being what the player says.
    fn stays_held(&mut self, status: PlaybackStatus, now: Instant) -> bool {
        let asked = self.holding.is_some_and(|until| now < until);
        self.held = self.held && (asked || status != PlaybackStatus::Playing);
        self.held
    }

    fn may_try_again(&self, now: Instant) -> bool {
        self.tried_at.is_none_or(|t| now.duration_since(t) >= TRY_LATER)
    }

    /// How well `local` follows `remote`, `elapsed_ms` old.
    pub fn sync(&self, local: &PlayerSnapshot, remote: &RemoteState, elapsed_ms: u64) -> RoomSync {
        let alone = |step| RoomSync { step, offset_ms: 0 };
        let Some(track) = &remote.track else { return alone(RoomStep::Unknown) };
        let host_at = remote.position_after(elapsed_ms);
        let here = local.current.as_ref().map(|i| i.track.video_id.as_str());
        if self.held {
            return alone(RoomStep::Paused);
        }
        if here != Some(track.video_id.as_str()) {
            // One of the two is already in the next song.
            let changing = self.in_step
                && track.duration_ms.is_some_and(|d| host_at + AHEAD_MS >= d)
                && here.is_some()
                && here == id(&remote.next);
            return alone(match () {
                () if changing => RoomStep::InStep,
                () if self.tries >= TRIES => RoomStep::Unplayable,
                () => RoomStep::CatchingUp,
            });
        }
        if self.tries >= TRIES && local.status != PlaybackStatus::Playing {
            return alone(RoomStep::Unplayable);
        }
        let start = remote.playing && !remote.waiting;
        let offset = local.position_at(time::now_ms()) as i64 - host_at as i64;
        let same = match local.status {
            PlaybackStatus::Playing => start,
            PlaybackStatus::Paused => !start,
            _ => false,
        };
        let step = if same && offset.unsigned_abs() <= TOGETHER_MS { RoomStep::InStep } else { RoomStep::CatchingUp };
        RoomSync { step, offset_ms: offset.clamp(-(MAX_MS as i64), MAX_MS as i64) as i32 }
    }

    /// The commands that bring `local` to `remote`, `elapsed_ms` old.
    pub fn next(
        &mut self,
        local: &PlayerSnapshot,
        remote: &RemoteState,
        elapsed_ms: u64,
        now: Instant,
    ) -> Vec<Command> {
        if let Some(last) = &self.remote
            && last != remote
            && (id(&last.track) != id(&remote.track) || last.jumped(remote))
        {
            self.seeks = 0;
            if id(&last.track) != id(&remote.track) {
                self.tries = 0;
            }
        }
        if self.seek_at.is_some_and(|t| now.duration_since(t) >= FORGIVE) {
            self.seeks = 0;
        }
        if self.remote.as_ref() != Some(remote) {
            self.remote = Some(remote.clone());
        }
        let Some(track) = &remote.track else {
            // Nothing to follow (stopped, or a file of the host's own).
            let playing = self.following() && local.status == PlaybackStatus::Playing;
            (self.in_step, self.loading, self.quiet_until) = (false, None, None);
            return if playing { vec![Command::Pause] } else { Vec::new() };
        };
        let host_at = remote.position_after(elapsed_ms);
        let here = local.current.as_ref().map(|i| i.track.video_id.as_str());
        if here != Some(track.video_id.as_str()) {
            return self.change_song(local, remote, track, host_at, now);
        }
        self.stay_along(local, remote, host_at, now)
    }

    fn change_song(
        &mut self,
        local: &PlayerSnapshot,
        remote: &RemoteState,
        track: &Track,
        host_at: u64,
        now: Instant,
    ) -> Vec<Command> {
        let wanted = track.video_id.as_str();
        // Paused here: the host's new song waits for the play button too.
        if self.stays_held(local.status, now) {
            return Vec::new();
        }
        let here = local.current.as_ref().map(|i| i.track.video_id.as_str());
        if let Some((_, at)) = self.loading.as_ref().filter(|(id, _)| id == wanted) {
            // The player shows a song as soon as it is asked for. Another one
            // later: this one failed, and the player went on by itself.
            let waited = now.duration_since(*at);
            if waited < SETTLE {
                return Vec::new();
            }
            if self.tries >= TRIES && waited < TRY_LATER {
                // Rather silence than another song.
                let astray = local.status == PlaybackStatus::Playing;
                return if astray { vec![Command::Pause] } else { Vec::new() };
            }
        }
        // Already in the next song: the host is about to be there too.
        if here.is_some()
            && here == id(&remote.next)
            && remote.playing
            && track.duration_ms.is_some_and(|d| host_at + AHEAD_MS >= d)
        {
            return Vec::new();
        }
        let queued = self.queued.as_deref() == Some(wanted) && self.tries == 0;
        if queued
            && local.status == PlaybackStatus::Playing
            && local.duration_ms.is_some_and(|d| local.position_at(time::now_ms()) + ENDING_MS >= d)
        {
            return Vec::new(); // about to get there without a cut
        }
        self.loading = Some((wanted.to_owned(), now));
        self.tries += 1;
        self.quiet_until = Some(now + SETTLE);
        self.in_step = false;
        self.seeks = 0;
        self.measure = None;
        let mut out = Vec::new();
        if queued && here.is_some() {
            out.push(Command::Next); // loaded ahead
            // Only once: the song after it isn't this one.
            self.queued = None;
        } else {
            let mut tracks = vec![track.clone()];
            tracks.extend(remote.next.clone());
            out.push(Command::PlayTracks { tracks, start_index: 0, origin_title: None });
            self.queued = id(&remote.next).map(str::to_owned);
        }
        if host_at > FROM_START_MS {
            // By the time it plays here, the host will be further.
            let lead = if remote.playing && !remote.waiting { self.load_ms } else { 0 };
            out.push(Command::Seek { position_ms: host_at + lead });
            self.measure = Some(Measured::Load);
        }
        if !remote.playing || remote.waiting {
            out.push(Command::Pause); // ready to go with the host
        }
        out
    }

    /// The right song is here: the right place, playing or paused.
    fn stay_along(&mut self, local: &PlayerSnapshot, remote: &RemoteState, host_at: u64, now: Instant) -> Vec<Command> {
        let ready = matches!(local.status, PlaybackStatus::Playing | PlaybackStatus::Paused);
        if ready {
            self.loading = None;
        }
        let mut out = Vec::new();
        let next = id(&remote.next);
        if ready && self.queued.as_deref() != next {
            self.queued = next.map(str::to_owned);
            out.push(Command::SetUpNext { tracks: remote.next.iter().cloned().collect(), added: 0 });
        }
        if self.held {
            if remote.playing && self.stays_held(local.status, now) {
                return out;
            }
            self.held = false;
        }
        // Ready to go: the host's sound is there.
        let start = remote.playing && !remote.waiting;
        if start && local.status == PlaybackStatus::Paused && self.in_step {
            self.held = true;
            self.in_step = false;
            return out;
        }
        if self.quiet_until.is_some_and(|t| now < t) {
            // What the host just did still goes through.
            match local.status {
                PlaybackStatus::Paused if start => {}
                PlaybackStatus::Playing | PlaybackStatus::Buffering if !remote.playing => {}
                _ => return out,
            }
        }
        self.quiet_until = None;
        let here_at = local.position_at(time::now_ms());
        let ending = local.duration_ms.is_some_and(|d| host_at + ENDING_MS >= d);
        match local.status {
            // It fails each time: not asked for without end.
            PlaybackStatus::Stopped if start && self.tries >= TRIES && !self.may_try_again(now) => {}
            PlaybackStatus::Paused | PlaybackStatus::Stopped if start && !ending => {
                if local.status == PlaybackStatus::Stopped {
                    self.tries += 1;
                    self.tried_at = Some(now);
                }
                out.push(Command::Play);
                if here_at.abs_diff(host_at) > DRIFTS_MS[0] {
                    out.push(Command::Seek { position_ms: host_at + self.seek_ms });
                    self.measure = Some(Measured::Seek);
                }
                self.quiet_until = Some(now + if self.measure.is_some() { SETTLE } else { REACTION });
            }
            PlaybackStatus::Playing | PlaybackStatus::Buffering if !remote.playing => {
                out.push(Command::Pause);
                if here_at.abs_diff(host_at) > FROM_START_MS {
                    out.push(Command::Seek { position_ms: host_at });
                }
                self.in_step = false;
                self.measure = None;
                self.quiet_until = Some(now + REACTION);
            }
            PlaybackStatus::Paused if !remote.playing => {
                if here_at.abs_diff(host_at) > DRIFTS_MS[0] {
                    out.push(Command::Seek { position_ms: host_at });
                    self.quiet_until = Some(now + REACTION);
                }
            }
            PlaybackStatus::Playing if start => {
                self.in_step = true;
                self.tries = 0;
                let late = host_at as i64 - here_at as i64;
                if let Some(what) = self.measure.take() {
                    let learned = if what == Measured::Load { &mut self.load_ms } else { &mut self.seek_ms };
                    *learned = (*learned as i64 + late).clamp(0, 3_000) as u64;
                }
                if !ending
                    && let Some(most) = DRIFTS_MS.get(self.seeks)
                    && late.unsigned_abs() > *most
                {
                    self.seeks += 1;
                    self.seek_at = Some(now);
                    self.measure = Some(Measured::Seek);
                    self.quiet_until = Some(now + SETTLE);
                    out.push(Command::Seek { position_ms: host_at + self.seek_ms });
                }
            }
            _ => {}
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_model::player::QueueItem;

    const A: &str = "aaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbb";
    const C: &str = "ccccccccccc";

    fn track(id: &str) -> Track {
        Track { video_id: VideoId::new(id), title: id.into(), duration_ms: Some(200_000), ..Default::default() }
    }

    fn local(id: Option<&str>, status: PlaybackStatus, position_ms: u64) -> PlayerSnapshot {
        PlayerSnapshot {
            status,
            position_ms,
            duration_ms: Some(200_000),
            current: id.map(|id| QueueItem { id: 1, track: track(id), origin: None }),
            captured_at_ms: time::now_ms(),
            ..Default::default()
        }
    }

    fn remote(id: &str, position_ms: u64, playing: bool) -> RemoteState {
        RemoteState { track: Some(track(id)), position_ms, playing, ..Default::default() }
    }

    fn seek_of(commands: &[Command]) -> Option<u64> {
        commands.iter().find_map(|c| if let Command::Seek { position_ms } = c { Some(*position_ms) } else { None })
    }

    #[test]
    fn a_pause_asked_for_here_holds_even_while_a_song_loads() {
        let mut f = Follower::default();
        let now = Instant::now();
        let r = remote(A, 42_000, true);
        assert!(!f.next(&local(None, PlaybackStatus::Stopped, 0), &r, 0, now).is_empty(), "loading");
        f.hold(now);
        // The player hasn't heard of it yet, then has.
        assert!(!f.next(&local(Some(A), PlaybackStatus::Playing, 42_000), &r, 0, now).contains(&Command::Play));
        let later = now + SETTLE * 2;
        assert!(!f.next(&local(Some(A), PlaybackStatus::Paused, 42_000), &r, 0, later).contains(&Command::Play));
        assert!(f.held());
        assert!(f.next(&local(Some(A), PlaybackStatus::Paused, 42_000), &remote(B, 0, true), 0, later).is_empty());
        f.next(&local(Some(A), PlaybackStatus::Playing, 42_000), &r, 0, later);
        assert!(!f.held(), "play was pressed");
    }

    #[test]
    fn a_new_song_is_loaded_at_the_hosts_position_once() {
        let mut f = Follower::default();
        let now = Instant::now();
        let r = RemoteState { next: Some(track(C)), ..remote(B, 42_000, true) };
        let cmds = f.next(&local(Some(A), PlaybackStatus::Playing, 0), &r, 1_000, now);
        let Command::PlayTracks { tracks, .. } = &cmds[0] else { panic!("{cmds:?}") };
        assert_eq!(tracks.iter().map(|t| t.video_id.as_str()).collect::<Vec<_>>(), [B, C], "and the one after");
        assert_eq!(cmds[1..], [Command::Seek { position_ms: 43_000 }], "one second passed");
        assert!(f.next(&local(Some(A), PlaybackStatus::Loading, 0), &r, 1_000, now).is_empty(), "already asked");
        assert!(!f.next(&local(None, PlaybackStatus::Stopped, 0), &r, 1_000, now + SETTLE).is_empty(), "again");
    }

    #[test]
    fn a_song_the_host_still_loads_is_kept_ready() {
        let mut f = Follower::default();
        let now = Instant::now();
        let loading = RemoteState { waiting: true, ..remote(B, 0, true) };
        let cmds = f.next(&local(Some(A), PlaybackStatus::Playing, 9_000), &loading, 0, now);
        assert_eq!(cmds.last(), Some(&Command::Pause));
        assert_eq!(seek_of(&cmds), None, "from its beginning");
        let ready = local(Some(B), PlaybackStatus::Paused, 0);
        assert!(f.next(&ready, &loading, 0, now + REACTION).is_empty(), "not before the host");
        assert_eq!(f.next(&ready, &remote(B, 100, true), 0, now + REACTION), [Command::Play]);
    }

    #[test]
    fn the_next_song_comes_without_a_cut() {
        let mut f = Follower::default();
        let mut now = Instant::now();
        let r = RemoteState { next: Some(track(B)), ..remote(A, 10_000, true) };
        let cmds = f.next(&local(Some(A), PlaybackStatus::Playing, 10_000), &r, 0, now);
        assert!(
            matches!(&cmds[..], [Command::SetUpNext { tracks, .. }] if tracks[0].video_id.as_str() == B),
            "{cmds:?}"
        );
        now += SETTLE * 2;
        // The guest gets to the next song first, then the host does: nothing to do.
        let r = RemoteState { next: Some(track(B)), ..remote(A, 198_000, true) };
        assert!(f.next(&local(Some(B), PlaybackStatus::Playing, 100), &r, 0, now).is_empty());
        assert!(f.next(&local(Some(B), PlaybackStatus::Playing, 900), &remote(B, 500, true), 0, now)[1..].is_empty());
        // The host first: the guest finishes its last second.
        f.queued = Some(C.into());
        assert!(f.next(&local(Some(B), PlaybackStatus::Playing, 199_200), &remote(C, 0, true), 0, now).is_empty());
        // The host skipped to it: loaded already here.
        assert_eq!(
            f.next(&local(Some(B), PlaybackStatus::Playing, 50_000), &remote(C, 0, true), 0, now),
            [Command::Next]
        );
    }

    #[test]
    fn pause_play_and_seeks_follow_the_host() {
        let mut f = Follower::default();
        let mut now = Instant::now();
        let along = |f: &mut Follower, now| {
            f.next(&local(Some(A), PlaybackStatus::Playing, 10_000), &remote(A, 10_200, true), 0, now)
        };
        assert!(along(&mut f, now).is_empty());
        let cmds = f.next(&local(Some(A), PlaybackStatus::Playing, 10_000), &remote(A, 10_500, false), 0, now);
        assert_eq!(cmds, [Command::Pause, Command::Seek { position_ms: 10_500 }]);
        now += REACTION;
        let paused = local(Some(A), PlaybackStatus::Paused, 10_500);
        assert!(f.next(&paused, &remote(A, 10_500, false), 0, now).is_empty());
        assert_eq!(f.next(&paused, &remote(A, 10_500, true), 100, now), [Command::Play]);
        now += SETTLE;
        assert!(along(&mut f, now).is_empty());
        let cmds = f.next(&local(Some(A), PlaybackStatus::Playing, 10_000), &remote(A, 90_000, true), 500, now);
        assert_eq!(cmds, [Command::Seek { position_ms: 90_500 }]);
        let none = RemoteState::default();
        assert_eq!(f.next(&local(Some(A), PlaybackStatus::Playing, 0), &none, 0, now), [Command::Pause]);
        assert!(f.next(&local(Some(A), PlaybackStatus::Paused, 0), &none, 0, now).is_empty());
    }

    #[test]
    fn a_seek_takes_time_and_the_next_one_counts_with_it() {
        let mut f = Follower::default();
        let mut now = Instant::now();
        let play = |at| local(Some(A), PlaybackStatus::Playing, at);
        assert_eq!(seek_of(&f.next(&play(0), &remote(A, 50_000, true), 0, now)), Some(50_000));
        assert!(f.next(&play(0), &remote(A, 50_000, true), 100, now).is_empty(), "not twice");
        now += SETTLE;
        // Half a second late: fine as it is, but remembered.
        assert!(f.next(&play(52_000), &remote(A, 50_000, true), 2_500, now).is_empty());
        now += SETTLE;
        let lead = seek_of(&f.next(&play(52_000), &remote(A, 100_000, true), 0, now)).unwrap() - 100_000;
        assert!((400..=600).contains(&lead), "{lead}");
        // A player that never gets there isn't sent back and forth for ever.
        let mut seeks = 0;
        for i in 0..40u32 {
            seeks += f.next(&play(0), &remote(A, 100_000, true), 0, now + SETTLE * (i + 1)).len();
        }
        assert!(seeks <= DRIFTS_MS.len(), "{seeks}");
    }

    #[test]
    fn the_guest_may_pause_for_itself() {
        let mut f = Follower::default();
        let now = Instant::now();
        assert!(f.next(&local(Some(A), PlaybackStatus::Playing, 10_000), &remote(A, 10_000, true), 0, now).is_empty());
        let paused = local(Some(A), PlaybackStatus::Paused, 10_100);
        for (i, song) in [A, A, B].into_iter().enumerate() {
            let later = now + SETTLE * (i as u32 + 1);
            assert!(f.next(&paused, &remote(song, 15_000, true), 0, later).is_empty(), "the phone rang");
        }
        assert!(!f.following(), "and it is not paused again when the host leaves");
        // Play again: back with the host.
        let cmds =
            f.next(&local(Some(A), PlaybackStatus::Playing, 10_100), &remote(A, 80_000, true), 0, now + SETTLE * 9);
        assert_eq!(seek_of(&cmds), Some(80_000));
    }

    #[test]
    fn a_song_that_fails_here_never_sends_the_guest_elsewhere() {
        let mut f = Follower::default();
        let mut now = Instant::now();
        let r = RemoteState { next: Some(track(B)), ..remote(A, 10_000, true) };
        f.next(&local(Some(A), PlaybackStatus::Playing, 10_000), &r, 0, now);
        now += SETTLE;
        // The host skips to the song loaded ahead, which fails here: the player
        // goes on to another one by itself.
        let r = remote(B, 0, true);
        assert_eq!(f.next(&local(Some(A), PlaybackStatus::Playing, 50_000), &r, 0, now), [Command::Next]);
        now += Duration::from_secs(4);
        let wrong = local(Some(C), PlaybackStatus::Playing, 1_000);
        let cmds = f.next(&wrong, &r, 4_000, now);
        assert!(
            matches!(cmds.first(), Some(Command::PlayTracks { tracks, .. }) if tracks[0].video_id.as_str() == B),
            "{cmds:?}"
        );
        // It can't be played here at all: silence, not another song.
        let mut last = Vec::new();
        for _ in 0..5 {
            now += Duration::from_secs(4);
            let cmds = f.next(&wrong, &r, 4_000, now);
            assert!(!cmds.contains(&Command::Next), "{cmds:?}");
            last = cmds;
        }
        assert_eq!(last, [Command::Pause]);
        // The host's next song is followed as usual.
        let cmds = f.next(&local(Some(C), PlaybackStatus::Paused, 1_000), &remote(A, 0, true), 0, now);
        assert!(matches!(cmds.first(), Some(Command::PlayTracks { .. })), "{cmds:?}");
    }

    #[test]
    fn nothing_goes_on_when_the_host_plays_a_file_of_its_own() {
        let mut f = Follower::default();
        let now = Instant::now();
        // Still settling on the song when the host leaves it.
        f.next(&local(Some(A), PlaybackStatus::Playing, 0), &remote(B, 0, true), 0, now);
        let cmds = f.next(&local(Some(B), PlaybackStatus::Playing, 0), &RemoteState::default(), 0, now);
        assert_eq!(cmds, [Command::Pause]);
    }

    #[test]
    fn only_real_changes_are_sent_at_once() {
        let at = |at_ms, r: RemoteState| RemoteState { at_ms, ..r };
        let a = remote(A, 10_000, true);
        assert!(!a.differs(&at(250, remote(A, 10_250, true))), "time passing");
        assert!(a.differs(&at(250, remote(A, 12_000, true))), "a seek");
        assert!(a.differs(&at(3_000, remote(A, 10_000, true))), "stuck");
        assert!(a.differs(&remote(A, 10_000, false)), "paused");
        assert!(a.differs(&remote(B, 0, true)), "another song");
        assert!(a.differs(&RemoteState { next: Some(track(B)), ..a.clone() }), "another next song");
        let fast = RemoteState { speed: 1_250, ..a };
        assert!(!fast.differs(&at(4_000, RemoteState { speed: 1_250, ..remote(A, 15_000, true) })), "nightcore");
    }

    #[test]
    fn a_hostile_host_gets_nothing_through() {
        let evil = Track {
            video_id: VideoId::new(A),
            title: format!("{}\u{202E}\n", "x".repeat(5_000)),
            artists: vec![ArtistRef { name: "n".repeat(999), id: Some("../../x".into()) }; 50],
            thumbnails: [
                "http://192.168.1.1/reboot",
                "https://evil.example/i.ytimg.com",
                "https://i.ytimg.com@evil.example/x",
                "https://i.ytimg.com:8443/x",
                "https://evilytimg.com/x",
            ]
            .map(|u| Thumbnail { url: u.into(), width: 1, height: 1 })
            .to_vec(),
            duration_ms: Some(u64::MAX),
            set_video_id: Some("x".into()),
            ..Default::default()
        };
        let state = RemoteState { position_ms: u64::MAX, speed: 7, at_ms: u64::MAX, ..remote(A, 0, true) };
        let r = RemoteState { track: Some(evil), ..state }.checked();
        let t = r.track.clone().unwrap();
        assert_eq!(t.title, "x".repeat(200));
        assert_eq!((t.artists.len(), t.artists[0].name.len(), t.artists[0].id.clone()), (8, 100, None));
        assert_eq!(t.thumbnails.len(), 1);
        assert_eq!(t.thumbnails[0].url, format!("https://i.ytimg.com/vi/{A}/hqdefault.jpg"));
        assert_eq!((t.duration_ms, t.set_video_id, r.speed), (None, None, 1_000));
        let _ = r.position_after(u64::MAX); // no overflow
        // A file: neither sent nor accepted.
        assert_eq!(shared(&track("local:12345")), None);
        assert!(from_youtube("https://lh3.googleusercontent.com/a=w60"));
    }

    #[test]
    fn states_of_older_versions_are_read() {
        let old: RemoteState = serde_json::from_str(r#"{"position_ms":5,"playing":true}"#).unwrap();
        assert_eq!(old, RemoteState { position_ms: 5, playing: true, ..Default::default() });
    }
}
