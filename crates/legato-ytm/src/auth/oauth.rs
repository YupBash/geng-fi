//! EXPERIMENTAL OAuth 2.0 device flow with a user-provided Google Cloud client
//! ("TVs and Limited Input devices" client id + secret).
//!
//! This module only builds form bodies and interprets Google's JSON answers; the
//! HTTP calls are made by the account service through the transport, so nothing
//! here touches the network (and tests never call Google).

use legato_model::{LegatoError, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;

/// Device authorization endpoint.
pub const DEVICE_CODE_URL: &str = "https://oauth2.googleapis.com/device/code";
/// Token endpoint (device code polling and refresh).
pub const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
/// Requested scope.
pub const SCOPE: &str = "https://www.googleapis.com/auth/youtube";
/// Grant type of the device code poll.
pub const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

/// A user-provided OAuth client.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthClient {
    /// Client id (`….apps.googleusercontent.com`).
    pub client_id: String,
    /// Client secret.
    pub client_secret: String,
}

impl fmt::Debug for OAuthClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthClient")
            .field("client_id", &self.client_id)
            .field("client_secret", &"<redacted>")
            .finish()
    }
}

/// Tokens obtained through the device flow.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthTokens {
    /// Client used to obtain (and refresh) the tokens.
    pub client: OAuthClient,
    /// Short-lived access token.
    pub access_token: String,
    /// Long-lived refresh token.
    pub refresh_token: String,
    /// Unix time (seconds) when the access token expires.
    pub expires_at: u64,
}

impl fmt::Debug for OAuthTokens {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthTokens")
            .field("client", &self.client)
            .field("access_token", &"<redacted>")
            .field("refresh_token", &"<redacted>")
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

impl OAuthTokens {
    /// `true` when the access token expires within a minute of `now_secs`.
    pub fn needs_refresh(&self, now_secs: u64) -> bool {
        now_secs + 60 >= self.expires_at
    }
}

/// Answer of the device authorization endpoint.
#[derive(Clone, PartialEq, Eq)]
pub struct DeviceAuthorization {
    /// Secret code used to poll the token endpoint.
    pub device_code: String,
    /// Code the user types at `verification_url`.
    pub user_code: String,
    /// Page where the user enters the code.
    pub verification_url: String,
    /// Lifetime of the codes, in seconds.
    pub expires_in: u64,
    /// Minimum polling interval, in seconds.
    pub interval: u64,
}

impl fmt::Debug for DeviceAuthorization {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceAuthorization")
            .field("device_code", &"<redacted>")
            .field("user_code", &self.user_code)
            .field("verification_url", &self.verification_url)
            .field("expires_in", &self.expires_in)
            .field("interval", &self.interval)
            .finish()
    }
}

/// Interpretation of a token endpoint answer while polling.
#[derive(Clone, PartialEq, Eq)]
pub enum PollOutcome {
    /// The user approved: tokens issued.
    Tokens(OAuthTokens),
    /// Not approved yet.
    Pending,
    /// Polling too fast: increase the interval by 5 s.
    SlowDown,
    /// The device code expired.
    Expired,
    /// The user refused.
    Denied,
}

impl fmt::Debug for PollOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PollOutcome::Tokens(t) => f.debug_tuple("Tokens").field(t).finish(),
            PollOutcome::Pending => f.write_str("Pending"),
            PollOutcome::SlowDown => f.write_str("SlowDown"),
            PollOutcome::Expired => f.write_str("Expired"),
            PollOutcome::Denied => f.write_str("Denied"),
        }
    }
}

/// Form body of the device authorization request.
pub fn device_code_form(client: &OAuthClient) -> String {
    crate::util::form_encode([("client_id", client.client_id.as_str()), ("scope", SCOPE)])
}

/// Form body of a device-code poll.
pub fn poll_form(client: &OAuthClient, device_code: &str) -> String {
    crate::util::form_encode([
        ("client_id", client.client_id.as_str()),
        ("client_secret", client.client_secret.as_str()),
        ("device_code", device_code),
        ("grant_type", DEVICE_GRANT),
    ])
}

/// Form body of a refresh-token grant.
pub fn refresh_form(tokens: &OAuthTokens) -> String {
    crate::util::form_encode([
        ("client_id", tokens.client.client_id.as_str()),
        ("client_secret", tokens.client.client_secret.as_str()),
        ("refresh_token", tokens.refresh_token.as_str()),
        ("grant_type", "refresh_token"),
    ])
}

fn str_field(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned)
}

fn error_of(v: &Value) -> Option<LegatoError> {
    let code = str_field(v, "error")?;
    let desc = str_field(v, "error_description").unwrap_or_default();
    Some(match code.as_str() {
        "invalid_client" | "unauthorized_client" | "invalid_grant" => {
            LegatoError::auth(format!("OAuth: {code} {desc}"))
        }
        _ => LegatoError::invalid(format!("OAuth: {code} {desc}")),
    })
}

/// Parses the device authorization answer.
pub fn parse_device_authorization(v: &Value) -> Result<DeviceAuthorization> {
    if let Some(e) = error_of(v) {
        return Err(e);
    }
    let missing = || LegatoError::parse("OAuth device code response is incomplete");
    Ok(DeviceAuthorization {
        device_code: str_field(v, "device_code").ok_or_else(missing)?,
        user_code: str_field(v, "user_code").ok_or_else(missing)?,
        verification_url: str_field(v, "verification_url")
            .or_else(|| str_field(v, "verification_uri"))
            .ok_or_else(missing)?,
        expires_in: v.get("expires_in").and_then(Value::as_u64).unwrap_or(1800),
        interval: v.get("interval").and_then(Value::as_u64).unwrap_or(5).max(1),
    })
}

/// Parses a token endpoint answer to a device-code poll.
pub fn parse_poll(v: &Value, client: &OAuthClient, now_secs: u64) -> Result<PollOutcome> {
    match str_field(v, "error").as_deref() {
        Some("authorization_pending") => return Ok(PollOutcome::Pending),
        Some("slow_down") => return Ok(PollOutcome::SlowDown),
        Some("expired_token") => return Ok(PollOutcome::Expired),
        Some("access_denied") => return Ok(PollOutcome::Denied),
        Some(_) => return Err(error_of(v).unwrap_or_else(|| LegatoError::auth("OAuth error"))),
        None => {}
    }
    let access_token = str_field(v, "access_token")
        .ok_or_else(|| LegatoError::parse("OAuth token response has no access_token"))?;
    let refresh_token = str_field(v, "refresh_token")
        .ok_or_else(|| LegatoError::parse("OAuth token response has no refresh_token"))?;
    let expires_in = v.get("expires_in").and_then(Value::as_u64).unwrap_or(3600);
    Ok(PollOutcome::Tokens(OAuthTokens {
        client: client.clone(),
        access_token,
        refresh_token,
        expires_at: now_secs + expires_in,
    }))
}

/// Applies a refresh-token grant answer to `tokens` (Google may rotate the
/// refresh token).
pub fn apply_refresh(tokens: &mut OAuthTokens, v: &Value, now_secs: u64) -> Result<()> {
    if let Some(e) = error_of(v) {
        return Err(LegatoError::auth(e.message));
    }
    tokens.access_token = str_field(v, "access_token")
        .ok_or_else(|| LegatoError::parse("OAuth refresh response has no access_token"))?;
    if let Some(rt) = str_field(v, "refresh_token") {
        tokens.refresh_token = rt;
    }
    tokens.expires_at = now_secs + v.get("expires_in").and_then(Value::as_u64).unwrap_or(3600);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn client() -> OAuthClient {
        OAuthClient { client_id: "id.apps".into(), client_secret: "s3cret".into() }
    }

    #[test]
    fn forms() {
        assert_eq!(
            device_code_form(&client()),
            "client_id=id.apps&scope=https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fyoutube"
        );
        assert!(poll_form(&client(), "dc").contains(
            "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code"
        ));
    }

    #[test]
    fn device_code_and_poll() {
        let d = parse_device_authorization(&json!({"device_code":"dc","user_code":"ABC-DEF",
            "verification_url":"https://www.google.com/device","expires_in":1800,"interval":5}))
        .unwrap();
        assert_eq!(d.user_code, "ABC-DEF");
        assert!(parse_device_authorization(&json!({"error":"invalid_client"})).is_err());

        let c = client();
        assert_eq!(parse_poll(&json!({"error":"authorization_pending"}), &c, 0).unwrap(), PollOutcome::Pending);
        assert_eq!(parse_poll(&json!({"error":"slow_down"}), &c, 0).unwrap(), PollOutcome::SlowDown);
        assert_eq!(parse_poll(&json!({"error":"expired_token"}), &c, 0).unwrap(), PollOutcome::Expired);
        assert_eq!(parse_poll(&json!({"error":"access_denied"}), &c, 0).unwrap(), PollOutcome::Denied);
        let PollOutcome::Tokens(mut t) = parse_poll(
            &json!({"access_token":"at","refresh_token":"rt","expires_in":3599}), &c, 100).unwrap()
        else {
            panic!("expected tokens")
        };
        assert_eq!(t.expires_at, 3699);
        assert!(!t.needs_refresh(100));
        assert!(t.needs_refresh(3650));
        apply_refresh(&mut t, &json!({"access_token":"at2","expires_in":10}), 200).unwrap();
        assert_eq!((t.access_token.as_str(), t.refresh_token.as_str(), t.expires_at), ("at2", "rt", 210));
        assert!(apply_refresh(&mut t, &json!({"error":"invalid_grant"}), 0).is_err());
        let dbg = format!("{t:?}");
        assert!(!dbg.contains("at2") && !dbg.contains("s3cret"));
    }
}
