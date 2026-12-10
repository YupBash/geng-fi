//! Tiny anti-aliased software rasteriser over a premultiplied BGRA buffer (the
//! native layout of a 32-bpp top-down DIB used by `UpdateLayeredWindow`).
//! Shapes are evaluated as signed distance fields at pixel centres.

use super::Artwork;

/// Straight-alpha color.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub(crate) const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub(crate) fn rgb(c: [u8; 3], a: u8) -> Self {
        Self { r: c[0], g: c[1], b: c[2], a }
    }

    /// Same color with alpha multiplied by `f` (0..=1).
    pub(crate) fn fade(self, f: f32) -> Self {
        Self { a: (f32::from(self.a) * f.clamp(0.0, 1.0)).round() as u8, ..self }
    }
}

/// Axis-aligned rectangle in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub(crate) const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && py >= self.y && px < self.x + self.w && py < self.y + self.h
    }
    pub(crate) fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
    pub(crate) fn inset(&self, d: f32) -> Rect {
        Rect::new(self.x + d, self.y + d, (self.w - 2.0 * d).max(0.0), (self.h - 2.0 * d).max(0.0))
    }
}

/// Mutable view over a premultiplied BGRA pixel buffer.
pub(crate) struct Pixmap<'a> {
    pub w: usize,
    pub h: usize,
    pub px: &'a mut [u8],
}

impl Pixmap<'_> {
    /// Blends `color` with `coverage` (0..=1) into pixel (x, y).
    #[inline]
    pub(crate) fn blend(&mut self, x: usize, y: usize, color: Rgba, coverage: f32) {
        if coverage <= 0.0 || x >= self.w || y >= self.h {
            return;
        }
        let sa = f32::from(color.a) / 255.0 * coverage.min(1.0);
        let i = (y * self.w + x) * 4;
        let Some(p) = self.px.get_mut(i..i + 4) else { return };
        let inv = 1.0 - sa;
        let mix = |src: u8, dst: u8| (f32::from(src) * sa + f32::from(dst) * inv).round().min(255.0) as u8;
        p[0] = mix(color.b, p[0]);
        p[1] = mix(color.g, p[1]);
        p[2] = mix(color.r, p[2]);
        p[3] = (255.0 * sa + f32::from(p[3]) * inv).round().min(255.0) as u8;
    }

    /// Calls `coverage(x, y)` for every pixel centre of `bounds` and blends.
    pub(crate) fn fill(&mut self, bounds: Rect, color: Rgba, coverage: impl Fn(f32, f32) -> f32) {
        let x0 = bounds.x.floor().max(0.0) as usize;
        let y0 = bounds.y.floor().max(0.0) as usize;
        let x1 = ((bounds.x + bounds.w).ceil().max(0.0) as usize).min(self.w);
        let y1 = ((bounds.y + bounds.h).ceil().max(0.0) as usize).min(self.h);
        for y in y0..y1 {
            for x in x0..x1 {
                let c = coverage(x as f32 + 0.5, y as f32 + 0.5);
                self.blend(x, y, color, c);
            }
        }
    }

    pub(crate) fn fill_rounded_rect(&mut self, r: Rect, radius: f32, color: Rgba) {
        self.fill(r.inset(-1.0), color, |x, y| sdf_coverage(rounded_rect_sdf(x, y, r, radius)));
    }

    /// Stroke of `width` pixels drawn inside `r`.
    pub(crate) fn stroke_rounded_rect(&mut self, r: Rect, radius: f32, width: f32, color: Rgba) {
        let inner = r.inset(width);
        let inner_radius = (radius - width).max(0.0);
        self.fill(r.inset(-1.0), color, |x, y| {
            let outer = sdf_coverage(rounded_rect_sdf(x, y, r, radius));
            let inner = sdf_coverage(rounded_rect_sdf(x, y, inner, inner_radius));
            (outer - inner).max(0.0)
        });
    }

    pub(crate) fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, color: Rgba) {
        let b = Rect::new(cx - radius - 1.0, cy - radius - 1.0, 2.0 * radius + 2.0, 2.0 * radius + 2.0);
        self.fill(b, color, |x, y| sdf_coverage(((x - cx).powi(2) + (y - cy).powi(2)).sqrt() - radius));
    }

    /// Convex polygon (any winding).
    pub(crate) fn fill_convex(&mut self, pts: &[(f32, f32)], color: Rgba) {
        if pts.len() < 3 {
            return;
        }
        self.fill(bounds_of(pts), color, |x, y| sdf_coverage(convex_sdf(x, y, pts)));
    }

    /// Heart centred on (cx, cy), `size` = full width.
    pub(crate) fn fill_heart(&mut self, cx: f32, cy: f32, size: f32, color: Rgba) {
        let r = size * 0.27;
        let (lx, rx, ty) = (cx - size * 0.22, cx + size * 0.22, cy - size * 0.12);
        let tri = [(cx - size * 0.47, cy - size * 0.04), (cx + size * 0.47, cy - size * 0.04), (cx, cy + size * 0.42)];
        let b = Rect::new(cx - size / 2.0 - 1.0, cy - size / 2.0 - 1.0, size + 2.0, size + 2.0);
        self.fill(b, color, |x, y| {
            let c1 = ((x - lx).powi(2) + (y - ty).powi(2)).sqrt() - r;
            let c2 = ((x - rx).powi(2) + (y - ty).powi(2)).sqrt() - r;
            let t = convex_sdf(x, y, &tri);
            sdf_coverage(c1.min(c2).min(t))
        });
    }

    /// Heart outline (stroke `width`).
    pub(crate) fn stroke_heart(&mut self, cx: f32, cy: f32, size: f32, width: f32, color: Rgba) {
        let r = size * 0.27;
        let (lx, rx, ty) = (cx - size * 0.22, cx + size * 0.22, cy - size * 0.12);
        let tri = [(cx - size * 0.47, cy - size * 0.04), (cx + size * 0.47, cy - size * 0.04), (cx, cy + size * 0.42)];
        let b = Rect::new(cx - size / 2.0 - 1.0, cy - size / 2.0 - 1.0, size + 2.0, size + 2.0);
        self.fill(b, color, |x, y| {
            let c1 = ((x - lx).powi(2) + (y - ty).powi(2)).sqrt() - r;
            let c2 = ((x - rx).powi(2) + (y - ty).powi(2)).sqrt() - r;
            let d = c1.min(c2).min(convex_sdf(x, y, &tri));
            (sdf_coverage(d) - sdf_coverage(d + width)).max(0.0)
        });
    }

    /// Draws `art` scaled to cover `dst` (centre crop), clipped to a rounded rect.
    pub(crate) fn draw_artwork(&mut self, art: &Artwork, dst: Rect, radius: f32) {
        if art.width == 0 || art.height == 0 || dst.w < 1.0 || dst.h < 1.0 {
            return;
        }
        let (aw, ah) = (art.width as f32, art.height as f32);
        // Cover: crop the longer side.
        let scale = (dst.w / aw).max(dst.h / ah);
        let (sw, sh) = (dst.w / scale, dst.h / scale);
        let (sx0, sy0) = ((aw - sw) / 2.0, (ah - sh) / 2.0);
        let x0 = dst.x.floor().max(0.0) as usize;
        let y0 = dst.y.floor().max(0.0) as usize;
        let x1 = ((dst.x + dst.w).ceil() as usize).min(self.w);
        let y1 = ((dst.y + dst.h).ceil() as usize).min(self.h);
        for y in y0..y1 {
            for x in x0..x1 {
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                let cov = sdf_coverage(rounded_rect_sdf(fx, fy, dst, radius));
                if cov <= 0.0 {
                    continue;
                }
                let u = sx0 + (fx - dst.x) / scale - 0.5;
                let v = sy0 + (fy - dst.y) / scale - 0.5;
                let c = sample_bilinear(art, u, v);
                self.blend(x, y, c, cov);
            }
        }
    }
}

fn bounds_of(pts: &[(f32, f32)]) -> Rect {
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for &(x, y) in pts {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x);
        y1 = y1.max(y);
    }
    Rect::new(x0 - 1.0, y0 - 1.0, x1 - x0 + 2.0, y1 - y0 + 2.0)
}

/// Coverage of a pixel for a signed distance (negative = inside).
#[inline]
fn sdf_coverage(d: f32) -> f32 {
    (0.5 - d).clamp(0.0, 1.0)
}

fn rounded_rect_sdf(x: f32, y: f32, r: Rect, radius: f32) -> f32 {
    let radius = radius.min(r.w / 2.0).min(r.h / 2.0).max(0.0);
    let (cx, cy) = r.center();
    let qx = (x - cx).abs() - r.w / 2.0 + radius;
    let qy = (y - cy).abs() - r.h / 2.0 + radius;
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    outside + qx.max(qy).min(0.0) - radius
}

/// Signed distance approximation for a convex polygon (exact near edges).
fn convex_sdf(x: f32, y: f32, pts: &[(f32, f32)]) -> f32 {
    let n = pts.len();
    let mut area = 0.0;
    for i in 0..n {
        let (a, b) = (pts[i], pts[(i + 1) % n]);
        area += a.0 * b.1 - b.0 * a.1;
    }
    let sign = if area >= 0.0 { 1.0 } else { -1.0 };
    let mut d = f32::MIN;
    for i in 0..n {
        let (a, b) = (pts[i], pts[(i + 1) % n]);
        let (ex, ey) = (b.0 - a.0, b.1 - a.1);
        let len = (ex * ex + ey * ey).sqrt();
        if len == 0.0 {
            continue;
        }
        // Outward normal for counter-clockwise (in y-down space: area > 0 is clockwise visually).
        let (nx, ny) = (ey / len * sign, -ex / len * sign);
        d = d.max((x - a.0) * nx + (y - a.1) * ny);
    }
    d
}

fn sample_bilinear(art: &Artwork, u: f32, v: f32) -> Rgba {
    let (w, h) = (art.width as i64, art.height as i64);
    let (x0, y0) = (u.floor() as i64, v.floor() as i64);
    let (fx, fy) = (u - u.floor(), v - v.floor());
    let px = |x: i64, y: i64| -> [f32; 4] {
        let (x, y) = (x.clamp(0, w - 1) as usize, y.clamp(0, h - 1) as usize);
        let i = (y * art.width as usize + x) * 4;
        match art.rgba.get(i..i + 4) {
            Some(p) => {
                let a = f32::from(p[3]) / 255.0;
                // Premultiply before filtering to avoid dark fringes.
                [f32::from(p[0]) * a, f32::from(p[1]) * a, f32::from(p[2]) * a, f32::from(p[3])]
            }
            None => [0.0; 4],
        }
    };
    let (a, b, c, d) = (px(x0, y0), px(x0 + 1, y0), px(x0, y0 + 1), px(x0 + 1, y0 + 1));
    let mut out = [0.0f32; 4];
    for k in 0..4 {
        let top = a[k] + (b[k] - a[k]) * fx;
        let bottom = c[k] + (d[k] - c[k]) * fx;
        out[k] = top + (bottom - top) * fy;
    }
    let alpha = out[3];
    let un = |v: f32| if alpha > 0.0 { (v * 255.0 / alpha).round().clamp(0.0, 255.0) as u8 } else { 0 };
    Rgba::new(un(out[0]), un(out[1]), un(out[2]), alpha.round().clamp(0.0, 255.0) as u8)
}

/// Converts premultiplied BGRA to straight RGBA in place.
pub(crate) fn bgra_premul_to_rgba(buf: &mut [u8]) {
    for p in buf.as_chunks_mut::<4>().0 {
        let a = u16::from(p[3]);
        let un = |c: u8| (u16::from(c) * 255 + a / 2).checked_div(a).map_or(0, |v| v.min(255) as u8);
        let (b, g, r) = (p[0], p[1], p[2]);
        p[0] = un(r);
        p[1] = un(g);
        p[2] = un(b);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(buf: &[u8], w: usize, x: usize, y: usize) -> [u8; 4] {
        let i = (y * w + x) * 4;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    }

    #[test]
    fn rounded_rect_has_transparent_corners_and_solid_centre() {
        let (w, h) = (40, 20);
        let mut buf = vec![0u8; w * h * 4];
        let mut pix = Pixmap { w, h, px: &mut buf };
        pix.fill_rounded_rect(Rect::new(0.0, 0.0, 40.0, 20.0), 8.0, Rgba::new(255, 0, 0, 255));
        assert_eq!(pixel(&buf, w, 0, 0)[3], 0);
        assert_eq!(pixel(&buf, w, 20, 10), [0, 0, 255, 255]); // BGRA
        bgra_premul_to_rgba(&mut buf);
        assert_eq!(pixel(&buf, w, 20, 10), [255, 0, 0, 255]);
    }

    #[test]
    fn convex_winding_does_not_matter() {
        for pts in [[(2.0, 2.0), (18.0, 10.0), (2.0, 18.0)], [(2.0, 18.0), (18.0, 10.0), (2.0, 2.0)]] {
            let mut buf = vec![0u8; 20 * 20 * 4];
            let mut pix = Pixmap { w: 20, h: 20, px: &mut buf };
            pix.fill_convex(&pts, Rgba::new(255, 255, 255, 255));
            assert_eq!(pixel(&buf, 20, 6, 10)[3], 255);
            assert_eq!(pixel(&buf, 20, 19, 1)[3], 0);
        }
    }

    #[test]
    fn half_alpha_blend_is_premultiplied() {
        let mut buf = vec![0u8; 4];
        let mut pix = Pixmap { w: 1, h: 1, px: &mut buf };
        pix.blend(0, 0, Rgba::new(200, 100, 50, 128), 1.0);
        let a = buf[3];
        assert!((127..=129).contains(&a));
        assert!(buf[2] <= a && buf[1] <= a && buf[0] <= a);
    }
}
