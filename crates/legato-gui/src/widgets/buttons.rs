//! Icon buttons, pill buttons and filter chips (custom painted).

use crate::theme::{self, Icon, palette};
use egui::{Align2, Color32, CornerRadius, CursorIcon, Response, Sense, Stroke, StrokeKind, Ui, Vec2, vec2};

/// Round, frameless icon button with a hover halo.
pub fn icon_button(ui: &mut Ui, icon: Icon, size: f32, tooltip: &str) -> Response {
    icon_toggle(ui, icon, size, false, tooltip)
}

/// Icon button drawn in the accent color when `active`.
pub fn icon_toggle(ui: &mut Ui, icon: Icon, size: f32, active: bool, tooltip: &str) -> Response {
    let side = size + 14.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
    if ui.is_rect_visible(rect) {
        let enabled = ui.is_enabled();
        let hovered = response.hovered() && enabled;
        if hovered || response.is_pointer_button_down_on() {
            let fill = if response.is_pointer_button_down_on() { palette::SURFACE_ACTIVE } else { palette::SURFACE_HOVER };
            ui.painter().circle_filled(rect.center(), side / 2.0, fill);
        }
        let color = match (enabled, active, hovered) {
            (false, _, _) => palette::TEXT_FAINT,
            (true, true, _) => palette::ACCENT,
            (true, false, true) => palette::TEXT,
            (true, false, false) => palette::TEXT_DIM,
        };
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon.glyph(), theme::icon_font(size), color);
        if active {
            // Small dot under active toggles (shuffle / repeat), like most players.
            ui.painter().circle_filled(rect.center_bottom() - vec2(0.0, 2.0), 1.8, palette::ACCENT);
        }
    }
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    if tooltip.is_empty() { response } else { response.on_hover_text(tooltip) }
}

/// The big round accent play/pause button.
pub fn play_button(ui: &mut Ui, playing: bool, diameter: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(diameter), Sense::click());
    if ui.is_rect_visible(rect) {
        let fill = if response.hovered() { palette::ACCENT_HOVER } else { palette::ACCENT };
        let scale = if response.is_pointer_button_down_on() { 0.94 } else { 1.0 };
        ui.painter().circle_filled(rect.center(), diameter / 2.0 * scale, fill);
        let icon = if playing { Icon::Pause } else { Icon::Play };
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon.glyph(), theme::icon_font(diameter * 0.4), palette::ON_ACCENT);
    }
    response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(if playing { "Pause (Space)" } else { "Play (Space)" })
}

/// Pill-shaped button with an optional leading icon. `primary` uses the accent fill.
pub fn pill_button(ui: &mut Ui, icon: Option<Icon>, label: &str, primary: bool) -> Response {
    pill_button_sized(ui, icon, label, primary, 14.0, 38.0)
}

/// Large primary call-to-action pill (e.g. "Sign in with browser").
pub fn big_button(ui: &mut Ui, icon: Option<Icon>, label: &str) -> Response {
    pill_button_sized(ui, icon, label, true, 16.5, 48.0)
}

fn pill_button_sized(ui: &mut Ui, icon: Option<Icon>, label: &str, primary: bool, font_size: f32, height: f32) -> Response {
    let font = theme::strong(font_size);
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, Color32::PLACEHOLDER);
    let icon_w = if icon.is_some() { font_size * 1.6 } else { 0.0 };
    let size = vec2(galley.size().x + icon_w + height - 2.0, height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let enabled = ui.is_enabled();
        let hovered = response.hovered() && enabled;
        let (fill, fg, stroke) = match (primary, hovered) {
            (true, false) => (palette::ACCENT, palette::ON_ACCENT, Stroke::NONE),
            (true, true) => (palette::ACCENT_HOVER, palette::ON_ACCENT, Stroke::NONE),
            (false, false) => (Color32::TRANSPARENT, palette::TEXT, Stroke::new(1.0, palette::BORDER)),
            (false, true) => (palette::SURFACE_HOVER, palette::TEXT, Stroke::new(1.0, palette::TEXT_FAINT)),
        };
        let fg = if enabled { fg } else { palette::TEXT_FAINT };
        ui.painter().rect(rect, CornerRadius::same(theme::RADIUS_PILL), fill, stroke, StrokeKind::Inside);
        let mut x = rect.left() + (height - 2.0) / 2.0;
        if let Some(icon) = icon {
            ui.painter().text(egui::pos2(x + 8.0, rect.center().y), Align2::CENTER_CENTER, icon.glyph(), theme::icon_font(font_size + 1.0), fg);
            x += icon_w;
        }
        ui.painter().galley(egui::pos2(x, rect.center().y - galley.size().y / 2.0), galley, fg);
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// Rounded filter chip ("Songs", "Albums", ...).
pub fn chip(ui: &mut Ui, label: &str, selected: bool) -> Response {
    let galley = ui.painter().layout_no_wrap(label.to_owned(), theme::regular(13.5), Color32::PLACEHOLDER);
    let size = vec2(galley.size().x + 28.0, 32.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let (fill, fg) = if selected {
            (palette::TEXT, palette::BG)
        } else if response.hovered() {
            (palette::SURFACE_ACTIVE, palette::TEXT)
        } else {
            (palette::SURFACE, palette::TEXT)
        };
        ui.painter().rect_filled(rect, CornerRadius::same(theme::RADIUS_SMALL + 2), fill);
        ui.painter().galley(rect.center() - galley.size() / 2.0, galley, fg);
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// Text that behaves like a link (underlined on hover). Returns its response.
pub fn text_link(ui: &mut Ui, text: &str, font: egui::FontId, color: Color32) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, color);
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::click());
    if ui.is_rect_visible(rect) {
        let hovered = response.hovered();
        let color = if hovered { palette::TEXT } else { color };
        ui.painter().galley_with_override_text_color(rect.min, galley, color);
        if hovered {
            ui.painter().hline(rect.x_range(), rect.bottom() - 1.0, Stroke::new(1.0, color));
        }
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}
