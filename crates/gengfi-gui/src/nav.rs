//! Routes of the central view and the back/forward navigation history.

use crate::i18n::tr;
use gengfi_model::{AlbumId, ArtistId, PlaylistId};

/// Maximum number of entries kept in each direction of the history.
pub const HISTORY_LIMIT: usize = 64;

/// A page of the central view.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Route {
    Home,
    Search,
    LibraryPlaylists,
    LikedSongs,
    LibraryAlbums,
    LibraryArtists,
    History,
    /// The music files of folders on this PC.
    LocalFiles,
    Queue,
    NowPlaying,
    Playlist(PlaylistId),
    Album(AlbumId),
    Artist(ArtistId),
    Settings,
    Stats,
    Together,
    Visualizer,
    Extensions,
    Diagnostics,
}

impl Route {
    /// Short English title (window title, breadcrumbs).
    pub fn title(&self) -> &'static str {
        match self {
            Route::Home => tr("Home"),
            Route::Search => tr("Search"),
            Route::LibraryPlaylists => tr("Playlists"),
            Route::LikedSongs => tr("Liked songs"),
            Route::LibraryAlbums => tr("Albums"),
            Route::LibraryArtists => tr("Artists"),
            Route::History => tr("History"),
            Route::LocalFiles => tr("Local files"),
            Route::Queue => tr("Queue"),
            Route::NowPlaying => tr("Now playing"),
            Route::Playlist(_) => tr("Playlist"),
            Route::Album(_) => tr("Album"),
            Route::Artist(_) => tr("Artist"),
            Route::Settings => tr("Settings"),
            Route::Stats => tr("Stats"),
            Route::Together => tr("Listen together"),
            Route::Visualizer => tr("Visualizer"),
            Route::Extensions => tr("Extensions"),
            Route::Diagnostics => tr("Diagnostics"),
        }
    }
}

/// Browser-like navigation history with bounded back/forward stacks.
#[derive(Debug)]
pub struct NavHistory {
    current: Route,
    back: Vec<Route>,
    forward: Vec<Route>,
}

/// First page shown: `GENGFI_START_PAGE` (`settings`, `extensions`,
/// `now-playing`, `stats`...) opens another page than Home. Used to take the
/// README screenshots (scripts/screenshots.ps1). `mini` and `visualizer` open
/// those windows over Home.
pub fn start_page() -> Route {
    std::env::var("GENGFI_START_PAGE").ok().and_then(|v| parse_page(&v)).unwrap_or(Route::Home)
}

fn parse_page(name: &str) -> Option<Route> {
    Some(match name.trim().to_ascii_lowercase().replace(['_', ' '], "-").as_str() {
        "home" => Route::Home,
        "search" => Route::Search,
        "playlists" => Route::LibraryPlaylists,
        "liked" | "liked-songs" => Route::LikedSongs,
        "albums" => Route::LibraryAlbums,
        "artists" => Route::LibraryArtists,
        "history" => Route::History,
        "local" | "local-files" => Route::LocalFiles,
        "queue" => Route::Queue,
        "now-playing" => Route::NowPlaying,
        "settings" => Route::Settings,
        "stats" => Route::Stats,
        "together" | "listen-together" => Route::Together,
        "visualizer" => Route::Visualizer,
        "extensions" => Route::Extensions,
        "diagnostics" => Route::Diagnostics,
        _ => return None,
    })
}

impl Default for NavHistory {
    fn default() -> Self {
        Self::new(Route::Home)
    }
}

impl NavHistory {
    /// Starts at `start` with empty stacks.
    pub fn new(start: Route) -> Self {
        Self { current: start, back: Vec::new(), forward: Vec::new() }
    }

    /// The page currently shown.
    pub fn current(&self) -> &Route {
        &self.current
    }

    /// Navigates to `route`. Returns `false` (and does nothing) when it is
    /// already the current page.
    pub fn push(&mut self, route: Route) -> bool {
        if route == self.current {
            return false;
        }
        let previous = std::mem::replace(&mut self.current, route);
        self.back.push(previous);
        if self.back.len() > HISTORY_LIMIT {
            self.back.remove(0);
        }
        self.forward.clear();
        true
    }

    /// `true` when [`Self::back`] would change the page.
    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    /// `true` when [`Self::forward`] would change the page.
    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    /// Goes one page back. Returns `true` if the page changed.
    pub fn back(&mut self) -> bool {
        match self.back.pop() {
            Some(route) => {
                let previous = std::mem::replace(&mut self.current, route);
                self.forward.push(previous);
                if self.forward.len() > HISTORY_LIMIT {
                    self.forward.remove(0);
                }
                true
            }
            None => false,
        }
    }

    /// Goes one page forward. Returns `true` if the page changed.
    pub fn forward(&mut self) -> bool {
        match self.forward.pop() {
            Some(route) => {
                let previous = std::mem::replace(&mut self.current, route);
                self.back.push(previous);
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_page_names() {
        assert_eq!(parse_page("Settings"), Some(Route::Settings));
        assert_eq!(parse_page("now_playing"), Some(Route::NowPlaying));
        assert_eq!(parse_page("liked songs"), Some(Route::LikedSongs));
        assert_eq!(parse_page("queue"), Some(Route::Queue));
        assert_eq!(parse_page("nope"), None);
    }

    #[test]
    fn back_and_forward() {
        let mut nav = NavHistory::default();
        assert!(!nav.can_go_back());
        assert!(nav.push(Route::Search));
        assert!(nav.push(Route::Album(AlbumId::new("MPRE1"))));
        assert!(!nav.push(Route::Album(AlbumId::new("MPRE1"))), "same page is not pushed twice");
        assert!(nav.back());
        assert_eq!(nav.current(), &Route::Search);
        assert!(nav.can_go_forward());
        assert!(nav.forward());
        assert_eq!(nav.current(), &Route::Album(AlbumId::new("MPRE1")));
        assert!(!nav.forward());
        assert!(nav.back() && nav.back());
        assert_eq!(nav.current(), &Route::Home);
        assert!(!nav.back());
    }

    #[test]
    fn push_clears_forward_stack() {
        let mut nav = NavHistory::default();
        nav.push(Route::Search);
        nav.back();
        nav.push(Route::Settings);
        assert!(!nav.can_go_forward());
        assert!(nav.back());
        assert_eq!(nav.current(), &Route::Home);
    }

    #[test]
    fn history_is_bounded() {
        let mut nav = NavHistory::default();
        for i in 0..(HISTORY_LIMIT * 2) {
            nav.push(Route::Playlist(PlaylistId::new(format!("PL{i}"))));
        }
        let mut steps = 0;
        while nav.back() {
            steps += 1;
        }
        assert_eq!(steps, HISTORY_LIMIT);
        assert_eq!(nav.current().title(), "Playlist");
    }
}
