//! Session persistence: the queue, position and modes saved to
//! `paths.session_file()` and restored (paused) at startup.

use crate::queue::QueueState;
use gengfi_model::paths::write_atomic;
use gengfi_model::{GengfiError, RepeatMode, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Current on-disk format version.
pub const SESSION_VERSION: u32 = 1;

/// Upper bound on the session file size accepted when loading.
const MAX_SESSION_BYTES: u64 = 64 * 1024 * 1024;

/// Persisted player session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub version: u32,
    pub queue: QueueState,
    pub position_ms: u64,
    pub volume: u8,
    pub muted: bool,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub autoplay: bool,
    /// Unix ms of the save.
    pub saved_at_ms: u64,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            version: SESSION_VERSION,
            queue: QueueState::default(),
            position_ms: 0,
            volume: 60,
            muted: false,
            shuffle: false,
            repeat: RepeatMode::Off,
            autoplay: true,
            saved_at_ms: 0,
        }
    }
}

impl Session {
    /// Loads a session; `Ok(None)` when the file does not exist.
    pub fn load(path: &Path) -> Result<Option<Session>> {
        let meta = match std::fs::metadata(path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        if meta.len() > MAX_SESSION_BYTES {
            return Err(GengfiError::invalid("session file too large"));
        }
        let bytes = std::fs::read(path)?;
        let session: Session = serde_json::from_slice(&bytes)?;
        if session.version > SESSION_VERSION {
            return Err(GengfiError::unsupported(format!(
                "session format v{} is newer than supported",
                session.version
            )));
        }
        Ok(Some(session))
    }

    /// Writes the session atomically.
    pub fn save(&self, path: &Path) -> Result<()> {
        let bytes = serde_json::to_vec(self)?;
        write_atomic(path, &bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queue::QueueStateItem;
    use gengfi_plugin::testing::sample_track;

    #[test]
    fn roundtrip_and_missing_file() {
        let dir = std::env::temp_dir().join(format!("gengfi-session-test-{}", std::process::id()));
        let path = dir.join("session.json");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(Session::load(&path).unwrap(), None);
        let s = Session {
            queue: QueueState {
                items: vec![QueueStateItem {
                    track: sample_track("aaaaaaaaaaa", "A", "X"),
                    origin: None,
                    added: false,
                }],
                shuffled: None,
                current: Some(0),
            },
            position_ms: 1234,
            volume: 33,
            repeat: RepeatMode::All,
            ..Default::default()
        };
        s.save(&path).unwrap();
        assert_eq!(Session::load(&path).unwrap(), Some(s));
        std::fs::write(&path, b"{not json").unwrap();
        assert!(Session::load(&path).is_err());
        std::fs::write(&path, br#"{"volume": 5}"#).unwrap();
        assert_eq!(Session::load(&path).unwrap().unwrap().volume, 5);
        let _ = std::fs::remove_dir_all(dir);
    }
}
