//! Decoder thread: owns the current source (loader + decoder + resampler) and
//! the ring producer, and keeps the ring full. Preloads are probed on a helper
//! thread and handed over when the matching `Load` arrives.

use super::source::Prepared;
use super::{DecCmd, DecEvent};
use crate::config::{AudioConfig, ResamplerQuality};
use crate::decode::{DecodeError, frames_to_ms, ms_to_frames};
use crate::dsp::{AutoGain, Equalizer, Limiter, crossfade_gains};
use crate::loader::LoaderContext;
use crate::output::OutputFormat;
use crate::output::render::{RenderShared, push_frames};
use crate::resample::{Resampler, map_channels, render_channels};
use crate::tempo::TempoTracker;
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use gengfi_model::{AudioEffects, AudioSource, GengfiError, LoadRequest};
use rtrb::Producer;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const PRELOAD_STACK: usize = 1024 * 1024;
/// Wait when there is nothing to do: a command wakes the thread.
const IDLE_WAIT: Duration = Duration::from_secs(3600);
/// The ring is looked at this much less often while it stays full (paused):
/// still twice per ring length, so playback resumes without a gap.
const FULL_RING_SLOWDOWN: u32 = 4;
/// Poll period while waiting for a preload to finish probing.
const PRELOAD_POLL: Duration = Duration::from_millis(10);
/// Shortest crossfade worth doing (shorter: gapless).
const MIN_CROSSFADE_MS: u64 = 300;
/// Tracks shorter than this never crossfade (intros, skits).
const MIN_CROSSFADE_TRACK_MS: u64 = 30_000;

/// What the main loop should do after a step.
enum Step {
    /// More work is ready: loop immediately.
    Busy,
    /// Wait for a command or the timeout.
    Wait(Duration),
    /// The active source failed.
    Fail(GengfiError),
    /// Near the end: fade into the preloaded source over `remaining_ms`.
    StartCrossfade { remaining_ms: u64 },
    /// The active source ended: continue with the preloaded one (gapless).
    Advance,
}

/// Raises the flag when dropped (aborts an abandoned preload's blocked reads).
struct CancelOnDrop(Arc<AtomicUsize>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(1, Ordering::Release);
    }
}

/// Result of decoding one packet.
enum Decoded {
    Audio(Result<(), GengfiError>),
    End,
    Error(DecodeError),
}

/// A preload in progress or ready.
enum Preload {
    InFlight { key: u64, _cancel: CancelOnDrop, rx: Receiver<Result<Prepared, DecodeError>> },
    Ready(Box<Prepared>),
}

/// Result of polling a preload.
enum PreloadPoll {
    Ready(Box<Prepared>),
    Pending(Preload),
    Failed(DecodeError),
}

impl Preload {
    fn key(&self) -> u64 {
        match self {
            Preload::InFlight { key, .. } => *key,
            Preload::Ready(p) => p.request.key,
        }
    }

    fn poll(self) -> PreloadPoll {
        match self {
            Preload::Ready(p) => PreloadPoll::Ready(p),
            Preload::InFlight { key, _cancel, rx } => match rx.try_recv() {
                Ok(Ok(p)) => PreloadPoll::Ready(Box::new(p)),
                Ok(Err(e)) => PreloadPoll::Failed(e),
                Err(TryRecvError::Empty) => PreloadPoll::Pending(Preload::InFlight { key, _cancel, rx }),
                Err(TryRecvError::Disconnected) => PreloadPoll::Failed(DecodeError::Interrupted),
            },
        }
    }
}

/// How the active source is obtained.
enum Opening {
    /// Probe it on this thread.
    Direct,
    /// Wait for the preload thread.
    FromPreload(Preload),
}

/// The source being played.
struct Active {
    request: LoadRequest,
    source: Option<Box<Prepared>>,
    opening: Option<Opening>,
    resampler: Option<Resampler>,
    /// Channel-mapped decoder output (scratch).
    mapped: Vec<f32>,
    /// Resampled samples not yet in the ring, from `pending_pos`.
    pending: Vec<f32>,
    pending_pos: usize,
    /// The ring took nothing the last time: playback is paused.
    ring_full: bool,
    /// A read was interrupted: the decoder must be re-created.
    dirty: bool,
    /// Seek requested by the user, applied by the next step.
    want_seek: Option<u64>,
    eof: bool,
    ended_sent: bool,
    /// Known once the source is open.
    duration_ms: Option<u64>,
    /// Loudness normalization of this source (linear).
    gain: f32,
    /// Loudness measured while playing (when the stream had none).
    auto: Option<AutoGain>,
    /// Tempo of the song, heard as it is decoded.
    tempo: Option<TempoTracker>,
}

/// dB to a linear gain, clamped to +-24 dB.
fn db_to_gain(db: f32) -> f32 {
    let db = if db.is_finite() { db.clamp(-24.0, 24.0) } else { 0.0 };
    10f32.powf(db / 20.0)
}

impl Active {
    fn new(request: LoadRequest, opening: Opening) -> Self {
        let want_seek = (request.start_ms > 0).then_some(request.start_ms);
        let gain = db_to_gain(request.gain_db);
        let auto = request.auto_gain.then(AutoGain::new);
        Self {
            duration_ms: None,
            gain,
            auto,
            tempo: None,
            request,
            source: None,
            opening: Some(opening),
            resampler: None,
            mapped: Vec::new(),
            pending: Vec::new(),
            pending_pos: 0,
            ring_full: false,
            dirty: false,
            want_seek,
            eof: false,
            ended_sent: false,
        }
    }

    fn key(&self) -> u64 {
        self.request.key
    }

    fn clear_pending(&mut self) {
        self.pending.clear();
        self.pending_pos = 0;
    }
}

/// The outgoing source of a crossfade, mixed under the new one until faded out.
struct Tail {
    source: Box<Prepared>,
    resampler: Option<Resampler>,
    mapped: Vec<f32>,
    /// Decoded samples from `pos`.
    buf: Vec<f32>,
    pos: usize,
    gain: f32,
    eof: bool,
    len_frames: u64,
    done_frames: u64,
}

impl Tail {
    /// Decodes one more packet of the outgoing source into `buf` (errors end it).
    fn decode(&mut self, rch: usize, out_rate: u32, quality: ResamplerQuality) {
        let Self { source, resampler, mapped, buf, eof, gain, .. } = self;
        let start = buf.len();
        match source.decoder.next_chunk() {
            Ok(Some(chunk)) => {
                mapped.clear();
                map_channels(chunk.samples, chunk.channels, rch, mapped);
                let rate = chunk.rate;
                if resampler.as_ref().is_none_or(|r| r.in_rate() != rate || r.out_rate() != out_rate) {
                    match Resampler::new(rate, out_rate, rch, quality) {
                        Ok(r) => *resampler = Some(r),
                        Err(_) => {
                            *eof = true;
                            return;
                        }
                    }
                }
                if let Some(r) = resampler.as_mut()
                    && r.process(mapped, &mut |s| buf.extend_from_slice(s)).is_err()
                {
                    *eof = true;
                }
            }
            Ok(None) => {
                *eof = true;
                if let Some(r) = resampler.as_mut() {
                    let _ = r.flush(&mut |s| buf.extend_from_slice(s));
                }
            }
            Err(_) => *eof = true,
        }
        if (*gain - 1.0).abs() > 1e-6 {
            buf[start..].iter_mut().for_each(|s| *s *= *gain);
        }
    }
}

/// Mixes the fading tail under `out` (the new source's samples) with
/// equal-power curves; drops the tail once the fade is complete.
fn mix_tail(tail: &mut Option<Tail>, out: &mut [f32], rch: usize, out_rate: u32, quality: ResamplerQuality) {
    let Some(t) = tail.as_mut() else { return };
    let frames = out.len() / rch;
    let mut f = 0;
    while f < frames && t.done_frames < t.len_frames {
        while t.buf.len() - t.pos < rch && !t.eof {
            t.decode(rch, out_rate, quality);
        }
        let (fade_in, fade_out) = crossfade_gains(t.done_frames as f32 / t.len_frames as f32);
        let have = t.buf.len() - t.pos >= rch;
        for c in 0..rch {
            let old = if have { t.buf[t.pos + c] } else { 0.0 };
            let s = &mut out[f * rch + c];
            *s = *s * fade_in + old * fade_out;
        }
        if have {
            t.pos += rch;
        }
        t.done_frames += 1;
        f += 1;
    }
    if t.done_frames >= t.len_frames {
        *tail = None;
    } else if t.pos > 0 {
        t.buf.drain(..t.pos);
        t.pos = 0;
    }
}

/// The rate to resample to so that playback runs at `speed` thousandths.
fn speed_rate(out_rate: u32, speed: u32) -> u32 {
    u32::try_from(u64::from(out_rate) * 1_000 / u64::from(speed.max(1))).unwrap_or(out_rate)
}

/// Gain, crossfade and equalizer on freshly decoded samples.
#[allow(clippy::too_many_arguments)]
fn post_process(
    samples: &mut [f32],
    (gain, auto): (f32, Option<&mut AutoGain>),
    tail: &mut Option<Tail>,
    (eq, limiter): (&mut Equalizer, &mut Limiter),
    rch: usize,
    out_rate: u32,
    quality: ResamplerQuality,
) {
    if (gain - 1.0).abs() > 1e-6 {
        samples.iter_mut().for_each(|s| *s *= gain);
    }
    if let Some(auto) = auto {
        auto.process(samples, rch, out_rate);
    }
    mix_tail(tail, samples, rch, out_rate, quality);
    eq.process(samples);
    limiter.process(samples, rch, out_rate);
}

/// Runs a step; a panic inside a decoder (malformed audio) fails that source
/// only: without this thread, nothing would play until the next restart.
fn guarded(step: impl FnOnce() -> Step) -> Step {
    catch_unwind(AssertUnwindSafe(step)).unwrap_or_else(|_| {
        tracing::error!("the audio decoder panicked");
        Step::Fail(GengfiError::audio("this audio can't be decoded"))
    })
}

/// `true` when a probed preload for another key than `current` is waiting.
fn preload_ready_for(preload: &Option<Preload>, current: u64) -> bool {
    matches!(preload, Some(Preload::Ready(p)) if p.request.key != current)
}

pub(crate) struct DecoderThread {
    rx: Receiver<DecCmd>,
    events: Sender<DecEvent>,
    render: Arc<RenderShared>,
    ctx: LoaderContext,
    config: AudioConfig,
    interrupt: Arc<AtomicUsize>,
    producer: Producer<f32>,
    format: OutputFormat,
    active: Option<Active>,
    preload: Option<Preload>,
    effects: AudioEffects,
    eq: Equalizer,
    limiter: Limiter,
    /// Frames pushed into the ring since the last flush or source switch: the
    /// output counts its frames from the same point (`RenderShared::set_boundary`).
    pushed: u64,
    tail: Option<Tail>,
}

impl DecoderThread {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        rx: Receiver<DecCmd>,
        events: Sender<DecEvent>,
        render: Arc<RenderShared>,
        ctx: LoaderContext,
        config: AudioConfig,
        interrupt: Arc<AtomicUsize>,
        producer: Producer<f32>,
        format: OutputFormat,
    ) -> Self {
        let mut thread = Self {
            rx,
            events,
            render,
            ctx,
            config,
            interrupt,
            producer,
            format,
            active: None,
            preload: None,
            effects: AudioEffects::default(),
            eq: Equalizer::new(),
            limiter: Limiter::new(),
            pushed: 0,
            tail: None,
        };
        thread.configure_eq();
        thread
    }

    fn configure_eq(&mut self) {
        let rch = self.render_channels();
        self.eq.configure(&self.effects.equalizer, self.format.sample_rate, rch);
        self.eq.set_sound(self.effects.sound, self.format.sample_rate, rch);
    }

    /// Everything queued so far is gone: forget the transition state.
    fn flushed(&mut self) {
        self.pushed = 0;
        self.tail = None;
        self.eq.reset();
        self.limiter.reset();
    }

    fn take_ready_preload(&mut self, current: u64) -> Option<Box<Prepared>> {
        match self.preload.take() {
            Some(Preload::Ready(p)) if p.request.key != current => Some(p),
            other => {
                self.preload = other;
                None
            }
        }
    }

    /// Makes the preloaded source the active one; the output switches to it at
    /// the current end of the ring.
    fn adopt_next(&mut self, from: u64, next: Box<Prepared>) {
        let to = next.request.key;
        self.render.set_boundary(self.pushed);
        // Crossing the boundary restarts the output's frame count at the next
        // source: count from there too, or the following boundary lands late.
        self.pushed = 0;
        self.send(DecEvent::Advancing { from, to });
        let request = next.request.clone();
        self.active = Some(Active::new(request, Opening::FromPreload(Preload::Ready(next))));
    }

    /// Gapless: the active source ended, the preloaded one continues seamlessly.
    fn advance(&mut self) {
        let Some(from) = self.active.as_ref().map(Active::key) else { return };
        let Some(next) = self.take_ready_preload(from) else { return };
        self.tail = None;
        self.adopt_next(from, next);
    }

    /// Crossfade: the active source becomes the fading tail, the preloaded one starts.
    fn start_crossfade(&mut self, remaining_ms: u64) {
        let Some(from) = self.active.as_ref().map(Active::key) else { return };
        let Some(next) = self.take_ready_preload(from) else { return };
        let Some(old) = self.active.take() else { return };
        if let Some(source) = old.source {
            tracing::debug!(from, to = next.request.key, remaining_ms, "crossfade");
            self.tail = Some(Tail {
                source,
                resampler: old.resampler,
                mapped: Vec::new(),
                buf: Vec::new(),
                pos: 0,
                gain: old.gain * old.auto.as_ref().map_or(1.0, AutoGain::gain),
                eof: false,
                len_frames: ms_to_frames(remaining_ms, self.format.sample_rate).max(1),
                done_frames: 0,
            });
        }
        self.adopt_next(from, next);
    }

    /// Thread body.
    pub fn run(mut self) {
        loop {
            loop {
                match self.rx.try_recv() {
                    Ok(cmd) => {
                        if !self.received(cmd) {
                            return;
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                }
            }
            self.poll_preload();
            match guarded(|| self.step()) {
                Step::Busy => {}
                Step::Fail(e) => self.fail(e),
                Step::StartCrossfade { remaining_ms } => self.start_crossfade(remaining_ms),
                Step::Advance => self.advance(),
                Step::Wait(timeout) => match self.rx.recv_timeout(timeout) {
                    Ok(cmd) => {
                        if !self.received(cmd) {
                            return;
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                },
            }
        }
    }

    /// Accounts for a dequeued command (see `Control::to_decoder`) and handles it.
    fn received(&mut self, cmd: DecCmd) -> bool {
        let mut n = self.interrupt.load(Ordering::Acquire);
        while n > 0 {
            match self.interrupt.compare_exchange_weak(n, n - 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => break,
                Err(actual) => n = actual,
            }
        }
        self.handle(cmd)
    }

    fn send(&self, ev: DecEvent) {
        let _ = self.events.send(ev);
    }

    fn render_channels(&self) -> usize {
        render_channels(usize::from(self.format.channels))
    }

    /// Ring wait while it is full: a fraction of its length.
    fn ring_wait(&self) -> Duration {
        Duration::from_millis(u64::from(self.config.buffer_ms_clamped() / 8).clamp(5, 50))
    }

    /// Returns `false` on shutdown.
    fn handle(&mut self, cmd: DecCmd) -> bool {
        match cmd {
            DecCmd::Load(request) => self.load(request),
            DecCmd::Preload(request) => self.start_preload(request),
            DecCmd::Seek { key, position_ms } => {
                if let Some(a) = self.active.as_mut().filter(|a| a.key() == key) {
                    // Applied once the source is open (always answered by `Seeked`).
                    a.want_seek = Some(position_ms);
                }
            }
            DecCmd::Stop => {
                self.active = None;
                self.flushed();
                self.render.flush(0);
            }
            DecCmd::Reconfigure(format) => self.reconfigure(format),
            DecCmd::CancelPreload => self.preload = None,
            DecCmd::Effects(effects) => {
                let speed = effects.sound.speed_permille();
                self.effects = effects;
                self.configure_eq();
                if speed != self.render.speed_permille() {
                    // Queued audio was made at the old speed: start again from here.
                    let position = if self.render.boundary_pending() { 0 } else { self.render.position_ms() };
                    self.render.set_speed(speed);
                    self.tail = None;
                    if let Some(a) = self.active.as_mut() {
                        a.resampler = None;
                        a.clear_pending();
                        a.want_seek = Some(position);
                        a.ended_sent = false;
                    }
                }
            }
            DecCmd::Shutdown => return false,
        }
        true
    }

    fn load(&mut self, request: LoadRequest) {
        self.active = None;
        self.flushed();
        self.render.flush(request.start_ms);
        let opening = match self.preload.take() {
            Some(p) if p.key() == request.key => Opening::FromPreload(p),
            other => {
                // A preload for another key is kept (it may be the next track).
                self.preload = other;
                Opening::Direct
            }
        };
        self.active = Some(Active::new(request, opening));
    }

    fn start_preload(&mut self, request: LoadRequest) {
        if self.active.as_ref().is_some_and(|a| a.key() == request.key)
            || self.preload.as_ref().is_some_and(|p| p.key() == request.key)
        {
            return;
        }
        let key = request.key;
        let cancel = Arc::new(AtomicUsize::new(0));
        let (tx, rx) = crossbeam_channel::bounded(1);
        let (ctx, flag) = (self.ctx.clone(), cancel.clone());
        let spawned =
            std::thread::Builder::new().name("gengfi-audio-pre".into()).stack_size(PRELOAD_STACK).spawn(move || {
                let _ = tx.send(Prepared::open(request, &ctx, flag));
            });
        match spawned {
            Ok(_) => self.preload = Some(Preload::InFlight { key, _cancel: CancelOnDrop(cancel), rx }),
            Err(e) => tracing::warn!(error = %e, "cannot spawn preload thread"),
        }
    }

    fn poll_preload(&mut self) {
        let Some(p) = self.preload.take() else { return };
        let key = p.key();
        let was_ready = matches!(p, Preload::Ready(_));
        match p.poll() {
            PreloadPoll::Ready(prepared) => {
                self.preload = Some(Preload::Ready(prepared));
                if !was_ready {
                    self.send(DecEvent::Preloaded { key });
                }
            }
            PreloadPoll::Pending(p) => self.preload = Some(p),
            PreloadPoll::Failed(e) => tracing::debug!(key, error = ?e, "preload failed"),
        }
    }

    fn reconfigure(&mut self, format: OutputFormat) {
        // Past a pending boundary the active (next) source starts at 0.
        let position = if self.render.boundary_pending() { 0 } else { self.render.position_ms() };
        self.format = format;
        self.producer =
            self.render.install_ring(format.sample_rate, self.render_channels(), self.config.buffer_ms_clamped());
        self.flushed();
        self.configure_eq();
        if let Some(a) = self.active.as_mut() {
            a.resampler = None;
            a.clear_pending();
            a.want_seek = Some(position);
            a.ended_sent = false;
        }
    }

    fn fail(&mut self, error: GengfiError) {
        self.tail = None;
        if let Some(a) = self.active.take() {
            let position_ms = self.render.position_ms();
            tracing::debug!(key = a.key(), %error, position_ms, "audio source failed");
            self.send(DecEvent::Failed { key: a.key(), error, position_ms });
        }
    }

    /// One unit of work on the active source.
    fn step(&mut self) -> Step {
        let ring_wait = self.ring_wait();
        let rch = self.render_channels();
        // Resampling to a lower rate than the output's plays faster (and higher).
        let out_rate = speed_rate(self.format.sample_rate, self.render.speed_permille());
        let quality = self.config.resampler;
        let Self {
            active, events, render, producer, ctx, interrupt, preload, pushed, tail, eq, limiter, effects, ..
        } = self;
        let idle_wait = if matches!(preload, Some(Preload::InFlight { .. })) { PRELOAD_POLL } else { IDLE_WAIT };
        let Some(a) = active.as_mut() else {
            return Step::Wait(idle_wait);
        };

        // 1. Obtain the source.
        if a.source.is_none() {
            let result = match a.opening.take() {
                Some(Opening::FromPreload(p)) => match p.poll() {
                    PreloadPoll::Ready(prepared) => Ok(prepared),
                    PreloadPoll::Pending(p) => {
                        a.opening = Some(Opening::FromPreload(p));
                        return Step::Wait(PRELOAD_POLL);
                    }
                    PreloadPoll::Failed(e) => {
                        // Retry on this thread (the preload may have been cut short).
                        tracing::debug!(error = ?e, "preloaded source unusable, reopening");
                        a.opening = Some(Opening::Direct);
                        return Step::Busy;
                    }
                },
                Some(Opening::Direct) | None => Prepared::open(a.request.clone(), ctx, interrupt.clone()).map(Box::new),
            };
            let mut prepared = match result {
                Ok(p) => p,
                Err(DecodeError::Interrupted) => {
                    a.opening = Some(Opening::Direct);
                    return Step::Busy;
                }
                Err(e) => return Step::Fail(e.into_gengfi()),
            };
            // Adopt: blocked reads now watch this thread's interrupt flag.
            prepared.slot.replace(interrupt.clone());
            prepared.request = a.request.clone();
            let duration_ms = prepared.decoder.duration_ms().or(match &a.request.source {
                AudioSource::Stream(info) => info.duration_ms,
                AudioSource::File { .. } => None,
            });
            let _ = events.send(DecEvent::Loaded {
                key: a.key(),
                duration_ms,
                source_rate: prepared.decoder.sample_rate(),
                codec: prepared.decoder.codec().to_string(),
                progress: prepared.progress(),
                cached: prepared.loader.is_cached(),
            });
            a.duration_ms = duration_ms;
            a.source = Some(prepared);
            return Step::Busy;
        }
        let Some(src) = a.source.as_mut() else { return Step::Busy };

        // 2. Recover from an interrupted read, then apply a pending seek.
        if a.dirty {
            let target = if a.want_seek.is_some() { 0 } else { src.decoder.position_frames() };
            let reopened = src.reopen(target);
            match reopened.map_err(|e| src.refine_error(e)) {
                Ok(()) => a.dirty = false,
                Err(DecodeError::Interrupted) => return Step::Busy,
                Err(e) => return Step::Fail(e.into_gengfi()),
            }
        }
        if let Some(ms) = a.want_seek {
            let sought = src.decoder.seek(ms);
            return match sought.map_err(|e| src.refine_error(e)) {
                Ok(actual) => {
                    a.want_seek = None;
                    a.eof = false;
                    a.ended_sent = false;
                    a.clear_pending();
                    if let Some(r) = a.resampler.as_mut() {
                        r.reset();
                    }
                    render.flush(actual);
                    *pushed = 0;
                    *tail = None;
                    eq.reset();
                    a.tempo = None;
                    let _ = events.send(DecEvent::Seeked { key: a.request.key, position_ms: actual });
                    Step::Busy
                }
                Err(DecodeError::Interrupted) => {
                    a.dirty = true;
                    Step::Busy
                }
                Err(e) => Step::Fail(e.into_gengfi()),
            };
        }

        // 3. Move pending samples into the ring.
        if a.pending_pos < a.pending.len() {
            let n = push_frames(producer, &a.pending[a.pending_pos..], rch);
            a.pending_pos += n;
            *pushed += (n / rch) as u64;
            if a.pending_pos < a.pending.len() {
                let was_full = std::mem::replace(&mut a.ring_full, n == 0);
                let still_full = was_full && n == 0;
                return Step::Wait(if still_full { ring_wait * FULL_RING_SLOWDOWN } else { ring_wait });
            }
            a.ring_full = false;
            a.pending.clear();
            a.pending_pos = 0;
        }
        if a.ended_sent {
            return Step::Wait(idle_wait);
        }
        if a.eof {
            if (effects.gapless || effects.crossfade_ms > 0) && preload_ready_for(preload, a.request.key) {
                // One switch at a time: the output must reach this source first
                // (only a source shorter than the ring gets here that early).
                if render.boundary_pending() {
                    return Step::Wait(ring_wait);
                }
                return Step::Advance;
            }
            render.set_eos();
            a.ended_sent = true;
            let _ = events.send(DecEvent::Ended { key: a.request.key });
            return Step::Busy;
        }

        // 3b. Near the end, fade into the preloaded source.
        if effects.crossfade_ms > 0
            && tail.is_none()
            && a.want_seek.is_none()
            && !render.boundary_pending()
            && let Some(duration) = a.duration_ms
            && duration >= MIN_CROSSFADE_TRACK_MS.max(effects.crossfade_ms * 3)
            && preload_ready_for(preload, a.request.key)
        {
            let position = frames_to_ms(src.decoder.position_frames(), src.decoder.sample_rate());
            let remaining = duration.saturating_sub(position);
            if position > 0 && remaining <= effects.crossfade_ms && remaining >= MIN_CROSSFADE_MS {
                return Step::StartCrossfade { remaining_ms: remaining };
            }
        }

        // 4. Decode one packet into `pending`, then gain, crossfade and equalizer.
        let Active { mapped, pending, resampler, eof, dirty, gain, auto, .. } = a;
        let start = pending.len();
        let outcome = match src.decoder.next_chunk() {
            Ok(Some(chunk)) => {
                mapped.clear();
                map_channels(chunk.samples, chunk.channels, rch, mapped);
                let rate = chunk.rate;
                if resampler.as_ref().is_none_or(|r| r.in_rate() != rate || r.out_rate() != out_rate) {
                    match Resampler::new(rate, out_rate, rch, quality) {
                        Ok(r) => *resampler = Some(r),
                        Err(e) => return Step::Fail(e),
                    }
                }
                let processed = match resampler.as_mut() {
                    Some(r) => r.process(mapped, &mut |s| pending.extend_from_slice(s)),
                    None => Ok(()),
                };
                Decoded::Audio(processed)
            }
            Ok(None) => Decoded::End,
            Err(e) => Decoded::Error(e),
        };
        let outcome = match outcome {
            Decoded::Audio(Ok(())) => Ok(false),
            Decoded::Audio(Err(e)) => return Step::Fail(e),
            // End of stream, unless a read was aborted (formats may report that as the end).
            Decoded::End if !src.slot.is_raised() => Ok(true),
            Decoded::End => Err(DecodeError::Interrupted),
            Decoded::Error(e) => Err(src.refine_error(e)),
        };
        let step = match outcome {
            Ok(false) => Step::Busy,
            Ok(true) => {
                *eof = true;
                let flushed = match resampler.as_mut() {
                    Some(r) => r.flush(&mut |s| pending.extend_from_slice(s)),
                    None => Ok(()),
                };
                match flushed {
                    Ok(()) => Step::Busy,
                    Err(e) => Step::Fail(e),
                }
            }
            Err(DecodeError::Interrupted) => {
                *dirty = true;
                Step::Busy
            }
            Err(e) => Step::Fail(e.into_gengfi()),
        };
        if matches!(step, Step::Busy) && pending.len() > start {
            // Track time of these samples: frames at `out_rate` are track time
            // (a sound effect's speed is in the rate).
            let tempo = match a.tempo.take() {
                Some(t) if t.rate() == out_rate => a.tempo.insert(t),
                _ => {
                    let at = frames_to_ms(src.decoder.position_frames(), src.decoder.sample_rate());
                    let decoded_ms = ((pending.len() - start) / rch.max(1)) as u64 * 1000 / u64::from(out_rate.max(1));
                    a.tempo.insert(TempoTracker::new(out_rate, at.saturating_sub(decoded_ms)))
                }
            };
            if let Some(found) = tempo.feed(&pending[start..], rch) {
                let tempo = gengfi_model::Tempo { bpm: found.bpm, beat_ms: found.beat_ms };
                let _ = events.send(DecEvent::Tempo { key: a.request.key, tempo });
            }
            post_process(&mut pending[start..], (*gain, auto.as_mut()), tail, (eq, limiter), rch, out_rate, quality);
        }
        step
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::render::Renderer;
    use gengfi_model::Equalizer as EqSettings;
    use std::path::{Path, PathBuf};

    const RATE: u32 = 48_000;

    #[test]
    fn a_panicking_decoder_fails_its_source_only() {
        assert!(matches!(guarded(|| panic!("malformed packet")), Step::Fail(_)));
        assert!(matches!(guarded(|| Step::Busy), Step::Busy));
    }

    /// Writes a mono 16-bit WAV sine of `secs` seconds at `RATE`.
    fn write_wav(path: &Path, secs: f32, freq: f32, amp: f32) {
        let n = (secs * RATE as f32) as u32;
        let mut out = Vec::with_capacity(44 + n as usize * 2);
        let data_len = n * 2;
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data_len).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&RATE.to_le_bytes());
        out.extend_from_slice(&(RATE * 2).to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        for i in 0..n {
            let v = (2.0 * std::f32::consts::PI * freq * i as f32 / RATE as f32).sin() * amp;
            out.extend_from_slice(&((v * 32767.0) as i16).to_le_bytes());
        }
        std::fs::write(path, out).unwrap();
    }

    fn file_request(key: u64, path: PathBuf) -> LoadRequest {
        LoadRequest {
            key,
            source: AudioSource::File { path },
            start_ms: 0,
            autoplay: true,
            gain_db: 0.0,
            auto_gain: false,
        }
    }

    struct Run {
        /// Frames the output consumed.
        total: u64,
        /// Output frame at which `Advancing` was seen (approximate: the ring is ahead).
        advancing_at: Option<u64>,
        /// RMS of the left channel per render block (50 ms).
        rms: Vec<f32>,
        peak: f32,
        events: Vec<DecEvent>,
    }

    /// Plays `a` then `b` through a decoder thread, consuming the ring like an
    /// output would, until the end of `b`.
    fn play_pair(name: &str, secs: f32, effects: AudioEffects) -> Run {
        let dir = std::env::temp_dir().join(format!("gengfi-dec-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (pa, pb) = (dir.join("a.wav"), dir.join("b.wav"));
        write_wav(&pa, secs, 440.0, 0.5);
        write_wav(&pb, secs, 660.0, 0.5);
        let config = AudioConfig { output: crate::config::OutputKind::Null, ..Default::default() };
        let render = Arc::new(RenderShared::new());
        let format = OutputFormat { sample_rate: RATE, channels: 2 };
        let producer = render.install_ring(RATE, 2, config.buffer_ms_clamped());
        let (tx, rx) = crossbeam_channel::unbounded();
        let (etx, erx) = crossbeam_channel::unbounded();
        let ctx = LoaderContext::new(&config);
        let interrupt = Arc::new(AtomicUsize::new(0));
        let thread = DecoderThread::new(rx, etx, render.clone(), ctx, config, interrupt, producer, format);
        let handle = std::thread::spawn(move || thread.run());
        tx.send(DecCmd::Effects(effects)).unwrap();
        tx.send(DecCmd::Load(file_request(1, pa))).unwrap();
        tx.send(DecCmd::Preload(file_request(2, pb))).unwrap();
        let mut events = Vec::new();
        // Do not consume before the preload is ready (a real output plays in real time).
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !events.iter().any(|e| matches!(e, DecEvent::Preloaded { key: 2 })) {
            assert!(std::time::Instant::now() < deadline, "no preload: {events:?}");
            if let Ok(ev) = erx.recv_timeout(Duration::from_millis(50)) {
                events.push(ev);
            }
        }
        render.set_playing(true);
        let mut r = Renderer::new();
        let mut out = vec![0.0f32; 2 * 2_400];
        let mut run = Run { total: 0, advancing_at: None, rms: Vec::new(), peak: 0.0, events: Vec::new() };
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        loop {
            while let Ok(ev) = erx.try_recv() {
                if matches!(ev, DecEvent::Advancing { .. }) {
                    run.advancing_at = Some(run.total);
                }
                events.push(ev);
            }
            let ended_b = events.iter().any(|e| matches!(e, DecEvent::Ended { key: 2 }));
            if ended_b && render.is_drained() {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "did not finish: {events:?}");
            let n = r.render(&render, &mut out, 2, 0.0, |s| s);
            if n == 0 {
                std::thread::sleep(Duration::from_millis(1));
                continue;
            }
            run.total += n as u64;
            let left: Vec<f32> = out[..n * 2].iter().step_by(2).copied().collect();
            run.peak = left.iter().fold(run.peak, |m, s| m.max(s.abs()));
            run.rms.push((left.iter().map(|s| s * s).sum::<f32>() / left.len() as f32).sqrt());
        }
        tx.send(DecCmd::Shutdown).unwrap();
        handle.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        run.events = events;
        run
    }

    #[test]
    fn gapless_continues_without_a_gap() {
        let fx =
            AudioEffects { crossfade_ms: 0, gapless: true, equalizer: EqSettings::default(), ..Default::default() };
        let run = play_pair("gapless", 2.0, fx);
        assert!(run.events.iter().any(|e| matches!(e, DecEvent::Advancing { from: 1, to: 2 })), "{:?}", run.events);
        assert!(!run.events.iter().any(|e| matches!(e, DecEvent::Ended { key: 1 })), "a never ends on its own");
        // Exactly both tracks, back to back.
        let expected = 2 * 2 * u64::from(RATE);
        assert!(run.total.abs_diff(expected) < 100, "total {} vs {expected}", run.total);
        // No silent hole at the junction (the first block is the fade-in, the last may be partial).
        let inner = &run.rms[1..run.rms.len() - 1];
        assert!(inner.iter().all(|r| *r > 0.3), "silence between tracks: {inner:?}");
    }

    /// Runs the body of `DecoderThread::run` until the decoder would wait
    /// (on this thread: the caller decides when the output consumes).
    fn drive(t: &mut DecoderThread) {
        loop {
            t.poll_preload();
            match t.step() {
                Step::Busy => {}
                Step::Wait(_) => return,
                Step::Fail(e) => panic!("decoder failed: {e}"),
                Step::StartCrossfade { remaining_ms } => t.start_crossfade(remaining_ms),
                Step::Advance => t.advance(),
            }
        }
    }

    /// Plays files of `secs` seconds back to back, each one preloaded once the
    /// previous one is active (with a full ring, like a real output playing in
    /// real time), and returns the output frames at which the switches were
    /// crossed, plus the total frames played.
    fn chain_crossings(name: &str, secs: &[f32], effects: AudioEffects) -> (Vec<u64>, u64) {
        let dir = std::env::temp_dir().join(format!("gengfi-dec-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let paths: Vec<PathBuf> = (0..secs.len()).map(|i| dir.join(format!("{i}.wav"))).collect();
        for (i, (path, s)) in paths.iter().zip(secs).enumerate() {
            write_wav(path, *s, 300.0 + 100.0 * i as f32, 0.5);
        }
        let key = |i: usize| i as u64 + 1;
        let config = AudioConfig { output: crate::config::OutputKind::Null, ..Default::default() };
        let render = Arc::new(RenderShared::new());
        let format = OutputFormat { sample_rate: RATE, channels: 2 };
        let producer = render.install_ring(RATE, 2, config.buffer_ms_clamped());
        let (_tx, rx) = crossbeam_channel::unbounded();
        let (etx, erx) = crossbeam_channel::unbounded();
        let ctx = LoaderContext::new(&config);
        let interrupt = Arc::new(AtomicUsize::new(0));
        let mut t = DecoderThread::new(rx, etx, render.clone(), ctx, config, interrupt, producer, format);
        t.handle(DecCmd::Effects(effects));
        t.handle(DecCmd::Load(file_request(key(0), paths[0].clone())));
        let mut events: Vec<DecEvent> = Vec::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        // Preloads the source after `active` and waits until it is ready,
        // consuming nothing meanwhile.
        let preload_after = |t: &mut DecoderThread, active: usize, events: &mut Vec<DecEvent>| {
            let Some(path) = paths.get(active + 1) else { return };
            let next = key(active + 1);
            t.handle(DecCmd::Preload(file_request(next, path.clone())));
            while !events.iter().any(|e| matches!(e, DecEvent::Preloaded { key } if *key == next)) {
                assert!(std::time::Instant::now() < deadline, "no preload: {events:?}");
                drive(t);
                events.extend(erx.try_iter());
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        preload_after(&mut t, 0, &mut events);
        render.set_playing(true);
        let mut r = Renderer::new();
        // 10 ms blocks: crossings are located to within one block.
        let mut out = vec![0.0f32; 2 * 480];
        let (mut crossings, mut total) = (Vec::new(), 0u64);
        let last = key(secs.len() - 1);
        loop {
            drive(&mut t);
            let mut became_active = Vec::new();
            for ev in erx.try_iter() {
                if let DecEvent::Advancing { to, .. } = ev {
                    became_active.push(to as usize - 1);
                }
                events.push(ev);
            }
            for active in became_active {
                preload_after(&mut t, active, &mut events);
            }
            if events.iter().any(|e| matches!(e, DecEvent::Ended { key } if *key == last)) && render.is_drained() {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "did not finish: {events:?}");
            total += r.render(&render, &mut out, 2, 0.0, |s| s) as u64;
            if render.take_advanced() {
                crossings.push(total);
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        (crossings, total)
    }

    #[test]
    fn chained_switches_are_crossed_where_each_source_starts() {
        let fx =
            AudioEffects { crossfade_ms: 0, gapless: true, equalizer: EqSettings::default(), ..Default::default() };
        // The second source is shorter than the ring (400 ms): its successor
        // waits until the output reaches it.
        let secs = [1.0, 0.15, 1.0, 0.5];
        let (crossings, total) = chain_crossings("chain", &secs, fx);
        let frames: Vec<u64> = secs.iter().map(|s| (s * RATE as f32) as u64).collect();
        let starts: Vec<u64> = frames.iter().scan(0, |at, f| Some(std::mem::replace(at, *at + f))).skip(1).collect();
        assert_eq!(crossings.len(), starts.len(), "crossings {crossings:?}, sources start at {starts:?}");
        for (crossed, start) in crossings.iter().zip(&starts) {
            assert!((*start..start + 480 + 100).contains(crossed), "crossed at {crossed}, source starts at {start}");
        }
        let expected: u64 = frames.iter().sum();
        assert!(total.abs_diff(expected) < 100, "total {total} vs {expected}");
    }

    #[test]
    fn chained_crossfades_are_crossed_where_each_fade_starts() {
        let fx =
            AudioEffects { crossfade_ms: 2_000, gapless: true, equalizer: EqSettings::default(), ..Default::default() };
        let (crossings, total) = chain_crossings("xfade_chain", &[31.0, 31.0, 31.0], fx);
        // Each fade starts 2 s before the end of the source it leaves.
        let starts = [29 * u64::from(RATE), 58 * u64::from(RATE)];
        assert_eq!(crossings.len(), starts.len(), "crossings {crossings:?}, fades start at {starts:?}");
        for (crossed, start) in crossings.iter().zip(&starts) {
            assert!(crossed.abs_diff(*start) < u64::from(RATE) / 20, "crossed at {crossed}, fade starts at {start}");
        }
        let expected = 89 * u64::from(RATE);
        assert!(total.abs_diff(expected) < u64::from(RATE) / 10, "total {total} vs {expected}");
    }

    #[test]
    fn crossfade_overlaps_the_tracks_at_constant_power() {
        let fx =
            AudioEffects { crossfade_ms: 2_000, gapless: true, equalizer: EqSettings::default(), ..Default::default() };
        let run = play_pair("crossfade", 31.0, fx);
        assert!(run.events.iter().any(|e| matches!(e, DecEvent::Advancing { from: 1, to: 2 })), "{:?}", run.events);
        // 31 s + 31 s - 2 s of overlap.
        let expected = 60 * u64::from(RATE);
        assert!(run.total.abs_diff(expected) < u64::from(RATE) / 20, "total {} vs {expected}", run.total);
        // The decoder switches ~2 s before the end of a (it runs one ring ahead of the output).
        let at_s = run.advancing_at.expect("advancing seen") as f32 / RATE as f32;
        assert!((28.0..29.2).contains(&at_s), "switch at {at_s} s");
        // Two uncorrelated sines at 0.5 with equal-power curves: ~0.35 RMS throughout, no clipping.
        assert!(run.peak <= 0.75, "peak {}", run.peak);
        let inner = &run.rms[1..run.rms.len() - 1];
        let (lo, hi) = inner.iter().fold((f32::MAX, 0.0f32), |(lo, hi), r| (lo.min(*r), hi.max(*r)));
        assert!(lo > 0.25 && hi < 0.45, "rms range {lo}..{hi}");
    }

    #[test]
    fn equalizer_applies_to_decoded_audio() {
        let inner_mean = |run: &Run| {
            let inner = &run.rms[2..run.rms.len() - 2];
            inner.iter().sum::<f32>() / inner.len() as f32
        };
        // Flat bands with a -6 dB preamp: half the level of the 0.5 sines (0.35 RMS).
        let mut flat = EqSettings::from_preset("flat");
        flat.preamp_db = -6.0;
        let fx = AudioEffects { crossfade_ms: 0, gapless: true, equalizer: flat, ..Default::default() };
        let level = inner_mean(&play_pair("eq_flat", 1.0, fx));
        assert!((0.16..0.19).contains(&level), "flat -6 dB: {level}");
        // "Competitive" also cuts the 440/660 Hz tones by a few dB.
        let fx = AudioEffects {
            crossfade_ms: 0,
            gapless: true,
            equalizer: EqSettings::from_preset("competitive"),
            ..Default::default()
        };
        let cut = inner_mean(&play_pair("eq_comp", 1.0, fx));
        assert!((0.15..0.3).contains(&cut), "competitive: {cut}");
    }

    #[test]
    fn nightcore_plays_faster_and_slowed_slower() {
        let frames = |name: &str, sound| {
            let fx = AudioEffects { gapless: true, sound, ..Default::default() };
            play_pair(name, 1.0, fx).total as f64 / f64::from(RATE)
        };
        let normal = frames("fx_none", gengfi_model::settings::SoundEffect::None);
        let fast = frames("fx_nightcore", gengfi_model::settings::SoundEffect::Nightcore);
        let slow = frames("fx_slowed", gengfi_model::settings::SoundEffect::SlowedReverb);
        assert!((fast / normal - 0.8).abs() < 0.05, "nightcore: {fast} s vs {normal} s");
        assert!((slow / normal - 1.0 / 0.85).abs() < 0.06, "slowed: {slow} s vs {normal} s");
    }
}
