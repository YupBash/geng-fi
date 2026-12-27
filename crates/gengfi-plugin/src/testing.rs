//! Test doubles for extension, API and client tests: an in-memory [`MockHost`]
//! that records commands and broadcasts events, plus a canned [`MockCatalog`] and
//! [`MockAccount`]. No network, no audio, no threads of its own.

use crate::{ArtworkBytes, EventReceiver, ExtHttpRequest, ExtHttpResponse, Host};
use gengfi_model::api::{RoomHostRequest, RoomRole, RoomStatus};
use gengfi_model::diagnostics::{Diagnostics, ExtensionStatus};
use gengfi_model::paths::AppPaths;
use gengfi_model::service::{
    AccountService, AuthMethod, AuthStatus, BrowserLoginPhase, BrowserLoginState, BrowserLoginStep, Catalog,
    CreatePlaylist, DeviceCode, OAuthPoll, PlaylistItemRef,
};
use gengfi_model::*;
use parking_lot::Mutex;
use std::sync::Arc;

/// Builds a simple track for tests.
pub fn sample_track(id: &str, title: &str, artist: &str) -> Track {
    Track {
        video_id: VideoId::new(id),
        title: title.into(),
        artists: vec![ArtistRef { name: artist.into(), id: Some(ArtistId::new(format!("UC{artist}"))) }],
        album: Some(AlbumRef { name: format!("{title} (Album)"), id: Some(AlbumId::new(format!("MPREb_{id}"))) }),
        duration_ms: Some(200_000),
        thumbnails: vec![Thumbnail {
            url: format!("https://lh3.googleusercontent.com/{id}=w60-h60-l90-rj"),
            width: 60,
            height: 60,
        }],
        kind: TrackKind::Song,
        ..Default::default()
    }
}

/// In-memory host. Commands are recorded (and a few simple ones applied to the
/// snapshot so tests can observe effects); events emitted via [`Host::emit`] or
/// [`MockHost::push_event`] are broadcast to every subscriber.
pub struct MockHost {
    pub commands: Mutex<Vec<Command>>,
    pub snapshot: Mutex<PlayerSnapshot>,
    pub queue: Mutex<QueueSnapshot>,
    subscribers: Mutex<Vec<crossbeam_channel::Sender<Event>>>,
    pub catalog: Arc<MockCatalog>,
    pub account: Arc<MockAccount>,
    pub paths: AppPaths,
    /// Response returned by `extension_http` (None → NotFound error).
    pub ext_http_response: Mutex<Option<ExtHttpResponse>>,
    pub ext_http_requests: Mutex<Vec<(String, ExtHttpRequest)>>,
    /// Video ids passed to `download_stream`, in order.
    pub downloads: Mutex<Vec<String>>,
    /// Video ids whose download fails.
    pub failing_downloads: Mutex<Vec<String>>,
    /// How many of the next downloads the media server refuses (HTTP 403).
    pub refused_downloads: Mutex<u32>,
    /// Lyrics choices saved through `set_lyrics_choice`, in order.
    pub lyrics_choices: Mutex<Vec<(VideoId, LyricsChoice)>>,
    /// The listening room, and the requests that opened it.
    pub room: Mutex<RoomStatus>,
    pub room_requests: Mutex<Vec<RoomHostRequest>>,
}

impl MockHost {
    pub fn new() -> Arc<Self> {
        let root = std::env::temp_dir().join(format!("gengfi-mockhost-{}", std::process::id()));
        Arc::new(Self {
            commands: Mutex::new(Vec::new()),
            snapshot: Mutex::new(PlayerSnapshot { volume: 70, ..Default::default() }),
            queue: Mutex::new(QueueSnapshot::default()),
            subscribers: Mutex::new(Vec::new()),
            catalog: Arc::new(MockCatalog::default()),
            account: Arc::new(MockAccount::default()),
            paths: AppPaths::portable(root),
            ext_http_response: Mutex::new(None),
            ext_http_requests: Mutex::new(Vec::new()),
            downloads: Mutex::new(Vec::new()),
            failing_downloads: Mutex::new(Vec::new()),
            refused_downloads: Mutex::new(0),
            lyrics_choices: Mutex::new(Vec::new()),
            room: Mutex::default(),
            room_requests: Mutex::default(),
        })
    }

    /// Broadcasts an event to all subscribers (as if the engine produced it).
    pub fn push_event(&self, event: Event) {
        // Keep full subscribers (the event is dropped for them), forget disconnected ones.
        self.subscribers.lock().retain(|tx| match tx.try_send(event.clone()) {
            Ok(()) | Err(crossbeam_channel::TrySendError::Full(_)) => true,
            Err(crossbeam_channel::TrySendError::Disconnected(_)) => false,
        });
    }

    pub fn take_commands(&self) -> Vec<Command> {
        std::mem::take(&mut *self.commands.lock())
    }

    pub fn set_playing(&self, track: Track) {
        let mut s = self.snapshot.lock();
        s.status = PlaybackStatus::Playing;
        s.duration_ms = track.duration_ms;
        s.current = Some(QueueItem { id: 1, track, origin: None });
        s.index = Some(0);
        s.queue_len = s.queue_len.max(1);
        s.captured_at_ms = time::now_ms();
    }
}

impl Host for MockHost {
    fn room_status(&self) -> RoomStatus {
        self.room.lock().clone()
    }
    fn room_host(&self, request: &RoomHostRequest) -> Result<RoomStatus> {
        self.room_requests.lock().push(request.clone());
        let mut room = self.room.lock();
        room.role = Some(RoomRole::Host);
        room.host_name.clone_from(&request.name);
        room.public |= request.public;
        Ok(room.clone())
    }
    fn room_leave(&self) {
        *self.room.lock() = RoomStatus::default();
    }
    fn room_unpublish(&self) {
        *self.room.lock() = RoomStatus::default();
    }
    fn resolve_stream(&self, id: &VideoId) -> Result<StreamInfo> {
        Ok(StreamInfo {
            video_id: id.clone(),
            url: format!("https://mock.invalid/{id}"),
            codec: AudioCodec::Aac,
            container: Container::Mp4,
            itag: Some(140),
            content_length: Some(4),
            ..Default::default()
        })
    }
    fn download_stream(&self, stream: &StreamInfo, dest: &std::path::Path) -> Result<u64> {
        let id = stream.video_id.as_str().to_owned();
        self.downloads.lock().push(id.clone());
        if self.failing_downloads.lock().contains(&id) {
            return Err(GengfiError::network("mock download failed"));
        }
        let mut refused = self.refused_downloads.lock();
        if *refused > 0 {
            *refused -= 1;
            return Err(GengfiError::new(gengfi_model::ErrorKind::StreamExpired, "HTTP 403"));
        }
        std::fs::write(dest, b"data")?;
        Ok(4)
    }
    fn lyrics_versions(&self, id: &VideoId) -> Result<LyricsVersions> {
        let choice =
            self.lyrics_choices.lock().iter().rev().find(|(v, _)| v == id).map(|(_, c)| *c).unwrap_or_default();
        let version = |version, synced, auto| LyricsVersion {
            version,
            track: "Mock track".into(),
            artist: "Mock artist".into(),
            album: None,
            duration_ms: Some(200_000),
            synced,
            instrumental: false,
            auto,
        };
        Ok(LyricsVersions {
            versions: vec![version(LyricsPick::Lrclib(1), true, true), version(LyricsPick::Ytm, false, false)],
            choice,
        })
    }
    fn set_lyrics_choice(&self, id: &VideoId, choice: LyricsChoice) -> Result<()> {
        if choice.offset_ms.abs() > LYRICS_OFFSET_MAX_MS {
            return Err(GengfiError::invalid("offset_ms out of range"));
        }
        self.lyrics_choices.lock().push((id.clone(), choice));
        Ok(())
    }
    fn dispatch(&self, command: Command) -> Result<()> {
        {
            let mut s = self.snapshot.lock();
            match &command {
                Command::SetVolume { volume } => s.volume = (*volume).min(100),
                Command::ChangeVolume { delta } => {
                    s.volume = (i16::from(s.volume) + i16::from(*delta)).clamp(0, 100) as u8
                }
                Command::Play => s.status = PlaybackStatus::Playing,
                Command::Pause => s.status = PlaybackStatus::Paused,
                Command::TogglePlay => {
                    s.status = if s.status == PlaybackStatus::Playing {
                        PlaybackStatus::Paused
                    } else {
                        PlaybackStatus::Playing
                    }
                }
                Command::SetMuted { muted } => s.muted = *muted,
                Command::ToggleMute => s.muted = !s.muted,
                _ => {}
            }
        }
        self.commands.lock().push(command);
        Ok(())
    }

    fn snapshot(&self) -> PlayerSnapshot {
        self.snapshot.lock().clone()
    }

    fn queue(&self) -> QueueSnapshot {
        self.queue.lock().clone()
    }

    fn subscribe(&self) -> EventReceiver {
        let (tx, rx) = crossbeam_channel::bounded(256);
        let _ = tx.try_send(Event::Snapshot { snapshot: Box::new(self.snapshot()) });
        self.subscribers.lock().push(tx);
        rx
    }

    fn emit(&self, event: Event) {
        self.push_event(event);
    }

    fn catalog(&self) -> Arc<dyn Catalog> {
        self.catalog.clone()
    }

    fn account(&self) -> Arc<dyn AccountService> {
        self.account.clone()
    }

    fn diagnostics(&self) -> Diagnostics {
        Diagnostics { version: "test".into(), ..Default::default() }
    }

    fn artwork(&self, url: &str, _size: Option<u32>) -> Result<ArtworkBytes> {
        if url.is_empty() {
            return Err(GengfiError::invalid("empty url"));
        }
        // 1x1 transparent PNG.
        const PNG: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00,
            0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00,
            0x0B, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x60, 0x00, 0x02, 0x00, 0x00, 0x05, 0x00, 0x01, 0x7A, 0x5E,
            0xAB, 0x3F, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        Ok(ArtworkBytes { bytes: PNG.to_vec(), content_type: "image/png".into() })
    }

    fn extensions(&self) -> Vec<ExtensionStatus> {
        Vec::new()
    }

    fn extension_http(&self, extension_id: &str, request: ExtHttpRequest) -> Result<ExtHttpResponse> {
        self.ext_http_requests.lock().push((extension_id.to_owned(), request));
        self.ext_http_response.lock().clone().ok_or_else(|| GengfiError::not_found(format!("extension {extension_id}")))
    }

    fn paths(&self) -> AppPaths {
        self.paths.clone()
    }

    fn version(&self) -> String {
        "0.0.0-test".into()
    }
}

/// Canned catalog: search returns two tracks, everything else returns small
/// fixed data; library calls fail with `Auth` unless `signed_in` is set.
#[derive(Default)]
pub struct MockCatalog {
    pub signed_in: Mutex<bool>,
    pub rated: Mutex<Vec<(VideoId, LikeStatus)>>,
    /// Playlist of every `radio` call (`None` = the regular radio).
    pub radio_requests: Mutex<Vec<Option<String>>>,
    /// Tuned radios (`RDAT…` playlists) fail when set.
    pub tuned_radio_fails: Mutex<bool>,
    /// `radio` panics when set (like a parser bug).
    pub radio_panics: Mutex<bool>,
    /// `radio` waits while set.
    pub radio_held: Mutex<bool>,
}

impl MockCatalog {
    fn require_auth(&self) -> Result<()> {
        if *self.signed_in.lock() { Ok(()) } else { Err(GengfiError::auth("sign in required")) }
    }
    pub fn tracks() -> Vec<Track> {
        vec![
            sample_track("aaaaaaaaaaa", "One More Time", "Daft Punk"),
            sample_track("bbbbbbbbbbb", "Aerodynamic", "Daft Punk"),
        ]
    }
}

impl Catalog for MockCatalog {
    fn search(&self, query: &str, filter: SearchFilter, _continuation: Option<&str>) -> Result<SearchResults> {
        Ok(SearchResults {
            query: query.into(),
            filter,
            top_result: None,
            sections: vec![SearchSection {
                title: "Songs".into(),
                kind: Some(SearchFilter::Songs),
                items: Self::tracks().into_iter().map(MediaItem::Track).collect(),
            }],
            continuation: None,
            corrected_query: None,
        })
    }
    fn suggestions(&self, input: &str) -> Result<Vec<SearchSuggestion>> {
        Ok(vec![SearchSuggestion { text: format!("{input} live"), from_history: false, item: None }])
    }
    fn home(&self) -> Result<Vec<Shelf>> {
        Ok(vec![Shelf {
            title: "Quick picks".into(),
            subtitle: None,
            items: Self::tracks().into_iter().map(MediaItem::Track).collect(),
        }])
    }
    fn playlist(&self, id: &PlaylistId, _continuation: Option<&str>) -> Result<Playlist> {
        Ok(Playlist { id: id.clone(), title: "Mock playlist".into(), tracks: Self::tracks(), ..Default::default() })
    }
    fn album(&self, id: &AlbumId) -> Result<Album> {
        Ok(Album {
            summary: AlbumSummary { id: id.clone(), title: "Discovery".into(), ..Default::default() },
            tracks: Self::tracks(),
            ..Default::default()
        })
    }
    fn artist(&self, id: &ArtistId) -> Result<Artist> {
        Ok(Artist {
            summary: ArtistSummary { id: id.clone(), name: "Daft Punk".into(), ..Default::default() },
            top_songs: Self::tracks(),
            ..Default::default()
        })
    }
    fn track(&self, id: &VideoId) -> Result<Track> {
        Ok(sample_track(id.as_str(), "Mock track", "Mock artist"))
    }
    fn radio(&self, _seed: &VideoId, playlist: Option<&PlaylistId>) -> Result<Vec<Track>> {
        let playlist = playlist.map(|p| p.as_str().to_owned());
        let tuned = playlist.as_deref().is_some_and(|p| p.starts_with("RDAT"));
        self.radio_requests.lock().push(playlist);
        while *self.radio_held.lock() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        if *self.radio_panics.lock() {
            panic!("mock radio panic");
        }
        if tuned && *self.tuned_radio_fails.lock() {
            return Err(GengfiError::new(ErrorKind::Http, "tuned radio unavailable"));
        }
        Ok(Self::tracks())
    }
    fn lyrics(&self, _id: &VideoId) -> Result<Option<Lyrics>> {
        Ok(Some(Lyrics { text: "La la la".into(), source: Some("Mock".into()), synced: Vec::new(), offset_ms: 0 }))
    }
    fn library_playlists(&self, _c: Option<&str>) -> Result<Page<PlaylistSummary>> {
        self.require_auth()?;
        Ok(Page {
            items: vec![PlaylistSummary { id: "PLmock".into(), title: "My mix".into(), ..Default::default() }],
            continuation: None,
        })
    }
    fn liked_songs(&self, c: Option<&str>) -> Result<Playlist> {
        self.require_auth()?;
        self.playlist(&PlaylistId::liked_music(), c)
    }
    fn library_albums(&self, _c: Option<&str>) -> Result<Page<AlbumSummary>> {
        self.require_auth()?;
        Ok(Page::default())
    }
    fn library_artists(&self, _c: Option<&str>) -> Result<Page<ArtistSummary>> {
        self.require_auth()?;
        Ok(Page::default())
    }
    fn history(&self) -> Result<Vec<HistorySection>> {
        self.require_auth()?;
        Ok(vec![HistorySection { title: "Today".into(), tracks: Self::tracks() }])
    }
    fn rate(&self, id: &VideoId, rating: LikeStatus) -> Result<()> {
        self.require_auth()?;
        self.rated.lock().push((id.clone(), rating));
        Ok(())
    }
    fn create_playlist(&self, _r: &CreatePlaylist) -> Result<PlaylistId> {
        self.require_auth()?;
        Ok("PLnew".into())
    }
    fn add_to_playlist(&self, _p: &PlaylistId, _v: &[VideoId]) -> Result<()> {
        self.require_auth()
    }
    fn remove_from_playlist(&self, _p: &PlaylistId, _i: &[PlaylistItemRef]) -> Result<()> {
        self.require_auth()
    }
    fn delete_playlist(&self, _p: &PlaylistId) -> Result<()> {
        self.require_auth()
    }
    fn rename_playlist(&self, _p: &PlaylistId, _title: &str) -> Result<()> {
        self.require_auth()
    }
    fn report_playback(&self, _id: &VideoId) -> Result<()> {
        Ok(())
    }
}

/// Canned account service: any non-empty headers/cookies "sign in".
#[derive(Default)]
pub struct MockAccount {
    pub status: Mutex<AuthStatus>,
    /// Browser sign-in state; tests may overwrite it (e.g. with `done`).
    pub browser_login: Mutex<BrowserLoginState>,
}

impl AccountService for MockAccount {
    fn status(&self) -> AuthStatus {
        self.status.lock().clone()
    }
    fn login_with_headers(&self, raw: &str) -> Result<AuthStatus> {
        if raw.trim().is_empty() {
            return Err(GengfiError::invalid("empty headers"));
        }
        let st = AuthStatus {
            method: AuthMethod::BrowserHeaders,
            signed_in: true,
            account: Some(AccountInfo { name: "Test User".into(), ..Default::default() }),
            error: None,
            expired: false,
        };
        *self.status.lock() = st.clone();
        Ok(st)
    }
    fn login_with_cookies(&self, txt: &str) -> Result<AuthStatus> {
        let st = self.login_with_headers(txt)?;
        let st = AuthStatus { method: AuthMethod::Cookies, ..st };
        *self.status.lock() = st.clone();
        Ok(st)
    }
    fn oauth_start(&self, _id: &str, _secret: &str) -> Result<DeviceCode> {
        Ok(DeviceCode {
            user_code: "ABCD-EFGH".into(),
            verification_url: "https://www.google.com/device".into(),
            expires_in_secs: 1800,
            interval_secs: 5,
        })
    }
    fn oauth_poll(&self) -> Result<OAuthPoll> {
        Ok(OAuthPoll::Pending)
    }
    fn refresh(&self) -> Result<AuthStatus> {
        Ok(self.status())
    }
    fn logout(&self) -> Result<()> {
        *self.status.lock() = AuthStatus::default();
        Ok(())
    }
    fn browser_login_start(&self) -> Result<BrowserLoginState> {
        let mut st = self.browser_login.lock();
        if !st.is_active() {
            *st = BrowserLoginState {
                state: BrowserLoginPhase::WaitingForUser,
                step: Some(BrowserLoginStep::SignIn),
                browser: Some("Mock Browser".into()),
                ..Default::default()
            };
        }
        Ok(st.clone())
    }
    fn browser_login_status(&self) -> Result<BrowserLoginState> {
        Ok(self.browser_login.lock().clone())
    }
    fn browser_login_cancel(&self) -> Result<BrowserLoginState> {
        let mut st = self.browser_login.lock();
        if st.is_active() {
            st.state = BrowserLoginPhase::Cancelled;
            st.step = None;
        }
        Ok(st.clone())
    }
    fn browser_login_finish(&self) -> Result<BrowserLoginState> {
        let mut st = self.browser_login.lock();
        if st.is_active() {
            st.step = Some(BrowserLoginStep::Harvest);
            st.message = Some("Reading your session…".into());
        }
        Ok(st.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Extension, ExtensionContext, ExtensionManifest};

    struct Echo {
        seen: usize,
    }

    impl Extension for Echo {
        fn manifest(&self) -> ExtensionManifest {
            ExtensionManifest::new("echo", "Echo", "1.0.0")
        }
        fn start(&mut self, ctx: &ExtensionContext) -> Result<()> {
            ctx.dispatch(Command::SetVolume { volume: 10 })
        }
        fn on_event(&mut self, ctx: &ExtensionContext, event: &Event) {
            if let Event::TrackChanged { .. } = event {
                self.seen += 1;
                ctx.emit("seen", serde_json::json!({ "count": self.seen }));
            }
        }
    }

    #[test]
    fn mock_host_roundtrip() {
        let host = MockHost::new();
        let rx = host.subscribe();
        assert!(matches!(rx.recv().unwrap(), Event::Snapshot { .. }));
        let ctx = ExtensionContext::new(host.clone(), "echo", serde_json::Value::Null, std::env::temp_dir());
        let mut ext = Echo { seen: 0 };
        ext.start(&ctx).unwrap();
        assert_eq!(host.snapshot().volume, 10);
        ext.on_event(&ctx, &Event::TrackChanged { item: None, index: None });
        match rx.recv().unwrap() {
            Event::Extension { extension, name, payload } => {
                assert_eq!(extension, "echo");
                assert_eq!(name, "seen");
                assert_eq!(payload["count"], 1);
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(host.take_commands(), vec![Command::SetVolume { volume: 10 }]);
    }

    #[test]
    fn config_defaults() {
        #[derive(serde::Deserialize, Default, Debug, PartialEq)]
        struct Cfg {
            #[serde(default)]
            volume: u8,
        }
        let host = MockHost::new();
        let ctx = ExtensionContext::new(host.clone(), "x", serde_json::Value::Null, std::env::temp_dir());
        assert_eq!(ctx.config_as::<Cfg>().unwrap(), Cfg::default());
        let ctx = ExtensionContext::new(host, "x", serde_json::json!({"volume": 3}), std::env::temp_dir());
        assert_eq!(ctx.config_as::<Cfg>().unwrap().volume, 3);
    }
}
