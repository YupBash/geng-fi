//! # gengfi-core
//!
//! The player engine of the Geng-fi daemon, built only on the contracts of
//! `gengfi-model` and `gengfi-plugin`:
//!
//! * [`config::EngineConfig`]: engine tunables,
//! * [`bus::EventBus`]: non-blocking event broadcast,
//! * [`queue::Queue`]: play queue with stable ids, shuffle and repeat,
//! * [`engine::Engine`]: the state machine driving an [`gengfi_model::service::AudioBackend`],
//! * [`session::Session`]: queue/position persistence,
//! * [`extensions::ExtensionHost`]: runs extensions on isolated threads,
//! * [`artwork::ArtworkCache`]: disk-cached thumbnail fetching,
//! * [`testing`]: mock audio backend and stream resolver.

pub mod artwork;
pub mod bus;
pub mod config;
pub mod engine;
pub mod extensions;
pub mod local;
pub mod lyrics;
pub mod netease;
pub mod offline;
pub mod queue;
pub mod romaji;
pub mod segments;
pub mod session;
pub mod stats;
pub mod store;
pub mod stream_cache;
pub mod testing;
pub mod translate;

pub use artwork::{ArtworkCache, ArtworkConfig};
pub use bus::{EventBus, Subscription};
pub use config::EngineConfig;
pub use engine::{Engine, EngineHandle};
pub use extensions::ExtensionHost;
pub use offline::OfflineResolver;
pub use queue::Queue;
pub use stats::{Recorder as StatsRecorder, StatsStore};
