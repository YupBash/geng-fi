//! The app logo (glowing eyes and grin on a dark rounded square), rasterized
//! once into a texture and drawn as an image.

use crate::theme::logo;
use egui::{Color32, ColorImage, Id, Rect, TextureHandle, TextureOptions, Ui, pos2};

/// Texture size: sharp up to ~128 points on a 2x display.
const SIZE: u32 = 256;

fn texture(ui: &Ui) -> TextureHandle {
    let id = Id::unique("gengfi-logo-texture");
    if let Some(handle) = ui.data(|d| d.get_temp::<TextureHandle>(id)) {
        return handle;
    }
    let image = ColorImage::from_rgba_unmultiplied([SIZE as usize; 2], &logo::rasterize(SIZE));
    let handle = ui.ctx().load_texture("gengfi-logo", image, TextureOptions::LINEAR);
    ui.data_mut(|d| d.insert_temp(id, handle.clone()));
    handle
}

/// Paints the logo fitted (square, centered) in `rect`.
pub fn paint(ui: &Ui, rect: Rect) {
    let side = rect.width().min(rect.height());
    let square = Rect::from_center_size(rect.center(), egui::vec2(side, side));
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    ui.painter().image(texture(ui).id(), square, uv, Color32::WHITE);
}
