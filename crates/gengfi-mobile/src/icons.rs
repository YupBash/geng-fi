//! Icons: Microsoft's Fluent System Icons (the family of the PC app's Segoe
//! Fluent Icons, which only Windows has), from two small fonts made of just
//! the glyphs used here. Each glyph is centered on its ink, so they all sit
//! alike in their buttons.

use egui::{Color32, FontFamily, FontId, Painter, Rect};

/// The fonts' families, as [`crate::perf::base_fonts`] adds them.
pub const REGULAR: &str = "icons";
pub const FILLED: &str = "icons-filled";
pub const REGULAR_TTF: &[u8] = include_bytes!("../assets/fonts/icons-regular.ttf");
pub const FILLED_TTF: &[u8] = include_bytes!("../assets/fonts/icons-filled.ttf");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Play,
    Pause,
    Next,
    Previous,
    Home,
    Search,
    Library,
    Back,
    Down,
    Shuffle,
    Repeat,
    RepeatOne,
    Check,
    Output,
    Phone,
    Headphones,
    Bluetooth,
    Heart,
    HeartFilled,
    Queue,
    Chart,
    More,
    Moon,
    Lyrics,
    Sliders,
    Close,
    Sort,
    Visualizer,
}

impl Icon {
    /// The glyph, and whether it comes from the filled font.
    fn glyph(self) -> (char, bool) {
        match self {
            Icon::Play => ('\u{F610}', true),
            Icon::Pause => ('\u{F5AC}', true),
            Icon::HeartFilled => ('\u{F47E}', true),
            Icon::Next => ('\u{F56A}', false),
            Icon::Previous => ('\u{F629}', false),
            Icon::Home => ('\u{F481}', false),
            Icon::Search => ('\u{F690}', false),
            Icon::Library => ('\u{F4D3}', false),
            Icon::Back => ('\u{F15C}', false),
            Icon::Down => ('\u{F2A4}', false),
            Icon::Shuffle => ('\u{EF37}', false),
            Icon::Repeat => ('\u{F172}', false),
            Icon::RepeatOne => ('\u{EF34}', false),
            Icon::Check => ('\u{F295}', false),
            Icon::Output => ('\u{EB43}', false),
            Icon::Phone => ('\u{F5E1}', false),
            Icon::Headphones => ('\u{F472}', false),
            Icon::Bluetooth => ('\u{F1DF}', false),
            Icon::Heart => ('\u{F47A}', false),
            Icon::Queue => ('\u{ECDA}', false),
            Icon::Chart => ('\u{F33D}', false),
            Icon::More => ('\u{E825}', false),
            Icon::Moon => ('\u{F87E}', false),
            Icon::Lyrics => ('\u{F801}', false),
            Icon::Sliders => ('\u{F588}', false),
            Icon::Close => ('\u{F36A}', false),
            Icon::Sort => ('\u{F18B}', false),
            Icon::Visualizer => ('\u{EB30}', false),
        }
    }
}

/// Draws `icon` in the middle of `rect`, about three quarters of its side.
pub fn paint(p: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let (ch, filled) = icon.glyph();
    let side = rect.width().min(rect.height());
    let family = FontFamily::Name(if filled { FILLED } else { REGULAR }.into());
    let galley = p.layout_no_wrap(ch.to_string(), FontId::new(side * 0.85, family), color);
    // The glyph's ink, not its line box: the fonts' boxes aren't centered.
    let ink = galley.rows.first().and_then(|row| {
        let g = row.glyphs.first()?;
        let min = row.pos + g.pos.to_vec2() + g.uv_rect.offset;
        Some(Rect::from_min_size(min, g.uv_rect.size))
    });
    let middle = ink.map_or(galley.rect.center(), |r| r.center());
    p.galley(rect.center() - middle.to_vec2(), galley, color);
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Icon; 28] = [
        Icon::Play,
        Icon::Pause,
        Icon::Next,
        Icon::Previous,
        Icon::Home,
        Icon::Search,
        Icon::Library,
        Icon::Back,
        Icon::Down,
        Icon::Shuffle,
        Icon::Repeat,
        Icon::RepeatOne,
        Icon::Check,
        Icon::Output,
        Icon::Phone,
        Icon::Headphones,
        Icon::Bluetooth,
        Icon::Heart,
        Icon::HeartFilled,
        Icon::Queue,
        Icon::Chart,
        Icon::More,
        Icon::Moon,
        Icon::Lyrics,
        Icon::Sliders,
        Icon::Close,
        Icon::Sort,
        Icon::Visualizer,
    ];

    /// Every icon's glyph is in its font (a missing one would draw a box).
    #[test]
    fn every_glyph_is_in_its_font() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::perf::base_fonts());
        ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
        for icon in ALL {
            let (ch, filled) = icon.glyph();
            let font = FontId::new(20.0, FontFamily::Name(if filled { FILLED } else { REGULAR }.into()));
            assert!(ctx.fonts_mut(|f| f.has_glyph(&font, ch)), "{icon:?} has no glyph");
        }
    }
}
