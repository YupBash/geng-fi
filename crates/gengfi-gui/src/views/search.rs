//! Search: the top-bar search box with debounced suggestions, filter chips and
//! paginated results.

use crate::debounce::Debouncer;
use crate::format;
use crate::i18n::{tr, trf};
use crate::nav::Route;
use crate::net::{Msg, Net};
use crate::state::Loadable;
use crate::theme::{self, Icon, palette};
use crate::views::{Cx, Intent, PlayContext, open_media};
use crate::widgets::card::{self, CardData};
use crate::widgets::tracks::{TrackListOpts, track_list};
use crate::widgets::{art, buttons, common};
use egui::{
    Area, CornerRadius, CursorIcon, Frame, Id, Key, Margin, Modifiers, Order, Rect, RichText, Sense, Stroke, Ui, vec2,
};
use gengfi_model::{MediaItem, SearchFilter, SearchResults, SearchSuggestion, Track};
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
pub enum Block {
    Tracks { title: String, tracks: Vec<Track> },
    Cards { title: String, items: Vec<MediaItem> },
}

impl Block {
    fn title(&self) -> &str {
        match self {
            Block::Tracks { title, .. } | Block::Cards { title, .. } => title,
        }
    }

    fn len(&self) -> usize {
        match self {
            Block::Tracks { tracks, .. } => tracks.len(),
            Block::Cards { items, .. } => items.len(),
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
        view.extend(results.sections.into_iter().map(|s| (s.title, s.items)));
        view
    }

    fn extend(&mut self, sections: impl Iterator<Item = (String, Vec<MediaItem>)>) {
        for (title, items) in sections {
            if items.is_empty() {
                continue;
            }
            let all_tracks = items.iter().all(|i| matches!(i, MediaItem::Track(_)));
            let block = if all_tracks {
                let tracks = items
                    .into_iter()
                    .filter_map(|i| if let MediaItem::Track(t) = i { Some(t) } else { None })
                    .collect();
                Block::Tracks { title, tracks }
            } else {
                Block::Cards { title, items }
            };
            // Continuation pages extend the matching block.
            match (self.blocks.iter_mut().find(|b| b.title() == block.title()), block) {
                (Some(Block::Tracks { tracks, .. }), Block::Tracks { tracks: more, .. }) => tracks.extend(more),
                (Some(Block::Cards { items, .. }), Block::Cards { items: more, .. }) => items.extend(more),
                (_, block) => self.blocks.push(block),
            }
        }
    }

    /// Appends a continuation page.
    pub fn append(&mut self, more: SearchResults) {
        self.continuation = more.continuation;
        self.extend(more.sections.into_iter().map(|s| (s.title, s.items)));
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

/// Search page and search box state.
#[derive(Debug)]
pub struct SearchPage {
    pub input: String,
    debounce: Debouncer,
    suggestions: Vec<SearchSuggestion>,
    suggest_open: bool,
    highlighted: Option<usize>,
    popup_rect: Option<Rect>,
    focus_requested: bool,
    pub filter: SearchFilter,
    pub submitted: Option<String>,
    pub results: Loadable<ResultsView>,
    loading_more: bool,
    selected: Option<usize>,
}

impl Default for SearchPage {
    fn default() -> Self {
        Self {
            input: String::new(),
            debounce: Debouncer::new(SUGGEST_DELAY),
            suggestions: Vec::new(),
            suggest_open: false,
            highlighted: None,
            popup_rect: None,
            focus_requested: false,
            filter: SearchFilter::All,
            submitted: None,
            results: Loadable::Idle,
            loading_more: false,
            selected: None,
        }
    }
}

impl SearchPage {
    /// Gives keyboard focus to the search box on the next frame.
    pub fn request_focus(&mut self) {
        self.focus_requested = true;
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
        self.loading_more = false;
        self.selected = None;
        let filter = self.filter;
        net.fetch(move |c| {
            let result = c.search(&query, filter, None);
            Msg::Search { query, filter, append: false, result }
        });
    }

    /// Re-runs the last search (F5 / retry).
    pub fn reload(&mut self, net: &Net) {
        self.run(net);
    }

    /// Requests the next page of results.
    pub fn load_more(&mut self, net: &Net) {
        if self.loading_more {
            return;
        }
        let (Some(query), Some(view)) = (self.submitted.clone(), self.results.ready()) else { return };
        let Some(token) = view.continuation.clone().filter(|_| view.can_load_more()) else { return };
        self.loading_more = true;
        let filter = self.filter;
        net.fetch(move |c| {
            let result = c.search(&query, filter, Some(&token));
            Msg::Search { query, filter, append: true, result }
        });
    }

    /// Applies search results (stale responses are ignored). Returns an error
    /// to show as a toast when a continuation page failed.
    pub fn apply_results(
        &mut self,
        query: String,
        filter: SearchFilter,
        append: bool,
        result: gengfi_model::Result<SearchResults>,
    ) -> Option<String> {
        if self.submitted.as_deref() != Some(query.as_str()) || filter != self.filter {
            return None;
        }
        if append {
            self.loading_more = false;
            match (result, self.results.ready_mut()) {
                (Ok(more), Some(view)) => view.append(more),
                (Err(e), Some(view)) => {
                    view.continuation = None;
                    return Some(e.message);
                }
                _ => {}
            }
        } else {
            self.results = Loadable::from_result(result.map(ResultsView::build));
        }
        None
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
                    cx.emit(Intent::Toast(format!("Playing {}", s.text)));
                }
            }
            None => {
                self.submit(&s.text, cx.net);
                cx.navigate(Route::Search);
            }
        }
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

        // Hairline at rest, the accent focus ring while typing.
        let stroke =
            if focused { Stroke::new(1.0, palette::accent()) } else { Stroke::new(1.0, palette::hairline_strong()) };
        let frame = Frame::new()
            .fill(palette::field())
            .stroke(stroke)
            .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
            .inner_margin(Margin::symmetric(14, 8));
        let inner = frame.show(ui, |ui| {
            ui.set_width(width - 30.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(Icon::Search.glyph()).font(theme::icon_font(14.0)).color(palette::text_dim()));
                let edit = egui::TextEdit::singleline(&mut self.input)
                    .id(id)
                    .hint_text(tr("Search songs, albums, artists, playlists"))
                    .frame(Frame::NONE)
                    // No inner margin and centred text: the frame does the padding,
                    // so the text sits in the middle of the pill.
                    .margin(Margin::ZERO)
                    .vertical_align(egui::Align::Center)
                    .min_size(egui::vec2(0.0, 22.0))
                    .font(theme::regular(theme::size::BODY))
                    .char_limit(MAX_QUERY_CHARS)
                    .desired_width(width - 90.0);
                let response = ui.add(edit);
                if self.focus_requested {
                    response.request_focus();
                    self.focus_requested = false;
                }
                if response.changed() {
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
                None => {
                    let q = self.input.clone();
                    self.submit(&q, cx.net);
                    cx.navigate(Route::Search);
                }
            }
        }

        // Debounced suggestions.
        let now = Instant::now();
        let trimmed = self.input.trim().to_owned();
        if trimmed.is_empty() {
            self.suggestions.clear();
            self.debounce.reset();
        } else if focused {
            self.debounce.update(&trimmed, now);
        }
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
        let show =
            self.suggest_open && !self.suggestions.is_empty() && !trimmed.is_empty() && (focused || pointer_over_popup);
        if !show {
            self.popup_rect = None;
            return;
        }
        let mut chosen = None;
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
                        for (i, s) in self.suggestions.iter().enumerate() {
                            let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
                            if r.hovered() || self.highlighted == Some(i) {
                                ui.painter().rect_filled(rect, CornerRadius::same(8), palette::hover());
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
                                        theme::regular(theme::size::SECONDARY - 0.5),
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
                                        theme::regular(14.0),
                                        palette::text(),
                                        rect.width() - 52.0,
                                    );
                                }
                            }
                            if r.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                                chosen = Some(i);
                            }
                        }
                    });
            });
        self.popup_rect = Some(area.response.rect);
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
                tr("Type in the search box above (Ctrl+F or /) and press Enter."),
            );
            return;
        }
        let view = match &self.results {
            Loadable::Idle | Loadable::Loading => return common::loading(ui, tr("Searching…")),
            Loadable::Failed(e) => {
                let e = e.clone();
                if common::error_state(ui, &e) {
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
        }
        if let Some(top) = &view.top {
            common::section_title(ui, tr("Top result"));
            top_result(ui, cx, top);
        }
        let filtered = self.filter != SearchFilter::All;
        let mut primary = true;
        let mut selected = self.selected;
        for (i, block) in view.blocks.iter().enumerate() {
            common::section_title(ui, block.title());
            match block {
                Block::Tracks { tracks, .. } => {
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
                Block::Cards { items, .. } => {
                    if filtered {
                        card::grid(ui, cx, items, CardData::from_item);
                    } else {
                        card::shelf(ui, cx, ("search", i), items.iter().map(CardData::from_item));
                    }
                }
            }
        }
        self.selected = selected;
        if view.can_load_more() && common::load_more(ui, self.loading_more) {
            self.load_more(cx.net);
        }
    }
}

/// The large "top result" tile.
fn top_result(ui: &mut Ui, cx: &mut Cx<'_>, item: &MediaItem) {
    let data = CardData::from_item(item);
    common::card_frame().show(ui, |ui| {
        ui.set_max_width(560.0);
        ui.horizontal(|ui| {
            let round = matches!(item, MediaItem::Artist(_));
            art::square(
                ui,
                cx.art,
                item.thumbnails(),
                112.0,
                if round { 56 } else { theme::RADIUS_ART },
                item.title(),
                Sense::hover(),
            );
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.add_space(10.0);
                ui.add(
                    egui::Label::new(RichText::new(item.title()).font(theme::display(theme::size::SECTION + 4.0)))
                        .truncate(),
                );
                ui.add(egui::Label::new(RichText::new(data.subtitle.as_ref()).color(palette::text_dim())).truncate());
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
    ui.add_space(8.0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_model::{AlbumSummary, SearchSection};

    fn track(id: &str) -> MediaItem {
        MediaItem::Track(Track { video_id: id.into(), ..Default::default() })
    }

    #[test]
    fn stale_responses_are_ignored() {
        let mut page = SearchPage { submitted: Some("new".into()), results: Loadable::Loading, ..Default::default() };
        let stale = SearchResults {
            sections: vec![SearchSection { title: "Songs".into(), kind: None, items: vec![track("x")] }],
            ..Default::default()
        };
        assert!(page.apply_results("old".into(), SearchFilter::All, false, Ok(stale.clone())).is_none());
        assert!(matches!(page.results, Loadable::Loading));
        page.apply_results("new".into(), SearchFilter::Songs, false, Ok(stale.clone()));
        assert!(matches!(page.results, Loadable::Loading), "other filter");
        page.apply_results("new".into(), SearchFilter::All, false, Ok(stale));
        assert!(page.results.ready().is_some_and(|v| v.len() == 1));
        let err =
            page.apply_results("new".into(), SearchFilter::All, true, Err(gengfi_model::GengfiError::network("x")));
        assert_eq!(err.as_deref(), Some("x"));
        page.apply_suggestions("other".into(), Ok(vec![SearchSuggestion::default()]));
        assert!(page.suggestions.is_empty(), "suggestions for an old input are dropped");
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
        assert!(matches!(&view.blocks[0], Block::Tracks { tracks, .. } if tracks.len() == 2));
        assert!(matches!(&view.blocks[1], Block::Cards { .. }));
        assert!(view.can_load_more());
        view.append(SearchResults {
            sections: vec![SearchSection { title: "Songs".into(), kind: None, items: vec![track("c")] }],
            ..Default::default()
        });
        assert_eq!(view.len(), 4);
        assert!(!view.can_load_more(), "no continuation on the last page");
    }
}
