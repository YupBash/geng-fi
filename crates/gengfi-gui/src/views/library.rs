//! Library pages: playlists, liked songs, albums, artists and history.

use crate::i18n::{tr, trf};
use crate::net::{Msg, Net};
use crate::state::Loadable;
use crate::theme::Icon;
use crate::views::collection::{apply_playlist, playlist_body};
use crate::views::{Cx, Intent, PlayContext};
use crate::widgets::card::{self, CardData};
use crate::widgets::tracks::{TrackListOpts, track_list};
use crate::widgets::{buttons, common};
use egui::Ui;
use gengfi_model::{AlbumSummary, ArtistSummary, HistorySection, Page, Playlist, PlaylistSummary};

/// Upper bound on items kept per library grid.
pub const MAX_LIBRARY_ITEMS: usize = 2000;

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
    pub loading_more: bool,
}

impl<T> Default for PagedList<T> {
    fn default() -> Self {
        Self { data: Loadable::Idle, loading_more: false }
    }
}

impl<T> PagedList<T> {
    fn apply(&mut self, append: bool, result: gengfi_model::Result<Page<T>>) -> Option<String> {
        if !append {
            self.data = Loadable::from_result(result);
            return None;
        }
        self.loading_more = false;
        match (result, self.data.ready_mut()) {
            (Ok(more), Some(page)) => {
                page.items.extend(more.items);
                page.continuation = more.continuation;
                None
            }
            (Err(e), Some(page)) => {
                page.continuation = None;
                Some(e.message)
            }
            _ => None,
        }
    }

    fn next_token(&self) -> Option<String> {
        let page = self.data.ready()?;
        if self.loading_more || page.items.len() >= MAX_LIBRARY_ITEMS {
            return None;
        }
        page.continuation.clone()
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
    liked_loading_more: bool,
    liked_selected: Option<usize>,
    liked_sort: crate::views::collection::PlaylistSort,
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
    /// Loads `shelf` if it was never loaded.
    pub fn ensure(&mut self, shelf: Shelf, net: &Net) {
        let idle = match shelf {
            Shelf::Playlists => matches!(self.playlists.data, Loadable::Idle),
            Shelf::Albums => matches!(self.albums.data, Loadable::Idle),
            Shelf::Artists => matches!(self.artists.data, Loadable::Idle),
            Shelf::Liked => matches!(self.liked, Loadable::Idle),
            Shelf::History => matches!(self.history, Loadable::Idle),
        };
        if idle {
            self.reload(shelf, net);
        }
    }

    /// (Re)loads the first page of `shelf`.
    pub fn reload(&mut self, shelf: Shelf, net: &Net) {
        match shelf {
            Shelf::Playlists => {
                self.playlists = PagedList { data: Loadable::Loading, loading_more: false };
                net.fetch(|c| Msg::LibraryPlaylists { append: false, result: c.library_playlists(None) });
            }
            Shelf::Albums => {
                self.albums = PagedList { data: Loadable::Loading, loading_more: false };
                net.fetch(|c| Msg::LibraryAlbums { append: false, result: c.library_albums(None) });
            }
            Shelf::Artists => {
                self.artists = PagedList { data: Loadable::Loading, loading_more: false };
                net.fetch(|c| Msg::LibraryArtists { append: false, result: c.library_artists(None) });
            }
            Shelf::Liked => {
                self.liked = Loadable::Loading;
                self.liked_loading_more = false;
                self.liked_selected = None;
                net.fetch(|c| Msg::Liked { append: false, result: c.liked_songs(None) });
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
                if let Some(t) = self.playlists.next_token() {
                    self.playlists.loading_more = true;
                    net.fetch(move |c| Msg::LibraryPlaylists { append: true, result: c.library_playlists(Some(&t)) });
                }
            }
            Shelf::Albums => {
                if let Some(t) = self.albums.next_token() {
                    self.albums.loading_more = true;
                    net.fetch(move |c| Msg::LibraryAlbums { append: true, result: c.library_albums(Some(&t)) });
                }
            }
            Shelf::Artists => {
                if let Some(t) = self.artists.next_token() {
                    self.artists.loading_more = true;
                    net.fetch(move |c| Msg::LibraryArtists { append: true, result: c.library_artists(Some(&t)) });
                }
            }
            Shelf::Liked => {
                let token = self.liked.ready().and_then(|p| p.continuation.clone());
                if let Some(t) = token.filter(|_| !self.liked_loading_more) {
                    self.liked_loading_more = true;
                    net.fetch(move |c| Msg::Liked { append: true, result: c.liked_songs(Some(&t)) });
                }
            }
            Shelf::History => {}
        }
    }

    /// Applies a library response. Returns an error for a toast on failed continuations.
    pub fn apply(&mut self, msg: Msg) -> Option<String> {
        match msg {
            Msg::LibraryPlaylists { append, result } => self.playlists.apply(append, result),
            Msg::LibraryAlbums { append, result } => self.albums.apply(append, result),
            Msg::LibraryArtists { append, result } => self.artists.apply(append, result),
            Msg::Liked { append, result } => {
                apply_playlist(&mut self.liked, &mut self.liked_loading_more, append, result)
            }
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
                common::page_title(ui, tr("Playlists"), Some(tr("Your saved and created playlists")));
                if buttons::pill_button(ui, Some(Icon::Add), tr("Import from Spotify, Deezer, Apple Music…"), false)
                    .clicked()
                {
                    cx.emit(Intent::ImportPlaylist);
                }
                ui.add_space(10.0);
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
                                crate::theme::regular(crate::theme::size::CAPTION),
                                crate::theme::palette::text_dim(),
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
                        self.playlists.can_load_more() && common::load_more(ui, self.playlists.loading_more)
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
                common::page_title(ui, tr("Albums"), Some(tr("Albums saved to your library")));
                if grid_page(ui, cx, &self.albums, Icon::Album, tr("No saved albums"), CardData::from_album) {
                    self.load_more(shelf, cx.net);
                }
            }
            Shelf::Artists => {
                common::page_title(ui, tr("Artists"), Some(tr("Artists you follow or listen to")));
                if grid_page(ui, cx, &self.artists, Icon::Artist, tr("No artists yet"), CardData::from_artist) {
                    self.load_more(shelf, cx.net);
                }
            }
            Shelf::Liked => {
                if playlist_body(
                    ui,
                    cx,
                    &self.liked,
                    self.liked_loading_more,
                    &mut self.liked_selected,
                    &mut self.liked_sort,
                    tr("Liked songs"),
                ) {
                    self.load_more(shelf, cx.net);
                }
            }
            Shelf::History => {
                common::page_title(ui, tr("History"), Some(tr("Recently played on your account")));
                match &self.history {
                    Loadable::Idle | Loadable::Loading => common::loading(ui, tr("Loading your history…")),
                    Loadable::Failed(e) => {
                        if common::error_state(ui, e) {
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
                            cx.navigate(crate::nav::Route::Search);
                        }
                    }
                    Loadable::Ready(sections) => {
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
            if common::error_state(ui, e) {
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
                cx.navigate(crate::nav::Route::Settings);
            }
            false
        }
        Loadable::Ready(page) => {
            card::grid(ui, cx, &page.items, to_card);
            list.can_load_more() && common::load_more(ui, list.loading_more)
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
    fn paged_lists_append_and_stop() {
        let mut list: PagedList<u32> = PagedList::default();
        assert!(list.next_token().is_none());
        list.apply(false, Ok(Page { items: vec![1, 2], continuation: Some("t1".into()) }));
        assert_eq!(list.next_token().as_deref(), Some("t1"));
        list.loading_more = true;
        assert!(list.next_token().is_none(), "one continuation at a time");
        assert!(list.apply(true, Ok(Page { items: vec![3], continuation: None })).is_none());
        assert!(!list.loading_more);
        assert_eq!(list.data.ready().map(|p| p.items.len()), Some(3));
        assert!(!list.can_load_more());
        list.apply(false, Ok(Page { items: vec![0; MAX_LIBRARY_ITEMS], continuation: Some("t".into()) }));
        assert!(!list.can_load_more(), "bounded");
        let err = list.apply(true, Err(gengfi_model::GengfiError::network("down")));
        assert_eq!(err.as_deref(), Some("down"));
    }
}
