//! GUI preferences persisted in `<config_dir>/gui.toml` (theme, accent,
//! sidebar, window geometry, custom logo). A missing or invalid file yields defaults; a
//! partially valid file keeps the fields it can read.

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
    /// Icons-only sidebar, whatever the window width.
    pub compact_sidebar: bool,
    /// Inner size of the full window, in points.
    pub window_size: Option<[f32; 2]>,
    /// Outer position of the mini player, in points.
    pub mini_position: Option<[f32; 2]>,
    pub mini_on_top: bool,
    /// Custom logo image (PNG/JPEG/WebP) replacing the ghost mascot in the
    /// sidebar and mini mode. `None` = the built-in mascot.
    pub logo_path: Option<String>,
}

impl Default for GuiPrefs {
    fn default() -> Self {
        Self {
            theme: ThemeKind::TrueBlack,
            accent: AccentMode::Ghost,
            compact_sidebar: false,
            window_size: None,
            mini_position: None,
            mini_on_top: true,
            logo_path: None,
        }
    }
}

/// Field-by-field view used to salvage what a damaged file still holds.
#[derive(Deserialize)]
struct Loose {
    theme: Option<toml::Value>,
    accent: Option<toml::Value>,
    compact_sidebar: Option<toml::Value>,
    window_size: Option<toml::Value>,
    mini_position: Option<toml::Value>,
    mini_on_top: Option<toml::Value>,
    logo_path: Option<toml::Value>,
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
        if let Ok(p) = toml::from_str::<GuiPrefs>(text) {
            return p.sanitized();
        }
        let Ok(loose) = toml::from_str::<Loose>(text) else { return Self::default() };
        let d = Self::default();
        Self {
            theme: field(loose.theme).unwrap_or(d.theme),
            accent: field(loose.accent).unwrap_or(d.accent),
            compact_sidebar: field(loose.compact_sidebar).unwrap_or(d.compact_sidebar),
            window_size: field(loose.window_size),
            mini_position: field(loose.mini_position),
            mini_on_top: field(loose.mini_on_top).unwrap_or(d.mini_on_top),
            logo_path: field(loose.logo_path),
        }
        .sanitized()
    }

    fn sanitized(mut self) -> Self {
        self.window_size = self.window_size.filter(|s| sane(*s, 200.0));
        self.mini_position = self.mini_position.filter(|p| sane(*p, -10_000.0));
        self.logo_path = self.logo_path.map(|p| p.trim().to_owned()).filter(|p| !p.is_empty() && p.len() <= 4096);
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
            compact_sidebar: true,
            window_size: Some([1400.0, 900.0]),
            mini_position: Some([-1200.0, 40.0]),
            mini_on_top: false,
            logo_path: Some("C:/Pictures/my logo.png".into()),
        };
        prefs.save(&path).expect("save");
        assert_eq!(GuiPrefs::load(&path), prefs);
        let _ = std::fs::remove_dir_all(path.parent().expect("dir"));
    }

    #[test]
    fn missing_or_invalid_files_give_defaults() {
        assert_eq!(GuiPrefs::load(Path::new("definitely/not/here/gui.toml")), GuiPrefs::default());
        assert_eq!(GuiPrefs::parse("this is [not toml"), GuiPrefs::default());
        assert_eq!(GuiPrefs::parse(""), GuiPrefs::default());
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
        // A gui.toml written before the Ghost accent and the custom logo existed:
        // no accent key means the user never chose one, so Ghost applies.
        let p = GuiPrefs::parse(
            "theme = \"dark\"
compact_sidebar = true
mini_on_top = false
",
        );
        assert_eq!(p.accent, AccentMode::Ghost);
        assert_eq!(p.logo_path, None);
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
        // Blank logo paths mean "no custom logo".
        assert_eq!(
            GuiPrefs::parse(
                "logo_path = \"   \"
"
            )
            .logo_path,
            None
        );
        assert_eq!(
            GuiPrefs::parse(
                "logo_path = 5
theme = \"dark\"
"
            )
            .theme,
            ThemeKind::Dark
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
