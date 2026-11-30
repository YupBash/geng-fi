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
pub mod media;
pub mod offline;
pub mod paths;
pub mod player;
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

/// Web page of the project.
pub fn project_url() -> String {
    format!("https://github.com/{GITHUB_REPO}")
}
