//! Search (YouTube Music and regular YouTube) and autocomplete suggestions.

use super::common::*;
use super::items::{ItemCtx, Parsed, parse_item, parse_items};
use crate::nav::get;
use gengfi_model::*;
use serde_json::Value;

/// Section being assembled, keyed by its classification for ungrouped items.
struct SectionBuilder {
    out: Vec<SearchSection>,
}

impl SectionBuilder {
    fn new() -> Self {
        Self { out: Vec::new() }
    }

    /// Adds loose items (one `itemSectionRenderer` per result in the current layout),
    /// grouping them into one section per locale-independent kind.
    fn push_loose(&mut self, parsed: Parsed, filter: SearchFilter) {
        let kind = if filter == SearchFilter::All { parsed.class.search_filter() } else { filter };
        match self.out.iter_mut().find(|s| s.kind == Some(kind) && s.title.is_empty()) {
            Some(s) => s.items.push(parsed.item),
            None => self.out.push(SearchSection { title: String::new(), kind: Some(kind), items: vec![parsed.item] }),
        }
    }

    fn finish(mut self) -> Vec<SearchSection> {
        for s in &mut self.out {
            if s.title.is_empty() {
                s.title = s.kind.map(SearchFilter::label).unwrap_or_default().to_owned();
            }
        }
        self.out.retain(|s| !s.items.is_empty());
        self.out
    }
}

/// Item context for search results: unfiltered and album results carry a type label.
fn search_ctx(filter: SearchFilter) -> ItemCtx {
    match filter {
        SearchFilter::All | SearchFilter::Albums => ItemCtx::LABELLED,
        _ => ItemCtx::PLAIN,
    }
}

/// Most common classification of a shelf's items.
fn majority_kind(items: &[Parsed]) -> Option<SearchFilter> {
    let mut counts: Vec<(SearchFilter, usize)> = Vec::new();
    for p in items {
        let k = p.class.search_filter();
        match counts.iter_mut().find(|(f, _)| *f == k) {
            Some((_, n)) => *n += 1,
            None => counts.push((k, 1)),
        }
    }
    counts.into_iter().max_by_key(|(_, n)| *n).map(|(f, _)| f)
}

/// "Showing results for" / "Did you mean" correction inside a list of contents.
fn correction(contents: &[Value]) -> Option<String> {
    contents.iter().find_map(|c| {
        ["showingResultsForRenderer", "didYouMeanRenderer"]
            .iter()
            .find_map(|k| get(c, &[k, "correctedQuery"]).and_then(text_of))
    })
}

/// YouTube Music search results page, filtered first page or continuation page.
pub fn search(v: &Value, query: &str, filter: SearchFilter) -> Result<SearchResults> {
    if filter == SearchFilter::YoutubeVideos {
        return youtube_search(v, query);
    }
    let mut out = SearchResults { query: query.to_owned(), filter, ..Default::default() };
    let ctx = search_ctx(filter);
    let section_kind = (filter != SearchFilter::All).then_some(filter);

    // Continuation page: a bare shelf continuation.
    if let Some(shelf) = get(v, &["continuationContents", "musicShelfContinuation"]) {
        let items = arr(shelf, &["contents"]);
        let parsed: Vec<MediaItem> = parse_items(items, ctx).into_iter().map(|p| p.item).collect();
        out.continuation = shelf_continuation(shelf, items);
        if !parsed.is_empty() {
            let title = section_kind.map(SearchFilter::label).unwrap_or_default().to_owned();
            out.sections.push(SearchSection { title, kind: section_kind, items: parsed });
        }
        return Ok(out);
    }
    if let Some(items) = appended_items(v) {
        let mut builder = SectionBuilder::new();
        for item in items {
            if let Some(p) = parse_item(item, ctx) {
                builder.push_loose(p, filter);
            } else if out.continuation.is_none() {
                out.continuation = continuation_item_token(item);
            }
        }
        out.sections = builder.finish();
        return Ok(out);
    }

    if v.get("contents").is_none() {
        return Err(GengfiError::parse("search: response has no contents"));
    }
    let mut builder = SectionBuilder::new();
    for section in sections(v) {
        if let Some(card) = section.get("musicCardShelfRenderer") {
            if out.top_result.is_none() {
                out.top_result = parse_item(section, ctx).map(|p| p.item);
            }
            let card_artist = match &out.top_result {
                Some(MediaItem::Artist(a)) => Some(ArtistRef { name: a.name.clone(), id: Some(a.id.clone()) }),
                _ => None,
            };
            let items: Vec<MediaItem> = parse_items(arr(card, &["contents"]), ItemCtx::LABELLED)
                .into_iter()
                .map(|p| match (p.item, &card_artist) {
                    // Tracks listed under an artist card omit the artist from their byline.
                    (MediaItem::Track(mut t), Some(artist)) if t.artists.is_empty() => {
                        t.artists.push(artist.clone());
                        MediaItem::Track(t)
                    }
                    (item, _) => item,
                })
                .collect();
            if !items.is_empty() {
                let title = text_at(card, &["title"]).unwrap_or_default();
                builder.out.push(SearchSection { title, kind: None, items });
            }
        } else if let Some(shelf) = section.get("musicShelfRenderer") {
            let items = arr(shelf, &["contents"]);
            let parsed = parse_items(items, ctx);
            let kind = section_kind.or_else(|| majority_kind(&parsed));
            let title = text_at(shelf, &["title"]).unwrap_or_default();
            if out.continuation.is_none() && filter != SearchFilter::All {
                out.continuation = shelf_continuation(shelf, items);
            }
            if !parsed.is_empty() {
                let items = parsed.into_iter().map(|p| p.item).collect();
                let title =
                    if title.is_empty() { kind.map(SearchFilter::label).unwrap_or_default().to_owned() } else { title };
                builder.out.push(SearchSection { title, kind, items });
            }
        } else if let Some(isr) = section.get("itemSectionRenderer") {
            let contents = arr(isr, &["contents"]);
            if out.corrected_query.is_none() {
                out.corrected_query = correction(contents);
            }
            for p in parse_items(contents, ctx) {
                builder.push_loose(p, filter);
            }
        } else if out.corrected_query.is_none() {
            out.corrected_query = correction(std::slice::from_ref(section));
        }
    }
    out.sections = builder.finish();
    if filter == SearchFilter::All {
        songs_first(&mut out.sections);
    }
    Ok(out)
}

/// YouTube Music often ranks videos, episodes and the top-result card's extras
/// above the songs shelf, so the actual track sits far down the page: lift the
/// songs section to the top (the top result tile is shown separately above it).
fn songs_first(sections: &mut [SearchSection]) {
    if let Some(i) = sections.iter().position(|s| s.kind == Some(SearchFilter::Songs)) {
        sections[..=i].rotate_right(1);
    }
}

/// Regular YouTube search (WEB client): `videoRenderer` / video `lockupViewModel`
/// items → one section of tracks of kind `Video`. Handles the first page and the
/// `appendContinuationItemsAction` continuation pages.
pub fn youtube_search(v: &Value, query: &str) -> Result<SearchResults> {
    let mut out = SearchResults { query: query.to_owned(), filter: SearchFilter::YoutubeVideos, ..Default::default() };
    let top: Vec<&Value> = if let Some(items) = appended_items(v) {
        items
    } else if let Some(list) =
        get(v, &["contents", "twoColumnSearchResultsRenderer", "primaryContents", "sectionListRenderer"])
    {
        arr(list, &["contents"]).iter().collect()
    } else {
        return Err(GengfiError::parse("youtube search: response has no contents"));
    };

    let mut tracks = Vec::new();
    for entry in top {
        if let Some(tok) = continuation_item_token(entry) {
            out.continuation.get_or_insert(tok);
            continue;
        }
        let contents = arr(entry, &["itemSectionRenderer", "contents"]);
        if out.corrected_query.is_none() {
            out.corrected_query = correction(contents);
        }
        for c in contents {
            collect_videos(c, &mut tracks);
        }
    }
    if !tracks.is_empty() {
        out.sections.push(SearchSection {
            title: SearchFilter::YoutubeVideos.label().to_owned(),
            kind: Some(SearchFilter::YoutubeVideos),
            items: tracks.into_iter().map(MediaItem::Track).collect(),
        });
    }
    Ok(out)
}

/// Videos of one item-section entry: direct items and simple vertical shelves.
fn collect_videos(c: &Value, out: &mut Vec<Track>) {
    if let Some(r) = c.get("videoRenderer") {
        out.extend(super::items::youtube_video(r));
    } else if let Some(r) = c.get("lockupViewModel") {
        out.extend(super::items::lockup_video(r));
    } else if let Some(shelf) = c.get("shelfRenderer") {
        for item in arr(shelf, &["content", "verticalListRenderer", "items"]) {
            if let Some(r) = item.get("videoRenderer") {
                out.extend(super::items::youtube_video(r));
            }
        }
    }
}

/// Autocomplete suggestions: plain text suggestions (`searchSuggestionRenderer`,
/// `historySuggestionRenderer`) and rich items (`musicResponsiveListItemRenderer`).
/// The entries sit in `searchSuggestionsSectionRenderer`s or, for some visitors,
/// in the `musicShelfRenderer`s of a `sectionListRenderer`.
pub fn suggestions(v: &Value) -> Result<Vec<SearchSuggestion>> {
    let mut out = Vec::new();
    for section in arr(v, &["contents"]) {
        suggestion_entries(arr(section, &["searchSuggestionsSectionRenderer", "contents"]), &mut out);
        for shelf in arr(section, &["sectionListRenderer", "contents"]) {
            suggestion_entries(arr(shelf, &["musicShelfRenderer", "contents"]), &mut out);
        }
    }
    Ok(out)
}

/// Reads one group of suggestions.
fn suggestion_entries(entries: &[Value], out: &mut Vec<SearchSuggestion>) {
    for c in entries {
        let plain = c
            .get("searchSuggestionRenderer")
            .map(|r| (r, false))
            .or_else(|| c.get("historySuggestionRenderer").map(|r| (r, true)));
        if let Some((r, from_history)) = plain {
            let text = string_at(r, &["navigationEndpoint", "searchEndpoint", "query"])
                .or_else(|| text_at(r, &["suggestion"]));
            if let Some(text) = text {
                out.push(SearchSuggestion { text, from_history, item: None });
            }
        } else if let Some(p) = parse_item(c, ItemCtx::LABELLED) {
            out.push(SearchSuggestion { text: p.item.title().to_owned(), from_history: false, item: Some(p.item) });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn correction_is_detected() {
        let v = json!({"contents": {"tabbedSearchResultsRenderer": {"tabs": [{"tabRenderer": {"content": {"sectionListRenderer": {"contents": [
            {"itemSectionRenderer": {"contents": [{"showingResultsForRenderer": {"correctedQuery": {"runs": [{"text": "daft punk"}]}}}]}}
        ]}}}}]}}});
        let r = search(&v, "daft pnuk", SearchFilter::All).unwrap();
        assert_eq!(r.corrected_query.as_deref(), Some("daft punk"));
        assert!(r.sections.is_empty());
    }

    #[test]
    fn shapeless_responses_are_errors_or_empty() {
        assert!(search(&json!({}), "q", SearchFilter::All).is_err());
        assert!(youtube_search(&json!([]), "q").is_err());
        assert!(suggestions(&json!(null)).unwrap().is_empty());
    }
}
