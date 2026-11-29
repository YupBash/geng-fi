//! A small bounded least-recently-used map.
//!
//! Used for artwork textures (dropping a `TextureHandle` frees the GPU texture)
//! and for other bounded caches. Operations are `O(log n)`.

use std::collections::{BTreeMap, HashMap};
use std::hash::Hash;

struct Slot<V> {
    value: V,
    stamp: u64,
}

/// Bounded map that evicts the least recently used entry when full.
pub struct Lru<K, V> {
    map: HashMap<K, Slot<V>>,
    order: BTreeMap<u64, K>,
    capacity: usize,
    clock: u64,
}

impl<K: Eq + Hash + Clone, V> Lru<K, V> {
    /// Creates an empty map holding at most `capacity` entries (minimum 1).
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        Self { map: HashMap::with_capacity(capacity), order: BTreeMap::new(), capacity, clock: 0 }
    }

    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.map.len()
    }


    /// Returns the value and marks it as most recently used.
    pub fn get(&mut self, key: &K) -> Option<&V> {
        let stamp = self.tick();
        let slot = self.map.get_mut(key)?;
        self.order.remove(&slot.stamp);
        slot.stamp = stamp;
        self.order.insert(stamp, key.clone());
        Some(&slot.value)
    }

    /// Returns the value without touching its recency.
    pub fn peek(&self, key: &K) -> Option<&V> {
        self.map.get(key).map(|s| &s.value)
    }

    /// Inserts or replaces a value; returns the evicted entry, if any.
    pub fn insert(&mut self, key: K, value: V) -> Option<(K, V)> {
        let stamp = self.tick();
        if let Some(slot) = self.map.get_mut(&key) {
            self.order.remove(&slot.stamp);
            slot.stamp = stamp;
            slot.value = value;
            self.order.insert(stamp, key);
            return None;
        }
        let evicted = if self.map.len() >= self.capacity { self.pop_oldest() } else { None };
        self.order.insert(stamp, key.clone());
        self.map.insert(key, Slot { value, stamp });
        evicted
    }

    /// Removes and returns the least recently used entry.
    pub fn pop_oldest(&mut self) -> Option<(K, V)> {
        let (_, key) = self.order.pop_first()?;
        let slot = self.map.remove(&key)?;
        Some((key, slot.value))
    }

    /// Iterates over the values in arbitrary order.
    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.map.values().map(|s| &s.value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_least_recently_used() {
        let mut lru = Lru::new(2);
        assert!(lru.insert("a", 1).is_none());
        assert!(lru.insert("b", 2).is_none());
        assert_eq!(lru.get(&"a"), Some(&1)); // "b" is now the oldest
        assert_eq!(lru.insert("c", 3), Some(("b", 2)));
        assert!(lru.peek(&"a").is_some() && lru.peek(&"c").is_some() && lru.peek(&"b").is_none());
        assert_eq!(lru.len(), 2);
    }

    #[test]
    fn replace_does_not_evict() {
        let mut lru = Lru::new(2);
        lru.insert(1, "x");
        lru.insert(2, "y");
        assert!(lru.insert(1, "z").is_none());
        assert_eq!(lru.peek(&1), Some(&"z"));
        assert_eq!(lru.pop_oldest(), Some((2, "y")));
        assert_eq!(lru.pop_oldest(), Some((1, "z")));
        assert_eq!(lru.len(), 0);
    }

    #[test]
    fn capacity_is_at_least_one() {
        let mut lru = Lru::new(0);
        lru.insert(1, ());
        assert_eq!(lru.insert(2, ()), Some((1, ())));
        assert_eq!(lru.len(), 1);
        assert_eq!(lru.values().count(), 1);
    }
}
