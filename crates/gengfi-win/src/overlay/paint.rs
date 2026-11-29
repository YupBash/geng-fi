//! The overlay painter: a rounded dark card with artwork, title, artists,
//! progress bar, times, transport glyphs and the like heart.

use super::layout::Layout;
use super::raster::{Pixmap, Rect, Rgba};
use super::text::{Align, TextRenderer, TextStyle};
use super::{OverlayButton, OverlayModel, format_time};

const CARD: Rgba = Rgba::new(18, 18, 24, 228);
const BORDER: Rgba = Rgba::new(255, 255, 255, 22);
const FG: Rgba = Rgba::new(245, 245, 247, 255);
const MUTED: Rgba = Rgba::new(176, 176, 186, 255);
const TRACK: Rgba = Rgba::new(255, 255, 255, 46);
const ART_PLACEHOLDER: Rgba = Rgba::new(48, 48, 58, 255);

/// Paints `model` into `pix` (cleared first). `scale` = DPI scale x user scale.
pub(crate) fn paint(pix: &mut Pixmap, text: &mut TextRenderer, model: &OverlayModel, scale: f32) {
    pix.px.fill(0);
    let l = Layout::compute(pix.w as u32, pix.h as u32, scale);
    let s = l.scale;
    let accent = Rgba::rgb(model.accent, 255);

    // Card + hairline border (accent border in interactive mode).
    pix.fill_rounded_rect(l.card, l.radius, CARD);
    if model.interactive {
        pix.stroke_rounded_rect(l.card, l.radius, (1.5 * s).max(1.0), accent.fade(0.85));
    } else {
        pix.stroke_rounded_rect(l.card, l.radius, 1.0_f32.max(s), BORDER);
    }

    // Artwork.
    match &model.artwork {
        Some(art) => pix.draw_artwork(art, l.art, l.art_radius),
        None => {
            pix.fill_rounded_rect(l.art, l.art_radius, ART_PLACEHOLDER);
            draw_note(pix, l.art, MUTED.fade(0.7));
        }
    }

    // Texts.
    let (title, artists) =
        if model.has_track() { (model.title.as_str(), model.artists.as_str()) } else { ("Nothing playing", "Geng-fi") };
    text.draw(pix, title, l.title, TextStyle { px: l.title_px, bold: true, color: FG, align: Align::Left });
    match model.lyric.as_deref().filter(|_| model.has_track()) {
        // Karaoke line: the lyric replaces the artists, tinted with the accent.
        Some(line) => {
            let color = Rgba::rgb(mix(model.accent, [245, 245, 247], 0.45), 255);
            text.draw(pix, line, l.artists, TextStyle { px: l.artists_px, bold: true, color, align: Align::Left });
        }
        None => text.draw(
            pix,
            artists,
            l.artists,
            TextStyle { px: l.artists_px, bold: false, color: MUTED, align: Align::Left },
        ),
    }

    // Like heart.
    let (hx, hy) = l.like.center();
    let heart = l.like.w * 0.72;
    if model.interactive && model.hovered == Some(OverlayButton::Like) {
        pix.fill_circle(hx, hy, l.like.w / 2.0 + 2.0 * s, Rgba::new(255, 255, 255, 30));
    }
    if model.liked {
        pix.fill_heart(hx, hy, heart, accent);
    } else if model.interactive || model.has_track() {
        pix.stroke_heart(hx, hy, heart, 1.5 * s, MUTED.fade(if model.interactive { 0.9 } else { 0.45 }));
    }

    // Progress.
    pix.fill_rounded_rect(l.bar, l.bar.h / 2.0, TRACK);
    if let Some(d) = model.duration_ms.filter(|d| *d > 0) {
        let frac = (model.position_ms as f32 / d as f32).clamp(0.0, 1.0);
        if frac > 0.0 {
            let filled = Rect::new(l.bar.x, l.bar.y, (l.bar.w * frac).max(l.bar.h), l.bar.h);
            pix.fill_rounded_rect(filled, l.bar.h / 2.0, if model.playing { accent } else { accent.fade(0.6) });
        }
        let time = TextStyle { px: l.time_px, bold: false, color: MUTED, align: Align::Left };
        text.draw(pix, &format_time(model.position_ms.min(d)), l.time_left, time);
        text.draw(pix, &format_time(d), l.time_right, TextStyle { align: Align::Right, ..time });
    }

    // Transport glyphs: dim status indicators when click-through, buttons when interactive.
    let glyph = if model.interactive { FG } else { FG.fade(0.55) };
    for (rect, button) in
        [(l.prev, OverlayButton::Previous), (l.play, OverlayButton::PlayPause), (l.next, OverlayButton::Next)]
    {
        let (cx, cy) = rect.center();
        if model.interactive && model.hovered == Some(button) {
            pix.fill_circle(cx, cy, rect.w / 2.0 + 2.0 * s, Rgba::new(255, 255, 255, 34));
        }
        if button == OverlayButton::PlayPause && model.interactive {
            pix.fill_circle(cx, cy, rect.w / 2.0, Rgba::new(255, 255, 255, 235));
        }
        let color =
            if button == OverlayButton::PlayPause && model.interactive { Rgba::new(18, 18, 24, 255) } else { glyph };
        match button {
            OverlayButton::Previous => draw_skip(pix, rect, false, glyph),
            OverlayButton::Next => draw_skip(pix, rect, true, glyph),
            _ if model.playing => draw_pause(pix, rect, color),
            _ => draw_play(pix, rect, color),
        }
    }
}

/// `a` blended towards `b` by `t` (0..=1).
fn mix(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    [0, 1, 2].map(|i| (f32::from(a[i]) + (f32::from(b[i]) - f32::from(a[i])) * t).round() as u8)
}

fn draw_play(pix: &mut Pixmap, r: Rect, color: Rgba) {
    let (cx, cy) = r.center();
    let u = r.w * 0.22;
    pix.fill_convex(&[(cx - u * 0.8, cy - u * 1.15), (cx + u * 1.2, cy), (cx - u * 0.8, cy + u * 1.15)], color);
}

fn draw_pause(pix: &mut Pixmap, r: Rect, color: Rgba) {
    let (cx, cy) = r.center();
    let (bw, bh) = (r.w * 0.14, r.w * 0.46);
    let gap = r.w * 0.09;
    pix.fill_rounded_rect(Rect::new(cx - gap - bw, cy - bh / 2.0, bw, bh), bw * 0.3, color);
    pix.fill_rounded_rect(Rect::new(cx + gap, cy - bh / 2.0, bw, bh), bw * 0.3, color);
}

fn draw_skip(pix: &mut Pixmap, r: Rect, forward: bool, color: Rgba) {
    let (cx, cy) = r.center();
    let u = r.w * 0.2;
    let dir = if forward { 1.0 } else { -1.0 };
    let tip = cx + dir * u;
    let base = cx - dir * u * 1.1;
    pix.fill_convex(&[(base, cy - u * 1.1), (tip, cy), (base, cy + u * 1.1)], color);
    let bar_w = (r.w * 0.09).max(1.0);
    let bar_x = if forward { tip } else { tip - bar_w };
    pix.fill_rounded_rect(Rect::new(bar_x, cy - u * 1.1, bar_w, u * 2.2), bar_w * 0.3, color);
}

/// Simple eighth-note placeholder glyph.
fn draw_note(pix: &mut Pixmap, r: Rect, color: Rgba) {
    let (cx, cy) = r.center();
    let u = r.w * 0.1;
    pix.fill_circle(cx - u * 0.6, cy + u * 1.3, u * 1.05, color);
    pix.fill_rounded_rect(Rect::new(cx + u * 0.25, cy - u * 2.0, u * 0.42, u * 3.3), u * 0.2, color);
    pix.fill_convex(
        &[
            (cx + u * 0.25, cy - u * 2.0),
            (cx + u * 1.9, cy - u * 1.2),
            (cx + u * 1.9, cy - u * 0.5),
            (cx + u * 0.25, cy - u * 1.2),
        ],
        color,
    );
}
