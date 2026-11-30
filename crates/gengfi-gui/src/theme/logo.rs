//! The Geng-fi logo: two glowing violet eyes and a wide grin in the dark, with
//! smoky wisps trailing from the eyes. An original drawing, defined here as
//! signed distance fields and rasterized (supersampled) for the app logo, the
//! window icon, `assets/geng-fi.ico` and the README images.

type Rgb = [f32; 3];

fn hex(h: u32) -> Rgb {
    [((h >> 16) & 255) as f32 / 255.0, ((h >> 8) & 255) as f32 / 255.0, (h & 255) as f32 / 255.0]
}

fn lerp(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

fn len(x: f32, y: f32) -> f32 {
    (x * x + y * y).sqrt()
}

/// Left eye placement (the right eye is mirrored): center, half-width,
/// half-height and tilt (the inner corner lower, for a mischievous look).
const EYE_C: (f32, f32) = (-0.150, -0.050);
const EYE_W: f32 = 0.112;
const EYE_H: f32 = 0.052;
const EYE_ROT: f32 = 0.32;

/// Distance to the eye (negative inside) and the point in eye coordinates.
fn eye(u: f32, v: f32) -> (f32, f32, f32) {
    let u = -u.abs();
    let (dx, dy) = (u - EYE_C.0, v - EYE_C.1);
    let (s, c) = EYE_ROT.sin_cos();
    let x = dx * c + dy * s;
    let y = -dx * s + dy * c;
    // A lens (two circles), its top cut by a brow that drops toward the nose.
    let r = (EYE_H + EYE_W * EYE_W / EYE_H) / 2.0;
    let k = (EYE_W * EYE_W / EYE_H - EYE_H) / 2.0;
    let lens = (len(x, y - k) - r).max(len(x, y + k) - r);
    let brow = -0.30 * EYE_H + 0.42 * x;
    (lens.max(brow - y), x, y)
}

/// The grin: a crescent between two circles (center x, center y, radius).
const GRIN_OUTER: (f32, f32, f32) = (0.0, -0.035, 0.265);
const GRIN_INNER: (f32, f32, f32) = (0.0, -0.125, 0.292);

fn grin(u: f32, v: f32) -> f32 {
    let a = len(u - GRIN_OUTER.0, v - GRIN_OUTER.1) - GRIN_OUTER.2;
    let b = GRIN_INNER.2 - len(u - GRIN_INNER.0, v - GRIN_INNER.1);
    a.max(b)
}

/// Smoke trailing from the outer eye corners (0..1).
fn wisps(u: f32, v: f32) -> f32 {
    let t = (-0.255 + u.abs()) / 0.24;
    if !(0.0..=1.0).contains(&t) {
        return 0.0;
    }
    let mut acc: f32 = 0.0;
    for (off, amp, freq, phase, width) in
        [(0.0f32, 0.020f32, 9.0f32, 0.3f32, 0.011f32), (0.028, 0.014, 12.0, 1.9, 0.007), (-0.030, 0.017, 7.5, 3.4, 0.008)]
    {
        let center = -0.085 - 0.10 * t + off * t + amp * (t * freq + phase).sin() * t.sqrt();
        let d = (v - center) / (width * (1.0 - t) + 0.0025);
        acc += (1.0 - t).powf(1.6) * (-d * d).exp();
    }
    acc.min(1.0)
}

/// Color of the face at (u, v) in [-0.5, 0.5]² (y down), drawn over `base`.
/// Glows add light; the eyes and the grin are opaque.
fn face(u: f32, v: f32, base: Rgb) -> Rgb {
    let mut rgb = base;
    let mut add = |col: Rgb, k: f32| {
        for i in 0..3 {
            rgb[i] = (rgb[i] + col[i] * k).min(1.0);
        }
    };
    let (ed, ex, ey) = eye(u, v);
    let out = ed.max(0.0);
    add(hex(0xD946EF), ((-out / 0.040).exp() * 0.75 + (-out / 0.11).exp() * 0.25) * 0.85);
    add(hex(0xE879F9), wisps(u, v) * 0.85);
    let gd = grin(u, v);
    // The crescent lies below y = 0.003 (where its two circles meet): without
    // that bound the glow would follow the outer circle all around the head.
    let glow_d = gd.max(0.003 - v).max(0.0);
    add(hex(0xC4B5FD), (-glow_d / 0.028).exp() * 0.28);
    if ed <= 0.0 {
        let t = (ex / EYE_W).abs();
        let mut col = lerp(hex(0xFFE8F7), hex(0xF472B6), t * 1.4);
        col = lerp(col, hex(0xA855F7), (t - 0.55) * 2.2);
        // Slit pupil near the inner corner.
        let (px, py) = (ex - 0.032, ey + 0.006);
        if (px / 0.010).powi(2) + (py / 0.030).powi(2) <= 1.0 {
            col = hex(0x16081F);
        }
        return col;
    }
    if gd <= 0.0 {
        let mut col = lerp(hex(0xFBF8FF), hex(0xD9CCF7), (v - 0.03) / 0.21);
        let pitch = 0.047;
        let k = (u / pitch).round();
        if u.abs() < 0.0035 || (k != 0.0 && k.abs() <= 5.0 && (u - k * pitch).abs() < 0.0045) {
            col = hex(0x2B1745);
        }
        return col;
    }
    rgb
}

/// Is (u, v) inside the rounded square of the icon? And its background color.
fn icon_background(u: f32, v: f32) -> Option<Rgb> {
    let r = 0.20;
    let (qx, qy) = ((u.abs() - (0.5 - r)).max(0.0), (v.abs() - (0.5 - r)).max(0.0));
    (u.abs() <= 0.5 && v.abs() <= 0.5 && len(qx, qy) <= r)
        .then(|| lerp(hex(0x1E0C33), hex(0x050309), len(u, v + 0.04) / 0.72))
}

/// Rasterizes the logo (face on its rounded dark square) to `size`×`size`
/// straight-alpha RGBA, 4×4 supersampled.
pub fn rasterize(size: u32) -> Vec<u8> {
    const SS: u32 = 4;
    let n = size.max(1);
    let mut out = vec![0u8; (n * n * 4) as usize];
    for y in 0..n {
        for x in 0..n {
            let (mut acc, mut covered) = ([0.0f32; 3], 0.0f32);
            for sy in 0..SS {
                for sx in 0..SS {
                    let u = (x as f32 + (sx as f32 + 0.5) / SS as f32) / n as f32 - 0.5;
                    let v = (y as f32 + (sy as f32 + 0.5) / SS as f32) / n as f32 - 0.5;
                    if let Some(bg) = icon_background(u, v) {
                        let c = face(u, v, bg);
                        for i in 0..3 {
                            acc[i] += c[i];
                        }
                        covered += 1.0;
                    }
                }
            }
            if covered > 0.0 {
                let i = ((y * n + x) * 4) as usize;
                for c in 0..3 {
                    out[i + c] = (acc[c] / covered * 255.0).round() as u8;
                }
                out[i + 3] = (covered / (SS * SS) as f32 * 255.0).round() as u8;
            }
        }
    }
    out
}

/// README banner background (`width`×`height` RGBA): a dark violet gradient
/// with the face on the left. The README puts the title under it.
#[cfg(test)]
pub fn banner(width: u32, height: u32) -> Vec<u8> {
    const SS: u32 = 3;
    let (fx, fy, fs) = (235.0f32, 212.0f32, 430.0f32);
    let mut out = vec![0u8; (width * height * 4) as usize];
    for py in 0..height {
        for px in 0..width {
            let mut acc = [0.0f32; 3];
            for sy in 0..SS {
                for sx in 0..SS {
                    let x = px as f32 + (sx as f32 + 0.5) / SS as f32;
                    let y = py as f32 + (sy as f32 + 0.5) / SS as f32;
                    let t = (x / width as f32) * 0.7 + (y / height as f32) * 0.3;
                    let base = lerp(lerp(hex(0x07050C), hex(0x150C27), t * 1.6), hex(0x22123E), (t - 0.62) * 2.6);
                    let c = face((x - fx) / fs, (y - fy) / fs, base);
                    for i in 0..3 {
                        acc[i] += c[i];
                    }
                }
            }
            let i = ((py * width + px) * 4) as usize;
            for c in 0..3 {
                out[i + c] = (acc[c] / (SS * SS) as f32 * 255.0).round() as u8;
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
    fn icons_have_rounded_corners_and_a_face() {
        for size in ICO_SIZES {
            let rgba = rasterize(size);
            assert_eq!(rgba.len(), (size * size * 4) as usize);
            assert_eq!(pixel(&rgba, size, 0, 0)[3], 0, "{size}px: rounded corner");
            assert_eq!(pixel(&rgba, size, size / 2, size / 8)[3], 255, "{size}px: opaque square");
        }
        let n = 256;
        let rgba = rasterize(n);
        let at = |u: f32, v: f32| pixel(&rgba, n, ((u + 0.5) * n as f32) as u32, ((v + 0.5) * n as f32) as u32);
        let tooth = at(0.023, 0.20);
        assert!(tooth[..3].iter().all(|&c| c > 200), "the grin is light: {tooth:?}");
        let eye = at(-0.15, -0.045);
        assert!(eye[0] > 200 && eye[2] > 150, "the eyes glow pink-violet: {eye:?}");
        let dark = at(0.0, -0.32);
        assert!(dark[..3].iter().all(|&c| c < 90), "the forehead stays dark: {dark:?}");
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
