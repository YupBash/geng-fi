//! Audio engine: disk-backed HTTP stream loader, symphonia decoding, resampling,
//! cpal/null output.
//!
//! The entry point is [`AudioEngine`], which implements
//! [`gengfi_model::service::AudioBackend`]:
//!
//! ```text
//! HTTP ranges -> [loader: sparse temp file] -> [decode: symphonia] -> [resample: rubato]
//!     -> [rtrb ring, <= buffer_ms] -> [output callback: gain, clamp] -> cpal / null
//! ```
//!
//! Lower-level pieces (loader, decoder, resampler, outputs) are public for tests
//! and tools.

pub mod config;
pub mod decode;
pub mod dsp;
pub mod engine;
pub mod loader;
pub mod output;
pub mod resample;
pub mod spectrum;
pub mod tags;
pub mod tempo;

pub use config::{AudioConfig, OutputKind, ResamplerQuality};
pub use engine::AudioEngine;
pub use loader::{AudioCache, LoaderContext, StreamLoader, StreamReader};
