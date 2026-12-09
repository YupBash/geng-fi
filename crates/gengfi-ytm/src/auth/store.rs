//! Persistence of credentials through a pluggable [`SecretStore`].

use super::{BrowserCredentials, OAuthTokens};
use gengfi_model::service::AuthMethod;
use gengfi_model::{AccountInfo, GengfiError, Result};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::PathBuf;

/// Opaque blob storage for credentials. The daemon injects a DPAPI-encrypted
/// implementation on Windows; [`FileSecretStore`] stores the bytes as is.
pub trait SecretStore: Send + Sync {
    /// Returns the stored blob, `None` when nothing is stored.
    fn load(&self) -> Result<Option<Vec<u8>>>;
    /// Replaces the stored blob.
    fn save(&self, data: &[u8]) -> Result<()>;
    /// Removes the stored blob (idempotent).
    fn clear(&self) -> Result<()>;
}

/// Plain file store (atomic writes). Suitable for tests and non-Windows builds.
#[derive(Clone, Debug)]
pub struct FileSecretStore {
    path: PathBuf,
}

impl FileSecretStore {
    /// Store backed by the file at `path` (created on first save).
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }
}

impl SecretStore for FileSecretStore {
    fn load(&self) -> Result<Option<Vec<u8>>> {
        match std::fs::read(&self.path) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn save(&self, data: &[u8]) -> Result<()> {
        gengfi_model::paths::write_atomic(&self.path, data)
    }

    fn clear(&self) -> Result<()> {
        match std::fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

/// Serialized credentials (JSON inside the secret store).
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StoredCredentials {
    /// How the credentials were obtained.
    pub method: AuthMethod,
    /// Browser headers / cookies.txt credentials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser: Option<BrowserCredentials>,
    /// OAuth tokens (with the client used to obtain them).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth: Option<OAuthTokens>,
    /// Account validated at login time (shown before the first refresh).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountInfo>,
    /// YouTube ended this session (see [`gengfi_model::service::AuthStatus::expired`]).
    #[serde(default)]
    pub expired: bool,
}

impl fmt::Debug for StoredCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredCredentials")
            .field("method", &self.method)
            .field("browser", &self.browser)
            .field("oauth", &self.oauth)
            .field("account", &self.account.as_ref().map(|a| &a.name))
            .field("expired", &self.expired)
            .finish()
    }
}

impl StoredCredentials {
    /// Loads credentials from `store` (`None` when empty). A corrupt blob is
    /// reported as a `Parse` error.
    pub fn load(store: &dyn SecretStore) -> Result<Option<Self>> {
        let Some(bytes) = store.load()? else { return Ok(None) };
        if bytes.is_empty() {
            return Ok(None);
        }
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| GengfiError::parse(format!("stored credentials are unreadable: {e}")))
    }

    /// Saves the credentials into `store`.
    pub fn save(&self, store: &dyn SecretStore) -> Result<()> {
        store.save(&serde_json::to_vec(self)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_store_roundtrip() {
        let dir = std::env::temp_dir().join(format!("gengfi-ytm-store-{}", std::process::id()));
        let store = FileSecretStore::new(dir.join("creds.bin"));
        assert!(StoredCredentials::load(&store).unwrap().is_none());
        let creds = StoredCredentials {
            method: AuthMethod::BrowserHeaders,
            browser: Some(BrowserCredentials::from_cookie("SAPISID=secret1").unwrap()),
            ..Default::default()
        };
        creds.save(&store).unwrap();
        assert_eq!(StoredCredentials::load(&store).unwrap(), Some(creds.clone()));
        assert!(!format!("{creds:?}").contains("secret1"));
        store.clear().unwrap();
        store.clear().unwrap();
        assert!(store.load().unwrap().is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
