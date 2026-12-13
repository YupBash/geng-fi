//! One-click browser sign-in.
//!
//! Google refuses to sign in a browser that exposes a DevTools endpoint, so the
//! flow runs in two phases on a profile of its own (kept between sign-ins, so
//! signing in again is usually one click: the window opens already signed in,
//! reaches YouTube Music and closes by itself; reset when the browser changes
//! and deleted at sign-out):
//!
//! 1. **Sign-in**: an installed Chromium browser (the user's default one when it
//!    is Chromium-based) is started as a normal window on the Google sign-in
//!    page, *without* any remote-debugging or automation flag. The user signs in
//!    and closes the window (or clicks "Done", which posts `WM_CLOSE` to the
//!    browser's windows on Windows, and asks the browser to quit with
//!    `SIGTERM` on macOS and Linux, where closing the window doesn't quit it).
//!    The phase ends once no process holds the profile (`<profile>/lockfile`,
//!    or the `SingletonLock` of a running process), which also covers
//!    browsers that hand the launch off to another process.
//! 2. **Harvest**: the same executable is relaunched headless on that profile
//!    with a loopback DevTools endpoint (`--remote-debugging-port=0`, port read
//!    from `<profile>/DevToolsActivePort`); the YouTube cookies are read with
//!    `Storage.getCookies` (fallback `Network.getAllCookies`), the browser is
//!    closed.
//!
//! Nothing here ever reads the user's regular browser profile.

use gengfi_model::{GengfiError, Result};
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
    "https://accounts.google.com/ServiceLogin?service=youtube&continue=https%3A%2F%2Fmusic.youtube.com%2F";
/// Sign-in profile directory name (under the data directory).
pub const PROFILE_DIR_NAME: &str = "login-profile";
/// File in the sign-in profile naming the browser that made it.
const PROFILE_BROWSER_FILE: &str = "geng-fi-browser.txt";

/// Makes `profile_dir` ready for `browser`: a profile left by the same browser
/// is kept (it still holds the Google sign-in), any other one is replaced.
pub fn prepare_profile(profile_dir: &Path, browser: &str) -> std::io::Result<()> {
    let marker = profile_dir.join(PROFILE_BROWSER_FILE);
    let same = std::fs::read_to_string(&marker).is_ok_and(|b| b.trim() == browser);
    if !same {
        remove_dir_with_retries(profile_dir, 3);
    }
    std::fs::create_dir_all(profile_dir)?;
    if !same {
        std::fs::write(&marker, browser)?;
    }
    Ok(())
}
/// Interval between two checks of the sign-in window.
pub const POLL_INTERVAL: Duration = Duration::from_millis(500);
/// The whole flow gives up after this long.
pub const LOGIN_TIMEOUT: Duration = Duration::from_secs(600);
/// A launched process exiting sooner than this handed the window off to another process.
pub const HANDOFF_WINDOW: Duration = Duration::from_secs(3);
/// After such a hand-off, how long the profile lock may take to appear.
pub const LOCK_GRACE: Duration = Duration::from_secs(5);
/// How long the browser may take to exit after `WM_CLOSE` before it is killed.
pub const CLOSE_WAIT: Duration = Duration::from_secs(10);
/// Pause between the sign-in window closing and the headless relaunch.
pub const SETTLE_TIME: Duration = Duration::from_secs(1);
/// How long the headless browser may take to write `DevToolsActivePort`.
const PORT_FILE_TIMEOUT: Duration = Duration::from_secs(45);
/// Socket timeout of a single CDP / HTTP exchange.
const IO_TIMEOUT: Duration = Duration::from_secs(5);
/// Largest DevTools HTTP response accepted.
const MAX_HTTP_RESPONSE: usize = 4 * 1024 * 1024;
/// Shown when the harvested profile holds no YouTube session.
pub const NO_SESSION_MESSAGE: &str = "You did not finish signing in (no YouTube session found). \
     Try again and wait until YouTube Music has loaded before closing the window.";

// ---------------------------------------------------------------------------
// Browser discovery
// ---------------------------------------------------------------------------

/// A Chromium browser executable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowserExe {
    /// Display name (`Microsoft Edge`, `Google Chrome`, `Brave`, ...).
    pub name: &'static str,
    pub path: PathBuf,
}

fn join_rel(base: &str, rel: &str) -> PathBuf {
    rel.split('/').fold(PathBuf::from(base), |p, c| p.join(c))
}

/// Candidate executables in preference order (Edge, Chrome, Brave, Vivaldi,
/// Opera, Opera GX, Chromium). `env` reads an environment variable
/// (`ProgramFiles`, `ProgramFiles(x86)`, `LOCALAPPDATA`).
pub fn browser_candidates(env: impl Fn(&str) -> Option<String>) -> Vec<BrowserExe> {
    let pf = env("ProgramFiles").unwrap_or_else(|| r"C:\Program Files".to_owned());
    let pf86 = env("ProgramFiles(x86)").unwrap_or_else(|| r"C:\Program Files (x86)".to_owned());
    let local = env("LOCALAPPDATA");
    let (pf, pf86) = (Some(pf.as_str()), Some(pf86.as_str()));
    let local = local.as_deref();
    let table: [(&'static str, [Option<&str>; 3], &str); 7] = [
        ("Microsoft Edge", [pf86, pf, None], "Microsoft/Edge/Application/msedge.exe"),
        ("Google Chrome", [pf, pf86, local], "Google/Chrome/Application/chrome.exe"),
        ("Brave", [pf, pf86, local], "BraveSoftware/Brave-Browser/Application/brave.exe"),
        ("Vivaldi", [local, pf, pf86], "Vivaldi/Application/vivaldi.exe"),
        ("Opera", [local, None, None], "Programs/Opera/opera.exe"),
        ("Opera GX", [local, None, None], "Programs/Opera GX/opera.exe"),
        ("Chromium", [local, pf, pf86], "Chromium/Application/chrome.exe"),
    ];
    let mut out: Vec<BrowserExe> = Vec::new();
    for (name, roots, rel) in table {
        for root in roots.into_iter().flatten() {
            let path = join_rel(root, rel);
            if !out.iter().any(|b| b.path == path) {
                out.push(BrowserExe { name, path });
            }
        }
    }
    out
}

/// Display name of the Chromium browser registered under `prog_id` (the
/// `UserChoice` of the `https` association), `None` for other browsers.
pub fn browser_name_for_prog_id(prog_id: &str) -> Option<&'static str> {
    let id = prog_id.trim().to_ascii_lowercase();
    const TABLE: &[(&str, &str)] = &[
        ("msedge", "Microsoft Edge"),
        ("chromehtml", "Google Chrome"),
        ("chromebhtml", "Google Chrome"),
        ("chromedhtml", "Google Chrome"),
        ("chromesshtm", "Google Chrome"),
        ("brave", "Brave"),
        ("vivaldi", "Vivaldi"),
        ("operagx", "Opera GX"),
        ("opera gx", "Opera GX"),
        ("opera", "Opera"),
        ("chromium", "Chromium"),
    ];
    TABLE.iter().find(|(prefix, _)| id.starts_with(prefix)).map(|(_, name)| *name)
}

/// Expands `%VAR%` references (`REG_EXPAND_SZ` values); unknown ones are kept.
fn expand_env(s: &str, env: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('%') {
            Some(j) if j > 0 => {
                let name = &after[..j];
                match env(name) {
                    Some(v) => out.push_str(&v),
                    None => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[j + 1..];
            }
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Executable of a `shell\open\command` value (`"C:\...\brave.exe" --single-argument %1`).
pub fn parse_open_command(command: &str, env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let command = expand_env(command.trim(), env);
    let exe = if let Some(quoted) = command.strip_prefix('"') {
        quoted.split('"').next()?.to_owned()
    } else {
        let lower = command.to_ascii_lowercase();
        let end = lower.find(".exe").map(|i| i + 4).unwrap_or_else(|| command.find(' ').unwrap_or(command.len()));
        command[..end].to_owned()
    };
    let exe = exe.trim();
    (!exe.is_empty() && exe.to_ascii_lowercase().ends_with(".exe")).then(|| PathBuf::from(exe))
}

/// Picks the browser: the default one (`default_prog_id`, resolved with
/// `open_command`) when it is Chromium-based and installed, else the first
/// installed candidate (preferring the default browser's family).
pub fn choose_browser(
    default_prog_id: Option<&str>,
    open_command: &dyn Fn(&str) -> Option<String>,
    env: &dyn Fn(&str) -> Option<String>,
    exists: &dyn Fn(&Path) -> bool,
) -> Option<BrowserExe> {
    let candidates = browser_candidates(env);
    if let Some(prog_id) = default_prog_id
        && let Some(name) = browser_name_for_prog_id(prog_id)
    {
        let registered = open_command(prog_id).and_then(|c| parse_open_command(&c, env)).filter(|p| exists(p));
        if let Some(path) = registered {
            return Some(BrowserExe { name, path });
        }
        if let Some(b) = candidates.iter().find(|b| b.name == name && exists(&b.path)) {
            return Some(b.clone());
        }
    }
    candidates.into_iter().find(|b| exists(&b.path))
}

/// The installed browser to use, if any.
#[cfg(windows)]
pub fn find_browser() -> Option<BrowserExe> {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
    let prog_id = registry::default_https_prog_id();
    tracing::debug!(prog_id = ?prog_id, "default browser");
    choose_browser(prog_id.as_deref(), &registry::open_command, &env, &|p: &Path| p.is_file())
}

/// The installed browser to use, if any: the first of
/// [`unix_browser_candidates`] that is there.
#[cfg(not(windows))]
pub fn find_browser() -> Option<BrowserExe> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let path = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect::<Vec<_>>()).unwrap_or_default();
    unix_browser_candidates(cfg!(target_os = "macos"), home.as_deref(), &path).into_iter().find(|b| b.path.is_file())
}

/// macOS and Linux candidates, in preference order (Chrome, Edge, Brave,
/// Vivaldi, Opera, Chromium). On macOS, the executable inside each app in
/// `/Applications` and `~/Applications`; on Linux, each launcher name in the
/// `path` folders (`PATH`), then `/snap/bin`.
pub fn unix_browser_candidates(macos: bool, home: Option<&Path>, path: &[PathBuf]) -> Vec<BrowserExe> {
    let mut out: Vec<BrowserExe> = Vec::new();
    let mut add = |name: &'static str, path: PathBuf| {
        if !out.iter().any(|b| b.path == path) {
            out.push(BrowserExe { name, path });
        }
    };
    if macos {
        const APPS: [(&str, &str); 6] = [
            ("Google Chrome", "Google Chrome.app/Contents/MacOS/Google Chrome"),
            ("Microsoft Edge", "Microsoft Edge.app/Contents/MacOS/Microsoft Edge"),
            ("Brave", "Brave Browser.app/Contents/MacOS/Brave Browser"),
            ("Vivaldi", "Vivaldi.app/Contents/MacOS/Vivaldi"),
            ("Opera", "Opera.app/Contents/MacOS/Opera"),
            ("Chromium", "Chromium.app/Contents/MacOS/Chromium"),
        ];
        let roots: Vec<PathBuf> =
            std::iter::once(PathBuf::from("/Applications")).chain(home.map(|h| h.join("Applications"))).collect();
        for (name, rel) in APPS {
            for root in &roots {
                add(name, join_rel(&root.to_string_lossy(), rel));
            }
        }
    } else {
        const LAUNCHERS: [(&str, &str); 9] = [
            ("Google Chrome", "google-chrome"),
            ("Google Chrome", "google-chrome-stable"),
            ("Microsoft Edge", "microsoft-edge"),
            ("Microsoft Edge", "microsoft-edge-stable"),
            ("Brave", "brave-browser"),
            ("Vivaldi", "vivaldi"),
            ("Opera", "opera"),
            ("Chromium", "chromium"),
            ("Chromium", "chromium-browser"),
        ];
        let dirs: Vec<PathBuf> = path.iter().cloned().chain(std::iter::once(PathBuf::from("/snap/bin"))).collect();
        for (name, exe) in LAUNCHERS {
            for dir in &dirs {
                add(name, dir.join(exe));
            }
        }
    }
    out
}

/// Keeps the Google session of the sign-in window from being bound to that
/// browser's device key (Device Bound Session Credentials): a bound session
/// needs the browser to renew it, and Geng-fi uses it after the browser is
/// closed. Unknown feature names are ignored by older browsers.
const UNBOUND_SESSION: &str = "--disable-features=EnableBoundSessionCredentials,DeviceBoundSessions";

/// Arguments of the interactive sign-in window: a normal window, no DevTools
/// endpoint, no automation switch.
pub fn sign_in_args(profile_dir: &Path) -> Vec<String> {
    vec![
        format!("--user-data-dir={}", profile_dir.display()),
        "--no-first-run".to_owned(),
        "--no-default-browser-check".to_owned(),
        UNBOUND_SESSION.to_owned(),
        "--new-window".to_owned(),
        LOGIN_URL.to_owned(),
    ]
}

/// Arguments of the headless relaunch that reads the cookies.
pub fn harvest_args(profile_dir: &Path) -> Vec<String> {
    vec![
        format!("--user-data-dir={}", profile_dir.display()),
        "--headless=new".to_owned(),
        "--remote-debugging-port=0".to_owned(),
        "--no-first-run".to_owned(),
        "--no-default-browser-check".to_owned(),
        UNBOUND_SESSION.to_owned(),
        "about:blank".to_owned(),
    ]
}

/// The headless browser's User-Agent as the visible one would send it.
pub fn normalize_user_agent(ua: &str) -> String {
    ua.replace("HeadlessChrome", "Chrome")
}

#[cfg(windows)]
mod registry {
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CLASSES_ROOT, HKEY_CURRENT_USER, KEY_READ, REG_EXPAND_SZ, REG_SZ, RegCloseKey, RegOpenKeyExW,
        RegQueryValueExW,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// A `REG_SZ` / `REG_EXPAND_SZ` value (`None` name = the default value).
    fn read_string(root: HKEY, subkey: &str, value: Option<&str>) -> Option<String> {
        let subkey = wide(subkey);
        let value = value.map(wide);
        let value_ptr = value.as_ref().map_or(std::ptr::null(), |v| v.as_ptr());
        let mut key: HKEY = std::ptr::null_mut();
        // SAFETY: `subkey` is NUL-terminated and `key` is a valid out pointer.
        if unsafe { RegOpenKeyExW(root, subkey.as_ptr(), 0, KEY_READ, &mut key) } != 0 {
            return None;
        }
        let mut kind = 0u32;
        let mut size = 0u32;
        // SAFETY: `key` is open; a null data pointer asks for the size only.
        let ok =
            unsafe { RegQueryValueExW(key, value_ptr, std::ptr::null(), &mut kind, std::ptr::null_mut(), &mut size) }
                == 0;
        let result = (ok && (kind == REG_SZ || kind == REG_EXPAND_SZ) && size > 0 && size < 64 * 1024).then(|| {
            let mut buf = vec![0u16; (size as usize).div_ceil(2)];
            let mut bytes = (buf.len() * 2) as u32;
            // SAFETY: `buf` is writable for `bytes` bytes.
            let rc = unsafe {
                RegQueryValueExW(key, value_ptr, std::ptr::null(), &mut kind, buf.as_mut_ptr().cast(), &mut bytes)
            };
            (rc == 0).then(|| {
                let len = (bytes as usize / 2).min(buf.len());
                let units = &buf[..len];
                let end = units.iter().position(|&c| c == 0).unwrap_or(units.len());
                String::from_utf16_lossy(&units[..end])
            })
        });
        // SAFETY: `key` was opened above.
        unsafe { RegCloseKey(key) };
        result.flatten().filter(|s| !s.trim().is_empty())
    }

    /// `ProgId` of the user's default `https` handler.
    pub fn default_https_prog_id() -> Option<String> {
        read_string(
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\https\UserChoice",
            Some("ProgId"),
        )
    }

    /// `HKCR\<prog_id>\shell\open\command` default value.
    pub fn open_command(prog_id: &str) -> Option<String> {
        if prog_id.contains(['\\', '/']) {
            return None;
        }
        read_string(HKEY_CLASSES_ROOT, &format!(r"{prog_id}\shell\open\command"), None)
    }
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
        .ok_or_else(|| GengfiError::parse("incomplete DevTools HTTP response"))?;
    let head = String::from_utf8_lossy(&raw[..split]);
    let status_line = head.lines().next().unwrap_or_default();
    let status = status_line.split_whitespace().nth(1).and_then(|s| s.parse::<u16>().ok()).unwrap_or(0);
    if status != 200 {
        return Err(GengfiError::http(status, "DevTools endpoint"));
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
    let mut stream =
        TcpStream::connect_timeout(&addr, IO_TIMEOUT).map_err(|e| GengfiError::network(format!("DevTools: {e}")))?;
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let request = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).map_err(|e| GengfiError::network(format!("DevTools: {e}")))?;
    let mut raw = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                if raw.len() > MAX_HTTP_RESPONSE {
                    return Err(GengfiError::parse("DevTools response too large"));
                }
                if response_complete(&raw) {
                    break;
                }
            }
            Err(e) if raw.is_empty() => return Err(GengfiError::network(format!("DevTools: {e}"))),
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

// ---------------------------------------------------------------------------
// Flow
// ---------------------------------------------------------------------------

/// Cookies and User-Agent read in the harvest phase.
#[derive(Clone, Debug, Default)]
pub struct Harvest {
    pub cookies: Vec<CdpCookie>,
    pub user_agent: Option<String>,
}

/// The sign-in browser as the flow sees it (the real one, or a fake in tests).
pub trait SignInBrowser {
    /// `true` while the launched sign-in process runs.
    fn child_alive(&mut self) -> bool;
    /// `true` while some process holds the sign-in profile.
    fn profile_in_use(&mut self) -> bool;
    /// Asks the sign-in window(s) to close; `false` when none could be found.
    fn request_close(&mut self) -> bool;
    /// Kills the launched sign-in process (last resort).
    fn kill(&mut self);
    /// Phase 2: relaunches headless on the profile and reads the cookies.
    fn harvest(&mut self, cancel: &AtomicBool) -> Result<Harvest>;
    /// Titles of the sign-in process's visible windows (used to notice that
    /// YouTube Music has loaded, i.e. the user is signed in).
    fn window_titles(&mut self) -> Vec<String> {
        Vec::new()
    }
}

/// How long YouTube Music must stay loaded before the window is closed
/// automatically (lets the session cookies settle).
pub const AUTO_FINISH_DELAY: Duration = Duration::from_secs(4);

/// `true` when a window title shows YouTube Music (not the Google sign-in pages).
pub fn is_music_title(title: &str) -> bool {
    let t = title.to_ascii_lowercase();
    t.contains("youtube music") && !["accounts", "compte", "sign in", "connexion"].iter().any(|w| t.contains(w))
}

/// Requests from the API to the running flow.
#[derive(Debug, Default)]
pub struct FlowControl {
    /// Stop now (closes the browser).
    pub cancel: AtomicBool,
    /// "Done": close the sign-in window and read the session.
    pub finish: AtomicBool,
}

/// Progress notifications of [`run_flow`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlowEvent {
    /// "Done" was handled; `posted` is `false` when no window could be closed.
    CloseRequested { posted: bool },
    /// YouTube Music loaded in the sign-in window: closing it automatically.
    AutoFinish,
    /// The sign-in window is gone; reading the session.
    Harvesting,
}

/// How the flow ended.
#[derive(Clone, PartialEq, Eq)]
pub enum FlowEnd {
    SignedIn {
        cookie: String,
        user_agent: Option<String>,
    },
    /// The profile holds no YouTube session (closed before signing in).
    NoSession,
    Cancelled,
    TimedOut,
    /// The browser exited right after starting and never used the profile.
    ClosedImmediately,
}

impl fmt::Debug for FlowEnd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FlowEnd::SignedIn { cookie, .. } => write!(f, "SignedIn(<redacted, {} bytes>)", cookie.len()),
            FlowEnd::NoSession => f.write_str("NoSession"),
            FlowEnd::Cancelled => f.write_str("Cancelled"),
            FlowEnd::TimedOut => f.write_str("TimedOut"),
            FlowEnd::ClosedImmediately => f.write_str("ClosedImmediately"),
        }
    }
}

/// Timing of the flow (overridable in tests).
#[derive(Clone, Copy, Debug)]
pub struct FlowTiming {
    pub poll: Duration,
    pub timeout: Duration,
    pub handoff: Duration,
    pub lock_grace: Duration,
    pub close_wait: Duration,
    pub settle: Duration,
}

impl Default for FlowTiming {
    fn default() -> Self {
        Self {
            poll: POLL_INTERVAL,
            timeout: LOGIN_TIMEOUT,
            handoff: HANDOFF_WINDOW,
            lock_grace: LOCK_GRACE,
            close_wait: CLOSE_WAIT,
            settle: SETTLE_TIME,
        }
    }
}

/// Closes the sign-in window and waits up to `timing.close_wait` before killing it.
fn close_browser(
    browser: &mut dyn SignInBrowser,
    timing: FlowTiming,
    now: &dyn Fn() -> Instant,
    sleep: &mut dyn FnMut(Duration),
) {
    if !browser.child_alive() {
        return;
    }
    browser.request_close();
    let start = now();
    while browser.child_alive() {
        if now().saturating_duration_since(start) >= timing.close_wait {
            browser.kill();
            return;
        }
        sleep(timing.poll);
    }
}

/// Runs both phases: waits until the sign-in window is closed (by the user or
/// through `ctl.finish`) and the profile released, then harvests the cookies.
/// `now` / `sleep` are injected for tests.
pub fn run_flow(
    browser: &mut dyn SignInBrowser,
    ctl: &FlowControl,
    timing: FlowTiming,
    now: &dyn Fn() -> Instant,
    sleep: &mut dyn FnMut(Duration),
    events: &mut dyn FnMut(FlowEvent),
) -> Result<FlowEnd> {
    let start = now();
    let mut exited_at: Option<Instant> = None;
    let mut ever_locked = false;
    let mut close_requested_at: Option<Instant> = None;
    let mut killed = false;
    let mut music_since: Option<Instant> = None;
    loop {
        if ctl.cancel.load(Ordering::SeqCst) {
            close_browser(browser, timing, now, sleep);
            return Ok(FlowEnd::Cancelled);
        }
        if now().saturating_duration_since(start) >= timing.timeout {
            close_browser(browser, timing, now, sleep);
            return Ok(FlowEnd::TimedOut);
        }
        if close_requested_at.is_none() && !ctl.finish.load(Ordering::SeqCst) {
            if browser.window_titles().iter().any(|t| is_music_title(t)) {
                let since = *music_since.get_or_insert_with(now);
                if now().saturating_duration_since(since) >= AUTO_FINISH_DELAY {
                    tracing::info!("YouTube Music loaded in the sign-in window; closing it");
                    events(FlowEvent::AutoFinish);
                    ctl.finish.store(true, Ordering::SeqCst);
                }
            } else {
                music_since = None;
            }
        }
        if close_requested_at.is_none() && ctl.finish.load(Ordering::SeqCst) {
            let posted = browser.child_alive() && browser.request_close();
            close_requested_at = Some(now());
            events(FlowEvent::CloseRequested { posted });
        }
        let alive = browser.child_alive();
        let locked = browser.profile_in_use();
        ever_locked |= locked;
        if alive {
            if let Some(at) = close_requested_at
                && !killed
                && now().saturating_duration_since(at) >= timing.close_wait
            {
                tracing::warn!("the sign-in browser ignored WM_CLOSE; killing it");
                browser.kill();
                killed = true;
            }
            sleep(timing.poll);
            continue;
        }
        let exited = *exited_at.get_or_insert_with(now);
        if locked {
            // Handed off to another process (or still shutting down).
            sleep(timing.poll);
            continue;
        }
        let handoff = exited.saturating_duration_since(start) < timing.handoff;
        if handoff && !ever_locked {
            if now().saturating_duration_since(exited) < timing.lock_grace {
                sleep(timing.poll);
                continue;
            }
            return Ok(FlowEnd::ClosedImmediately);
        }
        break;
    }
    events(FlowEvent::Harvesting);
    sleep(timing.settle);
    let harvest = browser.harvest(&ctl.cancel);
    if ctl.cancel.load(Ordering::SeqCst) {
        return Ok(FlowEnd::Cancelled);
    }
    let harvest = harvest?;
    if !has_session_cookie(&harvest.cookies) {
        return Ok(FlowEnd::NoSession);
    }
    Ok(FlowEnd::SignedIn {
        cookie: cookie_header(&harvest.cookies),
        user_agent: harvest.user_agent.as_deref().map(normalize_user_agent).filter(|u| !u.trim().is_empty()),
    })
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

/// `true` while a browser holds `<profile>/lockfile` (Chromium keeps it open
/// without write sharing and deletes it on exit).
#[cfg(windows)]
pub fn profile_locked(profile_dir: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    const SHARE_ALL: u32 = 0x1 | 0x2 | 0x4;
    const ERROR_ACCESS_DENIED: i32 = 5;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    match std::fs::OpenOptions::new().write(true).share_mode(SHARE_ALL).open(profile_dir.join("lockfile")) {
        Ok(_) => false,
        Err(e) => matches!(e.raw_os_error(), Some(ERROR_SHARING_VIOLATION | ERROR_ACCESS_DENIED)),
    }
}

/// `true` while a browser holds the profile. Chromium marks it with a
/// `SingletonLock` symlink to `<host>-<pid>`, which a browser that was asked
/// to quit (or killed) can leave behind: the lock only counts while that
/// process runs.
#[cfg(not(windows))]
pub fn profile_locked(profile_dir: &Path) -> bool {
    let Ok(target) = std::fs::read_link(profile_dir.join("SingletonLock")) else { return false };
    match lock_holder_pid(&target.to_string_lossy()) {
        Some(pid) => process_running(pid),
        // Not a lock this code understands: trust it.
        None => true,
    }
}

/// The process id in a `SingletonLock` target (`MacBook-Air.local-4321`).
pub fn lock_holder_pid(target: &str) -> Option<u32> {
    target.rsplit_once('-').and_then(|(_, pid)| pid.parse().ok()).filter(|&pid| pid > 0)
}

/// `true` while process `pid` runs (`kill -0`, which sends nothing).
#[cfg(not(windows))]
fn process_running(pid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Posts `WM_CLOSE` to the visible top-level windows of process `pid`; returns
/// how many were found.
#[cfg(windows)]
fn close_windows_of(pid: u32) -> usize {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
    };
    struct Search {
        pid: u32,
        found: usize,
    }
    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> windows_sys::core::BOOL {
        // SAFETY: `lparam` is the `&mut Search` passed to `EnumWindows` below,
        // alive for the whole (synchronous) enumeration.
        let search = unsafe { &mut *(lparam as *mut Search) };
        let mut owner = 0u32;
        // SAFETY: `hwnd` comes from the enumeration; `owner` is a valid out pointer.
        unsafe { GetWindowThreadProcessId(hwnd, &mut owner) };
        // SAFETY: plain window queries / an asynchronous message post.
        if owner == search.pid && unsafe { IsWindowVisible(hwnd) } != 0 {
            unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
            search.found += 1;
        }
        1
    }
    let mut search = Search { pid, found: 0 };
    // SAFETY: `visit` matches `WNDENUMPROC`; `search` outlives the call.
    unsafe { EnumWindows(Some(visit), &mut search as *mut Search as LPARAM) };
    search.found
}

/// Asks process `pid` to quit (`SIGTERM`): Chromium browsers close their
/// windows and write the session to the profile, like when the user quits
/// them. On macOS, closing the last window doesn't quit the browser, so this
/// is how "Done" ends the sign-in there.
#[cfg(not(windows))]
fn close_windows_of(pid: u32) -> usize {
    let sent = Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    usize::from(sent)
}

/// Titles of the visible top-level windows of process `pid`.
#[cfg(windows)]
fn window_titles_of(pid: u32) -> Vec<String> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
    };
    struct Search {
        pid: u32,
        titles: Vec<String>,
    }
    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> windows_sys::core::BOOL {
        // SAFETY: `lparam` is the `&mut Search` passed to `EnumWindows` below.
        let search = unsafe { &mut *(lparam as *mut Search) };
        let mut owner = 0u32;
        // SAFETY: `hwnd` comes from the enumeration; `owner` is a valid out pointer.
        unsafe { GetWindowThreadProcessId(hwnd, &mut owner) };
        // SAFETY: plain window queries into a local buffer of the given length.
        if owner == search.pid && unsafe { IsWindowVisible(hwnd) } != 0 && search.titles.len() < 16 {
            let mut buf = [0u16; 512];
            let n = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
            if n > 0 {
                search.titles.push(String::from_utf16_lossy(&buf[..n as usize]));
            }
        }
        1
    }
    let mut search = Search { pid, titles: Vec::new() };
    // SAFETY: `visit` matches `WNDENUMPROC`; `search` outlives the call.
    unsafe { EnumWindows(Some(visit), &mut search as *mut Search as LPARAM) };
    search.titles
}

/// macOS and Linux don't let another app read window titles without a
/// permission (macOS) or a display-specific tool (Linux): there, the user
/// clicks "Done" once YouTube Music shows.
#[cfg(not(windows))]
fn window_titles_of(_pid: u32) -> Vec<String> {
    Vec::new()
}

fn spawn_browser(exe: &BrowserExe, args: Vec<String>, hidden: bool) -> std::io::Result<Child> {
    let mut cmd = Command::new(&exe.path);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        if hidden {
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
    }
    #[cfg(not(windows))]
    let _ = hidden;
    cmd.spawn()
}

/// Waits up to `limit` for `child` to exit, then kills it.
fn reap(mut child: Child, limit: Duration) {
    let deadline = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
        }
    }
}

/// A launched sign-in browser and its sign-in profile. Dropping it stops
/// whatever is still running; the profile stays for the next sign-in.
pub struct BrowserSession {
    exe: BrowserExe,
    child: Option<Child>,
    profile_dir: PathBuf,
}

impl fmt::Debug for BrowserSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BrowserSession").field("browser", &self.exe.name).finish_non_exhaustive()
    }
}

impl BrowserSession {
    /// Starts the sign-in window of `exe` on the sign-in profile in
    /// `profile_dir` (see [`prepare_profile`]).
    /// Fails with `Unsupported` when the process cannot be started.
    pub fn launch(exe: &BrowserExe, profile_dir: &Path) -> Result<Self> {
        prepare_profile(profile_dir, exe.name)
            .map_err(|e| GengfiError::io(format!("cannot create {}: {e}", profile_dir.display())))?;
        let child = spawn_browser(exe, sign_in_args(profile_dir), false).map_err(|e| {
            GengfiError::unsupported(format!(
                "cannot start {} ({}): {e}. Use one of the manual sign-in methods instead.",
                exe.name,
                exe.path.display()
            ))
        })?;
        tracing::info!(browser = exe.name, pid = child.id(), "browser sign-in window launched");
        Ok(Self { exe: exe.clone(), child: Some(child), profile_dir: profile_dir.to_owned() })
    }

    /// Display name of the browser.
    pub fn browser_name(&self) -> &'static str {
        self.exe.name
    }

    /// Reads the cookies through the DevTools endpoint of a headless browser.
    fn read_session(&self, child: &mut Child, cancel: &AtomicBool) -> Result<(Harvest, Option<Socket>)> {
        let port_file = self.profile_dir.join("DevToolsActivePort");
        let started = Instant::now();
        let port = loop {
            if cancel.load(Ordering::SeqCst) {
                return Err(GengfiError::new(gengfi_model::ErrorKind::Cancelled, "sign-in cancelled"));
            }
            if !matches!(child.try_wait(), Ok(None)) {
                return Err(GengfiError::unsupported(format!(
                    "{} closed right after starting in the background (is it still running, or blocked by a policy?). \
                     Use one of the manual sign-in methods.",
                    self.exe.name
                )));
            }
            if let Some(p) = std::fs::read_to_string(&port_file).ok().as_deref().and_then(parse_devtools_active_port) {
                break p.port;
            }
            if started.elapsed() >= PORT_FILE_TIMEOUT {
                return Err(GengfiError::unsupported(format!(
                    "{} did not open its DevTools endpoint (remote debugging may be disabled by a policy). \
                     Use one of the manual sign-in methods.",
                    self.exe.name
                )));
            }
            sleep_cancellable(Duration::from_millis(200), cancel);
        };
        tracing::debug!(port, "headless DevTools endpoint ready");
        let body = http_get(port, "/json/version")?;
        let info: VersionInfo =
            serde_json::from_str(&body).map_err(|e| GengfiError::parse(format!("/json/version: {e}")))?;
        let user_agent = info.user_agent.filter(|u| !u.trim().is_empty());
        let url = info
            .web_socket_debugger_url
            .ok_or_else(|| GengfiError::parse("/json/version has no webSocketDebuggerUrl"))?;
        let mut socket = ws_connect(port, &url)?;
        let cookies = match cdp_call(&mut socket, 1, "Storage.getCookies").and_then(|v| parse_cookies_result(&v)) {
            Ok(c) => c,
            Err(e) => {
                tracing::debug!("Storage.getCookies failed ({e}); trying Network.getAllCookies");
                let body = http_get(port, "/json/list")?;
                let targets: Vec<TargetInfo> =
                    serde_json::from_str(&body).map_err(|e| GengfiError::parse(format!("/json/list: {e}")))?;
                let target = targets
                    .into_iter()
                    .find(|t| t.kind == "page" && t.web_socket_debugger_url.is_some())
                    .ok_or_else(|| GengfiError::network("no page target to read cookies from"))?;
                let mut page = ws_connect(port, &target.web_socket_debugger_url.unwrap_or_default())?;
                let v = cdp_call(&mut page, 1, "Network.getAllCookies");
                let _ = page.close(None);
                parse_cookies_result(&v?)?
            }
        };
        Ok((Harvest { cookies, user_agent }, Some(socket)))
    }
}

impl SignInBrowser for BrowserSession {
    fn window_titles(&mut self) -> Vec<String> {
        self.child.as_ref().map(|c| window_titles_of(c.id())).unwrap_or_default()
    }

    fn child_alive(&mut self) -> bool {
        self.child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)))
    }

    fn profile_in_use(&mut self) -> bool {
        profile_locked(&self.profile_dir)
    }

    fn request_close(&mut self) -> bool {
        let Some(child) = self.child.as_ref() else { return false };
        let found = close_windows_of(child.id());
        tracing::debug!(found, "posted WM_CLOSE to the sign-in windows");
        found > 0
    }

    fn kill(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn harvest(&mut self, cancel: &AtomicBool) -> Result<Harvest> {
        let _ = std::fs::remove_file(self.profile_dir.join("DevToolsActivePort"));
        let mut child = spawn_browser(&self.exe, harvest_args(&self.profile_dir), true)
            .map_err(|e| GengfiError::unsupported(format!("cannot restart {}: {e}", self.exe.name)))?;
        tracing::debug!(pid = child.id(), "headless browser started to read the session");
        let result = self.read_session(&mut child, cancel);
        let graceful = matches!(&result, Ok((_, Some(_))));
        let result = result.map(|(h, s)| {
            if let Some(mut s) = s {
                let _ = s.send(Message::text(json!({ "id": 2, "method": "Browser.close" }).to_string()));
                let _ = s.flush();
            }
            h
        });
        reap(child, if graceful { Duration::from_secs(5) } else { Duration::ZERO });
        result
    }
}

impl Drop for BrowserSession {
    fn drop(&mut self) {
        if let Some(child) = self.child.take() {
            reap(child, Duration::ZERO);
        }
    }
}

/// Opens a WebSocket to a `ws://127.0.0.1:<port>/...` DevTools URL.
fn ws_connect(port: u16, url: &str) -> Result<Socket> {
    // Only ever talk to our own loopback endpoint, whatever the URL says.
    let path = url
        .strip_prefix("ws://")
        .and_then(|rest| rest.find('/').map(|i| &rest[i..]))
        .ok_or_else(|| GengfiError::parse(format!("unexpected DevTools URL {url}")))?;
    let url = format!("ws://127.0.0.1:{port}{path}");
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let stream =
        TcpStream::connect_timeout(&addr, IO_TIMEOUT).map_err(|e| GengfiError::network(format!("DevTools: {e}")))?;
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let (socket, _) = tungstenite::client::client(url.as_str(), stream)
        .map_err(|e| GengfiError::network(format!("DevTools WebSocket: {e}")))?;
    Ok(socket)
}

/// Sends a CDP command and waits for its response (events are skipped).
fn cdp_call(socket: &mut Socket, id: u64, method: &str) -> Result<Value> {
    socket
        .send(Message::text(json!({ "id": id, "method": method }).to_string()))
        .map_err(|e| GengfiError::network(format!("CDP {method}: {e}")))?;
    let deadline = Instant::now() + IO_TIMEOUT * 2;
    loop {
        if Instant::now() >= deadline {
            return Err(GengfiError::network(format!("CDP {method}: no response")));
        }
        let msg = socket.read().map_err(|e| GengfiError::network(format!("CDP {method}: {e}")))?;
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
            GengfiError::unsupported(format!("CDP {method}: {message}"))
        } else {
            GengfiError::network(format!("CDP {method}: {message}"))
        });
    }
    Ok(v.get("result").cloned().unwrap_or(Value::Null))
}

/// `{"cookies": [...]}` of `Storage.getCookies` / `Network.getAllCookies`.
pub fn parse_cookies_result(result: &Value) -> Result<Vec<CdpCookie>> {
    let list = result.get("cookies").cloned().ok_or_else(|| GengfiError::parse("CDP response without cookies"))?;
    serde_json::from_value(list).map_err(|e| GengfiError::parse(format!("CDP cookies: {e}")))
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
mod profile_tests {
    use super::*;

    #[test]
    fn the_sign_in_profile_is_kept_for_the_same_browser_only() {
        let dir = std::env::temp_dir().join(format!("gengfi-profile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        prepare_profile(&dir, "Microsoft Edge").unwrap();
        std::fs::write(dir.join("Cookies"), "signed in").unwrap();
        prepare_profile(&dir, "Microsoft Edge").unwrap();
        assert!(dir.join("Cookies").exists(), "same browser: the sign-in is kept");
        prepare_profile(&dir, "Google Chrome").unwrap();
        assert!(!dir.join("Cookies").exists(), "another browser: a new profile");
        assert_eq!(std::fs::read_to_string(dir.join(PROFILE_BROWSER_FILE)).unwrap(), "Google Chrome");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;

    fn cookie(name: &str, value: &str, domain: &str) -> CdpCookie {
        CdpCookie { name: name.into(), value: value.into(), domain: domain.into(), path: "/".into() }
    }

    fn test_env() -> impl Fn(&str) -> Option<String> {
        let env: HashMap<&str, &str> = [
            ("ProgramFiles", r"C:\PF"),
            ("ProgramFiles(x86)", r"C:\PF86"),
            ("LOCALAPPDATA", r"C:\Users\u\AppData\Local"),
        ]
        .into();
        move |k: &str| env.get(k).map(|v| (*v).to_owned())
    }

    #[test]
    fn discovery_order_and_paths() {
        let get = test_env();
        let c = browser_candidates(&get);
        let names: Vec<_> = c.iter().map(|b| b.name).collect();
        assert_eq!(names.iter().filter(|n| **n == "Microsoft Edge").count(), 2);
        assert_eq!(c[0].path, join_rel(r"C:\PF86", "Microsoft/Edge/Application/msedge.exe"));
        assert_eq!(c[2].name, "Google Chrome");
        for n in ["Brave", "Vivaldi", "Opera", "Opera GX", "Chromium"] {
            assert!(names.contains(&n), "{n} missing");
        }
        let local = r"C:\Users\u\AppData\Local";
        assert!(c.iter().any(|b| b.path == join_rel(local, "BraveSoftware/Brave-Browser/Application/brave.exe")));
        assert!(c.iter().any(|b| b.path == join_rel(local, "Programs/Opera/opera.exe")));
        assert_eq!(c.last().unwrap().name, "Chromium");

        // Only Chrome (per-user install) exists.
        let none = |_: &str| None;
        let local_chrome = join_rel(local, "Google/Chrome/Application/chrome.exe");
        let found = choose_browser(None, &none, &get, &|p: &Path| p == local_chrome).unwrap();
        assert_eq!(found.name, "Google Chrome");
        // Edge wins over Chrome without a default browser.
        let found = choose_browser(None, &none, &get, &|p: &Path| {
            p.to_string_lossy().contains("msedge") || p.to_string_lossy().contains("chrome")
        })
        .unwrap();
        assert_eq!(found.name, "Microsoft Edge");
        assert!(choose_browser(None, &none, &get, &|_: &Path| false).is_none());

        // No duplicate paths when both roots are equal.
        let same = browser_candidates(|k: &str| (k != "LOCALAPPDATA").then(|| r"C:\X".to_owned()));
        assert_eq!(same.iter().filter(|b| b.name == "Microsoft Edge").count(), 1);
    }

    #[test]
    fn mac_and_linux_browsers() {
        let home = Path::new("/Users/me");
        let mac = unix_browser_candidates(true, Some(home), &[]);
        assert_eq!(mac[0].name, "Google Chrome");
        assert_eq!(mac[0].path, Path::new("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"));
        assert_eq!(mac[1].path, Path::new("/Users/me/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"));
        assert!(
            mac.iter().any(|b| b.path == Path::new("/Applications/Brave Browser.app/Contents/MacOS/Brave Browser"))
        );
        assert_eq!(mac.last().unwrap().name, "Chromium");

        let path = [PathBuf::from("/usr/local/bin"), PathBuf::from("/usr/bin"), PathBuf::from("/usr/bin")];
        let linux = unix_browser_candidates(false, Some(home), &path);
        assert_eq!(linux[0].path, Path::new("/usr/local/bin/google-chrome"));
        assert!(linux.iter().any(|b| b.path == Path::new("/snap/bin/chromium")));
        assert_eq!(linux.iter().filter(|b| b.path == Path::new("/usr/bin/google-chrome")).count(), 1, "no duplicates");
    }

    /// Live, on a machine with a Chromium browser: opens the sign-in window on
    /// a throwaway profile, presses "Done" after a few seconds, then reads the
    /// profile headless. Nobody signs in, so the end is `NoSession`, with the
    /// cookies Google set on the way.
    #[test]
    #[ignore = "opens a browser window"]
    fn live_sign_in_window_done_and_harvest() {
        let exe = find_browser().expect("a Chromium browser");
        let profile = std::env::temp_dir().join(format!("gengfi-login-live-{}", std::process::id()));
        let mut session = BrowserSession::launch(&exe, &profile).expect("launch");
        let ctl = FlowControl::default();
        let started = Instant::now();
        let mut sleep = |d: Duration| {
            if started.elapsed() > Duration::from_secs(8) {
                ctl.finish.store(true, Ordering::SeqCst);
            }
            std::thread::sleep(d);
        };
        let mut seen = Vec::new();
        let end = run_flow(&mut session, &ctl, FlowTiming::default(), &Instant::now, &mut sleep, &mut |e| seen.push(e));
        drop(session);
        let _ = std::fs::remove_dir_all(&profile);
        eprintln!("{} via {}: {end:?}, events {seen:?}, {:?}", exe.name, exe.path.display(), started.elapsed());
        assert!(seen.contains(&FlowEvent::CloseRequested { posted: true }), "Done closed the window: {seen:?}");
        assert!(seen.contains(&FlowEvent::Harvesting));
        assert_eq!(end.unwrap(), FlowEnd::NoSession);
        assert!(started.elapsed() < Duration::from_secs(60));
    }

    #[test]
    fn prog_id_mapping() {
        assert_eq!(browser_name_for_prog_id("BraveHTML"), Some("Brave"));
        assert_eq!(browser_name_for_prog_id("BraveBHTML"), Some("Brave"));
        assert_eq!(browser_name_for_prog_id("ChromeHTML"), Some("Google Chrome"));
        assert_eq!(browser_name_for_prog_id("MSEdgeHTM"), Some("Microsoft Edge"));
        assert_eq!(browser_name_for_prog_id("VivaldiHTM.ABCDEF"), Some("Vivaldi"));
        assert_eq!(browser_name_for_prog_id("OperaStable"), Some("Opera"));
        assert_eq!(browser_name_for_prog_id("Opera GXStable"), Some("Opera GX"));
        assert_eq!(browser_name_for_prog_id("ChromiumHTM.XYZ"), Some("Chromium"));
        assert_eq!(browser_name_for_prog_id("FirefoxURL-308046B0AF4A39CB"), None);
        assert_eq!(browser_name_for_prog_id("IE.HTTPS"), None);
        assert_eq!(browser_name_for_prog_id(""), None);
    }

    #[test]
    fn open_command_parsing() {
        let env = |k: &str| (k == "LOCALAPPDATA").then(|| r"C:\L".to_owned());
        assert_eq!(
            parse_open_command(
                r#""C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe" --single-argument %1"#,
                &env
            ),
            Some(PathBuf::from(r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe"))
        );
        assert_eq!(
            parse_open_command(r"%LOCALAPPDATA%\Vivaldi\Application\vivaldi.exe -- %1", &env),
            Some(PathBuf::from(r"C:\L\Vivaldi\Application\vivaldi.exe"))
        );
        assert_eq!(parse_open_command("rundll32 url.dll,FileProtocolHandler %1", &env), None);
        assert_eq!(parse_open_command("", &env), None);
    }

    #[test]
    fn default_browser_preferred() {
        let get = test_env();
        let brave_pf = PathBuf::from(r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe");
        let command = |id: &str| match id {
            "BraveHTML" => Some(format!("\"{}\" --single-argument %1", brave_pf.display())),
            "MSEdgeHTM" => Some(r#""C:\PF86\Microsoft\Edge\Application\msedge.exe" --single-argument %1"#.to_owned()),
            _ => None,
        };
        let chrome = join_rel(r"C:\PF", "Google/Chrome/Application/chrome.exe");
        let exists = |p: &Path| p == brave_pf || p == chrome;
        // Brave is the default browser and installed: chosen over Chrome.
        let b = choose_browser(Some("BraveHTML"), &command, &get, &exists).unwrap();
        assert_eq!((b.name, b.path.clone()), ("Brave", brave_pf.clone()));
        // Stale Edge association (Edge not installed): falls back to the list.
        let b = choose_browser(Some("MSEdgeHTM"), &command, &get, &exists).unwrap();
        assert_eq!(b.name, "Google Chrome");
        // Firefox default: first installed Chromium candidate.
        let b = choose_browser(Some("FirefoxURL-1"), &command, &get, &exists).unwrap();
        assert_eq!(b.name, "Google Chrome");
        // Default family found through the candidate list when the command is unreadable.
        let local_brave = join_rel(r"C:\Users\u\AppData\Local", "BraveSoftware/Brave-Browser/Application/brave.exe");
        let exists2 = |p: &Path| p == local_brave || p == chrome;
        let b = choose_browser(Some("BraveHTML"), &|_: &str| None, &get, &exists2).unwrap();
        assert_eq!((b.name, b.path), ("Brave", local_brave));
    }

    #[test]
    fn launch_arguments() {
        let profile = Path::new(r"C:\data\login-profile");
        let args = sign_in_args(profile);
        assert!(args.contains(&r"--user-data-dir=C:\data\login-profile".to_owned()));
        assert!(!args.iter().any(|a| a.contains("remote-debugging")), "no DevTools endpoint while signing in");
        assert!(!args.iter().any(|a| a.starts_with("--app") || a.contains("headless") || a.contains("automation")));
        assert!(args.contains(&"--new-window".to_owned()) && args.contains(&"--no-first-run".to_owned()));
        assert_eq!(args.last().map(String::as_str), Some(LOGIN_URL));
        assert!(LOGIN_URL.ends_with("continue=https%3A%2F%2Fmusic.youtube.com%2F"));
        // The session is used outside this browser: it must not be bound to its device key.
        let unbound = "--disable-features=EnableBoundSessionCredentials,DeviceBoundSessions".to_owned();
        assert!(args.contains(&unbound), "{args:?}");

        let args = harvest_args(profile);
        assert!(args.contains(&r"--user-data-dir=C:\data\login-profile".to_owned()));
        assert!(args.contains(&"--headless=new".to_owned()));
        assert!(args.contains(&"--remote-debugging-port=0".to_owned()));
        assert_eq!(args.last().map(String::as_str), Some("about:blank"));
        assert!(!args.iter().any(|a| a.contains("enable-automation")));
        assert!(args.contains(&unbound));
    }

    #[test]
    fn user_agent_rewrite() {
        assert_eq!(
            normalize_user_agent(
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) HeadlessChrome/131.0.0.0 Safari/537.36"
            ),
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"
        );
        assert_eq!(normalize_user_agent("Mozilla/5.0 Chrome/1 Edg/1"), "Mozilla/5.0 Chrome/1 Edg/1");
    }

    #[test]
    fn missing_lockfile_is_not_in_use() {
        let dir = std::env::temp_dir().join(format!("gengfi-lock-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        assert!(!profile_locked(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lock_target_names_its_process() {
        assert_eq!(lock_holder_pid("MacBook-Air-de-Ben.local-44756"), Some(44756));
        assert_eq!(lock_holder_pid("host-1"), Some(1));
        assert_eq!(lock_holder_pid("host-0"), None);
        assert_eq!(lock_holder_pid("garbage"), None);
    }

    /// A lock left by a browser that has quit doesn't hold the profile; one
    /// naming a running process does.
    #[test]
    #[cfg(unix)]
    fn a_stale_lock_is_not_in_use() {
        let dir = std::env::temp_dir().join(format!("gengfi-stale-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut gone = Command::new("true").spawn().unwrap();
        let gone_pid = gone.id();
        gone.wait().unwrap();
        std::os::unix::fs::symlink(format!("host-{gone_pid}"), dir.join("SingletonLock")).unwrap();
        assert!(!profile_locked(&dir), "the browser that held it has quit");
        std::fs::remove_file(dir.join("SingletonLock")).unwrap();
        std::os::unix::fs::symlink(format!("host-{}", std::process::id()), dir.join("SingletonLock")).unwrap();
        assert!(profile_locked(&dir), "held by a running process");
        let _ = std::fs::remove_dir_all(&dir);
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
            r#"{"Browser":"HeadlessChrome/131.0","User-Agent":"Mozilla/5.0 HeadlessChrome/131","webSocketDebuggerUrl":"ws://127.0.0.1:1/devtools/browser/x"}"#,
        )
        .unwrap();
        assert_eq!(v.user_agent.as_deref(), Some("Mozilla/5.0 HeadlessChrome/131"));
        let t: Vec<TargetInfo> = serde_json::from_str(r#"[{"type":"page","url":"about:blank","id":"1"}]"#).unwrap();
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
        assert_eq!(e.kind, gengfi_model::ErrorKind::Unsupported);
        assert!(parse_cookies_result(&json!({})).is_err());
    }

    // -- flow state machine ------------------------------------------------

    /// Scripted browser: `alive` / `locked` are functions of the fake clock.
    struct FakeBrowser<'a> {
        clock: &'a Cell<Duration>,
        /// The launched process exits at this time (`None` = runs until closed).
        exits_at: Cell<Option<Duration>>,
        /// The profile is locked during this interval.
        locked: Option<(Duration, Duration)>,
        /// The process exits this long after `WM_CLOSE` (`None` = ignores it).
        close_delay: Option<Duration>,
        /// Whether windows can be found for `WM_CLOSE`.
        has_windows: bool,
        harvest: Option<Result<Harvest>>,
        log: RefCell<Vec<&'static str>>,
    }

    impl<'a> FakeBrowser<'a> {
        fn new(clock: &'a Cell<Duration>) -> Self {
            Self {
                clock,
                exits_at: Cell::new(None),
                locked: None,
                close_delay: Some(Duration::from_secs(1)),
                has_windows: true,
                harvest: Some(Ok(Harvest {
                    cookies: vec![cookie("SAPISID", "abc", ".youtube.com"), cookie("HSID", "h", ".youtube.com")],
                    user_agent: Some("Mozilla/5.0 HeadlessChrome/131.0.0.0".into()),
                })),
                log: RefCell::new(Vec::new()),
            }
        }
        fn now(&self) -> Duration {
            self.clock.get()
        }
    }

    impl SignInBrowser for FakeBrowser<'_> {
        fn child_alive(&mut self) -> bool {
            self.exits_at.get().is_none_or(|t| self.now() < t)
        }
        fn profile_in_use(&mut self) -> bool {
            match self.locked {
                Some((from, to)) => self.now() >= from && self.now() < to,
                // By default the profile is locked exactly while the process runs.
                None => self.exits_at.get().is_none_or(|t| self.now() < t),
            }
        }
        fn request_close(&mut self) -> bool {
            self.log.borrow_mut().push("close");
            if !self.has_windows {
                return false;
            }
            if let Some(d) = self.close_delay {
                let at = self.now() + d;
                if self.exits_at.get().is_none_or(|t| t > at) {
                    self.exits_at.set(Some(at));
                }
            }
            true
        }
        fn kill(&mut self) {
            self.log.borrow_mut().push("kill");
            self.exits_at.set(Some(self.now()));
        }
        fn harvest(&mut self, _cancel: &AtomicBool) -> Result<Harvest> {
            self.log.borrow_mut().push("harvest");
            self.harvest.take().expect("harvested once")
        }
    }

    fn timing() -> FlowTiming {
        FlowTiming {
            poll: Duration::from_millis(500),
            timeout: Duration::from_secs(600),
            handoff: Duration::from_secs(3),
            lock_grace: Duration::from_secs(5),
            close_wait: Duration::from_secs(10),
            settle: Duration::from_secs(1),
        }
    }

    /// Runs the flow; `on_tick(t, ctl)` may set the control flags at time `t`.
    fn run(
        fake: &mut FakeBrowser<'_>,
        clock: &Cell<Duration>,
        timing: FlowTiming,
        on_tick: &dyn Fn(Duration, &FlowControl),
    ) -> (Result<FlowEnd>, Vec<FlowEvent>) {
        let t0 = Instant::now();
        let ctl = FlowControl::default();
        let events = RefCell::new(Vec::new());
        let now = || t0 + clock.get();
        let mut sleep = |d: Duration| {
            clock.set(clock.get() + d);
            on_tick(clock.get(), &ctl);
        };
        let r = run_flow(fake, &ctl, timing, &now, &mut sleep, &mut |e| events.borrow_mut().push(e));
        (r, events.into_inner())
    }

    const fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    #[test]
    fn user_closes_the_window() {
        let clock = Cell::new(Duration::ZERO);
        let mut fake = FakeBrowser::new(&clock);
        fake.exits_at.set(Some(secs(60)));
        let (r, events) = run(&mut fake, &clock, timing(), &|_, _| {});
        match r.unwrap() {
            FlowEnd::SignedIn { cookie, user_agent } => {
                assert!(cookie.contains("SAPISID=abc"));
                assert_eq!(user_agent.as_deref(), Some("Mozilla/5.0 Chrome/131.0.0.0"));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(events, vec![FlowEvent::Harvesting]);
        assert_eq!(*fake.log.borrow(), vec!["harvest"], "no WM_CLOSE, no kill");
        assert!(clock.get() >= secs(61), "harvest after the window closed and the settle pause");
    }

    #[test]
    fn done_button_closes_gracefully() {
        let clock = Cell::new(Duration::ZERO);
        let mut fake = FakeBrowser::new(&clock);
        let (r, events) = run(&mut fake, &clock, timing(), &|t, ctl| {
            if t >= secs(20) {
                ctl.finish.store(true, Ordering::SeqCst);
            }
        });
        assert!(matches!(r.unwrap(), FlowEnd::SignedIn { .. }));
        assert_eq!(events, vec![FlowEvent::CloseRequested { posted: true }, FlowEvent::Harvesting]);
        assert_eq!(*fake.log.borrow(), vec!["close", "harvest"]);
    }

    #[test]
    fn done_kills_a_browser_ignoring_wm_close() {
        let clock = Cell::new(Duration::ZERO);
        let mut fake = FakeBrowser::new(&clock);
        fake.close_delay = None;
        let (r, _) = run(&mut fake, &clock, timing(), &|t, ctl| {
            if t >= secs(5) {
                ctl.finish.store(true, Ordering::SeqCst);
            }
        });
        assert!(matches!(r.unwrap(), FlowEnd::SignedIn { .. }));
        assert_eq!(*fake.log.borrow(), vec!["close", "kill", "harvest"]);
        assert!(clock.get() >= secs(15), "killed only after the close wait");
    }

    #[test]
    fn handoff_waits_for_the_profile_lock() {
        let clock = Cell::new(Duration::ZERO);
        let mut fake = FakeBrowser::new(&clock);
        // The launcher exits after 1 s; another process holds the profile 2 s .. 90 s.
        fake.exits_at.set(Some(secs(1)));
        fake.locked = Some((secs(2), secs(90)));
        let (r, _) = run(&mut fake, &clock, timing(), &|_, _| {});
        assert!(matches!(r.unwrap(), FlowEnd::SignedIn { .. }));
        assert!(clock.get() >= secs(90));

        // Done during a hand-off: no window of ours to close.
        let clock = Cell::new(Duration::ZERO);
        let mut fake = FakeBrowser::new(&clock);
        fake.exits_at.set(Some(secs(1)));
        fake.locked = Some((Duration::ZERO, secs(30)));
        let (r, events) = run(&mut fake, &clock, timing(), &|t, ctl| {
            if t >= secs(10) {
                ctl.finish.store(true, Ordering::SeqCst);
            }
        });
        assert!(matches!(r.unwrap(), FlowEnd::SignedIn { .. }));
        assert_eq!(events[0], FlowEvent::CloseRequested { posted: false });
        assert!(!fake.log.borrow().contains(&"kill"));
    }

    #[test]
    fn browser_that_never_starts() {
        let clock = Cell::new(Duration::ZERO);
        let mut fake = FakeBrowser::new(&clock);
        fake.exits_at.set(Some(Duration::from_millis(200)));
        fake.locked = Some((Duration::ZERO, Duration::ZERO));
        let (r, _) = run(&mut fake, &clock, timing(), &|_, _| {});
        assert_eq!(r.unwrap(), FlowEnd::ClosedImmediately);
        assert!(!fake.log.borrow().contains(&"harvest"));
    }

    #[test]
    fn closed_before_signing_in() {
        let clock = Cell::new(Duration::ZERO);
        let mut fake = FakeBrowser::new(&clock);
        fake.exits_at.set(Some(secs(30)));
        fake.harvest = Some(Ok(Harvest { cookies: vec![cookie("PREF", "x", ".youtube.com")], user_agent: None }));
        assert_eq!(run(&mut fake, &clock, timing(), &|_, _| {}).0.unwrap(), FlowEnd::NoSession);

        let clock = Cell::new(Duration::ZERO);
        let mut fake = FakeBrowser::new(&clock);
        fake.exits_at.set(Some(secs(30)));
        fake.harvest = Some(Err(GengfiError::unsupported("policy")));
        assert_eq!(
            run(&mut fake, &clock, timing(), &|_, _| {}).0.unwrap_err().kind,
            gengfi_model::ErrorKind::Unsupported
        );
    }

    #[test]
    fn cancel_and_timeout_close_the_browser() {
        let clock = Cell::new(Duration::ZERO);
        let mut fake = FakeBrowser::new(&clock);
        let (r, _) = run(&mut fake, &clock, timing(), &|t, ctl| {
            if t >= secs(3) {
                ctl.cancel.store(true, Ordering::SeqCst);
            }
        });
        assert_eq!(r.unwrap(), FlowEnd::Cancelled);
        assert_eq!(*fake.log.borrow(), vec!["close"], "closed gracefully, never harvested");

        let clock = Cell::new(Duration::ZERO);
        let mut fake = FakeBrowser::new(&clock);
        fake.close_delay = None;
        let (r, _) = run(&mut fake, &clock, FlowTiming { timeout: secs(20), ..timing() }, &|_, _| {});
        assert_eq!(r.unwrap(), FlowEnd::TimedOut);
        assert_eq!(*fake.log.borrow(), vec!["close", "kill"]);
    }
}

#[cfg(test)]
mod auto_finish_tests {
    use super::is_music_title;

    #[test]
    fn music_title_detection() {
        assert!(is_music_title("YouTube Music - Brave"));
        assert!(is_music_title("Accueil - YouTube Music - Google Chrome"));
        assert!(!is_music_title("Connexion : comptes Google - Brave"));
        assert!(!is_music_title("Sign in - Google Accounts"));
        assert!(!is_music_title("New Tab - Brave"));
    }
}
