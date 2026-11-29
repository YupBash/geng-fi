//! Small shared building blocks: elided text, section titles, states.

use crate::theme::{self, Icon, palette};
use crate::widgets::buttons;
use egui::text::{LayoutJob, TextWrapping};
use egui::{Align2, Color32, FontId, Galley, Pos2, Rect, RichText, Ui, vec2};
use std::sync::Arc;

/// Lays out single-line text truncated with an ellipsis to `max_width`.
pub fn elided(ui: &Ui, text: &str, font: FontId, color: Color32, max_width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = TextWrapping::truncate_at_width(max_width.max(1.0));
    ui.painter().layout_job(job)
}

/// Paints elided text with its left edge at `pos.x`, vertically centered on `pos.y`.
pub fn paint_elided(ui: &Ui, pos: Pos2, text: &str, font: FontId, color: Color32, max_width: f32) -> Rect {
    let galley = elided(ui, text, font, color, max_width);
    let rect = Rect::from_min_size(pos2_centered(pos, galley.size().y), galley.size());
    ui.painter().galley(rect.min, galley, color);
    rect
}

fn pos2_centered(pos: Pos2, height: f32) -> Pos2 {
    egui::pos2(pos.x, pos.y - height / 2.0)
}

/// Large page title with an optional subtitle.
pub fn page_title(ui: &mut Ui, title: &str, subtitle: Option<&str>) {
    ui.add_space(8.0);
    ui.label(RichText::new(title).font(theme::strong(30.0)).color(palette::TEXT));
    if let Some(sub) = subtitle.filter(|s| !s.is_empty()) {
        ui.label(RichText::new(sub).color(palette::TEXT_DIM));
    }
    ui.add_space(theme::GAP);
}

/// Section heading ("Albums", "Top songs"...).
pub fn section_title(ui: &mut Ui, title: &str) {
    ui.add_space(theme::GAP * 0.75);
    ui.label(RichText::new(title).font(theme::strong(20.0)).color(palette::TEXT));
    ui.add_space(6.0);
}

/// Centered spinner with a caption.
pub fn loading(ui: &mut Ui, caption: &str) {
    ui.add_space(48.0);
    ui.vertical_centered(|ui| {
        ui.add(egui::Spinner::new().size(28.0).color(palette::ACCENT));
        ui.add_space(8.0);
        ui.label(RichText::new(caption).color(palette::TEXT_DIM));
    });
}

/// Centered error message with a retry button; returns `true` when retry was clicked.
pub fn error_state(ui: &mut Ui, message: &str) -> bool {
    let mut retry = false;
    ui.add_space(48.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(Icon::Warning.glyph()).font(theme::icon_font(30.0)).color(palette::DANGER));
        ui.add_space(8.0);
        ui.label(RichText::new("Something went wrong").font(theme::strong(17.0)));
        ui.add(egui::Label::new(RichText::new(message).color(palette::TEXT_DIM)).wrap());
        ui.add_space(12.0);
        retry = buttons::pill_button(ui, Some(Icon::Refresh), "Retry", true).clicked();
    });
    retry
}

/// Centered empty state.
pub fn empty_state(ui: &mut Ui, icon: Icon, title: &str, text: &str) {
    ui.add_space(56.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(icon.glyph()).font(theme::icon_font(36.0)).color(palette::TEXT_FAINT));
        ui.add_space(10.0);
        ui.label(RichText::new(title).font(theme::strong(17.0)));
        ui.add(egui::Label::new(RichText::new(text).color(palette::TEXT_DIM)).wrap());
    });
}

/// "Load more" button (or a spinner while loading). Returns `true` when clicked.
pub fn load_more(ui: &mut Ui, loading: bool) -> bool {
    ui.add_space(12.0);
    let mut clicked = false;
    ui.vertical_centered(|ui| {
        if loading {
            ui.add(egui::Spinner::new().size(22.0).color(palette::ACCENT));
        } else {
            clicked = buttons::pill_button(ui, None, "Load more", false).clicked();
        }
    });
    ui.add_space(12.0);
    clicked
}

/// Key/value line used by Settings and Diagnostics.
pub fn kv_row(ui: &mut Ui, key: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.add_sized(vec2(170.0, 20.0), egui::Label::new(RichText::new(key).color(palette::TEXT_DIM)).truncate());
        ui.add(egui::Label::new(RichText::new(value).color(palette::TEXT)).truncate());
    });
}

/// A rounded panel ("card") filling the available width.
pub fn card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(palette::SURFACE)
        .corner_radius(egui::CornerRadius::same(theme::RADIUS_CARD + 2))
        .inner_margin(egui::Margin::same(18))
}

/// Small uppercase caption above a value.
pub fn caption(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text.to_uppercase()).font(theme::strong(11.0)).color(palette::TEXT_FAINT));
}

/// Paints a centered icon glyph.
pub fn paint_icon(ui: &Ui, center: Pos2, icon: Icon, size: f32, color: Color32) {
    ui.painter().text(center, Align2::CENTER_CENTER, icon.glyph(), theme::icon_font(size), color);
}
