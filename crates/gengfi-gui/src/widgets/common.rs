//! Small shared building blocks: elided text, section titles, states.

use crate::i18n::tr;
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

/// Page title (Bricolage 28) with an optional dim subtitle.
pub fn page_title(ui: &mut Ui, title: &str, subtitle: Option<&str>) {
    ui.add_space(6.0);
    ui.label(RichText::new(title).font(theme::display(theme::size::PAGE_TITLE)).color(palette::text()));
    if let Some(sub) = subtitle.filter(|s| !s.is_empty()) {
        ui.add_space(2.0);
        ui.label(RichText::new(sub).font(theme::regular(theme::size::SECONDARY)).color(palette::text_dim()));
    }
    ui.add_space(theme::GAP * 1.25);
}

/// Section heading (Bricolage 18: "Albums", "Top songs"...).
pub fn section_title(ui: &mut Ui, title: &str) {
    ui.add_space(theme::GAP * 1.25);
    ui.label(RichText::new(title).font(theme::display(theme::size::SECTION)).color(palette::text()));
    ui.add_space(8.0);
}

/// Centered spinner with a caption.
pub fn loading(ui: &mut Ui, caption: &str) {
    ui.add_space(48.0);
    ui.vertical_centered(|ui| {
        ui.add(egui::Spinner::new().size(28.0).color(palette::text_dim()));
        ui.add_space(8.0);
        ui.label(RichText::new(caption).color(palette::text_dim()));
    });
}

/// Centered error message with a retry button; returns `true` when retry was clicked.
pub fn error_state(ui: &mut Ui, message: &str) -> bool {
    let mut retry = false;
    ui.add_space(48.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(Icon::Warning.glyph()).font(theme::icon_font(30.0)).color(palette::danger()));
        ui.add_space(8.0);
        let sign_in = message == crate::state::sign_in_needed();
        let title = if sign_in { tr("Sign-in needed") } else { tr("Something went wrong") };
        ui.label(RichText::new(title).font(theme::display(theme::size::SECTION)));
        ui.add(egui::Label::new(RichText::new(message).color(palette::text_dim())).wrap());
        if !sign_in {
            ui.add_space(2.0);
            ui.label(
                RichText::new(tr("Check your internet connection, then retry. Details are in Diagnostics."))
                    .font(theme::regular(theme::size::CAPTION))
                    .color(palette::text_faint()),
            );
        }
        ui.add_space(12.0);
        retry = buttons::pill_button(ui, Some(Icon::Refresh), tr("Retry"), true).clicked();
    });
    retry
}

/// Centered empty state.
pub fn empty_state(ui: &mut Ui, icon: Icon, title: &str, text: &str) {
    empty_state_inner(ui, icon, title, text, None);
}

/// Centered empty state with a helpful action; returns `true` when it was clicked.
pub fn empty_state_action(ui: &mut Ui, icon: Icon, title: &str, text: &str, action: &str) -> bool {
    empty_state_inner(ui, icon, title, text, Some(action))
}

fn empty_state_inner(ui: &mut Ui, icon: Icon, title: &str, text: &str, action: Option<&str>) -> bool {
    let mut clicked = false;
    ui.add_space(56.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(icon.glyph()).font(theme::icon_font(36.0)).color(palette::text_faint()));
        ui.add_space(10.0);
        ui.label(RichText::new(title).font(theme::display(theme::size::SECTION)));
        if !text.is_empty() {
            ui.add(egui::Label::new(RichText::new(text).color(palette::text_dim())).wrap());
        }
        if let Some(label) = action {
            ui.add_space(14.0);
            clicked = buttons::pill_button(ui, None, label, false).clicked();
        }
    });
    clicked
}

/// "Load more" button (or a spinner while loading). Returns `true` when clicked.
pub fn load_more(ui: &mut Ui, loading: bool) -> bool {
    ui.add_space(12.0);
    let mut clicked = false;
    ui.vertical_centered(|ui| {
        if loading {
            ui.add(egui::Spinner::new().size(22.0).color(palette::text_dim()));
        } else {
            clicked = buttons::pill_button(ui, None, tr("Load more"), false).clicked();
        }
    });
    ui.add_space(12.0);
    clicked
}

/// Key/value line used by Settings and Diagnostics.
pub fn kv_row(ui: &mut Ui, key: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.add_sized(
            vec2(170.0, 20.0),
            egui::Label::new(
                RichText::new(key).font(theme::regular(theme::size::SECONDARY)).color(palette::text_dim()),
            )
            .truncate(),
        );
        ui.add(egui::Label::new(RichText::new(value).color(palette::text())).truncate());
    });
}

/// A grouped block: no fill in True black (hairline outline only), the
/// panel color in Dark.
pub fn card_frame() -> egui::Frame {
    let p = palette::current();
    egui::Frame::new()
        .fill(p.surface)
        .stroke(egui::Stroke::new(1.0, p.hairline))
        .corner_radius(egui::CornerRadius::same(theme::RADIUS_DIALOG))
        .inner_margin(egui::Margin::same(20))
}

/// Small dim sentence-case caption above a value.
pub fn caption(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(theme::regular(theme::size::CAPTION)).color(palette::text_faint()));
}

/// Card heading inside a [`card_frame`].
pub fn card_title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(theme::display(theme::size::SECTION)).color(palette::text()));
}

/// A full-width 1 px hairline.
pub fn hairline(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, egui::Stroke::new(1.0, palette::hairline()));
}

/// Dim metadata items laid out with spacing instead of separator glyphs.
pub fn meta_row(ui: &mut Ui, items: &[String], color: Color32) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        for item in items.iter().filter(|i| !i.is_empty()) {
            ui.label(RichText::new(item).font(theme::regular(theme::size::SECONDARY)).color(color));
        }
    });
}

/// Paints a centered icon glyph.
pub fn paint_icon(ui: &Ui, center: Pos2, icon: Icon, size: f32, color: Color32) {
    ui.painter().text(center, Align2::CENTER_CENTER, icon.glyph(), theme::icon_font(size), color);
}
