//! `next` (watch queue / radio) and lyrics pages.

use super::common::*;
use super::items::{ItemCtx, parse_tracks};
use crate::NextPage;
use crate::nav::get;
use gengfi_model::*;
use serde_json::Value;

/// `next` response (first page or continuation): queue tracks, continuation token and
/// the lyrics / related tab browse ids (classified by `pageType`, not tab titles).
pub fn next(v: &Value) -> Result<NextPage> {
    let mut out = NextPage::default();
    let panel = if let Some(c) = get(v, &["continuationContents", "playlistPanelContinuation"]) {
        c
    } else if let Some(tabs) = get(
        v,
        &[
            "contents",
            "singleColumnMusicWatchNextResultsRenderer",
            "tabbedRenderer",
            "watchNextTabbedResultsRenderer",
            "tabs",
        ],
    )
    .and_then(Value::as_array)
    {
        for tab in tabs {
            let ep = get(tab, &["tabRenderer", "endpoint"]).and_then(target);
            if let Some(Target::Browse { id, kind, .. }) = ep {
                match kind {
                    BrowseKind::Lyrics if out.lyrics_browse_id.is_none() => {
                        out.lyrics_browse_id = Some(id.to_owned())
                    }
                    BrowseKind::Related if out.related_browse_id.is_none() => {
                        out.related_browse_id = Some(id.to_owned())
                    }
                    _ => {}
                }
            }
        }
        match tabs.first().and_then(|t| {
            get(
                t,
                &[
                    "tabRenderer",
                    "content",
                    "musicQueueRenderer",
                    "content",
                    "playlistPanelRenderer",
                ],
            )
        }) {
            Some(p) => p,
            // Queue absent (e.g. unavailable video): tabs only.
            None => return Ok(out),
        }
    } else {
        return Err(GengfiError::parse("next: no playlist panel"));
    };
    let items = arr(panel, &["contents"]);
    out.tracks = parse_tracks(items, ItemCtx::PLAIN);
    out.continuation = shelf_continuation(panel, items);
    Ok(out)
}

/// Lyrics page (`browse MPLYt…`). `Ok(None)` when the track has no lyrics.
pub fn lyrics(v: &Value) -> Result<Option<Lyrics>> {
    if !has_payload(v) {
        return Err(GengfiError::parse("lyrics: response has no contents"));
    }
    let shelf = sections(v)
        .into_iter()
        .find_map(|s| s.get("musicDescriptionShelfRenderer"));
    let Some(shelf) = shelf else { return Ok(None) };
    let Some(text) = text_at(shelf, &["description"]) else {
        return Ok(None);
    };
    let source = text_at(shelf, &["footer"]);
    Ok(Some(Lyrics {
        text,
        source,
        synced: Vec::new(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn no_lyrics() {
        let v =
            json!({"contents": {"sectionListRenderer": {"contents": [{"messageRenderer": {}}]}}});
        assert_eq!(lyrics(&v).unwrap(), None);
        assert!(lyrics(&json!({})).is_err());
        assert!(next(&json!({})).is_err());
    }
}
