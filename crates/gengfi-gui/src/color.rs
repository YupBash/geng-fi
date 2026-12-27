//! Color math: WCAG contrast, HSL adjustments, interpolation and the
//! artwork accent extraction (run on the artwork decoding threads).

use egui::Color32;

/// Side of the downscaled image the accent is extracted from.
pub const ACCENT_SAMPLE: u32 = 32;
const HUE_BINS: usize = 24;
/// Below this share of "vivid" weight the artwork counts as greyscale.
const MIN_VIVID_SHARE: f32 = 0.015;

fn to_linear(c: u8) -> f32 {
    let c = f32::from(c) / 255.0;
    if c <= 0.040_45 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// WCAG relative luminance of an opaque sRGB color.
pub fn luminance(c: Color32) -> f32 {
    0.2126 * to_linear(c.r()) + 0.7152 * to_linear(c.g()) + 0.0722 * to_linear(c.b())
}

/// WCAG contrast ratio between two opaque colors (1..=21).
pub fn contrast(a: Color32, b: Color32) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Hue (0..1), saturation and lightness (0..1) of an sRGB color.
pub fn to_hsl(c: Color32) -> (f32, f32, f32) {
    let (r, g, b) = (f32::from(c.r()) / 255.0, f32::from(c.g()) / 255.0, f32::from(c.b()) / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let d = max - min;
    if d <= f32::EPSILON {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs()).max(f32::EPSILON);
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0, s.min(1.0), l)
}

/// Opaque sRGB color from hue, saturation and lightness (all 0..1).
pub fn from_hsl(h: f32, s: f32, l: f32) -> Color32 {
    let (s, l) = (s.clamp(0.0, 1.0), l.clamp(0.0, 1.0));
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = h.rem_euclid(1.0) * 6.0;
    let x = c * (1.0 - (hp.rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    let byte = |v: f32| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgb(byte(r), byte(g), byte(b))
}

/// Raises the lightness by `amount` (0..1).
pub fn lighten(c: Color32, amount: f32) -> Color32 {
    let (h, s, l) = to_hsl(c);
    from_hsl(h, s, (l + amount).min(1.0))
}

/// A page color made from a cover's: its hue, held back enough for texts to
/// stay readable on it. `bg` is the page without it.
pub fn cover_tint(cover: Color32, bg: Color32) -> Color32 {
    let (h, s, _) = to_hsl(cover);
    let light = luminance(bg) > 0.4;
    // A grey cover has no hue to give.
    let s = if s < 0.08 { 0.0 } else { (s * 0.55).clamp(0.2, 0.42) };
    let mut l = if light { 0.88 } else { 0.13 };
    let mut c = from_hsl(h, s, l);
    // Greens and yellows are brighter than reds and blues of the same lightness.
    while !light && luminance(c) > 0.0135 {
        l -= 0.005;
        c = from_hsl(h, s, l);
    }
    c
}

/// Linear interpolation in (premultiplied) sRGB space.
pub fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Color32::from_rgba_premultiplied(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()), mix(a.a(), b.a()))
}

/// Raises the lightness of `accent` (keeping hue and saturation) until its
/// contrast on `bg` reaches `min_ratio`; readable colors are returned as is.
/// Dark backgrounds get lighter accents, light ones darker accents.
pub fn ensure_contrast(accent: Color32, bg: Color32, min_ratio: f32) -> Color32 {
    if contrast(accent, bg) >= min_ratio {
        return accent;
    }
    let (h, s, mut l) = to_hsl(accent);
    let mut c = accent;
    // Light backgrounds (the Light theme) need darker accents instead.
    let darken = to_hsl(bg).2 > 0.5;
    while contrast(c, bg) < min_ratio && (if darken { l > 0.05 } else { l < 0.97 }) {
        l = if darken { (l - 0.02).max(0.05) } else { (l + 0.02).min(0.97) };
        c = from_hsl(h, s, l);
    }
    c
}

/// Keeps an extracted accent within a calm saturation band (neon art is
/// toned down, dull art lifted a little) and at most 75 % lightness.
pub fn tame(accent: Color32) -> Color32 {
    let (h, s, l) = to_hsl(accent);
    if s < 0.08 {
        return accent;
    }
    from_hsl(h, s.clamp(0.4, 0.82), l.min(0.75))
}

/// The accent of an artwork sample, ready for a dark background `bg`.
pub fn artwork_accent(rgba: &[u8], bg: Color32, min_ratio: f32) -> Option<Color32> {
    dominant_accent(rgba).map(|c| ensure_contrast(tame(c), bg, min_ratio))
}

/// Dominant vivid color of an RGBA image (`width * height * 4` bytes, already
/// downscaled, e.g. to [`ACCENT_SAMPLE`]²): a hue histogram weighted towards
/// saturated, mid-lightness pixels. `None` for greyscale or near-black art.
pub fn dominant_accent(rgba: &[u8]) -> Option<Color32> {
    #[derive(Clone, Copy, Default)]
    struct Bin {
        weight: f32,
        r: f32,
        g: f32,
        b: f32,
    }
    let mut bins = [Bin::default(); HUE_BINS];
    let mut pixels = 0usize;
    for px in rgba.as_chunks::<4>().0 {
        if px[3] < 128 {
            continue;
        }
        pixels += 1;
        let c = Color32::from_rgb(px[0], px[1], px[2]);
        let (h, s, l) = to_hsl(c);
        if s < 0.22 || !(0.12..=0.9).contains(&l) {
            continue;
        }
        // Prefer saturated pixels around 55 % lightness.
        let mid = (1.0 - (l - 0.55).abs() * 2.2).max(0.0);
        let w = s * s * mid;
        let bin = &mut bins[((h * HUE_BINS as f32) as usize).min(HUE_BINS - 1)];
        bin.weight += w;
        bin.r += w * f32::from(px[0]);
        bin.g += w * f32::from(px[1]);
        bin.b += w * f32::from(px[2]);
    }
    if pixels == 0 {
        return None;
    }
    // Smooth over neighbouring bins so a hue split across a boundary still wins.
    let score = |i: usize| {
        let prev = bins[(i + HUE_BINS - 1) % HUE_BINS].weight;
        let next = bins[(i + 1) % HUE_BINS].weight;
        bins[i].weight + 0.5 * (prev + next)
    };
    let best = (0..HUE_BINS).max_by(|&a, &b| score(a).total_cmp(&score(b)))?;
    let bin = bins[best];
    if bin.weight / (pixels as f32) < MIN_VIVID_SHARE {
        return None;
    }
    let ch = |v: f32| (v / bin.weight).round().clamp(0.0, 255.0) as u8;
    Some(Color32::from_rgb(ch(bin.r), ch(bin.g), ch(bin.b)))
}

/// Size at `t` (0 to 1) of something that pops up: a little too big near the
/// end, then settled.
pub fn pop(t: f32) -> f32 {
    let u = t.clamp(0.0, 1.0) - 1.0;
    1.0 + 2.7 * u * u * u + 1.7 * u * u
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_are_readable_on_the_tint_of_any_cover() {
        use crate::theme::{Palette, ThemeKind, palette::GHOST};
        for kind in [ThemeKind::TrueBlack, ThemeKind::Dark, ThemeKind::Light] {
            let p = Palette::new(kind, GHOST);
            for hue in 0..36 {
                let tint = cover_tint(from_hsl(hue as f32 / 36.0, 0.9, 0.5), p.bg);
                assert!(contrast(p.text, tint) >= 10.0, "{kind:?}, hue {hue}");
                assert!(contrast(p.text_dim, tint) >= 4.5, "{kind:?}, hue {hue}: {}", contrast(p.text_dim, tint));
                assert!(contrast(p.text_faint, tint) >= 3.5, "{kind:?}, hue {hue}: {}", contrast(p.text_faint, tint));
            }
        }
    }

    #[test]
    fn a_pop_starts_from_nothing_overshoots_and_settles() {
        assert!(pop(0.0).abs() < 1e-4 && (pop(1.0) - 1.0).abs() < 1e-4);
        assert!((0..=20).map(|i| pop(i as f32 / 20.0)).fold(0.0, f32::max) > 1.05);
    }

    fn image(pixels: impl Fn(usize) -> [u8; 3]) -> Vec<u8> {
        let n = (ACCENT_SAMPLE * ACCENT_SAMPLE) as usize;
        (0..n)
            .flat_map(|i| {
                let [r, g, b] = pixels(i);
                [r, g, b, 255]
            })
            .collect()
    }

    #[test]
    fn contrast_ratios() {
        assert!((contrast(Color32::WHITE, Color32::BLACK) - 21.0).abs() < 0.01);
        assert!((contrast(Color32::BLACK, Color32::BLACK) - 1.0).abs() < 0.001);
        assert_eq!(contrast(Color32::WHITE, Color32::BLACK), contrast(Color32::BLACK, Color32::WHITE));
    }

    #[test]
    fn hsl_round_trip() {
        for c in [
            Color32::from_rgb(0xE3, 0xA9, 0x48),
            Color32::from_rgb(0x7F, 0xB2, 0xFF),
            Color32::from_rgb(10, 200, 30),
            Color32::from_rgb(128, 128, 128),
        ] {
            let (h, s, l) = to_hsl(c);
            let back = from_hsl(h, s, l);
            for (x, y) in [(c.r(), back.r()), (c.g(), back.g()), (c.b(), back.b())] {
                assert!(x.abs_diff(y) <= 1, "{c:?} -> {back:?}");
            }
        }
    }

    #[test]
    fn contrast_clamp_lightens_dark_accents() {
        let bg = Color32::from_rgb(0x1B, 0x1B, 0x1F);
        let navy = Color32::from_rgb(0x10, 0x20, 0x70);
        let fixed = ensure_contrast(navy, bg, 4.5);
        assert!(contrast(fixed, bg) >= 4.5, "{fixed:?}");
        let (h0, ..) = to_hsl(navy);
        let (h1, ..) = to_hsl(fixed);
        assert!((h0 - h1).abs() < 0.02, "hue is preserved");
        // Already readable colors are returned unchanged.
        let brass = Color32::from_rgb(0xE3, 0xA9, 0x48);
        assert_eq!(ensure_contrast(brass, bg, 4.5), brass);
        assert_eq!(ensure_contrast(brass, Color32::BLACK, 4.5), brass);
    }

    #[test]
    fn neon_and_dull_accents_are_tamed() {
        let (_, s, _) = to_hsl(tame(Color32::from_rgb(0, 255, 0)));
        assert!(s <= 0.83, "{s}");
        let (_, s, _) = to_hsl(tame(Color32::from_rgb(120, 100, 90)));
        assert!(s >= 0.39, "{s}");
        assert_eq!(tame(Color32::from_gray(90)), Color32::from_gray(90), "greys stay grey");
    }

    #[test]
    fn artwork_accents_are_readable() {
        let bg = Color32::from_rgb(0x1B, 0x1B, 0x1F);
        let deep_purple = image(|_| [40, 10, 90]);
        let c = artwork_accent(&deep_purple, bg, 4.5).expect("vivid");
        assert!(contrast(c, bg) >= 4.5, "{c:?}");
        assert!(contrast(c, Color32::BLACK) >= 4.5);
        let (h, ..) = to_hsl(c);
        assert!((0.7..0.8).contains(&h), "still purple: {h}");
        assert_eq!(artwork_accent(&image(|_| [128, 128, 128]), bg, 4.5), None);
    }

    #[test]
    fn accent_of_a_flat_color() {
        let img = image(|_| [200, 40, 60]);
        let c = dominant_accent(&img).expect("vivid");
        assert_eq!(c, Color32::from_rgb(200, 40, 60));
    }

    #[test]
    fn accent_prefers_vivid_over_dominant_grey() {
        // 80 % grey background, 20 % saturated teal.
        let img = image(|i| if i % 5 == 0 { [20, 170, 160] } else { [90, 90, 90] });
        let c = dominant_accent(&img).expect("vivid");
        let (h, s, _) = to_hsl(c);
        assert!((0.45..0.53).contains(&h), "teal hue, got {h}");
        assert!(s > 0.5);
    }

    #[test]
    fn accent_prefers_mid_lightness() {
        // Half very dark red, half mid-lightness blue: blue wins.
        let img = image(|i| if i % 2 == 0 { [70, 5, 5] } else { [50, 110, 230] });
        let (h, ..) = to_hsl(dominant_accent(&img).expect("vivid"));
        assert!((0.55..0.7).contains(&h), "blue hue, got {h}");
    }

    #[test]
    fn greyscale_art_has_no_accent() {
        assert_eq!(dominant_accent(&image(|i| [(i % 256) as u8; 3])), None);
        assert_eq!(dominant_accent(&image(|_| [0, 0, 0])), None);
        assert_eq!(dominant_accent(&[]), None);
    }

    #[test]
    fn lerp_endpoints() {
        let (a, b) = (Color32::from_rgb(0, 0, 0), Color32::from_rgb(200, 100, 50));
        assert_eq!(lerp(a, b, 0.0), a);
        assert_eq!(lerp(a, b, 1.0), b);
        assert_eq!(lerp(a, b, 0.5), Color32::from_rgb(100, 50, 25));
    }
}
