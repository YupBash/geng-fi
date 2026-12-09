//! The slur: the app's signature shape. A gentle arc drawn as the seek bar
//! and as the active-navigation mark.
//!
//! Geometry: a cubic Bézier whose control points are evenly spaced in x,
//! `P0 = (x0, b)`, `P1 = (x0 + w/3, b - H)`, `P2 = (x0 + 2w/3, b - H)`,
//! `P3 = (x0 + w, b)`. With that spacing `x(t)` is linear in `t`, so a pointer
//! x maps exactly to a playback fraction and back, and `y(t) = b - 3H·t(1-t)`
//! peaks at `0.75·H` (the visible arc height `h`, hence `H = 4h/3`).

use crate::theme::{self, palette};
use crate::widgets::slider::SliderChange;
use egui::{Color32, CursorIcon, Id, LayerId, Order, Painter, Pos2, Rect, Sense, Shape, Stroke, Ui, pos2, vec2};

/// A slur from `(left, baseline)` to `(left + width, baseline)`, rising `height` points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slur {
    pub left: f32,
    pub baseline: f32,
    pub width: f32,
    pub height: f32,
}

impl Slur {
    /// The slur filling the bottom of `rect`: ends on its bottom edge, peak `height` above.
    pub fn in_rect(rect: Rect, height: f32) -> Self {
        Self { left: rect.left(), baseline: rect.bottom(), width: rect.width().max(1.0), height }
    }

    /// The four Bézier control points.
    #[cfg(test)]
    pub fn control_points(&self) -> [Pos2; 4] {
        let lift = self.height * 4.0 / 3.0;
        let (x0, b, w) = (self.left, self.baseline, self.width);
        [pos2(x0, b), pos2(x0 + w / 3.0, b - lift), pos2(x0 + 2.0 * w / 3.0, b - lift), pos2(x0 + w, b)]
    }

    /// Point at parameter `t` (0..=1), equal to the Bézier sample.
    pub fn point(&self, t: f32) -> Pos2 {
        let t = t.clamp(0.0, 1.0);
        pos2(self.left + self.width * t, self.baseline - 4.0 * self.height * t * (1.0 - t))
    }

    /// Fraction (0..=1) under pointer `x`.
    pub fn fraction_at(&self, x: f32) -> f32 {
        ((x - self.left) / self.width).clamp(0.0, 1.0)
    }

    /// X coordinate of fraction `t`.
    #[cfg(test)]
    pub fn x_at(&self, t: f32) -> f32 {
        self.left + self.width * t.clamp(0.0, 1.0)
    }

    /// Polyline from `t0` to `t1`, about one vertex every 6 points.
    pub fn polyline(&self, t0: f32, t1: f32) -> Vec<Pos2> {
        let (t0, t1) = (t0.clamp(0.0, 1.0), t1.clamp(0.0, 1.0));
        if t1 <= t0 {
            return Vec::new();
        }
        let n = ((self.width * (t1 - t0) / 6.0).ceil() as usize).clamp(4, 200);
        (0..=n).map(|i| self.point(t0 + (t1 - t0) * i as f32 / n as f32)).collect()
    }

    /// Paints the played part (`0..progress`) and the rest.
    pub fn paint(&self, painter: &Painter, progress: f32, played: Stroke, rest: Stroke) {
        let progress = progress.clamp(0.0, 1.0);
        let rest_points = self.polyline(progress, 1.0);
        if rest_points.len() > 1 {
            painter.add(Shape::line(rest_points, rest));
        }
        let played_points = self.polyline(0.0, progress);
        if played_points.len() > 1 {
            painter.add(Shape::line(played_points, played));
        }
    }
}

fn preview_id(id_salt: &str) -> Id {
    Id::unique(("slur-seek", id_salt))
}

/// The fraction being dragged on the slur `id_salt` (as of the last frame), if any.
pub fn preview(ui: &Ui, id_salt: &str) -> Option<f32> {
    ui.data(|d| d.get_temp::<f32>(preview_id(id_salt)))
}

/// Seek bar shaped like a slur over `rect` (arc `arc_height` tall, sitting on
/// the bottom of `rect`). Hover shows a dot and the time under the pointer;
/// click or drag seeks. `duration_ms` labels the hover time.
pub fn seek(
    ui: &mut Ui,
    id_salt: &str,
    rect: Rect,
    arc_height: f32,
    fraction: f32,
    duration_ms: Option<u64>,
) -> Option<SliderChange> {
    let id = preview_id(id_salt);
    let response = ui.interact(rect, id, Sense::click_and_drag());
    let slur = Slur::in_rect(rect.shrink2(vec2(0.0, 3.0)), arc_height);
    let enabled = duration_ms.is_some_and(|d| d > 0);

    let mut change = None;
    let mut shown = fraction.clamp(0.0, 1.0);
    if enabled {
        if let Some(pos) = response.interact_pointer_pos() {
            let v = slur.fraction_at(pos.x);
            if response.dragged() {
                ui.data_mut(|d| d.insert_temp(id, v));
                change = Some(SliderChange::Dragging(v));
                shown = v;
            }
            if response.drag_stopped() || response.clicked() {
                ui.data_mut(|d| d.remove::<f32>(id));
                change = Some(SliderChange::Committed(v));
                shown = v;
            }
        } else if response.drag_stopped()
            && let Some(v) = ui.data_mut(|d| d.remove_temp::<f32>(id))
        {
            change = Some(SliderChange::Committed(v));
            shown = v;
        }
    }

    let percent = f64::from((shown * 100.0).round());
    response.widget_info(|| egui::WidgetInfo::slider(enabled, percent, crate::i18n::tr("Playback position")));
    if ui.is_rect_visible(rect) {
        let active = enabled && (response.hovered() || response.dragged());
        let played = Stroke::new(if active { 2.5 } else { 2.0 }, palette::accent());
        let rest = Stroke::new(
            1.0,
            if active { palette::hairline_strong() } else { palette::hairline() }.to_opaque_on(palette::bg()),
        );
        slur.paint(ui.painter(), if enabled { shown } else { 0.0 }, played, rest);
        if active && let Some(pointer) = response.hover_pos() {
            let t = if response.dragged() { shown } else { slur.fraction_at(pointer.x) };
            let dot = slur.point(t);
            ui.painter().circle_filled(dot, 4.5, palette::text());
            if let Some(d) = duration_ms {
                let label = crate::format::duration(Some((f64::from(t) * d as f64) as u64));
                // Above everything, unclipped by the bar.
                let screen = ui.ctx().content_rect();
                // A painter of its own: `Painter::with_clip_rect` intersects with the
                // bar's clip rect, which cut the bubble at the top of the bar.
                let layer = ui.ctx().layer_painter(LayerId::new(Order::Tooltip, id.with("time")));
                let galley = layer.layout_no_wrap(label, theme::regular(theme::size::CAPTION), palette::text());
                let size = galley.size() + vec2(14.0, 6.0);
                let x = (dot.x - size.x / 2.0)
                    .clamp(screen.left() + 2.0, (screen.right() - size.x - 2.0).max(screen.left() + 2.0));
                let bubble = Rect::from_min_size(pos2(x, bubble_top(dot.y, size.y, screen)), size);
                layer.rect(
                    bubble,
                    egui::CornerRadius::same(theme::RADIUS_PILL),
                    palette::raised(),
                    Stroke::new(1.0, palette::hairline_strong()),
                    egui::StrokeKind::Inside,
                );
                layer.galley(bubble.center() - galley.size() / 2.0, galley, palette::text());
            }
        }
    }
    if enabled {
        response.on_hover_cursor(CursorIcon::PointingHand);
    }
    change
}

/// Top of the hover time bubble: above the dot, or below it when the window
/// has no room above (mini player, where the bar touches the window top).
fn bubble_top(dot_y: f32, height: f32, screen: Rect) -> f32 {
    const GAP: f32 = 10.0;
    let above = dot_y - GAP - height;
    if above >= screen.top() + 2.0 { above } else { (dot_y + GAP).min(screen.bottom() - height - 2.0) }
}

/// Short slur under the active navigation item, centered on `center_x`.
pub fn paint_nav_mark(painter: &Painter, center_x: f32, baseline: f32, width: f32, color: Color32) {
    let slur = Slur { left: center_x - width / 2.0, baseline, width, height: 3.0 };
    painter.add(Shape::line(slur.polyline(0.0, 1.0), Stroke::new(1.6, color)));
}

/// Extension for drawing translucent hairlines as opaque colors (avoids
/// darker joints where polyline segments overlap).
trait OpaqueOn {
    fn to_opaque_on(self, bg: Color32) -> Color32;
}

impl OpaqueOn for Color32 {
    fn to_opaque_on(self, bg: Color32) -> Color32 {
        // `self` is premultiplied: out = self + bg * (1 - a).
        let k = 1.0 - f32::from(self.a()) / 255.0;
        let ch = |c: u8, b: u8| (f32::from(c) + f32::from(b) * k).round().min(255.0) as u8;
        Color32::from_rgb(ch(self.r(), bg.r()), ch(self.g(), bg.g()), ch(self.b(), bg.b()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::epaint::CubicBezierShape;

    fn slur() -> Slur {
        Slur { left: 100.0, baseline: 50.0, width: 800.0, height: 12.0 }
    }

    #[test]
    fn time_bubble_stays_inside_the_window() {
        let screen = Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 300.0));
        // Room above: above the dot.
        assert_eq!(bubble_top(200.0, 20.0, screen), 170.0);
        // Bar at the very top (mini player): below the dot, fully visible.
        let top = bubble_top(12.0, 20.0, screen);
        assert!(top >= 22.0 && top + 20.0 <= 300.0, "{top}");
    }

    #[test]
    fn x_and_fraction_round_trip() {
        let s = slur();
        for t in [0.0, 0.1, 0.25, 0.5, 0.77, 1.0] {
            assert!((s.fraction_at(s.x_at(t)) - t).abs() < 1e-6);
        }
        assert_eq!(s.fraction_at(0.0), 0.0, "clamped left");
        assert_eq!(s.fraction_at(10_000.0), 1.0, "clamped right");
        assert_eq!(s.fraction_at(500.0), 0.5);
    }

    #[test]
    fn arc_shape() {
        let s = slur();
        assert_eq!(s.point(0.0), pos2(100.0, 50.0));
        assert_eq!(s.point(1.0), pos2(900.0, 50.0));
        let peak = s.point(0.5);
        assert!((peak.y - (50.0 - 12.0)).abs() < 1e-4, "peaks at the requested height");
        assert!(s.point(0.25).y > peak.y && s.point(0.25).y < 50.0);
    }

    #[test]
    fn matches_the_cubic_bezier() {
        let s = slur();
        let bezier =
            CubicBezierShape::from_points_stroke(s.control_points(), false, Color32::TRANSPARENT, Stroke::NONE);
        for t in [0.0, 0.2, 0.5, 0.8, 1.0] {
            let (a, b) = (s.point(t), bezier.sample(t));
            assert!((a - b).length() < 1e-3, "t={t}: {a:?} vs {b:?}");
        }
    }

    #[test]
    fn polylines() {
        let s = slur();
        let full = s.polyline(0.0, 1.0);
        assert!(full.len() > 100, "smooth across a wide bar");
        assert_eq!(full.first().copied(), Some(s.point(0.0)));
        assert_eq!(full.last().copied(), Some(s.point(1.0)));
        assert!(s.polyline(0.6, 0.6).is_empty());
        assert!(s.polyline(0.8, 0.2).is_empty());
        let part = s.polyline(0.0, 0.3);
        assert!((part.last().expect("end").x - s.x_at(0.3)).abs() < 1e-3);
    }

    #[test]
    fn opaque_hairlines() {
        let hairline = Color32::from_rgba_premultiplied(20, 20, 20, 20);
        assert_eq!(hairline.to_opaque_on(Color32::BLACK), Color32::from_rgb(20, 20, 20));
        let on_grey = hairline.to_opaque_on(Color32::from_rgb(100, 100, 100));
        assert!(on_grey.r() > 100);
    }
}
