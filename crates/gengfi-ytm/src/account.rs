//! [`AccountService`] implementation: login with browser headers / cookies.txt,
//! the experimental OAuth device flow, validation and logout.

use crate::YtMusic;
use crate::auth::browser_login::{self, BrowserSession, FlowControl, FlowEnd, FlowEvent, FlowTiming};
use crate::auth::cookies_txt::parse_cookies_txt;
use crate::auth::headers::parse_browser_headers;
use crate::auth::oauth::{self, OAuthClient, PollOutcome};
use crate::auth::{AuthHeaders, BrowserCredentials, SecretStore, StoredCredentials};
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
                    signed_in: creds.account.is_some(),
                    account: creds.account.clone(),
                    error: None,
                };
                Self { creds: Some(creds), status }
            }
            Ok(_) => Self::default(),
            Err(e) => {
                tracing::warn!("ignoring stored credentials: {e}");
                Self { creds: None, status: AuthStatus { error: Some(e.message), ..Default::default() } }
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

/// Message of the sign-in step.
fn sign_in_message(browser: &str) -> String {
    format!(
        "Sign in to Google in the {browser} window that opened. Geng-fi detects when YouTube Music has loaded and finishes on its own."
    )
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
    // Stops anything still running and deletes the temporary profile.
    drop(session);
    if matches!(end, Ok(FlowEnd::SignedIn { .. })) {
        slot.lock().state.message = Some("Signed in, checking the account…".to_owned());
    }
    let state = finish_state(browser, end, |cookie, user_agent| {
        let ytm = ytm.upgrade().ok_or_else(|| GengfiError::internal("the backend is shutting down"))?;
        let mut creds = BrowserCredentials::from_cookie(cookie)?;
        creds.user_agent = user_agent;
        ytm.login_browser(creds, AuthMethod::BrowserHeaders)
    });
    tracing::info!(state = ?state.state, "browser sign-in finished");
    let mut slot = slot.lock();
    slot.state = state;
    slot.control = None;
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
        if let Some(c) = snapshot
            && let Err(e) = c.save(self.secrets.as_ref())
        {
            tracing::warn!("cannot persist refreshed OAuth tokens: {e}");
        }
        Ok(Some(AuthHeaders::Bearer(tokens.access_token)))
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
        creds.save(self.secrets.as_ref())?;
        let status = AuthStatus {
            method: creds.method,
            signed_in: creds.account.is_some() && error.is_none(),
            account: creds.account.clone(),
            error,
        };
        {
            let mut st = self.auth.write();
            st.creds = Some(creds);
            st.status = status.clone();
        }
        self.clear_cache();
        Ok(status)
    }

    pub(crate) fn login_browser(&self, creds: BrowserCredentials, method: AuthMethod) -> Result<AuthStatus> {
        let account = self.validate(&AuthHeaders::Browser(creds.clone()))?;
        tracing::info!(method = ?method, "signed in to YouTube Music");
        self.install(StoredCredentials { method, browser: Some(creds), oauth: None, account: Some(account) }, None)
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
                    StoredCredentials { method: AuthMethod::OAuth, browser: None, oauth: Some(tokens), account },
                    error,
                )?;
                Ok(OAuthPoll::Done { status })
            }
        }
    }

    fn refresh(&self) -> Result<AuthStatus> {
        let auth = match self.auth_headers() {
            Ok(Some(a)) => a,
            Ok(None) => return Ok(self.status()),
            Err(e) if e.kind == ErrorKind::Network => return Err(e),
            Err(e) => {
                let mut st = self.auth.write();
                st.status.signed_in = false;
                st.status.error = Some(e.message);
                return Ok(st.status.clone());
            }
        };
        match self.validate(&auth) {
            Ok(account) => {
                let snapshot = {
                    let mut st = self.auth.write();
                    st.status.signed_in = true;
                    st.status.error = None;
                    st.status.account = Some(account.clone());
                    st.creds.as_mut().map(|c| {
                        c.account = Some(account);
                        c.clone()
                    })
                };
                if let Some(c) = snapshot
                    && let Err(e) = c.save(self.secrets.as_ref())
                {
                    tracing::warn!("cannot persist credentials: {e}");
                }
                Ok(self.status())
            }
            Err(e) if e.kind == ErrorKind::Auth => {
                tracing::warn!("stored YouTube credentials are no longer valid: {}", e.message);
                let mut st = self.auth.write();
                st.status.signed_in = false;
                st.status.error = Some(e.message);
                Ok(st.status.clone())
            }
            Err(e) => Err(e),
        }
    }

    fn browser_login_start(&self) -> Result<BrowserLoginState> {
        let mut slot = self.browser_login.lock();
        if slot.state.is_active() {
            return Ok(slot.state.clone());
        }
        let exe = browser_login::find_browser().ok_or_else(|| {
            GengfiError::unsupported(
                "No supported browser found (Microsoft Edge, Google Chrome, Brave, Vivaldi, Opera or Chromium). \
                 Use one of the manual sign-in methods instead.",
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
        Ok(self.browser_login.lock().state.clone())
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
        self.secrets.clear()?;
        *self.auth.write() = AuthState::default();
        *self.oauth_pending.lock() = None;
        self.clear_cache();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(name: &str) -> AuthStatus {
        AuthStatus {
            method: AuthMethod::BrowserHeaders,
            signed_in: true,
            account: Some(AccountInfo { name: name.into(), ..Default::default() }),
            error: None,
        }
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
