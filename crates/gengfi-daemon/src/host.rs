//! [`DaemonHost`]: the daemon's implementation of [`gengfi_plugin::Host`],
//! shared by the local API server, the extensions and the desktop shell.

use crate::audio::SharedAudio;
use gengfi_api::ApiServerHandle;
use gengfi_core::lyrics::{self, LyricsService};
use gengfi_core::{ArtworkCache, EngineHandle, ExtensionHost, StatsStore};
use gengfi_model::diagnostics::{CacheStats, Diagnostics, ExtensionStatus, ProcessStats};
use gengfi_model::paths::AppPaths;
use gengfi_model::service::{AccountService, Catalog, StreamResolver};
use gengfi_model::{Command, Event, GengfiError, OverlayAction, PlayerSnapshot, QueueSnapshot, Result};
use gengfi_plugin::{ArtworkBytes, EventReceiver, ExtHttpRequest, ExtHttpResponse, Host};
use gengfi_ytm::YtMusic;
use parking_lot::RwLock;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

/// The in-game overlay as seen by the host (implemented by the desktop shell).
pub trait OverlayControl: Send + Sync {
    fn apply(&self, action: OverlayAction);
}

/// Why the daemon is stopping.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShutdownReason {
    /// `Command::Shutdown` (API, CLI, tray Quit, hotkey, extension).
    Command,
    /// Ctrl+C, console close, logoff or system shutdown.
    Signal,
}

/// Sender side of the shutdown request channel (cheap to clone).
#[derive(Clone)]
pub struct ShutdownSignal(crossbeam_channel::Sender<ShutdownReason>);

impl ShutdownSignal {
    /// Creates the signal and the receiver the main thread waits on.
    pub fn new() -> (ShutdownSignal, crossbeam_channel::Receiver<ShutdownReason>) {
        let (tx, rx) = crossbeam_channel::bounded(4);
        (ShutdownSignal(tx), rx)
    }

    /// Requests a graceful shutdown (idempotent, never blocks).
    pub fn request(&self, reason: ShutdownReason) {
        let _ = self.0.try_send(reason);
    }
}

/// Everything the daemon wires together.
/// Longest time one offline download may take.
const OFFLINE_DOWNLOAD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(600);

pub struct DaemonHost {
    engine: EngineHandle,
    ytm: Arc<YtMusic>,
    artwork: Arc<ArtworkCache>,
    extensions: Arc<ExtensionHost>,
    audio: Option<SharedAudio>,
    api: OnceLock<ApiServerHandle>,
    overlay: RwLock<Option<Arc<dyn OverlayControl>>>,
    shutdown: ShutdownSignal,
    paths: AppPaths,
    stats: StatsStore,
    lyrics: LyricsService,
    started: Instant,
    /// The listening room this PC is in.
    room: parking_lot::Mutex<Option<crate::room::Room>>,
    /// Downloads of tracks kept offline (created on first use).
    offline_loader: OnceLock<gengfi_audio::LoaderContext>,
    /// The user's own music files.
    local: Arc<gengfi_core::local::LocalLibrary>,
    /// YouTube Music with the local files.
    catalog: Arc<dyn Catalog>,
}

/// Constructor arguments of [`DaemonHost`].
pub struct HostParts {
    pub engine: EngineHandle,
    pub ytm: Arc<YtMusic>,
    pub artwork: Arc<ArtworkCache>,
    pub extensions: Arc<ExtensionHost>,
    pub audio: Option<SharedAudio>,
    pub shutdown: ShutdownSignal,
    pub paths: AppPaths,
    pub stats: StatsStore,
    pub local: Arc<gengfi_core::local::LocalLibrary>,
    /// The catalog the engine uses (YouTube Music with the local files).
    pub catalog: Arc<dyn Catalog>,
}

impl DaemonHost {
    pub fn new(parts: HostParts) -> Arc<DaemonHost> {
        Arc::new(DaemonHost {
            engine: parts.engine,
            ytm: parts.ytm,
            artwork: parts.artwork,
            extensions: parts.extensions,
            audio: parts.audio,
            api: OnceLock::new(),
            overlay: RwLock::new(None),
            shutdown: parts.shutdown,
            stats: parts.stats,
            lyrics: LyricsService::new()
                .with_choices_file(parts.paths.data_dir.join(lyrics::CHOICES_FILE))
                .with_translations_dir(parts.paths.data_dir.clone()),
            paths: parts.paths,
            started: Instant::now(),
            offline_loader: OnceLock::new(),
            room: parking_lot::Mutex::new(None),
            local: parts.local,
            catalog: parts.catalog,
        })
    }

    pub fn artwork_cache(&self) -> &Arc<ArtworkCache> {
        &self.artwork
    }

    /// Registers the running API server (for SSE client counts).
    pub fn set_api(&self, api: ApiServerHandle) {
        let _ = self.api.set(api);
    }

    /// Installs (or removes) the overlay controller.
    pub fn set_overlay(&self, overlay: Option<Arc<dyn OverlayControl>>) {
        *self.overlay.write() = overlay;
    }

    fn overlay_command(&self, action: OverlayAction) -> Result<()> {
        let overlay = self.overlay.read().clone();
        let Some(overlay) = overlay else {
            return Err(GengfiError::unavailable("the overlay is not available (desktop shell disabled)"));
        };
        overlay.apply(action);
        Ok(())
    }

    /// The track behind `id`: the current or a queued entry already has the
    /// metadata LRCLIB needs, otherwise it is asked from the catalog.
    fn lyrics_track(&self, id: &gengfi_model::VideoId) -> Result<gengfi_model::Track> {
        let known = self
            .engine
            .snapshot()
            .current
            .filter(|i| &i.track.video_id == id)
            .map(|i| i.track)
            .or_else(|| self.engine.queue().items.into_iter().find(|i| &i.track.video_id == id).map(|i| i.track));
        match known {
            Some(t) => Ok(t),
            None => self.catalog.track(id),
        }
    }

    fn caches(&self) -> Vec<CacheStats> {
        let mut caches = vec![self.artwork.stats()];
        if let Some(stats) = self.audio.as_ref().and_then(SharedAudio::cache_stats) {
            caches.push(stats);
        }
        caches
    }
}

impl DaemonHost {
    /// A random secret of this PC, kept from one room to the next.
    fn room_device(&self) -> Option<String> {
        let path = self.paths.data_dir.join("room-device");
        if let Ok(kept) = std::fs::read_to_string(&path)
            && kept.trim().len() == 32
        {
            return Some(kept.trim().to_owned());
        }
        let new = gengfi_win::random::hex(16).ok()?;
        std::fs::write(&path, &new).ok()?;
        Some(new)
    }

    /// Address of the account's photo, shown to the others in a room.
    fn profile_photo(&self) -> Option<String> {
        self.ytm.status().account?.photo.into_iter().max_by_key(|t| t.width).map(|t| t.url)
    }
}

impl Host for DaemonHost {
    fn dispatch(&self, command: Command) -> Result<()> {
        tracing::debug!(command = command.name(), "dispatch");
        // Everything the user does comes through here (window, keys, overlay,
        // scripts); the room itself talks to the engine. Not waited for: a room
        // being opened holds the lock for long, and we aren't a guest then.
        // A phone must be able to fall silent: a call, headphones unplugged.
        let falls_silent = cfg!(target_os = "android") && command == Command::Pause;
        let refused = self.room.try_lock_for(std::time::Duration::from_millis(50)).is_some_and(|room| {
            room.as_ref().is_some_and(|r| {
                if falls_silent {
                    r.pause_here();
                }
                !falls_silent && r.refuses(&command, || self.engine.snapshot().settings)
            })
        });
        if refused {
            return Err(GengfiError::invalid("the room's host manages the music"));
        }
        match command {
            Command::Overlay(action) => self.overlay_command(action),
            Command::ShowWindow => crate::runtime::show_window(),
            Command::Shutdown => {
                self.shutdown.request(ShutdownReason::Command);
                Ok(())
            }
            other => self.engine.dispatch(other),
        }
    }

    fn snapshot(&self) -> PlayerSnapshot {
        self.engine.snapshot()
    }

    fn queue(&self) -> QueueSnapshot {
        self.engine.queue()
    }

    fn subscribe(&self) -> EventReceiver {
        self.engine.subscribe()
    }

    fn emit(&self, event: Event) {
        self.engine.emit(event);
    }

    fn catalog(&self) -> Arc<dyn Catalog> {
        self.catalog.clone()
    }

    fn account(&self) -> Arc<dyn AccountService> {
        self.ytm.clone()
    }

    fn open_url(&self, url: &str) -> Result<()> {
        if !gengfi_model::api::is_allowed_open_url(url) {
            return Err(GengfiError::invalid("this URL may not be opened"));
        }
        gengfi_win::open_url(url)
    }

    fn room_status(&self) -> gengfi_model::api::RoomStatus {
        self.room.lock().as_ref().map(crate::room::Room::status).unwrap_or_default()
    }

    fn room_host(&self, request: &gengfi_model::api::RoomHostRequest) -> Result<gengfi_model::api::RoomStatus> {
        if request.tunnel && cfg!(target_os = "android") {
            return Err(GengfiError::unsupported("a room can't be opened on a phone"));
        }
        let mut slot = self.room.lock();
        // An open room stays, with the guests in it: only ways in are added.
        let mut room = match slot.take() {
            Some(room) if room.is_host() => room,
            Some(room) if request.public => {
                *slot = Some(room);
                return Err(GengfiError::invalid("already listening with a friend"));
            }
            _ => {
                let photo = self.profile_photo();
                crate::room::Room::host(Arc::new(self.engine.clone()), &request.name, photo.as_deref())?
            }
        };
        let opened = if request.tunnel { room.open_tunnel(&self.paths.data_dir.join("cloudflared")) } else { Ok(()) };
        // The only way in before tunnels: what older clients expect.
        let opened =
            opened.and_then(|()| if request.direct || !request.tunnel { room.open_direct(true) } else { Ok(()) });
        room.opened_for(request.public);
        let status = room.status();
        *slot = Some(room);
        opened.map(|()| status)
    }

    fn room_join(&self, code: &str, name: &str) -> Result<gengfi_model::api::RoomStatus> {
        let mine = self.room.lock().as_ref().map(crate::room::Room::status);
        if let Some(mine) = mine.as_ref().and_then(|s| s.invite.as_ref())
            && gengfi_model::listen::ListenLink::parse(code)
                .and_then(|l| l.room)
                .is_some_and(|r| r.tunnel == mine.tunnel)
        {
            return Err(GengfiError::invalid("this is your own room"));
        }
        // The room we are in is only left once the other one let us in.
        let room = {
            let (photo, device) = (self.profile_photo(), self.room_device());
            crate::room::Room::join(Arc::new(self.engine.clone()), code, name, photo.as_deref(), device.as_deref())?
        };
        let status = room.status();
        let old = self.room.lock().replace(room);
        if let Some(old) = old {
            old.leave();
        }
        Ok(status)
    }

    fn room_say(&self, request: &gengfi_model::api::RoomSayRequest) -> Result<gengfi_model::api::RoomStatus> {
        let slot = self.room.lock();
        let room = slot.as_ref().ok_or_else(|| GengfiError::invalid("not in a room"))?;
        room.say(&request.text, request.track.as_ref())?;
        Ok(room.status())
    }

    fn room_lead(&self, member: Option<u64>) -> Result<gengfi_model::api::RoomStatus> {
        let slot = self.room.lock();
        let room = slot.as_ref().ok_or_else(|| GengfiError::invalid("not in a room"))?;
        room.hand_over(member)?;
        Ok(room.status())
    }

    fn room_remove(&self, member: u64) -> Result<gengfi_model::api::RoomStatus> {
        let slot = self.room.lock();
        let room = slot.as_ref().ok_or_else(|| GengfiError::invalid("not in a room"))?;
        room.remove(member)?;
        Ok(room.status())
    }

    fn room_leave(&self) {
        let room = self.room.lock().take();
        if let Some(room) = room {
            room.leave();
        }
    }

    fn room_unpublish(&self) {
        let mut slot = self.room.lock();
        if slot.as_mut().is_some_and(|room| !room.unpublish()) {
            let room = slot.take();
            drop(slot);
            if let Some(room) = room {
                room.leave();
            }
        }
    }

    fn spectrum(&self, bands: usize) -> Vec<f32> {
        self.audio.as_ref().map_or_else(Vec::new, |a| a.spectrum(bands))
    }

    fn diagnostics(&self) -> Diagnostics {
        let process = gengfi_win::current_process_stats().unwrap_or_else(|e| {
            tracing::debug!("process stats unavailable: {e}");
            ProcessStats { pid: std::process::id(), ..Default::default() }
        });
        Diagnostics {
            version: self.version(),
            uptime_secs: self.started.elapsed().as_secs(),
            process,
            audio: self.engine.audio_diagnostics(),
            caches: self.caches(),
            network: self.ytm.network_stats(),
            extensions: self.extensions.statuses(),
            api_clients: self.api.get().map_or(0, |a| u32::try_from(a.sse_clients()).unwrap_or(u32::MAX)),
        }
    }

    fn artwork(&self, url: &str, size: Option<u32>) -> Result<ArtworkBytes> {
        if url.starts_with(gengfi_core::local::COVER_PREFIX) {
            let (mime, bytes) =
                self.local.cover(url).ok_or_else(|| gengfi_model::GengfiError::not_found("this file has no cover"))?;
            let content_type = gengfi_core::artwork::sniff_image(&bytes).map_or(mime, str::to_owned);
            return Ok(ArtworkBytes { bytes, content_type });
        }
        self.artwork.get(url, size)
    }

    fn translation_settings(&self) -> Result<gengfi_model::LyricsTranslationSettings> {
        Ok(self.lyrics.translator().settings())
    }

    fn set_translation_settings(
        &self,
        deepl_key: Option<String>,
        email: Option<String>,
    ) -> Result<gengfi_model::LyricsTranslationSettings> {
        self.lyrics.translator().set_settings(deepl_key, email)
    }

    fn local_library(&self) -> Result<gengfi_model::LocalLibraryStatus> {
        Ok(self.local.status())
    }

    fn local_tracks(&self) -> Result<Vec<gengfi_model::Track>> {
        Ok(self.local.tracks())
    }

    fn set_local_folders(&self, folders: Vec<std::path::PathBuf>) -> Result<gengfi_model::LocalLibraryStatus> {
        self.local.set_folders_in_background(folders)
    }

    fn rescan_local(&self) -> Result<gengfi_model::LocalLibraryStatus> {
        Ok(self.local.rescan_in_background())
    }

    fn extensions(&self) -> Vec<ExtensionStatus> {
        self.extensions.statuses()
    }

    fn stats(&self, range: gengfi_model::StatsRange) -> Result<gengfi_model::StatsReport> {
        Ok(self.stats.report(range, gengfi_model::time::now_ms()))
    }

    fn blocklist(&self) -> Result<gengfi_model::Blocklist> {
        Ok(self.engine.blocklist())
    }

    fn resolve_stream(&self, id: &gengfi_model::VideoId) -> Result<gengfi_model::StreamInfo> {
        self.ytm.stream_resolver().resolve(id, &gengfi_model::StreamPreferences::default())
    }

    fn download_stream(&self, stream: &gengfi_model::StreamInfo, dest: &std::path::Path) -> Result<u64> {
        let loader = self.offline_loader.get_or_init(|| {
            // Through YouTube's proxy, like playback (the URL is tied to it).
            let proxy = self.ytm.config().proxy.clone();
            gengfi_audio::LoaderContext::new(&gengfi_audio::AudioConfig { proxy, ..Default::default() })
        });
        let done = loader.download_to(stream, dest, OFFLINE_DOWNLOAD_TIMEOUT);
        if done.as_ref().is_err_and(|e| e.kind == gengfi_model::ErrorKind::StreamExpired) {
            self.ytm.stream_resolver().refused(stream);
        }
        done
    }

    fn lyrics(&self, id: &gengfi_model::VideoId) -> Result<Option<gengfi_model::Lyrics>> {
        let track = self.lyrics_track(id)?;
        self.lyrics.lyrics(&track, self.catalog.as_ref(), self.engine.snapshot().settings.synced_lyrics)
    }

    fn lyrics_versions(&self, id: &gengfi_model::VideoId) -> Result<gengfi_model::LyricsVersions> {
        let track = self.lyrics_track(id)?;
        self.lyrics.versions(&track, self.catalog.as_ref(), self.engine.snapshot().settings.synced_lyrics)
    }

    fn lyrics_translation(&self, id: &gengfi_model::VideoId, lang: &str) -> Result<gengfi_model::LyricsTranslation> {
        let lyrics = self.lyrics(id)?.ok_or_else(|| gengfi_model::GengfiError::not_found("no lyrics for this song"))?;
        self.lyrics.translate(&lyrics, lang)
    }

    fn set_lyrics_choice(&self, id: &gengfi_model::VideoId, choice: gengfi_model::LyricsChoice) -> Result<()> {
        self.lyrics.set_choice(id, choice)
    }

    fn extension_http(&self, extension_id: &str, request: ExtHttpRequest) -> Result<ExtHttpResponse> {
        self.extensions.http(extension_id, request)
    }

    fn paths(&self) -> AppPaths {
        self.paths.clone()
    }

    fn version(&self) -> String {
        env!("CARGO_PKG_VERSION").to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_core::testing::{MockAudio, MockResolver};
    use gengfi_core::{ArtworkConfig, Engine, EngineConfig};
    use gengfi_ytm::{FileSecretStore, YtDlpMode, YtmConfig};
    use parking_lot::Mutex;

    #[derive(Default)]
    struct MockOverlay {
        actions: Mutex<Vec<OverlayAction>>,
    }

    impl OverlayControl for MockOverlay {
        fn apply(&self, action: OverlayAction) {
            self.actions.lock().push(action);
        }
    }

    fn host(tag: &str) -> (Arc<DaemonHost>, crossbeam_channel::Receiver<ShutdownReason>, AppPaths) {
        let paths =
            AppPaths::portable(std::env::temp_dir().join(format!("geng-fi-service-host-{tag}-{}", std::process::id())));
        paths.ensure().unwrap();
        let cfg = YtmConfig { use_ytdlp: YtDlpMode::Never, ..Default::default() };
        let ytm = YtMusic::new(cfg, &paths, Box::new(FileSecretStore::new(paths.credentials_file()))).unwrap();
        let (audio, _ctl) = MockAudio::new(true);
        let engine_cfg = EngineConfig { restore_session: false, ..Default::default() };
        let ytm_catalog: Arc<dyn Catalog> = ytm.clone();
        let engine = Engine::spawn(engine_cfg, ytm.clone(), MockResolver::new(), Box::new(audio), paths.clone());
        let (shutdown, rx) = ShutdownSignal::new();
        let host = DaemonHost::new(HostParts {
            engine,
            ytm,
            artwork: Arc::new(ArtworkCache::new(paths.artwork_cache_dir(), ArtworkConfig::default())),
            extensions: Arc::new(ExtensionHost::new()),
            audio: None,
            shutdown,
            paths: paths.clone(),
            stats: gengfi_core::StatsStore::new(paths.data_dir.join("stats")),
            local: Arc::new(gengfi_core::local::LocalLibrary::new(
                None,
                Arc::new(|_: &std::path::Path| None),
                Arc::new(|_: &std::path::Path| None),
            )),
            catalog: ytm_catalog,
        });
        (host, rx, paths)
    }

    #[test]
    fn routes_overlay_shutdown_and_engine_commands() {
        let (host, shutdown_rx, paths) = host("routes");
        // No overlay installed: a clear error.
        let err = host.dispatch(Command::Overlay(OverlayAction::Toggle)).unwrap_err();
        assert_eq!(err.kind, gengfi_model::ErrorKind::Unavailable);
        let overlay = Arc::new(MockOverlay::default());
        host.set_overlay(Some(overlay.clone()));
        host.dispatch(Command::Overlay(OverlayAction::Show)).unwrap();
        assert_eq!(*overlay.actions.lock(), vec![OverlayAction::Show]);
        // Shutdown is routed to the signal, the engine keeps running.
        host.dispatch(Command::Shutdown).unwrap();
        assert_eq!(shutdown_rx.try_recv().unwrap(), ShutdownReason::Command);
        assert!(!host.engine.is_stopped());
        // Everything else goes to the engine.
        host.dispatch(Command::SetVolume { volume: 33 }).unwrap();
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while host.snapshot().volume != 33 && Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(host.snapshot().volume, 33);
        host.engine.shutdown();
        let _ = std::fs::remove_dir_all(paths.data_dir.parent().unwrap_or(&paths.data_dir));
    }

    /// The media server refuses a song kept offline: the next addresses are
    /// asked for another way.
    #[test]
    fn a_refused_download_is_told_to_the_resolver() {
        use std::io::{Read, Write};
        let (host, _rx, paths) = host("refused");
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/song.m4a", server.local_addr().unwrap());
        let answer = std::thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            let _ = stream.read(&mut [0; 4096]);
            stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        });
        let names = host.ytm.stream_resolver().names();
        let stream = gengfi_model::StreamInfo { url, resolver: names[0].clone(), ..Default::default() };
        let error = host.download_stream(&stream, &paths.data_dir.join("song.m4a")).unwrap_err();
        assert_eq!(error.kind, gengfi_model::ErrorKind::StreamExpired);
        answer.join().unwrap();
        assert_eq!(host.ytm.stream_resolver().names(), [names[1].clone(), names[0].clone()]);
        host.engine.shutdown();
        let _ = std::fs::remove_dir_all(paths.data_dir.parent().unwrap_or(&paths.data_dir));
    }

    #[test]
    fn diagnostics_are_offline_and_complete() {
        let (host, _rx, paths) = host("diag");
        let d = host.diagnostics();
        assert_eq!(d.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(d.network.requests, 0);
        assert!(d.caches.iter().any(|c| c.name.contains("artwork")), "{:?}", d.caches);
        if cfg!(windows) {
            assert!(d.process.working_set_bytes > 0);
            assert!(d.process.thread_count > 1);
        }
        assert_eq!(d.api_clients, 0);
        host.engine.shutdown();
        let _ = std::fs::remove_dir_all(paths.data_dir.parent().unwrap_or(&paths.data_dir));
    }
}
