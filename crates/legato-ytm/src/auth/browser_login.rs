//! One-click browser sign-in.
//!
//! Launches an installed Chromium browser (Edge, Chrome, Brave) as a child process
//! with a fresh, temporary profile on the Google sign-in page, then watches it
//! through the Chrome DevTools Protocol (CDP) on `127.0.0.1` until the user has
//! signed in and reached music.youtube.com. The YouTube cookies are read with
//! `Storage.getCookies` (fallback `Network.getAllCookies` on a page target), the
//! browser is closed and the temporary profile deleted.
//!
//! The browser is started without `--enable-automation`; the DevTools endpoint
//! listens on a random loopback port (`--remote-debugging-port=0`) read from
//! `<profile>/DevToolsActivePort`. Nothing here ever reads the user's regular
//! browser profile.

use legato_model::{LegatoError, Result};
use serde::Deserialize;
use serde_json::{Value, json};
use std::fmt;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tungstenite::{Message, WebSocket};

/// First page shown in the browser window.
pub const LOGIN_URL: &str =
    "https://accounts.google.com/ServiceLogin?service=youtube&continue=https://music.youtube.com/";
/// The flow completes once a page of this origin is open.
pub const MUSIC_ORIGIN: &str = "https://music.youtube.com";
/// Temporary profile directory name (under the data directory).
pub const PROFILE_DIR_NAME: &str = "login-profile";
/// Interval between two CDP polls.
pub const POLL_INTERVAL: Duration = Duration::from_millis(1500);
/// The whole flow gives up after this long.
pub const LOGIN_TIMEOUT: Duration = Duration::from_secs(600);
/// Extra time after the session cookie appeared, so every cookie gets set.
pub const SETTLE_TIME: Duration = Duration::from_secs(4);
/// How long the browser may take to write `DevToolsActivePort`.
const PORT_FILE_TIMEOUT: Duration = Duration::from_secs(45);
/// Socket timeout of a single CDP / HTTP exchange.
const IO_TIMEOUT: Duration = Duration::from_secs(5);
/// Consecutive failed polls (once connected) before giving up (~1.5 min).
const MAX_POLL_ERRORS: u32 = 60;
/// Largest DevTools HTTP response accepted.
const MAX_HTTP_RESPONSE: usize = 4 * 1024 * 1024;

// ---------------------------------------------------------------------------
// Browser discovery
// ---------------------------------------------------------------------------

/// A Chromium browser executable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowserExe {
    /// Display name (`Microsoft Edge`, `Google Chrome`, `Brave`).
    pub name: &'static str,
    pub path: PathBuf,
}

fn join_rel(base: &str, rel: &str) -> PathBuf {
    rel.split('/').fold(PathBuf::from(base), |p, c| p.join(c))
}

/// Candidate executables in preference order (Edge, Chrome, Brave). `env` reads
/// an environment variable (`ProgramFiles`, `ProgramFiles(x86)`, `LOCALAPPDATA`).
pub fn browser_candidates(env: impl Fn(&str) -> Option<String>) -> Vec<BrowserExe> {
    let pf = env("ProgramFiles").unwrap_or_else(|| r"C:\Program Files".to_owned());
    let pf86 = env("ProgramFiles(x86)").unwrap_or_else(|| r"C:\Program Files (x86)".to_owned());
    let local = env("LOCALAPPDATA");
    let mut bases: Vec<(&'static str, Vec<&str>, &str)> = vec![
        ("Microsoft Edge", vec![pf86.as_str(), pf.as_str()], "Microsoft/Edge/Application/msedge.exe"),
        ("Google Chrome", vec![pf.as_str(), pf86.as_str()], "Google/Chrome/Application/chrome.exe"),
        ("Brave", vec![pf.as_str(), pf86.as_str()], "BraveSoftware/Brave-Browser/Application/brave.exe"),
    ];
    if let Some(local) = local.as_deref() {
        bases[1].1.push(local);
        bases[2].1.push(local);
    }
    let mut out: Vec<BrowserExe> = Vec::new();
    for (name, roots, rel) in bases {
        for root in roots {
            let path = join_rel(root, rel);
            if !out.iter().any(|b| b.path == path) {
                out.push(BrowserExe { name, path });
            }
        }
    }
    out
}

/// First candidate for which `exists` holds.
pub fn find_browser_with(env: impl Fn(&str) -> Option<String>, exists: impl Fn(&Path) -> bool) -> Option<BrowserExe> {
    browser_candidates(env).into_iter().find(|b| exists(&b.path))
}

/// The installed browser to use, if any.
pub fn find_browser() -> Option<BrowserExe> {
    find_browser_with(|k| std::env::var(k).ok().filter(|v| !v.trim().is_empty()), Path::is_file)
}

/// Command-line arguments of the sign-in window.
pub fn launch_args(profile_dir: &Path) -> Vec<String> {
    vec![
        format!("--user-data-dir={}", profile_dir.display()),
        "--remote-debugging-port=0".to_owned(),
        "--no-first-run".to_owned(),
        "--no-default-browser-check".to_owned(),
        "--new-window".to_owned(),
        format!("--app={LOGIN_URL}"),
    ]
}

// ---------------------------------------------------------------------------
// DevTools endpoint discovery
// ---------------------------------------------------------------------------

/// Content of `<user-data-dir>/DevToolsActivePort`: the port on the first line,
/// the browser target path (`/devtools/browser/<id>`) on the second.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevToolsPort {
    pub port: u16,
    pub browser_path: Option<String>,
}

/// Parses `DevToolsActivePort`; `None` while it is incomplete.
pub fn parse_devtools_active_port(content: &str) -> Option<DevToolsPort> {
    let mut lines = content.lines().map(str::trim);
    let port = lines.next()?.parse::<u16>().ok().filter(|p| *p != 0)?;
    let browser_path = lines.next().filter(|l| l.starts_with('/')).map(str::to_owned);
    Some(DevToolsPort { port, browser_path })
}

/// Body of a raw `HTTP/1.x 200` response.
pub fn parse_http_response(raw: &[u8]) -> Result<String> {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| LegatoError::parse("incomplete DevTools HTTP response"))?;
    let head = String::from_utf8_lossy(&raw[..split]);
    let status_line = head.lines().next().unwrap_or_default();
    let status = status_line.split_whitespace().nth(1).and_then(|s| s.parse::<u16>().ok()).unwrap_or(0);
    if status != 200 {
        return Err(LegatoError::http(status, "DevTools endpoint"));
    }
    let mut body = &raw[split + 4..];
    let length = head.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().ok()).flatten()
    });
    if let Some(len) = length {
        body = &body[..len.min(body.len())];
    }
    Ok(String::from_utf8_lossy(body).into_owned())
}

/// `GET http://127.0.0.1:<port><path>` (DevTools HTTP endpoint, no proxy).
fn http_get(port: u16, path: &str) -> Result<String> {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&addr, IO_TIMEOUT).map_err(|e| LegatoError::network(format!("DevTools: {e}")))?;
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let request = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).map_err(|e| LegatoError::network(format!("DevTools: {e}")))?;
    let mut raw = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                if raw.len() > MAX_HTTP_RESPONSE {
                    return Err(LegatoError::parse("DevTools response too large"));
                }
                if response_complete(&raw) {
                    break;
                }
            }
            Err(e) if raw.is_empty() => return Err(LegatoError::network(format!("DevTools: {e}"))),
            Err(_) => break,
        }
    }
    parse_http_response(&raw)
}

/// `true` once the headers and `Content-Length` bytes of body were received.
fn response_complete(raw: &[u8]) -> bool {
    let Some(split) = raw.windows(4).position(|w| w == b"\r\n\r\n") else { return false };
    let head = String::from_utf8_lossy(&raw[..split]);
    head.lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim().eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().ok()).flatten()
        })
        .is_some_and(|len| raw.len() >= split + 4 + len)
}

/// `GET /json/version`.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct VersionInfo {
    #[serde(rename = "Browser", default)]
    pub browser: Option<String>,
    #[serde(rename = "User-Agent", default)]
    pub user_agent: Option<String>,
    #[serde(rename = "webSocketDebuggerUrl", default)]
    pub web_socket_debugger_url: Option<String>,
}

/// An entry of `GET /json/list`.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct TargetInfo {
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub url: String,
    #[serde(rename = "webSocketDebuggerUrl", default)]
    pub web_socket_debugger_url: Option<String>,
}

// ---------------------------------------------------------------------------
// Cookies
// ---------------------------------------------------------------------------

/// A cookie as returned by CDP (`Storage.getCookies` / `Network.getAllCookies`).
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub struct CdpCookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    #[serde(default)]
    pub path: String,
}

impl fmt::Debug for CdpCookie {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CdpCookie")
            .field("name", &self.name)
            .field("value", &"<redacted>")
            .field("domain", &self.domain)
            .field("path", &self.path)
            .finish()
    }
}

/// `youtube.com` or one of its subdomains (leading dot ignored).
pub fn is_youtube_domain(domain: &str) -> bool {
    let d = domain.trim().trim_start_matches('.').to_ascii_lowercase();
    d == "youtube.com" || d.ends_with(".youtube.com")
}

/// The YouTube cookies a request to music.youtube.com would carry, most specific
/// first (host cookies before domain cookies, longer paths first), one per name.
pub fn youtube_cookies(cookies: &[CdpCookie]) -> Vec<&CdpCookie> {
    let mut yt: Vec<&CdpCookie> = cookies
        .iter()
        .filter(|c| is_youtube_domain(&c.domain) && !c.name.is_empty())
        .filter(|c| {
            let host = c.domain.trim_start_matches('.').to_ascii_lowercase();
            host == "youtube.com" || host == "music.youtube.com"
        })
        .collect();
    yt.sort_by_key(|c| (c.domain.starts_with('.'), std::cmp::Reverse(c.path.len())));
    let mut out: Vec<&CdpCookie> = Vec::new();
    for c in yt {
        if !out.iter().any(|o| o.name == c.name) {
            out.push(c);
        }
    }
    out
}

/// `Cookie` header value built from the YouTube cookies.
pub fn cookie_header(cookies: &[CdpCookie]) -> String {
    youtube_cookies(cookies).iter().map(|c| format!("{}={}", c.name, c.value)).collect::<Vec<_>>().join("; ")
}

/// `true` when a signed-in YouTube session cookie (`SAPISID` / `__Secure-3PAPISID`) is present.
pub fn has_session_cookie(cookies: &[CdpCookie]) -> bool {
    youtube_cookies(cookies)
        .iter()
        .any(|c| (c.name == "SAPISID" || c.name == "__Secure-3PAPISID") && !c.value.trim().is_empty())
}

/// `true` when `url` is on music.youtube.com.
pub fn is_music_url(url: &str) -> bool {
    url.strip_prefix(MUSIC_ORIGIN).is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?', '#']))
}

// ---------------------------------------------------------------------------
// State machine
// ---------------------------------------------------------------------------

/// Where the browser can be inspected (the real CDP connection, or a fake in tests).
pub trait CdpSource {
    /// Every cookie of the browser profile.
    fn cookies(&mut self) -> Result<Vec<CdpCookie>>;
    /// URLs of the open pages.
    fn page_urls(&mut self) -> Result<Vec<String>>;
    /// `false` once the browser has exited (window closed by the user).
    fn alive(&mut self) -> bool;
}

/// Result of one observation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Not signed in yet.
    Waiting,
    /// Signed in on music.youtube.com; waiting [`SETTLE_TIME`] for the remaining cookies.
    Settling,
    /// Done: the `Cookie` header to use.
    Ready(String),
}

/// Decides when the sign-in is complete.
#[derive(Debug)]
pub struct LoginWatcher {
    settle: Duration,
    ready_since: Option<Instant>,
}

impl LoginWatcher {
    pub fn new(settle: Duration) -> Self {
        Self { settle, ready_since: None }
    }

    /// Feeds the current cookies and page URLs.
    pub fn observe(&mut self, cookies: &[CdpCookie], urls: &[String], now: Instant) -> Step {
        if !has_session_cookie(cookies) {
            self.ready_since = None;
            return Step::Waiting;
        }
        match self.ready_since {
            None if urls.iter().any(|u| is_music_url(u)) => {
                self.ready_since = Some(now);
                if self.settle.is_zero() { Step::Ready(cookie_header(cookies)) } else { Step::Settling }
            }
            None => Step::Waiting,
            Some(since) if now.saturating_duration_since(since) >= self.settle => Step::Ready(cookie_header(cookies)),
            Some(_) => Step::Settling,
        }
    }
}

/// How the watch loop ended.
#[derive(Clone, PartialEq, Eq)]
pub enum FlowEnd {
    SignedIn { cookie: String },
    Cancelled,
    BrowserClosed,
    TimedOut,
}

impl fmt::Debug for FlowEnd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FlowEnd::SignedIn { cookie } => write!(f, "SignedIn(<redacted, {} bytes>)", cookie.len()),
            FlowEnd::Cancelled => f.write_str("Cancelled"),
            FlowEnd::BrowserClosed => f.write_str("BrowserClosed"),
            FlowEnd::TimedOut => f.write_str("TimedOut"),
        }
    }
}

/// Timing of the watch loop (overridable in tests).
#[derive(Clone, Copy, Debug)]
pub struct WatchTiming {
    pub poll: Duration,
    pub timeout: Duration,
    pub settle: Duration,
}

impl Default for WatchTiming {
    fn default() -> Self {
        Self { poll: POLL_INTERVAL, timeout: LOGIN_TIMEOUT, settle: SETTLE_TIME }
    }
}

/// Polls `source` until the user is signed in, the flow is cancelled, the browser
/// exits or `timing.timeout` elapses. `now` / `sleep` are injected for tests.
pub fn watch(
    source: &mut dyn CdpSource,
    cancel: &AtomicBool,
    timing: WatchTiming,
    now: &dyn Fn() -> Instant,
    sleep: &mut dyn FnMut(Duration),
) -> Result<FlowEnd> {
    let start = now();
    let mut watcher = LoginWatcher::new(timing.settle);
    let mut errors = 0u32;
    let mut ever_connected = false;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Ok(FlowEnd::Cancelled);
        }
        if now().saturating_duration_since(start) >= timing.timeout {
            return Ok(FlowEnd::TimedOut);
        }
        if !source.alive() {
            return Ok(FlowEnd::BrowserClosed);
        }
        match source.cookies().and_then(|c| source.page_urls().map(|u| (c, u))) {
            Ok((cookies, urls)) => {
                errors = 0;
                ever_connected = true;
                if let Step::Ready(cookie) = watcher.observe(&cookies, &urls, now()) {
                    return Ok(FlowEnd::SignedIn { cookie });
                }
            }
            Err(e) => {
                errors += 1;
                tracing::debug!("browser sign-in poll failed: {e}");
                if ever_connected && errors >= MAX_POLL_ERRORS {
                    return Err(LegatoError::network(format!("lost the connection to the browser: {}", e.message)));
                }
            }
        }
        sleep(timing.poll);
    }
}

/// Sleeps `total` in short slices, returning early once `cancel` is set.
pub fn sleep_cancellable(total: Duration, cancel: &AtomicBool) {
    let deadline = Instant::now() + total;
    while !cancel.load(Ordering::SeqCst) {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        std::thread::sleep(left.min(Duration::from_millis(100)));
    }
}

// ---------------------------------------------------------------------------
// The real browser
// ---------------------------------------------------------------------------

type Socket = WebSocket<TcpStream>;

/// A launched sign-in browser: the child process, its temporary profile and the
/// CDP connection. Dropping it closes the browser and deletes the profile.
pub struct BrowserSession {
    exe: BrowserExe,
    child: Option<Child>,
    profile_dir: PathBuf,
    port: Option<u16>,
    socket: Option<Socket>,
    next_id: u64,
    user_agent: Option<String>,
}

impl fmt::Debug for BrowserSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BrowserSession").field("browser", &self.exe.name).field("port", &self.port).finish_non_exhaustive()
    }
}

impl BrowserSession {
    /// Starts `exe` with a fresh profile in `profile_dir`. Fails with
    /// `Unsupported` when the process cannot be started.
    pub fn launch(exe: &BrowserExe, profile_dir: &Path) -> Result<Self> {
        remove_dir_with_retries(profile_dir, 3);
        std::fs::create_dir_all(profile_dir)
            .map_err(|e| LegatoError::io(format!("cannot create {}: {e}", profile_dir.display())))?;
        let child = Command::new(&exe.path)
            .args(launch_args(profile_dir))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| {
                remove_dir_with_retries(profile_dir, 3);
                LegatoError::unsupported(format!(
                    "cannot start {} ({}): {e}. Use one of the manual sign-in methods instead.",
                    exe.name,
                    exe.path.display()
                ))
            })?;
        tracing::info!(browser = exe.name, pid = child.id(), "browser sign-in window launched");
        Ok(Self {
            exe: exe.clone(),
            child: Some(child),
            profile_dir: profile_dir.to_owned(),
            port: None,
            socket: None,
            next_id: 1,
            user_agent: None,
        })
    }

    /// Display name of the browser.
    pub fn browser_name(&self) -> &'static str {
        self.exe.name
    }

    /// The browser's own User-Agent (from `/json/version`), once connected.
    pub fn user_agent(&self) -> Option<&str> {
        self.user_agent.as_deref()
    }

    /// Waits for the DevTools endpoint, then for the user to sign in.
    pub fn wait_for_sign_in(&mut self, cancel: &AtomicBool, timing: WatchTiming) -> Result<FlowEnd> {
        let started = Instant::now();
        let port_file = self.profile_dir.join("DevToolsActivePort");
        let port = loop {
            if cancel.load(Ordering::SeqCst) {
                return Ok(FlowEnd::Cancelled);
            }
            if !self.alive() {
                return Err(LegatoError::unsupported(format!(
                    "{} closed right after starting (is it blocked by a policy?). Use one of the manual sign-in methods.",
                    self.exe.name
                )));
            }
            if let Some(p) = std::fs::read_to_string(&port_file).ok().as_deref().and_then(parse_devtools_active_port) {
                break p.port;
            }
            if started.elapsed() >= PORT_FILE_TIMEOUT {
                return Err(LegatoError::unsupported(format!(
                    "{} did not open its DevTools endpoint (remote debugging may be disabled by a policy). \
                     Use one of the manual sign-in methods.",
                    self.exe.name
                )));
            }
            sleep_cancellable(Duration::from_millis(250), cancel);
        };
        self.port = Some(port);
        tracing::debug!(port, "browser DevTools endpoint ready");
        let timing = WatchTiming { timeout: timing.timeout.saturating_sub(started.elapsed()), ..timing };
        watch(self, cancel, timing, &Instant::now, &mut |d| sleep_cancellable(d, cancel))
    }

    fn port(&self) -> Result<u16> {
        self.port.ok_or_else(|| LegatoError::internal("DevTools port unknown"))
    }

    /// Connects to the browser target (and reads the User-Agent).
    fn browser_socket(&mut self) -> Result<&mut Socket> {
        if self.socket.is_none() {
            let body = http_get(self.port()?, "/json/version")?;
            let info: VersionInfo =
                serde_json::from_str(&body).map_err(|e| LegatoError::parse(format!("/json/version: {e}")))?;
            if let Some(ua) = info.user_agent.filter(|u| !u.trim().is_empty()) {
                self.user_agent = Some(ua);
            }
            let url = info
                .web_socket_debugger_url
                .ok_or_else(|| LegatoError::parse("/json/version has no webSocketDebuggerUrl"))?;
            self.socket = Some(ws_connect(self.port()?, &url)?);
        }
        Ok(self.socket.as_mut().expect("socket just set"))
    }

    fn targets(&self) -> Result<Vec<TargetInfo>> {
        let body = http_get(self.port()?, "/json/list")?;
        serde_json::from_str(&body).map_err(|e| LegatoError::parse(format!("/json/list: {e}")))
    }

    fn browser_call(&mut self, method: &str) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        let result = {
            let socket = self.browser_socket()?;
            cdp_call(socket, id, method)
        };
        if result.as_ref().is_err_and(|e| e.kind != legato_model::ErrorKind::Unsupported) {
            // Reconnect on the next poll.
            self.socket = None;
        }
        result
    }

    /// Closes the browser (CDP `Browser.close`, then kills the child if needed)
    /// and deletes the temporary profile. Idempotent.
    pub fn shutdown(&mut self) {
        if let Some(mut socket) = self.socket.take() {
            let id = self.next_id;
            self.next_id += 1;
            let _ = socket.send(Message::text(json!({ "id": id, "method": "Browser.close" }).to_string()));
            let _ = socket.flush();
        }
        if let Some(mut child) = self.child.take() {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
                    _ => {
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                }
            }
        }
        remove_dir_with_retries(&self.profile_dir, 15);
    }
}

impl Drop for BrowserSession {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl CdpSource for BrowserSession {
    fn cookies(&mut self) -> Result<Vec<CdpCookie>> {
        match self.browser_call("Storage.getCookies") {
            Ok(v) => parse_cookies_result(&v),
            Err(e) => {
                tracing::debug!("Storage.getCookies failed ({e}); trying Network.getAllCookies");
                let target = self
                    .targets()?
                    .into_iter()
                    .find(|t| t.kind == "page" && t.web_socket_debugger_url.is_some())
                    .ok_or_else(|| LegatoError::network("no page target to read cookies from"))?;
                let url = target.web_socket_debugger_url.unwrap_or_default();
                let mut socket = ws_connect(self.port()?, &url)?;
                let v = cdp_call(&mut socket, 1, "Network.getAllCookies");
                let _ = socket.close(None);
                parse_cookies_result(&v?)
            }
        }
    }

    fn page_urls(&mut self) -> Result<Vec<String>> {
        Ok(self.targets()?.into_iter().filter(|t| t.kind == "page").map(|t| t.url).collect())
    }

    fn alive(&mut self) -> bool {
        self.child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)))
    }
}

/// Opens a WebSocket to a `ws://127.0.0.1:<port>/...` DevTools URL.
fn ws_connect(port: u16, url: &str) -> Result<Socket> {
    // Only ever talk to our own loopback endpoint, whatever the URL says.
    let path = url
        .strip_prefix("ws://")
        .and_then(|rest| rest.find('/').map(|i| &rest[i..]))
        .ok_or_else(|| LegatoError::parse(format!("unexpected DevTools URL {url}")))?;
    let url = format!("ws://127.0.0.1:{port}{path}");
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let stream = TcpStream::connect_timeout(&addr, IO_TIMEOUT).map_err(|e| LegatoError::network(format!("DevTools: {e}")))?;
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let (socket, _) =
        tungstenite::client::client(url.as_str(), stream).map_err(|e| LegatoError::network(format!("DevTools WebSocket: {e}")))?;
    Ok(socket)
}

/// Sends a CDP command and waits for its response (events are skipped).
fn cdp_call(socket: &mut Socket, id: u64, method: &str) -> Result<Value> {
    socket
        .send(Message::text(json!({ "id": id, "method": method }).to_string()))
        .map_err(|e| LegatoError::network(format!("CDP {method}: {e}")))?;
    let deadline = Instant::now() + IO_TIMEOUT * 2;
    loop {
        if Instant::now() >= deadline {
            return Err(LegatoError::network(format!("CDP {method}: no response")));
        }
        let msg = socket.read().map_err(|e| LegatoError::network(format!("CDP {method}: {e}")))?;
        let Message::Text(text) = msg else { continue };
        let v: Value = match serde_json::from_str(text.as_str()) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if v.get("id").and_then(Value::as_u64) != Some(id) {
            continue;
        }
        return cdp_result(v, method);
    }
}

/// Extracts `result` from a CDP response (`error` maps to `Unsupported` for
/// unknown methods, `Network` otherwise).
pub fn cdp_result(v: Value, method: &str) -> Result<Value> {
    if let Some(err) = v.get("error") {
        let message = err.get("message").and_then(Value::as_str).unwrap_or("error");
        let code = err.get("code").and_then(Value::as_i64).unwrap_or(0);
        return Err(if code == -32601 {
            LegatoError::unsupported(format!("CDP {method}: {message}"))
        } else {
            LegatoError::network(format!("CDP {method}: {message}"))
        });
    }
    Ok(v.get("result").cloned().unwrap_or(Value::Null))
}

/// `{"cookies": [...]}` of `Storage.getCookies` / `Network.getAllCookies`.
pub fn parse_cookies_result(result: &Value) -> Result<Vec<CdpCookie>> {
    let list = result.get("cookies").cloned().ok_or_else(|| LegatoError::parse("CDP response without cookies"))?;
    serde_json::from_value(list).map_err(|e| LegatoError::parse(format!("CDP cookies: {e}")))
}

/// Deletes `dir`, retrying while the browser still holds files open. Failures are ignored.
pub fn remove_dir_with_retries(dir: &Path, attempts: u32) {
    for i in 0..attempts.max(1) {
        match std::fs::remove_dir_all(dir) {
            Ok(()) => return,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) => {
                if i + 1 == attempts.max(1) {
                    tracing::debug!("cannot delete {}: {e}", dir.display());
                } else {
                    std::thread::sleep(Duration::from_millis(400));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::collections::HashMap;

    fn cookie(name: &str, value: &str, domain: &str) -> CdpCookie {
        CdpCookie { name: name.into(), value: value.into(), domain: domain.into(), path: "/".into() }
    }

    #[test]
    fn discovery_order_and_paths() {
        let env: HashMap<&str, &str> = [
            ("ProgramFiles", r"C:\PF"),
            ("ProgramFiles(x86)", r"C:\PF86"),
            ("LOCALAPPDATA", r"C:\Users\u\AppData\Local"),
        ]
        .into();
        let get = |k: &str| env.get(k).map(|v| (*v).to_owned());
        let c = browser_candidates(get);
        let names: Vec<_> = c.iter().map(|b| b.name).collect();
        assert_eq!(names.iter().filter(|n| **n == "Microsoft Edge").count(), 2);
        assert_eq!(c[0].path, join_rel(r"C:\PF86", "Microsoft/Edge/Application/msedge.exe"));
        assert_eq!(c[1].path, join_rel(r"C:\PF", "Microsoft/Edge/Application/msedge.exe"));
        assert_eq!(c[2].name, "Google Chrome");
        assert!(c.iter().any(|b| b.path == join_rel(r"C:\Users\u\AppData\Local", "Google/Chrome/Application/chrome.exe")));
        assert_eq!(c.last().unwrap().name, "Brave");

        // Only Chrome (per-user install) exists.
        let local_chrome = join_rel(r"C:\Users\u\AppData\Local", "Google/Chrome/Application/chrome.exe");
        let found = find_browser_with(get, |p| p == local_chrome).unwrap();
        assert_eq!(found.name, "Google Chrome");
        // Edge wins over Chrome.
        let found = find_browser_with(get, |p| p.to_string_lossy().contains("msedge") || p.to_string_lossy().contains("chrome")).unwrap();
        assert_eq!(found.name, "Microsoft Edge");
        assert!(find_browser_with(get, |_| false).is_none());

        // Defaults without environment, and no duplicate paths when both roots are equal.
        let d = browser_candidates(|_| None);
        assert_eq!(d[0].path, join_rel(r"C:\Program Files (x86)", "Microsoft/Edge/Application/msedge.exe"));
        let same = browser_candidates(|k| (k != "LOCALAPPDATA").then(|| r"C:\X".to_owned()));
        assert_eq!(same.len(), 3);
    }

    #[test]
    fn launch_arguments() {
        let args = launch_args(Path::new(r"C:\data\login-profile"));
        assert!(args.contains(&r"--user-data-dir=C:\data\login-profile".to_owned()));
        assert!(args.contains(&"--remote-debugging-port=0".to_owned()));
        assert!(args.iter().any(|a| a.starts_with("--app=https://accounts.google.com/ServiceLogin")));
        assert!(!args.iter().any(|a| a.contains("enable-automation")));
    }

    #[test]
    fn devtools_active_port_parsing() {
        let p = parse_devtools_active_port("51234\n/devtools/browser/abc-123\n").unwrap();
        assert_eq!(p, DevToolsPort { port: 51234, browser_path: Some("/devtools/browser/abc-123".into()) });
        assert_eq!(parse_devtools_active_port("9222\r\n").unwrap().browser_path, None);
        assert!(parse_devtools_active_port("").is_none());
        assert!(parse_devtools_active_port("0\n/x").is_none());
        assert!(parse_devtools_active_port("abc\n").is_none());
        assert!(parse_devtools_active_port("70000\n").is_none());
    }

    #[test]
    fn http_response_parsing() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}trailing";
        assert!(response_complete(raw));
        assert_eq!(parse_http_response(raw).unwrap(), "{}");
        assert!(!response_complete(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n{}"));
        assert!(parse_http_response(b"HTTP/1.1 404 Not Found\r\n\r\n").is_err());
        assert!(parse_http_response(b"HTTP/1.1 200").is_err());
        let v: VersionInfo = serde_json::from_str(
            r#"{"Browser":"Edg/131.0","User-Agent":"Mozilla/5.0 Edg/131","webSocketDebuggerUrl":"ws://127.0.0.1:1/devtools/browser/x"}"#,
        )
        .unwrap();
        assert_eq!(v.user_agent.as_deref(), Some("Mozilla/5.0 Edg/131"));
        let t: Vec<TargetInfo> = serde_json::from_str(r#"[{"type":"page","url":"https://music.youtube.com/","id":"1"}]"#).unwrap();
        assert_eq!(t[0].kind, "page");
    }

    #[test]
    fn cookie_filtering_and_header() {
        let all = vec![
            cookie("SID", "g", ".google.com"),
            cookie("SAPISID", "s1", ".youtube.com"),
            cookie("HSID", "h", ".youtube.com"),
            cookie("PREF", "domain", ".youtube.com"),
            cookie("PREF", "host", "music.youtube.com"),
            cookie("X", "evil", ".notyoutube.com"),
            cookie("Y", "other", "studio.youtube.com"),
            cookie("__Secure-3PAPISID", "s3", ".youtube.com"),
        ];
        assert!(is_youtube_domain(".youtube.com") && is_youtube_domain("music.youtube.com"));
        assert!(!is_youtube_domain("notyoutube.com") && !is_youtube_domain(".google.com"));
        let h = cookie_header(&all);
        assert!(h.starts_with("PREF=host; "), "host cookie first: {h}");
        assert!(h.contains("SAPISID=s1") && h.contains("HSID=h") && h.contains("__Secure-3PAPISID=s3"));
        assert!(!h.contains("PREF=domain") && !h.contains("SID=g") && !h.contains("evil") && !h.contains("other"));
        assert!(has_session_cookie(&all));
        assert!(!has_session_cookie(&[cookie("SAPISID", "x", ".google.com")]));
        assert!(!has_session_cookie(&[cookie("SAPISID", " ", ".youtube.com")]));
        assert!(has_session_cookie(&[cookie("__Secure-3PAPISID", "x", ".youtube.com")]));
        // The header is accepted by the regular browser-credentials path.
        assert!(crate::auth::BrowserCredentials::from_cookie(h).is_ok());
        assert!(!format!("{:?}", all[1]).contains("s1"));
    }

    #[test]
    fn cdp_responses() {
        let v = cdp_result(json!({"id":1,"result":{"cookies":[{"name":"a","value":"b","domain":".youtube.com","path":"/","httpOnly":true}]}}), "m").unwrap();
        let c = parse_cookies_result(&v).unwrap();
        assert_eq!(c[0].name, "a");
        let e = cdp_result(json!({"id":1,"error":{"code":-32601,"message":"not found"}}), "m").unwrap_err();
        assert_eq!(e.kind, legato_model::ErrorKind::Unsupported);
        assert!(parse_cookies_result(&json!({})).is_err());
        assert!(is_music_url("https://music.youtube.com/") && is_music_url("https://music.youtube.com"));
        assert!(!is_music_url("https://music.youtube.com.evil/") && !is_music_url("https://accounts.google.com/"));
    }

    /// Scripted browser: one entry per poll.
    struct FakeCdp {
        polls: Vec<Result<(Vec<CdpCookie>, Vec<String>)>>,
        index: usize,
        alive_for: usize,
    }

    impl CdpSource for FakeCdp {
        fn cookies(&mut self) -> Result<Vec<CdpCookie>> {
            let i = self.index.min(self.polls.len() - 1);
            self.index += 1;
            self.polls[i].clone().map(|(c, _)| c)
        }
        fn page_urls(&mut self) -> Result<Vec<String>> {
            let i = (self.index - 1).min(self.polls.len() - 1);
            self.polls[i].clone().map(|(_, u)| u)
        }
        fn alive(&mut self) -> bool {
            self.index < self.alive_for
        }
    }

    fn run(fake: &mut FakeCdp, cancel_after: Option<usize>, timing: WatchTiming) -> (Result<FlowEnd>, usize) {
        let t0 = Instant::now();
        let elapsed = Cell::new(Duration::ZERO);
        let sleeps = Cell::new(0usize);
        let cancel = AtomicBool::new(false);
        let now = || t0 + elapsed.get();
        let mut sleep = |d: Duration| {
            elapsed.set(elapsed.get() + d);
            sleeps.set(sleeps.get() + 1);
            if cancel_after.is_some_and(|n| sleeps.get() >= n) {
                cancel.store(true, Ordering::SeqCst);
            }
        };
        let r = watch(fake, &cancel, timing, &now, &mut sleep);
        (r, sleeps.get())
    }

    fn timing() -> WatchTiming {
        WatchTiming { poll: Duration::from_millis(1500), timeout: Duration::from_secs(600), settle: Duration::from_secs(3) }
    }

    #[test]
    fn state_machine_signs_in_after_settling() {
        let login = vec!["https://accounts.google.com/ServiceLogin".to_owned()];
        let music = vec!["https://music.youtube.com/".to_owned()];
        let session = vec![cookie("SAPISID", "abc", ".youtube.com"), cookie("HSID", "h", ".youtube.com")];
        let mut more = session.clone();
        more.push(cookie("LOGIN_INFO", "late", ".youtube.com"));
        let mut fake = FakeCdp {
            polls: vec![
                Err(LegatoError::network("not ready")),
                Ok((vec![], login.clone())),
                // Cookie set but still on the Google page: not done.
                Ok((session.clone(), login)),
                Ok((session.clone(), music.clone())),
                Ok((session, music.clone())),
                Ok((more, music)),
            ],
            index: 0,
            alive_for: usize::MAX,
        };
        let (r, sleeps) = run(&mut fake, None, timing());
        match r.unwrap() {
            FlowEnd::SignedIn { cookie } => {
                assert!(cookie.contains("SAPISID=abc"));
                assert!(cookie.contains("LOGIN_INFO=late"), "cookies set during the settle time are included");
            }
            other => panic!("unexpected {other:?}"),
        }
        // Settling started at poll 4 (t = 4.5 s), ready at poll 6 (t = 7.5 s >= 4.5 + 3).
        assert_eq!(sleeps, 5);
    }

    #[test]
    fn state_machine_cancel_close_timeout() {
        let waiting = || FakeCdp { polls: vec![Ok((vec![], vec![]))], index: 0, alive_for: usize::MAX };
        let (r, _) = run(&mut waiting(), Some(2), timing());
        assert_eq!(r.unwrap(), FlowEnd::Cancelled);

        let mut closed = FakeCdp { polls: vec![Ok((vec![], vec![]))], index: 0, alive_for: 3 };
        assert_eq!(run(&mut closed, None, timing()).0.unwrap(), FlowEnd::BrowserClosed);

        let short = WatchTiming { timeout: Duration::from_secs(10), ..timing() };
        let (r, sleeps) = run(&mut waiting(), None, short);
        assert_eq!(r.unwrap(), FlowEnd::TimedOut);
        assert_eq!(sleeps, 7, "10 s / 1.5 s polls");

        // Persistent errors after a successful poll end the flow with an error.
        let mut broken = FakeCdp { polls: vec![Ok((vec![], vec![])), Err(LegatoError::network("gone"))], index: 0, alive_for: usize::MAX };
        assert_eq!(run(&mut broken, None, timing()).0.unwrap_err().kind, legato_model::ErrorKind::Network);

        // Losing the session cookie resets the settle timer.
        let mut w = LoginWatcher::new(Duration::from_secs(3));
        let t = Instant::now();
        let s = [cookie("SAPISID", "a", ".youtube.com")];
        let m = ["https://music.youtube.com/".to_owned()];
        assert_eq!(w.observe(&s, &m, t), Step::Settling);
        assert_eq!(w.observe(&[], &m, t + Duration::from_secs(2)), Step::Waiting);
        assert_eq!(w.observe(&s, &m, t + Duration::from_secs(4)), Step::Settling);
        assert!(matches!(w.observe(&s, &m, t + Duration::from_secs(7)), Step::Ready(_)));
    }
}
