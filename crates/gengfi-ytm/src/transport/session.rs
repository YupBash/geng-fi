//! InnerTube session state (client versions, visitor data, hl/gl), persisted in
//! `<data_dir>/innertube_state.json`.

use gengfi_innertube::YtCfg;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Fallback `WEB_REMIX` client version (verified 2026-11-29).
pub const FALLBACK_MUSIC_CLIENT_VERSION: &str = "1.20261124.13.00";
/// Fallback `WEB` client version (verified 2026-11-29).
pub const FALLBACK_WEB_CLIENT_VERSION: &str = "2.20261125.00.00";
/// Age after which the session is bootstrapped again.
pub const SESSION_MAX_AGE_SECS: u64 = 24 * 3600;
/// Longest visitor data taken. Those of InnerTube answers have about 90
/// characters; the page's token (568) gets "not a bot" checks from the player.
const MAX_VISITOR_DATA_LEN: usize = 256;
/// File name of the persisted state inside the data directory.
pub const STATE_FILE_NAME: &str = "innertube_state.json";

/// Whether the player can be asked with this visitor data.
pub fn usable_visitor_data(v: &str) -> bool {
    !v.is_empty() && v.len() <= MAX_VISITOR_DATA_LEN
}

/// Values injected into every InnerTube request context.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionState {
    /// `WEB_REMIX` client version (music.youtube.com).
    pub music_client_version: String,
    /// `WEB` client version (www.youtube.com).
    pub web_client_version: String,
    /// `X-Goog-Visitor-Id` / `context.client.visitorData`.
    pub visitor_data: Option<String>,
    /// Interface language.
    pub hl: String,
    /// Content region.
    pub gl: String,
    /// Player signature timestamp (`STS` of the page), when present.
    pub signature_timestamp: Option<u32>,
    /// Unix time of the last successful bootstrap (0 = never).
    pub fetched_at: u64,
}

impl Default for SessionState {
    fn default() -> Self {
        Self {
            music_client_version: FALLBACK_MUSIC_CLIENT_VERSION.to_owned(),
            web_client_version: FALLBACK_WEB_CLIENT_VERSION.to_owned(),
            visitor_data: None,
            hl: "en".to_owned(),
            gl: "US".to_owned(),
            signature_timestamp: None,
            fetched_at: 0,
        }
    }
}

impl SessionState {
    /// `true` when the state was bootstrapped less than [`SESSION_MAX_AGE_SECS`] ago
    /// and has visitor data (nothing plays without it).
    pub fn is_fresh(&self, now_secs: u64) -> bool {
        self.visitor_data.is_some()
            && self.fetched_at != 0
            && self.fetched_at <= now_secs + 300
            && now_secs.saturating_sub(self.fetched_at) < SESSION_MAX_AGE_SECS
    }

    /// The state after a bootstrap: versions and region from the page, visitor data
    /// from `ask` (an InnerTube call made without any), else a usable one of the page.
    /// Failing both, the current one is kept, unless it was `refused`.
    pub fn renewed(
        &self,
        cfg: &YtCfg,
        gl_override: Option<&str>,
        now_secs: u64,
        refused: bool,
        ask: impl FnOnce(&Self) -> Option<String>,
    ) -> Self {
        let mut next = Self { visitor_data: None, ..self.clone() };
        next.apply_ytcfg(cfg, gl_override, now_secs);
        let asked = ask(&Self { visitor_data: None, ..next.clone() }).filter(|v| usable_visitor_data(v));
        next.visitor_data = asked.or(next.visitor_data).or_else(|| self.visitor_data.clone().filter(|_| !refused));
        next
    }

    /// Merges the values scraped from the music.youtube.com page. `gl` is only
    /// taken from the page when `gl_override` is `None`.
    pub fn apply_ytcfg(&mut self, cfg: &YtCfg, gl_override: Option<&str>, now_secs: u64) {
        if let Some(v) = cfg.client_version.as_deref().filter(|v| looks_like_version(v)) {
            self.music_client_version = v.to_owned();
        }
        if let Some(vd) = cfg.visitor_data.as_deref().filter(|v| usable_visitor_data(v)) {
            self.visitor_data = Some(vd.to_owned());
        }
        match gl_override {
            Some(gl) => self.gl = gl.to_owned(),
            None => {
                if let Some(gl) = cfg.gl.as_deref().filter(|g| (2..=3).contains(&g.len())) {
                    self.gl = gl.to_ascii_uppercase();
                }
            }
        }
        self.fetched_at = now_secs;
    }

    /// Reads a persisted state (`None` when missing or unreadable), without the
    /// page's long token that versions up to 0.2.38 kept.
    pub fn load(path: &Path) -> Option<Self> {
        let bytes = std::fs::read(path).ok()?;
        if bytes.len() > 64 * 1024 {
            return None;
        }
        let mut state: Self = serde_json::from_slice(&bytes).ok()?;
        state.visitor_data = state.visitor_data.filter(|v| usable_visitor_data(v));
        Some(state)
    }

    /// Persists the state (best effort: failures are logged by the caller).
    pub fn save(&self, path: &Path) -> gengfi_model::Result<()> {
        gengfi_model::paths::write_atomic(path, &serde_json::to_vec_pretty(self)?)
    }
}

/// Extracts the `"STS":<digits>` value embedded in the page, if any.
pub fn scan_signature_timestamp(html: &str) -> Option<u32> {
    let pos = html.find("\"STS\":")?;
    let digits: String = html[pos + 6..].chars().take_while(char::is_ascii_digit).take(10).collect();
    digits.parse().ok()
}

fn looks_like_version(v: &str) -> bool {
    v.len() <= 32 && v.contains('.') && v.bytes().all(|b| b.is_ascii_digit() || b == b'.')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn freshness_and_ytcfg_merge() {
        let mut s = SessionState::default();
        assert!(!s.is_fresh(1000));
        let cfg = YtCfg {
            client_version: Some("1.20261201.01.00".into()),
            visitor_data: Some("CgtWSVNJVE9S".into()),
            api_key: None,
            gl: Some("be".into()),
            hl: Some("en".into()),
        };
        s.apply_ytcfg(&cfg, None, 1000);
        assert_eq!(s.music_client_version, "1.20261201.01.00");
        assert_eq!(s.visitor_data.as_deref(), Some("CgtWSVNJVE9S"));
        assert_eq!(s.gl, "BE");
        assert!(s.is_fresh(1000 + 3600));
        assert!(!s.is_fresh(1000 + SESSION_MAX_AGE_SECS));
        s.apply_ytcfg(&YtCfg { client_version: Some("garbage<script>".into()), ..cfg }, Some("FR"), 2000);
        assert_eq!(s.music_client_version, "1.20261201.01.00");
        assert_eq!(s.gl, "FR");
    }

    /// What the page gives since December 2026 (`EOM_VISITOR_DATA`, 568 characters).
    fn long_token() -> String {
        "Cg".repeat(284)
    }

    #[test]
    fn long_page_token_is_not_taken() {
        let mut s = SessionState::default();
        let cfg = YtCfg {
            client_version: Some("1.20261213.16.00".into()),
            visitor_data: Some(long_token()),
            ..Default::default()
        };
        s.apply_ytcfg(&cfg, None, 1000);
        assert_eq!(s.music_client_version, "1.20261213.16.00");
        assert_eq!(s.visitor_data, None);
        assert!(!s.is_fresh(1001), "a session without visitor data can't play anything");
    }

    #[test]
    fn long_token_of_an_older_version_is_dropped_on_load() {
        let dir = std::env::temp_dir().join(format!("gengfi-ytm-long-token-{}", std::process::id()));
        let path = dir.join(STATE_FILE_NAME);
        SessionState { visitor_data: Some(long_token()), fetched_at: 1000, ..Default::default() }.save(&path).unwrap();
        let s = SessionState::load(&path).unwrap();
        let _ = std::fs::remove_dir_all(dir);
        assert_eq!(s.visitor_data, None);
        assert!(!s.is_fresh(1001), "asks for another one at once");
    }

    #[test]
    fn visitor_data_comes_from_the_call_and_a_refused_one_goes() {
        let current = SessionState { visitor_data: Some("old".into()), fetched_at: 1, ..Default::default() };
        let page = |v: &str| YtCfg { visitor_data: Some(v.to_owned()), ..Default::default() };
        let renewed = |page_token: &str, refused: bool, answer: Option<String>| {
            let ask = |s: &SessionState| {
                assert_eq!(s.visitor_data, None, "asked as a newcomer");
                answer
            };
            current.renewed(&page(page_token), None, 1000, refused, ask).visitor_data
        };
        assert_eq!(renewed(&long_token(), true, Some("new".into())).as_deref(), Some("new"));
        assert_eq!(renewed("page", true, Some("new".into())).as_deref(), Some("new"));
        assert_eq!(renewed("page", true, None).as_deref(), Some("page"));
        assert_eq!(renewed(&long_token(), false, None).as_deref(), Some("old"));
        assert_eq!(renewed(&long_token(), true, None), None);
        assert_eq!(renewed(&long_token(), true, Some(long_token())), None);
    }

    #[test]
    fn sts_scan() {
        assert_eq!(scan_signature_timestamp(r#"ytcfg.set({"STS":20420,"X":1})"#), Some(20420));
        assert_eq!(scan_signature_timestamp("nothing"), None);
        assert_eq!(scan_signature_timestamp(r#""STS":"x""#), None);
    }

    #[test]
    fn persistence_roundtrip() {
        let dir = std::env::temp_dir().join(format!("gengfi-ytm-session-{}", std::process::id()));
        let path = dir.join(STATE_FILE_NAME);
        let s = SessionState { visitor_data: Some("vd".into()), fetched_at: 5, ..Default::default() };
        s.save(&path).unwrap();
        assert_eq!(SessionState::load(&path), Some(s));
        assert_eq!(SessionState::load(&dir.join("missing.json")), None);
        let _ = std::fs::remove_dir_all(dir);
    }
}
