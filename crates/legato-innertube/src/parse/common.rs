//! Low-level helpers shared by every parser: text runs, separators, navigation
//! endpoints, thumbnails, badges, continuation tokens and section-list lookup.
//!
//! Nothing here looks at localized label text: classification uses endpoint kinds,
//! `pageType`, `musicVideoType` and browse-id prefixes only.

use crate::nav::{get, str_at, text};
use legato_model::{AlbumKind, LikeStatus, PlaylistId, Thumbnail};
use serde_json::Value;

/// Upper bound on thumbnails kept per item (YouTube rarely sends more than 5).
const MAX_THUMBNAILS: usize = 8;

/// Empty slice used when an expected array is missing.
const EMPTY: &[Value] = &[];

/// Array at `path`, or an empty slice.
pub(crate) fn arr<'a>(v: &'a Value, path: &[&str]) -> &'a [Value] {
    get(v, path)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(EMPTY)
}

/// Trimmed, non-empty text of the text object at `path`.
pub(crate) fn text_at(v: &Value, path: &[&str]) -> Option<String> {
    get(v, path).and_then(text_of)
}

/// Trimmed, non-empty text of a text object (`runs`, `simpleText` or `content`).
pub(crate) fn text_of(v: &Value) -> Option<String> {
    let t = text(v)?;
    let t = t.trim();
    (!t.is_empty()).then(|| t.to_owned())
}

/// Non-empty owned string at `path`.
pub(crate) fn string_at(v: &Value, path: &[&str]) -> Option<String> {
    str_at(v, path).filter(|s| !s.is_empty()).map(str::to_owned)
}

// ---------------------------------------------------------------------------
// Runs and " • " groups
// ---------------------------------------------------------------------------

/// One text run with its optional navigation endpoint.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Run<'a> {
    pub text: &'a str,
    pub endpoint: Option<&'a Value>,
}

impl<'a> Run<'a> {
    pub fn target(&self) -> Option<Target<'a>> {
        self.endpoint.and_then(target)
    }
}

/// Runs of a text object (`simpleText` becomes a single run).
pub(crate) fn runs(v: &Value) -> Vec<Run<'_>> {
    if let Some(s) = v.get("simpleText").and_then(Value::as_str) {
        return vec![Run {
            text: s,
            endpoint: None,
        }];
    }
    arr(v, &["runs"])
        .iter()
        .filter_map(|r| {
            let text = r.get("text")?.as_str()?;
            Some(Run {
                text,
                endpoint: r.get("navigationEndpoint"),
            })
        })
        .collect()
}

/// A run that only separates groups (` • `).
fn is_separator(run: &Run<'_>) -> bool {
    run.endpoint.is_none() && run.text.trim() == "\u{2022}"
}

/// Splits runs into groups separated by ` • ` runs. Groups made of whitespace only
/// are dropped.
pub(crate) fn groups<'a>(runs: &[Run<'a>]) -> Vec<Vec<Run<'a>>> {
    let mut out = Vec::new();
    let mut cur: Vec<Run<'a>> = Vec::new();
    for run in runs {
        if is_separator(run) {
            push_group(&mut out, std::mem::take(&mut cur));
        } else {
            cur.push(*run);
        }
    }
    push_group(&mut out, cur);
    out
}

fn push_group<'a>(out: &mut Vec<Vec<Run<'a>>>, group: Vec<Run<'a>>) {
    if group
        .iter()
        .any(|r| r.endpoint.is_some() || !r.text.trim().is_empty())
    {
        out.push(group);
    }
}

/// Concatenated, trimmed text of a group.
pub(crate) fn group_text(group: &[Run<'_>]) -> String {
    let mut s = String::new();
    for r in group {
        s.push_str(r.text);
    }
    s.trim().to_owned()
}

/// `true` when no run of the group carries a navigation endpoint.
pub(crate) fn is_unlinked(group: &[Run<'_>]) -> bool {
    group.iter().all(|r| r.target().is_none())
}

// ---------------------------------------------------------------------------
// Navigation endpoints
// ---------------------------------------------------------------------------

/// What a browse endpoint points to, from `pageType` or the browse-id prefix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BrowseKind {
    Album,
    Artist,
    /// User channel (non-artist profile).
    Profile,
    Playlist,
    Podcast,
    Episode,
    Lyrics,
    Related,
    Discography,
    Other,
}

/// Decoded navigation endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Target<'a> {
    Watch {
        video_id: &'a str,
        playlist_id: Option<&'a str>,
        video_type: Option<&'a str>,
    },
    WatchPlaylist {
        playlist_id: &'a str,
    },
    Browse {
        id: &'a str,
        kind: BrowseKind,
        params: Option<&'a str>,
    },
}

/// Decodes a navigation endpoint / command (also unwraps view-model `innertubeCommand`
/// and `onTap` wrappers).
pub(crate) fn target(ep: &Value) -> Option<Target<'_>> {
    if let Some(w) = ep.get("watchEndpoint") {
        let video_id = w.get("videoId")?.as_str().filter(|s| !s.is_empty())?;
        return Some(Target::Watch {
            video_id,
            playlist_id: str_at(w, &["playlistId"]),
            video_type: watch_video_type(w),
        });
    }
    if let Some(w) = ep.get("watchPlaylistEndpoint") {
        let playlist_id = w.get("playlistId")?.as_str().filter(|s| !s.is_empty())?;
        return Some(Target::WatchPlaylist { playlist_id });
    }
    if let Some(b) = ep.get("browseEndpoint") {
        let id = b.get("browseId")?.as_str().filter(|s| !s.is_empty())?;
        let page_type = str_at(
            b,
            &[
                "browseEndpointContextSupportedConfigs",
                "browseEndpointContextMusicConfig",
                "pageType",
            ],
        );
        return Some(Target::Browse {
            id,
            kind: browse_kind(id, page_type),
            params: str_at(b, &["params"]),
        });
    }
    for wrapper in ["innertubeCommand", "onTap", "command"] {
        if let Some(inner) = ep.get(wrapper) {
            return target(inner);
        }
    }
    None
}

/// `musicVideoType` of a `watchEndpoint`.
pub(crate) fn watch_video_type(watch: &Value) -> Option<&str> {
    str_at(
        watch,
        &[
            "watchEndpointMusicSupportedConfigs",
            "watchEndpointMusicConfig",
            "musicVideoType",
        ],
    )
}

/// Classifies a browse id by `pageType`, falling back to well-known id prefixes.
pub(crate) fn browse_kind(id: &str, page_type: Option<&str>) -> BrowseKind {
    match page_type.unwrap_or_default() {
        "MUSIC_PAGE_TYPE_ALBUM" | "MUSIC_PAGE_TYPE_AUDIOBOOK" => return BrowseKind::Album,
        "MUSIC_PAGE_TYPE_ARTIST" | "MUSIC_PAGE_TYPE_LIBRARY_ARTIST" => return BrowseKind::Artist,
        "MUSIC_PAGE_TYPE_USER_CHANNEL" => return BrowseKind::Profile,
        "MUSIC_PAGE_TYPE_PLAYLIST" => return BrowseKind::Playlist,
        "MUSIC_PAGE_TYPE_PODCAST_SHOW_DETAIL_PAGE" => return BrowseKind::Podcast,
        "MUSIC_PAGE_TYPE_NON_MUSIC_AUDIO_TRACK_PAGE" => return BrowseKind::Episode,
        "MUSIC_PAGE_TYPE_TRACK_LYRICS" => return BrowseKind::Lyrics,
        "MUSIC_PAGE_TYPE_TRACK_RELATED" => return BrowseKind::Related,
        "MUSIC_PAGE_TYPE_ARTIST_DISCOGRAPHY" => return BrowseKind::Discography,
        _ => {}
    }
    const PREFIXES: [(&str, BrowseKind); 10] = [
        ("MPREb_", BrowseKind::Album),
        ("MPLAUC", BrowseKind::Artist),
        ("MPADUC", BrowseKind::Discography),
        ("MPSP", BrowseKind::Podcast),
        ("MPED", BrowseKind::Episode),
        ("MPLYt", BrowseKind::Lyrics),
        ("MPTRt", BrowseKind::Related),
        ("VL", BrowseKind::Playlist),
        ("UC", BrowseKind::Artist),
        ("FE", BrowseKind::Other),
    ];
    PREFIXES
        .iter()
        .find(|(p, _)| id.starts_with(p))
        .map(|(_, k)| *k)
        .unwrap_or(BrowseKind::Other)
}

/// Artist channel id from an artist browse id (library pages prefix it with `MPLA`).
pub(crate) fn artist_id(browse_id: &str) -> &str {
    browse_id
        .strip_prefix("MPLA")
        .filter(|s| s.starts_with("UC"))
        .unwrap_or(browse_id)
}

/// Playlist id from a playlist (`VL…`) or podcast (`MPSP…`) browse id.
pub(crate) fn playlist_id(browse_id: &str) -> PlaylistId {
    let id = browse_id.strip_prefix("MPSP").unwrap_or(browse_id);
    PlaylistId::from_browse_id(id)
}

// ---------------------------------------------------------------------------
// Thumbnails, badges, menus
// ---------------------------------------------------------------------------

/// Thumbnails of any of the usual shapes: `{musicThumbnailRenderer:{thumbnail:{thumbnails}}}`,
/// `{thumbnail:{thumbnails}}`, `{thumbnails}`, view-model `{sources}` / `{image:{sources}}`.
pub(crate) fn thumbnails(v: &Value) -> Vec<Thumbnail> {
    let list = [
        &["musicThumbnailRenderer", "thumbnail", "thumbnails"][..],
        &["thumbnail", "thumbnails"][..],
        &["thumbnails"][..],
        &["sources"][..],
        &["image", "sources"][..],
        &["croppedSquareThumbnailRenderer", "thumbnail", "thumbnails"][..],
    ]
    .iter()
    .find_map(|p| get(v, p).and_then(Value::as_array));
    let Some(list) = list else { return Vec::new() };
    list.iter()
        .filter_map(|t| {
            let url = t.get("url")?.as_str().filter(|u| !u.is_empty())?;
            let dim = |k: &str| {
                t.get(k)
                    .and_then(Value::as_u64)
                    .and_then(|n| u32::try_from(n).ok())
                    .unwrap_or(0)
            };
            let url = if url.starts_with("//") {
                format!("https:{url}")
            } else {
                url.to_owned()
            };
            Some(Thumbnail {
                url,
                width: dim("width"),
                height: dim("height"),
            })
        })
        .take(MAX_THUMBNAILS)
        .collect()
}

/// `true` if `badges` / `subtitleBadges` (or `subtitleBadge`) contain the explicit badge.
pub(crate) fn has_explicit_badge(v: &Value) -> bool {
    ["badges", "subtitleBadges", "subtitleBadge"]
        .iter()
        .any(|k| {
            arr(v, &[k]).iter().any(|b| {
                str_at(b, &["musicInlineBadgeRenderer", "icon", "iconType"])
                    == Some("MUSIC_EXPLICIT_BADGE")
            })
        })
}

/// `likeStatus` of the like button in an item menu.
pub(crate) fn menu_like_status(v: &Value) -> Option<LikeStatus> {
    arr(v, &["menu", "menuRenderer", "topLevelButtons"])
        .iter()
        .find_map(|b| str_at(b, &["likeButtonRenderer", "likeStatus"]))
        .and_then(LikeStatus::from_innertube)
}

// ---------------------------------------------------------------------------
// Continuations
// ---------------------------------------------------------------------------

/// Token of `continuations[0].nextContinuationData` / `nextRadioContinuationData`.
pub(crate) fn next_continuation(v: &Value) -> Option<String> {
    arr(v, &["continuations"]).iter().find_map(|c| {
        ["nextContinuationData", "nextRadioContinuationData"]
            .iter()
            .find_map(|k| string_at(c, &[k, "continuation"]))
    })
}

/// Token of a `continuationItemRenderer` item (endpoint or button command form).
pub(crate) fn continuation_item_token(item: &Value) -> Option<String> {
    let r = item.get("continuationItemRenderer")?;
    string_at(r, &["continuationEndpoint", "continuationCommand", "token"]).or_else(|| {
        string_at(
            r,
            &[
                "button",
                "buttonRenderer",
                "command",
                "continuationCommand",
                "token",
            ],
        )
    })
}

/// Continuation token of a shelf: `continuations[]` or a trailing `continuationItemRenderer`.
pub(crate) fn shelf_continuation(shelf: &Value, items: &[Value]) -> Option<String> {
    next_continuation(shelf).or_else(|| items.iter().rev().find_map(continuation_item_token))
}

/// Items appended by `onResponseReceivedActions` / `onResponseReceivedCommands`
/// (`appendContinuationItemsAction` / `reloadContinuationItemsCommand`).
pub(crate) fn appended_items(v: &Value) -> Option<Vec<&Value>> {
    let mut found = false;
    let mut out = Vec::new();
    for key in [
        "onResponseReceivedActions",
        "onResponseReceivedCommands",
        "onResponseReceivedEndpoints",
    ] {
        for action in arr(v, &[key]) {
            for kind in [
                "appendContinuationItemsAction",
                "reloadContinuationItemsCommand",
            ] {
                if let Some(items) =
                    get(action, &[kind, "continuationItems"]).and_then(Value::as_array)
                {
                    found = true;
                    out.extend(items.iter());
                }
            }
        }
    }
    found.then_some(out)
}

// ---------------------------------------------------------------------------
// Section lists
// ---------------------------------------------------------------------------

/// Every section-list `contents[]` entry of a browse/search response, in page order:
/// single/two-column browse tabs, the two-column `secondaryContents`, tabbed search
/// results, a bare `sectionListRenderer` and `sectionListContinuation`.
pub(crate) fn sections(v: &Value) -> Vec<&Value> {
    const PATHS: [&[&str]; 6] = [
        &[
            "contents",
            "singleColumnBrowseResultsRenderer",
            "tabs",
            "0",
            "tabRenderer",
            "content",
            "sectionListRenderer",
        ],
        &[
            "contents",
            "twoColumnBrowseResultsRenderer",
            "tabs",
            "0",
            "tabRenderer",
            "content",
            "sectionListRenderer",
        ],
        &[
            "contents",
            "twoColumnBrowseResultsRenderer",
            "secondaryContents",
            "sectionListRenderer",
        ],
        &[
            "contents",
            "tabbedSearchResultsRenderer",
            "tabs",
            "0",
            "tabRenderer",
            "content",
            "sectionListRenderer",
        ],
        &["contents", "sectionListRenderer"],
        &["continuationContents", "sectionListContinuation"],
    ];
    PATHS
        .iter()
        .filter_map(|p| get(v, p))
        .flat_map(|sl| arr(sl, &["contents"]).iter())
        .collect()
}

/// The section-list renderers themselves (for their own `continuations`).
pub(crate) fn section_lists(v: &Value) -> Vec<&Value> {
    const PATHS: [&[&str]; 4] = [
        &[
            "contents",
            "singleColumnBrowseResultsRenderer",
            "tabs",
            "0",
            "tabRenderer",
            "content",
            "sectionListRenderer",
        ],
        &[
            "contents",
            "twoColumnBrowseResultsRenderer",
            "secondaryContents",
            "sectionListRenderer",
        ],
        &["contents", "sectionListRenderer"],
        &["continuationContents", "sectionListContinuation"],
    ];
    PATHS.iter().filter_map(|p| get(v, p)).collect()
}

/// `true` if the response has any of the top-level payload keys parsers look at.
pub(crate) fn has_payload(v: &Value) -> bool {
    [
        "contents",
        "continuationContents",
        "onResponseReceivedActions",
        "onResponseReceivedCommands",
        "header",
    ]
    .iter()
    .any(|k| v.get(k).is_some())
}

// ---------------------------------------------------------------------------
// Locale-independent text heuristics
// ---------------------------------------------------------------------------

/// `true` for a 4-digit year ("2013").
pub(crate) fn is_year(s: &str) -> bool {
    s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit())
}

/// Leading integer of a count text, ignoring digit-group separators:
/// "1,234 songs" → 1234, "143 tracks" → 143. `None` if the text starts with a letter.
pub(crate) fn leading_number(s: &str) -> Option<u32> {
    let mut digits = String::new();
    for c in s.trim().chars() {
        if c.is_ascii_digit() {
            digits.push(c);
        } else if !digits.is_empty() && matches!(c, ',' | '.' | '\u{a0}' | '\u{202f}' | '\'') {
            continue;
        } else {
            break;
        }
    }
    digits.parse().ok()
}

/// Album kind from the type label of an album subtitle. Only the language-neutral
/// spellings ("Album", "Single", "EP") are recognized; anything else is `None`.
pub(crate) fn album_kind_label(s: &str) -> Option<AlbumKind> {
    match s.trim().to_ascii_lowercase().as_str() {
        "album" => Some(AlbumKind::Album),
        "single" => Some(AlbumKind::Single),
        "ep" => Some(AlbumKind::Ep),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn grouping_and_targets() {
        let v = json!({"runs": [
            {"text": "Song"}, {"text": " • "},
            {"text": "Daft Punk", "navigationEndpoint": {"browseEndpoint": {"browseId": "UCx"}}},
            {"text": " & "}, {"text": "B", "navigationEndpoint": {"browseEndpoint": {"browseId": "MPREb_1"}}},
            {"text": " • "}, {"text": " "}, {"text": " • "}, {"text": "3:45"}
        ]});
        let r = runs(&v);
        let g = groups(&r);
        assert_eq!(g.len(), 3);
        assert_eq!(group_text(&g[0]), "Song");
        assert!(is_unlinked(&g[0]));
        assert!(!is_unlinked(&g[1]));
        assert_eq!(group_text(&g[1]), "Daft Punk & B");
        assert!(matches!(
            g[1][0].target(),
            Some(Target::Browse {
                kind: BrowseKind::Artist,
                ..
            })
        ));
        assert!(matches!(
            g[1][2].target(),
            Some(Target::Browse {
                kind: BrowseKind::Album,
                ..
            })
        ));
    }

    #[test]
    fn browse_kinds() {
        assert_eq!(
            browse_kind("UCx", Some("MUSIC_PAGE_TYPE_USER_CHANNEL")),
            BrowseKind::Profile
        );
        assert_eq!(browse_kind("UCx", None), BrowseKind::Artist);
        assert_eq!(browse_kind("VLPL1", None), BrowseKind::Playlist);
        assert_eq!(browse_kind("MPSPPL1", None), BrowseKind::Podcast);
        assert_eq!(artist_id("MPLAUCabc"), "UCabc");
        assert_eq!(playlist_id("MPSPPL1").as_str(), "PL1");
        assert_eq!(playlist_id("VLOLAK5uy_x").as_str(), "OLAK5uy_x");
    }

    #[test]
    fn heuristics() {
        assert!(is_year("2013"));
        assert!(!is_year("13 songs"));
        assert_eq!(leading_number("1,234 songs"), Some(1234));
        assert_eq!(leading_number("143 tracks"), Some(143));
        assert_eq!(leading_number("songs"), None);
        assert_eq!(album_kind_label(" EP "), Some(AlbumKind::Ep));
        assert_eq!(album_kind_label("Titre"), None);
    }

    #[test]
    fn thumbnail_shapes() {
        let v = json!({"musicThumbnailRenderer": {"thumbnail": {"thumbnails": [
            {"url": "//a", "width": 60, "height": 60}, {"url": ""}, {"width": 1}
        ]}}});
        let t = thumbnails(&v);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].url, "https://a");
        assert!(thumbnails(&json!({"sources": [{"url": "u"}]}))[0].width == 0);
        assert!(thumbnails(&json!(null)).is_empty());
    }
}
