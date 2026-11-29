//! Input debouncing (search suggestions are fetched only once typing pauses).

use std::time::{Duration, Instant};

/// Delays a value until it has been stable for `delay`.
#[derive(Debug)]
pub struct Debouncer {
    delay: Duration,
    pending: Option<(String, Instant)>,
    last_fired: Option<String>,
}

impl Debouncer {
    /// Creates a debouncer that fires after `delay` without changes.
    pub fn new(delay: Duration) -> Self {
        Self { delay, pending: None, last_fired: None }
    }

    /// Records the latest input. Re-arms the timer only when the text changed
    /// since the last call, and ignores values identical to the last fired one.
    pub fn update(&mut self, text: &str, now: Instant) {
        match &self.pending {
            Some((pending, _)) if pending == text => {}
            _ if self.pending.is_none() && self.last_fired.as_deref() == Some(text) => {}
            _ => self.pending = Some((text.to_owned(), now)),
        }
    }

    /// Returns the value once it has been stable long enough (at most once per value).
    pub fn poll(&mut self, now: Instant) -> Option<String> {
        let ready = matches!(&self.pending, Some((_, since)) if now.duration_since(*since) >= self.delay);
        if !ready {
            return None;
        }
        let (text, _) = self.pending.take()?;
        self.last_fired = Some(text.clone());
        Some(text)
    }

    /// Time left before [`Self::poll`] fires, if a value is pending (used to
    /// schedule a repaint instead of polling every frame).
    pub fn remaining(&self, now: Instant) -> Option<Duration> {
        self.pending.as_ref().map(|(_, since)| self.delay.saturating_sub(now.duration_since(*since)))
    }

    /// Forgets the pending and last fired values.
    pub fn reset(&mut self) {
        self.pending = None;
        self.last_fired = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const D: Duration = Duration::from_millis(250);

    #[test]
    fn fires_after_quiet_period() {
        let t0 = Instant::now();
        let mut d = Debouncer::new(D);
        d.update("d", t0);
        d.update("da", t0 + Duration::from_millis(100));
        assert_eq!(d.poll(t0 + Duration::from_millis(300)), None, "timer restarted by the second keystroke");
        assert_eq!(d.remaining(t0 + Duration::from_millis(300)), Some(Duration::from_millis(50)));
        assert_eq!(d.poll(t0 + Duration::from_millis(350)), Some("da".to_owned()));
        assert_eq!(d.poll(t0 + Duration::from_millis(900)), None, "fires once");
        assert_eq!(d.remaining(t0), None);
    }

    #[test]
    fn same_text_does_not_rearm() {
        let t0 = Instant::now();
        let mut d = Debouncer::new(D);
        d.update("abc", t0);
        d.update("abc", t0 + Duration::from_millis(200));
        assert_eq!(d.poll(t0 + Duration::from_millis(260)), Some("abc".to_owned()));
        // Repainting with an unchanged field must not fetch again.
        d.update("abc", t0 + Duration::from_millis(400));
        assert_eq!(d.poll(t0 + Duration::from_secs(2)), None);
        d.reset();
        d.update("abc", t0 + Duration::from_secs(3));
        assert_eq!(d.poll(t0 + Duration::from_secs(4)), Some("abc".to_owned()));
    }
}
