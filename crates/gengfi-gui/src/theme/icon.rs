//! Icon glyphs: Segoe Fluent Icons when available, else emoji from egui's fonts.

/// Icons, drawn with Segoe Fluent Icons when available, else emoji glyphs
/// from egui's bundled fonts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Play,
    Next,
    Previous,
    Shuffle,
    Repeat,
    RepeatOne,
    Volume,
    Mute,
    Heart,
    HeartFilled,
    Home,
    Search,
    Playlist,
    Album,
    Artist,
    History,
    Queue,
    Settings,
    Diagnostics,
    Extensions,
    Back,
    Forward,
    Close,
    Add,
    Up,
    Down,
    Radio,
    Refresh,
    Copy,
    Mini,
    Expand,
    Pin,
    More,
    Music,
    Info,
    Warning,
    Check,
    Menu,
    Moon,
    Stats,
    Game,
    Keyboard,
}

impl Icon {
    /// The glyph to draw with [`icon_font`].
    pub fn glyph(self) -> &'static str {
        if super::fonts::fluent_icons() { self.fluent() } else { self.fallback() }
    }

    fn fluent(self) -> &'static str {
        match self {
            Icon::Play => "\u{E768}",
            Icon::Next => "\u{E893}",
            Icon::Previous => "\u{E892}",
            Icon::Shuffle => "\u{E8B1}",
            Icon::Repeat => "\u{E8EE}",
            Icon::RepeatOne => "\u{E8ED}",
            Icon::Volume => "\u{E767}",
            Icon::Mute => "\u{E74F}",
            Icon::Heart => "\u{EB51}",
            Icon::HeartFilled => "\u{EB52}",
            Icon::Home => "\u{E80F}",
            Icon::Search => "\u{E721}",
            Icon::Playlist => "\u{E90B}",
            Icon::Album => "\u{E93C}",
            Icon::Artist => "\u{E77B}",
            Icon::History => "\u{E81C}",
            Icon::Queue => "\u{E8FD}",
            Icon::Settings => "\u{E713}",
            Icon::Diagnostics => "\u{E9D9}",
            Icon::Extensions => "\u{EA86}",
            Icon::Back => "\u{E72B}",
            Icon::Forward => "\u{E72A}",
            Icon::Close => "\u{E711}",
            Icon::Add => "\u{E710}",
            Icon::Up => "\u{E70E}",
            Icon::Down => "\u{E70D}",
            Icon::Radio => "\u{EC05}",
            Icon::Refresh => "\u{E72C}",
            Icon::Copy => "\u{E8C8}",
            Icon::Mini => "\u{E73F}",
            Icon::Expand => "\u{E740}",
            Icon::Pin => "\u{E718}",
            Icon::More => "\u{E712}",
            Icon::Music => "\u{E8D6}",
            Icon::Info => "\u{E946}",
            Icon::Warning => "\u{E783}",
            Icon::Check => "\u{E73E}",
            Icon::Menu => "\u{E700}",
            Icon::Moon => "\u{E708}",
            Icon::Stats => "\u{E9D2}",
            Icon::Game => "\u{E7FC}",
            Icon::Keyboard => "\u{E765}",
        }
    }

    fn fallback(self) -> &'static str {
        match self {
            Icon::Play => "▶",
            Icon::Next => "⏭",
            Icon::Previous => "⏮",
            Icon::Shuffle => "🔀",
            Icon::Repeat => "🔁",
            Icon::RepeatOne => "🔂",
            Icon::Volume => "🔊",
            Icon::Mute => "🔇",
            Icon::Heart => "♡",
            Icon::HeartFilled => "♥",
            Icon::Home => "🏠",
            Icon::Search => "🔍",
            Icon::Playlist => "🎶",
            Icon::Album => "💿",
            Icon::Artist => "👤",
            Icon::History => "🕒",
            Icon::Queue => "☰",
            Icon::Settings => "⚙",
            Icon::Diagnostics => "🔧",
            Icon::Extensions => "🔌",
            Icon::Back => "⏴",
            Icon::Forward => "⏵",
            Icon::Close => "✖",
            Icon::Add => "➕",
            Icon::Up => "⬆",
            Icon::Down => "⬇",
            Icon::Radio => "📻",
            Icon::Refresh => "⟲",
            Icon::Copy => "🗐",
            Icon::Mini => "🗗",
            Icon::Expand => "🗖",
            Icon::Pin => "📌",
            Icon::More => "…",
            Icon::Music => "🎵",
            Icon::Info => "ℹ",
            Icon::Warning => "⚠",
            Icon::Check => "✔",
            Icon::Menu => "☰",
            Icon::Moon => "☾",
            Icon::Stats => "📊",
            Icon::Game => "🎮",
            Icon::Keyboard => "⌨",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_have_both_glyph_sets() {
        for icon in [
            Icon::Play,
            Icon::HeartFilled,
            Icon::Queue,
            Icon::More,
            Icon::Check,
            Icon::Menu,
            Icon::Game,
            Icon::Keyboard,
        ] {
            assert!(!icon.fluent().is_empty() && !icon.fallback().is_empty());
            assert!(icon.fluent().chars().all(|c| ('\u{E000}'..='\u{F8FF}').contains(&c)), "fluent glyphs are PUA");
        }
    }
}
