//! [`AudioEngine`]: the [`AudioBackend`] implementation.
//!
//! Threads (all named, small stacks):
//! * `gengfi-audio-ctl`: commands, state machine, events, device lifecycle;
//! * `gengfi-audio-dec`: loader/decoder/resampler of the current source, fills the ring;
//! * `gengfi-audio-pre`: short-lived, probes a preloaded source;
//! * `gengfi-audio-dl`: one per downloading source (range requests to disk);
//! * the output thread (cpal's WASAPI thread, or `gengfi-audio-null`).

mod control;
mod decoder;
mod source;

use crate::config::AudioConfig;
use crate::loader::{AudioCache, LoadProgress, LoaderContext};
use crate::output::{OutputFormat, RenderShared};
use crossbeam_channel::{Receiver, Sender};
use gengfi_model::diagnostics::{AudioDiagnostics, CacheStats};
use gengfi_model::service::{AudioBackend, AudioEvent, AudioStatus};
use gengfi_model::{AudioEffects, GengfiError, LoadRequest, Result};
use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::thread::JoinHandle;

/// Capacity of the public event channel (events are dropped when the
/// consumer stops reading, so memory stays bounded).
const EVENT_CAPACITY: usize = 512;
const CONTROL_STACK: usize = 256 * 1024;
const DECODER_STACK: usize = 1024 * 1024;

/// Commands from the API handle to the control thread.
#[derive(Debug)]
enum CtlCmd {
    Load(LoadRequest),
    Preload(LoadRequest),
    Play,
    Pause,
    Stop,
    Seek(u64),
    CancelPreload,
    Effects(AudioEffects),
    Shutdown,
}

/// Commands from the control thread to the decoder thread.
#[derive(Debug)]
enum DecCmd {
    Load(LoadRequest),
    Preload(LoadRequest),
    Seek {
        key: u64,
        position_ms: u64,
    },
    Stop,
    /// The device format changed: rebuild the ring and resampler.
    Reconfigure(OutputFormat),
    CancelPreload,
    Effects(AudioEffects),
    Shutdown,
}

/// Reports from the decoder thread.
#[derive(Debug)]
enum DecEvent {
    Loaded {
        key: u64,
        duration_ms: Option<u64>,
        source_rate: u32,
        codec: String,
        progress: LoadProgress,
        cached: bool,
    },
    Seeked {
        key: u64,
        position_ms: u64,
    },
    /// The decoder pushed the last samples (the ring still has to drain).
    Ended {
        key: u64,
    },
    Failed {
        key: u64,
        error: GengfiError,
        position_ms: u64,
    },
    Preloaded {
        key: u64,
    },
    Tempo {
        key: u64,
        tempo: gengfi_model::Tempo,
    },
    /// The decoder moved on to the preloaded `to` (gapless or crossfade); the
    /// output reaches it at the ring boundary (`RenderShared::take_advanced`).
    Advancing {
        from: u64,
        to: u64,
    },
}

/// Diagnostics fields owned by the control thread.
#[derive(Debug, Default)]
struct DiagInfo {
    device: Option<String>,
    format: OutputFormat,
    source_rate: Option<u32>,
    codec: Option<String>,
    device_open: bool,
    progress: Option<LoadProgress>,
}

/// State shared between the handle and the control thread.
#[derive(Debug, Default)]
struct EngineShared {
    status: Mutex<AudioStatus>,
    diag: Mutex<DiagInfo>,
}

/// The audio engine. Cheap to call from any thread: every method only sends a
/// message or reads shared state.
pub struct AudioEngine {
    cmd: Sender<CtlCmd>,
    events: Receiver<AudioEvent>,
    render: Arc<RenderShared>,
    shared: Arc<EngineShared>,
    cache: Option<Arc<AudioCache>>,
    control: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for AudioEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioEngine").finish_non_exhaustive()
    }
}

impl AudioEngine {
    /// Starts the engine threads. The output device is only queried here; it
    /// is opened on the first `play` and released after
    /// `close_device_after_idle_secs` without playback.
    pub fn new(config: AudioConfig) -> Result<Self> {
        let ctx = LoaderContext::new(&config);
        let cache = ctx.cache().cloned();
        let render = Arc::new(RenderShared::new());
        let shared = Arc::new(EngineShared::default());
        let (cmd_tx, cmd_rx) = crossbeam_channel::unbounded();
        let (ev_tx, ev_rx) = crossbeam_channel::bounded(EVENT_CAPACITY);
        let (init_tx, init_rx) = crossbeam_channel::bounded::<Result<()>>(1);
        let (render2, shared2) = (render.clone(), shared.clone());
        let control = std::thread::Builder::new()
            .name("gengfi-audio-ctl".into())
            .stack_size(CONTROL_STACK)
            .spawn(move || {
                let started = control::Control::start(config, ctx, render2, shared2, cmd_rx, ev_tx);
                match started {
                    Ok(control) => {
                        let _ = init_tx.send(Ok(()));
                        control.run();
                    }
                    Err(e) => {
                        let _ = init_tx.send(Err(e));
                    }
                }
            })
            .map_err(|e| GengfiError::audio(format!("cannot spawn audio control thread: {e}")))?;
        match init_rx.recv() {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                let _ = control.join();
                return Err(e);
            }
            Err(_) => {
                let _ = control.join();
                return Err(GengfiError::internal("audio control thread died during start-up"));
            }
        }
        Ok(Self { cmd: cmd_tx, events: ev_rx, render, shared, cache, control: Some(control) })
    }

    /// Levels of `bands` frequency bands of what is playing (visualizer).
    pub fn spectrum(&self, bands: usize) -> Vec<f32> {
        self.render.spectrum(bands)
    }

    /// Statistics of the persistent audio cache, when enabled.
    pub fn cache_stats(&self) -> Option<CacheStats> {
        self.cache.as_ref().map(|c| c.stats())
    }

    /// Current linear volume.
    pub fn volume(&self) -> f32 {
        self.render.volume()
    }

    fn send(&self, cmd: CtlCmd) {
        let _ = self.cmd.send(cmd);
    }
}

impl AudioBackend for AudioEngine {
    fn load(&mut self, request: LoadRequest) -> Result<()> {
        if let gengfi_model::AudioSource::Stream(info) = &request.source
            && info.url.is_empty()
            && info.local_path.is_none()
        {
            return Err(GengfiError::invalid("stream has no URL"));
        }
        self.send(CtlCmd::Load(request));
        Ok(())
    }

    fn preload(&mut self, request: LoadRequest) {
        self.send(CtlCmd::Preload(request));
    }

    fn play(&mut self) {
        self.send(CtlCmd::Play);
    }

    fn pause(&mut self) {
        self.send(CtlCmd::Pause);
    }

    fn stop(&mut self) {
        self.send(CtlCmd::Stop);
    }

    fn seek(&mut self, position_ms: u64) {
        self.send(CtlCmd::Seek(position_ms));
    }

    fn set_volume(&mut self, gain: f32) {
        self.render.set_volume(gain);
    }

    fn set_duck(&mut self, factor: f32) {
        self.render.set_duck(factor);
    }

    fn set_effects(&mut self, effects: AudioEffects) {
        self.send(CtlCmd::Effects(effects));
    }

    fn cancel_preload(&mut self) {
        self.send(CtlCmd::CancelPreload);
    }

    fn status(&self) -> AudioStatus {
        let mut status = self.shared.status.lock().clone();
        if let Some(p) = &self.shared.diag.lock().progress {
            status.downloaded_bytes = p.downloaded_bytes();
            status.total_bytes = p.total_bytes();
        }
        status
    }

    fn events(&self) -> Receiver<AudioEvent> {
        self.events.clone()
    }

    fn diagnostics(&self) -> AudioDiagnostics {
        let diag = self.shared.diag.lock();
        let (buffer_ms, buffer_capacity_ms) = self.render.buffer_ms();
        AudioDiagnostics {
            device: diag.device.clone(),
            device_sample_rate: diag.format.sample_rate,
            device_channels: diag.format.channels,
            source_sample_rate: diag.source_rate,
            codec: diag.codec.clone(),
            buffer_ms,
            buffer_capacity_ms,
            underruns: self.render.underruns(),
            stream_downloaded_bytes: diag.progress.as_ref().map_or(0, |p| p.downloaded_bytes()),
            stream_total_bytes: diag.progress.as_ref().and_then(|p| p.total_bytes()),
            device_open: diag.device_open,
            resampling: diag.source_rate.is_some_and(|r| r != diag.format.sample_rate),
        }
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        self.send(CtlCmd::Shutdown);
        if let Some(handle) = self.control.take() {
            let _ = handle.join();
        }
    }
}

/// Interrupt flag shared by the control thread (raises it) and the decoder
/// thread (blocked reads watch it).
fn new_interrupt() -> Arc<AtomicUsize> {
    Arc::new(AtomicUsize::new(0))
}
