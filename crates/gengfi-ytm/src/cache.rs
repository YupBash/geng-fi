//! Small bounded TTL cache for read-only catalog responses.

use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Bounded map with per-entry expiry. When full, expired entries are dropped first,
/// then the oldest insertion. Capacity is small (hundreds), so O(n) eviction is fine.
#[derive(Debug)]
pub struct TtlCache<V> {
    ttl: Duration,
    max_entries: usize,
    entries: HashMap<String, (Instant, V)>,
    hits: u64,
    misses: u64,
}

impl<V: Clone> TtlCache<V> {
    /// A cache keeping at most `max_entries` values for `ttl` (0 or 0 entries = disabled).
    pub fn new(ttl: Duration, max_entries: usize) -> Self {
        Self { ttl, max_entries, entries: HashMap::new(), hits: 0, misses: 0 }
    }

    fn enabled(&self) -> bool {
        !self.ttl.is_zero() && self.max_entries > 0
    }

    /// Returns a clone of the live value for `key`.
    pub fn get(&mut self, key: &str, now: Instant) -> Option<V> {
        if !self.enabled() {
            return None;
        }
        match self.entries.get(key) {
            Some((at, v)) if now.saturating_duration_since(*at) < self.ttl => {
                self.hits += 1;
                Some(v.clone())
            }
            Some(_) => {
                self.entries.remove(key);
                self.misses += 1;
                None
            }
            None => {
                self.misses += 1;
                None
            }
        }
    }

    /// Inserts `value` under `key`.
    pub fn insert(&mut self, key: String, value: V, now: Instant) {
        if !self.enabled() {
            return;
        }
        if self.entries.len() >= self.max_entries && !self.entries.contains_key(&key) {
            let ttl = self.ttl;
            self.entries.retain(|_, (at, _)| now.saturating_duration_since(*at) < ttl);
            if self.entries.len() >= self.max_entries
                && let Some(oldest) = self
                    .entries
                    .iter()
                    .min_by_key(|(_, (at, _))| *at)
                    .map(|(k, _)| k.clone())
            {
                self.entries.remove(&oldest);
            }
        }
        self.entries.insert(key, (now, value));
    }

    /// Drops every entry.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Number of stored entries (including not yet purged expired ones).
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// `true` when empty.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// `(hits, misses)` counters.
    pub fn counters(&self) -> (u64, u64) {
        (self.hits, self.misses)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expiry_and_bound() {
        let t0 = Instant::now();
        let mut c = TtlCache::new(Duration::from_secs(10), 2);
        c.insert("a".into(), 1, t0);
        c.insert("b".into(), 2, t0 + Duration::from_secs(1));
        assert_eq!(c.get("a", t0 + Duration::from_secs(5)), Some(1));
        c.insert("c".into(), 3, t0 + Duration::from_secs(2));
        assert_eq!(c.len(), 2);
        assert_eq!(c.get("a", t0 + Duration::from_secs(3)), None, "oldest evicted");
        assert_eq!(c.get("b", t0 + Duration::from_secs(12)), None, "expired");
        assert_eq!(c.get("c", t0 + Duration::from_secs(3)), Some(3));
        assert_eq!(c.counters(), (2, 2));
        c.clear();
        assert!(c.is_empty());
    }

    #[test]
    fn disabled() {
        let mut c = TtlCache::new(Duration::ZERO, 10);
        c.insert("a".into(), 1, Instant::now());
        assert!(c.get("a", Instant::now()).is_none());
        assert!(c.is_empty());
    }
}
