//! Local API configuration (`[api]` table of `config.toml`).

use legato_model::api::DEFAULT_PORT;
use serde::{Deserialize, Serialize};

/// Settings of the local HTTP API. Every field has a default.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ApiConfig {
    /// Start the API server at all.
    pub enabled: bool,
    /// Loopback address to bind (ignored when `allow_lan`, which binds 0.0.0.0).
    pub bind: String,
    /// TCP port; `0` picks a random free port. A busy port falls back to a random one.
    pub port: u16,
    /// Accept connections from the local network (phones, other PCs). Disables
    /// the `Host` header check; the token is still required.
    pub allow_lan: bool,
    /// Maximum request body size, in KiB.
    pub max_body_kib: u64,
}

impl Default for ApiConfig {
    fn default() -> Self {
        Self { enabled: true, bind: "127.0.0.1".into(), port: DEFAULT_PORT, allow_lan: false, max_body_kib: 1024 }
    }
}

impl ApiConfig {
    /// Body limit in bytes.
    pub fn max_body_bytes(&self) -> usize {
        usize::try_from(self.max_body_kib.saturating_mul(1024)).unwrap_or(usize::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults() {
        let c: ApiConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(c, ApiConfig::default());
        assert_eq!(c.port, 38411);
        assert!(!c.allow_lan);
        assert_eq!(c.max_body_bytes(), 1024 * 1024);
    }
}
