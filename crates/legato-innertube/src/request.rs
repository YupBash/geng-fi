//! Request builders. Each returns a [`RequestSpec`]; bodies never contain `context`
//! (the transport adds it). Search filter params and continuation formats are listed
//! in docs/research/FINDINGS.md.
//!
//! INTERFACE CONTRACT: `legato-ytm` calls exactly these functions. Keep the
//! signatures stable; implement the bodies.

use legato_model::service::{CreatePlaylist, PlaylistItemRef};
use legato_model::{AlbumId, ArtistId, LikeStatus, PlaylistId, SearchFilter, VideoId};
use serde_json::Value;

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

pub fn search(query: &str, filter: SearchFilter, continuation: Option<&str>) -> RequestSpec {
    let _ = (query, filter, continuation);
    todo!("legato-innertube: search request")
}

/// Regular YouTube search (`ApiHost::Youtube`, client WEB).
pub fn youtube_search(query: &str, continuation: Option<&str>) -> RequestSpec {
    let _ = (query, continuation);
    todo!("legato-innertube: youtube search request")
}

pub fn suggestions(input: &str) -> RequestSpec {
    let _ = input;
    todo!("legato-innertube: suggestions request")
}

/// Home feed (`FEmusic_home`), or its continuation page.
pub fn home(continuation: Option<&str>) -> RequestSpec {
    let _ = continuation;
    todo!("legato-innertube: home request")
}

/// Playlist first page (`browse VL<id>`) or continuation page.
pub fn playlist(id: &PlaylistId, continuation: Option<&str>) -> RequestSpec {
    let _ = (id, continuation);
    todo!("legato-innertube: playlist request")
}

pub fn album(id: &AlbumId) -> RequestSpec {
    let _ = id;
    todo!("legato-innertube: album request")
}

pub fn artist(id: &ArtistId) -> RequestSpec {
    let _ = id;
    todo!("legato-innertube: artist request")
}

/// `next` endpoint: radio/up-next for a track. With `playlist = None` the radio
/// playlist `RDAMVM<video_id>` is used. Also used to fetch single-track metadata.
pub fn next(video_id: &VideoId, playlist: Option<&PlaylistId>, continuation: Option<&str>) -> RequestSpec {
    let _ = (video_id, playlist, continuation);
    todo!("legato-innertube: next request")
}

/// Lyrics tab (`browse <MPLYt… id>` taken from [`crate::NextPage::lyrics_browse_id`]).
pub fn lyrics(browse_id: &str) -> RequestSpec {
    let _ = browse_id;
    todo!("legato-innertube: lyrics request")
}

// ---- library (requires_auth = true) ----

pub fn library_playlists(continuation: Option<&str>) -> RequestSpec {
    let _ = continuation;
    todo!("legato-innertube: library playlists request")
}

/// Liked music = playlist `LM`.
pub fn liked_songs(continuation: Option<&str>) -> RequestSpec {
    let _ = continuation;
    todo!("legato-innertube: liked songs request")
}

pub fn library_albums(continuation: Option<&str>) -> RequestSpec {
    let _ = continuation;
    todo!("legato-innertube: library albums request")
}

pub fn library_artists(continuation: Option<&str>) -> RequestSpec {
    let _ = continuation;
    todo!("legato-innertube: library artists request")
}

pub fn history() -> RequestSpec {
    todo!("legato-innertube: history request")
}

/// `account/account_menu` (validates credentials, returns the account name/photo).
pub fn account_menu() -> RequestSpec {
    todo!("legato-innertube: account menu request")
}

/// `like/like`, `like/dislike` or `like/removelike`.
pub fn rate(video_id: &VideoId, rating: LikeStatus) -> RequestSpec {
    let _ = (video_id, rating);
    todo!("legato-innertube: rate request")
}

pub fn create_playlist(request: &CreatePlaylist) -> RequestSpec {
    let _ = request;
    todo!("legato-innertube: create playlist request")
}

pub fn add_to_playlist(playlist: &PlaylistId, videos: &[VideoId]) -> RequestSpec {
    let _ = (playlist, videos);
    todo!("legato-innertube: add to playlist request")
}

pub fn remove_from_playlist(playlist: &PlaylistId, items: &[PlaylistItemRef]) -> RequestSpec {
    let _ = (playlist, items);
    todo!("legato-innertube: remove from playlist request")
}

pub fn delete_playlist(playlist: &PlaylistId) -> RequestSpec {
    let _ = playlist;
    todo!("legato-innertube: delete playlist request")
}
