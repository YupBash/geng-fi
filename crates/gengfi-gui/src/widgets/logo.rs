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

/// The head-bop loop (`assets/logo-headbop.gif`): the mascot in black lines
/// on white, 54 frames, the head going down twice (leaning left, then
/// right). Shown in the sidebar, in time with the music.
const HEADBOP_GIF: &[u8] = include_bytes!("../../../../assets/logo-headbop.gif");
/// Frames of the loop (checked by a test).
const HEADBOP_FRAMES: usize = 54;
/// Where the head is lowest in the first bob (frames 13-14); the second is
/// half a loop later.
const HEADBOP_DOWN: f32 = 13.5;
/// The GIF's thin lines turn grey once shrunk: brighten them.
const HEADBOP_GAIN: f32 = 1.8;

/// Beats in one loop: the head goes down on every beat.
pub const BEATS_PER_LOOP: u32 = 2;

/// The frame of the loop at `phase` (0..1 over [`BEATS_PER_LOOP`] beats, 0 on
/// a beat): the head is down on each beat.
pub fn headbop_frame(phase: f32) -> usize {
    let f = HEADBOP_DOWN + phase.rem_euclid(1.0) * HEADBOP_FRAMES as f32;
    (f.floor() as usize) % HEADBOP_FRAMES
}

/// The loop's frames as `px`×`px` alpha masks (the lines opaque).
fn decode_headbop(px: u32) -> Option<Vec<Vec<u8>>> {
    use image::AnimationDecoder;
    let decoder = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(HEADBOP_GIF)).ok()?;
    let mut out = Vec::with_capacity(HEADBOP_FRAMES);
    for frame in decoder.into_frames() {
        let frame = frame.ok()?;
        let rgba = frame.buffer();
        let ink = image::GrayImage::from_fn(rgba.width(), rgba.height(), |x, y| {
            let p = rgba.get_pixel(x, y).0;
            let luma = (u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2])) / 3;
            image::Luma([((255 - luma) * u32::from(p[3]) / 255) as u8])
        });
        let small = image::imageops::resize(&ink, px, px, image::imageops::FilterType::Triangle);
        out.push(small.into_raw().into_iter().map(|a| (f32::from(a) * HEADBOP_GAIN).min(255.0) as u8).collect());
    }
    Some(out)
}

/// The loop's frames at `px`, decoded once per size on a short-lived thread
/// (the first frames would stall the window); `None` until they are ready.
fn headbop_masks(ctx: &egui::Context, px: u32) -> Option<std::sync::Arc<Vec<Vec<u8>>>> {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    type Masks = Option<Arc<Vec<Vec<u8>>>>;
    static CACHE: Mutex<Option<HashMap<u32, Masks>>> = Mutex::new(None);
    let mut cache = CACHE.lock().ok()?;
    let cache = cache.get_or_insert_with(HashMap::new);
    if let Some(masks) = cache.get(&px) {
        return masks.clone();
    }
    cache.insert(px, None);
    let ctx = ctx.clone();
    let _ = std::thread::Builder::new().name("gengfi-headbop".into()).spawn(move || {
        let masks = decode_headbop(px).filter(|m| m.len() == HEADBOP_FRAMES).map(Arc::new);
        if let Ok(mut cache) = CACHE.lock()
            && let Some(cache) = cache.as_mut()
        {
            cache.insert(px, masks);
        }
        ctx.request_repaint();
    });
    None
}

/// Frame `index` of the loop at `px`, as a texture (made when first shown).
fn headbop_texture(ui: &Ui, px: u32, index: usize) -> Option<TextureHandle> {
    let id = Id::unique("gengfi-headbop-texture").with(px).with(index);
    if let Some(handle) = ui.data(|d| d.get_temp::<TextureHandle>(id)) {
        return Some(handle);
    }
    let masks = headbop_masks(ui.ctx(), px)?;
    let rgba: Vec<u8> = masks.get(index)?.iter().flat_map(|&a| [255, 255, 255, a]).collect();
    let image = ColorImage::from_rgba_unmultiplied([px as usize; 2], &rgba);
    let handle = ui.ctx().load_texture(format!("gengfi-headbop-{px}-{index}"), image, TextureOptions::LINEAR);
    ui.data_mut(|d| d.insert_temp(id, handle.clone()));
    Some(handle)
}

/// The sidebar's mascot: the head-bop loop, in time with the music. `beat`
/// is where the song is in the loop (0..1 over [`BEATS_PER_LOOP`] beats, see
/// [`headbop_frame`]), `None` to hold still, head up. Until the loop is
/// ready, the still logo.
pub fn paint_nodding(ui: &Ui, rect: Rect, beat: Option<f32>) {
    let side = rect.width().min(rect.height());
    let square = Rect::from_center_size(rect.center(), egui::vec2(side, side));
    let pixels = ((side * ui.ctx().pixels_per_point()).round() as u32).clamp(8, MAX_SIZE);
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    // White line art: drawn in the text color on the Light theme.
    let p = crate::theme::palette::current();
    let tint = if p.kind.is_light() { p.text } else { Color32::WHITE };
    let frame = beat.map_or(0, headbop_frame);
    let texture = headbop_texture(ui, pixels, frame).unwrap_or_else(|| texture(ui, pixels));
    ui.painter().image(texture.id(), square, uv, tint);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_loop_has_its_frames_and_lines() {
        let masks = decode_headbop(64).expect("the GIF decodes");
        assert_eq!(masks.len(), HEADBOP_FRAMES);
        for mask in &masks {
            assert_eq!(mask.len(), 64 * 64);
            let inked = mask.iter().filter(|&&a| a > 128).count();
            // Lines on a clear background: not blank, not a filled square.
            assert!((64 * 64 / 20..64 * 64 / 2).contains(&inked), "{inked} inked pixels");
        }
    }

    #[test]
    fn the_head_is_down_on_each_beat() {
        // Phase 0 and 0.5 are the two beats of the loop: the low frames.
        assert!((13..=14).contains(&headbop_frame(0.0)));
        assert!((40..=41).contains(&headbop_frame(0.5)));
        // Every frame shows up over a loop, in order, wrapping around.
        let mut seen = vec![false; HEADBOP_FRAMES];
        for i in 0..HEADBOP_FRAMES * 4 {
            seen[headbop_frame(i as f32 / (HEADBOP_FRAMES * 4) as f32)] = true;
        }
        assert!(seen.iter().all(|&s| s));
        assert_eq!(headbop_frame(1.0), headbop_frame(0.0));
    }
}
