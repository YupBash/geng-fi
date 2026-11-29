//! Home feed (`FEmusic_home`) first page and continuation pages.

use super::common::*;
use super::items::{ItemCtx, parse_items};
use super::shelf::shelf_data;
use gengfi_model::*;
use serde_json::Value;

/// Shelves of a browse page made of carousels / list shelves (home, moods, related).
pub(crate) fn shelves(v: &Value) -> Vec<Shelf> {
    sections(v)
        .into_iter()
        .filter_map(shelf_data)
        .filter_map(|d| {
            let items: Vec<MediaItem> = parse_items(d.items, ItemCtx::PLAIN)
                .into_iter()
                .map(|p| p.item)
                .collect();
            (!items.is_empty()).then_some(Shelf {
                title: d.title,
                subtitle: d.subtitle,
                items,
            })
        })
        .collect()
}

/// Home shelves + continuation token for more shelves.
pub fn home(v: &Value) -> Result<(Vec<Shelf>, Option<String>)> {
    if !has_payload(v) {
        return Err(GengfiError::parse("home: response has no contents"));
    }
    let continuation = section_lists(v).into_iter().find_map(next_continuation);
    Ok((shelves(v), continuation))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn empty_and_invalid() {
        assert!(home(&json!({})).is_err());
        let (s, c) = home(&json!({"contents": {}})).unwrap();
        assert!(s.is_empty() && c.is_none());
    }
}
