//! Artwork loading: thumbnails are fetched through the daemon's artwork cache,
//! decoded and downscaled off the UI thread, uploaded as textures and kept in
//! bounded LRUs (dropping a `TextureHandle` frees its texture).
//!
//! Requests are served most-recent-first and the request queue is bounded, so
//! fast scrolling never builds a long backlog of off-screen images.
//!
//! The loader threads also extract each image's accent color (see
//! [`crate::color::dominant_accent`]) from a 32×32 downscale, so the UI thread
//! never touches pixels.

use crate::color;
use crate::lru::Lru;
use crate::net::ClientSlot;
use crate::theme::palette;
use crossbeam_channel::{Receiver, Sender};
use egui::{Color32, ColorImage, TextureHandle, TextureOptions};
use gengfi_model::{Thumbnail, pick_thumbnail, resize_thumbnail_url};
use parking_lot::{Condvar, Mutex};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Decoded sizes (square, in physical pixels).
/// 384 covers the cards on a 150 % screen: without it they all took the
/// largest size, more of them than its cache holds, and kept pushing each
/// other out (the covers flickered).
pub const SIZES: [u32; 5] = [60, 120, 226, 384, 544];
const WORKERS: usize = 2;
const MAX_QUEUED: usize = 48;
const SMALL_CAPACITY: usize = 160;
/// More than a page of cards ever shows at once.
const MEDIUM_CAPACITY: usize = 96;
const LARGE_CAPACITY: usize = 12;
const ACCENT_CAPACITY: usize = 256;
const MAX_DOWNLOAD_PX: u32 = 4096;
const RETRY_FAILED_AFTER: Duration = Duration::from_secs(60);
const PENDING_TIMEOUT: Duration = Duration::from_secs(20);

/// Stands for the blurred copy of a cover among the sizes.
const BACKDROP: u32 = 1;

/// Smallest decoded size covering `px` physical pixels.
pub fn bucket(px: f32) -> u32 {
    SIZES.iter().copied().find(|&s| s as f32 >= px).unwrap_or(SIZES[SIZES.len() - 1])
}

/// Which cache holds a decoded size: 0 small, 1 medium, 2 large.
fn tier(size: u32) -> u8 {
    match size {
        0..=120 => 0,
        121..=384 => 1,
        _ => 2,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Key {
    url_hash: u64,
    size: u32,
}

impl Key {
    fn new(url: &str, size: u32) -> Self {
        let mut h = DefaultHasher::new();
        url.hash(&mut h);
        Self { url_hash: h.finish(), size }
    }

    /// Size to download.
    fn wanted_px(self) -> u32 {
        if self.size == BACKDROP { 120 } else { self.size }
    }
}

struct Request {
    key: Key,
    url: String,
}

#[derive(Default)]
struct Queue {
    items: Mutex<VecDeque<Request>>,
    ready: Condvar,
    closed: AtomicBool,
}

/// Decodes an image and center-crops/resizes it to a `size`×`size` square.
pub fn decode_square(bytes: &[u8], size: u32) -> Result<ColorImage, String> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_DOWNLOAD_PX);
    limits.max_image_height = Some(MAX_DOWNLOAD_PX);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().map_err(|e| e.to_string())?;
    let side = size.clamp(1, MAX_DOWNLOAD_PX);
    let img = img.resize_to_fill(side, side, image::imageops::FilterType::Triangle).to_rgba8();
    let (w, h) = img.dimensions();
    Ok(ColorImage::from_rgba_unmultiplied([w as usize, h as usize], img.as_raw()))
}

/// Box-filters an image down to `side`×`side` RGBA bytes (accent sampling).
pub fn downscale_rgba(image: &ColorImage, side: usize) -> Vec<u8> {
    let [w, h] = image.size;
    let side = side.max(1);
    let mut out = Vec::with_capacity(side * side * 4);
    if w == 0 || h == 0 {
        return out;
    }
    for cy in 0..side {
        let (y0, y1) = (cy * h / side, ((cy + 1) * h / side).max(cy * h / side + 1).min(h));
        for cx in 0..side {
            let (x0, x1) = (cx * w / side, ((cx + 1) * w / side).max(cx * w / side + 1).min(w));
            let mut acc = [0u32; 4];
            for y in y0..y1 {
                for px in &image.pixels[y * w + x0..y * w + x1] {
                    for (a, v) in acc.iter_mut().zip(px.to_srgba_unmultiplied()) {
                        *a += u32::from(v);
                    }
                }
            }
            let n = ((y1 - y0) * (x1 - x0)).max(1) as u32;
            out.extend(acc.map(|a| (a / n) as u8));
        }
    }
    out
}

/// Accent color of a decoded image (`None` for greyscale art), already made
/// readable on the lightest panel of both themes.
pub fn image_accent(image: &ColorImage) -> Option<Color32> {
    let sample = downscale_rgba(image, color::ACCENT_SAMPLE as usize);
    color::artwork_accent(&sample, palette::LIGHTEST_PANEL, palette::ACCENT_MIN_CONTRAST)
}

/// A finished load: the texture (if it worked) and the image's accent.
struct Loaded {
    key: Key,
    texture: Option<TextureHandle>,
    accent: Option<Color32>,
}

/// UI-side artwork cache. Call [`ArtworkCache::drain`] once per frame.
pub struct ArtworkCache {
    queue: Arc<Queue>,
    results: Receiver<Loaded>,
    small: Lru<Key, TextureHandle>,
    medium: Lru<Key, TextureHandle>,
    large: Lru<Key, TextureHandle>,
    /// Blurred covers (about 9 KB each).
    backdrops: Lru<Key, TextureHandle>,
    pending: HashMap<Key, Instant>,
    failed: Lru<Key, Instant>,
    /// Accent per image URL (`None` = greyscale art).
    accents: Lru<u64, Option<Color32>>,
    pixels_per_point: f32,
}

impl ArtworkCache {
    /// Spawns the loader threads.
    pub fn new(ctx: egui::Context, slot: ClientSlot) -> Self {
        let queue = Arc::new(Queue::default());
        let (tx, results) = crossbeam_channel::bounded(64);
        for i in 0..WORKERS {
            spawn_loader(i, queue.clone(), slot.clone(), tx.clone(), ctx.clone());
        }
        Self {
            queue,
            results,
            small: Lru::new(SMALL_CAPACITY),
            medium: Lru::new(MEDIUM_CAPACITY),
            large: Lru::new(LARGE_CAPACITY),
            backdrops: Lru::new(8),
            pending: HashMap::new(),
            failed: Lru::new(256),
            accents: Lru::new(ACCENT_CAPACITY),
            pixels_per_point: 1.0,
        }
    }

    /// Updates the display scale used to pick decoded sizes.
    pub fn set_pixels_per_point(&mut self, ppp: f32) {
        if ppp.is_finite() && ppp > 0.0 {
            self.pixels_per_point = ppp;
        }
    }

    fn lru_for(&mut self, size: u32) -> &mut Lru<Key, TextureHandle> {
        match tier(size) {
            _ if size == BACKDROP => &mut self.backdrops,
            0 => &mut self.small,
            1 => &mut self.medium,
            _ => &mut self.large,
        }
    }

    /// Moves finished loads into the caches. Returns `true` if anything arrived.
    pub fn drain(&mut self) -> bool {
        let mut any = false;
        while let Ok(Loaded { key, texture, accent }) = self.results.try_recv() {
            any = true;
            self.pending.remove(&key);
            if texture.is_some() && key.size != BACKDROP {
                self.accents.insert(key.url_hash, accent);
            }
            match texture {
                Some(t) => {
                    self.lru_for(key.size).insert(key, t);
                }
                None => {
                    self.failed.insert(key, Instant::now());
                }
            }
        }
        if self.pending.len() > 4 * MAX_QUEUED {
            let now = Instant::now();
            self.pending.retain(|_, since| now.duration_since(*since) < PENDING_TIMEOUT);
        }
        any
    }

    /// Texture for a set of thumbnails shown at `display_points` logical
    /// pixels; requests it when missing (showing a smaller cached size meanwhile).
    pub fn texture(&mut self, thumbnails: &[Thumbnail], display_points: f32) -> Option<egui::TextureId> {
        let size = bucket(display_points * self.pixels_per_point);
        let thumb = pick_thumbnail(thumbnails, size)?;
        if thumb.url.is_empty() {
            return None;
        }
        let key = Key::new(&thumb.url, size);
        if let Some(t) = self.lru_for(size).get(&key) {
            return Some(t.id());
        }
        self.request(key, &thumb.url);
        // Fallback: any other size of the same image already in memory.
        SIZES.iter().rev().filter(|&&s| s != size).find_map(|&s| {
            let k = Key { url_hash: key.url_hash, size: s };
            let lru = match tier(s) {
                0 => &self.small,
                1 => &self.medium,
                _ => &self.large,
            };
            lru.peek(&k).map(|t| t.id())
        })
    }

    /// The cover blurred, for the Glass look; `None` while it loads.
    pub fn backdrop(&mut self, thumbnails: &[Thumbnail]) -> Option<TextureHandle> {
        // From a size the other views ask for: often there without a download.
        let thumb = pick_thumbnail(thumbnails, 120).filter(|t| !t.url.is_empty())?;
        let key = Key::new(&thumb.url, BACKDROP);
        if let Some(t) = self.backdrops.get(&key) {
            return Some(t.clone());
        }
        self.request(key, &thumb.url);
        None
    }

    /// Accent of the artwork of `thumbnails` once any of its sizes was
    /// decoded: `Some(None)` means greyscale art, `None` not loaded yet.
    pub fn accent(&mut self, thumbnails: &[Thumbnail]) -> Option<Option<Color32>> {
        SIZES.iter().find_map(|&size| {
            let thumb = pick_thumbnail(thumbnails, size).filter(|t| !t.url.is_empty())?;
            self.accents.get(&Key::new(&thumb.url, size).url_hash).copied()
        })
    }

    fn request(&mut self, key: Key, url: &str) {
        let now = Instant::now();
        if self.pending.get(&key).is_some_and(|since| now.duration_since(*since) < PENDING_TIMEOUT) {
            return;
        }
        if self.failed.peek(&key).is_some_and(|at| now.duration_since(*at) < RETRY_FAILED_AFTER) {
            return;
        }
        self.pending.insert(key, now);
        let request = Request { key, url: resize_thumbnail_url(url, key.wanted_px()) };
        let mut items = self.queue.items.lock();
        items.push_front(request);
        while items.len() > MAX_QUEUED {
            if let Some(dropped) = items.pop_back() {
                self.pending.remove(&dropped.key);
            }
        }
        drop(items);
        self.queue.ready.notify_one();
    }

    /// Number of textures held and their approximate decoded size in bytes.
    pub fn stats(&self) -> (usize, u64) {
        let bytes = |lru: &Lru<Key, TextureHandle>| -> u64 {
            lru.values()
                .map(|t| {
                    let [w, h] = t.size();
                    (w * h * 4) as u64
                })
                .sum()
        };
        let count = self.small.len() + self.medium.len() + self.large.len();
        (count, bytes(&self.small) + bytes(&self.medium) + bytes(&self.large))
    }
}

impl Drop for ArtworkCache {
    fn drop(&mut self) {
        self.queue.closed.store(true, Ordering::Relaxed);
        self.queue.ready.notify_all();
    }
}

fn spawn_loader(index: usize, queue: Arc<Queue>, slot: ClientSlot, results: Sender<Loaded>, ctx: egui::Context) {
    let _ =
        std::thread::Builder::new().name(format!("gengfi-gui-art-{index}")).stack_size(512 * 1024).spawn(move || {
            loop {
                let request = {
                    let mut items = queue.items.lock();
                    loop {
                        if let Some(r) = items.pop_front() {
                            break r;
                        }
                        if queue.closed.load(Ordering::Relaxed) {
                            return;
                        }
                        queue.ready.wait_for(&mut items, Duration::from_secs(5));
                    }
                };
                let client = slot.read().clone();
                let key = request.key;
                // Custom covers are files on this PC; everything else goes through the service.
                let bytes = match crate::views::playlist_edit::read_local(&request.url) {
                    Some(local) => local.ok(),
                    None => client.and_then(|c| c.artwork(&request.url, Some(key.wanted_px())).ok()),
                };
                let decoded = bytes.and_then(|bytes| match key.size {
                    BACKDROP => crate::glass::blur(&bytes).ok(),
                    size => decode_square(&bytes, size).ok(),
                });
                let (texture, accent) = match decoded {
                    Some(image) => {
                        let accent = image_accent(&image);
                        let name = format!("art-{:x}-{}", key.url_hash, key.size);
                        (Some(ctx.load_texture(name, image, TextureOptions::LINEAR)), accent)
                    }
                    None => (None, None),
                };
                if results.send(Loaded { key, texture, accent }).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets() {
        assert_eq!(bucket(10.0), 60);
        assert_eq!(bucket(60.0), 60);
        assert_eq!(bucket(61.0), 120);
        assert_eq!(bucket(200.0), 226);
        assert_eq!(bucket(246.0), 384, "a card on a 150 % screen");
        assert_eq!(bucket(400.0), 544);
        assert_eq!(bucket(5000.0), 544);
    }

    #[test]
    fn decodes_and_crops_to_square() {
        let src = image::RgbaImage::from_pixel(40, 20, image::Rgba([200, 100, 50, 255]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(src)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .expect("encode test png");
        let out = decode_square(&png, 60).expect("decode");
        assert_eq!(out.size, [60, 60]);
        assert_eq!(out.pixels[0], egui::Color32::from_rgb(200, 100, 50));
        assert!(decode_square(b"not an image", 60).is_err());
    }

    #[test]
    fn downscale_averages_cells() {
        let mut image = ColorImage::filled([4, 4], Color32::BLACK);
        for y in 0..2 {
            for x in 0..2 {
                image.pixels[y * 4 + x] = Color32::WHITE;
            }
        }
        let out = downscale_rgba(&image, 2);
        assert_eq!(out.len(), 16);
        assert_eq!(&out[..4], &[255, 255, 255, 255]);
        assert_eq!(&out[4..8], &[0, 0, 0, 255]);
        // Upscaling requests still produce one sample per cell.
        assert_eq!(downscale_rgba(&ColorImage::filled([1, 1], Color32::RED), 3).len(), 36);
    }

    #[test]
    fn accent_of_decoded_art() {
        let src = image::RgbaImage::from_pixel(64, 64, image::Rgba([30, 120, 220, 255]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(src)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .expect("encode test png");
        let decoded = decode_square(&png, 60).expect("decode");
        let accent = image_accent(&decoded).expect("vivid");
        let (h, ..) = color::to_hsl(accent);
        assert!((0.58..0.6).contains(&h), "keeps the blue hue: {h}");
        assert!(color::contrast(accent, palette::LIGHTEST_PANEL) >= palette::ACCENT_MIN_CONTRAST);
        assert_eq!(image_accent(&ColorImage::filled([60, 60], Color32::from_gray(128))), None);
    }

    #[test]
    fn keys_hash_urls() {
        assert_eq!(Key::new("a", 60), Key::new("a", 60));
        assert_ne!(Key::new("a", 60), Key::new("b", 60));
        assert_ne!(Key::new("a", 60), Key::new("a", 120));
    }
}
