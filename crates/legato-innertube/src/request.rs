//! Request builders. Each returns a [`RequestSpec`]; bodies never contain `context`
//! (the transport adds it). Search filter params and continuation formats are listed
//! in docs/research/FINDINGS.md.
//!
//! INTERFACE CONTRACT: `legato-ytm` calls exactly these functions. Keep the
//! signatures stable; implement the bodies.

use legato_model::service::{CreatePlaylist, PlaylistItemRef};
use legato_model::{AlbumId, ArtistId, LikeStatus, PlaylistId, SearchFilter, VideoId};
use serde_json::{Value, json};

/// Which InnerTube front-end to talk to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ApiHost {
    /// `https://music.youtube.com/youtubei/v1/` with client `WEB_REMIX`.
    Music,
    /// `https://www.youtube.com/youtubei/v1/` with client `WEB` (regular YouTube search).
    Youtube,
}

/// One InnerTube call.
#[derive(Clone, Debug, PartialEq)]
pub struct RequestSpec {
    pub host: ApiHost,
    /// Endpoint path after `youtubei/v1/`, e.g. `search`, `browse`, `next`,
    /// `music/get_search_suggestions`, `like/like`, `browse/edit_playlist`.
    pub endpoint: &'static str,
    /// JSON object body WITHOUT the `context` key.
    pub body: Value,
    /// Extra URL query parameters (e.g. `ctoken`/`continuation`/`type` for search continuations).
    pub query: Vec<(String, String)>,
    /// `true` if the call needs a signed-in account (the transport fails fast with `Auth` otherwise).
    pub requires_auth: bool,
}

impl RequestSpec {
    fn music(endpoint: &'static str, body: Value) -> Self {
        Self {
            host: ApiHost::Music,
            endpoint,
            body,
            query: Vec::new(),
            requires_auth: false,
        }
    }

    fn authed(mut self) -> Self {
        self.requires_auth = true;
        self
    }
}

/// Browse id of the home feed.
pub const HOME_BROWSE_ID: &str = "FEmusic_home";
/// Browse id of the library playlists grid.
pub const LIBRARY_PLAYLISTS_BROWSE_ID: &str = "FEmusic_liked_playlists";
/// Browse id of the library albums grid.
pub const LIBRARY_ALBUMS_BROWSE_ID: &str = "FEmusic_liked_albums";
/// Browse id of the library (followed) artists list.
pub const LIBRARY_ARTISTS_BROWSE_ID: &str = "FEmusic_library_corpus_track_artists";
/// Browse id of the listening history.
pub const HISTORY_BROWSE_ID: &str = "FEmusic_history";
/// `params` of the artist discography browse (`MPAD<channel id>`) listing albums.
pub const ARTIST_ALBUMS_PARAMS: &str = "ggMIegYIARoCAQI=";
/// `params` of the artist discography browse listing singles & EPs.
pub const ARTIST_SINGLES_PARAMS: &str = "ggMIegYIAhoCAQI=";

/// `params` value of a filtered YouTube Music search (`None` for unfiltered / YouTube search).
/// Values come from ytmusicapi, URL-decoded (`%3D` becomes `=`).
pub fn search_params(filter: SearchFilter) -> Option<&'static str> {
    match filter {
        SearchFilter::All | SearchFilter::YoutubeVideos => None,
        SearchFilter::Songs => Some("EgWKAQIIAWoMEA4QChADEAQQCRAF"),
        SearchFilter::Videos => Some("EgWKAQIQAWoMEA4QChADEAQQCRAF"),
        SearchFilter::Albums => Some("EgWKAQIYAWoMEA4QChADEAQQCRAF"),
        SearchFilter::Artists => Some("EgWKAQIgAWoMEA4QChADEAQQCRAF"),
        SearchFilter::CommunityPlaylists => Some("EgeKAQQoAEABagwQDhAKEAMQBBAJEAU="),
        SearchFilter::FeaturedPlaylists => Some("EgeKAQQoADgBagwQDhAKEAMQBBAJEAU="),
        SearchFilter::Podcasts => Some("EgWKAQJQAWoMEA4QChADEAQQCRAF"),
        SearchFilter::Episodes => Some("EgWKAQJIAWoMEA4QChADEAQQCRAF"),
        SearchFilter::Profiles => Some("EgWKAQJYAWoMEA4QChADEAQQCRAF"),
    }
}

/// `browse` request for `browse_id`, or the `{"continuation": tok}` continuation form.
fn browse(browse_id: &str, continuation: Option<&str>) -> RequestSpec {
    match continuation {
        Some(tok) => RequestSpec::music("browse", json!({ "continuation": tok })),
        None => RequestSpec::music("browse", json!({ "browseId": browse_id })),
    }
}

/// Playlist id without the `VL` browse prefix, as the edit endpoints expect it.
fn bare_playlist_id(id: &PlaylistId) -> String {
    PlaylistId::from_browse_id(id.as_str()).0
}

/// YouTube Music search. With `filter == YoutubeVideos` this is the regular YouTube
/// search ([`youtube_search`]). Filtered continuations use the query-parameter form
/// (`ctoken`, `continuation`, `type=next`) with an empty body.
pub fn search(query: &str, filter: SearchFilter, continuation: Option<&str>) -> RequestSpec {
    if filter == SearchFilter::YoutubeVideos {
        return youtube_search(query, continuation);
    }
    if let Some(tok) = continuation {
        let mut spec = RequestSpec::music("search", json!({}));
        spec.query = vec![
            ("ctoken".to_owned(), tok.to_owned()),
            ("continuation".to_owned(), tok.to_owned()),
            ("type".to_owned(), "next".to_owned()),
        ];
        return spec;
    }
    let mut body = json!({ "query": query });
    if let Some(params) = search_params(filter) {
        body["params"] = Value::from(params);
    }
    RequestSpec::music("search", body)
}

/// Regular YouTube search (`ApiHost::Youtube`, client WEB).
pub fn youtube_search(query: &str, continuation: Option<&str>) -> RequestSpec {
    let body = match continuation {
        Some(tok) => json!({ "continuation": tok }),
        None => json!({ "query": query }),
    };
    RequestSpec {
        host: ApiHost::Youtube,
        endpoint: "search",
        body,
        query: Vec::new(),
        requires_auth: false,
    }
}

/// Autocomplete suggestions for a partial query.
pub fn suggestions(input: &str) -> RequestSpec {
    RequestSpec::music("music/get_search_suggestions", json!({ "input": input }))
}

/// Home feed (`FEmusic_home`), or its continuation page.
pub fn home(continuation: Option<&str>) -> RequestSpec {
    browse(HOME_BROWSE_ID, continuation)
}

/// Playlist first page (`browse VL<id>`) or continuation page.
/// The liked-music playlist (`LM`) requires authentication.
pub fn playlist(id: &PlaylistId, continuation: Option<&str>) -> RequestSpec {
    let mut spec = browse(&id.browse_id(), continuation);
    if bare_playlist_id(id) == PlaylistId::LIKED_MUSIC {
        spec.requires_auth = true;
    }
    spec
}

/// Album page (`browse MPREb_…`).
pub fn album(id: &AlbumId) -> RequestSpec {
    browse(id.as_str(), None)
}

/// Artist page (`browse UC…`).
pub fn artist(id: &ArtistId) -> RequestSpec {
    browse(id.as_str(), None)
}

/// Artist discography grid (`browse MPAD<channel id>` with the albums or singles params).
/// Parse the response with [`crate::parse::artist`]: the grid items land in `albums`.
pub fn artist_discography(id: &ArtistId, singles: bool) -> RequestSpec {
    let channel = id.as_str().strip_prefix("MPAD").unwrap_or(id.as_str());
    let params = if singles {
        ARTIST_SINGLES_PARAMS
    } else {
        ARTIST_ALBUMS_PARAMS
    };
    RequestSpec::music(
        "browse",
        json!({ "browseId": format!("MPAD{channel}"), "params": params }),
    )
}

/// `next` endpoint: radio/up-next for a track. With `playlist = None` the radio
/// playlist `RDAMVM<video_id>` is used. Also used to fetch single-track metadata.
/// Continuation pages send the token instead of the video id.
pub fn next(
    video_id: &VideoId,
    playlist: Option<&PlaylistId>,
    continuation: Option<&str>,
) -> RequestSpec {
    let playlist_id = match playlist {
        Some(p) => bare_playlist_id(p),
        None => format!("RDAMVM{}", video_id.as_str()),
    };
    let mut body = json!({
        "playlistId": playlist_id,
        "isAudioOnly": true,
        "enablePersistentPlaylistPanel": true,
        "tunerSettingValue": "AUTOMIX_SETTING_NORMAL",
    });
    match continuation {
        Some(tok) => body["continuation"] = Value::from(tok),
        None => body["videoId"] = Value::from(video_id.as_str()),
    }
    RequestSpec::music("next", body)
}

/// Lyrics tab (`browse <MPLYt… id>` taken from [`crate::NextPage::lyrics_browse_id`]).
pub fn lyrics(browse_id: &str) -> RequestSpec {
    browse(browse_id, None)
}

// ---- library (requires_auth = true) ----

/// Library playlists grid.
pub fn library_playlists(continuation: Option<&str>) -> RequestSpec {
    browse(LIBRARY_PLAYLISTS_BROWSE_ID, continuation).authed()
}

/// Liked music = playlist `LM`.
pub fn liked_songs(continuation: Option<&str>) -> RequestSpec {
    playlist(&PlaylistId::liked_music(), continuation).authed()
}

/// Library albums grid.
pub fn library_albums(continuation: Option<&str>) -> RequestSpec {
    browse(LIBRARY_ALBUMS_BROWSE_ID, continuation).authed()
}

/// Library artists list.
pub fn library_artists(continuation: Option<&str>) -> RequestSpec {
    browse(LIBRARY_ARTISTS_BROWSE_ID, continuation).authed()
}

/// Listening history.
pub fn history() -> RequestSpec {
    browse(HISTORY_BROWSE_ID, None).authed()
}

/// `account/account_menu` (validates credentials, returns the account name/photo).
pub fn account_menu() -> RequestSpec {
    RequestSpec::music("account/account_menu", json!({})).authed()
}

/// `like/like`, `like/dislike` or `like/removelike`.
pub fn rate(video_id: &VideoId, rating: LikeStatus) -> RequestSpec {
    let endpoint = match rating {
        LikeStatus::Like => "like/like",
        LikeStatus::Dislike => "like/dislike",
        LikeStatus::Indifferent => "like/removelike",
    };
    RequestSpec::music(
        endpoint,
        json!({ "target": { "videoId": video_id.as_str() } }),
    )
    .authed()
}

/// `playlist/create`. `videoIds` is only sent when the request contains videos.
pub fn create_playlist(request: &CreatePlaylist) -> RequestSpec {
    let mut body = json!({
        "title": request.title,
        "description": request.description,
        "privacyStatus": request.privacy.as_innertube(),
    });
    if !request.video_ids.is_empty() {
        let ids: Vec<&str> = request.video_ids.iter().map(VideoId::as_str).collect();
        body["videoIds"] = json!(ids);
    }
    RequestSpec::music("playlist/create", body).authed()
}

/// `browse/edit_playlist` with one `ACTION_ADD_VIDEO` per video (duplicates checked).
pub fn add_to_playlist(playlist: &PlaylistId, videos: &[VideoId]) -> RequestSpec {
    let actions = videos
        .iter()
        .map(|v| {
            json!({
                "action": "ACTION_ADD_VIDEO",
                "addedVideoId": v.as_str(),
                "dedupeOption": "DEDUPE_OPTION_CHECK",
            })
        })
        .collect();
    edit_playlist(playlist, actions)
}

/// `browse/edit_playlist` with one `ACTION_REMOVE_VIDEO` per entry.
pub fn remove_from_playlist(playlist: &PlaylistId, items: &[PlaylistItemRef]) -> RequestSpec {
    let actions = items
        .iter()
        .map(|i| {
            json!({
                "action": "ACTION_REMOVE_VIDEO",
                "setVideoId": i.set_video_id,
                "removedVideoId": i.video_id.as_str(),
            })
        })
        .collect();
    edit_playlist(playlist, actions)
}

fn edit_playlist(playlist: &PlaylistId, actions: Vec<Value>) -> RequestSpec {
    RequestSpec::music(
        "browse/edit_playlist",
        json!({ "playlistId": bare_playlist_id(playlist), "actions": actions }),
    )
    .authed()
}

/// `playlist/delete`.
pub fn delete_playlist(playlist: &PlaylistId) -> RequestSpec {
    RequestSpec::music(
        "playlist/delete",
        json!({ "playlistId": bare_playlist_id(playlist) }),
    )
    .authed()
}

#[cfg(test)]
mod tests {
    use super::*;
    use legato_model::Privacy;

    #[test]
    fn search_bodies() {
        let s = search("daft punk", SearchFilter::All, None);
        assert_eq!(
            (s.host, s.endpoint, s.requires_auth),
            (ApiHost::Music, "search", false)
        );
        assert_eq!(s.body, json!({"query": "daft punk"}));
        assert!(s.query.is_empty());

        let s = search("daft punk", SearchFilter::Songs, None);
        assert_eq!(
            s.body,
            json!({"query": "daft punk", "params": "EgWKAQIIAWoMEA4QChADEAQQCRAF"})
        );

        let s = search("x", SearchFilter::CommunityPlaylists, None);
        assert_eq!(s.body["params"], "EgeKAQQoAEABagwQDhAKEAMQBBAJEAU=");
        for f in SearchFilter::ALL {
            if let Some(p) = search_params(f) {
                assert!(!p.contains('%'), "{f:?}");
            }
        }
    }

    #[test]
    fn search_continuation_uses_query_params() {
        let s = search("daft punk", SearchFilter::Songs, Some("TOK"));
        assert_eq!(s.body, json!({}));
        let q: Vec<(&str, &str)> = s
            .query
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        assert_eq!(
            q,
            vec![("ctoken", "TOK"), ("continuation", "TOK"), ("type", "next")]
        );
    }

    #[test]
    fn youtube_search_bodies() {
        let s = youtube_search("q", None);
        assert_eq!((s.host, s.endpoint), (ApiHost::Youtube, "search"));
        assert_eq!(s.body, json!({"query": "q"}));
        assert_eq!(
            youtube_search("q", Some("T")).body,
            json!({"continuation": "T"})
        );
        assert_eq!(
            search("q", SearchFilter::YoutubeVideos, None),
            youtube_search("q", None)
        );
    }

    #[test]
    fn browse_bodies() {
        assert_eq!(suggestions("daft p").body, json!({"input": "daft p"}));
        assert_eq!(
            suggestions("daft p").endpoint,
            "music/get_search_suggestions"
        );
        assert_eq!(home(None).body, json!({"browseId": "FEmusic_home"}));
        assert_eq!(home(Some("T")).body, json!({"continuation": "T"}));
        let p = PlaylistId::new("PL123");
        assert_eq!(playlist(&p, None).body, json!({"browseId": "VLPL123"}));
        assert_eq!(playlist(&p, Some("T")).body, json!({"continuation": "T"}));
        assert!(!playlist(&p, None).requires_auth);
        assert_eq!(
            album(&AlbumId::new("MPREb_x")).body,
            json!({"browseId": "MPREb_x"})
        );
        assert_eq!(
            artist(&ArtistId::new("UCx")).body,
            json!({"browseId": "UCx"})
        );
        assert_eq!(
            artist_discography(&ArtistId::new("UCx"), false).body,
            json!({"browseId": "MPADUCx", "params": "ggMIegYIARoCAQI="})
        );
        assert_eq!(
            artist_discography(&ArtistId::new("MPADUCx"), true).body["params"],
            "ggMIegYIAhoCAQI="
        );
        assert_eq!(lyrics("MPLYt_x").body, json!({"browseId": "MPLYt_x"}));
    }

    #[test]
    fn next_bodies() {
        let v = VideoId::new("dQw4w9WgXcQ");
        let s = next(&v, None, None);
        assert_eq!(s.endpoint, "next");
        assert_eq!(
            s.body,
            json!({
                "videoId": "dQw4w9WgXcQ",
                "playlistId": "RDAMVMdQw4w9WgXcQ",
                "isAudioOnly": true,
                "enablePersistentPlaylistPanel": true,
                "tunerSettingValue": "AUTOMIX_SETTING_NORMAL"
            })
        );
        let s = next(&v, Some(&PlaylistId::new("VLPLabc")), Some("T"));
        assert_eq!(
            s.body,
            json!({
                "playlistId": "PLabc",
                "isAudioOnly": true,
                "enablePersistentPlaylistPanel": true,
                "tunerSettingValue": "AUTOMIX_SETTING_NORMAL",
                "continuation": "T"
            })
        );
    }

    #[test]
    fn library_requests_need_auth() {
        for s in [
            library_playlists(None),
            liked_songs(None),
            library_albums(None),
            library_artists(Some("T")),
            history(),
            account_menu(),
        ] {
            assert!(s.requires_auth, "{s:?}");
        }
        assert_eq!(
            library_playlists(None).body,
            json!({"browseId": "FEmusic_liked_playlists"})
        );
        assert_eq!(liked_songs(None).body, json!({"browseId": "VLLM"}));
        assert_eq!(
            library_albums(None).body,
            json!({"browseId": "FEmusic_liked_albums"})
        );
        assert_eq!(
            library_artists(None).body,
            json!({"browseId": "FEmusic_library_corpus_track_artists"})
        );
        assert_eq!(
            library_artists(Some("T")).body,
            json!({"continuation": "T"})
        );
        assert_eq!(history().body, json!({"browseId": "FEmusic_history"}));
        assert_eq!(
            (account_menu().endpoint, account_menu().body),
            ("account/account_menu", json!({}))
        );
    }

    #[test]
    fn rating() {
        let v = VideoId::new("abc");
        assert_eq!(rate(&v, LikeStatus::Like).endpoint, "like/like");
        assert_eq!(rate(&v, LikeStatus::Dislike).endpoint, "like/dislike");
        let s = rate(&v, LikeStatus::Indifferent);
        assert_eq!(s.endpoint, "like/removelike");
        assert_eq!(s.body, json!({"target": {"videoId": "abc"}}));
        assert!(s.requires_auth);
    }

    #[test]
    fn playlist_edits() {
        let req = CreatePlaylist {
            title: "Mix".into(),
            description: "d".into(),
            privacy: Privacy::Unlisted,
            video_ids: vec![VideoId::new("a"), VideoId::new("b")],
        };
        let s = create_playlist(&req);
        assert_eq!(s.endpoint, "playlist/create");
        assert_eq!(
            s.body,
            json!({"title": "Mix", "description": "d", "privacyStatus": "UNLISTED", "videoIds": ["a", "b"]})
        );
        let empty = CreatePlaylist {
            title: "T".into(),
            ..Default::default()
        };
        assert_eq!(
            create_playlist(&empty).body,
            json!({"title": "T", "description": "", "privacyStatus": "PRIVATE"})
        );

        let p = PlaylistId::new("VLPLx");
        let s = add_to_playlist(&p, &[VideoId::new("a")]);
        assert_eq!(s.endpoint, "browse/edit_playlist");
        assert_eq!(
            s.body,
            json!({"playlistId": "PLx", "actions": [
                {"action": "ACTION_ADD_VIDEO", "addedVideoId": "a", "dedupeOption": "DEDUPE_OPTION_CHECK"}
            ]})
        );
        let item = PlaylistItemRef {
            video_id: VideoId::new("a"),
            set_video_id: "S1".into(),
        };
        assert_eq!(
            remove_from_playlist(&p, &[item]).body,
            json!({"playlistId": "PLx", "actions": [
                {"action": "ACTION_REMOVE_VIDEO", "setVideoId": "S1", "removedVideoId": "a"}
            ]})
        );
        let s = delete_playlist(&p);
        assert_eq!(s.endpoint, "playlist/delete");
        assert_eq!(s.body, json!({"playlistId": "PLx"}));
        assert!(s.requires_auth);
    }
}
