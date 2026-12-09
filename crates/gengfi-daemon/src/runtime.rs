//! Runtime bookkeeping: API token, runtime file, single-instance name and
//! launching the GUI.

use gengfi_model::paths::{AppPaths, RuntimeInfo, write_atomic};
use gengfi_model::{GengfiError, Result, time};
use std::path::{Path, PathBuf};

/// File name of the persisted API token inside the data directory.
pub const TOKEN_FILE: &str = "api_token";
/// Token length in random bytes (hex-encoded to twice as many characters).
const TOKEN_BYTES: usize = 32;

/// Reads `<data>/api_token`, generating and persisting a new one when missing
/// or malformed. A valid token is kept as it is, whoever made it: OBS overlay
/// and `/remote` URLs embed it.
pub fn load_or_create_token(paths: &AppPaths) -> Result<String> {
    let path = paths.data_dir.join(TOKEN_FILE);
    if let Ok(existing) = std::fs::read_to_string(&path) {
        let token = existing.trim();
        if is_valid_token(token) {
            return Ok(token.to_owned());
        }
        tracing::warn!("invalid API token file {}; generating a new token", path.display());
    }
    let token = generate_token()?;
    write_atomic(&path, token.as_bytes())?;
    restrict_permissions(&path);
    Ok(token)
}

/// `TOKEN_BYTES` bytes from the system's secure random generator, as lowercase hex.
pub fn generate_token() -> Result<String> {
    gengfi_win::random::hex(TOKEN_BYTES)
        .map_err(|e| GengfiError::io(format!("no secure random bytes for the API token: {e}")))
}

fn is_valid_token(token: &str) -> bool {
    token.len() >= 32 && token.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Best effort: the data directory already lives in the user's profile
/// (`%LOCALAPPDATA%`), whose ACL only grants the user, SYSTEM and admins. On
/// Unix the file is made owner-only.
fn restrict_permissions(_path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(_path, std::fs::Permissions::from_mode(0o600));
    }
}

/// Builds the runtime record of this process.
pub fn runtime_info(base_url: &str, port: u16, token: &str) -> RuntimeInfo {
    RuntimeInfo {
        pid: std::process::id(),
        base_url: base_url.to_owned(),
        port,
        token: token.to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        api_version: gengfi_model::API_VERSION,
        started_at: time::now_secs(),
    }
}

/// Removes the runtime file if it still belongs to this process.
pub fn remove_runtime_file(path: &Path) {
    match RuntimeInfo::read(path) {
        Ok(info) if info.pid != std::process::id() => {
            tracing::debug!("runtime file belongs to pid {}; leaving it", info.pid);
        }
        _ => {
            if let Err(e) = std::fs::remove_file(path)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!("cannot remove {}: {e}", path.display());
            }
        }
    }
}

/// Name of the single-instance mutex: one daemon per data directory, so a
/// portable (`GENGFI_HOME`) daemon can run next to the regular one.
pub fn instance_name(paths: &AppPaths) -> String {
    let key = paths.data_dir.to_string_lossy().replace('/', "\\").to_lowercase();
    format!("Geng-fi.Daemon.{:016x}", fnv1a(key.as_bytes()))
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3))
}

/// File name of the GUI executable.
pub const GUI_EXE: &str = if cfg!(windows) { "geng-fi.exe" } else { "gengfi" };

/// The GUI executable next to the daemon executable.
pub fn gui_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let candidate = exe.parent()?.join(GUI_EXE);
    candidate.is_file().then_some(candidate)
}

/// Launches the GUI detached (no console window). The GUI connects to this
/// daemon through the runtime file.
/// Set when the service runs inside the app's own process: "show the window"
/// then calls this instead of starting the app.
static SHOW_WINDOW: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>> = std::sync::OnceLock::new();

/// Makes "show the window" call `show` (the service runs inside the app).
pub fn set_show_window(show: impl Fn() + Send + Sync + 'static) {
    let _ = SHOW_WINDOW.set(Box::new(show));
}

/// Shows the app's window: through [`set_show_window`], else by starting it.
pub fn show_window() -> Result<()> {
    if let Some(show) = SHOW_WINDOW.get() {
        show();
        return Ok(());
    }
    let pid = launch_gui()?;
    tracing::info!("started the GUI (pid {pid})");
    Ok(())
}

pub fn launch_gui() -> Result<u32> {
    let exe =
        gui_exe().ok_or_else(|| GengfiError::not_found(format!("{GUI_EXE} not found next to geng-fi-service")))?;
    let mut cmd = std::process::Command::new(&exe);
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    let child = cmd.spawn().map_err(|e| GengfiError::io(format!("cannot start {}: {e}", exe.display())))?;
    Ok(child.id())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_is_persisted_and_reused() {
        let root = std::env::temp_dir().join(format!("geng-fi-service-token-{}", std::process::id()));
        let paths = AppPaths::portable(root.clone());
        paths.ensure().unwrap();
        let t1 = load_or_create_token(&paths).unwrap();
        assert_eq!(t1.len(), 64);
        assert!(is_valid_token(&t1));
        assert_eq!(load_or_create_token(&paths).unwrap(), t1);
        std::fs::write(paths.data_dir.join(TOKEN_FILE), "short").unwrap();
        let t2 = load_or_create_token(&paths).unwrap();
        assert_ne!(t2, t1);
        assert_ne!(generate_token().unwrap(), generate_token().unwrap());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn tokens_do_not_follow_the_process_prng() {
        // fastrand generators are forked from the thread's generator: tokens
        // made with them repeat as soon as its seed is known.
        fastrand::seed(7);
        let a = generate_token().unwrap();
        fastrand::seed(7);
        let b = generate_token().unwrap();
        assert_ne!(a, b, "the API token must come from the system's secure generator");
    }

    #[test]
    fn an_existing_token_is_kept() {
        // Made by an older version: OBS and /remote URLs already embed it.
        let root = std::env::temp_dir().join(format!("geng-fi-service-old-token-{}", std::process::id()));
        let paths = AppPaths::portable(root.clone());
        paths.ensure().unwrap();
        let old = "96cbd837aea4b9c2e9b8a137edb54217a5488910cc7c50e58f5881e53daeecfa";
        std::fs::write(paths.data_dir.join(TOKEN_FILE), format!("{old}\n")).unwrap();
        assert_eq!(load_or_create_token(&paths).unwrap(), old);
        assert_eq!(std::fs::read_to_string(paths.data_dir.join(TOKEN_FILE)).unwrap(), format!("{old}\n"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn runtime_file_lifecycle() {
        let root = std::env::temp_dir().join(format!("geng-fi-service-rt-{}", std::process::id()));
        let paths = AppPaths::portable(root.clone());
        let info = runtime_info("http://127.0.0.1:1", 1, "t");
        assert_eq!(info.pid, std::process::id());
        info.write(&paths.runtime_file()).unwrap();
        // Another process' file is left alone.
        let other = RuntimeInfo { pid: info.pid.wrapping_add(1), ..info.clone() };
        other.write(&paths.runtime_file()).unwrap();
        remove_runtime_file(&paths.runtime_file());
        assert!(paths.runtime_file().exists());
        info.write(&paths.runtime_file()).unwrap();
        remove_runtime_file(&paths.runtime_file());
        assert!(!paths.runtime_file().exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn instance_name_depends_on_data_dir() {
        let a = instance_name(&AppPaths::portable(PathBuf::from("C:/a")));
        let b = instance_name(&AppPaths::portable(PathBuf::from("C:/b")));
        let a2 = instance_name(&AppPaths::portable(PathBuf::from("c:\\A")));
        assert_ne!(a, b);
        assert_eq!(a, a2);
        assert!(!a.contains('\\'));
    }
}
