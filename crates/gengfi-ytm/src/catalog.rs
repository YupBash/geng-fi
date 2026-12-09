//! [`Catalog`] implementation: request builders from `gengfi-innertube`, the
//! transport, the parsers, and a bounded TTL cache for read-only public pages.

use crate::YtMusic;
use gengfi_innertube::{ApiHost, NextPage, RequestSpec, parse, request};
use gengfi_model::service::{Catalog, CreatePlaylist, PlaylistItemRef};
use gengfi_model::{
    Album, AlbumId, AlbumSummary, Artist, ArtistId, ArtistSummary, GengfiError, HistorySection, LikeStatus, Lyrics,
    Page, Playlist, PlaylistId, PlaylistSummary, Result, SearchFilter, SearchResults, SearchSuggestion, Shelf, Track,
    VideoId,
};
use serde_json::{Value, json};
use std::time::Instant;

/// Extra home continuation pages fetched after the first one (best effort).
const HOME_EXTRA_PAGES: usize = 2;
/// Alphabet of the client playback nonce (`cpn`).
const CPN_ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// A cached catalog response.
#[derive(Clone, Debug)]
pub enum Cached {
    /// `search`
    Search(SearchResults),
    /// `music/get_search_suggestions`
    Suggestions(Vec<SearchSuggestion>),
    /// Home shelves.
    Home(Vec<Shelf>),
    /// Playlist page.
    Playlist(Playlist),
    /// Album page.
    Album(Album),
    /// Artist page.
    Artist(Artist),
    /// Single track metadata.
    Track(Track),
}

macro_rules! cacheable {
    ($($variant:ident => $ty:ty),* $(,)?) => {
        /// Conversion between a response type and its [`Cached`] variant.
        trait Cacheable: Sized {
            fn wrap(self) -> Cached;
            fn unwrap(c: Cached) -> Option<Self>;
        }
        $(impl Cacheable for $ty {
            fn wrap(self) -> Cached { Cached::$variant(self) }
            fn unwrap(c: Cached) -> Option<Self> {
                match c { Cached::$variant(v) => Some(v), _ => None }
            }
        })*
    };
}

cacheable! {
    Search => SearchResults,
    Suggestions => Vec<SearchSuggestion>,
    Home => Vec<Shelf>,
    Playlist => Playlist,
    Album => Album,
    Artist => Artist,
    Track => Track,
}

impl YtMusic {
    /// Executes `spec` with the current credentials (if any). A session YouTube
    /// ended is only sent where signing in is required, so the public catalog
    /// keeps working; a rejected session is checked again in the background.
    fn call(&self, spec: &RequestSpec) -> Result<Value> {
        let auth = if self.sends_credentials(spec) { self.auth_headers()? } else { None };
        if spec.requires_auth && auth.is_none() {
            // YouTube answers such requests with a sign-in page, not an error.
            return Err(GengfiError::new(gengfi_model::ErrorKind::Auth, "sign in to YouTube Music first"));
        }
        let result = self.transport.execute(spec, auth.as_ref());
        if let Err(e) = &result
            && e.kind == gengfi_model::ErrorKind::Auth
            && auth.is_some()
        {
            self.recheck_session();
        }
        result
    }

    /// `true` when `spec` goes out with the stored credentials.
    pub(crate) fn sends_credentials(&self, spec: &RequestSpec) -> bool {
        let st = self.auth.read();
        spec.requires_auth || (st.creds.is_some() && !st.status.expired)
    }

    /// Returns the cached value for `key` or computes, caches and returns it.
    fn cached<T: Cacheable + Clone>(&self, key: String, compute: impl FnOnce() -> Result<T>) -> Result<T> {
        if let Some(v) = self.cache.lock().get(&key, Instant::now()).and_then(T::unwrap) {
            return Ok(v);
        }
        let v = compute()?;
        self.cache.lock().insert(key, v.clone().wrap(), Instant::now());
        Ok(v)
    }

    fn next_page(&self, id: &VideoId, playlist: Option<&PlaylistId>) -> Result<NextPage> {
        let v = self.call(&request::next(id, playlist, None))?;
        parse::next(&v)
    }

    /// Fails when an edit endpoint answers with a non-success `status`.
    fn check_edit(v: &Value, what: &str) -> Result<()> {
        match v.get("status").and_then(Value::as_str) {
            Some(s) if s != "STATUS_SUCCEEDED" => {
                Err(GengfiError::new(gengfi_model::ErrorKind::Http, format!("{what} failed: {s}")))
            }
            _ => Ok(()),
        }
    }

    /// Mutations invalidate cached pages (playlists, home).
    fn mutated(&self) {
        self.clear_cache();
    }

    /// Best-effort history report, see [`Catalog::report_playback`].
    fn try_report_playback(&self, id: &VideoId) -> Result<()> {
        let Some(auth) = self.auth_headers()? else { return Ok(()) };
        let state = self.transport.session();
        let mut playback = json!({ "html5Preference": "HTML5_PREF_WANTS" });
        if let Some(sts) = state.signature_timestamp {
            playback["signatureTimestamp"] = Value::from(sts);
        }
        let spec = RequestSpec {
            host: ApiHost::Music,
            endpoint: "player",
            body: json!({
                "videoId": id.as_str(),
                "playbackContext": { "contentPlaybackContext": playback },
                "contentCheckOk": true,
                "racyCheckOk": true,
            }),
            query: Vec::new(),
            requires_auth: true,
        };
        let v = self.transport.execute(&spec, Some(&auth))?;
        let Some(base) = v
            .pointer("/playbackTracking/videostatsPlaybackUrl/baseUrl")
            .and_then(Value::as_str)
            .filter(|u| u.starts_with("https://"))
        else {
            tracing::debug!("report_playback: no playback tracking url in the player response");
            return Ok(());
        };
        let cpn: String = (0..16).map(|_| char::from(CPN_ALPHABET[fastrand::usize(..CPN_ALPHABET.len())])).collect();
        let sep = if base.contains('?') { '&' } else { '?' };
        let url = format!("{base}{sep}ver=2&c=WEB_REMIX&cpn={cpn}");
        let mut headers = auth.headers(crate::transport::MUSIC_ORIGIN, gengfi_model::time::now_secs());
        headers.push(("User-Agent".to_owned(), crate::transport::BROWSER_USER_AGENT.to_owned()));
        let resp = self.transport.get(&url, &headers, 64 * 1024)?;
        tracing::debug!(status = resp.status, "report_playback sent");
        Ok(())
    }
}

impl Catalog for YtMusic {
    fn search(&self, query: &str, filter: SearchFilter, continuation: Option<&str>) -> Result<SearchResults> {
        let query = query.trim();
        if query.is_empty() && continuation.is_none() {
            return Err(GengfiError::invalid("empty search query"));
        }
        let key = format!("search:{}:{query}:{}", filter.as_str(), continuation.unwrap_or(""));
        self.cached(key, || {
            let v = self.call(&request::search(query, filter, continuation))?;
            if filter == SearchFilter::YoutubeVideos {
                parse::youtube_search(&v, query)
            } else {
                parse::search(&v, query, filter)
            }
        })
    }

    fn suggestions(&self, input: &str) -> Result<Vec<SearchSuggestion>> {
        let input = input.trim();
        if input.is_empty() {
            return Ok(Vec::new());
        }
        self.cached(format!("suggest:{input}"), || parse::suggestions(&self.call(&request::suggestions(input))?))
    }

    fn home(&self) -> Result<Vec<Shelf>> {
        self.cached("home".to_owned(), || {
            let (mut shelves, mut cont) = parse::home(&self.call(&request::home(None))?)?;
            for _ in 0..HOME_EXTRA_PAGES {
                let Some(tok) = cont.take() else { break };
                match self.call(&request::home(Some(&tok))).and_then(|v| parse::home(&v)) {
                    Ok((more, next)) => {
                        shelves.extend(more);
                        cont = next;
                    }
                    Err(e) => {
                        tracing::debug!("home continuation failed: {e}");
                        break;
                    }
                }
            }
            Ok(shelves)
        })
    }

    fn playlist(&self, id: &PlaylistId, continuation: Option<&str>) -> Result<Playlist> {
        let spec = request::playlist(id, continuation);
        if spec.requires_auth {
            return parse::playlist(&self.call(&spec)?, id);
        }
        let key = format!("playlist:{}:{}", id.as_str(), continuation.unwrap_or(""));
        self.cached(key, || parse::playlist(&self.call(&spec)?, id))
    }

    fn album(&self, id: &AlbumId) -> Result<Album> {
        self.cached(format!("album:{}", id.as_str()), || parse::album(&self.call(&request::album(id))?, id))
    }

    fn artist(&self, id: &ArtistId) -> Result<Artist> {
        self.cached(format!("artist:{}", id.as_str()), || parse::artist(&self.call(&request::artist(id))?, id))
    }

    fn track(&self, id: &VideoId) -> Result<Track> {
        self.cached(format!("track:{}", id.as_str()), || {
            let page = self.next_page(id, None)?;
            let mut tracks = page.tracks.into_iter();
            let first = tracks.next();
            let found =
                first.as_ref().filter(|t| t.video_id == *id).cloned().or_else(|| tracks.find(|t| t.video_id == *id));
            found.ok_or_else(|| GengfiError::not_found(format!("track {} not found", id.as_str())))
        })
    }

    fn radio(&self, seed: &VideoId, playlist: Option<&PlaylistId>) -> Result<Vec<Track>> {
        let page = self.next_page(seed, playlist)?;
        Ok(page.tracks.into_iter().filter(|t| t.video_id != *seed).collect())
    }

    fn lyrics(&self, id: &VideoId) -> Result<Option<Lyrics>> {
        let page = self.next_page(id, None)?;
        let Some(browse_id) = page.lyrics_browse_id else { return Ok(None) };
        parse::lyrics(&self.call(&request::lyrics(&browse_id))?)
    }

    fn library_playlists(&self, continuation: Option<&str>) -> Result<Page<PlaylistSummary>> {
        parse::library_playlists(&self.call(&request::library_playlists(continuation))?)
    }

    fn liked_songs(&self, continuation: Option<&str>) -> Result<Playlist> {
        parse::playlist(&self.call(&request::liked_songs(continuation))?, &PlaylistId::liked_music())
    }

    fn library_albums(&self, continuation: Option<&str>) -> Result<Page<AlbumSummary>> {
        parse::library_albums(&self.call(&request::library_albums(continuation))?)
    }

    fn library_artists(&self, continuation: Option<&str>) -> Result<Page<ArtistSummary>> {
        parse::library_artists(&self.call(&request::library_artists(continuation))?)
    }

    fn history(&self) -> Result<Vec<HistorySection>> {
        parse::history(&self.call(&request::history())?)
    }

    fn rate(&self, id: &VideoId, rating: LikeStatus) -> Result<()> {
        self.call(&request::rate(id, rating))?;
        self.mutated();
        Ok(())
    }

    fn create_playlist(&self, req: &CreatePlaylist) -> Result<PlaylistId> {
        if req.title.trim().is_empty() {
            return Err(GengfiError::invalid("playlist title is empty"));
        }
        let id = parse::created_playlist(&self.call(&request::create_playlist(req))?)?;
        self.mutated();
        Ok(id)
    }

    fn add_to_playlist(&self, playlist: &PlaylistId, videos: &[VideoId]) -> Result<()> {
        if videos.is_empty() {
            return Ok(());
        }
        let v = self.call(&request::add_to_playlist(playlist, videos))?;
        self.mutated();
        Self::check_edit(&v, "adding to the playlist")
    }

    fn remove_from_playlist(&self, playlist: &PlaylistId, items: &[PlaylistItemRef]) -> Result<()> {
        if items.is_empty() {
            return Ok(());
        }
        let v = self.call(&request::remove_from_playlist(playlist, items))?;
        self.mutated();
        Self::check_edit(&v, "removing from the playlist")
    }

    fn rename_playlist(&self, playlist: &PlaylistId, title: &str) -> Result<()> {
        let title = title.trim();
        if title.is_empty() {
            return Err(GengfiError::invalid("playlist title is empty"));
        }
        let v = self.call(&request::rename_playlist(playlist, title))?;
        self.mutated();
        Self::check_edit(&v, "renaming the playlist")
    }

    fn delete_playlist(&self, playlist: &PlaylistId) -> Result<()> {
        self.call(&request::delete_playlist(playlist))?;
        self.mutated();
        Ok(())
    }

    /// Best effort and UNVERIFIED (no test account): asks the WEB_REMIX `player`
    /// endpoint for `playbackTracking.videostatsPlaybackUrl` and pings it like the web
    /// client (ytmusicapi `add_history_item`). Without a signature timestamp YouTube
    /// may omit the tracking URL, in which case nothing is reported. Never fails:
    /// errors are logged and `Ok(())` is returned so playback is never affected.
    fn report_playback(&self, id: &VideoId) -> Result<()> {
        if !self.config.report_history || self.auth.read().creds.is_none() {
            return Ok(());
        }
        if let Err(e) = self.try_report_playback(id) {
            tracing::debug!("report_playback failed (ignored): {e}");
        }
        Ok(())
    }
}
