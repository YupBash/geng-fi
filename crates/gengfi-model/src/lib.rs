//! # gengfi-model
//!
//! The contract crate of the Geng-fi workspace. Everything that crosses a crate or
//! process boundary lives here:
//!
//! * domain types ([`media`], [`search`], [`player`]),
//! * the control protocol ([`command::Command`], [`event::Event`], [`api`] DTOs),
//! * service traits implemented by the backend crates ([`service`]),
//! * shared utilities with no I/O beyond the filesystem ([`paths`], [`time`]).
//!
//! The crate is intentionally dependency-light (serde, thiserror, crossbeam-channel,
//! directories) so that GUI clients, extensions and the daemon can all depend on it
//! without pulling the audio or network stacks.

pub mod api;
pub mod command;
pub mod diagnostics;
pub mod error;
pub mod event;
pub mod ids;
pub mod listen;
pub mod media;
pub mod offline;
pub mod paths;
pub mod player;
pub mod release_notes;
pub mod search;
pub mod service;
pub mod settings;
pub mod stats;
pub mod stream;
pub mod time;

pub use command::{Command, EnqueuePosition, OverlayAction};
pub use error::{ErrorKind, GengfiError, Result};
pub use event::Event;
pub use ids::{AlbumId, ArtistId, PlaylistId, VideoId};
pub use media::*;
pub use player::*;
pub use search::*;
pub use settings::{
    AudioEffects, AutoplayMode, AutoplayTuning, BlockTarget, BlockedArtist, BlockedTrack, Blocklist, Equalizer,
    PlaybackSettings, SleepTimer,
};
pub use stats::{ListenRecord, StatsRange, StatsReport};
pub use stream::*;

/// Version of the local HTTP API exposed by the daemon (bumped on breaking changes).
pub const API_VERSION: u32 = 1;

/// Internal product name: data/config directory names (`%APPDATA%\Geng-fi`,
/// `%LOCALAPPDATA%\Geng-fi`), mutex/window class names and user agents. Never
/// change it: the signed-in session and credentials live under these folders.
pub const APP_NAME: &str = "Geng-fi";

/// User-visible product name (window titles, tray, toasts, CLI help, web pages).
pub const DISPLAY_NAME: &str = "Geng-fi";

/// User-visible tagline shown next to [`DISPLAY_NAME`].
pub const TAGLINE: &str = "Music player lightweight";

/// GitHub repository (`owner/name`): source code, releases and the updater.
pub const GITHUB_REPO: &str = "YupBash/geng-fi";

/// The project on GitHub (source code, issues, releases).
pub fn project_url() -> String {
    format!("https://github.com/{GITHUB_REPO}")
}

/// The download page: the website in `site/`, published to GitHub Pages by
/// `.github/workflows/pages.yml`. Every "get Geng-fi" link of the app (such
/// as Discord's "What's Geng-fi?" button) points here, and the page of the
/// shared songs ([`listen`]) is below it.
pub const WEBSITE_URL: &str = "https://yupbash.github.io/geng-fi/";

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn site_file(name: &str) -> String {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../site").join(name);
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    /// The website in `site/` announces itself at [`WEBSITE_URL`] and offers
    /// the release of [`GITHUB_REPO`]: change both together.
    #[test]
    fn website_url_matches_the_site() {
        assert!(WEBSITE_URL.starts_with("https://") && WEBSITE_URL.ends_with('/'), "{WEBSITE_URL}");
        let download = format!("https://github.com/{GITHUB_REPO}/releases/latest/download/geng-fi.exe");
        let api = format!("https://api.github.com/repos/{GITHUB_REPO}/releases/latest");
        for (page, url) in [("index.html", WEBSITE_URL.to_owned()), ("fr/index.html", format!("{WEBSITE_URL}fr/"))] {
            let html = site_file(page);
            for tag in [
                format!(r#"<link rel="canonical" href="{url}">"#),
                format!(r#"<meta property="og:url" content="{url}">"#),
                format!(r#"<meta property="og:image" content="{WEBSITE_URL}og.png">"#),
                format!(r#"href="{download}""#),
            ] {
                assert!(html.contains(&tag), "{page} lacks {tag}");
            }
        }
        assert!(site_file("app.js").contains(&api), "app.js asks GitHub for the latest version");
        assert!(site_file("sitemap.xml").contains(&format!("<loc>{WEBSITE_URL}</loc>")));
        assert!(site_file("robots.txt").contains(&format!("Sitemap: {WEBSITE_URL}sitemap.xml")));
    }
}
