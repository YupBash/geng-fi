//! Album page (`browse MPREb_…`).

use super::common::*;
use super::items::{ItemCtx, parse_tracks};
use crate::nav::get;
use legato_model::*;
use serde_json::Value;

/// Header renderer of an album page (current responsive header or the legacy detail header).
fn header(v: &Value) -> Option<&Value> {
    sections(v)
        .into_iter()
        .find_map(|s| s.get("musicResponsiveHeaderRenderer"))
        .or_else(|| get(v, &["header", "musicDetailHeaderRenderer"]))
        .or_else(|| get(v, &["header", "musicResponsiveHeaderRenderer"]))
}

/// Album audio playlist id (`OLAK5uy_…`) from the header play button, or anywhere in
/// the header as a fallback.
fn audio_playlist_id(h: &Value) -> Option<PlaylistId> {
    arr(h, &["buttons"])
        .iter()
        .find_map(|b| {
            get(b, &["musicPlayButtonRenderer", "playNavigationEndpoint"]).and_then(target)
        })
        .and_then(|t| match t {
            Target::WatchPlaylist { playlist_id } => Some(playlist_id),
            Target::Watch { playlist_id, .. } => playlist_id,
            _ => None,
        })
        .or_else(|| find_playlist_id(h, 12))
        .map(PlaylistId::from_browse_id)
}

/// Depth-bounded search for a `playlistId` that looks like an album playlist.
fn find_playlist_id(v: &Value, depth: usize) -> Option<&str> {
    if depth == 0 {
        return None;
    }
    match v {
        Value::Object(map) => {
            if let Some(id) = map
                .get("playlistId")
                .and_then(Value::as_str)
                .filter(|s| s.starts_with("OLAK5uy_"))
            {
                return Some(id);
            }
            map.values().find_map(|x| find_playlist_id(x, depth - 1))
        }
        Value::Array(a) => a.iter().find_map(|x| find_playlist_id(x, depth - 1)),
        _ => None,
    }
}

/// Description text of a header (`description.musicDescriptionShelfRenderer` or plain text).
pub(crate) fn header_description(h: &Value) -> Option<String> {
    get(
        h,
        &[
            "description",
            "musicDescriptionShelfRenderer",
            "description",
        ],
    )
    .and_then(text_of)
    .or_else(|| h.get("description").and_then(text_of))
}

/// Album page: header (title, artists, year, kind, playlist id, counts) + tracks.
pub fn album(v: &Value, id: &AlbumId) -> Result<Album> {
    let header = header(v);
    let shelf = sections(v)
        .into_iter()
        .find_map(|s| s.get("musicShelfRenderer"));
    let Some(h) = header.or(shelf) else {
        return Err(LegatoError::parse("album: no header and no track list"));
    };
    let mut out = Album {
        summary: AlbumSummary {
            id: id.clone(),
            ..Default::default()
        },
        ..Default::default()
    };
    let s = &mut out.summary;

    if header.is_some() {
        s.title = text_at(h, &["title"]).unwrap_or_default();
        s.thumbnails = h.get("thumbnail").map(thumbnails).unwrap_or_default();
        s.explicit = has_explicit_badge(h);
        s.playlist_id = audio_playlist_id(h);
        let subtitle = h.get("subtitle").map(runs).unwrap_or_default();
        for (gi, g) in groups(&subtitle).iter().enumerate() {
            let text = group_text(g);
            for r in g {
                if let Some(Target::Browse {
                    id,
                    kind: BrowseKind::Artist | BrowseKind::Profile,
                    ..
                }) = r.target()
                {
                    s.artists.push(ArtistRef {
                        name: r.text.trim().to_owned(),
                        id: Some(ArtistId::new(artist_id(id))),
                    });
                }
            }
            if gi == 0
                && let Some(kind) = album_kind_label(&text)
            {
                s.kind = kind;
            } else if s.year.is_none() && is_year(&text) {
                s.year = Some(text);
            }
        }
        if s.artists.is_empty()
            && let Some(strap) = h.get("straplineTextOne")
        {
            let strap_runs = runs(strap);
            s.artists = strap_runs
                .iter()
                .filter_map(|r| match r.target() {
                    Some(Target::Browse { id, .. }) => Some(ArtistRef {
                        name: r.text.trim().to_owned(),
                        id: Some(ArtistId::new(artist_id(id))),
                    }),
                    _ => None,
                })
                .collect();
            if s.artists.is_empty()
                && let Some(name) = text_of(strap)
            {
                s.artists.push(ArtistRef { name, id: None });
            }
        }
        out.description = header_description(h);
        let second = h.get("secondSubtitle").map(runs).unwrap_or_default();
        let second = groups(&second);
        out.track_count = second.first().and_then(|g| leading_number(&group_text(g)));
        if second.len() > 1 {
            out.duration_text = second.last().map(|g| group_text(g));
        }
    }

    if let Some(shelf) = shelf {
        out.tracks = parse_tracks(arr(shelf, &["contents"]), ItemCtx::PLAIN);
    }
    let summary = &out.summary;
    for t in &mut out.tracks {
        if t.album.is_none() {
            t.album = Some(AlbumRef {
                name: summary.title.clone(),
                id: Some(summary.id.clone()),
            });
        }
        if t.artists.is_empty() {
            t.artists.clone_from(&summary.artists);
        }
        if t.thumbnails.is_empty() {
            t.thumbnails.clone_from(&summary.thumbnails);
        }
    }
    if out.track_count.is_none() && !out.tracks.is_empty() {
        out.track_count = u32::try_from(out.tracks.len()).ok();
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn legacy_detail_header() {
        let v = json!({"header": {"musicDetailHeaderRenderer": {
            "title": {"runs": [{"text": "Discovery"}]},
            "subtitle": {"runs": [{"text": "Album"}, {"text": " • "},
                {"text": "Daft Punk", "navigationEndpoint": {"browseEndpoint": {"browseId": "UCx"}}},
                {"text": " • "}, {"text": "2001"}]},
            "secondSubtitle": {"runs": [{"text": "14 songs"}, {"text": " • "}, {"text": "1 hour"}]},
            "menu": {"menuRenderer": {"items": [{"x": {"playlistId": "OLAK5uy_abc"}}]}}
        }}});
        let a = album(&v, &AlbumId::new("MPREb_1")).unwrap();
        assert_eq!(a.summary.title, "Discovery");
        assert_eq!(a.summary.kind, AlbumKind::Album);
        assert_eq!(a.summary.year.as_deref(), Some("2001"));
        assert_eq!(a.summary.artists[0].id.as_ref().unwrap().as_str(), "UCx");
        assert_eq!(
            a.summary.playlist_id.as_ref().unwrap().as_str(),
            "OLAK5uy_abc"
        );
        assert_eq!(
            (a.track_count, a.duration_text.as_deref()),
            (Some(14), Some("1 hour"))
        );
    }
}
