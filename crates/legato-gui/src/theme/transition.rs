//! Cross-fade between palettes (theme switch, accent change).

use super::Palette;
use std::time::{Duration, Instant};

/// Duration of a palette cross-fade.
pub const FADE: Duration = Duration::from_millis(400);

/// The displayed palette, easing towards the latest target.
#[derive(Clone, Debug)]
pub struct Transition {
    from: Palette,
    to: Palette,
    started: Option<Instant>,
}

/// Ease-out cubic.
fn ease(t: f32) -> f32 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - u * u * u
}

impl Transition {
    /// Starts settled on `palette`.
    pub fn new(palette: Palette) -> Self {
        Self { from: palette, to: palette, started: None }
    }

    /// Moves the target; a fade starts from whatever is displayed at `now`.
    pub fn retarget(&mut self, target: Palette, now: Instant) {
        if target == self.to {
            return;
        }
        self.from = self.at(now);
        self.to = target;
        self.started = Some(now);
    }

    fn progress(&self, now: Instant) -> f32 {
        match self.started {
            None => 1.0,
            Some(s) => now.saturating_duration_since(s).as_secs_f32() / FADE.as_secs_f32(),
        }
    }

    /// Palette displayed at `now`.
    pub fn at(&self, now: Instant) -> Palette {
        let t = self.progress(now);
        if t >= 1.0 { self.to } else { self.from.lerp(&self.to, ease(t)) }
    }

    /// `true` while a fade is running (the caller keeps repainting).
    pub fn animating(&mut self, now: Instant) -> bool {
        if self.started.is_some() && self.progress(now) >= 1.0 {
            self.started = None;
            self.from = self.to;
        }
        self.started.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{ThemeKind, palette};

    #[test]
    fn fades_and_settles() {
        let a = Palette::new(ThemeKind::TrueBlack, palette::BRASS);
        let b = Palette::new(ThemeKind::TrueBlack, palette::ICE);
        let t0 = Instant::now();
        let mut tr = Transition::new(a);
        assert!(!tr.animating(t0));
        tr.retarget(b, t0);
        assert!(tr.animating(t0));
        let mid = tr.at(t0 + FADE / 2);
        assert_ne!(mid.accent, a.accent);
        assert_ne!(mid.accent, b.accent);
        assert_eq!(tr.at(t0 + FADE), b);
        assert!(!tr.animating(t0 + FADE));
    }

    #[test]
    fn same_target_does_not_restart() {
        let a = Palette::default();
        let t0 = Instant::now();
        let mut tr = Transition::new(a);
        tr.retarget(a, t0);
        assert!(!tr.animating(t0));
    }

    #[test]
    fn retarget_mid_fade_starts_from_displayed_colors() {
        let a = Palette::new(ThemeKind::TrueBlack, palette::BRASS);
        let b = Palette::new(ThemeKind::Dark, palette::ICE);
        let c = Palette::new(ThemeKind::Dark, palette::MINT);
        let t0 = Instant::now();
        let mut tr = Transition::new(a);
        tr.retarget(b, t0);
        let shown = tr.at(t0 + FADE / 4);
        tr.retarget(c, t0 + FADE / 4);
        assert_eq!(tr.at(t0 + FADE / 4), shown, "no jump");
        assert_eq!(tr.at(t0 + FADE / 4 + FADE), c);
    }

    #[test]
    fn easing_bounds() {
        assert_eq!(ease(0.0), 0.0);
        assert_eq!(ease(1.0), 1.0);
        assert!(ease(0.5) > 0.5, "ease-out");
    }
}
