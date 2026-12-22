//! YouTube sometimes hands out addresses whose media server sends the first
//! megabyte of a song, then answers HTTP 403 (see `docs/research/FINDINGS.md`).
//! The song must go on, and the next ones play, thanks to the other resolver:
//! the real player, audio engine (silent) and resolver chain, on a local server.

#[path = "../../gengfi-audio/tests/common/mod.rs"]
mod common;

use common::{ServerOptions, TestServer, null_config, stream_info, wav_sine};
use gengfi_audio::AudioEngine;
use gengfi_core::{Engine, EngineConfig};
use gengfi_model::paths::AppPaths;
use gengfi_model::service::StreamResolver;
use gengfi_model::{Command, Container, Event, PlaybackStatus, Result, StreamInfo, StreamPreferences, VideoId};
use gengfi_plugin::testing::{MockCatalog, sample_track};
use gengfi_ytm::ChainResolver;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

// See `live_offline.rs`.
#[cfg(all(windows, target_env = "gnu"))]
#[link(name = "kernel32")]
#[link(name = "ole32")]
#[link(name = "user32")]
#[link(name = "advapi32")]
#[link(name = "shell32")]
#[link(name = "oleaut32")]
unsafe extern "system" {}

const SECS: f32 = 2.0;

/// Gives every song the address of one server.
struct Fake {
    name: &'static str,
    server: TestServer,
    bytes: u64,
    asked: AtomicU32,
}

impl Fake {
    fn new(name: &'static str, options: ServerOptions) -> Arc<Self> {
        let song = wav_sine(44_100, 2, SECS, 440.0);
        let bytes = song.len() as u64;
        Arc::new(Self { name, server: TestServer::start(song, options), bytes, asked: AtomicU32::new(0) })
    }
}

impl StreamResolver for Fake {
    fn name(&self) -> &str {
        self.name
    }

    fn resolve(&self, id: &VideoId, _: &StreamPreferences) -> Result<StreamInfo> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        let stream = stream_info(id.as_str(), self.server.url("song.wav"), Container::Wav, Some(self.bytes));
        Ok(StreamInfo { resolver: self.name.into(), duration_ms: Some((SECS * 1000.0) as u64), ..stream })
    }
}

#[test]
fn songs_refused_halfway_go_on_from_the_other_resolver() {
    // Its server refuses everything after the first second or so.
    let refused = Fake::new("refused", ServerOptions { forbid_from: Some(150_000), ..Default::default() });
    let good = Fake::new("good", ServerOptions::default());
    let chain = Arc::new(ChainResolver::new(vec![refused.clone(), good.clone()]));
    let root = std::env::temp_dir().join(format!("gengfi-refused-stream-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let audio = AudioEngine::new(null_config(false, None)).expect("audio engine");
    let config = EngineConfig { restore_session: false, autoplay: false, ..Default::default() };
    let catalog = Arc::new(MockCatalog::default());
    let engine = Engine::spawn(config, catalog, chain, Box::new(audio), AppPaths::portable(root.clone()));

    let events = engine.subscribe();
    let songs = ["v1", "v2", "v3"];
    let tracks = songs.iter().map(|id| sample_track(id, id, "Artist")).collect();
    engine.dispatch(Command::PlayTracks { tracks, start_index: 0, origin_title: None }).unwrap();
    let mut furthest = [0; 3];
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let state = engine.snapshot();
        if let Some(i) = state.index {
            furthest[i] = furthest[i].max(state.position_ms);
        }
        if state.index == Some(2) && state.status == PlaybackStatus::Stopped {
            break;
        }
        assert!(Instant::now() < deadline, "{:?} at {furthest:?}", state.status);
        std::thread::sleep(Duration::from_millis(20));
    }
    let errors: Vec<_> = events.try_iter().filter(|e| matches!(e, Event::Error { .. })).collect();
    assert!(errors.is_empty(), "{errors:?}");
    // Each song was heard to its end...
    assert!(furthest.iter().all(|ms| *ms > 1_700), "{furthest:?}");
    // ... and only the first one had to find out.
    assert_eq!((refused.asked.load(Ordering::Relaxed), good.asked.load(Ordering::Relaxed)), (1, 3));
    engine.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}
