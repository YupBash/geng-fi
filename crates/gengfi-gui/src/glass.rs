//! The Glass look: the cover of the song, blurred, behind the whole window,
//! and rounded see-through panels over it.
//!
//! The blur is made once per cover, on a tiny copy of it, by the artwork
//! threads ([`crate::artwork::ArtworkCache::backdrop`]): showing it costs one
//! stretched image.

use crate::artwork::ArtworkCache;
use crate::color;
use crate::theme::palette;
use egui::{Color32, CornerRadius, Pos2, Rect, Shape, Stroke, StrokeKind, TextureHandle, Ui, pos2, vec2};
use gengfi_model::Track;
use std::time::{Duration, Instant};

/// Room between the panels and the edges of the window.
pub const GAP: i8 = 8;
const RADIUS: u8 = 18;
/// One cover melts into the next.
const FADE: Duration = Duration::from_millis(900);
/// The brightest a cover gets behind a dark theme: white covers too leave the
/// text readable (see [`palette::Palette::glass`]).
pub const BRIGHTEST: u8 = 78;
/// The darkest behind a light theme.
pub const DARKEST: u8 = 204;

/// What is behind the window.
#[derive(Default)]
pub struct Glass {
    shown: Option<TextureHandle>,
    before: Option<TextureHandle>,
    since: Option<Instant>,
}

impl Glass {
    /// Follows the song. Its cover comes once blurred: the last one stays until then.
    fn follow(&mut self, art: &mut ArtworkCache, track: Option<&Track>, now: Instant) {
        let next = match track {
            Some(track) => match art.backdrop(&track.thumbnails) {
                Some(texture) => Some(texture),
                None => return,
            },
            None => None,
        };
        if next.as_ref().map(TextureHandle::id) != self.shown.as_ref().map(TextureHandle::id) {
            self.before = std::mem::replace(&mut self.shown, next);
            self.since = Some(now);
        }
    }

    /// Paints the backdrop over the whole of `ui`: call it before everything else.
    pub fn paint(&mut self, ui: &Ui, art: &mut ArtworkCache, track: Option<&Track>, wallpaper: Option<&TextureHandle>) {
        let rect = ui.max_rect();
        let p = palette::current();
        let light = p.kind.is_light();
        let base = if light { Color32::from_gray(0xE9) } else { Color32::from_gray(0x12) };
        ui.painter().rect_filled(rect, 0.0, base);
        if let Some(texture) = wallpaper {
            // Already veiled in the color of the page.
            image(ui, rect, texture, Color32::WHITE);
            return;
        }
        let now = Instant::now();
        self.follow(art, track, now);
        let fade = crate::custom::anim(FADE.as_secs_f32());
        let t = match self.since {
            Some(since) if fade > 0.0 => (now.duration_since(since).as_secs_f32() / fade).min(1.0),
            _ => 1.0,
        };
        // No cover: a glow of the accent, so that the glass has something to show.
        glow(ui, rect, p.accent.gamma_multiply(if light { 0.25 } else { 0.16 }));
        let tint = if light { Color32::WHITE } else { Color32::from_gray(BRIGHTEST) };
        if t < 1.0 {
            if let Some(before) = &self.before {
                image(ui, rect, before, if self.shown.is_some() { tint } else { tint.gamma_multiply(1.0 - t) });
            }
            ui.ctx().request_repaint();
        } else {
            (self.before, self.since) = (None, None);
        }
        if let Some(shown) = &self.shown {
            image(ui, rect, shown, tint.gamma_multiply(t));
        }
        if light {
            // White at 80 %: black covers become light grey.
            ui.painter().rect_filled(rect, 0.0, Color32::from_white_alpha(DARKEST));
        }
    }
}

/// Draws `texture` over `rect`, cropped to fill it.
fn image(ui: &Ui, rect: Rect, texture: &TextureHandle, tint: Color32) {
    let size = texture.size_vec2();
    if size.x <= 0.0 || size.y <= 0.0 {
        return;
    }
    let scale = (rect.width() / size.x).max(rect.height() / size.y);
    let part = vec2(rect.width() / (size.x * scale), rect.height() / (size.y * scale));
    ui.painter().image(texture.id(), rect, Rect::from_center_size(pos2(0.5, 0.5), part), tint);
}

/// `color` from the top left corner, fading out.
fn glow(ui: &Ui, rect: Rect, color: Color32) {
    let mut mesh = egui::Mesh::default();
    let corner = |p: Pos2, c| egui::epaint::Vertex { pos: p, uv: egui::epaint::WHITE_UV, color: c };
    mesh.vertices = vec![
        corner(rect.left_top(), color),
        corner(rect.right_top(), color.gamma_multiply(0.4)),
        corner(rect.right_bottom(), Color32::TRANSPARENT),
        corner(rect.left_bottom(), color.gamma_multiply(0.4)),
    ];
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    ui.painter().add(Shape::mesh(mesh));
}

/// A panel: a rounded pane, lighter on its edge.
pub fn pane(ui: &Ui, rect: Rect) {
    let light = palette::current().kind.is_light();
    let (fill, edge) = if light {
        (Color32::from_white_alpha(130), Color32::from_white_alpha(230))
    } else {
        (Color32::from_black_alpha(92), Color32::from_white_alpha(30))
    };
    let shadow = egui::Shadow {
        offset: [0, 4],
        blur: 22,
        spread: 0,
        color: Color32::from_black_alpha(if light { 18 } else { 60 }),
    };
    let corner = CornerRadius::same(RADIUS);
    ui.painter().add(shadow.as_shape(rect, corner));
    ui.painter().rect(rect, corner, fill, Stroke::new(1.0, edge), StrokeKind::Inside);
}

/// Shrinks `image` to a tiny square and blurs it, with livelier colors: only
/// its colors and their places are left.
pub fn blur(bytes: &[u8]) -> Result<egui::ColorImage, String> {
    const SIDE: u32 = 48;
    let small = crate::artwork::decode_square(bytes, SIDE)?;
    let raw: Vec<u8> = small.pixels.iter().flat_map(|c| [c.r(), c.g(), c.b(), 255]).collect();
    let img = image::RgbaImage::from_raw(SIDE, SIDE, raw).ok_or("bad size")?;
    let img = image::imageops::blur(&img, 5.0);
    let pixels = img.pixels().map(|p| {
        let (h, s, l) = color::to_hsl(Color32::from_rgb(p[0], p[1], p[2]));
        color::from_hsl(h, (s * 1.35).min(1.0), l)
    });
    Ok(egui::ColorImage::new([SIDE as usize; 2], pixels.collect()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::ThemeKind;
    use crate::theme::palette::Palette;

    /// Whatever the cover, the texts can be read on it.
    #[test]
    fn text_stays_readable_on_any_cover() {
        for kind in ThemeKind::ALL {
            for accent in [palette::GHOST, Color32::from_rgb(20, 20, 120), Color32::YELLOW, Color32::RED] {
                let mut p = Palette::new(kind, accent);
                p.glass();
                let worst = Color32::from_gray(if kind.is_light() { DARKEST } else { BRIGHTEST });
                for (name, c, least) in [
                    ("text", p.text, 7.0),
                    ("dim", p.text_dim, 4.5),
                    ("faint", p.text_faint, 3.0),
                    ("accent", p.accent, 4.4),
                ] {
                    let got = color::contrast(c, worst);
                    assert!(got >= least, "{kind:?}: {name} {got:.2}");
                }
            }
        }
    }

    #[test]
    fn a_blurred_cover_keeps_its_colors_and_loses_its_lines() {
        let cover =
            image::RgbImage::from_fn(200, 200, |x, _| image::Rgb(if x < 100 { [200, 30, 30] } else { [30, 30, 200] }));
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(cover).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let out = blur(png.get_ref()).unwrap();
        let row = &out.pixels[24 * 48..25 * 48];
        assert!(row[0].r() > 150 && row[47].b() > 150, "{:?} {:?}", row[0], row[47]);
        let step = row.windows(2).map(|w| w[0].r().abs_diff(w[1].r())).max().unwrap();
        assert!(step < 40, "no edge left: {step}");
        assert!(blur(b"nonsense").is_err());
    }
}
