//! End-to-end engine tests: WAV over the test server -> loader -> decoder ->
//! resampler -> ring -> null output. Never opens a real device.

mod common;

use common::*;
use crossbeam_channel::Receiver;
use gengfi_audio::AudioEngine;
use gengfi_model::service::{AudioBackend, AudioEvent, AudioState};
use gengfi_model::{AudioSource, Container, ErrorKind, LoadRequest};
use std::time::{Duration, Instant};

/// Collects engine events and waits for specific ones.
struct Events {
    rx: Receiver<AudioEvent>,
    seen: Vec<AudioEvent>,
    /// `seen[i]` was already returned by `wait`.
    used: Vec<bool>,
}

impl Events {
    fn new(engine: &AudioEngine) -> Self {
        Self { rx: engine.events(), seen: Vec::new(), used: Vec::new() }
    }

    /// Returns the first not-yet-returned event matching `pred`, waiting for it.
    fn wait(&mut self, timeout: Duration, pred: impl Fn(&AudioEvent) -> bool) -> AudioEvent {
        if let Some(i) = (0..self.seen.len()).find(|&i| !self.used[i] && pred(&self.seen[i])) {
            self.used[i] = true;
            return self.seen[i].clone();
        }
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left) {
                Ok(ev) => {
                    let hit = pred(&ev);
                    self.seen.push(ev.clone());
                    self.used.push(hit);
                    if hit {
                        return ev;
                    }
                }
                Err(_) => panic!("timed out; events so far: {:#?}", self.seen),
            }
        }
    }

    fn drain(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            self.seen.push(ev);
            self.used.push(false);
        }
    }

    fn state(&mut self, key: u64, state: AudioState, timeout: Duration) {
        self.wait(timeout, |e| matches!(e, AudioEvent::StateChanged { key: k, state: s } if *k == key && *s == state));
    }
}

fn request(key: u64, url: String, len: usize, autoplay: bool) -> LoadRequest {
    request_id(key, &format!("wav{key}"), url, len, autoplay)
}

fn request_id(key: u64, id: &str, url: String, len: usize, autoplay: bool) -> LoadRequest {
    LoadRequest {
        key,
        source: AudioSource::Stream(stream_info(id, url, Container::Wav, Some(len as u64))),
        start_ms: 0,
        autoplay,
        gain_db: 0.0,
        auto_gain: false,
    }
}

const T: Duration = Duration::from_secs(15);

#[test]
fn plays_to_end_with_resampling_and_positions() {
    let wav = wav_sine(44_100, 2, 1.5, 440.0);
    let len = wav.len();
    let server = TestServer::start(wav, ServerOptions::default());
    // Real-time null output: position events are emitted while playing.
    let mut engine = AudioEngine::new(null_config(false, None)).unwrap();
    let mut ev = Events::new(&engine);
    engine.load(request(1, server.url("a.wav"), len, true)).unwrap();
    ev.state(1, AudioState::Loading, T);
    match ev.wait(T, |e| matches!(e, AudioEvent::Loaded { .. })) {
        AudioEvent::Loaded { key: 1, duration_ms: Some(d) } => assert!((1490..=1510).contains(&d), "duration {d}"),
        other => panic!("unexpected {other:?}"),
    }
    ev.state(1, AudioState::Playing, T);
    let diag = engine.diagnostics();
    assert!(diag.device_open);
    assert!(diag.resampling);
    assert_eq!((diag.device_sample_rate, diag.source_sample_rate), (48_000, Some(44_100)));
    assert_eq!(diag.codec.as_deref(), Some("pcm_s16le"));
    assert!(diag.buffer_capacity_ms >= 390);
    ev.wait(T, |e| matches!(e, AudioEvent::EndOfTrack { key: 1 }));
    ev.drain();
    let positions: Vec<u64> = ev
        .seen
        .iter()
        .filter_map(|e| match e {
            AudioEvent::Position { key: 1, position_ms } => Some(*position_ms),
            _ => None,
        })
        .collect();
    assert!(positions.len() >= 3, "positions {positions:?}");
    assert!(positions.windows(2).all(|w| w[0] <= w[1]), "positions not monotonic {positions:?}");
    assert!(positions.len() <= 8, "more than 4 Hz: {positions:?}");
    std::thread::sleep(Duration::from_millis(60));
    let status = engine.status();
    assert_eq!(status.state, AudioState::Ended);
    assert!((1450..=1520).contains(&status.position_ms), "end position {}", status.position_ms);
    assert_eq!(status.downloaded_bytes, len as u64);
    assert_eq!(engine.diagnostics().underruns, 0);
}

#[test]
fn seek_pause_resume_and_volume() {
    let wav = wav_sine(48_000, 1, 3.0, 220.0);
    let len = wav.len();
    let server = TestServer::start(wav, ServerOptions::default());
    let mut engine = AudioEngine::new(null_config(false, None)).unwrap();
    let mut ev = Events::new(&engine);
    engine.load(request(7, server.url("b.wav"), len, false)).unwrap();
    ev.wait(T, |e| matches!(e, AudioEvent::Loaded { key: 7, .. }));
    ev.state(7, AudioState::Paused, T);
    assert!(!engine.diagnostics().resampling);

    engine.seek(2_000);
    match ev.wait(T, |e| matches!(e, AudioEvent::Position { key: 7, .. })) {
        AudioEvent::Position { position_ms, .. } => {
            assert!((1_990..=2_010).contains(&position_ms), "seek -> {position_ms}")
        }
        _ => unreachable!(),
    }
    engine.set_volume(0.25);
    assert!((engine.volume() - 0.25).abs() < 1e-6);
    engine.play();
    ev.state(7, AudioState::Playing, T);
    std::thread::sleep(Duration::from_millis(300));
    engine.pause();
    ev.state(7, AudioState::Paused, T);
    std::thread::sleep(Duration::from_millis(400));
    let paused_at = engine.status().position_ms;
    assert!((2_150..=2_900).contains(&paused_at), "paused at {paused_at}");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(engine.status().position_ms, paused_at, "position moved while paused");
    engine.set_volume(1.0);
    engine.play();
    ev.state(7, AudioState::Playing, T);
    ev.wait(T, |e| matches!(e, AudioEvent::EndOfTrack { key: 7 }));
    assert_eq!(engine.status().state, AudioState::Ended);

    // Play after the end restarts from the beginning.
    engine.play();
    ev.state(7, AudioState::Playing, T);
    assert!(engine.status().position_ms < 1_000);
    engine.stop();
    ev.state(7, AudioState::Idle, T);
    assert_eq!(engine.status().key, None);
}

#[test]
fn fast_preload_then_instant_load() {
    let a = wav_sine(44_100, 2, 2.0, 330.0);
    let b = wav_sine(44_100, 2, 2.0, 550.0);
    let (la, lb) = (a.len(), b.len());
    let sa = TestServer::start(a, ServerOptions::default());
    let sb = TestServer::start(b, ServerOptions::default());
    let mut engine = AudioEngine::new(null_config(true, None)).unwrap();
    let mut ev = Events::new(&engine);
    engine.load(request(1, sa.url("a.wav"), la, true)).unwrap();
    ev.state(1, AudioState::Playing, T);
    engine.preload(request(2, sb.url("b.wav"), lb, true));
    ev.wait(T, |e| matches!(e, AudioEvent::Preloaded { key: 2 }));
    ev.wait(T, |e| matches!(e, AudioEvent::EndOfTrack { key: 1 }));
    let requests_before = sb.requests.load(std::sync::atomic::Ordering::Relaxed);
    let t0 = Instant::now();
    engine.load(request(2, sb.url("b.wav"), lb, true)).unwrap();
    ev.wait(T, |e| matches!(e, AudioEvent::Loaded { key: 2, .. }));
    let load_time = t0.elapsed();
    assert!(load_time < Duration::from_millis(200), "preloaded load took {load_time:?}");
    ev.wait(T, |e| matches!(e, AudioEvent::EndOfTrack { key: 2 }));
    // The preloaded download was reused (no second probe of the stream).
    let extra = sb.requests.load(std::sync::atomic::Ordering::Relaxed) - requests_before;
    assert!(extra <= 1, "{extra} extra requests");
}

#[test]
fn consecutive_gapless_transitions_are_reported_when_heard() {
    // Three 1.5 s tracks chained without a load in between (gapless, real time):
    // the second switch used to be reported about one track too late, the
    // position of the middle track running past its end meanwhile.
    let servers: Vec<(TestServer, usize)> = (0..3)
        .map(|i| {
            let wav = wav_sine(44_100, 2, 1.5, 330.0 + 110.0 * i as f32);
            let len = wav.len();
            (TestServer::start(wav, ServerOptions::default()), len)
        })
        .collect();
    let req = |key: u64| {
        let (server, len) = &servers[key as usize - 1];
        request(key, server.url(&format!("t{key}.wav")), *len, true)
    };
    let mut engine = AudioEngine::new(null_config(false, None)).unwrap();
    engine.set_effects(gengfi_model::AudioEffects { gapless: true, ..Default::default() });
    let mut ev = Events::new(&engine);
    engine.load(req(1)).unwrap();
    ev.state(1, AudioState::Playing, T);
    engine.preload(req(2));
    ev.wait(T, |e| matches!(e, AudioEvent::Preloaded { key: 2 }));
    ev.wait(T, |e| matches!(e, AudioEvent::Advanced { from_key: 1, to_key: 2 }));
    let second_started = Instant::now();
    engine.preload(req(3));
    ev.wait(T, |e| matches!(e, AudioEvent::Advanced { from_key: 2, to_key: 3 }));
    let second_played = second_started.elapsed();
    ev.wait(T, |e| matches!(e, AudioEvent::EndOfTrack { key: 3 }));
    let third_played = second_started.elapsed() - second_played;
    ev.drain();
    let late = |key: u64| {
        ev.seen
            .iter()
            .any(|e| matches!(e, AudioEvent::Position { key: k, position_ms } if *k == key && *position_ms > 1_600))
    };
    assert!(!late(2) && !late(3), "a position ran past the end of its track: {:#?}", ev.seen);
    for played in [second_played, third_played] {
        assert!(
            (Duration::from_millis(1_200)..Duration::from_millis(1_900)).contains(&played),
            "a 1.5 s track was current for {played:?}"
        );
    }
}

#[test]
fn seek_into_slow_stream_and_load_replaces_track() {
    let wav = wav_sine(44_100, 2, 6.0, 440.0);
    let len = wav.len();
    // ~5 MB/s: a seek to the end must jump the download there.
    let server = TestServer::start(wav, ServerOptions { slow: Some(Duration::from_millis(3)), ..Default::default() });
    let mut engine = AudioEngine::new(null_config(true, None)).unwrap();
    let mut ev = Events::new(&engine);
    engine.load(request(3, server.url("c.wav"), len, false)).unwrap();
    ev.wait(T, |e| matches!(e, AudioEvent::Loaded { key: 3, .. }));
    engine.seek(5_500);
    match ev.wait(T, |e| matches!(e, AudioEvent::Position { key: 3, .. })) {
        AudioEvent::Position { position_ms, .. } => assert!((5_490..=5_510).contains(&position_ms)),
        _ => unreachable!(),
    }
    engine.play();
    ev.wait(T, |e| matches!(e, AudioEvent::EndOfTrack { key: 3 }));

    // Loading another track while one is playing: stale events are keyed.
    engine.load(request(4, server.url("c.wav"), len, true)).unwrap();
    ev.state(4, AudioState::Playing, T);
    engine.load(request(5, server.url("c.wav"), len, true)).unwrap();
    ev.state(5, AudioState::Playing, T);
    ev.drain();
    assert!(!ev.seen.iter().any(|e| matches!(e, AudioEvent::EndOfTrack { key: 4 })));
}

#[test]
fn expired_stream_reports_error_with_position() {
    let wav = wav_sine(44_100, 2, 4.0, 440.0);
    let len = wav.len();
    let server = TestServer::start(wav, ServerOptions { forbid_from: Some(200_000), ..Default::default() });
    let mut engine = AudioEngine::new(null_config(true, None)).unwrap();
    let mut ev = Events::new(&engine);
    engine.load(request(9, server.url("d.wav"), len, true)).unwrap();
    match ev.wait(T, |e| matches!(e, AudioEvent::Error { .. })) {
        AudioEvent::Error { key, error, position_ms } => {
            assert_eq!(key, 9);
            assert_eq!(error.kind, ErrorKind::StreamExpired);
            // Requests start every 64 KiB: the last allowed one ends at 256 KiB (~1.49 s).
            assert!(position_ms <= 1_600, "position {position_ms}");
        }
        _ => unreachable!(),
    }
    ev.state(9, AudioState::Error, T);
}

#[test]
fn device_is_released_after_idle() {
    let wav = wav_sine(48_000, 2, 0.5, 440.0);
    let len = wav.len();
    let server = TestServer::start(wav, ServerOptions::default());
    let mut engine = AudioEngine::new(null_config(true, None)).unwrap();
    assert!(!engine.diagnostics().device_open, "device opened before play");
    let mut ev = Events::new(&engine);
    engine.load(request(11, server.url("e.wav"), len, true)).unwrap();
    ev.wait(T, |e| matches!(e, AudioEvent::EndOfTrack { key: 11 }));
    assert!(engine.diagnostics().device_open);
    // close_device_after_idle_secs = 1 in the test config.
    let deadline = Instant::now() + Duration::from_secs(5);
    while engine.diagnostics().device_open && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!engine.diagnostics().device_open, "device still open after idle timeout");
}

#[test]
fn local_file_source_and_cache_hit() {
    let dir = temp_dir("pipeline-cache");
    let wav = wav_sine(44_100, 2, 0.5, 440.0);
    let len = wav.len();
    let file = dir.join("local.wav");
    std::fs::write(&file, &wav).unwrap();
    let mut engine = AudioEngine::new(null_config(true, Some(dir.join("audio")))).unwrap();
    let mut ev = Events::new(&engine);
    engine
        .load(LoadRequest {
            key: 1,
            source: AudioSource::File { path: file },
            start_ms: 0,
            autoplay: true,
            gain_db: -6.0,
            auto_gain: false,
        })
        .unwrap();
    ev.wait(T, |e| matches!(e, AudioEvent::EndOfTrack { key: 1 }));

    // Stream played once -> cached -> second play makes no request.
    let server = TestServer::start(wav, ServerOptions::default());
    engine.load(request_id(2, "same", server.url("f.wav"), len, true)).unwrap();
    ev.wait(T, |e| matches!(e, AudioEvent::EndOfTrack { key: 2 }));
    let deadline = Instant::now() + Duration::from_secs(5);
    while engine.cache_stats().map_or(0, |s| s.entries) == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let before = server.requests.load(std::sync::atomic::Ordering::Relaxed);
    engine.load(request_id(3, "same", server.url("f.wav"), len, true)).unwrap();
    ev.wait(T, |e| matches!(e, AudioEvent::EndOfTrack { key: 3 }));
    assert_eq!(server.requests.load(std::sync::atomic::Ordering::Relaxed), before);
    assert!(engine.cache_stats().is_some_and(|s| s.hits >= 1));
    drop(engine);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn start_position_and_seek_while_loading() {
    let wav = wav_sine(44_100, 2, 2.0, 440.0);
    let len = wav.len();
    let server = TestServer::start(wav, ServerOptions { slow: Some(Duration::from_millis(5)), ..Default::default() });
    let mut engine = AudioEngine::new(null_config(true, None)).unwrap();
    let mut ev = Events::new(&engine);
    let mut req = request(21, server.url("g.wav"), len, true);
    req.start_ms = 1_500;
    engine.load(req).unwrap();
    match ev.wait(T, |e| matches!(e, AudioEvent::Position { key: 21, .. })) {
        AudioEvent::Position { position_ms, .. } => {
            assert!((1_490..=1_510).contains(&position_ms), "start at {position_ms}")
        }
        _ => unreachable!(),
    }
    ev.wait(T, |e| matches!(e, AudioEvent::EndOfTrack { key: 21 }));

    // A seek to 0 issued before the source is probed must not leave the engine buffering.
    engine.load(request(22, server.url("g.wav"), len, true)).unwrap();
    engine.seek(0);
    ev.wait(T, |e| matches!(e, AudioEvent::EndOfTrack { key: 22 }));
}
