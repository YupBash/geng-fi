//! How far the host's clock is from the guest's. Neither is set to the same
//! time (both count from when they started), so the guest asks: its question
//! leaves at `a`, the host answers "it is `h` here", the answer arrives at `b`.
//! The host said so about halfway between, and the shorter the trip, the closer
//! to the truth: the quickest of the last trips is the one believed.

/// Answers remembered: a computer's clock drifts, a route changes.
const KEPT: usize = 8;
/// Answers enough to trust the result.
const SETTLED: usize = 4;
/// Longer trips say nothing.
const MAX_TRIP_MS: u64 = 10_000;

#[derive(Debug, Default)]
pub struct Clock {
    /// Trip time and host clock minus ours, newest last.
    heard: Vec<(u64, i64)>,
}

impl Clock {
    /// An answer: asked at `asked` and received at `received` (our clock),
    /// `host` on the host's.
    pub fn heard(&mut self, asked: u64, host: u64, received: u64) {
        // The host only repeats `asked`: it could answer anything.
        let Some(trip) = received.checked_sub(asked).filter(|t| *t <= MAX_TRIP_MS) else { return };
        let Ok(host) = i64::try_from(host) else { return };
        let middle = i64::try_from(asked + trip / 2).unwrap_or(i64::MAX);
        if self.heard.len() == KEPT {
            self.heard.remove(0);
        }
        self.heard.push((trip, host.saturating_sub(middle)));
    }

    pub fn settled(&self) -> bool {
        self.heard.len() >= SETTLED
    }

    /// What the host's clock says at `now` (ours); `None` before any answer,
    /// and always with a host too old to answer.
    pub fn host_time(&self, now: u64) -> Option<u64> {
        let (_, ahead) = self.heard.iter().min_by_key(|(trip, _)| *trip)?;
        u64::try_from(i64::try_from(now).ok()?.checked_add(*ahead)?).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_quickest_answer_is_believed() {
        let mut c = Clock::default();
        assert_eq!(c.host_time(5), None);
        // The host is 1000 ms ahead. A slow and lopsided trip: 400 ms wrong.
        c.heard(100, 2_000, 1_100);
        assert_eq!(c.host_time(2_000), Some(3_400));
        // A quick one: right.
        c.heard(2_000, 3_020, 2_040);
        assert_eq!(c.host_time(3_000), Some(4_000));
        // Behind works too.
        let mut c = Clock::default();
        c.heard(10_000, 500, 10_020);
        assert_eq!(c.host_time(10_110), Some(600));
    }

    #[test]
    fn nonsense_is_ignored_and_old_answers_go() {
        let mut c = Clock::default();
        c.heard(500, 1, 100); // answered before it was asked
        c.heard(0, 1, 60_000);
        c.heard(0, u64::MAX, 10);
        assert_eq!(c.host_time(1), None);
        c.heard(0, 1_000, 0);
        for i in 0..KEPT as u64 {
            c.heard(i * 100, i * 100 + 55, i * 100 + 10);
        }
        assert!(c.settled());
        assert_eq!(c.host_time(1_000), Some(1_050), "the first one is forgotten");
    }
}
