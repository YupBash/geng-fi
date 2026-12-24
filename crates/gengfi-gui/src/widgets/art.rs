//! Artwork drawing (texture or a tinted placeholder with a music glyph).

use crate::artwork::ArtworkCache;
use crate::theme::{self, Icon, palette};
use egui::epaint::RectShape;
use egui::{Align2, Color32, CornerRadius, Rect, Response, Sense, Ui, Vec2, pos2};
use gengfi_model::Thumbnail;

const FULL_UV: Rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));

/// Paints artwork into `rect`: the cached texture when available, else a placeholder.
pub fn paint(ui: &Ui, art: &mut ArtworkCache, rect: Rect, thumbnails: &[Thumbnail], radius: u8, seed: &str) {
    paint_zoomed(ui, art, rect, thumbnails, radius, seed, 1.0);
}

/// [`paint`], the image `zoom` times bigger inside the same frame.
pub fn paint_zoomed(
    ui: &Ui,
    art: &mut ArtworkCache,
    rect: Rect,
    thumbnails: &[Thumbnail],
    radius: u8,
    seed: &str,
    zoom: f32,
) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let uv = Rect::from_center_size(FULL_UV.center(), FULL_UV.size() / zoom.max(1.0));
    let corner = CornerRadius::same(radius);
    match art.texture(thumbnails, rect.width().max(rect.height())) {
        Some(texture) => {
            ui.painter().add(RectShape::filled(rect, corner, Color32::WHITE).with_texture(texture, uv));
        }
        None => {
            ui.painter().rect_filled(rect, corner, theme::placeholder_color(seed));
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                Icon::Music.glyph(),
                theme::icon_font(theme::fonts::snap_coarse((rect.height() * 0.32).clamp(10.0, 72.0))),
                palette::text().gamma_multiply(0.45),
            );
        }
    }
}

/// Paints the artwork only once its texture is in memory (no placeholder):
/// for backdrops, where a placeholder would flash. False when nothing was drawn.
pub fn paint_if_loaded(ui: &Ui, art: &mut ArtworkCache, rect: Rect, thumbnails: &[Thumbnail]) -> bool {
    match art.texture(thumbnails, rect.width().max(rect.height())) {
        Some(texture) => {
            ui.painter()
                .add(RectShape::filled(rect, CornerRadius::ZERO, Color32::WHITE).with_texture(texture, FULL_UV));
            true
        }
        None => false,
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

/// Light around the playing song's cover, in its colors, swelling on each
/// beat. Returns the cover's rectangle: a new song's cover springs into place.
pub fn stage_light(ui: &Ui, cx: &mut crate::views::Cx<'_>, rect: Rect, track: &gengfi_model::Track) -> Rect {
    let lively = crate::custom::motion() != crate::custom::Motion::Off;
    let snap = &cx.player.snapshot;
    let playing = cx.player.is_playing();
    let beat = snap.tempo.filter(|_| playing && lively && cx.visible).map(|t| {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
        // Up at once on the beat, then down slowly.
        (1.0 - t.phase_over(snap.position_at(cx.now_ms), 1)).powi(2)
    });
    let color = cx.art.accent(&track.thumbnails).flatten().unwrap_or_else(palette::accent);
    let strength = if playing { 0.30 + 0.22 * beat.unwrap_or(0.0) } else { 0.14 };
    let radius = if cx.prefs.cover_style == crate::custom::CoverStyle::Square { theme::radius_art() } else { 255 };
    let blur = if playing { 44.0 + 14.0 * beat.unwrap_or(0.0) } else { 36.0 };
    let light = egui::Shadow { offset: [0, 6], blur: blur as u8, spread: 2, color: color.gamma_multiply(strength) };
    ui.painter().add(light.as_shape(rect, CornerRadius::same(radius)));

    let id = egui::Id::unique("cover-arrival");
    let now = ui.input(|i| i.time);
    let song = egui::Id::unique(("cover-song", track.video_id.as_str()));
    let (_, since) = ui.data(|d| d.get_temp::<(egui::Id, f64)>(id)).filter(|(s, _)| *s == song).unwrap_or((song, now));
    ui.data_mut(|d| d.insert_temp(id, (song, since)));
    let secs = crate::custom::anim(0.35);
    let t = if secs > 0.0 { ((now - since) as f32 / secs).min(1.0) } else { 1.0 };
    if t < 1.0 {
        ui.ctx().request_repaint();
    }
    Rect::from_center_size(rect.center(), rect.size() * (0.92 + 0.08 * crate::color::pop(t)))
}

/// The playing song's cover in the chosen style: square (rounded by the
/// corners setting), round, or a record turning while the music plays.
pub fn paint_styled(
    ui: &Ui,
    art: &mut ArtworkCache,
    rect: Rect,
    thumbnails: &[Thumbnail],
    style: crate::custom::CoverStyle,
    playing: bool,
    seed: &str,
) {
    use crate::custom::CoverStyle;
    match style {
        CoverStyle::Square => paint(ui, art, rect, thumbnails, theme::radius_art(), seed),
        CoverStyle::Round => paint(ui, art, rect, thumbnails, 255, seed),
        CoverStyle::Vinyl => {
            let id = egui::Id::unique("vinyl-angle");
            let dt = ui.input(|i| i.stable_dt).min(0.1);
            let mut angle: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(0.0);
            if playing {
                // 33⅓ rpm would blur: a slow, calm turn.
                angle = (angle + dt * 0.9) % std::f32::consts::TAU;
                ui.ctx().request_repaint();
            }
            ui.data_mut(|d| d.insert_temp(id, angle));
            vinyl(ui, art, rect, thumbnails, angle, seed);
        }
    }
}

fn vinyl(ui: &Ui, art: &mut ArtworkCache, rect: Rect, thumbnails: &[Thumbnail], angle: f32, seed: &str) {
    use std::f32::consts::TAU;
    let painter = ui.painter();
    let c = rect.center();
    let r = rect.width().min(rect.height()) / 2.0;
    painter.circle_filled(c, r, Color32::from_rgb(0x12, 0x12, 0x16));
    // Grooves, and a light streak that stays put while the record turns.
    for k in 1..6 {
        let gr = r * (0.62 + k as f32 * 0.065);
        painter.circle_stroke(c, gr, egui::Stroke::new(0.6, Color32::from_white_alpha(14)));
    }
    painter.circle_stroke(c, r * 0.86, egui::Stroke::new(r * 0.08, Color32::from_white_alpha(6)));
    let label = r * 0.6;
    match art.texture(thumbnails, label * 2.0) {
        Some(texture) => {
            // The cover as a turning disc: a fan whose texture coordinates rotate.
            let mut mesh = egui::Mesh::with_texture(texture);
            mesh.vertices.push(egui::epaint::Vertex { pos: c, uv: pos2(0.5, 0.5), color: Color32::WHITE });
            let n = 64;
            for i in 0..=n {
                let a = i as f32 / n as f32 * TAU;
                let p = c + Vec2::angled(a) * label;
                let uv = pos2(0.5, 0.5) + Vec2::angled(a - angle) * 0.5;
                mesh.vertices.push(egui::epaint::Vertex { pos: p, uv, color: Color32::WHITE });
                if i > 0 {
                    mesh.add_triangle(0, i as u32, i as u32 + 1);
                }
            }
            painter.add(egui::Shape::mesh(mesh));
        }
        None => {
            painter.circle_filled(c, label, theme::placeholder_color(seed));
        }
    }
    painter.circle_filled(c, (r * 0.05).max(2.0), Color32::from_rgb(0x12, 0x12, 0x16));
}
