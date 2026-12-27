//! # gengfi-client
//!
//! Blocking, thread-safe client for the daemon's local HTTP API (see
//! [`gengfi_model::api`] for the route table). Used by the GUI, the CLI and
//! integration tests. `Client` is cheap to clone (shared connection pool).
//!
//! ```no_run
//! let client = gengfi_client::Client::discover()?;
//! client.toggle()?;
//! for event in client.events()? {
//!     println!("{:?}", event?);
//! }
//! # Ok::<(), gengfi_model::GengfiError>(())
//! ```

pub mod launch;
pub mod sse;

use gengfi_model::api::{
    API_PREFIX, Ack, ApiErrorBody, CreatedPlaylist, Health, LoginCookiesRequest, LoginHeadersRequest,
    OAuthStartRequest, OpenUrlRequest, PlaylistAddRequest, PlaylistRemoveRequest, PlaylistRenameRequest, RateRequest,
    SeekRequest, TOKEN_QUERY_PARAM, VolumeRequest, encode_component,
};
use gengfi_model::diagnostics::{Diagnostics, ExtensionStatus};
use gengfi_model::paths::{AppPaths, RuntimeInfo};
use gengfi_model::service::{AuthStatus, BrowserLoginState, CreatePlaylist, DeviceCode, OAuthPoll, PlaylistItemRef};
use gengfi_model::*;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::time::Duration;

pub use sse::{ClientEvent, EventStream, ListenerHandle, spawn_event_listener};

/// Default timeout for regular (non-streaming) requests. Catalog calls go to
/// YouTube through the daemon, so this must cover a slow upstream round trip.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(45);

#[derive(Clone)]
pub struct Client {
    agent: ureq::Agent,
    base: String,
    token: String,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client").field("base", &self.base).finish_non_exhaustive()
    }
}

fn transport_error(e: ureq::Error) -> GengfiError {
    match e {
        ureq::Error::Timeout(_) => GengfiError::network(format!("daemon request timed out: {e}")),
        ureq::Error::ConnectionFailed | ureq::Error::Io(_) | ureq::Error::HostNotFound => {
            GengfiError::network(format!("cannot reach the Geng-fi daemon: {e}"))
        }
        other => GengfiError::network(other.to_string()),
    }
}

impl Client {
    /// `base_url` like `http://127.0.0.1:38411` (no trailing slash needed).
    pub fn new(base_url: impl Into<String>, token: impl Into<String>) -> Self {
        // Never through a proxy: the daemon is on this machine, and the
        // system's proxy variables (ureq's default) would send its own
        // traffic to a remote proxy that can't reach it.
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .proxy(None)
            .http_status_as_error(false)
            .timeout_global(Some(REQUEST_TIMEOUT))
            .timeout_connect(Some(Duration::from_secs(3)))
            .max_idle_connections_per_host(4)
            .user_agent(format!("gengfi-client/{}", env!("CARGO_PKG_VERSION")))
            .build()
            .into();
        let mut base = base_url.into();
        while base.ends_with('/') {
            base.pop();
        }
        Self { agent, base, token: token.into() }
    }

    pub fn from_runtime(info: &RuntimeInfo) -> Self {
        Self::new(info.base_url.clone(), info.token.clone())
    }

    /// Reads the runtime file of the running daemon (`GENGFI_HOME` aware) and
    /// checks that it answers. Fails with `Network` if no daemon is running.
    pub fn discover() -> Result<Self> {
        let paths = AppPaths::discover()?;
        Self::discover_in(&paths)
    }

    pub fn discover_in(paths: &AppPaths) -> Result<Self> {
        let info = RuntimeInfo::read(&paths.runtime_file())
            .map_err(|e| GengfiError::network(format!("Geng-fi daemon not running (no runtime file: {e})")))?;
        let client = Self::from_runtime(&info);
        client.health()?;
        Ok(client)
    }

    pub fn base_url(&self) -> &str {
        &self.base
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    /// URL of the HTML overlay page (OBS browser source / second screen).
    pub fn overlay_url(&self) -> String {
        format!("{}/overlay?{TOKEN_QUERY_PARAM}={}", self.base, encode_component(&self.token))
    }

    /// URL of the HTML remote control page (phone / Steam overlay browser).
    pub fn remote_url(&self) -> String {
        format!("{}/remote?{TOKEN_QUERY_PARAM}={}", self.base, encode_component(&self.token))
    }

    fn url(&self, path: &str) -> String {
        format!("{}{API_PREFIX}{path}", self.base)
    }

    fn auth(&self) -> String {
        format!("Bearer {}", self.token)
    }

    fn handle<T: DeserializeOwned>(mut resp: ureq::http::Response<ureq::Body>) -> Result<T> {
        let status = resp.status().as_u16();
        let body = resp
            .body_mut()
            .with_config()
            .limit(64 * 1024 * 1024)
            .read_to_vec()
            .map_err(|e| GengfiError::network(format!("reading daemon response: {e}")))?;
        if (200..300).contains(&status) {
            if body.is_empty() {
                // Allow `()`/Option-like targets on 204.
                return serde_json::from_slice(b"null").map_err(|e| GengfiError::parse(e.to_string()));
            }
            serde_json::from_slice(&body).map_err(|e| GengfiError::parse(format!("unexpected daemon response: {e}")))
        } else {
            match serde_json::from_slice::<ApiErrorBody>(&body) {
                Ok(err) => Err(err.error),
                Err(_) => {
                    Err(GengfiError::http(status, String::from_utf8_lossy(&body).chars().take(300).collect::<String>()))
                }
            }
        }
    }

    fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let resp =
            self.agent.get(self.url(path)).header("Authorization", self.auth()).call().map_err(transport_error)?;
        Self::handle(resp)
    }

    fn post<B: Serialize, T: DeserializeOwned>(&self, path: &str, body: &B) -> Result<T> {
        let resp = self
            .agent
            .post(self.url(path))
            .header("Authorization", self.auth())
            .send_json(body)
            .map_err(transport_error)?;
        Self::handle(resp)
    }

    fn put<B: Serialize, T: DeserializeOwned>(&self, path: &str, body: &B) -> Result<T> {
        let resp = self
            .agent
            .put(self.url(path))
            .header("Authorization", self.auth())
            .send_json(body)
            .map_err(transport_error)?;
        Self::handle(resp)
    }

    /// `GET /api/v1/ext/<extension_id><path>` (path starts with `/`), JSON response.
    pub fn ext_get<T: DeserializeOwned>(&self, extension_id: &str, path: &str) -> Result<T> {
        self.get(&format!("/ext/{}{path}", encode_component(extension_id)))
    }

    /// `PUT /api/v1/ext/<extension_id><path>` with a JSON body, JSON response.
    pub fn ext_put<B: Serialize, T: DeserializeOwned>(&self, extension_id: &str, path: &str, body: &B) -> Result<T> {
        self.put(&format!("/ext/{}{path}", encode_component(extension_id)), body)
    }

    fn post_empty<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let resp = self
            .agent
            .post(self.url(path))
            .header("Authorization", self.auth())
            .send_empty()
            .map_err(transport_error)?;
        Self::handle(resp)
    }

    fn delete<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let resp =
            self.agent.delete(self.url(path)).header("Authorization", self.auth()).call().map_err(transport_error)?;
        Self::handle(resp)
    }

    fn ack(&self, ack: Ack) -> Result<()> {
        if ack.ok { Ok(()) } else { Err(GengfiError::internal("daemon refused the request")) }
    }

    fn with_continuation(path: String, continuation: Option<&str>) -> String {
        match continuation {
            Some(c) => {
                let sep = if path.contains('?') { '&' } else { '?' };
                format!("{path}{sep}continuation={}", encode_component(c))
            }
            None => path,
        }
    }

    // ---- status ------------------------------------------------------------

    /// Unauthenticated liveness check.
    pub fn health(&self) -> Result<Health> {
        let resp = self
            .agent
            .get(self.url("/health"))
            .config()
            .timeout_global(Some(Duration::from_secs(3)))
            .build()
            .call()
            .map_err(transport_error)?;
        Self::handle(resp)
    }

    pub fn state(&self) -> Result<PlayerSnapshot> {
        self.get("/state")
    }

    pub fn queue(&self) -> Result<QueueSnapshot> {
        self.get("/queue")
    }

    /// The listening room this PC is in.
    pub fn room(&self) -> Result<gengfi_model::api::RoomStatus> {
        self.get("/room")
    }

    /// Opens a listening room on this PC.
    pub fn room_host(&self, request: &gengfi_model::api::RoomHostRequest) -> Result<gengfi_model::api::RoomStatus> {
        self.post("/room/host", request)
    }

    /// Joins a friend's room.
    pub fn room_join(&self, code: &str, name: &str) -> Result<gengfi_model::api::RoomStatus> {
        self.post("/room/join", &gengfi_model::api::RoomJoinRequest { code: code.to_owned(), name: name.to_owned() })
    }

    /// Hands a "Listen on Geng-fi" link to the running app, which asks the user.
    pub fn listen(&self, link: &str) -> Result<()> {
        let body = gengfi_model::api::ListenRequest { link: link.to_owned() };
        self.post::<_, gengfi_model::api::Ack>("/listen", &body).map(|_| ())
    }

    /// Writes in the room's chat, or proposes a song there.
    pub fn room_say(&self, request: &gengfi_model::api::RoomSayRequest) -> Result<gengfi_model::api::RoomStatus> {
        self.post("/room/say", request)
    }

    /// Hands the room's music to a guest, or takes it back (`None`).
    pub fn room_lead(&self, member: Option<u64>) -> Result<gengfi_model::api::RoomStatus> {
        self.post("/room/lead", &gengfi_model::api::RoomMemberRequest { member })
    }

    /// Sends a guest out of the room, for good.
    pub fn room_remove(&self, member: u64) -> Result<gengfi_model::api::RoomStatus> {
        self.post("/room/remove", &gengfi_model::api::RoomMemberRequest { member: Some(member) })
    }

    /// Leaves (or closes) the room.
    pub fn room_leave(&self) -> Result<gengfi_model::api::RoomStatus> {
        self.post("/room/leave", &serde_json::json!({}))
    }

    /// Levels (0..=1) of `bands` frequency bands of what is playing.
    pub fn spectrum(&self, bands: usize) -> Result<Vec<f32>> {
        #[derive(serde::Deserialize)]
        struct Levels {
            bands: Vec<f32>,
        }
        let levels: Levels = self.get(&format!("/spectrum?bands={bands}"))?;
        Ok(levels.bands)
    }

    pub fn diagnostics(&self) -> Result<Diagnostics> {
        self.get("/diagnostics")
    }

    pub fn extensions(&self) -> Result<Vec<ExtensionStatus>> {
        self.get("/extensions")
    }

    /// Local listening statistics.
    pub fn stats(&self, range: gengfi_model::StatsRange) -> Result<gengfi_model::StatsReport> {
        self.get(&format!("/stats?range={}", range.as_str()))
    }

    /// Blocked artists and tracks.
    pub fn blocklist(&self) -> Result<gengfi_model::Blocklist> {
        self.get("/blocklist")
    }

    // ---- commands ------------------------------------------------------------

    pub fn command(&self, command: &Command) -> Result<()> {
        let ack: Ack = self.post("/command", command)?;
        self.ack(ack)
    }

    fn player(&self, action: &str) -> Result<()> {
        let ack: Ack = self.post_empty(&format!("/player/{action}"))?;
        self.ack(ack)
    }

    pub fn play(&self) -> Result<()> {
        self.player("play")
    }
    pub fn pause(&self) -> Result<()> {
        self.player("pause")
    }
    pub fn toggle(&self) -> Result<()> {
        self.player("toggle")
    }
    pub fn next(&self) -> Result<()> {
        self.player("next")
    }
    pub fn previous(&self) -> Result<()> {
        self.player("previous")
    }
    pub fn stop(&self) -> Result<()> {
        self.player("stop")
    }

    pub fn seek(&self, position_ms: u64) -> Result<()> {
        let ack: Ack = self.post("/player/seek", &SeekRequest { position_ms: Some(position_ms), delta_ms: None })?;
        self.ack(ack)
    }

    pub fn seek_by(&self, delta_ms: i64) -> Result<()> {
        let ack: Ack = self.post("/player/seek", &SeekRequest { position_ms: None, delta_ms: Some(delta_ms) })?;
        self.ack(ack)
    }

    pub fn set_volume(&self, volume: u8) -> Result<()> {
        let ack: Ack =
            self.post("/player/volume", &VolumeRequest { volume: Some(volume.min(100)), ..Default::default() })?;
        self.ack(ack)
    }

    pub fn change_volume(&self, delta: i8) -> Result<()> {
        let ack: Ack = self.post("/player/volume", &VolumeRequest { delta: Some(delta), ..Default::default() })?;
        self.ack(ack)
    }

    pub fn set_muted(&self, muted: bool) -> Result<()> {
        let ack: Ack = self.post("/player/volume", &VolumeRequest { muted: Some(muted), ..Default::default() })?;
        self.ack(ack)
    }

    pub fn overlay(&self, action: OverlayAction) -> Result<()> {
        let ack: Ack = self.post("/overlay", &action)?;
        self.ack(ack)
    }

    pub fn shutdown(&self) -> Result<()> {
        let ack: Ack = self.post_empty("/shutdown")?;
        self.ack(ack)
    }

    // ---- catalog ---------------------------------------------------------------

    pub fn search(&self, query: &str, filter: SearchFilter, continuation: Option<&str>) -> Result<SearchResults> {
        let path = format!("/search?q={}&filter={}", encode_component(query), filter.as_str());
        self.get(&Self::with_continuation(path, continuation))
    }

    pub fn suggestions(&self, input: &str) -> Result<Vec<SearchSuggestion>> {
        self.get(&format!("/search/suggestions?q={}", encode_component(input)))
    }

    pub fn home(&self) -> Result<Vec<Shelf>> {
        self.get("/home")
    }

    pub fn track(&self, id: &VideoId) -> Result<Track> {
        self.get(&format!("/track/{}", encode_component(id.as_str())))
    }

    pub fn playlist(&self, id: &PlaylistId, continuation: Option<&str>) -> Result<Playlist> {
        let path = format!("/playlist/{}", encode_component(id.as_str()));
        self.get(&Self::with_continuation(path, continuation))
    }

    pub fn album(&self, id: &AlbumId) -> Result<Album> {
        self.get(&format!("/album/{}", encode_component(id.as_str())))
    }

    pub fn artist(&self, id: &ArtistId) -> Result<Artist> {
        self.get(&format!("/artist/{}", encode_component(id.as_str())))
    }

    pub fn radio(&self, id: &VideoId) -> Result<Vec<Track>> {
        self.get(&format!("/radio/{}", encode_component(id.as_str())))
    }

    pub fn lyrics(&self, id: &VideoId) -> Result<Option<Lyrics>> {
        self.get(&format!("/lyrics/{}", encode_component(id.as_str())))
    }

    /// The lyrics versions of a song (LRCLIB records, YouTube Music's) and the
    /// user's choice.
    pub fn lyrics_versions(&self, id: &VideoId) -> Result<LyricsVersions> {
        self.get(&format!("/lyrics/{}/versions", encode_component(id.as_str())))
    }

    /// How lyrics are translated (the DeepL key comes back hidden).
    pub fn translation_settings(&self) -> Result<gengfi_model::LyricsTranslationSettings> {
        self.get("/translation/settings")
    }

    /// Changes the translation settings: `None` keeps a value, empty clears it.
    pub fn set_translation_settings(
        &self,
        deepl_key: Option<&str>,
        email: Option<&str>,
    ) -> Result<gengfi_model::LyricsTranslationSettings> {
        self.put("/translation/settings", &serde_json::json!({ "deepl_key": deepl_key, "email": email }))
    }

    /// The local music library's folders and size.
    pub fn local_library(&self) -> Result<gengfi_model::LocalLibraryStatus> {
        self.get("/local")
    }

    /// The tracks of the local music library.
    pub fn local_tracks(&self) -> Result<Vec<Track>> {
        self.get("/local/tracks")
    }

    /// Sets the local library's folders and scans them (can take a while).
    pub fn set_local_folders(&self, folders: &[std::path::PathBuf]) -> Result<gengfi_model::LocalLibraryStatus> {
        self.put("/local/folders", &serde_json::json!({ "folders": folders }))
    }

    /// Scans the local library's folders again.
    pub fn rescan_local(&self) -> Result<gengfi_model::LocalLibraryStatus> {
        self.post("/local/rescan", &serde_json::json!({}))
    }

    /// The song's lyrics translated into `lang` (`fr`, `en`…).
    pub fn lyrics_translation(&self, id: &VideoId, lang: &str) -> Result<gengfi_model::LyricsTranslation> {
        self.get(&format!("/lyrics/{}/translation?lang={}", encode_component(id.as_str()), encode_component(lang)))
    }

    /// Saves the lyrics version and timing offset used for a song.
    pub fn set_lyrics_choice(&self, id: &VideoId, choice: LyricsChoice) -> Result<()> {
        let ack: Ack = self.put(&format!("/lyrics/{}/choice", encode_component(id.as_str())), &choice)?;
        self.ack(ack)
    }

    // ---- library ---------------------------------------------------------------

    pub fn library_playlists(&self, continuation: Option<&str>) -> Result<Page<PlaylistSummary>> {
        self.get(&Self::with_continuation("/library/playlists".into(), continuation))
    }

    pub fn liked_songs(&self, continuation: Option<&str>) -> Result<Playlist> {
        self.get(&Self::with_continuation("/library/liked".into(), continuation))
    }

    pub fn library_albums(&self, continuation: Option<&str>) -> Result<Page<AlbumSummary>> {
        self.get(&Self::with_continuation("/library/albums".into(), continuation))
    }

    pub fn library_artists(&self, continuation: Option<&str>) -> Result<Page<ArtistSummary>> {
        self.get(&Self::with_continuation("/library/artists".into(), continuation))
    }

    pub fn history(&self) -> Result<Vec<HistorySection>> {
        self.get("/library/history")
    }

    pub fn rate(&self, video_id: &VideoId, rating: LikeStatus) -> Result<()> {
        let ack: Ack = self.post("/rate", &RateRequest { video_id: video_id.clone(), rating })?;
        self.ack(ack)
    }

    pub fn create_playlist(&self, request: &CreatePlaylist) -> Result<PlaylistId> {
        let created: CreatedPlaylist = self.post("/playlists", request)?;
        Ok(created.playlist_id)
    }

    pub fn add_to_playlist(&self, playlist: &PlaylistId, video_ids: &[VideoId]) -> Result<()> {
        let ack: Ack = self.post(
            &format!("/playlist/{}/add", encode_component(playlist.as_str())),
            &PlaylistAddRequest { video_ids: video_ids.to_vec() },
        )?;
        self.ack(ack)
    }

    pub fn remove_from_playlist(&self, playlist: &PlaylistId, items: &[PlaylistItemRef]) -> Result<()> {
        let ack: Ack = self.post(
            &format!("/playlist/{}/remove", encode_component(playlist.as_str())),
            &PlaylistRemoveRequest { items: items.to_vec() },
        )?;
        self.ack(ack)
    }

    pub fn rename_playlist(&self, playlist: &PlaylistId, title: &str) -> Result<()> {
        let ack: Ack = self.post(
            &format!("/playlist/{}/rename", encode_component(playlist.as_str())),
            &PlaylistRenameRequest { title: title.to_owned() },
        )?;
        self.ack(ack)
    }

    pub fn delete_playlist(&self, playlist: &PlaylistId) -> Result<()> {
        let ack: Ack = self.delete(&format!("/playlist/{}", encode_component(playlist.as_str())))?;
        self.ack(ack)
    }

    /// Raw image bytes (JPEG/PNG/WebP) of a thumbnail, through the daemon's cache.
    pub fn artwork(&self, url: &str, size: Option<u32>) -> Result<Vec<u8>> {
        let mut path = format!("/artwork?url={}", encode_component(url));
        if let Some(px) = size {
            path.push_str(&format!("&size={px}"));
        }
        let mut resp =
            self.agent.get(self.url(&path)).header("Authorization", self.auth()).call().map_err(transport_error)?;
        let status = resp.status().as_u16();
        let bytes = resp
            .body_mut()
            .with_config()
            .limit(16 * 1024 * 1024)
            .read_to_vec()
            .map_err(|e| GengfiError::network(format!("reading artwork: {e}")))?;
        if (200..300).contains(&status) {
            Ok(bytes)
        } else {
            Err(serde_json::from_slice::<ApiErrorBody>(&bytes)
                .map(|b| b.error)
                .unwrap_or_else(|_| GengfiError::http(status, "artwork request failed")))
        }
    }

    // ---- account ---------------------------------------------------------------

    pub fn auth_status(&self) -> Result<AuthStatus> {
        self.get("/auth")
    }

    pub fn login_headers(&self, raw_headers: &str) -> Result<AuthStatus> {
        self.post("/auth/headers", &LoginHeadersRequest { headers: raw_headers.to_owned() })
    }

    pub fn login_cookies(&self, cookies_txt: &str) -> Result<AuthStatus> {
        self.post("/auth/cookies", &LoginCookiesRequest { cookies: cookies_txt.to_owned() })
    }

    pub fn oauth_start(&self, client_id: &str, client_secret: &str) -> Result<DeviceCode> {
        self.post(
            "/auth/oauth/start",
            &OAuthStartRequest { client_id: client_id.to_owned(), client_secret: client_secret.to_owned() },
        )
    }

    pub fn oauth_poll(&self) -> Result<OAuthPoll> {
        self.post_empty("/auth/oauth/poll")
    }

    /// Starts the one-click browser sign-in (opens a browser window on the daemon's PC).
    pub fn browser_login_start(&self) -> Result<BrowserLoginState> {
        self.post_empty("/auth/browser/start")
    }

    pub fn browser_login_status(&self) -> Result<BrowserLoginState> {
        self.get("/auth/browser/status")
    }

    /// Cancels the browser sign-in and closes its window.
    pub fn browser_login_cancel(&self) -> Result<()> {
        let ack: Ack = self.post_empty("/auth/browser/cancel")?;
        self.ack(ack)
    }

    /// "Done": closes the sign-in window; the daemon then reads the session
    /// (poll [`Client::browser_login_status`]).
    pub fn browser_login_finish(&self) -> Result<()> {
        let ack: Ack = self.post_empty("/auth/browser/finish")?;
        self.ack(ack)
    }

    /// Opens a music.youtube.com / accounts.google.com URL in the user's default browser.
    pub fn open_url(&self, url: &str) -> Result<()> {
        let ack: Ack = self.post("/open_url", &OpenUrlRequest { url: url.to_owned() })?;
        self.ack(ack)
    }

    pub fn auth_refresh(&self) -> Result<AuthStatus> {
        self.post_empty("/auth/refresh")
    }

    pub fn logout(&self) -> Result<()> {
        let ack: Ack = self.post_empty("/auth/logout")?;
        self.ack(ack)
    }

    // ---- events ------------------------------------------------------------------

    /// Opens the SSE event stream (blocking iterator; ends when the daemon closes it).
    pub fn events(&self) -> Result<EventStream> {
        let resp = self
            .agent
            .get(self.url("/events"))
            .header("Authorization", self.auth())
            .header("Accept", "text/event-stream")
            .config()
            .timeout_global(None)
            .timeout_recv_body(None)
            .build()
            .call()
            .map_err(transport_error)?;
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(Self::handle::<serde_json::Value>(resp)
                .err()
                .unwrap_or_else(|| GengfiError::http(status, "events")));
        }
        Ok(EventStream::new(resp.into_body().into_reader()))
    }
}

#[cfg(test)]
mod tests {
    /// The daemon is local: its client never goes through a proxy, even when
    /// the system's proxy variables name one.
    #[test]
    fn the_local_api_skips_proxies() {
        let client = super::Client::new("http://127.0.0.1:38411/", "t");
        assert!(client.agent.config().proxy().is_none());
        assert_eq!(client.base, "http://127.0.0.1:38411");
    }
}
