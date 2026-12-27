//! # gengfi-plugin: the Geng-fi extension API
//!
//! An extension is a Rust type implementing [`Extension`]. The daemon runs every
//! enabled extension on **its own thread** and feeds it:
//!
//! * [`Extension::start`] once, with an [`ExtensionContext`] (host access, the
//!   extension's own config table, a private data directory),
//! * [`Extension::on_event`] for every [`Event`] (track changes, play/pause,
//!   position, volume, queue, searches, game state, ...),
//! * [`Extension::on_tick`] periodically if [`Extension::tick_interval`] is `Some`,
//! * [`Extension::on_http`] for requests to `/api/v1/ext/<id>/...` on the local API,
//! * [`Extension::stop`] on shutdown or when disabled.
//!
//! Extensions act on the player exclusively through [`Host`] (commands, snapshots,
//! catalog queries), so the same extension works in the daemon and in tests
//! ([`testing::MockHost`]). Panics inside hooks are caught by the runner; a
//! panicking extension is marked `failed` and stopped without affecting playback.
//!
//! Out-of-process extensions (any language) use the local HTTP API + SSE event
//! stream instead; script extensions (Rhai) are provided by `gengfi-extensions`.

pub mod testing;

pub use gengfi_model as model;

use gengfi_model::diagnostics::{Diagnostics, ExtensionStatus};
use gengfi_model::paths::AppPaths;
use gengfi_model::service::{AccountService, Catalog};
use gengfi_model::{Command, Event, GengfiError, PlayerSnapshot, QueueSnapshot, Result};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// Receiver end of an event subscription (bounded; slow consumers lose events).
pub type EventReceiver = crossbeam_channel::Receiver<Event>;

/// Static description of an extension.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionManifest {
    /// Unique, stable, kebab-case id (`deadlock`, `now-playing`, `discord`, ...).
    /// Also the name of its config table: `[extensions.<id>]`.
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
}

impl ExtensionManifest {
    pub fn new(id: &str, name: &str, version: &str) -> Self {
        Self { id: id.into(), name: name.into(), version: version.into(), ..Default::default() }
    }
    pub fn description(mut self, d: &str) -> Self {
        self.description = d.into();
        self
    }
    pub fn author(mut self, a: &str) -> Self {
        self.author = a.into();
        self
    }
}

/// The extension trait. All hooks run on the extension's dedicated thread, so
/// implementations may block briefly (file I/O, small HTTP calls) without stalling
/// the player. Long hooks make the extension drop events.
pub trait Extension: Send {
    fn manifest(&self) -> ExtensionManifest;

    /// Called once before any other hook. Returning an error marks the extension
    /// as failed (it will not receive events).
    fn start(&mut self, ctx: &ExtensionContext) -> Result<()>;

    fn on_event(&mut self, _ctx: &ExtensionContext, _event: &Event) {}

    /// Period of [`Extension::on_tick`], or `None` for no ticks. Asked again
    /// after each hook, so it may follow what the extension is doing.
    fn tick_interval(&self) -> Option<Duration> {
        None
    }

    fn on_tick(&mut self, _ctx: &ExtensionContext) {}

    /// Handles `ANY /api/v1/ext/<id>/<path>`. Return `None` for 404.
    fn on_http(&mut self, _ctx: &ExtensionContext, _req: &ExtHttpRequest) -> Option<ExtHttpResponse> {
        None
    }

    fn stop(&mut self, _ctx: &ExtensionContext) {}
}

/// Constructor used by static registries of built-in extensions.
pub type ExtensionFactory = fn() -> Box<dyn Extension>;

/// Everything the daemon exposes to extensions and to the local API server.
pub trait Host: Send + Sync {
    /// Validates and queues a command. Asynchronous failures arrive as `Event::Error`.
    fn dispatch(&self, command: Command) -> Result<()>;
    fn snapshot(&self) -> PlayerSnapshot;
    fn queue(&self) -> QueueSnapshot;
    /// New event subscription. The first event received is always `Event::Snapshot`.
    fn subscribe(&self) -> EventReceiver;
    /// Broadcast an event to every subscriber (used for `Event::Extension`,
    /// `Event::GameState`, `Event::Notice`).
    fn emit(&self, event: Event);
    fn catalog(&self) -> Arc<dyn Catalog>;
    fn account(&self) -> Arc<dyn AccountService>;
    fn diagnostics(&self) -> Diagnostics;
    /// Levels (0..=1) of `bands` frequency bands of what is playing, low to
    /// high, for visualizers. Empty when the host has no audio output.
    fn spectrum(&self, bands: usize) -> Vec<f32> {
        let _ = bands;
        Vec::new()
    }
    /// The listening room this PC is in, if any.
    fn room_status(&self) -> gengfi_model::api::RoomStatus {
        gengfi_model::api::RoomStatus::default()
    }
    /// Opens a listening room hosted on this PC.
    fn room_host(
        &self,
        request: &gengfi_model::api::RoomHostRequest,
    ) -> gengfi_model::Result<gengfi_model::api::RoomStatus> {
        let _ = request;
        Err(gengfi_model::GengfiError::unsupported("listening rooms are not available here"))
    }
    /// Joins the room of `code` (an invitation link or a room code).
    fn room_join(&self, code: &str, name: &str) -> gengfi_model::Result<gengfi_model::api::RoomStatus> {
        let _ = (code, name);
        Err(gengfi_model::GengfiError::unsupported("listening rooms are not available here"))
    }
    /// Writes in the room's chat, or proposes a song there.
    fn room_say(
        &self,
        request: &gengfi_model::api::RoomSayRequest,
    ) -> gengfi_model::Result<gengfi_model::api::RoomStatus> {
        let _ = request;
        Err(gengfi_model::GengfiError::unsupported("listening rooms are not available here"))
    }
    /// Hands the room's music to a guest, or takes it back (`None`).
    fn room_lead(&self, member: Option<u64>) -> gengfi_model::Result<gengfi_model::api::RoomStatus> {
        let _ = member;
        Err(gengfi_model::GengfiError::unsupported("listening rooms are not available here"))
    }
    /// Sends a guest out of the room, for good.
    fn room_remove(&self, member: u64) -> gengfi_model::Result<gengfi_model::api::RoomStatus> {
        let _ = member;
        Err(gengfi_model::GengfiError::unsupported("listening rooms are not available here"))
    }
    /// Leaves (or closes) the room.
    fn room_leave(&self) {}
    /// The room is no longer public: its published invitation stops working.
    /// Closes the room, unless the user opened it for friends as well.
    fn room_unpublish(&self) {}
    /// Image bytes for a thumbnail URL, resized to `size` px when supported,
    /// served from the disk cache when possible.
    fn artwork(&self, url: &str, size: Option<u32>) -> Result<ArtworkBytes>;
    fn extensions(&self) -> Vec<ExtensionStatus>;
    /// Forwards an HTTP request to an extension's [`Extension::on_http`] hook and
    /// waits (bounded) for the response.
    fn extension_http(&self, extension_id: &str, request: ExtHttpRequest) -> Result<ExtHttpResponse>;
    fn paths(&self) -> AppPaths;
    fn version(&self) -> String;
    /// Opens an (already validated) URL in the user's default browser.
    fn open_url(&self, _url: &str) -> Result<()> {
        Err(gengfi_model::GengfiError::unsupported("opening URLs is not supported by this host"))
    }
    /// Local listening statistics for `range`.
    fn stats(&self, _range: gengfi_model::StatsRange) -> Result<gengfi_model::StatsReport> {
        Err(gengfi_model::GengfiError::unsupported("listening statistics are not available"))
    }
    /// Blocked artists and tracks.
    fn blocklist(&self) -> Result<gengfi_model::Blocklist> {
        Err(gengfi_model::GengfiError::unsupported("the blocklist is not available"))
    }
    /// Lyrics of a track (time-synced when available). Defaults to the catalog's.
    fn lyrics(&self, id: &gengfi_model::VideoId) -> Result<Option<gengfi_model::Lyrics>> {
        self.catalog().lyrics(id)
    }
    /// The lyrics versions available for a track and the user's choice.
    fn lyrics_versions(&self, _id: &gengfi_model::VideoId) -> Result<gengfi_model::LyricsVersions> {
        Err(gengfi_model::GengfiError::unsupported("lyrics versions are not available"))
    }
    /// How lyrics are translated (the DeepL key comes back hidden).
    fn translation_settings(&self) -> Result<gengfi_model::LyricsTranslationSettings> {
        Err(gengfi_model::GengfiError::unsupported("translation settings are not available"))
    }
    /// Changes the translation settings: `None` keeps a value, empty clears it.
    fn set_translation_settings(
        &self,
        _deepl_key: Option<String>,
        _email: Option<String>,
    ) -> Result<gengfi_model::LyricsTranslationSettings> {
        Err(gengfi_model::GengfiError::unsupported("translation settings are not available"))
    }
    /// The local music library: its folders and size.
    fn local_library(&self) -> Result<gengfi_model::LocalLibraryStatus> {
        Err(gengfi_model::GengfiError::unsupported("the local library is not available"))
    }
    /// The tracks of the local music library.
    fn local_tracks(&self) -> Result<Vec<gengfi_model::Track>> {
        Err(gengfi_model::GengfiError::unsupported("the local library is not available"))
    }
    /// Sets the folders of the local library and scans them.
    fn set_local_folders(&self, _folders: Vec<std::path::PathBuf>) -> Result<gengfi_model::LocalLibraryStatus> {
        Err(gengfi_model::GengfiError::unsupported("the local library is not available"))
    }
    /// Scans the local library's folders again.
    fn rescan_local(&self) -> Result<gengfi_model::LocalLibraryStatus> {
        Err(gengfi_model::GengfiError::unsupported("the local library is not available"))
    }
    /// The track's lyrics translated into `lang` (`fr`, `en`…).
    fn lyrics_translation(&self, _id: &gengfi_model::VideoId, _lang: &str) -> Result<gengfi_model::LyricsTranslation> {
        Err(gengfi_model::GengfiError::unsupported("lyrics translation is not available"))
    }
    /// Saves the user's lyrics choice for a track (version and timing).
    fn set_lyrics_choice(&self, _id: &gengfi_model::VideoId, _choice: gengfi_model::LyricsChoice) -> Result<()> {
        Err(gengfi_model::GengfiError::unsupported("lyrics choices are not available"))
    }
    /// Resolves the audio stream of a track from the network (never an offline copy).
    fn resolve_stream(&self, _id: &gengfi_model::VideoId) -> Result<gengfi_model::StreamInfo> {
        Err(gengfi_model::GengfiError::unsupported("stream resolution is not available"))
    }
    /// Downloads a resolved stream completely into `dest` (blocking). Returns its size.
    fn download_stream(&self, _stream: &gengfi_model::StreamInfo, _dest: &Path) -> Result<u64> {
        Err(gengfi_model::GengfiError::unsupported("downloads are not available"))
    }
}

/// Image payload returned by [`Host::artwork`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ArtworkBytes {
    pub bytes: Vec<u8>,
    pub content_type: String,
}

/// Per-extension view of the host.
#[derive(Clone)]
pub struct ExtensionContext {
    host: Arc<dyn Host>,
    id: String,
    config: serde_json::Value,
    data_dir: PathBuf,
}

impl ExtensionContext {
    pub fn new(host: Arc<dyn Host>, id: impl Into<String>, config: serde_json::Value, data_dir: PathBuf) -> Self {
        Self { host, id: id.into(), config, data_dir }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn host(&self) -> &Arc<dyn Host> {
        &self.host
    }

    pub fn dispatch(&self, command: Command) -> Result<()> {
        self.host.dispatch(command)
    }

    pub fn snapshot(&self) -> PlayerSnapshot {
        self.host.snapshot()
    }

    /// Raw config table of this extension (`[extensions.<id>]`), `Null` if absent.
    pub fn config(&self) -> &serde_json::Value {
        &self.config
    }

    /// Deserializes the config table. A missing table yields `T::default()`.
    pub fn config_as<T: DeserializeOwned + Default>(&self) -> Result<T> {
        if self.config.is_null() {
            return Ok(T::default());
        }
        serde_json::from_value(self.config.clone())
            .map_err(|e| GengfiError::invalid(format!("invalid [extensions.{}] config: {e}", self.id)))
    }

    /// Private, persistent directory (created on first call).
    pub fn data_dir(&self) -> &Path {
        let _ = std::fs::create_dir_all(&self.data_dir);
        &self.data_dir
    }

    /// Publishes `Event::Extension { extension: <id>, name, payload }`.
    pub fn emit(&self, name: &str, payload: serde_json::Value) {
        self.host.emit(Event::Extension { extension: self.id.clone(), name: name.to_owned(), payload });
    }
}

/// HTTP request forwarded to an extension. `path` is relative to
/// `/api/v1/ext/<id>` and always starts with `/`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExtHttpRequest {
    pub method: String,
    pub path: String,
    /// Decoded query parameters.
    pub query: Vec<(String, String)>,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl ExtHttpRequest {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
    pub fn query_param(&self, name: &str) -> Option<&str> {
        self.query.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
    pub fn json<T: DeserializeOwned>(&self) -> Result<T> {
        serde_json::from_slice(&self.body).map_err(|e| GengfiError::invalid(format!("invalid JSON body: {e}")))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExtHttpResponse {
    pub status: u16,
    pub content_type: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl ExtHttpResponse {
    pub fn json<T: Serialize>(value: &T) -> Self {
        match serde_json::to_vec(value) {
            Ok(body) => Self { status: 200, content_type: "application/json".into(), headers: Vec::new(), body },
            Err(e) => Self::text(500, &format!("serialization error: {e}")),
        }
    }
    pub fn text(status: u16, text: &str) -> Self {
        Self {
            status,
            content_type: "text/plain; charset=utf-8".into(),
            headers: Vec::new(),
            body: text.as_bytes().to_vec(),
        }
    }
    pub fn html(html: &str) -> Self {
        Self {
            status: 200,
            content_type: "text/html; charset=utf-8".into(),
            headers: Vec::new(),
            body: html.as_bytes().to_vec(),
        }
    }
    pub fn no_content() -> Self {
        Self { status: 204, content_type: String::new(), headers: Vec::new(), body: Vec::new() }
    }
    pub fn not_found() -> Self {
        Self::text(404, "not found")
    }
}
