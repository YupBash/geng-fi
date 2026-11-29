//! Response parsers.
//!
//! INTERFACE CONTRACT: `legato-ytm` calls exactly these functions. Keep the
//! signatures stable; the bodies live in the submodules and are re-exported here:
//!
//! | function | module |
//! |---|---|
//! | [`response_error`], [`visitor_data`], [`ytcfg`] | `misc` |
//! | [`search`], [`youtube_search`], [`suggestions`] | `search` |
//! | [`home`] | `home` |
//! | [`playlist`] | `playlist` |
//! | [`album`] | `album` |
//! | [`artist`] | `artist` |
//! | [`next`], [`lyrics`] | `next` |
//! | [`library_playlists`], [`library_albums`], [`library_artists`], [`history`], [`account`], [`created_playlist`] | `library` |
//!
//! Shared building blocks: `common` (runs, endpoints, thumbnails, continuations),
//! `items` (every item renderer → `MediaItem`) and `shelf` (carousels, shelves, grids).
//!
//! Every parser is panic-free on arbitrary JSON: unknown renderers are skipped and a
//! structurally unusable response yields `ErrorKind::Parse`.

mod album;
mod artist;
mod common;
mod home;
mod items;
mod library;
mod misc;
mod next;
mod playlist;
mod search;
mod shelf;

pub use album::album;
pub use artist::artist;
pub use home::home;
pub use library::{
    account, created_playlist, history, library_albums, library_artists, library_playlists,
};
pub use misc::{response_error, visitor_data, ytcfg};
pub use next::{lyrics, next};
pub use playlist::playlist;
pub use search::{search, suggestions, youtube_search};
