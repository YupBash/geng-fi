//! Thin custom slider used for seeking and volume.

use crate::theme::palette;
use egui::{CornerRadius, CursorIcon, Id, Sense, Ui, vec2};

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

/// The value being dragged on the slider `id_salt` (as of the last frame), if any.
pub fn slider_preview(ui: &Ui, id_salt: &str) -> Option<f32> {
    ui.data(|d| d.get_temp::<f32>(slider_id(id_salt)))
}

/// A minimal horizontal slider over `0..=1`. While dragging, the preview value
/// is kept in egui memory so the caller can keep showing the server value
/// until the change is committed.
pub fn thin_slider(ui: &mut Ui, id_salt: &str, value: f32, width: f32) -> (Option<SliderChange>, f32) {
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

    if ui.is_rect_visible(rect) {
        let active = response.hovered() || response.dragged();
        let rail_h = if active { 5.0 } else { 3.5 };
        let rail = egui::Rect::from_center_size(rect.center(), vec2(rect.width(), rail_h));
        let painter = ui.painter();
        painter.rect_filled(rail, CornerRadius::same(3), palette::SURFACE_ACTIVE);
        let mut filled = rail;
        filled.set_right(rail.left() + rail.width() * shown);
        painter.rect_filled(filled, CornerRadius::same(3), if active { palette::ACCENT } else { palette::TEXT_DIM });
        if active {
            painter.circle_filled(egui::pos2(filled.right(), rail.center().y), 6.5, palette::TEXT);
        }
    }
    response.on_hover_cursor(CursorIcon::PointingHand);
    (change, shown)
}
