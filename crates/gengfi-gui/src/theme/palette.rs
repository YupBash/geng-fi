//! Color tokens. Two theme token sets ("True black" for OLED screens and
//! "Dark" for LCDs) plus one dynamic accent.
//!
//! Views read the colors of the current frame through the accessor functions
//! (`palette::text()`, `palette::accent()`...). The app installs the palette
//! once per frame with [`set_current`] (it changes only on theme or accent
//! transitions); the UI runs on one thread, so the storage is thread-local.

use crate::color;
use crate::i18n::tr;
use egui::Color32;
use serde::{Deserialize, Serialize};
use std::cell::Cell;

/// Default and fallback accent: "Ghost" violet (7.7:1 on black, 6.3:1 on
/// `#1B1B1F`, so it is never clamped).
pub const GHOST: Color32 = Color32::from_rgb(0xA7, 0x8B, 0xFA);
/// Optional swatch: "brass".
pub const BRASS: Color32 = Color32::from_rgb(0xE3, 0xA9, 0x48);
pub const ICE: Color32 = Color32::from_rgb(0x7F, 0xB2, 0xFF);
pub const ROSE: Color32 = Color32::from_rgb(0xF0, 0x7C, 0xA0);
pub const MINT: Color32 = Color32::from_rgb(0x5F, 0xD3, 0xA6);

/// Minimum contrast of the accent against the background (WCAG AA, body text).
pub const ACCENT_MIN_CONTRAST: f32 = 4.5;
/// The lightest surface an accent sits on (the Dark theme's panels).
pub const LIGHTEST_PANEL: Color32 = Color32::from_rgb(0x1B, 0x1B, 0x1F);

/// Background theme.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeKind {
    /// Pure black everywhere (OLED): separation by hairlines and spacing only.
    #[default]
    TrueBlack,
    /// Charcoal surfaces for LCD screens.
    Dark,
    /// Light surfaces, dark text.
    Light,
    /// Your own background, panel and text colors.
    Custom(CustomTheme),
}

/// The three base colors of a custom theme (`0xRRGGBB`); the other tokens derive from them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomTheme {
    pub background: u32,
    pub panels: u32,
    pub text: u32,
}

impl CustomTheme {
    /// Ready-made custom themes: (name, theme).
    pub fn presets() -> [(&'static str, CustomTheme); 5] {
        let t = |background, panels, text| CustomTheme { background, panels, text };
        [
            (tr("Midnight"), t(0x0B1020, 0x121A30, 0xE6EAF5)),
            (tr("Forest"), t(0x0E1A14, 0x14241B, 0xE3F0E6)),
            (tr("Wine"), t(0x1A0E14, 0x26141D, 0xF3E4EA)),
            (tr("Coffee"), t(0x1C1612, 0x261E18, 0xF0E6DC)),
            (tr("Paper"), t(0xF5EFE3, 0xFBF7EF, 0x2A241C)),
        ]
    }

    pub fn is_light(self) -> bool {
        color::luminance(rgb_color(self.background)) > 0.4
    }
}

impl ThemeKind {
    pub const ALL: [ThemeKind; 3] = [ThemeKind::TrueBlack, ThemeKind::Dark, ThemeKind::Light];

    /// Dark text on light surfaces.
    pub fn is_light(self) -> bool {
        match self {
            ThemeKind::Light => true,
            ThemeKind::Custom(c) => c.is_light(),
            ThemeKind::TrueBlack | ThemeKind::Dark => false,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ThemeKind::TrueBlack => tr("True black"),
            ThemeKind::Dark => tr("Dark"),
            ThemeKind::Light => tr("Light"),
            ThemeKind::Custom(_) => tr("Custom"),
        }
    }
}

/// Where the accent comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AccentMode {
    /// The "Ghost" violet (default).
    #[default]
    Ghost,
    /// Dominant vivid color of the current track's artwork (Ghost violet when there is none).
    FromArtwork,
    Brass,
    Ice,
    Rose,
    Mint,
    /// Any color, as `0xRRGGBB`.
    Custom(u32),
}

impl AccentMode {
    /// The fixed swatches, in display order.
    pub const SWATCHES: [AccentMode; 5] =
        [AccentMode::Ghost, AccentMode::Brass, AccentMode::Ice, AccentMode::Rose, AccentMode::Mint];

    pub fn label(self) -> &'static str {
        match self {
            AccentMode::Ghost => tr("Ghost"),
            AccentMode::FromArtwork => tr("From artwork"),
            AccentMode::Brass => tr("Brass"),
            AccentMode::Ice => tr("Ice"),
            AccentMode::Rose => tr("Rose"),
            AccentMode::Mint => tr("Mint"),
            AccentMode::Custom(_) => tr("Custom"),
        }
    }

    /// The fixed color of a swatch (`None` for [`AccentMode::FromArtwork`]).
    pub fn fixed(self) -> Option<Color32> {
        match self {
            AccentMode::FromArtwork => None,
            AccentMode::Ghost => Some(GHOST),
            AccentMode::Brass => Some(BRASS),
            AccentMode::Ice => Some(ICE),
            AccentMode::Rose => Some(ROSE),
            AccentMode::Mint => Some(MINT),
            AccentMode::Custom(rgb) => Some(rgb_color(rgb)),
        }
    }
}

/// Every color token of one frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub kind: ThemeKind,
    /// Page background.
    pub bg: Color32,
    /// Sidebar, player bar and side panels.
    pub panel: Color32,
    /// Popups, menus and dialogs.
    pub raised: Color32,
    /// Grouped blocks, placeholders.
    pub surface: Color32,
    /// Hover fill of rows and small buttons (very subtle in True black).
    pub hover: Color32,
    /// Selected row / pressed fill.
    pub active: Color32,
    /// Buttons at rest, segmented choices.
    pub control: Color32,
    /// Text field background.
    pub field: Color32,
    /// 1 px separators and outlines.
    pub hairline: Color32,
    /// Hairline of hovered or focused elements.
    pub hairline_strong: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    pub text_faint: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    /// Text and icons drawn on the accent.
    pub on_accent: Color32,
    /// Translucent accent wash (status pills).
    pub accent_soft: Color32,
    pub danger: Color32,
    pub success: Color32,
}

const TEXT: Color32 = Color32::from_rgb(0xF2, 0xF2, 0xF2);
const TEXT_DIM: Color32 = Color32::from_rgb(0xA6, 0xA6, 0xA9);
/// Still 4.5:1 on every dark surface: hints are read too.
const TEXT_FAINT: Color32 = Color32::from_rgb(0x8C, 0x8C, 0x90);

/// `0xRRGGBB` as a color.
pub fn rgb_color(rgb: u32) -> Color32 {
    let [_, r, g, b] = rgb.to_be_bytes();
    Color32::from_rgb(r, g, b)
}

/// Parses `#RRGGBB`, `RRGGBB` or `#RGB` (spaces ignored).
pub fn parse_hex(text: &str) -> Option<u32> {
    let hex = text.trim().trim_start_matches('#');
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match hex.len() {
        6 => u32::from_str_radix(hex, 16).ok(),
        3 => {
            let v = u32::from_str_radix(hex, 16).ok()?;
            let (r, g, b) = ((v >> 8) & 0xF, (v >> 4) & 0xF, v & 0xF);
            Some(((r * 17) << 16) | ((g * 17) << 8) | (b * 17))
        }
        _ => None,
    }
}

/// `#RRGGBB` of a color.
pub fn to_hex(c: Color32) -> String {
    format!("#{:02X}{:02X}{:02X}", c.r(), c.g(), c.b())
}

/// `rgba(255, 255, 255, alpha)` as a premultiplied color.
const fn white(alpha: u8) -> Color32 {
    Color32::from_rgba_premultiplied(alpha, alpha, alpha, alpha)
}

impl Palette {
    /// The token set of `kind` with `accent` (clamped to stay readable).
    pub fn new(kind: ThemeKind, accent: Color32) -> Self {
        let mut p = match kind {
            ThemeKind::TrueBlack => Self {
                kind,
                bg: Color32::BLACK,
                panel: Color32::BLACK,
                raised: Color32::from_rgb(0x12, 0x12, 0x13),
                surface: Color32::from_rgb(0x0E, 0x0E, 0x0F),
                hover: white(20),
                active: white(36),
                control: white(28),
                field: white(20),
                hairline: white(26),
                hairline_strong: white(46),
                ..Self::common(kind)
            },
            ThemeKind::Dark => Self {
                kind,
                bg: Color32::from_rgb(0x14, 0x14, 0x16),
                panel: LIGHTEST_PANEL,
                raised: Color32::from_rgb(0x23, 0x23, 0x28),
                surface: Color32::from_rgb(0x1B, 0x1B, 0x1F),
                hover: white(16),
                active: white(30),
                control: white(23),
                field: Color32::from_rgb(0x0F, 0x0F, 0x11),
                hairline: white(20),
                hairline_strong: white(46),
                ..Self::common(kind)
            },
            ThemeKind::Light => Self {
                kind,
                bg: Color32::from_rgb(0xF4, 0xF4, 0xF6),
                panel: Color32::WHITE,
                raised: Color32::WHITE,
                surface: Color32::from_rgb(0xEC, 0xEC, 0xF0),
                hover: Color32::from_black_alpha(14),
                active: Color32::from_black_alpha(32),
                control: Color32::from_black_alpha(22),
                field: Color32::WHITE,
                hairline: Color32::from_black_alpha(26),
                hairline_strong: Color32::from_black_alpha(70),
                text: Color32::from_rgb(0x15, 0x15, 0x18),
                text_dim: Color32::from_rgb(0x5C, 0x5C, 0x66),
                text_faint: Color32::from_rgb(0x6A, 0x6A, 0x74),
                on_accent: Color32::WHITE,
                danger: Color32::from_rgb(0xC8, 0x2E, 0x2E),
                success: Color32::from_rgb(0x1E, 0x8E, 0x4E),
                ..Self::common(kind)
            },
            ThemeKind::Custom(c) => Self::custom(c),
        };
        p.set_accent(accent);
        p
    }

    /// Every token derived from the three colors of a custom theme.
    fn custom(c: CustomTheme) -> Self {
        let bg = rgb_color(c.background);
        let panel = rgb_color(c.panels);
        let light = c.is_light();
        // Text always readable on both surfaces.
        let text = color::ensure_contrast(color::ensure_contrast(rgb_color(c.text), bg, 7.0), panel, 7.0);
        let toward = |base: Color32, t: f32| color::lerp(base, text, t);
        let shade = if light { Color32::WHITE } else { Color32::BLACK };
        // Dim and faint texts too, on the furthest surface they sit on.
        let raised = toward(panel, 0.06);
        let quiet = |t: f32| {
            let c = color::lerp(text, bg, t);
            [bg, panel, raised, toward(bg, 0.05)].into_iter().fold(c, |c, on| color::ensure_contrast(c, on, 4.6))
        };
        Self {
            kind: ThemeKind::Custom(c),
            bg,
            panel,
            raised,
            surface: toward(bg, 0.05),
            hover: toward(bg, 0.09),
            active: toward(bg, 0.16),
            control: toward(bg, 0.12),
            field: color::lerp(bg, shade, 0.35),
            hairline: text.gamma_multiply(0.10),
            hairline_strong: text.gamma_multiply(0.26),
            text,
            text_dim: quiet(0.3),
            text_faint: quiet(0.46),
            on_accent: if light { Color32::WHITE } else { Color32::BLACK },
            danger: if light { Color32::from_rgb(0xC8, 0x2E, 0x2E) } else { Color32::from_rgb(0xF0, 0x5D, 0x5D) },
            success: if light { Color32::from_rgb(0x1E, 0x8E, 0x4E) } else { Color32::from_rgb(0x5F, 0xD3, 0x8A) },
            ..Self::common(ThemeKind::Custom(c))
        }
    }

    fn common(kind: ThemeKind) -> Self {
        Self {
            kind,
            bg: Color32::BLACK,
            panel: Color32::BLACK,
            raised: Color32::BLACK,
            surface: Color32::BLACK,
            hover: Color32::BLACK,
            active: Color32::BLACK,
            control: Color32::BLACK,
            field: Color32::BLACK,
            hairline: Color32::BLACK,
            hairline_strong: Color32::BLACK,
            text: TEXT,
            text_dim: TEXT_DIM,
            text_faint: TEXT_FAINT,
            accent: GHOST,
            accent_hover: GHOST,
            on_accent: Color32::BLACK,
            accent_soft: Color32::TRANSPARENT,
            danger: Color32::from_rgb(0xF0, 0x5D, 0x5D),
            success: Color32::from_rgb(0x5F, 0xD3, 0x8A),
        }
    }

    /// Replaces the accent (and its derived tokens).
    pub fn set_accent(&mut self, accent: Color32) {
        // Clamp against the lightest surface the accent sits on.
        let accent = color::ensure_contrast(accent, self.panel, ACCENT_MIN_CONTRAST);
        self.accent = accent;
        self.accent_hover = color::lighten(accent, 0.08);
        self.accent_soft = accent.gamma_multiply(0.16);
    }

    /// Dynamic theme: the backgrounds take the hue of `color` (the artwork's),
    /// keeping their lightness so text stays readable. Dark themes are lifted
    /// a little off black, or the hue would not show.
    pub fn tint(&mut self, color: Color32) {
        let (h, s, _) = color::to_hsl(color);
        if s < 0.08 {
            return;
        }
        let light = self.kind.is_light();
        let sat = s.min(1.0) * if light { 0.45 } else { 0.42 };
        let recolor = |c: Color32, min_l: f32| {
            let (_, _, l) = color::to_hsl(c);
            let l = if light { l.min(0.97) } else { l.max(min_l) };
            color::from_hsl(h, sat, l)
        };
        self.bg = recolor(self.bg, 0.05);
        self.panel = recolor(self.panel, 0.07);
        self.raised = recolor(self.raised, 0.11);
        self.surface = recolor(self.surface, 0.075);
        self.field = recolor(self.field, 0.04);
        // Accent and text still readable on the tinted surfaces.
        self.text = color::ensure_contrast(self.text, self.panel, 7.0);
        let accent = self.accent;
        self.set_accent(accent);
    }

    /// The Glass look: see-through fills, and text readable on the brightest
    /// (or, in a light theme, the darkest) backdrop there can be.
    pub fn glass(&mut self) {
        use crate::glass::{BRIGHTEST, DARKEST};
        let light = self.kind.is_light();
        if self.is_true_black() {
            // Hovered things are filled here, unlike on a black page.
            self.kind = ThemeKind::Dark;
            self.raised = Color32::from_rgb(0x1C, 0x1C, 0x22);
        }
        let behind = Color32::from_gray(if light { DARKEST } else { BRIGHTEST });
        if light {
            self.surface = Color32::from_white_alpha(110);
            self.hover = Color32::from_black_alpha(16);
            self.active = Color32::from_black_alpha(30);
            self.control = Color32::from_black_alpha(20);
            self.field = Color32::from_white_alpha(130);
            self.hairline = Color32::from_black_alpha(26);
            self.hairline_strong = Color32::from_black_alpha(80);
            self.text_dim = Color32::from_gray(0x46);
            self.text_faint = Color32::from_gray(0x62);
        } else {
            self.surface = white(14);
            self.hover = white(20);
            self.active = white(38);
            self.control = white(28);
            self.field = Color32::from_black_alpha(80);
            self.hairline = white(28);
            self.hairline_strong = white(66);
            self.text_dim = Color32::from_gray(0xC6);
            self.text_faint = Color32::from_gray(0xA2);
        }
        self.text = color::ensure_contrast(self.text, behind, 7.0);
        let accent = color::ensure_contrast(self.accent, behind, ACCENT_MIN_CONTRAST);
        self.accent = accent;
        self.accent_hover = color::lighten(accent, 0.08);
        self.accent_soft = accent.gamma_multiply(0.2);
    }

    /// Component-wise interpolation (theme and accent cross-fades).
    pub fn lerp(&self, to: &Palette, t: f32) -> Palette {
        let t = t.clamp(0.0, 1.0);
        let mix = |a: Color32, b: Color32| color::lerp(a, b, t);
        Palette {
            kind: if t < 0.5 { self.kind } else { to.kind },
            bg: mix(self.bg, to.bg),
            panel: mix(self.panel, to.panel),
            raised: mix(self.raised, to.raised),
            surface: mix(self.surface, to.surface),
            hover: mix(self.hover, to.hover),
            active: mix(self.active, to.active),
            control: mix(self.control, to.control),
            field: mix(self.field, to.field),
            hairline: mix(self.hairline, to.hairline),
            hairline_strong: mix(self.hairline_strong, to.hairline_strong),
            text: mix(self.text, to.text),
            text_dim: mix(self.text_dim, to.text_dim),
            text_faint: mix(self.text_faint, to.text_faint),
            accent: mix(self.accent, to.accent),
            accent_hover: mix(self.accent_hover, to.accent_hover),
            on_accent: mix(self.on_accent, to.on_accent),
            accent_soft: mix(self.accent_soft, to.accent_soft),
            danger: mix(self.danger, to.danger),
            success: mix(self.success, to.success),
        }
    }

    /// `true` for the OLED theme (no fills, no shadows).
    pub fn is_true_black(&self) -> bool {
        self.kind == ThemeKind::TrueBlack
    }
}

impl Default for Palette {
    fn default() -> Self {
        Self::new(ThemeKind::default(), GHOST)
    }
}

thread_local! {
    static CURRENT: Cell<Palette> = Cell::new(Palette::default());
}

/// Installs the palette used by the accessors on this thread.
pub fn set_current(p: Palette) {
    CURRENT.with(|c| c.set(p));
}

/// The palette of the current frame.
pub fn current() -> Palette {
    CURRENT.with(Cell::get)
}

macro_rules! accessors {
    ($($name:ident),* $(,)?) => {
        $(
            #[doc = concat!("The `", stringify!($name), "` token of the current palette.")]
            #[inline]
            pub fn $name() -> Color32 {
                CURRENT.with(|c| c.get().$name)
            }
        )*
    };
}

accessors!(
    bg,
    panel,
    raised,
    hover,
    field,
    hairline,
    hairline_strong,
    text,
    text_dim,
    text_faint,
    accent,
    accent_hover,
    on_accent,
    danger,
    success,
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_themes_stay_readable() {
        for (_, c) in CustomTheme::presets() {
            let p = Palette::new(ThemeKind::Custom(c), BRASS);
            assert!(color::contrast(p.text, p.bg) >= 6.9, "{c:?}");
            assert!(color::contrast(p.accent, p.panel) >= ACCENT_MIN_CONTRAST - 0.05, "{c:?}");
        }
        // Text the same color as the background is made readable.
        let same = CustomTheme { background: 0x202020, panels: 0x202020, text: 0x222222 };
        let p = Palette::new(ThemeKind::Custom(same), GHOST);
        assert!(color::contrast(p.text, p.bg) >= 6.9);
        assert!(CustomTheme::presets()[4].1.is_light() && !CustomTheme::presets()[0].1.is_light());
    }

    #[test]
    fn hex_colors() {
        assert_eq!(parse_hex("#FFFFFF"), Some(0xFF_FF_FF));
        assert_eq!(parse_hex(" a78bfa "), Some(0xA7_8B_FA));
        assert_eq!(parse_hex("#f80"), Some(0xFF_88_00));
        assert_eq!(parse_hex("#12345"), None);
        assert_eq!(parse_hex("#GGGGGG"), None);
        assert_eq!(to_hex(rgb_color(0xA7_8B_FA)), "#A78BFA");
        assert_eq!(AccentMode::Custom(0x10_20_30).fixed(), Some(Color32::from_rgb(0x10, 0x20, 0x30)));
    }

    #[test]
    fn light_theme_reads_dark_on_light() {
        let p = Palette::new(ThemeKind::Light, Color32::from_rgb(0xFF, 0xFF, 0x00));
        assert!(p.bg.r() > 200 && p.text.r() < 40);
        // A yellow accent is darkened until it reads on white.
        assert!(color::contrast(p.accent, p.panel) >= ACCENT_MIN_CONTRAST - 0.05);
    }

    #[test]
    fn true_black_is_black() {
        let p = Palette::new(ThemeKind::TrueBlack, BRASS);
        assert_eq!(p.bg, Color32::BLACK);
        assert_eq!(p.panel, Color32::BLACK);
        assert!(p.is_true_black());
        // Hairline = rgba(255, 255, 255, 0.1).
        assert_eq!(p.hairline.a(), 26);
    }

    #[test]
    fn dark_tokens() {
        let p = Palette::new(ThemeKind::Dark, BRASS);
        assert_eq!(p.bg, Color32::from_rgb(0x14, 0x14, 0x16));
        assert_eq!(p.panel, Color32::from_rgb(0x1B, 0x1B, 0x1F));
        assert_eq!(p.raised, Color32::from_rgb(0x23, 0x23, 0x28));
        assert!(!p.is_true_black());
    }

    #[test]
    fn every_text_is_readable() {
        let paper = CustomTheme { background: 0xF5EFE3, panels: 0xFBF7EF, text: 0x2A241C };
        let night = CustomTheme { background: 0x101820, panels: 0x182430, text: 0xE0E6EC };
        let kinds = [ThemeKind::TrueBlack, ThemeKind::Dark, ThemeKind::Light];
        for kind in kinds.into_iter().chain([paper, night].map(ThemeKind::Custom)) {
            let p = Palette::new(kind, BRASS);
            for (name, text) in [("text", p.text), ("dim", p.text_dim), ("faint", p.text_faint)] {
                for on in [p.bg, p.panel, p.raised, p.surface] {
                    let ratio = color::contrast(text, on);
                    assert!(ratio >= 4.5, "{kind:?}: {name} text on {on:?}: {ratio:.1}");
                }
            }
        }
    }

    #[test]
    fn swatches_are_readable_unchanged() {
        for mode in AccentMode::SWATCHES {
            let c = mode.fixed().expect("swatch");
            for kind in [ThemeKind::TrueBlack, ThemeKind::Dark] {
                let p = Palette::new(kind, c);
                assert_eq!(p.accent, c, "{mode:?} needs no clamping on {kind:?}");
                assert!(color::contrast(p.accent, p.bg) >= ACCENT_MIN_CONTRAST);
            }
            // The light theme darkens them until they read on white.
            let p = Palette::new(ThemeKind::Light, c);
            assert!(color::contrast(p.accent, p.panel) >= ACCENT_MIN_CONTRAST - 0.05, "{mode:?} on Light");
        }
        assert!(AccentMode::FromArtwork.fixed().is_none());
    }

    #[test]
    fn dark_accents_are_clamped() {
        let p = Palette::new(ThemeKind::Dark, Color32::from_rgb(0x20, 0x10, 0x60));
        assert!(color::contrast(p.accent, p.panel) >= ACCENT_MIN_CONTRAST);
    }

    #[test]
    fn lerp_endpoints() {
        let a = Palette::new(ThemeKind::TrueBlack, BRASS);
        let b = Palette::new(ThemeKind::Dark, ICE);
        assert_eq!(a.lerp(&b, 0.0), a);
        assert_eq!(a.lerp(&b, 1.0), b);
        let mid = a.lerp(&b, 0.5);
        assert!(mid.bg.r() > 0 && mid.bg.r() < 0x14);
    }

    #[test]
    fn accessors_follow_current() {
        set_current(Palette::new(ThemeKind::Dark, MINT));
        assert_eq!(bg(), Color32::from_rgb(0x14, 0x14, 0x16));
        assert_eq!(accent(), MINT);
        set_current(Palette::default());
        assert_eq!(bg(), Color32::BLACK);
    }

    #[test]
    fn ghost_is_the_readable_default() {
        assert_eq!(AccentMode::default(), AccentMode::Ghost);
        assert_eq!(AccentMode::SWATCHES[0], AccentMode::Ghost);
        assert!(AccentMode::SWATCHES.contains(&AccentMode::Brass), "brass stays available");
        assert!(color::contrast(GHOST, Color32::BLACK) >= ACCENT_MIN_CONTRAST);
        assert!(color::contrast(GHOST, LIGHTEST_PANEL) >= ACCENT_MIN_CONTRAST);
        assert_eq!(Palette::default().accent, GHOST);
    }

    #[test]
    fn serde_names() {
        #[derive(Serialize, Deserialize)]
        struct W {
            t: ThemeKind,
            a: AccentMode,
        }
        let s = toml::to_string(&W { t: ThemeKind::TrueBlack, a: AccentMode::FromArtwork }).expect("ser");
        assert!(s.contains("true-black") && s.contains("from-artwork"), "{s}");
    }

    #[test]
    fn dynamic_tint_keeps_text_readable() {
        let red = Color32::from_rgb(0xD0, 0x30, 0x30);
        for kind in [ThemeKind::TrueBlack, ThemeKind::Dark, ThemeKind::Light] {
            let plain = Palette::new(kind, red);
            let mut p = plain;
            p.tint(red);
            assert_ne!(p.bg, plain.bg, "{kind:?} tinted");
            let (h, _, _) = color::to_hsl(p.bg);
            assert!(!(0.05..=0.95).contains(&h), "{kind:?}: red hue, got {h}");
            assert!(color::contrast(p.text, p.bg) >= 7.0, "{kind:?}");
            assert!(color::contrast(p.text, p.panel) >= 7.0, "{kind:?}");
        }
        // Grey artwork: nothing to tint with.
        let mut p = Palette::new(ThemeKind::Dark, GHOST);
        let before = p;
        p.tint(Color32::from_rgb(0x80, 0x80, 0x80));
        assert_eq!(p, before);
    }
}
