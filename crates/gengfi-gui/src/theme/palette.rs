//! Color tokens. Two theme token sets ("True black" for OLED screens and
//! "Dark" for LCDs) plus one dynamic accent.
//!
//! Views read the colors of the current frame through the accessor functions
//! (`palette::text()`, `palette::accent()`...). The app installs the palette
//! once per frame with [`set_current`] (it changes only on theme or accent
//! transitions); the UI runs on one thread, so the storage is thread-local.

use crate::color;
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
}

impl ThemeKind {
    pub const ALL: [ThemeKind; 2] = [ThemeKind::TrueBlack, ThemeKind::Dark];

    pub fn label(self) -> &'static str {
        match self {
            ThemeKind::TrueBlack => "True black",
            ThemeKind::Dark => "Dark",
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
}

impl AccentMode {
    /// The fixed swatches, in display order.
    pub const SWATCHES: [AccentMode; 5] =
        [AccentMode::Ghost, AccentMode::Brass, AccentMode::Ice, AccentMode::Rose, AccentMode::Mint];

    pub fn label(self) -> &'static str {
        match self {
            AccentMode::Ghost => "Ghost",
            AccentMode::FromArtwork => "From artwork",
            AccentMode::Brass => "Brass",
            AccentMode::Ice => "Ice",
            AccentMode::Rose => "Rose",
            AccentMode::Mint => "Mint",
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
    /// Small fills (chips, placeholders). Equal to `bg` in True black.
    pub surface: Color32,
    /// Hover fill of rows and small buttons (very subtle in True black).
    pub hover: Color32,
    /// Selected row / pressed fill.
    pub active: Color32,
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
const TEXT_DIM: Color32 = Color32::from_rgb(0x8A, 0x8A, 0x8A);
const TEXT_FAINT: Color32 = Color32::from_rgb(0x5A, 0x5A, 0x5A);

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
                raised: Color32::from_rgb(0x0C, 0x0C, 0x0D),
                surface: Color32::BLACK,
                hover: white(10),
                active: white(18),
                field: Color32::BLACK,
                hairline: white(20),
                hairline_strong: white(46),
                ..Self::common(kind)
            },
            ThemeKind::Dark => Self {
                kind,
                bg: Color32::from_rgb(0x14, 0x14, 0x16),
                panel: LIGHTEST_PANEL,
                raised: Color32::from_rgb(0x23, 0x23, 0x28),
                surface: Color32::from_rgb(0x1B, 0x1B, 0x1F),
                hover: Color32::from_rgb(0x23, 0x23, 0x28),
                active: Color32::from_rgb(0x2B, 0x2B, 0x31),
                field: Color32::from_rgb(0x0F, 0x0F, 0x11),
                hairline: white(20),
                hairline_strong: white(46),
                ..Self::common(kind)
            },
        };
        p.set_accent(accent);
        p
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
    fn true_black_is_black() {
        let p = Palette::new(ThemeKind::TrueBlack, BRASS);
        assert_eq!(p.bg, Color32::BLACK);
        assert_eq!(p.panel, Color32::BLACK);
        assert_eq!(p.surface, Color32::BLACK);
        assert_eq!(p.field, Color32::BLACK);
        assert!(p.is_true_black());
        // Hairline = rgba(255, 255, 255, 0.08).
        assert_eq!(p.hairline.a(), 20);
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
    fn shared_text_scale() {
        for kind in ThemeKind::ALL {
            let p = Palette::new(kind, BRASS);
            assert_eq!(p.text, Color32::from_rgb(0xF2, 0xF2, 0xF2));
            assert_eq!(p.text_dim, Color32::from_rgb(0x8A, 0x8A, 0x8A));
            assert_eq!(p.text_faint, Color32::from_rgb(0x5A, 0x5A, 0x5A));
        }
    }

    #[test]
    fn swatches_are_readable_unchanged() {
        for mode in AccentMode::SWATCHES {
            let c = mode.fixed().expect("swatch");
            for kind in ThemeKind::ALL {
                let p = Palette::new(kind, c);
                assert_eq!(p.accent, c, "{mode:?} needs no clamping on {kind:?}");
                assert!(color::contrast(p.accent, p.bg) >= ACCENT_MIN_CONTRAST);
            }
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
        // The mascot is drawn in the same violet.
        assert_eq!(crate::theme::logo::BODY, GHOST);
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
}
