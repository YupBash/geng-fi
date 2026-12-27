//! The sound's spectrum for the player's bars: asked of the engine ~30 times
//! a second by one thread, and only while the player is on screen.

use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const BANDS: usize = 28;

#[derive(Default)]
pub struct Spectrum {
    levels: Arc<Mutex<Vec<f32>>>,
    /// Until when (ms since 1970) the bars are wanted.
    wanted_until: Arc<AtomicU64>,
    running: Arc<AtomicBool>,
    /// What is drawn: rises at once, falls gently.
    shown: Vec<f32>,
    last: Option<Instant>,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

impl Spectrum {
    /// Levels (0..=1) to draw this frame; keeps the reader going for a moment.
    pub fn levels(&mut self, client: &gengfi_client::Client, ctx: &egui::Context) -> &[f32] {
        self.wanted_until.store(now_ms() + 600, Ordering::Relaxed);
        if !self.running.swap(true, Ordering::Relaxed) {
            let (client, levels, wanted, ctx) =
                (client.clone(), self.levels.clone(), self.wanted_until.clone(), ctx.clone());
            let running = self.running.clone();
            let _ = std::thread::Builder::new().name("gengfi-spectrum".into()).spawn(move || {
                while now_ms() < wanted.load(Ordering::Relaxed) {
                    if let Ok(bands) = client.spectrum(BANDS) {
                        *levels.lock() = bands;
                        ctx.request_repaint();
                    }
                    std::thread::sleep(Duration::from_millis(33));
                }
                // Not looked at any more; the next look starts it again.
                running.store(false, Ordering::Relaxed);
            });
        }
        let target = self.levels.lock().clone();
        let dt = self.last.map_or(0.016, |t| t.elapsed().as_secs_f32().min(0.1));
        self.last = Some(Instant::now());
        self.shown.resize(BANDS, 0.0);
        for (i, s) in self.shown.iter_mut().enumerate() {
            let t = target.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0);
            *s = if t > *s { *s + (t - *s) * (dt * 25.0).min(1.0) } else { (*s - dt * 1.4).max(t) };
        }
        &self.shown
    }
}
