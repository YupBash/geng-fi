//! Covers: downloaded through the engine (which caches them), decoded and
//! shrunk off the interface thread by a few workers, kept as textures within a
//! memory budget. Only covers on screen are asked for, newest first, so a fast
//! scroll doesn't queue hundreds of downloads.

use crate::net::{Msg, Net};
use egui::{Color32, Rect, TextureHandle, Ui};
use gengfi_model::Thumbnail;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex};

/// Texture memory kept at most (bytes).
const BUDGET: usize = 48 << 20;
/// Downloads waiting at most; older ones (scrolled past) are dropped.
const MAX_QUEUED: usize = 24;
const WORKERS: usize = 3;

struct Entry {
    texture: Option<TextureHandle>,
    bytes: usize,
    used: u64,
}

#[derive(Default)]
struct Queue {
    jobs: Mutex<VecDeque<(String, u32)>>,
    ready: Condvar,
}

#[derive(Default)]
pub struct Art {
    textures: HashMap<String, Entry>,
    /// Average color of each cover, for backgrounds.
    accents: HashMap<String, Color32>,
    bytes: usize,
    frame: u64,
    queue: Option<Arc<Queue>>,
}

impl Art {
    pub fn apply(&mut self, ctx: &egui::Context, url: String, image: Option<(egui::ColorImage, Color32)>) {
        let (texture, bytes) = match image {
            Some((image, accent)) => {
                self.accents.insert(url.clone(), accent);
                let bytes = image.pixels.len() * 4;
                (Some(ctx.load_texture(&url, image, egui::TextureOptions::LINEAR)), bytes)
            }
            None => (None, 0),
        };
        self.bytes += bytes;
        if let Some(old) = self.textures.insert(url, Entry { texture, bytes, used: self.frame }) {
            self.bytes -= old.bytes;
        }
        self.evict();
    }

    /// Drops the least recently shown covers until under the budget.
    fn evict(&mut self) {
        let budget = if crate::perf::economy() { BUDGET / 2 } else { BUDGET };
        if self.bytes <= budget {
            return;
        }
        let mut by_age: Vec<(u64, String)> =
            self.textures.iter().filter(|(_, e)| e.bytes > 0).map(|(u, e)| (e.used, u.clone())).collect();
        by_age.sort_unstable();
        for (_, url) in by_age {
            if self.bytes <= budget * 3 / 4 {
                break;
            }
            if let Some(e) = self.textures.remove(&url) {
                self.bytes -= e.bytes;
            }
        }
        if self.accents.len() > 2000 {
            self.accents.clear();
        }
    }

    /// Call once per frame (for the "recently shown" order).
    pub fn tick(&mut self) {
        self.frame += 1;
    }

    /// The texture for the best thumbnail around `px` pixels, asked for if needed.
    pub fn get(&mut self, net: &Net, thumbs: &[Thumbnail], px: u32) -> Option<TextureHandle> {
        let url = pick(thumbs, px)?;
        if let Some(e) = self.textures.get_mut(&url) {
            e.used = self.frame;
            return e.texture.clone();
        }
        let queue = self.queue.get_or_insert_with(|| start_workers(net)).clone();
        self.textures.insert(url.clone(), Entry { texture: None, bytes: 0, used: self.frame });
        let mut jobs = queue.jobs.lock().unwrap_or_else(|e| e.into_inner());
        jobs.push_front((url, px.clamp(96, 544)));
        while jobs.len() > MAX_QUEUED {
            if let Some((dropped, _)) = jobs.pop_back() {
                // Not loading any more: ask again when it shows up.
                self.textures.remove(&dropped);
            }
        }
        drop(jobs);
        queue.ready.notify_one();
        None
    }

    /// Average color of a cover already loaded.
    pub fn accent(&self, thumbs: &[Thumbnail]) -> Option<Color32> {
        thumbs.iter().rev().find_map(|t| self.accents.get(&t.url).copied())
    }

    /// Paints a cover in `rect` (rounded), a soft placeholder until it arrives.
    pub fn paint(&mut self, ui: &Ui, net: &Net, rect: Rect, thumbs: &[Thumbnail], rounding: f32) {
        if !ui.is_rect_visible(rect) {
            return;
        }
        // Smaller covers in economy mode: lighter to decode and to keep.
        let scale = if crate::perf::economy() { 0.6 } else { 1.0 };
        let px = (rect.width().max(rect.height()) * ui.ctx().pixels_per_point() * scale) as u32;
        match self.get(net, thumbs, px) {
            Some(t) => {
                let uv = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                egui::Image::new((t.id(), rect.size())).uv(uv).corner_radius(rounding).paint_at(ui, rect);
            }
            None => {
                ui.painter().rect_filled(rect, rounding, Color32::from_white_alpha(14));
            }
        }
    }
}

fn start_workers(net: &Net) -> Arc<Queue> {
    let queue = Arc::new(Queue::default());
    let Some((client, tx, ctx)) = net.parts() else { return queue };
    let workers = if crate::perf::economy() { 2 } else { WORKERS };
    for _ in 0..workers {
        let (queue, client, tx, ctx) = (queue.clone(), client.clone(), tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            loop {
                let (url, size) = {
                    let mut jobs = queue.jobs.lock().unwrap_or_else(|e| e.into_inner());
                    loop {
                        if let Some(job) = jobs.pop_front() {
                            break job;
                        }
                        jobs = queue.ready.wait(jobs).unwrap_or_else(|e| e.into_inner());
                    }
                };
                let image = client.artwork(&url, Some(size)).ok().and_then(|bytes| decode(&bytes, size));
                if tx.send(Msg::Art { url, image }).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
    }
    queue
}

fn pick(thumbs: &[Thumbnail], px: u32) -> Option<String> {
    thumbs
        .iter()
        .min_by_key(|t| if t.width >= px { t.width - px } else { (px - t.width) * 4 })
        .or(thumbs.last())
        .map(|t| t.url.clone())
}

/// Decodes a cover no larger than `size` pixels, with its average color.
fn decode(bytes: &[u8], size: u32) -> Option<(egui::ColorImage, Color32)> {
    let mut img = image::load_from_memory(bytes).ok()?;
    if img.width().max(img.height()) > size {
        img = img.resize(size, size, image::imageops::FilterType::Triangle);
    }
    let img = img.to_rgba8();
    let tiny = image::imageops::thumbnail(&img, 1, 1);
    let p = tiny.get_pixel(0, 0);
    let accent = Color32::from_rgb(p[0], p[1], p[2]);
    let size = [img.width() as usize, img.height() as usize];
    Some((egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()), accent))
}
