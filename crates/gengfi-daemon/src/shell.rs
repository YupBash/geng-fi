//! Desktop shell: global hotkeys, tray icon and the in-game overlay, fed from
//! engine events. Skipped entirely with `--no-desktop`.
//!
//! Callbacks running on the shell threads hold only a `Weak` reference to the
//! host so the host can own the overlay without a reference cycle.

use crate::config::Config;
use crate::host::{DaemonHost, OverlayControl};
use gengfi_model::{Command, Event, LyricLine, OverlayAction, PlaybackStatus, PlayerSnapshot, VideoId, time};
use gengfi_plugin::Host;
use gengfi_win::{
    Artwork, HotkeyService, OverlayConfig, OverlayEvent, OverlayModel, OverlayPosition, OverlayService, Tray,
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

/// The running desktop shell.
pub struct Desktop {
    hotkeys: Option<HotkeyService>,
    tray: Option<Arc<Tray>>,
    overlay: Option<Arc<OverlayService>>,
    feeder: Option<JoinHandle<()>>,
    stop_tx: crossbeam_channel::Sender<()>,
}

impl Desktop {
    /// Starts hotkeys, tray and overlay according to `config`. Failures of one
    /// component are logged and do not prevent the others.
    pub fn start(host: &Arc<DaemonHost>, config: &Config) -> Desktop {
        let weak = Arc::downgrade(host);
        let data_dir = host.paths().data_dir;

        let hotkeys = if config.hotkeys.enabled {
            let w = weak.clone();
            let started = HotkeyService::start(config.hotkeys.active_bindings(), move |action| {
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

/// Feeds the overlay and the tray tooltip from engine events.
struct Feeder {
    host: Arc<DaemonHost>,
    events: crossbeam_channel::Receiver<Event>,
    stop: crossbeam_channel::Receiver<()>,
    overlay: Option<Arc<OverlayService>>,
    tray: Option<Arc<Tray>>,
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
    fn wait(&self) -> Duration {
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
            let wait = self.wait();
            crossbeam_channel::select! {
                recv(self.stop) -> _ => break,
                recv(self.events) -> ev => match ev {
                    Ok(Event::Shutdown) | Err(_) => break,
                    Ok(Event::Position { .. }) => {}
                    Ok(_) => dirty = true,
                },
                default(wait) => {}
            }
            let visible = self.overlay.as_ref().is_some_and(|o| o.is_visible());
            if dirty || (visible && last_refresh.elapsed() >= wait) {
                self.refresh();
                last_refresh = Instant::now();
            }
        }
    }

    fn refresh(&mut self) {
        let snapshot = self.host.snapshot();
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
            .map(|(s, t)| LyricLine { start_ms: *s, text: (*t).to_owned() })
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
