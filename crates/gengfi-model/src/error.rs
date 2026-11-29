//! Serializable error type shared by every service boundary.
//!
//! Backend crates keep their own rich internal errors and convert them into
//! [`GengfiError`] at trait boundaries, so errors can travel through channels,
//! the local HTTP API and extension hooks unchanged.

use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    /// Connection failure, DNS, TLS, timeout.
    Network,
    /// Non-success HTTP status from a remote service (see message).
    Http,
    /// Missing/expired/invalid credentials, or the action requires sign-in.
    Auth,
    NotFound,
    /// Remote service throttling us (HTTP 429, "unusual traffic").
    RateLimited,
    /// Unexpected response shape (YouTube changed something).
    Parse,
    /// Content exists but cannot be played (region, age gate, removed, DRM, PO token).
    Unavailable,
    /// Stream URL expired (HTTP 403 from the CDN): re-resolve and retry.
    StreamExpired,
    /// Codec / container / feature not supported by this build.
    Unsupported,
    /// Bad command or request parameters.
    InvalidInput,
    Io,
    /// Audio device or decoder failure.
    Audio,
    Cancelled,
    Internal,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GengfiError {
    pub kind: ErrorKind,
    pub message: String,
}

impl GengfiError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self { kind, message: message.into() }
    }
    pub fn network(m: impl Into<String>) -> Self {
        Self::new(ErrorKind::Network, m)
    }
    pub fn http(status: u16, m: impl Into<String>) -> Self {
        Self::new(ErrorKind::Http, format!("HTTP {status}: {}", m.into()))
    }
    pub fn auth(m: impl Into<String>) -> Self {
        Self::new(ErrorKind::Auth, m)
    }
    pub fn not_found(m: impl Into<String>) -> Self {
        Self::new(ErrorKind::NotFound, m)
    }
    pub fn parse(m: impl Into<String>) -> Self {
        Self::new(ErrorKind::Parse, m)
    }
    pub fn unavailable(m: impl Into<String>) -> Self {
        Self::new(ErrorKind::Unavailable, m)
    }
    pub fn unsupported(m: impl Into<String>) -> Self {
        Self::new(ErrorKind::Unsupported, m)
    }
    pub fn invalid(m: impl Into<String>) -> Self {
        Self::new(ErrorKind::InvalidInput, m)
    }
    pub fn io(m: impl Into<String>) -> Self {
        Self::new(ErrorKind::Io, m)
    }
    pub fn audio(m: impl Into<String>) -> Self {
        Self::new(ErrorKind::Audio, m)
    }
    pub fn internal(m: impl Into<String>) -> Self {
        Self::new(ErrorKind::Internal, m)
    }

    /// Whether retrying the same operation later may succeed.
    pub fn is_transient(&self) -> bool {
        matches!(self.kind, ErrorKind::Network | ErrorKind::RateLimited | ErrorKind::StreamExpired)
    }

    /// Suggested HTTP status when this error is returned by the local API.
    pub fn http_status(&self) -> u16 {
        match self.kind {
            ErrorKind::InvalidInput => 400,
            ErrorKind::Auth => 401,
            ErrorKind::NotFound => 404,
            ErrorKind::RateLimited => 429,
            ErrorKind::Unsupported => 501,
            ErrorKind::Network | ErrorKind::Http | ErrorKind::Parse | ErrorKind::StreamExpired => 502,
            ErrorKind::Unavailable => 409,
            ErrorKind::Cancelled => 499,
            ErrorKind::Io | ErrorKind::Audio | ErrorKind::Internal => 500,
        }
    }
}

impl fmt::Display for GengfiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.kind, self.message)
    }
}

impl std::error::Error for GengfiError {}

impl From<std::io::Error> for GengfiError {
    fn from(e: std::io::Error) -> Self {
        GengfiError::io(e.to_string())
    }
}

impl From<serde_json::Error> for GengfiError {
    fn from(e: serde_json::Error) -> Self {
        GengfiError::parse(e.to_string())
    }
}

pub type Result<T, E = GengfiError> = std::result::Result<T, E>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_and_status() {
        let e = GengfiError::auth("sign in required");
        assert_eq!(e.to_string(), "Auth: sign in required");
        assert_eq!(e.http_status(), 401);
        assert!(!e.is_transient());
        assert!(GengfiError::network("x").is_transient());
    }

    #[test]
    fn serde_roundtrip() {
        let e = GengfiError::new(ErrorKind::StreamExpired, "403");
        let s = serde_json::to_string(&e).unwrap();
        assert_eq!(s, r#"{"kind":"stream_expired","message":"403"}"#);
        assert_eq!(serde_json::from_str::<GengfiError>(&s).unwrap(), e);
    }
}
