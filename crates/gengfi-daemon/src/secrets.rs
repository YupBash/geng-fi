//! Credential storage: DPAPI-encrypted file on Windows, plain file elsewhere.

use gengfi_model::Result;
use gengfi_ytm::{FileSecretStore, SecretStore};
use std::path::PathBuf;

/// Encrypts the blob with DPAPI (current Windows user) before writing it.
pub struct DpapiSecretStore {
    file: FileSecretStore,
}

impl DpapiSecretStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { file: FileSecretStore::new(path) }
    }
}

impl SecretStore for DpapiSecretStore {
    fn load(&self) -> Result<Option<Vec<u8>>> {
        match self.file.load()? {
            Some(cipher) => gengfi_win::dpapi::unprotect(&cipher).map(Some),
            None => Ok(None),
        }
    }

    fn save(&self, data: &[u8]) -> Result<()> {
        let cipher = gengfi_win::dpapi::protect(data)?;
        self.file.save(&cipher)
    }

    fn clear(&self) -> Result<()> {
        self.file.clear()
    }
}

/// The platform's preferred store for `path`.
pub fn platform_store(path: PathBuf) -> Box<dyn SecretStore> {
    if gengfi_win::dpapi::is_supported() {
        Box::new(DpapiSecretStore::new(path))
    } else {
        Box::new(FileSecretStore::new(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_store_roundtrip() {
        let dir = std::env::temp_dir().join(format!("geng-fi-service-secrets-{}", std::process::id()));
        let path = dir.join("creds.bin");
        let store = platform_store(path.clone());
        assert!(store.load().unwrap().is_none());
        store.save(b"secret value").unwrap();
        assert_eq!(store.load().unwrap().as_deref(), Some(&b"secret value"[..]));
        if gengfi_win::dpapi::is_supported() {
            let raw = std::fs::read(&path).unwrap();
            assert!(!raw.windows(6).any(|w| w == b"secret"), "stored in clear text");
        }
        store.clear().unwrap();
        assert!(store.load().unwrap().is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
