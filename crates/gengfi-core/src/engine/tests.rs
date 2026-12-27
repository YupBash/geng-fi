use super::*;
use crate::testing::{AudioCall, MockAudio, MockAudioControl, MockResolver, load_video_id};
use gengfi_model::service::{AudioEvent, AudioState};
use gengfi_model::{BlockTarget, ErrorKind, Event, LikeStatus, OriginKind, PlaybackStatus, RepeatMode, Track, VideoId};
use gengfi_plugin::testing::{MockCatalog, sample_track};
use std::path::PathBuf;
use std::time::Instant;

struct Rig {
    engine: EngineHandle,
    audio: MockAudioControl,
    resolver: Arc<MockResolver>,
    catalog: Arc<MockCatalog>,
    root: PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.engine.shutdown();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn temp_root(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("gengfi-engine-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    root
}

fn test_config() -> EngineConfig {
    EngineConfig { restore_session: false, autoplay: false, ..Default::default() }
}

fn rig_with(name: &str, config: EngineConfig, root: Option<PathBuf>) -> Rig {
    let root = root.unwrap_or_else(|| temp_root(name));
    let (audio, control) = MockAudio::new(true);
    let resolver = MockResolver::new();
    let catalog = Arc::new(MockCatalog::default());
    let engine =
        Engine::spawn(config, catalog.clone(), resolver.clone(), Box::new(audio), AppPaths::portable(root.clone()));
    Rig { engine, audio: control, resolver, catalog, root }
}

fn rig(name: &str) -> Rig {
    rig_with(name, test_config(), None)
}

fn tracks(ids: &[&str]) -> Vec<Track> {
    ids.iter().map(|id| sample_track(id, &format!("Title {id}"), "Artist")).collect()
}

fn wait_for(what: &str, mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if cond() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for: {what}");
}

fn wait_loads(r: &Rig, n: usize) -> Vec<LoadRequest> {
    wait_for(&format!("{n} loads"), || r.audio.loads().len() >= n);
    r.audio.loads()
}

fn vid(req: &LoadRequest) -> String {
    load_video_id(req).map(|v| v.0.clone()).unwrap_or_default()
}

fn wait_status(r: &Rig, status: PlaybackStatus) {
    wait_for(&format!("status {status:?}"), || r.engine.snapshot().status == status);
}

use gengfi_model::LoadRequest;

#[test]
fn play_tracks_loads_resolved_stream() {
    let r = rig("play");
    let events = r.engine.subscribe();
    assert!(matches!(events.recv_timeout(Duration::from_secs(1)), Ok(Event::Snapshot { .. })));
    r.engine
        .dispatch(Command::PlayTracks {
            tracks: tracks(&["v1", "v2", "v3"]),
            start_index: 1,
            origin_title: Some("Mix".into()),
        })
        .unwrap();
    let loads = wait_loads(&r, 1);
    assert_eq!(vid(&loads[0]), "v2");
    assert!(loads[0].autoplay);
    assert_eq!(loads[0].start_ms, 0);
    assert_eq!(loads[0].gain_db, -3.0, "attenuate by the reported loudness");
    wait_status(&r, PlaybackStatus::Playing);
    let snap = r.engine.snapshot();
    assert_eq!(snap.index, Some(1));
    assert_eq!(snap.queue_len, 3);
    let stream = snap.stream.expect("stream summary");
    assert_eq!(stream.resolver, "mock");
    assert_eq!(stream.bitrate, Some(128_000));
    let q = r.engine.queue();
    assert_eq!(q.items[0].origin.as_ref().and_then(|o| o.title.as_deref()), Some("Mix"));
    // Precise events were published.
    let mut names = Vec::new();
    while let Ok(ev) = events.recv_timeout(Duration::from_millis(200)) {
        names.push(ev.name());
    }
    for expected in ["queue_changed", "track_changed", "status_changed", "stream_resolved"] {
        assert!(names.contains(&expected), "missing {expected} in {names:?}");
    }
}

#[test]
fn dispatch_validates_synchronously() {
    let r = rig("validate");
    let err =
        r.engine.dispatch(Command::PlayTracks { tracks: Vec::new(), start_index: 0, origin_title: None }).unwrap_err();
    assert_eq!(err.kind, ErrorKind::InvalidInput);
    let err = r
        .engine
        .dispatch(Command::PlayTracks { tracks: tracks(&["a"]), start_index: 3, origin_title: None })
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::InvalidInput);
    assert_eq!(r.engine.dispatch(Command::RemoveFromQueue { item_id: 42 }).unwrap_err().kind, ErrorKind::NotFound);
    assert_eq!(r.engine.dispatch(Command::ToggleLikeCurrent).unwrap_err().kind, ErrorKind::InvalidInput);
    assert!(r.engine.dispatch(Command::Overlay(gengfi_model::OverlayAction::Toggle)).is_ok());
    assert!(r.engine.dispatch(Command::ShowWindow).is_ok());
    assert!(r.engine.dispatch(Command::Shutdown).is_ok());
    assert!(r.engine.is_stopped());
    assert!(r.engine.dispatch(Command::Play).is_err());
}

#[test]
fn end_of_track_advances_and_stops_at_end() {
    let r = rig("eot");
    r.engine
        .dispatch(Command::PlayTracks { tracks: tracks(&["v1", "v2"]), start_index: 0, origin_title: None })
        .unwrap();
    let first = wait_loads(&r, 1).remove(0);
    r.audio.send(AudioEvent::EndOfTrack { key: first.key });
    let loads = wait_loads(&r, 2);
    assert_eq!(vid(&loads[1]), "v2");
    // A stale event for the old key is ignored.
    r.audio.send(AudioEvent::EndOfTrack { key: first.key });
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(r.audio.loads().len(), 2);
    r.audio.send(AudioEvent::EndOfTrack { key: loads[1].key });
    wait_status(&r, PlaybackStatus::Stopped);
    assert_eq!(r.engine.snapshot().index, Some(1), "current kept at the end");
}

#[test]
fn repeat_one_and_all() {
    let r = rig("repeat");
    r.engine.dispatch(Command::SetRepeat { mode: RepeatMode::One }).unwrap();
    r.engine
        .dispatch(Command::PlayTracks { tracks: tracks(&["v1", "v2"]), start_index: 0, origin_title: None })
        .unwrap();
    let l = wait_loads(&r, 1);
    r.audio.send(AudioEvent::EndOfTrack { key: l[0].key });
    let l = wait_loads(&r, 2);
    assert_eq!(vid(&l[1]), "v1", "repeat one replays");
    assert_eq!(r.resolver.calls_for("v1"), 1, "stream URL served from the cache");
    // Manual next still moves with repeat one.
    r.engine.dispatch(Command::Next).unwrap();
    let l = wait_loads(&r, 3);
    assert_eq!(vid(&l[2]), "v2");
    r.engine.dispatch(Command::SetRepeat { mode: RepeatMode::All }).unwrap();
    r.audio.send(AudioEvent::EndOfTrack { key: l[2].key });
    let l = wait_loads(&r, 4);
    assert_eq!(vid(&l[3]), "v1", "repeat all wraps");
}

#[test]
fn shuffle_keeps_current_first() {
    let r = rig("shuffle");
    let ids: Vec<String> = (0..12).map(|i| format!("s{i:02}")).collect();
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    r.engine.dispatch(Command::PlayTracks { tracks: tracks(&refs), start_index: 4, origin_title: None }).unwrap();
    wait_loads(&r, 1);
    r.engine.dispatch(Command::SetShuffle { enabled: true }).unwrap();
    wait_for("shuffle on", || r.engine.queue().shuffle);
    let q = r.engine.queue();
    assert_eq!(q.current_index, Some(0));
    assert_eq!(q.items[0].track.video_id.as_str(), "s04");
    assert_eq!(q.items.len(), 12);
    assert!(r.engine.snapshot().shuffle);
    r.engine.dispatch(Command::ToggleShuffle).unwrap();
    wait_for("shuffle off", || !r.engine.queue().shuffle);
    let q = r.engine.queue();
    assert_eq!(q.current_index, Some(4));
    assert_eq!(q.items[0].track.video_id.as_str(), "s00");
}

#[test]
fn expired_stream_is_re_resolved_at_position() {
    let r = rig("expired");
    r.engine
        .dispatch(Command::PlayTracks { tracks: tracks(&["v1", "v2"]), start_index: 0, origin_title: None })
        .unwrap();
    let l = wait_loads(&r, 1);
    wait_status(&r, PlaybackStatus::Playing);
    r.audio.send(AudioEvent::Error {
        key: l[0].key,
        error: GengfiError::new(ErrorKind::StreamExpired, "HTTP 403"),
        position_ms: 42_000,
    });
    let l = wait_loads(&r, 2);
    assert_eq!(vid(&l[1]), "v1");
    assert_eq!(l[1].start_ms, 42_000);
    assert_ne!(l[1].key, l[0].key);
    assert_eq!(r.resolver.calls_for("v1"), 2, "cache bypassed");
}

fn refuse(r: &Rig, load: &LoadRequest, position_ms: u64) {
    let error = GengfiError::new(ErrorKind::StreamExpired, "HTTP 403");
    r.audio.send(AudioEvent::Error { key: load.key, error, position_ms });
}

/// Refused long before its end: the other addresses obtained the same way
/// are no better, the resolver must find another one.
#[test]
fn a_refused_address_is_told_to_the_resolver() {
    let r = rig("refused");
    r.engine
        .dispatch(Command::PlayTracks { tracks: tracks(&["v1", "v2"]), start_index: 0, origin_title: None })
        .unwrap();
    let l = wait_loads(&r, 1);
    wait_status(&r, PlaybackStatus::Playing);
    // The next song is ready already.
    r.audio.set_position(180_000);
    r.audio.send(AudioEvent::Position { key: l[0].key, position_ms: 180_000 });
    wait_for("preload", || r.audio.preloads().len() == 1);
    refuse(&r, &l[0], 181_000);
    let l = wait_loads(&r, 2);
    assert_eq!((vid(&l[1]).as_str(), l[1].start_ms), ("v1", 181_000));
    assert_eq!(*r.resolver.refused.lock(), [VideoId::new("v1")]);
    wait_for("the next song asked again", || r.resolver.calls_for("v2") == 2);
    wait_for("preload", || r.audio.preloads().len() == 2);
}

/// "Next" while the refused song gets another address: the one made ready
/// from an address of the same kind isn't used.
#[test]
fn a_song_made_ready_from_a_refused_address_starts_from_another() {
    let r = rig("refused-ready");
    r.engine
        .dispatch(Command::PlayTracks { tracks: tracks(&["v1", "v2"]), start_index: 0, origin_title: None })
        .unwrap();
    let l = wait_loads(&r, 1);
    wait_status(&r, PlaybackStatus::Playing);
    r.audio.set_position(180_000);
    r.audio.send(AudioEvent::Position { key: l[0].key, position_ms: 180_000 });
    wait_for("preload", || r.audio.preloads().len() == 1);
    r.resolver.hold("v1");
    refuse(&r, &l[0], 181_000);
    wait_for("another address asked", || r.resolver.calls_for("v1") == 2);
    r.engine.dispatch(Command::Next).unwrap();
    let l = wait_loads(&r, 2);
    r.resolver.release("v1");
    assert_eq!((vid(&l[1]).as_str(), r.resolver.calls_for("v2")), ("v2", 2));
    assert_ne!(l[1].key, r.audio.preloads()[0].key, "the source made ready would be played");
}

/// A song paused for hours, for instance: its address has simply ended.
#[test]
fn an_address_at_its_end_is_no_refusal() {
    let r = rig("ended-address");
    r.resolver.ending.lock().insert(VideoId::new("v1"));
    r.engine.dispatch(Command::PlayTracks { tracks: tracks(&["v1"]), start_index: 0, origin_title: None }).unwrap();
    let l = wait_loads(&r, 1);
    wait_status(&r, PlaybackStatus::Playing);
    refuse(&r, &l[0], 42_000);
    wait_loads(&r, 2);
    assert_eq!(*r.resolver.refused.lock(), []);
}

/// Refused every time, the song is skipped; asked for again, it gets a new
/// address.
#[test]
fn a_refused_address_is_never_used_again() {
    let r = rig("refused-always");
    r.engine
        .dispatch(Command::PlayTracks { tracks: tracks(&["v1", "v2"]), start_index: 0, origin_title: None })
        .unwrap();
    for n in 1..=3 {
        let l = wait_loads(&r, n);
        assert_eq!(vid(&l[n - 1]), "v1");
        refuse(&r, &l[n - 1], 42_000);
    }
    let l = wait_loads(&r, 4);
    assert_eq!(vid(&l[3]), "v2", "skipped");
    assert_eq!(r.resolver.refused.lock().len(), 3);
    r.engine.dispatch(Command::Previous).unwrap();
    let l = wait_loads(&r, 5);
    assert_eq!((vid(&l[4]).as_str(), r.resolver.calls_for("v1")), ("v1", 4));
}

#[test]
fn failing_tracks_are_skipped_then_playback_stops() {
    let r = rig("errors");
    r.resolver.fail("bad1");
    let events = r.engine.subscribe();
    r.engine
        .dispatch(Command::PlayTracks { tracks: tracks(&["bad1", "good"]), start_index: 0, origin_title: None })
        .unwrap();
    let l = wait_loads(&r, 1);
    assert_eq!(vid(&l[0]), "good", "skipped after the failure");
    let got_error =
        events.try_iter().any(|e| matches!(e, Event::Error { video_id: Some(ref v), .. } if v.as_str() == "bad1"));
    assert!(got_error);

    // Three failures in a row stop playback.
    let r2 = rig("errors3");
    for id in ["x1", "x2", "x3", "x4"] {
        r2.resolver.fail(id);
    }
    r2.engine
        .dispatch(Command::PlayTracks { tracks: tracks(&["x1", "x2", "x3", "x4"]), start_index: 0, origin_title: None })
        .unwrap();
    wait_for("three attempts", || r2.resolver.total_calls() >= 3);
    wait_status(&r2, PlaybackStatus::Stopped);
    std::thread::sleep(Duration::from_millis(1800));
    assert_eq!(r2.resolver.calls_for("x4"), 0);
    assert!(r2.engine.snapshot().error.is_some());
}

#[test]
fn a_network_outage_keeps_the_song_and_its_position() {
    use std::sync::atomic::Ordering;
    let r = rig("outage");
    r.engine
        .dispatch(Command::PlayTracks { tracks: tracks(&["v1", "v2", "v3"]), start_index: 0, origin_title: None })
        .unwrap();
    let l = wait_loads(&r, 1);
    wait_status(&r, PlaybackStatus::Playing);
    // The connection drops, and the address dies with it.
    r.resolver.offline.store(true, Ordering::Relaxed);
    r.audio.send(AudioEvent::Error {
        key: l[0].key,
        error: GengfiError::new(ErrorKind::StreamExpired, "HTTP 403"),
        position_ms: 42_000,
    });
    wait_for("tried again", || r.resolver.calls_for("v1") >= 3);
    assert_eq!(r.engine.snapshot().status, PlaybackStatus::Loading);
    assert_eq!(r.engine.snapshot().index, Some(0), "not skipped");
    r.resolver.offline.store(false, Ordering::Relaxed);
    let l = wait_loads(&r, 2);
    assert_eq!((vid(&l[1]).as_str(), l[1].start_ms, l[1].autoplay), ("v1", 42_000, true));
    wait_status(&r, PlaybackStatus::Playing);
    assert_eq!(r.engine.snapshot().error, None);
    assert_eq!(r.resolver.calls_for("v2"), 0);

    // A download that broke: the same song again, from where it stopped.
    let error = GengfiError::network("connection reset");
    r.audio.send(AudioEvent::Error { key: l[1].key, error, position_ms: 60_000 });
    let l = wait_loads(&r, 3);
    assert_eq!((vid(&l[2]).as_str(), l[2].start_ms), ("v1", 60_000));
}

#[test]
fn pause_cancels_the_network_retry_and_play_tries_at_once() {
    use std::sync::atomic::Ordering;
    let r = rig("outage-pause");
    r.resolver.offline.store(true, Ordering::Relaxed);
    r.engine
        .dispatch(Command::PlayTracks { tracks: tracks(&["v1", "v2"]), start_index: 0, origin_title: None })
        .unwrap();
    wait_for("error", || r.engine.snapshot().error.is_some());
    r.engine.dispatch(Command::Pause).unwrap();
    wait_status(&r, PlaybackStatus::Paused);
    let calls = r.resolver.total_calls();
    std::thread::sleep(Duration::from_millis(1_600));
    assert_eq!(r.resolver.total_calls(), calls, "no retry while paused");
    r.resolver.offline.store(false, Ordering::Relaxed);
    r.engine.dispatch(Command::Play).unwrap();
    let l = wait_loads(&r, 1);
    assert_eq!(vid(&l[0]), "v1");
}

#[test]
fn audio_errors_skip_to_next() {
    let r = rig("audio-error");
    r.engine
        .dispatch(Command::PlayTracks { tracks: tracks(&["v1", "v2"]), start_index: 0, origin_title: None })
        .unwrap();
    let l = wait_loads(&r, 1);
    r.audio.send(AudioEvent::Error { key: l[0].key, error: GengfiError::audio("decoder failure"), position_ms: 0 });
    let l = wait_loads(&r, 2);
    assert_eq!(vid(&l[1]), "v2");
}

#[test]
fn autoplay_appends_radio_without_duplicates() {
    let cfg = EngineConfig { autoplay: true, ..test_config() };
    let r = rig_with("autoplay", cfg, None);
    // MockCatalog::radio returns aaaaaaaaaaa + bbbbbbbbbbb; "aaaaaaaaaaa" is already queued.
    r.engine
        .dispatch(Command::PlayTracks {
            tracks: tracks(&["aaaaaaaaaaa", "ccccccccccc"]),
            start_index: 1,
            origin_title: None,
        })
        .unwrap();
    let l = wait_loads(&r, 1);
    r.audio.send(AudioEvent::EndOfTrack { key: l[0].key });
    let l = wait_loads(&r, 2);
    assert_eq!(vid(&l[1]), "bbbbbbbbbbb");
    let q = r.engine.queue();
    assert_eq!(q.items.len(), 3);
    assert_eq!(q.items[2].origin.as_ref().map(|o| o.kind), Some(OriginKind::Autoplay));
}

#[test]
fn volume_curve_and_mute() {
    let r = rig("volume");
    r.engine.dispatch(Command::SetVolume { volume: 50 }).unwrap();
    wait_for("volume set", || r.audio.calls().contains(&AudioCall::SetVolume(0.125)));
    r.engine.dispatch(Command::ToggleMute).unwrap();
    wait_for("muted", || r.audio.calls().last() == Some(&AudioCall::SetVolume(0.0)));
    let s = r.engine.snapshot();
    assert_eq!((s.volume, s.muted), (50, true));
    r.engine.dispatch(Command::ChangeVolume { delta: 60 }).unwrap();
    wait_for("volume clamped", || r.engine.snapshot().volume == 100);
    r.engine.dispatch(Command::SetMuted { muted: false }).unwrap();
    wait_for("unmuted", || r.audio.calls().last() == Some(&AudioCall::SetVolume(1.0)));
}

#[test]
fn duck_lowers_the_music_without_touching_the_volume() {
    let r = rig("duck");
    r.engine.dispatch(Command::SetVolume { volume: 80 }).unwrap();
    r.engine.dispatch(Command::SetDuck { percent: 50 }).unwrap();
    // Same perceptual scale as the volume: 50 % of it is a gain of 0.5^3.
    wait_for("duck set", || r.audio.calls().contains(&AudioCall::SetDuck(0.125)));
    let s = r.engine.snapshot();
    assert_eq!((s.volume, s.muted), (80, false), "the volume stays the user's");
    r.engine.dispatch(Command::SetDuck { percent: 100 }).unwrap();
    wait_for("duck released", || r.audio.calls().last() == Some(&AudioCall::SetDuck(1.0)));
    assert!(r.engine.dispatch(Command::SetDuck { percent: 101 }).is_err(), "above 100 is refused");
    let ducks = r.audio.calls().iter().filter(|c| matches!(c, AudioCall::SetDuck(_))).count();
    r.engine.dispatch(Command::SetDuck { percent: 100 }).unwrap();
    r.engine.dispatch(Command::SetVolume { volume: 81 }).unwrap();
    wait_for("volume set", || r.engine.snapshot().volume == 81);
    let after = r.audio.calls().iter().filter(|c| matches!(c, AudioCall::SetDuck(_))).count();
    assert_eq!(after, ducks, "an unchanged duck level is not sent again");
}

#[test]
fn previous_restarts_or_goes_back() {
    let r = rig("previous");
    r.engine
        .dispatch(Command::PlayTracks { tracks: tracks(&["v1", "v2"]), start_index: 1, origin_title: None })
        .unwrap();
    let l = wait_loads(&r, 1);
    r.audio.send(AudioEvent::Position { key: l[0].key, position_ms: 10_000 });
    wait_for("position", || r.engine.snapshot().position_ms == 10_000);
    r.engine.dispatch(Command::Previous).unwrap();
    wait_for("restart", || r.audio.calls().contains(&AudioCall::Seek(0)));
    assert_eq!(r.audio.loads().len(), 1);
    r.audio.send(AudioEvent::Position { key: l[0].key, position_ms: 1_000 });
    wait_for("position", || r.engine.snapshot().position_ms == 1_000);
    r.engine.dispatch(Command::Previous).unwrap();
    let l = wait_loads(&r, 2);
    assert_eq!(vid(&l[1]), "v1");
}

#[test]
fn pause_play_and_seek() {
    let r = rig("pause");
    r.engine.dispatch(Command::PlayTracks { tracks: tracks(&["v1"]), start_index: 0, origin_title: None }).unwrap();
    wait_status(&r, PlaybackStatus::Playing);
    r.engine.dispatch(Command::TogglePlay).unwrap();
    wait_status(&r, PlaybackStatus::Paused);
    r.engine.dispatch(Command::Seek { position_ms: 60_000 }).unwrap();
    wait_for("seek", || r.audio.calls().contains(&AudioCall::Seek(60_000)));
    r.engine.dispatch(Command::SeekBy { delta_ms: -10_000 }).unwrap();
    wait_for("seek by", || r.audio.calls().contains(&AudioCall::Seek(50_000)));
    r.engine.dispatch(Command::TogglePlay).unwrap();
    wait_status(&r, PlaybackStatus::Playing);
    r.engine.dispatch(Command::Stop).unwrap();
    wait_status(&r, PlaybackStatus::Stopped);
    assert_eq!(r.engine.snapshot().position_ms, 0);
}

#[test]
fn prefetch_preloads_next_and_reuses_key() {
    let r = rig("prefetch");
    r.engine
        .dispatch(Command::PlayTracks { tracks: tracks(&["v1", "v2"]), start_index: 0, origin_title: None })
        .unwrap();
    let l = wait_loads(&r, 1);
    wait_status(&r, PlaybackStatus::Playing);
    r.audio.set_position(180_000); // 20 s left of 200 s
    r.audio.send(AudioEvent::Position { key: l[0].key, position_ms: 180_000 });
    wait_for("preload", || !r.audio.preloads().is_empty());
    let pre = r.audio.preloads().remove(0);
    assert_eq!(vid(&pre), "v2");
    r.audio.send(AudioEvent::EndOfTrack { key: l[0].key });
    let l = wait_loads(&r, 2);
    assert_eq!(l[1].key, pre.key, "the preloaded source is reused");
    assert_eq!(r.resolver.calls_for("v2"), 1);
}

#[test]
fn queue_commands() {
    let r = rig("queue");
    r.engine
        .dispatch(Command::PlayTracks { tracks: tracks(&["v1", "v2", "v3"]), start_index: 0, origin_title: None })
        .unwrap();
    wait_loads(&r, 1);
    r.engine
        .dispatch(Command::Enqueue { tracks: tracks(&["n1"]), position: gengfi_model::EnqueuePosition::Next })
        .unwrap();
    wait_for("enqueued", || r.engine.queue().items.len() == 4);
    let q = r.engine.queue();
    assert_eq!(q.items[1].track.video_id.as_str(), "n1");
    let last = q.items[3].id;
    r.engine.dispatch(Command::MoveInQueue { item_id: last, to_index: 1 }).unwrap();
    wait_for("moved", || r.engine.queue().items[1].id == last);
    r.engine.dispatch(Command::PlayQueueItem { item_id: last }).unwrap();
    let l = wait_loads(&r, 2);
    assert_eq!(vid(&l[1]), "v3");
    // Removing the current entry plays the following one.
    r.engine.dispatch(Command::RemoveFromQueue { item_id: last }).unwrap();
    let l = wait_loads(&r, 3);
    assert_eq!(vid(&l[2]), "n1");
    r.engine.dispatch(Command::ClearQueue { keep_current: true }).unwrap();
    wait_for("cleared", || r.engine.queue().items.len() == 1);
    r.engine.dispatch(Command::ClearQueue { keep_current: false }).unwrap();
    wait_status(&r, PlaybackStatus::Stopped);
    assert!(r.engine.snapshot().current.is_none());
}

#[test]
fn play_playlist_fetches_from_catalog() {
    let r = rig("playlist");
    r.engine.dispatch(Command::PlayPlaylist { playlist_id: "PL1".into(), start_index: 1, shuffle: false }).unwrap();
    let l = wait_loads(&r, 1);
    assert_eq!(vid(&l[0]), "bbbbbbbbbbb");
    let q = r.engine.queue();
    assert_eq!(q.items.len(), 2);
    assert_eq!(q.items[0].origin.as_ref().map(|o| o.kind), Some(OriginKind::Playlist));
    r.engine.dispatch(Command::StartRadio { video_id: VideoId::new("ccccccccccc") }).unwrap();
    let l = wait_loads(&r, 2);
    assert_eq!(vid(&l[1]), "ccccccccccc");
    wait_for("radio queue", || r.engine.queue().items.len() == 3);
}

#[test]
fn toggle_like_rates_current_track() {
    let r = rig("like");
    *r.catalog.signed_in.lock() = true;
    let events = r.engine.subscribe();
    r.engine.dispatch(Command::PlayTracks { tracks: tracks(&["v1"]), start_index: 0, origin_title: None }).unwrap();
    wait_for("current", || r.engine.snapshot().current.is_some());
    r.engine.dispatch(Command::ToggleLikeCurrent).unwrap();
    wait_for("liked", || r.engine.snapshot().current.and_then(|c| c.track.like_status) == Some(LikeStatus::Like));
    assert_eq!(r.catalog.rated.lock().clone(), vec![(VideoId::new("v1"), LikeStatus::Like)]);
    assert!(events.try_iter().any(|e| matches!(e, Event::LikeChanged { status: LikeStatus::Like, .. })));
    r.engine.dispatch(Command::ToggleLikeCurrent).unwrap();
    wait_for("unliked", || r.catalog.rated.lock().len() == 2);
    assert_eq!(r.catalog.rated.lock()[1].1, LikeStatus::Indifferent);
}

#[test]
fn session_roundtrip() {
    let root = temp_root("session");
    let cfg = EngineConfig { restore_session: true, ..test_config() };
    {
        let r = rig_with("session", cfg.clone(), Some(root.clone()));
        r.engine.dispatch(Command::SetVolume { volume: 33 }).unwrap();
        r.engine.dispatch(Command::SetRepeat { mode: RepeatMode::All }).unwrap();
        r.engine
            .dispatch(Command::PlayTracks { tracks: tracks(&["v1", "v2", "v3"]), start_index: 1, origin_title: None })
            .unwrap();
        let l = wait_loads(&r, 1);
        r.audio.send(AudioEvent::Position { key: l[0].key, position_ms: 5_000 });
        wait_for("position", || r.engine.snapshot().position_ms == 5_000);
        r.engine.shutdown();
        assert!(root.join("data").join("session.json").exists());
        std::mem::forget(r); // keep the directory for the second engine
    }
    let r = rig_with("session", cfg, Some(root));
    wait_for("restored", || r.engine.snapshot().queue_len == 3);
    let s = r.engine.snapshot();
    assert_eq!(s.status, PlaybackStatus::Paused);
    assert_eq!(s.position_ms, 5_000);
    assert_eq!(s.volume, 33);
    assert_eq!(s.repeat, RepeatMode::All);
    assert_eq!(s.index, Some(1));
    assert!(r.audio.loads().is_empty(), "nothing loaded until play");
    assert!(r.audio.calls().iter().any(|c| matches!(c, AudioCall::SetVolume(g) if (*g - 0.035937).abs() < 1e-4)));
    r.engine.dispatch(Command::Play).unwrap();
    let l = wait_loads(&r, 1);
    assert_eq!(vid(&l[0]), "v2");
    assert_eq!(l[0].start_ms, 5_000);
    wait_status(&r, PlaybackStatus::Playing);
}

#[test]
fn the_length_of_a_song_survives_a_restart() {
    let root = temp_root("session-length");
    let cfg = EngineConfig { restore_session: true, ..test_config() };
    {
        let r = rig_with("session-length", cfg.clone(), Some(root.clone()));
        // The search gives songs without their length.
        let songs: Vec<Track> = tracks(&["v1", "v2"]).into_iter().map(|t| Track { duration_ms: None, ..t }).collect();
        r.engine.dispatch(Command::PlayTracks { tracks: songs, start_index: 0, origin_title: None }).unwrap();
        wait_for("length", || r.engine.snapshot().duration_ms == Some(200_000));
        r.engine.shutdown();
        std::mem::forget(r); // keep the directory for the second engine
    }
    let r = rig_with("session-length", cfg, Some(root));
    wait_for("restored", || r.engine.snapshot().queue_len == 2);
    assert_eq!(r.engine.snapshot().duration_ms, Some(200_000));
    assert_eq!(r.engine.queue().items[1].track.duration_ms, None, "the next song's length isn't known yet");
}

#[test]
fn paused_load_does_not_autoplay() {
    let r = rig("paused-load");
    r.engine
        .dispatch(Command::PlayTracks { tracks: tracks(&["v1", "v2"]), start_index: 0, origin_title: None })
        .unwrap();
    wait_status(&r, PlaybackStatus::Playing);
    r.engine.dispatch(Command::Pause).unwrap();
    wait_status(&r, PlaybackStatus::Paused);
    r.engine.dispatch(Command::PlayQueueItem { item_id: r.engine.queue().items[1].id }).unwrap();
    let l = wait_loads(&r, 2);
    assert!(l[1].autoplay, "jumping to an entry starts playback");
    r.audio.send(AudioEvent::StateChanged { key: 999, state: AudioState::Paused });
    wait_status(&r, PlaybackStatus::Playing);
}

#[test]
fn shuffle_queue_command_reorders_upcoming() {
    let r = rig("shufq");
    let ids: Vec<String> = (0..12).map(|i| format!("v{i:02}")).collect();
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    r.engine.dispatch(Command::PlayTracks { tracks: tracks(&refs), start_index: 0, origin_title: None }).unwrap();
    wait_loads(&r, 1);
    let before: Vec<String> = r.engine.queue().items.iter().map(|i| i.track.video_id.0.clone()).collect();
    r.engine.dispatch(Command::ShuffleQueue).unwrap();
    wait_for("queue reordered", || {
        let now: Vec<String> = r.engine.queue().items.iter().map(|i| i.track.video_id.0.clone()).collect();
        now != before
    });
    let after = r.engine.queue();
    assert_eq!(after.items[0].track.video_id.as_str(), "v00", "current entry stays first");
    assert_eq!(after.items.len(), 12);
}

#[test]
fn blocking_current_track_skips_it_and_persists() {
    let root = temp_root("block");
    {
        let r = rig_with("block", test_config(), Some(root.clone()));
        r.engine
            .dispatch(Command::PlayTracks { tracks: tracks(&["a", "b", "c"]), start_index: 0, origin_title: None })
            .unwrap();
        wait_loads(&r, 1);
        let target = BlockTarget::Track { video_id: "a".into(), title: "Title a".into(), artist: String::new() };
        r.engine.dispatch(Command::Block { target }).unwrap();
        let loads = wait_loads(&r, 2);
        assert_eq!(vid(&loads[1]), "b", "blocked current track is skipped");
        assert_eq!(r.engine.snapshot().blocked_count, 1);
        assert_eq!(r.engine.blocklist().tracks.len(), 1);
        r.engine.shutdown();
        std::mem::forget(r); // keep the directory for the second engine
    }
    let r = rig_with("block", test_config(), Some(root));
    assert_eq!(r.engine.blocklist().tracks.len(), 1, "blocklist reloaded");
    // A list containing the blocked track skips it (unless it is the explicit start).
    r.engine
        .dispatch(Command::PlayTracks { tracks: tracks(&["x", "a", "y"]), start_index: 0, origin_title: None })
        .unwrap();
    wait_for("queue built", || r.engine.queue().items.len() == 2);
}

#[test]
fn settings_persist_and_reach_audio() {
    let root = temp_root("settings");
    {
        let r = rig_with("settings", test_config(), Some(root.clone()));
        let mut s = r.engine.snapshot().settings;
        assert!(s.gapless && s.skip_non_music);
        s.crossfade_secs = 6.0;
        s.equalizer = gengfi_model::Equalizer::from_preset("bass_boost");
        r.engine.dispatch(Command::SetPlaybackSettings { settings: s }).unwrap();
        wait_for("settings applied", || r.engine.snapshot().settings.crossfade_secs == 6.0);
        r.engine.dispatch(Command::SetEqOverride { preset: Some("competitive".into()) }).unwrap();
        wait_for("override applied", || r.engine.snapshot().eq_override.as_deref() == Some("competitive"));
        assert!(r.engine.dispatch(Command::SetEqOverride { preset: Some("nope".into()) }).is_err());
        r.engine.shutdown();
        std::mem::forget(r);
    }
    let r = rig_with("settings", test_config(), Some(root));
    let snap = r.engine.snapshot();
    assert_eq!(snap.settings.crossfade_secs, 6.0, "settings reloaded");
    assert_eq!(snap.settings.equalizer.preset, "bass_boost");
    assert_eq!(snap.eq_override, None, "override is not persisted");
}

#[test]
fn changing_the_equalizer_beats_the_game_preset() {
    let r = rig("eq_override");
    let events = r.engine.subscribe();
    let mut s = r.engine.snapshot().settings;
    s.equalizer = gengfi_model::Equalizer {
        enabled: true,
        preset: "custom".into(),
        bands_db: [6.0, 4.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 2.0, 3.0],
        preamp_db: -3.0,
    };
    r.engine.dispatch(Command::SetPlaybackSettings { settings: s.clone() }).unwrap();
    r.engine.dispatch(Command::SetEqOverride { preset: Some("competitive".into()) }).unwrap();
    wait_for("game preset heard", || {
        r.audio.last_effects().is_some_and(|fx| fx.equalizer.preset == "competitive" && fx.equalizer.preamp_db == -3.0)
    });
    // Subscribers (the GUI) learn that the game preset hides the user's equalizer.
    let seen = |events: &Receiver<Event>, want: Option<&str>| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while let Ok(e) = events.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            if let Event::SettingsChanged { eq_override, .. } = e
                && eq_override.as_deref() == want
            {
                return true;
            }
        }
        false
    };
    assert!(seen(&events, Some("competitive")), "override announced");

    // Settings that leave the equalizer alone keep the game preset.
    s.crossfade_secs = 3.0;
    r.engine.dispatch(Command::SetPlaybackSettings { settings: s.clone() }).unwrap();
    wait_for("crossfade", || r.audio.last_effects().is_some_and(|fx| fx.crossfade_ms == 3_000));
    assert_eq!(r.engine.snapshot().eq_override.as_deref(), Some("competitive"));
    assert_eq!(r.audio.last_effects().unwrap().equalizer.preset, "competitive");

    // A band edit is the user's choice: heard right away, the game preset is dropped.
    s.equalizer.bands_db[4] = -5.0;
    r.engine.dispatch(Command::SetPlaybackSettings { settings: s.clone() }).unwrap();
    wait_for("custom bands heard", || r.audio.last_effects().is_some_and(|fx| fx.equalizer == s.equalizer));
    assert_eq!(r.engine.snapshot().eq_override, None);
    assert!(seen(&events, None), "override end announced");
}

#[test]
fn sleep_timer_end_of_track_pauses_on_next() {
    let r = rig("sleep");
    r.engine.dispatch(Command::PlayTracks { tracks: tracks(&["a", "b"]), start_index: 0, origin_title: None }).unwrap();
    let first = wait_loads(&r, 1)[0].clone();
    wait_status(&r, PlaybackStatus::Playing);
    r.engine.dispatch(Command::SetSleepTimer { minutes: None, end_of_track: true }).unwrap();
    wait_for("timer set", || r.engine.snapshot().sleep_timer.is_some());
    r.audio.send(AudioEvent::EndOfTrack { key: first.key });
    let loads = wait_loads(&r, 2);
    assert_eq!(vid(&loads[1]), "b");
    assert!(!loads[1].autoplay, "next track is loaded paused");
    wait_status(&r, PlaybackStatus::Paused);
    assert!(r.engine.snapshot().sleep_timer.is_none(), "timer consumed");
    // Minutes timer can be set and cancelled.
    r.engine.dispatch(Command::SetSleepTimer { minutes: Some(30), end_of_track: false }).unwrap();
    wait_for("minutes timer", || r.engine.snapshot().sleep_timer.and_then(|t| t.ends_at_ms).is_some());
    r.engine.dispatch(Command::SetSleepTimer { minutes: None, end_of_track: false }).unwrap();
    wait_for("cancelled", || r.engine.snapshot().sleep_timer.is_none());
    assert!(r.engine.dispatch(Command::SetSleepTimer { minutes: Some(5000), end_of_track: false }).is_err());
}

#[test]
fn audio_advance_adopts_preloaded_source_without_reload() {
    let r = rig("advance");
    r.engine
        .dispatch(Command::PlayTracks { tracks: tracks(&["v1", "v2", "v3"]), start_index: 0, origin_title: None })
        .unwrap();
    let l = wait_loads(&r, 1);
    wait_status(&r, PlaybackStatus::Playing);
    r.audio.set_position(180_000);
    r.audio.send(AudioEvent::Position { key: l[0].key, position_ms: 180_000 });
    wait_for("preload", || !r.audio.preloads().is_empty());
    let pre = r.audio.preloads().remove(0);
    r.audio.advance(l[0].key, pre.key, Some(200_000));
    wait_for("advanced", || r.engine.snapshot().current.as_ref().is_some_and(|c| c.track.video_id.as_str() == "v2"));
    wait_status(&r, PlaybackStatus::Playing);
    assert_eq!(r.audio.loads().len(), 1, "no reload: the preloaded source keeps playing");
    // The adopted key is the current one: its end advances the queue again.
    r.audio.send(AudioEvent::EndOfTrack { key: pre.key });
    wait_for("third track", || r.engine.snapshot().current.as_ref().is_some_and(|c| c.track.video_id.as_str() == "v3"));
}

#[test]
fn lost_advance_event_is_caught_up_from_the_backend_status() {
    let r = rig("lost_advance");
    let events = r.engine.subscribe();
    r.engine
        .dispatch(Command::PlayTracks { tracks: tracks(&["v1", "v2", "v3"]), start_index: 0, origin_title: None })
        .unwrap();
    let l = wait_loads(&r, 1);
    wait_status(&r, PlaybackStatus::Playing);
    r.audio.set_position(180_000);
    r.audio.send(AudioEvent::Position { key: l[0].key, position_ms: 180_000 });
    wait_for("preload", || !r.audio.preloads().is_empty());
    let pre = r.audio.preloads().remove(0);
    // The backend plays the preloaded source, but its `Advanced` event is lost.
    r.audio.advance_unannounced(pre.key, Some(200_000));
    wait_for("advanced", || r.engine.snapshot().current.as_ref().is_some_and(|c| c.track.video_id.as_str() == "v2"));
    assert_eq!(r.audio.loads().len(), 1, "no reload: the preloaded source keeps playing");
    let announced = events
        .try_iter()
        .any(|e| matches!(e, Event::TrackChanged { item: Some(item), .. } if item.track.video_id.as_str() == "v2"));
    assert!(announced, "the change is announced");
    r.audio.send(AudioEvent::EndOfTrack { key: pre.key });
    wait_for("third track", || r.engine.snapshot().current.as_ref().is_some_and(|c| c.track.video_id.as_str() == "v3"));
}

#[test]
fn stale_preload_is_cancelled_and_sleep_disables_transitions() {
    let r = rig("cancel_preload");
    r.engine
        .dispatch(Command::PlayTracks { tracks: tracks(&["v1", "v2", "v3"]), start_index: 0, origin_title: None })
        .unwrap();
    let l = wait_loads(&r, 1);
    wait_status(&r, PlaybackStatus::Playing);
    let mut s = r.engine.snapshot().settings;
    s.crossfade_secs = 5.0;
    r.engine.dispatch(Command::SetPlaybackSettings { settings: s }).unwrap();
    wait_for("crossfade", || r.audio.last_effects().is_some_and(|e| e.crossfade_ms == 5_000));
    r.engine.dispatch(Command::SetSleepTimer { minutes: None, end_of_track: true }).unwrap();
    wait_for("no transitions", || r.audio.last_effects().is_some_and(|e| e.crossfade_ms == 0 && !e.gapless));
    r.engine.dispatch(Command::SetSleepTimer { minutes: None, end_of_track: false }).unwrap();
    wait_for("transitions back", || r.audio.last_effects().is_some_and(|e| e.crossfade_ms == 5_000));
    r.audio.set_position(180_000);
    r.audio.send(AudioEvent::Position { key: l[0].key, position_ms: 180_000 });
    wait_for("preload", || !r.audio.preloads().is_empty());
    // Changing what comes next forgets the preload in the backend too.
    r.engine.dispatch(Command::ShuffleQueue).unwrap();
    r.engine.dispatch(Command::SetRepeat { mode: gengfi_model::RepeatMode::One }).unwrap();
    wait_for("cancelled", || r.audio.calls().contains(&AudioCall::CancelPreload));
}

#[test]
fn autoplay_modes_pick_the_tuned_radio_and_fall_back() {
    use super::runner::tuned_radio;
    use gengfi_model::AutoplayMode;
    let root = temp_root("tuned-radio");
    let store = crate::StatsStore::new(root.join("stats"));
    let catalog = MockCatalog::default();
    let seed = VideoId::from("SXoQHp2cQQc".to_owned());

    let got = tuned_radio(&catalog, &store, &seed, AutoplayMode::Discover).unwrap();
    assert_eq!(got.len(), 2);
    assert_eq!(*catalog.radio_requests.lock(), vec![Some("RDATiXvSXoQHp2cQQc".to_owned())]);

    // A tuned radio YouTube refuses falls back to the regular one.
    catalog.radio_requests.lock().clear();
    *catalog.tuned_radio_fails.lock() = true;
    assert_eq!(tuned_radio(&catalog, &store, &seed, AutoplayMode::DeepCuts).unwrap().len(), 2);
    assert_eq!(*catalog.radio_requests.lock(), vec![Some("RDATpXvSXoQHp2cQQc".to_owned()), None]);

    // Balanced and Familiar use the regular radio (Familiar re-ranks it; no
    // history = unchanged).
    for mode in [AutoplayMode::Balanced, AutoplayMode::Familiar] {
        catalog.radio_requests.lock().clear();
        assert_eq!(tuned_radio(&catalog, &store, &seed, mode).unwrap().len(), 2);
        assert_eq!(*catalog.radio_requests.lock(), vec![None]);
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn panicking_resolver_skips_instead_of_staying_loading() {
    let r = rig("resolve-panic");
    r.resolver.panic_on("p1");
    r.engine
        .dispatch(Command::PlayTracks { tracks: tracks(&["p1", "v2"]), start_index: 0, origin_title: None })
        .unwrap();
    let l = wait_loads(&r, 1);
    assert_eq!(vid(&l[0]), "v2", "skipped after the failure");
}

#[test]
fn panicking_autoplay_stops_at_the_end_and_recovers() {
    let cfg = EngineConfig { autoplay: true, ..test_config() };
    let r = rig_with("autoplay-panic", cfg, None);
    *r.catalog.radio_panics.lock() = true;
    r.engine.dispatch(Command::PlayTracks { tracks: tracks(&["v1"]), start_index: 0, origin_title: None }).unwrap();
    let l = wait_loads(&r, 1);
    wait_status(&r, PlaybackStatus::Playing);
    r.audio.send(AudioEvent::EndOfTrack { key: l[0].key });
    wait_status(&r, PlaybackStatus::Stopped);
    // Autoplay is not stuck "in flight": the next end of queue asks again.
    *r.catalog.radio_panics.lock() = false;
    r.engine.dispatch(Command::Play).unwrap();
    let l = wait_loads(&r, 2);
    r.audio.send(AudioEvent::EndOfTrack { key: l[1].key });
    let l = wait_loads(&r, 3);
    assert_eq!(vid(&l[2]), "aaaaaaaaaaa");
}

#[test]
fn late_autoplay_is_dropped_after_the_queue_is_replaced_or_cleared() {
    let cfg = EngineConfig { autoplay: true, ..test_config() };
    let r = rig_with("autoplay-late", cfg, None);
    *r.catalog.radio_held.lock() = true;
    r.engine.dispatch(Command::PlayTracks { tracks: tracks(&["v1"]), start_index: 0, origin_title: None }).unwrap();
    let l = wait_loads(&r, 1);
    wait_status(&r, PlaybackStatus::Playing);
    r.audio.set_position(190_000);
    r.audio.send(AudioEvent::Position { key: l[0].key, position_ms: 190_000 });
    wait_for("autoplay request", || r.catalog.radio_requests.lock().len() == 1);
    // The user plays something else while the radio request is in flight.
    r.engine.dispatch(Command::PlayTracks { tracks: tracks(&["x1"]), start_index: 0, origin_title: None }).unwrap();
    let l = wait_loads(&r, 2);
    *r.catalog.radio_held.lock() = false;
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(r.engine.queue().items.len(), 1, "radio of the old track not appended");

    // Same with Clear.
    *r.catalog.radio_held.lock() = true;
    r.audio.set_position(190_000);
    r.audio.send(AudioEvent::Position { key: l[1].key, position_ms: 190_000 });
    wait_for("second autoplay request", || r.catalog.radio_requests.lock().len() == 2);
    r.engine.dispatch(Command::ClearQueue { keep_current: true }).unwrap();
    *r.catalog.radio_held.lock() = false;
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(r.engine.queue().items.len(), 1, "cleared queue not refilled");
}

#[test]
fn a_queue_ending_while_an_old_radio_is_awaited_gets_its_own() {
    let cfg = EngineConfig { autoplay: true, ..test_config() };
    let r = rig_with("autoplay-stale", cfg, None);
    *r.catalog.radio_held.lock() = true;
    r.engine.dispatch(Command::PlayTracks { tracks: tracks(&["v1"]), start_index: 0, origin_title: None }).unwrap();
    let l = wait_loads(&r, 1);
    wait_status(&r, PlaybackStatus::Playing);
    r.audio.set_position(190_000);
    r.audio.send(AudioEvent::Position { key: l[0].key, position_ms: 190_000 });
    wait_for("autoplay request", || r.catalog.radio_requests.lock().len() == 1);
    r.engine.dispatch(Command::PlayTracks { tracks: tracks(&["x1"]), start_index: 0, origin_title: None }).unwrap();
    let l = wait_loads(&r, 2);
    wait_status(&r, PlaybackStatus::Playing);
    r.audio.send(AudioEvent::EndOfTrack { key: l[1].key });
    wait_status(&r, PlaybackStatus::Loading);
    *r.catalog.radio_held.lock() = false;
    wait_for("the new queue's radio", || r.catalog.radio_requests.lock().len() == 2);
    wait_loads(&r, 3);
}

#[test]
fn songs_skipped_over_are_not_looked_up() {
    let r = rig("skipped-lookups");
    let ids = ["v1", "v2", "v3", "v4", "v5", "v6"];
    for id in ids {
        r.resolver.hold(id);
    }
    r.engine.dispatch(Command::PlayTracks { tracks: tracks(&ids), start_index: 0, origin_title: None }).unwrap();
    // Every thread is busy with a first song before the others are skipped:
    // on a slow computer one could still be free, and look the next one up.
    let busy = |r: &Rig| ids.iter().map(|id| r.resolver.calls_for(id)).sum::<u32>();
    wait_for("the first lookup", || busy(&r) >= 1);
    for id in &ids[1..] {
        let before = busy(&r);
        r.engine.dispatch(Command::Next).unwrap();
        wait_for("next", || r.engine.snapshot().current.as_ref().is_some_and(|c| c.track.video_id.as_str() == *id));
        if matches!(*id, "v2" | "v3") {
            let until = std::time::Instant::now() + Duration::from_millis(500);
            while busy(&r) == before && std::time::Instant::now() < until {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
    for id in ids {
        r.resolver.release(id);
    }
    let l = wait_loads(&r, 1);
    assert_eq!(vid(&l[0]), "v6");
    assert_eq!(r.resolver.calls_for("v4") + r.resolver.calls_for("v5"), 0);
}

#[test]
fn seek_while_resolving_starts_at_the_new_position() {
    let r = rig("seek-resolving");
    r.resolver.hold("v1");
    r.engine.dispatch(Command::PlayTracks { tracks: tracks(&["v1"]), start_index: 0, origin_title: None }).unwrap();
    wait_for("resolve started", || r.resolver.calls_for("v1") == 1);
    r.engine.dispatch(Command::Seek { position_ms: 60_000 }).unwrap();
    wait_for("seek", || r.engine.snapshot().position_ms == 60_000);
    r.resolver.release("v1");
    let l = wait_loads(&r, 1);
    assert_eq!(l[0].start_ms, 60_000);

    // Same while an expired URL is re-resolved.
    wait_status(&r, PlaybackStatus::Playing);
    r.resolver.hold("v1");
    r.audio.send(AudioEvent::Error {
        key: l[0].key,
        error: GengfiError::new(ErrorKind::StreamExpired, "HTTP 403"),
        position_ms: 42_000,
    });
    wait_for("re-resolve started", || r.resolver.calls_for("v1") == 2);
    r.engine.dispatch(Command::Seek { position_ms: 90_000 }).unwrap();
    wait_for("seek", || r.engine.snapshot().position_ms == 90_000);
    r.resolver.release("v1");
    let l = wait_loads(&r, 2);
    assert_eq!(l[1].start_ms, 90_000);
}

#[test]
fn pause_after_a_playback_error_cancels_the_auto_skip() {
    let r = rig("pause-error");
    r.resolver.fail("bad1");
    r.engine
        .dispatch(Command::PlayTracks { tracks: tracks(&["bad1", "good"]), start_index: 0, origin_title: None })
        .unwrap();
    wait_for("error", || r.engine.snapshot().error.is_some());
    r.engine.dispatch(Command::Pause).unwrap();
    wait_status(&r, PlaybackStatus::Paused);
    std::thread::sleep(Duration::from_millis(2_000));
    assert!(r.audio.loads().is_empty(), "nothing started while paused");
    assert_eq!(r.engine.snapshot().index, Some(0));
    // Play retries the track, then skips as usual.
    r.engine.dispatch(Command::Play).unwrap();
    let l = wait_loads(&r, 1);
    assert_eq!(vid(&l[0]), "good");
    assert_eq!(r.resolver.calls_for("bad1"), 2, "retried once on play");
}

#[test]
fn pausing_while_the_next_song_is_looked_up_silences_the_previous_one() {
    let r = rig("pause-resolving");
    r.resolver.hold("b");
    r.engine.dispatch(Command::PlayTracks { tracks: tracks(&["a", "b"]), start_index: 0, origin_title: None }).unwrap();
    wait_status(&r, PlaybackStatus::Playing);
    r.engine.dispatch(Command::Next).unwrap();
    wait_for("b looked up", || r.resolver.calls_for("b") == 1);
    r.engine.dispatch(Command::Pause).unwrap();
    wait_status(&r, PlaybackStatus::Paused);
    wait_for("the previous song paused", || r.audio.calls().last() == Some(&AudioCall::Pause));
    r.resolver.release("b");
    let l = wait_loads(&r, 2);
    assert!(!l[1].autoplay, "loaded paused");
}

#[test]
fn a_failed_lookup_silences_the_previous_song() {
    let r = rig("fail-silences");
    r.resolver.fail("b");
    r.engine.dispatch(Command::PlayTracks { tracks: tracks(&["a", "b"]), start_index: 0, origin_title: None }).unwrap();
    wait_status(&r, PlaybackStatus::Playing);
    r.engine.dispatch(Command::Next).unwrap();
    wait_for("error", || r.engine.snapshot().error.is_some());
    assert!(r.audio.calls().contains(&AudioCall::Stop), "a no longer plays: {:?}", r.audio.calls());
}

#[test]
fn a_failure_that_arrives_after_pause_does_not_skip() {
    let r = rig("pause-then-error");
    r.resolver.hold("bad1");
    r.resolver.fail("bad1");
    r.engine
        .dispatch(Command::PlayTracks { tracks: tracks(&["bad1", "good"]), start_index: 0, origin_title: None })
        .unwrap();
    wait_for("looked up", || r.resolver.calls_for("bad1") == 1);
    r.engine.dispatch(Command::Pause).unwrap();
    wait_status(&r, PlaybackStatus::Paused);
    r.resolver.release("bad1");
    wait_for("error", || r.engine.snapshot().error.is_some());
    std::thread::sleep(Duration::from_millis(2_000));
    assert_eq!(r.engine.snapshot().index, Some(0), "still on the paused track");
    assert!(r.audio.loads().is_empty(), "nothing started while paused");
}

#[test]
fn blocking_the_current_track_while_paused_stays_paused() {
    let r = rig("block-paused");
    r.engine
        .dispatch(Command::PlayTracks { tracks: tracks(&["a", "b", "c"]), start_index: 0, origin_title: None })
        .unwrap();
    wait_status(&r, PlaybackStatus::Playing);
    r.engine.dispatch(Command::Pause).unwrap();
    wait_status(&r, PlaybackStatus::Paused);
    let target = BlockTarget::Track { video_id: "a".into(), title: "Title a".into(), artist: String::new() };
    r.engine.dispatch(Command::Block { target }).unwrap();
    let l = wait_loads(&r, 2);
    assert_eq!(vid(&l[1]), "b");
    assert!(!l[1].autoplay, "the next track is loaded paused");
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(r.engine.snapshot().status, PlaybackStatus::Paused);
}

#[test]
fn repeat_one_announces_each_replay() {
    let r = rig("repeat-restart");
    let events = r.engine.subscribe();
    r.engine.dispatch(Command::SetRepeat { mode: RepeatMode::One }).unwrap();
    r.engine
        .dispatch(Command::PlayTracks { tracks: tracks(&["v1", "v2"]), start_index: 0, origin_title: None })
        .unwrap();
    let l = wait_loads(&r, 1);
    let item_id = r.engine.snapshot().current.map(|c| c.id).unwrap();
    r.audio.send(AudioEvent::EndOfTrack { key: l[0].key });
    wait_loads(&r, 2);
    let mut restarted = false;
    wait_for("track_restarted", || {
        restarted |= events.try_iter().any(
            |e| matches!(e, Event::TrackRestarted { item_id: id, ref video_id } if id == item_id && video_id.as_str() == "v1"),
        );
        restarted
    });
}
