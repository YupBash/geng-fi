//! Covers: downloaded through the engine (which caches them), decoded off the
//! interface thread, kept as textures.

use crate::net::{Msg, Net};
use egui::{Color32, Rect, TextureHandle, Ui};
use gengfi_model::Thumbnail;
use std::collections::HashMap;

#[derive(Default)]
pub struct Art {
    textures: HashMap<String, Option<TextureHandle>>,
}

impl Art {
    pub fn apply(&mut self, ctx: &egui::Context, url: String, image: Option<egui::ColorImage>) {
        let texture = image.map(|i| ctx.load_texture(&url, i, egui::TextureOptions::LINEAR));
        self.textures.insert(url, texture);
        // Keep memory bounded on phones.
        if self.textures.len() > 400 {
            self.textures.retain(|_, t| t.is_some());
            if self.textures.len() > 400 {
                self.textures.clear();
            }
        }
    }

    /// The texture for the best thumbnail around `px` pixels, asked for if needed.
    pub fn get(&mut self, net: &Net, thumbs: &[Thumbnail], px: u32) -> Option<TextureHandle> {
        let url = pick(thumbs, px)?;
        if let Some(t) = self.textures.get(&url) {
            return t.clone();
        }
        self.textures.insert(url.clone(), None);
        let size = px.clamp(96, 544);
        net.fetch(move |c| {
            let image = c.artwork(&url, Some(size)).ok().and_then(|bytes| decode(&bytes));
            Msg::Art { url, image }
        });
        None
    }

    /// Paints a cover in `rect` (rounded), a soft placeholder until it arrives.
    pub fn paint(&mut self, ui: &Ui, net: &Net, rect: Rect, thumbs: &[Thumbnail], rounding: f32) {
        let px = (rect.width().max(rect.height()) * ui.ctx().pixels_per_point()) as u32;
        match self.get(net, thumbs, px) {
            Some(t) => {
                let uv = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                egui::Image::new((t.id(), rect.size()))
                    .uv(uv)
                    .corner_radius(rounding)
                    .paint_at(ui, rect);
            }
            None => {
                ui.painter().rect_filled(rect, rounding, Color32::from_white_alpha(14));
            }
        }
    }
}

fn pick(thumbs: &[Thumbnail], px: u32) -> Option<String> {
    thumbs
        .iter()
        .min_by_key(|t| if t.width >= px { t.width - px } else { (px - t.width) * 4 })
        .or(thumbs.last())
        .map(|t| t.url.clone())
}

fn decode(bytes: &[u8]) -> Option<egui::ColorImage> {
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()))
}
