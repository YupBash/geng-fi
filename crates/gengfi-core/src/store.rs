//! Small JSON files owned by the engine (playback settings, blocklist) and the
//! shared HTTP agent used for third-party lookups.

use gengfi_model::Result;
use gengfi_model::paths::write_atomic;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::path::Path;
use std::time::Duration;

/// Largest settings-style file accepted when loading.
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;

/// Loads `path` as JSON. Missing, oversized or invalid files yield `None`
/// (invalid ones are logged).
pub fn load_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > MAX_FILE_BYTES {
        tracing::warn!("ignoring oversized {}", path.display());
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    match serde_json::from_slice(&bytes) {
        Ok(v) => Some(v),
        Err(e) => {
            tracing::warn!("ignoring invalid {}: {e}", path.display());
            None
        }
    }
}

/// Saves `value` as pretty JSON, atomically.
pub fn save_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(value)?;
    write_atomic(path, &bytes)
}

/// HTTP agent for third-party APIs (SponsorBlock, lyrics): Windows certificate
/// store, status codes returned as values, short timeouts, no redirects
/// outside what the caller expects.
pub fn http_agent(timeout: Duration) -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .http_status_as_error(false)
        .timeout_global(Some(timeout))
        .timeout_connect(Some(Duration::from_secs(5)))
        .max_redirects(2)
        .user_agent(format!("{}/{}", gengfi_model::DISPLAY_NAME, env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_round_trip_and_invalid() {
        let dir = std::env::temp_dir().join(format!("gengfi-store-{}", std::process::id()));
        let path = dir.join("x.json");
        save_json(&path, &vec![1, 2, 3]).unwrap();
        assert_eq!(load_json::<Vec<i32>>(&path), Some(vec![1, 2, 3]));
        std::fs::write(&path, b"{nope").unwrap();
        assert_eq!(load_json::<Vec<i32>>(&path), None);
        assert_eq!(load_json::<Vec<i32>>(&dir.join("missing.json")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
