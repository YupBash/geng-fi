//! Decoder thread: owns the current source (loader + decoder + resampler) and
//! the ring producer, and keeps the ring full. Preloads are probed on a helper
//! thread and handed over when the matching `Load` arrives.

use super::source::Prepared;
use super::{DecCmd, DecEvent};
use crate::config::AudioConfig;
use crate::decode::DecodeError;
use crate::loader::LoaderContext;
use crate::output::OutputFormat;
use crate::output::render::{RenderShared, push_frames};
use crate::resample::{Resampler, map_channels, render_channels};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use legato_model::{AudioSource, LegatoError, LoadRequest};
use rtrb::Producer;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const PRELOAD_STACK: usize = 1024 * 1024;
/// Wait when there is nothing to decode (commands still wake the thread).
const IDLE_WAIT: Duration = Duration::from_millis(100);
/// Poll period while waiting for a preload to finish probing.
const PRELOAD_POLL: Duration = Duration::from_millis(10);

/// What the main loop should do after a step.
enum Step {
    /// More work is ready: loop immediately.
    Busy,
    /// Wait for a command or the timeout.
    Wait(Duration),
    /// The active source failed.
    Fail(LegatoError),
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
    Audio(Result<(), LegatoError>),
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
    /// A read was interrupted: the decoder must be re-created.
    dirty: bool,
    /// Seek requested by the user, applied by the next step.
    want_seek: Option<u64>,
    eof: bool,
    ended_sent: bool,
}

impl Active {
    fn new(request: LoadRequest, opening: Opening) -> Self {
        let want_seek = (request.start_ms > 0).then_some(request.start_ms);
        Self {
            request,
            source: None,
            opening: Some(opening),
            resampler: None,
            mapped: Vec::new(),
            pending: Vec::new(),
            pending_pos: 0,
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
        Self { rx, events, render, ctx, config, interrupt, producer, format, active: None, preload: None }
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
            match self.step() {
                Step::Busy => {}
                Step::Fail(e) => self.fail(e),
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
                self.render.flush(0);
            }
            DecCmd::Reconfigure(format) => self.reconfigure(format),
            DecCmd::Shutdown => return false,
        }
        true
    }

    fn load(&mut self, request: LoadRequest) {
        self.active = None;
        self.render.flush(request.start_ms);
        self.render.set_track_gain_db(request.gain_db);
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
        let spawned = std::thread::Builder::new()
            .name("legato-audio-pre".into())
            .stack_size(PRELOAD_STACK)
            .spawn(move || {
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
        let position = self.render.position_ms();
        self.format = format;
        self.producer =
            self.render.install_ring(format.sample_rate, self.render_channels(), self.config.buffer_ms_clamped());
        if let Some(a) = self.active.as_mut() {
            a.resampler = None;
            a.clear_pending();
            a.want_seek = Some(position);
            a.ended_sent = false;
        }
    }

    fn fail(&mut self, error: LegatoError) {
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
        let out_rate = self.format.sample_rate;
        let quality = self.config.resampler;
        let Self { active, events, render, producer, ctx, interrupt, preload, .. } = self;
        let Some(a) = active.as_mut() else {
            return Step::Wait(if preload.is_some() { PRELOAD_POLL } else { IDLE_WAIT });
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
                Err(e) => return Step::Fail(e.into_legato()),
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
                Err(e) => return Step::Fail(e.into_legato()),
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
                    let _ = events.send(DecEvent::Seeked { key: a.request.key, position_ms: actual });
                    Step::Busy
                }
                Err(DecodeError::Interrupted) => {
                    a.dirty = true;
                    Step::Busy
                }
                Err(e) => Step::Fail(e.into_legato()),
            };
        }

        // 3. Move pending samples into the ring.
        if a.pending_pos < a.pending.len() {
            a.pending_pos += push_frames(producer, &a.pending[a.pending_pos..], rch);
            if a.pending_pos < a.pending.len() {
                return Step::Wait(ring_wait);
            }
            a.pending.clear();
            a.pending_pos = 0;
        }
        if a.ended_sent {
            return Step::Wait(IDLE_WAIT);
        }
        if a.eof {
            render.set_eos();
            a.ended_sent = true;
            let _ = events.send(DecEvent::Ended { key: a.request.key });
            return Step::Busy;
        }

        // 4. Decode one packet into `pending`.
        let Active { mapped, pending, resampler, eof, dirty, .. } = a;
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
            Decoded::Audio(Ok(())) => return Step::Busy,
            Decoded::Audio(Err(e)) => return Step::Fail(e),
            // End of stream, unless a read was aborted (formats may report that as the end).
            Decoded::End if !src.slot.is_raised() => Ok(()),
            Decoded::End => Err(DecodeError::Interrupted),
            Decoded::Error(e) => Err(src.refine_error(e)),
        };
        match outcome {
            Ok(()) => {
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
            Err(e) => Step::Fail(e.into_legato()),
        }
    }
}
