//! The Geng-fi mascot: an original, friendly-mischievous violet ghost blob
//! with three soft spikes, two stubby arms, narrow glowing eyes and a wide
//! grin, holding an eighth note.
//!
//! The shape is a union of a few convex primitives in a unit square, so the
//! same geometry is painted with epaint (sidebar, connect screen, mini mode)
//! and rasterized to RGBA (window icon, `assets/geng-fi.ico`). It stays
//! simple on purpose: it must read at 16-32 px.

use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};

/// Body color of the mascot (the "Ghost" violet).
pub const BODY: Color32 = Color32::from_rgb(0xA7, 0x8B, 0xFA);
/// The slightly darker side of the body (tail scallops and arms).
pub const BODY_SHADE: Color32 = Color32::from_rgb(0x8E, 0x6C, 0xF0);
/// Narrow glowing eyes.
pub const EYE: Color32 = Color32::from_rgb(0xF7, 0xF3, 0xFF);
/// The grin.
pub const MOUTH: Color32 = Color32::from_rgb(0x1E, 0x14, 0x33);
/// The music note it holds.
pub const NOTE: Color32 = Color32::from_rgb(0xF2, 0xF2, 0xF2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Body,
    Shade,
    Eye,
    Mouth,
    Note,
}

impl Part {
    fn color(self) -> Color32 {
        match self {
            Part::Body => BODY,
            Part::Shade => BODY_SHADE,
            Part::Eye => EYE,
            Part::Mouth => MOUTH,
            Part::Note => NOTE,
        }
    }
}

/// Convex primitives in unit coordinates (x right, y down).
#[derive(Clone, Copy, Debug)]
enum Prim {
    Circle {
        c: [f32; 2],
        r: f32,
    },
    Ellipse {
        c: [f32; 2],
        rx: f32,
        ry: f32,
    },
    /// Convex polygon, any winding.
    Poly(&'static [[f32; 2]]),
    /// Segment with round caps.
    Capsule {
        a: [f32; 2],
        b: [f32; 2],
        r: f32,
    },
    /// Circular arc stroke `w` wide, angles in radians (y down).
    Arc {
        c: [f32; 2],
        r: f32,
        a0: f32,
        a1: f32,
        w: f32,
    },
}

/// Painting order: later parts cover earlier ones.
const PRIMS: &[(Part, Prim)] = &[
    // Stubby arms (behind the body).
    (Part::Shade, Prim::Capsule { a: [0.20, 0.60], b: [0.07, 0.52], r: 0.058 }),
    (Part::Shade, Prim::Capsule { a: [0.68, 0.58], b: [0.81, 0.47], r: 0.058 }),
    // Scalloped tail.
    (Part::Shade, Prim::Circle { c: [0.24, 0.80], r: 0.10 }),
    (Part::Shade, Prim::Circle { c: [0.44, 0.80], r: 0.10 }),
    (Part::Shade, Prim::Circle { c: [0.64, 0.80], r: 0.10 }),
    // Three soft spikes on top.
    (Part::Body, Prim::Poly(&[[0.44, 0.04], [0.52, 0.18], [0.36, 0.18]])),
    (Part::Body, Prim::Poly(&[[0.21, 0.10], [0.31, 0.18], [0.20, 0.28]])),
    (Part::Body, Prim::Poly(&[[0.67, 0.10], [0.68, 0.28], [0.57, 0.18]])),
    // Round head and body.
    (Part::Body, Prim::Circle { c: [0.44, 0.44], r: 0.30 }),
    (Part::Body, Prim::Poly(&[[0.14, 0.44], [0.74, 0.44], [0.74, 0.80], [0.14, 0.80]])),
    // Narrow slanted eyes (inner ends lower: mischievous).
    (Part::Eye, Prim::Poly(&[[0.26, 0.355], [0.41, 0.40], [0.40, 0.445], [0.28, 0.41]])),
    (Part::Eye, Prim::Poly(&[[0.62, 0.355], [0.60, 0.41], [0.48, 0.445], [0.47, 0.40]])),
    // Wide grin.
    (Part::Mouth, Prim::Arc { c: [0.44, 0.47], r: 0.165, a0: 0.42, a1: 2.72, w: 0.045 }),
    // The eighth note held up by the right arm.
    (Part::Note, Prim::Ellipse { c: [0.855, 0.43], rx: 0.068, ry: 0.05 }),
    (Part::Note, Prim::Capsule { a: [0.912, 0.42], b: [0.912, 0.10], r: 0.02 }),
    (Part::Note, Prim::Capsule { a: [0.912, 0.10], b: [0.975, 0.21], r: 0.022 }),
];

fn arc_point(c: [f32; 2], r: f32, a: f32) -> [f32; 2] {
    [c[0] + r * a.cos(), c[1] + r * a.sin()]
}

fn dist_segment(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let (abx, aby) = (b[0] - a[0], b[1] - a[1]);
    let (apx, apy) = (p[0] - a[0], p[1] - a[1]);
    let len2 = (abx * abx + aby * aby).max(1e-9);
    let t = ((apx * abx + apy * aby) / len2).clamp(0.0, 1.0);
    let (dx, dy) = (apx - abx * t, apy - aby * t);
    (dx * dx + dy * dy).sqrt()
}

impl Prim {
    fn contains(&self, p: [f32; 2]) -> bool {
        match *self {
            Prim::Circle { c, r } => (p[0] - c[0]).powi(2) + (p[1] - c[1]).powi(2) <= r * r,
            Prim::Ellipse { c, rx, ry } => ((p[0] - c[0]) / rx).powi(2) + ((p[1] - c[1]) / ry).powi(2) <= 1.0,
            Prim::Poly(pts) => {
                let mut sign = 0.0f32;
                for i in 0..pts.len() {
                    let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
                    let cross = (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
                    if cross != 0.0 {
                        if sign != 0.0 && cross.signum() != sign {
                            return false;
                        }
                        sign = cross.signum();
                    }
                }
                true
            }
            Prim::Capsule { a, b, r } => dist_segment(p, a, b) <= r,
            Prim::Arc { c, r, a0, a1, w } => {
                let (dx, dy) = (p[0] - c[0], p[1] - c[1]);
                let angle = dy.atan2(dx);
                let on_ring = ((dx * dx + dy * dy).sqrt() - r).abs() <= w / 2.0;
                let caps = [a0, a1].iter().any(|&a| {
                    let e = arc_point(c, r, a);
                    (p[0] - e[0]).powi(2) + (p[1] - e[1]).powi(2) <= (w / 2.0).powi(2)
                });
                (on_ring && (a0..=a1).contains(&angle)) || caps
            }
        }
    }

    fn paint(&self, painter: &Painter, map: &impl Fn([f32; 2]) -> Pos2, scale: f32, color: Color32) {
        match *self {
            Prim::Circle { c, r } => {
                painter.circle_filled(map(c), r * scale, color);
            }
            Prim::Ellipse { c, rx, ry } => {
                let pts = (0..24)
                    .map(|i| {
                        let a = i as f32 / 24.0 * std::f32::consts::TAU;
                        map([c[0] + rx * a.cos(), c[1] + ry * a.sin()])
                    })
                    .collect();
                painter.add(Shape::convex_polygon(pts, color, Stroke::NONE));
            }
            Prim::Poly(pts) => {
                painter.add(Shape::convex_polygon(pts.iter().map(|p| map(*p)).collect(), color, Stroke::NONE));
            }
            Prim::Capsule { a, b, r } => {
                painter.line_segment([map(a), map(b)], Stroke::new(2.0 * r * scale, color));
                painter.circle_filled(map(a), r * scale, color);
                painter.circle_filled(map(b), r * scale, color);
            }
            Prim::Arc { c, r, a0, a1, w } => {
                let n = 16;
                let pts: Vec<Pos2> =
                    (0..=n).map(|i| map(arc_point(c, r, a0 + (a1 - a0) * i as f32 / n as f32))).collect();
                painter.add(Shape::line(pts, Stroke::new(w * scale, color)));
                for a in [a0, a1] {
                    painter.circle_filled(map(arc_point(c, r, a)), w * scale / 2.0, color);
                }
            }
        }
    }
}

/// The largest square centered in `rect`.
fn square(rect: Rect) -> Rect {
    let s = rect.width().min(rect.height());
    Rect::from_center_size(rect.center(), vec2(s, s))
}

/// Paints the mascot as vector shapes, fitted in `rect`.
pub fn paint(painter: &Painter, rect: Rect) {
    let sq = square(rect);
    let s = sq.width();
    let map = |p: [f32; 2]| pos2(sq.left() + p[0] * s, sq.top() + p[1] * s);
    for (part, prim) in PRIMS {
        prim.paint(painter, &map, s, part.color());
    }
}

/// The part covering unit point `p`, if any (the top-most one).
fn part_at(p: [f32; 2]) -> Option<Part> {
    PRIMS.iter().rev().find(|(_, prim)| prim.contains(p)).map(|(part, _)| *part)
}

/// Rasterizes the mascot to `size`×`size` straight-alpha RGBA (4×4 supersampled).
pub fn rasterize(size: u32) -> Vec<u8> {
    const SS: u32 = 4;
    let n = size.max(1);
    let mut out = vec![0u8; (n * n * 4) as usize];
    // A small margin so the shape never touches the icon edge.
    let (margin, span) = (0.02, 0.96);
    for y in 0..n {
        for x in 0..n {
            let (mut r, mut g, mut b, mut a) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            for sy in 0..SS {
                for sx in 0..SS {
                    let u = (x as f32 + (sx as f32 + 0.5) / SS as f32) / n as f32;
                    let v = (y as f32 + (sy as f32 + 0.5) / SS as f32) / n as f32;
                    let p = [(u - margin) / span, (v - margin) / span];
                    if let Some(part) = part_at(p) {
                        let c = part.color();
                        r += f32::from(c.r());
                        g += f32::from(c.g());
                        b += f32::from(c.b());
                        a += 1.0;
                    }
                }
            }
            if a > 0.0 {
                let i = ((y * n + x) * 4) as usize;
                out[i] = (r / a).round() as u8;
                out[i + 1] = (g / a).round() as u8;
                out[i + 2] = (b / a).round() as u8;
                out[i + 3] = (a / (SS * SS) as f32 * 255.0).round() as u8;
            }
        }
    }
    out
}

/// Encodes a multi-size `.ico` (PNG-compressed entries, Vista+). Test-only:
/// `assets/geng-fi.ico` is (re)generated by the `ico_asset_is_current` test.
#[cfg(test)]
pub fn ico_bytes(sizes: &[u32]) -> Result<Vec<u8>, String> {
    let mut images = Vec::with_capacity(sizes.len());
    for &size in sizes {
        let mut png = Vec::new();
        let encoder = image::codecs::png::PngEncoder::new(&mut png);
        image::ImageEncoder::write_image(encoder, &rasterize(size), size, size, image::ExtendedColorType::Rgba8)
            .map_err(|e| e.to_string())?;
        images.push((size, png));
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

    fn alpha_at(rgba: &[u8], n: u32, x: u32, y: u32) -> u8 {
        rgba[((y * n + x) * 4 + 3) as usize]
    }

    #[test]
    fn rasterization_is_not_empty_at_every_icon_size() {
        for size in ICO_SIZES {
            let rgba = rasterize(size);
            assert_eq!(rgba.len(), (size * size * 4) as usize);
            let opaque = rgba.chunks(4).filter(|p| p[3] > 128).count();
            let total = (size * size) as usize;
            assert!(opaque * 4 > total, "{size}px: the ghost covers over a quarter of the icon ({opaque}/{total})");
            assert_eq!(alpha_at(&rgba, size, 0, size - 1), 0, "{size}px: corners stay transparent");
        }
    }

    #[test]
    fn parts_land_where_expected() {
        let n = 128;
        let rgba = rasterize(n);
        let px = |u: f32, v: f32| {
            let (x, y) = (((u * 0.96 + 0.02) * n as f32) as u32, ((v * 0.96 + 0.02) * n as f32) as u32);
            let i = ((y * n + x) * 4) as usize;
            [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
        };
        assert_eq!(px(0.44, 0.30), [BODY.r(), BODY.g(), BODY.b(), 255], "body");
        assert_eq!(px(0.34, 0.40)[..3], [EYE.r(), EYE.g(), EYE.b()], "left eye glows");
        assert_eq!(px(0.44, 0.635)[..3], [MOUTH.r(), MOUTH.g(), MOUTH.b()], "grin");
        assert_eq!(px(0.912, 0.25)[..3], [NOTE.r(), NOTE.g(), NOTE.b()], "note stem");
        assert_eq!(px(0.44, 0.02)[3], 0, "above the center spike");
    }

    #[test]
    fn ico_container() {
        let ico = ico_bytes(&ICO_SIZES).expect("ico");
        assert_eq!(&ico[..6], &[0, 0, 1, 0, 6, 0]);
        // First entry: 16 px, PNG payload.
        assert_eq!(ico[6], 16);
        let offset = u32::from_le_bytes([ico[18], ico[19], ico[20], ico[21]]) as usize;
        assert_eq!(&ico[offset..offset + 4], b"\x89PNG");
        // The 256 px entry is stored as 0.
        assert_eq!(ico[6 + 5 * 16], 0);
    }

    /// The committed `assets/geng-fi.ico` matches the generator. Set
    /// `GENGFI_WRITE_ICO=1` to (re)write it.
    #[test]
    fn ico_asset_is_current() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/geng-fi.ico");
        let bytes = ico_bytes(&ICO_SIZES).expect("ico");
        if std::env::var_os("GENGFI_WRITE_ICO").is_some() {
            std::fs::create_dir_all(path.parent().expect("dir")).expect("mkdir");
            std::fs::write(&path, &bytes).expect("write ico");
        }
        let on_disk = std::fs::read(&path).expect("assets/geng-fi.ico exists (run with GENGFI_WRITE_ICO=1)");
        assert_eq!(on_disk, bytes, "assets/geng-fi.ico is stale: run the test with GENGFI_WRITE_ICO=1");
    }
}
