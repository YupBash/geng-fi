//! Disk-cached thumbnail fetching (the artwork part of `Host` for the daemon).
//!
//! * Google image URLs are rewritten to the requested size
//!   ([`gengfi_model::media::resize_thumbnail_url`]),
//! * files live in `paths.artwork_cache_dir()`, named by the SHA-1 of the final URL,
//! * total size is bounded with least-recently-used eviction,
//! * only `http(s)` URLs on known image hosts are fetched, so the local API cannot
//!   be abused to make the daemon request arbitrary (e.g. intranet) URLs.

use gengfi_model::diagnostics::CacheStats;
use gengfi_model::media::resize_thumbnail_url;
use gengfi_model::paths::write_atomic;
use gengfi_model::{GengfiError, Result};
use gengfi_plugin::ArtworkBytes;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// Hosts (and their subdomains) artwork may be fetched from.
pub const DEFAULT_ALLOWED_HOSTS: &[&str] = &["googleusercontent.com", "ggpht.com", "ytimg.com", "youtube.com"];

/// Tunables of the artwork cache.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtworkConfig {
    /// Images larger than this are rejected.
    pub max_image_bytes: u64,
    /// Total size of the disk cache before LRU eviction.
    pub max_total_bytes: u64,
    /// Whole-request timeout for a fetch.
    pub timeout: Duration,
    /// Domain suffixes artwork may be fetched from (`example.com` also allows
    /// `img.example.com`).
    pub allowed_hosts: Vec<String>,
}

impl Default for ArtworkConfig {
    fn default() -> Self {
        Self {
            max_image_bytes: 5 * 1024 * 1024,
            max_total_bytes: 64 * 1024 * 1024,
            timeout: Duration::from_secs(15),
            allowed_hosts: DEFAULT_ALLOWED_HOSTS.iter().map(|s| (*s).to_owned()).collect(),
        }
    }
}

#[derive(Default)]
struct Index {
    entries: HashMap<String, Entry>,
    total: u64,
    clock: u64,
}

struct Entry {
    bytes: u64,
    last_used: u64,
}

impl Index {
    fn touch(&mut self, key: &str) -> bool {
        self.clock += 1;
        let clock = self.clock;
        match self.entries.get_mut(key) {
            Some(e) => {
                e.last_used = clock;
                true
            }
            None => false,
        }
    }

    fn insert(&mut self, key: String, bytes: u64) {
        self.clock += 1;
        if let Some(old) = self.entries.insert(key, Entry { bytes, last_used: self.clock }) {
            self.total -= old.bytes;
        }
        self.total += bytes;
    }

    fn remove(&mut self, key: &str) -> Option<u64> {
        let e = self.entries.remove(key)?;
        self.total -= e.bytes;
        Some(e.bytes)
    }

    /// Removes least recently used entries until `total <= max`; returns their keys.
    fn evict(&mut self, max: u64) -> Vec<String> {
        let mut out = Vec::new();
        while self.total > max {
            let Some(key) = self.entries.iter().min_by_key(|(_, e)| e.last_used).map(|(k, _)| k.clone()) else {
                break;
            };
            self.remove(&key);
            out.push(key);
        }
        out
    }
}

/// Thread-safe artwork cache.
pub struct ArtworkCache {
    dir: PathBuf,
    config: ArtworkConfig,
    agent: ureq::Agent,
    index: Mutex<Index>,
    hits: AtomicU64,
    misses: AtomicU64,
}

impl ArtworkCache {
    /// Opens (and indexes) the cache directory `dir`, creating it if needed.
    pub fn new(dir: PathBuf, config: ArtworkConfig) -> Self {
        // Windows certificate store: ureq defaults to the bundled WebPki roots, which are
        // not compiled in (SChannel then rejects every chain).
        let tls = ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::NativeTls)
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build();
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .http_status_as_error(false)
            .timeout_global(Some(config.timeout))
            .timeout_connect(Some(Duration::from_secs(5)))
            // Redirects could point outside the allow-list.
            .max_redirects(0)
            .user_agent(format!("Geng-fi/{}", env!("CARGO_PKG_VERSION")))
            .build()
            .into();
        if let Err(e) = fs::create_dir_all(&dir) {
            tracing::warn!("cannot create artwork cache dir {}: {e}", dir.display());
        }
        let cache = Self {
            index: Mutex::new(scan_dir(&dir)),
            dir,
            config,
            agent,
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
        };
        cache.evict();
        cache
    }

    /// Image bytes for `url`, resized to `size` px for Google image URLs.
    pub fn get(&self, url: &str, size: Option<u32>) -> Result<ArtworkBytes> {
        check_url(url, &self.config.allowed_hosts)?;
        let final_url = match size {
            Some(px) => resize_thumbnail_url(url, px.clamp(16, 2048)),
            None => url.to_owned(),
        };
        let key = cache_key(&final_url);
        if let Some(found) = self.lookup(&key) {
            self.hits.fetch_add(1, Ordering::Relaxed);
            return Ok(found);
        }
        self.misses.fetch_add(1, Ordering::Relaxed);
        let bytes = self.fetch(&final_url)?;
        let content_type = sniff_image(&bytes)
            .ok_or_else(|| GengfiError::unsupported("artwork response is not a JPEG/PNG/WebP/GIF image"))?;
        self.store(&key, &bytes);
        Ok(ArtworkBytes { bytes, content_type: content_type.to_owned() })
    }

    /// Cache statistics for diagnostics.
    pub fn stats(&self) -> CacheStats {
        let index = self.index.lock();
        CacheStats {
            name: "artwork".into(),
            entries: index.entries.len() as u64,
            bytes: index.total,
            capacity_bytes: self.config.max_total_bytes,
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
        }
    }

    /// Deletes every cached image.
    pub fn clear(&self) {
        let keys: Vec<String> = {
            let mut index = self.index.lock();
            let keys = index.entries.keys().cloned().collect();
            *index = Index::default();
            keys
        };
        for k in keys {
            let _ = fs::remove_file(self.dir.join(k));
        }
    }

    fn lookup(&self, key: &str) -> Option<ArtworkBytes> {
        if !self.index.lock().touch(key) {
            return None;
        }
        let path = self.dir.join(key);
        match fs::read(&path) {
            Ok(bytes) => match sniff_image(&bytes) {
                Some(ct) => return Some(ArtworkBytes { content_type: ct.to_owned(), bytes }),
                None => {
                    let _ = fs::remove_file(&path);
                }
            },
            Err(e) => tracing::debug!("artwork cache entry {key} unreadable: {e}"),
        }
        self.index.lock().remove(key);
        None
    }

    fn store(&self, key: &str, bytes: &[u8]) {
        if bytes.len() as u64 > self.config.max_total_bytes {
            return;
        }
        if let Err(e) = write_atomic(&self.dir.join(key), bytes) {
            tracing::warn!("cannot write artwork cache entry: {e}");
            return;
        }
        self.index.lock().insert(key.to_owned(), bytes.len() as u64);
        self.evict();
    }

    fn evict(&self) {
        let evicted = self.index.lock().evict(self.config.max_total_bytes);
        for k in evicted {
            let _ = fs::remove_file(self.dir.join(k));
        }
    }

    fn fetch(&self, url: &str) -> Result<Vec<u8>> {
        let mut resp = self
            .agent
            .get(url)
            .header("Accept", "image/webp,image/png,image/jpeg,image/*")
            .call()
            .map_err(|e| GengfiError::network(format!("artwork fetch failed: {e}")))?;
        let status = resp.status().as_u16();
        if status == 404 {
            return Err(GengfiError::not_found("artwork not found"));
        }
        if status != 200 {
            return Err(GengfiError::http(status, "artwork fetch failed"));
        }
        let max = self.config.max_image_bytes;
        let declared = resp
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok());
        if declared.is_some_and(|len| len > max) {
            return Err(GengfiError::invalid(format!("artwork larger than {max} bytes")));
        }
        resp.body_mut()
            .with_config()
            .limit(max)
            .read_to_vec()
            .map_err(|e| GengfiError::network(format!("reading artwork: {e}")))
    }
}

/// File name of a cache entry: hex SHA-1 of the final URL.
fn cache_key(url: &str) -> String {
    sha1_smol::Sha1::from(url.as_bytes()).digest().to_string()
}

fn is_cache_file_name(name: &str) -> bool {
    name.len() == 40 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Rebuilds the index from the files on disk (oldest modification = least recent).
fn scan_dir(dir: &Path) -> Index {
    let mut files: Vec<(String, u64, std::time::SystemTime)> = Vec::new();
    if let Ok(rd) = fs::read_dir(dir) {
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !is_cache_file_name(&name) {
                continue;
            }
            if let Ok(meta) = entry.metadata()
                && meta.is_file()
            {
                files.push((name, meta.len(), meta.modified().unwrap_or(std::time::UNIX_EPOCH)));
            }
        }
    }
    files.sort_by_key(|(_, _, t)| *t);
    let mut index = Index::default();
    for (name, len, _) in files {
        index.insert(name, len);
    }
    index
}

/// Content type from the magic bytes (JPEG, PNG, WebP, GIF).
pub fn sniff_image(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("image/png")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else {
        None
    }
}

/// Accepts only absolute `http(s)` URLs whose host is in (or below) `allowed`.
pub fn check_url(url: &str, allowed: &[String]) -> Result<()> {
    let bad = |why: &str| Err(GengfiError::invalid(format!("artwork URL rejected: {why}")));
    if url.len() > 4096 || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return bad("malformed");
    }
    let lower = url.to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://")) else {
        return bad("only http(s) URLs are allowed");
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.contains('@') {
        return bad("credentials are not allowed");
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if !h.contains(']') || h.ends_with(']') => (h, Some(p)),
        _ => (authority, None),
    };
    if port.is_some_and(|p| p.parse::<u16>().is_err()) {
        return bad("invalid port");
    }
    let host = host.trim_end_matches('.');
    if host.is_empty() {
        return bad("missing host");
    }
    let ok = allowed.iter().any(|a| {
        let a = a.to_ascii_lowercase();
        host == a || host.strip_suffix(a.as_str()).is_some_and(|prefix| prefix.ends_with('.'))
    });
    if ok { Ok(()) } else { bad("host not allowed") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0];

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gengfi-artwork-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn url_allow_list() {
        let allowed: Vec<String> = DEFAULT_ALLOWED_HOSTS.iter().map(|s| s.to_string()).collect();
        assert!(check_url("https://lh3.googleusercontent.com/abc=w60-h60", &allowed).is_ok());
        assert!(check_url("https://i.ytimg.com/vi/x/hqdefault.jpg", &allowed).is_ok());
        assert!(check_url("http://yt3.ggpht.com:443/a", &allowed).is_ok());
        assert!(check_url("https://youtube.com/x", &allowed).is_ok());
        assert!(check_url("https://evilyoutube.com/x", &allowed).is_err());
        assert!(check_url("https://youtube.com.evil.net/x", &allowed).is_err());
        assert!(check_url("https://user@lh3.googleusercontent.com/", &allowed).is_err());
        assert!(check_url("file:///C:/Windows/win.ini", &allowed).is_err());
        assert!(check_url("http://127.0.0.1:8080/", &allowed).is_err());
        assert!(check_url("https://lh3.googleusercontent.com:abc/", &allowed).is_err());
        assert!(check_url("https://lh3.googleusercontent.com/a b", &allowed).is_err());
    }

    #[test]
    fn sniffing() {
        assert_eq!(sniff_image(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("image/jpeg"));
        assert_eq!(sniff_image(PNG), Some("image/png"));
        assert_eq!(sniff_image(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(sniff_image(b"GIF89a.."), Some("image/gif"));
        assert_eq!(sniff_image(b"<html>"), None);
        assert_eq!(sniff_image(b""), None);
    }

    #[test]
    fn lru_eviction_and_rescan() {
        let dir = temp_dir("lru");
        let cfg = ArtworkConfig { max_total_bytes: 30, ..Default::default() };
        let cache = ArtworkCache::new(dir.clone(), cfg.clone());
        let (a, b, c) = (cache_key("a"), cache_key("b"), cache_key("c"));
        cache.store(&a, &[0xFF, 0xD8, 0xFF, 1, 2, 3, 4, 5, 6, 7]);
        cache.store(&b, &[0xFF, 0xD8, 0xFF, 1, 2, 3, 4, 5, 6, 7]);
        assert!(cache.lookup(&a).is_some()); // a is now more recent than b
        cache.store(&c, &[0xFF, 0xD8, 0xFF, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
        assert!(cache.lookup(&b).is_none(), "least recently used evicted");
        assert!(cache.lookup(&a).is_some());
        assert!(cache.lookup(&c).is_some());
        assert!(!dir.join(&b).exists());
        let st = cache.stats();
        assert_eq!(st.entries, 2);
        assert_eq!(st.bytes, 24);
        // A new instance indexes the existing files.
        let again = ArtworkCache::new(dir.clone(), cfg);
        assert_eq!(again.stats().entries, 2);
        again.clear();
        assert_eq!(again.stats().entries, 0);
        let _ = fs::remove_dir_all(dir);
    }

    /// Serves `responses` (one per connection) on a random local port.
    fn serve(responses: Vec<Vec<u8>>) -> (u16, std::thread::JoinHandle<usize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let mut served = 0;
            for resp in responses {
                let Ok((mut stream, _)) = listener.accept() else { break };
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(&resp);
                served += 1;
            }
            served
        });
        (port, handle)
    }

    fn http_response(body: &[u8]) -> Vec<u8> {
        let mut r =
            format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).into_bytes();
        r.extend_from_slice(body);
        r
    }

    #[test]
    fn fetches_and_caches_from_local_server() {
        let (port, server) = serve(vec![http_response(PNG), http_response(b"<html>not an image</html>")]);
        let dir = temp_dir("fetch");
        let cfg = ArtworkConfig { allowed_hosts: vec!["127.0.0.1".into()], ..Default::default() };
        let cache = ArtworkCache::new(dir.clone(), cfg);
        let url = format!("http://127.0.0.1:{port}/img.png");
        let first = cache.get(&url, Some(120)).unwrap();
        assert_eq!(first.content_type, "image/png");
        assert_eq!(first.bytes, PNG);
        // Second call is served from disk (the server would answer HTML now).
        let second = cache.get(&url, Some(120)).unwrap();
        assert_eq!(second, first);
        let st = cache.stats();
        assert_eq!((st.hits, st.misses, st.entries), (1, 1, 1));
        // A different URL gets the HTML answer and is rejected.
        let err = cache.get(&format!("http://127.0.0.1:{port}/other"), None).unwrap_err();
        assert_eq!(err.kind, gengfi_model::ErrorKind::Unsupported);
        assert_eq!(server.join().unwrap(), 2);
        // Disallowed hosts never reach the network.
        assert!(cache.get("http://localhost:1/x", None).is_err());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn oversized_images_are_rejected() {
        let big = vec![0xFFu8; 64];
        let (port, server) = serve(vec![http_response(&big)]);
        let dir = temp_dir("big");
        let cfg = ArtworkConfig { allowed_hosts: vec!["127.0.0.1".into()], max_image_bytes: 16, ..Default::default() };
        let cache = ArtworkCache::new(dir.clone(), cfg);
        assert!(cache.get(&format!("http://127.0.0.1:{port}/big"), None).is_err());
        let _ = server.join();
        let _ = fs::remove_dir_all(dir);
    }
}
