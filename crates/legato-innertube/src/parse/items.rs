//! Shared item parsing: every list/grid/queue renderer is reduced to [`Parts`]
//! (title, target endpoint, subtitle columns split into ` • ` groups, extras), then
//! built into a [`MediaItem`] according to what the target points to.
//!
//! Supported renderers: `musicResponsiveListItemRenderer`, `musicTwoRowItemRenderer`,
//! `musicMultiRowListItemRenderer`, `playlistPanelVideoRenderer` (+ wrapper),
//! `musicCardShelfRenderer` (top result card), `videoRenderer` and `lockupViewModel`
//! (regular YouTube).

use super::common::*;
use crate::nav::{get, str_at};
use legato_model::time::parse_duration_text;
use legato_model::*;
use serde_json::Value;

/// How the first ` • ` group of an item subtitle should be treated. Unfiltered
/// search results prefix it with a localized type label ("Song", "Titre", ...),
/// which is skipped by *position*, never by its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LabelMode {
    /// No type label (filtered search, playlists, queues, home lists).
    None,
    /// Every item starts with a type label (unfiltered search, suggestions, album search).
    Always,
    /// A type label is present when the subtitle has several groups and the first
    /// one is not a link (carousel two-row items).
    Auto,
}

/// Parsing context of a list of items.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ItemCtx {
    pub label: LabelMode,
    /// The second subtitle column is the album name (playlists, history, library songs).
    pub album_column: bool,
}

impl ItemCtx {
    pub const PLAIN: Self = Self {
        label: LabelMode::None,
        album_column: false,
    };
    pub const LABELLED: Self = Self {
        label: LabelMode::Always,
        album_column: false,
    };
    pub const PLAYLIST: Self = Self {
        label: LabelMode::None,
        album_column: true,
    };
    const TWO_ROW: Self = Self {
        label: LabelMode::Auto,
        album_column: false,
    };
}

/// Locale-independent classification of a parsed item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ItemClass {
    Song,
    Video,
    Episode,
    Album,
    Artist,
    Profile,
    Playlist,
    /// YouTube Music curated playlist (`RDCLAK5uy_…`).
    FeaturedPlaylist,
    Podcast,
}

impl ItemClass {
    /// Search filter that lists this kind of item.
    pub fn search_filter(self) -> SearchFilter {
        match self {
            ItemClass::Song => SearchFilter::Songs,
            ItemClass::Video => SearchFilter::Videos,
            ItemClass::Episode => SearchFilter::Episodes,
            ItemClass::Album => SearchFilter::Albums,
            ItemClass::Artist => SearchFilter::Artists,
            ItemClass::Profile => SearchFilter::Profiles,
            ItemClass::Playlist => SearchFilter::CommunityPlaylists,
            ItemClass::FeaturedPlaylist => SearchFilter::FeaturedPlaylists,
            ItemClass::Podcast => SearchFilter::Podcasts,
        }
    }
}

/// A parsed item with its classification.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Parsed {
    pub item: MediaItem,
    pub class: ItemClass,
}

/// Parses one item wrapper (`{"<renderer name>": {...}}`). Unknown renderers → `None`.
pub(crate) fn parse_item(v: &Value, ctx: ItemCtx) -> Option<Parsed> {
    let obj = v.as_object()?;
    let (key, r) = obj.iter().next()?;
    match key.as_str() {
        "musicResponsiveListItemRenderer" => build(list_item_parts(r)?, ctx),
        "musicTwoRowItemRenderer" => {
            let ctx = if ctx.label == LabelMode::Always {
                ctx
            } else {
                ItemCtx::TWO_ROW
            };
            build(two_row_parts(r)?, ctx)
        }
        "musicMultiRowListItemRenderer" => build(multi_row_parts(r)?, ctx),
        "playlistPanelVideoRenderer" => build(panel_video_parts(r)?, ItemCtx::PLAIN),
        "playlistPanelVideoWrapperRenderer" => parse_item(get(r, &["primaryRenderer"])?, ctx),
        "musicCardShelfRenderer" => build(card_parts(r)?, ItemCtx::LABELLED),
        "videoRenderer" | "compactVideoRenderer" => youtube_video(r).map(track_parsed),
        "lockupViewModel" => lockup_video(r).map(track_parsed),
        _ => None,
    }
}

/// Parses every recognized item of a list.
pub(crate) fn parse_items<'a>(
    items: impl IntoIterator<Item = &'a Value>,
    ctx: ItemCtx,
) -> Vec<Parsed> {
    items
        .into_iter()
        .filter_map(|i| parse_item(i, ctx))
        .collect()
}

/// Only the tracks of a list.
pub(crate) fn parse_tracks<'a>(
    items: impl IntoIterator<Item = &'a Value>,
    ctx: ItemCtx,
) -> Vec<Track> {
    items
        .into_iter()
        .filter_map(|i| match parse_item(i, ctx)?.item {
            MediaItem::Track(t) => Some(t),
            _ => None,
        })
        .collect()
}

fn track_parsed(t: Track) -> Parsed {
    let class = track_class(t.kind);
    Parsed {
        item: MediaItem::Track(t),
        class,
    }
}

fn track_class(kind: TrackKind) -> ItemClass {
    match kind {
        TrackKind::Song | TrackKind::Upload | TrackKind::Unknown => ItemClass::Song,
        TrackKind::MusicVideo | TrackKind::Video => ItemClass::Video,
        TrackKind::Episode => ItemClass::Episode,
    }
}

// ---------------------------------------------------------------------------
// Renderer → Parts
// ---------------------------------------------------------------------------

/// Renderer-independent view of an item.
#[derive(Default)]
struct Parts<'a> {
    title: String,
    target: Option<Target<'a>>,
    /// Subtitle columns, each split into ` • ` groups.
    columns: Vec<Vec<Vec<Run<'a>>>>,
    thumbnails: Vec<Thumbnail>,
    explicit: bool,
    like_status: Option<LikeStatus>,
    set_video_id: Option<String>,
    available: bool,
    duration_ms: Option<u64>,
    /// Explicit video id (`playlistItemData`, `videoId`): forces a track.
    video_id: Option<&'a str>,
    video_type: Option<&'a str>,
    /// Audio playlist id from the play button (`OLAK5uy_…` for albums).
    play_playlist_id: Option<&'a str>,
}

fn column_groups(v: Option<&Value>) -> Vec<Vec<Run<'_>>> {
    v.map(|t| groups(&runs(t))).unwrap_or_default()
}

/// Watch / watch-playlist endpoint of a `musicItemThumbnailOverlayRenderer` play button.
fn overlay_play_target(overlay: Option<&Value>) -> Option<Target<'_>> {
    let ep = get(
        overlay?,
        &[
            "musicItemThumbnailOverlayRenderer",
            "content",
            "musicPlayButtonRenderer",
            "playNavigationEndpoint",
        ],
    )?;
    target(ep)
}

fn list_item_parts(r: &Value) -> Option<Parts<'_>> {
    let flex: Vec<Option<&Value>> = arr(r, &["flexColumns"])
        .iter()
        .map(|c| get(c, &["musicResponsiveListItemFlexColumnRenderer", "text"]))
        .collect();
    let title_v = flex.first().copied().flatten()?;
    let title = text_of(title_v)?;
    let title_target = runs(title_v).first().and_then(Run::target);
    let item_target = r.get("navigationEndpoint").and_then(target);
    let overlay = overlay_play_target(r.get("overlay"));

    let video_id = str_at(r, &["playlistItemData", "videoId"])
        .filter(|s| !s.is_empty())
        .or(match title_target {
            Some(Target::Watch { video_id, .. }) => Some(video_id),
            _ => None,
        })
        .or(match (item_target, overlay) {
            (None, Some(Target::Watch { video_id, .. })) => Some(video_id),
            _ => None,
        });
    let video_type = [title_target, overlay]
        .into_iter()
        .flatten()
        .find_map(|t| match t {
            Target::Watch { video_type, .. } => video_type,
            _ => None,
        });
    let play_playlist_id = match overlay {
        Some(Target::WatchPlaylist { playlist_id }) => Some(playlist_id),
        _ => None,
    };
    let duration_ms = arr(r, &["fixedColumns"])
        .iter()
        .filter_map(|c| text_at(c, &["musicResponsiveListItemFixedColumnRenderer", "text"]))
        .find_map(|t| parse_duration_text(&t));

    Some(Parts {
        title,
        target: item_target.or(title_target),
        columns: flex.iter().skip(1).map(|c| column_groups(*c)).collect(),
        thumbnails: r.get("thumbnail").map(thumbnails).unwrap_or_default(),
        explicit: has_explicit_badge(r),
        like_status: menu_like_status(r),
        set_video_id: string_at(r, &["playlistItemData", "playlistSetVideoId"]),
        available: str_at(r, &["musicItemRendererDisplayPolicy"])
            != Some("MUSIC_ITEM_RENDERER_DISPLAY_POLICY_GREY_OUT"),
        duration_ms,
        video_id,
        video_type,
        play_playlist_id,
    })
}

fn two_row_parts(r: &Value) -> Option<Parts<'_>> {
    let title = text_at(r, &["title"])?;
    let title_target = arr(r, &["title", "runs"])
        .first()
        .and_then(|t| t.get("navigationEndpoint"))
        .and_then(target);
    let item_target = r
        .get("navigationEndpoint")
        .and_then(target)
        .or(title_target);
    let video_type = match item_target {
        Some(Target::Watch { video_type, .. }) => video_type,
        _ => None,
    };
    let play_playlist_id = match overlay_play_target(r.get("thumbnailOverlay")) {
        Some(Target::WatchPlaylist { playlist_id }) => Some(playlist_id),
        Some(Target::Watch { playlist_id, .. }) => playlist_id,
        _ => None,
    };
    Some(Parts {
        title,
        target: item_target,
        columns: vec![column_groups(r.get("subtitle"))],
        thumbnails: r
            .get("thumbnailRenderer")
            .map(thumbnails)
            .unwrap_or_default(),
        explicit: has_explicit_badge(r),
        available: true,
        video_type,
        play_playlist_id,
        ..Default::default()
    })
}

fn multi_row_parts(r: &Value) -> Option<Parts<'_>> {
    let title = text_at(r, &["title"])?;
    let target = r.get("onTap").and_then(target).or_else(|| {
        arr(r, &["title", "runs"])
            .first()
            .and_then(|t| t.get("navigationEndpoint"))
            .and_then(target)
    });
    let video_id = match target {
        Some(Target::Watch { video_id, .. }) => Some(video_id),
        _ => None,
    };
    Some(Parts {
        title,
        target,
        columns: vec![column_groups(r.get("subtitle"))],
        thumbnails: r.get("thumbnail").map(thumbnails).unwrap_or_default(),
        explicit: has_explicit_badge(r),
        available: true,
        video_id,
        video_type: Some("MUSIC_VIDEO_TYPE_PODCAST_EPISODE"),
        ..Default::default()
    })
}

fn panel_video_parts(r: &Value) -> Option<Parts<'_>> {
    let title = text_at(r, &["title"])?;
    let target = r.get("navigationEndpoint").and_then(target);
    let video_id = str_at(r, &["videoId"])
        .filter(|s| !s.is_empty())
        .or(match target {
            Some(Target::Watch { video_id, .. }) => Some(video_id),
            _ => None,
        })?;
    let video_type = match target {
        Some(Target::Watch { video_type, .. }) => video_type,
        _ => None,
    };
    Some(Parts {
        title,
        target,
        columns: vec![column_groups(
            r.get("longBylineText").or_else(|| r.get("shortBylineText")),
        )],
        thumbnails: r.get("thumbnail").map(thumbnails).unwrap_or_default(),
        explicit: has_explicit_badge(r),
        like_status: menu_like_status(r),
        set_video_id: string_at(r, &["playlistSetVideoId"]),
        available: r.get("unplayableText").is_none(),
        duration_ms: text_at(r, &["lengthText"]).and_then(|t| parse_duration_text(&t)),
        video_id: Some(video_id),
        video_type,
        ..Default::default()
    })
}

fn card_parts(r: &Value) -> Option<Parts<'_>> {
    let title = text_at(r, &["title"])?;
    let target = arr(r, &["title", "runs"])
        .first()
        .and_then(|t| t.get("navigationEndpoint"))
        .and_then(target)
        .or_else(|| r.get("onTap").and_then(target));
    let (video_id, video_type) = match target {
        Some(Target::Watch {
            video_id,
            video_type,
            ..
        }) => (Some(video_id), video_type),
        _ => (None, None),
    };
    Some(Parts {
        title,
        target,
        columns: vec![column_groups(r.get("subtitle"))],
        thumbnails: r.get("thumbnail").map(thumbnails).unwrap_or_default(),
        explicit: has_explicit_badge(r),
        available: true,
        video_id,
        video_type,
        ..Default::default()
    })
}

// ---------------------------------------------------------------------------
// Parts → MediaItem
// ---------------------------------------------------------------------------

fn build(p: Parts<'_>, ctx: ItemCtx) -> Option<Parsed> {
    let watch_id = match p.target {
        Some(Target::Watch { video_id, .. }) => Some(video_id),
        _ => None,
    };
    if let Some(video_id) = p.video_id.or(watch_id) {
        return Some(track_parsed(build_track(&p, video_id, ctx)));
    }
    match p.target? {
        Target::Browse { id, kind, .. } => match kind {
            BrowseKind::Album => Some(Parsed {
                item: MediaItem::Album(build_album(&p, id, ctx)),
                class: ItemClass::Album,
            }),
            BrowseKind::Artist | BrowseKind::Profile => {
                let class = if kind == BrowseKind::Artist {
                    ItemClass::Artist
                } else {
                    ItemClass::Profile
                };
                Some(Parsed {
                    item: MediaItem::Artist(build_artist(&p, id)),
                    class,
                })
            }
            BrowseKind::Playlist | BrowseKind::Podcast => {
                let pl = build_playlist(&p, playlist_id(id), ctx);
                let class = if kind == BrowseKind::Podcast {
                    ItemClass::Podcast
                } else if pl.id.as_str().starts_with("RDCLAK") {
                    ItemClass::FeaturedPlaylist
                } else {
                    ItemClass::Playlist
                };
                Some(Parsed {
                    item: MediaItem::Playlist(pl),
                    class,
                })
            }
            _ => None,
        },
        Target::WatchPlaylist { playlist_id } => {
            let pl = build_playlist(&p, PlaylistId::from_browse_id(playlist_id), ctx);
            Some(Parsed {
                item: MediaItem::Playlist(pl),
                class: ItemClass::Playlist,
            })
        }
        Target::Watch { .. } => None,
    }
}

/// `true` when group `gi` of column `ci` is the positional type label.
fn is_label_slot(ctx: ItemCtx, ci: usize, gi: usize, col: &[Vec<Run<'_>>]) -> bool {
    if ci != 0 || gi != 0 || !col.first().is_some_and(|g| is_unlinked(g)) {
        return false;
    }
    match ctx.label {
        LabelMode::None => false,
        LabelMode::Always => true,
        LabelMode::Auto => col.len() > 1,
    }
}

fn artist_ref(run: &Run<'_>) -> Option<ArtistRef> {
    match run.target()? {
        Target::Browse {
            id,
            kind: BrowseKind::Artist | BrowseKind::Profile,
            ..
        } => Some(ArtistRef {
            name: run.text.trim().to_owned(),
            id: Some(ArtistId::new(artist_id(id))),
        }),
        _ => None,
    }
}

fn album_ref(run: &Run<'_>) -> Option<AlbumRef> {
    match run.target()? {
        Target::Browse {
            id,
            kind: BrowseKind::Album,
            ..
        } => Some(AlbumRef {
            name: run.text.trim().to_owned(),
            id: Some(AlbumId::new(id)),
        }),
        _ => None,
    }
}

fn join_subtitle(parts: Vec<String>) -> Option<String> {
    (!parts.is_empty()).then(|| parts.join(" \u{2022} "))
}

fn build_track(p: &Parts<'_>, video_id: &str, ctx: ItemCtx) -> Track {
    let kind = p
        .video_type
        .map(TrackKind::from_music_video_type)
        .unwrap_or_default();
    let mut artists: Vec<ArtistRef> = Vec::new();
    let mut album: Option<AlbumRef> = None;
    let mut duration_ms = p.duration_ms;
    let mut subtitle: Vec<String> = Vec::new();
    // The first non-label group of the first column is the byline (artists).
    let mut byline_seen = false;

    for (ci, col) in p.columns.iter().enumerate() {
        for (gi, g) in col.iter().enumerate() {
            if is_label_slot(ctx, ci, gi, col) {
                continue;
            }
            let is_byline = ci == 0 && !byline_seen;
            if ci == 0 {
                byline_seen = true;
            }
            let linked_artists: Vec<ArtistRef> = g.iter().filter_map(artist_ref).collect();
            let linked_album = g.iter().find_map(album_ref);
            if !linked_artists.is_empty() || linked_album.is_some() {
                artists.extend(linked_artists);
                if album.is_none() {
                    album = linked_album;
                }
                continue;
            }
            let text = group_text(g);
            if text.is_empty() {
                continue;
            }
            if duration_ms.is_none()
                && let Some(d) = parse_duration_text(&text)
            {
                duration_ms = Some(d);
                continue;
            }
            if is_unlinked(g) {
                if ctx.album_column && ci == 1 && album.is_none() {
                    album = Some(AlbumRef {
                        name: text,
                        id: None,
                    });
                    continue;
                }
                if is_byline && artists.is_empty() && kind != TrackKind::Episode {
                    artists.push(ArtistRef {
                        name: text,
                        id: None,
                    });
                    continue;
                }
            }
            subtitle.push(text);
        }
    }

    Track {
        video_id: VideoId::new(video_id),
        title: p.title.clone(),
        artists,
        album,
        duration_ms,
        thumbnails: p.thumbnails.clone(),
        explicit: p.explicit,
        kind,
        like_status: p.like_status,
        set_video_id: p.set_video_id.clone(),
        available: p.available,
        subtitle: join_subtitle(subtitle),
    }
}

fn build_album(p: &Parts<'_>, id: &str, ctx: ItemCtx) -> AlbumSummary {
    let mut out = AlbumSummary {
        id: AlbumId::new(id),
        title: p.title.clone(),
        thumbnails: p.thumbnails.clone(),
        explicit: p.explicit,
        playlist_id: p.play_playlist_id.map(PlaylistId::from_browse_id),
        ..Default::default()
    };
    for (ci, col) in p.columns.iter().enumerate() {
        for (gi, g) in col.iter().enumerate() {
            let linked: Vec<ArtistRef> = g.iter().filter_map(artist_ref).collect();
            if !linked.is_empty() {
                out.artists.extend(linked);
                continue;
            }
            let text = group_text(g);
            if text.is_empty() || !is_unlinked(g) {
                continue;
            }
            if ci == 0 && gi == 0 && col.len() > 1 {
                if let Some(kind) = album_kind_label(&text) {
                    out.kind = kind;
                    continue;
                }
                if is_label_slot(ctx, ci, gi, col) {
                    continue;
                }
            }
            if out.year.is_none() && is_year(&text) {
                out.year = Some(text);
            } else if out.artists.is_empty() && ci == 0 && !is_label_slot(ctx, ci, gi, col) {
                out.artists.push(ArtistRef {
                    name: text,
                    id: None,
                });
            }
        }
    }
    out
}

fn build_artist(p: &Parts<'_>, id: &str) -> ArtistSummary {
    let subtitle = p
        .columns
        .first()
        .and_then(|col| col.last())
        .map(|g| group_text(g))
        .filter(|s| !s.is_empty());
    ArtistSummary {
        id: ArtistId::new(artist_id(id)),
        name: p.title.clone(),
        thumbnails: p.thumbnails.clone(),
        subtitle,
    }
}

fn build_playlist(p: &Parts<'_>, id: PlaylistId, ctx: ItemCtx) -> PlaylistSummary {
    let col: &[Vec<Run<'_>>] = p.columns.first().map(Vec::as_slice).unwrap_or_default();
    let label_skipped = is_label_slot(ctx, 0, 0, col);
    let rest = if label_skipped { &col[1..] } else { col };

    let mut author: Option<String> = None;
    let mut subtitle: Vec<String> = Vec::new();
    let linked_author = rest
        .iter()
        .position(|g| g.iter().any(|r| artist_ref(r).is_some()));
    for (gi, g) in rest.iter().enumerate() {
        let text = group_text(g);
        if text.is_empty() {
            continue;
        }
        let is_author = match linked_author {
            Some(pos) => gi == pos,
            None => gi == 0 && (rest.len() > 1 || label_skipped),
        };
        if is_author && author.is_none() {
            author = Some(text);
        } else {
            subtitle.push(text);
        }
    }
    PlaylistSummary {
        id,
        title: p.title.clone(),
        author,
        subtitle: join_subtitle(subtitle),
        track_count: None,
        thumbnails: p.thumbnails.clone(),
    }
}

// ---------------------------------------------------------------------------
// Regular YouTube (WEB client) renderers
// ---------------------------------------------------------------------------

/// `videoRenderer` → track of kind `Video`.
pub(crate) fn youtube_video(r: &Value) -> Option<Track> {
    let video_id = str_at(r, &["videoId"]).filter(|s| !s.is_empty())?;
    let title = text_at(r, &["title"])?;
    let byline = r
        .get("ownerText")
        .or_else(|| r.get("longBylineText"))
        .or_else(|| r.get("shortBylineText"));
    let artists = byline
        .map(|b| {
            runs(b)
                .iter()
                .filter(|run| !run.text.trim().is_empty())
                .map(|run| {
                    let id = match run.target() {
                        Some(Target::Browse { id, .. }) => Some(ArtistId::new(id)),
                        _ => None,
                    };
                    ArtistRef {
                        name: run.text.trim().to_owned(),
                        id,
                    }
                })
                .take(1)
                .collect()
        })
        .unwrap_or_default();
    let mut subtitle = Vec::new();
    if let Some(views) =
        text_at(r, &["shortViewCountText"]).or_else(|| text_at(r, &["viewCountText"]))
    {
        subtitle.push(views);
    }
    if let Some(published) = text_at(r, &["publishedTimeText"]) {
        subtitle.push(published);
    }
    Some(Track {
        video_id: VideoId::new(video_id),
        title,
        artists,
        duration_ms: text_at(r, &["lengthText"]).and_then(|t| parse_duration_text(&t)),
        thumbnails: r.get("thumbnail").map(thumbnails).unwrap_or_default(),
        kind: TrackKind::Video,
        available: true,
        subtitle: join_subtitle(subtitle),
        ..Default::default()
    })
}

/// `lockupViewModel` of content type video → track of kind `Video`.
pub(crate) fn lockup_video(r: &Value) -> Option<Track> {
    if str_at(r, &["contentType"]) != Some("LOCKUP_CONTENT_TYPE_VIDEO") {
        return None;
    }
    let video_id = str_at(r, &["contentId"]).filter(|s| !s.is_empty())?;
    let meta = get(r, &["metadata", "lockupMetadataViewModel"])?;
    let title = text_at(meta, &["title"])?;
    let mut artists = Vec::new();
    let mut subtitle = Vec::new();
    for row in arr(
        meta,
        &["metadata", "contentMetadataViewModel", "metadataRows"],
    ) {
        for part in arr(row, &["metadataParts"]) {
            let Some(text) = text_at(part, &["text"]) else {
                continue;
            };
            let channel = arr(part, &["text", "commandRuns"]).iter().find_map(|c| {
                match c.get("onTap").and_then(target) {
                    Some(Target::Browse { id, .. }) => Some(id),
                    _ => None,
                }
            });
            match channel {
                Some(id) if artists.is_empty() => artists.push(ArtistRef {
                    name: text,
                    id: Some(ArtistId::new(id)),
                }),
                _ => subtitle.push(text),
            }
        }
    }
    let image = r.get("contentImage");
    let thumbs = image
        .and_then(|i| {
            get(i, &["thumbnailViewModel", "image"]).or_else(|| {
                get(
                    i,
                    &[
                        "collectionThumbnailViewModel",
                        "primaryThumbnail",
                        "thumbnailViewModel",
                        "image",
                    ],
                )
            })
        })
        .map(thumbnails)
        .unwrap_or_default();
    let duration_ms = image
        .and_then(|i| crate::nav::find_key(i, "thumbnailBadgeViewModel", 10))
        .and_then(|b| str_at(b, &["text"]))
        .and_then(parse_duration_text);
    Some(Track {
        video_id: VideoId::new(video_id),
        title,
        artists,
        duration_ms,
        thumbnails: thumbs,
        kind: TrackKind::Video,
        available: true,
        subtitle: join_subtitle(subtitle),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn browse(id: &str, page: &str) -> Value {
        json!({"browseEndpoint": {"browseId": id, "browseEndpointContextSupportedConfigs": {"browseEndpointContextMusicConfig": {"pageType": page}}}})
    }

    fn mrli(cols: Vec<Value>, extra: Value) -> Value {
        let mut r = json!({"flexColumns": cols.into_iter().map(|t| json!({"musicResponsiveListItemFlexColumnRenderer": {"text": t}})).collect::<Vec<_>>()});
        if let (Some(o), Some(e)) = (r.as_object_mut(), extra.as_object()) {
            o.extend(e.clone());
        }
        json!({"musicResponsiveListItemRenderer": r})
    }

    #[test]
    fn labelled_song_skips_type_label_by_position() {
        let item = mrli(
            vec![
                json!({"runs": [{"text": "Da Funk", "navigationEndpoint": {"watchEndpoint": {"videoId": "d7woYjGWs6k", "watchEndpointMusicSupportedConfigs": {"watchEndpointMusicConfig": {"musicVideoType": "MUSIC_VIDEO_TYPE_ATV"}}}}}]}),
                json!({"runs": [{"text": "Titre"}, {"text": " • "}, {"text": "Daft Punk", "navigationEndpoint": browse("UCx", "MUSIC_PAGE_TYPE_ARTIST")}, {"text": " • "}, {"text": "5:28"}]}),
                json!({"runs": [{"text": "47 M lectures"}]}),
            ],
            json!({}),
        );
        let p = parse_item(&item, ItemCtx::LABELLED).unwrap();
        assert_eq!(p.class, ItemClass::Song);
        let MediaItem::Track(t) = p.item else {
            panic!("not a track")
        };
        assert_eq!(
            t.artists,
            vec![ArtistRef {
                name: "Daft Punk".into(),
                id: Some(ArtistId::new("UCx"))
            }]
        );
        assert_eq!(t.duration_ms, Some(328_000));
        assert_eq!(t.subtitle.as_deref(), Some("47 M lectures"));
    }

    #[test]
    fn greyed_playlist_item_with_unlinked_columns() {
        let item = mrli(
            vec![
                json!({"runs": [{"text": "Drive"}]}),
                json!({"runs": [{"text": "Daft Punk"}]}),
                json!({"runs": [{"text": "Soma"}]}),
            ],
            json!({
                "playlistItemData": {"videoId": "e0xO5KriwBw", "playlistSetVideoId": "S1"},
                "musicItemRendererDisplayPolicy": "MUSIC_ITEM_RENDERER_DISPLAY_POLICY_GREY_OUT",
                "fixedColumns": [{"musicResponsiveListItemFixedColumnRenderer": {"text": {"runs": [{"text": "7:21"}]}}}]
            }),
        );
        let MediaItem::Track(t) = parse_item(&item, ItemCtx::PLAYLIST).unwrap().item else {
            panic!()
        };
        assert!(!t.available);
        assert_eq!(t.set_video_id.as_deref(), Some("S1"));
        assert_eq!(t.artists[0].name, "Daft Punk");
        assert_eq!(
            t.album,
            Some(AlbumRef {
                name: "Soma".into(),
                id: None
            })
        );
        assert_eq!(t.duration_ms, Some(441_000));
    }

    #[test]
    fn two_row_single_and_playlist() {
        let single = json!({"musicTwoRowItemRenderer": {
            "title": {"runs": [{"text": "Human After All"}]},
            "subtitle": {"runs": [{"text": "Single"}, {"text": " • "}, {"text": "2005"}]},
            "navigationEndpoint": browse("MPREb_P7", "MUSIC_PAGE_TYPE_ALBUM"),
        }});
        let MediaItem::Album(a) = parse_item(&single, ItemCtx::PLAIN).unwrap().item else {
            panic!()
        };
        assert_eq!(
            (a.kind, a.year.as_deref()),
            (AlbumKind::Single, Some("2005"))
        );
        assert!(a.artists.is_empty());

        let pl = json!({"musicTwoRowItemRenderer": {
            "title": {"runs": [{"text": "Mix"}]},
            "subtitle": {"runs": [{"text": "Playlist"}, {"text": " • "}, {"text": "YouTube Music"}]},
            "navigationEndpoint": browse("VLRDCLAK5uy_abc", "MUSIC_PAGE_TYPE_PLAYLIST"),
        }});
        let p = parse_item(&pl, ItemCtx::PLAIN).unwrap();
        assert_eq!(p.class, ItemClass::FeaturedPlaylist);
        let MediaItem::Playlist(pl) = p.item else {
            panic!()
        };
        assert_eq!(pl.id.as_str(), "RDCLAK5uy_abc");
        assert_eq!(pl.author.as_deref(), Some("YouTube Music"));
    }

    #[test]
    fn unknown_renderers_are_skipped() {
        assert!(parse_item(&json!({"messageRenderer": {}}), ItemCtx::PLAIN).is_none());
        assert!(
            parse_item(
                &json!({"musicResponsiveListItemRenderer": {}}),
                ItemCtx::PLAIN
            )
            .is_none()
        );
        assert!(parse_item(&json!(null), ItemCtx::PLAIN).is_none());
        assert!(
            parse_item(
                &json!({"musicTwoRowItemRenderer": {"title": {"runs": [{"text": "x"}]}}}),
                ItemCtx::PLAIN
            )
            .is_none()
        );
    }
}
