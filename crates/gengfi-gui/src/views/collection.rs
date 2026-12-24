//! Playlist and album detail pages (header with artwork and play/shuffle
//! buttons, then the track table).

use crate::format;
use crate::i18n::tr;
use crate::nav::Route;
use crate::net::{After, Msg, Net};
use crate::offline::OfflineAction;
use crate::paging::More;
use crate::places::{Place, PlaceKind};
use crate::recent::Recent;
use crate::state::Loadable;
use crate::theme::{self, Icon, palette};
use crate::views::{Collection, Cx, Intent, PlayContext, queueable};
use crate::widgets::tracks::{TrackListOpts, track_list};
use crate::widgets::{art, buttons, common};
use egui::{RichText, Sense, Ui};
use gengfi_model::{
    Album, AlbumId, AlbumKind, ArtistRef, Command, EnqueuePosition, GengfiError, Playlist, PlaylistId, SortedTracks,
    Thumbnail, TrackSort,
};
use std::time::Instant;

/// Upper bound on loaded playlist tracks (continuations stop there).
pub const MAX_PLAYLIST_TRACKS: usize = 5000;
/// Songs in the first page of a playlist.
const FIRST_PAGE: usize = 100;

/// Header button pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaderAction {
    None,
    Play,
    Shuffle,
    Enqueue,
    /// Keep offline / stop keeping offline.
    Offline,
}

/// Data shown in a detail page header.
pub struct Header<'a> {
    pub thumbnails: &'a [Thumbnail],
    pub kind: &'a str,
    pub title: &'a str,
    pub artists: &'a [ArtistRef],
    /// Facts shown as separate dim labels (track count, year, duration).
    pub meta: Vec<String>,
    pub description: Option<&'a str>,
    pub round: bool,
    /// Offline button: `None` = not offered, `Some(pinned)`.
    pub offline: Option<bool>,
    /// What the pin button keeps in the sidebar.
    pub place: Option<Place>,
}

/// Draws a detail header and returns the button pressed.
pub fn header(ui: &mut Ui, cx: &mut Cx<'_>, h: &Header<'_>) -> HeaderAction {
    let mut action = HeaderAction::None;
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        let side = 208.0;
        let radius = if h.round { 104 } else { theme::radius_art() };
        art::square(ui, cx.art, h.thumbnails, side, radius, h.title, Sense::hover());
        ui.add_space(28.0);
        ui.vertical(|ui| {
            ui.set_max_width((ui.available_width() - 8.0).max(200.0));
            ui.add_space(24.0);
            common::caption(ui, h.kind);
            ui.add_space(4.0);
            ui.add(
                egui::Label::new(
                    RichText::new(h.title).font(theme::display(theme::size::PAGE_TITLE)).color(palette::text()),
                )
                .wrap(),
            );
            ui.add_space(6.0);
            if !h.artists.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    for (i, a) in h.artists.iter().enumerate() {
                        if i > 0 {
                            ui.label(RichText::new(", ").color(palette::text_dim()));
                        }
                        match &a.id {
                            Some(id) => {
                                if buttons::text_link(ui, &a.name, theme::strong(theme::size::BODY), palette::text())
                                    .clicked()
                                {
                                    cx.navigate(Route::Artist(id.clone()));
                                }
                            }
                            None => {
                                ui.label(
                                    RichText::new(&a.name)
                                        .font(theme::strong(theme::size::BODY))
                                        .color(palette::text()),
                                );
                            }
                        }
                    }
                });
            }
            if !h.meta.is_empty() {
                ui.add_space(2.0);
                common::meta_row(ui, &h.meta, palette::text_dim());
            }
            if let Some(d) = h.description.filter(|d| !d.trim().is_empty()) {
                ui.add_space(4.0);
                let text = RichText::new(format::ellipsize(d.trim(), 280))
                    .font(theme::regular(theme::size::SECONDARY))
                    .color(palette::text_faint());
                ui.add(egui::Label::new(text).wrap());
            }
            ui.add_space(16.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                if buttons::pill_button(ui, Some(Icon::Play), tr("Play"), true).clicked() {
                    action = HeaderAction::Play;
                }
                if buttons::pill_button(ui, Some(Icon::Shuffle), tr("Shuffle"), false).clicked() {
                    action = HeaderAction::Shuffle;
                }
                if buttons::pill_button(ui, Some(Icon::Add), tr("Add to queue"), false).clicked() {
                    action = HeaderAction::Enqueue;
                }
                if let Some(pinned) = h.offline {
                    let (icon, label, tip) = if pinned {
                        (
                            Icon::Check,
                            tr("Kept offline"),
                            tr("Downloaded for offline listening. Click to remove the downloads."),
                        )
                    } else {
                        (Icon::Add, tr("Keep offline"), tr("Download every song to listen without a connection."))
                    };
                    if buttons::pill_button(ui, Some(icon), label, false).on_hover_text(tip).clicked() {
                        action = HeaderAction::Offline;
                    }
                }
                crate::widgets::places::pin_button(ui, cx, h.place.clone());
            });
        });
    });
    ui.add_space(theme::GAP * 1.5);
    action
}

/// Playlist detail page (also used for "Liked songs").
#[derive(Debug, Default)]
pub struct PlaylistPage {
    pub id: Option<PlaylistId>,
    pub data: Loadable<Playlist>,
    pub more: More,
    pub selected: Option<usize>,
    pub sort: PlaylistSort,
    /// It changed since it was loaded: load it again at the next visit.
    stale: bool,
    left: Recent<PlaylistId, LeftPlaylist>,
}

/// A playlist page as it was when left.
#[derive(Debug)]
struct LeftPlaylist {
    playlist: Playlist,
    selected: Option<usize>,
    query: String,
}

/// The order a playlist page shows its songs in (kept from one playlist to
/// the next), and the songs in that order.
#[derive(Debug, Default)]
pub struct PlaylistSort {
    pub sort: TrackSort,
    view: SortedTracks,
    /// Search inside the playlist (empty: every song).
    pub query: String,
    /// The songs of `view` matching `query`, and what they were filtered from.
    filtered: Vec<gengfi_model::Track>,
    filter_key: Option<FilterKey>,
}

/// What a filtered list was made from: query, order, length, first and last songs.
type FilterKey = (String, TrackSort, usize, Option<gengfi_model::VideoId>, Option<gengfi_model::VideoId>);

impl PlaylistSort {
    /// The songs shown: in the chosen order, then filtered by the search.
    fn shown<'a>(&'a mut self, tracks: &'a [gengfi_model::Track]) -> &'a [gengfi_model::Track] {
        let query = self.query.trim();
        if query.is_empty() {
            return self.view.get(self.sort, tracks);
        }
        let key = Some((
            query.to_owned(),
            self.sort,
            tracks.len(),
            tracks.first().map(|t| t.video_id.clone()),
            tracks.last().map(|t| t.video_id.clone()),
        ));
        if self.filter_key != key {
            let query = query.to_owned();
            self.filtered = self.view.get(self.sort, tracks).iter().filter(|t| t.matches(&query)).cloned().collect();
            self.filter_key = key;
        }
        &self.filtered
    }

    fn filtering(&self) -> bool {
        !self.query.trim().is_empty()
    }

    /// Clears the search. Returns `false` if there was none.
    pub fn clear_search(&mut self) -> bool {
        !std::mem::take(&mut self.query).is_empty()
    }
}

impl PlaylistPage {
    /// The playlist on the page, once loaded.
    pub fn place(&self) -> Option<Place> {
        let p = self.data.ready()?;
        let first = || p.tracks.first().map(|t| t.thumbnails.as_slice()).unwrap_or_default();
        let cover = if p.thumbnails.is_empty() { first() } else { &p.thumbnails };
        Place::new(PlaceKind::Playlist, p.id.as_str(), &p.title, cover)
    }

    /// Shows playlist `id`, loading it if it is not the one already shown.
    pub fn open(&mut self, id: &PlaylistId, net: &Net) {
        let same = self.id.as_ref() == Some(id);
        if !same {
            self.leave();
            self.id = Some(id.clone());
        }
        // A new visit shows every song, whatever was searched in the last one.
        self.sort.query.clear();
        if !same || self.stale || self.data.needs_load() {
            self.reload(net);
        }
    }

    /// Puts the page shown aside, to show it again at once when coming back.
    fn leave(&mut self) {
        let (selected, query) = (self.selected.take(), std::mem::take(&mut self.sort.query));
        let stale = std::mem::take(&mut self.stale);
        if let (Some(id), Loadable::Ready(playlist)) = (self.id.take(), std::mem::take(&mut self.data))
            && !stale
        {
            let tracks = playlist.tracks.len();
            self.left.keep(id, LeftPlaylist { playlist, selected, query }, tracks, Instant::now());
        }
    }

    /// Shows playlist `id` as it was when left. Returns `false` if it has to
    /// be loaded.
    pub fn restore(&mut self, id: &PlaylistId) -> bool {
        if self.id.as_ref() == Some(id) {
            return !self.stale && !self.data.needs_load();
        }
        let Some(left) = self.left.take(id, Instant::now()) else { return false };
        self.leave();
        self.id = Some(id.clone());
        self.data = Loadable::Ready(left.playlist);
        self.more = More::Auto;
        self.selected = left.selected;
        self.sort.query = left.query;
        true
    }

    /// Playlist `id` (`None`: any of them) changed: what was loaded of it is
    /// out of date.
    pub fn changed(&mut self, id: Option<&PlaylistId>, on_screen: bool, net: &Net) {
        match id {
            Some(id) => self.left.forget(id),
            None => self.left.clear(),
        }
        if id.is_some() && self.id.as_ref() != id {
            return;
        }
        self.stale = true;
        // A longer list would lose the songs loaded past its first page.
        if on_screen && self.data.ready().is_some_and(|p| p.tracks.len() <= FIRST_PAGE) {
            self.fetch(None, net);
        }
    }

    pub fn reload(&mut self, net: &Net) {
        self.data = Loadable::Loading;
        self.more = More::Auto;
        self.selected = None;
        self.stale = false;
        self.fetch(None, net);
    }

    pub fn load_more(&mut self, net: &Net) {
        let Some(p) = self.data.ready().filter(|p| p.tracks.len() < MAX_PLAYLIST_TRACKS) else { return };
        if let Some(token) = p.continuation.clone().filter(|_| self.more != More::Loading) {
            self.more = More::Loading;
            self.fetch(Some(token), net);
        }
    }

    fn fetch(&self, after: After, net: &Net) {
        let Some(id) = self.id.clone() else { return };
        net.fetch(move |c| {
            let result = c.playlist(&id, after.as_deref());
            Msg::Playlist { id, after, result }
        });
    }

    /// Takes a song removed from playlist `id` out of the page, keeping the
    /// rest (and the scroll position) as it is.
    pub fn remove_item(&mut self, id: &PlaylistId, set_video_id: &str) {
        if self.id.as_ref() != Some(id) {
            self.left.forget(id);
            return;
        }
        let Some(p) = self.data.ready_mut() else { return };
        let Some(at) = p.tracks.iter().position(|t| t.set_video_id.as_deref() == Some(set_video_id)) else { return };
        p.tracks.remove(at);
        p.track_count = p.track_count.map(|n| n.saturating_sub(1));
        // The duration text is YouTube's: it would be wrong now.
        p.duration_text = None;
        self.selected = match self.selected {
            // Rows of another order: no telling where it went.
            Some(_) if self.sort.sort != TrackSort::Playlist => None,
            Some(s) if s > at => Some(s - 1),
            Some(s) if s == at => None,
            other => other,
        };
    }

    /// Applies a response; returns the error to show when a next page failed.
    pub fn apply(
        &mut self,
        id: &PlaylistId,
        after: After,
        result: gengfi_model::Result<Playlist>,
    ) -> Option<GengfiError> {
        if self.id.as_ref() != Some(id) {
            return None;
        }
        if after.is_none() {
            // The new list of a playlist that changed: without it, the old one stays.
            if result.is_err() && self.data.ready().is_some() {
                return None;
            }
            (self.stale, self.more, self.selected) = (false, More::Auto, None);
        }
        apply_playlist(&mut self.data, &mut self.more, after, result)
    }

    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        if playlist_body(ui, cx, &self.data, self.more, &mut self.selected, &mut self.sort, tr("Playlist")) {
            self.load_more(cx.net);
        }
    }
}

/// Shared response handling for playlist-shaped pages.
pub fn apply_playlist(
    data: &mut Loadable<Playlist>,
    more: &mut More,
    after: After,
    result: gengfi_model::Result<Playlist>,
) -> Option<GengfiError> {
    match after {
        Some(token) => more.apply(data, &token, result),
        None => {
            *data = Loadable::from_result(result);
            None
        }
    }
}

/// Draws a playlist page body. Returns `true` when it needs its next page.
pub fn playlist_body(
    ui: &mut Ui,
    cx: &mut Cx<'_>,
    data: &Loadable<Playlist>,
    loading: More,
    selected: &mut Option<usize>,
    sort: &mut PlaylistSort,
    kind: &str,
) -> bool {
    let playlist = match data {
        Loadable::Idle | Loadable::Loading => {
            common::loading(ui, tr("Loading…"));
            return false;
        }
        Loadable::Failed(e) => {
            if common::error_state(ui, cx, e) {
                cx.emit(Intent::Reload);
            }
            return false;
        }
        Loadable::Ready(p) => p,
    };
    let mut meta = Vec::new();
    if let Some(n) = playlist.track_count {
        meta.push(format::count(u64::from(n), tr("track"), tr("tracks")));
    } else if !playlist.tracks.is_empty() {
        meta.push(format::count(playlist.tracks.len() as u64, tr("track"), tr("tracks")));
    }
    if let Some(d) = playlist.duration_text.as_deref().filter(|d| !d.is_empty()) {
        meta.push(d.to_owned());
    }
    let author = playlist.author.as_slice();
    let title = if playlist.title.is_empty() { kind } else { &playlist.title };
    let sorted = sort.sort != TrackSort::Playlist || sort.filtering();
    let shown = sort.shown(&playlist.tracks);
    let cover = playlist_cover(cx, playlist);
    let action = header(
        ui,
        cx,
        &Header {
            thumbnails: &cover,
            kind,
            title,
            artists: author,
            meta,
            description: playlist.description.as_deref(),
            round: false,
            offline: cx.offline.doc.is_some().then(|| cx.offline.pinned(&playlist.id)),
            place: (kind != tr("Liked songs"))
                .then(|| Place::new(PlaceKind::Playlist, playlist.id.as_str(), title, &cover))
                .flatten(),
        },
    );
    match action {
        // In another order, "Play" plays the songs in that order.
        HeaderAction::Play if sorted && !shown.is_empty() => {
            if let Some(c) = crate::views::play_command(PlayContext::Sorted(&playlist.id, Some(title)), shown, 0) {
                cx.command(c);
            }
        }
        HeaderAction::Play | HeaderAction::Shuffle => cx.command(Command::PlayPlaylist {
            playlist_id: playlist.id.clone(),
            start_index: 0,
            shuffle: action == HeaderAction::Shuffle,
        }),
        // Songs still to load go to the queue too.
        HeaderAction::Enqueue if !sorted && playlist.continuation.is_some() => {
            cx.emit(Intent::Enqueue { what: Collection::Playlist(playlist.id.clone()), position: EnqueuePosition::End })
        }
        HeaderAction::Enqueue if !shown.is_empty() => {
            cx.command(Command::Enqueue { tracks: queueable(shown), position: EnqueuePosition::End })
        }
        HeaderAction::Offline if !cx.offline.busy => {
            let action = if cx.offline.pinned(&playlist.id) {
                OfflineAction::Unpin(playlist.id.clone())
            } else {
                OfflineAction::Pin {
                    id: playlist.id.clone(),
                    title: if playlist.title.is_empty() { kind.to_owned() } else { playlist.title.clone() },
                    thumbnail: playlist.thumbnails.last().map(|t| t.url.clone()),
                }
            };
            cx.emit(Intent::Offline(action));
        }
        _ => {}
    }
    if let Some(p) = cx.offline.doc.as_ref().and_then(|d| d.playlist(&playlist.id)) {
        common::caption(ui, &crate::offline::progress_text(p));
        ui.add_space(6.0);
    }
    if playlist.tracks.is_empty() {
        common::empty_state(
            ui,
            Icon::Playlist,
            tr("This playlist is empty"),
            tr("Add songs to it on YouTube Music, then press F5 to refresh."),
        );
        return false;
    }
    let more = playlist.continuation.is_some() && playlist.tracks.len() < MAX_PLAYLIST_TRACKS;
    if sort_row(ui, &mut sort.sort, &mut sort.query) {
        *selected = None;
    }
    let filtering = sort.filtering();
    let sorted = sort.sort != TrackSort::Playlist;
    // Sorting and searching need every song: the rest loads at once.
    let whole = (sorted || filtering) && loading != More::Paused;
    if whole && more {
        let what = if filtering {
            tr("Loading the whole playlist to search it…")
        } else {
            tr("Loading the whole playlist to sort it…")
        };
        common::caption(ui, what);
        ui.add_space(6.0);
    }
    // A search shows some songs only: playing plays those, in this order.
    let context = if sorted || filtering {
        PlayContext::Sorted(&playlist.id, Some(title))
    } else {
        PlayContext::Playlist(&playlist.id)
    };
    let shown = sort.shown(&playlist.tracks);
    if filtering && shown.is_empty() && !more {
        common::caption(ui, tr("No song of this playlist matches."));
    }
    track_list(ui, cx, shown, TrackListOpts::new(context), selected);
    if whole {
        return more && loading == More::Auto;
    }
    more && common::load_more(ui, loading)
}

/// The cover of a playlist page: the one chosen on this PC, else YouTube's,
/// else the one the library shows, else the first song's.
fn playlist_cover(cx: &Cx<'_>, playlist: &Playlist) -> Vec<Thumbnail> {
    if let Some(path) = cx.prefs.playlist_images.get(playlist.id.as_str()) {
        return crate::views::playlist_edit::local_thumbnails(path);
    }
    if playlist.thumbnails.iter().any(|t| !t.url.is_empty()) {
        return playlist.thumbnails.clone();
    }
    if let Some(summary) = cx.my_playlists.ready().and_then(|all| all.iter().find(|p| p.id == playlist.id))
        && summary.thumbnails.iter().any(|t| !t.url.is_empty())
    {
        return summary.thumbnails.clone();
    }
    playlist.tracks.first().map(|t| t.thumbnails.clone()).unwrap_or_default()
}

pub fn sort_label(s: TrackSort) -> &'static str {
    match s {
        TrackSort::Playlist => tr("Playlist order"),
        TrackSort::Reversed => tr("Reverse order"),
        TrackSort::Title => tr("Title"),
        TrackSort::Artist => tr("Artist"),
        TrackSort::Album => tr("Album"),
        TrackSort::Duration => tr("Duration"),
    }
}

/// "Sort by" and the orders, one chip each, then the search field. True when
/// the order or the search changed.
fn sort_row(ui: &mut Ui, sort: &mut TrackSort, query: &mut String) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(RichText::new(tr("Sort by")).font(theme::regular(theme::size::SECONDARY)).color(palette::text_dim()));
        for s in TrackSort::ALL {
            if buttons::chip(ui, sort_label(s), *sort == s).clicked() && *sort != s {
                *sort = s;
                changed = true;
            }
        }
        ui.add_space(10.0);
        changed |= playlist_search(ui, query);
    });
    ui.add_space(8.0);
    changed
}

/// Inside height of the playlist search field (30 with its stroke, like a chip).
const FIELD_HEIGHT: f32 = 28.0;

/// The search field of a playlist page. True when it changed.
pub(crate) fn playlist_search(ui: &mut Ui, query: &mut String) -> bool {
    use egui::{CornerRadius, Frame, Margin, Stroke};
    let id = egui::Id::unique("playlist-search");
    let focused = ui.memory(|m| m.has_focus(id));
    let mut changed = false;
    let stroke =
        if focused { Stroke::new(1.0, palette::accent()) } else { Stroke::new(1.0, palette::hairline_strong()) };
    Frame::new()
        .fill(palette::field())
        .stroke(stroke)
        .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
        .inner_margin(Margin::symmetric(12, 0))
        .show(ui, |ui| {
            // As tall as the chips next to it (30 with the stroke): the
            // theme's floor for a text field is 30 on its own.
            ui.spacing_mut().interact_size.y = FIELD_HEIGHT;
            ui.horizontal(|ui| {
                ui.set_min_height(FIELD_HEIGHT);
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(RichText::new(Icon::Search.glyph()).font(theme::icon_font(12.0)).color(palette::text_dim()));
                let response = ui.add(
                    egui::TextEdit::singleline(query)
                        .id(id)
                        .hint_text(tr("Search in the playlist"))
                        .frame(Frame::NONE)
                        .margin(Margin::ZERO)
                        .min_size(egui::vec2(0.0, FIELD_HEIGHT))
                        .align(egui::Align2::LEFT_CENTER)
                        .font(theme::regular(theme::size::SECONDARY))
                        .char_limit(100)
                        .desired_width(170.0),
                );
                changed |= response.changed();
                if !query.is_empty() && buttons::icon_button(ui, Icon::Close, 9.0, tr("Clear (Esc)")).clicked() {
                    query.clear();
                    changed = true;
                }
            });
        });
    changed
}

/// Album detail page.
#[derive(Debug, Default)]
pub struct AlbumPage {
    pub id: Option<AlbumId>,
    pub data: Loadable<Album>,
    pub selected: Option<usize>,
    left: Recent<AlbumId, (Album, Option<usize>)>,
}

impl AlbumPage {
    /// The album on the page, once loaded.
    pub fn place(&self) -> Option<Place> {
        let s = &self.data.ready()?.summary;
        Place::new(PlaceKind::Album, s.id.as_str(), &s.title, &s.thumbnails)
    }

    pub fn open(&mut self, id: &AlbumId, net: &Net) {
        if self.id.as_ref() == Some(id) && !self.data.needs_load() {
            return;
        }
        self.leave();
        self.id = Some(id.clone());
        self.reload(net);
    }

    /// Puts the page shown aside, to show it again at once when coming back.
    fn leave(&mut self) {
        let selected = self.selected.take();
        if let (Some(id), Loadable::Ready(album)) = (self.id.take(), std::mem::take(&mut self.data)) {
            let tracks = album.tracks.len();
            self.left.keep(id, (album, selected), tracks, Instant::now());
        }
    }

    /// Shows album `id` as it was when left. Returns `false` if it has to be
    /// loaded.
    pub fn restore(&mut self, id: &AlbumId) -> bool {
        if self.id.as_ref() == Some(id) {
            return !self.data.needs_load();
        }
        let Some((album, selected)) = self.left.take(id, Instant::now()) else { return false };
        self.leave();
        (self.id, self.data, self.selected) = (Some(id.clone()), Loadable::Ready(album), selected);
        true
    }

    pub fn reload(&mut self, net: &Net) {
        let Some(id) = self.id.clone() else { return };
        self.data = Loadable::Loading;
        self.selected = None;
        net.fetch(move |c| {
            let result = c.album(&id);
            Msg::Album { id, result }
        });
    }

    pub fn apply(&mut self, id: &AlbumId, result: gengfi_model::Result<Album>) {
        if self.id.as_ref() == Some(id) {
            self.data = Loadable::from_result(result);
        }
    }

    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let album = match &self.data {
            Loadable::Idle | Loadable::Loading => return common::loading(ui, tr("Loading the album…")),
            Loadable::Failed(e) => {
                if common::error_state(ui, cx, e) {
                    cx.emit(Intent::Reload);
                }
                return;
            }
            Loadable::Ready(a) => a,
        };
        let s = &album.summary;
        let kind = match s.kind {
            AlbumKind::Single => tr("Single"),
            AlbumKind::Ep => "EP",
            _ => tr("Album"),
        };
        let mut meta = Vec::new();
        if let Some(y) = s.year.as_deref().filter(|y| !y.is_empty()) {
            meta.push(y.to_owned());
        }
        let count = album.track_count.map(u64::from).unwrap_or(album.tracks.len() as u64);
        meta.push(format::count(count, tr("track"), tr("tracks")));
        if let Some(d) = album.duration_text.as_deref().filter(|d| !d.is_empty()) {
            meta.push(d.to_owned());
        }
        let action = header(
            ui,
            cx,
            &Header {
                thumbnails: &s.thumbnails,
                kind,
                title: &s.title,
                artists: &s.artists,
                meta,
                description: album.description.as_deref(),
                round: false,
                offline: None,
                place: self.place(),
            },
        );
        match action {
            HeaderAction::Play | HeaderAction::Shuffle => cx.command(Command::PlayAlbum {
                album_id: s.id.clone(),
                start_index: 0,
                shuffle: action == HeaderAction::Shuffle,
            }),
            HeaderAction::Enqueue if !album.tracks.is_empty() => {
                cx.command(Command::Enqueue { tracks: queueable(&album.tracks), position: EnqueuePosition::End })
            }
            _ => {}
        }
        let mut opts = TrackListOpts::new(PlayContext::Album(&s.id));
        opts.numbered = true;
        opts.show_album = false;
        track_list(ui, cx, &album.tracks, opts, &mut self.selected);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn net() -> Net {
        Net::new(egui::Context::default())
    }

    fn songs(n: usize, continuation: Option<&str>) -> gengfi_model::Result<Playlist> {
        Ok(Playlist {
            tracks: (0..n).map(|i| crate::testing::song(&format!("v{i}"), "Song")).collect(),
            continuation: continuation.map(str::to_owned),
            ..Default::default()
        })
    }

    /// Opens playlist `id` and gives it its answer.
    fn visit(page: &mut PlaylistPage, id: &str, n: usize, continuation: Option<&str>, net: &Net) {
        page.open(&id.into(), net);
        assert!(matches!(page.data, Loadable::Loading), "{id} is loaded");
        let answer = songs(n, continuation).map(|p| Playlist { id: id.into(), ..p });
        assert!(page.apply(&id.into(), None, answer).is_none());
    }

    fn count(page: &PlaylistPage) -> Option<usize> {
        page.data.ready().map(|p| p.tracks.len())
    }

    #[test]
    fn going_back_shows_the_playlist_as_it_was() {
        let net = net();
        let mut page = PlaylistPage::default();
        visit(&mut page, "A", 3, Some("t"), &net);
        page.selected = Some(2);
        page.sort.query = "love".into();
        page.load_more(&net);
        assert_eq!(page.more, More::Loading);
        visit(&mut page, "B", 1, None, &net);
        assert_eq!((page.selected, page.sort.query.as_str()), (None, ""), "a search stays in its playlist");
        assert!(page.restore(&"A".into()));
        assert_eq!((count(&page), page.selected, page.sort.query.as_str()), (Some(3), Some(2), "love"));
        assert_eq!(page.more, More::Auto, "its next page can be asked again");
        assert!(page.restore(&"A".into()), "already there");
        assert!(page.restore(&"B".into()), "and forward again");
        assert_eq!(count(&page), Some(1));
        assert!(!page.restore(&"C".into()), "never seen: to load");
        assert_eq!(count(&page), Some(1));
    }

    #[test]
    fn opening_a_playlist_again_shows_every_song() {
        let net = net();
        let mut page = PlaylistPage::default();
        visit(&mut page, "A", 3, None, &net);
        page.sort.query = "love".into();
        page.open(&"A".into(), &net);
        assert_eq!((count(&page), page.sort.query.as_str()), (Some(3), ""));
    }

    #[test]
    fn a_playlist_goes_to_the_queue_with_the_songs_still_to_load() {
        let net = net();
        let asked = |continuation: Option<&str>| {
            let mut page = PlaylistPage::default();
            visit(&mut page, "A", 3, continuation, &net);
            let mut stage = crate::testing::Stage::new(egui::vec2(1000.0, 700.0));
            let mut draw = |ui: &mut Ui, cx: &mut Cx<'_>| page.show(ui, cx);
            stage.frame(vec![], &mut draw);
            stage.click("Add to queue", &mut draw);
            stage.intents
        };
        match &asked(Some("t"))[..] {
            [Intent::Enqueue { what, position: EnqueuePosition::End }] => {
                assert_eq!(*what, Collection::Playlist("A".into()));
            }
            other => panic!("{other:?}"),
        }
        match &asked(None)[..] {
            [Intent::Command(Command::Enqueue { tracks, position: EnqueuePosition::End })] => {
                assert_eq!(tracks.len(), 3, "nothing to read again");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_changed_playlist_is_loaded_again() {
        let net = net();
        let mut page = PlaylistPage::default();
        visit(&mut page, "A", 3, None, &net);
        page.changed(Some(&"B".into()), false, &net);
        page.open(&"A".into(), &net);
        assert_eq!(count(&page), Some(3), "another playlist changed");
        page.changed(Some(&"A".into()), false, &net);
        assert!(!page.restore(&"A".into()));
        visit(&mut page, "A", 4, None, &net);
        assert!(page.restore(&"A".into()), "up to date again");
        // Left, then changed.
        visit(&mut page, "B", 1, None, &net);
        page.changed(Some(&"A".into()), false, &net);
        assert!(!page.restore(&"A".into()));
        // Renamed or deleted: which one is not known.
        visit(&mut page, "A", 4, None, &net);
        page.changed(None, false, &net);
        assert!(!page.restore(&"B".into()) && !page.restore(&"A".into()));
    }

    #[test]
    fn a_change_shows_on_the_open_playlist() {
        let net = net();
        let mut page = PlaylistPage::default();
        visit(&mut page, "A", 3, None, &net);
        page.changed(Some(&"A".into()), true, &net);
        assert_eq!(count(&page), Some(3), "the songs stay while the new list comes");
        assert!(page.apply(&"A".into(), None, Err(GengfiError::network("down"))).is_none());
        assert_eq!(count(&page), Some(3), "and if it doesn't come");
        assert!(!page.restore(&"A".into()), "it is loaded again at the next visit");
        page.apply(&"A".into(), None, songs(4, None));
        assert_eq!(count(&page), Some(4));
        assert!(page.restore(&"A".into()));
        // A long list would lose the songs loaded past the first page.
        page.apply(&"A".into(), None, songs(250, None));
        page.changed(Some(&"A".into()), true, &net);
        assert!(!page.restore(&"A".into()));
    }

    #[test]
    fn going_back_shows_the_album_as_it_was() {
        let net = net();
        let mut page = AlbumPage::default();
        let album = |title: &str| {
            let summary = gengfi_model::AlbumSummary { title: title.into(), ..Default::default() };
            Ok(Album { summary, ..Default::default() })
        };
        page.open(&"A".into(), &net);
        page.apply(&"A".into(), album("first"));
        page.selected = Some(4);
        page.open(&"B".into(), &net);
        assert!(matches!(page.data, Loadable::Loading) && page.selected.is_none());
        page.apply(&"B".into(), album("second"));
        assert!(page.restore(&"A".into()));
        assert_eq!(page.data.ready().map(|a| a.summary.title.as_str()), Some("first"));
        assert_eq!(page.selected, Some(4));
        assert!(page.restore(&"B".into()) && !page.restore(&"C".into()));
    }
}
