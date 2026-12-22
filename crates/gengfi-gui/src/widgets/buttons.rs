//! Icon buttons, pill buttons, chips, switches and swatches (custom painted).
//!
//! At rest everything is frameless; hover brightens the foreground and draws
//! a hairline. Only primary buttons are filled (with the accent).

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

/// Round, frameless icon button.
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
            if p.is_true_black() {
                ui.painter().circle_stroke(rect.center(), side / 2.0 - 0.5, Stroke::new(1.0, p.hairline));
            } else {
                ui.painter().circle_filled(rect.center(), side / 2.0, if pressed { p.active } else { p.hover });
            }
        }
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

/// Pill-shaped button with an optional leading icon. `primary` uses the accent fill.
pub fn pill_button(ui: &mut Ui, icon: Option<Icon>, label: &str, primary: bool) -> Response {
    pill_button_sized(ui, icon, label, primary, 14.0, 36.0)
}

/// Large primary call-to-action pill (e.g. "Sign in with browser").
pub fn big_button(ui: &mut Ui, icon: Option<Icon>, label: &str) -> Response {
    pill_button_sized(ui, icon, label, true, 16.0, 46.0)
}

fn pill_button_sized(
    ui: &mut Ui,
    icon: Option<Icon>,
    label: &str,
    primary: bool,
    font_size: f32,
    height: f32,
) -> Response {
    let font = theme::strong(font_size);
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, Color32::PLACEHOLDER);
    let icon_w = if icon.is_some() { font_size * 1.5 } else { 0.0 };
    let pad = height * 0.55;
    let size = vec2(galley.size().x + icon_w + 2.0 * pad, height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let enabled = ui.is_enabled();
        let hovered = response.hovered() && enabled;
        let p = palette::current();
        let (fill, fg, stroke) = match (primary, hovered) {
            (true, false) => (p.accent, p.on_accent, Stroke::NONE),
            (true, true) => (p.accent_hover, p.on_accent, Stroke::NONE),
            (false, false) => (Color32::TRANSPARENT, p.text, Stroke::new(1.0, p.hairline_strong)),
            (false, true) => {
                (if p.is_true_black() { Color32::TRANSPARENT } else { p.hover }, p.text, Stroke::new(1.0, p.text_dim))
            }
        };
        let (fill, fg) = if enabled {
            (fill, fg)
        } else if primary {
            (p.hairline_strong, p.text_faint)
        } else {
            (fill, p.text_faint)
        };
        ui.painter().rect(rect, CornerRadius::same(theme::RADIUS_PILL), fill, stroke, StrokeKind::Inside);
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
/// chips: it lines up with them, and its icon and text are centred as one.
pub fn chip_add(ui: &mut Ui, label: &str) -> Response {
    let font = theme::strong(theme::size::SECONDARY + 0.5);
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font.clone(), Color32::PLACEHOLDER);
    let icon_size = font.size;
    let gap = 6.0;
    let content_w = icon_size + gap + galley.size().x;
    let (rect, response) = ui.allocate_exact_size(vec2(content_w + 28.0, 30.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let p = palette::current();
        let fill = if response.hovered() { p.accent_hover } else { p.accent };
        ui.painter().rect_filled(rect, CornerRadius::same(theme::RADIUS_PILL), fill);
        let left = rect.center().x - content_w / 2.0;
        ui.painter().text(
            pos2(left + icon_size / 2.0, rect.center().y),
            Align2::CENTER_CENTER,
            Icon::Add.glyph(),
            theme::icon_font(icon_size),
            p.on_accent,
        );
        ui.painter().galley(pos2(left + icon_size + gap, rect.center().y - galley.size().y / 2.0), galley, p.on_accent);
    }
    speak(&response, Role::Button, label);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// Pill-shaped filter chip ("Songs", "Albums", ...). Selected = inverted.
pub fn chip(ui: &mut Ui, label: &str, selected: bool) -> Response {
    let galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        theme::regular(theme::size::SECONDARY + 0.5),
        Color32::PLACEHOLDER,
    );
    let size = vec2(galley.size().x + 28.0, 30.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let p = palette::current();
        let (fill, fg, stroke) = if selected {
            (p.text, p.bg, Stroke::NONE)
        } else if response.hovered() {
            (Color32::TRANSPARENT, p.text, Stroke::new(1.0, p.text_dim))
        } else {
            (Color32::TRANSPARENT, p.text_dim, Stroke::new(1.0, p.hairline_strong))
        };
        ui.painter().rect(rect, CornerRadius::same(theme::RADIUS_PILL), fill, stroke, StrokeKind::Inside);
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
        let track = crate::color::lerp(Color32::TRANSPARENT, p.accent, t);
        let stroke = if on {
            Stroke::NONE
        } else {
            Stroke::new(1.0, if response.hovered() { p.text_dim } else { p.hairline_strong })
        };
        ui.painter().rect(rect, CornerRadius::same(theme::RADIUS_PILL), track, stroke, StrokeKind::Inside);
        let r = rect.height() / 2.0 - 4.0;
        let x = egui::lerp(rect.left() + 4.0 + r..=rect.right() - 4.0 - r, t);
        let knob = crate::color::lerp(p.text_dim, p.on_accent, t);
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
        let hovered = response.hovered();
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
