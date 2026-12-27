//! Covers: downloaded through the engine (which caches them), decoded and
//! shrunk off the interface thread by a few workers, kept as textures within a
//! memory budget. Only covers on screen are asked for, newest first, so a fast
//! scroll doesn't queue hundreds of downloads.
//!
//! A cover is kept in a few sizes, each asked for where it is shown: the
//! small one in a list or the mini player never stands in for the large one
//! of the full player, except for the moment the large one takes to arrive.

use crate::net::{Msg, Net};
use egui::{Color32, Rect, TextureHandle, Ui};
use gengfi_model::Thumbnail;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};

/// Texture memory kept at most (bytes).
const BUDGET: usize = 48 << 20;
/// Downloads waiting at most; older ones (scrolled past) are dropped.
const MAX_QUEUED: usize = 24;
const WORKERS: usize = 3;
/// The sizes covers are fetched in (pixels), each shown size rounding up to one.
const SIZES: [u32; 5] = [128, 256, 544, 1024, 1440];

fn bucket(px: u32) -> u32 {
    SIZES.iter().copied().find(|&s| s >= px).unwrap_or(SIZES[SIZES.len() - 1])
}

struct Entry {
    texture: Option<TextureHandle>,
    bytes: usize,
    used: u64,
}

#[derive(Default)]
struct Queue {
    jobs: Mutex<VecDeque<(String, u32)>>,
    ready: Condvar,
    /// The window was closed: the workers end.
    closed: AtomicBool,
}

impl Drop for Art {
    fn drop(&mut self) {
        if let Some(queue) = &self.queue {
            let _jobs = queue.jobs.lock().unwrap_or_else(|e| e.into_inner());
            queue.closed.store(true, Ordering::Relaxed);
            queue.ready.notify_all();
        }
    }
}

#[derive(Default)]
pub struct Art {
    /// By cover, then by size.
    textures: HashMap<String, BTreeMap<u32, Entry>>,
    /// Average color of each cover, for backgrounds.
    accents: HashMap<String, Color32>,
    bytes: usize,
    frame: u64,
    queue: Option<Arc<Queue>>,
}

impl Art {
    pub fn apply(&mut self, ctx: &egui::Context, url: String, size: u32, image: Option<(egui::ColorImage, Color32)>) {
        let (texture, bytes) = match image {
            Some((image, accent)) => {
                self.accents.insert(url.clone(), accent);
                let bytes = image.pixels.len() * 4;
                // Large covers get mipmaps: smooth while they shrink in the
                // player's transition.
                let options = if size >= 544 {
                    egui::TextureOptions {
                        mipmap_mode: Some(egui::TextureFilter::Linear),
                        ..egui::TextureOptions::LINEAR
                    }
                } else {
                    egui::TextureOptions::LINEAR
                };
                (Some(ctx.load_texture(format!("{url}@{size}"), image, options)), bytes)
            }
            None => (None, 0),
        };
        self.bytes += bytes;
        let entry = Entry { texture, bytes, used: self.frame };
        if let Some(old) = self.textures.entry(url).or_default().insert(size, entry) {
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
        let mut by_age: Vec<(u64, String, u32)> = self
            .textures
            .iter()
            .flat_map(|(u, sizes)| sizes.iter().filter(|(_, e)| e.bytes > 0).map(move |(s, e)| (e.used, u.clone(), *s)))
            .collect();
        by_age.sort_unstable();
        for (_, url, size) in by_age {
            if self.bytes <= budget * 3 / 4 {
                break;
            }
            if let Some(sizes) = self.textures.get_mut(&url) {
                if let Some(e) = sizes.remove(&size) {
                    self.bytes -= e.bytes;
                }
                if sizes.is_empty() {
                    self.textures.remove(&url);
                }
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

    /// The texture for the best thumbnail around `px` pixels, asked for if
    /// needed. Until it arrives, the largest size of it already here.
    pub fn get(&mut self, net: &Net, thumbs: &[Thumbnail], px: u32) -> Option<TextureHandle> {
        let url = pick(thumbs, px)?;
        let size = bucket(px);
        let frame = self.frame;
        if let Some(e) = self.textures.get_mut(&url).and_then(|s| s.get_mut(&size)) {
            e.used = frame;
            return match &e.texture {
                Some(t) => Some(t.clone()),
                None => self.stand_in(thumbs),
            };
        }
        let queue = self.queue.get_or_insert_with(|| start_workers(net)).clone();
        self.textures.entry(url.clone()).or_default().insert(size, Entry { texture: None, bytes: 0, used: frame });
        let mut jobs = queue.jobs.lock().unwrap_or_else(|e| e.into_inner());
        jobs.push_front((url, size));
        while jobs.len() > MAX_QUEUED {
            if let Some((dropped, size)) = jobs.pop_back() {
                // Not loading any more: ask again when it shows up.
                if let Some(sizes) = self.textures.get_mut(&dropped) {
                    sizes.remove(&size);
                    if sizes.is_empty() {
                        self.textures.remove(&dropped);
                    }
                }
            }
        }
        drop(jobs);
        queue.ready.notify_one();
        self.stand_in(thumbs)
    }

    /// The largest texture of this cover already loaded, in any size.
    fn stand_in(&mut self, thumbs: &[Thumbnail]) -> Option<TextureHandle> {
        let best = thumbs
            .iter()
            .filter_map(|t| {
                let sizes = self.textures.get(&t.url)?;
                sizes.iter().rev().find(|(_, e)| e.texture.is_some()).map(|(s, _)| (*s, t.url.as_str()))
            })
            .max_by_key(|(s, _)| *s)
            .map(|(s, u)| (s, u.to_owned()))?;
        let e = self.textures.get_mut(&best.1)?.get_mut(&best.0)?;
        e.used = self.frame;
        e.texture.clone()
    }

    /// Average color of a cover already loaded.
    pub fn accent(&self, thumbs: &[Thumbnail]) -> Option<Color32> {
        thumbs.iter().rev().find_map(|t| self.accents.get(&t.url).copied())
    }

    /// The pixels to ask for a cover `points` wide on this screen.
    pub fn pixels(ui: &Ui, points: f32) -> u32 {
        // Smaller covers in economy mode: lighter to decode and to keep.
        if crate::perf::economy() {
            return ((points * ui.ctx().pixels_per_point() * 0.6) as u32).min(544);
        }
        (points * ui.ctx().pixels_per_point()) as u32
    }

    /// Asks for a cover ahead of showing it `points` wide.
    pub fn prefetch(&mut self, ui: &Ui, net: &Net, thumbs: &[Thumbnail], points: f32) {
        self.get(net, thumbs, Self::pixels(ui, points));
    }

    /// Paints a cover in `rect` (rounded), a soft placeholder until it arrives.
    pub fn paint(&mut self, ui: &Ui, net: &Net, rect: Rect, thumbs: &[Thumbnail], rounding: f32) {
        let px = Self::pixels(ui, rect.width().max(rect.height()));
        self.paint_px(ui, net, rect, thumbs, rounding, px);
    }

    /// Paints a cover in `rect` from its `px` pixels version.
    pub fn paint_px(&mut self, ui: &Ui, net: &Net, rect: Rect, thumbs: &[Thumbnail], rounding: f32, px: u32) {
        if !ui.is_rect_visible(rect) {
            return;
        }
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
                        if queue.closed.load(Ordering::Relaxed) {
                            return;
                        }
                        if let Some(job) = jobs.pop_front() {
                            break job;
                        }
                        jobs = queue.ready.wait(jobs).unwrap_or_else(|e| e.into_inner());
                    }
                };
                // The user's own cover of a playlist is a file of the phone.
                let bytes = match crate::playlists::local_file(&url) {
                    Some(file) => std::fs::read(file).ok(),
                    None => client.artwork(&url, Some(size)).ok(),
                };
                let image = bytes.and_then(|bytes| decode(&bytes, size));
                if tx.send(Msg::Art { url, size, image }).is_err() {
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
/// Every cover is shown in a square: a clip's or an artist's wide picture
/// keeps its middle.
fn decode(bytes: &[u8], size: u32) -> Option<(egui::ColorImage, Color32)> {
    let mut img = image::load_from_memory(bytes).ok()?;
    let (w, h) = (img.width(), img.height());
    let side = w.min(h);
    if w != h {
        img = img.crop_imm((w - side) / 2, (h - side) / 2, side, side);
    }
    if side > size {
        img = img.resize(size, size, image::imageops::FilterType::CatmullRom);
    }
    let img = img.to_rgba8();
    let tiny = image::imageops::thumbnail(&img, 1, 1);
    let p = tiny.get_pixel(0, 0);
    let accent = Color32::from_rgb(p[0], p[1], p[2]);
    let size = [img.width() as usize, img.height() as usize];
    Some((egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()), accent))
}

#[cfg(test)]
mod tests {
    use super::{bucket, decode};

    #[test]
    fn a_wide_picture_is_cropped_not_squashed() {
        // Red, then green in the middle, then blue: a clip's 16:9 picture.
        let stripe = |x: u32| match x {
            0..14 => [255, 0, 0, 255],
            14..50 => [0, 255, 0, 255],
            _ => [0, 0, 255, 255],
        };
        let wide = image::RgbaImage::from_fn(64, 36, |x, _| image::Rgba(stripe(x)));
        let mut png = std::io::Cursor::new(Vec::new());
        wide.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let (picture, _) = decode(png.get_ref(), 128).unwrap();
        assert_eq!(picture.size, [36, 36]);
        assert!(picture.pixels.iter().all(|p| *p == egui::Color32::GREEN));
        let (small, _) = decode(png.get_ref(), 18).unwrap();
        assert_eq!(small.size, [18, 18]);
    }

    #[test]
    fn sizes_round_up() {
        assert_eq!(bucket(44), 128);
        assert_eq!(bucket(132), 256);
        assert_eq!(bucket(544), 544);
        assert_eq!(bucket(1000), 1024);
        assert_eq!(bucket(5000), 1440);
    }
}
