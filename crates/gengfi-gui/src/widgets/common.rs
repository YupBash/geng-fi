//! Small shared building blocks: elided text, section titles, states.

use crate::i18n::tr;
use crate::messages;
use crate::paging::More;
use crate::theme::{self, Icon, palette, space};
use crate::views::settings::Section;
use crate::views::{Cx, Intent};
use crate::widgets::buttons;
use egui::text::{LayoutJob, TextWrapping};
use egui::{Align2, Color32, FontId, Galley, Pos2, Rect, RichText, Ui, vec2};
use gengfi_model::{ErrorKind, GengfiError};
use std::sync::Arc;

/// Lays out single-line text truncated with an ellipsis to `max_width`.
pub fn elided(ui: &Ui, text: &str, font: FontId, color: Color32, max_width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = TextWrapping::truncate_at_width(max_width.max(1.0));
    ui.painter().layout_job(job)
}

/// `text`, cut with an ellipsis if it is wider than `max_width`.
pub fn elided_text(ui: &Ui, text: &str, font: FontId, max_width: f32) -> String {
    let galley = elided(ui, text, font, Color32::PLACEHOLDER, max_width);
    if galley.elided { galley.rows.iter().map(|r| r.text()).collect() } else { text.to_owned() }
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

/// A field that filters what is below it, with a button to empty it.
pub fn search_field(ui: &mut Ui, text: &mut String, hint: &str, width: f32) -> egui::Response {
    let (rect, _) = ui.allocate_exact_size(vec2(width, theme::CONTROL_HEIGHT_SMALL), egui::Sense::hover());
    let clear = if text.is_empty() { 0.0 } else { 28.0 };
    let inner = Rect::from_min_max(rect.min + vec2(36.0, 0.0), rect.max - vec2(space::S + clear, 0.0));
    ui.painter().rect_filled(rect, theme::radius_control(), palette::current().field);
    let mut child =
        ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::left_to_right(egui::Align::Center)));
    let field = egui::TextEdit::singleline(text)
        .hint_text(RichText::new(hint).color(palette::text_dim()))
        .font(theme::regular(theme::size::LABEL))
        .char_limit(100)
        .frame(egui::Frame::NONE)
        .margin(egui::Margin::ZERO)
        .align(egui::Align2::LEFT_CENTER)
        .min_size(vec2(0.0, inner.height()))
        .desired_width(inner.width());
    let response = child.add(field);
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_label(hint));
    let focused = response.has_focus();
    paint_icon(ui, egui::pos2(rect.left() + 18.0, rect.center().y), Icon::Search, 13.0, palette::text_dim());
    if focused {
        let stroke = egui::Stroke::new(1.0, palette::accent());
        ui.painter().rect_stroke(rect, theme::radius_control(), stroke, egui::StrokeKind::Inside);
    }
    if clear > 0.0 {
        let at = Rect::from_center_size(egui::pos2(rect.right() - 18.0, rect.center().y), vec2(24.0, 24.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(at).id_salt("clear"));
        if buttons::icon_button(&mut child, Icon::Close, 10.0, tr("Clear (Esc)")).clicked() {
            text.clear();
            response.request_focus();
        }
    }
    response
}

/// Sliders of `ui` get handles of the size of the other controls (egui's
/// follow the height of its buttons).
pub fn small_handles(ui: &mut Ui) {
    ui.spacing_mut().interact_size.y = 18.0;
    ui.spacing_mut().button_padding.y = 0.0;
}

/// A slider with its value, with [`small_handles`].
pub fn slider(ui: &mut Ui, slider: egui::Slider<'_>) -> egui::Response {
    ui.scope(|ui| {
        small_handles(ui);
        ui.add(slider)
    })
    .inner
}

/// Page title with an optional dim subtitle.
pub fn page_title(ui: &mut Ui, title: &str, subtitle: Option<&str>) {
    ui.add_space(space::XS);
    ui.label(theme::title(title, theme::size::PAGE_TITLE));
    if let Some(sub) = subtitle.filter(|s| !s.is_empty()) {
        ui.add_space(space::XS);
        ui.label(RichText::new(sub).font(theme::regular(theme::size::SECONDARY)).color(palette::text_dim()));
    }
    ui.add_space(space::L);
}

/// Section heading ( "Albums", "Top songs"...).
pub fn section_title(ui: &mut Ui, title: &str) {
    section_title_with(ui, title, |_| {});
}

/// Lets the section that follows start right under the header of the page,
/// which already leaves room below itself.
pub fn first_section(ui: &mut Ui) {
    ui.add_space(-space::XL);
}

/// Section heading followed by `more` on its line (a "Show all" link).
pub fn section_title_with(ui: &mut Ui, title: &str, more: impl FnOnce(&mut Ui)) {
    ui.add_space(space::XL);
    ui.horizontal(|ui| {
        ui.label(theme::title(title, theme::size::SECTION));
        more(ui);
    });
    ui.add_space(space::S);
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

/// A dialog over the page, framed as a window (egui frames it as a menu, which
/// leaves no margin).
pub fn dialog(ctx: &egui::Context, id: impl std::hash::Hash + std::fmt::Debug) -> egui::Modal {
    egui::Modal::new(egui::Id::unique(id)).frame(egui::Frame::window(&ctx.global_style()))
}

/// What the user picks on a failure screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    Retry,
    SignIn,
}

/// Why a page can't be shown, with a way out; returns `true` when retry was clicked.
pub fn error_state(ui: &mut Ui, cx: &mut Cx<'_>, e: &GengfiError) -> bool {
    match failure(ui, e) {
        Some(Way::SignIn) => {
            cx.emit(Intent::OpenSettings(Section::Account));
            false
        }
        way => way == Some(Way::Retry),
    }
}

fn failure(ui: &mut Ui, e: &GengfiError) -> Option<Way> {
    let said = messages::error(e);
    let sign_in = e.kind == ErrorKind::Auth;
    let (icon, color, title) = match e.kind {
        ErrorKind::Auth => (Icon::Artist, palette::text_faint(), tr("Sign-in needed")),
        ErrorKind::Network => (Icon::Warning, palette::danger(), tr("No connection")),
        _ => (Icon::Warning, palette::danger(), tr("Something went wrong")),
    };
    let mut way = None;
    ui.add_space(48.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(icon.glyph()).font(theme::icon_font(30.0)).color(color));
        ui.add_space(8.0);
        ui.label(theme::title(title, theme::size::SECTION));
        ui.add(egui::Label::new(RichText::new(&said).color(palette::text_dim())).wrap());
        // The technical reason, for a bug report.
        if !sign_in && !said.contains(&e.message) {
            ui.add_space(2.0);
            let reason = RichText::new(&e.message).font(theme::regular(theme::size::CAPTION));
            ui.add(egui::Label::new(reason.color(palette::text_faint())).wrap());
        }
        ui.add_space(12.0);
        if sign_in {
            if buttons::pill_button(ui, Some(Icon::Artist), tr("Sign in"), true).clicked() {
                way = Some(Way::SignIn);
            }
            ui.add_space(8.0);
        }
        if buttons::pill_button(ui, Some(Icon::Refresh), tr("Retry"), !sign_in).clicked() {
            way = Some(Way::Retry);
        }
    });
    way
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
        ui.label(theme::title(title, theme::size::SECTION));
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

/// How far from the end of a list its next page starts loading, in points.
const LOAD_AHEAD: f32 = 800.0;

/// The end of a list with more to come. Returns `true` when its next page
/// should load: by itself as the end gets near, or on a click after a failure.
pub fn load_more(ui: &mut Ui, more: More) -> bool {
    ui.add_space(12.0);
    let mut wanted = false;
    ui.vertical_centered(|ui| {
        if more == More::Paused {
            wanted = buttons::pill_button(ui, None, tr("Load more"), false).clicked();
        } else {
            let spinner = ui.add(egui::Spinner::new().size(22.0).color(palette::text_dim()));
            wanted = more == More::Auto && spinner.rect.top() < ui.clip_rect().bottom() + LOAD_AHEAD;
        }
    });
    ui.add_space(12.0);
    wanted
}

/// The dim label starting a line of Settings or Diagnostics: they all have the
/// same width, so that the values line up.
pub fn row_label(ui: &mut Ui, text: &str) {
    const WIDTH: f32 = 170.0;
    let text = RichText::new(text).font(theme::regular(theme::size::SECONDARY)).color(palette::text_dim());
    ui.allocate_ui_with_layout(vec2(WIDTH, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_width(WIDTH);
        ui.add(egui::Label::new(text).truncate());
    });
}

/// Key/value line used by Settings and Diagnostics.
pub fn kv_row(ui: &mut Ui, key: &str, value: &str) {
    ui.horizontal(|ui| {
        row_label(ui, key);
        ui.add(egui::Label::new(RichText::new(value).color(palette::text())).truncate());
    });
}

/// A grouped block: a quiet fill, no outline.
pub fn card_frame() -> egui::Frame {
    let p = palette::current();
    egui::Frame::new()
        .fill(p.surface)
        .corner_radius(egui::CornerRadius::same(theme::radius_card()))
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Where `text` is drawn by `draw`, and its colour.
    fn drawn(text: &str, mut draw: impl FnMut(&mut Ui)) -> (Pos2, Color32) {
        let ctx = egui::Context::default();
        theme::install(&ctx, &palette::current());
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| draw(ui));
        out.textures_delta.clear();
        let found = out.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == text => {
                let color = t.galley.job.sections[0].format.color;
                Some((t.pos, if color == Color32::PLACEHOLDER { t.fallback_color } else { color }))
            }
            _ => None,
        });
        found.unwrap_or_else(|| panic!("{text:?} is not drawn"))
    }

    #[test]
    fn the_lines_of_a_card_line_up() {
        let mut stage = crate::testing::Stage::new(vec2(500.0, 200.0));
        stage.frame(vec![], &mut |ui, _| {
            kv_row(ui, "PID", "12");
            kv_row(ui, "Peak working set", "3 MB");
        });
        let left = |text: &str| stage.place(text).left();
        assert!((left("PID") - left("Peak working set")).abs() < 3.0);
        assert!((left("12") - left("3 MB")).abs() < 3.0);
    }

    #[test]
    fn titles_stand_out_from_the_text_under_them() {
        let empty = drawn("No playlists", |ui| empty_state(ui, Icon::Playlist, "No playlists", "Save some first."));
        assert_eq!(empty.1, palette::text());
        let error = drawn("Something went wrong", |ui| {
            failure(ui, &GengfiError::parse("home: response has no contents"));
        });
        assert_eq!(error.1, palette::text());
    }

    #[test]
    fn a_failure_is_clear_and_keeps_its_technical_reason_small() {
        let e = GengfiError::network("io: Connection refused (os error 61)");
        let mut show = |ui: &mut Ui| {
            failure(ui, &e);
        };
        drawn("No connection", &mut show);
        drawn(&messages::error(&e), &mut show);
        assert_eq!(drawn(&e.message, &mut show).1, palette::text_faint(), "for a bug report");
    }

    /// Clicks on `text` as drawn by `draw`; returns what `draw` answers then.
    fn click<T>(text: &str, mut draw: impl FnMut(&mut Ui) -> Option<T>) -> Option<T> {
        let at = drawn(text, |ui| {
            draw(ui);
        });
        let at = at.0 + vec2(3.0, 3.0);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let ctx = egui::Context::default();
        theme::install(&ctx, &palette::current());
        let mut answer = None;
        for events in [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)]] {
            let mut out = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| answer = draw(ui));
            out.textures_delta.clear();
        }
        answer
    }

    #[test]
    fn a_page_that_needs_an_account_offers_to_sign_in() {
        let signed_out = GengfiError::auth("sign in to YouTube Music first");
        assert_eq!(click("Sign in", |ui| failure(ui, &signed_out)), Some(Way::SignIn));
        assert_eq!(click("Retry", |ui| failure(ui, &signed_out)), Some(Way::Retry));
        assert_eq!(click("Retry", |ui| failure(ui, &GengfiError::network("down"))), Some(Way::Retry));
    }

    #[test]
    fn a_dialog_has_the_margins_of_a_window() {
        let ctx = egui::Context::default();
        theme::install(&ctx, &palette::current());
        let mut margin = 0.0;
        for _ in 0..2 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let shown = dialog(ui.ctx(), "test").show(ui.ctx(), |ui| ui.label("Rename").rect.left());
                margin = shown.inner - shown.response.rect.left();
            });
            out.textures_delta.clear();
        }
        assert!(margin >= 20.0, "{margin}");
    }

    #[test]
    fn a_title_followed_by_a_link_lines_up_with_the_others() {
        let plain = drawn("Albums", |ui| section_title(ui, "Albums"));
        let link = drawn("Albums", |ui| {
            section_title_with(ui, "Albums", |ui| {
                ui.label("See all");
            });
        });
        assert_eq!(plain.0.x, link.0.x);
    }

    /// Shows a list `height` points long in a 400-point window, scrolled by
    /// `offset`; returns whether it asks for its next page.
    fn asks(more: More, height: f32, offset: f32) -> bool {
        let mut asked = false;
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(300.0, 400.0));
        let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
        let mut out = egui::Context::default().run_ui(input, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).vertical_scroll_offset(offset).show(ui, |ui| {
                ui.allocate_space(vec2(100.0, height));
                asked |= load_more(ui, more);
            });
        });
        out.textures_delta.clear();
        asked
    }

    #[test]
    fn the_rest_of_a_list_loads_near_its_end() {
        assert!(!asks(More::Auto, 5000.0, 0.0), "the end is far away");
        assert!(asks(More::Auto, 5000.0, 4200.0), "before the end is reached: no waiting");
        assert!(asks(More::Auto, 100.0, 0.0), "a list shorter than the window");
        assert!(!asks(More::Loading, 100.0, 0.0), "one page at a time");
        assert!(!asks(More::Paused, 100.0, 0.0), "after a failure, only when asked");
    }
}
