//! Visual identity: quiet black or charcoal surfaces separated by hairlines,
//! one dynamic accent ("Ghost" violet by default), Bricolage Grotesque titles
//! over Segoe UI text, the slur as the signature shape and the ghost mascot
//! ([`logo`]) as the logo.

pub mod fonts;
mod icon;
pub mod logo;
pub mod palette;
pub mod transition;

pub use fonts::{FontReport, display, icon_font, regular, strong};
pub use icon::Icon;
pub use palette::{AccentMode, Palette, ThemeKind};

use egui::{Color32, CornerRadius, FontId, Margin, Shadow, Stroke, TextStyle, Visuals};
use std::sync::Arc;

/// Type scale (points). Every text of the app is one of these sizes, except
/// the lyrics, whose size is a setting.
pub mod size {
    /// The song on the Now playing page, the name on an artist page.
    pub const HERO: f32 = 38.0;
    pub const PAGE_TITLE: f32 = 28.0;
    pub const SECTION: f32 = 19.0;
    pub const BODY: f32 = 15.0;
    /// Buttons, list rows, navigation.
    pub const LABEL: f32 = 14.0;
    pub const SECONDARY: f32 = 13.0;
    pub const CAPTION: f32 = 12.0;
}

/// Spacing scale (points): everything sits on a 4-point grid.
pub mod space {
    pub const XS: f32 = 4.0;
    pub const S: f32 = 8.0;
    pub const M: f32 = 12.0;
    pub const L: f32 = 16.0;
    pub const XL: f32 = 24.0;
    pub const XXL: f32 = 32.0;
    pub const XXXL: f32 = 48.0;
}

/// Height of buttons, fields and segmented choices.
pub const CONTROL_HEIGHT: f32 = 36.0;
/// Height of the smaller controls: filters, sort orders, actions in a row.
pub const CONTROL_HEIGHT_SMALL: f32 = 32.0;

/// Radius of buttons, fields and highlighted rows (follows the corners setting).
pub fn radius_control() -> CornerRadius {
    CornerRadius::same(crate::custom::control_radius())
}

/// Cover radius chosen in Settings (corners).
pub fn radius_art() -> u8 {
    crate::custom::art_radius()
}

/// Card radius chosen in Settings (corners).
pub fn radius_card() -> u8 {
    crate::custom::card_radius()
}
pub const RADIUS_DIALOG: u8 = 12;
/// Only for what is round by nature: switch tracks, progress lines, dots.
pub const RADIUS_PILL: u8 = 255;

pub const GAP: f32 = space::L;
pub const PAGE_MARGIN: i8 = 32;
/// Duration of egui's own transitions at the normal animation speed.
pub const ANIMATION_SECS: f32 = 0.14;

/// Loads the fonts and applies text styles and the default palette. Call once at startup.
pub fn install(ctx: &egui::Context, palette: &Palette) -> FontReport {
    let (defs, report) = fonts::definitions();
    ctx.set_fonts(defs);
    ctx.add_font_provider(Arc::new(fonts::SystemFallback::default()));
    ctx.set_theme(egui::Theme::Dark);
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        style.text_styles = [
            (TextStyle::Small, regular(size::CAPTION)),
            (TextStyle::Body, regular(size::BODY)),
            (TextStyle::Button, regular(size::LABEL)),
            (TextStyle::Monospace, FontId::monospace(13.0)),
            (TextStyle::Heading, display(size::PAGE_TITLE)),
        ]
        .into();
        style.interaction.selectable_labels = false;
        style.interaction.tooltip_delay = 0.35;
        style.animation_time = ANIMATION_SECS;

        let s = &mut style.spacing;
        s.item_spacing = egui::vec2(8.0, 6.0);
        s.button_padding = egui::vec2(14.0, 6.0);
        s.interact_size = egui::vec2(32.0, 30.0);
        s.slider_rail_height = 2.0;
        s.window_margin = Margin::same(20);
        s.menu_margin = Margin::same(6);
        s.scroll = egui::style::ScrollStyle::floating();
        s.scroll.bar_width = 6.0;
    });
    apply_palette(ctx, palette);
    report
}

/// A title: the display font, in the main text colour (labels are dim).
pub fn title(text: impl Into<String>, size: f32) -> egui::RichText {
    egui::RichText::new(text).font(display(size)).color(palette::text())
}

/// Installs `p` as the current palette and maps it onto egui's visuals.
/// Cheap enough to run on every frame of a transition.
pub fn apply_palette(ctx: &egui::Context, p: &Palette) {
    palette::set_current(*p);
    ctx.style_mut_of(egui::Theme::Dark, |style| apply_visuals(&mut style.visuals, p));
}

fn apply_visuals(v: &mut Visuals, p: &Palette) {
    v.dark_mode = !p.kind.is_light();
    v.override_text_color = None;
    v.panel_fill = p.bg;
    v.window_fill = p.raised;
    v.window_stroke = Stroke::new(1.0, p.hairline_strong);
    v.window_corner_radius = CornerRadius::same(RADIUS_DIALOG);
    v.menu_corner_radius = CornerRadius::same(RADIUS_DIALOG);
    // Shadows are invisible on pure black: only the Dark theme gets them.
    if p.is_true_black() {
        v.window_shadow = Shadow::NONE;
        v.popup_shadow = Shadow::NONE;
    } else {
        let (window, popup) = if p.kind.is_light() { (40, 32) } else { (110, 90) };
        v.window_shadow = Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(window) };
        v.popup_shadow = Shadow { offset: [0, 4], blur: 14, spread: 0, color: Color32::from_black_alpha(popup) };
    }
    v.extreme_bg_color = p.field;
    v.text_edit_bg_color = Some(p.field);
    v.faint_bg_color = p.surface;
    v.code_bg_color = p.surface;
    v.hyperlink_color = p.accent;
    v.warn_fg_color = p.accent;
    v.error_fg_color = p.danger;
    v.selection.bg_fill = p.accent.gamma_multiply(0.32);
    // Focus ring and text cursor: the accent.
    v.selection.stroke = Stroke::new(1.0, p.accent);
    v.text_cursor.stroke = Stroke::new(2.0, p.accent);
    // A blinking cursor forces a repaint every half second: keep it still.
    v.text_cursor.blink = false;
    v.slider_trailing_fill = true;
    v.striped = false;
    v.indent_has_left_vline = false;
    v.handle_shape = egui::style::HandleShape::Circle;

    let radius = radius_control();
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.bg;
    w.noninteractive.weak_bg_fill = p.surface;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.hairline);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text_dim);
    w.noninteractive.corner_radius = radius;
    // Frameless at rest; hover and press fill the shape.
    for (state, fill, stroke, fg) in [
        (&mut w.inactive, Color32::TRANSPARENT, Color32::TRANSPARENT, p.text),
        (&mut w.hovered, p.hover, Color32::TRANSPARENT, p.text),
        (&mut w.active, p.active, Color32::TRANSPARENT, p.text),
        (&mut w.open, p.hover, Color32::TRANSPARENT, p.text),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::new(1.0, stroke);
        state.fg_stroke = Stroke::new(1.5, fg);
        state.corner_radius = radius;
        state.expansion = 0.0;
    }
    // Slider rails and checkbox boxes.
    w.inactive.bg_fill = p.hairline_strong;
}

/// A deterministic muted color derived from a string (artwork placeholders).
pub fn placeholder_color(seed: &str) -> Color32 {
    let mut h: u32 = 2_166_136_261;
    for b in seed.bytes() {
        h = (h ^ u32::from(b)).wrapping_mul(16_777_619);
    }
    let hue = (h % 360) as f32 / 360.0;
    Color32::from(egui::ecolor::Hsva::new(hue, 0.30, 0.20, 1.0))
}

/// Size of the RGBA window icon.
pub const WINDOW_ICON_SIZE: u32 = 64;

/// The RGBA window icon: the Geng-fi logo (white lines, dark outline, no background).
pub fn window_icon() -> egui::IconData {
    egui::IconData { rgba: logo::rasterize(WINDOW_ICON_SIZE), width: WINDOW_ICON_SIZE, height: WINDOW_ICON_SIZE }
}

/// `builder` with the window icon, except on macOS: there a window icon
/// becomes the Dock icon, and the app's own (the logo on its tile, from
/// Geng-fi.app) is the right one. Leaving the icon out isn't enough: eframe
/// then puts its own (the egui logo) in the Dock. An empty icon is the way to
/// say "none" (eframe and egui-winit skip it).
pub fn with_window_icon(builder: egui::ViewportBuilder) -> egui::ViewportBuilder {
    if cfg!(target_os = "macos") {
        return builder.with_icon(std::sync::Arc::new(egui::IconData::default()));
    }
    static ICON: std::sync::OnceLock<std::sync::Arc<egui::IconData>> = std::sync::OnceLock::new();
    builder.with_icon(ICON.get_or_init(|| std::sync::Arc::new(window_icon())).clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholder_is_deterministic() {
        assert_eq!(placeholder_color("Daft Punk"), placeholder_color("Daft Punk"));
        assert_eq!(placeholder_color("x").a(), 255);
    }

    #[test]
    fn icon_shape() {
        let icon = window_icon();
        let n = WINDOW_ICON_SIZE as usize;
        assert_eq!(icon.rgba.len(), n * n * 4);
        assert_eq!(icon.rgba[3], 0, "corner is transparent");
        assert!(icon.rgba.chunks(4).any(|p| p[3] == 255 && p[..3] == [255, 255, 255]), "white lines");
    }

    #[test]
    fn type_scale_is_ordered() {
        let scale =
            [size::HERO, size::PAGE_TITLE, size::SECTION, size::BODY, size::LABEL, size::SECONDARY, size::CAPTION];
        assert!(scale.windows(2).all(|w| w[0] > w[1]));
    }

    #[test]
    fn visuals_follow_the_palette() {
        let mut v = Visuals::dark();
        apply_visuals(&mut v, &Palette::new(ThemeKind::TrueBlack, palette::ICE));
        assert_eq!(v.panel_fill, Color32::BLACK);
        assert_eq!(v.window_shadow, Shadow::NONE);
        assert_eq!(v.selection.stroke.color, palette::ICE);
        apply_visuals(&mut v, &Palette::new(ThemeKind::Dark, palette::ICE));
        assert_eq!(v.panel_fill, Color32::from_rgb(0x14, 0x14, 0x16));
        assert_ne!(v.window_shadow, Shadow::NONE);
    }
}
