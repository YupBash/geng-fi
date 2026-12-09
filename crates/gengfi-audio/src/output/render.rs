//! The real-time side of the pipeline: a lock-free SPSC ring (rtrb) between the
//! decoder thread and the output callback, with click-free gain, clamping,
//! underrun handling and position accounting.

use parking_lot::Mutex;
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

/// Gain below which a fading-out stream is considered silent.
const SILENT_GAIN: f32 = 1e-4;
/// Time constant of the gain smoother (fades on play/pause/volume changes).
const GAIN_TIME_CONSTANT_S: f32 = 0.008;
/// Time constant of the voice-chat duck going down: within 5 % of the lower
/// level in about 60 ms, quick enough not to cover the first words.
const DUCK_DOWN_TIME_CONSTANT_S: f32 = 0.02;
/// Time constant of the duck coming back: within 5 % in about 400 ms, so the
/// music returns gently between sentences.
const DUCK_UP_TIME_CONSTANT_S: f32 = 0.133;
/// Audio buffered before (re)starting after an underrun or a flush.
pub const PREBUFFER_MS: u32 = 100;

/// State shared between the control thread, the decoder (producer) and the
/// output callback (consumer). The callback only uses atomics and a `try_lock`
/// on the consumer slot, so it never blocks.
#[derive(Debug)]
pub struct RenderShared {
    consumer: Mutex<Option<Consumer<f32>>>,
    /// The last samples played, for the visualizer.
    tap: Mutex<crate::spectrum::Tap>,
    /// Channels of the samples in the ring (1 or 2).
    ring_channels: AtomicUsize,
    /// Ring capacity in frames.
    capacity_frames: AtomicUsize,
    /// Sample rate of the samples in the ring (= device rate).
    rate: AtomicU32,
    volume: AtomicU32,
    /// Voice-chat duck factor (0..=1, `f32` bits), on top of `volume`.
    duck: AtomicU32,
    playing: AtomicBool,
    /// The decoder pushed the last samples of the source.
    eos: AtomicBool,
    /// `eos` and the ring ran empty: all samples were played.
    drained: AtomicBool,
    /// Waiting for `prebuffer_frames` before (re)starting.
    starved: AtomicBool,
    prebuffer_frames: AtomicUsize,
    /// Frames consumed since the last flush.
    played_frames: AtomicU64,
    /// Playback speed in thousandths (sound effects).
    speed: std::sync::atomic::AtomicU32,
    /// Position of the first frame after the last flush.
    base_ms: AtomicU64,
    underruns: AtomicU64,
    /// Ring fill observed by the last callback (frames).
    buffered_frames: AtomicUsize,
    /// Frame (counted like `played_frames`) where the next source starts, or
    /// `NO_BOUNDARY`. Crossing it restarts position accounting at 0.
    boundary: AtomicU64,
    /// The output crossed `boundary` (read and cleared by the control thread).
    advanced: AtomicBool,
}

/// `boundary` value when no transition is pending.
const NO_BOUNDARY: u64 = u64::MAX;

impl RenderShared {
    /// New shared state without a ring (silence until [`RenderShared::install_ring`]).
    pub fn new() -> Self {
        Self {
            consumer: Mutex::new(None),
            tap: Mutex::new(crate::spectrum::Tap::default()),
            ring_channels: AtomicUsize::new(2),
            capacity_frames: AtomicUsize::new(0),
            rate: AtomicU32::new(48_000),
            volume: AtomicU32::new(1.0f32.to_bits()),
            duck: AtomicU32::new(1.0f32.to_bits()),
            playing: AtomicBool::new(false),
            eos: AtomicBool::new(false),
            drained: AtomicBool::new(false),
            starved: AtomicBool::new(true),
            prebuffer_frames: AtomicUsize::new(0),
            played_frames: AtomicU64::new(0),
            speed: std::sync::atomic::AtomicU32::new(1_000),
            base_ms: AtomicU64::new(0),
            underruns: AtomicU64::new(0),
            buffered_frames: AtomicUsize::new(0),
            boundary: AtomicU64::new(NO_BOUNDARY),
            advanced: AtomicBool::new(false),
        }
    }

    /// Creates a ring of `buffer_ms` at `rate` with `channels` (1 or 2) channels,
    /// installs its consumer and returns the producer.
    pub fn install_ring(&self, rate: u32, channels: usize, buffer_ms: u32) -> Producer<f32> {
        let channels = channels.clamp(1, 2);
        let frames = (u64::from(rate) * u64::from(buffer_ms) / 1000).max(1024) as usize;
        let (producer, consumer) = RingBuffer::new(frames * channels);
        let mut slot = self.consumer.lock();
        *slot = Some(consumer);
        self.ring_channels.store(channels, Ordering::Release);
        self.capacity_frames.store(frames, Ordering::Relaxed);
        self.rate.store(rate, Ordering::Release);
        let prebuffer = (u64::from(rate) * u64::from(PREBUFFER_MS.min(buffer_ms / 2)) / 1000) as usize;
        self.prebuffer_frames.store(prebuffer.min(frames / 2), Ordering::Relaxed);
        self.played_frames.store(0, Ordering::Relaxed);
        self.starved.store(true, Ordering::Release);
        // A pending transition is complete: the new ring only holds the next source.
        if self.boundary.swap(NO_BOUNDARY, Ordering::AcqRel) != NO_BOUNDARY {
            self.advanced.store(true, Ordering::Release);
        }
        producer
    }

    /// Marks `frames` (frames pushed since the last flush) as the start of the
    /// next source: position accounting restarts there.
    pub fn set_boundary(&self, frames: u64) {
        self.boundary.store(frames, Ordering::Release);
    }

    /// `true` while a transition is queued but not reached by the output.
    pub fn boundary_pending(&self) -> bool {
        self.boundary.load(Ordering::Acquire) != NO_BOUNDARY
    }

    /// Levels (0..=1) of `bands` frequency bands of what was just played;
    /// all zero while nothing plays.
    pub fn spectrum(&self, bands: usize) -> Vec<f32> {
        if !self.is_playing() {
            return vec![0.0; bands];
        }
        let samples = self.tap.lock().snapshot();
        crate::spectrum::bands(&samples, self.rate.load(Ordering::Acquire), bands)
    }

    /// `true` once after the output crossed the boundary.
    pub fn take_advanced(&self) -> bool {
        self.advanced.swap(false, Ordering::AcqRel)
    }

    /// Discards queued audio and restarts position accounting at `base_ms`.
    /// The output waits for a prebuffer before playing again (not an underrun).
    pub fn flush(&self, base_ms: u64) {
        let mut slot = self.consumer.lock();
        if let Some(c) = slot.as_mut() {
            let n = c.slots();
            if let Ok(chunk) = c.read_chunk(n) {
                chunk.commit_all();
            }
        }
        self.base_ms.store(base_ms, Ordering::Relaxed);
        self.played_frames.store(0, Ordering::Relaxed);
        self.eos.store(false, Ordering::Relaxed);
        self.drained.store(false, Ordering::Relaxed);
        self.starved.store(true, Ordering::Release);
        self.buffered_frames.store(0, Ordering::Relaxed);
        self.boundary.store(NO_BOUNDARY, Ordering::Release);
        self.advanced.store(false, Ordering::Release);
    }

    /// Linear volume (0..=1, applied with smoothing).
    pub fn set_volume(&self, v: f32) {
        let v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 1.0 };
        self.volume.store(v.to_bits(), Ordering::Relaxed);
    }

    /// Current linear volume.
    pub fn volume(&self) -> f32 {
        f32::from_bits(self.volume.load(Ordering::Relaxed))
    }

    /// Voice-chat duck factor (0..=1, 1 = none), multiplied with the volume.
    /// The output reaches a lower factor in about 60 ms and comes back up in
    /// about 400 ms, both click-free. The volume itself is untouched.
    pub fn set_duck(&self, factor: f32) {
        let factor = if factor.is_finite() { factor.clamp(0.0, 1.0) } else { 1.0 };
        self.duck.store(factor.to_bits(), Ordering::Relaxed);
    }

    /// Current duck factor (the target; the output may still be fading).
    pub fn duck(&self) -> f32 {
        f32::from_bits(self.duck.load(Ordering::Relaxed))
    }

    /// Starts (fade in) or stops (fade out, then silence) consuming samples.
    pub fn set_playing(&self, playing: bool) {
        self.playing.store(playing, Ordering::Release);
    }

    /// `true` while playback is requested.
    pub fn is_playing(&self) -> bool {
        self.playing.load(Ordering::Acquire)
    }

    /// Marks the end of the source (no more samples will be pushed).
    pub fn set_eos(&self) {
        self.eos.store(true, Ordering::Release);
    }

    /// `true` once every sample of the source has been played.
    pub fn is_drained(&self) -> bool {
        self.drained.load(Ordering::Acquire)
    }

    /// `true` while waiting for data (start, seek or underrun).
    pub fn is_starved(&self) -> bool {
        self.starved.load(Ordering::Acquire) && !self.eos.load(Ordering::Acquire)
    }

    /// Playback position in ms (frames actually consumed by the output).
    pub fn position_ms(&self) -> u64 {
        let rate = u64::from(self.rate.load(Ordering::Acquire).max(1));
        let speed = u64::from(self.speed.load(Ordering::Relaxed));
        self.base_ms.load(Ordering::Relaxed) + self.played_frames.load(Ordering::Relaxed) * speed / rate
    }

    /// Playback speed in thousandths.
    pub fn speed_permille(&self) -> u32 {
        self.speed.load(Ordering::Relaxed)
    }

    /// Changes the speed; the position so far is kept.
    pub fn set_speed(&self, permille: u32) {
        let position = self.position_ms();
        self.speed.store(permille.clamp(250, 4_000), Ordering::Relaxed);
        self.base_ms.store(position, Ordering::Relaxed);
        self.played_frames.store(0, Ordering::Relaxed);
    }

    /// Underruns since the engine started.
    pub fn underruns(&self) -> u64 {
        self.underruns.load(Ordering::Relaxed)
    }

    /// Queued audio and ring capacity in ms.
    pub fn buffer_ms(&self) -> (u32, u32) {
        let rate = u64::from(self.rate.load(Ordering::Acquire).max(1));
        let ms = |frames: usize| u32::try_from(frames as u64 * 1000 / rate).unwrap_or(u32::MAX);
        (ms(self.buffered_frames.load(Ordering::Relaxed)), ms(self.capacity_frames.load(Ordering::Relaxed)))
    }

    /// Ring sample rate.
    pub fn rate(&self) -> u32 {
        self.rate.load(Ordering::Acquire)
    }

    fn target_duck(&self) -> f32 {
        f32::from_bits(self.duck.load(Ordering::Relaxed))
    }

    fn target_gain(&self) -> f32 {
        if self.is_playing() { f32::from_bits(self.volume.load(Ordering::Relaxed)) } else { 0.0 }
    }
}

impl Default for RenderShared {
    fn default() -> Self {
        Self::new()
    }
}

/// Per-stream callback state (lives inside the output callback closure).
#[derive(Debug)]
pub struct Renderer {
    gain: f32,
    coef: f32,
    coef_rate: u32,
    /// Voice-chat duck factor, smoothed separately from the gain.
    duck: f32,
    duck_down_coef: f32,
    duck_up_coef: f32,
}

impl Default for Renderer {
    fn default() -> Self {
        Self::new()
    }
}

impl Renderer {
    /// Starts silent: the first samples fade in.
    pub fn new() -> Self {
        Self { gain: 0.0, coef: 0.0, coef_rate: 0, duck: 1.0, duck_down_coef: 0.0, duck_up_coef: 0.0 }
    }

    /// Fills `out` (interleaved, `device_channels` channels) from the ring.
    /// `convert` maps a clamped `f32` sample to the device sample type.
    /// Returns the number of frames consumed from the ring.
    pub fn render<T: Copy>(
        &mut self,
        shared: &RenderShared,
        out: &mut [T],
        device_channels: usize,
        silence: T,
        convert: impl Fn(f32) -> T,
    ) -> usize {
        let dev_ch = device_channels.max(1);
        let frames = out.len() / dev_ch;
        let Some(mut slot) = shared.consumer.try_lock() else {
            // A flush/ring swap is in progress (rare, sub-millisecond).
            out.fill(silence);
            return 0;
        };
        let Some(consumer) = slot.as_mut() else {
            out.fill(silence);
            return 0;
        };
        let rate = shared.rate.load(Ordering::Acquire).max(1);
        if self.coef_rate != rate {
            let coef = |time_constant: f32| 1.0 - (-1.0 / (time_constant * rate as f32)).exp();
            self.coef = coef(GAIN_TIME_CONSTANT_S);
            self.duck_down_coef = coef(DUCK_DOWN_TIME_CONSTANT_S);
            self.duck_up_coef = coef(DUCK_UP_TIME_CONSTANT_S);
            self.coef_rate = rate;
        }
        let duck_target = shared.target_duck();
        if self.gain < SILENT_GAIN {
            // Nothing audible yet: start right at the ducked level.
            self.duck = duck_target;
        }
        let rch = shared.ring_channels.load(Ordering::Acquire).max(1);
        let available = consumer.slots() / rch;
        shared.buffered_frames.store(available, Ordering::Relaxed);
        let eos = shared.eos.load(Ordering::Acquire);
        let playing = shared.is_playing();

        if eos && available == 0 {
            shared.drained.store(true, Ordering::Release);
        }
        if shared.starved.load(Ordering::Acquire) {
            if eos || available >= shared.prebuffer_frames.load(Ordering::Relaxed) {
                shared.starved.store(false, Ordering::Release);
                self.gain = 0.0;
            } else {
                out.fill(silence);
                return 0;
            }
        }
        let target = shared.target_gain();
        if !playing && self.gain < SILENT_GAIN {
            // Paused: keep the queued audio, output silence.
            self.gain = 0.0;
            out.fill(silence);
            return 0;
        }

        let n = frames.min(available);
        if n < frames && playing && !eos {
            shared.underruns.fetch_add(1, Ordering::Relaxed);
            shared.starved.store(true, Ordering::Release);
        }
        let Ok(chunk) = consumer.read_chunk(n * rch) else {
            out.fill(silence);
            return 0;
        };
        let (a, b) = chunk.as_slices();
        let mut samples = a.iter().chain(b.iter()).copied();
        let mut gain = self.gain;
        let coef = self.coef;
        let mut duck = self.duck;
        let duck_coef = if duck_target < duck { self.duck_down_coef } else { self.duck_up_coef };
        // Never waits: the visualizer only misses a few samples when busy.
        let mut tap = shared.tap.try_lock();
        for frame in out.chunks_exact_mut(dev_ch).take(n) {
            gain += (target - gain) * coef;
            duck += (duck_target - duck) * duck_coef;
            let level = gain * duck;
            let l = samples.next().unwrap_or(0.0);
            let r = if rch > 1 { samples.next().unwrap_or(0.0) } else { l };
            if let Some(t) = tap.as_mut() {
                // Before the volume: the visualizer moves whatever the volume.
                t.push((l + r) * 0.5);
            }
            for (c, slot) in frame.iter_mut().enumerate() {
                let s = match c {
                    0 => l,
                    1 if rch > 1 => r,
                    _ => 0.0,
                };
                *slot = convert((s * level).clamp(-1.0, 1.0));
            }
        }
        self.gain = gain;
        self.duck = duck;
        chunk.commit_all();
        out[n * dev_ch..].fill(silence);
        let played = shared.played_frames.fetch_add(n as u64, Ordering::Relaxed) + n as u64;
        let boundary = shared.boundary.load(Ordering::Acquire);
        if boundary != NO_BOUNDARY && played >= boundary {
            // The next source is audible: its position starts at 0.
            shared.played_frames.fetch_sub(boundary, Ordering::Relaxed);
            shared.base_ms.store(0, Ordering::Relaxed);
            shared.boundary.store(NO_BOUNDARY, Ordering::Release);
            shared.advanced.store(true, Ordering::Release);
        }
        if eos && available == n {
            shared.drained.store(true, Ordering::Release);
        }
        n
    }
}

/// Writes whole frames from `samples` into `producer`; returns the number of
/// samples written (a multiple of `channels`).
pub fn push_frames(producer: &mut Producer<f32>, samples: &[f32], channels: usize) -> usize {
    let channels = channels.max(1);
    let n = (producer.slots().min(samples.len()) / channels) * channels;
    if n == 0 {
        return 0;
    }
    let (pushed, _) = producer.push_partial_slice(&samples[..n]);
    pushed.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled(shared: &RenderShared, frames: usize, value: f32) -> Producer<f32> {
        let mut p = shared.install_ring(1000, 2, 1000);
        let data = vec![value; frames * 2];
        assert_eq!(push_frames(&mut p, &data, 2), frames * 2);
        p
    }

    #[test]
    fn plays_clamps_and_counts_position() {
        let shared = RenderShared::new();
        let _p = filled(&shared, 600, 1.5);
        shared.set_playing(true);
        let mut r = Renderer::new();
        let mut out = vec![0.0f32; 2 * 200];
        // Prebuffer (100 frames at 1 kHz) satisfied: plays.
        assert_eq!(r.render(&shared, &mut out, 2, 0.0, |s| s), 200);
        assert!(out.iter().all(|s| (0.0..=1.0).contains(s)));
        // Fade-in: starts low, rises.
        assert!(out[0] < 0.2 && out[398] > out[0]);
        assert_eq!(shared.position_ms(), 200);
        // Many frames later the gain is ~1 and the 1.5 input is clamped to 1.0.
        r.render(&shared, &mut out, 2, 0.0, |s| s);
        assert!((out[398] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn underrun_then_prebuffer() {
        let shared = RenderShared::new();
        let mut p = filled(&shared, 150, 0.5);
        shared.set_playing(true);
        let mut r = Renderer::new();
        let mut out = vec![0.0f32; 2 * 100];
        assert_eq!(r.render(&shared, &mut out, 2, 0.0, |s| s), 100);
        assert_eq!(r.render(&shared, &mut out, 2, 0.0, |s| s), 50);
        assert_eq!(shared.underruns(), 1);
        assert!(shared.is_starved());
        assert!(out[100..].iter().all(|&s| s == 0.0));
        // Not enough data to restart.
        push_frames(&mut p, &[0.5; 2 * 50], 2);
        assert_eq!(r.render(&shared, &mut out, 2, 0.0, |s| s), 0);
        push_frames(&mut p, &[0.5; 2 * 60], 2);
        assert_eq!(r.render(&shared, &mut out, 2, 0.0, |s| s), 100);
        assert_eq!(shared.underruns(), 1);
    }

    #[test]
    fn pause_fades_and_keeps_data() {
        let shared = RenderShared::new();
        let _p = filled(&shared, 900, 0.5);
        shared.set_playing(true);
        let mut r = Renderer::new();
        let mut out = vec![0.0f32; 2 * 100];
        r.render(&shared, &mut out, 2, 0.0, |s| s);
        shared.set_playing(false);
        // Fades out over a few callbacks, then stops consuming.
        let mut consumed = 0;
        for _ in 0..8 {
            consumed += r.render(&shared, &mut out, 2, 0.0, |s| s);
        }
        assert!(consumed < 800);
        let pos = shared.position_ms();
        assert_eq!(r.render(&shared, &mut out, 2, 0.0, |s| s), 0);
        assert_eq!(shared.position_ms(), pos);
        assert!(out.iter().all(|&s| s == 0.0));
    }

    #[test]
    fn boundary_restarts_position_for_the_next_source() {
        let shared = RenderShared::new();
        let _p = filled(&shared, 900, 0.2);
        shared.flush(60_000);
        let mut p = shared.install_ring(1000, 2, 1000);
        push_frames(&mut p, &[0.2; 2 * 900], 2);
        shared.flush(60_000);
        push_frames(&mut p, &[0.2; 2 * 900], 2);
        shared.set_boundary(300);
        assert!(shared.boundary_pending());
        shared.set_playing(true);
        let mut r = Renderer::new();
        let mut out = vec![0.0f32; 2 * 200];
        r.render(&shared, &mut out, 2, 0.0, |s| s);
        assert_eq!(shared.position_ms(), 60_200);
        assert!(!shared.take_advanced());
        r.render(&shared, &mut out, 2, 0.0, |s| s);
        // 400 frames played, boundary at 300: 100 ms into the next source.
        assert_eq!(shared.position_ms(), 100);
        assert!(shared.take_advanced());
        assert!(!shared.take_advanced(), "reported once");
        assert!(!shared.boundary_pending());
        // A flush forgets a pending boundary.
        shared.set_boundary(10_000);
        shared.flush(0);
        assert!(!shared.boundary_pending() && !shared.take_advanced());
    }

    /// Renders `frames` frames one callback at a time and returns the left
    /// channel of each frame.
    fn render_left(r: &mut Renderer, shared: &RenderShared, frames: usize) -> Vec<f32> {
        let mut out = vec![0.0f32; 2 * frames];
        assert_eq!(r.render(shared, &mut out, 2, 0.0, |s| s), frames);
        out.chunks(2).map(|f| f[0]).collect()
    }

    fn assert_smooth(samples: &[f32], max_step: f32) {
        for w in samples.windows(2) {
            assert!((w[1] - w[0]).abs() <= max_step, "step {} -> {}", w[0], w[1]);
        }
    }

    #[test]
    fn duck_goes_down_fast_and_comes_back_slowly() {
        let shared = RenderShared::new();
        let mut p = shared.install_ring(1000, 2, 10_000);
        push_frames(&mut p, &[0.5; 2 * 5000], 2);
        shared.set_playing(true);
        let mut r = Renderer::new();
        // Settle the fade-in: full level.
        let settled = render_left(&mut r, &shared, 200);
        assert!((settled[199] - 0.5).abs() < 1e-4);

        shared.set_duck(0.3);
        assert_eq!(shared.volume(), 1.0, "the volume is not touched");
        let down = render_left(&mut r, &shared, 300);
        let target = 0.5 * 0.3;
        assert!(down[0] > 0.45, "no jump: {}", down[0]);
        assert!(down[20] > target + 0.05, "still fading at 20 ms: {}", down[20]);
        assert!((down[60] - target).abs() < 0.05 * (0.5 - target), "about 60 ms down: {}", down[60]);
        assert!((down[299] - target).abs() < 1e-3);
        assert_smooth(&down, 0.02);
        assert_smooth(&[settled[199], down[0]], 0.02);

        shared.set_duck(1.0);
        let up = render_left(&mut r, &shared, 600);
        assert!(up[100] < 0.45, "slow release: {}", up[100]);
        assert!((up[400] - 0.5).abs() < 0.05 * (0.5 - target), "about 400 ms up: {}", up[400]);
        assert!((up[599] - 0.5).abs() < 0.005);
        assert_smooth(&up, 0.005);
        assert_smooth(&[down[299], up[0]], 0.005);

        // The duck multiplies whatever the volume is, and both stay separate.
        shared.set_volume(0.5);
        shared.set_duck(0.5);
        let both = render_left(&mut r, &shared, 600);
        assert!((both[599] - 0.5 * 0.5 * 0.5).abs() < 1e-3);
        assert_eq!((shared.volume(), shared.duck()), (0.5, 0.5));
        shared.set_duck(f32::NAN);
        assert_eq!(shared.duck(), 1.0, "invalid factors mean no ducking");
        shared.set_duck(-1.0);
        assert_eq!(shared.duck(), 0.0);
    }

    #[test]
    fn duck_set_while_silent_applies_at_once() {
        let shared = RenderShared::new();
        let mut p = shared.install_ring(1000, 2, 10_000);
        push_frames(&mut p, &[0.5; 2 * 2000], 2);
        shared.set_duck(0.2);
        shared.set_playing(true);
        let mut r = Renderer::new();
        // Fades in straight to the ducked level: never louder than it.
        let first = render_left(&mut r, &shared, 300);
        assert!(first.iter().all(|&s| s <= 0.5 * 0.2 + 1e-4), "{:?}", &first[..20]);
        assert!((first[299] - 0.1).abs() < 1e-3);
        // Paused, then ducked deeper: playback resumes at the new level.
        shared.set_playing(false);
        for _ in 0..10 {
            r.render(&shared, &mut [0.0f32; 2 * 50], 2, 0.0, |s| s);
        }
        shared.set_duck(0.1);
        shared.set_playing(true);
        let resumed = render_left(&mut r, &shared, 300);
        assert!(resumed.iter().all(|&s| s <= 0.5 * 0.1 + 1e-4), "{:?}", &resumed[..20]);
    }

    #[test]
    fn eos_drains_and_flush_resets() {
        let shared = RenderShared::new();
        let _p = filled(&shared, 50, 0.1);
        shared.set_eos();
        shared.set_playing(true);
        let mut r = Renderer::new();
        // Mono device, 8-bit-like conversion to exercise the generic path.
        let mut out = vec![0i16; 80];
        assert_eq!(r.render(&shared, &mut out, 1, 0, |s| (s * 32767.0) as i16), 50);
        assert!(shared.is_drained());
        assert_eq!(shared.underruns(), 0);
        shared.flush(5_000);
        assert!(!shared.is_drained());
        assert_eq!(shared.position_ms(), 5_000);
        // Six-channel device: channels beyond the first two are silent.
        let mut p = shared.install_ring(1000, 2, 1000);
        push_frames(&mut p, &[0.5; 2 * 200], 2);
        let mut out6 = vec![1.0f32; 6 * 150];
        assert_eq!(r.render(&shared, &mut out6, 6, 0.0, |s| s), 150);
        assert!(out6.chunks(6).all(|f| f[2..].iter().all(|&s| s == 0.0)));
    }
}
