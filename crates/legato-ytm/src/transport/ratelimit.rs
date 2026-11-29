//! Token-bucket rate limiter shared by every request sent to YouTube.

use crate::sync::Mutex;
use std::time::{Duration, Instant};

/// Blocking token bucket: `rate` tokens per second, burst of `max(rate, 1)`.
/// A non-positive (or non-finite) rate disables limiting.
#[derive(Debug)]
pub struct TokenBucket {
    rate: f64,
    capacity: f64,
    state: Mutex<(f64, Instant)>,
}

impl TokenBucket {
    /// Creates a full bucket.
    pub fn new(rate: f64) -> Self {
        let rate = if rate.is_finite() && rate > 0.0 { rate } else { 0.0 };
        let capacity = rate.max(1.0);
        Self { rate, capacity, state: Mutex::new((capacity, Instant::now())) }
    }

    /// Takes one token at `now` and returns how long the caller must wait before
    /// sending (tokens may go negative: later callers queue up fairly).
    pub fn reserve(&self, now: Instant) -> Duration {
        if self.rate == 0.0 {
            return Duration::ZERO;
        }
        let mut st = self.state.lock();
        let elapsed = now.saturating_duration_since(st.1).as_secs_f64();
        st.0 = (st.0 + elapsed * self.rate).min(self.capacity);
        st.1 = now.max(st.1);
        st.0 -= 1.0;
        if st.0 >= 0.0 {
            Duration::ZERO
        } else {
            // Bounded: at most a few seconds even with many queued callers at 5 rps.
            Duration::from_secs_f64((-st.0 / self.rate).min(60.0))
        }
    }

    /// Blocks the calling thread until a token is available.
    pub fn acquire(&self) {
        let wait = self.reserve(Instant::now());
        if !wait.is_zero() {
            std::thread::sleep(wait);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn burst_then_spacing() {
        let b = TokenBucket::new(2.0);
        let t0 = Instant::now();
        assert_eq!(b.reserve(t0), Duration::ZERO);
        assert_eq!(b.reserve(t0), Duration::ZERO);
        let w = b.reserve(t0);
        assert!((w.as_secs_f64() - 0.5).abs() < 1e-6, "{w:?}");
        let w = b.reserve(t0);
        assert!((w.as_secs_f64() - 1.0).abs() < 1e-6, "{w:?}");
        // After 5 s the bucket is full again (capped at capacity).
        let t1 = t0 + Duration::from_secs(5);
        assert_eq!(b.reserve(t1), Duration::ZERO);
        assert_eq!(b.reserve(t1), Duration::ZERO);
        assert!(!b.reserve(t1).is_zero());
    }

    #[test]
    fn slow_rate_and_disabled() {
        let b = TokenBucket::new(0.5);
        let t0 = Instant::now();
        assert_eq!(b.reserve(t0), Duration::ZERO);
        assert!((b.reserve(t0).as_secs_f64() - 2.0).abs() < 1e-6);
        let off = TokenBucket::new(0.0);
        for _ in 0..10 {
            assert_eq!(off.reserve(t0), Duration::ZERO);
        }
    }
}
