//! Library pages: playlists, liked songs, albums, artists and history.

use crate::i18n::{tr, trf};
use crate::n_;
use crate::nav::Route;
use crate::net::{After, Msg, Net};
use crate::paging::More;
use crate::state::Loadable;
use crate::theme::{self, Icon};
use crate::views::collection::{apply_playlist, playlist_body};
use crate::views::{Cx, Intent, PlayContext};
use crate::widgets::card::{self, CardData};
use crate::widgets::tracks::{TrackListOpts, track_list};
use crate::widgets::{buttons, common};
use egui::Ui;
use gengfi_model::{AlbumSummary, ArtistSummary, GengfiError, HistorySection, Page, Playlist, PlaylistSummary};

/// Upper bound on items kept per library grid.
pub const MAX_LIBRARY_ITEMS: usize = 2000;

/// The pages of the library, as tabs under its title.
pub const TABS: [(&str, Route); 6] = [
    (n_!("Playlists"), Route::LibraryPlaylists),
    (n_!("Albums"), Route::LibraryAlbums),
    (n_!("Artists"), Route::LibraryArtists),
    (n_!("History"), Route::History),
    (n_!("Local files"), Route::LocalFiles),
    (n_!("Stats"), Route::Stats),
];

/// The title of the library and its tabs, `open` being the current one.
pub fn header(ui: &mut Ui, cx: &mut Cx<'_>, open: &Route) {
    ui.add_space(theme::space::XS);
    ui.label(theme::title(tr("Library"), theme::size::PAGE_TITLE));
    ui.add_space(theme::space::M);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::splat(theme::space::S);
        for (label, route) in &TABS {
            if buttons::chip(ui, tr(label), route == open).clicked() && route != open {
                cx.navigate(route.clone());
            }
        }
    });
    ui.add_space(theme::space::XL);
}

/// Which library list a request belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shelf {
    Playlists,
    Liked,
    Albums,
    Artists,
    History,
}

/// A paginated grid list.
#[derive(Debug)]
pub struct PagedList<T> {
    pub data: Loadable<Page<T>>,
    more: More,
}

impl<T> Default for PagedList<T> {
    fn default() -> Self {
        Self { data: Loadable::Idle, more: More::Auto }
    }
}

impl<T> PagedList<T> {
    fn loading() -> Self {
        Self { data: Loadable::Loading, more: More::Auto }
    }

    fn apply(&mut self, after: After, result: gengfi_model::Result<Page<T>>) -> Option<GengfiError> {
        match after {
            Some(token) => self.more.apply(&mut self.data, &token, result),
            None => {
                self.data = Loadable::from_result(result);
                None
            }
        }
    }

    /// Starts loading the next page: the token to ask it with, if there is one.
    fn next(&mut self) -> After {
        let token = self.data.ready().filter(|p| p.items.len() < MAX_LIBRARY_ITEMS)?.continuation.clone();
        if token.is_none() || self.more == More::Loading {
            return None;
        }
        self.more = More::Loading;
        token
    }

    fn can_load_more(&self) -> bool {
        self.data.ready().is_some_and(|p| p.continuation.is_some() && p.items.len() < MAX_LIBRARY_ITEMS)
    }
}

/// All library pages.
#[derive(Debug, Default)]
pub struct LibraryPages {
    pub playlists: PagedList<PlaylistSummary>,
    pub albums: PagedList<AlbumSummary>,
    pub artists: PagedList<ArtistSummary>,
    pub liked: Loadable<Playlist>,
    liked_more: More,
    liked_selected: Option<usize>,
    liked_sort: crate::views::collection::PlaylistSort,
    liked_stale: bool,
    pub history: Loadable<Vec<HistorySection>>,
    history_selected: Option<usize>,
    /// Hidden playlists are listed too.
    show_hidden: bool,
}

/// The playlists to draw, each with its custom cover if any.
struct PlaylistsView<'a> {
    items: Vec<(&'a PlaylistSummary, Option<Vec<gengfi_model::Thumbnail>>)>,
    /// How many are hidden (listed or not).
    hidden: usize,
}

fn playlists_view<'a>(
    all: &'a [PlaylistSummary],
    prefs: &crate::prefs::GuiPrefs,
    show_hidden: bool,
) -> PlaylistsView<'a> {
    let is_hidden = |p: &PlaylistSummary| prefs.hidden_playlists.iter().any(|h| h == p.id.as_str());
    let hidden = all.iter().filter(|p| is_hidden(p)).count();
    let items = all
        .iter()
        .filter(|p| show_hidden || !is_hidden(p))
        .map(|p| {
            let cover = prefs.playlist_images.get(p.id.as_str());
            (p, cover.map(|c| crate::views::playlist_edit::local_thumbnails(c)))
        })
        .collect();
    PlaylistsView { items, hidden }
}

impl LibraryPages {
    /// Loads `shelf` if it isn't loaded yet.
    pub fn ensure(&mut self, shelf: Shelf, net: &Net) {
        let needed = match shelf {
            Shelf::Playlists => self.playlists.data.needs_load(),
            Shelf::Albums => self.albums.data.needs_load(),
            Shelf::Artists => self.artists.data.needs_load(),
            Shelf::Liked => self.liked.needs_load(),
            Shelf::History => self.history.needs_load(),
        };
        if needed {
            self.reload(shelf, net);
        }
    }

    /// Shows the liked songs: every one of them, unless gone `back` to a search.
    pub fn open_liked(&mut self, back: bool, net: &Net) {
        if !back {
            self.liked_sort.query.clear();
        }
        if std::mem::take(&mut self.liked_stale) {
            self.reload(Shelf::Liked, net);
        } else {
            self.ensure(Shelf::Liked, net);
        }
    }

    /// A song was liked or unliked: the list loads again at the next visit.
    pub fn liked_changed(&mut self) {
        self.liked_stale = true;
    }

    /// Clears the search of the liked songs. Returns `false` if there was none.
    pub fn clear_liked_search(&mut self) -> bool {
        self.liked_sort.clear_search()
    }

    /// (Re)loads the first page of `shelf`.
    pub fn reload(&mut self, shelf: Shelf, net: &Net) {
        match shelf {
            Shelf::Playlists => {
                self.playlists = PagedList::loading();
                net.fetch(|c| Msg::LibraryPlaylists { after: None, result: c.library_playlists(None) });
            }
            Shelf::Albums => {
                self.albums = PagedList::loading();
                net.fetch(|c| Msg::LibraryAlbums { after: None, result: c.library_albums(None) });
            }
            Shelf::Artists => {
                self.artists = PagedList::loading();
                net.fetch(|c| Msg::LibraryArtists { after: None, result: c.library_artists(None) });
            }
            Shelf::Liked => {
                self.liked = Loadable::Loading;
                self.liked_more = More::Auto;
                self.liked_selected = None;
                net.fetch(|c| Msg::Liked { after: None, result: c.liked_songs(None) });
            }
            Shelf::History => {
                self.history = Loadable::Loading;
                self.history_selected = None;
                net.fetch(|c| Msg::History(c.history()));
            }
        }
    }

    /// Requests the next page of `shelf`.
    pub fn load_more(&mut self, shelf: Shelf, net: &Net) {
        match shelf {
            Shelf::Playlists => {
                if let Some(t) = self.playlists.next() {
                    net.fetch(move |c| Msg::LibraryPlaylists { result: c.library_playlists(Some(&t)), after: Some(t) });
                }
            }
            Shelf::Albums => {
                if let Some(t) = self.albums.next() {
                    net.fetch(move |c| Msg::LibraryAlbums { result: c.library_albums(Some(&t)), after: Some(t) });
                }
            }
            Shelf::Artists => {
                if let Some(t) = self.artists.next() {
                    net.fetch(move |c| Msg::LibraryArtists { result: c.library_artists(Some(&t)), after: Some(t) });
                }
            }
            Shelf::Liked => {
                let token = self.liked.ready().and_then(|p| p.continuation.clone());
                if let Some(t) = token.filter(|_| self.liked_more != More::Loading) {
                    self.liked_more = More::Loading;
                    net.fetch(move |c| Msg::Liked { result: c.liked_songs(Some(&t)), after: Some(t) });
                }
            }
            Shelf::History => {}
        }
    }

    /// Applies a library response. Returns the error to show when a next page failed.
    pub fn apply(&mut self, msg: Msg, net: &Net) -> Option<GengfiError> {
        match msg {
            Msg::LibraryPlaylists { after, result } => {
                let error = self.playlists.apply(after, result);
                // Every playlist at once: the "Add to playlist" menu lists them.
                if self.playlists.more == More::Auto {
                    self.load_more(Shelf::Playlists, net);
                }
                error
            }
            Msg::LibraryAlbums { after, result } => self.albums.apply(after, result),
            Msg::LibraryArtists { after, result } => self.artists.apply(after, result),
            Msg::Liked { after, result } => apply_playlist(&mut self.liked, &mut self.liked_more, after, result),
            Msg::History(result) => {
                self.history = Loadable::from_result(result);
                None
            }
            _ => None,
        }
    }

    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, shelf: Shelf) {
        match shelf {
            Shelf::Playlists => {
                header(ui, cx, &Route::LibraryPlaylists);
                if buttons::pill_button(ui, Some(Icon::Add), tr("Import from Spotify, Deezer, Apple Music…"), false)
                    .clicked()
                {
                    cx.emit(Intent::ImportPlaylist);
                }
                ui.add_space(theme::space::L);
                let more = match &self.playlists.data {
                    Loadable::Ready(page) if !page.items.is_empty() => {
                        let view = playlists_view(&page.items, cx.prefs, self.show_hidden);
                        if view.hidden > 0 {
                            let label = if self.show_hidden {
                                tr("Hide hidden playlists").to_owned()
                            } else {
                                trf("Show hidden playlists ({n})", &[("n", &view.hidden.to_string())])
                            };
                            if buttons::text_link(
                                ui,
                                &label,
                                theme::regular(theme::size::CAPTION),
                                theme::palette::text_dim(),
                            )
                            .clicked()
                            {
                                self.show_hidden = !self.show_hidden;
                            }
                            ui.add_space(6.0);
                        }
                        card::grid(ui, cx, &view.items, |(p, thumbs)| CardData {
                            thumbnails: thumbs.as_deref().unwrap_or(&p.thumbnails),
                            ..CardData::from_playlist(p)
                        });
                        self.playlists.can_load_more() && common::load_more(ui, self.playlists.more)
                    }
                    _ => grid_page(
                        ui,
                        cx,
                        &self.playlists,
                        Icon::Playlist,
                        tr("No playlists yet"),
                        CardData::from_playlist,
                    ),
                };
                if more {
                    self.load_more(shelf, cx.net);
                }
            }
            Shelf::Albums => {
                header(ui, cx, &Route::LibraryAlbums);
                if grid_page(ui, cx, &self.albums, Icon::Album, tr("No saved albums"), CardData::from_album) {
                    self.load_more(shelf, cx.net);
                }
            }
            Shelf::Artists => {
                header(ui, cx, &Route::LibraryArtists);
                if grid_page(ui, cx, &self.artists, Icon::Artist, tr("No artists yet"), CardData::from_artist) {
                    self.load_more(shelf, cx.net);
                }
            }
            Shelf::Liked => {
                if playlist_body(
                    ui,
                    cx,
                    &self.liked,
                    self.liked_more,
                    &mut self.liked_selected,
                    &mut self.liked_sort,
                    tr("Liked songs"),
                ) {
                    self.load_more(shelf, cx.net);
                }
            }
            Shelf::History => {
                header(ui, cx, &Route::History);
                match &self.history {
                    Loadable::Idle | Loadable::Loading => common::loading(ui, tr("Loading your history…")),
                    Loadable::Failed(e) => {
                        if common::error_state(ui, cx, e) {
                            cx.emit(Intent::Reload);
                        }
                    }
                    Loadable::Ready(sections) if sections.iter().all(|s| s.tracks.is_empty()) => {
                        if common::empty_state_action(
                            ui,
                            Icon::History,
                            tr("No history yet"),
                            tr("Tracks you play while signed in show up here."),
                            tr("Search for music"),
                        ) {
                            cx.navigate(Route::Search);
                        }
                    }
                    Loadable::Ready(sections) => {
                        common::first_section(ui);
                        for (i, section) in sections.iter().enumerate() {
                            if section.tracks.is_empty() {
                                continue;
                            }
                            common::section_title(ui, &section.title);
                            let mut opts = TrackListOpts::new(PlayContext::List(Some(tr("History"))));
                            opts.primary = i == 0;
                            let mut sel = if i == 0 { self.history_selected } else { None };
                            track_list(ui, cx, &section.tracks, opts, &mut sel);
                            if i == 0 {
                                self.history_selected = sel;
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Draws a card grid page; returns `true` when "load more" was clicked.
fn grid_page<'a, T>(
    ui: &mut Ui,
    cx: &mut Cx<'_>,
    list: &'a PagedList<T>,
    icon: Icon,
    empty: &str,
    to_card: impl Fn(&'a T) -> CardData<'a>,
) -> bool {
    match &list.data {
        Loadable::Idle | Loadable::Loading => {
            common::loading(ui, tr("Loading…"));
            false
        }
        Loadable::Failed(e) => {
            if common::error_state(ui, cx, e) {
                cx.emit(Intent::Reload);
            }
            false
        }
        Loadable::Ready(page) if page.items.is_empty() => {
            if common::empty_state_action(
                ui,
                icon,
                empty,
                tr("Sign in to see your library. Already signed in? Save something on YouTube Music first."),
                tr("Open settings"),
            ) {
                cx.navigate(Route::Settings);
            }
            false
        }
        Loadable::Ready(page) => {
            card::grid(ui, cx, &page.items, to_card);
            list.can_load_more() && common::load_more(ui, list.more)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_playlists_and_custom_covers() {
        let pl = |id: &str| PlaylistSummary {
            id: id.into(),
            title: id.into(),
            author: None,
            subtitle: None,
            track_count: None,
            thumbnails: Vec::new(),
        };
        let all = [pl("PLa"), pl("PLb"), pl("PLc")];
        let prefs = crate::prefs::GuiPrefs {
            hidden_playlists: vec!["PLb".into()],
            playlist_images: [("PLc".to_owned(), "/covers/c.png".to_owned())].into(),
            ..Default::default()
        };
        let view = playlists_view(&all, &prefs, false);
        assert_eq!(view.hidden, 1);
        let ids: Vec<_> = view.items.iter().map(|(p, _)| p.id.as_str()).collect();
        assert_eq!(ids, ["PLa", "PLc"]);
        assert_eq!(view.items[1].1.as_ref().unwrap()[0].url, "local:/covers/c.png");
        assert_eq!(playlists_view(&all, &prefs, true).items.len(), 3);
    }

    #[test]
    fn a_new_like_shows_at_the_next_visit() {
        let net = Net::new(egui::Context::default());
        let mut library = LibraryPages::default();
        let songs = |n: usize| {
            let result = Ok(Playlist { tracks: vec![Default::default(); n], ..Default::default() });
            Msg::Liked { after: None, result }
        };
        let count = |library: &LibraryPages| library.liked.ready().map(|p| p.tracks.len());
        library.open_liked(false, &net);
        assert!(matches!(library.liked, Loadable::Loading));
        library.apply(songs(3), &net);
        library.liked_sort.query = "love".into();
        library.open_liked(true, &net);
        assert_eq!((count(&library), library.liked_sort.query.as_str()), (Some(3), "love"), "gone back to: as it was");
        library.open_liked(false, &net);
        assert_eq!((count(&library), library.liked_sort.query.as_str()), (Some(3), ""), "a new visit: every song");
        library.liked_changed();
        assert_eq!(count(&library), Some(3), "the page on screen stays as it is");
        library.open_liked(true, &net);
        assert!(matches!(library.liked, Loadable::Loading));
        library.apply(songs(4), &net);
        library.open_liked(false, &net);
        assert_eq!(count(&library), Some(4), "loaded once");
    }

    #[test]
    fn a_failed_page_is_tried_again_at_the_next_visit() {
        let net = Net::new(egui::Context::default());
        let mut library = LibraryPages::default();
        library.ensure(Shelf::Albums, &net);
        library.apply(Msg::LibraryAlbums { after: None, result: Err(GengfiError::network("down")) }, &net);
        assert!(matches!(library.albums.data, Loadable::Failed(_)));
        library.ensure(Shelf::Albums, &net);
        assert!(matches!(library.albums.data, Loadable::Loading));
    }

    #[test]
    fn every_playlist_is_loaded_for_the_add_menu() {
        let net = Net::new(egui::Context::default());
        let mut library = LibraryPages::default();
        let page = |id: &str, continuation: Option<&str>| {
            let summary = PlaylistSummary {
                id: id.into(),
                title: id.into(),
                author: None,
                subtitle: None,
                track_count: None,
                thumbnails: Vec::new(),
            };
            Ok(Page { items: vec![summary], continuation: continuation.map(str::to_owned) })
        };
        library.ensure(Shelf::Playlists, &net);
        library.apply(Msg::LibraryPlaylists { after: None, result: page("PLa", Some("t1")) }, &net);
        assert_eq!(library.playlists.more, More::Loading, "the next page is asked at once");
        library.apply(Msg::LibraryPlaylists { after: Some("t1".into()), result: page("PLb", Some("t2")) }, &net);
        assert_eq!(library.playlists.more, More::Loading);
        let failed = Err(GengfiError::network("down"));
        library.apply(Msg::LibraryPlaylists { after: Some("t2".into()), result: failed }, &net);
        assert_eq!(library.playlists.more, More::Paused, "no endless retries");
        assert_eq!(library.playlists.data.ready().map(|p| p.items.len()), Some(2));
    }

    #[test]
    fn paged_lists_append_and_stop() {
        let mut list: PagedList<u32> = PagedList::default();
        assert_eq!(list.next(), None);
        list.apply(None, Ok(Page { items: vec![1, 2], continuation: Some("t1".into()) }));
        assert_eq!(list.next().as_deref(), Some("t1"));
        assert_eq!(list.next(), None, "one page at a time");
        assert!(list.apply(Some("t1".into()), Ok(Page { items: vec![3], continuation: None })).is_none());
        assert_eq!(list.data.ready().map(|p| p.items.len()), Some(3));
        assert!(!list.can_load_more());
        list.apply(None, Ok(Page { items: vec![0; MAX_LIBRARY_ITEMS], continuation: Some("t".into()) }));
        assert!(!list.can_load_more() && list.next().is_none(), "bounded");
        let error = list.apply(Some("t".into()), Err(GengfiError::network("down")));
        assert_eq!(error.map(|e| e.message).as_deref(), Some("down"));
    }
}
