//! `discord`: Discord Rich Presence ("Listening to Geng-fi" on your profile,
//! with the title, the artist, the cover and a progress bar).
//!
//! It talks to the Discord app running on this PC through its local IPC pipe
//! ([`ipc`]); nothing else is sent over the Internet, unless `listen_along` is on. It works out of
//! the box with Geng-fi's own Discord application ([`DEFAULT_CLIENT_ID`]);
//! `client_id` replaces it with your own application (its name is what Discord
//! shows after "Listening to"):
//!
//! ```toml
//! [extensions.discord]
//! enabled = true             # false: never show anything on Discord
//! client_id = ""             # empty: Geng-fi's application
//! show_when_paused = false   # clear the status while paused
//! show_cover = true          # album art (Discord downloads the image itself)
//! show_button = true         # "Listen on Geng-fi" and "What's Geng-fi?" buttons
//! listen_along = false       # true: anyone who sees the profile can listen along
//! ```
//!
//! "Listen on Geng-fi" opens the song in the visitor's own Geng-fi (through a
//! page of the website, [`gengfi_model::listen`]). With `listen_along` it also
//! offers to follow what plays here, through a listening room open while music
//! plays ([`share`]); the link holds the room's key but no address of this PC.
//!
//! Turned off, the extension stays idle. While Discord is closed it retries
//! every few seconds. Updates follow track, play/pause and seek changes only,
//! at most one every few seconds (Discord rate-limits presence updates).
//!
//! HTTP (under `/api/v1/ext/discord`): `GET /status` returns the settings and
//! the connection state ([`DiscordStatus`]); `PUT /config` with
//! [`DiscordSettings`] saves them to `<data>/extensions/discord/settings.json`
//! (which overrides the `config.toml` table) and reconnects if the id changed.

pub mod ipc;
mod share;

use crate::info::NowInfo;
use gengfi_model::listen::ListenLink;
use gengfi_model::paths::write_atomic;
use gengfi_model::{Event, Result};
use gengfi_plugin::{ExtHttpRequest, ExtHttpResponse, Extension, ExtensionContext, ExtensionManifest};
use ipc::{Connection, IpcError, Transport};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use share::{Change, Share};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Extension id.
pub const ID: &str = "discord";
/// Settings saved from the GUI (in the extension's data directory).
pub const SETTINGS_FILE: &str = "settings.json";
/// Discord activity type "Listening".
const LISTENING: u8 = 2;
/// Longest `details` / `state` / `large_text` Discord accepts.
const MAX_TEXT: usize = 128;
/// Longest image URL Discord accepts.
const MAX_IMAGE_URL: usize = 256;
/// Start timestamps further apart than this mean a seek.
const SEEK_DRIFT_MS: u64 = 3_000;
/// Minimum time between two updates (Discord allows 5 per 20 s).
const MIN_GAP: Duration = Duration::from_secs(4);
/// Delay before trying again to reach Discord.
const RETRY: Duration = Duration::from_secs(10);
const TICK: Duration = Duration::from_secs(2);
/// Geng-fi's Discord application (public id, shown as "Listening to Geng-fi").
pub const DEFAULT_CLIENT_ID: &str = "1577012536895602771";

/// `[extensions.discord]` table, also the body of `PUT /config`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscordSettings {
    /// Show the status at all.
    pub enabled: bool,
    /// Id of your own Discord application. Empty: Geng-fi's ([`DEFAULT_CLIENT_ID`]).
    pub client_id: String,
    /// Keep the status (marked "paused") while playback is paused.
    pub show_when_paused: bool,
    /// Album art as the large image.
    pub show_cover: bool,
    /// "Listen on Geng-fi", leading to the song, and "What's Geng-fi?".
    pub show_button: bool,
    /// The button also lets anyone who sees the profile listen along. Off
    /// unless the user turns it on; needs `show_button`.
    pub listen_along: bool,
}

impl Default for DiscordSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            client_id: String::new(),
            show_when_paused: false,
            show_cover: true,
            show_button: true,
            listen_along: false,
        }
    }
}

impl DiscordSettings {
    /// The application id to connect with, `None` when turned off.
    pub fn effective_id(&self) -> Option<&str> {
        if !self.enabled {
            return None;
        }
        Some(if self.client_id.is_empty() { DEFAULT_CLIENT_ID } else { &self.client_id })
    }

    /// Error sentence when the id is unusable (empty is fine: Geng-fi's own).
    pub fn validate(&self) -> std::result::Result<(), String> {
        let id = self.client_id.as_str();
        if id.is_empty() || (id.len() >= 17 && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit())) {
            Ok(())
        } else {
            Err("The application ID is a long number (17 to 20 digits). Copy it from the Discord Developer Portal, General Information page.".into())
        }
    }
}

/// Body of `GET /status`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DiscordStatus {
    #[serde(flatten)]
    pub settings: DiscordSettings,
    /// `off` (turned off), `waiting` (Discord is not running),
    /// `connected` or `error`.
    pub state: &'static str,
    /// Discord user name once connected.
    pub user: Option<String>,
    /// Why the last attempt failed (with `state == "error"`).
    pub error: Option<String>,
}

/// `text` within Discord's 2..=128 characters.
fn text_field(text: &str) -> String {
    let text = text.trim();
    let mut out: String = if text.chars().count() > MAX_TEXT {
        text.chars().take(MAX_TEXT - 1).chain(['…']).collect()
    } else {
        text.to_owned()
    };
    // Discord refuses one-character fields; pad with an invisible character.
    while out.chars().count() < 2 {
        out.push('\u{2800}');
    }
    out
}

/// Cover URL Discord can show: the track thumbnail, or YouTube's video
/// thumbnail when the former is too long.
fn cover_url(info: &NowInfo) -> Option<String> {
    let thumb = info.thumbnail.as_str();
    if thumb.starts_with("https://") && thumb.len() <= MAX_IMAGE_URL {
        return Some(thumb.to_owned());
    }
    (!info.video_id.is_empty()).then(|| format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", info.video_id))
}

/// The activity to show for `info` (`None` = nothing / clear). `link` is where
/// "Listen on Geng-fi" leads.
pub fn activity(info: &NowInfo, settings: &DiscordSettings, link: Option<&ListenLink>, now_ms: u64) -> Option<Value> {
    if !info.has_track() {
        return None;
    }
    let playing = matches!(info.status, "playing" | "buffering" | "loading");
    if !playing && !(info.status == "paused" && settings.show_when_paused) {
        return None;
    }
    let artist = if info.artist.trim().is_empty() { "YouTube Music" } else { info.artist.as_str() };
    // The effect the song is heard with, for the friends looking.
    let artist = match effect_name(info.sound) {
        Some(effect) => format!("{artist} · {effect}"),
        None => artist.to_owned(),
    };
    let state = if playing { artist } else { format!("{artist} · paused") };
    let mut a = json!({
        "type": LISTENING,
        "details": text_field(&info.title),
        "state": text_field(&state),
        "instance": false,
    });
    if playing {
        // In clock time: nightcore gets through the song faster than its length.
        let speed = u64::from(info.sound.speed_permille().max(1));
        let start = now_ms.saturating_sub(info.position_ms * 1000 / speed);
        a["timestamps"] = match info.duration_ms.filter(|d| *d > 0) {
            Some(d) => json!({ "start": start, "end": start + d * 1000 / speed }),
            None => json!({ "start": start }),
        };
    }
    if settings.show_cover
        && let Some(url) = cover_url(info)
    {
        a["assets"] = json!({ "large_image": url });
        if !info.album.trim().is_empty() {
            a["assets"]["large_text"] = json!(text_field(&info.album));
        }
    }
    if settings.show_button {
        // For the people looking at your profile (Discord doesn't show you
        // your own buttons). A file of yours has no page to listen to it.
        let listen = link.map(|l| json!({ "label": "Listen on Geng-fi", "url": l.web_url() }));
        let what = json!({ "label": "What's Geng-fi?", "url": gengfi_model::WEBSITE_URL });
        a["buttons"] = listen.into_iter().chain([what]).collect();
    }
    Some(a)
}

/// How Discord names a sound effect (`None` without one).
fn effect_name(sound: gengfi_model::settings::SoundEffect) -> Option<&'static str> {
    use gengfi_model::settings::SoundEffect;
    match sound {
        SoundEffect::None => None,
        SoundEffect::SlowedReverb => Some("Slowed + reverb"),
        SoundEffect::Nightcore => Some("Nightcore"),
        SoundEffect::BassBoost => Some("Bass boost"),
        SoundEffect::EightD => Some("8D audio"),
        SoundEffect::Underwater => Some("Underwater"),
        SoundEffect::LoFi => Some("Lo-fi"),
        SoundEffect::Telephone => Some("Telephone"),
    }
}

/// Start timestamp of an activity (ms).
fn start_of(activity: &Value) -> Option<u64> {
    activity["timestamps"]["start"].as_u64()
}

/// `true` when Discord shows `shown` and should show `next` instead (a seek
/// moves the start timestamp; the normal progress does not).
pub fn needs_update(shown: Option<&Value>, next: Option<&Value>) -> bool {
    match (shown, next) {
        (None, None) => false,
        (Some(a), Some(b)) => {
            let without_time = |v: &Value| {
                let mut v = v.clone();
                if let Some(o) = v.as_object_mut() {
                    o.remove("timestamps");
                }
                v
            };
            if without_time(a) != without_time(b) {
                return true;
            }
            match (start_of(a), start_of(b)) {
                (Some(x), Some(y)) => x.abs_diff(y) > SEEK_DRIFT_MS,
                (x, y) => x.is_some() != y.is_some(),
            }
        }
        _ => true,
    }
}

type Connector = Box<dyn Fn() -> std::result::Result<Box<dyn Transport>, IpcError> + Send>;

/// The `discord` extension.
pub struct Discord {
    settings: DiscordSettings,
    connector: Connector,
    conn: Option<Connection>,
    user: Option<String>,
    error: Option<String>,
    /// Discord refused the application id: wait for new settings.
    refused: bool,
    next_attempt: Instant,
    /// What Discord shows for us (`None` = nothing).
    shown: Option<Value>,
    last_send: Option<Instant>,
    /// The activity may be out of date (re-evaluated on the next tick).
    dirty: bool,
    min_gap: Duration,
    retry: Duration,
    pid: u32,
    share: Share,
    data_dir: PathBuf,
}

impl Default for Discord {
    fn default() -> Self {
        Self::with_connector(Box::new(ipc::connect))
    }
}

impl Discord {
    pub fn new() -> Self {
        Self::default()
    }

    /// [`gengfi_plugin::ExtensionFactory`] for the built-in registry.
    pub fn factory() -> Box<dyn Extension> {
        Box::new(Self::new())
    }

    fn with_connector(connector: Connector) -> Self {
        Self {
            settings: DiscordSettings::default(),
            connector,
            conn: None,
            user: None,
            error: None,
            refused: false,
            next_attempt: Instant::now(),
            shown: None,
            last_send: None,
            dirty: true,
            min_gap: MIN_GAP,
            retry: RETRY,
            pid: std::process::id(),
            share: Share::default(),
            data_dir: PathBuf::new(),
        }
    }

    pub fn status(&self) -> DiscordStatus {
        let state = if self.settings.effective_id().is_none() {
            "off"
        } else if self.conn.is_some() {
            "connected"
        } else if self.error.is_some() {
            "error"
        } else {
            "waiting"
        };
        DiscordStatus { settings: self.settings.clone(), state, user: self.user.clone(), error: self.error.clone() }
    }

    /// Connects when configured, not refused and due.
    fn ensure_connected(&mut self) {
        let Some(id) = self.settings.effective_id().map(str::to_owned) else { return };
        if self.conn.is_some() || self.refused {
            return;
        }
        if Instant::now() < self.next_attempt {
            return;
        }
        let result = (self.connector)().and_then(|t| Connection::handshake(t, &id));
        match result {
            Ok(conn) => {
                tracing::info!(
                    "discord: connected{}",
                    conn.user.as_deref().map(|u| format!(" as {u}")).unwrap_or_default()
                );
                self.user = conn.user.clone();
                self.error = None;
                self.conn = Some(conn);
                self.shown = None;
                self.dirty = true;
            }
            Err(IpcError::NotRunning) => {
                self.error = None;
                self.next_attempt = Instant::now() + self.retry;
            }
            Err(IpcError::Rejected(m)) => {
                tracing::warn!("discord: the application id was refused: {m}");
                self.error = Some(format!("Discord refused the application ID: {m}"));
                self.refused = true;
            }
            Err(e) => {
                tracing::debug!("discord: {e}");
                self.error = Some(e.to_string());
                self.next_attempt = Instant::now() + self.retry;
            }
        }
    }

    /// Sends the current activity if it changed (respecting the rate limit).
    fn sync(&mut self, ctx: &ExtensionContext) {
        self.ensure_connected();
        self.share(ctx);
        if !self.dirty || self.conn.is_none() {
            return;
        }
        let info = NowInfo::from_snapshot(&ctx.snapshot());
        let link = self.share.link(&info.video_id);
        let next = activity(&info, &self.settings, link.as_ref(), gengfi_model::time::now_ms());
        if !needs_update(self.shown.as_ref(), next.as_ref()) {
            self.dirty = false;
            return;
        }
        if self.last_send.is_some_and(|t| t.elapsed() < self.min_gap) {
            return; // the next tick sends the newest state
        }
        let Some(conn) = self.conn.as_mut() else { return };
        self.last_send = Some(Instant::now());
        match conn.set_activity(self.pid, next.as_ref()) {
            Ok(()) => {
                self.shown = next;
                self.dirty = false;
            }
            Err(IpcError::Rejected(m)) => {
                // Not retried until something changes (it would fail the same way).
                tracing::warn!("discord: activity refused: {m}");
                self.dirty = false;
            }
            Err(e) => {
                tracing::info!("discord: {e}; reconnecting");
                self.disconnect(false);
            }
        }
    }

    /// Opens or closes the public room, and notices when it is ready.
    fn share(&mut self, ctx: &ExtensionContext) {
        let allowed = self.settings.listen_along && self.settings.show_button && self.conn.is_some();
        let info = if allowed { NowInfo::from_snapshot(&ctx.snapshot()) } else { NowInfo::default() };
        let playing = info.has_track() && matches!(info.status, "playing" | "buffering" | "loading");
        let before = self.share.link("");
        let name = self.user.as_deref().unwrap_or("Geng-fi");
        if self.share.update(ctx.host().as_ref(), allowed, playing, name) == Change::ClosedByUser {
            tracing::info!("discord: the room was closed; friends can no longer listen along");
            self.settings.listen_along = false;
            if let Err(e) = self.save() {
                tracing::warn!("discord: {e}");
            }
        }
        if self.share.link("") != before {
            self.dirty = true;
        }
    }

    fn save(&self) -> std::result::Result<(), String> {
        let json = serde_json::to_vec_pretty(&self.settings).map_err(|e| e.to_string())?;
        write_atomic(&self.data_dir.join(SETTINGS_FILE), &json)
            .map_err(|e| format!("Couldn't save the settings ({e}). Check that the data folder is writable."))
    }

    /// Drops the connection (clearing the activity first when `clear`).
    fn disconnect(&mut self, clear: bool) {
        if let Some(mut conn) = self.conn.take() {
            if clear && self.shown.is_some() {
                let _ = conn.set_activity(self.pid, None);
            }
            conn.close();
        }
        self.shown = None;
        self.user = None;
        self.dirty = true;
        self.next_attempt = Instant::now() + self.retry;
    }

    /// A position update: only a seek (or the end of a track) matters.
    fn on_position(&mut self, position_ms: u64) {
        if let Some(start) = self.shown.as_ref().and_then(start_of) {
            let expected = gengfi_model::time::now_ms().saturating_sub(start);
            if expected.abs_diff(position_ms) > SEEK_DRIFT_MS {
                self.dirty = true;
            }
        }
    }

    fn put_config(&mut self, ctx: &ExtensionContext, body: &[u8]) -> std::result::Result<(), String> {
        let mut s: DiscordSettings = serde_json::from_slice(body).map_err(|e| format!("Invalid settings: {e}"))?;
        s.client_id = s.client_id.trim().to_owned();
        s.validate()?;
        let id_changed = s.effective_id() != self.settings.effective_id();
        let old = std::mem::replace(&mut self.settings, s);
        if let Err(e) = self.save() {
            self.settings = old;
            return Err(e);
        }
        if !self.settings.listen_along {
            self.share.close(ctx.host().as_ref()); // at once, not on the next tick
        }
        if id_changed {
            // Reconnect on the next tick with the new id (or stay off).
            self.disconnect(true);
            self.refused = false;
            self.error = None;
            self.next_attempt = Instant::now();
        }
        self.dirty = true;
        Ok(())
    }
}

/// Reads the GUI-saved settings, if any.
fn saved_settings(data_dir: &Path) -> Option<DiscordSettings> {
    let bytes = std::fs::read(data_dir.join(SETTINGS_FILE)).ok()?;
    serde_json::from_slice(&bytes).map_err(|e| tracing::warn!("discord: ignoring unreadable {SETTINGS_FILE}: {e}")).ok()
}

impl Extension for Discord {
    fn manifest(&self) -> ExtensionManifest {
        ExtensionManifest::new(ID, "Discord status", env!("CARGO_PKG_VERSION"))
            .description("Shows what you're listening to on your Discord profile (Rich Presence)")
            .author("Geng-fi")
    }

    fn start(&mut self, ctx: &ExtensionContext) -> Result<()> {
        self.data_dir = ctx.data_dir().to_owned();
        self.settings = ctx.config_as()?;
        if let Some(saved) = saved_settings(ctx.data_dir()) {
            self.settings = saved;
        }
        self.settings.client_id = self.settings.client_id.trim().to_owned();
        if let Err(e) = self.settings.validate() {
            self.error = Some(e);
            self.refused = true;
        }
        self.sync(ctx);
        Ok(())
    }

    fn on_event(&mut self, ctx: &ExtensionContext, event: &Event) {
        match event {
            Event::Snapshot { .. }
            | Event::TrackChanged { .. }
            | Event::StatusChanged { .. }
            | Event::SettingsChanged { .. } => {
                self.dirty = true;
                self.sync(ctx);
            }
            Event::Position { position_ms, .. } => {
                self.on_position(*position_ms);
                if self.dirty {
                    self.sync(ctx);
                }
            }
            _ => {}
        }
    }

    fn tick_interval(&self) -> Option<Duration> {
        Some(TICK)
    }

    fn on_tick(&mut self, ctx: &ExtensionContext) {
        self.sync(ctx);
    }

    fn on_http(&mut self, ctx: &ExtensionContext, req: &ExtHttpRequest) -> Option<ExtHttpResponse> {
        match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/status" | "/") => Some(ExtHttpResponse::json(&self.status())),
            ("PUT" | "POST", "/config") => Some(match self.put_config(ctx, &req.body) {
                Ok(()) => ExtHttpResponse::json(&self.status()),
                Err(e) => {
                    let mut resp = ExtHttpResponse::json(&gengfi_model::api::ApiErrorBody {
                        error: gengfi_model::GengfiError::invalid(e),
                    });
                    resp.status = 400;
                    resp
                }
            }),
            _ => None,
        }
    }

    fn stop(&mut self, ctx: &ExtensionContext) {
        self.share.close(ctx.host().as_ref());
        self.disconnect(true);
    }
}

#[cfg(test)]
mod tests;
