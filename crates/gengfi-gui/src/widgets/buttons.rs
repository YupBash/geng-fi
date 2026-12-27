//! Icon buttons, text buttons, choices, switches and swatches (custom painted).
//!
//! They share one set of states: a quiet fill at rest, a lighter one under the
//! pointer, a stronger one while pressed, faint text when disabled, and an
//! accent ring for the keyboard focus. Only primary buttons take the accent.

use crate::i18n::tr;
use crate::theme::{self, Icon, palette};
use egui::{
    Align2, Color32, CornerRadius, CursorIcon, Pos2, Response, Role, Sense, Shape, Stroke, StrokeKind, Ui, Vec2,
    WidgetInfo, pos2, vec2,
};

/// Gives a custom-painted widget its role and name for screen readers
/// (Narrator, NVDA): without it an icon button is read as its glyph.
pub fn speak(response: &Response, role: Role, label: &str) {
    let enabled = response.enabled();
    response.widget_info(|| WidgetInfo::labeled(role, enabled, label));
}

/// Like [`speak`] for an on/off control (read as "on" or "off").
pub fn speak_toggle(response: &Response, role: Role, on: bool, label: &str) {
    let enabled = response.enabled();
    response.widget_info(|| WidgetInfo::selected(role, enabled, on, label));
}

/// The ring around the control the keyboard is on.
pub fn focus_ring(ui: &Ui, response: &Response, rect: egui::Rect, radius: impl Into<CornerRadius>) {
    if response.has_focus() {
        let stroke = Stroke::new(2.0, palette::accent());
        ui.painter().rect_stroke(rect.expand(1.0), radius, stroke, StrokeKind::Outside);
    }
}

/// Frameless icon button.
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
        let pressed = response.is_pointer_button_down_on() && enabled;
        if hovered || pressed {
            let p = palette::current();
            ui.painter().circle_filled(rect.center(), side / 2.0, if pressed { p.active } else { p.hover });
        }
        focus_ring(ui, &response, rect, CornerRadius::same(theme::RADIUS_PILL));
        let color = match (enabled, active, hovered) {
            (false, _, _) => palette::text_faint(),
            (true, true, _) => palette::accent(),
            (true, false, true) => palette::text(),
            (true, false, false) => palette::text_dim(),
        };
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon.glyph(), theme::icon_font(size), color);
        if active {
            // Small dot under active toggles (shuffle / repeat).
            ui.painter().circle_filled(rect.center_bottom() - vec2(0.0, 1.5), 1.6, palette::accent());
        }
    }
    speak(&response, Role::Button, tooltip);
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    if tooltip.is_empty() { response } else { response.on_hover_text(tooltip) }
}

/// Vertices of the play/pause glyph at morph `t` (0 = play triangle,
/// 1 = pause bars): two quads that slide between the two halves of the
/// triangle and the two bars, centered on `c` within a `s`×`s` box.
pub fn play_pause_quads(c: Pos2, s: f32, t: f32) -> [[Pos2; 4]; 2] {
    let t = t.clamp(0.0, 1.0);
    let h = s / 2.0;
    // Play: a triangle pointing right, nudged right to look optically centered.
    let (l, r, top, bottom) = (c.x - h * 0.78, c.x + h * 0.95, c.y - h, c.y + h);
    let m = (l + r) / 2.0;
    let mid_top = c.y - h / 2.0;
    let mid_bottom = c.y + h / 2.0;
    let play = [
        [pos2(l, top), pos2(m, mid_top), pos2(m, mid_bottom), pos2(l, bottom)],
        [pos2(m, mid_top), pos2(r, c.y), pos2(r, c.y), pos2(m, mid_bottom)],
    ];
    // Pause: two bars.
    let (bw, gap) = (s * 0.3, s * 0.22);
    let (l1, r2) = (c.x - gap / 2.0 - bw, c.x + gap / 2.0 + bw);
    let pause = [
        [pos2(l1, top), pos2(l1 + bw, top), pos2(l1 + bw, bottom), pos2(l1, bottom)],
        [pos2(r2 - bw, top), pos2(r2, top), pos2(r2, bottom), pos2(r2 - bw, bottom)],
    ];
    std::array::from_fn(|q| std::array::from_fn(|i| play[q][i].lerp(pause[q][i], t)))
}

/// The big round play/pause button: accent disc, black glyph that morphs
/// between play and pause. A ring turns around it while the music loads.
pub fn play_button(ui: &mut Ui, playing: bool, loading: bool, diameter: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(diameter), Sense::click());
    let t = ui.ctx().animate_bool_with_time(response.id.with("morph"), playing, crate::custom::anim(0.16));
    if ui.is_rect_visible(rect) {
        let fill = if response.hovered() { palette::accent_hover() } else { palette::accent() };
        let scale = if response.is_pointer_button_down_on() { 0.95 } else { 1.0 };
        ui.painter().circle_filled(rect.center(), diameter / 2.0 * scale, fill);
        for quad in play_pause_quads(rect.center(), diameter * 0.36 * scale, t) {
            ui.painter().add(Shape::convex_polygon(quad.to_vec(), palette::on_accent(), Stroke::NONE));
        }
        focus_ring(ui, &response, rect, CornerRadius::same(theme::RADIUS_PILL));
        if loading {
            loading_ring(ui, rect.center(), diameter / 2.0 + 4.0);
        }
    }
    let tip = if playing { tr("Pause (Space)") } else { tr("Play (Space)") };
    speak(&response, Role::Button, tip);
    response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip)
}

/// An arc turning on a hairline circle, once a second.
fn loading_ring(ui: &Ui, center: Pos2, radius: f32) {
    const ARC: f32 = 0.28 * std::f32::consts::TAU;
    let start = ui.input(|i| i.time).fract() as f32 * std::f32::consts::TAU;
    let points = (0..=24).map(|i| center + radius * Vec2::angled(start + ARC * i as f32 / 24.0)).collect();
    ui.painter().circle_stroke(center, radius, Stroke::new(1.0, palette::hairline_strong()));
    ui.painter().add(Shape::line(points, Stroke::new(2.0, palette::accent())));
    ui.ctx().request_repaint();
}

/// Button with an optional leading icon. `primary` uses the accent fill.
pub fn pill_button(ui: &mut Ui, icon: Option<Icon>, label: &str, primary: bool) -> Response {
    text_button(ui, icon, label, primary, theme::size::LABEL, theme::CONTROL_HEIGHT)
}

/// Width a [`pill_button`] without an icon takes.
pub fn pill_width(ui: &Ui, label: &str) -> f32 {
    let galley = ui.painter().layout_no_wrap(label.to_owned(), theme::strong(theme::size::LABEL), Color32::PLACEHOLDER);
    galley.size().x + 2.0 * theme::space::L
}

/// The one thing to do on a page (e.g. "Sign in with browser").
pub fn big_button(ui: &mut Ui, icon: Option<Icon>, label: &str) -> Response {
    text_button(ui, icon, label, true, theme::size::BODY, 44.0)
}

fn text_button(ui: &mut Ui, icon: Option<Icon>, label: &str, primary: bool, font_size: f32, height: f32) -> Response {
    let galley = ui.painter().layout_no_wrap(label.to_owned(), theme::strong(font_size), Color32::PLACEHOLDER);
    let icon_w = if icon.is_some() { font_size + theme::space::S } else { 0.0 };
    let pad = if height > theme::CONTROL_HEIGHT_SMALL { theme::space::L } else { theme::space::M };
    let size = vec2(galley.size().x + icon_w + 2.0 * pad, height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let enabled = ui.is_enabled();
        let hovered = response.hovered() && enabled;
        let pressed = response.is_pointer_button_down_on() && enabled;
        let p = palette::current();
        let (fill, fg) = match (enabled, primary) {
            (false, _) => (p.hover, p.text_faint),
            (true, true) if pressed => (p.accent.gamma_multiply(0.85), p.on_accent),
            (true, true) => (if hovered { p.accent_hover } else { p.accent }, p.on_accent),
            (true, false) if pressed => (p.hairline_strong, p.text),
            (true, false) => (if hovered { p.active } else { p.control }, p.text),
        };
        let radius = theme::radius_control();
        ui.painter().rect_filled(rect, radius, fill);
        focus_ring(ui, &response, rect, radius);
        let mut x = rect.left() + pad;
        if let Some(icon) = icon {
            ui.painter().text(
                pos2(x + font_size * 0.5, rect.center().y),
                Align2::CENTER_CENTER,
                icon.glyph(),
                theme::icon_font(font_size),
                fg,
            );
            x += icon_w;
        }
        ui.painter().galley(pos2(x, rect.center().y - galley.size().y / 2.0), galley, fg);
    }
    speak(&response, Role::Button, label);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// Accent "+ label" button the height of a [`chip`], for the end of a row of
/// chips.
pub fn chip_add(ui: &mut Ui, label: &str) -> Response {
    text_button(ui, Some(Icon::Add), label, true, theme::size::SECONDARY, theme::CONTROL_HEIGHT_SMALL)
}

/// Width of a [`chip`]: that of its label once selected, or the choices next
/// to it would move.
pub fn chip_width(ui: &Ui, label: &str) -> f32 {
    let size = |font| ui.painter().layout_no_wrap(label.to_owned(), font, Color32::PLACEHOLDER).size().x;
    let label = size(theme::strong(theme::size::SECONDARY)).max(size(theme::regular(theme::size::SECONDARY)));
    label + 2.0 * theme::space::M
}

/// One of a few choices ("Songs", "Albums", ...): plain text, filled when it
/// is the current one.
pub fn chip(ui: &mut Ui, label: &str, selected: bool) -> Response {
    let font = if selected { theme::strong(theme::size::SECONDARY) } else { theme::regular(theme::size::SECONDARY) };
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, Color32::PLACEHOLDER);
    let size = vec2(chip_width(ui, label), theme::CONTROL_HEIGHT_SMALL);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let p = palette::current();
        let hovered = response.hovered() && ui.is_enabled();
        let (fill, fg) = match (selected, hovered) {
            (true, _) => (p.text, p.bg),
            (false, true) => (p.active, p.text),
            (false, false) => (p.hover, p.text_dim),
        };
        let fg = if ui.is_enabled() { fg } else { p.text_faint };
        let radius = theme::radius_control();
        ui.painter().rect_filled(rect, radius, fill);
        focus_ring(ui, &response, rect, radius);
        ui.painter().galley(rect.center() - galley.size() / 2.0, galley, fg);
    }
    speak_toggle(&response, Role::Button, selected, label);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// On/off switch (pill track, accent when on). Returns a response that is
/// `clicked()` when toggled; the caller flips the value. `label` (the text
/// next to it) is what screen readers read.
pub fn switch(ui: &mut Ui, on: bool, label: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(38.0, 22.0), Sense::click());
    let t = ui.ctx().animate_bool_with_time(response.id, on, crate::custom::anim(0.14));
    if ui.is_rect_visible(rect) {
        let p = palette::current();
        let enabled = ui.is_enabled();
        let off = if response.hovered() && enabled { p.hairline_strong } else { p.active };
        let on_fill = if enabled { p.accent } else { p.accent.gamma_multiply(0.45) };
        let radius = CornerRadius::same(theme::RADIUS_PILL);
        ui.painter().rect_filled(rect, radius, crate::color::lerp(off, on_fill, t));
        focus_ring(ui, &response, rect, radius);
        let r = rect.height() / 2.0 - 4.0;
        let x = egui::lerp(rect.left() + 4.0 + r..=rect.right() - 4.0 - r, t);
        let knob = crate::color::lerp(if enabled { p.text } else { p.text_faint }, p.on_accent, t);
        ui.painter().circle_filled(pos2(x, rect.center().y), r, knob);
    }
    speak_toggle(&response, Role::Switch, on, label);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// Round color swatch; `selected` draws a ring around it.
pub fn swatch(ui: &mut Ui, color: Color32, selected: bool, tooltip: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let c = rect.center();
        ui.painter().circle_filled(c, 10.0, color);
        if selected {
            ui.painter().circle_stroke(c, 14.0, Stroke::new(1.5, palette::text()));
        } else if response.hovered() {
            ui.painter().circle_stroke(c, 14.0, Stroke::new(1.0, palette::hairline_strong()));
        }
    }
    speak_toggle(&response, Role::RadioButton, selected, tooltip);
    response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tooltip)
}

/// Text that behaves like a link (brightens and underlines on hover).
pub fn text_link(ui: &mut Ui, text: &str, font: egui::FontId, color: Color32) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, color);
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::click());
    if ui.is_rect_visible(rect) {
        let hovered = response.hovered() || response.has_focus();
        let color = if hovered { palette::text() } else { color };
        ui.painter().galley_with_override_text_color(rect.min, galley, color);
        if hovered {
            ui.painter().hline(rect.x_range(), rect.bottom() - 1.0, Stroke::new(1.0, color));
        }
    }
    speak(&response, Role::Link, text);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn play_pause_morph_endpoints() {
        let c = pos2(50.0, 50.0);
        let play = play_pause_quads(c, 20.0, 0.0);
        // The play glyph's right quad collapses to the triangle tip.
        assert_eq!(play[1][1], play[1][2]);
        assert!(play[1][1].x > c.x);
        let pause = play_pause_quads(c, 20.0, 1.0);
        // Two separate, equally wide bars around the center.
        assert!(pause[0][1].x < c.x && pause[1][0].x > c.x);
        let w0 = pause[0][1].x - pause[0][0].x;
        let w1 = pause[1][1].x - pause[1][0].x;
        assert!((w0 - w1).abs() < 1e-4);
        // Halfway is between both.
        let mid = play_pause_quads(c, 20.0, 0.5);
        assert!(mid[1][1].x < play[1][1].x && mid[1][1].x > pause[1][1].x - 1e-3);
    }

    /// What the play button looks like, a quarter of a second later each time.
    fn play_button_looks(loading: bool) -> Vec<String> {
        let ctx = egui::Context::default();
        theme::install(&ctx, &palette::current());
        let look = |i: u32| {
            let input = egui::RawInput { time: Some(1.0 + f64::from(i) * 0.25), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                play_button(ui, true, loading, 42.0);
            });
            out.textures_delta.clear();
            format!("{:?}", out.shapes)
        };
        (0..4).map(look).skip(2).collect()
    }

    #[test]
    fn the_play_button_moves_while_the_music_loads() {
        let still = play_button_looks(false);
        assert_eq!(still[0], still[1]);
        let loading = play_button_looks(true);
        assert_ne!(loading[0], still[0]);
        assert_ne!(loading[0], loading[1]);
    }

    /// Screen readers get the role and the name of the painted widgets.
    #[test]
    fn icon_buttons_are_named_for_screen_readers() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut nodes = Vec::new();
        for _ in 0..2 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                icon_button(ui, Icon::Volume, 14.0, "Mute (M)");
                switch(ui, true, "Shuffle");
                crate::widgets::slider::thin_slider(ui, "volume", 0.4, 100.0, "Volume");
            });
            out.textures_delta.clear();
            if let Some(update) = out.platform_output.accesskit_update {
                nodes.extend(update.nodes.into_iter().map(|(_, node)| node));
            }
        }
        let find = |label: &str| nodes.iter().rev().find(|n| n.label() == Some(label)).map(|n| n.role());
        assert_eq!(find("Mute (M)"), Some(Role::Button));
        assert_eq!(find("Shuffle"), Some(Role::Switch));
        assert_eq!(find("Volume"), Some(Role::Slider));
    }
}
