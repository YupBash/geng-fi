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

    /// Radius of covers and of cards.
    fn radii(self) -> (u8, u8) {
        match self {
            Corners::Square => (0, 3),
            Corners::Normal => (6, 12),
            Corners::Round => (16, 22),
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

pub fn set_corners(corners: Corners) {
    let (art, card) = corners.radii();
    ART_RADIUS.store(art, Ordering::Relaxed);
    CARD_RADIUS.store(card, Ordering::Relaxed);
}

pub fn art_radius() -> u8 {
    ART_RADIUS.load(Ordering::Relaxed)
}

pub fn card_radius() -> u8 {
    CARD_RADIUS.load(Ordering::Relaxed)
}
