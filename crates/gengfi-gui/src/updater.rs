//! Automatic updates from the project's GitHub releases.
//!
//! At start-up (unless turned off in Settings) a background thread asks GitHub
//! for the latest release. When it is newer than this build, its file for this
//! system ([`Layout::asset`]) is downloaded, checked (size, SHA-256 digest
//! published by GitHub, file type), then swapped in:
//!
//! - Windows: `geng-fi.exe` is renamed to `geng-fi.exe.old` (Windows allows
//!   renaming a running executable) and the new one takes its name.
//! - macOS: `Geng-fi-mac.zip` is unpacked next to the app, `Geng-fi.app`
//!   becomes `Geng-fi.app.old` and the new app takes its place.
//! - Linux: the `.tar.gz` is unpacked next to the executable, `geng-fi`
//!   becomes `geng-fi.old` and the new one takes its name (with
//!   `geng-fi-cli` when it sits there too).
//!
//! The check runs before the window opens ([`check_latest`], a few seconds at
//! most). When there is a newer version, a small "Updating" window downloads
//! and installs it ([`download_and_install`]) and then starts the new
//! executable ([`launch_new_version`]), so the user never sees the old
//! version. When the new version exits with an error in its first seconds,
//! the previous one is put back and started instead. The leftover `.old` file
//! is deleted by the new process once it has run for half a minute.

use crate::i18n::{tr, trf};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Release asset holding the Windows all-in-one executable.
pub const ASSET_NAME: &str = "geng-fi.exe";
/// Folder (next to the app) where a macOS or Linux update is unpacked.
const WORK_DIR: &str = ".geng-fi-update";

/// How Geng-fi is installed on a system: which release file updates it, and
/// what is swapped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// `geng-fi.exe`, anywhere.
    Windows,
    /// `Geng-fi.app` (Applications), from `Geng-fi-mac.zip`.
    Mac,
    /// `geng-fi` (`~/.local/bin`), from `geng-fi-linux-<arch>.tar.gz`.
    Linux,
}

impl Layout {
    /// This system's.
    pub const HERE: Layout = if cfg!(windows) {
        Layout::Windows
    } else if cfg!(target_os = "macos") {
        Layout::Mac
    } else {
        Layout::Linux
    };

    /// The release file that updates it.
    pub fn asset(self) -> String {
        match self {
            Layout::Windows => ASSET_NAME.to_owned(),
            Layout::Mac => "Geng-fi-mac.zip".to_owned(),
            Layout::Linux => format!("geng-fi-linux-{}.tar.gz", std::env::consts::ARCH),
        }
    }

    /// What an update replaces: the executable, or on macOS the `.app` that
    /// holds it (`Geng-fi.app/Contents/MacOS/geng-fi`).
    fn root(self, exe: &Path) -> PathBuf {
        match self {
            Layout::Mac => exe.ancestors().nth(3).map_or_else(|| exe.to_path_buf(), Path::to_path_buf),
            _ => exe.to_path_buf(),
        }
    }

    /// Where the previous version waits, in case the new one fails to start.
    fn old(self, exe: &Path) -> PathBuf {
        match self {
            Layout::Windows => exe.with_extension("exe.old"),
            Layout::Mac => self.root(exe).with_extension("app.old"),
            Layout::Linux => exe.with_file_name("geng-fi.old"),
        }
    }

    /// The download starts like this system's release file.
    fn looks_right(self, bytes: &[u8]) -> bool {
        match self {
            Layout::Windows => bytes.starts_with(b"MZ"),
            Layout::Mac => bytes.starts_with(b"PK\x03\x04"),
            Layout::Linux => bytes.starts_with(&[0x1f, 0x8b]),
        }
    }
}

/// Largest download accepted.
const MAX_DOWNLOAD: u64 = 256 * 1024 * 1024;

/// What a check ended with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    UpToDate,
    /// Geng-fi was just updated to this version (and restarted into it).
    Installed(String),
    /// Not checked (development build, or a copy that is not an installed Geng-fi).
    Skipped,
    /// Installed with a package manager, which updates it (`scoop`).
    Managed(&'static str),
    /// macOS and Linux: this newer version is out (installed again with
    /// [`INSTALL_COMMAND`]).
    Available(String),
}

/// Installs or updates Geng-fi on macOS and Linux (packaging/install.sh).
pub const INSTALL_COMMAND: &str =
    "curl -fsSL https://github.com/YupBash/geng-fi/releases/latest/download/install.sh | sh";

/// Update status shown in Settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateState {
    #[default]
    Idle,
    Done(Outcome),
    Failed(String),
}

/// Set on the process started after an update: skip the check, it was just
/// done. The value is the version installed, or `!` + the error.
pub const RELAUNCH_ENV: &str = "GENGFI_UPDATED";

/// A release newer than this build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    url: String,
    pub size: u64,
    sha256: Option<String>,
}

/// `v1.2.3` / `1.2.3-beta` → `(1, 2, 3)`.
pub fn parse_version(tag: &str) -> Option<(u64, u64, u64)> {
    let core = tag.trim().trim_start_matches(['v', 'V']).split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|p| p.parse::<u64>().ok());
    let v = (parts.next()??, parts.next().unwrap_or(Some(0))?, parts.next().unwrap_or(Some(0))?);
    Some(v)
}

/// `true` when `tag` is a newer version than `current`.
pub fn is_newer(tag: &str, current: &str) -> bool {
    matches!((parse_version(tag), parse_version(current)), (Some(a), Some(b)) if a > b)
}

/// Reads the latest release document; `Ok(None)` when it is not newer.
fn newer_release(doc: &serde_json::Value, current: &str, asset: &str) -> Result<Option<Release>, String> {
    let tag = doc["tag_name"].as_str().ok_or(tr("the latest release has no version tag"))?;
    if !is_newer(tag, current) {
        return Ok(None);
    }
    let name = asset;
    let asset = doc["assets"]
        .as_array()
        .and_then(|a| a.iter().find(|x| x["name"].as_str() == Some(name)))
        .ok_or_else(|| trf("release {tag} has no {ASSET_NAME}", &[("tag", tag), ("ASSET_NAME", name)]))?;
    let url = asset["browser_download_url"].as_str().ok_or(tr("the download link is missing"))?;
    if !url.starts_with("https://github.com/") {
        return Err(tr("unexpected download address").into());
    }
    Ok(Some(Release {
        version: tag.trim_start_matches(['v', 'V']).to_owned(),
        url: url.to_owned(),
        size: asset["size"].as_u64().unwrap_or(0),
        sha256: asset["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).map(str::to_ascii_lowercase),
    }))
}

fn agent() -> ureq::Agent {
    agent_with(Duration::from_secs(10), Duration::from_secs(600))
}

fn agent_with(connect: Duration, global: Duration) -> ureq::Agent {
    https_agent(connect, global, &format!("Geng-fi-updater/{}", env!("CARGO_PKG_VERSION")))
}

/// An HTTPS client using the Windows certificate store.
pub fn https_agent(connect: Duration, global: Duration, user_agent: &str) -> ureq::Agent {
    // Windows TLS and certificate store: rustls is not compiled in, and ureq
    // panics on its first https request if left on the default provider.
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_connect(Some(connect))
        .timeout_global(Some(global))
        .user_agent(user_agent)
        .build()
        .into()
}

/// Asks GitHub for the latest release, waiting `timeout` at most. `Ok(None)`
/// when this build is the latest.
pub fn check_latest(timeout: Duration) -> Result<Option<Release>, String> {
    latest_release(&agent_with(timeout, timeout))
}

/// Downloads `release`, checks it and swaps it in as `exe`. `progress` gets
/// (bytes so far, total bytes) as the download goes.
pub fn download_and_install(exe: &Path, release: &Release, progress: impl Fn(u64, u64)) -> Result<(), String> {
    let resp = agent().get(&release.url).call().map_err(|e| trf("download failed ({e})", &[("e", &e.to_string())]))?;
    let mut reader = resp.into_body().into_with_config().limit(MAX_DOWNLOAD).reader();
    let mut bytes = Vec::with_capacity(release.size.min(MAX_DOWNLOAD) as usize);
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let n = std::io::Read::read(&mut reader, &mut chunk)
            .map_err(|e| trf("download failed ({e})", &[("e", &e.to_string())]))?;
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..n]);
        progress(bytes.len() as u64, release.size);
    }
    verify(Layout::HERE, &bytes, release)?;
    install(Layout::HERE, exe, &bytes)
}

/// Starts `exe` (the freshly installed version). `note` goes to
/// [`RELAUNCH_ENV`]: the version, or `!` + an error.
pub fn relaunch(exe: &Path, note: &str) -> Result<(), String> {
    if open_app(exe, note).is_ok() {
        return Ok(());
    }
    spawn(exe, note).map(drop)
}

/// macOS: starts the app holding `exe` through Launch Services (`open -n`),
/// like a click in the Finder. Started as a child process instead, it would
/// belong to the version that is quitting, and the Dock would keep a second
/// icon for that one. `Err` elsewhere, or when `open` can't (`--env` needs
/// macOS 13): the caller then starts `exe` itself.
fn open_app(exe: &Path, note: &str) -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        return Err("not macOS".into());
    }
    let mut open = std::process::Command::new("/usr/bin/open");
    open.arg("-n").arg("--env").arg(format!("{RELAUNCH_ENV}={note}"));
    // A copy run on another data folder keeps it (Launch Services starts the
    // app with a fresh environment).
    if let Some(home) = std::env::var_os(gengfi_model::paths::HOME_ENV) {
        let mut pair = std::ffi::OsString::from(format!("{}=", gengfi_model::paths::HOME_ENV));
        pair.push(home);
        open.arg("--env").arg(pair);
    }
    if let Some(link) = crate::links::waiting() {
        open.arg("--env").arg(format!("{}={link}", crate::links::LINK_ENV));
    }
    let status = open
        .arg(Layout::Mac.root(exe))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() { Ok(()) } else { Err(status.to_string()) }
}

/// Watches a copy of `exe` started with [`open_app`] (not a child, so its exit
/// code can't be read): fine while one runs, an error when it stops or never
/// shows up.
fn watch_opened(exe: &Path) -> impl FnMut() -> Option<Result<(), String>> + use<> {
    let exe = exe.to_path_buf();
    let started = std::time::Instant::now();
    let mut seen = false;
    move || {
        if other_copy_running(&exe) {
            seen = true;
            None
        } else if seen {
            Some(Err("it quit".into()))
        } else if started.elapsed() >= Duration::from_secs(4) {
            Some(Err("it didn't start".into()))
        } else {
            None
        }
    }
}

/// A process other than this one runs `exe` (`pgrep -f`).
fn other_copy_running(exe: &Path) -> bool {
    let Ok(out) = std::process::Command::new("pgrep").arg("-f").arg(exe).output() else { return false };
    let me = std::process::id();
    String::from_utf8_lossy(&out.stdout).lines().filter_map(|l| l.trim().parse::<u32>().ok()).any(|pid| pid != me)
}

fn spawn(exe: &Path, note: &str) -> Result<std::process::Child, String> {
    std::process::Command::new(exe)
        .env(RELAUNCH_ENV, note)
        .spawn()
        .map_err(|e| trf("couldn't start {exe} ({e})", &[("exe", &exe.display().to_string()), ("e", &e.to_string())]))
}

fn latest_release(agent: &ureq::Agent) -> Result<Option<Release>, String> {
    let url = format!("https://api.github.com/repos/{}/releases/latest", gengfi_model::GITHUB_REPO);
    let mut resp = agent
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| trf("couldn't reach GitHub ({e})", &[("e", &e.to_string())]))?;
    let doc: serde_json::Value = resp
        .body_mut()
        .with_config()
        .limit(4 * 1024 * 1024)
        .read_json()
        .map_err(|e| trf("unreadable answer from GitHub ({e})", &[("e", &e.to_string())]))?;
    newer_release(&doc, env!("CARGO_PKG_VERSION"), &Layout::HERE.asset())
}

fn verify(layout: Layout, bytes: &[u8], release: &Release) -> Result<(), String> {
    if release.size > 0 && bytes.len() as u64 != release.size {
        return Err(trf(
            "incomplete download ({count} of {size} bytes)",
            &[("count", &bytes.len().to_string()), ("size", &release.size.to_string())],
        ));
    }
    if !layout.looks_right(bytes) {
        return Err(match layout {
            Layout::Windows => tr("the download is not a Windows program"),
            _ => tr("the download isn't Geng-fi's package for this system"),
        }
        .into());
    }
    // GitHub publishes a SHA-256 digest for every release asset: without one,
    // nothing proves the file is the one that was uploaded.
    let Some(expected) = &release.sha256 else {
        return Err(tr("the release has no checksum, so it can't be checked").into());
    };
    let got: String = Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect();
    if &got != expected {
        return Err(tr("the download is corrupted (checksum mismatch)").into());
    }
    Ok(())
}

/// Swaps the downloaded `bytes` in for the running version, which is kept as
/// `.old`.
fn install(layout: Layout, exe: &Path, bytes: &[u8]) -> Result<(), String> {
    match layout {
        Layout::Windows => install_with(exe, bytes, |from, to| std::fs::rename(from, to)),
        _ => install_unpacked(layout, exe, bytes),
    }
}

/// macOS and Linux: unpacks the release file next to the app, then swaps the
/// new app (or executable) in, the running one becoming `.old`. Both systems
/// let a running program's files be renamed. When the second rename fails,
/// the running version is put back.
fn install_unpacked(layout: Layout, exe: &Path, bytes: &[u8]) -> Result<(), String> {
    let root = layout.root(exe);
    let dir = root.parent().ok_or_else(|| tr("no folder to update in").to_owned())?;
    let work = dir.join(WORK_DIR);
    let failed = |e: String| {
        let _ = std::fs::remove_dir_all(&work);
        e
    };
    let _ = std::fs::remove_dir_all(&work);
    let shown = dir.display().to_string();
    let cant_write =
        |e: std::io::Error| trf("can't write next to {exe} ({e})", &[("exe", &shown), ("e", &e.to_string())]);
    std::fs::create_dir_all(&work).map_err(cant_write)?;
    let archive = work.join("update");
    write_synced(&archive, bytes).map_err(cant_write).map_err(failed)?;
    unpack(layout, &archive, &work).map_err(failed)?;
    let (new_root, new_exe) = match layout {
        Layout::Mac => {
            let app = work.join("Geng-fi.app");
            let exe = app.join("Contents/MacOS/geng-fi");
            (app, exe)
        }
        _ => (work.join("geng-fi/geng-fi"), work.join("geng-fi/geng-fi")),
    };
    if !new_exe.is_file() {
        return Err(failed(tr("the download doesn't hold Geng-fi").to_owned()));
    }
    let old = layout.old(exe);
    remove_any(&old);
    if let Err(e) = std::fs::rename(&root, &old) {
        let shown = root.display().to_string();
        return Err(failed(trf("can't replace {exe} ({e})", &[("exe", &shown), ("e", &e.to_string())])));
    }
    if let Err(e) = std::fs::rename(&new_root, &root) {
        let _ = std::fs::rename(&old, &root);
        return Err(failed(trf("can't install the new version ({e})", &[("e", &e.to_string())])));
    }
    // The command-line remote, when it sits next to the Linux executable.
    if layout == Layout::Linux {
        let cli = dir.join("geng-fi-cli");
        let new_cli = work.join("geng-fi/geng-fi-cli");
        if cli.is_file() && new_cli.is_file() {
            let _ = std::fs::rename(&new_cli, &cli);
        }
    }
    let _ = std::fs::remove_dir_all(&work);
    Ok(())
}

/// Unpacks `archive` into `into` with the system's own tool (`ditto` keeps
/// the app's signature and permissions; `tar` the executable bit).
fn unpack(layout: Layout, archive: &Path, into: &Path) -> Result<(), String> {
    let mut cmd = match layout {
        Layout::Mac => {
            let mut c = std::process::Command::new("/usr/bin/ditto");
            c.arg("-x").arg("-k").arg(archive).arg(into);
            c
        }
        _ => {
            let mut c = std::process::Command::new("tar");
            c.arg("-xzf").arg(archive).arg("-C").arg(into);
            c
        }
    };
    let out = cmd.output().map_err(|e| trf("couldn't unpack the update ({e})", &[("e", &e.to_string())]))?;
    if out.status.success() {
        Ok(())
    } else {
        let e = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        Err(trf("couldn't unpack the update ({e})", &[("e", &e)]))
    }
}

/// Deletes a file or a folder (an `.app`), if there.
fn remove_any(path: &Path) {
    if path.is_dir() {
        let _ = std::fs::remove_dir_all(path);
    } else {
        let _ = std::fs::remove_file(path);
    }
}

/// [`install`] with the rename step injected, so tests can make it fail.
///
/// Windows can't replace a running executable in one step: its image is
/// mapped, so it can be renamed but not deleted or overwritten. `ReplaceFileW`
/// does the same two renames inside (and can stop between them too, see
/// `ERROR_UNABLE_TO_MOVE_REPLACEMENT_2`), so this does them itself: the
/// running file becomes `.old`, then the new one takes its name, and when that
/// second step fails the old file is put back. The new file is flushed to disk
/// before any rename, so a power cut never leaves an empty `geng-fi.exe`.
fn install_with(
    exe: &Path,
    bytes: &[u8],
    mut rename: impl FnMut(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), String> {
    let new = exe.with_extension("exe.new");
    write_synced(&new, bytes).map_err(|e| {
        let _ = std::fs::remove_file(&new);
        trf("can't write next to {exe} ({e})", &[("exe", &exe.display().to_string()), ("e", &e.to_string())])
    })?;
    let old = Layout::Windows.old(exe);
    let _ = std::fs::remove_file(&old);
    if let Err(e) = rename(exe, &old) {
        let _ = std::fs::remove_file(&new);
        return Err(trf("can't replace {exe} ({e})", &[("exe", &exe.display().to_string()), ("e", &e.to_string())]));
    }
    if let Err(e) = rename(&new, exe) {
        // Never leave the folder without geng-fi.exe: put the running
        // version back (renaming a running executable is allowed).
        let _ = std::fs::rename(&old, exe);
        let _ = std::fs::remove_file(&new);
        return Err(trf("can't install the new version ({e})", &[("e", &e.to_string())]));
    }
    // Flushing the file also commits the file system's journal on NTFS, so
    // the renames survive a power cut that follows. Best effort.
    let _ = std::fs::OpenOptions::new().write(true).open(exe).and_then(|f| f.sync_all());
    Ok(())
}

/// Writes `bytes` to a new `path` and flushes it to disk.
fn write_synced(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut file = std::fs::File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// How long the freshly installed version must keep running before the
/// update counts as good. A version that crashes on start does so sooner.
const START_CHECK: Duration = Duration::from_secs(5);

/// Starts the freshly installed `exe` and watches its first seconds. When it
/// can't start or exits with an error during that time, the previous version
/// (`.old`) is put back and started instead, with a note for Settings saying
/// why. Errors only when nothing could be started.
pub fn launch_new_version(exe: &Path, version: &str) -> Result<(), String> {
    type Poll = Box<dyn FnMut() -> Option<Result<(), String>>>;
    launch_checked(Layout::HERE, exe, version, START_CHECK, Duration::from_millis(100), |exe, note| {
        if open_app(exe, note).is_ok() {
            return Ok(Box::new(watch_opened(exe)) as Poll);
        }
        let mut child = spawn(exe, note)?;
        Ok(Box::new(move || match child.try_wait() {
            Ok(Some(status)) if status.success() => Some(Ok(())),
            Ok(Some(status)) => Some(Err(status.to_string())),
            Ok(None) | Err(_) => None,
        }) as Poll)
    })
}

/// [`launch_new_version`] with the process start injected. `start` returns a
/// poll: `None` while the process runs, then how it exited.
fn launch_checked<P: FnMut() -> Option<Result<(), String>>>(
    layout: Layout,
    exe: &Path,
    version: &str,
    within: Duration,
    step: Duration,
    mut start: impl FnMut(&Path, &str) -> Result<P, String>,
) -> Result<(), String> {
    let why = match start(exe, version) {
        Ok(poll) => match wait_started(poll, within, step) {
            Ok(()) => return Ok(()),
            Err(why) => why,
        },
        Err(why) => why,
    };
    restore_previous(layout, exe)
        .map_err(|e| trf("can't put the previous version back ({e})", &[("e", &e.to_string())]))?;
    let note = trf(
        "version {version} stopped right after starting ({e}), so the previous version was put back",
        &[("version", version), ("e", &why)],
    );
    start(exe, &format!("!{note}")).map(drop)
}

/// Polls a starting process for `within`: an error when it exits with one
/// before that. Exiting cleanly (e.g. it handed over to a copy already open)
/// is fine.
fn wait_started(
    mut poll: impl FnMut() -> Option<Result<(), String>>,
    within: Duration,
    step: Duration,
) -> Result<(), String> {
    let deadline = std::time::Instant::now() + within;
    loop {
        if let Some(exit) = poll() {
            return exit;
        }
        if std::time::Instant::now() >= deadline {
            return Ok(());
        }
        std::thread::sleep(step);
    }
}

/// Puts `.old` back in place of the version that failed. That one has just
/// exited, but Windows may take a moment to release its file, so this retries
/// briefly. A folder (an `.app`) can't be renamed over: the failed one goes first.
fn restore_previous(layout: Layout, exe: &Path) -> std::io::Result<()> {
    let old = layout.old(exe);
    let root = layout.root(exe);
    if old.exists() && root.is_dir() {
        std::fs::remove_dir_all(&root)?;
    }
    let mut tries = 0;
    loop {
        match std::fs::rename(&old, &root) {
            Ok(()) => return Ok(()),
            Err(e) if tries >= 20 || !old.exists() => return Err(e),
            Err(_) => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

/// The running executable, when it is an installed copy that can update
/// itself (not a development build from `target`): `geng-fi.exe` on Windows,
/// `Geng-fi.app` on macOS, `geng-fi` on Linux, in a folder it can write to.
pub fn updatable_exe() -> Option<PathBuf> {
    if cfg!(debug_assertions) {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    updatable(Layout::HERE, &exe).then_some(exe)
}

fn updatable(layout: Layout, exe: &Path) -> bool {
    let in_target = exe.components().any(|c| c.as_os_str().eq_ignore_ascii_case("target"));
    let name = exe.file_name().and_then(|n| n.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    match layout {
        Layout::Windows => name == ASSET_NAME && !in_target,
        Layout::Mac => {
            let root = layout.root(exe);
            name == "geng-fi"
                && exe.parent().is_some_and(|p| p.ends_with("Contents/MacOS"))
                && root.extension().is_some_and(|e| e == "app")
                && !in_target
                && root.parent().is_some_and(writable)
        }
        Layout::Linux => name == "geng-fi" && !in_target && exe.parent().is_some_and(writable),
    }
}

/// `dir` takes new files (a system folder or a read-only copy doesn't, and
/// macOS runs apps opened from Downloads from a read-only place).
fn writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".geng-fi-write-{}", std::process::id()));
    let ok = std::fs::File::create(&probe).is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

/// The package manager that installed `exe`, from its folder: Scoop keeps
/// apps in `scoop\apps\<name>\<version>`. Updating such a copy in place
/// would put it out of step with the manager.
pub fn package_manager(exe: &Path) -> Option<&'static str> {
    let parts: Vec<String> = exe.components().map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase()).collect();
    let follows = |a: &str, b: &str| parts.windows(2).any(|w| w[0] == a && w[1] == b);
    follows("scoop", "apps").then_some("scoop")
}

/// How long a new version must have run before the previous one is deleted.
const KEEP_OLD_FOR: Duration = Duration::from_secs(30);

/// Deletes what the previous update left behind: a half-written download at
/// once, the previous version (`.old`) only once this one has run for
/// [`KEEP_OLD_FOR`], so a version that fails on start can still be rolled
/// back. Runs on a background thread.
pub fn cleanup_previous() {
    if let Ok(exe) = std::env::current_exe() {
        cleanup(Layout::HERE, exe, KEEP_OLD_FOR);
    }
}

fn cleanup(layout: Layout, exe: PathBuf, keep_old_for: Duration) {
    match layout {
        Layout::Windows => {
            let _ = std::fs::remove_file(exe.with_extension("exe.new"));
        }
        _ => {
            if let Some(dir) = layout.root(&exe).parent() {
                let _ = std::fs::remove_dir_all(dir.join(WORK_DIR));
            }
        }
    }
    let old = layout.old(&exe);
    if !old.exists() {
        return;
    }
    let _ = std::thread::Builder::new().name("gengfi-update-cleanup".into()).spawn(move || {
        // Windows moved the shortcuts along with the renamed file: bring them back.
        if cfg!(windows) && keep_old_for == KEEP_OLD_FOR {
            crate::shortcut::repair(&exe, &old);
        }
        std::thread::sleep(keep_old_for);
        // The previous process may still be closing: retry for a while.
        for _ in 0..30 {
            remove_any(&old);
            if !old.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The Windows `.old` (the swap tests below run the Windows layout on any system).
    fn old_path(exe: &Path) -> PathBuf {
        Layout::Windows.old(exe)
    }

    #[test]
    fn package_managed_copies() {
        let p = |s: &str| package_manager(Path::new(&s.replace('\\', "/")));
        assert_eq!(p(r"C:\Users\me\scoop\apps\geng-fi\0.2.1\geng-fi.exe"), Some("scoop"));
        assert_eq!(p(r"C:\Users\me\Downloads\geng-fi.exe"), None);
        assert_eq!(p(r"C:\Users\me\apps\scoop\geng-fi.exe"), None);
    }

    #[test]
    fn versions() {
        assert_eq!(parse_version("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version("0.4"), Some((0, 4, 0)));
        assert_eq!(parse_version("v2.0.0-beta.1"), Some((2, 0, 0)));
        assert_eq!(parse_version("latest"), None);
        assert!(is_newer("v0.2.0", "0.1.9") && is_newer("v1.0.0", "0.9.9"));
        assert!(!is_newer("v0.1.0", "0.1.0") && !is_newer("v0.0.9", "0.1.0") && !is_newer("nightly", "0.1.0"));
    }

    fn doc(tag: &str, url: &str) -> serde_json::Value {
        json!({
            "tag_name": tag,
            "assets": [
                { "name": "geng-fi-cli.exe", "browser_download_url": "https://github.com/o/r/releases/download/x/cli", "size": 1 },
                { "name": ASSET_NAME, "browser_download_url": url, "size": 4, "digest": "sha256:ABCD" }
            ]
        })
    }

    #[test]
    fn release_documents() {
        let url = "https://github.com/o/r/releases/download/v9.0.0/geng-fi.exe";
        let r = newer_release(&doc("v9.0.0", url), "0.1.0", ASSET_NAME).unwrap().expect("newer");
        assert_eq!((r.version.as_str(), r.url.as_str(), r.size), ("9.0.0", url, 4));
        assert_eq!(r.sha256.as_deref(), Some("abcd"));
        assert_eq!(newer_release(&doc("v0.1.0", url), "0.1.0", ASSET_NAME).unwrap(), None);
        assert!(newer_release(&doc("v9.0.0", "https://evil.example/x.exe"), "0.1.0", ASSET_NAME).is_err());
        assert!(newer_release(&json!({ "tag_name": "v9.0.0", "assets": [] }), "0.1.0", ASSET_NAME).is_err());
    }

    #[test]
    fn downloads_are_verified() {
        let good = b"MZ..";
        let sum: String = Sha256::digest(good).iter().map(|b| format!("{b:02x}")).collect();
        let r = Release { version: "9".into(), url: String::new(), size: 4, sha256: Some(sum) };
        assert!(verify(Layout::Windows, good, &r).is_ok());
        assert!(verify(Layout::Windows, b"MZ.", &r).unwrap_err().contains("incomplete"));
        assert!(verify(Layout::Windows, b"PK..", &r).unwrap_err().contains("not a Windows program"));
        assert!(verify(Layout::Windows, b"MZ!!", &r).unwrap_err().contains("checksum"));
        let unchecked = Release { version: "9".into(), url: String::new(), size: 4, sha256: None };
        assert!(
            verify(Layout::Windows, good, &unchecked).unwrap_err().contains("no checksum"),
            "no digest, no install"
        );
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gengfi-updater-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_failed_second_rename_puts_the_old_exe_back() {
        let dir = temp_dir("swap-fail");
        let exe = dir.join(ASSET_NAME);
        std::fs::write(&exe, b"MZ old").unwrap();
        let mut calls = 0;
        let err = install_with(&exe, b"MZ new", |from, to| {
            calls += 1;
            if calls == 2 { Err(std::io::Error::other("locked")) } else { std::fs::rename(from, to) }
        })
        .unwrap_err();
        assert!(err.contains("locked"), "{err}");
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ old", "geng-fi.exe is always there");
        assert!(!exe.with_extension("exe.new").exists() && !old_path(&exe).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_first_rename_leaves_everything_as_it_was() {
        let dir = temp_dir("swap-fail-first");
        let exe = dir.join(ASSET_NAME);
        std::fs::write(&exe, b"MZ old").unwrap();
        assert!(install_with(&exe, b"MZ new", |_, _| Err(std::io::Error::other("denied"))).is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ old");
        assert!(!exe.with_extension("exe.new").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A start-up watcher fed with scripted exit states.
    fn script(states: Vec<Option<Result<(), String>>>) -> impl FnMut() -> Option<Result<(), String>> {
        let mut states = states.into_iter();
        move || states.next().unwrap_or(None)
    }

    #[test]
    fn start_watch_tells_a_crash_from_a_running_version() {
        let step = Duration::from_millis(1);
        let within = Duration::from_millis(50);
        assert_eq!(wait_started(script(vec![None, None]), within, step), Ok(()));
        assert_eq!(
            wait_started(script(vec![None, Some(Err("exit code: 3".into()))]), within, step),
            Err("exit code: 3".into())
        );
        // Closing on its own with success (e.g. another copy already open) is not a failure.
        assert_eq!(wait_started(script(vec![Some(Ok(()))]), within, step), Ok(()));
    }

    /// The temp dir, the result, and each start: the exe's bytes and its note.
    type Started = (PathBuf, Result<(), String>, Vec<(Vec<u8>, String)>);

    /// Installs version "new" over "old" in a temp dir, then starts it with
    /// `outcome` as its first seconds. Returns the dir and the start calls.
    fn update_then_start(name: &str, outcome: Result<(), String>) -> Started {
        let dir = temp_dir(name);
        let exe = dir.join(ASSET_NAME);
        std::fs::write(&exe, b"MZ old").unwrap();
        install(Layout::Windows, &exe, b"MZ new").unwrap();
        let mut starts = Vec::new();
        let mut first = Some(outcome);
        let result = launch_checked(
            Layout::Windows,
            &exe,
            "9.0.0",
            Duration::from_millis(30),
            Duration::from_millis(1),
            |path, note| {
                starts.push((std::fs::read(path).unwrap(), note.to_owned()));
                match first.take() {
                    Some(Err(e)) if e == "spawn" => Err(e),
                    Some(outcome) => Ok(script(vec![Some(outcome)])),
                    None => Ok(script(vec![])),
                }
            },
        );
        (dir, result, starts)
    }

    #[test]
    fn a_new_version_that_starts_is_kept() {
        let (dir, result, starts) = update_then_start("start-ok", Ok(()));
        assert_eq!(result, Ok(()));
        assert_eq!(starts, vec![(b"MZ new".to_vec(), "9.0.0".to_owned())]);
        let exe = dir.join(ASSET_NAME);
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ new");
        assert_eq!(std::fs::read(old_path(&exe)).unwrap(), b"MZ old", "kept until the new version has run a while");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_version_that_crashes_is_rolled_back() {
        let (dir, result, starts) = update_then_start("start-crash", Err("exit code: 0xc0000005".into()));
        assert_eq!(result, Ok(()));
        assert_eq!(starts.len(), 2, "{starts:?}");
        assert_eq!(starts[0], (b"MZ new".to_vec(), "9.0.0".to_owned()));
        assert_eq!(starts[1].0, b"MZ old", "the previous version is started again");
        assert!(starts[1].1.starts_with('!') && starts[1].1.contains("0xc0000005"), "{}", starts[1].1);
        let exe = dir.join(ASSET_NAME);
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ old");
        assert!(!old_path(&exe).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_version_that_cant_be_started_is_rolled_back() {
        let (dir, result, starts) = update_then_start("start-spawn", Err("spawn".into()));
        assert_eq!(result, Ok(()));
        assert_eq!(starts.len(), 2);
        assert_eq!(starts[1].0, b"MZ old");
        assert_eq!(std::fs::read(dir.join(ASSET_NAME)).unwrap(), b"MZ old");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn leftovers_are_cleaned_but_the_old_exe_waits() {
        let dir = temp_dir("cleanup");
        let exe = dir.join(ASSET_NAME);
        std::fs::write(&exe, b"MZ new").unwrap();
        std::fs::write(exe.with_extension("exe.new"), b"MZ half").unwrap();
        std::fs::write(old_path(&exe), b"MZ old").unwrap();
        cleanup(Layout::Windows, exe.clone(), Duration::from_millis(300));
        assert!(!exe.with_extension("exe.new").exists(), "a half-written download goes at once");
        assert!(old_path(&exe).exists(), "the previous version stays while the new one may still fail");
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while old_path(&exe).exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!old_path(&exe).exists(), "deleted once the new version has run a while");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_swaps_and_keeps_the_old_file() {
        let dir = std::env::temp_dir().join(format!("gengfi-updater-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join(ASSET_NAME);
        std::fs::write(&exe, b"MZ old").unwrap();
        install(Layout::Windows, &exe, b"MZ new").unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ new");
        assert_eq!(std::fs::read(old_path(&exe)).unwrap(), b"MZ old");
        assert!(!exe.with_extension("exe.new").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn each_system_has_its_release_file_and_layout() {
        assert_eq!(Layout::Windows.asset(), "geng-fi.exe");
        assert_eq!(Layout::Mac.asset(), "Geng-fi-mac.zip");
        assert_eq!(Layout::Linux.asset(), format!("geng-fi-linux-{}.tar.gz", std::env::consts::ARCH));
        let mac = Path::new("/Applications/Geng-fi.app/Contents/MacOS/geng-fi");
        assert_eq!(Layout::Mac.root(mac), Path::new("/Applications/Geng-fi.app"));
        assert_eq!(Layout::Mac.old(mac), Path::new("/Applications/Geng-fi.app.old"));
        let linux = Path::new("/home/me/.local/bin/geng-fi");
        assert_eq!(Layout::Linux.old(linux), Path::new("/home/me/.local/bin/geng-fi.old"));
        assert!(Layout::Mac.looks_right(b"PK\x03\x04..") && !Layout::Mac.looks_right(b"MZ"));
        assert!(Layout::Linux.looks_right(&[0x1f, 0x8b, 8]) && !Layout::Linux.looks_right(b"PK"));
        let sum = |b: &[u8]| Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect::<String>();
        let zip = b"PK\x03\x04";
        let r = Release { version: "9".into(), url: String::new(), size: 4, sha256: Some(sum(zip)) };
        assert!(verify(Layout::Mac, zip, &r).is_ok());
        assert!(verify(Layout::Linux, zip, &r).unwrap_err().contains("package"));
        // Development builds and copies elsewhere don't update themselves.
        assert!(!updatable(Layout::Mac, Path::new("/x/target/release/geng-fi")));
        assert!(!updatable(Layout::Linux, Path::new("/x/target/release/geng-fi")));
        assert!(!updatable(Layout::Linux, Path::new("/usr/bin/geng-fi-cli")));
    }

    /// Packs `files` (path in the archive, content) as the release file of `layout`.
    #[cfg(unix)]
    fn release_file(layout: Layout, files: &[(&str, &[u8])]) -> Vec<u8> {
        use std::os::unix::fs::PermissionsExt;
        let src = temp_dir(&format!("pack-{layout:?}"));
        for (path, bytes) in files {
            let f = src.join(path);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, bytes).unwrap();
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let out = src.with_extension("pack");
        let top = files[0].0.split('/').next().unwrap();
        let status = match layout {
            Layout::Mac => std::process::Command::new("/usr/bin/ditto")
                .args(["-c", "-k", "--keepParent"])
                .arg(src.join(top))
                .arg(&out)
                .status(),
            _ => std::process::Command::new("tar").arg("-czf").arg(&out).arg("-C").arg(&src).arg(top).status(),
        };
        assert!(status.unwrap().success());
        let bytes = std::fs::read(&out).unwrap();
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_file(&out);
        bytes
    }

    #[test]
    #[cfg(unix)]
    fn linux_update_swaps_the_executable_and_the_cli() {
        let dir = temp_dir("linux");
        let exe = dir.join("geng-fi");
        std::fs::write(&exe, b"old").unwrap();
        std::fs::write(dir.join("geng-fi-cli"), b"old cli").unwrap();
        let pack = release_file(Layout::Linux, &[("geng-fi/geng-fi", b"new"), ("geng-fi/geng-fi-cli", b"new cli")]);
        install(Layout::Linux, &exe, &pack).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        assert_eq!(std::fs::read(dir.join("geng-fi-cli")).unwrap(), b"new cli");
        assert_eq!(std::fs::read(Layout::Linux.old(&exe)).unwrap(), b"old", "kept for a rollback");
        assert!(!dir.join(WORK_DIR).exists(), "the unpacked files are cleaned up");
        use std::os::unix::fs::PermissionsExt;
        assert!(std::fs::metadata(&exe).unwrap().permissions().mode() & 0o111 != 0, "still executable");
        // The new version crashes on start: the previous one comes back.
        restore_previous(Layout::Linux, &exe).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"old");
        // Not Geng-fi's package: nothing changes.
        assert!(install(Layout::Linux, &exe, &release_file(Layout::Linux, &[("other/file", b"x")])).is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"old");
        assert!(!dir.join(WORK_DIR).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn mac_update_swaps_the_app() {
        let dir = temp_dir("mac");
        let app = dir.join("Geng-fi.app");
        let exe = app.join("Contents/MacOS/geng-fi");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"old").unwrap();
        std::fs::write(app.join("Contents/Info.plist"), b"old plist").unwrap();
        assert!(updatable(Layout::Mac, &exe), "an app in a folder it can write to");
        let pack = release_file(
            Layout::Mac,
            &[("Geng-fi.app/Contents/MacOS/geng-fi", b"new"), ("Geng-fi.app/Contents/Info.plist", b"new plist")],
        );
        install(Layout::Mac, &exe, &pack).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        assert_eq!(std::fs::read(app.join("Contents/Info.plist")).unwrap(), b"new plist", "the whole app is new");
        assert_eq!(std::fs::read(dir.join("Geng-fi.app.old/Contents/MacOS/geng-fi")).unwrap(), b"old");
        assert!(!dir.join(WORK_DIR).exists());
        // Rolled back: the failed app goes, the previous one is back whole.
        restore_previous(Layout::Mac, &exe).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"old");
        assert_eq!(std::fs::read(app.join("Contents/Info.plist")).unwrap(), b"old plist");
        assert!(!dir.join("Geng-fi.app.old").exists());
        // The cleanup after a good start deletes the old app.
        std::fs::create_dir_all(dir.join("Geng-fi.app.old")).unwrap();
        cleanup(Layout::Mac, exe.clone(), Duration::from_millis(50));
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while dir.join("Geng-fi.app.old").exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!dir.join("Geng-fi.app.old").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Live, macOS: the new version starts through Launch Services, gets the
    /// note and the data folder, isn't a child of the version that started it
    /// (else the Dock shows two icons), and the start watch sees it run.
    #[test]
    #[cfg(target_os = "macos")]
    #[ignore = "starts an app"]
    fn live_mac_relaunch_goes_through_launch_services() {
        let dir = temp_dir("open");
        let app = dir.join("Geng-fi.app");
        let exe = app.join("Contents/MacOS/geng-fi");
        let out = dir.join("seen.txt");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(
            &exe,
            format!("#!/bin/sh\necho \"$GENGFI_UPDATED|$GENGFI_HOME|$PPID\" > '{}'\nsleep 8\n", out.display()),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(
            app.join("Contents/Info.plist"),
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict>\
                 <key>CFBundleExecutable</key><string>geng-fi</string>\
                 <key>CFBundleIdentifier</key><string>io.github.yupbash.gengfi.test{}</string>\
                 <key>CFBundlePackageType</key><string>APPL</string><key>LSUIElement</key><true/>\
                 </dict></plist>",
                std::process::id()
            ),
        )
        .unwrap();
        // SAFETY: test-only, no other thread reads the environment meanwhile.
        unsafe { std::env::set_var(gengfi_model::paths::HOME_ENV, "/tmp/gengfi-test-home") };
        open_app(&exe, "9.9.9").expect("open -n");
        let watched = wait_started(watch_opened(&exe), Duration::from_secs(3), Duration::from_millis(100));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !out.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        let seen = std::fs::read_to_string(&out).unwrap_or_default();
        let _ = std::process::Command::new("pkill").arg("-f").arg(&exe).status();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(watched, Ok(()), "seen running");
        let parts: Vec<&str> = seen.trim().split('|').collect();
        assert_eq!(&parts[..2], ["9.9.9", "/tmp/gengfi-test-home"], "{seen}");
        assert_eq!(parts[2], "1", "started by launchd, not as a child of this process");
    }

    /// Live: the real GitHub release seen from an older version, downloaded
    /// and verified through the updater agent (everything but the file swap).
    #[test]
    #[ignore = "network"]
    fn live_latest_release_downloads_and_verifies() {
        let started = std::time::Instant::now();
        let url = format!("https://api.github.com/repos/{}/releases/latest", gengfi_model::GITHUB_REPO);
        let doc: serde_json::Value = agent()
            .get(&url)
            .header("Accept", "application/vnd.github+json")
            .call()
            .expect("GitHub API")
            .body_mut()
            .read_json()
            .expect("release JSON");
        let release =
            newer_release(&doc, "0.0.0", &Layout::HERE.asset()).expect("valid release").expect("newer than 0.0.0");
        assert!(release.sha256.is_some(), "GitHub publishes a digest");
        let bytes = agent()
            .get(&release.url)
            .call()
            .expect("download")
            .body_mut()
            .with_config()
            .limit(MAX_DOWNLOAD)
            .read_to_vec()
            .expect("body");
        verify(Layout::HERE, &bytes, &release).expect("size, digest and file type match");
        eprintln!("v{} ({} bytes) checked in {:?}", release.version, bytes.len(), started.elapsed());
        assert!(started.elapsed() < Duration::from_secs(60), "the update should not take minutes");
    }
}
