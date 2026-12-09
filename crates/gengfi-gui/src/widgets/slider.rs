//! Thin hairline slider (volume), matching the slur seek bar.

use crate::theme::palette;
use egui::{CursorIcon, Id, Sense, Stroke, Ui, vec2};

/// What the user did with a [`thin_slider`] this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SliderChange {
    /// Being dragged; the value shown is the preview.
    Dragging(f32),
    /// Released (or clicked) at this value.
    Committed(f32),
}

fn slider_id(id_salt: &str) -> Id {
    Id::unique(("thin-slider", id_salt))
}

/// A minimal horizontal slider over `0..=1`. While dragging, the preview value
/// is kept in egui memory so the caller can keep showing the server value
/// until the change is committed. `label` names it for screen readers.
/// Returns the change, the value shown and whether the pointer is on it
/// (hovered or dragging).
pub fn thin_slider(
    ui: &mut Ui,
    id_salt: &str,
    value: f32,
    width: f32,
    label: &str,
) -> (Option<SliderChange>, f32, bool) {
    let height = 18.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width.max(20.0), height), Sense::click_and_drag());
    let id = slider_id(id_salt);
    let to_value = |x: f32| ((x - rect.left()) / rect.width()).clamp(0.0, 1.0);

    let mut change = None;
    let mut shown = value.clamp(0.0, 1.0);
    if let Some(pos) = response.interact_pointer_pos() {
        let v = to_value(pos.x);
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
    } else if response.drag_stopped() {
        // Released outside the window: commit the last preview.
        if let Some(v) = ui.data_mut(|d| d.remove_temp::<f32>(id)) {
            change = Some(SliderChange::Committed(v));
            shown = v;
        }
    }

    let active = response.hovered() || response.dragged();
    response.widget_info(|| egui::WidgetInfo::slider(true, f64::from((shown * 100.0).round()), label));
    if ui.is_rect_visible(rect) {
        // A hairline rail like the slur's rest stroke; the knob only on hover.
        let y = rect.center().y;
        let x = rect.left() + rect.width() * shown;
        let painter = ui.painter();
        painter.hline(
            rect.left()..=rect.right(),
            y,
            Stroke::new(if active { 2.0 } else { 1.0 }, palette::hairline_strong()),
        );
        let fill = if active { palette::accent() } else { palette::text_dim() };
        painter.hline(rect.left()..=x, y, Stroke::new(2.0, fill));
        if active {
            painter.circle_filled(egui::pos2(x, y), 5.0, palette::text());
        }
    }
    response.on_hover_cursor(CursorIcon::PointingHand);
    (change, shown, active)
}
