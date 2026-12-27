//! Standard locations and the daemon runtime file.
//!
//! Default layout on Windows:
//!
//! | purpose  | path                                   |
//! |----------|----------------------------------------|
//! | config   | `%APPDATA%\Geng-fi\config\config.toml`   |
//! | data     | `%LOCALAPPDATA%\Geng-fi\data\` (session, credentials, api token, extension data) |
//! | cache    | `%LOCALAPPDATA%\Geng-fi\cache\` (metadata, artwork, audio) |
//! | logs     | `%LOCALAPPDATA%\Geng-fi\data\logs\`      |
//! | runtime  | `%LOCALAPPDATA%\Geng-fi\data\runtime.json` (port + token of the running daemon) |
//!
//! Setting the `GENGFI_HOME` environment variable switches to a portable layout
//! rooted at that directory (used by tests and portable installs).

use crate::error::{GengfiError, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const HOME_ENV: &str = "GENGFI_HOME";
/// Portable-home variable of the app's former name, still honored.
pub const LEGACY_HOME_ENV: &str = "LEGATO_HOME";
/// Directory name used before the app was renamed (migrated on first start).
pub const LEGACY_APP_NAME: &str = "Legato";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub log_dir: PathBuf,
}

impl AppPaths {
    /// Resolves the paths from `GENGFI_HOME` or the OS standard directories.
    pub fn discover() -> Result<Self> {
        for var in [HOME_ENV, LEGACY_HOME_ENV] {
            if let Some(home) = std::env::var_os(var).filter(|v| !v.is_empty()) {
                return Ok(Self::portable(PathBuf::from(home)));
            }
        }
        migrate_legacy_dirs();
        let dirs = directories::ProjectDirs::from("", "", crate::APP_NAME)
            .ok_or_else(|| GengfiError::io("cannot determine the user's home directory"))?;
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
    /// Tracks kept for offline listening (never evicted, unlike the audio cache).
    pub fn offline_dir(&self) -> PathBuf {
        self.data_dir.join("offline")
    }

    /// Creates all directories (idempotent).
    pub fn ensure(&self) -> Result<()> {
        for d in [&self.config_dir, &self.data_dir, &self.cache_dir, &self.log_dir] {
            fs::create_dir_all(d)?;
        }
        // Sign-in, API token and listening history: not for the other users of
        // the computer. (On Windows the user's folders already are private.)
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Not every file system (a USB stick) has permissions.
            let _ = fs::set_permissions(&self.data_dir, fs::Permissions::from_mode(0o700));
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
/// so readers never observe a half-written file. Only the user can read it.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().ok_or_else(|| GengfiError::io("path has no parent directory"))?;
    fs::create_dir_all(dir)?;
    let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // Unique per write: the GUI and the service share one process, and two
    // threads may write the same file at once.
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir.join(format!(".{file_name}.{}.{seq}.tmp", std::process::id()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = options.open(&tmp).and_then(|mut f| {
        f.write_all(bytes)?;
        f.sync_all()
    });
    // On Windows `rename` replaces an existing destination (MoveFileExW with
    // MOVEFILE_REPLACE_EXISTING under the hood).
    written.and_then(|()| fs::rename(&tmp, path)).inspect_err(|_| {
        // A full disk, for instance.
        let _ = fs::remove_file(&tmp);
    })?;
    Ok(())
}

/// Moves the per-user folders of the former app name (`%APPDATA%Legato`,
/// `%LOCALAPPDATA%\Legato`) to the new name once, when the new ones do not
/// exist yet, so settings, sign-in and caches survive the rename. Best effort.
fn migrate_legacy_dirs() {
    let (Some(old), Some(new)) = (
        directories::ProjectDirs::from("", "", LEGACY_APP_NAME),
        directories::ProjectDirs::from("", "", crate::APP_NAME),
    ) else {
        return;
    };
    let roots = |d: &directories::ProjectDirs| {
        [d.config_dir().parent().map(Path::to_path_buf), d.data_local_dir().parent().map(Path::to_path_buf)]
    };
    for (from, to) in roots(&old).into_iter().zip(roots(&new)) {
        if let (Some(from), Some(to)) = (from, to)
            && from != to
            && from.is_dir()
            && !to.exists()
        {
            let _ = std::fs::rename(&from, &to);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_writes_to_one_file_all_succeed() {
        let dir = std::env::temp_dir().join(format!("gengfi-atomic-test-{}", std::process::id()));
        let path = dir.join("same.bin");
        let threads: Vec<_> = (0..16u8)
            .map(|i| {
                let path = path.clone();
                std::thread::spawn(move || {
                    (0..20).map(|_| write_atomic(&path, &vec![i; 64 * 1024]).map_err(|e| e.to_string())).collect()
                })
            })
            .collect();
        for t in threads {
            let results: Vec<std::result::Result<(), String>> = t.join().unwrap();
            assert!(results.iter().all(|r| r.is_ok()), "{results:?}");
        }
        let bytes = fs::read(&path).unwrap();
        assert_eq!(bytes.len(), 64 * 1024);
        assert!(bytes.iter().all(|&b| b == bytes[0]), "a write was torn");
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn other_users_cannot_read_the_data() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("gengfi-private-test-{}", std::process::id()));
        let paths = AppPaths::portable(root.clone());
        paths.ensure().unwrap();
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&paths.data_dir), 0o700);
        write_atomic(&paths.config_file(), b"x").unwrap();
        assert_eq!(mode(&paths.config_file()), 0o600);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn portable_layout_and_runtime_roundtrip() {
        let root = std::env::temp_dir().join(format!("gengfi-paths-test-{}", std::process::id()));
        let paths = AppPaths::portable(root.clone());
        paths.ensure().unwrap();
        assert!(
            paths.config_file().ends_with("config/config.toml") || paths.config_file().ends_with("config\\config.toml")
        );
        let info = RuntimeInfo {
            pid: 1,
            base_url: "http://127.0.0.1:1".into(),
            port: 1,
            token: "t".into(),
            ..Default::default()
        };
        info.write(&paths.runtime_file()).unwrap();
        assert_eq!(RuntimeInfo::read(&paths.runtime_file()).unwrap(), info);
        // Overwrite works.
        let info2 = RuntimeInfo { pid: 2, ..info };
        info2.write(&paths.runtime_file()).unwrap();
        assert_eq!(RuntimeInfo::read(&paths.runtime_file()).unwrap().pid, 2);
        let _ = fs::remove_dir_all(root);
    }
}
