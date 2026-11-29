//! Visual identity: quiet black or charcoal surfaces separated by hairlines,
//! one dynamic accent, Bricolage Grotesque titles over Segoe UI text, and the
//! legato slur as the single signature shape.

pub mod fonts;
mod icon;
pub mod palette;
pub mod transition;

pub use fonts::{FontReport, display, icon_font, regular, strong};
pub use icon::Icon;
pub use palette::{AccentMode, Palette, ThemeKind};

use egui::{Color32, CornerRadius, FontId, Margin, Shadow, Stroke, TextStyle, Visuals};
use std::sync::Arc;

/// Type scale (points).
pub mod size {
    pub const PAGE_TITLE: f32 = 28.0;
    pub const SECTION: f32 = 18.0;
    pub const BODY: f32 = 15.0;
    pub const SECONDARY: f32 = 13.0;
    pub const CAPTION: f32 = 11.5;
}

/// Corner radii.
pub const RADIUS_ART: u8 = 6;
pub const RADIUS_DIALOG: u8 = 12;
pub const RADIUS_PILL: u8 = 255;

/// Spacing unit used across views.
pub const GAP: f32 = 16.0;
pub const PAGE_MARGIN: i8 = 32;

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
            (TextStyle::Button, regular(14.0)),
            (TextStyle::Monospace, FontId::monospace(13.0)),
            (TextStyle::Heading, display(size::PAGE_TITLE)),
        ]
        .into();
        style.interaction.selectable_labels = false;
        style.interaction.tooltip_delay = 0.35;
        style.animation_time = 0.14;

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

/// Installs `p` as the current palette and maps it onto egui's visuals.
/// Cheap enough to run on every frame of a transition.
pub fn apply_palette(ctx: &egui::Context, p: &Palette) {
    palette::set_current(*p);
    ctx.style_mut_of(egui::Theme::Dark, |style| apply_visuals(&mut style.visuals, p));
}

fn apply_visuals(v: &mut Visuals, p: &Palette) {
    v.dark_mode = true;
    v.override_text_color = None;
    v.panel_fill = p.bg;
    v.window_fill = p.raised;
    v.window_stroke = Stroke::new(1.0, p.hairline_strong);
    v.window_corner_radius = CornerRadius::same(RADIUS_DIALOG);
    v.menu_corner_radius = CornerRadius::same(10);
    // Shadows are invisible on pure black: only the Dark theme gets them.
    if p.is_true_black() {
        v.window_shadow = Shadow::NONE;
        v.popup_shadow = Shadow::NONE;
    } else {
        v.window_shadow = Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(110) };
        v.popup_shadow = Shadow { offset: [0, 4], blur: 14, spread: 0, color: Color32::from_black_alpha(90) };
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

    let radius = CornerRadius::same(8);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.bg;
    w.noninteractive.weak_bg_fill = p.surface;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.hairline);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text_dim);
    w.noninteractive.corner_radius = radius;
    // Frameless at rest; hover brightens the text and draws a hairline.
    for (state, fill, stroke, fg) in [
        (&mut w.inactive, Color32::TRANSPARENT, p.hairline, p.text),
        (&mut w.hovered, p.hover, p.hairline_strong, p.text),
        (&mut w.active, p.active, p.hairline_strong, p.text),
        (&mut w.open, p.hover, p.hairline, p.text),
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

/// The 32×32 RGBA window icon: the logo mark (a slur over an eighth note) in
/// brass on a black disc.
pub fn window_icon() -> egui::IconData {
    const N: usize = 32;
    let mut rgba = vec![0u8; N * N * 4];
    let ink = palette::BRASS;
    for y in 0..N {
        for x in 0..N {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let (dx, dy) = (fx - 16.0, fy - 16.0);
            let disc = (15.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0);
            if disc <= 0.0 {
                continue;
            }
            // Slur: a band of a large circle, above the note.
            let (cx, cy, r) = (16.0, 27.0, 17.0);
            let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
            let slur = (1.4 - (d - r).abs()).clamp(0.0, 1.0) * f32::from(u8::from((6.0..=26.0).contains(&fx) && fy < 15.0));
            // Eighth note: head, stem, flag.
            let head = ((fx - 13.0).powi(2) / 10.0 + (fy - 23.0).powi(2) / 6.0) <= 1.0;
            let stem = (15.2..=16.8).contains(&fx) && (13.0..=23.0).contains(&fy);
            let flag = (16.8..=20.5).contains(&fx) && (13.0..=15.6).contains(&(fy - (fx - 16.8) * 0.7));
            let note = f32::from(u8::from(head || stem || flag));
            let k = slur.max(note);
            let mix = |a: u8| (f32::from(a) * k).round() as u8;
            let i = (y * N + x) * 4;
            rgba[i] = mix(ink.r());
            rgba[i + 1] = mix(ink.g());
            rgba[i + 2] = mix(ink.b());
            rgba[i + 3] = (disc * 255.0) as u8;
        }
    }
    egui::IconData { rgba, width: N as u32, height: N as u32 }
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
        assert_eq!(icon.rgba.len(), 32 * 32 * 4);
        assert_eq!(icon.rgba[3], 0, "corner is transparent");
        let center = (16 * 32 + 16) * 4;
        assert_eq!(icon.rgba[center + 3], 255);
        // The note head is drawn in brass.
        let head = (23 * 32 + 13) * 4;
        assert_eq!(&icon.rgba[head..head + 3], &[0xE3, 0xA9, 0x48]);
    }

    #[test]
    fn type_scale_is_ordered() {
        let scale = [size::PAGE_TITLE, size::SECTION, size::BODY, size::SECONDARY, size::CAPTION];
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
