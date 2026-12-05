//! The Geng-fi logo: the owner's pixel-art drawing of a head with
//! headphones, drawn as white lines on a transparent background (the app
//! uses dark themes). `assets/logo-mark.png` holds the lines as a 1-bit mask
//! (white = line); everything here is derived from it: the in-app logo, the
//! window icon, `assets/geng-fi.ico` and the README images.

use std::sync::OnceLock;

/// The line art, square, white lines on black.
const MARK_PNG: &[u8] = include_bytes!("../../../../assets/logo-mark.png");

/// Line color.
const INK: [u8; 3] = [0xFF, 0xFF, 0xFF];
/// Thin dark outline of the icons, so the white lines stay visible on a light
/// taskbar or a light Explorer window.
const OUTLINE: [u8; 3] = [0x0B, 0x06, 0x14];

/// Decoded mask: `n`×`n`, `true` on the lines.
struct Mark {
    n: usize,
    on: Vec<bool>,
    /// Typical line width in mask pixels.
    stroke: f32,
}

fn mark() -> &'static Mark {
    static MARK: OnceLock<Mark> = OnceLock::new();
    MARK.get_or_init(|| {
        let img = image::load_from_memory_with_format(MARK_PNG, image::ImageFormat::Png)
            .expect("assets/logo-mark.png is a valid PNG")
            .to_luma8();
        let n = img.width().min(img.height()) as usize;
        let on = (0..n * n).map(|i| img.get_pixel((i % n) as u32, (i / n) as u32).0[0] >= 128).collect();
        Mark { n, on, stroke: 15.0 }
    })
}

/// Square dilation (max filter) of radius `r`, separable, O(n²).
fn dilate(on: &[bool], n: usize, r: usize) -> Vec<bool> {
    if r == 0 {
        return on.to_vec();
    }
    let pass = |src: &[bool], horizontal: bool| -> Vec<bool> {
        let mut out = vec![false; n * n];
        for line in 0..n {
            let at = |k: usize| if horizontal { line * n + k } else { k * n + line };
            // Count of set pixels in the window [k - r, k + r].
            let mut count = 0usize;
            for k in 0..=r.min(n - 1) {
                count += usize::from(src[at(k)]);
            }
            for k in 0..n {
                out[at(k)] = count > 0;
                if k + r + 1 < n {
                    count += usize::from(src[at(k + r + 1)]);
                }
                if k >= r {
                    count -= usize::from(src[at(k - r)]);
                }
            }
        }
        out
    };
    pass(&pass(on, true), false)
}

/// Line coverage (0..=1) of every pixel at `size`×`size`, with the lines at
/// least `min_stroke` output pixels wide and grown by `grow` more pixels on
/// each side (used for the outline). Box-filtered, so edges are smooth.
fn coverage(size: u32, min_stroke: f32, grow: f32) -> Vec<f32> {
    let m = mark();
    let n = m.n;
    let size = size.max(1) as usize;
    let per_px = n as f32 / size as f32;
    let want = (min_stroke * per_px).max(m.stroke) + 2.0 * grow * per_px;
    let radius = ((want - m.stroke) / 2.0).round().max(0.0) as usize;
    let on = dilate(&m.on, n, radius);
    // Summed-area table for exact box averages.
    let mut sat = vec![0u32; (n + 1) * (n + 1)];
    for y in 0..n {
        let mut row = 0u32;
        for x in 0..n {
            row += u32::from(on[y * n + x]);
            sat[(y + 1) * (n + 1) + x + 1] = sat[y * (n + 1) + x + 1] + row;
        }
    }
    let edge = |i: usize| ((i * n) as f32 / size as f32).round() as usize;
    let mut out = vec![0.0f32; size * size];
    for y in 0..size {
        let (y0, y1) = (edge(y), edge(y + 1).max(edge(y) + 1).min(n));
        for x in 0..size {
            let (x0, x1) = (edge(x), edge(x + 1).max(edge(x) + 1).min(n));
            let sum = sat[y1 * (n + 1) + x1] + sat[y0 * (n + 1) + x0] - sat[y0 * (n + 1) + x1] - sat[y1 * (n + 1) + x0];
            out[y * size + x] = sum as f32 / ((y1 - y0) * (x1 - x0)) as f32;
        }
    }
    out
}

/// Narrowest line of the icons, in output pixels.
const MIN_STROKE: f32 = 1.4;

/// Line width of a `size` px icon: thinner below 32 px, or the drawing fills
/// up, and a little bolder on big icons. Icons need whole-pixel lines for
/// their dark outline.
fn stroke_for(size: u32) -> f32 {
    if size < 32 { 1.0 } else { MIN_STROKE.max(size as f32 / 80.0) }
}

/// Line width of the in-app logo (white on the dark app, no outline): the
/// drawing is detailed, and wider lines merge into a blob at sidebar size.
fn app_stroke_for(size: u32) -> f32 {
    (size as f32 / 100.0).max(0.6)
}

/// Brightens partly covered pixels, so thin lines stay white rather than
/// turning gray once antialiased.
fn boost(a: f32) -> f32 {
    a.powf(0.6)
}

/// The logo as straight-alpha RGBA, `size`×`size`: white lines on a
/// transparent background, nothing else (for the dark app).
pub fn rasterize_lines(size: u32) -> Vec<u8> {
    let cov = coverage(size, app_stroke_for(size), 0.0);
    let mut out = Vec::with_capacity(cov.len() * 4);
    for a in cov {
        out.extend_from_slice(&INK);
        out.push((boost(a) * 255.0).round() as u8);
    }
    out
}

/// Icon version (window icon, `.ico`): the same white lines, with a thin dark
/// outline so they read on light backgrounds too. The background stays
/// transparent.
pub fn rasterize(size: u32) -> Vec<u8> {
    // Tiny icons (16-24 px) get thinner lines and a thinner outline, or the
    // drawing fills up.
    let small = size < 32;
    let stroke = stroke_for(size);
    let ink = coverage(size, stroke, 0.0);
    let halo = coverage(size, stroke, if small { 0.5 } else { (size as f32 / 128.0).max(0.75) });
    let mut out = Vec::with_capacity(ink.len() * 4);
    for (a, h) in ink.into_iter().zip(halo) {
        // White over the dark outline, straight alpha.
        let alpha = a + h * (1.0 - a);
        let mix = |w: u8, d: u8| {
            if alpha <= 0.0 { 0 } else { ((f32::from(w) * a + f32::from(d) * h * (1.0 - a)) / alpha).round() as u8 }
        };
        out.extend_from_slice(&[mix(INK[0], OUTLINE[0]), mix(INK[1], OUTLINE[1]), mix(INK[2], OUTLINE[2])]);
        out.push((alpha * 255.0).round() as u8);
    }
    out
}

#[cfg(test)]
fn lerp(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

#[cfg(test)]
fn hex(h: u32) -> [f32; 3] {
    [((h >> 16) & 255) as f32 / 255.0, ((h >> 8) & 255) as f32 / 255.0, (h & 255) as f32 / 255.0]
}

/// README banner (`width`×`height` RGBA): a dark violet gradient with the
/// white logo in the middle. The README puts the title under it.
#[cfg(test)]
pub fn banner(width: u32, height: u32) -> Vec<u8> {
    let side = (height as f32 * 0.86).round() as u32;
    let (left, top) = (width / 2 - side / 2, height / 2 - side / 2);
    let lines = coverage(side, 2.0, 0.0);
    let mut out = vec![0u8; (width * height * 4) as usize];
    for py in 0..height {
        for px in 0..width {
            let t = (px as f32 / width as f32) * 0.7 + (py as f32 / height as f32) * 0.3;
            let mut c = lerp(lerp(hex(0x07050C), hex(0x150C27), t * 1.6), hex(0x22123E), (t - 0.62) * 2.6);
            if px >= left && px < left + side && py >= top && py < top + side {
                let a = lines[((py - top) * side + (px - left)) as usize];
                c = lerp(c, [1.0, 1.0, 1.0], a);
            }
            let i = ((py * width + px) * 4) as usize;
            for k in 0..3 {
                out[i + k] = (c[k] * 255.0).round() as u8;
            }
            out[i + 3] = 255;
        }
    }
    out
}

#[cfg(test)]
fn png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let mut png = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut png);
    image::ImageEncoder::write_image(encoder, rgba, width, height, image::ExtendedColorType::Rgba8)
        .map_err(|e| e.to_string())?;
    Ok(png)
}

/// Encodes a multi-size `.ico` (PNG-compressed entries, Vista+).
#[cfg(test)]
pub fn ico_bytes(sizes: &[u32]) -> Result<Vec<u8>, String> {
    let mut images = Vec::with_capacity(sizes.len());
    for &size in sizes {
        images.push((size, png(&rasterize(size), size, size)?));
    }
    let count = u16::try_from(images.len()).map_err(|_| "too many sizes".to_owned())?;
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&count.to_le_bytes());
    let mut offset = 6 + 16 * images.len() as u32;
    for (size, png) in &images {
        let dim = if *size >= 256 { 0 } else { *size as u8 };
        out.extend_from_slice(&[dim, dim, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes()); // planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        out.extend_from_slice(&(png.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += png.len() as u32;
    }
    for (_, png) in images {
        out.extend_from_slice(&png);
    }
    Ok(out)
}

/// Sizes stored in `assets/geng-fi.ico`.
#[cfg(test)]
pub const ICO_SIZES: [u32; 6] = [16, 24, 32, 48, 64, 256];

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(rgba: &[u8], n: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * n + x) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    }

    #[test]
    fn white_lines_on_transparent() {
        for size in ICO_SIZES {
            let rgba = rasterize(size);
            assert_eq!(rgba.len(), (size * size * 4) as usize);
            assert_eq!(pixel(&rgba, size, 0, 0)[3], 0, "{size}px: transparent corner");
            let lines = rasterize_lines(size);
            let drawn = lines.chunks(4).filter(|p| p[3] > 127).count() as f32 / (size * size) as f32;
            assert!((0.04..0.7).contains(&drawn), "{size}px: lines cover {drawn}");
            assert!(rgba.chunks(4).any(|p| p[3] == 255 && p[..3] == INK), "{size}px: white lines");
        }
        let lines = rasterize_lines(128);
        assert!(lines.chunks(4).all(|p| p[..3] == INK), "the app logo is white only");
        let center = pixel(&lines, 128, 64, 64);
        assert_eq!(center[3], 0, "inside the face is see-through: {center:?}");
    }

    #[test]
    fn ico_container() {
        let ico = ico_bytes(&ICO_SIZES).expect("ico");
        assert_eq!(&ico[..6], &[0, 0, 1, 0, 6, 0]);
        assert_eq!(ico[6], 16);
        let offset = u32::from_le_bytes([ico[18], ico[19], ico[20], ico[21]]) as usize;
        assert_eq!(&ico[offset..offset + 4], b"\x89PNG");
        assert_eq!(ico[6 + 5 * 16], 0, "the 256 px entry is stored as 0");
    }

    /// The committed images match the generator: `assets/geng-fi.ico`,
    /// `assets/logo.png` and `assets/banner.png`. Set `GENGFI_WRITE_ICO=1` to
    /// (re)write them.
    #[test]
    fn ico_asset_is_current() {
        let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let files = [
            ("geng-fi.ico", ico_bytes(&ICO_SIZES).expect("ico")),
            ("logo.png", png(&rasterize(512), 512, 512).expect("logo")),
            ("banner.png", png(&banner(1280, 420), 1280, 420).expect("banner")),
        ];
        let write = std::env::var_os("GENGFI_WRITE_ICO").is_some();
        for (name, bytes) in files {
            let path = assets.join(name);
            if write {
                std::fs::write(&path, &bytes).expect("write asset");
            }
            let on_disk = std::fs::read(&path).unwrap_or_default();
            assert!(on_disk == bytes, "assets/{name} is stale: run the test with GENGFI_WRITE_ICO=1");
        }
    }
}
