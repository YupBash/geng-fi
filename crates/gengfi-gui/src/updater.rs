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
//! executable ([`relaunch`]), so the user never sees the old version. The
//! leftover `.old` file is deleted by the new process.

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
}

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
    std::process::Command::new(exe)
        .env(RELAUNCH_ENV, note)
        .spawn()
        .map(drop)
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
    let new = exe.with_extension("exe.new");
    std::fs::write(&new, bytes).map_err(|e| {
        trf("can't write next to {exe} ({e})", &[("exe", &exe.display().to_string()), ("e", &e.to_string())])
    })?;
    let old = old_path(exe);
    let _ = std::fs::remove_file(&old);
    if let Err(e) = std::fs::rename(exe, &old) {
        let _ = std::fs::remove_file(&new);
        return Err(trf("can't replace {exe} ({e})", &[("exe", &exe.display().to_string()), ("e", &e.to_string())]));
    }
    if let Err(e) = std::fs::rename(&new, exe) {
        // Put the running version back.
        let _ = std::fs::rename(&old, exe);
        let _ = std::fs::remove_file(&new);
        return Err(trf("can't install the new version ({e})", &[("e", &e.to_string())]));
    }
    Ok(())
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

/// Deletes what the previous update left behind. Right after an update the
/// old process may still be closing (its file can't be deleted yet), so this
/// retries for a few seconds on a background thread.
pub fn cleanup_previous() {
    let Ok(exe) = std::env::current_exe() else { return };
    let _ = std::fs::remove_file(exe.with_extension("exe.new"));
    let old = old_path(&exe);
    if std::fs::remove_file(&old).is_ok() || !old.exists() {
        return;
    }
    let _ = std::thread::Builder::new().name("gengfi-update-cleanup".into()).spawn(move || {
        for _ in 0..30 {
            std::thread::sleep(Duration::from_millis(500));
            if std::fs::remove_file(&old).is_ok() || !old.exists() {
                return;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
