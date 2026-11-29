//! Artwork drawing (texture or a tinted placeholder with a music glyph).

use crate::artwork::ArtworkCache;
use crate::theme::{self, Icon, palette};
use egui::epaint::RectShape;
use egui::{Align2, Color32, CornerRadius, Rect, Response, Sense, Ui, Vec2, pos2};
use gengfi_model::Thumbnail;

const FULL_UV: Rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));

/// Paints artwork into `rect`: the cached texture when available, else a placeholder.
pub fn paint(ui: &Ui, art: &mut ArtworkCache, rect: Rect, thumbnails: &[Thumbnail], radius: u8, seed: &str) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let corner = CornerRadius::same(radius);
    match art.texture(thumbnails, rect.width().max(rect.height())) {
        Some(texture) => {
            ui.painter().add(RectShape::filled(rect, corner, Color32::WHITE).with_texture(texture, FULL_UV));
        }
        None => {
            ui.painter().rect_filled(rect, corner, theme::placeholder_color(seed));
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                Icon::Music.glyph(),
                theme::icon_font((rect.height() * 0.32).clamp(10.0, 72.0)),
                palette::text().gamma_multiply(0.45),
            );
        }
    }
}

/// Allocates and paints an artwork square of `side` points.
pub fn square(
    ui: &mut Ui,
    art: &mut ArtworkCache,
    thumbnails: &[Thumbnail],
    side: f32,
    radius: u8,
    seed: &str,
    sense: Sense,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), sense);
    paint(ui, art, rect, thumbnails, radius, seed);
    response
}
