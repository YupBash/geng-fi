//! Search: the top-bar search box with debounced suggestions, filter chips and
//! paginated results.

use crate::debounce::Debouncer;
use crate::format;
use crate::i18n::{tr, trf};
use crate::nav::Route;
use crate::net::{After, Msg, Net};
use crate::paging::{More, Paged};
use crate::shortcuts::keys;
use crate::state::Loadable;
use crate::theme::{self, Icon, palette};
use crate::views::{Cx, Intent, PlayContext, open_media};
use crate::widgets::card::{self, CardData};
use crate::widgets::tracks::{TrackListOpts, track_list, track_menu};
use crate::widgets::{art, buttons, common};
use egui::{
    Align, Area, CornerRadius, CursorIcon, Frame, Id, Key, Layout, Margin, Modifiers, Order, Rect, RichText, Sense,
    Stroke, Ui, UiBuilder, vec2,
};
use gengfi_model::{GengfiError, MediaItem, SearchFilter, SearchResults, SearchSection, SearchSuggestion, Track};
use std::time::{Duration, Instant};

/// Suggestions are requested once typing pauses for this long.
pub const SUGGEST_DELAY: Duration = Duration::from_millis(250);
/// Stop offering "load more" past this many results (bounded memory).
pub const MAX_RESULTS: usize = 600;
const MAX_QUERY_CHARS: usize = 200;

/// Filter chips shown above the results.
pub const FILTERS: [(SearchFilter, &str); 7] = [
    (SearchFilter::All, crate::n_!("All")),
    (SearchFilter::Songs, crate::n_!("Songs")),
    (SearchFilter::Videos, crate::n_!("Videos")),
    (SearchFilter::Albums, crate::n_!("Albums")),
    (SearchFilter::Artists, crate::n_!("Artists")),
    (SearchFilter::CommunityPlaylists, crate::n_!("Playlists")),
    (SearchFilter::YoutubeVideos, "YouTube"),
];

fn search_box_id() -> Id {
    Id::unique("gengfi-search-box")
}

/// A group of results, pre-split when the results arrive (no per-frame cloning).
#[derive(Debug)]
pub struct Block {
    /// YouTube's own title, shown when the kind is not known.
    title: String,
    kind: Option<SearchFilter>,
    items: Items,
}

#[derive(Debug)]
enum Items {
    Tracks(Vec<Track>),
    Cards(Vec<MediaItem>),
}

impl Block {
    /// The title, in the language of the window when the kind is known.
    fn title(&self) -> &str {
        match self.kind {
            Some(kind) => tr(kind.label()),
            None => &self.title,
        }
    }

    /// The filter showing every result of this kind, if the page has it.
    fn filter(&self) -> Option<SearchFilter> {
        self.kind.filter(|kind| FILTERS.iter().any(|(f, _)| f == kind))
    }

    fn len(&self) -> usize {
        match &self.items {
            Items::Tracks(tracks) => tracks.len(),
            Items::Cards(items) => items.len(),
        }
    }
}

/// Results prepared for display.
#[derive(Debug, Default)]
pub struct ResultsView {
    pub top: Option<MediaItem>,
    pub blocks: Vec<Block>,
    pub continuation: Option<String>,
    pub corrected: Option<String>,
}

impl ResultsView {
    /// Splits sections into track tables and card groups.
    pub fn build(results: SearchResults) -> Self {
        let mut view = Self {
            top: results.top_result,
            continuation: results.continuation,
            corrected: results.corrected_query,
            blocks: Vec::new(),
        };
        view.extend(results.sections);
        view
    }

    fn extend(&mut self, sections: Vec<SearchSection>) {
        for SearchSection { title, kind, items } in sections {
            if items.is_empty() {
                continue;
            }
            let all_tracks = items.iter().all(|i| matches!(i, MediaItem::Track(_)));
            let items = if all_tracks {
                let track = |i| if let MediaItem::Track(t) = i { Some(t) } else { None };
                Items::Tracks(items.into_iter().filter_map(track).collect())
            } else {
                Items::Cards(items)
            };
            let block = Block { title, kind, items };
            // Continuation pages extend the matching block.
            let same = self.blocks.iter_mut().find(|b| b.title() == block.title());
            match (same.map(|b| &mut b.items), block.items) {
                (Some(Items::Tracks(tracks)), Items::Tracks(more)) => tracks.extend(more),
                (Some(Items::Cards(cards)), Items::Cards(more)) => cards.extend(more),
                (_, items) => self.blocks.push(Block { items, ..block }),
            }
        }
    }

    /// Number of items shown.
    pub fn len(&self) -> usize {
        self.blocks.iter().map(Block::len).sum::<usize>() + usize::from(self.top.is_some())
    }

    /// `true` when there is nothing to show.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether "load more" should be offered.
    pub fn can_load_more(&self) -> bool {
        self.continuation.is_some() && self.len() < MAX_RESULTS
    }
}

impl Paged for ResultsView {
    type Next = SearchResults;

    fn continuation(&self) -> Option<&str> {
        self.continuation.as_deref()
    }

    fn append(&mut self, next: SearchResults) -> bool {
        let before = self.len();
        self.continuation = next.continuation;
        self.extend(next.sections);
        self.len() > before
    }
}

/// Search page and search box state.
#[derive(Debug)]
pub struct SearchPage {
    pub input: String,
    debounce: Debouncer,
    suggestions: Vec<SearchSuggestion>,
    /// The suggestions are the last searches (the box is empty).
    recent: bool,
    suggest_open: bool,
    highlighted: Option<usize>,
    popup_rect: Option<Rect>,
    focus_requested: bool,
    pub filter: SearchFilter,
    pub submitted: Option<String>,
    pub results: Loadable<ResultsView>,
    more: More,
    selected: Option<usize>,
}

impl Default for SearchPage {
    fn default() -> Self {
        Self {
            input: String::new(),
            debounce: Debouncer::new(SUGGEST_DELAY),
            suggestions: Vec::new(),
            recent: false,
            suggest_open: false,
            highlighted: None,
            popup_rect: None,
            focus_requested: false,
            filter: SearchFilter::All,
            submitted: None,
            results: Loadable::Idle,
            more: More::Auto,
            selected: None,
        }
    }
}

/// How many searches the empty search box offers.
const MAX_RECENT: usize = 8;

/// `recent` with `query` as the newest search.
fn remember(recent: &[String], query: &str) -> Vec<String> {
    let query = query.trim();
    if query.is_empty() {
        return recent.to_vec();
    }
    let others = recent.iter().filter(|q| q.to_lowercase() != query.to_lowercase()).cloned();
    std::iter::once(query.to_owned()).chain(others).take(MAX_RECENT).collect()
}

/// Title of the last searches. Returns `true` when the user clears them.
fn recent_header(ui: &mut Ui) -> bool {
    let font = theme::regular(theme::size::CAPTION);
    let header = ui.horizontal(|ui| {
        ui.set_height(26.0);
        ui.add_space(8.0);
        ui.label(RichText::new(tr("Recent searches")).font(font.clone()).color(palette::text_dim()));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(8.0);
            buttons::text_link(ui, tr("Clear"), font, palette::text_dim()).clicked()
        })
    });
    header.inner.inner
}

/// Cross at the end of a row, to forget its search. Returns `true` once clicked.
fn remove_button(ui: &mut Ui, row: Rect, search: &str) -> bool {
    let place = Rect::from_center_size(row.right_center() - vec2(20.0, 0.0), vec2(28.0, 28.0));
    let mut cell = ui.new_child(egui::UiBuilder::new().max_rect(place).id_salt(("forget", search)));
    let label = format!("{}: {search}", tr("Remove"));
    buttons::icon_button(&mut cell, Icon::Close, 10.0, &label).clicked()
}

impl SearchPage {
    /// Gives keyboard focus to the search box on the next frame.
    pub fn request_focus(&mut self) {
        self.focus_requested = true;
    }

    /// The search box is being typed in (or was, until this Esc took its focus).
    pub fn in_use(&self, ctx: &egui::Context) -> bool {
        ctx.memory(|m| m.has_focus(search_box_id()) || m.had_focus_last_frame(search_box_id()))
    }

    /// Esc: closes suggestions, then clears the box. Returns `true` if handled.
    pub fn escape(&mut self, ctx: &egui::Context) -> bool {
        let focused = ctx.memory(|m| m.has_focus(search_box_id()));
        if self.suggest_open && !self.suggestions.is_empty() {
            self.suggest_open = false;
            return true;
        }
        if !self.input.is_empty() {
            self.input.clear();
            self.suggestions.clear();
            self.debounce.reset();
            return true;
        }
        if focused {
            ctx.memory_mut(|m| m.surrender_focus(search_box_id()));
            return true;
        }
        false
    }

    /// Runs a search for `query` with the current filter.
    pub fn submit(&mut self, query: &str, net: &Net) {
        let query: String = query.trim().chars().take(MAX_QUERY_CHARS).collect();
        if query.is_empty() {
            return;
        }
        self.input = query.clone();
        self.suggest_open = false;
        self.highlighted = None;
        self.submitted = Some(query);
        self.run(net);
    }

    fn run(&mut self, net: &Net) {
        let Some(query) = self.submitted.clone() else { return };
        self.results = Loadable::Loading;
        self.more = More::Auto;
        self.selected = None;
        let filter = self.filter;
        net.fetch(move |c| {
            let result = c.search(&query, filter, None);
            Msg::Search { query, filter, after: None, result }
        });
    }

    /// Re-runs the last search (F5 / retry).
    pub fn reload(&mut self, net: &Net) {
        self.run(net);
    }

    /// Requests the next page of results.
    pub fn load_more(&mut self, net: &Net) {
        if self.more == More::Loading {
            return;
        }
        let (Some(query), Some(view)) = (self.submitted.clone(), self.results.ready()) else { return };
        let Some(token) = view.continuation.clone().filter(|_| view.can_load_more()) else { return };
        self.more = More::Loading;
        let filter = self.filter;
        net.fetch(move |c| {
            let result = c.search(&query, filter, Some(&token));
            Msg::Search { query, filter, after: Some(token), result }
        });
    }

    /// Applies search results (stale responses are ignored). Returns the error
    /// to show when a next page failed.
    pub fn apply_results(
        &mut self,
        query: String,
        filter: SearchFilter,
        after: After,
        result: gengfi_model::Result<SearchResults>,
    ) -> Option<GengfiError> {
        if self.submitted.as_deref() != Some(query.as_str()) || filter != self.filter {
            return None;
        }
        match after {
            Some(token) => self.more.apply(&mut self.results, &token, result),
            None => {
                self.results = Loadable::from_result(result.map(ResultsView::build));
                None
            }
        }
    }

    /// Applies suggestions if they still match the input.
    pub fn apply_suggestions(&mut self, input: String, result: gengfi_model::Result<Vec<SearchSuggestion>>) {
        if input != self.input.trim() {
            return;
        }
        if let Ok(mut list) = result {
            list.truncate(10);
            self.suggestions = list;
            self.highlighted = None;
        }
    }

    fn choose_suggestion(&mut self, index: usize, cx: &mut Cx<'_>) {
        let Some(s) = self.suggestions.get(index).cloned() else { return };
        self.suggest_open = false;
        match &s.item {
            Some(item) => {
                open_media(cx, item);
                if let MediaItem::Track(_) = item {
                    cx.emit(Intent::Toast(trf("Playing {title}", &[("title", &s.text)])));
                }
            }
            None => self.search_for(&s.text, cx),
        }
    }

    /// The user searches `query`: runs it and remembers it.
    fn search_for(&mut self, query: &str, cx: &mut Cx<'_>) {
        if !query.trim().is_empty() {
            cx.emit(Intent::SetRecentSearches(remember(&cx.prefs.recent_searches, query)));
        }
        self.submit(query, cx.net);
        cx.navigate(Route::Search);
    }

    /// The search box of the top bar (with the suggestions dropdown).
    pub fn search_box(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, width: f32) {
        let id = search_box_id();
        let focused = ui.memory(|m| m.has_focus(id));
        let mut enter = false;
        if focused {
            let (down, up, return_key) = ui.input_mut(|i| {
                (
                    i.consume_key(Modifiers::NONE, Key::ArrowDown),
                    i.consume_key(Modifiers::NONE, Key::ArrowUp),
                    i.key_pressed(Key::Enter),
                )
            });
            let n = self.suggestions.len();
            if n > 0 && down {
                self.suggest_open = true;
                self.highlighted = Some(self.highlighted.map_or(0, |h| (h + 1) % n));
            }
            if n > 0 && up {
                self.highlighted = Some(self.highlighted.map_or(n - 1, |h| (h + n - 1) % n));
            }
            enter = return_key;
        }

        // The accent ring while typing.
        let stroke = Stroke::new(1.0, if focused { palette::accent() } else { egui::Color32::TRANSPARENT });
        let frame = Frame::new()
            .fill(palette::field())
            .stroke(stroke)
            .corner_radius(theme::radius_control())
            .inner_margin(Margin::symmetric(14, 6));
        let inner = frame.show(ui, |ui| {
            ui.set_width(width - 30.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(Icon::Search.glyph()).font(theme::icon_font(14.0)).color(palette::text_dim()));
                let edit = egui::TextEdit::singleline(&mut self.input)
                    .id(id)
                    .hint_text(tr("Search songs, albums, artists, playlists"))
                    .frame(Frame::NONE)
                    // No inner margin and centred text: the frame does the padding,
                    // so the text sits in its middle.
                    .margin(Margin::ZERO)
                    .align(egui::Align2::LEFT_CENTER)
                    .min_size(egui::vec2(0.0, 22.0))
                    .font(theme::regular(theme::size::BODY))
                    .char_limit(MAX_QUERY_CHARS)
                    .desired_width(width - 90.0);
                let response = ui.add(edit);
                if self.focus_requested {
                    response.request_focus();
                    self.focus_requested = false;
                }
                if response.changed() || response.gained_focus() && self.input.is_empty() {
                    self.suggest_open = true;
                    self.highlighted = None;
                }
                if !self.input.is_empty() && buttons::icon_button(ui, Icon::Close, 10.0, tr("Clear (Esc)")).clicked() {
                    self.input.clear();
                    self.suggestions.clear();
                    self.debounce.reset();
                    response.request_focus();
                }
                response
            })
        });
        let field_rect = inner.response.rect;
        let response = inner.inner.inner;

        // Submit with Enter (the single-line edit drops focus on Enter).
        if enter || (response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))) {
            match self.highlighted.filter(|_| self.suggest_open) {
                Some(i) => self.choose_suggestion(i, cx),
                None => self.search_for(&self.input.clone(), cx),
            }
        }

        // Debounced suggestions.
        let now = Instant::now();
        let trimmed = self.input.trim().to_owned();
        if trimmed.is_empty() {
            let suggestion = |q: &String| SearchSuggestion { text: q.clone(), from_history: true, item: None };
            self.suggestions = cx.prefs.recent_searches.iter().map(suggestion).collect();
            self.debounce.reset();
        } else {
            if self.recent {
                self.suggestions.clear();
            }
            if focused {
                self.debounce.update(&trimmed, now);
            }
        }
        self.recent = trimmed.is_empty();
        if let Some(text) = self.debounce.poll(now) {
            cx.net.fetch(move |c| {
                let result = c.suggestions(&text);
                Msg::Suggestions { input: text, result }
            });
        }
        if let Some(wait) = self.debounce.remaining(now) {
            ui.ctx().request_repaint_after(wait);
        }

        let pointer_over_popup =
            self.popup_rect.is_some_and(|r| ui.input(|i| i.pointer.hover_pos().is_some_and(|p| r.contains(p))));
        let show = self.suggest_open && !self.suggestions.is_empty() && (focused || pointer_over_popup);
        if !show {
            self.popup_rect = None;
            return;
        }
        let mut chosen = None;
        let mut kept = None;
        let area = Area::new(Id::unique("gengfi-suggestions"))
            .order(Order::Foreground)
            .fixed_pos(field_rect.left_bottom() + vec2(0.0, 6.0))
            .show(ui.ctx(), |ui| {
                Frame::new()
                    .fill(palette::raised())
                    .stroke(Stroke::new(1.0, palette::hairline_strong()))
                    .corner_radius(CornerRadius::same(theme::RADIUS_DIALOG))
                    .inner_margin(Margin::same(6))
                    .shadow(ui.style().visuals.popup_shadow)
                    .show(ui, |ui| {
                        ui.set_width(field_rect.width() - 12.0);
                        if self.recent && recent_header(ui) {
                            kept = Some(Vec::new());
                        }
                        for (i, s) in self.suggestions.iter().enumerate() {
                            let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
                            if r.hovered() || self.highlighted == Some(i) {
                                ui.painter().rect_filled(rect, theme::radius_control(), palette::hover());
                            }
                            let icon_center = rect.left_center() + vec2(22.0, 0.0);
                            let text_x = rect.left() + 44.0;
                            match &s.item {
                                Some(item) => {
                                    let art_rect = Rect::from_center_size(icon_center, vec2(30.0, 30.0));
                                    let round = matches!(item, MediaItem::Artist(_));
                                    art::paint(
                                        ui,
                                        cx.art,
                                        art_rect,
                                        item.thumbnails(),
                                        if round { 15 } else { 4 },
                                        item.title(),
                                    );
                                    let kind = match item {
                                        MediaItem::Track(t) => format::track_subtitle(t),
                                        MediaItem::Album(a) => format::album_subtitle(a),
                                        MediaItem::Artist(_) => tr("Artist").to_owned(),
                                        MediaItem::Playlist(_) => tr("Playlist").to_owned(),
                                    };
                                    common::paint_elided(
                                        ui,
                                        egui::pos2(text_x, rect.center().y - 8.0),
                                        &s.text,
                                        theme::strong(theme::size::SECONDARY),
                                        palette::text(),
                                        rect.width() - 52.0,
                                    );
                                    common::paint_elided(
                                        ui,
                                        egui::pos2(text_x, rect.center().y + 9.0),
                                        &kind,
                                        theme::regular(theme::size::CAPTION),
                                        palette::text_dim(),
                                        rect.width() - 52.0,
                                    );
                                }
                                None => {
                                    let icon = if s.from_history { Icon::History } else { Icon::Search };
                                    common::paint_icon(ui, icon_center, icon, 13.0, palette::text_dim());
                                    common::paint_elided(
                                        ui,
                                        egui::pos2(text_x, rect.center().y),
                                        &s.text,
                                        theme::regular(theme::size::LABEL),
                                        palette::text(),
                                        rect.width() - if self.recent { 88.0 } else { 52.0 },
                                    );
                                }
                            }
                            if self.recent && remove_button(ui, rect, &s.text) {
                                let others = cx.prefs.recent_searches.iter().filter(|q| **q != s.text);
                                kept = Some(others.cloned().collect());
                            }
                            if r.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                                chosen = Some(i);
                            }
                        }
                    });
            });
        self.popup_rect = Some(area.response.rect);
        if let Some(kept) = kept {
            cx.emit(Intent::SetRecentSearches(kept));
            // The click took the focus: the list stays open.
            ui.memory_mut(|m| m.request_focus(id));
        }
        if let Some(i) = chosen {
            self.choose_suggestion(i, cx);
        }
    }

    /// The Search page body.
    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let title = match &self.submitted {
            Some(q) => trf("Results for “{q}”", &[("q", &(format::ellipsize(q, 60)).to_string())]),
            None => tr("Search").to_owned(),
        };
        common::page_title(ui, &title, None);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            for (filter, label) in FILTERS {
                if buttons::chip(ui, tr(label), self.filter == filter).clicked() && self.filter != filter {
                    self.filter = filter;
                    self.run(cx.net);
                }
            }
        });
        ui.add_space(theme::GAP);

        if self.submitted.is_none() {
            common::empty_state(
                ui,
                Icon::Search,
                tr("Find something to play"),
                &keys(tr("Type in the search box above (Ctrl+F or /) and press Enter.")),
            );
            return;
        }
        let view = match &self.results {
            Loadable::Idle | Loadable::Loading => return common::loading(ui, tr("Searching…")),
            Loadable::Failed(e) => {
                let e = e.clone();
                if common::error_state(ui, cx, &e) {
                    self.run(cx.net);
                }
                return;
            }
            Loadable::Ready(view) => view,
        };
        if view.is_empty() {
            common::empty_state(ui, Icon::Search, tr("No results"), tr("Try other words or another filter."));
            return;
        }
        if let Some(corrected) = &view.corrected {
            ui.label(
                RichText::new(trf("Showing results for “{corrected}”", &[("corrected", &corrected.to_string())]))
                    .color(palette::text_dim()),
            );
            ui.add_space(8.0);
        } else {
            common::first_section(ui);
        }
        if let Some(top) = &view.top {
            common::section_title(ui, tr("Top result"));
            top_result(ui, cx, top);
        }
        let filtered = self.filter != SearchFilter::All;
        let mut primary = true;
        let mut selected = self.selected;
        let mut wanted = None;
        for (i, block) in view.blocks.iter().enumerate() {
            common::section_title_with(ui, block.title(), |ui| {
                if let Some(filter) = block.filter().filter(|_| !filtered) {
                    ui.add_space(12.0);
                    let font = theme::regular(theme::size::SECONDARY);
                    if buttons::text_link(ui, tr("Show all"), font, palette::text_dim()).clicked() {
                        wanted = Some(filter);
                    }
                }
            });
            match &block.items {
                Items::Tracks(tracks) => {
                    let shown = if filtered { tracks.len() } else { tracks.len().min(6) };
                    let mut opts = TrackListOpts::new(PlayContext::Single);
                    opts.primary = primary;
                    let mut own_selection = if primary { selected } else { None };
                    track_list(ui, cx, &tracks[..shown], opts, &mut own_selection);
                    if primary {
                        selected = own_selection;
                    }
                    primary = false;
                }
                Items::Cards(items) => {
                    if filtered {
                        card::grid(ui, cx, items, CardData::from_item);
                    } else {
                        card::shelf(ui, cx, ("search", i), items.iter().map(CardData::from_item));
                    }
                }
            }
        }
        self.selected = selected;
        if view.can_load_more() && common::load_more(ui, self.more) {
            self.load_more(cx.net);
        }
        if let Some(filter) = wanted {
            self.filter = filter;
            self.run(cx.net);
        }
    }
}

/// The large "top result" tile. All of it can be clicked, like a card: a song
/// plays, anything else opens. A right click shows the same menu as elsewhere.
fn top_result(ui: &mut Ui, cx: &mut Cx<'_>, item: &MediaItem) {
    let data = CardData::from_item(item);
    // Senses clicks below its buttons, which keep theirs.
    let tile = ui.scope_builder(UiBuilder::new().sense(Sense::click()), |ui| {
        let mut frame = common::card_frame();
        if ui.response().contains_pointer() {
            frame = frame.fill(palette::current().hover);
        }
        frame.show(ui, |ui| {
            ui.set_max_width(560.0);
            ui.horizontal(|ui| {
                let round = matches!(item, MediaItem::Artist(_));
                art::square(
                    ui,
                    cx.art,
                    item.thumbnails(),
                    112.0,
                    if round { 56 } else { theme::radius_art() },
                    item.title(),
                    Sense::hover(),
                );
                ui.add_space(12.0);
                ui.vertical(|ui| {
                    ui.add_space(10.0);
                    ui.add(egui::Label::new(theme::title(item.title(), theme::size::SECTION)).truncate());
                    ui.add(
                        egui::Label::new(RichText::new(data.subtitle.as_ref()).color(palette::text_dim())).truncate(),
                    );
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if buttons::pill_button(ui, Some(Icon::Play), tr("Play"), true).clicked() {
                            crate::views::play_media(cx, item, false);
                        }
                        if !matches!(item, MediaItem::Track(_))
                            && buttons::pill_button(ui, None, tr("Open"), false).clicked()
                        {
                            open_media(cx, item);
                        }
                    });
                });
            });
        });
    });
    let response = tile.response;
    buttons::focus_ring(ui, &response, response.rect, CornerRadius::same(theme::radius_card()));
    buttons::speak(&response, egui::Role::Button, item.title());
    if response.clicked() {
        open_media(cx, item);
    }
    response.on_hover_cursor(CursorIcon::PointingHand).context_menu(|ui| match item {
        MediaItem::Track(track) => track_menu(ui, cx, std::slice::from_ref(track), 0, PlayContext::Single),
        _ => card::card_menu(ui, cx, &data),
    });
    ui.add_space(8.0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_model::AlbumSummary;

    fn track(id: &str) -> MediaItem {
        MediaItem::Track(Track { video_id: id.into(), ..Default::default() })
    }

    #[test]
    fn searches_are_remembered_newest_first() {
        let list = |queries: &[&str]| queries.iter().fold(Vec::new(), |list, q| remember(&list, q));
        assert_eq!(list(&["daft punk", "justice"]), ["justice", "daft punk"]);
        assert_eq!(list(&["daft punk", "justice", " Daft Punk "]), ["Daft Punk", "justice"], "once each");
        assert_eq!(list(&["daft punk", "  "]), ["daft punk"]);
        let many: Vec<String> = (0..30).map(|i| format!("song {i}")).collect();
        let kept = many.iter().fold(Vec::new(), |list, q| remember(&list, q));
        assert_eq!((kept.len(), kept[0].as_str()), (MAX_RECENT, "song 29"));
    }

    #[test]
    fn the_whole_top_result_can_be_clicked() {
        let stage = || {
            let mut stage = crate::testing::Stage::new(vec2(900.0, 700.0));
            stage.my_playlists = Loadable::Ready(Vec::new());
            stage
        };
        let plays = |intents: &[Intent]| match intents {
            [Intent::Command(c)] => matches!(c, gengfi_model::Command::PlayTracks { .. }),
            _ => false,
        };
        let song = MediaItem::Track(crate::testing::song("dQw4w9WgXcQ", "One More Time"));
        let mut draw = |ui: &mut Ui, cx: &mut Cx<'_>| top_result(ui, cx, &song);
        // Its cover, its title, then its button, which plays it only once.
        for at in [None, Some("One More Time"), Some("Play")] {
            let mut stage = stage();
            stage.frame(vec![], &mut draw);
            let pos = at.map_or(egui::pos2(70.0, 70.0), |text| stage.place(text).center());
            stage.click_at(pos, &mut draw);
            assert!(plays(&stage.intents), "{at:?}: {:?}", stage.intents);
        }
        let mut menu = stage();
        menu.frame(vec![], &mut draw);
        menu.right_click("One More Time", &mut draw);
        for entry in ["Play next", "Add to queue", "Add to playlist"] {
            assert!(menu.items.iter().any(|i| i.label.starts_with(entry)), "{entry}: {:?}", menu.texts);
        }
        assert!(menu.intents.is_empty(), "a right click plays nothing");

        let album =
            MediaItem::Album(AlbumSummary { id: "MPREb_1".into(), title: "Discovery".into(), ..Default::default() });
        let mut draw = |ui: &mut Ui, cx: &mut Cx<'_>| top_result(ui, cx, &album);
        let mut stage = stage();
        stage.frame(vec![], &mut draw);
        stage.click_at(stage.place("Discovery").center(), &mut draw);
        assert!(matches!(&stage.intents[..], [Intent::Navigate(Route::Album(_))]), "{:?}", stage.intents);
        stage.right_click("Discovery", &mut draw);
        assert!(stage.shows("Shuffle play"));
    }

    /// A window with its search box, after two searches.
    fn box_with_recent_searches() -> crate::testing::Stage {
        let mut stage = crate::testing::Stage::new(vec2(900.0, 600.0));
        stage.prefs.recent_searches = vec!["daft punk".into(), "justice".into()];
        stage
    }

    #[test]
    fn the_empty_search_box_offers_the_last_searches() {
        let mut page = SearchPage::default();
        let mut stage = box_with_recent_searches();
        let mut draw = |ui: &mut Ui, cx: &mut Cx<'_>| page.search_box(ui, cx, 560.0);
        stage.frame(vec![], &mut draw);
        assert!(!stage.reads("daft punk"), "only when the box is used");
        stage.click_at(egui::pos2(300.0, 20.0), &mut draw);
        assert!(stage.reads("daft punk") && stage.reads("justice"), "{:?}", stage.texts);
        stage.key(Key::ArrowDown, &mut draw);
        stage.key(Key::ArrowDown, &mut draw);
        stage.key(Key::Enter, &mut draw);
        match &stage.intents[..] {
            [Intent::SetRecentSearches(list), Intent::Navigate(Route::Search)] => {
                assert_eq!(list[..], ["justice", "daft punk"], "the one searched again comes first");
            }
            other => panic!("{} intents", other.len()),
        }
        assert!(!stage.reads("daft punk"), "the list closes");
        assert_eq!(page.submitted.as_deref(), Some("justice"));
    }

    #[test]
    fn recent_searches_can_be_forgotten() {
        let mut page = SearchPage::default();
        let mut stage = box_with_recent_searches();
        let mut draw = |ui: &mut Ui, cx: &mut Cx<'_>| page.search_box(ui, cx, 560.0);
        stage.frame(vec![], &mut draw);
        stage.click_at(egui::pos2(300.0, 20.0), &mut draw);
        stage.click("Remove: daft punk", &mut draw);
        match stage.intents.pop() {
            Some(Intent::SetRecentSearches(list)) if stage.intents.is_empty() => {
                assert_eq!(list, ["justice"]);
                stage.prefs.recent_searches = list;
            }
            _ => panic!("nothing else happens"),
        }
        stage.frame(vec![], &mut draw);
        assert!(stage.reads("justice"), "the list stays open: {:?}", stage.texts);
        stage.click("Clear", &mut draw);
        assert!(matches!(&stage.intents[..], [Intent::SetRecentSearches(list)] if list.is_empty()));
        assert_eq!(page.submitted, None);
    }

    #[test]
    fn typing_or_esc_hides_the_recent_searches() {
        let mut page = SearchPage::default();
        let mut stage = box_with_recent_searches();
        let mut draw = |ui: &mut Ui, cx: &mut Cx<'_>| page.search_box(ui, cx, 560.0);
        stage.frame(vec![], &mut draw);
        stage.click_at(egui::pos2(300.0, 20.0), &mut draw);
        assert!(stage.reads("daft punk"));
        stage.frame(vec![egui::Event::Text("d".into())], &mut draw);
        stage.frame(vec![], &mut draw);
        assert!(!stage.reads("daft punk"), "{:?}", stage.texts);
        stage.key(Key::Backspace, &mut draw);
        assert!(stage.reads("daft punk"), "the box is empty again: {:?}", stage.texts);
        stage.key(Key::Escape, &mut draw);
        assert!(!stage.reads("daft punk"), "{:?}", stage.texts);
    }

    #[test]
    fn stale_responses_are_ignored() {
        let mut page = SearchPage { submitted: Some("new".into()), results: Loadable::Loading, ..Default::default() };
        let stale = SearchResults {
            sections: vec![SearchSection { title: "Songs".into(), kind: None, items: vec![track("x")] }],
            ..Default::default()
        };
        assert!(page.apply_results("old".into(), SearchFilter::All, None, Ok(stale.clone())).is_none());
        assert!(matches!(page.results, Loadable::Loading));
        page.apply_results("new".into(), SearchFilter::Songs, None, Ok(stale.clone()));
        assert!(matches!(page.results, Loadable::Loading), "other filter");
        page.apply_results("new".into(), SearchFilter::All, None, Ok(stale));
        assert!(page.results.ready().is_some_and(|v| v.len() == 1));
        page.results.ready_mut().unwrap().continuation = Some("t".into());
        let failed = Err(GengfiError::network("x"));
        let error = page.apply_results("new".into(), SearchFilter::All, Some("t".into()), failed);
        assert_eq!(error.map(|e| e.message).as_deref(), Some("x"));
        page.apply_suggestions("other".into(), Ok(vec![SearchSuggestion::default()]));
        assert!(page.suggestions.is_empty(), "suggestions for an old input are dropped");
    }

    #[test]
    fn a_next_page_joins_its_section() {
        // YouTube titles the first page in its language, the next ones have no title of their own.
        let page = |title: &str, id: &str| SearchResults {
            sections: vec![SearchSection {
                title: title.into(),
                kind: Some(SearchFilter::Songs),
                items: vec![track(id)],
            }],
            ..Default::default()
        };
        let mut view = ResultsView::build(page("Titres", "a"));
        assert!(view.append(page("Songs", "b")));
        assert_eq!((view.blocks.len(), view.len()), (1, 2));
        assert_eq!(view.blocks[0].title(), "Songs", "in the language of the window");
    }

    #[test]
    fn sections_offer_their_filter() {
        let of = |kind| Block { title: "Stromae".into(), kind, items: Items::Cards(vec![]) }.filter();
        assert_eq!(of(Some(SearchFilter::Albums)), Some(SearchFilter::Albums));
        assert_eq!(of(Some(SearchFilter::FeaturedPlaylists)), None, "no such filter in the page");
        assert_eq!(of(None), None);
    }

    #[test]
    fn results_are_split_and_appended() {
        let results = SearchResults {
            query: "q".into(),
            sections: vec![
                SearchSection {
                    title: "Songs".into(),
                    kind: Some(SearchFilter::Songs),
                    items: vec![track("a"), track("b")],
                },
                SearchSection {
                    title: "Albums".into(),
                    kind: Some(SearchFilter::Albums),
                    items: vec![MediaItem::Album(AlbumSummary::default())],
                },
                SearchSection { title: "Empty".into(), kind: None, items: vec![] },
            ],
            continuation: Some("tok".into()),
            ..Default::default()
        };
        let mut view = ResultsView::build(results);
        assert_eq!(view.blocks.len(), 2);
        assert!(matches!(&view.blocks[0].items, Items::Tracks(tracks) if tracks.len() == 2));
        assert!(matches!(&view.blocks[1].items, Items::Cards(_)));
        assert!(view.can_load_more());
        view.append(SearchResults {
            sections: vec![SearchSection { title: "Songs".into(), kind: None, items: vec![track("c")] }],
            ..Default::default()
        });
        assert_eq!(view.len(), 4);
        assert!(!view.can_load_more(), "no continuation on the last page");
    }
}
