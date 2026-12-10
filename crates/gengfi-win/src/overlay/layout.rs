//! Geometry of the overlay card, shared by the painter and hit testing.

use super::OverlayButton;
use super::raster::Rect;

/// All boxes of the card for a given pixel size and scale.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Layout {
    pub scale: f32,
    pub card: Rect,
    pub radius: f32,
    pub art: Rect,
    pub art_radius: f32,
    pub title: Rect,
    pub artists: Rect,
    pub like: Rect,
    pub bar: Rect,
    pub time_left: Rect,
    pub time_right: Rect,
    pub prev: Rect,
    pub play: Rect,
    pub next: Rect,
    pub title_px: f32,
    pub artists_px: f32,
    pub time_px: f32,
}

impl Layout {
    /// Lays the card out in a `width` x `height` pixel area. `scale` is the
    /// pixels-per-logical-pixel ratio (DPI scale times user scale).
    pub(crate) fn compute(width: u32, height: u32, scale: f32) -> Layout {
        let s = if scale.is_finite() && scale > 0.1 { scale } else { 1.0 };
        let (w, h) = (width as f32, height as f32);
        let pad = 12.0 * s;
        let art_side = (h - 2.0 * pad).clamp(0.0, w / 3.0);
        let art = Rect::new(pad, (h - art_side) / 2.0, art_side, art_side);
        let tx = if art_side > 0.0 { art.x + art_side + 12.0 * s } else { pad };
        let tw = (w - tx - pad).max(0.0);
        let like_side = 20.0 * s;
        let like = Rect::new(tx + tw - like_side, pad - 1.0 * s, like_side, like_side);
        let title = Rect::new(tx, pad - 2.0 * s, (tw - like_side - 6.0 * s).max(0.0), 22.0 * s);
        let artists = Rect::new(tx, pad + 20.0 * s, (tw - like_side - 6.0 * s).max(0.0), 18.0 * s);
        let bottom_h = 20.0 * s;
        let bottom_y = h - pad - bottom_h + 2.0 * s;
        let bar = Rect::new(tx, bottom_y - 8.0 * s, tw, 4.0 * s);
        let time_w = 48.0 * s;
        let time_left = Rect::new(tx, bottom_y, time_w, bottom_h);
        let time_right = Rect::new(tx + tw - time_w, bottom_y, time_w, bottom_h);
        let btn = 22.0 * s;
        let gap = 10.0 * s;
        let cx = tx + tw / 2.0;
        let by = bottom_y + (bottom_h - btn) / 2.0;
        let play = Rect::new(cx - btn / 2.0, by, btn, btn);
        let prev = Rect::new(play.x - gap - btn, by, btn, btn);
        let next = Rect::new(play.x + btn + gap, by, btn, btn);
        Layout {
            scale: s,
            card: Rect::new(0.0, 0.0, w, h),
            radius: (14.0 * s).min(h / 2.0),
            art,
            art_radius: 8.0 * s,
            title,
            artists,
            like,
            bar,
            time_left,
            time_right,
            prev,
            play,
            next,
            title_px: 15.0 * s,
            artists_px: 12.5 * s,
            time_px: 11.0 * s,
        }
    }

    /// Button under (x, y) in window pixels.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn hit(&self, x: f32, y: f32) -> Option<OverlayButton> {
        let pad = 3.0 * self.scale;
        [
            (self.prev, OverlayButton::Previous),
            (self.play, OverlayButton::PlayPause),
            (self.next, OverlayButton::Next),
            (self.like, OverlayButton::Like),
        ]
        .into_iter()
        .find(|(r, _)| r.inset(-pad).contains(x, y))
        .map(|(_, b)| b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_are_hit_and_disjoint() {
        let l = Layout::compute(360, 100, 1.0);
        for (r, b) in [
            (l.prev, OverlayButton::Previous),
            (l.play, OverlayButton::PlayPause),
            (l.next, OverlayButton::Next),
            (l.like, OverlayButton::Like),
        ] {
            let (cx, cy) = r.center();
            assert_eq!(l.hit(cx, cy), Some(b));
        }
        assert_eq!(l.hit(5.0, 5.0), None);
        assert!(l.prev.x + l.prev.w < l.play.x && l.play.x + l.play.w < l.next.x);
        assert!(l.art.x + l.art.w < l.title.x);
        assert!(l.next.x + l.next.w <= l.time_right.x + 1.0);
    }

    #[test]
    fn scales_with_dpi() {
        let a = Layout::compute(360, 100, 1.0);
        let b = Layout::compute(720, 200, 2.0);
        assert!((b.art.w - 2.0 * a.art.w).abs() < 0.01);
        assert!((b.play.x - 2.0 * a.play.x).abs() < 0.01);
    }
}
