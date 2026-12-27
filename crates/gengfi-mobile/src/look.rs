//! Personalization on the phone: accent color, background, cover style,
//! companion, text size. Kept in `<home>/look.json`.

pub use crate::buddy::Buddy;
use crate::i18n::tr;
use egui::Color32;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cover {
    #[default]
    Square,
    Round,
    Vinyl,
}

impl Cover {
    pub const ALL: [Cover; 3] = [Cover::Square, Cover::Round, Cover::Vinyl];

    pub fn label(self) -> &'static str {
        match self {
            Cover::Square => tr("Square"),
            Cover::Round => tr("Round"),
            Cover::Vinyl => tr("Vinyl"),
        }
    }
}

/// Accent colors offered.
pub const ACCENTS: [u32; 8] = [0xA78BFA, 0x60A5FA, 0x5EEAD4, 0xA3E635, 0xFFD166, 0xFF9F5A, 0xFF7A7A, 0xF472B6];
/// Sizes of the lyrics (points of a line), from small to huge.
pub const LYRICS_SIZES: [f32; 4] = [15.0, 18.0, 22.0, 26.0];

/// Text sizes offered, in percent.
pub const SIZES: [u16; 4] = [90, 100, 115, 130];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub accent: u32,
    /// Pure black background (OLED screens).
    pub black: bool,
    pub cover: Cover,
    /// The full player shows the sound around the cover instead of the cover alone.
    pub visualizer: bool,
    pub buddy: Buddy,
    pub text_size: u16,
    /// Economy mode: on, off, or None to let the phone decide.
    pub economy: Option<bool>,
    /// Index in [`LYRICS_SIZES`].
    pub lyrics_size: u8,
    /// Lyrics centered instead of left-aligned.
    pub lyrics_center: bool,
    /// Lyrics also shown in the phone's language.
    pub lyrics_translate: bool,
    /// The last searches are kept and offered.
    pub recent_searches: bool,
}

impl Default for Look {
    fn default() -> Self {
        Look {
            accent: ACCENTS[0],
            black: true,
            cover: Cover::Square,
            visualizer: false,
            buddy: Buddy::None,
            text_size: 100,
            economy: None,
            lyrics_size: 1,
            lyrics_center: false,
            lyrics_translate: false,
            recent_searches: true,
        }
    }
}

const FILE: &str = "look.json";

/// The offered text size closest to Android's own (1.0: normal).
fn nearest_size(scale: f32) -> u16 {
    let asked = scale * 100.0;
    SIZES.into_iter().min_by_key(|s| (f32::from(*s) - asked).abs() as u32).unwrap_or(100)
}

impl Look {
    pub fn load(home: &Path) -> Look {
        let kept = std::fs::read_to_string(home.join(FILE)).ok().and_then(|t| serde_json::from_str(&t).ok());
        // At the first start, the text is as large as in the phone's settings.
        let mut look: Look =
            kept.unwrap_or_else(|| Look { text_size: nearest_size(crate::platform::font_scale()), ..Look::default() });
        if !SIZES.contains(&look.text_size) {
            look.text_size = 100;
        }
        look.lyrics_size = look.lyrics_size.min(LYRICS_SIZES.len() as u8 - 1);
        look
    }

    /// Points of a lyrics line.
    pub fn lyrics_points(&self) -> f32 {
        LYRICS_SIZES[usize::from(self.lyrics_size).min(LYRICS_SIZES.len() - 1)]
    }

    pub fn save(&self, home: &Path) {
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(home.join(FILE), text);
        }
    }

    /// Makes the colors current (read by [`accent`] and [`bg`]).
    pub fn apply(&self) {
        ACCENT.store(self.accent, Ordering::Relaxed);
        BG.store(if self.black { 0x000000 } else { 0x141416 }, Ordering::Relaxed);
        crate::perf::set_economy(self.economy.unwrap_or_else(crate::perf::small_phone));
    }
}

static ACCENT: AtomicU32 = AtomicU32::new(0xA78BFA);
static BG: AtomicU32 = AtomicU32::new(0x000000);

pub fn rgb(c: u32) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

pub fn accent() -> Color32 {
    rgb(ACCENT.load(Ordering::Relaxed))
}

pub fn bg() -> Color32 {
    rgb(BG.load(Ordering::Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_starts_as_large_as_the_phone_s() {
        for (scale, size) in [(0.85, 90), (1.0, 100), (1.15, 115), (1.3, 130), (2.0, 130)] {
            assert_eq!(nearest_size(scale), size, "{scale}");
        }
    }
}
