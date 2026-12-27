//! GUI preferences persisted in `<config_dir>/gui.toml` (theme, accent,
//! sidebar, window geometry, automatic updates). A missing or invalid file yields defaults; a
//! partially valid file keeps the fields it can read.

use crate::i18n::Lang;
use crate::places::{MAX_PINNED, MAX_RECENT, Place};
use crate::theme::{AccentMode, ThemeKind};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// File name inside the config directory.
pub const FILE_NAME: &str = "gui.toml";
/// Largest file accepted (anything bigger is not ours).
const MAX_FILE_BYTES: u64 = 64 * 1024;

/// Every persisted GUI preference.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GuiPrefs {
    pub theme: ThemeKind,
    pub accent: AccentMode,
    /// Dynamic theme: the whole interface takes the colors of the song's artwork.
    pub dynamic_theme: bool,
    /// The mascot at the top of the sidebar nods to the beat.
    pub logo_nods: bool,
    /// Japanese lyrics also shown in Latin letters (romaji).
    pub lyrics_romaji: bool,
    /// Icons-only sidebar, whatever the window width.
    pub compact_sidebar: bool,
    /// Inner size of the full window, in points.
    pub window_size: Option<[f32; 2]>,
    /// Outer position of the mini player, in points.
    pub mini_position: Option<[f32; 2]>,
    pub mini_on_top: bool,
    /// Check GitHub for a new version at start-up and install it quietly.
    pub auto_update: bool,
    /// Interface language; `None` follows the Windows display language.
    pub language: Option<Lang>,
    /// The welcome screen was seen (or skipped).
    pub welcome_done: bool,
    /// Playlists hidden from the library (ids).
    pub hidden_playlists: Vec<String>,
    /// The last searches, newest first (kept on this computer only).
    pub recent_searches: Vec<String>,
    /// Albums, playlists and artists played lately, newest first (on this computer only).
    pub recent_places: Vec<Place>,
    /// Those pinned in the sidebar, in order.
    pub pinned: Vec<Place>,
    /// Custom playlist covers: playlist id -> image file.
    pub playlist_images: std::collections::BTreeMap<String, String>,
    /// Image drawn behind the pages.
    pub background_image: Option<String>,
    /// Last version that ran ("What's new" after an update).
    pub seen_version: Option<String>,
    /// Own profile picture (else the YouTube Music account's).
    pub profile_photo: Option<String>,
    /// The desktop shortcut was made once (never again: deleting it sticks).
    pub desktop_shortcut_done: bool,
    /// The little companion walking on the seek bar.
    pub buddy: crate::widgets::buddy::Buddy,
    /// Which imported companion walks when `buddy` is the imported one (its folder).
    pub custom_buddy: Option<String>,
    pub visualizer_style: crate::views::visualizer::VisualizerStyle,
    pub visualizer_colors: crate::views::visualizer::VisualizerColors,
    /// Interface size, in percent.
    pub ui_scale: u16,
    pub corners: crate::custom::Corners,
    pub cover_style: crate::custom::CoverStyle,
    pub seek_shape: crate::custom::SeekShape,
    /// Tint the page with the colors of the song's cover.
    pub ambient: bool,
    /// The Now playing page takes the color of the cover.
    pub cover_tint: bool,
    /// Glass look: rounded see-through panels over the blurred cover.
    pub glass: bool,
    /// Lyrics also shown in the interface's language.
    pub lyrics_translate: bool,
    pub lyrics_size: crate::custom::LyricsSize,
    /// Lyrics centered instead of left-aligned.
    pub lyrics_center: bool,
    /// Animation speed.
    pub motion: crate::custom::Motion,
    /// Room taken by lists and controls.
    pub density: crate::custom::Density,
    /// Windows: draw with DirectX instead of OpenGL (read when a window opens).
    pub directx: bool,
}

impl Default for GuiPrefs {
    fn default() -> Self {
        Self {
            theme: ThemeKind::TrueBlack,
            accent: AccentMode::Ghost,
            dynamic_theme: false,
            logo_nods: true,
            lyrics_romaji: true,
            compact_sidebar: false,
            window_size: None,
            mini_position: None,
            mini_on_top: true,
            auto_update: true,
            language: None,
            welcome_done: false,
            hidden_playlists: Vec::new(),
            recent_searches: Vec::new(),
            recent_places: Vec::new(),
            pinned: Vec::new(),
            playlist_images: std::collections::BTreeMap::new(),
            background_image: None,
            seen_version: None,
            profile_photo: None,
            desktop_shortcut_done: false,
            buddy: Default::default(),
            custom_buddy: None,
            visualizer_style: Default::default(),
            visualizer_colors: Default::default(),
            ui_scale: 100,
            corners: Default::default(),
            cover_style: Default::default(),
            seek_shape: Default::default(),
            ambient: false,
            cover_tint: true,
            glass: false,
            lyrics_translate: false,
            lyrics_size: Default::default(),
            lyrics_center: false,
            motion: Default::default(),
            directx: true,
            density: Default::default(),
        }
    }
}

/// Field-by-field view used to salvage what a damaged file still holds.
#[derive(Deserialize)]
struct Loose {
    theme: Option<toml::Value>,
    accent: Option<toml::Value>,
    dynamic_theme: Option<toml::Value>,
    logo_nods: Option<toml::Value>,
    lyrics_romaji: Option<toml::Value>,
    compact_sidebar: Option<toml::Value>,
    window_size: Option<toml::Value>,
    mini_position: Option<toml::Value>,
    mini_on_top: Option<toml::Value>,
    auto_update: Option<toml::Value>,
    language: Option<toml::Value>,
    welcome_done: Option<toml::Value>,
    hidden_playlists: Option<toml::Value>,
    recent_searches: Option<toml::Value>,
    recent_places: Option<toml::Value>,
    pinned: Option<toml::Value>,
    glass: Option<toml::Value>,
    playlist_images: Option<toml::Value>,
    background_image: Option<toml::Value>,
    seen_version: Option<toml::Value>,
    profile_photo: Option<toml::Value>,
    desktop_shortcut_done: Option<toml::Value>,
    buddy: Option<toml::Value>,
    custom_buddy: Option<toml::Value>,
    visualizer_style: Option<toml::Value>,
    visualizer_colors: Option<toml::Value>,
    ui_scale: Option<toml::Value>,
    corners: Option<toml::Value>,
    cover_style: Option<toml::Value>,
    seek_shape: Option<toml::Value>,
    ambient: Option<toml::Value>,
    cover_tint: Option<toml::Value>,
    lyrics_translate: Option<toml::Value>,
    lyrics_size: Option<toml::Value>,
    lyrics_center: Option<toml::Value>,
    motion: Option<toml::Value>,
    directx: Option<toml::Value>,
    density: Option<toml::Value>,
}

fn field<T: for<'de> Deserialize<'de>>(value: Option<toml::Value>) -> Option<T> {
    value.and_then(|v| v.try_into().ok())
}

/// A sane on-screen size or position (finite, not absurd).
fn sane(v: [f32; 2], min: f32) -> bool {
    v.iter().all(|x| x.is_finite() && (min..=20_000.0).contains(x))
}

impl GuiPrefs {
    /// Default location: `<config_dir>/gui.toml`.
    pub fn default_path() -> Option<PathBuf> {
        gengfi_model::paths::AppPaths::discover().ok().map(|p| p.config_dir.join(FILE_NAME))
    }

    /// Parses `text`, keeping every valid field and defaulting the others.
    pub fn parse(text: &str) -> Self {
        let mut prefs = Self::parse_fields(text);
        // A settings file from before the welcome screen: not a first start.
        if !text.contains("welcome_done") {
            prefs.welcome_done = true;
        }
        prefs
    }

    fn parse_fields(text: &str) -> Self {
        if let Ok(p) = toml::from_str::<GuiPrefs>(text) {
            return p.sanitized();
        }
        let Ok(loose) = toml::from_str::<Loose>(text) else { return Self::default() };
        let d = Self::default();
        Self {
            theme: field(loose.theme).unwrap_or(d.theme),
            accent: field(loose.accent).unwrap_or(d.accent),
            dynamic_theme: field(loose.dynamic_theme).unwrap_or(d.dynamic_theme),
            logo_nods: field(loose.logo_nods).unwrap_or(d.logo_nods),
            lyrics_romaji: field(loose.lyrics_romaji).unwrap_or(d.lyrics_romaji),
            compact_sidebar: field(loose.compact_sidebar).unwrap_or(d.compact_sidebar),
            window_size: field(loose.window_size),
            mini_position: field(loose.mini_position),
            mini_on_top: field(loose.mini_on_top).unwrap_or(d.mini_on_top),
            auto_update: field(loose.auto_update).unwrap_or(d.auto_update),
            language: field(loose.language),
            welcome_done: field(loose.welcome_done).unwrap_or(d.welcome_done),
            hidden_playlists: field(loose.hidden_playlists).unwrap_or_default(),
            recent_searches: field(loose.recent_searches).unwrap_or_default(),
            recent_places: field(loose.recent_places).unwrap_or_default(),
            pinned: field(loose.pinned).unwrap_or_default(),
            glass: field(loose.glass).unwrap_or(false),
            playlist_images: field(loose.playlist_images).unwrap_or_default(),
            background_image: field(loose.background_image),
            seen_version: field(loose.seen_version),
            profile_photo: field(loose.profile_photo),
            desktop_shortcut_done: field(loose.desktop_shortcut_done).unwrap_or(false),
            buddy: field(loose.buddy).unwrap_or_default(),
            custom_buddy: field(loose.custom_buddy),
            visualizer_style: field(loose.visualizer_style).unwrap_or_default(),
            visualizer_colors: field(loose.visualizer_colors).unwrap_or_default(),
            ui_scale: field::<u16>(loose.ui_scale).filter(|s| (50..=200).contains(s)).unwrap_or(100),
            corners: field(loose.corners).unwrap_or_default(),
            cover_style: field(loose.cover_style).unwrap_or_default(),
            seek_shape: field(loose.seek_shape).unwrap_or_default(),
            ambient: field(loose.ambient).unwrap_or(false),
            cover_tint: field(loose.cover_tint).unwrap_or(true),
            lyrics_translate: field(loose.lyrics_translate).unwrap_or(false),
            lyrics_size: field(loose.lyrics_size).unwrap_or_default(),
            lyrics_center: field(loose.lyrics_center).unwrap_or(false),
            motion: field(loose.motion).unwrap_or_default(),
            directx: field(loose.directx).unwrap_or(true),
            density: field(loose.density).unwrap_or_default(),
        }
        .sanitized()
    }

    fn sanitized(mut self) -> Self {
        self.recent_places.truncate(MAX_RECENT);
        self.pinned.truncate(MAX_PINNED);
        self.window_size = self.window_size.filter(|s| sane(*s, 200.0));
        self.mini_position = self.mini_position.filter(|p| sane(*p, -10_000.0));
        self
    }

    /// Loads `path`; any problem yields defaults.
    pub fn load(path: &Path) -> Self {
        match std::fs::metadata(path) {
            Ok(m) if m.is_file() && m.len() <= MAX_FILE_BYTES => {}
            _ => return Self::default(),
        }
        std::fs::read_to_string(path).map(|t| Self::parse(&t)).unwrap_or_default()
    }

    /// Writes `path` atomically.
    pub fn save(&self, path: &Path) -> gengfi_model::Result<()> {
        let text = toml::to_string_pretty(self).map_err(|e| gengfi_model::GengfiError::invalid(e.to_string()))?;
        gengfi_model::paths::write_atomic(path, text.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::places::PlaceKind;

    #[test]
    fn welcome_only_on_a_first_start() {
        assert!(!GuiPrefs::default().welcome_done);
        assert!(
            GuiPrefs::parse(
                "theme = \"dark\"
"
            )
            .welcome_done,
            "older settings file"
        );
        assert!(
            !GuiPrefs::parse(
                "welcome_done = false
"
            )
            .welcome_done
        );
    }

    fn temp_file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gengfi-gui-prefs-{}-{name}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        dir.join(FILE_NAME)
    }

    #[test]
    fn round_trip() {
        let path = temp_file("rt");
        let prefs = GuiPrefs {
            theme: ThemeKind::Dark,
            accent: AccentMode::Rose,
            dynamic_theme: true,
            logo_nods: false,
            lyrics_romaji: false,
            compact_sidebar: true,
            window_size: Some([1400.0, 900.0]),
            mini_position: Some([-1200.0, 40.0]),
            mini_on_top: false,
            auto_update: false,
            language: Some(crate::i18n::Lang::Fr),
            welcome_done: true,
            hidden_playlists: vec!["PLhidden".into()],
            recent_searches: vec!["daft punk".into(), "l'été \"indien\"".into()],
            recent_places: Place::new(PlaceKind::Album, "MPREb_1", "L'été \"indien\"", &[]).into_iter().collect(),
            pinned: Place::new(PlaceKind::Playlist, "PL1", "Phonk", &[]).into_iter().collect(),
            glass: true,
            playlist_images: [("PLx".to_owned(), r"C:\covers\PLx-1.png".to_owned())].into(),
            background_image: Some("/covers/background-1.jpg".to_owned()),
            seen_version: Some("0.2.0".to_owned()),
            profile_photo: Some("/covers/profile-1.png".to_owned()),
            desktop_shortcut_done: true,
            buddy: crate::widgets::buddy::Buddy::Duck,
            custom_buddy: Some("2".to_owned()),
            visualizer_style: crate::views::visualizer::VisualizerStyle::Wave,
            visualizer_colors: crate::views::visualizer::VisualizerColors::Rainbow,
            ui_scale: 125,
            corners: crate::custom::Corners::Round,
            cover_style: crate::custom::CoverStyle::Vinyl,
            seek_shape: crate::custom::SeekShape::Straight,
            ambient: true,
            cover_tint: false,
            lyrics_translate: true,
            lyrics_size: crate::custom::LyricsSize::Large,
            lyrics_center: true,
            motion: crate::custom::Motion::Fast,
            directx: false,
            density: crate::custom::Density::Compact,
        };
        prefs.save(&path).expect("save");
        assert_eq!(GuiPrefs::load(&path), prefs);
        let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
    }

    #[test]
    fn missing_or_invalid_files_give_defaults() {
        assert_eq!(GuiPrefs::load(Path::new("definitely/not/here/gui.toml")), GuiPrefs::default());
        // An existing file, even broken, is not a first start.
        let existing = GuiPrefs { welcome_done: true, ..GuiPrefs::default() };
        assert_eq!(GuiPrefs::parse("this is [not toml"), existing);
        assert_eq!(GuiPrefs::parse(""), existing);
        let dir = std::env::temp_dir();
        assert_eq!(GuiPrefs::load(&dir), GuiPrefs::default(), "directories are ignored");
    }

    #[test]
    fn partial_files_keep_valid_fields() {
        let p = GuiPrefs::parse(
            "theme = \"dark\"\naccent = \"neon\"\ncompact_sidebar = 3\nwindow_size = [1000.0, 700.0]\n",
        );
        assert_eq!(p.theme, ThemeKind::Dark);
        assert_eq!(p.accent, AccentMode::Ghost, "unknown accent falls back to Ghost");
        assert!(!p.compact_sidebar);
        assert_eq!(p.window_size, Some([1000.0, 700.0]));
    }

    #[test]
    fn migration_from_older_files() {
        // A gui.toml written before the Ghost accent and the updater existed:
        // no accent key means the user never chose one, so Ghost applies.
        let p = GuiPrefs::parse(
            "theme = \"dark\"
compact_sidebar = true
mini_on_top = false
",
        );
        assert_eq!(p.accent, AccentMode::Ghost);
        assert!(p.auto_update, "updates are on unless turned off");
        assert!(p.compact_sidebar && !p.mini_on_top);
        // Explicit choices are kept.
        assert_eq!(
            GuiPrefs::parse(
                "accent = \"rose\"
"
            )
            .accent,
            AccentMode::Rose
        );
        assert_eq!(
            GuiPrefs::parse(
                "accent = \"brass\"
"
            )
            .accent,
            AccentMode::Brass
        );
        assert_eq!(
            GuiPrefs::parse(
                "accent = \"from-artwork\"
"
            )
            .accent,
            AccentMode::FromArtwork
        );
        // The removed custom logo setting is ignored.
        assert_eq!(
            GuiPrefs::parse(
                "logo_path = \"C:/x.png\"
theme = \"dark\"
auto_update = false
"
            ),
            GuiPrefs { theme: ThemeKind::Dark, auto_update: false, welcome_done: true, ..GuiPrefs::default() }
        );
    }

    #[test]
    fn absurd_geometry_is_dropped() {
        let p = GuiPrefs::parse("window_size = [10.0, 1e9]\nmini_position = [100.0, 50.0]\n");
        assert_eq!(p.window_size, None);
        assert_eq!(p.mini_position, Some([100.0, 50.0]));
    }

    #[test]
    fn default_file_uses_kebab_case() {
        let text = toml::to_string_pretty(&GuiPrefs::default()).expect("ser");
        assert!(text.contains("theme = \"true-black\""), "{text}");
        assert!(text.contains("accent = \"ghost\""), "{text}");
    }
}
