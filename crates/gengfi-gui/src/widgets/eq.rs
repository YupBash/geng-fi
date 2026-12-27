//! Tiny 3-bar equalizer glyph marking the current track. It animates only
//! while audio plays and the window is visible, 15 times a second.

use egui::{CornerRadius, Painter, Rect, Ui, pos2, vec2};
use std::time::Duration;

/// Repaint period of the animation: the mascot's, so that they share theirs.
pub const FRAME: Duration = super::logo::NOD_FRAME;
/// Bar heights when paused (fractions of the glyph height).
const RESTING: [f32; 3] = [0.45, 0.8, 0.6];

/// Heights (0..=1 of the glyph) of the three bars at `time` seconds.
pub fn bar_heights(time: f64, animating: bool) -> [f32; 3] {
    if !animating {
        return RESTING;
    }
    const SPEED: [f64; 3] = [7.3, 9.1, 5.9];
    const PHASE: [f64; 3] = [0.0, 1.7, 3.1];
    std::array::from_fn(|i| (0.3 + 0.7 * (time * SPEED[i] + PHASE[i]).sin().abs()) as f32)
}

/// Paints the glyph in `rect` (bars grow from the bottom).
pub fn paint(painter: &Painter, rect: Rect, color: egui::Color32, heights: [f32; 3]) {
    let gap = (rect.width() * 0.16).max(1.0);
    let bar_w = ((rect.width() - 2.0 * gap) / 3.0).max(1.0);
    for (i, h) in heights.iter().enumerate() {
        let x = rect.left() + i as f32 * (bar_w + gap);
        let height = (rect.height() * h.clamp(0.1, 1.0)).max(2.0);
        let bar = Rect::from_min_size(pos2(x, rect.bottom() - height), vec2(bar_w, height));
        painter.rect_filled(bar, CornerRadius::same(1), color);
    }
}

/// Paints the glyph and schedules the next animation frame when `animating`.
pub fn show(ui: &Ui, rect: Rect, color: egui::Color32, animating: bool) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let animating = animating && !crate::custom::still();
    let time = ui.input(|i| i.time);
    paint(ui.painter(), rect, color, bar_heights(time, animating));
    if animating {
        ui.ctx().request_repaint_after(FRAME);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heights_stay_in_range() {
        for step in 0..500 {
            let h = bar_heights(f64::from(step) * 0.013, true);
            assert!(h.iter().all(|v| (0.3..=1.0).contains(v)), "{h:?}");
        }
    }

    #[test]
    fn paused_glyph_is_static() {
        assert_eq!(bar_heights(0.0, false), bar_heights(123.4, false));
        assert_ne!(bar_heights(0.0, true), bar_heights(0.2, true), "moves while playing");
    }
}
