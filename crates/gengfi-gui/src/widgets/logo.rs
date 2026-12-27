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
/// Time between two pictures of the nodding head: smooth enough for a small
/// drawing, and half the work of the usual 30 a second.
pub const NOD_FRAME: std::time::Duration = std::time::Duration::from_millis(66);

/// The frame of the loop at `phase` (0..1 over [`BEATS_PER_LOOP`] beats, 0 on
/// a beat): the head is down on each beat.
pub fn headbop_frame(phase: f32) -> usize {
    let f = HEADBOP_DOWN + phase.rem_euclid(1.0) * HEADBOP_FRAMES as f32;
    (f.floor() as usize) % HEADBOP_FRAMES
}

/// How much more the head moves than in the GIF, where it dips by 3% of the
/// picture: too little to see at sidebar size.
const HEADBOP_AMPLIFY: f32 = 3.0;
/// The head is everything above this height (fraction of the picture); from
/// there to [`HEADBOP_BODY`] the extra move fades out (the neck), and the
/// shoulders below stay put.
const HEADBOP_NECK: f32 = 0.59;
const HEADBOP_BODY: f32 = 0.94;

/// Where the head is in a frame: its topmost line and its middle (x), in
/// pixels, or `None` for a blank frame.
fn head_position(ink: &image::GrayImage) -> Option<(f32, f32)> {
    let neck = ink.height() as f32 * HEADBOP_NECK;
    let (mut top, mut sum_x, mut count) = (None::<u32>, 0.0f64, 0.0f64);
    for (x, y, p) in ink.enumerate_pixels() {
        if p[0] > 128 {
            top = Some(top.map_or(y, |t| t.min(y)));
            if (y as f32) < neck {
                sum_x += f64::from(x);
                count += 1.0;
            }
        }
    }
    Some((top? as f32, (count > 0.0).then(|| (sum_x / count) as f32)?))
}

/// `ink` with the head moved by `(dx, dy)` pixels, the move fading out down
/// the neck so the shoulders stay where they are (bilinear sampling).
fn move_head(ink: &image::GrayImage, dx: f32, dy: f32) -> image::GrayImage {
    let (w, h) = (ink.width(), ink.height());
    let (neck, body) = (h as f32 * HEADBOP_NECK, h as f32 * HEADBOP_BODY);
    let at = |x: f32, y: f32| {
        if x < 0.0 || y < 0.0 || x > (w - 1) as f32 || y > (h - 1) as f32 {
            0.0
        } else {
            f32::from(ink.get_pixel(x as u32, y as u32)[0])
        }
    };
    image::GrayImage::from_fn(w, h, |x, y| {
        let share = ((body - y as f32) / (body - neck)).clamp(0.0, 1.0);
        let (sx, sy) = (x as f32 - share * dx, y as f32 - share * dy);
        let (x0, y0) = (sx.floor(), sy.floor());
        let (fx, fy) = (sx - x0, sy - y0);
        let v = at(x0, y0) * (1.0 - fx) * (1.0 - fy)
            + at(x0 + 1.0, y0) * fx * (1.0 - fy)
            + at(x0, y0 + 1.0) * (1.0 - fx) * fy
            + at(x0 + 1.0, y0 + 1.0) * fx * fy;
        image::Luma([v.round() as u8])
    })
}

/// The loop's frames as `px`×`px` alpha masks (the lines opaque), the head's
/// moves made [`HEADBOP_AMPLIFY`] times larger.
fn decode_headbop(px: u32) -> Option<Vec<Vec<u8>>> {
    use image::AnimationDecoder;
    let decoder = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(HEADBOP_GIF)).ok()?;
    let mut inks = Vec::with_capacity(HEADBOP_FRAMES);
    for frame in decoder.into_frames() {
        let frame = frame.ok()?;
        let rgba = frame.buffer();
        inks.push(image::GrayImage::from_fn(rgba.width(), rgba.height(), |x, y| {
            let p = rgba.get_pixel(x, y).0;
            let luma = (u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2])) / 3;
            image::Luma([((255 - luma) * u32::from(p[3]) / 255) as u8])
        }));
    }
    // The head's moves, from where it is highest and from its average side.
    let heads: Vec<(f32, f32)> = inks.iter().map(head_position).collect::<Option<_>>()?;
    let highest = heads.iter().map(|h| h.0).fold(f32::MAX, f32::min);
    let middle = heads.iter().map(|h| h.1).sum::<f32>() / heads.len().max(1) as f32;
    let extra = HEADBOP_AMPLIFY - 1.0;
    let out = inks
        .iter()
        .zip(&heads)
        .map(|(ink, &(top, x))| {
            let moved = move_head(ink, (x - middle) * extra, (top - highest) * extra);
            let small = image::imageops::resize(&moved, px, px, image::imageops::FilterType::Triangle);
            small.into_raw().into_iter().map(|a| (f32::from(a) * HEADBOP_GAIN).min(255.0) as u8).collect()
        })
        .collect();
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
    fn the_head_moves_enough_to_be_seen() {
        let masks = decode_headbop(64).expect("the GIF decodes");
        let top = |mask: &Vec<u8>| mask.iter().position(|&a| a > 128).map(|i| i / 64).unwrap();
        // In the GIF the head dips 14 px out of 512 (under 2 px at 64);
        // amplified, about three times that. The shoulders stay put (one
        // pixel at most, where the neck's move fades out).
        let dip = top(&masks[13]) as i32 - top(&masks[0]) as i32;
        assert!((4..=7).contains(&dip), "the head dips {dip} px");
        let bottom = |mask: &Vec<u8>| mask.iter().rposition(|&a| a > 128).map(|i| i / 64).unwrap();
        assert!(bottom(&masks[13]).abs_diff(bottom(&masks[0])) <= 1);
    }

    #[test]
    fn the_head_is_down_on_each_beat() {
        // Phase 0 and 0.5 are the two beats of the loop: the low frames.
        assert!((13..=14).contains(&headbop_frame(0.0)));
        assert!((40..=41).contains(&headbop_frame(0.5)));
        // Every frame shows up over a loop, in order, wrapping around.
        let mut seen = [false; HEADBOP_FRAMES];
        for i in 0..HEADBOP_FRAMES * 4 {
            seen[headbop_frame(i as f32 / (HEADBOP_FRAMES * 4) as f32)] = true;
        }
        assert!(seen.iter().all(|&s| s));
        assert_eq!(headbop_frame(1.0), headbop_frame(0.0));
    }
}
