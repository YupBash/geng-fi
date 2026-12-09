//! Shared wrapper around the audio engine so the daemon can read cache
//! statistics while the player engine owns the backend.

use gengfi_audio::AudioEngine;
use gengfi_model::diagnostics::{AudioDiagnostics, CacheStats};
use gengfi_model::service::{AudioBackend, AudioEvent, AudioStatus};
use gengfi_model::{LoadRequest, Result};
use parking_lot::Mutex;
use std::sync::Arc;

/// Cloneable [`AudioBackend`] forwarding to one [`AudioEngine`].
#[derive(Clone)]
pub struct SharedAudio(Arc<Mutex<AudioEngine>>);

impl SharedAudio {
    pub fn new(engine: AudioEngine) -> Self {
        Self(Arc::new(Mutex::new(engine)))
    }

    /// Statistics of the persistent audio cache, when enabled.
    pub fn cache_stats(&self) -> Option<CacheStats> {
        self.0.lock().cache_stats()
    }

    /// Levels of `bands` frequency bands of what is playing.
    pub fn spectrum(&self, bands: usize) -> Vec<f32> {
        self.0.lock().spectrum(bands)
    }
}

impl AudioBackend for SharedAudio {
    fn load(&mut self, request: LoadRequest) -> Result<()> {
        self.0.lock().load(request)
    }
    fn preload(&mut self, request: LoadRequest) {
        self.0.lock().preload(request)
    }
    fn play(&mut self) {
        self.0.lock().play()
    }
    fn pause(&mut self) {
        self.0.lock().pause()
    }
    fn stop(&mut self) {
        self.0.lock().stop()
    }
    fn seek(&mut self, position_ms: u64) {
        self.0.lock().seek(position_ms)
    }
    fn set_volume(&mut self, gain: f32) {
        self.0.lock().set_volume(gain)
    }
    fn set_duck(&mut self, factor: f32) {
        self.0.lock().set_duck(factor)
    }
    fn status(&self) -> AudioStatus {
        self.0.lock().status()
    }
    fn events(&self) -> crossbeam_channel::Receiver<AudioEvent> {
        self.0.lock().events()
    }
    fn set_effects(&mut self, effects: gengfi_model::AudioEffects) {
        self.0.lock().set_effects(effects);
    }

    fn cancel_preload(&mut self) {
        self.0.lock().cancel_preload();
    }

    fn diagnostics(&self) -> AudioDiagnostics {
        self.0.lock().diagnostics()
    }
}
