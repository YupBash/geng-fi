//! Test doubles for the engine: a scripted [`MockAudio`] backend (never opens a
//! device) and a [`MockResolver`] producing fake stream URLs.

use crossbeam_channel::{Receiver, Sender};
use gengfi_model::diagnostics::AudioDiagnostics;
use gengfi_model::service::{AudioBackend, AudioEvent, AudioState, AudioStatus, StreamResolver};
use gengfi_model::time::now_secs;
use gengfi_model::{
    AudioCodec, AudioSource, Container, GengfiError, LoadRequest, Result, StreamInfo, StreamPreferences, VideoId,
};
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// A call received by [`MockAudio`].
#[derive(Clone, Debug, PartialEq)]
pub enum AudioCall {
    Load(LoadRequest),
    Preload(LoadRequest),
    Play,
    Pause,
    Stop,
    Seek(u64),
    SetVolume(f32),
    SetDuck(f32),
    SetEffects(gengfi_model::AudioEffects),
    CancelPreload,
}

#[derive(Default)]
struct MockAudioState {
    calls: Vec<AudioCall>,
    status: AudioStatus,
}

/// Audio backend that records calls and, when `auto_events` is on, answers
/// loads/plays/pauses with the matching [`AudioEvent`]s like a real backend.
pub struct MockAudio {
    state: Arc<Mutex<MockAudioState>>,
    tx: Sender<AudioEvent>,
    rx: Receiver<AudioEvent>,
    auto_events: bool,
}

/// Test-side control of a [`MockAudio`] moved into the engine.
#[derive(Clone)]
pub struct MockAudioControl {
    state: Arc<Mutex<MockAudioState>>,
    tx: Sender<AudioEvent>,
}

impl MockAudio {
    /// New backend plus its control handle. With `auto_events`, `load` emits
    /// `Loaded` + `StateChanged(Playing|Paused)` and `play`/`pause` emit state changes.
    pub fn new(auto_events: bool) -> (MockAudio, MockAudioControl) {
        let (tx, rx) = crossbeam_channel::unbounded();
        let state = Arc::new(Mutex::new(MockAudioState::default()));
        let control = MockAudioControl { state: state.clone(), tx: tx.clone() };
        (MockAudio { state, tx, rx, auto_events }, control)
    }

    fn record(&self, call: AudioCall) {
        self.state.lock().calls.push(call);
    }

    fn set_state(&self, state: AudioState) {
        let key = {
            let mut s = self.state.lock();
            s.status.state = state;
            s.status.key
        };
        if self.auto_events
            && let Some(key) = key
        {
            let _ = self.tx.send(AudioEvent::StateChanged { key, state });
        }
    }
}

impl AudioBackend for MockAudio {
    fn load(&mut self, request: LoadRequest) -> Result<()> {
        let (key, autoplay, start) = (request.key, request.autoplay, request.start_ms);
        let duration = match &request.source {
            AudioSource::Stream(s) => s.duration_ms,
            AudioSource::File { .. } => None,
        };
        self.record(AudioCall::Load(request));
        {
            let mut s = self.state.lock();
            s.status = AudioStatus {
                key: Some(key),
                state: AudioState::Loading,
                position_ms: start,
                duration_ms: duration,
                ..Default::default()
            };
        }
        if self.auto_events {
            let _ = self.tx.send(AudioEvent::Loaded { key, duration_ms: duration });
        }
        self.set_state(if autoplay { AudioState::Playing } else { AudioState::Paused });
        Ok(())
    }

    fn preload(&mut self, request: LoadRequest) {
        let key = request.key;
        self.record(AudioCall::Preload(request));
        if self.auto_events {
            let _ = self.tx.send(AudioEvent::Preloaded { key });
        }
    }

    fn play(&mut self) {
        self.record(AudioCall::Play);
        self.set_state(AudioState::Playing);
    }

    fn pause(&mut self) {
        self.record(AudioCall::Pause);
        self.set_state(AudioState::Paused);
    }

    fn stop(&mut self) {
        self.record(AudioCall::Stop);
        let mut s = self.state.lock();
        s.status = AudioStatus::default();
    }

    fn seek(&mut self, position_ms: u64) {
        self.record(AudioCall::Seek(position_ms));
        let key = {
            let mut s = self.state.lock();
            s.status.position_ms = position_ms;
            s.status.key
        };
        if self.auto_events
            && let Some(key) = key
        {
            let _ = self.tx.send(AudioEvent::Position { key, position_ms });
        }
    }

    fn set_volume(&mut self, gain: f32) {
        self.record(AudioCall::SetVolume(gain));
    }
    fn set_duck(&mut self, factor: f32) {
        self.record(AudioCall::SetDuck(factor));
    }

    fn status(&self) -> AudioStatus {
        self.state.lock().status.clone()
    }

    fn events(&self) -> Receiver<AudioEvent> {
        self.rx.clone()
    }

    fn diagnostics(&self) -> AudioDiagnostics {
        AudioDiagnostics { device: Some("mock".into()), ..Default::default() }
    }

    fn set_effects(&mut self, effects: gengfi_model::AudioEffects) {
        self.record(AudioCall::SetEffects(effects));
    }

    fn cancel_preload(&mut self) {
        self.record(AudioCall::CancelPreload);
    }
}

impl MockAudioControl {
    /// Every call so far.
    pub fn calls(&self) -> Vec<AudioCall> {
        self.state.lock().calls.clone()
    }

    /// `load` requests so far.
    pub fn loads(&self) -> Vec<LoadRequest> {
        self.calls().into_iter().filter_map(|c| if let AudioCall::Load(r) = c { Some(r) } else { None }).collect()
    }

    /// `preload` requests so far.
    pub fn preloads(&self) -> Vec<LoadRequest> {
        self.calls().into_iter().filter_map(|c| if let AudioCall::Preload(r) = c { Some(r) } else { None }).collect()
    }

    pub fn last_load(&self) -> Option<LoadRequest> {
        self.loads().pop()
    }

    /// Key of the loaded source.
    pub fn current_key(&self) -> Option<u64> {
        self.state.lock().status.key
    }

    /// Injects an event as if produced by the audio engine.
    /// A `Position` event for the loaded key also updates `status()`.
    pub fn send(&self, event: AudioEvent) {
        if let AudioEvent::Position { key, position_ms } = &event {
            let mut s = self.state.lock();
            if s.status.key == Some(*key) {
                s.status.position_ms = *position_ms;
            }
        }
        let _ = self.tx.send(event);
    }

    /// Simulates a gapless / crossfade transition to the preloaded `to_key`.
    pub fn advance(&self, from_key: u64, to_key: u64, duration_ms: Option<u64>) {
        self.advance_unannounced(to_key, duration_ms);
        let _ = self.tx.send(AudioEvent::Advanced { from_key, to_key });
        let _ = self.tx.send(AudioEvent::Loaded { key: to_key, duration_ms });
        let _ = self.tx.send(AudioEvent::StateChanged { key: to_key, state: AudioState::Playing });
    }

    /// Like [`MockAudioControl::advance`], with the events lost: only
    /// `status()` shows that the backend plays `to_key` now.
    pub fn advance_unannounced(&self, to_key: u64, duration_ms: Option<u64>) {
        self.state.lock().status = AudioStatus {
            key: Some(to_key),
            state: AudioState::Playing,
            position_ms: 0,
            duration_ms,
            ..Default::default()
        };
    }

    /// Last effects sent to the backend.
    pub fn last_effects(&self) -> Option<gengfi_model::AudioEffects> {
        self.calls().into_iter().rev().find_map(|c| if let AudioCall::SetEffects(e) = c { Some(e) } else { None })
    }

    /// Sets the position reported by `status()`.
    pub fn set_position(&self, position_ms: u64) {
        self.state.lock().status.position_ms = position_ms;
    }
}

/// Video id of a load request's stream.
pub fn load_video_id(request: &LoadRequest) -> Option<&VideoId> {
    match &request.source {
        AudioSource::Stream(s) => Some(&s.video_id),
        AudioSource::File { .. } => None,
    }
}

/// Resolver returning fake AAC streams (valid for 6 hours, loudness +3 dB).
/// Ids in `failing` fail with `Unavailable`, ids in `panicking` panic, ids in
/// `held` wait until released and ids in `ending` get an address at its end.
/// While `offline` is set, every id fails with `Network`.
#[derive(Default)]
pub struct MockResolver {
    pub offline: std::sync::atomic::AtomicBool,
    pub failing: Mutex<HashSet<VideoId>>,
    pub panicking: Mutex<HashSet<VideoId>>,
    pub held: Mutex<HashSet<VideoId>>,
    pub ending: Mutex<HashSet<VideoId>>,
    /// The streams it was told the media server refuses.
    pub refused: Mutex<Vec<VideoId>>,
    calls: Mutex<HashMap<VideoId, u32>>,
}

impl MockResolver {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Number of `resolve` calls for `id`.
    pub fn calls_for(&self, id: &str) -> u32 {
        self.calls.lock().get(&VideoId::new(id)).copied().unwrap_or(0)
    }

    pub fn total_calls(&self) -> u32 {
        self.calls.lock().values().sum()
    }

    pub fn fail(&self, id: &str) {
        self.failing.lock().insert(VideoId::new(id));
    }

    /// Makes `resolve` panic for `id` (like a parser bug).
    pub fn panic_on(&self, id: &str) {
        self.panicking.lock().insert(VideoId::new(id));
    }

    /// Makes `resolve` for `id` wait until [`MockResolver::release`].
    pub fn hold(&self, id: &str) {
        self.held.lock().insert(VideoId::new(id));
    }

    pub fn release(&self, id: &str) {
        self.held.lock().remove(&VideoId::new(id));
    }
}

impl StreamResolver for MockResolver {
    fn name(&self) -> &str {
        "mock"
    }

    fn resolve(&self, id: &VideoId, _prefs: &StreamPreferences) -> Result<StreamInfo> {
        let n = {
            let mut calls = self.calls.lock();
            let n = calls.entry(id.clone()).or_insert(0);
            *n += 1;
            *n
        };
        while self.held.lock().contains(id) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        if self.offline.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(GengfiError::network("no route to host"));
        }
        if self.panicking.lock().contains(id) {
            panic!("mock resolver panic for {id}");
        }
        if self.failing.lock().contains(id) {
            return Err(GengfiError::unavailable(format!("{id} is unavailable")));
        }
        let lifetime = if self.ending.lock().contains(id) { 0 } else { 6 * 3600 };
        Ok(StreamInfo {
            video_id: id.clone(),
            url: format!("https://mock.invalid/{id}?n={n}"),
            codec: AudioCodec::Aac,
            container: Container::Mp4,
            mime_type: "audio/mp4; codecs=\"mp4a.40.2\"".into(),
            itag: Some(140),
            bitrate: Some(128_000),
            duration_ms: Some(200_000),
            sample_rate: Some(44_100),
            channels: Some(2),
            loudness_db: Some(3.0),
            expires_at: Some(now_secs() + lifetime),
            resolver: "mock".into(),
            ..Default::default()
        })
    }

    fn refused(&self, stream: &StreamInfo) {
        self.refused.lock().push(stream.video_id.clone());
    }
}
