//! Starting the daemon on demand (used by the GUI and the CLI).

use crate::Client;
use gengfi_model::paths::AppPaths;
use gengfi_model::{GengfiError, Result};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// File name of the daemon executable.
pub const DAEMON_EXE: &str = if cfg!(windows) { "geng-fi-service.exe" } else { "geng-fi-service" };
/// The all-in-one executable (GUI + daemon), which runs the daemon with [`SERVICE_ARG`].
pub const APP_EXE: &str = if cfg!(windows) { "geng-fi.exe" } else { "gengfi" };
/// First argument that makes [`APP_EXE`] run the daemon instead of the window.
pub const SERVICE_ARG: &str = "--service";

/// How to start the daemon: an executable and its leading arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DaemonCommand {
    pub exe: PathBuf,
    pub args: Vec<String>,
}

/// Locates the daemon: `geng-fi-service` next to the current executable, then
/// the all-in-one `geng-fi` there (`--service`), then `geng-fi-service` on PATH.
pub fn find_daemon() -> Option<DaemonCommand> {
    let dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
    if let Some(dir) = &dir {
        let service = dir.join(DAEMON_EXE);
        if service.is_file() {
            return Some(DaemonCommand { exe: service, args: Vec::new() });
        }
        let app = dir.join(APP_EXE);
        if app.is_file() {
            return Some(DaemonCommand { exe: app, args: vec![SERVICE_ARG.to_owned()] });
        }
    }
    std::env::var_os("PATH")
        .and_then(|paths| std::env::split_paths(&paths).map(|d| d.join(DAEMON_EXE)).find(|p| p.is_file()))
        .map(|exe| DaemonCommand { exe, args: Vec::new() })
}

/// Spawns the daemon fully detached (no console window, survives the parent).
pub fn spawn_daemon(daemon: &DaemonCommand) -> Result<u32> {
    let exe = &daemon.exe;
    let mut cmd = Command::new(exe);
    cmd.args(&daemon.args);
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

/// Waits up to `timeout` for a daemon that is starting (in this process).
pub fn wait_daemon(paths: &AppPaths, timeout: Duration) -> Result<Client> {
    let deadline = Instant::now() + timeout;
    loop {
        match Client::discover_in(paths) {
            Ok(client) => return Ok(client),
            Err(e) if Instant::now() >= deadline => return Err(e),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

/// Returns a client for the running daemon, starting it if needed and waiting up
/// to `timeout` for its API to come up.
pub fn ensure_daemon(paths: &AppPaths, timeout: Duration) -> Result<Client> {
    if let Ok(client) = Client::discover_in(paths) {
        return Ok(client);
    }
    let daemon = find_daemon()
        .ok_or_else(|| GengfiError::not_found(format!("{DAEMON_EXE} not found next to this program or on PATH")))?;
    spawn_daemon(&daemon)?;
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
