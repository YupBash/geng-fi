//! [`AccountService`] implementation: login with browser headers / cookies.txt,
//! the experimental OAuth device flow, validation and logout.

use crate::YtMusic;
use crate::auth::cookies_txt::parse_cookies_txt;
use crate::auth::headers::parse_browser_headers;
use crate::auth::oauth::{self, OAuthClient, PollOutcome};
use crate::auth::{AuthHeaders, BrowserCredentials, SecretStore, StoredCredentials};
use legato_innertube::{parse, request};
use legato_model::service::{AccountService, AuthMethod, AuthStatus, DeviceCode, OAuthPoll};
use legato_model::time::now_secs;
use legato_model::{AccountInfo, ErrorKind, LegatoError, Result};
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
            LegatoError::auth("YouTube Music did not recognize these credentials (signed out or expired)")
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

    fn login_browser(&self, creds: BrowserCredentials, method: AuthMethod) -> Result<AuthStatus> {
        let account = self.validate(&AuthHeaders::Browser(creds.clone()))?;
        tracing::info!(method = ?method, "signed in to YouTube Music");
        self.install(
            StoredCredentials { method, browser: Some(creds), oauth: None, account: Some(account) },
            None,
        )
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
            return Err(LegatoError::invalid("OAuth needs a client id and a client secret"));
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
                return Err(LegatoError::invalid("no OAuth sign-in in progress"));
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

    fn logout(&self) -> Result<()> {
        self.secrets.clear()?;
        *self.auth.write() = AuthState::default();
        *self.oauth_pending.lock() = None;
        self.clear_cache();
        Ok(())
    }
}
