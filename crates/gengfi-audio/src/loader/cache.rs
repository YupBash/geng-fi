//! Persistent audio cache: completed downloads live in `<dir>/<cache_key>.<ext>`,
//! evicted least-recently-used first when the directory exceeds its byte budget.
//!
//! Recency is the file modification time, refreshed on every cache hit, so the
//! cache needs no index file and survives crashes.

use gengfi_model::diagnostics::CacheStats;
use parking_lot::Mutex;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

/// A size-bounded directory of fully downloaded audio streams.
#[derive(Debug)]
pub struct AudioCache {
    dir: PathBuf,
    max_bytes: u64,
    hits: AtomicU64,
    misses: AtomicU64,
    /// Serializes insertions/evictions (two downloads finishing together).
    evict_lock: Mutex<()>,
}

impl AudioCache {
    /// Opens (creating if needed) the cache directory and enforces the budget once.
    pub fn new(dir: impl Into<PathBuf>, max_bytes: u64) -> io::Result<Self> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        let cache = Self {
            dir,
            max_bytes,
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            evict_lock: Mutex::new(()),
        };
        cache.evict(None)?;
        Ok(cache)
    }

    /// Cache directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Byte budget.
    pub fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    /// Path of the entry for `key` (sanitized so it can never escape the directory).
    pub fn path_for(&self, key: &str, ext: &str) -> PathBuf {
        self.dir.join(format!("{}.{}", sanitize(key), sanitize(ext)))
    }

    /// Returns the cached file for `key` if present (and of the expected size when
    /// known), refreshing its recency. Counts a hit or a miss.
    pub fn lookup(&self, key: &str, ext: &str, expected_len: Option<u64>) -> Option<PathBuf> {
        let path = self.path_for(key, ext);
        let found = match fs::metadata(&path) {
            Ok(meta) if meta.is_file() && meta.len() > 0 => match expected_len {
                Some(len) if len != meta.len() => {
                    // Truncated or stale entry: drop it.
                    let _ = fs::remove_file(&path);
                    false
                }
                _ => true,
            },
            _ => false,
        };
        if found {
            self.hits.fetch_add(1, Ordering::Relaxed);
            touch(&path);
            Some(path)
        } else {
            self.misses.fetch_add(1, Ordering::Relaxed);
            None
        }
    }

    /// Moves the completed file `src` into the cache as `key` and evicts older
    /// entries beyond the budget. Falls back to copying when renaming fails
    /// (e.g. different volumes). Returns the final path.
    pub fn insert(&self, src: &Path, key: &str, ext: &str) -> io::Result<PathBuf> {
        let _guard = self.evict_lock.lock();
        let dst = self.path_for(key, ext);
        if fs::rename(src, &dst).is_err() {
            fs::copy(src, &dst)?;
            let _ = fs::remove_file(src);
        }
        touch(&dst);
        self.evict_locked(Some(&dst))?;
        Ok(dst)
    }

    /// Deletes least-recently-used entries until the cache fits its budget,
    /// never deleting `keep`.
    pub fn evict(&self, keep: Option<&Path>) -> io::Result<()> {
        let _guard = self.evict_lock.lock();
        self.evict_locked(keep)
    }

    fn evict_locked(&self, keep: Option<&Path>) -> io::Result<()> {
        let mut entries = self.entries()?;
        let mut total: u64 = entries.iter().map(|e| e.1).sum();
        if total <= self.max_bytes {
            return Ok(());
        }
        entries.sort_by_key(|e| e.2);
        for (path, len, _) in entries {
            if total <= self.max_bytes {
                break;
            }
            if keep.is_some_and(|k| k == path) {
                continue;
            }
            match fs::remove_file(&path) {
                Ok(()) => {
                    tracing::debug!(path = %path.display(), len, "audio cache: evicted");
                    total = total.saturating_sub(len);
                }
                Err(e) => tracing::warn!(path = %path.display(), error = %e, "audio cache: eviction failed"),
            }
        }
        Ok(())
    }

    /// `(path, size, mtime)` of every cache entry (subdirectories are ignored).
    fn entries(&self) -> io::Result<Vec<(PathBuf, u64, SystemTime)>> {
        let mut out = Vec::new();
        for entry in fs::read_dir(&self.dir)? {
            let Ok(entry) = entry else { continue };
            let Ok(meta) = entry.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            out.push((entry.path(), meta.len(), mtime));
        }
        Ok(out)
    }

    /// Entry count, size and hit statistics (scans the directory).
    pub fn stats(&self) -> CacheStats {
        let entries = self.entries().unwrap_or_default();
        CacheStats {
            name: "audio".into(),
            entries: entries.len() as u64,
            bytes: entries.iter().map(|e| e.1).sum(),
            capacity_bytes: self.max_bytes,
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
        }
    }
}

/// Keeps `[A-Za-z0-9_-]`, replaces anything else with `_`.
pub(crate) fn sanitize(s: &str) -> String {
    let out: String = s
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .take(128)
        .collect();
    if out.is_empty() { "_".into() } else { out }
}

/// Refreshes the modification time (best effort).
fn touch(path: &Path) {
    if let Ok(f) = fs::OpenOptions::new().write(true).open(path) {
        let _ = f.set_modified(SystemTime::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gengfi-audio-cache-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn sanitize_keys() {
        assert_eq!(sanitize("abc-DEF_1"), "abc-DEF_1");
        assert_eq!(sanitize("../x\\y"), "___x_y");
        assert_eq!(sanitize(""), "_");
    }

    #[test]
    fn insert_lookup_evict() {
        let dir = tmp("lru");
        let cache = AudioCache::new(&dir, 250).unwrap();
        let src_dir = dir.join("partial");
        fs::create_dir_all(&src_dir).unwrap();
        let mut paths = Vec::new();
        for i in 0..3 {
            let src = src_dir.join(format!("{i}.part"));
            fs::write(&src, vec![i as u8; 100]).unwrap();
            let p = cache.insert(&src, &format!("k{i}"), "m4a").unwrap();
            assert!(!src.exists());
            // Distinct mtimes so the LRU order is deterministic.
            let f = fs::OpenOptions::new().write(true).open(&p).unwrap();
            f.set_modified(SystemTime::now() - Duration::from_secs(100 - i * 10)).unwrap();
            paths.push(p);
        }
        // 300 bytes > 250: the oldest (k0) was evicted when k2 was inserted.
        assert!(!paths[0].exists());
        assert!(paths[1].exists() && paths[2].exists());
        assert_eq!(cache.lookup("k0", "m4a", None), None);
        assert_eq!(cache.lookup("k1", "m4a", Some(100)).as_deref(), Some(paths[1].as_path()));
        // Wrong expected size drops the entry.
        assert_eq!(cache.lookup("k2", "m4a", Some(99)), None);
        assert!(!paths[2].exists());
        let s = cache.stats();
        assert_eq!((s.entries, s.bytes, s.hits, s.misses), (1, 100, 1, 2));
        let _ = fs::remove_dir_all(&dir);
    }
}
