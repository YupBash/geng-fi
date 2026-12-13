//! The app logo (white line drawing, transparent background), rasterized at
//! the exact pixel size it is shown at, so the thin lines stay sharp and
//! never vanish when small. One texture per size, made once.

use crate::theme::logo;
use egui::{Color32, ColorImage, Id, Rect, TextureHandle, TextureOptions, Ui, pos2};

/// Largest texture made (bigger logos are scaled up from it).
const MAX_SIZE: u32 = 512;

fn texture(ui: &Ui, size: u32) -> TextureHandle {
    let id = Id::unique("gengfi-logo-texture").with(size);
    if let Some(handle) = ui.data(|d| d.get_temp::<TextureHandle>(id)) {
        return handle;
    }
    let image = ColorImage::from_rgba_unmultiplied([size as usize; 2], &logo::rasterize_lines(size));
    let handle = ui.ctx().load_texture(format!("gengfi-logo-{size}"), image, TextureOptions::LINEAR);
    ui.data_mut(|d| d.insert_temp(id, handle.clone()));
    handle
}

/// Paints the logo fitted (square, centered) in `rect`.
pub fn paint(ui: &Ui, rect: Rect) {
    paint_nodding(ui, rect, None);
}

/// Beats in one up-and-down of the head (a calm bob, not a nod per beat).
pub const BEATS_PER_BOB: u32 = 2;

/// How far the head is down (0..=1) at `phase` of a bob (0 = on the beat):
/// a smooth wave, down on the beat and up halfway.
pub fn nod(phase: f32) -> f32 {
    let p = phase.rem_euclid(1.0);
    (1.0 + (p * std::f32::consts::TAU).cos()) / 2.0
}

/// [`paint`], nodding to the music: `beat` is where the song is between two
/// beats (see [`nod`]), `None` to hold still.
pub fn paint_nodding(ui: &Ui, rect: Rect, beat: Option<f32>) {
    let side = rect.width().min(rect.height());
    let square = Rect::from_center_size(rect.center(), egui::vec2(side, side));
    let pixels = ((side * ui.ctx().pixels_per_point()).round() as u32).clamp(8, MAX_SIZE);
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    // White line art: drawn in the text color on the Light theme.
    let p = crate::theme::palette::current();
    let tint = if p.kind.is_light() { p.text } else { Color32::WHITE };
    let Some(phase) = beat else {
        ui.painter().image(texture(ui, pixels).id(), square, uv, tint);
        return;
    };
    let down = nod(phase);
    // Straight up and down, no tilt.
    let square = square.translate(egui::vec2(0.0, (down - 0.5) * side * 0.1));
    ui.painter().image(texture(ui, pixels).id(), square, uv, tint);
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_nod_is_smooth_and_lands_on_the_beat() {
        assert_eq!(super::nod(0.0), 1.0);
        assert!(super::nod(0.5) < 1e-6);
        assert!((super::nod(0.999) - 1.0).abs() < 0.01);
        let mut prev = super::nod(0.0);
        for i in 1..=1000 {
            let v = super::nod(i as f32 / 1000.0);
            assert!((v - prev).abs() < 0.02, "jump at {i}");
            prev = v;
        }
    }
}
