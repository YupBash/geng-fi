//! Playlist pages (`browse VL…`): first page with header and continuation pages.

use super::album::header_description;
use super::common::*;
use super::items::{ItemCtx, parse_tracks};
use crate::nav::{get, str_at};
use legato_model::*;
use serde_json::Value;

/// Header renderer and the editable wrapper (present when the user owns the playlist).
fn headers(v: &Value) -> (Option<&Value>, Option<&Value>) {
    let secs = sections(v);
    let editable = secs
        .iter()
        .find_map(|s| s.get("musicEditablePlaylistDetailHeaderRenderer"))
        .or_else(|| get(v, &["header", "musicEditablePlaylistDetailHeaderRenderer"]));
    let header = editable
        .and_then(|e| {
            get(e, &["header", "musicResponsiveHeaderRenderer"])
                .or_else(|| get(e, &["header", "musicDetailHeaderRenderer"]))
        })
        .or_else(|| {
            secs.iter()
                .find_map(|s| s.get("musicResponsiveHeaderRenderer"))
        })
        .or_else(|| get(v, &["header", "musicDetailHeaderRenderer"]))
        .or_else(|| get(v, &["header", "musicResponsiveHeaderRenderer"]));
    (header, editable)
}

fn privacy(s: &str) -> Option<Privacy> {
    match s {
        "PUBLIC" => Some(Privacy::Public),
        "UNLISTED" => Some(Privacy::Unlisted),
        "PRIVATE" => Some(Privacy::Private),
        _ => None,
    }
}

/// Playlist owner: facepile view model, strapline or the legacy subtitle.
fn author(h: &Value) -> Option<ArtistRef> {
    if let Some(stack) = get(h, &["facepile", "avatarStackViewModel"])
        && let Some(name) = text_at(stack, &["text"])
    {
        let id = get(stack, &["rendererContext", "commandContext", "onTap"])
            .and_then(target)
            .and_then(|t| match t {
                Target::Browse { id, .. } => Some(ArtistId::new(artist_id(id))),
                _ => None,
            });
        return Some(ArtistRef { name, id });
    }
    for key in ["straplineTextOne", "subtitle"] {
        let r = h.get(key).map(runs).unwrap_or_default();
        let linked = r.iter().find_map(|run| match run.target() {
            Some(Target::Browse {
                id,
                kind: BrowseKind::Artist | BrowseKind::Profile,
                ..
            }) => Some(ArtistRef {
                name: run.text.trim().to_owned(),
                id: Some(ArtistId::new(artist_id(id))),
            }),
            _ => None,
        });
        if linked.is_some() {
            return linked;
        }
        if key == "straplineTextOne"
            && let Some(name) = h.get(key).and_then(text_of)
        {
            return Some(ArtistRef { name, id: None });
        }
        // Legacy subtitle "Playlist • <author> • <year>": the author is the middle group.
        let g = groups(&r);
        if key == "subtitle" && g.len() >= 3 {
            let name = group_text(&g[1]);
            if !name.is_empty() {
                return Some(ArtistRef { name, id: None });
            }
        }
    }
    None
}

/// Tracks + continuation of a track shelf or shelf continuation.
fn track_page(items: &[Value], renderer: &Value) -> (Vec<Track>, Option<String>) {
    let tracks = parse_tracks(items, ItemCtx::PLAYLIST);
    let continuation = shelf_continuation(renderer, items);
    (tracks, continuation)
}

/// Tracks + continuation of an appended-items continuation page.
fn appended_page(items: &[&Value]) -> (Vec<Track>, Option<String>) {
    let tracks = parse_tracks(items.iter().copied(), ItemCtx::PLAYLIST);
    let continuation = items.iter().rev().find_map(|i| continuation_item_token(i));
    (tracks, continuation)
}

/// Playlist first page (header + tracks) or continuation page (tracks only).
pub fn playlist(v: &Value, id: &PlaylistId) -> Result<Playlist> {
    let mut out = Playlist {
        id: PlaylistId::from_browse_id(id.as_str()),
        ..Default::default()
    };

    for key in ["musicPlaylistShelfContinuation", "musicShelfContinuation"] {
        if let Some(c) = get(v, &["continuationContents", key]) {
            (out.tracks, out.continuation) = track_page(arr(c, &["contents"]), c);
            return Ok(out);
        }
    }
    if let Some(items) = appended_items(v) {
        (out.tracks, out.continuation) = appended_page(&items);
        return Ok(out);
    }

    let (header, editable) = headers(v);
    let shelf = sections(v).into_iter().find_map(|s| {
        s.get("musicPlaylistShelfRenderer")
            .or_else(|| s.get("musicShelfRenderer"))
    });
    if header.is_none() && shelf.is_none() {
        return Err(LegatoError::parse("playlist: no header and no track list"));
    }

    if let Some(h) = header {
        out.title = text_at(h, &["title"]).unwrap_or_default();
        out.description = header_description(h);
        out.thumbnails = h.get("thumbnail").map(thumbnails).unwrap_or_default();
        out.author = author(h);
        // secondSubtitle: [views •] count [• duration] (ytmusicapi layout).
        let second = h.get("secondSubtitle").map(runs).unwrap_or_default();
        let g = groups(&second);
        let count_idx = if g.len() >= 3 { 1 } else { 0 };
        out.track_count = g
            .get(count_idx)
            .and_then(|x| leading_number(&group_text(x)));
        if g.len() >= 2 {
            out.duration_text = g.last().map(|x| group_text(x));
        }
    }
    if let Some(e) = editable {
        out.editable = true;
        out.privacy = str_at(
            e,
            &["editHeader", "musicPlaylistEditHeaderRenderer", "privacy"],
        )
        .and_then(privacy);
    }
    if let Some(shelf) = shelf {
        (out.tracks, out.continuation) = track_page(arr(shelf, &["contents"]), shelf);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn editable_legacy_header() {
        let v = json!({"header": {"musicEditablePlaylistDetailHeaderRenderer": {
            "header": {"musicDetailHeaderRenderer": {
                "title": {"runs": [{"text": "Mine"}]},
                "subtitle": {"runs": [{"text": "Playlist"}, {"text": " • "}, {"text": "Me"}, {"text": " • "}, {"text": "2026"}]},
                "secondSubtitle": {"runs": [{"text": "12 songs"}, {"text": " • "}, {"text": "40 minutes"}]}
            }},
            "editHeader": {"musicPlaylistEditHeaderRenderer": {"privacy": "UNLISTED"}}
        }}});
        let p = playlist(&v, &PlaylistId::new("VLPLmine")).unwrap();
        assert_eq!(p.id.as_str(), "PLmine");
        assert!(p.editable);
        assert_eq!(p.privacy, Some(Privacy::Unlisted));
        assert_eq!(p.author.unwrap().name, "Me");
        assert_eq!(
            (p.track_count, p.duration_text.as_deref()),
            (Some(12), Some("40 minutes"))
        );
    }

    #[test]
    fn invalid_shapes() {
        assert!(playlist(&json!({}), &PlaylistId::new("x")).is_err());
        let p = playlist(
            &json!({"onResponseReceivedActions": []}),
            &PlaylistId::new("x"),
        );
        assert!(p.is_err());
    }
}
