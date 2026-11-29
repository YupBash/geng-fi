//! Starting the daemon on demand (used by the GUI and the CLI).

use crate::Client;
use gengfi_model::paths::AppPaths;
use gengfi_model::{GengfiError, Result};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// File name of the daemon executable.
pub const DAEMON_EXE: &str = if cfg!(windows) { "geng-fi-service.exe" } else { "geng-fi-service" };

/// Locates the daemon executable: next to the current executable first, then on PATH.
pub fn find_daemon_exe() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let candidate = dir.join(DAEMON_EXE);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths).map(|d| d.join(DAEMON_EXE)).find(|p| p.is_file())
    })
}

/// Spawns the daemon fully detached (no console window, survives the parent).
pub fn spawn_daemon(exe: &Path) -> Result<u32> {
    let mut cmd = Command::new(exe);
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    let child = cmd.spawn().map_err(|e| GengfiError::io(format!("cannot start {}: {e}", exe.display())))?;
    Ok(child.id())
}

/// Returns a client for the running daemon, starting it if needed and waiting up
/// to `timeout` for its API to come up.
pub fn ensure_daemon(paths: &AppPaths, timeout: Duration) -> Result<Client> {
    if let Ok(client) = Client::discover_in(paths) {
        return Ok(client);
    }
    let exe = find_daemon_exe()
        .ok_or_else(|| GengfiError::not_found(format!("{DAEMON_EXE} not found next to this program or on PATH")))?;
    spawn_daemon(&exe)?;
    let deadline = Instant::now() + timeout;
    let mut last_err = GengfiError::network("daemon did not start");
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(150));
        match Client::discover_in(paths) {
            Ok(client) => return Ok(client),
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}
