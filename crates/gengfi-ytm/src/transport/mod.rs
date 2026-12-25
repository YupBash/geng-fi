//! HTTP transport to YouTube: a shared ureq agent (SChannel TLS, gzip, timeouts,
//! proxy), the lazily bootstrapped InnerTube session, rate limiting, retries,
//! error mapping and network statistics.

pub mod ratelimit;
pub mod session;
pub mod visitors;

pub use session::SessionState;

use crate::auth::AuthHeaders;
use crate::config::YtmConfig;
use crate::sync::{Mutex, RwLock};
use crate::util::{truncate, url_encode};
use gengfi_innertube::{ApiHost, RequestSpec, parse};
use gengfi_model::diagnostics::NetworkStats;
use gengfi_model::time::now_secs;
use gengfi_model::{ErrorKind, GengfiError, Result, VideoId};
use ratelimit::TokenBucket;
use serde_json::{Map, Value, json};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use visitors::Visitors;

/// Desktop browser User-Agent used for music.youtube.com / www.youtube.com.
pub const BROWSER_USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36";
/// Origin of YouTube Music.
pub const MUSIC_ORIGIN: &str = "https://music.youtube.com";
/// Origin of regular YouTube.
pub const YOUTUBE_ORIGIN: &str = "https://www.youtube.com";

/// Largest JSON response accepted (home/playlist pages are well below 4 MiB).
const MAX_JSON_BYTES: u64 = 16 * 1024 * 1024;
/// Largest HTML page accepted for the ytcfg bootstrap.
const MAX_HTML_BYTES: u64 = 8 * 1024 * 1024;
/// Retries after the first attempt for network errors, 5xx and 429.
const MAX_RETRIES: u32 = 3;
/// Minimum delay between two automatic session bootstraps.
const BOOTSTRAP_MIN_INTERVAL: Duration = Duration::from_secs(60);
/// Minimum delay between two forced bootstraps (YouTube complained).
const FORCED_BOOTSTRAP_MIN_INTERVAL: Duration = Duration::from_secs(5);

/// HTTP method of a raw request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// `GET`
    Get,
    /// `POST`
    Post,
}

/// A fully built InnerTube request (see [`build_request`]).
#[derive(Clone, Debug, PartialEq)]
pub struct BuiltRequest {
    /// Absolute URL including `prettyPrint=false` and the spec's query parameters.
    pub url: String,
    /// Request headers (authentication included).
    pub headers: Vec<(String, String)>,
    /// JSON body with the injected `context`.
    pub body: Value,
}

/// Most `Set-Cookie` headers read from one answer.
const MAX_SET_COOKIES: usize = 64;

/// Raw HTTP answer.
#[derive(Clone)]
pub struct HttpResponse {
    /// Status code.
    pub status: u16,
    /// Decoded (gunzipped) body.
    pub body: Vec<u8>,
    /// `Set-Cookie` header values.
    pub set_cookies: Vec<String>,
}

impl std::fmt::Debug for HttpResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpResponse")
            .field("status", &self.status)
            .field("body", &format_args!("<{} bytes>", self.body.len()))
            .field("set_cookies", &self.set_cookies.len())
            .finish()
    }
}

/// Receives the `Set-Cookie` values of answers to requests sent with a
/// `Cookie` header: `(request host, Cookie header sent, Set-Cookie values)`.
pub type CookieObserver = Box<dyn Fn(&str, &str, &[String]) + Send + Sync>;

/// Host part of an `http(s)://host[:port]/...` URL, lowercased.
pub fn url_host(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?.split(':').next()?;
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// Builds the URL, headers and body (with `context`) of an InnerTube call at the
/// current time. Pure apart from reading the clock.
pub fn build_request(spec: &RequestSpec, state: &SessionState, auth: Option<&AuthHeaders>) -> BuiltRequest {
    build_request_at(spec, state, auth, now_secs())
}

/// [`build_request`] with an explicit unix time (used for `SAPISIDHASH`).
pub fn build_request_at(spec: &RequestSpec, state: &SessionState, auth: Option<&AuthHeaders>, ts: u64) -> BuiltRequest {
    let (base, origin, client_name, client_id, version) = match spec.host {
        ApiHost::Music => (
            "https://music.youtube.com/youtubei/v1/",
            MUSIC_ORIGIN,
            "WEB_REMIX",
            "67",
            state.music_client_version.as_str(),
        ),
        ApiHost::Youtube => {
            ("https://www.youtube.com/youtubei/v1/", YOUTUBE_ORIGIN, "WEB", "1", state.web_client_version.as_str())
        }
    };
    let mut url = format!("{base}{}?prettyPrint=false", spec.endpoint);
    for (k, v) in &spec.query {
        url.push('&');
        url.push_str(&url_encode(k));
        url.push('=');
        url.push_str(&url_encode(v));
    }

    let mut client = json!({
        "clientName": client_name,
        "clientVersion": version,
        "hl": state.hl,
        "gl": state.gl,
    });
    if let Some(vd) = &state.visitor_data {
        client["visitorData"] = Value::from(vd.as_str());
    }
    let mut user = json!({ "lockedSafetyMode": false });
    if let Some(page) = auth.and_then(AuthHeaders::page_id) {
        user["onBehalfOfUser"] = Value::from(page);
    }
    let context = json!({ "client": client, "user": user });
    let mut body = match &spec.body {
        Value::Object(m) => m.clone(),
        _ => Map::new(),
    };
    body.insert("context".to_owned(), context);

    let ua = auth.and_then(AuthHeaders::user_agent).unwrap_or(BROWSER_USER_AGENT);
    let mut headers = vec![
        ("User-Agent".to_owned(), ua.to_owned()),
        ("Content-Type".to_owned(), "application/json".to_owned()),
        ("Accept".to_owned(), "*/*".to_owned()),
        ("Accept-Language".to_owned(), state.hl.clone()),
        ("Origin".to_owned(), origin.to_owned()),
        ("Referer".to_owned(), format!("{origin}/")),
        ("X-YouTube-Client-Name".to_owned(), client_id.to_owned()),
        ("X-YouTube-Client-Version".to_owned(), version.to_owned()),
    ];
    if let Some(vd) = &state.visitor_data {
        headers.push(("X-Goog-Visitor-Id".to_owned(), vd.clone()));
    }
    if let Some(a) = auth {
        headers.extend(a.headers(origin, ts));
    }
    BuiltRequest { url, headers, body: Value::Object(body) }
}

/// Maps a non-success HTTP status to an error. `authenticated` tells whether the
/// request carried credentials (401/403 then mean expired credentials).
pub fn status_error(status: u16, body: &[u8], authenticated: bool) -> GengfiError {
    let message = serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| v.pointer("/error/message").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_else(|| truncate(&String::from_utf8_lossy(body), 200).trim().to_owned());
    match status {
        401 | 403 if authenticated => {
            GengfiError::auth(format!("YouTube rejected the credentials (HTTP {status}): {message}"))
        }
        404 => GengfiError::not_found(message),
        429 => GengfiError::new(ErrorKind::RateLimited, format!("HTTP 429: {message}")),
        s => GengfiError::http(s, message),
    }
}

/// A failed attempt and whether retrying it may help.
struct Failure {
    error: GengfiError,
    retryable: bool,
}

fn transport_error(e: &ureq::Error) -> Failure {
    // TLS failures (certificate, handshake policy) will not heal by retrying.
    let retryable = !matches!(e, ureq::Error::Tls(_) | ureq::Error::NativeTls(_));
    let error = match e {
        ureq::Error::BadUri(_) | ureq::Error::Http(_) | ureq::Error::InvalidProxyUrl => {
            GengfiError::invalid(format!("invalid request: {e}"))
        }
        ureq::Error::BodyExceedsLimit(_) => GengfiError::parse(format!("response too large: {e}")),
        _ => GengfiError::network(e.to_string()),
    };
    let retryable = retryable && error.kind == ErrorKind::Network;
    Failure { error, retryable }
}

fn backoff(attempt: u32) -> Duration {
    let base = 400u64 << attempt.min(5);
    Duration::from_millis(base + fastrand::u64(0..=250))
}

/// The InnerTube HTTP client. Thread-safe; share it behind an `Arc`.
pub struct InnerTubeClient {
    agent: ureq::Agent,
    limiter: TokenBucket,
    session: RwLock<SessionState>,
    /// Time of the last bootstrap attempt; the mutex also serializes bootstraps.
    bootstrap: Mutex<Option<Instant>>,
    /// Locked before `session` when both are.
    visitors: Mutex<Visitors>,
    state_path: Option<PathBuf>,
    gl_override: Option<String>,
    stats: Mutex<NetworkStats>,
    cookie_observer: OnceLock<CookieObserver>,
}

impl std::fmt::Debug for InnerTubeClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InnerTubeClient").field("state_path", &self.state_path).finish_non_exhaustive()
    }
}

impl InnerTubeClient {
    /// Creates the client. `state_path` is where the session state is persisted
    /// (`None` keeps it in memory only). Does not touch the network.
    pub fn new(config: &YtmConfig, state_path: Option<PathBuf>) -> Result<Self> {
        let timeout = Duration::from_secs(config.request_timeout_secs.clamp(1, 600));
        // Native TLS (SChannel) with the Windows certificate store. ureq defaults to
        // the bundled WebPki roots, which are not compiled in.
        let tls = ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::NativeTls)
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build();
        // No proxy configured: the system's proxy variables, as ureq does by
        // default and as the audio downloads do (gengfi-audio's pick_proxy).
        // Both must leave from the same address: a stream URL is tied to the
        // one that asked for it, and YouTube answers 403 to any other.
        let proxy = match config.proxy.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
            Some(p) => {
                Some(ureq::Proxy::new(p).map_err(|e| GengfiError::invalid(format!("invalid proxy {p:?}: {e}")))?)
            }
            None => ureq::Proxy::try_from_env(),
        };
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .proxy(proxy)
            .http_status_as_error(false)
            .timeout_global(Some(timeout))
            .timeout_connect(Some(timeout.min(Duration::from_secs(10))))
            .max_idle_connections_per_host(4)
            .user_agent(BROWSER_USER_AGENT)
            .build()
            .into();

        let hl = config.effective_language();
        let gl_override = config.explicit_region();
        let mut state = state_path.as_deref().and_then(SessionState::load).unwrap_or_default();
        state.hl = hl;
        if let Some(gl) = &gl_override {
            state.gl = gl.clone();
        }
        Ok(Self {
            agent,
            limiter: TokenBucket::new(config.max_requests_per_second),
            session: RwLock::new(state),
            bootstrap: Mutex::new(None),
            visitors: Mutex::default(),
            state_path,
            gl_override,
            stats: Mutex::new(NetworkStats::default()),
            cookie_observer: OnceLock::new(),
        })
    }

    /// Installs the observer of the cookies YouTube sets on authenticated
    /// requests (once; `false` when one is already installed).
    pub fn observe_cookies(&self, observer: CookieObserver) -> bool {
        self.cookie_observer.set(observer).is_ok()
    }

    /// Hands the `Set-Cookie` values of an answer to the observer when the
    /// request carried cookies.
    fn report_cookies(&self, url: &str, headers: &[(String, String)], set_cookies: &[String]) {
        if set_cookies.is_empty() {
            return;
        }
        let Some(observer) = self.cookie_observer.get() else { return };
        let Some(sent) = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("cookie")).map(|(_, v)| v.as_str()) else {
            return;
        };
        if let Some(host) = url_host(url) {
            observer(&host, sent, set_cookies);
        }
    }

    /// Snapshot of the network counters.
    pub fn network_stats(&self) -> NetworkStats {
        self.stats.lock().clone()
    }

    /// Current session state, bootstrapping it first when stale (never fails:
    /// falls back to the built-in client versions).
    pub fn session(&self) -> SessionState {
        if !self.session.read().is_fresh(now_secs()) {
            self.bootstrap(false);
        }
        self.session.read().clone()
    }

    /// Visitor data to ask the player with, and whether it was just obtained:
    /// the session's, else that of a newcomer (a few per minute at most).
    pub fn visitor_data(&self) -> Result<(String, bool)> {
        if let Some(vd) = self.session().visitor_data {
            return Ok((vd, false));
        }
        // One renewal at a time: the others wait for it, then share its visitor.
        let _renewing = self.bootstrap.lock();
        let state = self.session.read().clone();
        if let Some(vd) = state.visitor_data {
            return Ok((vd, false));
        }
        if !self.visitors.lock().may_renew(Instant::now()) {
            return Err(GengfiError::unavailable("YouTube bot check: too many visitors refused lately"));
        }
        let vd = self.ask_visitor_data(&state)?;
        let snapshot = {
            let mut s = self.session.write();
            s.visitor_data = Some(vd.clone());
            s.clone()
        };
        self.persist(&snapshot);
        Ok((vd, true))
    }

    /// The player took this visitor for a robot: it is never used again, nor kept
    /// for the next start.
    pub fn burn_visitor_data(&self, visitor: &str) {
        let snapshot = {
            let mut visitors = self.visitors.lock();
            visitors.burn(visitor);
            let mut s = self.session.write();
            if s.visitor_data.as_deref() != Some(visitor) {
                return;
            }
            s.visitor_data = None;
            s.clone()
        };
        self.persist(&snapshot);
    }

    /// Remembers for a while that `song` was refused to a brand new visitor.
    pub fn refuse_song(&self, song: &VideoId) {
        self.visitors.lock().refuse_song(song, Instant::now());
    }

    /// Whether `song` was refused to a brand new visitor lately.
    pub fn is_song_refused(&self, song: &VideoId) -> bool {
        self.visitors.lock().is_song_refused(song, Instant::now())
    }

    /// Forces a new bootstrap (YouTube rejected a request as malformed). Returns `true` when
    /// a fresh state was obtained.
    pub fn refresh_session(&self) -> bool {
        self.bootstrap(true)
    }

    fn bootstrap(&self, force: bool) -> bool {
        let mut last = self.bootstrap.lock();
        let now = now_secs();
        if !force && self.session.read().is_fresh(now) {
            return true;
        }
        let min = if force { FORCED_BOOTSTRAP_MIN_INTERVAL } else { BOOTSTRAP_MIN_INTERVAL };
        if last.is_some_and(|t| t.elapsed() < min) {
            return false;
        }
        *last = Some(Instant::now());
        let hl = self.session.read().hl.clone();
        match self.fetch_ytcfg(&hl) {
            Ok((cfg, sts)) => {
                let current = self.session.read().clone();
                let mut snapshot = current.renewed(&cfg, self.gl_override.as_deref(), now, force, |state| {
                    self.ask_visitor_data(state)
                        .inspect_err(|e| tracing::warn!("no visitor data from YouTube Music: {e}"))
                        .ok()
                });
                if sts.is_some() {
                    snapshot.signature_timestamp = sts;
                }
                *self.session.write() = snapshot.clone();
                tracing::debug!(
                    version = %snapshot.music_client_version,
                    gl = %snapshot.gl,
                    visitor = snapshot.visitor_data.is_some(),
                    "InnerTube session bootstrapped"
                );
                self.persist(&snapshot);
                snapshot.visitor_data.is_some()
            }
            Err(e) => {
                tracing::warn!("InnerTube session bootstrap failed, using fallback values: {e}");
                false
            }
        }
    }

    fn persist(&self, state: &SessionState) {
        if let Some(path) = &self.state_path
            && let Err(e) = state.save(path)
        {
            tracing::warn!("cannot persist InnerTube state: {e}");
        }
    }

    /// Visitor data of a newcomer, from the answer to a home request sent with
    /// `state`. Not through [`Self::execute`], which may bootstrap.
    fn ask_visitor_data(&self, state: &SessionState) -> Result<String> {
        let req = build_request(&gengfi_innertube::request::home(None), state, None);
        let v = self.post_json(&req.url, &req.headers, &req.body)?;
        parse::visitor_data(&v)
            .filter(|vd| session::usable_visitor_data(vd))
            .ok_or_else(|| GengfiError::parse("the home answer has no usable visitor data"))
    }

    fn fetch_ytcfg(&self, hl: &str) -> Result<(gengfi_innertube::YtCfg, Option<u32>)> {
        // `ucbcb=1` bypasses the EU consent redirect (verified).
        let url = format!("{MUSIC_ORIGIN}/?hl={}&ucbcb=1", url_encode(hl));
        let headers = [
            ("Accept".to_owned(), "text/html,application/xhtml+xml".to_owned()),
            ("Accept-Language".to_owned(), hl.to_owned()),
        ];
        let resp = self.send(Method::Get, &url, &headers, None, MAX_HTML_BYTES)?;
        if resp.status != 200 {
            return Err(status_error(resp.status, &[], false));
        }
        let html = String::from_utf8_lossy(&resp.body);
        let cfg = parse::ytcfg(&html);
        if cfg.client_version.is_none() && cfg.visitor_data.is_none() {
            return Err(GengfiError::parse("music.youtube.com page has no ytcfg (consent page?)"));
        }
        Ok((cfg, session::scan_signature_timestamp(&html)))
    }

    /// Sends one InnerTube call and returns the JSON response.
    ///
    /// Fails fast with `Auth` when `spec.requires_auth` and `auth` is `None`.
    /// Network errors, 5xx and 429 are retried with exponential backoff; an HTTP 400
    /// (stale client version / visitor data) triggers one session refresh + retry.
    pub fn execute(&self, spec: &RequestSpec, auth: Option<&AuthHeaders>) -> Result<Value> {
        if spec.requires_auth && auth.is_none() {
            return Err(GengfiError::auth("this action requires signing in to YouTube Music"));
        }
        let mut refreshed = false;
        loop {
            let state = self.session();
            let req = build_request(spec, &state, auth);
            let body = serde_json::to_vec(&req.body)?;
            let resp = self.send(Method::Post, &req.url, &req.headers, Some(&body), MAX_JSON_BYTES)?;
            if resp.status == 400 && !refreshed && self.refresh_session() {
                refreshed = true;
                continue;
            }
            if !(200..300).contains(&resp.status) {
                return Err(status_error(resp.status, &resp.body, auth.is_some()));
            }
            let v: Value = serde_json::from_slice(&resp.body)
                .map_err(|e| GengfiError::parse(format!("{}: invalid JSON: {e}", spec.endpoint)))?;
            if let Some(mut e) = parse::response_error(&v) {
                if e.kind == ErrorKind::Auth && auth.is_none() {
                    e = GengfiError::http(403, e.message);
                }
                return Err(e);
            }
            if auth.is_none() {
                self.capture_visitor_data(&v);
            }
            return Ok(v);
        }
    }

    fn capture_visitor_data(&self, v: &Value) {
        let Some(vd) = parse::visitor_data(v).filter(|vd| session::usable_visitor_data(vd)) else { return };
        let snapshot = {
            // The answer to a request sent before its visitor was refused.
            let visitors = self.visitors.lock();
            if visitors.is_burned(&vd) {
                return;
            }
            let mut s = self.session.write();
            if s.visitor_data.as_deref() == Some(vd.as_str()) {
                return;
            }
            let was_missing = s.visitor_data.is_none();
            s.visitor_data = Some(vd);
            was_missing.then(|| s.clone())
        };
        if let Some(s) = snapshot {
            self.persist(&s);
        }
    }

    /// POSTs a JSON body to an arbitrary YouTube URL (player endpoint) and returns
    /// the JSON answer. Status errors are mapped with [`status_error`].
    pub fn post_json(&self, url: &str, headers: &[(String, String)], body: &Value) -> Result<Value> {
        let bytes = serde_json::to_vec(body)?;
        let resp = self.send(Method::Post, url, headers, Some(&bytes), MAX_JSON_BYTES)?;
        if !(200..300).contains(&resp.status) {
            return Err(status_error(resp.status, &resp.body, false));
        }
        serde_json::from_slice(&resp.body).map_err(|e| GengfiError::parse(format!("invalid JSON: {e}")))
    }

    /// POSTs an `application/x-www-form-urlencoded` body (OAuth endpoints) and
    /// returns the JSON answer whatever the status (OAuth errors come as 4xx JSON).
    pub fn post_form(&self, url: &str, form: &str) -> Result<Value> {
        let headers = [
            ("Content-Type".to_owned(), "application/x-www-form-urlencoded".to_owned()),
            ("Accept".to_owned(), "application/json".to_owned()),
        ];
        let resp = self.send(Method::Post, url, &headers, Some(form.as_bytes()), 1024 * 1024)?;
        serde_json::from_slice(&resp.body).map_err(|_| status_error(resp.status, &resp.body, false))
    }

    /// GET with extra headers, returning the raw answer (body capped at `limit`).
    pub fn get(&self, url: &str, headers: &[(String, String)], limit: u64) -> Result<HttpResponse> {
        self.send(Method::Get, url, headers, None, limit)
    }

    /// Sends a request with rate limiting, retries and statistics.
    pub fn send(
        &self,
        method: Method,
        url: &str,
        headers: &[(String, String)],
        body: Option<&[u8]>,
        limit: u64,
    ) -> Result<HttpResponse> {
        let mut attempt = 0;
        loop {
            self.limiter.acquire();
            let outcome = self.send_once(method, url, headers, body, limit);
            let retry_after = match &outcome {
                Ok((resp, ra)) if resp.status == 429 || resp.status >= 500 => Some(*ra),
                Err(f) if f.retryable => Some(None),
                _ => None,
            };
            self.record(&outcome);
            if let Ok((resp, _)) = &outcome {
                self.report_cookies(url, headers, &resp.set_cookies);
            }
            match retry_after {
                Some(ra) if attempt < MAX_RETRIES => {
                    let wait = ra.unwrap_or_else(|| backoff(attempt));
                    tracing::debug!(attempt, ?wait, "retrying YouTube request");
                    std::thread::sleep(wait);
                    attempt += 1;
                }
                _ => return outcome.map(|(r, _)| r).map_err(|f| f.error),
            }
        }
    }

    fn send_once(
        &self,
        method: Method,
        url: &str,
        headers: &[(String, String)],
        body: Option<&[u8]>,
        limit: u64,
    ) -> std::result::Result<(HttpResponse, Option<Duration>), Failure> {
        let result = match (method, body) {
            (Method::Post, body) => {
                let mut rb = self.agent.post(url);
                for (k, v) in headers {
                    rb = rb.header(k.as_str(), v.as_str());
                }
                rb.send(body.unwrap_or_default())
            }
            (Method::Get, _) => {
                let mut rb = self.agent.get(url);
                for (k, v) in headers {
                    rb = rb.header(k.as_str(), v.as_str());
                }
                rb.call()
            }
        };
        let mut resp = result.map_err(|e| transport_error(&e))?;
        let status = resp.status().as_u16();
        let retry_after = resp
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map(|s| Duration::from_secs(s.min(10)));
        let set_cookies = resp
            .headers()
            .get_all("set-cookie")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .take(MAX_SET_COOKIES)
            .map(str::to_owned)
            .collect();
        let body = resp.body_mut().with_config().limit(limit).read_to_vec().map_err(|e| transport_error(&e))?;
        Ok((HttpResponse { status, body, set_cookies }, retry_after))
    }

    fn record(&self, outcome: &std::result::Result<(HttpResponse, Option<Duration>), Failure>) {
        let mut st = self.stats.lock();
        st.requests += 1;
        match outcome {
            Ok((resp, _)) => {
                st.bytes_received += resp.body.len() as u64;
                st.online = true;
                if resp.status >= 400 {
                    st.errors += 1;
                    st.last_error = Some(format!("HTTP {}", resp.status));
                }
            }
            Err(Failure { error: e, .. }) => {
                st.errors += 1;
                st.last_error = Some(e.message.clone());
                if e.kind == ErrorKind::Network {
                    st.online = false;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::BrowserCredentials;
    use gengfi_model::{PlaylistId, SearchFilter};

    fn state() -> SessionState {
        SessionState { visitor_data: Some("VD123".into()), hl: "fr".into(), gl: "BE".into(), ..Default::default() }
    }

    fn header<'a>(req: &'a BuiltRequest, name: &str) -> Option<&'a str> {
        req.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    #[test]
    fn music_request_has_context_and_headers() {
        let spec = gengfi_innertube::request::search("daft punk", SearchFilter::Songs, None);
        let req = build_request_at(&spec, &state(), None, 1);
        assert_eq!(req.url, "https://music.youtube.com/youtubei/v1/search?prettyPrint=false");
        let c = &req.body["context"]["client"];
        assert_eq!(c["clientName"], "WEB_REMIX");
        assert_eq!(c["clientVersion"], session::FALLBACK_MUSIC_CLIENT_VERSION);
        assert_eq!(c["hl"], "fr");
        assert_eq!(c["gl"], "BE");
        assert_eq!(c["visitorData"], "VD123");
        assert_eq!(req.body["query"], "daft punk");
        assert_eq!(header(&req, "X-YouTube-Client-Name"), Some("67"));
        assert_eq!(header(&req, "X-Goog-Visitor-Id"), Some("VD123"));
        assert_eq!(header(&req, "Origin"), Some(MUSIC_ORIGIN));
        assert!(header(&req, "Authorization").is_none());
        assert!(header(&req, "Cookie").is_none());
    }

    #[test]
    fn youtube_host_and_query_params() {
        let spec = gengfi_innertube::request::search("q", SearchFilter::YoutubeVideos, None);
        let req = build_request_at(&spec, &SessionState::default(), None, 1);
        assert!(req.url.starts_with("https://www.youtube.com/youtubei/v1/search?"));
        assert_eq!(req.body["context"]["client"]["clientName"], "WEB");
        assert_eq!(header(&req, "X-YouTube-Client-Name"), Some("1"));
        assert!(req.body["context"]["client"].get("visitorData").is_none());

        let spec = gengfi_innertube::request::search("q", SearchFilter::Songs, Some("tok=/+"));
        let req = build_request_at(&spec, &state(), None, 1);
        assert!(req.url.ends_with("&ctoken=tok%3D%2F%2B&continuation=tok%3D%2F%2B&type=next"), "{}", req.url);
    }

    #[test]
    fn authenticated_request() {
        let mut creds = BrowserCredentials::from_cookie("SAPISID=SAPISIDVALUE; SID=x").unwrap();
        creds.page_id = Some("1234".into());
        creds.user_agent = Some("UA/1".into());
        let auth = AuthHeaders::Browser(creds);
        let spec = gengfi_innertube::request::liked_songs(None);
        let req = build_request_at(&spec, &state(), Some(&auth), 1_700_000_000);
        assert_eq!(
            header(&req, "Authorization"),
            Some("SAPISIDHASH 1700000000_7ef7126262ab644136fc1ceef792ef2dac969ed5")
        );
        assert_eq!(header(&req, "Cookie"), Some("SAPISID=SAPISIDVALUE; SID=x"));
        assert_eq!(header(&req, "X-Goog-PageId"), Some("1234"));
        assert_eq!(header(&req, "User-Agent"), Some("UA/1"));
        assert_eq!(req.body["context"]["user"]["onBehalfOfUser"], "1234");
        assert_eq!(req.body["browseId"], format!("VL{}", PlaylistId::LIKED_MUSIC));
    }

    #[test]
    fn status_mapping() {
        let body = br#"{"error":{"code":403,"message":"The caller does not have permission"}}"#;
        assert_eq!(status_error(403, body, true).kind, ErrorKind::Auth);
        let e = status_error(403, body, false);
        assert_eq!(e.kind, ErrorKind::Http);
        assert!(e.message.contains("does not have permission"));
        assert_eq!(status_error(404, b"", false).kind, ErrorKind::NotFound);
        assert_eq!(status_error(429, b"", false).kind, ErrorKind::RateLimited);
        assert_eq!(status_error(500, b"oops", false).kind, ErrorKind::Http);
    }

    #[test]
    fn requires_auth_fails_fast_without_network() {
        let client = InnerTubeClient::new(&YtmConfig::default(), None).unwrap();
        let err = client.execute(&gengfi_innertube::request::history(), None).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Auth);
        assert_eq!(client.network_stats().requests, 0);
    }

    #[test]
    fn hosts_of_urls() {
        assert_eq!(url_host("https://music.youtube.com/youtubei/v1/browse?x=1").as_deref(), Some("music.youtube.com"));
        assert_eq!(url_host("https://WWW.YouTube.com:443?x").as_deref(), Some("www.youtube.com"));
        assert_eq!(url_host("https://u:p@s.youtube.com/api").as_deref(), Some("s.youtube.com"));
        assert_eq!(url_host("not a url"), None);
        assert_eq!(url_host("https:///path"), None);
    }

    /// Every `Set-Cookie` header of a real answer reaches the observer, even
    /// on an error status (YouTube clears cookies on its 401 answers).
    #[test]
    fn all_set_cookie_headers_of_an_answer_are_reported() {
        use std::io::{BufRead, BufReader, Read as _, Write as _};
        use std::sync::Arc;
        // A recorded `youtubei/v1/browse` answer (values shortened).
        const BODY: &str = r#"{"error":{"code":401,"message":"Request had invalid authentication credentials.","status":"UNAUTHENTICATED"}}"#;
        let recorded = format!(
            "HTTP/1.1 401 Unauthorized\r\n\
             Content-Type: application/json; charset=UTF-8\r\n\
             Set-Cookie: __Secure-1PSIDTS=sidts-NEW1; expires=Thu, 09-Dec-2027 09:00:00 GMT; path=/; domain=.youtube.com; Secure; HttpOnly; priority=high\r\n\
             Set-Cookie: __Secure-3PSIDTS=sidts-NEW3; expires=Thu, 09-Dec-2027 09:00:00 GMT; path=/; domain=.youtube.com; Secure; HttpOnly; priority=high; SameSite=none\r\n\
             Set-Cookie: LOGIN_INFO=; Domain=.youtube.com; Expires=Thu, 01-Jan-1970 00:00:10 GMT; Path=/; Secure; HttpOnly\r\n\
             Content-Length: {}\r\n\
             Connection: close\r\n\r\n{BODY}",
            BODY.len()
        );
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
                if line == "\r\n" {
                    break;
                }
            }
            reader.read_exact(&mut vec![0; length]).unwrap();
            reader.get_mut().write_all(recorded.as_bytes()).unwrap();
        });
        let client = InnerTubeClient::new(&YtmConfig::default(), None).unwrap();
        let seen: Arc<Mutex<Vec<String>>> = Arc::default();
        let sink = seen.clone();
        client.observe_cookies(Box::new(move |host, sent, lines| {
            assert_eq!((host, sent), ("127.0.0.1", "SAPISID=a"));
            sink.lock().extend(lines.iter().cloned());
        }));
        let headers = [("Cookie".to_owned(), "SAPISID=a".to_owned())];
        let url = format!("http://127.0.0.1:{port}/youtubei/v1/browse");
        let resp = client.send(Method::Post, &url, &headers, Some(b"{}"), 1024).unwrap();
        server.join().unwrap();
        assert_eq!(resp.status, 401);
        assert_eq!(resp.set_cookies.len(), 3);
        let seen = seen.lock();
        assert_eq!(seen.len(), 3, "{seen:?}");
        assert!(seen[0].starts_with("__Secure-1PSIDTS=sidts-NEW1;") && seen[2].starts_with("LOGIN_INFO=;"));
    }

    #[test]
    fn set_cookies_reach_the_observer_only_for_requests_with_cookies() {
        use std::sync::Arc;
        let client = InnerTubeClient::new(&YtmConfig::default(), None).unwrap();
        let seen: Arc<Mutex<Vec<(String, String, usize)>>> = Arc::default();
        let sink = seen.clone();
        assert!(client.observe_cookies(Box::new(move |host, sent, lines| {
            sink.lock().push((host.to_owned(), sent.to_owned(), lines.len()));
        })));
        assert!(!client.observe_cookies(Box::new(|_, _, _| {})), "installed once");
        let set = vec!["SIDCC=new; Domain=.youtube.com".to_owned()];
        let url = "https://music.youtube.com/youtubei/v1/browse?prettyPrint=false";
        let anonymous = [("User-Agent".to_owned(), "x".to_owned())];
        client.report_cookies(url, &anonymous, &set);
        let signed = [("Cookie".to_owned(), "SAPISID=a".to_owned())];
        client.report_cookies(url, &signed, &[]);
        client.report_cookies(url, &signed, &set);
        assert_eq!(*seen.lock(), vec![("music.youtube.com".to_owned(), "SAPISID=a".to_owned(), 1)]);
    }

    #[test]
    fn a_burned_visitor_is_forgotten_and_does_not_come_back() {
        let dir = std::env::temp_dir().join(format!("gengfi-ytm-burned-{}", std::process::id()));
        let path = dir.join(session::STATE_FILE_NAME);
        SessionState { fetched_at: now_secs(), ..state() }.save(&path).unwrap();
        let client = InnerTubeClient::new(&YtmConfig::default(), Some(path.clone())).unwrap();
        assert_eq!(client.visitor_data().unwrap(), ("VD123".to_owned(), false));
        client.burn_visitor_data("another");
        assert_eq!(client.session().visitor_data.as_deref(), Some("VD123"));

        client.burn_visitor_data("VD123");
        assert_eq!(client.session().visitor_data, None);
        assert_eq!(SessionState::load(&path).unwrap().visitor_data, None, "nor on disk");
        let answer = |vd: &str| json!({"responseContext": {"visitorData": vd}});
        client.capture_visitor_data(&answer("VD123"));
        assert_eq!(client.session().visitor_data, None);
        client.capture_visitor_data(&answer("NEW"));
        assert_eq!(client.visitor_data().unwrap(), ("NEW".to_owned(), false));
        assert_eq!(client.network_stats().requests, 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn invalid_proxy_is_rejected() {
        let cfg = YtmConfig { proxy: Some("::not a proxy::".into()), ..Default::default() };
        assert!(InnerTubeClient::new(&cfg, None).is_err());
    }
}
