//! App-wide look choices: interface size, corners, cover style, seek bar
//! shape, ambient background.

use crate::i18n::tr;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Corners {
    Square,
    #[default]
    Normal,
    Round,
}

impl Corners {
    pub const ALL: [Corners; 3] = [Corners::Square, Corners::Normal, Corners::Round];

    pub fn label(self) -> &'static str {
        match self {
            Corners::Square => tr("Square"),
            Corners::Normal => tr("Normal"),
            Corners::Round => tr("Round"),
        }
    }

    /// Radius of covers, of cards and of controls (buttons, fields, rows).
    fn radii(self) -> (u8, u8, u8) {
        match self {
            Corners::Square => (0, 2, 2),
            Corners::Normal => (6, 12, 8),
            Corners::Round => (16, 20, 18),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoverStyle {
    #[default]
    Square,
    Round,
    /// A record turning while the music plays.
    Vinyl,
}

impl CoverStyle {
    pub const ALL: [CoverStyle; 3] = [CoverStyle::Square, CoverStyle::Round, CoverStyle::Vinyl];

    pub fn label(self) -> &'static str {
        match self {
            CoverStyle::Square => tr("Square"),
            CoverStyle::Round => tr("Round"),
            CoverStyle::Vinyl => tr("Vinyl"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeekShape {
    #[default]
    Curve,
    Straight,
}

impl SeekShape {
    pub const ALL: [SeekShape; 2] = [SeekShape::Curve, SeekShape::Straight];

    pub fn label(self) -> &'static str {
        match self {
            SeekShape::Curve => tr("Curve"),
            SeekShape::Straight => tr("Straight"),
        }
    }
}

/// Interface sizes offered, in percent.
pub const SCALES: [u16; 5] = [90, 100, 110, 125, 150];

static ART_RADIUS: AtomicU8 = AtomicU8::new(6);
static CARD_RADIUS: AtomicU8 = AtomicU8::new(12);
static CONTROL_RADIUS: AtomicU8 = AtomicU8::new(8);

pub fn set_corners(corners: Corners) {
    let (art, card, control) = corners.radii();
    ART_RADIUS.store(art, Ordering::Relaxed);
    CARD_RADIUS.store(card, Ordering::Relaxed);
    CONTROL_RADIUS.store(control, Ordering::Relaxed);
}

pub fn art_radius() -> u8 {
    ART_RADIUS.load(Ordering::Relaxed)
}

/// Buttons, fields and rows (see [`crate::theme::radius_control`]).
pub fn control_radius() -> u8 {
    CONTROL_RADIUS.load(Ordering::Relaxed)
}

pub fn card_radius() -> u8 {
    CARD_RADIUS.load(Ordering::Relaxed)
}

/// Size of the lyrics text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LyricsSize {
    Small,
    #[default]
    Medium,
    Large,
    Huge,
}

impl LyricsSize {
    pub const ALL: [LyricsSize; 4] = [Self::Small, Self::Medium, Self::Large, Self::Huge];

    pub fn label(self) -> &'static str {
        match self {
            Self::Small => tr("Small"),
            Self::Medium => tr("Medium"),
            Self::Large => tr("Large"),
            Self::Huge => tr("Huge"),
        }
    }

    /// Font size of a line, in points.
    pub fn points(self) -> f32 {
        match self {
            Self::Small => 17.0,
            Self::Medium => 21.0,
            Self::Large => 26.0,
            Self::Huge => 32.0,
        }
    }
}

/// How fast the interface animates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Motion {
    /// No transitions.
    Off,
    Fast,
    #[default]
    Normal,
    Slow,
}

impl Motion {
    pub const ALL: [Motion; 4] = [Self::Off, Self::Fast, Self::Normal, Self::Slow];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => tr("Off"),
            Self::Fast => tr("Fast"),
            Self::Normal => tr("Normal"),
            Self::Slow => tr("Slow"),
        }
    }

    /// Duration factor of every animation.
    pub fn factor(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Fast => 0.5,
            Self::Normal => 1.0,
            Self::Slow => 1.8,
        }
    }
}

/// How much room lists and controls take.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Density {
    Compact,
    #[default]
    Normal,
    Comfortable,
}

impl Density {
    pub const ALL: [Density; 3] = [Self::Compact, Self::Normal, Self::Comfortable];

    pub fn label(self) -> &'static str {
        match self {
            Self::Compact => tr("Compact"),
            Self::Normal => tr("Normal"),
            Self::Comfortable => tr("Comfortable"),
        }
    }

    /// Height of a song row in lists.
    pub fn row_height(self) -> f32 {
        match self {
            Self::Compact => 36.0,
            Self::Normal => 44.0,
            Self::Comfortable => 54.0,
        }
    }

    /// Vertical space between items.
    pub fn item_gap(self) -> f32 {
        match self {
            Self::Compact => 4.0,
            Self::Normal => 6.0,
            Self::Comfortable => 9.0,
        }
    }
}

static MOTION: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(2);
static DENSITY: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(1);

/// Applies the animation speed and density to egui's style and to the
/// app's own animations and lists.
pub fn set_motion_and_density(ctx: &egui::Context, motion: Motion, density: Density) {
    use std::sync::atomic::Ordering;
    MOTION.store(Motion::ALL.iter().position(|m| *m == motion).unwrap_or(2) as u8, Ordering::Relaxed);
    DENSITY.store(Density::ALL.iter().position(|d| *d == density).unwrap_or(1) as u8, Ordering::Relaxed);
    ctx.all_styles_mut(|style| {
        style.animation_time = crate::theme::ANIMATION_SECS * motion.factor();
        style.spacing.item_spacing.y = density.item_gap();
    });
}

/// `secs` at the chosen animation speed (0 when animations are off).
pub fn anim(secs: f32) -> f32 {
    secs * motion().factor()
}

/// Nothing moves on its own: not the equalizer glyph, the record nor the mascot.
pub fn still() -> bool {
    motion() == Motion::Off
}

pub fn motion() -> Motion {
    Motion::ALL[usize::from(MOTION.load(std::sync::atomic::Ordering::Relaxed)).min(3)]
}

pub fn density() -> Density {
    Density::ALL[usize::from(DENSITY.load(std::sync::atomic::Ordering::Relaxed)).min(2)]
}
