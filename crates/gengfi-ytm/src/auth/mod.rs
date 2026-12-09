//! Authentication: browser credentials (one-click browser sign-in, raw headers,
//! cookies.txt), the experimental
//! OAuth device flow, request header generation and the secret store.
//!
//! Secrets never appear in `Debug` output or logs: every type holding one has a
//! redacting `Debug` implementation.

pub mod browser_login;
pub mod cookie_jar;
pub mod cookies_txt;
pub mod headers;
pub mod oauth;
pub mod sapisid;
pub mod store;

pub use oauth::{OAuthClient, OAuthTokens};
pub use store::{FileSecretStore, SecretStore, StoredCredentials};

use gengfi_model::{GengfiError, Result};
use serde::{Deserialize, Serialize};
use std::fmt;

/// Credentials of a signed-in browser session.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserCredentials {
    /// Full `Cookie` header value.
    pub cookie: String,
    /// `X-Goog-AuthUser` (index of the Google account in the browser), default `"0"`.
    pub authuser: String,
    /// `X-Goog-PageId` (brand account), when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_id: Option<String>,
    /// User-Agent of the browser the cookies come from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,
}

impl fmt::Debug for BrowserCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BrowserCredentials")
            .field("cookie", &format_args!("<redacted, {} bytes>", self.cookie.len()))
            .field("authuser", &self.authuser)
            .field("page_id", &self.page_id.as_ref().map(|_| "<redacted>"))
            .field("user_agent", &self.user_agent)
            .finish()
    }
}

impl BrowserCredentials {
    /// Builds credentials from a `Cookie` header, rejecting cookies without
    /// `SAPISID` / `__Secure-3PAPISID` (not a signed-in session).
    pub fn from_cookie(cookie: impl Into<String>) -> Result<Self> {
        let creds =
            Self { cookie: cookie.into().trim().to_owned(), authuser: "0".to_owned(), page_id: None, user_agent: None };
        creds.validate()?;
        Ok(creds)
    }

    /// Checks that the cookie carries a SAPISID-style cookie.
    pub fn validate(&self) -> Result<()> {
        if self.sapisid().is_none() {
            return Err(GengfiError::invalid(
                "the cookies contain neither SAPISID nor __Secure-3PAPISID: \
                 copy them from a signed-in music.youtube.com request",
            ));
        }
        Ok(())
    }

    /// Value of cookie `name`.
    pub fn cookie_value(&self, name: &str) -> Option<&str> {
        cookie_value(&self.cookie, name)
    }

    /// The SAPISID used for `SAPISIDHASH` (`SAPISID`, else `__Secure-3PAPISID`).
    pub fn sapisid(&self) -> Option<&str> {
        sapisid_of(&self.cookie)
    }

    /// `true` when `cookie_header` belongs to the same sign-in (same SAPISID).
    pub fn same_session(&self, cookie_header: &str) -> bool {
        self.sapisid().is_some_and(|mine| sapisid_of(cookie_header) == Some(mine))
    }

    /// Request headers for a call to `origin` at unix time `ts`.
    pub fn headers(&self, origin: &str, ts: u64) -> Vec<(String, String)> {
        let mut out = vec![("Cookie".to_owned(), self.cookie.clone())];
        if let Some(sapisid) = self.sapisid() {
            let value = sapisid::authorization(
                sapisid,
                self.cookie_value("__Secure-1PAPISID"),
                self.cookie_value("__Secure-3PAPISID"),
                origin,
                ts,
            );
            out.push(("Authorization".to_owned(), value));
        }
        out.push(("X-Goog-AuthUser".to_owned(), self.authuser.clone()));
        out.push(("X-Origin".to_owned(), origin.to_owned()));
        if let Some(page) = &self.page_id {
            out.push(("X-Goog-PageId".to_owned(), page.clone()));
        }
        out
    }
}

/// The SAPISID of a `Cookie` header (`SAPISID`, else `__Secure-3PAPISID`).
fn sapisid_of(cookie_header: &str) -> Option<&str> {
    cookie_value(cookie_header, "SAPISID").or_else(|| cookie_value(cookie_header, "__Secure-3PAPISID"))
}

/// Value of cookie `name` in a `Cookie` header (`a=1; b=2`).
pub fn cookie_value<'a>(cookie_header: &'a str, name: &str) -> Option<&'a str> {
    cookie_header.split(';').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        (k.trim() == name).then(|| v.trim()).filter(|v| !v.is_empty())
    })
}

/// Authentication material attached to an InnerTube request.
#[derive(Clone, PartialEq, Eq)]
pub enum AuthHeaders {
    /// Browser cookies + `SAPISIDHASH`.
    Browser(BrowserCredentials),
    /// OAuth access token (`Authorization: Bearer …`).
    Bearer(String),
}

impl fmt::Debug for AuthHeaders {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AuthHeaders::Browser(c) => f.debug_tuple("Browser").field(c).finish(),
            AuthHeaders::Bearer(_) => f.write_str("Bearer(<redacted>)"),
        }
    }
}

impl AuthHeaders {
    /// HTTP headers for a request to `origin` at unix time `ts`.
    pub fn headers(&self, origin: &str, ts: u64) -> Vec<(String, String)> {
        match self {
            AuthHeaders::Browser(c) => c.headers(origin, ts),
            AuthHeaders::Bearer(token) => {
                vec![("Authorization".to_owned(), format!("Bearer {token}"))]
            }
        }
    }

    /// Brand account page id to send as `context.user.onBehalfOfUser`.
    pub fn page_id(&self) -> Option<&str> {
        match self {
            AuthHeaders::Browser(c) => c.page_id.as_deref(),
            AuthHeaders::Bearer(_) => None,
        }
    }

    /// Browser User-Agent to use instead of the default one.
    pub fn user_agent(&self) -> Option<&str> {
        match self {
            AuthHeaders::Browser(c) => c.user_agent.as_deref(),
            AuthHeaders::Bearer(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_lookup_and_headers() {
        let c = BrowserCredentials::from_cookie("HSID=x; SAPISID=abc; __Secure-3PAPISID=def; __Secure-1PAPISID=ghi")
            .unwrap();
        assert_eq!(c.sapisid(), Some("abc"));
        let h = c.headers(sapisid::MUSIC_ORIGIN, 1);
        let auth = &h.iter().find(|(k, _)| k == "Authorization").unwrap().1;
        assert!(auth.starts_with("SAPISIDHASH 1_"));
        assert!(auth.contains(" SAPISID1PHASH 1_"));
        assert!(auth.contains(" SAPISID3PHASH 1_"));
        assert!(h.iter().any(|(k, v)| k == "X-Goog-AuthUser" && v == "0"));
        let only3p = BrowserCredentials::from_cookie("__Secure-3PAPISID=def").unwrap();
        assert_eq!(only3p.sapisid(), Some("def"));
        assert!(BrowserCredentials::from_cookie("HSID=x; SID=y").is_err());
    }

    #[test]
    fn same_session_compares_the_sapisid() {
        let c = BrowserCredentials::from_cookie("SID=a; SAPISID=abc; SIDCC=1").unwrap();
        assert!(c.same_session("SAPISID=abc; SIDCC=2"));
        assert!(!c.same_session("SAPISID=other"));
        assert!(!c.same_session("SID=a"));
        let only3p = BrowserCredentials::from_cookie("__Secure-3PAPISID=def").unwrap();
        assert!(only3p.same_session("__Secure-3PAPISID=def; x=1"));
    }

    #[test]
    fn debug_redacts() {
        let c = BrowserCredentials::from_cookie("SAPISID=topsecret").unwrap();
        let s = format!("{c:?} {:?} {:?}", AuthHeaders::Browser(c.clone()), AuthHeaders::Bearer("tok123".into()));
        assert!(!s.contains("topsecret"));
        assert!(!s.contains("tok123"));
    }
}
