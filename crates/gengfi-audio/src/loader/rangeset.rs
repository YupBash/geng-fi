//! Set of downloaded byte ranges of a sparse file.

/// Sorted, non-overlapping, non-adjacent half-open byte ranges `[start, end)`.
///
/// Downloads are mostly sequential, so the set stays tiny (one range per seek
/// target at most); operations are linear in the number of ranges.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RangeSet {
    ranges: Vec<(u64, u64)>,
}

impl RangeSet {
    /// An empty set.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds `[start, end)`, merging with overlapping or adjacent ranges.
    pub fn insert(&mut self, start: u64, end: u64) {
        if start >= end {
            return;
        }
        let (mut s, mut e) = (start, end);
        // First range whose end reaches `start` (candidates for merging).
        let first = self.ranges.partition_point(|&(_, re)| re < s);
        let mut last = first;
        while last < self.ranges.len() && self.ranges[last].0 <= e {
            s = s.min(self.ranges[last].0);
            e = e.max(self.ranges[last].1);
            last += 1;
        }
        self.ranges.splice(first..last, std::iter::once((s, e)));
    }

    /// End of the range covering `pos`, if `pos` is downloaded.
    pub fn covered_end(&self, pos: u64) -> Option<u64> {
        let i = self.ranges.partition_point(|&(_, re)| re <= pos);
        match self.ranges.get(i) {
            Some(&(s, e)) if s <= pos => Some(e),
            _ => None,
        }
    }

    /// First byte at or after `from` that is not downloaded (may be past the end of the file).
    pub fn next_missing(&self, from: u64) -> u64 {
        self.covered_end(from).unwrap_or(from)
    }

    /// Start of the first downloaded range strictly after `pos` (bounds a fetch).
    pub fn next_covered_start(&self, pos: u64) -> Option<u64> {
        self.ranges.iter().map(|&(s, _)| s).find(|&s| s > pos)
    }

    /// `true` if `[0, len)` is fully downloaded.
    pub fn is_complete(&self, len: u64) -> bool {
        len == 0 || matches!(self.ranges.first(), Some(&(0, e)) if e >= len)
    }

    /// Total number of downloaded bytes.
    pub fn covered_len(&self) -> u64 {
        self.ranges.iter().map(|&(s, e)| e - s).sum()
    }

    /// Number of disjoint ranges.
    pub fn len(&self) -> usize {
        self.ranges.len()
    }

    /// `true` when nothing is downloaded.
    pub fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_merges() {
        let mut r = RangeSet::new();
        r.insert(10, 20);
        r.insert(30, 40);
        assert_eq!(r.len(), 2);
        r.insert(20, 30); // adjacent on both sides
        assert_eq!(r.ranges, vec![(10, 40)]);
        r.insert(0, 5);
        r.insert(50, 60);
        r.insert(3, 55);
        assert_eq!(r.ranges, vec![(0, 60)]);
        r.insert(5, 5);
        assert_eq!(r.covered_len(), 60);
        assert!(r.is_complete(60));
        assert!(!r.is_complete(61));
    }

    #[test]
    fn queries() {
        let mut r = RangeSet::new();
        r.insert(0, 100);
        r.insert(200, 300);
        assert_eq!(r.covered_end(0), Some(100));
        assert_eq!(r.covered_end(99), Some(100));
        assert_eq!(r.covered_end(100), None);
        assert_eq!(r.covered_end(250), Some(300));
        assert_eq!(r.next_missing(50), 100);
        assert_eq!(r.next_missing(150), 150);
        assert_eq!(r.next_missing(200), 300);
        assert_eq!(r.next_covered_start(100), Some(200));
        assert_eq!(r.next_covered_start(200), None);
        assert!(!r.is_complete(300));
        assert!(RangeSet::new().is_complete(0));
    }

    #[test]
    fn random_inserts_match_bitmap() {
        let mut r = RangeSet::new();
        let mut bits = vec![false; 500];
        let mut seed = 12345u64;
        for _ in 0..300 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let s = (seed >> 33) % 500;
            let l = (seed >> 13) % 40;
            let e = (s + l).min(500);
            r.insert(s, e);
            for pair in r.ranges.windows(2) {
                assert!(pair[0].1 < pair[1].0, "ranges not disjoint");
            }
            for b in &mut bits[s as usize..e as usize] {
                *b = true;
            }
        }
        for (i, &b) in bits.iter().enumerate() {
            assert_eq!(r.covered_end(i as u64).is_some(), b, "pos {i}");
        }
        assert_eq!(r.covered_len(), bits.iter().filter(|&&b| b).count() as u64);
    }
}
