//! Audio engine configuration (the `[audio]` section of the daemon config).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Which output backend the engine uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputKind {
    /// The system audio device (cpal / WASAPI).
    #[default]
    Auto,
    /// No device: samples are consumed in real time and discarded (headless, tests).
    Null,
}

/// Resampling quality when the source rate differs from the device rate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResamplerQuality {
    /// Cubic polynomial interpolation: very cheap, slight aliasing.
    #[default]
    Fast,
    /// FFT-based synchronous resampler: best quality, still cheap for a fixed ratio.
    High,
}

/// Audio engine settings. Every field has a default so partial configs deserialize.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioConfig {
    /// Output backend (`auto` = system device, `null` = no device).
    pub output: OutputKind,
    /// Output device name substring (case-insensitive); `None` = system default.
    pub device: Option<String>,
    /// Size of the decoded-audio ring buffer between the decoder and the device.
    pub buffer_ms: u32,
    /// Size of each HTTP range request, in KiB.
    pub chunk_kib: u32,
    /// Directory of the persistent audio cache (the daemon sets `<cache>/audio`).
    /// `None` = no persistent cache; partial downloads go to the system temp dir.
    pub cache_dir: Option<PathBuf>,
    /// Maximum size of the persistent audio cache in MiB (0 disables the cache).
    pub cache_max_mb: u64,
    /// Release the output device after this many seconds paused/stopped.
    pub close_device_after_idle_secs: u64,
    /// Resampler quality.
    pub resampler: ResamplerQuality,
    /// Proxy of the YouTube requests (the daemon copies `[youtube] proxy`):
    /// a stream URL only works from the address that asked for it, so the
    /// audio goes the same way. `None`: the system's proxy variables, as for
    /// YouTube. Never serialized.
    #[serde(skip)]
    pub proxy: Option<String>,
    /// Test-only: the null output consumes samples as fast as possible instead
    /// of in real time. Never serialized.
    #[serde(skip)]
    #[doc(hidden)]
    pub null_fast: bool,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            output: OutputKind::Auto,
            device: None,
            buffer_ms: 400,
            chunk_kib: 512,
            cache_dir: None,
            cache_max_mb: 512,
            close_device_after_idle_secs: 30,
            resampler: ResamplerQuality::Fast,
            proxy: None,
            null_fast: false,
        }
    }
}

impl AudioConfig {
    /// Range request size in bytes (at least 16 KiB).
    pub fn chunk_bytes(&self) -> u64 {
        u64::from(self.chunk_kib.max(16)) * 1024
    }

    /// Ring buffer length in milliseconds, clamped to a sane range (50 ms..5 s).
    pub fn buffer_ms_clamped(&self) -> u32 {
        self.buffer_ms.clamp(50, 5_000)
    }

    /// Persistent cache budget in bytes; `None` when the cache is disabled.
    pub fn cache_max_bytes(&self) -> Option<u64> {
        match (&self.cache_dir, self.cache_max_mb) {
            (Some(_), mb) if mb > 0 => Some(mb.saturating_mul(1024 * 1024)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_partial_deserialize() {
        let c: AudioConfig = serde_json::from_str(r#"{"output":"null","buffer_ms":200}"#).unwrap();
        assert_eq!(c.output, OutputKind::Null);
        assert_eq!(c.buffer_ms, 200);
        assert_eq!(c.chunk_kib, 512);
        assert_eq!(c.resampler, ResamplerQuality::Fast);
        assert!(!c.null_fast);
        assert_eq!(c.cache_max_bytes(), None);
        let c = AudioConfig { cache_dir: Some("x".into()), ..Default::default() };
        assert_eq!(c.cache_max_bytes(), Some(512 * 1024 * 1024));
        let c = AudioConfig { cache_dir: Some("x".into()), cache_max_mb: 0, ..Default::default() };
        assert_eq!(c.cache_max_bytes(), None);
    }

    #[test]
    fn clamps() {
        let c = AudioConfig { buffer_ms: 1, chunk_kib: 1, ..Default::default() };
        assert_eq!(c.buffer_ms_clamped(), 50);
        assert_eq!(c.chunk_bytes(), 16 * 1024);
    }
}
