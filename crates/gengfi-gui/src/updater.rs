//! Automatic updates from the project's GitHub releases.
//!
//! At start-up (unless turned off in Settings) a background thread asks GitHub
//! for the latest release. When it is newer than this build, its `geng-fi.exe`
//! is downloaded next to the running executable, checked (size, SHA-256 digest
//! published by GitHub, Windows executable header), then swapped in: the
//! running file is renamed to `geng-fi.exe.old` (Windows allows renaming a
//! running executable) and the new one takes its name.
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

/// Release asset holding the all-in-one executable.
pub const ASSET_NAME: &str = "geng-fi.exe";
/// Largest download accepted.
const MAX_DOWNLOAD: u64 = 256 * 1024 * 1024;

/// What a check ended with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    UpToDate,
    /// Geng-fi was just updated to this version (and restarted into it).
    Installed(String),
    /// Not checked (development build, or the executable is not named geng-fi.exe).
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
fn newer_release(doc: &serde_json::Value, current: &str) -> Result<Option<Release>, String> {
    let tag = doc["tag_name"].as_str().ok_or(tr("the latest release has no version tag"))?;
    if !is_newer(tag, current) {
        return Ok(None);
    }
    let asset = doc["assets"]
        .as_array()
        .and_then(|a| a.iter().find(|x| x["name"].as_str() == Some(ASSET_NAME)))
        .ok_or_else(|| trf("release {tag} has no {ASSET_NAME}", &[("tag", tag), ("ASSET_NAME", ASSET_NAME)]))?;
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
    verify(&bytes, release)?;
    install(exe, &bytes)
}

/// Starts `exe` (the freshly installed version). `note` goes to
/// [`RELAUNCH_ENV`]: the version, or `!` + an error.
pub fn relaunch(exe: &Path, note: &str) -> Result<(), String> {
    spawn(exe, note).map(drop)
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
    newer_release(&doc, env!("CARGO_PKG_VERSION"))
}

fn verify(bytes: &[u8], release: &Release) -> Result<(), String> {
    if release.size > 0 && bytes.len() as u64 != release.size {
        return Err(trf(
            "incomplete download ({count} of {size} bytes)",
            &[("count", &bytes.len().to_string()), ("size", &release.size.to_string())],
        ));
    }
    if !bytes.starts_with(b"MZ") {
        return Err(tr("the download is not a Windows program").into());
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

fn old_path(exe: &Path) -> PathBuf {
    exe.with_extension("exe.old")
}

/// Swaps `bytes` in as `exe`, keeping the running file as `.old`.
fn install(exe: &Path, bytes: &[u8]) -> Result<(), String> {
    install_with(exe, bytes, |from, to| std::fs::rename(from, to))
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
    let old = old_path(exe);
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
    launch_checked(exe, version, START_CHECK, Duration::from_millis(100), |exe, note| {
        let mut child = spawn(exe, note)?;
        Ok(move || match child.try_wait() {
            Ok(Some(status)) if status.success() => Some(Ok(())),
            Ok(Some(status)) => Some(Err(status.to_string())),
            Ok(None) | Err(_) => None,
        })
    })
}

/// [`launch_new_version`] with the process start injected. `start` returns a
/// poll: `None` while the process runs, then how it exited.
fn launch_checked<P: FnMut() -> Option<Result<(), String>>>(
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
    restore_previous(exe).map_err(|e| trf("can't put the previous version back ({e})", &[("e", &e.to_string())]))?;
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

/// Puts `.old` back as `exe`. The failed version has just exited, but Windows
/// may take a moment to release its file, so this retries briefly.
fn restore_previous(exe: &Path) -> std::io::Result<()> {
    let old = old_path(exe);
    let mut tries = 0;
    loop {
        match std::fs::rename(&old, exe) {
            Ok(()) => return Ok(()),
            Err(e) if tries >= 20 || !old.exists() => return Err(e),
            Err(_) => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

/// The running executable, when it is an installed `geng-fi.exe` (not a
/// development build from `target\`).
pub fn updatable_exe() -> Option<PathBuf> {
    if cfg!(debug_assertions) {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    let name = exe.file_name()?.to_str()?.to_ascii_lowercase();
    let in_target = exe.components().any(|c| c.as_os_str().eq_ignore_ascii_case("target"));
    (name == ASSET_NAME && !in_target).then_some(exe)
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
        cleanup(exe, KEEP_OLD_FOR);
    }
}

fn cleanup(exe: PathBuf, keep_old_for: Duration) {
    let _ = std::fs::remove_file(exe.with_extension("exe.new"));
    let old = old_path(&exe);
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
            if std::fs::remove_file(&old).is_ok() || !old.exists() {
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
        let r = newer_release(&doc("v9.0.0", url), "0.1.0").unwrap().expect("newer");
        assert_eq!((r.version.as_str(), r.url.as_str(), r.size), ("9.0.0", url, 4));
        assert_eq!(r.sha256.as_deref(), Some("abcd"));
        assert_eq!(newer_release(&doc("v0.1.0", url), "0.1.0").unwrap(), None);
        assert!(newer_release(&doc("v9.0.0", "https://evil.example/x.exe"), "0.1.0").is_err());
        assert!(newer_release(&json!({ "tag_name": "v9.0.0", "assets": [] }), "0.1.0").is_err());
    }

    #[test]
    fn downloads_are_verified() {
        let good = b"MZ..";
        let sum: String = Sha256::digest(good).iter().map(|b| format!("{b:02x}")).collect();
        let r = Release { version: "9".into(), url: String::new(), size: 4, sha256: Some(sum) };
        assert!(verify(good, &r).is_ok());
        assert!(verify(b"MZ.", &r).unwrap_err().contains("incomplete"));
        assert!(verify(b"PK..", &r).unwrap_err().contains("not a Windows program"));
        assert!(verify(b"MZ!!", &r).unwrap_err().contains("checksum"));
        let unchecked = Release { version: "9".into(), url: String::new(), size: 4, sha256: None };
        assert!(verify(good, &unchecked).unwrap_err().contains("no checksum"), "no digest, no install");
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
        install(&exe, b"MZ new").unwrap();
        let mut starts = Vec::new();
        let mut first = Some(outcome);
        let result =
            launch_checked(&exe, "9.0.0", Duration::from_millis(30), Duration::from_millis(1), |path, note| {
                starts.push((std::fs::read(path).unwrap(), note.to_owned()));
                match first.take() {
                    Some(Err(e)) if e == "spawn" => Err(e),
                    Some(outcome) => Ok(script(vec![Some(outcome)])),
                    None => Ok(script(vec![])),
                }
            });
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
        cleanup(exe.clone(), Duration::from_millis(300));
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
        install(&exe, b"MZ new").unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"MZ new");
        assert_eq!(std::fs::read(old_path(&exe)).unwrap(), b"MZ old");
        assert!(!exe.with_extension("exe.new").exists());
        let _ = std::fs::remove_dir_all(&dir);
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
        let release = newer_release(&doc, "0.0.0").expect("valid release").expect("newer than 0.0.0");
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
        verify(&bytes, &release).expect("size, digest and MZ header match");
        eprintln!("v{} ({} bytes) checked in {:?}", release.version, bytes.len(), started.elapsed());
        assert!(started.elapsed() < Duration::from_secs(60), "the update should not take minutes");
    }
}
