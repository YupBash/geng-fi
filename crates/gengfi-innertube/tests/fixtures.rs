//! Parser tests against the recorded (sanitized) InnerTube fixtures, plus synthetic
//! signed-in responses assembled from real item fragments of the public fixtures.

use gengfi_innertube::parse;
use gengfi_model::*;
use serde_json::{Value, json};

const FIXTURES: [&str; 21] = [
    "album",
    "artist",
    "artist_albums",
    "home",
    "home_continuation",
    "lyrics",
    "next",
    "next_continuation",
    "playlist",
    "playlist_continuation",
    "search_albums",
    "search_all",
    "search_all_fr",
    "search_artists",
    "search_playlists",
    "search_songs",
    "search_songs_continuation",
    "search_videos",
    "suggestions",
    "user_channel",
    "yt_search",
];

fn load(name: &str) -> Value {
    let path = format!("{}/tests/fixtures/{name}.json", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn search(name: &str, filter: SearchFilter) -> SearchResults {
    parse::search(&load(name), "daft punk", filter).unwrap()
}

fn tracks_of(items: &[MediaItem]) -> Vec<&Track> {
    items
        .iter()
        .filter_map(|i| {
            if let MediaItem::Track(t) = i {
                Some(t)
            } else {
                None
            }
        })
        .collect()
}

fn section(r: &SearchResults, kind: SearchFilter) -> &SearchSection {
    r.sections
        .iter()
        .find(|s| s.kind == Some(kind))
        .unwrap_or_else(|| panic!("no {kind:?} section"))
}

fn assert_track_ok(t: &Track) {
    assert!(t.video_id.looks_valid(), "bad video id {:?}", t.video_id);
    assert!(!t.title.is_empty(), "empty title for {}", t.video_id);
    for a in &t.artists {
        assert!(!a.name.is_empty());
        if let Some(id) = &a.id {
            assert!(id.as_str().starts_with("UC"), "artist id {id}");
        }
    }
    if let Some(album) = &t.album
        && let Some(id) = &album.id
    {
        assert!(id.as_str().starts_with("MPREb_"), "album id {id}");
    }
}

fn single_section(r: &SearchResults, kind: SearchFilter) -> &SearchSection {
    assert_eq!(
        r.sections.len(),
        1,
        "{:?}",
        r.sections.iter().map(|s| &s.title).collect::<Vec<_>>()
    );
    let s = &r.sections[0];
    assert_eq!(s.kind, Some(kind));
    s
}

// ---------------------------------------------------------------------------
// Search
// ---------------------------------------------------------------------------

#[test]
fn search_all_has_top_result_and_typed_sections() {
    let r = search("search_all", SearchFilter::All);
    assert_eq!(r.query, "daft punk");
    assert!(r.continuation.is_none());
    let Some(MediaItem::Artist(top)) = &r.top_result else {
        panic!("top result should be the artist")
    };
    assert_eq!(top.name, "Daft Punk");
    assert!(top.id.as_str().starts_with("UC"));
    assert!(!top.thumbnails.is_empty());

    for kind in [
        SearchFilter::Songs,
        SearchFilter::Videos,
        SearchFilter::Albums,
        SearchFilter::Artists,
        SearchFilter::CommunityPlaylists,
        SearchFilter::FeaturedPlaylists,
        SearchFilter::Episodes,
        SearchFilter::Profiles,
        SearchFilter::Podcasts,
    ] {
        assert!(!section(&r, kind).items.is_empty(), "{kind:?}");
    }
    assert!(r.item_count() >= 30);

    let songs = tracks_of(&section(&r, SearchFilter::Songs).items);
    for t in &songs {
        assert_track_ok(t);
        assert_eq!(t.kind, TrackKind::Song);
        assert!(
            t.artists.iter().any(|a| a.id.is_some()),
            "{} has no linked artist",
            t.title
        );
        assert!(
            t.artists.iter().all(|a| a.name != "Song"),
            "type label leaked into artists"
        );
    }
    for t in tracks_of(&section(&r, SearchFilter::Videos).items) {
        assert_track_ok(t);
        assert!(matches!(t.kind, TrackKind::MusicVideo | TrackKind::Video));
    }
    for t in tracks_of(&section(&r, SearchFilter::Episodes).items) {
        assert_eq!(t.kind, TrackKind::Episode);
    }
    for item in &section(&r, SearchFilter::Albums).items {
        let MediaItem::Album(a) = item else {
            panic!("album section holds {item:?}")
        };
        assert!(a.id.as_str().starts_with("MPREb_"));
        assert!(a.year.as_deref().is_some_and(|y| y.len() == 4));
        assert!(
            a.playlist_id
                .as_ref()
                .is_some_and(|p| p.as_str().starts_with("OLAK5uy_"))
        );
        assert_eq!(a.artists[0].name, "Daft Punk");
    }
    for item in &section(&r, SearchFilter::FeaturedPlaylists).items {
        let MediaItem::Playlist(p) = item else {
            panic!()
        };
        assert!(p.id.as_str().starts_with("RDCLAK5uy_"));
        assert_eq!(p.author.as_deref(), Some("YouTube Music"));
    }
    // The top-result card lists the artist's songs (with durations and the artist filled in).
    let card = r
        .sections
        .iter()
        .find(|s| s.kind.is_none())
        .expect("card section");
    for t in tracks_of(&card.items) {
        assert!(t.duration_ms.is_some());
        assert_eq!(t.artists[0].id.as_ref(), Some(&top.id));
    }
}

#[test]
fn search_all_fr_parses_to_the_same_structure() {
    let en = search("search_all", SearchFilter::All);
    let fr = search("search_all_fr", SearchFilter::All);
    let mut kinds_en: Vec<_> = en.sections.iter().map(|s| s.kind).collect();
    let mut kinds_fr: Vec<_> = fr.sections.iter().map(|s| s.kind).collect();
    kinds_en.sort_by_key(|k| format!("{k:?}"));
    kinds_fr.sort_by_key(|k| format!("{k:?}"));
    assert_eq!(kinds_en, kinds_fr);
    match (&en.top_result, &fr.top_result) {
        (Some(MediaItem::Artist(a)), Some(MediaItem::Artist(b))) => assert_eq!(a.id, b.id),
        other => panic!("top results differ: {other:?}"),
    }
    for t in tracks_of(&section(&fr, SearchFilter::Songs).items) {
        assert_track_ok(t);
        assert!(
            t.artists.iter().all(|a| a.name != "Titre"),
            "French type label leaked"
        );
        assert!(t.artists.iter().any(|a| a.id.is_some()));
    }
    for item in &section(&fr, SearchFilter::Albums).items {
        let MediaItem::Album(a) = item else { panic!() };
        assert_eq!(a.kind, AlbumKind::Album);
        assert!(a.year.is_some());
    }
}

#[test]
fn search_songs_first_page_and_continuation() {
    for name in ["search_songs", "search_songs_continuation"] {
        let r = search(name, SearchFilter::Songs);
        let s = single_section(&r, SearchFilter::Songs);
        assert_eq!(s.items.len(), 20, "{name}");
        for t in tracks_of(&s.items) {
            assert_track_ok(t);
            assert!(t.duration_ms.is_some(), "{}", t.title);
            assert!(
                t.album.as_ref().is_some_and(|a| a.id.is_some()),
                "{}",
                t.title
            );
            assert!(!t.artists.is_empty());
            assert!(!t.thumbnails.is_empty());
        }
        assert!(
            r.continuation.as_deref().is_some_and(|c| c.len() > 20),
            "{name}"
        );
    }
    let r = search("search_songs", SearchFilter::Songs);
    let first = tracks_of(&r.sections[0].items)[0];
    assert_eq!(first.artists.len(), 2);
    assert_eq!(first.kind, TrackKind::Song);
}

#[test]
fn search_videos() {
    let r = search("search_videos", SearchFilter::Videos);
    let s = single_section(&r, SearchFilter::Videos);
    assert_eq!(s.items.len(), 20);
    for t in tracks_of(&s.items) {
        assert_track_ok(t);
        assert!(t.duration_ms.is_some());
        assert!(matches!(t.kind, TrackKind::MusicVideo | TrackKind::Video));
        assert!(t.subtitle.is_some(), "view count kept as subtitle");
    }
    assert!(r.continuation.is_some());
}

#[test]
fn search_albums() {
    let r = search("search_albums", SearchFilter::Albums);
    let s = single_section(&r, SearchFilter::Albums);
    assert_eq!(s.items.len(), 20);
    for item in &s.items {
        let MediaItem::Album(a) = item else {
            panic!("{item:?}")
        };
        assert!(a.id.as_str().starts_with("MPREb_"));
        assert!(!a.title.is_empty());
        assert!(!a.artists.is_empty());
        assert!(a.year.is_some(), "{}", a.title);
        assert!(a.artists.iter().all(|x| x.name != "Album"));
    }
    assert!(
        s.items
            .iter()
            .any(|i| matches!(i, MediaItem::Album(a) if a.explicit))
    );
    assert!(r.continuation.is_some());
}

#[test]
fn search_artists() {
    let r = search("search_artists", SearchFilter::Artists);
    let s = single_section(&r, SearchFilter::Artists);
    assert!(s.items.len() >= 10);
    for item in &s.items {
        let MediaItem::Artist(a) = item else {
            panic!("{item:?}")
        };
        assert!(a.id.as_str().starts_with("UC"));
        assert!(!a.name.is_empty());
        assert!(a.subtitle.is_some());
    }
}

#[test]
fn search_playlists() {
    let r = search("search_playlists", SearchFilter::CommunityPlaylists);
    let s = single_section(&r, SearchFilter::CommunityPlaylists);
    assert_eq!(s.items.len(), 20);
    for item in &s.items {
        let MediaItem::Playlist(p) = item else {
            panic!("{item:?}")
        };
        assert!(!p.id.as_str().starts_with("VL") && !p.id.is_empty());
        assert!(!p.title.is_empty());
        assert!(p.author.is_some());
    }
    assert!(r.continuation.is_some());
}

#[test]
fn youtube_search_videos() {
    let r = parse::youtube_search(&load("yt_search"), "daft punk").unwrap();
    assert_eq!(r.filter, SearchFilter::YoutubeVideos);
    let s = single_section(&r, SearchFilter::YoutubeVideos);
    assert!(s.items.len() >= 15);
    let tracks = tracks_of(&s.items);
    for t in &tracks {
        assert_track_ok(t);
        assert_eq!(t.kind, TrackKind::Video);
        assert!(!t.thumbnails.is_empty());
    }
    assert!(tracks.iter().filter(|t| t.duration_ms.is_some()).count() >= tracks.len() - 1);
    assert!(
        tracks.iter().any(|t| t.duration_ms > Some(3_600_000)),
        "full concert parsed as h:mm:ss"
    );
    assert!(r.continuation.is_some());
    // Same through the generic search entry point.
    assert_eq!(
        parse::search(&load("yt_search"), "daft punk", SearchFilter::YoutubeVideos).unwrap(),
        r
    );
}

#[test]
fn suggestions_text_and_rich_items() {
    let s = parse::suggestions(&load("suggestions")).unwrap();
    let plain: Vec<_> = s.iter().filter(|x| x.item.is_none()).collect();
    let rich: Vec<_> = s.iter().filter(|x| x.item.is_some()).collect();
    assert!(plain.len() >= 5);
    assert!(
        plain
            .iter()
            .all(|x| x.text.starts_with("daft punk") && !x.from_history)
    );
    assert!(rich.len() >= 4);
    assert!(
        rich.iter().any(
            |x| matches!(&x.item, Some(MediaItem::Artist(a)) if a.id.as_str().starts_with("UC"))
        )
    );
    for x in rich {
        if let Some(MediaItem::Track(t)) = &x.item {
            assert_track_ok(t);
            assert!(t.artists.iter().any(|a| a.name == "Daft Punk"));
            assert_eq!(x.text, t.title);
        }
    }
}

// ---------------------------------------------------------------------------
// Browse pages
// ---------------------------------------------------------------------------

#[test]
fn album_page() {
    let id = AlbumId::new("MPREb_K8qWMWVqXGi");
    let a = parse::album(&load("album"), &id).unwrap();
    assert_eq!(a.summary.id, id);
    assert_eq!(a.summary.title, "Random Access Memories");
    assert_eq!(a.summary.year.as_deref(), Some("2013"));
    assert_eq!(a.summary.kind, AlbumKind::Album);
    assert_eq!(a.summary.artists[0].name, "Daft Punk");
    assert!(
        a.summary.artists[0]
            .id
            .as_ref()
            .is_some_and(|i| i.as_str().starts_with("UC"))
    );
    assert!(
        a.summary
            .playlist_id
            .as_ref()
            .is_some_and(|p| p.as_str().starts_with("OLAK5uy_"))
    );
    assert!(a.summary.thumbnails.len() >= 3);
    assert!(a.description.as_deref().is_some_and(|d| d.len() > 100));
    assert_eq!(a.track_count, Some(13));
    assert!(a.duration_text.is_some());
    assert_eq!(a.tracks.len(), 13);
    for t in &a.tracks {
        assert_track_ok(t);
        assert!(t.duration_ms.is_some());
        assert!(t.set_video_id.is_some());
        assert_eq!(t.album.as_ref().and_then(|x| x.id.as_ref()), Some(&id));
        assert!(!t.artists.is_empty());
        assert!(!t.thumbnails.is_empty(), "album art propagated");
        assert_eq!(t.like_status, Some(LikeStatus::Indifferent));
    }
}

#[test]
fn artist_page() {
    let id = ArtistId::new("UCRr1xG_2WIDs18a6cIiCxeA");
    let a = parse::artist(&load("artist"), &id).unwrap();
    assert_eq!(a.summary.name, "Daft Punk");
    assert_eq!(a.summary.id, id);
    assert!(a.summary.subtitle.is_some());
    assert!(!a.summary.thumbnails.is_empty());
    assert!(a.description.as_deref().is_some_and(|d| d.len() > 100));
    assert_eq!(a.top_songs.len(), 5);
    a.top_songs.iter().for_each(assert_track_ok);
    assert!(
        a.songs_playlist_id
            .as_ref()
            .is_some_and(|p| p.as_str().starts_with("OLAK5uy_"))
    );
    assert!(a.albums.len() >= 5);
    assert!(a.singles.len() >= 5);
    assert!(
        a.albums
            .iter()
            .all(|x| x.id.as_str().starts_with("MPREb_") && x.year.is_some())
    );
    assert!(a.singles.iter().all(|x| x.kind != AlbumKind::Album));
    assert!(
        a.albums
            .iter()
            .all(|x| x.artists.first().and_then(|r| r.id.as_ref()) == Some(&id))
    );
    assert!(!a.videos.is_empty());
    a.videos.iter().for_each(assert_track_ok);
    assert!(a.related.len() >= 5);
    assert!(
        a.related
            .iter()
            .all(|r| r.id.as_str().starts_with("UC") && r.id != id)
    );
    assert!(
        a.radio_playlist_id
            .as_ref()
            .is_some_and(|p| p.as_str().starts_with("RD"))
    );
    assert!(
        a.shuffle_playlist_id
            .as_ref()
            .is_some_and(|p| p.as_str().starts_with("RD"))
    );
    assert_ne!(a.radio_playlist_id, a.shuffle_playlist_id);
}

#[test]
fn artist_discography_grid() {
    let a = parse::artist(
        &load("artist_albums"),
        &ArtistId::new("MPADUCRr1xG_2WIDs18a6cIiCxeA"),
    )
    .unwrap();
    assert_eq!(a.summary.name, "Daft Punk");
    assert_eq!(a.albums.len(), 11);
    assert!(
        a.albums
            .iter()
            .all(|x| x.id.as_str().starts_with("MPREb_") && x.year.is_some())
    );
    assert_eq!(
        a.albums[0].artists[0].id.as_ref().map(ArtistId::as_str),
        Some("UCRr1xG_2WIDs18a6cIiCxeA")
    );
}

#[test]
fn user_channel_page() {
    let a = parse::artist(
        &load("user_channel"),
        &ArtistId::new("UCF4_HJNY5D0vAA2ju_gWc8w"),
    )
    .unwrap();
    assert_eq!(a.summary.name, "GotWub");
    assert!(!a.summary.thumbnails.is_empty());
    assert_eq!(a.videos.len(), 10);
    for t in &a.videos {
        assert_track_ok(t);
        assert_eq!(t.kind, TrackKind::Video);
    }
}

#[test]
fn playlist_first_page() {
    let id = PlaylistId::new("PL-hvaaoSDXQKUScT-amoPP3cqzEQ607m_");
    let p = parse::playlist(&load("playlist"), &id).unwrap();
    assert_eq!(p.id, id);
    assert!(!p.title.is_empty());
    assert!(p.description.is_some());
    assert_eq!(p.author.as_ref().map(|a| a.name.as_str()), Some("GotWub"));
    assert!(p.author.as_ref().and_then(|a| a.id.as_ref()).is_some());
    assert_eq!(p.track_count, Some(143));
    assert!(p.duration_text.is_some());
    assert!(!p.thumbnails.is_empty());
    assert!(!p.editable);
    assert_eq!(p.tracks.len(), 100);
    for t in &p.tracks {
        assert_track_ok(t);
        assert!(t.set_video_id.is_some());
        assert!(t.duration_ms.is_some());
    }
    assert_eq!(
        p.tracks.iter().filter(|t| !t.available).count(),
        1,
        "one greyed-out item"
    );
    assert!(p.tracks.iter().filter(|t| t.album.is_some()).count() > 50);
    assert!(p.continuation.as_deref().is_some_and(|c| c.len() > 20));
}

#[test]
fn playlist_continuation_page() {
    let p = parse::playlist(
        &load("playlist_continuation"),
        &PlaylistId::new("VLPL-hvaaoSDXQKUScT-amoPP3cqzEQ607m_"),
    )
    .unwrap();
    assert_eq!(p.id.as_str(), "PL-hvaaoSDXQKUScT-amoPP3cqzEQ607m_");
    assert!(p.title.is_empty(), "continuation pages carry no header");
    assert_eq!(p.tracks.len(), 43);
    p.tracks.iter().for_each(assert_track_ok);
    assert!(p.continuation.is_none(), "last page");
}

#[test]
fn next_first_page() {
    let n = parse::next(&load("next")).unwrap();
    assert_eq!(n.tracks.len(), 50);
    for t in &n.tracks {
        assert_track_ok(t);
        assert!(t.duration_ms.is_some());
        assert!(t.set_video_id.is_some());
        assert!(!t.artists.is_empty());
    }
    assert_eq!(n.tracks[0].video_id.as_str(), "4D7u5KF7SP8");
    assert!(
        n.lyrics_browse_id
            .as_deref()
            .is_some_and(|b| b.starts_with("MPLYt"))
    );
    assert!(
        n.related_browse_id
            .as_deref()
            .is_some_and(|b| b.starts_with("MPTRt"))
    );
    assert!(n.continuation.is_some());
}

#[test]
fn next_continuation_page() {
    let n = parse::next(&load("next_continuation")).unwrap();
    assert_eq!(n.tracks.len(), 49);
    n.tracks.iter().for_each(assert_track_ok);
    assert!(n.continuation.is_some());
    assert!(n.lyrics_browse_id.is_none());
}

#[test]
fn lyrics_page() {
    let l = parse::lyrics(&load("lyrics")).unwrap().expect("lyrics");
    assert!(l.text.len() > 500);
    assert!(l.text.contains('\n'));
    assert!(l.source.as_deref().is_some_and(|s| s.contains("LyricFind")));
    assert!(l.synced.is_empty());
}

#[test]
fn home_pages() {
    let (shelves, cont) = parse::home(&load("home")).unwrap();
    assert!(shelves.len() >= 3);
    assert!(
        shelves
            .iter()
            .all(|s| !s.title.is_empty() && !s.items.is_empty())
    );
    assert!(cont.is_some());
    let quick_picks = tracks_of(&shelves[0].items);
    assert!(quick_picks.len() >= 10);
    quick_picks.iter().for_each(|t| assert_track_ok(t));

    let (more, cont2) = parse::home(&load("home_continuation")).unwrap();
    assert!(!more.is_empty());
    assert!(
        more.iter()
            .flat_map(|s| &s.items)
            .all(|i| !i.title().is_empty())
    );
    assert!(cont2.is_some());
}

// ---------------------------------------------------------------------------
// Signed-in pages (synthetic responses built from real item fragments)
// ---------------------------------------------------------------------------

/// Item renderers of the first shelf of a fixture's section list matching `key`.
fn fragment_items(fixture: &Value, shelf_key: &str, items_key: &str) -> Vec<Value> {
    fn walk(v: &Value, shelf_key: &str, items_key: &str) -> Option<Vec<Value>> {
        match v {
            Value::Object(m) => {
                if let Some(items) = m
                    .get(shelf_key)
                    .and_then(|s| s.get(items_key))
                    .and_then(Value::as_array)
                {
                    return Some(items.clone());
                }
                m.values().find_map(|x| walk(x, shelf_key, items_key))
            }
            Value::Array(a) => a.iter().find_map(|x| walk(x, shelf_key, items_key)),
            _ => None,
        }
    }
    walk(fixture, shelf_key, items_key).expect("fragment")
}

fn single_column(sections: Value) -> Value {
    json!({"contents": {"singleColumnBrowseResultsRenderer": {"tabs": [{"tabRenderer": {"content": {"sectionListRenderer": {"contents": sections}}}}]}}})
}

#[test]
fn library_albums_grid() {
    let mut items = fragment_items(&load("artist_albums"), "gridRenderer", "items");
    let n = items.len();
    items.insert(0, json!({"musicTwoRowItemRenderer": {"title": {"runs": [{"text": "New"}]}, "navigationEndpoint": {"createPlaylistEndpoint": {}}}}));
    let v = single_column(
        json!([{"gridRenderer": {"items": items, "continuations": [{"nextContinuationData": {"continuation": "NEXT"}}]}}]),
    );
    let page = parse::library_albums(&v).unwrap();
    assert_eq!(page.items.len(), n);
    assert!(
        page.items
            .iter()
            .all(|a| a.id.as_str().starts_with("MPREb_"))
    );
    assert_eq!(page.continuation.as_deref(), Some("NEXT"));

    let cont = json!({"continuationContents": {"gridContinuation": {"items": fragment_items(&load("artist_albums"), "gridRenderer", "items")}}});
    let page = parse::library_albums(&cont).unwrap();
    assert_eq!(page.items.len(), n);
    assert!(page.continuation.is_none());
}

/// Every `musicTwoRowItemRenderer` of a fixture, re-wrapped as item renderers.
fn two_row_items(v: &Value, out: &mut Vec<Value>) {
    match v {
        Value::Object(m) => match m.get("musicTwoRowItemRenderer") {
            Some(r) => out.push(json!({"musicTwoRowItemRenderer": r})),
            None => m.values().for_each(|x| two_row_items(x, out)),
        },
        Value::Array(a) => a.iter().for_each(|x| two_row_items(x, out)),
        _ => {}
    }
}

#[test]
fn library_playlists_grid() {
    // Home carousels hold real two-row playlist tiles.
    let mut tiles = Vec::new();
    two_row_items(&load("home"), &mut tiles);
    assert!(tiles.len() >= 10);
    let v = single_column(
        json!([{"itemSectionRenderer": {"contents": [{"gridRenderer": {"items": tiles}}]}}]),
    );
    let page = parse::library_playlists(&v).unwrap();
    assert!(page.items.len() >= 10);
    assert!(
        page.items
            .iter()
            .all(|p| !p.id.is_empty() && !p.id.as_str().starts_with("VL") && !p.title.is_empty())
    );
    assert!(page.continuation.is_none());
}

#[test]
fn library_artists_list() {
    let mut items = fragment_items(&load("search_artists"), "musicShelfRenderer", "contents");
    // Library artist entries link to `MPLAUC…` library pages.
    if let Some(ep) =
        items[0].pointer_mut("/musicResponsiveListItemRenderer/navigationEndpoint/browseEndpoint")
    {
        ep["browseId"] = json!("MPLAUCRr1xG_2WIDs18a6cIiCxeA");
        ep["browseEndpointContextSupportedConfigs"]["browseEndpointContextMusicConfig"]["pageType"] =
            json!("MUSIC_PAGE_TYPE_LIBRARY_ARTIST");
    }
    let n = items.len();
    let v = single_column(
        json!([{"musicShelfRenderer": {"contents": items, "continuations": [{"nextContinuationData": {"continuation": "C2"}}]}}]),
    );
    let page = parse::library_artists(&v).unwrap();
    assert_eq!(page.items.len(), n);
    assert_eq!(page.items[0].id.as_str(), "UCRr1xG_2WIDs18a6cIiCxeA");
    assert!(page.items.iter().all(|a| a.id.as_str().starts_with("UC")));
    assert_eq!(page.continuation.as_deref(), Some("C2"));
}

#[test]
fn history_sections() {
    let items = fragment_items(&load("playlist"), "musicPlaylistShelfRenderer", "contents");
    let today: Vec<Value> = items.iter().take(5).cloned().collect();
    let yesterday: Vec<Value> = items.iter().skip(5).take(3).cloned().collect();
    let v = single_column(json!([
        {"musicShelfRenderer": {"title": {"runs": [{"text": "Today"}]}, "contents": today}},
        {"musicShelfRenderer": {"title": {"runs": [{"text": "Yesterday"}]}, "contents": yesterday}}
    ]));
    let h = parse::history(&v).unwrap();
    assert_eq!(h.len(), 2);
    assert_eq!((h[0].title.as_str(), h[0].tracks.len()), ("Today", 5));
    assert_eq!((h[1].title.as_str(), h[1].tracks.len()), ("Yesterday", 3));
    h.iter().flat_map(|s| &s.tracks).for_each(assert_track_ok);
}

#[test]
fn liked_songs_use_the_playlist_parser() {
    let items = fragment_items(&load("playlist"), "musicPlaylistShelfRenderer", "contents");
    let v = json!({"contents": {"twoColumnBrowseResultsRenderer": {"secondaryContents": {"sectionListRenderer": {"contents": [
        {"musicPlaylistShelfRenderer": {"contents": items}}
    ]}}}}});
    let p = parse::playlist(&v, &PlaylistId::liked_music()).unwrap();
    assert_eq!(p.id.as_str(), "LM");
    assert_eq!(p.tracks.len(), 100);
    assert!(p.continuation.is_some());
}

// ---------------------------------------------------------------------------
// Robustness
// ---------------------------------------------------------------------------

/// Runs every parser on `v`; results are ignored, only panics matter.
fn run_all_parsers(v: &Value) {
    let _ = parse::response_error(v);
    let _ = parse::visitor_data(v);
    for f in SearchFilter::ALL {
        let _ = parse::search(v, "q", f);
    }
    let _ = parse::youtube_search(v, "q");
    let _ = parse::suggestions(v);
    let _ = parse::home(v);
    let _ = parse::playlist(v, &PlaylistId::new("PL"));
    let _ = parse::album(v, &AlbumId::new("MPREb_"));
    let _ = parse::artist(v, &ArtistId::new("UC"));
    let _ = parse::next(v);
    let _ = parse::lyrics(v);
    let _ = parse::library_playlists(v);
    let _ = parse::library_albums(v);
    let _ = parse::library_artists(v);
    let _ = parse::history(v);
    let _ = parse::account(v);
    let _ = parse::created_playlist(v);
}

#[test]
fn parsers_never_panic_on_arbitrary_values() {
    let odd = [
        json!({}),
        json!([]),
        json!(null),
        json!("text"),
        json!(42),
        json!({"contents": null}),
        json!({"contents": []}),
        json!({"contents": {"singleColumnBrowseResultsRenderer": {"tabs": [null, 1, "x"]}}}),
        json!({"continuationContents": {"musicShelfContinuation": {"contents": [null, {"musicResponsiveListItemRenderer": {"flexColumns": [1, null]}}]}}}),
        json!({"onResponseReceivedActions": [{"appendContinuationItemsAction": {"continuationItems": [{}, [], null]}}]}),
        json!({"error": {"code": -1}}),
        json!({"actions": [{"openPopupAction": {"popup": {"multiPageMenuRenderer": {"header": {"activeAccountHeaderRenderer": {}}}}}}]}),
    ];
    for v in &odd {
        run_all_parsers(v);
    }
    let _ = parse::ytcfg("ytcfg.set({{{{\"a\":\"\\\"");
    let _ = parse::ytcfg("ytcfg.set(}}}");
}

#[test]
fn every_parser_survives_every_fixture() {
    for name in FIXTURES {
        let v = load(name);
        run_all_parsers(&v);
        assert!(
            parse::response_error(&v).is_none(),
            "{name} is not an error payload"
        );
    }
}
