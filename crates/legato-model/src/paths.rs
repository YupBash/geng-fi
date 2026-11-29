//! Standard locations and the daemon runtime file.
//!
//! Default layout on Windows:
//!
//! | purpose  | path                                   |
//! |----------|----------------------------------------|
//! | config   | `%APPDATA%\Legato\config\config.toml`   |
//! | data     | `%LOCALAPPDATA%\Legato\data\` (session, credentials, api token, extension data) |
//! | cache    | `%LOCALAPPDATA%\Legato\cache\` (metadata, artwork, audio) |
//! | logs     | `%LOCALAPPDATA%\Legato\data\logs\`      |
//! | runtime  | `%LOCALAPPDATA%\Legato\data\runtime.json` (port + token of the running daemon) |
//!
//! Setting the `LEGATO_HOME` environment variable switches to a portable layout
//! rooted at that directory (used by tests and portable installs).

use crate::error::{LegatoError, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const HOME_ENV: &str = "LEGATO_HOME";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub log_dir: PathBuf,
}

impl AppPaths {
    /// Resolves the paths from `LEGATO_HOME` or the OS standard directories.
    pub fn discover() -> Result<Self> {
        if let Some(home) = std::env::var_os(HOME_ENV).filter(|v| !v.is_empty()) {
            return Ok(Self::portable(PathBuf::from(home)));
        }
        let dirs = directories::ProjectDirs::from("", "", crate::APP_NAME)
            .ok_or_else(|| LegatoError::io("cannot determine the user's home directory"))?;
        let data_dir = dirs.data_local_dir().to_path_buf();
        Ok(Self {
            config_dir: dirs.config_dir().to_path_buf(),
            log_dir: data_dir.join("logs"),
            data_dir,
            cache_dir: dirs.cache_dir().to_path_buf(),
        })
    }

    /// Portable layout: everything below `root`.
    pub fn portable(root: PathBuf) -> Self {
        Self {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            cache_dir: root.join("cache"),
            log_dir: root.join("data").join("logs"),
        }
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("config.toml")
    }
    pub fn runtime_file(&self) -> PathBuf {
        self.data_dir.join("runtime.json")
    }
    pub fn session_file(&self) -> PathBuf {
        self.data_dir.join("session.json")
    }
    pub fn credentials_file(&self) -> PathBuf {
        self.data_dir.join("credentials.bin")
    }
    pub fn extensions_data_dir(&self) -> PathBuf {
        self.data_dir.join("extensions")
    }
    pub fn scripts_dir(&self) -> PathBuf {
        self.config_dir.join("scripts")
    }
    pub fn metadata_cache_dir(&self) -> PathBuf {
        self.cache_dir.join("metadata")
    }
    pub fn artwork_cache_dir(&self) -> PathBuf {
        self.cache_dir.join("artwork")
    }
    pub fn audio_cache_dir(&self) -> PathBuf {
        self.cache_dir.join("audio")
    }

    /// Creates all directories (idempotent).
    pub fn ensure(&self) -> Result<()> {
        for d in [&self.config_dir, &self.data_dir, &self.cache_dir, &self.log_dir] {
            fs::create_dir_all(d)?;
        }
        Ok(())
    }
}

/// Written by the daemon once its API is listening; read by clients to connect.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeInfo {
    pub pid: u32,
    /// Base URL of the local API, e.g. `http://127.0.0.1:38411`.
    pub base_url: String,
    pub port: u16,
    /// Bearer token required by the API.
    pub token: String,
    pub version: String,
    pub api_version: u32,
    /// Unix seconds.
    pub started_at: u64,
}

impl RuntimeInfo {
    pub fn read(path: &Path) -> Result<Self> {
        let bytes = fs::read(path)?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub fn write(&self, path: &Path) -> Result<()> {
        write_atomic(path, serde_json::to_vec_pretty(self)?.as_slice())
    }
}

/// Writes `bytes` to `path` atomically (temp file in the same directory + rename),
/// so readers never observe a half-written file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().ok_or_else(|| LegatoError::io("path has no parent directory"))?;
    fs::create_dir_all(dir)?;
    let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = dir.join(format!(".{file_name}.{}.tmp", std::process::id()));
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    // On Windows `rename` replaces an existing destination (MoveFileExW with
    // MOVEFILE_REPLACE_EXISTING under the hood).
    fs::rename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_layout_and_runtime_roundtrip() {
        let root = std::env::temp_dir().join(format!("legato-paths-test-{}", std::process::id()));
        let paths = AppPaths::portable(root.clone());
        paths.ensure().unwrap();
        assert!(paths.config_file().ends_with("config/config.toml") || paths.config_file().ends_with("config\\config.toml"));
        let info = RuntimeInfo { pid: 1, base_url: "http://127.0.0.1:1".into(), port: 1, token: "t".into(), ..Default::default() };
        info.write(&paths.runtime_file()).unwrap();
        assert_eq!(RuntimeInfo::read(&paths.runtime_file()).unwrap(), info);
        // Overwrite works.
        let info2 = RuntimeInfo { pid: 2, ..info };
        info2.write(&paths.runtime_file()).unwrap();
        assert_eq!(RuntimeInfo::read(&paths.runtime_file()).unwrap().pid, 2);
        let _ = fs::remove_dir_all(root);
    }
}
