//! Audio outputs: the system device (cpal) and a null sink.
//!
//! Both pull samples from the shared ring through [`render::Renderer`], so the
//! decoder side never knows which output is active.

mod cpal_out;
mod null;
pub mod render;

pub use cpal_out::{CpalOutput, OutputChoice, OutputSort, choose_output, chosen_output, outputs};
pub use null::NullOutput;
pub use render::{RenderShared, Renderer};

use crate::config::{AudioConfig, OutputKind};
use gengfi_model::Result;
use std::sync::Arc;

/// Sample format the device consumes (the ring is produced at this rate).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputFormat {
    pub sample_rate: u32,
    pub channels: u16,
}

impl Default for OutputFormat {
    fn default() -> Self {
        Self { sample_rate: 48_000, channels: 2 }
    }
}

/// Something the control thread must react to.
#[derive(Clone, Debug, PartialEq)]
pub enum OutputEvent {
    /// The output moved to another device (or was rerouted by the OS). When
    /// `format` differs from the previous one the pipeline must be rebuilt.
    DeviceChanged { name: String, format: OutputFormat },
    /// The device failed and could not be reopened.
    Failed(String),
}

/// A sink for the render ring.
pub trait AudioOutput: Send {
    /// Format the device uses (known before the device is opened).
    fn format(&self) -> OutputFormat;
    /// Human-readable device name.
    fn device_name(&self) -> Option<String>;
    /// Opens the device if needed and starts consuming (with a fade-in).
    fn start(&mut self) -> Result<()>;
    /// Fades out and outputs silence; the device stays open.
    fn pause(&mut self);
    /// Releases the device.
    fn close(&mut self);
    /// `true` while the device stream is open.
    fn is_open(&self) -> bool;
    /// Handles asynchronous device notifications (called periodically by the
    /// control thread; may reopen the device).
    fn poll_event(&mut self) -> Option<OutputEvent>;
}

/// Creates the output selected by `config`. The cpal output only queries the
/// device format here; the stream is opened lazily by [`AudioOutput::start`].
pub fn create_output(config: &AudioConfig, shared: Arc<RenderShared>) -> Box<dyn AudioOutput> {
    match config.output {
        OutputKind::Null => Box::new(NullOutput::new(shared, OutputFormat::default(), config.null_fast)),
        OutputKind::Auto => Box::new(CpalOutput::new(shared, config.device.clone())),
    }
}
