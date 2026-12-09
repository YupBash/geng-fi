//! The visualizer: a floating window with bars around the cover that follow
//! the frequencies of what is playing.

use crate::i18n::tr;
use crate::net::Msg;
use crate::theme::palette;
use crate::views::Cx;
use crate::widgets::art;
use egui::{Color32, Pos2, Stroke, Vec2, vec2};
use std::time::{Duration, Instant};

/// Bands asked from the service; drawn mirrored, so twice as many bars.
pub const BANDS: usize = 48;
/// About 30 refreshes a second.
const INTERVAL: Duration = Duration::from_millis(33);
/// How much of the previous level stays each refresh (bars fall smoothly).
const DECAY: f32 = 0.82;

#[derive(Debug, Default)]
pub struct Visualizer {
    levels: Vec<f32>,
    asked_at: Option<Instant>,
    waiting: bool,
}

impl Visualizer {
    /// A spectrum answer from the service.
    pub fn apply(&mut self, result: gengfi_model::Result<Vec<f32>>) {
        self.waiting = false;
        if let Ok(fresh) = result {
            self.levels = smooth(&self.levels, &fresh);
        }
    }

    /// Draws the window; returns `false` once it is closed.
    pub fn show(&mut self, ctx: &egui::Context, cx: &mut Cx<'_>) -> bool {
        let playing = cx.player.is_playing();
        if playing && !self.waiting && self.asked_at.is_none_or(|t| t.elapsed() >= INTERVAL) {
            self.waiting = true;
            self.asked_at = Some(Instant::now());
            cx.net.fetch(|c| Msg::Spectrum(c.spectrum(BANDS)));
        }
        if !playing {
            // Let the bars fall back down.
            self.levels = smooth(&self.levels, &[]);
        }
        if playing || self.levels.iter().any(|&l| l > 0.01) {
            ctx.request_repaint_after(INTERVAL);
        }
        let mut open = true;
        egui::Window::new(tr("Visualizer"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size(vec2(380.0, 380.0))
            .min_size(vec2(220.0, 220.0))
            .show(ctx, |ui| {
                let area = ui.available_rect_before_wrap();
                let side = area.width().min(area.height()).max(180.0);
                ui.allocate_rect(area, egui::Sense::hover());
                let center = area.center();
                let cover = side * 0.30;
                let art_rect = egui::Rect::from_center_size(center, Vec2::splat(cover * 2.0));
                let track = cx.player.current_track().cloned();
                match &track {
                    Some(t) => art::paint(ui, cx.art, art_rect, &t.thumbnails, cover.min(255.0) as u8, &t.title),
                    None => {
                        ui.painter().circle_stroke(center, cover, Stroke::new(1.0, palette::hairline()));
                    }
                }
                let accent = palette::accent();
                for (angle, level) in bars(&self.levels) {
                    let dir = vec2(angle.cos(), angle.sin());
                    let start = center + dir * (cover + 6.0);
                    let length = 4.0 + level * side * 0.17;
                    let alpha = 0.35 + 0.65 * level;
                    let color = Color32::from(accent.gamma_multiply(alpha));
                    ui.painter().line_segment([start, start + dir * length], Stroke::new(3.0, color));
                }
                if track.is_none() {
                    ui.painter().text(
                        Pos2::new(center.x, center.y),
                        egui::Align2::CENTER_CENTER,
                        tr("Nothing playing"),
                        crate::theme::regular(crate::theme::size::SECONDARY),
                        palette::text_faint(),
                    );
                }
            });
        open
    }
}

/// New levels rise at once and fall slowly; an empty `fresh` only falls.
fn smooth(old: &[f32], fresh: &[f32]) -> Vec<f32> {
    let n = old.len().max(fresh.len());
    (0..n)
        .map(|i| {
            let o = old.get(i).copied().unwrap_or(0.0) * DECAY;
            o.max(fresh.get(i).copied().unwrap_or(0.0))
        })
        .filter(|_| n > 0)
        .collect()
}

/// (angle, level) of every bar: the bands go up the right side from the
/// bottom and mirror on the left, bass at the bottom.
fn bars(levels: &[f32]) -> Vec<(f32, f32)> {
    let n = levels.len();
    if n == 0 {
        return Vec::new();
    }
    let step = std::f32::consts::PI / n as f32;
    let bottom = std::f32::consts::FRAC_PI_2;
    levels
        .iter()
        .enumerate()
        .flat_map(|(i, &l)| {
            let off = (i as f32 + 0.5) * step;
            [(bottom - off, l), (bottom + off, l)]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_rise_at_once_and_fall_slowly() {
        let up = smooth(&[0.1, 0.9], &[0.8, 0.2]);
        assert_eq!(up[0], 0.8);
        assert!((up[1] - 0.9 * DECAY).abs() < 1e-6);
        let down = smooth(&up, &[]);
        assert!(down[0] < up[0] && down[0] > 0.5);
        assert!(smooth(&[], &[]).is_empty());
    }

    #[test]
    fn bars_mirror_around_the_vertical() {
        let b = bars(&[0.5; 4]);
        assert_eq!(b.len(), 8);
        let (a, m) = (b[0].0, b[1].0);
        assert!(((a + m) / 2.0 - std::f32::consts::FRAC_PI_2).abs() < 1e-5, "mirrored around the bottom");
    }
}
