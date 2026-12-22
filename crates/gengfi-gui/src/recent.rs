//! Pages left a moment ago, kept to show them again at once when going back.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How many pages are kept.
const MAX_PAGES: usize = 8;
/// How many songs they may hold together.
const MAX_TRACKS: usize = 5000;
/// An older page is loaded again instead.
const MAX_AGE: Duration = Duration::from_secs(30 * 60);

#[derive(Debug)]
struct Left<K, P> {
    key: K,
    page: P,
    tracks: usize,
    at: Instant,
}

/// The last pages left, oldest first.
#[derive(Debug)]
pub struct Recent<K, P> {
    pages: VecDeque<Left<K, P>>,
}

impl<K, P> Default for Recent<K, P> {
    fn default() -> Self {
        Self { pages: VecDeque::new() }
    }
}

impl<K: PartialEq, P> Recent<K, P> {
    /// Keeps a page holding `tracks` songs, in place of its previous copy.
    pub fn keep(&mut self, key: K, page: P, tracks: usize, now: Instant) {
        self.forget(&key);
        self.pages.push_back(Left { key, page, tracks, at: now });
        while self.pages.len() > MAX_PAGES || self.pages.iter().map(|l| l.tracks).sum::<usize>() > MAX_TRACKS {
            self.pages.pop_front();
        }
    }

    /// Takes a page back, unless it is gone or too old.
    pub fn take(&mut self, key: &K, now: Instant) -> Option<P> {
        let at = self.pages.iter().position(|l| l.key == *key)?;
        self.pages.remove(at).filter(|l| now.saturating_duration_since(l.at) <= MAX_AGE).map(|l| l.page)
    }

    /// Forgets a page whose content changed.
    pub fn forget(&mut self, key: &K) {
        self.pages.retain(|l| l.key != *key);
    }

    pub fn clear(&mut self) {
        self.pages.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_comes_back_once() {
        let now = Instant::now();
        let mut recent = Recent::default();
        recent.keep("a", 1, 10, now);
        recent.keep("b", 2, 10, now);
        recent.keep("a", 3, 10, now);
        assert_eq!(recent.take(&"a", now), Some(3), "the last copy");
        assert_eq!(recent.take(&"a", now), None);
        assert_eq!(recent.take(&"b", now), Some(2));
    }

    #[test]
    fn it_stays_small() {
        let now = Instant::now();
        let mut recent = Recent::default();
        for i in 0..20 {
            recent.keep(i, (), 1, now);
        }
        assert_eq!(recent.take(&(19 - MAX_PAGES), now), None, "the oldest go first");
        assert_eq!(recent.take(&(20 - MAX_PAGES), now), Some(()));
        recent.keep(100, (), MAX_TRACKS, now);
        assert_eq!(recent.take(&19, now), None, "a huge page takes the room of the others");
        assert_eq!(recent.take(&100, now), Some(()));
        recent.keep(200, (), MAX_TRACKS + 1, now);
        assert_eq!(recent.take(&200, now), None, "too big to keep");
    }

    #[test]
    fn old_and_changed_pages_are_loaded_again() {
        let now = Instant::now();
        let mut recent = Recent::default();
        recent.keep("old", 1, 1, now);
        assert_eq!(recent.take(&"old", now + MAX_AGE + Duration::from_secs(1)), None);
        recent.keep("changed", 2, 1, now);
        recent.keep("other", 3, 1, now);
        recent.forget(&"changed");
        assert_eq!((recent.take(&"changed", now), recent.take(&"other", now)), (None, Some(3)));
        recent.keep("other", 3, 1, now);
        recent.clear();
        assert_eq!(recent.take(&"other", now), None);
    }
}
