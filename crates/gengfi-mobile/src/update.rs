//! Updates from GitHub: at start the app looks for a newer release; one tap
//! downloads the APK (size and SHA-256 checked) and opens Android's installer,
//! which asks to confirm. Settings and sign-in are kept (same signing key).

use crate::i18n::tr;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

const LATEST: &str = "https://api.github.com/repos/YupBash/geng-fi/releases/latest";
const ASSET: &str = "geng-fi.apk";

#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: String,
    url: String,
    size: u64,
    sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum Update {
    #[default]
    None,
    Available(Release),
    /// Bytes received out of the total.
    Downloading(u64, u64),
    /// Downloaded and handed to the installer.
    Ready(Release),
    Failed(String),
}

pub type Shared = Arc<parking_lot::Mutex<Update>>;

fn parse(tag: &str) -> Option<(u64, u64, u64)> {
    let core = tag.trim().trim_start_matches(['v', 'V']).split(['-', '+']).next()?;
    let mut p = core.split('.').map(|x| x.parse::<u64>().ok());
    Some((p.next()??, p.next().unwrap_or(Some(0))?, p.next().unwrap_or(Some(0))?))
}

pub(crate) fn is_newer(tag: &str, current: &str) -> bool {
    matches!((parse(tag), parse(current)), (Some(a), Some(b)) if a > b)
}

pub(crate) fn agent(timeout: Duration) -> ureq::Agent {
    // The system TLS (OpenSSL on Android, reading its root certificates).
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(timeout))
        .user_agent(concat!("geng-fi-android/", env!("CARGO_PKG_VERSION")))
        .build()
        .new_agent()
}

/// The latest release when newer than `current`.
fn latest(current: &str) -> Option<Release> {
    let doc: serde_json::Value = match agent(Duration::from_secs(15))
        .get(LATEST)
        .call()
        .map_err(|e| e.to_string())
        .and_then(|mut r| r.body_mut().read_json().map_err(|e| e.to_string()))
    {
        Ok(doc) => doc,
        Err(e) => {
            #[cfg(target_os = "android")]
            log::warn!("update check: {e}");
            #[cfg(not(target_os = "android"))]
            eprintln!("update check: {e}");
            return None;
        }
    };
    let tag = doc["tag_name"].as_str()?;
    if !is_newer(tag, current) {
        return None;
    }
    let asset = doc["assets"].as_array()?.iter().find(|a| a["name"].as_str() == Some(ASSET))?;
    let url = asset["browser_download_url"].as_str()?;
    if !url.starts_with("https://github.com/") {
        return None;
    }
    Some(Release {
        version: tag.trim_start_matches(['v', 'V']).to_owned(),
        url: url.to_owned(),
        size: asset["size"].as_u64().unwrap_or(0),
        sha256: asset["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).map(str::to_ascii_lowercase),
    })
}

/// Looks for a newer release on a thread; sets `Available` when there is one.
pub fn check(state: Shared, ctx: egui::Context) {
    std::thread::spawn(move || {
        let found = latest(env!("CARGO_PKG_VERSION"));
        if let Some(release) = found {
            let mut s = state.lock();
            if *s == Update::None {
                *s = Update::Available(release);
            }
            ctx.request_repaint();
        }
    });
}

/// Downloads `release` to `<files>/update.apk`, checks it, then opens the installer.
pub fn install(state: Shared, ctx: egui::Context, release: Release, files: PathBuf) {
    *state.lock() = Update::Downloading(0, release.size);
    std::thread::spawn(move || {
        let result = (|| -> Result<(), String> {
            let mut response = agent(Duration::from_secs(600))
                .get(&release.url)
                .call()
                .map_err(|e| format!("{}: {e}", tr("Download failed")))?;
            let mut reader = response.body_mut().with_config().limit(200 << 20).reader();
            let mut bytes = Vec::with_capacity(release.size as usize);
            let mut chunk = [0u8; 64 * 1024];
            loop {
                let n = reader.read(&mut chunk).map_err(|e| format!("{}: {e}", tr("Download failed")))?;
                if n == 0 {
                    break;
                }
                bytes.extend_from_slice(&chunk[..n]);
                *state.lock() = Update::Downloading(bytes.len() as u64, release.size);
                ctx.request_repaint();
            }
            if release.size > 0 && bytes.len() as u64 != release.size {
                return Err(tr("The download is incomplete").to_owned());
            }
            let Some(expected) = &release.sha256 else {
                return Err(tr("The update could not be verified").to_owned());
            };
            let got: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
            if &got != expected {
                return Err(tr("The update could not be verified").to_owned());
            }
            std::fs::write(files.join("update.apk"), &bytes).map_err(|e| e.to_string())?;
            Ok(())
        })();
        *state.lock() = match result {
            Ok(()) => {
                crate::platform::install_update();
                Update::Ready(release)
            }
            Err(e) => Update::Failed(e),
        };
        ctx.request_repaint();
    });
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "network"]
    fn finds_a_newer_release() {
        assert!(super::latest("0.0.1").is_some());
    }
}
