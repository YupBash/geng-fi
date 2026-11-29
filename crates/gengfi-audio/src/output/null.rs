//! Output without a device: a thread consumes the ring at the device rate (or
//! as fast as possible in the test-only fast mode) and discards the samples.

use super::render::{RenderShared, Renderer};
use super::{AudioOutput, OutputEvent, OutputFormat};
use gengfi_model::{GengfiError, Result};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(10);
const MAX_FRAMES_PER_RENDER: usize = 1024;
const STACK: usize = 128 * 1024;

/// A device-less output (headless daemons, tests).
#[derive(Debug)]
pub struct NullOutput {
    shared: Arc<RenderShared>,
    format: OutputFormat,
    fast: bool,
    worker: Option<(JoinHandle<()>, Arc<AtomicBool>)>,
}

impl NullOutput {
    /// `fast` consumes samples as fast as the decoder produces them (tests).
    pub fn new(shared: Arc<RenderShared>, format: OutputFormat, fast: bool) -> Self {
        Self { shared, format, fast, worker: None }
    }
}

impl AudioOutput for NullOutput {
    fn format(&self) -> OutputFormat {
        self.format
    }

    fn device_name(&self) -> Option<String> {
        Some(if self.fast { "null (fast)" } else { "null" }.into())
    }

    fn start(&mut self) -> Result<()> {
        if self.worker.is_none() {
            let stop = Arc::new(AtomicBool::new(false));
            let (shared, stop2, format, fast) = (self.shared.clone(), stop.clone(), self.format, self.fast);
            let handle = std::thread::Builder::new()
                .name("gengfi-audio-null".into())
                .stack_size(STACK)
                .spawn(move || run(&shared, &stop2, format, fast))
                .map_err(|e| GengfiError::audio(format!("cannot start null output: {e}")))?;
            self.worker = Some((handle, stop));
        }
        self.shared.set_playing(true);
        Ok(())
    }

    fn pause(&mut self) {
        self.shared.set_playing(false);
    }

    fn close(&mut self) {
        self.shared.set_playing(false);
        if let Some((handle, stop)) = self.worker.take() {
            stop.store(true, Ordering::Relaxed);
            let _ = handle.join();
        }
    }

    fn is_open(&self) -> bool {
        self.worker.is_some()
    }

    fn poll_event(&mut self) -> Option<OutputEvent> {
        None
    }
}

impl Drop for NullOutput {
    fn drop(&mut self) {
        self.close();
    }
}

fn run(shared: &RenderShared, stop: &AtomicBool, format: OutputFormat, fast: bool) {
    let channels = usize::from(format.channels.max(1));
    let mut scratch = vec![0.0f32; MAX_FRAMES_PER_RENDER * channels];
    let mut renderer = Renderer::new();
    let start = Instant::now();
    let mut rendered: u64 = 0;
    while !stop.load(Ordering::Relaxed) {
        if fast {
            let n = renderer.render(shared, &mut scratch, channels, 0.0, |s| s);
            if n == 0 {
                std::thread::sleep(Duration::from_millis(1));
            } else {
                std::thread::yield_now();
            }
            continue;
        }
        std::thread::sleep(TICK);
        let due = (start.elapsed().as_secs_f64() * f64::from(format.sample_rate)) as u64;
        while rendered < due {
            let frames = usize::try_from(due - rendered).unwrap_or(MAX_FRAMES_PER_RENDER).min(MAX_FRAMES_PER_RENDER);
            renderer.render(shared, &mut scratch[..frames * channels], channels, 0.0, |s| s);
            rendered += frames as u64;
        }
    }
}
