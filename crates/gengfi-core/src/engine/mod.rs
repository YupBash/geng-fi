//! The player engine: a dedicated thread owning the audio backend, driven by
//! [`Command`]s and audio events, publishing [`Event`]s on an [`EventBus`].
//!
//! ```text
//!  EngineHandle::dispatch ──► command channel ──┐
//!  AudioBackend::events() ──────────────────────┼─► engine thread ──► EventBus
//!  worker pool results (catalog, resolver) ─────┤        │
//!  250 ms tick ─────────────────────────────────┘        └─► shared snapshot / queue
//! ```
//!
//! Blocking backend calls run on a small worker pool so the engine loop never
//! waits on the network.

mod fetch;
mod runner;
mod worker;

pub(crate) use worker::panic_message;

use crate::bus::{EventBus, SharedSnapshot, Subscription};
use crate::config::EngineConfig;
use crate::queue::Queue;
use crossbeam_channel::{Receiver, Sender, TrySendError};
use gengfi_model::diagnostics::AudioDiagnostics;
use gengfi_model::paths::AppPaths;
use gengfi_model::service::{AudioBackend, Catalog, StreamResolver};
use gengfi_model::{Blocklist, Command, Event, GengfiError, PlayerSnapshot, QueueSnapshot, Result};
use parking_lot::{Mutex, RwLock};
use runner::{Runner, RunnerParts};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{JoinHandle, ThreadId};
use std::time::Duration;

/// Capacity of the command channel.
const COMMAND_CAPACITY: usize = 1024;

/// Messages to the engine thread.
pub(crate) enum Msg {
    Command(Command),
    Shutdown,
}

/// State shared between the engine thread and its handles.
pub(crate) struct Shared {
    pub snapshot: SharedSnapshot,
    pub queue: Arc<Mutex<Queue>>,
    pub bus: Arc<EventBus>,
    pub audio_diagnostics: Mutex<AudioDiagnostics>,
    /// Copy of the engine's blocklist (read by API handlers).
    pub blocklist: Mutex<Blocklist>,
}

struct Inner {
    tx: Sender<Msg>,
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
    thread_id: Option<ThreadId>,
    stopped: AtomicBool,
}

/// Entry point of the engine.
pub struct Engine;

impl Engine {
    /// Spawns the engine thread. The previous session is restored (paused) when
    /// `config.restore_session` is set.
    pub fn spawn(
        config: EngineConfig,
        catalog: Arc<dyn Catalog>,
        resolver: Arc<dyn StreamResolver>,
        audio: Box<dyn AudioBackend>,
        paths: AppPaths,
    ) -> EngineHandle {
        let snapshot: SharedSnapshot = Arc::new(RwLock::new(PlayerSnapshot::default()));
        let shared = Arc::new(Shared {
            bus: Arc::new(EventBus::new(snapshot.clone())),
            snapshot,
            queue: Arc::new(Mutex::new(Queue::new(config.max_queue_len))),
            audio_diagnostics: Mutex::new(AudioDiagnostics::default()),
            blocklist: Mutex::new(Blocklist::default()),
        });
        let (tx, rx): (Sender<Msg>, Receiver<Msg>) = crossbeam_channel::bounded(COMMAND_CAPACITY);
        let parts = RunnerParts {
            config,
            catalog,
            resolver,
            audio,
            session_path: paths.session_file(),
            data_dir: paths.data_dir.clone(),
            shared: shared.clone(),
            commands: rx,
        };
        // Built on the caller thread so the restored state is visible as soon as
        // `spawn` returns.
        let runner = Runner::new(parts);
        let spawned = std::thread::Builder::new().name("gengfi-engine".into()).spawn(move || runner.run());
        let (thread, thread_id, stopped) = match spawned {
            Ok(h) => {
                let id = h.thread().id();
                (Some(h), Some(id), false)
            }
            Err(e) => {
                tracing::error!("cannot spawn the engine thread: {e}");
                (None, None, true)
            }
        };
        EngineHandle {
            inner: Arc::new(Inner {
                tx,
                shared,
                thread: Mutex::new(thread),
                thread_id,
                stopped: AtomicBool::new(stopped),
            }),
        }
    }
}

/// Cheap, cloneable handle to the engine. Dropping every handle also stops the
/// engine (after saving the session).
#[derive(Clone)]
pub struct EngineHandle {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for EngineHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineHandle").field("stopped", &self.inner.stopped.load(Ordering::Relaxed)).finish()
    }
}

impl EngineHandle {
    /// Validates `command` synchronously and queues it for execution.
    /// Asynchronous failures are reported as [`Event::Error`].
    ///
    /// `Overlay` and `ShowWindow` are accepted and ignored (the daemon routes
    /// them); `Shutdown` performs [`EngineHandle::shutdown`].
    pub fn dispatch(&self, command: Command) -> Result<()> {
        match &command {
            Command::Overlay(_) | Command::ShowWindow => return Ok(()),
            Command::Shutdown => {
                self.shutdown();
                return Ok(());
            }
            _ => {}
        }
        self.validate(&command)?;
        if self.inner.stopped.load(Ordering::Acquire) {
            return Err(GengfiError::internal("the player engine is stopped"));
        }
        match self.inner.tx.try_send(Msg::Command(command)) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(GengfiError::internal("the player engine is busy")),
            Err(TrySendError::Disconnected(_)) => Err(GengfiError::internal("the player engine is stopped")),
        }
    }

    fn validate(&self, command: &Command) -> Result<()> {
        let invalid = |m: &str| Err(GengfiError::invalid(m));
        match command {
            Command::PlayTracks { tracks, start_index, .. } => {
                if tracks.is_empty() {
                    return invalid("no tracks to play");
                }
                if *start_index >= tracks.len() {
                    return invalid("start_index out of range");
                }
                if tracks.iter().any(|t| t.video_id.is_empty()) {
                    return invalid("track without video id");
                }
            }
            Command::Enqueue { tracks, .. } => {
                if tracks.is_empty() {
                    return invalid("no tracks to enqueue");
                }
                if tracks.iter().any(|t| t.video_id.is_empty()) {
                    return invalid("track without video id");
                }
            }
            Command::PlayPlaylist { playlist_id, .. } if playlist_id.is_empty() => {
                return invalid("empty playlist id");
            }
            Command::PlayAlbum { album_id, .. } if album_id.is_empty() => {
                return invalid("empty album id");
            }
            Command::PlayArtist { artist_id, .. } if artist_id.is_empty() => {
                return invalid("empty artist id");
            }
            Command::PlayVideo { video_id } | Command::StartRadio { video_id } if video_id.is_empty() => {
                return invalid("empty video id");
            }
            Command::Rate { video_id: Some(id), .. } if id.is_empty() => return invalid("empty video id"),
            Command::SetSleepTimer { minutes: Some(m), .. } if *m > 24 * 60 => {
                return invalid("sleep timer longer than 24 hours");
            }
            Command::SetDuck { percent } if *percent > 100 => return invalid("duck level above 100 %"),
            Command::SetEqOverride { preset: Some(p) } if gengfi_model::settings::eq_preset(p).is_none() => {
                return invalid("unknown equalizer preset");
            }
            Command::RemoveFromQueue { item_id }
            | Command::MoveInQueue { item_id, .. }
            | Command::PlayQueueItem { item_id }
                if !self.inner.shared.queue.lock().contains(*item_id) =>
            {
                return Err(GengfiError::not_found(format!("queue item {item_id}")));
            }
            Command::Rate { video_id: None, .. } | Command::ToggleLikeCurrent
                if self.inner.shared.snapshot.read().current.is_none() =>
            {
                return invalid("nothing is playing");
            }
            _ => {}
        }
        Ok(())
    }

    /// Latest player state (updated by the engine thread).
    pub fn snapshot(&self) -> PlayerSnapshot {
        self.inner.shared.snapshot.read().clone()
    }

    /// Full queue listing in playback order.
    pub fn queue(&self) -> QueueSnapshot {
        let repeat = self.inner.shared.snapshot.read().repeat;
        self.inner.shared.queue.lock().snapshot(repeat)
    }

    /// New event subscription; the first event is [`Event::Snapshot`].
    pub fn subscribe(&self) -> Receiver<Event> {
        self.inner.shared.bus.subscribe()
    }

    /// Subscription with its own drop counter (used by the extension host).
    pub fn subscribe_counted(&self) -> Subscription {
        self.inner.shared.bus.subscribe_counted()
    }

    /// Broadcasts an event to every subscriber.
    pub fn emit(&self, event: Event) {
        self.inner.shared.bus.publish(event);
    }

    /// The event bus (subscriber count, drop statistics).
    pub fn bus(&self) -> &EventBus {
        &self.inner.shared.bus
    }

    /// Blocked artists and tracks.
    pub fn blocklist(&self) -> Blocklist {
        self.inner.shared.blocklist.lock().clone()
    }

    /// Audio diagnostics, refreshed by the engine about once per second.
    pub fn audio_diagnostics(&self) -> AudioDiagnostics {
        self.inner.shared.audio_diagnostics.lock().clone()
    }

    /// `true` once the engine thread was asked to stop (or never started).
    pub fn is_stopped(&self) -> bool {
        self.inner.stopped.load(Ordering::Acquire)
    }

    /// Stops audio, saves the session, broadcasts [`Event::Shutdown`] and joins
    /// the engine thread. Idempotent.
    pub fn shutdown(&self) {
        if self.inner.stopped.swap(true, Ordering::AcqRel) {
            return;
        }
        let _ = self.inner.tx.send_timeout(Msg::Shutdown, Duration::from_secs(2));
        if Some(std::thread::current().id()) == self.inner.thread_id {
            return; // called from the engine thread itself: cannot join
        }
        if let Some(handle) = self.inner.thread.lock().take()
            && handle.join().is_err()
        {
            tracing::error!("the engine thread panicked during shutdown");
        }
    }
}

#[cfg(test)]
mod tests;
