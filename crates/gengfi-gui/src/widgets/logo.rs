//! The app logo: the Geng-fi ghost mascot (vector), or the user's custom
//! image when one is set in Settings → Appearance.

use crate::theme::logo;
use egui::{Color32, ColorImage, Rect, TextureHandle, TextureOptions, Ui, pos2};
use std::io::Cursor;
use std::path::Path;

/// Longest side of a custom logo once loaded (texture memory stays tiny).
pub const CUSTOM_MAX_SIDE: u32 = 128;
/// Custom logo files larger than this are refused.
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// Paints the logo fitted in `rect`: `custom` when given, else the mascot.
pub fn paint(ui: &Ui, rect: Rect, custom: Option<&TextureHandle>) {
    match custom {
        Some(texture) => {
            let size = texture.size_vec2();
            let scale = (rect.width() / size.x).min(rect.height() / size.y);
            let fitted = Rect::from_center_size(rect.center(), size * scale);
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            ui.painter().image(texture.id(), fitted, uv, Color32::WHITE);
        }
        None => logo::paint(ui.painter(), rect),
    }
}

/// Decodes a PNG/JPEG/WebP logo and downscales it to [`CUSTOM_MAX_SIDE`].
/// Errors are sentences meant for the user.
pub fn decode_custom(path: &Path) -> Result<ColorImage, String> {
    let meta = std::fs::metadata(path).map_err(|_| "File not found. Check the path and try again.".to_owned())?;
    if !meta.is_file() {
        return Err("That path is a folder. Pick a PNG, JPEG or WebP file.".into());
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err("That image is larger than 16 MB. Use a smaller PNG, JPEG or WebP file.".into());
    }
    let bytes = std::fs::read(path).map_err(|e| format!("Couldn't read the file ({e})."))?;
    decode_custom_bytes(&bytes)
}

/// [`decode_custom`] on bytes already in memory.
pub fn decode_custom_bytes(bytes: &[u8]) -> Result<ColorImage, String> {
    let unsupported = || "Couldn't read that image. Use a PNG, JPEG or WebP file.".to_owned();
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|_| unsupported())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().map_err(|_| unsupported())?;
    let img = if img.width().max(img.height()) > CUSTOM_MAX_SIDE {
        img.resize(CUSTOM_MAX_SIDE, CUSTOM_MAX_SIDE, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Ok(ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba.as_raw()))
}

/// Uploads a decoded custom logo.
pub fn upload(ctx: &egui::Context, image: ColorImage) -> TextureHandle {
    ctx.load_texture("custom-logo", image, TextureOptions::LINEAR)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba([10, 200, 30, 255]));
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png).expect("png");
        out
    }

    #[test]
    fn custom_logos_are_downscaled() {
        let big = decode_custom_bytes(&png(600, 300)).expect("decode");
        assert_eq!(big.size, [128, 64]);
        let small = decode_custom_bytes(&png(40, 40)).expect("decode");
        assert_eq!(small.size, [40, 40]);
    }

    #[test]
    fn bad_custom_logos_explain_what_to_do() {
        let e = decode_custom_bytes(b"not an image").unwrap_err();
        assert!(e.contains("PNG, JPEG or WebP"), "{e}");
        let e = decode_custom(Path::new("definitely/not/here.png")).unwrap_err();
        assert!(e.contains("Check the path"), "{e}");
    }
}
