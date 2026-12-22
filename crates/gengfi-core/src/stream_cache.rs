//! Bounded in-memory cache of resolved stream URLs, keyed by video id.

use gengfi_model::{StreamInfo, VideoId};
use std::collections::{HashMap, VecDeque};

/// Resolved streams reused until `expires_at - margin`. When full, the oldest
/// insertion is evicted.
pub struct StreamCache {
    entries: HashMap<VideoId, StreamInfo>,
    order: VecDeque<VideoId>,
    capacity: usize,
    margin_secs: u64,
}

impl StreamCache {
    pub fn new(capacity: usize, margin_secs: u64) -> Self {
        Self { entries: HashMap::new(), order: VecDeque::new(), capacity, margin_secs }
    }

    /// A still-valid stream for `id` at unix time `now_secs`; expired entries are dropped.
    pub fn get(&mut self, id: &VideoId, now_secs: u64) -> Option<StreamInfo> {
        let expired = self.entries.get(id)?.is_expired(now_secs, self.margin_secs);
        if expired {
            self.remove(id);
            return None;
        }
        self.entries.get(id).cloned()
    }

    pub fn insert(&mut self, stream: StreamInfo) {
        if self.capacity == 0 {
            return;
        }
        let id = stream.video_id.clone();
        if self.entries.insert(id.clone(), stream).is_some() {
            self.order.retain(|x| x != &id);
        }
        self.order.push_back(id);
        while self.entries.len() > self.capacity {
            match self.order.pop_front() {
                Some(old) => {
                    self.entries.remove(&old);
                }
                None => break,
            }
        }
    }

    pub fn remove(&mut self, id: &VideoId) -> Option<StreamInfo> {
        let stream = self.entries.remove(id)?;
        self.order.retain(|x| x != id);
        Some(stream)
    }

    /// Forgets every stream that `resolver` gave.
    pub fn remove_all_from(&mut self, resolver: &str) {
        self.entries.retain(|_, s| s.resolver != resolver);
        self.order.retain(|id| self.entries.contains_key(id));
    }

    /// Forgets every stream.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(id: &str, expires_at: Option<u64>) -> StreamInfo {
        StreamInfo { video_id: VideoId::new(id), url: format!("https://x/{id}"), expires_at, ..Default::default() }
    }

    #[test]
    fn expiry_margin_and_capacity() {
        let mut c = StreamCache::new(2, 300);
        c.insert(stream("a", Some(1_000)));
        assert!(c.get(&VideoId::new("a"), 600).is_some());
        assert!(c.get(&VideoId::new("a"), 700).is_none(), "within the margin");
        assert!(c.is_empty());
        c.insert(stream("a", None));
        c.insert(stream("b", None));
        c.insert(stream("a", None)); // refresh moves "a" to the back
        c.insert(stream("c", None));
        assert_eq!(c.len(), 2);
        assert!(c.get(&VideoId::new("b"), 0).is_none());
        assert!(c.get(&VideoId::new("a"), 0).is_some());
        c.remove(&VideoId::new("a"));
        assert_eq!(c.len(), 1);
        let mut zero = StreamCache::new(0, 0);
        zero.insert(stream("a", None));
        assert!(zero.is_empty());
    }
}
