//! Desktop shell: global hotkeys, tray icon, Windows media controls and the
//! in-game overlay, fed from engine events. Skipped entirely with `--no-desktop`.
//!
//! Callbacks running on the shell threads hold only a `Weak` reference to the
//! host so the host can own the overlay without a reference cycle.

use crate::config::Config;
use crate::host::{DaemonHost, OverlayControl};
use gengfi_model::{
    Command, Event, LyricLine, OverlayAction, PlaybackStatus, PlayerSnapshot, RepeatMode, VideoId, time,
};
use gengfi_plugin::Host;
use gengfi_win::{
    Artwork, HotkeyService, MediaButton, MediaControls, MediaInfo, MediaStatus, OverlayConfig, OverlayEvent,
    OverlayModel, OverlayPosition, OverlayService, Tray, parse_hotkey,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// File (in the data dir) remembering where the user dragged the overlay.
const OVERLAY_STATE_FILE: &str = "overlay_state.json";
/// Artwork size requested for the overlay.
const OVERLAY_ART_PX: u32 = 256;
/// Overlay refresh period while visible.
const REFRESH: Duration = Duration::from_secs(1);
/// The same while hidden: a safety net, in case an event was dropped.
const HIDDEN_WAIT: Duration = Duration::from_secs(60);
/// Artwork size handed to the Windows media controls (Windows downloads it).
const MEDIA_ART_PX: u32 = 300;
/// A reported position this far from the extrapolated one is a seek.
const SEEK_DRIFT: Duration = Duration::from_secs(2);
/// Windows extrapolates the position while playing; resync it this often.
const MEDIA_RESYNC: Duration = Duration::from_secs(30);
/// `(action, key)` bindings Windows delivers to the media controls instead.
const MEDIA_KEYS: &[(&str, &str)] = &[
    ("toggle_play", "MediaPlayPause"),
    ("next", "MediaNextTrack"),
    ("previous", "MediaPrevTrack"),
    ("stop", "MediaStop"),
];

impl OverlayControl for OverlayService {
    fn apply(&self, action: OverlayAction) {
        match action {
            OverlayAction::Show => self.show(),
            OverlayAction::Hide => self.hide(),
            OverlayAction::Toggle => self.toggle(),
            OverlayAction::SetInteractive { interactive } => self.set_interactive(interactive),
            OverlayAction::ToggleInteractive => self.toggle_interactive(),
        }
    }
}

/// Overlay placement saved after a drag.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct OverlayPlacement {
    monitor: usize,
    position: OverlayPosition,
}

fn placement_path(data_dir: &Path) -> PathBuf {
    data_dir.join(OVERLAY_STATE_FILE)
}

/// Applies a saved placement (if any) on top of the configured overlay settings.
fn effective_overlay_config(config: &OverlayConfig, data_dir: &Path) -> OverlayConfig {
    let mut cfg = config.clone();
    if let Ok(bytes) = std::fs::read(placement_path(data_dir))
        && let Ok(p) = serde_json::from_slice::<OverlayPlacement>(&bytes)
    {
        cfg.monitor = p.monitor;
        cfg.position = p.position;
    }
    cfg
}

fn save_placement(data_dir: &Path, monitor: usize, position: OverlayPosition) {
    let placement = OverlayPlacement { monitor, position };
    match serde_json::to_vec_pretty(&placement) {
        Ok(bytes) => {
            if let Err(e) = gengfi_model::paths::write_atomic(&placement_path(data_dir), &bytes) {
                tracing::warn!("cannot save the overlay position: {e}");
            }
        }
        Err(e) => tracing::warn!("cannot serialize the overlay position: {e}"),
    }
}

/// Tray tooltip for a snapshot.
pub fn tooltip_text(snapshot: &PlayerSnapshot) -> String {
    match &snapshot.current {
        Some(item) => {
            let line = item.track.display_line();
            match snapshot.status {
                PlaybackStatus::Paused => format!("{} (paused): {line}", gengfi_model::DISPLAY_NAME),
                _ => format!("{}: {line}", gengfi_model::DISPLAY_NAME),
            }
        }
        None => gengfi_model::DISPLAY_NAME.to_owned(),
    }
}

fn dispatch_weak(host: &Weak<DaemonHost>, command: Command) {
    if let Some(host) = host.upgrade()
        && let Err(e) = host.dispatch(command)
    {
        tracing::debug!("shell command failed: {e}");
    }
}

/// Hotkeys to register: while the media controls run, the bare media keys
/// bound to their usual actions are left to Windows.
fn hotkey_bindings(config: &Config, media_controls: bool) -> Vec<(String, String)> {
    let mut bindings = config.hotkeys.active_bindings();
    if media_controls {
        bindings.retain(|(action, combo)| {
            !parse_hotkey(combo).is_ok_and(|h| h.modifiers.is_empty() && MEDIA_KEYS.contains(&(action.as_str(), h.key)))
        });
    }
    bindings
}

/// What the Windows media controls show for `snapshot`.
fn media_info(snapshot: &PlayerSnapshot, now_ms: u64) -> MediaInfo {
    let Some(item) = &snapshot.current else { return MediaInfo::default() };
    let track = &item.track;
    MediaInfo {
        title: track.title.clone(),
        artist: track.artist_line(),
        album: track.album.as_ref().map(|a| a.name.clone()).unwrap_or_default(),
        thumbnail_url: track.thumbnail(MEDIA_ART_PX).map(|t| t.url.clone()),
        duration_ms: snapshot.duration_ms.or(track.duration_ms),
        position_ms: snapshot.position_at(now_ms),
        status: match snapshot.status {
            // A stall mid-track keeps showing "playing".
            PlaybackStatus::Playing | PlaybackStatus::Buffering => MediaStatus::Playing,
            PlaybackStatus::Paused => MediaStatus::Paused,
            PlaybackStatus::Loading => MediaStatus::Changing,
            PlaybackStatus::Stopped => MediaStatus::Stopped,
        },
        can_next: snapshot.index.is_some_and(|i| i + 1 < snapshot.queue_len)
            || snapshot.autoplay
            || snapshot.repeat != RepeatMode::Off,
        // Previous restarts the current track when there is nothing before it.
        can_previous: true,
    }
}

/// The command for a button pressed in the media flyout / Game Bar.
fn media_command(button: MediaButton) -> Command {
    match button {
        MediaButton::Play => Command::Play,
        MediaButton::Pause => Command::Pause,
        MediaButton::Stop => Command::Stop,
        MediaButton::Next => Command::Next,
        MediaButton::Previous => Command::Previous,
        MediaButton::Seek(position_ms) => Command::Seek { position_ms },
    }
}

/// `true` when `position_ms` no longer matches what Windows extrapolates from
/// the last update `since` ago (a seek), or a periodic resync is due.
fn media_position_stale(shown: &MediaInfo, since: Duration, position_ms: u64) -> bool {
    if !matches!(shown.status, MediaStatus::Playing | MediaStatus::Paused) {
        return false;
    }
    let playing = shown.status == MediaStatus::Playing;
    let expected = shown.position_ms + if playing { since.as_millis() as u64 } else { 0 };
    expected.abs_diff(position_ms) > SEEK_DRIFT.as_millis() as u64 || (playing && since >= MEDIA_RESYNC)
}

/// `true` when Windows should be told about `next`.
fn media_needs_update(shown: Option<&MediaInfo>, since: Duration, next: &MediaInfo) -> bool {
    let Some(shown) = shown else { return true };
    !shown.same_metadata(next)
        || shown.status != next.status
        || shown.duration_ms != next.duration_ms
        || shown.can_next != next.can_next
        || shown.can_previous != next.can_previous
        || media_position_stale(shown, since, next.position_ms)
}

/// The Windows media controls and what they currently show.
struct MediaFeed {
    controls: MediaControls,
    shown: Option<MediaInfo>,
    sent_at: Instant,
}

impl MediaFeed {
    fn push(&mut self, info: MediaInfo) {
        if media_needs_update(self.shown.as_ref(), self.sent_at.elapsed(), &info) {
            self.controls.update(info.clone());
            self.shown = Some(info);
            self.sent_at = Instant::now();
        }
    }

    fn position_stale(&self, position_ms: u64) -> bool {
        self.shown.as_ref().is_some_and(|s| media_position_stale(s, self.sent_at.elapsed(), position_ms))
    }
}

/// The running desktop shell.
pub struct Desktop {
    hotkeys: Option<HotkeyService>,
    tray: Option<Arc<Tray>>,
    overlay: Option<Arc<OverlayService>>,
    feeder: Option<JoinHandle<()>>,
    stop_tx: crossbeam_channel::Sender<()>,
}

impl Desktop {
    /// Starts media controls, hotkeys, tray and overlay according to `config`.
    /// Failures of one component are logged and do not prevent the others.
    pub fn start(host: &Arc<DaemonHost>, config: &Config) -> Desktop {
        let weak = Arc::downgrade(host);
        let data_dir = host.paths().data_dir;

        let media = if config.tray.media_controls {
            let w = weak.clone();
            match MediaControls::start(move |button| dispatch_weak(&w, media_command(button))) {
                Ok(controls) => {
                    tracing::info!("system media controls registered");
                    Some(MediaFeed { controls, shown: None, sent_at: Instant::now() })
                }
                Err(e) => {
                    tracing::warn!("system media controls unavailable: {e}");
                    None
                }
            }
        } else {
            None
        };

        let hotkeys = if config.hotkeys.enabled {
            let w = weak.clone();
            let started = HotkeyService::start(hotkey_bindings(config, media.is_some()), move |action| {
                match Command::from_action_name(&action) {
                    Some(cmd) => dispatch_weak(&w, cmd),
                    None => tracing::warn!("hotkey bound to unknown action {action:?}"),
                }
            });
            match started {
                Ok(service) => {
                    for f in service.failures() {
                        tracing::warn!("hotkey {} = {:?} not registered: {}", f.action, f.combo, f.reason);
                    }
                    tracing::info!("{} global hotkeys registered", service.registered().len());
                    Some(service)
                }
                Err(e) => {
                    tracing::warn!("global hotkeys unavailable: {e}");
                    None
                }
            }
        } else {
            None
        };

        let tray = if config.tray.enabled {
            let w = weak.clone();
            match Tray::start(&tooltip_text(&host.snapshot()), move |action| dispatch_weak(&w, action.command())) {
                Ok(t) => Some(Arc::new(t)),
                Err(e) => {
                    tracing::warn!("tray icon unavailable: {e}");
                    None
                }
            }
        } else {
            None
        };

        let overlay_cfg = effective_overlay_config(&config.overlay, &data_dir);
        let w = weak.clone();
        let dir = data_dir.clone();
        let overlay = match OverlayService::start(overlay_cfg, move |event| match event {
            OverlayEvent::Command(cmd) => dispatch_weak(&w, cmd),
            OverlayEvent::Moved { monitor, position } => save_placement(&dir, monitor, position),
            OverlayEvent::StateChanged { visible, interactive } => {
                if let Some(h) = w.upgrade() {
                    h.emit(Event::OverlayChanged { visible, interactive });
                }
            }
        }) {
            Ok(o) => {
                let o = Arc::new(o);
                host.set_overlay(Some(o.clone() as Arc<dyn OverlayControl>));
                Some(o)
            }
            Err(e) => {
                tracing::warn!("overlay unavailable: {e}");
                None
            }
        };

        let (stop_tx, stop_rx) = crossbeam_channel::bounded(1);
        let feeder = Feeder {
            host: host.clone(),
            events: host.subscribe(),
            stop: stop_rx,
            overlay: overlay.clone(),
            tray: tray.clone(),
            media,
            art: Arc::new(Mutex::new(ArtState::default())),
            fetching: Arc::new(AtomicBool::new(false)),
            tooltip: String::new(),
            show_lyrics: config.overlay.lyrics,
            lyrics: Arc::new(Mutex::new(LyricsState::default())),
            lyrics_fetching: Arc::new(AtomicBool::new(false)),
            next_line_in: None,
        };
        let feeder = match std::thread::Builder::new().name("gengfi-shell".into()).spawn(move || feeder.run()) {
            Ok(h) => Some(h),
            Err(e) => {
                tracing::warn!("cannot spawn the shell feeder thread: {e}");
                None
            }
        };
        Desktop { hotkeys, tray, overlay, feeder, stop_tx }
    }

    /// Stops every component (hotkeys first so no new command arrives).
    pub fn stop(mut self, host: &DaemonHost) {
        if let Some(h) = self.hotkeys.take() {
            h.stop();
        }
        let _ = self.stop_tx.try_send(());
        if let Some(f) = self.feeder.take() {
            let _ = f.join();
        }
        host.set_overlay(None);
        if let Some(o) = self.overlay.take() {
            match Arc::try_unwrap(o) {
                Ok(o) => o.stop(),
                Err(o) => drop(o),
            }
        }
        if let Some(t) = self.tray.take() {
            match Arc::try_unwrap(t) {
                Ok(t) => t.stop(),
                Err(t) => drop(t),
            }
        }
    }
}

/// Artwork of the current track, decoded for the overlay.
#[derive(Default)]
struct ArtState {
    /// Video id the artwork belongs to (or was attempted for).
    key: String,
    art: Option<Arc<Artwork>>,
}

/// Synced lyrics of the current track, for the overlay's karaoke line.
#[derive(Default)]
struct LyricsState {
    /// Video id the lyrics belong to (or were attempted for).
    key: String,
    lines: Option<Arc<Vec<LyricLine>>>,
}

/// The lyric line at `position_ms` and the time until the next line starts.
fn lyric_at(lines: &[LyricLine], position_ms: u64) -> (Option<String>, Option<Duration>) {
    let next = lines.iter().find(|l| l.start_ms > position_ms).map(|l| Duration::from_millis(l.start_ms - position_ms));
    let line = gengfi_core::lyrics::active_line(lines, position_ms)
        .map(|i| lines[i].text.trim())
        .filter(|t| !t.is_empty())
        .map(str::to_owned);
    (line, next)
}

/// Feeds the overlay, the tray tooltip and the Windows media controls from
/// engine events (the media controls are dropped, hence removed, with it).
struct Feeder {
    host: Arc<DaemonHost>,
    events: crossbeam_channel::Receiver<Event>,
    stop: crossbeam_channel::Receiver<()>,
    overlay: Option<Arc<OverlayService>>,
    tray: Option<Arc<Tray>>,
    media: Option<MediaFeed>,
    art: Arc<Mutex<ArtState>>,
    fetching: Arc<AtomicBool>,
    tooltip: String,
    show_lyrics: bool,
    lyrics: Arc<Mutex<LyricsState>>,
    lyrics_fetching: Arc<AtomicBool>,
    /// Time from the last refresh to the next lyric line (refresh then).
    next_line_in: Option<Duration>,
}

impl Feeder {
    /// How long to wait before the next periodic refresh.
    fn wait(&self, visible: bool) -> Duration {
        if !visible {
            // Events do the rest, showing the overlay included.
            return HIDDEN_WAIT;
        }
        match self.next_line_in {
            Some(d) => d.clamp(Duration::from_millis(30), REFRESH),
            None => REFRESH,
        }
    }

    fn run(mut self) {
        let mut last_refresh = Instant::now();
        self.refresh();
        loop {
            let mut dirty = false;
            let mut position = None;
            let visible = self.overlay.as_ref().is_some_and(|o| o.is_visible());
            let wait = self.wait(visible);
            crossbeam_channel::select! {
                recv(self.stop) -> _ => break,
                recv(self.events) -> ev => match ev {
                    Ok(Event::Shutdown) | Err(_) => break,
                    Ok(Event::Position { position_ms, .. }) => position = Some(position_ms),
                    Ok(_) => dirty = true,
                },
                default(wait) => {}
            }
            if dirty || (visible && last_refresh.elapsed() >= wait) {
                self.refresh();
                last_refresh = Instant::now();
            } else if let Some(pos) = position
                && self.media.as_ref().is_some_and(|m| m.position_stale(pos))
            {
                // A seek (or a periodic resync): only the media controls need it.
                let snapshot = self.host.snapshot();
                self.refresh_media(&snapshot);
            }
        }
    }

    fn refresh_media(&mut self, snapshot: &PlayerSnapshot) {
        if let Some(media) = &mut self.media {
            media.push(media_info(snapshot, time::now_ms()));
        }
    }

    fn refresh(&mut self) {
        let snapshot = self.host.snapshot();
        self.refresh_media(&snapshot);
        if let Some(tray) = &self.tray {
            let tip = tooltip_text(&snapshot);
            if tip != self.tooltip {
                tray.set_tooltip(&tip);
                self.tooltip = tip;
            }
        }
        let Some(overlay) = &self.overlay else { return };
        let key = snapshot.current.as_ref().map(|i| i.track.video_id.as_str().to_owned()).unwrap_or_default();
        let art = {
            let state = self.art.lock();
            (state.key == key).then(|| state.art.clone()).flatten()
        };
        if !key.is_empty() && self.art.lock().key != key {
            self.fetch_artwork(&snapshot, key.clone());
        }
        let now = time::now_ms();
        let mut model = OverlayModel::from_snapshot(&snapshot, now, art);
        self.next_line_in = None;
        if self.show_lyrics && !key.is_empty() {
            let lines = {
                let state = self.lyrics.lock();
                (state.key == key).then(|| state.lines.clone()).flatten()
            };
            if self.lyrics.lock().key != key {
                self.fetch_lyrics(key);
            }
            if let Some(lines) = lines {
                let (line, next) = lyric_at(&lines, model.position_ms);
                model.lyric = line;
                self.next_line_in = next.filter(|_| model.playing);
            }
        }
        overlay.update(model);
    }

    /// Fetches the synced lyrics of `key` on a short-lived thread (at most one
    /// at a time); they show up on the next refresh.
    fn fetch_lyrics(&self, key: String) {
        if self.lyrics_fetching.swap(true, Ordering::AcqRel) {
            return;
        }
        let (host, state, fetching) = (self.host.clone(), self.lyrics.clone(), self.lyrics_fetching.clone());
        let spawned = std::thread::Builder::new().name("gengfi-shell-lyrics".into()).spawn(move || {
            let lines = host
                .lyrics(&VideoId::new(&key))
                .inspect_err(|e| tracing::debug!("overlay lyrics: {e}"))
                .ok()
                .flatten()
                .filter(|l| !l.synced.is_empty())
                .map(|l| Arc::new(l.synced));
            *state.lock() = LyricsState { key, lines };
            fetching.store(false, Ordering::Release);
        });
        if spawned.is_err() {
            self.lyrics_fetching.store(false, Ordering::Release);
        }
    }

    /// Fetches and decodes the artwork of the current track on a short-lived
    /// thread (at most one at a time). The result shows up on the next refresh.
    fn fetch_artwork(&self, snapshot: &PlayerSnapshot, key: String) {
        let Some(url) =
            snapshot.current.as_ref().and_then(|i| i.track.thumbnail(OVERLAY_ART_PX)).map(|t| t.url.clone())
        else {
            *self.art.lock() = ArtState { key, art: None };
            return;
        };
        if self.fetching.swap(true, Ordering::AcqRel) {
            return; // retried on a later refresh
        }
        let (cache, state, fetching) = (self.host.artwork_cache().clone(), self.art.clone(), self.fetching.clone());
        let spawned = std::thread::Builder::new().name("gengfi-shell-art".into()).spawn(move || {
            let art = cache
                .get(&url, Some(OVERLAY_ART_PX))
                .and_then(|bytes| Artwork::decode(&bytes.bytes))
                .map(Arc::new)
                .inspect_err(|e| tracing::debug!("overlay artwork: {e}"))
                .ok();
            *state.lock() = ArtState { key, art };
            fetching.store(false, Ordering::Release);
        });
        if spawned.is_err() {
            self.fetching.store(false, Ordering::Release);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_model::QueueItem;
    use gengfi_plugin::testing::sample_track;

    #[test]
    fn lyric_line_and_next_change() {
        let lines: Vec<LyricLine> = [(1_000, "made-up one"), (3_000, ""), (5_000, "made-up two")]
            .iter()
            .map(|(s, t)| LyricLine { start_ms: *s, text: (*t).to_owned(), ..Default::default() })
            .collect();
        assert_eq!(lyric_at(&lines, 500), (None, Some(Duration::from_millis(500))));
        assert_eq!(lyric_at(&lines, 1_200), (Some("made-up one".into()), Some(Duration::from_millis(1_800))));
        assert_eq!(lyric_at(&lines, 3_500).0, None, "instrumental gap shows the artists");
        assert_eq!(lyric_at(&lines, 9_000), (Some("made-up two".into()), None));
    }

    #[test]
    fn tooltips() {
        let mut snap = PlayerSnapshot::default();
        assert_eq!(tooltip_text(&snap), "Geng-fi");
        snap.current = Some(QueueItem { id: 1, track: sample_track("abcdefghijk", "Song", "Band"), origin: None });
        snap.status = PlaybackStatus::Playing;
        assert_eq!(tooltip_text(&snap), "Geng-fi: Band — Song");
        snap.status = PlaybackStatus::Paused;
        assert!(tooltip_text(&snap).contains("paused"));
    }

    #[test]
    fn media_keys_are_left_to_windows_only_with_media_controls() {
        let mut config = Config::default();
        config.hotkeys.bindings.insert("volume_up".into(), "MediaNextTrack".into());
        config.hotkeys.bindings.insert("stop".into(), "Ctrl+MediaStop".into());
        let all = hotkey_bindings(&config, false);
        assert_eq!(all.len(), config.hotkeys.active_bindings().len());
        let kept = hotkey_bindings(&config, true);
        let actions: Vec<&str> = kept.iter().map(|(a, _)| a.as_str()).collect();
        for gone in ["toggle_play", "next", "previous"] {
            assert!(!actions.contains(&gone), "{gone} should go through Windows");
        }
        // Other actions on media keys, and media keys with modifiers, stay.
        assert!(actions.contains(&"volume_up") && actions.contains(&"stop") && actions.contains(&"toggle_like"));
    }

    #[test]
    fn media_info_from_snapshot() {
        let mut snap = PlayerSnapshot::default();
        assert_eq!(media_info(&snap, 0).status, MediaStatus::Closed);
        let mut track = sample_track("abcdefghijk", "Song", "Band");
        track.duration_ms = Some(200_000);
        snap.current = Some(QueueItem { id: 1, track, origin: None });
        snap.status = PlaybackStatus::Playing;
        snap.position_ms = 10_000;
        snap.captured_at_ms = 1_000;
        snap.index = Some(0);
        snap.queue_len = 1;
        let info = media_info(&snap, 3_000);
        assert_eq!((info.title.as_str(), info.artist.as_str()), ("Song", "Band"));
        assert_eq!((info.status, info.position_ms, info.duration_ms), (MediaStatus::Playing, 12_000, Some(200_000)));
        assert!(!info.can_next && info.can_previous, "last track, no autoplay, no repeat");
        snap.autoplay = true;
        assert!(media_info(&snap, 3_000).can_next);
        snap.status = PlaybackStatus::Buffering;
        assert_eq!(media_info(&snap, 3_000).status, MediaStatus::Playing);
        snap.status = PlaybackStatus::Loading;
        assert_eq!(media_info(&snap, 3_000).status, MediaStatus::Changing);
    }

    #[test]
    fn media_updates_on_changes_seeks_and_resyncs() {
        let shown = MediaInfo {
            title: "Song".into(),
            position_ms: 10_000,
            duration_ms: Some(200_000),
            status: MediaStatus::Playing,
            ..Default::default()
        };
        let at = |position_ms| MediaInfo { position_ms, ..shown.clone() };
        let secs = Duration::from_secs;
        assert!(media_needs_update(None, secs(0), &shown));
        // Normal progress: Windows extrapolates, nothing to send.
        assert!(!media_needs_update(Some(&shown), secs(5), &at(15_000)));
        // Seek forward / backward.
        assert!(media_needs_update(Some(&shown), secs(5), &at(60_000)));
        assert!(media_needs_update(Some(&shown), secs(5), &at(1_000)));
        // Periodic resync while playing.
        assert!(media_needs_update(Some(&shown), MEDIA_RESYNC, &at(10_000 + MEDIA_RESYNC.as_millis() as u64)));
        // Pause, new track.
        assert!(media_needs_update(Some(&shown), secs(1), &MediaInfo { status: MediaStatus::Paused, ..at(11_000) }));
        assert!(media_needs_update(Some(&shown), secs(1), &MediaInfo { title: "Other".into(), ..at(0) }));
        // Paused: the position does not move.
        let paused = MediaInfo { status: MediaStatus::Paused, ..shown.clone() };
        assert!(!media_needs_update(Some(&paused), secs(60), &paused));
        // Nothing loaded stays quiet.
        let closed = MediaInfo::default();
        assert!(!media_needs_update(Some(&closed), secs(60), &closed));
    }

    #[test]
    fn media_buttons_map_to_commands() {
        assert_eq!(media_command(MediaButton::Play), Command::Play);
        assert_eq!(media_command(MediaButton::Pause), Command::Pause);
        assert_eq!(media_command(MediaButton::Next), Command::Next);
        assert_eq!(media_command(MediaButton::Previous), Command::Previous);
        assert_eq!(media_command(MediaButton::Seek(42_000)), Command::Seek { position_ms: 42_000 });
    }

    #[test]
    fn placement_overrides_config() {
        let dir = std::env::temp_dir().join(format!("geng-fi-service-shell-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = OverlayConfig::default();
        assert_eq!(effective_overlay_config(&cfg, &dir), cfg);
        save_placement(&dir, 1, OverlayPosition::Custom { x: 10, y: 20 });
        let eff = effective_overlay_config(&cfg, &dir);
        assert_eq!(eff.monitor, 1);
        assert_eq!(eff.position, OverlayPosition::Custom { x: 10, y: 20 });
        let _ = std::fs::remove_dir_all(dir);
    }
}
