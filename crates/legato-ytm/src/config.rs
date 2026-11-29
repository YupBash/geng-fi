//! Backend configuration (`[youtube]` section of the daemon config).

use crate::resolver::PlayerClientSpec;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// When the yt-dlp fallback resolver is used.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum YtDlpMode {
    /// Only when an executable is found (configured path or `PATH`).
    #[default]
    Auto,
    /// Always part of the chain (fails with `Unavailable` when not installed).
    Always,
    /// Never used.
    Never,
}

/// Configuration of the YouTube Music backend. Every field has a default, so an
/// empty TOML table is a valid configuration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct YtmConfig {
    /// InnerTube `hl` (UI language of returned labels). `"auto"` detects it from the
    /// OS locale, falling back to `"en"`.
    pub language: String,
    /// InnerTube `gl` (content region). `"auto"` uses the `GL` scraped from the
    /// music.youtube.com page (IP based), falling back to `"US"`.
    pub region: String,
    /// Timeout of a whole HTTP call, in seconds.
    pub request_timeout_secs: u64,
    /// Token-bucket rate limit applied to every request sent to YouTube.
    pub max_requests_per_second: f64,
    /// HTTP(S) or SOCKS proxy URL (e.g. `http://127.0.0.1:8080`).
    pub proxy: Option<String>,
    /// InnerTube player clients tried in order by the native resolver. Overridable so
    /// client versions can be updated without recompiling.
    pub stream_clients: Vec<PlayerClientSpec>,
    /// Whether the yt-dlp fallback resolver is part of the chain.
    pub use_ytdlp: YtDlpMode,
    /// Explicit yt-dlp executable (otherwise searched on `PATH`).
    pub ytdlp_path: Option<PathBuf>,
    /// Pass the signed-in browser cookies to yt-dlp (needed for age-restricted videos).
    pub ytdlp_cookies: bool,
    /// Report played tracks to the account history (best effort).
    pub report_history: bool,
    /// Lifetime of cached public catalog responses, in seconds (0 disables the cache).
    pub cache_ttl_secs: u64,
    /// Maximum number of cached catalog responses.
    pub cache_max_entries: usize,
}

impl Default for YtmConfig {
    fn default() -> Self {
        Self {
            language: "auto".to_owned(),
            region: "auto".to_owned(),
            request_timeout_secs: 20,
            max_requests_per_second: 5.0,
            proxy: None,
            stream_clients: PlayerClientSpec::defaults(),
            use_ytdlp: YtDlpMode::Auto,
            ytdlp_path: None,
            ytdlp_cookies: false,
            report_history: true,
            cache_ttl_secs: 600,
            cache_max_entries: 256,
        }
    }
}

impl YtmConfig {
    /// Effective `hl` value (resolves `"auto"`).
    pub fn effective_language(&self) -> String {
        let configured = self.language.trim();
        if configured.is_empty() || configured.eq_ignore_ascii_case("auto") {
            detect_os_language().unwrap_or_else(|| "en".to_owned())
        } else {
            normalize_language(configured).unwrap_or_else(|| "en".to_owned())
        }
    }

    /// Explicit `gl` value, or `None` for `"auto"`.
    pub fn explicit_region(&self) -> Option<String> {
        let r = self.region.trim();
        (!r.is_empty() && !r.eq_ignore_ascii_case("auto") && r.len() <= 3)
            .then(|| r.to_ascii_uppercase())
    }
}

/// Converts a locale string (`fr_BE.UTF-8`, `fr-BE`, `zh-Hant-TW`, `C`) into an
/// InnerTube `hl` value (`fr`, `zh-TW`, ...). Returns `None` for unusable input.
pub fn normalize_language(locale: &str) -> Option<String> {
    let base = locale.split(['.', '@']).next()?.trim();
    let mut parts = base.split(['-', '_']).filter(|p| !p.is_empty());
    let lang = parts.next()?.to_ascii_lowercase();
    if lang.len() < 2 || lang.len() > 3 || !lang.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let rest: Vec<String> = parts.map(str::to_ascii_lowercase).collect();
    let region = rest.iter().find(|p| p.len() == 2).map(|r| r.to_ascii_uppercase());
    let hant = rest.iter().any(|p| p == "hant");
    Some(match (lang.as_str(), region.as_deref()) {
        ("zh", Some("TW" | "HK" | "MO")) => format!("zh-{}", region.unwrap_or_default()),
        ("zh", _) if hant => "zh-TW".to_owned(),
        ("zh", _) => "zh-CN".to_owned(),
        ("pt", Some("PT")) => "pt-PT".to_owned(),
        ("en", Some("GB" | "IN")) => format!("en-{}", region.unwrap_or_default()),
        ("es", Some(r)) if r != "ES" => "es-419".to_owned(),
        ("fr", Some("CA")) => "fr-CA".to_owned(),
        _ => lang,
    })
}

/// OS UI locale: `LC_ALL` / `LC_MESSAGES` / `LANG`, then the Windows user locale.
fn detect_os_language() -> Option<String> {
    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(v) = std::env::var(var)
            && let Some(l) = normalize_language(&v)
        {
            return Some(l);
        }
    }
    windows_locale().and_then(|l| normalize_language(&l))
}

#[cfg(windows)]
fn windows_locale() -> Option<String> {
    use windows_sys::Win32::Globalization::GetUserDefaultLocaleName;
    const LOCALE_NAME_MAX_LENGTH: usize = 85;
    let mut buf = [0u16; LOCALE_NAME_MAX_LENGTH];
    // SAFETY: `buf` is a valid writable buffer of the advertised length; the call
    // writes at most that many UTF-16 units (including the terminator).
    let len = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
    let len = usize::try_from(len).ok()?.checked_sub(1)?;
    String::from_utf16(buf.get(..len)?).ok()
}

#[cfg(not(windows))]
fn windows_locale() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_normalization() {
        assert_eq!(normalize_language("fr_BE.UTF-8").as_deref(), Some("fr"));
        assert_eq!(normalize_language("en-GB").as_deref(), Some("en-GB"));
        assert_eq!(normalize_language("en-US").as_deref(), Some("en"));
        assert_eq!(normalize_language("zh-Hant-TW").as_deref(), Some("zh-TW"));
        assert_eq!(normalize_language("zh_CN").as_deref(), Some("zh-CN"));
        assert_eq!(normalize_language("es-MX").as_deref(), Some("es-419"));
        assert_eq!(normalize_language("pt-BR").as_deref(), Some("pt"));
        assert_eq!(normalize_language("1234"), None);
        assert_eq!(normalize_language(""), None);
    }

    #[test]
    fn defaults_and_empty_toml_like_json() {
        let c: YtmConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(c, YtmConfig::default());
        assert_eq!(c.stream_clients.len(), 2);
        assert_eq!(c.stream_clients[0].client_name, "VISIONOS");
        assert_eq!(c.use_ytdlp, YtDlpMode::Auto);
        assert!(c.explicit_region().is_none());
        let c: YtmConfig =
            serde_json::from_str(r#"{"language":"de","region":"be","use_ytdlp":"never"}"#).unwrap();
        assert_eq!(c.effective_language(), "de");
        assert_eq!(c.explicit_region().as_deref(), Some("BE"));
        assert_eq!(c.use_ytdlp, YtDlpMode::Never);
        assert!(!YtmConfig::default().effective_language().is_empty());
    }
}
