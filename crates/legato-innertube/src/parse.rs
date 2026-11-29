//! Response parsers.
//!
//! INTERFACE CONTRACT: `legato-ytm` calls exactly these functions. Keep the
//! signatures stable; implement the bodies (split into submodules as needed).

use crate::{NextPage, YtCfg};
use legato_model::*;
use serde_json::Value;

/// Detects an InnerTube error payload (`{"error":{"code":..,"message":..}}`) or an
/// alert-only response and converts it to a `LegatoError`.
pub fn response_error(v: &Value) -> Option<LegatoError> {
    let _ = v;
    todo!("legato-innertube: response_error")
}

/// `responseContext.visitorData`.
pub fn visitor_data(v: &Value) -> Option<String> {
    let _ = v;
    todo!("legato-innertube: visitor_data")
}

/// Extracts client version / visitor data / api key from the music.youtube.com HTML.
pub fn ytcfg(html: &str) -> YtCfg {
    let _ = html;
    todo!("legato-innertube: ytcfg")
}

/// Unfiltered search (top result + one section per type) or filtered search first page
/// or continuation page (auto-detected from the shape).
pub fn search(v: &Value, query: &str, filter: SearchFilter) -> Result<SearchResults> {
    let _ = (v, query, filter);
    todo!("legato-innertube: parse search")
}

/// Regular YouTube (WEB client) search: `videoRenderer` items → tracks of kind `Video`.
pub fn youtube_search(v: &Value, query: &str) -> Result<SearchResults> {
    let _ = (v, query);
    todo!("legato-innertube: parse youtube search")
}

pub fn suggestions(v: &Value) -> Result<Vec<SearchSuggestion>> {
    let _ = v;
    todo!("legato-innertube: parse suggestions")
}

/// Home shelves + continuation token for more shelves.
pub fn home(v: &Value) -> Result<(Vec<Shelf>, Option<String>)> {
    let _ = v;
    todo!("legato-innertube: parse home")
}

/// Playlist first page (header + tracks) or continuation page (tracks only).
pub fn playlist(v: &Value, id: &PlaylistId) -> Result<Playlist> {
    let _ = (v, id);
    todo!("legato-innertube: parse playlist")
}

pub fn album(v: &Value, id: &AlbumId) -> Result<Album> {
    let _ = (v, id);
    todo!("legato-innertube: parse album")
}

pub fn artist(v: &Value, id: &ArtistId) -> Result<Artist> {
    let _ = (v, id);
    todo!("legato-innertube: parse artist")
}

/// `next` response (first page or continuation).
pub fn next(v: &Value) -> Result<NextPage> {
    let _ = v;
    todo!("legato-innertube: parse next")
}

pub fn lyrics(v: &Value) -> Result<Option<Lyrics>> {
    let _ = v;
    todo!("legato-innertube: parse lyrics")
}

pub fn library_playlists(v: &Value) -> Result<Page<PlaylistSummary>> {
    let _ = v;
    todo!("legato-innertube: parse library playlists")
}

pub fn library_albums(v: &Value) -> Result<Page<AlbumSummary>> {
    let _ = v;
    todo!("legato-innertube: parse library albums")
}

pub fn library_artists(v: &Value) -> Result<Page<ArtistSummary>> {
    let _ = v;
    todo!("legato-innertube: parse library artists")
}

pub fn history(v: &Value) -> Result<Vec<HistorySection>> {
    let _ = v;
    todo!("legato-innertube: parse history")
}

/// `account/account_menu` → account (None when signed out).
pub fn account(v: &Value) -> Result<Option<AccountInfo>> {
    let _ = v;
    todo!("legato-innertube: parse account")
}

/// `playlist/create` → new playlist id.
pub fn created_playlist(v: &Value) -> Result<PlaylistId> {
    let _ = v;
    todo!("legato-innertube: parse created playlist")
}
