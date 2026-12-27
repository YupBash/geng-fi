//! `scrobble`: sends what you listen to to Last.fm and/or ListenBrainz.
//!
//! A song counts once it has really played for half its length or four
//! minutes, whichever comes first, and only if it lasts more than 30 seconds
//! (the Last.fm rules, used for both). The song playing is also shown as
//! "now playing" on both sites. When a site can't be reached, the listens
//! wait in `<data>/extensions/scrobble/pending.json` and are sent later.
//!
//! * ListenBrainz: the user pastes the token from
//!   <https://listenbrainz.org/settings/>.
//! * Last.fm: the user approves Geng-fi on last.fm (desktop auth flow). That
//!   needs a Last.fm API account: the key built in at release time
//!   (`GENGFI_LASTFM_KEY` / `GENGFI_LASTFM_SECRET` when compiling) or the
//!   user's own in `config.toml`:
//!
//! ```toml
//! [extensions.scrobble]
//! lastfm_api_key = ""
//! lastfm_secret = ""
//! ```
//!
//! HTTP (under `/api/v1/ext/scrobble`): `GET /status` gives
//! [`ScrobbleStatus`]; `PUT /listenbrainz` with `{"token": "…"}` checks and
//! saves a token (empty: disconnect); `PUT /lastfm/connect` starts the
//! approval and the status then holds the page to open; `PUT /lastfm/disconnect`.

use gengfi_model::paths::write_atomic;
use gengfi_model::{PlaybackStatus, Result, Track, TrackKind};
use gengfi_plugin::{ExtHttpRequest, ExtHttpResponse, Extension, ExtensionContext, ExtensionManifest};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Extension id.
pub const ID: &str = "scrobble";
const SETTINGS_FILE: &str = "settings.json";
const PENDING_FILE: &str = "pending.json";
/// Listens kept while the sites can't be reached.
const MAX_PENDING: usize = 2000;
const TICK: Duration = Duration::from_secs(2);
/// Songs shorter than this are never sent.
const MIN_LENGTH_MS: u64 = 30_000;
/// A song counts after this much play, even if it is longer than 8 minutes.
const MAX_THRESHOLD_MS: u64 = 4 * 60_000;
/// Time to approve Geng-fi on last.fm.
const LASTFM_AUTH_WINDOW: Duration = Duration::from_secs(5 * 60);
const RETRY_EVERY: Duration = Duration::from_secs(120);
const LASTFM_API: &str = "https://ws.audioscrobbler.com/2.0/";
const LISTENBRAINZ_API: &str = "https://api.listenbrainz.org/1";

/// `[extensions.scrobble]` table.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScrobbleConfig {
    pub lastfm_api_key: String,
    pub lastfm_secret: String,
}

/// Saved accounts (the data folder stays on this PC).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScrobbleSettings {
    pub listenbrainz_token: String,
    pub listenbrainz_user: String,
    pub lastfm_session: String,
    pub lastfm_user: String,
}

/// Body of `GET /status`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScrobbleStatus {
    pub listenbrainz_user: Option<String>,
    pub lastfm_user: Option<String>,
    /// A Last.fm API key is available (built in or in `config.toml`).
    pub lastfm_available: bool,
    /// Waiting for the user to approve Geng-fi on this page.
    pub lastfm_auth_url: Option<String>,
    /// Listens sent since the service started.
    pub sent: u64,
    /// Listens waiting for a connection.
    pub pending: usize,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    Lastfm,
    Listenbrainz,
}

/// One song played.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listen {
    pub artist: String,
    pub title: String,
    #[serde(default)]
    pub album: String,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    pub video_id: String,
    /// Unix seconds when the song started.
    pub listened_at: u64,
}

/// Cleans YouTube video titles: "Artist - Title (Official Video)".
pub fn listen_of(track: &Track, started_at: u64) -> Option<Listen> {
    let mut artist = track.artists.first().map(|a| a.name.trim().to_owned()).unwrap_or_default();
    let mut title = track.title.trim().to_owned();
    if track.kind != TrackKind::Song {
        if let Some((a, t)) = title.split_once(" - ") {
            artist = a.trim().to_owned();
            title = t.trim().to_owned();
        }
        artist = artist.trim_end_matches(" - Topic").trim_end_matches("VEVO").trim().to_owned();
        let lower = title.to_lowercase();
        for noise in
            ["(official", "[official", "(lyric", "[lyric", "(audio)", "[audio]", "(official audio)", "(clip officiel"]
        {
            if let Some(i) = lower.find(noise) {
                title.truncate(i);
                break;
            }
        }
        title = title.trim().to_owned();
    }
    if artist.is_empty() || title.is_empty() {
        return None;
    }
    Some(Listen {
        artist,
        title,
        album: track.album.as_ref().map(|a| a.name.clone()).unwrap_or_default(),
        duration_ms: track.duration_ms,
        video_id: track.video_id.as_str().to_owned(),
        listened_at: started_at,
    })
}

/// Play needed before a song counts (`None`: never, too short).
pub fn threshold_ms(duration_ms: Option<u64>) -> Option<u64> {
    match duration_ms {
        Some(d) if d <= MIN_LENGTH_MS => None,
        Some(d) => Some((d / 2).min(MAX_THRESHOLD_MS)),
        None => Some(MAX_THRESHOLD_MS),
    }
}

// ---- Last.fm signatures (MD5) ---------------------------------------------

/// MD5 of `data`, as lowercase hex (Last.fm API signatures need it).
pub fn md5_hex(data: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14,
        20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6,
        10, 15, 21,
    ];
    let k: Vec<u32> = (0..64).map(|i| ((i as f64 + 1.0).sin().abs() * 4_294_967_296.0) as u32).collect();
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());
    let mut h: [u32; 4] = [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    for chunk in msg.chunks(64) {
        let m: Vec<u32> = chunk.chunks(4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]])).collect();
        let [mut a, mut b, mut c, mut d] = h;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(k[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        h = [h[0].wrapping_add(a), h[1].wrapping_add(b), h[2].wrapping_add(c), h[3].wrapping_add(d)];
    }
    h.iter().flat_map(|w| w.to_le_bytes()).map(|b| format!("{b:02x}")).collect()
}

/// `api_sig` of a Last.fm call: sorted `keyvalue` pairs, then the secret.
pub fn lastfm_signature(params: &[(String, String)], secret: &str) -> String {
    let mut sorted: Vec<&(String, String)> = params.iter().filter(|(k, _)| k != "format" && k != "callback").collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut text = String::new();
    for (k, v) in sorted {
        text.push_str(k);
        text.push_str(v);
    }
    text.push_str(secret);
    md5_hex(text.as_bytes())
}

// ---- network --------------------------------------------------------------

#[derive(Debug)]
enum SendError {
    /// Try again later (network, server busy).
    Retry(String),
    /// The account must be connected again.
    Auth(String),
    /// This listen is refused for good.
    Drop(String),
}

struct Net {
    agent: ureq::Agent,
    key: String,
    secret: String,
}

impl Net {
    fn new(key: String, secret: String) -> Self {
        let tls = ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::NativeTls)
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build();
        let agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(8)))
            .timeout_global(Some(Duration::from_secs(20)))
            .user_agent(format!("Geng-fi/{}", env!("CARGO_PKG_VERSION")))
            .build()
            .into();
        Self { agent, key, secret }
    }

    fn lastfm(&self, method: &str, mut params: Vec<(String, String)>) -> std::result::Result<Value, SendError> {
        params.push(("method".into(), method.into()));
        params.push(("api_key".into(), self.key.clone()));
        let sig = lastfm_signature(&params, &self.secret);
        params.push(("api_sig".into(), sig));
        params.push(("format".into(), "json".into()));
        let resp = self
            .agent
            .post(LASTFM_API)
            .send_form(params.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .map_err(|e| SendError::Retry(format!("Last.fm can't be reached ({e})")))?;
        let status = resp.status().as_u16();
        let body: Value = resp.into_body().read_json().unwrap_or(Value::Null);
        match body.get("error").and_then(Value::as_u64) {
            None if status < 300 => Ok(body),
            None => Err(SendError::Retry(format!("Last.fm answered {status}"))),
            Some(code) => {
                let message = body.get("message").and_then(Value::as_str).unwrap_or("error").to_owned();
                let message = format!("Last.fm: {message}");
                Err(match code {
                    4 | 9 | 10 | 14 | 15 | 26 => SendError::Auth(message),
                    11 | 16 | 29 => SendError::Retry(message),
                    _ => SendError::Drop(message),
                })
            }
        }
    }

    fn lastfm_track(&self, session: &str, listen: &Listen, scrobble: bool) -> std::result::Result<(), SendError> {
        let mut p = vec![
            ("artist".to_owned(), listen.artist.clone()),
            ("track".to_owned(), listen.title.clone()),
            ("sk".to_owned(), session.to_owned()),
        ];
        if !listen.album.is_empty() {
            p.push(("album".into(), listen.album.clone()));
        }
        if let Some(d) = listen.duration_ms {
            p.push(("duration".into(), (d / 1000).to_string()));
        }
        if scrobble {
            p.push(("timestamp".into(), listen.listened_at.to_string()));
            // Indexed names, as the API expects for batches.
            p = p.into_iter().map(|(k, v)| if k == "sk" { (k, v) } else { (format!("{k}[0]"), v) }).collect();
        }
        self.lastfm(if scrobble { "track.scrobble" } else { "track.updateNowPlaying" }, p).map(|_| ())
    }

    fn listenbrainz(&self, token: &str, listen: &Listen, scrobble: bool) -> std::result::Result<(), SendError> {
        let mut item = json!({
            "track_metadata": {
                "artist_name": listen.artist,
                "track_name": listen.title,
                "additional_info": {
                    "media_player": "Geng-fi",
                    "submission_client": "Geng-fi",
                    "submission_client_version": env!("CARGO_PKG_VERSION"),
                    "music_service": "music.youtube.com",
                    "origin_url": format!("https://music.youtube.com/watch?v={}", listen.video_id),
                    "duration_ms": listen.duration_ms,
                }
            }
        });
        if !listen.album.is_empty() {
            item["track_metadata"]["release_name"] = json!(listen.album);
        }
        if scrobble {
            item["listened_at"] = json!(listen.listened_at);
        }
        let body = json!({ "listen_type": if scrobble { "single" } else { "playing_now" }, "payload": [item] });
        let resp = self
            .agent
            .post(format!("{LISTENBRAINZ_API}/submit-listens"))
            .header("Authorization", format!("Token {token}"))
            .send_json(&body)
            .map_err(|e| SendError::Retry(format!("ListenBrainz can't be reached ({e})")))?;
        match resp.status().as_u16() {
            200..=299 => Ok(()),
            401 => Err(SendError::Auth("ListenBrainz refused the token".into())),
            429 | 500..=599 => Err(SendError::Retry(format!("ListenBrainz answered {}", resp.status()))),
            s => Err(SendError::Drop(format!("ListenBrainz refused the listen ({s})"))),
        }
    }

    /// The user name of a ListenBrainz token.
    fn listenbrainz_user(&self, token: &str) -> std::result::Result<String, String> {
        let resp = self
            .agent
            .get(format!("{LISTENBRAINZ_API}/validate-token"))
            .header("Authorization", format!("Token {token}"))
            .call()
            .map_err(|e| format!("ListenBrainz can't be reached ({e})"))?;
        let body: Value = resp.into_body().read_json().map_err(|e| e.to_string())?;
        match (body.get("valid").and_then(Value::as_bool), body.get("user_name").and_then(Value::as_str)) {
            (Some(true), Some(user)) => Ok(user.to_owned()),
            _ => Err("this ListenBrainz token isn't valid".into()),
        }
    }
}

// ---- the extension ---------------------------------------------------------

/// Work for the network thread.
enum Job {
    Listen { service: Service, listen: Listen, scrobble: bool },
    CheckToken(String),
    LastfmConnect,
    Flush,
}

/// State shared with the network thread.
#[derive(Default)]
struct Shared {
    settings: ScrobbleSettings,
    pending: Vec<(Service, Listen)>,
    sent: u64,
    error: Option<String>,
    lastfm_token: Option<(String, Instant)>,
}

/// The song playing and how long it has really played.
struct Play {
    queue_id: u64,
    listen: Option<Listen>,
    threshold: Option<u64>,
    played_ms: u64,
    last_position: u64,
    now_playing_sent: bool,
    scrobbled: bool,
}

pub struct Scrobble {
    shared: Arc<Mutex<Shared>>,
    jobs: Option<crossbeam_channel::Sender<Job>>,
    data_dir: PathBuf,
    lastfm_available: bool,
    play: Option<Play>,
    last_tick: Instant,
}

impl Default for Scrobble {
    fn default() -> Self {
        Self {
            shared: Arc::default(),
            jobs: None,
            data_dir: PathBuf::new(),
            lastfm_available: false,
            play: None,
            last_tick: Instant::now(),
        }
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn load<T: for<'de> Deserialize<'de> + Default>(path: &Path) -> T {
    std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn save<T: Serialize>(path: &Path, value: &T) {
    if let Ok(bytes) = serde_json::to_vec_pretty(value)
        && let Err(e) = write_atomic(path, &bytes)
    {
        tracing::warn!("scrobble: cannot save {}: {e}", path.display());
    }
}

impl Scrobble {
    pub fn factory() -> Box<dyn Extension> {
        Box::new(Self::default())
    }

    pub fn status(&self) -> ScrobbleStatus {
        let s = self.shared.lock();
        let url = s.lastfm_token.as_ref().map(|(token, _)| {
            format!(
                "https://www.last.fm/api/auth/?api_key={}&token={token}",
                lastfm_key().map(|k| k.0).unwrap_or_default()
            )
        });
        ScrobbleStatus {
            listenbrainz_user: (!s.settings.listenbrainz_token.is_empty())
                .then(|| s.settings.listenbrainz_user.clone()),
            lastfm_user: (!s.settings.lastfm_session.is_empty()).then(|| s.settings.lastfm_user.clone()),
            lastfm_available: self.lastfm_available,
            lastfm_auth_url: url,
            sent: s.sent,
            pending: s.pending.len(),
            error: s.error.clone(),
        }
    }

    fn send_job(&self, job: Job) {
        if let Some(tx) = &self.jobs {
            let _ = tx.try_send(job);
        }
    }

    fn submit(&self, listen: &Listen, scrobble: bool) {
        let (lb, lf) = {
            let s = self.shared.lock();
            (!s.settings.listenbrainz_token.is_empty(), !s.settings.lastfm_session.is_empty())
        };
        for (on, service) in [(lb, Service::Listenbrainz), (lf, Service::Lastfm)] {
            if on {
                self.send_job(Job::Listen { service, listen: listen.clone(), scrobble });
            }
        }
    }

    /// Follows playback: called every tick with the player's state.
    fn follow(&mut self, current: Option<(u64, &Track)>, status: PlaybackStatus, position_ms: u64) {
        let elapsed = (self.last_tick.elapsed().as_millis() as u64).min(TICK.as_millis() as u64 * 3);
        self.last_tick = Instant::now();
        let Some((queue_id, track)) = current else {
            self.play = None;
            return;
        };
        let restarted = self
            .play
            .as_ref()
            .is_some_and(|p| p.queue_id == queue_id && p.scrobbled && position_ms + 10_000 < p.last_position);
        if self.play.as_ref().is_none_or(|p| p.queue_id != queue_id) || restarted {
            let started_at = unix_now().saturating_sub(position_ms / 1000);
            self.play = Some(Play {
                queue_id,
                listen: listen_of(track, started_at),
                threshold: threshold_ms(track.duration_ms),
                played_ms: 0,
                last_position: position_ms,
                now_playing_sent: false,
                scrobbled: false,
            });
        }
        let Some(play) = self.play.as_mut() else { return };
        play.last_position = position_ms;
        if status != PlaybackStatus::Playing {
            return;
        }
        play.played_ms += elapsed;
        let Some(listen) = play.listen.clone() else { return };
        let send_now_playing = !play.now_playing_sent;
        play.now_playing_sent = true;
        let scrobble = !play.scrobbled && play.threshold.is_some_and(|t| play.played_ms >= t);
        if scrobble {
            play.scrobbled = true;
        }
        if send_now_playing {
            self.submit(&listen, false);
        }
        if scrobble {
            self.submit(&listen, true);
        }
    }
}

/// The Last.fm API key and secret: `config.toml`, else built in.
fn lastfm_key() -> Option<(String, String)> {
    LASTFM_KEY.lock().clone()
}

static LASTFM_KEY: Mutex<Option<(String, String)>> = Mutex::new(None);

fn builtin_lastfm() -> Option<(String, String)> {
    let key = option_env!("GENGFI_LASTFM_KEY").unwrap_or("").trim();
    let secret = option_env!("GENGFI_LASTFM_SECRET").unwrap_or("").trim();
    (!key.is_empty() && !secret.is_empty()).then(|| (key.to_owned(), secret.to_owned()))
}

/// How long the network thread may sleep: jobs wake it.
fn network_wait(shared: &Shared, since_retry: Duration) -> Duration {
    if shared.lastfm_token.is_some() {
        // The user is approving Geng-fi on last.fm.
        Duration::from_secs(3)
    } else if !shared.pending.is_empty() {
        RETRY_EVERY.saturating_sub(since_retry).max(Duration::from_secs(1))
    } else {
        Duration::from_secs(3600)
    }
}

/// Forgets a waiting listen once sent. The account may have been disconnected
/// meanwhile, and its listens with it.
fn settle(pending: &mut Vec<(Service, Listen)>, sent: &(Service, Listen)) {
    if pending.first() == Some(sent) {
        pending.remove(0);
    }
}

/// The network thread: sends listens in order, keeps the failed ones.
fn network_loop(jobs: crossbeam_channel::Receiver<Job>, shared: Arc<Mutex<Shared>>, data_dir: PathBuf) {
    let (key, secret) = lastfm_key().unwrap_or_default();
    let net = Net::new(key, secret);
    let pending_path = data_dir.join(PENDING_FILE);
    let settings_path = data_dir.join(SETTINGS_FILE);
    let mut last_retry = Instant::now();
    let send = |service: Service, listen: &Listen, scrobble: bool, settings: &ScrobbleSettings| match service {
        Service::Lastfm => net.lastfm_track(&settings.lastfm_session, listen, scrobble),
        Service::Listenbrainz => net.listenbrainz(&settings.listenbrainz_token, listen, scrobble),
    };
    let forget_account = |shared: &Mutex<Shared>, service: Service, message: String| {
        let mut s = shared.lock();
        match service {
            Service::Lastfm => {
                s.settings.lastfm_session.clear();
                s.settings.lastfm_user.clear();
            }
            Service::Listenbrainz => {
                s.settings.listenbrainz_token.clear();
                s.settings.listenbrainz_user.clear();
            }
        }
        s.pending.retain(|(svc, _)| *svc != service);
        s.error = Some(message);
        save(&settings_path, &s.settings);
        save(&pending_path, &s.pending);
    };
    loop {
        let wait = network_wait(&shared.lock(), last_retry.elapsed());
        let job = match jobs.recv_timeout(wait) {
            Ok(job) => Some(job),
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => None,
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => return,
        };
        match job {
            Some(Job::Listen { service, listen, scrobble }) => {
                let settings = shared.lock().settings.clone();
                match send(service, &listen, scrobble, &settings) {
                    Ok(()) => {
                        let mut s = shared.lock();
                        if scrobble {
                            s.sent += 1;
                        }
                        s.error = None;
                    }
                    Err(SendError::Retry(e)) => {
                        let mut s = shared.lock();
                        if scrobble {
                            s.pending.push((service, listen));
                            let extra = s.pending.len().saturating_sub(MAX_PENDING);
                            s.pending.drain(..extra);
                            save(&pending_path, &s.pending);
                        }
                        s.error = Some(e);
                    }
                    Err(SendError::Auth(e)) => forget_account(&shared, service, e),
                    Err(SendError::Drop(e)) => shared.lock().error = Some(e),
                }
            }
            Some(Job::CheckToken(token)) => {
                let result = net.listenbrainz_user(&token);
                let mut s = shared.lock();
                match result {
                    Ok(user) => {
                        s.settings.listenbrainz_token = token;
                        s.settings.listenbrainz_user = user;
                        s.error = None;
                    }
                    Err(e) => s.error = Some(e),
                }
                save(&settings_path, &s.settings);
            }
            Some(Job::LastfmConnect) => match net.lastfm("auth.getToken", Vec::new()) {
                Ok(v) => match v.get("token").and_then(Value::as_str) {
                    Some(token) => {
                        let mut s = shared.lock();
                        s.lastfm_token = Some((token.to_owned(), Instant::now()));
                        s.error = None;
                    }
                    None => shared.lock().error = Some("Last.fm gave no token".into()),
                },
                Err(SendError::Retry(e) | SendError::Auth(e) | SendError::Drop(e)) => shared.lock().error = Some(e),
            },
            Some(Job::Flush) | None => {}
        }
        // Waiting for the user's approval on last.fm.
        let waiting = shared.lock().lastfm_token.clone();
        if let Some((token, since)) = waiting {
            if since.elapsed() > LASTFM_AUTH_WINDOW {
                shared.lock().lastfm_token = None;
            } else if let Ok(v) = net.lastfm("auth.getSession", vec![("token".into(), token)]) {
                let name = v.pointer("/session/name").and_then(Value::as_str);
                let key = v.pointer("/session/key").and_then(Value::as_str);
                if let (Some(name), Some(key)) = (name, key) {
                    let mut s = shared.lock();
                    s.settings.lastfm_user = name.to_owned();
                    s.settings.lastfm_session = key.to_owned();
                    s.lastfm_token = None;
                    s.error = None;
                    save(&settings_path, &s.settings);
                }
            }
        }
        // Sends the listens that waited, oldest first.
        if last_retry.elapsed() >= RETRY_EVERY && !shared.lock().pending.is_empty() {
            last_retry = Instant::now();
            loop {
                let (next, settings) = {
                    let s = shared.lock();
                    (s.pending.first().cloned(), s.settings.clone())
                };
                let Some((service, listen)) = next else { break };
                match send(service, &listen, true, &settings) {
                    Ok(()) | Err(SendError::Drop(_)) => {
                        let mut s = shared.lock();
                        settle(&mut s.pending, &(service, listen));
                        s.sent += 1;
                        save(&pending_path, &s.pending);
                    }
                    Err(SendError::Auth(e)) => {
                        forget_account(&shared, service, e);
                        break;
                    }
                    Err(SendError::Retry(_)) => break,
                }
            }
        }
    }
}

fn error_response(message: &str) -> ExtHttpResponse {
    let mut resp = ExtHttpResponse::json(&gengfi_model::api::ApiErrorBody {
        error: gengfi_model::GengfiError::invalid(message.to_owned()),
    });
    resp.status = 400;
    resp
}

#[derive(Deserialize)]
struct TokenBody {
    token: String,
}

impl Extension for Scrobble {
    fn manifest(&self) -> ExtensionManifest {
        ExtensionManifest::new(ID, "Scrobbling", env!("CARGO_PKG_VERSION"))
            .description("Sends the songs you listen to to Last.fm and ListenBrainz")
            .author("Geng-fi")
    }

    fn start(&mut self, ctx: &ExtensionContext) -> Result<()> {
        let config: ScrobbleConfig = ctx.config_as()?;
        let key = if config.lastfm_api_key.trim().is_empty() || config.lastfm_secret.trim().is_empty() {
            builtin_lastfm()
        } else {
            Some((config.lastfm_api_key.trim().to_owned(), config.lastfm_secret.trim().to_owned()))
        };
        self.lastfm_available = key.is_some();
        *LASTFM_KEY.lock() = key;
        self.data_dir = ctx.data_dir().to_path_buf();
        {
            let mut s = self.shared.lock();
            s.settings = load(&self.data_dir.join(SETTINGS_FILE));
            s.pending = load(&self.data_dir.join(PENDING_FILE));
        }
        let (tx, rx) = crossbeam_channel::bounded(256);
        let shared = self.shared.clone();
        let dir = self.data_dir.clone();
        std::thread::Builder::new()
            .name("gengfi-scrobble".into())
            .spawn(move || network_loop(rx, shared, dir))
            .map_err(|e| gengfi_model::GengfiError::internal(format!("cannot start the scrobble thread: {e}")))?;
        self.jobs = Some(tx);
        self.send_job(Job::Flush);
        Ok(())
    }

    fn tick_interval(&self) -> Option<Duration> {
        Some(TICK)
    }

    fn on_tick(&mut self, ctx: &ExtensionContext) {
        let snapshot = ctx.snapshot();
        let current = snapshot.current.as_ref().map(|item| (item.id, &item.track));
        self.follow(current, snapshot.status, snapshot.position_ms);
    }

    fn on_http(&mut self, _ctx: &ExtensionContext, req: &ExtHttpRequest) -> Option<ExtHttpResponse> {
        match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/status" | "/") => Some(ExtHttpResponse::json(&self.status())),
            ("PUT" | "POST", "/listenbrainz") => Some(match req.json::<TokenBody>() {
                Ok(body) if body.token.trim().is_empty() => {
                    let mut s = self.shared.lock();
                    s.settings.listenbrainz_token.clear();
                    s.settings.listenbrainz_user.clear();
                    s.pending.retain(|(svc, _)| *svc != Service::Listenbrainz);
                    save(&self.data_dir.join(PENDING_FILE), &s.pending);
                    save(&self.data_dir.join(SETTINGS_FILE), &s.settings);
                    drop(s);
                    ExtHttpResponse::json(&self.status())
                }
                Ok(body) if body.token.trim().len() > 200 => error_response("this token is too long"),
                Ok(body) => {
                    self.send_job(Job::CheckToken(body.token.trim().to_owned()));
                    ExtHttpResponse::json(&self.status())
                }
                Err(e) => error_response(&e.to_string()),
            }),
            ("PUT" | "POST", "/lastfm/connect") => Some(if self.lastfm_available {
                self.send_job(Job::LastfmConnect);
                ExtHttpResponse::json(&self.status())
            } else {
                error_response("no Last.fm API key in this build")
            }),
            ("PUT" | "POST", "/lastfm/disconnect") => {
                let mut s = self.shared.lock();
                s.settings.lastfm_session.clear();
                s.settings.lastfm_user.clear();
                s.lastfm_token = None;
                s.pending.retain(|(svc, _)| *svc != Service::Lastfm);
                save(&self.data_dir.join(PENDING_FILE), &s.pending);
                save(&self.data_dir.join(SETTINGS_FILE), &s.settings);
                drop(s);
                Some(ExtHttpResponse::json(&self.status()))
            }
            _ => None,
        }
    }

    fn stop(&mut self, _ctx: &ExtensionContext) {
        self.jobs = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_model::{ArtistRef, VideoId};

    fn track(title: &str, artist: &str, kind: TrackKind, ms: u64) -> Track {
        Track {
            video_id: VideoId::new("abcdefghijk"),
            title: title.into(),
            artists: vec![ArtistRef { name: artist.into(), id: None }],
            duration_ms: Some(ms),
            kind,
            ..Default::default()
        }
    }

    #[test]
    fn md5_vectors() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(md5_hex(b"The quick brown fox jumps over the lazy dog"), "9e107d9d372bb6826bd81d3542a419d6");
        let rfc = b"12345678901234567890123456789012345678901234567890123456789012345678901234567890";
        assert_eq!(md5_hex(rfc), "57edf4a22be3c955ac49da2e2107b67a");
    }

    #[test]
    fn signature_skips_format_and_sorts() {
        let params = vec![
            ("method".to_owned(), "auth.getSession".to_owned()),
            ("api_key".to_owned(), "KEY".to_owned()),
            ("token".to_owned(), "TOK".to_owned()),
            ("format".to_owned(), "json".to_owned()),
        ];
        assert_eq!(lastfm_signature(&params, "SECRET"), md5_hex(b"api_keyKEYmethodauth.getSessiontokenTOKSECRET"));
    }

    #[test]
    fn a_listen_sent_after_its_account_is_gone_is_no_problem() {
        let listen = listen_of(&track("Song", "Artist", TrackKind::Song, 60_000), 5).unwrap();
        let entry = (Service::Lastfm, listen);
        let mut pending = vec![entry.clone()];
        settle(&mut pending, &entry);
        assert!(pending.is_empty());
        settle(&mut pending, &entry);
        pending.push((Service::Listenbrainz, entry.1.clone()));
        settle(&mut pending, &entry);
        assert_eq!(pending.len(), 1, "not the listen that was sent");
    }

    #[test]
    fn the_network_thread_only_wakes_with_something_to_do() {
        let mut shared = Shared::default();
        assert_eq!(network_wait(&shared, Duration::ZERO), Duration::from_secs(3600));
        let listen = listen_of(&track("Song", "Artist", TrackKind::Song, 60_000), 5).unwrap();
        shared.pending.push((Service::Lastfm, listen));
        assert_eq!(network_wait(&shared, Duration::ZERO), RETRY_EVERY);
        shared.lastfm_token = Some(("t".into(), Instant::now()));
        assert_eq!(network_wait(&shared, Duration::ZERO), Duration::from_secs(3));
    }

    #[test]
    fn thresholds() {
        assert_eq!(threshold_ms(Some(20_000)), None);
        assert_eq!(threshold_ms(Some(200_000)), Some(100_000));
        assert_eq!(threshold_ms(Some(900_000)), Some(240_000));
        assert_eq!(threshold_ms(None), Some(240_000));
    }

    #[test]
    fn video_titles_are_cleaned() {
        let t = track("Daft Punk - One More Time (Official Video)", "DaftPunkVEVO", TrackKind::Video, 320_000);
        let l = listen_of(&t, 5).unwrap();
        assert_eq!((l.artist.as_str(), l.title.as_str()), ("Daft Punk", "One More Time"));
        let song = track("One More Time", "Daft Punk", TrackKind::Song, 320_000);
        assert_eq!(listen_of(&song, 5).unwrap().title, "One More Time");
    }

    #[test]
    fn counts_real_play_only() {
        let mut s = Scrobble::default();
        let (tx, rx) = crossbeam_channel::bounded(16);
        s.jobs = Some(tx);
        s.shared.lock().settings.listenbrainz_token = "t".into();
        let t = track("Song", "Artist", TrackKind::Song, 60_000);
        let scrobbles = |rx: &crossbeam_channel::Receiver<Job>| {
            rx.try_iter().filter(|j| matches!(j, Job::Listen { scrobble: true, .. })).count()
        };
        // Paused: nothing counts.
        for _ in 0..30 {
            s.last_tick = Instant::now() - TICK;
            s.follow(Some((1, &t)), PlaybackStatus::Paused, 0);
        }
        assert_eq!(scrobbles(&rx), 0);
        // 30 s of play (half of 60 s) counts once.
        for _ in 0..20 {
            s.last_tick = Instant::now() - TICK;
            s.follow(Some((1, &t)), PlaybackStatus::Playing, 0);
        }
        assert_eq!(scrobbles(&rx), 1);
    }
}
