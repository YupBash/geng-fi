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
    let side = rect.width().min(rect.height());
    let square = Rect::from_center_size(rect.center(), egui::vec2(side, side));
    let pixels = ((side * ui.ctx().pixels_per_point()).round() as u32).clamp(8, MAX_SIZE);
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    // White line art: drawn in the text color on the Light theme.
    let p = crate::theme::palette::current();
    let tint = if p.kind == crate::theme::ThemeKind::Light { p.text } else { Color32::WHITE };
    ui.painter().image(texture(ui, pixels).id(), square, uv, tint);
}
