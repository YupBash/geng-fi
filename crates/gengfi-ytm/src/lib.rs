//! # gengfi-ytm
//!
//! The network layer of the YouTube Music backend:
//!
//! * [`transport`]: the InnerTube HTTP client (ureq + SChannel TLS), lazily
//!   bootstrapped session (client version, visitor data, hl/gl) persisted in
//!   `<data_dir>/innertube_state.json`, rate limiting, retries, error mapping and
//!   network statistics;
//! * [`auth`]: browser headers / cookies.txt / experimental OAuth credentials,
//!   `SAPISIDHASH`, and the pluggable [`SecretStore`];
//! * [`YtMusic`]: implements [`Catalog`](gengfi_model::service::Catalog) and
//!   [`AccountService`](gengfi_model::service::AccountService) on top of the pure
//!   protocol crate `gengfi-innertube`;
//! * [`resolver`]: native InnerTube player clients, yt-dlp fallback and the chain.
//!
//! Every call is blocking; the engine runs them on worker threads.

pub mod account;
pub mod auth;
pub mod cache;
pub mod catalog;
pub mod config;
pub mod resolver;
mod sync;
pub mod transport;
mod util;

pub use auth::{BrowserCredentials, FileSecretStore, SecretStore, StoredCredentials};
pub use config::{YtDlpMode, YtmConfig};
pub use resolver::{ChainResolver, NativeResolver, PlayerClientSpec, YtDlpResolver};
pub use transport::{InnerTubeClient, SessionState};

use crate::sync::{Mutex, RwLock};
use account::AuthState;
use cache::TtlCache;
use catalog::Cached;
use gengfi_model::Result;
use gengfi_model::diagnostics::NetworkStats;
use gengfi_model::paths::AppPaths;
use gengfi_model::service::StreamResolver;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock, Weak};
use std::time::{Duration, Instant};

/// The YouTube Music backend: catalog, account service and stream resolver factory.
pub struct YtMusic {
    config: YtmConfig,
    transport: Arc<InnerTubeClient>,
    secrets: Box<dyn SecretStore>,
    auth: RwLock<AuthState>,
    /// Serializes OAuth token refreshes.
    oauth_refresh: Mutex<()>,
    oauth_pending: Mutex<Option<account::PendingDeviceFlow>>,
    cache: Mutex<TtlCache<Cached>>,
    data_dir: PathBuf,
    /// One-click browser sign-in state, shared with its worker thread.
    browser_login: Arc<Mutex<account::BrowserLoginSlot>>,
    /// Serializes writes to the secret store (latest credentials win).
    save_lock: Mutex<()>,
    /// Last save of cookies YouTube renewed.
    cookies_saved: Mutex<Option<Instant>>,
    /// YouTube cleared a sign-in cookie of the current session.
    cookies_cleared: AtomicBool,
    /// Start of the last automatic session check.
    recheck: Mutex<Option<Instant>>,
    /// Told when an automatic check changes the account status.
    auth_listener: OnceLock<account::AuthListener>,
    /// See [`YtMusic::stream_resolver`].
    resolver: OnceLock<Arc<ChainResolver>>,
    /// Weak self reference (handed to background threads).
    this: Weak<YtMusic>,
}

impl std::fmt::Debug for YtMusic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("YtMusic").field("method", &self.auth.read().status.method).finish_non_exhaustive()
    }
}

impl YtMusic {
    /// Creates the backend and loads stored credentials from `secrets`. Does not
    /// touch the network (the session is bootstrapped on the first request).
    pub fn new(config: YtmConfig, paths: &AppPaths, secrets: Box<dyn SecretStore>) -> Result<Arc<YtMusic>> {
        let state_path = paths.data_dir.join(transport::session::STATE_FILE_NAME);
        let transport = Arc::new(InnerTubeClient::new(&config, Some(state_path))?);
        let auth = AuthState::load(secrets.as_ref());
        let cache = TtlCache::new(Duration::from_secs(config.cache_ttl_secs), config.cache_max_entries.min(4096));
        Ok(Arc::new_cyclic(|this: &Weak<YtMusic>| {
            // Cookies YouTube renews on authenticated answers update the stored session.
            let weak = this.clone();
            transport.observe_cookies(Box::new(move |host, sent, set_cookies| {
                if let Some(ytm) = weak.upgrade() {
                    ytm.absorb_cookies(host, sent, set_cookies);
                }
            }));
            YtMusic {
                config,
                transport,
                secrets,
                auth: RwLock::new(auth),
                oauth_refresh: Mutex::new(()),
                oauth_pending: Mutex::new(None),
                cache: Mutex::new(cache),
                data_dir: paths.data_dir.clone(),
                browser_login: Arc::new(Mutex::new(account::BrowserLoginSlot::default())),
                save_lock: Mutex::new(()),
                cookies_saved: Mutex::new(None),
                cookies_cleared: AtomicBool::new(false),
                recheck: Mutex::new(None),
                auth_listener: OnceLock::new(),
                resolver: OnceLock::new(),
                this: this.clone(),
            }
        }))
    }

    /// The configuration in use.
    pub fn config(&self) -> &YtmConfig {
        &self.config
    }

    /// The shared InnerTube transport.
    pub fn transport(&self) -> &Arc<InnerTubeClient> {
        &self.transport
    }

    /// Network counters (requests, errors, bytes, last error, online flag).
    pub fn network_stats(&self) -> NetworkStats {
        self.transport.network_stats()
    }

    /// The configured resolver chain: one native resolver per
    /// `config.stream_clients` entry, then yt-dlp according to `config.use_ytdlp`.
    /// Always the same one: what it learns about refused streams serves everybody.
    pub fn stream_resolver(self: &Arc<Self>) -> Arc<ChainResolver> {
        self.resolver.get_or_init(|| Arc::new(self.build_resolver())).clone()
    }

    fn build_resolver(self: &Arc<Self>) -> ChainResolver {
        let mut chain: Vec<Arc<dyn StreamResolver>> = self
            .config
            .stream_clients
            .iter()
            .map(|spec| Arc::new(NativeResolver::new(self.transport.clone(), spec.clone())) as Arc<dyn StreamResolver>)
            .collect();
        let exe = resolver::locate_ytdlp(self.config.ytdlp_path.as_deref());
        let include = match self.config.use_ytdlp {
            YtDlpMode::Never => false,
            YtDlpMode::Always => true,
            YtDlpMode::Auto => exe.is_some(),
        };
        if include {
            let cookies: Option<resolver::ytdlp::CookieSource> = self.config.ytdlp_cookies.then(|| {
                let weak: Weak<YtMusic> = Arc::downgrade(self);
                Box::new(move || weak.upgrade().and_then(|y| y.browser_cookie())) as resolver::ytdlp::CookieSource
            });
            chain.push(Arc::new(YtDlpResolver::new(exe, cookies, self.data_dir.clone())));
        }
        tracing::debug!(resolvers = ?chain.iter().map(|r| r.name().to_owned()).collect::<Vec<_>>(), "stream resolver chain");
        ChainResolver::new(chain).remembered_in(self.data_dir.join(resolver::chain::REFUSED_FILE_NAME))
    }

    /// Cookie header of the stored browser credentials, if any.
    fn browser_cookie(&self) -> Option<String> {
        self.auth.read().creds.as_ref()?.browser.as_ref().map(|b| b.cookie.clone())
    }

    /// Drops every cached catalog response.
    pub fn clear_cache(&self) {
        self.cache.lock().clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_model::ErrorKind;
    use gengfi_model::service::{AccountService, AuthMethod, Catalog};

    fn temp_paths(tag: &str) -> AppPaths {
        AppPaths::portable(std::env::temp_dir().join(format!("gengfi-ytm-{tag}-{}", std::process::id())))
    }

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn construction_is_offline_and_library_needs_auth() {
        assert_send_sync::<YtMusic>();
        let paths = temp_paths("lib");
        let store = FileSecretStore::new(paths.credentials_file());
        let cfg = YtmConfig { use_ytdlp: YtDlpMode::Never, ..Default::default() };
        let ytm = YtMusic::new(cfg, &paths, Box::new(store)).unwrap();
        assert_eq!(ytm.status().method, AuthMethod::None);
        assert!(!ytm.status().signed_in);
        assert_eq!(ytm.library_playlists(None).unwrap_err().kind, ErrorKind::Auth);
        assert_eq!(ytm.liked_songs(None).unwrap_err().kind, ErrorKind::Auth);
        assert_eq!(ytm.history().unwrap_err().kind, ErrorKind::Auth);
        // Signed out: best-effort history reporting is a no-op.
        ytm.report_playback(&gengfi_model::VideoId::new("J7p4bzqLvCw")).unwrap();
        assert_eq!(ytm.network_stats().requests, 0);
        assert_eq!(ytm.stream_resolver().name(), "chain");
        // No browser flow running: status is idle and cancel is a no-op.
        assert_eq!(ytm.browser_login_status().unwrap().state, gengfi_model::service::BrowserLoginPhase::Idle);
        assert_eq!(ytm.browser_login_cancel().unwrap().state, gengfi_model::service::BrowserLoginPhase::Idle);
        ytm.logout().unwrap();
        let _ = std::fs::remove_dir_all(paths.data_dir.parent().unwrap_or(&paths.data_dir));
    }

    /// What playback finds out serves the offline downloads too, and the other
    /// way round.
    #[test]
    fn a_refused_stream_counts_for_every_user_of_the_resolver() {
        let paths = temp_paths("refused");
        let store = FileSecretStore::new(paths.credentials_file());
        let cfg = YtmConfig { use_ytdlp: YtDlpMode::Never, ..Default::default() };
        let ytm = YtMusic::new(cfg, &paths, Box::new(store)).unwrap();
        assert_eq!(ytm.stream_resolver().names(), ["native:visionos", "native:ios_producer"]);
        let stream = gengfi_model::StreamInfo { resolver: "native:visionos".into(), ..Default::default() };
        ytm.stream_resolver().refused(&stream);
        assert_eq!(ytm.stream_resolver().names(), ["native:ios_producer", "native:visionos"]);
        // The next start of the app, with the same visitor data, knows it too.
        let store = FileSecretStore::new(paths.credentials_file());
        let cfg = YtmConfig { use_ytdlp: YtDlpMode::Never, ..Default::default() };
        let ytm = YtMusic::new(cfg, &paths, Box::new(store)).unwrap();
        assert_eq!(ytm.stream_resolver().names(), ["native:ios_producer", "native:visionos"]);
        let _ = std::fs::remove_dir_all(paths.data_dir.parent().unwrap_or(&paths.data_dir));
    }

    #[test]
    fn stored_credentials_are_loaded() {
        let paths = temp_paths("creds");
        let store = FileSecretStore::new(paths.credentials_file());
        StoredCredentials {
            method: AuthMethod::Cookies,
            browser: Some(BrowserCredentials::from_cookie("SAPISID=x").unwrap()),
            account: Some(gengfi_model::AccountInfo { name: "Someone".into(), ..Default::default() }),
            ..Default::default()
        }
        .save(&store)
        .unwrap();
        let ytm = YtMusic::new(YtmConfig::default(), &paths, Box::new(store.clone())).unwrap();
        let st = ytm.status();
        assert_eq!(st.method, AuthMethod::Cookies);
        assert!(st.signed_in);
        assert_eq!(st.account.map(|a| a.name).as_deref(), Some("Someone"));
        assert_eq!(ytm.browser_cookie().as_deref(), Some("SAPISID=x"));
        ytm.logout().unwrap();
        assert!(store.load().unwrap().is_none());
        assert!(!ytm.status().signed_in);
        let _ = std::fs::remove_dir_all(paths.data_dir.parent().unwrap_or(&paths.data_dir));
    }
}
