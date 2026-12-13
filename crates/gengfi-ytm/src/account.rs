//! [`AccountService`] implementation: login with browser headers / cookies.txt,
//! the experimental OAuth device flow, validation and logout.

use crate::YtMusic;
use crate::auth::browser_login::{self, BrowserSession, FlowControl, FlowEnd, FlowEvent, FlowTiming};
use crate::auth::cookies_txt::parse_cookies_txt;
use crate::auth::headers::parse_browser_headers;
use crate::auth::oauth::{self, OAuthClient, PollOutcome};
use crate::auth::{AuthHeaders, BrowserCredentials, SecretStore, StoredCredentials, cookie_jar};
use crate::sync::Mutex;
use gengfi_innertube::{parse, request};
use gengfi_model::service::{
    AccountService, AuthMethod, AuthStatus, BrowserLoginPhase, BrowserLoginState, BrowserLoginStep, DeviceCode,
    OAuthPoll,
};
use gengfi_model::time::now_secs;
use gengfi_model::{AccountInfo, ErrorKind, GengfiError, Result};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

/// Credentials in memory plus the last known status.
#[derive(Debug, Default)]
pub(crate) struct AuthState {
    pub(crate) creds: Option<StoredCredentials>,
    pub(crate) status: AuthStatus,
    /// Bumped on every sign-in and logout: a check started before one of them
    /// does not touch the new state.
    pub(crate) generation: u64,
}

impl AuthState {
    /// Loads stored credentials; an unreadable store yields a signed-out state
    /// carrying the error.
    pub(crate) fn load(store: &dyn SecretStore) -> Self {
        match StoredCredentials::load(store) {
            Ok(Some(creds)) if creds.method != AuthMethod::None => {
                let status = AuthStatus {
                    method: creds.method,
                    // Validated at login time; `refresh()` re-validates.
                    signed_in: creds.account.is_some() && !creds.expired,
                    account: creds.account.clone(),
                    error: None,
                    expired: creds.expired,
                };
                Self { creds: Some(creds), status, generation: 0 }
            }
            Ok(_) => Self::default(),
            Err(e) => {
                tracing::warn!("ignoring stored credentials: {e}");
                Self { creds: None, status: AuthStatus { error: Some(e.message), ..Default::default() }, generation: 0 }
            }
        }
    }
}

/// The one-click browser sign-in: last state plus the controls of the running flow.
#[derive(Debug, Default)]
pub(crate) struct BrowserLoginSlot {
    state: BrowserLoginState,
    control: Option<Arc<FlowControl>>,
}

/// How long `browser_login_cancel` waits for the worker to close the browser.
const BROWSER_CANCEL_WAIT: Duration = Duration::from_secs(12);

/// Told when an automatic session check changes the account status.
pub type AuthListener = Box<dyn Fn(AuthStatus) + Send + Sync>;

/// Validations of a session before it counts as ended: YouTube sometimes
/// rejects one request of a valid session, and its answer may renew cookies.
const VALIDATION_ATTEMPTS: u32 = 3;
/// Pause before the second validation (doubled before the third).
const VALIDATION_RETRY_DELAY: Duration = Duration::from_secs(3);
/// Least time between two automatic checks after a rejected request.
const RECHECK_INTERVAL: Duration = Duration::from_secs(10 * 60);
/// Least time between two saves of renewed cookies (renewed sign-in cookies
/// are saved at once).
const COOKIE_SAVE_INTERVAL: Duration = Duration::from_secs(60);

/// Runs `attempt` until it succeeds or fails with something else than `Auth`,
/// [`VALIDATION_ATTEMPTS`] times at most, pausing in between.
fn validate_with_retries<T>(mut attempt: impl FnMut() -> Result<T>, mut pause: impl FnMut(Duration)) -> Result<T> {
    let mut n = 1;
    loop {
        match attempt() {
            Err(e) if e.kind == ErrorKind::Auth && n < VALIDATION_ATTEMPTS => {
                tracing::info!(attempt = n, "YouTube rejected the session, checking again: {}", e.message);
                pause(VALIDATION_RETRY_DELAY * n);
                n += 1;
            }
            other => return other,
        }
    }
}

/// Why the session ended, for the status `error` (the GUI explains it in the
/// user's language from `method` and `expired`).
fn ended_message(method: AuthMethod, cookies_cleared: bool, error: &GengfiError) -> String {
    let why = match method {
        AuthMethod::BrowserHeaders | AuthMethod::Cookies if cookies_cleared => {
            "YouTube ended this session: the browser these cookies were copied from renewed them"
        }
        AuthMethod::BrowserHeaders | AuthMethod::Cookies => {
            "YouTube Music no longer accepts the copied cookies (the browser they come from renews them, \
             and signing out there ends them)"
        }
        AuthMethod::OAuth => "YouTube Music no longer accepts the OAuth token",
        AuthMethod::Browser | AuthMethod::None => {
            "YouTube Music ended this session (signed out of Google, password changed or session expired)"
        }
    };
    format!("{why}. Sign in again. ({})", error.message)
}

/// Message of the sign-in step.
fn sign_in_message(browser: &str) -> String {
    if cfg!(windows) {
        format!(
            "Sign in to Google in the {browser} window that opened. Geng-fi detects when YouTube Music has loaded and finishes on its own."
        )
    } else {
        format!("Sign in to Google in the {browser} window that opened, then click Done once YouTube Music shows.")
    }
}

/// State of a running flow after `event`.
fn apply_event(state: &mut BrowserLoginState, browser: &str, event: FlowEvent) {
    match event {
        FlowEvent::CloseRequested { posted: true } => state.message = Some(format!("Closing the {browser} window…")),
        FlowEvent::CloseRequested { posted: false } => {
            state.message = Some(format!("Close the {browser} window to continue."));
        }
        FlowEvent::AutoFinish => state.message = Some("Signed in, closing the window…".to_owned()),
        FlowEvent::Harvesting => {
            state.step = Some(BrowserLoginStep::Harvest);
            state.message = Some("Reading your session…".to_owned());
        }
    }
}

/// Final state of a browser sign-in whose flow ended with `end`.
fn finish_state(
    browser: &str,
    end: Result<FlowEnd>,
    install: impl FnOnce(String, Option<String>) -> Result<AuthStatus>,
) -> BrowserLoginState {
    let name = browser;
    let browser = Some(browser.to_owned());
    let failed = |message: String| BrowserLoginState {
        state: BrowserLoginPhase::Failed,
        browser: browser.clone(),
        message: Some(message),
        ..Default::default()
    };
    let cancelled = |message: &str| BrowserLoginState {
        state: BrowserLoginPhase::Cancelled,
        browser: browser.clone(),
        message: Some(message.to_owned()),
        ..Default::default()
    };
    match end {
        Ok(FlowEnd::SignedIn { cookie, user_agent }) => match install(cookie, user_agent) {
            Ok(status) => {
                let account = status.account.as_ref().map_or_else(|| "your account".to_owned(), |a| a.name.clone());
                BrowserLoginState {
                    state: BrowserLoginPhase::Done,
                    browser: browser.clone(),
                    message: Some(format!("Signed in as {account}")),
                    status: Some(status),
                    ..Default::default()
                }
            }
            Err(e) => failed(format!("Signed in, but YouTube Music rejected the session: {}", e.message)),
        },
        Ok(FlowEnd::NoSession) => failed(browser_login::NO_SESSION_MESSAGE.to_owned()),
        Ok(FlowEnd::Cancelled) => cancelled("Sign-in cancelled"),
        Ok(FlowEnd::TimedOut) => failed("The sign-in timed out (10 minutes): start again".to_owned()),
        Ok(FlowEnd::ClosedImmediately) => failed(format!(
            "{name} closed right after starting (is it blocked by a policy?). Use one of the manual sign-in methods."
        )),
        Err(e) if e.kind == ErrorKind::Cancelled => cancelled("Sign-in cancelled"),
        Err(e) => failed(e.message),
    }
}

/// Worker thread of the browser sign-in.
fn run_browser_login(
    ytm: Weak<YtMusic>,
    slot: Arc<Mutex<BrowserLoginSlot>>,
    mut session: BrowserSession,
    control: Arc<FlowControl>,
) {
    let browser = session.browser_name();
    let end = {
        let mut events = |event: FlowEvent| apply_event(&mut slot.lock().state, browser, event);
        let mut sleep = |d: Duration| browser_login::sleep_cancellable(d, &control.cancel);
        browser_login::run_flow(&mut session, &control, FlowTiming::default(), &Instant::now, &mut sleep, &mut events)
    };
    // Stops anything still running and keeps the sign-in profile for next time.
    drop(session);
    if matches!(end, Ok(FlowEnd::SignedIn { .. })) {
        slot.lock().state.message = Some("Signed in, checking the account…".to_owned());
    }
    let state = finish_state(browser, end, |cookie, user_agent| {
        let ytm = ytm.upgrade().ok_or_else(|| GengfiError::internal("the backend is shutting down"))?;
        let mut creds = BrowserCredentials::from_cookie(cookie)?;
        creds.user_agent = user_agent;
        ytm.login_browser(creds, AuthMethod::Browser)
    });
    tracing::info!(state = ?state.state, "browser sign-in finished");
    let mut slot = slot.lock();
    slot.state = state;
    slot.control = None;
}

/// An idle sign-in names the browser a start would open, so the user knows
/// beforehand (`find` is [`browser_login::find_browser`]).
fn with_default_browser(
    mut state: BrowserLoginState,
    find: impl FnOnce() -> Option<browser_login::BrowserExe>,
) -> BrowserLoginState {
    if state.state == BrowserLoginPhase::Idle && state.browser.is_none() {
        state.browser = find().map(|b| b.name.to_owned());
    }
    state
}

/// An OAuth device flow waiting for the user's approval.
pub(crate) struct PendingDeviceFlow {
    client: OAuthClient,
    device_code: String,
    interval: Duration,
    expires_at: Instant,
    last_poll: Option<Instant>,
}

impl YtMusic {
    /// Authentication headers for the next request (refreshing an expired OAuth
    /// access token first). `None` when signed out.
    pub(crate) fn auth_headers(&self) -> Result<Option<AuthHeaders>> {
        let creds = self.auth.read().creds.clone();
        let Some(creds) = creds else { return Ok(None) };
        if let Some(b) = creds.browser {
            return Ok(Some(AuthHeaders::Browser(b)));
        }
        let Some(tokens) = creds.oauth else { return Ok(None) };
        if !tokens.needs_refresh(now_secs()) {
            return Ok(Some(AuthHeaders::Bearer(tokens.access_token)));
        }
        let _guard = self.oauth_refresh.lock();
        // Another thread may have refreshed while we waited.
        if let Some(t) = self.auth.read().creds.as_ref().and_then(|c| c.oauth.as_ref())
            && !t.needs_refresh(now_secs())
        {
            return Ok(Some(AuthHeaders::Bearer(t.access_token.clone())));
        }
        let mut tokens = tokens;
        let v = self.transport.post_form(oauth::TOKEN_URL, &oauth::refresh_form(&tokens))?;
        oauth::apply_refresh(&mut tokens, &v, now_secs())?;
        let snapshot = {
            let mut st = self.auth.write();
            match st.creds.as_mut() {
                Some(c) => {
                    c.oauth = Some(tokens.clone());
                    Some(c.clone())
                }
                None => None,
            }
        };
        if snapshot.is_some() {
            self.save_creds();
        }
        Ok(Some(AuthHeaders::Bearer(tokens.access_token)))
    }

    /// Saves the current credentials (errors are logged).
    fn save_creds(&self) {
        let _guard = self.save_lock.lock();
        let snapshot = self.auth.read().creds.clone();
        if let Some(c) = snapshot
            && let Err(e) = c.save(self.secrets.as_ref())
        {
            tracing::warn!("cannot persist credentials: {e}");
        }
    }

    /// Applies the `Set-Cookie` values of an answer from `host` to a request
    /// sent with `sent` (its `Cookie` header) to the stored session, like a
    /// browser keeps its cookies up to date.
    pub(crate) fn absorb_cookies(&self, host: &str, sent: &str, set_cookies: &[String]) {
        let update = {
            let mut st = self.auth.write();
            let Some(browser) = st.creds.as_mut().and_then(|c| c.browser.as_mut()) else { return };
            // An answer to an older session (signed in again meanwhile) is ignored.
            if !browser.same_session(sent) {
                return;
            }
            let update = cookie_jar::merge_set_cookies(&browser.cookie, host, set_cookies, now_secs());
            if let Some(cookie) = &update.cookie {
                browser.cookie = cookie.clone();
            }
            update
        };
        if update.cookie.is_some() {
            tracing::debug!(?update, "YouTube renewed session cookies");
            let due = {
                let mut last = self.cookies_saved.lock();
                let due = update.session_rotated || last.is_none_or(|t| t.elapsed() >= COOKIE_SAVE_INTERVAL);
                if due {
                    *last = Some(Instant::now());
                }
                due
            };
            if due {
                self.save_creds();
            }
        }
        if update.session_ended {
            tracing::warn!("YouTube cleared a sign-in cookie: checking the session");
            self.cookies_cleared.store(true, Ordering::SeqCst);
            self.recheck_session();
        }
    }

    /// Installs the listener told when an automatic check (after YouTube
    /// rejected a request) changes the account status. Once; `false` when one
    /// is already installed.
    pub fn on_auth_change(&self, listener: AuthListener) -> bool {
        self.auth_listener.set(listener).is_ok()
    }

    /// Checks the session again in the background after YouTube rejected it,
    /// at most every [`RECHECK_INTERVAL`].
    pub(crate) fn recheck_session(&self) {
        if !self.status().signed_in {
            return;
        }
        {
            let mut last = self.recheck.lock();
            if last.is_some_and(|t| t.elapsed() < RECHECK_INTERVAL) {
                return;
            }
            *last = Some(Instant::now());
        }
        let weak = self.this.clone();
        let spawned = std::thread::Builder::new().name("gengfi-auth-recheck".into()).spawn(move || {
            let Some(ytm) = weak.upgrade() else { return };
            let before = ytm.status();
            match ytm.refresh() {
                Ok(after) if after != before => {
                    if let Some(listener) = ytm.auth_listener.get() {
                        listener(after);
                    }
                }
                Ok(_) => {}
                Err(e) => tracing::debug!("the session could not be checked: {e}"),
            }
        });
        if let Err(e) = spawned {
            tracing::warn!("cannot spawn the session check thread: {e}");
        }
    }

    /// Calls `account/account_menu` with `auth` and returns the account.
    fn validate(&self, auth: &AuthHeaders) -> Result<AccountInfo> {
        let v = self.transport.execute(&request::account_menu(), Some(auth))?;
        parse::account(&v)?.ok_or_else(|| {
            GengfiError::auth("YouTube Music did not recognize these credentials (signed out or expired)")
        })
    }

    /// Persists and activates validated credentials.
    fn install(&self, creds: StoredCredentials, error: Option<String>) -> Result<AuthStatus> {
        let status = AuthStatus {
            method: creds.method,
            signed_in: creds.account.is_some() && error.is_none(),
            account: creds.account.clone(),
            error,
            expired: false,
        };
        {
            let _guard = self.save_lock.lock();
            creds.save(self.secrets.as_ref())?;
            let mut st = self.auth.write();
            st.creds = Some(creds);
            st.status = status.clone();
            st.generation += 1;
        }
        self.cookies_cleared.store(false, Ordering::SeqCst);
        *self.recheck.lock() = None;
        self.clear_cache();
        Ok(status)
    }

    pub(crate) fn login_browser(&self, creds: BrowserCredentials, method: AuthMethod) -> Result<AuthStatus> {
        let account = self.validate(&AuthHeaders::Browser(creds.clone()))?;
        tracing::info!(method = ?method, "signed in to YouTube Music");
        let stored =
            StoredCredentials { method, browser: Some(creds), oauth: None, account: Some(account), expired: false };
        self.install(stored, None)
    }

    /// Records the outcome of a validation started at `generation`. A failure
    /// marks the session as ended (credentials and account are kept, so the
    /// user is told what happened and a later check can still succeed).
    fn apply_validation(&self, generation: u64, result: Result<AccountInfo>) -> Result<AuthStatus> {
        let account = match result {
            Ok(account) => account,
            Err(e) if e.kind == ErrorKind::Auth => {
                {
                    let mut st = self.auth.write();
                    if st.generation != generation || st.creds.is_none() {
                        return Ok(st.status.clone());
                    }
                    let message = ended_message(st.status.method, self.cookies_cleared.load(Ordering::SeqCst), &e);
                    tracing::warn!("YouTube no longer accepts the stored session: {message}");
                    st.status.signed_in = false;
                    st.status.expired = true;
                    st.status.error = Some(message);
                    if let Some(c) = st.creds.as_mut() {
                        c.expired = true;
                    }
                }
                self.save_creds();
                return Ok(self.status());
            }
            Err(e) => return Err(e),
        };
        {
            let mut st = self.auth.write();
            if st.generation != generation || st.creds.is_none() {
                return Ok(st.status.clone());
            }
            st.status.signed_in = true;
            st.status.expired = false;
            st.status.error = None;
            st.status.account = Some(account.clone());
            if let Some(c) = st.creds.as_mut() {
                c.account = Some(account);
                c.expired = false;
            }
        }
        self.cookies_cleared.store(false, Ordering::SeqCst);
        self.save_creds();
        Ok(self.status())
    }
}

impl AccountService for YtMusic {
    fn status(&self) -> AuthStatus {
        self.auth.read().status.clone()
    }

    fn login_with_headers(&self, raw_headers: &str) -> Result<AuthStatus> {
        let creds = parse_browser_headers(raw_headers)?;
        self.login_browser(creds, AuthMethod::BrowserHeaders)
    }

    fn login_with_cookies(&self, cookies_txt: &str) -> Result<AuthStatus> {
        let cookie = parse_cookies_txt(cookies_txt, now_secs())?;
        let creds = BrowserCredentials::from_cookie(cookie)?;
        self.login_browser(creds, AuthMethod::Cookies)
    }

    fn oauth_start(&self, client_id: &str, client_secret: &str) -> Result<DeviceCode> {
        let (client_id, client_secret) = (client_id.trim(), client_secret.trim());
        if client_id.is_empty() || client_secret.is_empty() {
            return Err(GengfiError::invalid("OAuth needs a client id and a client secret"));
        }
        let client = OAuthClient { client_id: client_id.to_owned(), client_secret: client_secret.to_owned() };
        let v = self.transport.post_form(oauth::DEVICE_CODE_URL, &oauth::device_code_form(&client))?;
        let d = oauth::parse_device_authorization(&v)?;
        let code = DeviceCode {
            user_code: d.user_code.clone(),
            verification_url: d.verification_url.clone(),
            expires_in_secs: d.expires_in,
            interval_secs: d.interval,
        };
        *self.oauth_pending.lock() = Some(PendingDeviceFlow {
            client,
            device_code: d.device_code,
            interval: Duration::from_secs(d.interval),
            expires_at: Instant::now() + Duration::from_secs(d.expires_in),
            last_poll: None,
        });
        Ok(code)
    }

    fn oauth_poll(&self) -> Result<OAuthPoll> {
        let (client, device_code) = {
            let mut pending = self.oauth_pending.lock();
            let Some(p) = pending.as_mut() else {
                return Err(GengfiError::invalid("no OAuth sign-in in progress"));
            };
            if Instant::now() >= p.expires_at {
                *pending = None;
                return Ok(OAuthPoll::Expired);
            }
            if p.last_poll.is_some_and(|t| t.elapsed() < p.interval) {
                return Ok(OAuthPoll::Pending);
            }
            p.last_poll = Some(Instant::now());
            (p.client.clone(), p.device_code.clone())
        };
        let v = self.transport.post_form(oauth::TOKEN_URL, &oauth::poll_form(&client, &device_code))?;
        match oauth::parse_poll(&v, &client, now_secs())? {
            PollOutcome::Pending => Ok(OAuthPoll::Pending),
            PollOutcome::SlowDown => {
                if let Some(p) = self.oauth_pending.lock().as_mut() {
                    p.interval += Duration::from_secs(5);
                }
                Ok(OAuthPoll::Pending)
            }
            PollOutcome::Expired => {
                *self.oauth_pending.lock() = None;
                Ok(OAuthPoll::Expired)
            }
            PollOutcome::Denied => {
                *self.oauth_pending.lock() = None;
                Ok(OAuthPoll::Denied)
            }
            PollOutcome::Tokens(tokens) => {
                *self.oauth_pending.lock() = None;
                let auth = AuthHeaders::Bearer(tokens.access_token.clone());
                // Experimental: InnerTube may not accept tokens of custom clients. The
                // tokens are kept either way and the validation error is reported.
                let (account, error) = match self.validate(&auth) {
                    Ok(a) => (Some(a), None),
                    Err(e) if e.kind == ErrorKind::Auth => (None, Some(e.message)),
                    Err(e) => return Err(e),
                };
                let status = self.install(
                    StoredCredentials {
                        method: AuthMethod::OAuth,
                        browser: None,
                        oauth: Some(tokens),
                        account,
                        expired: false,
                    },
                    error,
                )?;
                Ok(OAuthPoll::Done { status })
            }
        }
    }

    fn refresh(&self) -> Result<AuthStatus> {
        let generation = self.auth.read().generation;
        // A rejected answer during this check does not start another one.
        *self.recheck.lock() = Some(Instant::now());
        let mut first = match self.auth_headers() {
            Ok(Some(a)) => Some(a),
            Ok(None) => return Ok(self.status()),
            Err(e) if e.kind == ErrorKind::Network => return Err(e),
            Err(e) => {
                let mut st = self.auth.write();
                st.status.signed_in = false;
                st.status.error = Some(e.message);
                return Ok(st.status.clone());
            }
        };
        let result = validate_with_retries(
            || {
                // Later attempts send the cookies the previous answers renewed.
                let auth = match first.take() {
                    Some(a) => a,
                    None => self.auth_headers()?.ok_or_else(|| GengfiError::auth("signed out"))?,
                };
                self.validate(&auth)
            },
            std::thread::sleep,
        );
        self.apply_validation(generation, result)
    }

    fn browser_login_start(&self) -> Result<BrowserLoginState> {
        let mut slot = self.browser_login.lock();
        if slot.state.is_active() {
            return Ok(slot.state.clone());
        }
        let exe = browser_login::find_browser().ok_or_else(|| {
            GengfiError::unsupported(
                "No supported browser found (Google Chrome, Microsoft Edge, Brave, Vivaldi, Opera or Chromium; \
                 Safari and Firefox can't be used). Install Google Chrome, or use one of the manual sign-in methods.",
            )
        })?;
        let profile = self.data_dir.join(browser_login::PROFILE_DIR_NAME);
        let session = BrowserSession::launch(&exe, &profile)?;
        let control = Arc::new(FlowControl::default());
        let state = BrowserLoginState {
            state: BrowserLoginPhase::WaitingForUser,
            step: Some(BrowserLoginStep::SignIn),
            browser: Some(exe.name.to_owned()),
            message: Some(sign_in_message(exe.name)),
            status: None,
        };
        let (weak, shared, flags) = (self.this.clone(), self.browser_login.clone(), control.clone());
        std::thread::Builder::new()
            .name("browser-login".into())
            .spawn(move || run_browser_login(weak, shared, session, flags))
            .map_err(|e| GengfiError::internal(format!("cannot start the browser sign-in thread: {e}")))?;
        slot.state = state.clone();
        slot.control = Some(control);
        Ok(state)
    }

    fn browser_login_status(&self) -> Result<BrowserLoginState> {
        let state = self.browser_login.lock().state.clone();
        Ok(with_default_browser(state, browser_login::find_browser))
    }

    fn browser_login_cancel(&self) -> Result<BrowserLoginState> {
        let Some(control) = self.browser_login.lock().control.clone() else {
            return self.browser_login_status();
        };
        control.cancel.store(true, Ordering::SeqCst);
        let deadline = Instant::now() + BROWSER_CANCEL_WAIT;
        while Instant::now() < deadline && self.browser_login.lock().state.is_active() {
            std::thread::sleep(Duration::from_millis(50));
        }
        self.browser_login_status()
    }

    fn browser_login_finish(&self) -> Result<BrowserLoginState> {
        let slot = self.browser_login.lock();
        if let Some(control) = slot.control.as_ref()
            && slot.state.is_active()
        {
            control.finish.store(true, Ordering::SeqCst);
        }
        Ok(slot.state.clone())
    }

    fn logout(&self) -> Result<()> {
        {
            let _guard = self.save_lock.lock();
            self.secrets.clear()?;
            let mut st = self.auth.write();
            let generation = st.generation + 1;
            *st = AuthState { generation, ..AuthState::default() };
        }
        self.cookies_cleared.store(false, Ordering::SeqCst);
        *self.oauth_pending.lock() = None;
        // The browser sign-in profile still holds the Google session.
        browser_login::remove_dir_with_retries(&self.data_dir.join(browser_login::PROFILE_DIR_NAME), 3);
        self.clear_cache();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::{FileSecretStore, YtmConfig};
    use gengfi_model::paths::AppPaths;

    fn status(name: &str) -> AuthStatus {
        AuthStatus {
            method: AuthMethod::BrowserHeaders,
            signed_in: true,
            account: Some(AccountInfo { name: name.into(), ..Default::default() }),
            error: None,
            expired: false,
        }
    }

    const COOKIE: &str = "SID=g.a0; SAPISID=sap/1; __Secure-3PAPISID=sap/1; LOGIN_INFO=AF:1; \
         __Secure-1PSIDTS=sidts-OLD1; __Secure-3PSIDTS=sidts-OLD3; SIDCC=AKOLD";

    /// A backend with stored browser credentials (`account` = validated) in a
    /// temporary folder. Nothing here touches the network.
    fn backend(tag: &str, account: Option<&str>) -> (Arc<YtMusic>, FileSecretStore, AppPaths) {
        let paths =
            AppPaths::portable(std::env::temp_dir().join(format!("gengfi-ytm-acct-{tag}-{}", std::process::id())));
        let _ = std::fs::remove_dir_all(&paths.data_dir);
        let store = FileSecretStore::new(paths.credentials_file());
        StoredCredentials {
            method: AuthMethod::BrowserHeaders,
            browser: Some(BrowserCredentials::from_cookie(COOKIE).unwrap()),
            account: account.map(|name| AccountInfo { name: name.into(), ..Default::default() }),
            ..Default::default()
        }
        .save(&store)
        .unwrap();
        let ytm = YtMusic::new(YtmConfig::default(), &paths, Box::new(store.clone())).unwrap();
        (ytm, store, paths)
    }

    fn cleanup(paths: &AppPaths) {
        let _ = std::fs::remove_dir_all(paths.data_dir.parent().unwrap_or(&paths.data_dir));
    }

    fn stored(store: &FileSecretStore) -> StoredCredentials {
        StoredCredentials::load(store).unwrap().unwrap()
    }

    fn rejected() -> GengfiError {
        GengfiError::auth("YouTube rejected the credentials (HTTP 401): invalid authentication credentials")
    }

    #[test]
    fn a_single_rejection_is_checked_again() {
        let mut answers = vec![Err(rejected()), Ok("Ada")].into_iter();
        let mut pauses = Vec::new();
        let r = validate_with_retries(|| answers.next().unwrap(), |d| pauses.push(d));
        assert_eq!(r.unwrap(), "Ada");
        assert_eq!(pauses, [VALIDATION_RETRY_DELAY]);

        let mut calls = 0;
        let mut pauses = Vec::new();
        let r: Result<()> = validate_with_retries(
            || {
                calls += 1;
                Err(rejected())
            },
            |d| pauses.push(d),
        );
        assert_eq!(r.unwrap_err().kind, ErrorKind::Auth);
        assert_eq!(calls, VALIDATION_ATTEMPTS);
        assert_eq!(pauses, [VALIDATION_RETRY_DELAY, VALIDATION_RETRY_DELAY * 2]);

        // Offline is not a rejection: no retry here, the status stays as it is.
        let mut calls = 0;
        let r: Result<()> = validate_with_retries(
            || {
                calls += 1;
                Err(GengfiError::network("dns"))
            },
            |_| panic!("no pause"),
        );
        assert_eq!((r.unwrap_err().kind, calls), (ErrorKind::Network, 1));
    }

    #[test]
    fn an_ended_session_is_reported_not_dropped() {
        let (ytm, store, paths) = backend("ended", Some("Ada"));
        assert!(ytm.status().signed_in);
        let generation = ytm.auth.read().generation;
        let st = ytm.apply_validation(generation, Err(rejected())).unwrap();
        assert!(!st.signed_in && st.expired);
        assert_eq!(st.account.as_ref().map(|a| a.name.as_str()), Some("Ada"), "the user sees whose session ended");
        let error = st.error.clone().unwrap();
        assert!(error.contains("copied cookies") && error.contains("HTTP 401"), "{error}");
        // The credentials stay (a later check may succeed) and the state survives a restart.
        assert!(stored(&store).browser.is_some() && stored(&store).expired);
        let restarted = YtMusic::new(YtmConfig::default(), &paths, Box::new(store.clone())).unwrap();
        assert!(!restarted.status().signed_in && restarted.status().expired);
        // An ended session is not sent with public requests (search keeps working)...
        let search = gengfi_innertube::request::search("q", gengfi_model::SearchFilter::Songs, None);
        assert!(!restarted.sends_credentials(&search));
        // ...but still is where signing in is required (the error says so).
        assert!(restarted.sends_credentials(&gengfi_innertube::request::history()));

        // A later successful check signs back in.
        let account = AccountInfo { name: "Ada".into(), ..Default::default() };
        let st = ytm.apply_validation(generation, Ok(account)).unwrap();
        assert!(st.signed_in && !st.expired && st.error.is_none());
        assert!(!stored(&store).expired);
        assert!(ytm.sends_credentials(&search));
        cleanup(&paths);
    }

    #[test]
    fn a_check_started_before_a_logout_changes_nothing() {
        let (ytm, store, paths) = backend("generation", Some("Ada"));
        let generation = ytm.auth.read().generation;
        ytm.logout().unwrap();
        let st = ytm.apply_validation(generation, Err(rejected())).unwrap();
        assert!(!st.expired && st.method == AuthMethod::None);
        assert!(store.load().unwrap().is_none(), "nothing written back after the logout");
        cleanup(&paths);
    }

    #[test]
    fn renewed_cookies_are_kept_and_saved() {
        let (ytm, store, paths) = backend("absorb", None);
        let renewed = vec![
            "__Secure-3PSIDTS=sidts-NEW3; expires=Thu, 09-Dec-2027 09:00:00 GMT; path=/; domain=.youtube.com; \
             Secure; HttpOnly; priority=high; SameSite=none"
                .to_owned(),
            "SIDCC=AKNEW; expires=Thu, 09-Dec-2027 09:00:00 GMT; path=/; domain=.youtube.com; priority=high".to_owned(),
        ];
        ytm.absorb_cookies("music.youtube.com", COOKIE, &renewed);
        let cookie = ytm.browser_cookie().unwrap();
        assert!(cookie.contains("__Secure-3PSIDTS=sidts-NEW3") && cookie.contains("SIDCC=AKNEW"), "{cookie}");
        assert_eq!(stored(&store).browser.unwrap().cookie, cookie, "saved right away");
        // The next requests carry the renewed cookies.
        let Some(AuthHeaders::Browser(b)) = ytm.auth_headers().unwrap() else { panic!("browser credentials") };
        assert_eq!(b.cookie, cookie);

        // An answer to another session (signed in again meanwhile) is ignored.
        let other = vec!["SIDCC=STRANGER; domain=.youtube.com".to_owned()];
        ytm.absorb_cookies("music.youtube.com", "SAPISID=someone-else", &other);
        assert!(!ytm.browser_cookie().unwrap().contains("STRANGER"));

        // YouTube clearing LOGIN_INFO is remembered for the explanation.
        let cleared =
            vec!["LOGIN_INFO=; Domain=.youtube.com; Expires=Thu, 01-Jan-1970 00:00:10 GMT; Path=/".to_owned()];
        ytm.absorb_cookies("music.youtube.com", &cookie, &cleared);
        assert!(ytm.cookies_cleared.load(Ordering::SeqCst));
        assert!(ytm.browser_cookie().unwrap().contains("LOGIN_INFO=AF:1"));
        let message = ended_message(AuthMethod::BrowserHeaders, true, &rejected());
        assert!(message.contains("renewed them"), "{message}");
        cleanup(&paths);
    }

    #[test]
    fn ended_messages_name_the_likely_cause() {
        let e = rejected();
        assert!(ended_message(AuthMethod::Cookies, false, &e).contains("copied cookies"));
        assert!(ended_message(AuthMethod::Browser, false, &e).contains("signed out of Google"));
        assert!(ended_message(AuthMethod::OAuth, false, &e).contains("OAuth"));
        assert!(ended_message(AuthMethod::Browser, false, &e).ends_with(
            "Sign in again. (YouTube rejected the credentials (HTTP 401): invalid authentication credentials)"
        ));
    }

    #[test]
    fn idle_status_names_the_browser_to_open() {
        let edge = || Some(browser_login::BrowserExe { name: "Microsoft Edge", path: "msedge.exe".into() });
        let idle = with_default_browser(BrowserLoginState::default(), edge);
        assert_eq!(idle.browser.as_deref(), Some("Microsoft Edge"));
        assert_eq!(with_default_browser(BrowserLoginState::default(), || None).browser, None);
        // A finished or running flow keeps the browser it used.
        let failed =
            BrowserLoginState { state: BrowserLoginPhase::Failed, browser: Some("Brave".into()), ..Default::default() };
        assert_eq!(with_default_browser(failed, edge).browser.as_deref(), Some("Brave"));
        let running = BrowserLoginState { state: BrowserLoginPhase::WaitingForUser, ..Default::default() };
        assert_eq!(with_default_browser(running, edge).browser, None);
    }

    #[test]
    fn browser_login_final_states() {
        let signed_in = || Ok(FlowEnd::SignedIn { cookie: "SAPISID=x".into(), user_agent: Some("UA".into()) });
        let done = finish_state("Microsoft Edge", signed_in(), |c, ua| {
            assert_eq!((c.as_str(), ua.as_deref()), ("SAPISID=x", Some("UA")));
            Ok(status("Ada"))
        });
        assert_eq!(done.state, BrowserLoginPhase::Done);
        assert_eq!(done.browser.as_deref(), Some("Microsoft Edge"));
        assert_eq!(done.message.as_deref(), Some("Signed in as Ada"));
        assert!(done.step.is_none());
        assert!(done.status.is_some_and(|s| s.signed_in));

        let rejected = finish_state("Brave", signed_in(), |_, _| Err(GengfiError::auth("expired")));
        assert_eq!(rejected.state, BrowserLoginPhase::Failed);
        assert!(rejected.message.unwrap().contains("expired"));

        let never = |_: String, _: Option<String>| -> Result<AuthStatus> { panic!("must not install") };
        assert_eq!(finish_state("b", Ok(FlowEnd::Cancelled), never).state, BrowserLoginPhase::Cancelled);
        let none = finish_state("b", Ok(FlowEnd::NoSession), never);
        assert_eq!(
            (none.state, none.message.as_deref()),
            (BrowserLoginPhase::Failed, Some(browser_login::NO_SESSION_MESSAGE))
        );
        assert_eq!(finish_state("b", Ok(FlowEnd::TimedOut), never).state, BrowserLoginPhase::Failed);
        assert!(
            finish_state("Brave", Ok(FlowEnd::ClosedImmediately), never).message.unwrap().starts_with("Brave closed")
        );
        let err = finish_state("b", Err(GengfiError::unsupported("policy")), never);
        assert_eq!((err.state, err.message.as_deref()), (BrowserLoginPhase::Failed, Some("policy")));
        let c = finish_state("b", Err(GengfiError::new(ErrorKind::Cancelled, "x")), never);
        assert_eq!(c.state, BrowserLoginPhase::Cancelled);
    }

    #[test]
    fn browser_login_progress() {
        let mut st = BrowserLoginState {
            state: BrowserLoginPhase::WaitingForUser,
            step: Some(BrowserLoginStep::SignIn),
            message: Some(sign_in_message("Brave")),
            ..Default::default()
        };
        assert!(st.message.as_deref().unwrap().contains("Brave window"));
        apply_event(&mut st, "Brave", FlowEvent::CloseRequested { posted: false });
        assert_eq!(st.message.as_deref(), Some("Close the Brave window to continue."));
        assert_eq!(st.step, Some(BrowserLoginStep::SignIn));
        apply_event(&mut st, "Brave", FlowEvent::CloseRequested { posted: true });
        apply_event(&mut st, "Brave", FlowEvent::Harvesting);
        assert_eq!((st.step, st.message.as_deref()), (Some(BrowserLoginStep::Harvest), Some("Reading your session…")));
        assert!(st.is_active());
    }

    #[test]
    fn idle_slot_and_cancel_without_flow() {
        let slot = BrowserLoginSlot::default();
        assert_eq!(slot.state.state, BrowserLoginPhase::Idle);
        assert!(!slot.state.is_active() && slot.control.is_none());
    }
}
