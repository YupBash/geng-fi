//! Service traits: the seams between the engine (`gengfi-core`) and its backends.
//!
//! * [`Catalog`] + [`AccountService`]: implemented by `gengfi-ytm` (InnerTube).
//! * [`StreamResolver`]: implemented by `gengfi-ytm` (native InnerTube player
//!   client, yt-dlp fallback, chained resolver).
//! * [`AudioBackend`]: implemented by `gengfi-audio` (streaming loader, decoder,
//!   resampler, output device), plus a null backend for tests.
//!
//! All methods are blocking. Callers run catalog/resolver calls on worker threads
//! so the engine loop never blocks on the network.

use crate::GengfiError;
use crate::diagnostics::AudioDiagnostics;
use crate::error::Result;
use crate::ids::{AlbumId, ArtistId, PlaylistId, VideoId};
use crate::media::{
    AccountInfo, Album, AlbumSummary, Artist, ArtistSummary, HistorySection, LikeStatus, Lyrics, Page, Playlist,
    PlaylistSummary, Privacy, Shelf, Track,
};
use crate::search::{SearchFilter, SearchResults, SearchSuggestion};
use crate::stream::{LoadRequest, StreamInfo, StreamPreferences};
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Catalog
// ---------------------------------------------------------------------------

/// Read/write access to the music catalog and the signed-in user's library.
///
/// Library methods return [`crate::ErrorKind::Auth`] when no account is connected.
pub trait Catalog: Send + Sync {
    fn search(&self, query: &str, filter: SearchFilter, continuation: Option<&str>) -> Result<SearchResults>;
    fn suggestions(&self, input: &str) -> Result<Vec<SearchSuggestion>>;
    /// Home feed shelves (personalized when signed in).
    fn home(&self) -> Result<Vec<Shelf>>;

    /// First page (with header) when `continuation` is `None`, otherwise the next
    /// page (only `tracks` + `continuation` are meaningful).
    fn playlist(&self, id: &PlaylistId, continuation: Option<&str>) -> Result<Playlist>;
    fn album(&self, id: &AlbumId) -> Result<Album>;
    fn artist(&self, id: &ArtistId) -> Result<Artist>;
    /// Single track metadata (title, artists, duration, thumbnails).
    fn track(&self, id: &VideoId) -> Result<Track>;
    /// "Up next" / radio recommendations seeded by a track (excluding the seed).
    fn radio(&self, seed: &VideoId, playlist: Option<&PlaylistId>) -> Result<Vec<Track>>;
    fn lyrics(&self, id: &VideoId) -> Result<Option<Lyrics>>;

    // ---- library (requires sign-in) ----
    fn library_playlists(&self, continuation: Option<&str>) -> Result<Page<PlaylistSummary>>;
    /// The "Liked music" auto playlist (`LM`).
    fn liked_songs(&self, continuation: Option<&str>) -> Result<Playlist>;
    fn library_albums(&self, continuation: Option<&str>) -> Result<Page<AlbumSummary>>;
    fn library_artists(&self, continuation: Option<&str>) -> Result<Page<ArtistSummary>>;
    fn history(&self) -> Result<Vec<HistorySection>>;

    fn rate(&self, id: &VideoId, rating: LikeStatus) -> Result<()>;
    fn create_playlist(&self, request: &CreatePlaylist) -> Result<PlaylistId>;
    fn add_to_playlist(&self, playlist: &PlaylistId, videos: &[VideoId]) -> Result<()>;
    fn remove_from_playlist(&self, playlist: &PlaylistId, items: &[PlaylistItemRef]) -> Result<()>;
    fn delete_playlist(&self, playlist: &PlaylistId) -> Result<()>;
    fn rename_playlist(&self, playlist: &PlaylistId, title: &str) -> Result<()>;

    /// Reports a playback to the account's history (best effort, may be a no-op
    /// when signed out or when the feature is disabled in the config).
    fn report_playback(&self, id: &VideoId) -> Result<()>;
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CreatePlaylist {
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub privacy: Privacy,
    #[serde(default)]
    pub video_ids: Vec<VideoId>,
}

/// Identifies one entry of a playlist for removal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistItemRef {
    pub video_id: VideoId,
    /// `playlistSetVideoId` of the entry (see [`Track::set_video_id`]).
    pub set_video_id: String,
}

// ---------------------------------------------------------------------------
// Account / authentication
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthMethod {
    /// Anonymous (public catalog only).
    #[default]
    None,
    /// One-click sign-in in a separate browser window: a session of its own,
    /// used by Geng-fi only (recommended).
    Browser,
    /// Raw request headers copied from a signed-in browser session (shared with
    /// that browser, which renews its cookies).
    BrowserHeaders,
    /// Netscape `cookies.txt` export.
    Cookies,
    /// OAuth 2.0 device flow with a user-provided Google Cloud client.
    OAuth,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthStatus {
    pub method: AuthMethod,
    /// `true` once credentials were validated against the account endpoint.
    pub signed_in: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountInfo>,
    /// Last validation error (expired cookies, revoked token, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// YouTube ended the stored session: `account` is the last one known and
    /// signing in again is needed. Credentials are kept until then.
    #[serde(default)]
    pub expired: bool,
}

/// OAuth device-flow code to show to the user.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceCode {
    pub user_code: String,
    pub verification_url: String,
    pub expires_in_secs: u64,
    pub interval_secs: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum OAuthPoll {
    /// The user has not approved yet; poll again after `interval_secs`.
    Pending,
    Done {
        status: AuthStatus,
    },
    Expired,
    Denied,
}

/// Phase of the one-click browser sign-in ([`AccountService::browser_login_start`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserLoginPhase {
    /// No browser sign-in was started (or the last one was acknowledged).
    #[default]
    Idle,
    /// A browser window is open; waiting for the user to sign in there.
    WaitingForUser,
    /// Signed in: `status` carries the new account status.
    Done,
    /// The flow stopped with an error (`message`).
    Failed,
    /// Cancelled by the user (or the browser window was closed).
    Cancelled,
}

/// Step of a running browser sign-in (`state` = `waiting_for_user`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserLoginStep {
    /// The browser window is open: the user signs in, then closes it (or clicks Done).
    SignIn,
    /// The window was closed; the session cookies are being read.
    Harvest,
}

/// State of the one-click browser sign-in, polled by the GUI / CLI.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserLoginState {
    pub state: BrowserLoginPhase,
    /// Current step while the flow runs (absent from older daemons).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<BrowserLoginStep>,
    /// Display name of the browser used (`Microsoft Edge`, `Google Chrome`, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser: Option<String>,
    /// Human-readable progress or error message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The account status once `state` is `done`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<AuthStatus>,
}

impl BrowserLoginState {
    /// `true` while the flow runs (the browser window is open).
    pub fn is_active(&self) -> bool {
        self.state == BrowserLoginPhase::WaitingForUser
    }
}

/// Credential management. Credentials are stored encrypted at rest (DPAPI on
/// Windows) by the implementation and never exposed back through this trait.
pub trait AccountService: Send + Sync {
    fn status(&self) -> AuthStatus;
    /// Accepts raw request headers (Chrome "Copy request headers" or Firefox
    /// "Raw" format) from a signed-in music.youtube.com request.
    fn login_with_headers(&self, raw_headers: &str) -> Result<AuthStatus>;
    /// Accepts a Netscape cookies.txt export.
    fn login_with_cookies(&self, cookies_txt: &str) -> Result<AuthStatus>;
    fn oauth_start(&self, client_id: &str, client_secret: &str) -> Result<DeviceCode>;
    fn oauth_poll(&self) -> Result<OAuthPoll>;
    /// Re-validates the stored credentials (e.g. at startup) and returns the status.
    fn refresh(&self) -> Result<AuthStatus>;
    fn logout(&self) -> Result<()>;

    /// Starts the one-click browser sign-in: opens a Chromium browser window with
    /// a fresh profile on the Google sign-in page; once the user closes it (or
    /// calls [`AccountService::browser_login_finish`]) the YouTube cookies are
    /// read from that profile. Returns immediately; poll
    /// [`AccountService::browser_login_status`]. Starting while a flow is already
    /// running returns its state. `Unsupported` when no browser can be launched.
    fn browser_login_start(&self) -> Result<BrowserLoginState> {
        Err(GengfiError::unsupported("browser sign-in is not available with this backend"))
    }
    /// Current state of the browser sign-in.
    fn browser_login_status(&self) -> Result<BrowserLoginState> {
        Err(GengfiError::unsupported("browser sign-in is not available with this backend"))
    }
    /// Cancels a running browser sign-in (closes the browser window).
    fn browser_login_cancel(&self) -> Result<BrowserLoginState> {
        Err(GengfiError::unsupported("browser sign-in is not available with this backend"))
    }
    /// "Done": the user finished signing in. Closes the sign-in window, which
    /// moves the flow to the cookie harvest. No effect when no flow is waiting.
    fn browser_login_finish(&self) -> Result<BrowserLoginState> {
        Err(GengfiError::unsupported("browser sign-in is not available with this backend"))
    }
}

// ---------------------------------------------------------------------------
// Stream resolution
// ---------------------------------------------------------------------------

pub trait StreamResolver: Send + Sync {
    /// Short identifier (`native`, `yt-dlp`, `chain`).
    fn name(&self) -> &str;
    fn resolve(&self, id: &VideoId, prefs: &StreamPreferences) -> Result<StreamInfo>;
    /// The media server refuses `stream`, whose address should still work: the
    /// next ones are better obtained another way, when there is one.
    fn refused(&self, _stream: &StreamInfo) {}
}

// ---------------------------------------------------------------------------
// Audio
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioState {
    #[default]
    Idle,
    /// Opening the stream / probing the container.
    Loading,
    /// Underrun or waiting for initial data.
    Buffering,
    Playing,
    Paused,
    /// Reached the end of the current source.
    Ended,
    Error,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AudioStatus {
    /// Key of the loaded request (see [`LoadRequest::key`]).
    pub key: Option<u64>,
    pub state: AudioState,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    /// Bytes of the current source available locally / total (when known).
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
}

/// Asynchronous notifications from the audio engine. Every event carries the
/// load `key` so the engine can discard events about tracks it already left.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AudioEvent {
    StateChanged {
        key: u64,
        state: AudioState,
    },
    /// Duration known after probing.
    Loaded {
        key: u64,
        duration_ms: Option<u64>,
    },
    /// Sent after seeks and at most a few times per second while playing.
    Position {
        key: u64,
        position_ms: u64,
    },
    /// The source finished playing (all samples reached the device).
    EndOfTrack {
        key: u64,
    },
    /// The preloaded source for `key` is ready to start instantly.
    Preloaded {
        key: u64,
    },
    /// Fatal error for this source. `error.kind == StreamExpired` means the URL
    /// expired: re-resolve and load again at `position_ms`.
    Error {
        key: u64,
        error: GengfiError,
        position_ms: u64,
    },
    /// Tempo heard in the source `key` (sent again as it firms up).
    Tempo {
        key: u64,
        tempo: crate::player::Tempo,
    },
    /// The output device changed (default device switch, unplugged headset).
    DeviceChanged {
        name: String,
    },
    /// The engine moved from `from_key` to the preloaded `to_key` by itself
    /// (gapless or crossfade), without a `load`. `to_key` is now the loaded
    /// source; its `Loaded` event follows.
    Advanced {
        from_key: u64,
        to_key: u64,
    },
}

/// The audio engine as seen by the player engine. Implementations own their
/// threads; methods must return quickly (no blocking network I/O).
pub trait AudioBackend: Send {
    /// Stops the current source and starts loading `request`.
    fn load(&mut self, request: LoadRequest) -> Result<()>;
    /// Hint: start downloading/probing the next source so the transition is gapless
    /// or near-instant. A later `load` with the same key reuses the work.
    fn preload(&mut self, request: LoadRequest);
    fn play(&mut self);
    fn pause(&mut self);
    /// Stop and release the source (the device may be closed after a grace period).
    fn stop(&mut self);
    fn seek(&mut self, position_ms: u64);
    /// Linear gain 0.0..=1.0 (the engine applies the perceptual curve).
    fn set_volume(&mut self, gain: f32);
    /// Voice-chat ducking: a linear factor 0.0..=1.0 applied on top of the
    /// volume, with its own smoothing (quick down, slow back up). 1.0 = no
    /// ducking. Backends without it ignore it.
    fn set_duck(&mut self, factor: f32) {
        let _ = factor;
    }
    fn status(&self) -> AudioStatus;
    /// Receiver of audio events. Called once by the engine.
    fn events(&self) -> crossbeam_channel::Receiver<AudioEvent>;
    fn diagnostics(&self) -> AudioDiagnostics;
    /// Applies crossfade/gapless/equalizer settings. Backends without effects
    /// ignore it.
    fn set_effects(&mut self, effects: crate::settings::AudioEffects) {
        let _ = effects;
    }
    /// Forgets the preloaded source: it must not start automatically.
    fn cancel_preload(&mut self) {}
}
