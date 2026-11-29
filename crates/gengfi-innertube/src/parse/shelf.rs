//! Shelf containers (carousels, list shelves, grids) shared by home, artist,
//! album, playlist and library pages.

use super::common::*;
use crate::nav::get;
use serde_json::Value;

/// A shelf reduced to its title, "see all" target and raw item list.
pub(crate) struct ShelfData<'a> {
    pub title: String,
    pub subtitle: Option<String>,
    /// Endpoint behind the shelf title / "More" button (e.g. the songs playlist).
    pub more: Option<Target<'a>>,
    pub items: &'a [Value],
    /// The shelf renderer itself (for `continuations`).
    pub renderer: &'a Value,
}

impl ShelfData<'_> {
    /// Continuation token of the shelf (list continuation or trailing item).
    pub fn continuation(&self) -> Option<String> {
        shelf_continuation(self.renderer, self.items)
    }
}

fn title_target(title: Option<&Value>) -> Option<Target<'_>> {
    arr(title?, &["runs"])
        .first()
        .and_then(|r| r.get("navigationEndpoint"))
        .and_then(target)
}

/// Recognizes a shelf section (`{"<shelf renderer>": {...}}`).
pub(crate) fn shelf_data(section: &Value) -> Option<ShelfData<'_>> {
    let obj = section.as_object()?;
    let (key, r) = obj.iter().next()?;
    let (header, title_v, subtitle_v, items_key) = match key.as_str() {
        "musicCarouselShelfRenderer" => {
            let h = get(r, &["header", "musicCarouselShelfBasicHeaderRenderer"]);
            (
                h,
                h.and_then(|h| h.get("title")),
                h.and_then(|h| h.get("strapline")),
                "contents",
            )
        }
        "musicImmersiveCarouselShelfRenderer" => {
            let h = get(
                r,
                &["header", "musicImmersiveCarouselShelfBasicHeaderRenderer"],
            );
            (
                h,
                h.and_then(|h| h.get("title")),
                h.and_then(|h| h.get("subtitle")),
                "contents",
            )
        }
        "musicShelfRenderer" | "musicPlaylistShelfRenderer" => {
            (None, r.get("title"), r.get("subtitle"), "contents")
        }
        "gridRenderer" => {
            let h = get(r, &["header", "gridHeaderRenderer"]);
            (h, h.and_then(|h| h.get("title")), None, "items")
        }
        _ => return None,
    };
    let more = title_target(title_v)
        .or_else(|| {
            header
                .and_then(|h| {
                    get(
                        h,
                        &["moreContentButton", "buttonRenderer", "navigationEndpoint"],
                    )
                })
                .and_then(target)
        })
        .or_else(|| r.get("bottomEndpoint").and_then(target));
    Some(ShelfData {
        title: title_v.and_then(text_of).unwrap_or_default(),
        subtitle: subtitle_v.and_then(text_of),
        more,
        items: arr(r, &[items_key]),
        renderer: r,
    })
}
