//! Signed-in pages: library grids/lists, history, account menu, playlist creation.
//!
//! No fixtures exist for these (they need an account); the shapes follow ytmusicapi
//! and reuse the shared item parsers, which are tested against the public fixtures.

use super::common::*;
use super::items::{ItemCtx, Parsed, parse_items, parse_tracks};
use super::shelf::shelf_data;
use crate::nav::{get, str_at};
use legato_model::*;
use serde_json::Value;

/// All items of a library page plus its continuation token. Handles the first page
/// (grids / list shelves, possibly wrapped in `itemSectionRenderer`) and the
/// `gridContinuation` / `musicShelfContinuation` / appended-items continuation pages.
fn library_items(v: &Value, ctx: ItemCtx) -> Result<(Vec<Parsed>, Option<String>)> {
    for (key, items_key) in [
        ("gridContinuation", "items"),
        ("musicShelfContinuation", "contents"),
    ] {
        if let Some(c) = get(v, &["continuationContents", key]) {
            let items = arr(c, &[items_key]);
            return Ok((parse_items(items, ctx), shelf_continuation(c, items)));
        }
    }
    if let Some(items) = appended_items(v) {
        let token = items.iter().rev().find_map(|i| continuation_item_token(i));
        return Ok((parse_items(items, ctx), token));
    }
    if !has_payload(v) {
        return Err(LegatoError::parse("library: response has no contents"));
    }
    let mut out = Vec::new();
    let mut continuation = None;
    for sec in sections(v) {
        let nested = arr(sec, &["itemSectionRenderer", "contents"]);
        let candidates: Vec<&Value> = if nested.is_empty() {
            vec![sec]
        } else {
            nested.iter().collect()
        };
        for c in candidates {
            if let Some(d) = shelf_data(c) {
                if continuation.is_none() {
                    continuation = d.continuation();
                }
                out.extend(parse_items(d.items, ctx));
            }
        }
    }
    Ok((out, continuation))
}

/// Library playlists grid (the "New playlist" tile has no browse target and is skipped).
pub fn library_playlists(v: &Value) -> Result<Page<PlaylistSummary>> {
    let (items, continuation) = library_items(v, ItemCtx::PLAIN)?;
    let items = items
        .into_iter()
        .filter_map(|p| match p.item {
            MediaItem::Playlist(mut pl) => {
                pl.track_count = pl.subtitle.as_deref().and_then(leading_number);
                Some(pl)
            }
            _ => None,
        })
        .collect();
    Ok(Page {
        items,
        continuation,
    })
}

/// Library albums grid.
pub fn library_albums(v: &Value) -> Result<Page<AlbumSummary>> {
    let (items, continuation) = library_items(v, ItemCtx::PLAIN)?;
    let items = items
        .into_iter()
        .filter_map(|p| match p.item {
            MediaItem::Album(a) => Some(a),
            _ => None,
        })
        .collect();
    Ok(Page {
        items,
        continuation,
    })
}

/// Library artists list (`MPLAUC…` browse ids are normalized to `UC…`).
pub fn library_artists(v: &Value) -> Result<Page<ArtistSummary>> {
    let (items, continuation) = library_items(v, ItemCtx::PLAIN)?;
    let items = items
        .into_iter()
        .filter_map(|p| match p.item {
            MediaItem::Artist(a) => Some(a),
            _ => None,
        })
        .collect();
    Ok(Page {
        items,
        continuation,
    })
}

/// History: one `musicShelfRenderer` per period ("Today", "Yesterday", ...).
pub fn history(v: &Value) -> Result<Vec<HistorySection>> {
    if !has_payload(v) {
        return Err(LegatoError::parse("history: response has no contents"));
    }
    Ok(sections(v)
        .into_iter()
        .filter_map(|s| s.get("musicShelfRenderer"))
        .map(|shelf| HistorySection {
            title: text_at(shelf, &["title"]).unwrap_or_default(),
            tracks: parse_tracks(arr(shelf, &["contents"]), ItemCtx::PLAYLIST),
        })
        .filter(|s| !s.tracks.is_empty())
        .collect())
}

/// Channel id of the "Your channel" entry of the account menu, if any.
fn menu_channel_id(menu: &Value) -> Option<String> {
    arr(menu, &["sections"]).iter().find_map(|s| {
        arr(s, &["multiPageMenuSectionRenderer", "items"])
            .iter()
            .find_map(|i| {
                str_at(
                    i,
                    &[
                        "compactLinkRenderer",
                        "navigationEndpoint",
                        "browseEndpoint",
                        "browseId",
                    ],
                )
                .filter(|id| id.starts_with("UC"))
                .map(str::to_owned)
            })
    })
}

/// `account/account_menu` → account (None when signed out). The email address is
/// never read.
pub fn account(v: &Value) -> Result<Option<AccountInfo>> {
    let Some(menu) = arr(v, &["actions"])
        .iter()
        .find_map(|a| get(a, &["openPopupAction", "popup", "multiPageMenuRenderer"]))
    else {
        return Ok(None);
    };
    let Some(h) = get(menu, &["header", "activeAccountHeaderRenderer"]) else {
        return Ok(None);
    };
    let Some(name) = text_at(h, &["accountName"]) else {
        return Ok(None);
    };
    Ok(Some(AccountInfo {
        name,
        handle: text_at(h, &["channelHandle"]),
        channel_id: menu_channel_id(menu),
        photo: h.get("accountPhoto").map(thumbnails).unwrap_or_default(),
    }))
}

/// `playlist/create` → new playlist id.
pub fn created_playlist(v: &Value) -> Result<PlaylistId> {
    string_at(v, &["playlistId"])
        .map(|id| PlaylistId::from_browse_id(&id))
        .ok_or_else(|| LegatoError::parse("playlist/create: no playlistId in response"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn account_menu() {
        let v = json!({"actions": [{"openPopupAction": {"popup": {"multiPageMenuRenderer": {
            "header": {"activeAccountHeaderRenderer": {
                "accountName": {"runs": [{"text": "Jane"}]},
                "channelHandle": {"runs": [{"text": "@jane"}]},
                "accountPhoto": {"thumbnails": [{"url": "https://p", "width": 88, "height": 88}]}
            }},
            "sections": [{"multiPageMenuSectionRenderer": {"items": [
                {"compactLinkRenderer": {"navigationEndpoint": {"browseEndpoint": {"browseId": "UCjane"}}}}
            ]}}]
        }}}}]});
        let a = account(&v).unwrap().unwrap();
        assert_eq!(
            (
                a.name.as_str(),
                a.handle.as_deref(),
                a.channel_id.as_deref()
            ),
            ("Jane", Some("@jane"), Some("UCjane"))
        );
        assert_eq!(a.photo.len(), 1);
        assert_eq!(account(&json!({"actions": []})).unwrap(), None);
    }

    #[test]
    fn created() {
        assert_eq!(
            created_playlist(&json!({"playlistId": "PLnew"}))
                .unwrap()
                .as_str(),
            "PLnew"
        );
        assert!(created_playlist(&json!({})).is_err());
    }
}
