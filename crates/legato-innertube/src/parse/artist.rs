//! Artist page (`browse UC…`), user channel pages and the artist discography grid
//! (`browse MPAD…`).

use super::album::header_description;
use super::common::*;
use super::items::{ItemClass, ItemCtx, Parsed, parse_items};
use super::shelf::{ShelfData, shelf_data};
use crate::nav::get;
use legato_model::*;
use serde_json::Value;

const HEADER_KEYS: [&str; 4] = [
    "musicImmersiveHeaderRenderer",
    "musicVisualHeaderRenderer",
    "musicResponsiveHeaderRenderer",
    "musicHeaderRenderer",
];

/// Playlist id launched by a header button (`watchEndpoint.playlistId` or `watchPlaylistEndpoint`).
fn button_playlist(h: &Value, key: &str) -> Option<PlaylistId> {
    let ep = get(h, &[key, "buttonRenderer", "navigationEndpoint"])?;
    match target(ep)? {
        Target::Watch { playlist_id, .. } => playlist_id.map(PlaylistId::from_browse_id),
        Target::WatchPlaylist { playlist_id } => Some(PlaylistId::from_browse_id(playlist_id)),
        Target::Browse { .. } => None,
    }
}

/// What a carousel mostly contains.
fn dominant(items: &[Parsed]) -> Option<ItemClass> {
    let count = |f: &dyn Fn(ItemClass) -> bool| items.iter().filter(|p| f(p.class)).count();
    let albums = count(&|c| c == ItemClass::Album);
    let tracks = count(&|c| matches!(c, ItemClass::Song | ItemClass::Video | ItemClass::Episode));
    let artists = count(&|c| matches!(c, ItemClass::Artist | ItemClass::Profile));
    let best = albums.max(tracks).max(artists);
    if best == 0 {
        None
    } else if best == albums {
        Some(ItemClass::Album)
    } else if best == tracks {
        Some(ItemClass::Video)
    } else {
        Some(ItemClass::Artist)
    }
}

/// `Some(true)` for a "Singles & EPs" discography link, `Some(false)` for "Albums",
/// decided from the browse params (protobuf field 1 = 2 / 1), not the localized title.
fn is_singles_shelf(d: &ShelfData<'_>) -> Option<bool> {
    match d.more? {
        Target::Browse {
            kind: BrowseKind::Discography,
            params: Some(p),
            ..
        } => {
            if p.starts_with("ggMIegYIAh") {
                Some(true)
            } else if p.starts_with("ggMIegYIAR") {
                Some(false)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn albums_of(items: Vec<Parsed>) -> impl Iterator<Item = AlbumSummary> {
    items.into_iter().filter_map(|p| match p.item {
        MediaItem::Album(a) => Some(a),
        _ => None,
    })
}

fn tracks_of(items: Vec<Parsed>) -> impl Iterator<Item = Track> {
    items.into_iter().filter_map(|p| match p.item {
        MediaItem::Track(t) => Some(t),
        _ => None,
    })
}

/// Artist / channel page: header (name, description, thumbnails, radio & shuffle),
/// top songs (+ "see all" playlist), albums, singles, videos and related artists.
/// For a discography grid response (`MPAD…`) the grid items land in `albums`.
pub fn artist(v: &Value, id: &ArtistId) -> Result<Artist> {
    let header = HEADER_KEYS.iter().find_map(|k| get(v, &["header", k]));
    let secs = sections(v);
    if header.is_none() && secs.is_empty() {
        return Err(LegatoError::parse("artist: no header and no sections"));
    }
    let mut out = Artist {
        summary: ArtistSummary {
            id: id.clone(),
            ..Default::default()
        },
        ..Default::default()
    };

    if let Some(h) = header {
        out.summary.name = text_at(h, &["title"]).unwrap_or_default();
        out.summary.thumbnails = h
            .get("foregroundThumbnail")
            .map(thumbnails)
            .filter(|t| !t.is_empty())
            .or_else(|| h.get("thumbnail").map(thumbnails))
            .unwrap_or_default();
        out.summary.subtitle = text_at(h, &["monthlyListenerCount"])
            .or_else(|| {
                text_at(
                    h,
                    &[
                        "subscriptionButton",
                        "subscribeButtonRenderer",
                        "longSubscriberCountText",
                    ],
                )
            })
            .or_else(|| {
                text_at(
                    h,
                    &[
                        "subscriptionButton",
                        "subscribeButtonRenderer",
                        "subscriberCountText",
                    ],
                )
            });
        out.description = header_description(h);
        out.radio_playlist_id = button_playlist(h, "startRadioButton");
        out.shuffle_playlist_id = button_playlist(h, "playButton");
    }

    let mut album_shelves = 0usize;
    let mut videos_done = false;
    for sec in secs {
        if out.description.is_none()
            && let Some(d) = sec.get("musicDescriptionShelfRenderer")
        {
            out.description = text_at(d, &["description"]);
            continue;
        }
        let is_list_shelf = sec.get("musicShelfRenderer").is_some();
        let is_grid = sec.get("gridRenderer").is_some();
        let Some(d) = shelf_data(sec) else { continue };
        let parsed = parse_items(d.items, ItemCtx::PLAIN);
        if is_grid {
            out.albums.extend(albums_of(parsed));
            continue;
        }
        if is_list_shelf && out.top_songs.is_empty() {
            out.songs_playlist_id = match d.more {
                Some(Target::Browse {
                    id,
                    kind: BrowseKind::Playlist,
                    ..
                }) => Some(playlist_id(id)),
                Some(Target::WatchPlaylist { playlist_id }) => {
                    Some(PlaylistId::from_browse_id(playlist_id))
                }
                _ => None,
            };
            out.top_songs = tracks_of(parsed).collect();
            continue;
        }
        match dominant(&parsed) {
            Some(ItemClass::Album) => {
                let singles = is_singles_shelf(&d).unwrap_or(album_shelves > 0);
                album_shelves += 1;
                let (target, kind) = if singles {
                    (&mut out.singles, AlbumKind::Single)
                } else {
                    (&mut out.albums, AlbumKind::Album)
                };
                target.extend(albums_of(parsed).map(|mut a| {
                    if a.kind == AlbumKind::Unknown {
                        a.kind = kind;
                    }
                    a
                }));
            }
            Some(ItemClass::Video) if !videos_done => {
                videos_done = true;
                out.videos = tracks_of(parsed).collect();
            }
            Some(ItemClass::Artist) => {
                out.related
                    .extend(parsed.into_iter().filter_map(|p| match p.item {
                        MediaItem::Artist(a) => Some(a),
                        _ => None,
                    }));
            }
            _ => {}
        }
    }
    fill_page_artist(&mut out, id);
    Ok(out)
}

/// Items of an artist page often omit the artist itself from their byline: add it.
fn fill_page_artist(out: &mut Artist, id: &ArtistId) {
    if out.summary.name.is_empty() {
        return;
    }
    let channel = id.as_str().strip_prefix("MPAD").unwrap_or(id.as_str());
    let me = ArtistRef {
        name: out.summary.name.clone(),
        id: Some(ArtistId::new(channel)),
    };
    for a in out.albums.iter_mut().chain(out.singles.iter_mut()) {
        if a.artists.is_empty() {
            a.artists.push(me.clone());
        }
    }
    for t in out.top_songs.iter_mut().chain(out.videos.iter_mut()) {
        if t.artists.is_empty() {
            t.artists.push(me.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn header_only() {
        let v = json!({"header": {"musicImmersiveHeaderRenderer": {
            "title": {"runs": [{"text": "X"}]},
            "startRadioButton": {"buttonRenderer": {"navigationEndpoint": {"watchPlaylistEndpoint": {"playlistId": "RDEMx"}}}}
        }}});
        let a = artist(&v, &ArtistId::new("UCx")).unwrap();
        assert_eq!(a.summary.name, "X");
        assert_eq!(a.radio_playlist_id.unwrap().as_str(), "RDEMx");
        assert!(artist(&json!({}), &ArtistId::new("UCx")).is_err());
    }
}
