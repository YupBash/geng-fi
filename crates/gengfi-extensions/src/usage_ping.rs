//! `usage-ping`: anonymous count of the people using Geng-fi.
//!
//! While the player service runs, it tells the Geng-fi stats server "this copy
//! is open" every few minutes, so the author can see how many copies are in
//! use right now. Each message holds only:
//!
//! * a random install id made on this PC (`<data>/extensions/usage-ping/install_id`),
//!   not linked to the YouTube account or to anything else,
//! * the Geng-fi version and the operating system (`windows`),
//! * whether music is playing (yes or no, never what),
//! * `start`, `alive` or `stop`.
//!
//! See `docs/USAGE-STATS.md` for the exact format the server receives.
//!
//! The server address is built in at release time (`GENGFI_STATS_URL`
//! environment variable when compiling); without one, the extension does
//! nothing. It can be replaced or turned off in `config.toml`:
//!
//! ```toml
//! [extensions.usage-ping]
//! enabled = true    # false: never send anything
//! url = ""          # empty: the built-in server
//! ```
//!
//! HTTP (under `/api/v1/ext/usage-ping`): `GET /status` returns
//! [`UsagePingStatus`]; `PUT /config` with `{"enabled": bool}` saves the
//! switch to `<data>/extensions/usage-ping/settings.json` (it overrides the
//! `config.toml` table), sending `stop` when turned off.

use crate::info::status_name;
use gengfi_model::paths::write_atomic;
use gengfi_model::{Event, PlaybackStatus, Result};
use gengfi_plugin::{ExtHttpRequest, ExtHttpResponse, Extension, ExtensionContext, ExtensionManifest};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;
use std::time::{Duration, Instant};

/// Extension id.
pub const ID: &str = "usage-ping";
/// Settings saved from the GUI (in the extension's data directory).
pub const SETTINGS_FILE: &str = "settings.json";
/// Random install id (in the extension's data directory).
pub const INSTALL_ID_FILE: &str = "install_id";
/// Format version of the message.
pub const PROTOCOL: u32 = 1;
/// Time between two `alive` messages. The server counts a copy as open while
/// its last message is younger than about twice this.
pub const PING_EVERY: Duration = Duration::from_secs(5 * 60);
/// Shortest time between two messages when playback starts or stops.
const MIN_GAP: Duration = Duration::from_secs(60);
const TICK: Duration = Duration::from_secs(30);
/// Longest accepted server address.
const MAX_URL: usize = 512;

/// Server built into this executable (empty: none).
pub fn builtin_url() -> &'static str {
    option_env!("GENGFI_STATS_URL").unwrap_or("").trim()
}

/// `[extensions.usage-ping]` table.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UsagePingConfig {
    /// Send the messages at all.
    pub enabled: bool,
    /// Server address. Empty: [`builtin_url`].
    pub url: String,
}

impl Default for UsagePingConfig {
    fn default() -> Self {
        Self { enabled: true, url: String::new() }
    }
}

/// Body of `PUT /config` and content of [`SETTINGS_FILE`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsagePingSettings {
    pub enabled: bool,
}

/// Body of `GET /status`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct UsagePingStatus {
    pub enabled: bool,
    /// A server address is set (built in or in `config.toml`).
    pub has_server: bool,
    /// `off` (turned off), `no-server`, `waiting` (nothing sent yet), `ok` or `error`.
    pub state: &'static str,
    /// Seconds since the server last accepted a message.
    pub last_ok_secs: Option<u64>,
    /// Why the last message failed (with `state == "error"`).
    pub error: Option<String>,
}

/// `start`, `alive` or `stop`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PingKind {
    Start,
    Alive,
    Stop,
}

impl PingKind {
    fn name(self) -> &'static str {
        match self {
            PingKind::Start => "start",
            PingKind::Alive => "alive",
            PingKind::Stop => "stop",
        }
    }
}

/// The JSON message sent to the server.
pub fn message(install_id: &str, kind: PingKind, playing: bool) -> Value {
    json!({
        "v": PROTOCOL,
        "id": install_id,
        "event": kind.name(),
        "version": env!("CARGO_PKG_VERSION"),
        "os": std::env::consts::OS,
        "playing": playing,
    })
}

/// `Ok(url)` when `url` is a usable `http(s)://` address.
pub fn check_url(url: &str) -> std::result::Result<&str, String> {
    let url = url.trim();
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"));
    match rest {
        Some(r) if !r.is_empty() && url.len() <= MAX_URL && !url.contains(char::is_whitespace) => Ok(url),
        _ => Err(format!("the stats server address must start with http:// or https:// (got {url:?})")),
    }
}

/// A valid install id: 32 lowercase hex characters.
fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Reads the install id, making (with the system's secure random generator)
/// and saving a new one when missing or damaged. Empty, so nothing is sent,
/// when the generator fails.
pub fn load_or_create_id(data_dir: &Path) -> String {
    let path = data_dir.join(INSTALL_ID_FILE);
    if let Ok(text) = std::fs::read_to_string(&path)
        && valid_id(text.trim())
    {
        return text.trim().to_owned();
    }
    let id = match gengfi_win::random::hex(16) {
        Ok(id) => id,
        Err(e) => {
            tracing::debug!("usage-ping: no random bytes for the install id: {e}");
            return String::new();
        }
    };
    if let Err(e) = write_atomic(&path, id.as_bytes()) {
        tracing::debug!("usage-ping: cannot save the install id: {e}");
    }
    id
}

/// Sends one message (blocking).
pub type Sender = Box<dyn FnMut(&str, &Value) -> std::result::Result<(), String> + Send>;

fn http_sender() -> Sender {
    // Windows TLS and certificate store (rustls is not compiled in).
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_connect(Some(Duration::from_secs(5)))
        .timeout_global(Some(Duration::from_secs(10)))
        .user_agent(format!("Geng-fi/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    Box::new(move |url, body| {
        agent.post(url).send_json(body).map(|_| ()).map_err(|e| format!("couldn't reach the stats server ({e})"))
    })
}

/// The `usage-ping` extension.
pub struct UsagePing {
    config: UsagePingConfig,
    sender: Sender,
    install_id: String,
    /// Address in use (`None`: none set, or invalid).
    url: Option<String>,
    url_error: Option<String>,
    /// A `start` was accepted or attempted (a `stop` follows it on shutdown).
    started: bool,
    playing: bool,
    next_due: Instant,
    last_sent: Option<Instant>,
    last_ok: Option<Instant>,
    error: Option<String>,
}

impl Default for UsagePing {
    fn default() -> Self {
        Self::with_sender(http_sender())
    }
}

impl UsagePing {
    pub fn new() -> Self {
        Self::default()
    }

    /// [`gengfi_plugin::ExtensionFactory`] for the built-in registry.
    pub fn factory() -> Box<dyn Extension> {
        Box::new(Self::new())
    }

    fn with_sender(sender: Sender) -> Self {
        Self {
            config: UsagePingConfig::default(),
            sender,
            install_id: String::new(),
            url: None,
            url_error: None,
            started: false,
            playing: false,
            next_due: Instant::now(),
            last_sent: None,
            last_ok: None,
            error: None,
        }
    }

    fn active(&self) -> bool {
        self.config.enabled && self.url.is_some() && !self.install_id.is_empty()
    }

    pub fn status(&self) -> UsagePingStatus {
        let has_server = self.url.is_some();
        let state = if !self.config.enabled {
            "off"
        } else if !has_server && self.url_error.is_none() {
            "no-server"
        } else if self.url_error.is_some() || self.error.is_some() {
            "error"
        } else if self.last_ok.is_some() {
            "ok"
        } else {
            "waiting"
        };
        UsagePingStatus {
            enabled: self.config.enabled,
            has_server,
            state,
            last_ok_secs: self.last_ok.map(|t| t.elapsed().as_secs()),
            error: self.url_error.clone().or_else(|| self.error.clone()),
        }
    }

    fn resolve_url(&mut self) {
        let raw = if self.config.url.trim().is_empty() { builtin_url() } else { self.config.url.trim() };
        self.url = None;
        self.url_error = None;
        if raw.is_empty() {
            return;
        }
        match check_url(raw) {
            Ok(u) => self.url = Some(u.to_owned()),
            Err(e) => {
                tracing::warn!("usage-ping: {e}");
                self.url_error = Some(e);
            }
        }
    }

    fn send(&mut self, kind: PingKind) {
        let Some(url) = self.url.clone() else { return };
        let body = message(&self.install_id, kind, self.playing);
        self.last_sent = Some(Instant::now());
        self.next_due = Instant::now() + PING_EVERY;
        match (self.sender)(&url, &body) {
            Ok(()) => {
                self.last_ok = Some(Instant::now());
                self.error = None;
            }
            Err(e) => {
                tracing::debug!("usage-ping: {e}");
                self.error = Some(e);
            }
        }
    }

    /// Sends what is due: `start` first, then `alive` on schedule.
    fn sync(&mut self) {
        if !self.active() || Instant::now() < self.next_due {
            return;
        }
        if self.started {
            self.send(PingKind::Alive);
        } else {
            self.started = true;
            self.send(PingKind::Start);
        }
    }

    fn set_playing(&mut self, playing: bool) {
        if playing == self.playing {
            return;
        }
        self.playing = playing;
        // Tell the server soon, without flooding it on quick play/pause.
        let soonest = self.last_sent.map_or_else(Instant::now, |t| t + MIN_GAP);
        self.next_due = self.next_due.min(soonest);
    }

    fn put_config(&mut self, ctx: &ExtensionContext, body: &[u8]) -> std::result::Result<(), String> {
        let s: UsagePingSettings = serde_json::from_slice(body).map_err(|e| format!("Invalid settings: {e}"))?;
        let json = serde_json::to_vec_pretty(&s).map_err(|e| e.to_string())?;
        write_atomic(&ctx.data_dir().join(SETTINGS_FILE), &json)
            .map_err(|e| format!("Couldn't save the settings ({e}). Check that the data folder is writable."))?;
        if s.enabled == self.config.enabled {
            return Ok(());
        }
        if !s.enabled && self.started && self.active() {
            self.send(PingKind::Stop);
        }
        self.config.enabled = s.enabled;
        self.started = false;
        self.error = None;
        self.next_due = Instant::now();
        if s.enabled {
            self.sync();
        }
        Ok(())
    }
}

/// Reads the GUI-saved switch, if any.
fn saved_settings(data_dir: &Path) -> Option<UsagePingSettings> {
    let bytes = std::fs::read(data_dir.join(SETTINGS_FILE)).ok()?;
    serde_json::from_slice(&bytes)
        .map_err(|e| tracing::warn!("usage-ping: ignoring unreadable {SETTINGS_FILE}: {e}"))
        .ok()
}

fn is_playing(status: PlaybackStatus) -> bool {
    matches!(status_name(status), "playing" | "buffering" | "loading")
}

impl Extension for UsagePing {
    fn manifest(&self) -> ExtensionManifest {
        ExtensionManifest::new(ID, "Anonymous usage count", env!("CARGO_PKG_VERSION"))
            .description("Lets the author count how many people have Geng-fi open, with a random ID and nothing else")
            .author("Geng-fi")
    }

    fn start(&mut self, ctx: &ExtensionContext) -> Result<()> {
        self.config = ctx.config_as()?;
        if let Some(saved) = saved_settings(ctx.data_dir()) {
            self.config.enabled = saved.enabled;
        }
        self.resolve_url();
        if self.config.enabled && self.url.is_some() {
            self.install_id = load_or_create_id(ctx.data_dir());
        }
        self.playing = is_playing(ctx.snapshot().status);
        self.sync();
        Ok(())
    }

    fn on_event(&mut self, _ctx: &ExtensionContext, event: &Event) {
        match event {
            Event::Snapshot { snapshot } => self.set_playing(is_playing(snapshot.status)),
            Event::StatusChanged { status } => self.set_playing(is_playing(*status)),
            _ => {}
        }
    }

    fn tick_interval(&self) -> Option<Duration> {
        Some(TICK)
    }

    fn on_tick(&mut self, ctx: &ExtensionContext) {
        if self.config.enabled && self.url.is_some() && self.install_id.is_empty() {
            // Turned on from the GUI after a start without an id.
            self.install_id = load_or_create_id(ctx.data_dir());
        }
        self.sync();
    }

    fn on_http(&mut self, ctx: &ExtensionContext, req: &ExtHttpRequest) -> Option<ExtHttpResponse> {
        match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/status" | "/") => Some(ExtHttpResponse::json(&self.status())),
            ("PUT" | "POST", "/config") => Some(match self.put_config(ctx, &req.body) {
                Ok(()) => {
                    if self.config.enabled && self.url.is_some() && self.install_id.is_empty() {
                        self.install_id = load_or_create_id(ctx.data_dir());
                        self.sync();
                    }
                    ExtHttpResponse::json(&self.status())
                }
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

    fn stop(&mut self, _ctx: &ExtensionContext) {
        if self.started && self.active() {
            self.send(PingKind::Stop);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_plugin::testing::MockHost;
    use parking_lot::Mutex;
    use std::sync::Arc;

    type Log = Arc<Mutex<Vec<(String, Value)>>>;

    fn recording(fail: bool) -> (UsagePing, Log) {
        let log: Log = Arc::default();
        let l = log.clone();
        let ext = UsagePing::with_sender(Box::new(move |url, body| {
            l.lock().push((url.to_owned(), body.clone()));
            if fail { Err("down".into()) } else { Ok(()) }
        }));
        (ext, log)
    }

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("gengfi-usage-ping-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn ctx(name: &str, config: Value) -> ExtensionContext {
        ExtensionContext::new(MockHost::new(), ID, config, temp_dir(name))
    }

    fn events(log: &Log) -> Vec<String> {
        log.lock().iter().map(|(_, b)| b["event"].as_str().unwrap_or("").to_owned()).collect()
    }

    #[test]
    fn urls() {
        assert_eq!(check_url(" https://nas.example/ping "), Ok("https://nas.example/ping"));
        assert!(check_url("http://192.168.1.10:8080/ping").is_ok());
        assert!(check_url("ftp://x").is_err() && check_url("https://").is_err() && check_url("https://a b").is_err());
    }

    #[test]
    fn message_holds_nothing_personal() {
        let m = message("0123456789abcdef0123456789abcdef", PingKind::Alive, true);
        let keys: Vec<&str> = m.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys.len(), 6, "{m}");
        for k in ["v", "id", "event", "version", "os", "playing"] {
            assert!(keys.contains(&k), "{k} missing from {m}");
        }
        assert_eq!(m["event"], "alive");
        assert_eq!(m["playing"], true);
    }

    #[test]
    fn install_id_is_made_once_and_kept() {
        let dir = temp_dir("id");
        std::fs::create_dir_all(&dir).unwrap();
        let a = load_or_create_id(&dir);
        assert!(valid_id(&a));
        assert_eq!(load_or_create_id(&dir), a);
        std::fs::write(dir.join(INSTALL_ID_FILE), "garbage").unwrap();
        let b = load_or_create_id(&dir);
        assert!(valid_id(&b) && b != "garbage");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_ids_do_not_follow_the_process_prng() {
        // fastrand generators are forked from the thread's generator: ids made
        // with them repeat as soon as its seed is known.
        let (one, two) = (temp_dir("seed-1"), temp_dir("seed-2"));
        fastrand::seed(7);
        let a = load_or_create_id(&one);
        fastrand::seed(7);
        let b = load_or_create_id(&two);
        assert!(valid_id(&a) && valid_id(&b));
        assert_ne!(a, b, "the install id must come from the system's secure generator");
        let _ = std::fs::remove_dir_all(&one);
        let _ = std::fs::remove_dir_all(&two);
    }

    #[test]
    fn start_alive_and_stop() {
        let (mut ext, log) = recording(false);
        let c = ctx("cycle", json!({ "url": "https://stats.example/ping" }));
        ext.start(&c).unwrap();
        assert_eq!(events(&log), ["start"]);
        assert_eq!(log.lock()[0].0, "https://stats.example/ping");
        ext.on_tick(&c);
        assert_eq!(events(&log).len(), 1, "nothing before the interval");
        ext.next_due = Instant::now();
        ext.on_tick(&c);
        assert_eq!(events(&log), ["start", "alive"]);
        assert_eq!(ext.status().state, "ok");
        ext.stop(&c);
        assert_eq!(events(&log), ["start", "alive", "stop"]);
        let id = log.lock()[0].1["id"].as_str().unwrap().to_owned();
        assert!(log.lock().iter().all(|(_, b)| b["id"] == id.as_str()), "same id every time");
        let _ = std::fs::remove_dir_all(temp_dir("cycle"));
    }

    #[test]
    fn playback_changes_are_reported_but_not_flooded() {
        let (mut ext, log) = recording(false);
        let c = ctx("playing", json!({ "url": "https://stats.example/ping" }));
        ext.start(&c).unwrap();
        ext.on_event(&c, &Event::StatusChanged { status: PlaybackStatus::Playing });
        ext.on_tick(&c);
        assert_eq!(events(&log).len(), 1, "within a minute of the last message: waits");
        ext.last_sent = Some(Instant::now() - MIN_GAP);
        ext.next_due = Instant::now() + PING_EVERY;
        ext.on_event(&c, &Event::StatusChanged { status: PlaybackStatus::Paused });
        ext.on_tick(&c);
        let l = log.lock();
        assert_eq!(l.len(), 2);
        assert_eq!(l[1].1["playing"], false);
        drop(l);
        let _ = std::fs::remove_dir_all(temp_dir("playing"));
    }

    #[test]
    fn no_server_or_turned_off_sends_nothing() {
        let (mut ext, log) = recording(false);
        let c = ctx("off", json!({ "enabled": false, "url": "https://stats.example/ping" }));
        ext.start(&c).unwrap();
        ext.on_tick(&c);
        ext.stop(&c);
        assert!(log.lock().is_empty());
        assert_eq!(ext.status().state, "off");
        assert!(!temp_dir("off").join(INSTALL_ID_FILE).exists(), "no id is made while off");

        if builtin_url().is_empty() {
            let (mut ext, log) = recording(false);
            let c = ctx("none", Value::Null);
            ext.start(&c).unwrap();
            ext.stop(&c);
            assert!(log.lock().is_empty());
            assert_eq!(ext.status().state, "no-server");
        }
        let _ = std::fs::remove_dir_all(temp_dir("off"));
        let _ = std::fs::remove_dir_all(temp_dir("none"));
    }

    #[test]
    fn switch_from_the_gui() {
        let (mut ext, log) = recording(false);
        let c = ctx("switch", json!({ "url": "https://stats.example/ping" }));
        ext.start(&c).unwrap();
        let off = ExtHttpRequest {
            method: "PUT".into(),
            path: "/config".into(),
            body: br#"{"enabled":false}"#.to_vec(),
            ..Default::default()
        };
        let resp = ext.on_http(&c, &off).unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(events(&log), ["start", "stop"]);
        assert_eq!(saved_settings(c.data_dir()), Some(UsagePingSettings { enabled: false }));
        // The saved switch wins over config.toml at the next start.
        let (mut again, log2) = recording(false);
        again.start(&c).unwrap();
        assert!(log2.lock().is_empty());
        let on = ExtHttpRequest { body: br#"{"enabled":true}"#.to_vec(), ..off };
        again.on_http(&c, &on).unwrap();
        assert_eq!(events(&log2), ["start"]);
        let _ = std::fs::remove_dir_all(temp_dir("switch"));
    }

    #[test]
    fn failures_are_reported_and_retried_later() {
        let (mut ext, log) = recording(true);
        let c = ctx("fail", json!({ "url": "https://stats.example/ping" }));
        ext.start(&c).unwrap();
        let s = ext.status();
        assert_eq!((s.state, s.error.as_deref()), ("error", Some("down")));
        ext.on_tick(&c);
        assert_eq!(log.lock().len(), 1, "no retry loop");
        let bad = ctx("bad", json!({ "url": "nas.local/ping" }));
        let (mut ext, log) = recording(false);
        ext.start(&bad).unwrap();
        assert!(log.lock().is_empty());
        assert_eq!(ext.status().state, "error");
        let _ = std::fs::remove_dir_all(temp_dir("fail"));
        let _ = std::fs::remove_dir_all(temp_dir("bad"));
    }
}
