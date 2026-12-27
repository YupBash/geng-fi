//! Control thread: the playback state machine. It never blocks on I/O (the
//! decoder thread does), so commands are always handled within a tick.

use super::decoder::DecoderThread;
use super::{CtlCmd, DECODER_STACK, DecCmd, DecEvent, EngineShared, new_interrupt};
use crate::config::AudioConfig;
use crate::loader::{LoadProgress, LoaderContext};
use crate::output::{AudioOutput, OutputEvent, OutputFormat, RenderShared, create_output};
use crate::resample::render_channels;
use crossbeam_channel::{Receiver, Sender, select};
use gengfi_model::service::{AudioEvent, AudioState, AudioStatus};
use gengfi_model::{GengfiError, Result};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Housekeeping period (state, position, device events, idle close).
const TICK: Duration = Duration::from_millis(25);
/// The same with the device closed and nothing to play: only the choice of
/// another output is left to notice (commands wake the thread at once).
const IDLE_TICK: Duration = Duration::from_secs(1);
/// Minimum interval between `Position` events while playing (<= 4 Hz).
const POSITION_INTERVAL: Duration = Duration::from_millis(250);

/// The loaded source as seen by the state machine.
#[derive(Debug)]
struct Current {
    key: u64,
    state: AudioState,
    want_play: bool,
    loaded: bool,
    decoder_ended: bool,
    duration_ms: Option<u64>,
    /// Seek sent to the decoder, not confirmed yet.
    seek_target: Option<u64>,
    start_ms: u64,
}

/// What `DecEvent::Loaded` reported for a source.
#[derive(Debug)]
struct LoadedInfo {
    duration_ms: Option<u64>,
    source_rate: u32,
    codec: String,
    progress: LoadProgress,
    cached: bool,
}

/// A gapless / crossfade transition the output has not reached yet.
#[derive(Debug)]
struct PendingAdvance {
    from: u64,
    to: u64,
    /// The next source's `Loaded` report, kept until the switch.
    loaded: Option<LoadedInfo>,
}

pub(super) struct Control {
    config: AudioConfig,
    render: Arc<RenderShared>,
    shared: Arc<EngineShared>,
    rx: Receiver<CtlCmd>,
    events: Sender<AudioEvent>,
    dec_tx: Sender<DecCmd>,
    dec_rx: Receiver<DecEvent>,
    interrupt: Arc<AtomicUsize>,
    output: Box<dyn AudioOutput>,
    format: OutputFormat,
    decoder: Option<JoinHandle<()>>,
    cur: Option<Current>,
    advance: Option<PendingAdvance>,
    /// The output crossed a boundary before its `Advancing` arrived.
    crossed_early: bool,
    idle_since: Option<Instant>,
    last_position: Instant,
}

impl Control {
    /// Creates the output (format query only), the ring and the decoder thread.
    pub fn start(
        config: AudioConfig,
        ctx: LoaderContext,
        render: Arc<RenderShared>,
        shared: Arc<EngineShared>,
        rx: Receiver<CtlCmd>,
        events: Sender<AudioEvent>,
    ) -> Result<Self> {
        let output = create_output(&config, render.clone());
        let format = output.format();
        let producer = render.install_ring(
            format.sample_rate,
            render_channels(usize::from(format.channels)),
            config.buffer_ms_clamped(),
        );
        {
            let mut diag = shared.diag.lock();
            diag.device = output.device_name();
            diag.format = format;
        }
        let interrupt = new_interrupt();
        let (dec_tx, dec_cmd_rx) = crossbeam_channel::unbounded();
        let (dec_ev_tx, dec_rx) = crossbeam_channel::unbounded();
        let thread = DecoderThread::new(
            dec_cmd_rx,
            dec_ev_tx,
            render.clone(),
            ctx,
            config.clone(),
            interrupt.clone(),
            producer,
            format,
        );
        let decoder = std::thread::Builder::new()
            .name("gengfi-audio-dec".into())
            .stack_size(DECODER_STACK)
            .spawn(move || thread.run())
            .map_err(|e| GengfiError::audio(format!("cannot spawn decoder thread: {e}")))?;
        Ok(Self {
            config,
            render,
            shared,
            rx,
            events,
            dec_tx,
            dec_rx,
            interrupt,
            output,
            format,
            decoder: Some(decoder),
            cur: None,
            advance: None,
            crossed_early: false,
            idle_since: None,
            last_position: Instant::now(),
        })
    }

    /// Thread body.
    pub fn run(mut self) {
        loop {
            select! {
                recv(self.rx) -> cmd => match cmd {
                    Ok(cmd) => {
                        if !self.command(cmd) {
                            break;
                        }
                    }
                    Err(_) => break,
                },
                recv(self.dec_rx) -> ev => match ev {
                    Ok(ev) => self.decoder_event(ev),
                    // The decoder thread is gone: a closed channel is always
                    // ready and would spin this loop.
                    Err(_) => self.dec_rx = crossbeam_channel::never(),
                },
                default(self.tick_period()) => {},
            }
            self.tick();
        }
        self.shutdown();
    }

    fn tick_period(&self) -> Duration {
        if self.output.is_open() || self.playing() { TICK } else { IDLE_TICK }
    }

    /// Playing, or about to.
    fn playing(&self) -> bool {
        self.cur.as_ref().is_some_and(|c| {
            c.want_play && !matches!(c.state, AudioState::Error | AudioState::Ended | AudioState::Idle)
        })
    }

    fn shutdown(&mut self) {
        self.to_decoder(DecCmd::Shutdown);
        if let Some(handle) = self.decoder.take() {
            let _ = handle.join();
        }
        self.output.close();
    }

    fn to_decoder(&self, cmd: DecCmd) {
        // Counted before sending: while the count is non-zero a decoder blocked
        // on network data aborts its read and processes the command.
        self.interrupt.fetch_add(1, Ordering::AcqRel);
        if self.dec_tx.send(cmd).is_err() {
            self.interrupt.fetch_sub(1, Ordering::AcqRel);
        }
    }

    fn emit(&self, ev: AudioEvent) {
        if self.events.try_send(ev).is_err() {
            tracing::debug!("audio event dropped (consumer too slow)");
        }
    }

    fn set_state(&mut self, state: AudioState) {
        let Some(c) = self.cur.as_mut() else { return };
        if c.state != state {
            c.state = state;
            let key = c.key;
            // Status first, so a consumer reacting to the event sees the new state.
            self.publish_status();
            self.emit(AudioEvent::StateChanged { key, state });
        }
    }

    /// Copies the state machine into the shared status (byte counters are
    /// filled live by `AudioEngine::status`).
    fn publish_status(&self) {
        let status = match &self.cur {
            Some(c) => AudioStatus {
                key: Some(c.key),
                state: c.state,
                position_ms: self.position(),
                duration_ms: c.duration_ms,
                downloaded_bytes: 0,
                total_bytes: None,
            },
            None => AudioStatus::default(),
        };
        *self.shared.status.lock() = status;
    }

    fn position(&self) -> u64 {
        match &self.cur {
            Some(c) if !c.loaded => c.seek_target.unwrap_or(c.start_ms),
            Some(c) => c.seek_target.unwrap_or_else(|| self.render.position_ms()),
            None => 0,
        }
    }

    /// Opens/starts the device; reports a failure as a source error.
    fn ensure_started(&mut self) {
        if let Err(e) = self.output.start() {
            tracing::warn!(error = %e, "cannot start audio output");
            let position_ms = self.position();
            if let Some(c) = self.cur.as_mut() {
                c.want_play = false;
                let key = c.key;
                self.emit(AudioEvent::Error { key, error: e, position_ms });
                self.set_state(AudioState::Error);
            }
        }
    }

    /// Returns `false` on shutdown.
    fn command(&mut self, cmd: CtlCmd) -> bool {
        match cmd {
            CtlCmd::Load(req) => {
                let key = req.key;
                let autoplay = req.autoplay;
                // Silence the previous source right away.
                self.advance = None;
                self.crossed_early = false;
                self.render.flush(req.start_ms);
                self.cur = Some(Current {
                    key,
                    state: AudioState::Idle,
                    want_play: autoplay,
                    loaded: false,
                    decoder_ended: false,
                    duration_ms: None,
                    seek_target: None,
                    start_ms: req.start_ms,
                });
                {
                    let mut diag = self.shared.diag.lock();
                    diag.progress = None;
                    diag.codec = None;
                    diag.source_rate = None;
                }
                self.set_state(AudioState::Loading);
                self.to_decoder(DecCmd::Load(req));
                if autoplay {
                    self.ensure_started();
                } else {
                    self.output.pause();
                }
            }
            CtlCmd::Preload(req) => {
                if self.cur.as_ref().is_none_or(|c| c.key != req.key) {
                    self.to_decoder(DecCmd::Preload(req));
                }
            }
            CtlCmd::Play => {
                let Some(c) = self.cur.as_mut() else { return true };
                if c.state == AudioState::Error {
                    return true;
                }
                if c.state == AudioState::Ended {
                    // Replay from the start.
                    c.decoder_ended = false;
                    c.seek_target = Some(0);
                    let key = c.key;
                    self.render.flush(0);
                    self.to_decoder(DecCmd::Seek { key, position_ms: 0 });
                }
                if let Some(c) = self.cur.as_mut() {
                    c.want_play = true;
                }
                self.ensure_started();
            }
            CtlCmd::Pause => {
                let Some(c) = self.cur.as_mut() else { return true };
                c.want_play = false;
                let loaded = c.loaded && c.state != AudioState::Error && c.state != AudioState::Ended;
                self.output.pause();
                if loaded {
                    self.set_state(AudioState::Paused);
                }
            }
            CtlCmd::Stop => {
                self.advance = None;
                self.crossed_early = false;
                if let Some(c) = self.cur.take() {
                    self.to_decoder(DecCmd::Stop);
                    self.render.flush(0);
                    self.output.pause();
                    self.shared.diag.lock().progress = None;
                    self.publish_status();
                    self.emit(AudioEvent::StateChanged { key: c.key, state: AudioState::Idle });
                }
            }
            CtlCmd::Seek(ms) => {
                if self.advance.is_some() {
                    // The output is about to switch to the next source (< one ring).
                    return true;
                }
                let Some(c) = self.cur.as_mut() else { return true };
                if c.state == AudioState::Error {
                    return true;
                }
                let ms = c.duration_ms.map_or(ms, |d| ms.min(d));
                c.seek_target = Some(ms);
                c.decoder_ended = false;
                let (key, was_ended) = (c.key, c.state == AudioState::Ended);
                self.render.flush(ms);
                self.to_decoder(DecCmd::Seek { key, position_ms: ms });
                if was_ended {
                    self.set_state(AudioState::Paused);
                }
            }
            CtlCmd::CancelPreload => self.to_decoder(DecCmd::CancelPreload),
            CtlCmd::Effects(fx) => self.to_decoder(DecCmd::Effects(fx)),
            CtlCmd::Shutdown => return false,
        }
        true
    }

    /// Applies a source's `Loaded` report to the current source.
    fn apply_loaded(&mut self, key: u64, info: LoadedInfo) {
        let LoadedInfo { duration_ms, source_rate, codec, progress, cached } = info;
        tracing::debug!(key, ?duration_ms, source_rate, codec, cached, "audio source loaded");
        {
            let mut diag = self.shared.diag.lock();
            diag.progress = Some(progress);
            diag.codec = Some(codec);
            diag.source_rate = (source_rate > 0).then_some(source_rate);
        }
        let want_play = match self.cur.as_mut() {
            Some(c) => {
                c.loaded = true;
                c.duration_ms = duration_ms;
                c.want_play
            }
            None => false,
        };
        self.emit(AudioEvent::Loaded { key, duration_ms });
        if want_play {
            self.ensure_started();
            self.set_state(AudioState::Buffering);
        } else {
            self.set_state(AudioState::Paused);
        }
    }

    /// The output reached the next source: it becomes the current one.
    fn finish_advance(&mut self) {
        let Some(p) = self.advance.take() else { return };
        let Some(prev) = self.cur.as_ref().filter(|c| c.key == p.from) else { return };
        let (want_play, state) = (prev.want_play, prev.state);
        self.cur = Some(Current {
            key: p.to,
            state,
            want_play,
            loaded: false,
            decoder_ended: false,
            duration_ms: None,
            seek_target: None,
            start_ms: 0,
        });
        tracing::debug!(from = p.from, to = p.to, "advanced to the preloaded source");
        self.emit(AudioEvent::Advanced { from_key: p.from, to_key: p.to });
        self.emit(AudioEvent::StateChanged { key: p.to, state });
        self.last_position = Instant::now().checked_sub(POSITION_INTERVAL).unwrap_or_else(Instant::now);
        match p.loaded {
            Some(info) => self.apply_loaded(p.to, info),
            None => self.publish_status(),
        }
    }

    fn decoder_event(&mut self, ev: DecEvent) {
        let next = self.advance.as_ref().map(|p| p.to);
        if let DecEvent::Loaded { key, duration_ms, source_rate, codec, progress, cached } = ev {
            let info = LoadedInfo { duration_ms, source_rate, codec, progress, cached };
            if next == Some(key) {
                if let Some(p) = self.advance.as_mut() {
                    p.loaded = Some(info);
                }
            } else if self.cur.as_ref().is_some_and(|c| c.key == key) {
                self.apply_loaded(key, info);
            }
            return;
        }
        // Anything else about the next source means the switch happened.
        if next.is_some() && next == decoder_event_key(&ev) {
            self.finish_advance();
        }
        let current = self.cur.as_ref().map(|c| c.key);
        match ev {
            DecEvent::Advancing { from, to } if current == Some(from) || next == Some(from) => {
                if next == Some(from) {
                    // A short source: the decoder moved its boundary on before
                    // the output's crossing into `from` was seen, so that
                    // crossing will never be reported. Switch now.
                    let _ = self.render.take_advanced();
                    self.finish_advance();
                }
                self.advance = Some(PendingAdvance { from, to, loaded: None });
                if std::mem::take(&mut self.crossed_early) {
                    self.finish_advance();
                }
            }
            DecEvent::Seeked { key, position_ms } if current == Some(key) => {
                if let Some(c) = self.cur.as_mut() {
                    c.seek_target = None;
                }
                self.last_position = Instant::now();
                self.emit(AudioEvent::Position { key, position_ms });
            }
            DecEvent::Ended { key } if current == Some(key) => {
                if let Some(c) = self.cur.as_mut() {
                    c.decoder_ended = true;
                }
            }
            DecEvent::Failed { key, error, position_ms } if current == Some(key) => {
                if let Some(c) = self.cur.as_mut() {
                    c.want_play = false;
                }
                self.output.pause();
                self.emit(AudioEvent::Error { key, error, position_ms });
                self.set_state(AudioState::Error);
            }
            DecEvent::Preloaded { key } => self.emit(AudioEvent::Preloaded { key }),
            // Also for a source decoded ahead (gapless): the player keeps it for later.
            DecEvent::Tempo { key, tempo } => self.emit(AudioEvent::Tempo { key, tempo }),
            _ => {}
        }
    }

    fn tick(&mut self) {
        if self.render.take_advanced() {
            if self.advance.is_some() {
                self.finish_advance();
            } else {
                self.crossed_early = true;
            }
        }
        while let Some(ev) = self.output.poll_event() {
            match ev {
                OutputEvent::DeviceChanged { name, format } => {
                    tracing::info!(device = %name, ?format, "audio device changed");
                    {
                        let mut diag = self.shared.diag.lock();
                        diag.device = Some(name.clone());
                        diag.format = format;
                    }
                    if format != self.format {
                        self.format = format;
                        self.to_decoder(DecCmd::Reconfigure(format));
                    }
                    self.emit(AudioEvent::DeviceChanged { name });
                }
                OutputEvent::Failed(message) => {
                    let position_ms = self.position();
                    if let Some(c) = self.cur.as_mut() {
                        c.want_play = false;
                        let key = c.key;
                        self.emit(AudioEvent::Error { key, error: GengfiError::audio(message), position_ms });
                        self.set_state(AudioState::Error);
                    }
                }
            }
        }

        let position = self.position();
        if let Some(c) = self.cur.as_ref()
            && c.loaded
            && !matches!(c.state, AudioState::Error)
        {
            let key = c.key;
            if c.want_play {
                if c.decoder_ended && c.seek_target.is_none() && self.render.is_drained() {
                    if let Some(c) = self.cur.as_mut() {
                        c.want_play = false;
                    }
                    self.output.pause();
                    self.set_state(AudioState::Ended);
                    self.emit(AudioEvent::EndOfTrack { key });
                } else if self.render.is_starved() || c.seek_target.is_some() {
                    self.set_state(AudioState::Buffering);
                } else {
                    self.set_state(AudioState::Playing);
                }
            } else if c.state != AudioState::Ended {
                self.set_state(AudioState::Paused);
            }
            if self.cur.as_ref().is_some_and(|c| c.state == AudioState::Playing)
                && self.last_position.elapsed() >= POSITION_INTERVAL
            {
                self.last_position = Instant::now();
                self.emit(AudioEvent::Position { key, position_ms: position });
            }
        }

        let playing = self.playing();
        self.publish_status();

        // Release the device after a grace period without playback.
        if self.output.is_open() && !playing {
            let since = *self.idle_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= Duration::from_secs(self.config.close_device_after_idle_secs) {
                self.output.close();
                self.idle_since = None;
            }
        } else {
            self.idle_since = None;
        }
        self.shared.diag.lock().device_open = self.output.is_open();
    }
}

/// The source a decoder event is about.
fn decoder_event_key(ev: &DecEvent) -> Option<u64> {
    match ev {
        DecEvent::Loaded { key, .. }
        | DecEvent::Seeked { key, .. }
        | DecEvent::Ended { key }
        | DecEvent::Failed { key, .. }
        | DecEvent::Preloaded { key }
        | DecEvent::Tempo { key, .. } => Some(*key),
        DecEvent::Advancing { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::OutputKind;

    /// A control state machine driven by hand (its decoder thread stays idle),
    /// playing source 1.
    fn control() -> (Control, Arc<RenderShared>, Receiver<AudioEvent>) {
        let config = AudioConfig { output: OutputKind::Null, ..Default::default() };
        let ctx = LoaderContext::new(&config);
        let render = Arc::new(RenderShared::new());
        let (_cmd_tx, cmd_rx) = crossbeam_channel::unbounded();
        let (ev_tx, ev_rx) = crossbeam_channel::unbounded();
        let shared = Arc::new(EngineShared::default());
        let mut ctl = Control::start(config, ctx, render.clone(), shared, cmd_rx, ev_tx).unwrap();
        ctl.cur = Some(Current {
            key: 1,
            state: AudioState::Playing,
            want_play: true,
            loaded: true,
            decoder_ended: false,
            duration_ms: Some(10_000),
            seek_target: None,
            start_ms: 0,
        });
        (ctl, render, ev_rx)
    }

    /// The output reaches the pending boundary (a rebuilt ring completes it).
    fn cross(render: &RenderShared) {
        drop(render.install_ring(48_000, 2, 400));
    }

    fn advanced(events: &Receiver<AudioEvent>) -> Vec<(u64, u64)> {
        events
            .try_iter()
            .filter_map(|e| match e {
                AudioEvent::Advanced { from_key, to_key } => Some((from_key, to_key)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_switch_announced_before_the_previous_crossing_is_seen_is_kept() {
        let (mut ctl, render, events) = control();
        render.set_boundary(48_000);
        ctl.decoder_event(DecEvent::Advancing { from: 1, to: 2 });
        cross(&render);
        // 2 is short: the decoder already moves on to 3 before the next tick.
        render.set_boundary(4_800);
        ctl.decoder_event(DecEvent::Advancing { from: 2, to: 3 });
        ctl.tick();
        cross(&render);
        ctl.tick();
        assert_eq!(advanced(&events), [(1, 2), (2, 3)]);
        assert_eq!(ctl.cur.as_ref().map(|c| c.key), Some(3));
        ctl.shutdown();
    }

    #[test]
    fn sleeps_once_nothing_plays_and_the_device_is_closed() {
        let (mut ctl, _render, _events) = control();
        assert_eq!(ctl.tick_period(), TICK);
        ctl.command(CtlCmd::Play);
        ctl.command(CtlCmd::Pause);
        assert_eq!(ctl.tick_period(), TICK, "the open device is still to be closed");
        ctl.output.close();
        assert_eq!(ctl.tick_period(), IDLE_TICK);
        ctl.command(CtlCmd::Play);
        assert_eq!(ctl.tick_period(), TICK);
        ctl.shutdown();
    }

    #[test]
    fn a_crossing_before_the_switch_is_announced_is_kept() {
        let (mut ctl, render, events) = control();
        // Almost nothing queued: the output gets to 2 before the control hears of it.
        render.set_boundary(10);
        cross(&render);
        ctl.tick();
        ctl.decoder_event(DecEvent::Advancing { from: 1, to: 2 });
        ctl.tick();
        assert_eq!(advanced(&events), [(1, 2)]);
        ctl.shutdown();
    }
}
