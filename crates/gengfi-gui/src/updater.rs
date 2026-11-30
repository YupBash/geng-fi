//! Automatic updates from the project's GitHub releases.
//!
//! At start-up (unless turned off in Settings) a background thread asks GitHub
//! for the latest release. When it is newer than this build, its `geng-fi.exe`
//! is downloaded next to the running executable, checked (size, SHA-256 digest
//! published by GitHub, Windows executable header), then swapped in: the
//! running file is renamed to `geng-fi.exe.old` (Windows allows renaming a
//! running executable) and the new one takes its name. The new version runs
//! the next time Geng-fi starts; the leftover `.old` file is deleted then.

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
    /// This version was downloaded and installed; it runs at the next start.
    Installed(String),
    /// Not checked (development build, or the executable is not named geng-fi.exe).
    Skipped,
}

/// Update status shown in Settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateState {
    #[default]
    Idle,
    Checking,
    Done(Outcome),
    Failed(String),
}

/// A release newer than this build.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Release {
    version: String,
    url: String,
    size: u64,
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
    let tag = doc["tag_name"].as_str().ok_or("the latest release has no version tag")?;
    if !is_newer(tag, current) {
        return Ok(None);
    }
    let asset = doc["assets"]
        .as_array()
        .and_then(|a| a.iter().find(|x| x["name"].as_str() == Some(ASSET_NAME)))
        .ok_or_else(|| format!("release {tag} has no {ASSET_NAME}"))?;
    let url = asset["browser_download_url"].as_str().ok_or("the download link is missing")?;
    if !url.starts_with("https://github.com/") {
        return Err("unexpected download address".into());
    }
    Ok(Some(Release {
        version: tag.trim_start_matches(['v', 'V']).to_owned(),
        url: url.to_owned(),
        size: asset["size"].as_u64().unwrap_or(0),
        sha256: asset["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).map(str::to_ascii_lowercase),
    }))
}

fn agent() -> ureq::Agent {
    // Windows TLS and certificate store: rustls is not compiled in, and ureq
    // panics on its first https request if left on the default provider.
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(600)))
        .user_agent(format!("Geng-fi-updater/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

/// Checks GitHub and installs a newer version (blocking: run it on a thread).
pub fn check_and_install() -> Result<Outcome, String> {
    let Some(exe) = updatable_exe() else { return Ok(Outcome::Skipped) };
    let agent = agent();
    let url = format!("https://api.github.com/repos/{}/releases/latest", gengfi_model::GITHUB_REPO);
    let mut resp = agent
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("couldn't reach GitHub ({e})"))?;
    let doc: serde_json::Value = resp
        .body_mut()
        .with_config()
        .limit(4 * 1024 * 1024)
        .read_json()
        .map_err(|e| format!("unreadable answer from GitHub ({e})"))?;
    let Some(release) = newer_release(&doc, env!("CARGO_PKG_VERSION"))? else { return Ok(Outcome::UpToDate) };
    let mut resp = agent.get(&release.url).call().map_err(|e| format!("download failed ({e})"))?;
    let bytes = resp
        .body_mut()
        .with_config()
        .limit(MAX_DOWNLOAD)
        .read_to_vec()
        .map_err(|e| format!("download failed ({e})"))?;
    verify(&bytes, &release)?;
    install(&exe, &bytes)?;
    Ok(Outcome::Installed(release.version))
}

fn verify(bytes: &[u8], release: &Release) -> Result<(), String> {
    if release.size > 0 && bytes.len() as u64 != release.size {
        return Err(format!("incomplete download ({} of {} bytes)", bytes.len(), release.size));
    }
    if !bytes.starts_with(b"MZ") {
        return Err("the download is not a Windows program".into());
    }
    if let Some(expected) = &release.sha256 {
        let got: String = Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect();
        if &got != expected {
            return Err("the download is corrupted (checksum mismatch)".into());
        }
    }
    Ok(())
}

fn old_path(exe: &Path) -> PathBuf {
    exe.with_extension("exe.old")
}

/// Swaps `bytes` in as `exe`, keeping the running file as `.old`.
fn install(exe: &Path, bytes: &[u8]) -> Result<(), String> {
    let new = exe.with_extension("exe.new");
    std::fs::write(&new, bytes).map_err(|e| format!("can't write next to {} ({e})", exe.display()))?;
    let old = old_path(exe);
    let _ = std::fs::remove_file(&old);
    if let Err(e) = std::fs::rename(exe, &old) {
        let _ = std::fs::remove_file(&new);
        return Err(format!("can't replace {} ({e})", exe.display()));
    }
    if let Err(e) = std::fs::rename(&new, exe) {
        // Put the running version back.
        let _ = std::fs::rename(&old, exe);
        let _ = std::fs::remove_file(&new);
        return Err(format!("can't install the new version ({e})"));
    }
    Ok(())
}

/// The running executable, when it is an installed `geng-fi.exe` (not a
/// development build from `target\`).
fn updatable_exe() -> Option<PathBuf> {
    if cfg!(debug_assertions) {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    let name = exe.file_name()?.to_str()?.to_ascii_lowercase();
    let in_target = exe.components().any(|c| c.as_os_str().eq_ignore_ascii_case("target"));
    (name == ASSET_NAME && !in_target).then_some(exe)
}

/// Deletes what the previous update left behind.
pub fn cleanup_previous() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::remove_file(old_path(&exe));
        let _ = std::fs::remove_file(exe.with_extension("exe.new"));
    }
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
