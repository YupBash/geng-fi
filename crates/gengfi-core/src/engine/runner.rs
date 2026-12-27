//! The engine thread: owns the audio backend and drives the player state machine.

use super::fetch::{self, FetchRequest, LoadedTracks};
use super::worker::{Job, WorkerPool};
use super::{Msg, Shared};
use crate::bus::EventBus;
use crate::config::{EngineConfig, volume_to_gain};
use crate::queue::{Queue, Step};
use crate::segments::{self, Segment};
use crate::session::Session;
use crate::stats::{self, StatsStore};
use crate::store;
use crate::stream_cache::StreamCache;
use crossbeam_channel::{Receiver, Sender, select};
use gengfi_model::diagnostics::AudioDiagnostics;
use gengfi_model::service::{AudioBackend, AudioEvent, AudioState, Catalog, StreamResolver};
use gengfi_model::time::{now_ms, now_secs};
use gengfi_model::{
    AudioCodec, AudioEffects, AudioSource, AutoplayMode, BlockTarget, Blocklist, Command, EnqueuePosition, Equalizer,
    ErrorKind, Event, GengfiError, LikeStatus, LoadRequest, OriginKind, PlaybackSettings, PlaybackStatus,
    PlayerSnapshot, QueueOrigin, RepeatMode, Result, SleepTimer, StreamInfo, StreamPreferences, StreamSummary, Track,
    TrackKind, VideoId,
};
use parking_lot::Mutex;
use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Engine tick period (timers, prefetch, history, session saves).
pub(crate) const TICK: Duration = Duration::from_millis(250);
/// The same while nothing plays and nothing is due (results and commands wake
/// the thread at once).
const IDLE_TICK: Duration = Duration::from_secs(1);
/// Delay before skipping a track that failed to play.
const ERROR_SKIP_DELAY: Duration = Duration::from_millis(1500);
/// Playback stops after this many failures in a row.
const MAX_CONSECUTIVE_FAILURES: u32 = 3;
/// Waits before trying the same track again while the network is down (about
/// two and a half minutes in all), then playback pauses where it is.
const NETWORK_RETRY_DELAYS_S: [u64; 9] = [1, 2, 4, 8, 15, 30, 30, 30, 30];
/// Re-resolutions allowed per play for expired stream URLs.
const MAX_EXPIRY_RETRIES: u32 = 2;
/// Minimum interval between two session saves after a change.
const SAVE_DEBOUNCE: Duration = Duration::from_secs(5);
/// Minimum interval between two saves caused by position progress only.
const POSITION_SAVE_INTERVAL: Duration = Duration::from_secs(30);
/// Autoplay skips recommendations already among the last N entries.
const AUTOPLAY_DEDUPE_WINDOW: usize = 50;
/// Worker threads for blocking backend calls.
const WORKER_THREADS: usize = 3;
/// The sleep timer fades the volume out over this last stretch.
const SLEEP_FADE: Duration = Duration::from_secs(10);
/// Playback settings file (in the data directory).
const SETTINGS_FILE: &str = "playback_settings.json";
/// Blocklist file (in the data directory).
const BLOCKLIST_FILE: &str = "blocklist.json";
/// A segment is skipped only if more than this remains of it.
const SEGMENT_MIN_REMAINING_MS: u64 = 400;

/// What a stream resolution is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Purpose {
    /// Play the current entry, from the position in the snapshot when the
    /// stream arrives (a seek made meanwhile is kept).
    Play,
    Prefetch,
}

/// Results posted by worker jobs.
pub(crate) enum WorkResult {
    Resolved {
        item_id: u64,
        video_id: VideoId,
        purpose: Purpose,
        result: Result<StreamInfo>,
    },
    Tracks {
        request: u64,
        result: Result<LoadedTracks>,
    },
    /// A stream lookup given up for a newer one.
    Superseded,
    /// `generation` is the `tracks_request` the radio was asked under.
    Autoplay {
        generation: u64,
        result: Result<Vec<Track>>,
    },
    Rated {
        video_id: VideoId,
        rating: LikeStatus,
        result: Result<()>,
    },
    Reported {
        video_id: VideoId,
        result: Result<()>,
    },
    Segments {
        item_id: u64,
        video_id: VideoId,
        result: Result<Vec<Segment>>,
    },
    Panicked(String),
}

/// The source currently loaded in the audio backend.
#[derive(Clone, Debug)]
struct ActiveLoad {
    key: u64,
    item_id: u64,
    video_id: VideoId,
}

/// A source preloaded in the audio backend for the next entry.
#[derive(Clone, Copy, Debug)]
struct Preloaded {
    item_id: u64,
    key: u64,
}

/// Non-music segments of the current entry.
struct SegmentState {
    item_id: u64,
    video_id: VideoId,
    list: Vec<Segment>,
    skipped: Vec<bool>,
}

/// Construction parameters of the engine thread.
pub(crate) struct RunnerParts {
    pub config: EngineConfig,
    pub catalog: Arc<dyn Catalog>,
    pub resolver: Arc<dyn StreamResolver>,
    pub audio: Box<dyn AudioBackend>,
    pub session_path: PathBuf,
    pub data_dir: PathBuf,
    pub shared: Arc<Shared>,
    pub commands: Receiver<Msg>,
}

pub(crate) struct Runner {
    cfg: EngineConfig,
    catalog: Arc<dyn Catalog>,
    resolver: Arc<dyn StreamResolver>,
    audio: Box<dyn AudioBackend>,
    session_path: PathBuf,
    queue: Arc<Mutex<Queue>>,
    bus: Arc<EventBus>,
    shared: Arc<Shared>,
    commands: Receiver<Msg>,
    results: Receiver<WorkResult>,
    pool: WorkerPool<WorkResult>,
    prefs: StreamPreferences,

    snap: PlayerSnapshot,
    want_play: bool,
    announced_item: Option<u64>,
    load: Option<ActiveLoad>,
    pending_resolve: Option<u64>,
    next_key: u64,
    stream_cache: StreamCache,
    preloaded: Option<Preloaded>,
    /// Tempo heard in a source decoded ahead (gapless), for when it plays.
    early_tempo: Option<(u64, gengfi_model::Tempo)>,
    prefetch_requested: Option<u64>,
    expiry_retries: u32,
    consecutive_failures: u32,
    skip_at: Option<Instant>,
    /// When to try the current track again after a network failure.
    retry_at: Option<Instant>,
    network_failures: usize,
    autoplay_inflight: bool,
    autoplay_attempted_for: Option<u64>,
    /// Listening history, read by the "Familiar" autoplay mode.
    stats: StatsStore,
    advance_after_autoplay: bool,
    /// Number of the last stream lookup for a song to play now.
    play_lookups: Arc<AtomicU64>,
    /// Bumped whenever the queue is replaced or cleared: results asked for
    /// before (tracks, autoplay) are dropped.
    tracks_request: u64,
    played: Duration,
    reported: bool,
    last_tick: Instant,
    last_position_event: Instant,
    last_diagnostics: Instant,
    dirty: bool,
    position_dirty: bool,
    last_save: Instant,

    settings_path: PathBuf,
    blocklist: Blocklist,
    blocklist_path: PathBuf,
    sleep_deadline: Option<Instant>,
    sleep_fading: bool,
    /// Voice-chat duck level in percent (100 = none). Never saved.
    duck_percent: u8,
    segments: Option<SegmentState>,
    http: ureq::Agent,
}

impl Runner {
    pub(crate) fn new(parts: RunnerParts) -> Self {
        let RunnerParts { config, catalog, resolver, audio, session_path, data_dir, shared, commands } = parts;
        let (results_tx, results): (Sender<WorkResult>, Receiver<WorkResult>) = crossbeam_channel::unbounded();
        let pool = WorkerPool::new(WORKER_THREADS, results_tx, WorkResult::Panicked);
        let snap =
            PlayerSnapshot { volume: config.default_volume.min(100), autoplay: config.autoplay, ..Default::default() };
        let now = Instant::now();
        let mut runner = Self {
            stream_cache: StreamCache::new(config.stream_cache_entries, config.stream_url_margin_secs),
            cfg: config,
            catalog,
            resolver,
            audio,
            session_path,
            queue: shared.queue.clone(),
            bus: shared.bus.clone(),
            shared,
            commands,
            results,
            pool,
            prefs: StreamPreferences::default(),
            snap,
            want_play: false,
            announced_item: None,
            load: None,
            pending_resolve: None,
            next_key: 1,
            preloaded: None,
            early_tempo: None,
            prefetch_requested: None,
            expiry_retries: 0,
            consecutive_failures: 0,
            skip_at: None,
            retry_at: None,
            network_failures: 0,
            autoplay_inflight: false,
            autoplay_attempted_for: None,
            advance_after_autoplay: false,
            play_lookups: Arc::default(),
            tracks_request: 0,
            played: Duration::ZERO,
            reported: false,
            last_tick: now,
            last_position_event: now,
            last_diagnostics: now,
            dirty: false,
            position_dirty: false,
            last_save: now,
            stats: StatsStore::new(data_dir.join("stats")),
            settings_path: data_dir.join(SETTINGS_FILE),
            blocklist: Blocklist::default(),
            blocklist_path: data_dir.join(BLOCKLIST_FILE),
            sleep_deadline: None,
            sleep_fading: false,
            duck_percent: 100,
            segments: None,
            http: store::http_agent(Duration::from_secs(8)),
        };
        if runner.cfg.restore_session {
            runner.restore_session();
        }
        runner.load_settings();
        runner.audio.set_volume(volume_to_gain(runner.snap.volume, runner.snap.muted));
        runner.refresh_queue_fields();
        runner.publish_snapshot();
        runner
    }

    /// Runs until shutdown (explicit, or every handle dropped).
    pub(crate) fn run(mut self) {
        let mut audio_rx = self.audio.events();
        let commands = self.commands.clone();
        let results = self.results.clone();
        loop {
            let tick = crossbeam_channel::at(self.last_tick + self.tick_period());
            select! {
                recv(commands) -> msg => match msg {
                    Ok(Msg::Command(cmd)) => self.guarded(|r| r.handle_command(cmd)),
                    Ok(Msg::Shutdown) | Err(_) => break,
                },
                recv(audio_rx) -> ev => match ev {
                    Ok(ev) => self.guarded(|r| r.handle_audio(ev)),
                    Err(_) => {
                        tracing::warn!("audio event channel closed");
                        audio_rx = crossbeam_channel::never();
                    }
                },
                recv(results) -> res => if let Ok(res) = res {
                    self.guarded(|r| r.handle_result(res));
                },
                recv(tick) -> _ => self.guarded(|r| r.on_tick()),
            }
        }
        self.finish();
    }

    fn tick_period(&self) -> Duration {
        let due = self.skip_at.is_some() || self.retry_at.is_some() || self.sleep_deadline.is_some();
        if due || self.dirty || self.snap.status.is_active() { TICK } else { IDLE_TICK }
    }

    /// Runs a handler, turning a panic (an engine bug) into an error event so
    /// playback control survives.
    fn guarded(&mut self, f: impl FnOnce(&mut Self)) {
        if let Err(p) = catch_unwind(AssertUnwindSafe(|| f(self))) {
            let msg = super::worker::panic_message(&*p);
            tracing::error!("engine handler panicked: {msg}");
            self.emit(Event::Error { error: GengfiError::internal(format!("engine error: {msg}")), video_id: None });
        }
        self.publish_snapshot();
    }

    fn finish(&mut self) {
        self.audio.stop();
        self.want_play = false;
        if self.snap.status.is_active() {
            self.snap.status = PlaybackStatus::Paused;
        }
        self.save_session();
        self.emit(Event::Shutdown);
    }

    // ---- snapshot & events ---------------------------------------------------------

    fn publish_snapshot(&mut self) {
        self.snap.captured_at_ms = now_ms();
        *self.shared.snapshot.write() = self.snap.clone();
    }

    /// Publishes the snapshot first, so a subscriber registering concurrently
    /// sees either the new state or the event.
    fn emit(&mut self, event: Event) {
        self.publish_snapshot();
        self.bus.publish(event);
    }

    fn set_status(&mut self, status: PlaybackStatus) {
        if self.snap.status != status {
            self.snap.status = status;
            self.dirty = true;
            self.emit(Event::StatusChanged { status });
        }
    }

    fn refresh_queue_fields(&mut self) {
        let q = self.queue.lock();
        self.snap.queue_len = q.len();
        self.snap.queue_version = q.version();
        self.snap.shuffle = q.shuffle();
        self.snap.index = q.current_index();
        self.snap.current = q.current().cloned();
    }

    /// Refreshes current entry fields and announces a track change.
    fn sync_current(&mut self) {
        self.refresh_queue_fields();
        let id = self.snap.current.as_ref().map(|c| c.id);
        if id != self.announced_item {
            self.announced_item = id;
            let (item, index) = (self.snap.current.clone(), self.snap.index);
            self.emit(Event::TrackChanged { item, index });
        }
    }

    fn after_queue_change(&mut self) {
        self.sync_current();
        self.dirty = true;
        // A stale preload is harmless but wasteful: forget it if the next entry changed.
        let (next, current) = {
            let q = self.queue.lock();
            (q.peek_next(self.snap.repeat).map(|i| i.id), q.current_id())
        };
        if self.prefetch_requested.is_some() && self.prefetch_requested != next && self.prefetch_requested != current {
            self.prefetch_requested = None;
            self.forget_preload();
        }
        let (version, len, current_index) = (self.snap.queue_version, self.snap.queue_len, self.snap.index);
        self.emit(Event::QueueChanged { version, len, current_index });
    }

    fn emit_modes(&mut self) {
        self.dirty = true;
        let (shuffle, repeat, autoplay) = (self.snap.shuffle, self.snap.repeat, self.snap.autoplay);
        self.emit(Event::ModeChanged { shuffle, repeat, autoplay });
    }

    fn emit_position(&mut self, force: bool) {
        let interval = Duration::from_millis(self.cfg.position_event_ms.max(50));
        if force || self.last_position_event.elapsed() >= interval {
            self.last_position_event = Instant::now();
            let (position_ms, duration_ms) = (self.snap.position_ms, self.snap.duration_ms);
            self.emit(Event::Position { position_ms, duration_ms });
        }
    }

    fn notice(&mut self, message: impl Into<String>) {
        self.emit(Event::Notice { message: message.into() });
    }

    fn error_event(&mut self, error: GengfiError, video_id: Option<VideoId>) {
        self.emit(Event::Error { error, video_id });
    }

    fn submit(&mut self, job: Job<WorkResult>) -> bool {
        let ok = self.pool.submit(job);
        if !ok {
            self.error_event(GengfiError::internal("engine is busy, try again"), None);
        }
        ok
    }

    // ---- commands --------------------------------------------------------------------

    fn handle_command(&mut self, cmd: Command) {
        match cmd {
            Command::Play => self.play(),
            Command::Pause => self.pause(),
            Command::TogglePlay => {
                if self.want_play && self.snap.status != PlaybackStatus::Stopped {
                    self.pause()
                } else {
                    self.play()
                }
            }
            Command::Stop => self.stop(),
            Command::Next => self.next(),
            Command::Previous => self.previous(),
            Command::Seek { position_ms } => self.seek(position_ms),
            Command::SeekBy { delta_ms } => {
                let target = self.snap.position_ms.saturating_add_signed(delta_ms);
                self.seek(target)
            }
            Command::SetVolume { volume } => self.set_volume(volume, self.snap.muted),
            Command::ChangeVolume { delta } => {
                let v = (i16::from(self.snap.volume) + i16::from(delta)).clamp(0, 100) as u8;
                self.set_volume(v, self.snap.muted)
            }
            Command::SetMuted { muted } => self.set_volume(self.snap.volume, muted),
            Command::ToggleMute => self.set_volume(self.snap.volume, !self.snap.muted),
            Command::SetDuck { percent } => self.set_duck(percent),
            Command::SetShuffle { enabled } => self.set_shuffle(enabled),
            Command::ToggleShuffle => self.set_shuffle(!self.snap.shuffle),
            Command::SetRepeat { mode } => self.set_repeat(mode),
            Command::CycleRepeat => self.set_repeat(self.snap.repeat.cycle()),
            Command::SetAutoplay { enabled } => {
                if self.snap.autoplay != enabled {
                    self.snap.autoplay = enabled;
                    self.emit_modes();
                }
            }
            Command::PlayTracks { tracks, start_index, origin_title } => {
                let origin = origin_title.map(|t| QueueOrigin { kind: OriginKind::Manual, id: None, title: Some(t) });
                self.tracks_request += 1; // supersede pending fetches
                let (tracks, start_index) = self.filter_blocked(tracks, start_index);
                self.queue.lock().replace(tracks, origin, start_index);
                self.want_play = true;
                self.after_queue_change();
                self.start_current(0);
            }
            Command::PlayPlaylist { playlist_id, start_index, shuffle } => {
                self.fetch_tracks(FetchRequest::Playlist { id: playlist_id, start_index, shuffle })
            }
            Command::PlayAlbum { album_id, start_index, shuffle } => {
                self.fetch_tracks(FetchRequest::Album { id: album_id, start_index, shuffle })
            }
            Command::PlayArtist { artist_id, shuffle } => {
                self.fetch_tracks(FetchRequest::Artist { id: artist_id, shuffle })
            }
            Command::PlayVideo { video_id } => self.fetch_tracks(FetchRequest::Video { id: video_id }),
            Command::StartRadio { video_id } => self.fetch_tracks(FetchRequest::Radio { seed: video_id }),
            Command::Enqueue { tracks, position } => self.enqueue(tracks, position),
            Command::SetUpNext { tracks, added } => {
                let (tracks, _) = self.filter_blocked(tracks, 0);
                {
                    let mut queue = self.queue.lock();
                    queue.clear(true);
                    queue.enqueue(tracks, None, EnqueuePosition::End);
                    queue.mark_added(added);
                }
                self.after_queue_change();
            }
            Command::RemoveFromQueue { item_id } => self.remove(item_id),
            Command::MoveInQueue { item_id, to_index } => {
                if self.queue.lock().move_item(item_id, to_index) {
                    self.after_queue_change();
                }
            }
            Command::ClearQueue { keep_current } => self.clear(keep_current),
            Command::PlayQueueItem { item_id } => {
                if self.queue.lock().jump(item_id) {
                    self.want_play = true;
                    self.after_queue_change();
                    self.start_current(0);
                }
            }
            Command::Rate { video_id, rating } => {
                match video_id.or_else(|| self.snap.current.as_ref().map(|c| c.track.video_id.clone())) {
                    Some(id) => self.rate(id, rating),
                    None => self.error_event(GengfiError::invalid("nothing is playing"), None),
                }
            }
            Command::ToggleLikeCurrent => match self.snap.current.as_ref().map(|c| c.track.clone()) {
                Some(track) => {
                    let rating = if track.like_status == Some(LikeStatus::Like) {
                        LikeStatus::Indifferent
                    } else {
                        LikeStatus::Like
                    };
                    self.rate(track.video_id, rating)
                }
                None => self.error_event(GengfiError::invalid("nothing is playing"), None),
            },
            Command::ShuffleQueue => {
                if self.queue.lock().shuffle_upcoming() {
                    self.after_queue_change();
                    self.notice("Queue shuffled");
                }
            }
            Command::SetSleepTimer { minutes, end_of_track } => self.set_sleep_timer(minutes, end_of_track),
            Command::Block { target } => self.block(target),
            Command::Unblock { target } => self.unblock(target),
            Command::SetPlaybackSettings { settings } => self.set_settings(settings),
            Command::SetEqOverride { preset } => {
                if self.snap.eq_override != preset {
                    self.snap.eq_override = preset;
                    self.apply_effects();
                    self.settings_changed();
                }
            }
            // Routed by the daemon; Shutdown is handled by the handle.
            Command::Overlay(_) | Command::ShowWindow | Command::Shutdown => {}
        }
    }

    fn play(&mut self) {
        self.want_play = true;
        self.skip_at = None;
        self.retry_at = None;
        if self.load.is_some() {
            self.audio.play();
            self.set_status(PlaybackStatus::Playing);
            return;
        }
        if self.pending_resolve.is_some() {
            self.set_status(PlaybackStatus::Loading);
            return;
        }
        let (has_current, empty) = {
            let q = self.queue.lock();
            (q.current_id().is_some(), q.is_empty())
        };
        if has_current {
            self.start_current(self.snap.position_ms);
        } else if !empty {
            self.queue.lock().advance(Step::Next, RepeatMode::Off);
            self.after_queue_change();
            self.start_current(0);
        }
    }

    fn pause(&mut self) {
        self.want_play = false;
        // No auto-skip after an error while paused: the next Play retries.
        self.skip_at = None;
        self.retry_at = None;
        // Even without a load of ours: the previous song plays on while the
        // stream of this one is looked up.
        self.audio.pause();
        if self.snap.status != PlaybackStatus::Stopped {
            self.set_status(PlaybackStatus::Paused);
        }
        self.emit_position(true);
    }

    fn stop(&mut self) {
        self.want_play = false;
        self.audio.stop();
        self.load = None;
        self.pending_resolve = None;
        self.skip_at = None;
        self.retry_at = None;
        self.advance_after_autoplay = false;
        self.segments = None;
        self.snap.position_ms = 0;
        self.snap.stream = None;
        self.snap.tempo = None;
        self.set_status(PlaybackStatus::Stopped);
        self.emit_position(true);
    }

    fn next(&mut self) {
        let repeat = manual_repeat(self.snap.repeat);
        self.want_play = true;
        let target = self.queue.lock().advance(Step::Next, repeat);
        match target {
            Some(_) => {
                self.after_queue_change();
                self.start_current(0);
            }
            None => self.end_of_queue(),
        }
    }

    fn previous(&mut self) {
        if self.snap.position_ms > self.cfg.previous_restart_ms {
            self.seek(0);
            return;
        }
        let repeat = manual_repeat(self.snap.repeat);
        let target = self.queue.lock().advance(Step::Previous, repeat);
        match target {
            Some(_) => {
                self.want_play = true;
                self.after_queue_change();
                self.start_current(0);
            }
            None => self.seek(0),
        }
    }

    fn seek(&mut self, position_ms: u64) {
        let pos = match self.snap.duration_ms {
            Some(d) if d > 0 => position_ms.min(d.saturating_sub(250)),
            _ => position_ms,
        };
        if self.load.is_some() {
            self.audio.seek(pos);
        }
        self.snap.position_ms = pos;
        self.dirty = true;
        self.emit_position(true);
    }

    fn set_volume(&mut self, volume: u8, muted: bool) {
        let volume = volume.min(100);
        if volume == self.snap.volume && muted == self.snap.muted {
            return;
        }
        self.snap.volume = volume;
        self.snap.muted = muted;
        self.audio.set_volume(volume_to_gain(volume, muted));
        self.dirty = true;
        self.emit(Event::VolumeChanged { volume, muted });
    }

    /// Lowers the music for a voice chat: a factor on top of the volume, on
    /// the same perceptual curve, so the snapshot and the session keep the
    /// user's volume.
    fn set_duck(&mut self, percent: u8) {
        let percent = percent.min(100);
        if percent != self.duck_percent {
            self.duck_percent = percent;
            self.audio.set_duck(volume_to_gain(percent, false));
        }
    }

    fn set_shuffle(&mut self, enabled: bool) {
        if self.queue.lock().set_shuffle(enabled) {
            self.snap.shuffle = enabled;
            self.after_queue_change();
            self.emit_modes();
        }
    }

    fn set_repeat(&mut self, mode: RepeatMode) {
        if self.snap.repeat != mode {
            self.snap.repeat = mode;
            self.prefetch_requested = None;
            self.forget_preload();
            self.emit_modes();
        }
    }

    fn enqueue(&mut self, tracks: Vec<Track>, position: EnqueuePosition) {
        let wanted = tracks.len();
        let added = self.queue.lock().enqueue(tracks, None, position).len();
        if added > 0 {
            self.after_queue_change();
        }
        if added < wanted {
            self.notice(format!("Queue is full: added {added} of {wanted} tracks"));
        } else {
            let s = if added == 1 { "" } else { "s" };
            self.notice(format!("Added {added} track{s} to the queue"));
        }
    }

    fn remove(&mut self, item_id: u64) {
        let Some(outcome) = self.queue.lock().remove(item_id) else {
            return;
        };
        self.after_queue_change();
        if !outcome.was_current {
            return;
        }
        let playing = self.want_play && self.snap.status != PlaybackStatus::Stopped;
        match outcome.current {
            Some(_) if playing => self.start_current(0),
            Some(_) => {
                self.unload();
                self.snap.position_ms = 0;
                self.snap.duration_ms = self.snap.current.as_ref().and_then(|c| c.track.duration_ms);
                self.emit_position(true);
            }
            None => self.stop(),
        }
    }

    fn clear(&mut self, keep_current: bool) {
        self.tracks_request += 1;
        self.queue.lock().clear(keep_current);
        self.prefetch_requested = None;
        self.forget_preload();
        self.after_queue_change();
        if !keep_current {
            self.stop();
        }
    }

    fn unload(&mut self) {
        self.audio.stop();
        self.load = None;
        self.pending_resolve = None;
        self.retry_at = None;
        self.snap.stream = None;
        self.snap.tempo = None;
    }

    fn fetch_tracks(&mut self, request: FetchRequest) {
        self.tracks_request += 1;
        let id = self.tracks_request;
        let catalog = self.catalog.clone();
        let max = self.cfg.max_queue_len;
        self.submit(Box::new(move || WorkResult::Tracks {
            request: id,
            result: fetch::fetch(catalog.as_ref(), request, max),
        }));
    }

    fn rate(&mut self, video_id: VideoId, rating: LikeStatus) {
        let catalog = self.catalog.clone();
        self.submit(Box::new(move || {
            let result = catalog.rate(&video_id, rating);
            WorkResult::Rated { video_id, rating, result }
        }));
    }

    // ---- playback ------------------------------------------------------------------

    fn alloc_key(&mut self) -> u64 {
        let k = self.next_key;
        self.next_key += 1;
        k
    }

    /// Starts the current queue entry at `start_ms` (a new "play").
    fn start_current(&mut self, start_ms: u64) {
        self.sync_current();
        let Some(item) = self.snap.current.clone() else {
            self.stop();
            return;
        };
        self.load = None;
        self.pending_resolve = None;
        self.skip_at = None;
        self.retry_at = None;
        self.network_failures = 0;
        self.expiry_retries = 0;
        self.played = Duration::ZERO;
        self.reported = false;
        self.advance_after_autoplay = false;
        self.snap.position_ms = start_ms;
        self.snap.duration_ms = item.track.duration_ms;
        self.snap.stream = None;
        self.snap.tempo = None;
        self.dirty = true;
        self.set_status(if self.want_play { PlaybackStatus::Loading } else { PlaybackStatus::Paused });
        self.emit_position(true);
        self.request_segments(item.id, &item.track);
        self.open_stream(item.id, item.track.video_id, start_ms);
    }

    /// Loads the stream of the current entry, looked up first if needed.
    fn open_stream(&mut self, item_id: u64, video_id: VideoId, start_ms: u64) {
        match self.stream_cache.get(&video_id, now_secs()) {
            Some(stream) => self.load_stream(item_id, stream, start_ms),
            None => self.request_resolve(item_id, video_id, Purpose::Play),
        }
    }

    fn request_resolve(&mut self, item_id: u64, video_id: VideoId, purpose: Purpose) {
        if purpose == Purpose::Play {
            self.pending_resolve = Some(item_id);
            self.play_lookups.fetch_add(1, Ordering::Relaxed);
        }
        let resolver = self.resolver.clone();
        let prefs = self.prefs.clone();
        let latest = self.play_lookups.clone();
        let asked = latest.load(Ordering::Relaxed);
        let submitted = self.pool.submit(Box::new(move || {
            // Skipped over before a worker was free: the song wanted now must
            // not wait for it.
            if purpose == Purpose::Play && latest.load(Ordering::Relaxed) != asked {
                return WorkResult::Superseded;
            }
            let result = catch_job_panic("stream resolver", || resolver.resolve(&video_id, &prefs));
            WorkResult::Resolved { item_id, video_id, purpose, result }
        }));
        if !submitted && purpose == Purpose::Play {
            self.pending_resolve = None;
            let vid = self.snap.current.as_ref().map(|c| c.track.video_id.clone());
            self.playback_failed(GengfiError::internal("engine is busy, cannot resolve the stream"), vid);
        }
    }

    fn stream_summary(&self, stream: &StreamInfo, gain_db: f32) -> StreamSummary {
        StreamSummary {
            codec: stream.codec,
            bitrate: stream.bitrate,
            sample_rate: stream.sample_rate,
            channels: stream.channels,
            resolver: if stream.resolver.is_empty() {
                self.resolver.name().to_owned()
            } else {
                stream.resolver.clone()
            },
            gain_db,
            cached: false,
        }
    }

    fn load_stream(&mut self, item_id: u64, stream: StreamInfo, start_ms: u64) {
        let key = match self.preloaded.take() {
            Some(p) if p.item_id == item_id && start_ms == 0 => p.key,
            Some(_) => {
                // The preload is for another entry: it must not start by itself.
                self.audio.cancel_preload();
                self.alloc_key()
            }
            None => self.alloc_key(),
        };
        self.prefetch_requested = None;
        let (gain_db, auto_gain) = self.cfg.normalization(stream.loudness_db);
        let summary = self.stream_summary(&stream, gain_db);
        if self.snap.duration_ms.is_none() {
            self.snap.duration_ms = stream.duration_ms;
        }
        let video_id = stream.video_id.clone();
        let request = LoadRequest {
            key,
            source: AudioSource::Stream(stream),
            start_ms,
            autoplay: self.want_play,
            gain_db,
            auto_gain,
        };
        match self.audio.load(request) {
            Ok(()) => {
                self.load = Some(ActiveLoad { key, item_id, video_id: video_id.clone() });
                self.snap.stream = Some(summary.clone());
                self.emit(Event::StreamResolved { video_id, stream: summary });
            }
            Err(e) => self.playback_failed(e, Some(video_id)),
        }
    }

    fn preload(&mut self, item_id: u64, stream: StreamInfo) {
        let key = self.alloc_key();
        let (gain_db, auto_gain) = self.cfg.normalization(stream.loudness_db);
        self.audio.preload(LoadRequest {
            key,
            source: AudioSource::Stream(stream),
            start_ms: 0,
            autoplay: true,
            gain_db,
            auto_gain,
        });
        self.preloaded = Some(Preloaded { item_id, key });
    }

    /// A playback attempt failed: report, then skip after a delay (or stop after
    /// too many failures in a row). Without a network the next track would fail
    /// the same way: the current one is tried again instead.
    fn playback_failed(&mut self, error: GengfiError, video_id: Option<VideoId>) {
        self.load = None;
        // The previous song may still be playing: it is not what is shown.
        self.audio.stop();
        if error.kind == ErrorKind::Network {
            self.network_failed(error, video_id);
            return;
        }
        self.consecutive_failures += 1;
        self.snap.error = Some(error.message.clone());
        tracing::warn!("playback failed ({}x): {error}", self.consecutive_failures);
        self.error_event(error, video_id);
        if self.consecutive_failures >= MAX_CONSECUTIVE_FAILURES {
            self.consecutive_failures = 0;
            self.stop();
            self.notice("Playback stopped after repeated errors");
        } else if self.want_play {
            self.skip_at = Some(Instant::now() + ERROR_SKIP_DELAY);
        }
        // Paused meanwhile: the entry stays, the next Play tries it again.
    }

    /// Waits for the network with the current track kept at its position, then
    /// pauses there when it stays down.
    fn network_failed(&mut self, error: GengfiError, video_id: Option<VideoId>) {
        self.snap.error = Some(error.message.clone());
        tracing::warn!("network failure ({}x): {error}", self.network_failures + 1);
        // One error per outage is enough.
        if self.network_failures == 0 || !self.want_play {
            self.error_event(error, video_id);
        }
        if !self.want_play {
            return;
        }
        // Twice in a row: the address may be what fails, ask for another one.
        if self.network_failures > 0
            && let Some(id) = self.snap.current.as_ref().map(|c| c.track.video_id.clone())
        {
            self.stream_cache.remove(&id);
        }
        match NETWORK_RETRY_DELAYS_S.get(self.network_failures) {
            Some(delay) => {
                self.network_failures += 1;
                self.retry_at = Some(Instant::now() + Duration::from_secs(*delay));
                self.set_status(PlaybackStatus::Loading);
            }
            None => {
                self.network_failures = 0;
                self.pause();
                self.notice("Playback stopped after repeated errors");
            }
        }
    }

    /// Tries the current track again where it stopped (not a new play).
    fn retry_current(&mut self) {
        let Some(item) = self.snap.current.clone() else { return };
        self.open_stream(item.id, item.track.video_id, self.snap.position_ms);
    }

    fn skip_after_error(&mut self) {
        let target = self.queue.lock().advance(Step::Next, manual_repeat(self.snap.repeat));
        match target {
            Some(_) => {
                self.after_queue_change();
                self.start_current(0);
            }
            None => self.end_of_queue(),
        }
    }

    fn end_of_queue(&mut self) {
        let can_autoplay = self.snap.autoplay && !self.queue.lock().is_empty();
        if can_autoplay {
            self.unload();
            self.want_play = true;
            self.advance_after_autoplay = true;
            self.set_status(PlaybackStatus::Loading);
            if !self.autoplay_inflight {
                self.request_autoplay();
            }
        } else {
            self.stop_at_end();
        }
    }

    fn stop_at_end(&mut self) {
        self.stop();
        self.notice("End of the queue");
    }

    fn request_autoplay(&mut self) {
        let seed = {
            let q = self.queue.lock();
            q.order().last().and_then(|id| q.get(*id)).map(|i| i.track.video_id.clone())
        };
        let Some(seed) = seed else { return };
        self.autoplay_inflight = true;
        let catalog = self.catalog.clone();
        let mode = self.snap.settings.autoplay.mode;
        let store = self.stats.clone();
        let generation = self.tracks_request;
        if !self.submit(Box::new(move || WorkResult::Autoplay {
            generation,
            result: catch_job_panic("autoplay", || tuned_radio(&*catalog, &store, &seed, mode)),
        })) {
            self.autoplay_inflight = false;
        }
    }

    // ---- audio events --------------------------------------------------------------

    fn is_current_key(&self, key: u64) -> bool {
        self.load.as_ref().is_some_and(|l| l.key == key)
    }

    fn handle_audio(&mut self, ev: AudioEvent) {
        match ev {
            AudioEvent::StateChanged { key, state } if self.is_current_key(key) => match state {
                AudioState::Loading if self.want_play => self.set_status(PlaybackStatus::Loading),
                AudioState::Buffering if self.want_play => self.set_status(PlaybackStatus::Buffering),
                AudioState::Playing => {
                    if self.want_play {
                        self.consecutive_failures = 0;
                        self.network_failures = 0;
                        self.snap.error = None;
                        self.set_status(PlaybackStatus::Playing);
                    } else {
                        self.audio.pause();
                    }
                }
                AudioState::Paused if !self.want_play => self.set_status(PlaybackStatus::Paused),
                _ => {}
            },
            AudioEvent::Loaded { key, duration_ms: Some(d) } if self.is_current_key(key) => {
                self.snap.duration_ms = Some(d);
                self.publish_snapshot();
            }
            AudioEvent::Position { key, position_ms } if self.is_current_key(key) => {
                self.snap.position_ms = position_ms;
                self.position_dirty = true;
                self.emit_position(false);
                self.check_segments();
            }
            AudioEvent::EndOfTrack { key } if self.is_current_key(key) => self.on_end_of_track(),
            AudioEvent::Advanced { from_key, to_key } if self.is_current_key(from_key) => self.on_advanced(to_key),
            AudioEvent::Error { key, error, position_ms } if self.is_current_key(key) => {
                self.on_audio_error(error, position_ms)
            }
            AudioEvent::Tempo { key, tempo } if self.is_current_key(key) => self.set_tempo(tempo),
            AudioEvent::Tempo { key, tempo } => self.early_tempo = Some((key, tempo)),
            AudioEvent::DeviceChanged { name } => self.notice(format!("Audio output: {name}")),
            _ => {} // stale key, preloads, unknown durations
        }
    }

    fn set_tempo(&mut self, tempo: gengfi_model::Tempo) {
        let Some(video_id) = self.load.as_ref().map(|l| l.video_id.clone()) else { return };
        if self.snap.tempo != Some(tempo) {
            self.snap.tempo = Some(tempo);
            self.emit(Event::TempoChanged { video_id, tempo });
        }
    }

    fn on_end_of_track(&mut self) {
        self.load = None;
        let (ended, target) = {
            let mut q = self.queue.lock();
            (q.current_id(), q.advance(Step::Next, self.snap.repeat))
        };
        if self.snap.sleep_timer.is_some_and(|t| t.end_of_track) {
            // Sleep "at the end of this track": queue the next one, paused.
            self.want_play = false;
            self.clear_sleep_timer();
            self.notice("Sleep timer: playback paused");
            match target {
                Some(_) => {
                    self.after_queue_change();
                    self.announce_restart(ended, target);
                    self.start_current(0);
                }
                None => self.stop(),
            }
            return;
        }
        match target {
            Some(_) => {
                self.after_queue_change();
                self.announce_restart(ended, target);
                self.start_current(0);
            }
            None => self.end_of_queue(),
        }
    }

    /// The same entry plays again (repeat one): no `TrackChanged` is sent for
    /// it, so tell listeners (stats) that a new play starts.
    fn announce_restart(&mut self, ended: Option<u64>, target: Option<u64>) {
        if ended.is_some()
            && ended == target
            && let Some(item) = self.snap.current.as_ref().filter(|c| Some(c.id) == target)
        {
            let (item_id, video_id) = (item.id, item.track.video_id.clone());
            self.emit(Event::TrackRestarted { item_id, video_id });
        }
    }

    /// The audio engine moved on to the preloaded source by itself (gapless or
    /// crossfade): advance the queue and adopt that source without reloading.
    fn on_advanced(&mut self, key: u64) {
        let preloaded = self.preloaded.take().filter(|p| p.key == key);
        let sleep_at_end = self.snap.sleep_timer.is_some_and(|t| t.end_of_track);
        let Some(p) = preloaded.filter(|_| !sleep_at_end) else {
            // Unexpected transition: take the normal path (reloads the right entry).
            self.on_end_of_track();
            return;
        };
        let target = self.queue.lock().advance(Step::Next, self.snap.repeat);
        self.after_queue_change();
        if target != Some(p.item_id) {
            self.start_current(0);
            return;
        }
        let Some(item) = self.snap.current.clone() else {
            self.stop();
            return;
        };
        self.load = None;
        self.pending_resolve = None;
        self.skip_at = None;
        self.retry_at = None;
        self.network_failures = 0;
        self.expiry_retries = 0;
        self.consecutive_failures = 0;
        self.played = Duration::ZERO;
        self.reported = false;
        self.advance_after_autoplay = false;
        self.prefetch_requested = None;
        self.snap.position_ms = 0;
        self.snap.duration_ms = item.track.duration_ms;
        self.snap.error = None;
        self.dirty = true;
        self.emit_position(true);
        self.request_segments(item.id, &item.track);
        self.load = Some(ActiveLoad { key, item_id: item.id, video_id: item.track.video_id.clone() });
        self.snap.tempo = None;
        if let Some((_, tempo)) = self.early_tempo.take().filter(|(k, _)| *k == key) {
            self.set_tempo(tempo);
        }
        match self.stream_cache.get(&item.track.video_id, now_secs()) {
            Some(stream) => {
                let (gain_db, _) = self.cfg.normalization(stream.loudness_db);
                if stream.duration_ms.is_some() {
                    self.snap.duration_ms = stream.duration_ms;
                }
                let summary = self.stream_summary(&stream, gain_db);
                self.snap.stream = Some(summary.clone());
                self.emit(Event::StreamResolved { video_id: item.track.video_id.clone(), stream: summary });
            }
            None => self.snap.stream = None,
        }
        self.set_status(if self.want_play { PlaybackStatus::Playing } else { PlaybackStatus::Paused });
    }

    /// Forgets the preloaded source (here and in the audio backend).
    fn forget_preload(&mut self) {
        if self.preloaded.take().is_some() {
            self.audio.cancel_preload();
        }
    }

    /// The media server refused the address of `video_id`, never to be used
    /// again. When it should still have worked, the others obtained the same way
    /// are no better: the resolver is told, to find the next ones another way.
    fn on_address_refused(&mut self, video_id: &VideoId) {
        let Some(stream) = self.stream_cache.remove(video_id) else { return };
        if stream.is_expired(now_secs(), 0) {
            return;
        }
        self.resolver.refused(&stream);
        self.stream_cache.remove_all_from(&stream.resolver);
        self.forget_preload();
        self.prefetch_requested = None;
    }

    fn on_audio_error(&mut self, error: GengfiError, position_ms: u64) {
        let expired = error.kind == ErrorKind::StreamExpired || error.message.contains("403");
        let Some(load) = self.load.take() else { return };
        if expired {
            self.on_address_refused(&load.video_id);
        }
        if expired && self.expiry_retries < MAX_EXPIRY_RETRIES {
            self.expiry_retries += 1;
            tracing::info!("stream URL of {} refused, re-resolving", load.video_id);
            self.snap.position_ms = position_ms;
            if self.want_play {
                self.set_status(PlaybackStatus::Loading);
            }
            self.request_resolve(load.item_id, load.video_id, Purpose::Play);
        } else {
            if error.kind == ErrorKind::Network {
                self.snap.position_ms = position_ms;
            }
            self.playback_failed(error, Some(load.video_id));
        }
    }

    // ---- worker results ----------------------------------------------------------

    fn handle_result(&mut self, res: WorkResult) {
        match res {
            WorkResult::Resolved { item_id, video_id, purpose, result } => {
                self.on_resolved(item_id, video_id, purpose, result)
            }
            WorkResult::Tracks { request, result } if request == self.tracks_request => match result {
                Ok(loaded) if !loaded.tracks.is_empty() => self.play_loaded(loaded),
                Ok(_) => self.error_event(fetch::nothing_to_play(), None),
                Err(e) => self.error_event(e, None),
            },
            WorkResult::Tracks { .. } | WorkResult::Superseded => {}
            WorkResult::Autoplay { generation, result } => self.on_autoplay(generation, result),
            WorkResult::Rated { video_id, rating, result } => match result {
                Ok(()) => {
                    if self.queue.lock().set_like(&video_id, rating) {
                        self.after_queue_change();
                    }
                    self.emit(Event::LikeChanged { video_id, status: rating });
                }
                Err(e) => self.error_event(e, Some(video_id)),
            },
            WorkResult::Reported { video_id, result } => {
                if let Err(e) = result {
                    tracing::debug!("history report for {video_id} failed: {e}");
                }
            }
            WorkResult::Segments { item_id, video_id, result } => match result {
                Ok(list) if !list.is_empty() && self.snap.current.as_ref().map(|c| c.id) == Some(item_id) => {
                    tracing::debug!("{} non-music segment(s) for {video_id}", list.len());
                    let skipped = vec![false; list.len()];
                    self.segments = Some(SegmentState { item_id, video_id, list, skipped });
                    self.check_segments();
                }
                Ok(_) => {}
                Err(e) => tracing::debug!("segment lookup for {video_id} failed: {e}"),
            },
            WorkResult::Panicked(msg) => {
                tracing::error!("worker job panicked: {msg}");
                self.error_event(GengfiError::internal(format!("background task failed: {msg}")), None);
            }
        }
    }

    fn on_resolved(&mut self, item_id: u64, video_id: VideoId, purpose: Purpose, result: Result<StreamInfo>) {
        match (result, purpose) {
            (Ok(stream), Purpose::Play) => {
                self.stream_cache.insert(stream.clone());
                let current = self.queue.lock().current_id();
                if self.pending_resolve == Some(item_id) && current == Some(item_id) {
                    self.pending_resolve = None;
                    // The latest position: the user may have seeked meanwhile.
                    let start_ms = self.snap.position_ms;
                    self.load_stream(item_id, stream, start_ms);
                }
            }
            (Ok(stream), Purpose::Prefetch) => {
                self.stream_cache.insert(stream.clone());
                if self.prefetch_requested == Some(item_id) {
                    self.preload(item_id, stream);
                }
            }
            (Err(e), Purpose::Play) => {
                if self.pending_resolve == Some(item_id) {
                    self.pending_resolve = None;
                    self.playback_failed(e, Some(video_id));
                }
            }
            (Err(e), Purpose::Prefetch) => tracing::debug!("prefetch of {video_id} failed: {e}"),
        }
    }

    fn play_loaded(&mut self, loaded: LoadedTracks) {
        let LoadedTracks { tracks, origin, start_index, shuffle } = loaded;
        // The queue is replaced: a radio asked for the old one is stale.
        self.tracks_request += 1;
        let keep = if shuffle && start_index == 0 { usize::MAX } else { start_index };
        let (tracks, start_index) = self.filter_blocked(tracks, keep);
        if tracks.is_empty() {
            self.notice("Every track here is blocked");
            return;
        }
        let start_index = if keep == usize::MAX { 0 } else { start_index };
        let n = tracks.len();
        let start = if shuffle && start_index == 0 { fastrand::usize(..n) } else { start_index };
        let shuffle_changed = {
            let mut q = self.queue.lock();
            q.replace(tracks, Some(origin), start);
            shuffle && q.set_shuffle(true)
        };
        self.want_play = true;
        self.after_queue_change();
        if shuffle_changed {
            self.snap.shuffle = true;
            self.emit_modes();
        }
        self.start_current(0);
    }

    fn on_autoplay(&mut self, generation: u64, result: Result<Vec<Track>>) {
        self.autoplay_inflight = false;
        let blocklist = self.blocklist.clone();
        let songs_only = self.snap.settings.autoplay.songs_only;
        let added = match result {
            // Asked for a queue that was replaced or cleared since: drop it.
            _ if generation != self.tracks_request => 0,
            Ok(tracks) => {
                let honor_flag = fetch::has_available(&tracks);
                let mut q = self.queue.lock();
                let mut seen: HashSet<VideoId> = q.recent_video_ids(AUTOPLAY_DEDUPE_WINDOW).into_iter().collect();
                let fresh: Vec<Track> = tracks
                    .into_iter()
                    .filter(|t| {
                        (t.available || !honor_flag) && !t.video_id.is_empty() && seen.insert(t.video_id.clone())
                    })
                    .filter(|t| !blocklist.blocks(t))
                    .filter(|t| !songs_only || t.kind != TrackKind::MusicVideo)
                    .collect();
                let origin = QueueOrigin { kind: OriginKind::Autoplay, id: None, title: Some("Autoplay".into()) };
                q.enqueue(fresh, Some(origin), EnqueuePosition::End).len()
            }
            Err(e) => {
                tracing::warn!("autoplay radio failed: {e}");
                self.error_event(e, None);
                0
            }
        };
        if added > 0 {
            self.after_queue_change();
        }
        if generation != self.tracks_request && self.advance_after_autoplay {
            // The new queue ended while the old one's radio was awaited.
            return self.end_of_queue();
        }
        if std::mem::take(&mut self.advance_after_autoplay) {
            let target = if added > 0 { self.queue.lock().advance(Step::Next, RepeatMode::Off) } else { None };
            match target {
                Some(_) => {
                    self.after_queue_change();
                    self.start_current(0);
                }
                None => self.stop_at_end(),
            }
        }
    }

    // ---- periodic work -------------------------------------------------------------

    fn on_tick(&mut self) {
        let now = Instant::now();
        // Not the time a late tick adds: the first one after an idle stretch,
        // or the computer asleep.
        let dt = now.saturating_duration_since(self.last_tick).min(TICK * 2);
        self.last_tick = now;

        if let Some(at) = self.skip_at
            && now >= at
        {
            self.skip_at = None;
            self.skip_after_error();
        }
        if self.retry_at.is_some_and(|at| now >= at) {
            self.retry_at = None;
            self.retry_current();
        }

        self.tick_sleep_timer();

        if self.snap.status == PlaybackStatus::Playing {
            self.check_segments();
            self.played += dt;
            self.adopt_unannounced_advance();
            if let Some(load) = &self.load {
                let st = self.audio.status();
                if st.key == Some(load.key) && st.position_ms != self.snap.position_ms {
                    self.snap.position_ms = st.position_ms;
                    self.position_dirty = true;
                }
            }
            self.emit_position(false);
            self.maybe_report_history();
            self.maybe_prefetch();
        }

        if now.saturating_duration_since(self.last_diagnostics) >= Duration::from_secs(1) {
            self.last_diagnostics = now;
            let d: AudioDiagnostics = self.audio.diagnostics();
            *self.shared.audio_diagnostics.lock() = d;
        }

        let since_save = now.saturating_duration_since(self.last_save);
        if (self.dirty && since_save >= SAVE_DEBOUNCE) || (self.position_dirty && since_save >= POSITION_SAVE_INTERVAL)
        {
            self.save_session();
        }
    }

    /// The backend plays the preloaded source but its `Advanced` event was
    /// lost (dropped by a full channel): adopt the transition all the same.
    fn adopt_unannounced_advance(&mut self) {
        let Some(p) = self.preloaded else { return };
        if self.load.as_ref().is_some_and(|l| l.key != p.key) && self.audio.status().key == Some(p.key) {
            tracing::debug!(key = p.key, "the audio backend moved on without telling: adopting the transition");
            self.on_advanced(p.key);
        }
    }

    fn maybe_report_history(&mut self) {
        if !self.cfg.report_history || self.reported || self.played < Duration::from_secs(self.cfg.history_after_secs) {
            return;
        }
        let Some(load) = &self.load else { return };
        self.reported = true;
        let video_id = load.video_id.clone();
        let catalog = self.catalog.clone();
        self.pool.submit(Box::new(move || {
            let result = catalog.report_playback(&video_id);
            WorkResult::Reported { video_id, result }
        }));
    }

    fn maybe_prefetch(&mut self) {
        let Some(duration) = self.snap.duration_ms else {
            return;
        };
        let remaining = duration.saturating_sub(self.snap.position_ms);
        // The next source must be ready before a crossfade starts.
        let window = self.cfg.prefetch_secs.saturating_mul(1000).max(self.snap.settings.crossfade_ms() + 15_000);
        if remaining > window || self.load.is_none() {
            return;
        }
        let (next, current) = {
            let q = self.queue.lock();
            (q.peek_next(self.snap.repeat).cloned(), q.current_id())
        };
        match next {
            Some(item) if Some(item.id) != current => {
                if self.prefetch_requested == Some(item.id) {
                    return;
                }
                self.prefetch_requested = Some(item.id);
                match self.stream_cache.get(&item.track.video_id, now_secs()) {
                    Some(stream) => self.preload(item.id, stream),
                    None => self.request_resolve(item.id, item.track.video_id, Purpose::Prefetch),
                }
            }
            Some(_) => {} // repeat one
            None => {
                if self.snap.autoplay && !self.autoplay_inflight && self.autoplay_attempted_for != current {
                    self.autoplay_attempted_for = current;
                    self.request_autoplay();
                }
            }
        }
    }

    // ---- sleep timer -----------------------------------------------------------------

    fn set_sleep_timer(&mut self, minutes: Option<u32>, end_of_track: bool) {
        self.restore_fade();
        let timer = match (minutes.filter(|m| *m > 0), end_of_track) {
            (Some(m), _) => {
                let dur = Duration::from_secs(u64::from(m) * 60);
                self.sleep_deadline = Some(Instant::now() + dur);
                Some(SleepTimer { ends_at_ms: Some(now_ms() + dur.as_millis() as u64), end_of_track: false })
            }
            (None, true) => {
                self.sleep_deadline = None;
                Some(SleepTimer { ends_at_ms: None, end_of_track: true })
            }
            (None, false) => {
                self.sleep_deadline = None;
                None
            }
        };
        if self.snap.sleep_timer != timer {
            self.snap.sleep_timer = timer;
            self.apply_effects();
            self.emit(Event::SleepTimerChanged { timer });
        }
    }

    fn clear_sleep_timer(&mut self) {
        self.set_sleep_timer(None, false);
    }

    /// Undoes the sleep fade-out (restores the user's volume).
    fn restore_fade(&mut self) {
        if std::mem::take(&mut self.sleep_fading) {
            self.audio.set_volume(volume_to_gain(self.snap.volume, self.snap.muted));
        }
    }

    fn tick_sleep_timer(&mut self) {
        let Some(deadline) = self.sleep_deadline else {
            return;
        };
        let now = Instant::now();
        if now >= deadline {
            self.pause();
            self.clear_sleep_timer();
            self.notice("Sleep timer: playback paused");
            return;
        }
        let remaining = deadline - now;
        if remaining <= SLEEP_FADE && self.want_play {
            let f = remaining.as_secs_f32() / SLEEP_FADE.as_secs_f32();
            self.audio.set_volume(volume_to_gain(self.snap.volume, self.snap.muted) * f.clamp(0.0, 1.0));
            self.sleep_fading = true;
        }
    }

    // ---- blocklist -------------------------------------------------------------------

    /// Removes blocked tracks, except the one at `keep` (an explicit choice).
    /// Returns the remaining tracks and the new index of `keep`.
    fn filter_blocked(&self, tracks: Vec<Track>, keep: usize) -> (Vec<Track>, usize) {
        if self.blocklist.is_empty() {
            return (tracks, keep);
        }
        let mut new_keep = 0;
        let mut out = Vec::with_capacity(tracks.len());
        for (i, t) in tracks.into_iter().enumerate() {
            if i == keep {
                new_keep = out.len();
                out.push(t);
            } else if !self.blocklist.blocks(&t) {
                out.push(t);
            }
        }
        (out, new_keep)
    }

    fn blocklist_changed(&mut self) {
        if let Err(e) = store::save_json(&self.blocklist_path, &self.blocklist) {
            tracing::warn!("cannot save the blocklist: {e}");
        }
        *self.shared.blocklist.lock() = self.blocklist.clone();
        self.snap.blocked_count = self.blocklist.len();
        let (artists, tracks) = (self.blocklist.artists.len(), self.blocklist.tracks.len());
        self.emit(Event::BlocklistChanged { artists, tracks });
    }

    fn block(&mut self, target: BlockTarget) {
        let label = match &target {
            BlockTarget::Artist { name, .. } => name.clone(),
            BlockTarget::Track { title, .. } => title.clone(),
        };
        if !self.blocklist.add(target) {
            return;
        }
        self.blocklist_changed();
        // Drop blocked upcoming entries; skip the current one if it is blocked.
        let (upcoming, current_blocked) = {
            let q = self.queue.lock();
            let order = q.order();
            let start = q.current_index().map_or(0, |i| i + 1).min(order.len());
            let ids: Vec<u64> = order[start..]
                .iter()
                .copied()
                .filter(|id| q.get(*id).is_some_and(|i| self.blocklist.blocks(&i.track)))
                .collect();
            (ids, q.current().is_some_and(|i| self.blocklist.blocks(&i.track)))
        };
        if !upcoming.is_empty() {
            {
                let mut q = self.queue.lock();
                for id in &upcoming {
                    q.remove(*id);
                }
            }
            self.after_queue_change();
        }
        self.notice(format!("Blocked {label}"));
        if current_blocked {
            if self.want_play {
                self.next();
            } else {
                // Paused: move to the next entry and stay paused.
                let target = self.queue.lock().advance(Step::Next, manual_repeat(self.snap.repeat));
                match target {
                    Some(_) => {
                        self.after_queue_change();
                        self.start_current(0);
                    }
                    None => self.stop(),
                }
            }
        }
    }

    fn unblock(&mut self, target: BlockTarget) {
        if self.blocklist.remove(&target) {
            self.blocklist_changed();
        }
    }

    // ---- settings ---------------------------------------------------------------------

    fn load_settings(&mut self) {
        let defaults = PlaybackSettings { normalize: self.cfg.normalize, ..PlaybackSettings::default() };
        let settings = store::load_json::<PlaybackSettings>(&self.settings_path).unwrap_or(defaults).sanitized();
        self.blocklist = store::load_json::<Blocklist>(&self.blocklist_path).unwrap_or_default();
        *self.shared.blocklist.lock() = self.blocklist.clone();
        self.snap.blocked_count = self.blocklist.len();
        self.install_settings(settings);
    }

    /// Applies `settings` to the engine, queue and audio backend.
    fn install_settings(&mut self, settings: PlaybackSettings) {
        self.cfg.normalize = settings.normalize;
        let codecs = if settings.prefer_opus { vec![AudioCodec::Opus, AudioCodec::Aac] } else { vec![AudioCodec::Aac] };
        if self.prefs.codecs != codecs {
            self.prefs.codecs = codecs;
            // Streams resolved for the other codec are re-resolved on demand.
            self.stream_cache.clear();
        }
        self.queue.lock().set_spread_artists(settings.spread_artists);
        self.snap.settings = settings;
        self.apply_effects();
    }

    fn set_settings(&mut self, settings: PlaybackSettings) {
        let settings = settings.sanitized();
        if settings == self.snap.settings {
            return;
        }
        let skip_turned_off = self.snap.settings.skip_non_music && !settings.skip_non_music;
        // The user touched the equalizer: their choice wins over a temporary
        // preset (game mode) at once, for the rest of that override.
        if settings.equalizer != self.snap.settings.equalizer && self.snap.eq_override.take().is_some() {
            tracing::info!("equalizer changed: temporary preset dropped");
        }
        if let Err(e) = store::save_json(&self.settings_path, &settings) {
            tracing::warn!("cannot save the playback settings: {e}");
        }
        self.install_settings(settings);
        if skip_turned_off {
            self.segments = None;
        }
        self.settings_changed();
    }

    /// Tells subscribers about the settings and the temporary equalizer.
    fn settings_changed(&mut self) {
        let settings = self.snap.settings.clone();
        let eq_override = self.snap.eq_override.clone();
        self.emit(Event::SettingsChanged { settings, eq_override });
    }

    /// Effects the audio backend should apply now.
    fn effects(&self) -> AudioEffects {
        let equalizer = match &self.snap.eq_override {
            Some(preset) => {
                Equalizer { preamp_db: self.snap.settings.equalizer.preamp_db, ..Equalizer::from_preset(preset) }
            }
            None => self.snap.settings.equalizer.clone(),
        };
        // "Pause at the end of this track" needs a real end of track.
        let transitions = !self.snap.sleep_timer.is_some_and(|t| t.end_of_track);
        AudioEffects {
            crossfade_ms: if transitions { self.snap.settings.crossfade_ms() } else { 0 },
            gapless: transitions && self.snap.settings.gapless,
            equalizer,
            sound: self.snap.settings.sound,
        }
    }

    fn apply_effects(&mut self) {
        let fx = self.effects();
        self.audio.set_effects(fx);
    }

    // ---- non-music segments ------------------------------------------------------------

    fn request_segments(&mut self, item_id: u64, track: &Track) {
        self.segments = None;
        // Official audio ("songs") has no off-topic parts: only look up videos.
        if !self.snap.settings.skip_non_music || track.kind == TrackKind::Song || track.video_id.is_empty() {
            return;
        }
        let agent = self.http.clone();
        let video_id = track.video_id.clone();
        self.pool.submit(Box::new(move || {
            let result = segments::fetch(&agent, &video_id);
            WorkResult::Segments { item_id, video_id, result }
        }));
    }

    fn check_segments(&mut self) {
        let Some(seg) = self.segments.as_mut() else {
            return;
        };
        if self.load.as_ref().map(|l| l.item_id) != Some(seg.item_id) {
            return;
        }
        let pos = self.snap.position_ms;
        let hit = seg
            .list
            .iter()
            .enumerate()
            .find(|(i, s)| !seg.skipped[*i] && pos >= s.start_ms && pos + SEGMENT_MIN_REMAINING_MS < s.end_ms)
            .map(|(i, s)| (i, *s));
        let Some((i, s)) = hit else { return };
        seg.skipped[i] = true;
        let video_id = seg.video_id.clone();
        tracing::info!("skipping non-music segment {}-{} ms of {video_id}", s.start_ms, s.end_ms);
        self.seek(s.end_ms);
        self.emit(Event::SegmentSkipped { video_id, from_ms: pos, to_ms: s.end_ms });
    }

    // ---- session -------------------------------------------------------------------

    fn save_session(&mut self) {
        self.dirty = false;
        self.position_dirty = false;
        self.last_save = Instant::now();
        let mut queue = self.queue.lock().to_state();
        // A song found in the search comes without its length, known since it
        // was loaded: kept for the seek bar of the next start.
        if let Some(playing) = queue.current.and_then(|i| queue.items.get_mut(i)) {
            playing.track.duration_ms = playing.track.duration_ms.or(self.snap.duration_ms);
        }
        let session = Session {
            queue,
            position_ms: self.snap.position_ms,
            volume: self.snap.volume,
            muted: self.snap.muted,
            shuffle: self.snap.shuffle,
            repeat: self.snap.repeat,
            autoplay: self.snap.autoplay,
            saved_at_ms: now_ms(),
            ..Default::default()
        };
        if let Err(e) = session.save(&self.session_path) {
            tracing::warn!("cannot save the session: {e}");
        }
    }

    fn restore_session(&mut self) {
        let session = match Session::load(&self.session_path) {
            Ok(Some(s)) => s,
            Ok(None) => return,
            Err(e) => {
                tracing::warn!("ignoring unreadable session file: {e}");
                return;
            }
        };
        {
            let mut q = self.queue.lock();
            q.restore_state(session.queue);
        }
        self.snap.volume = session.volume.min(100);
        self.snap.muted = session.muted;
        self.snap.repeat = session.repeat;
        self.snap.autoplay = session.autoplay;
        self.refresh_queue_fields();
        self.announced_item = self.snap.current.as_ref().map(|c| c.id);
        if let Some(cur) = &self.snap.current {
            self.snap.status = PlaybackStatus::Paused;
            self.snap.duration_ms = cur.track.duration_ms;
            self.snap.position_ms = match cur.track.duration_ms {
                Some(d) => session.position_ms.min(d),
                None => session.position_ms,
            };
        }
    }
}

/// Runs a worker job, turning a panic (a parser bug, ...) into an internal
/// error so the engine gets the job's normal result and does not stay waiting.
fn catch_job_panic<T>(what: &str, job: impl FnOnce() -> Result<T>) -> Result<T> {
    catch_unwind(AssertUnwindSafe(job)).unwrap_or_else(|p| {
        let msg = super::worker::panic_message(&*p);
        tracing::error!("{what} panicked: {msg}");
        Err(GengfiError::internal(format!("{what} failed: {msg}")))
    })
}

/// Repeat mode used for user-initiated skips: "repeat one" behaves like
/// "repeat all" so Next/Previous still move.
fn manual_repeat(repeat: RepeatMode) -> RepeatMode {
    if repeat == RepeatMode::One { RepeatMode::All } else { repeat }
}

/// Autoplay recommendations for `mode` (runs on a worker). A tuned radio that
/// fails or comes back empty falls back to the regular one.
pub(super) fn tuned_radio(
    catalog: &dyn Catalog,
    store: &StatsStore,
    seed: &VideoId,
    mode: AutoplayMode,
) -> Result<Vec<Track>> {
    if let Some(playlist) = mode.radio_playlist(seed) {
        match catalog.radio(seed, Some(&playlist)) {
            Ok(tracks) if !tracks.is_empty() => return Ok(tracks),
            Ok(_) => tracing::debug!("{} radio is empty, using the regular one", mode.label()),
            Err(e) => tracing::debug!("{} radio failed ({e}), using the regular one", mode.label()),
        }
    }
    let tracks = catalog.radio(seed, None)?;
    if mode != AutoplayMode::Familiar {
        return Ok(tracks);
    }
    let since = now_ms().saturating_sub(stats::FAMILIAR_HISTORY_MS);
    Ok(stats::familiar_first(tracks, &store.artist_play_counts(since)))
}
