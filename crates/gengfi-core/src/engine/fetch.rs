//! Blocking catalog helpers used by the engine's worker jobs to turn
//! "play playlist / album / artist / video / radio" into a list of tracks.

use gengfi_model::service::Catalog;
use gengfi_model::{
    AlbumId, ArtistId, GengfiError, OriginKind, PlaylistId, QueueOrigin, Result, Track, TrackKind, VideoId,
};

/// Hard cap on playlist pages followed (protects against continuation loops).
const MAX_PAGES: usize = 400;

/// Tracks to put in the queue, with where they come from.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LoadedTracks {
    pub tracks: Vec<Track>,
    pub origin: QueueOrigin,
    /// Index into `tracks` to start at.
    pub start_index: usize,
    /// Enable shuffle mode before starting.
    pub shuffle: bool,
}

/// What a "play something" command needs fetched.
#[derive(Clone, Debug)]
pub(crate) enum FetchRequest {
    Playlist { id: PlaylistId, start_index: usize, shuffle: bool },
    Album { id: AlbumId, start_index: usize, shuffle: bool },
    Artist { id: ArtistId, shuffle: bool },
    Video { id: VideoId },
    Radio { seed: VideoId },
}

/// Executes a fetch request (blocking).
pub(crate) fn fetch(catalog: &dyn Catalog, request: FetchRequest, max_len: usize) -> Result<LoadedTracks> {
    let loaded = match request {
        FetchRequest::Playlist { id, start_index, shuffle } => {
            let (title, tracks) = playlist_tracks(catalog, &id, max_len)?;
            let origin = QueueOrigin { kind: OriginKind::Playlist, id: Some(id.0), title: Some(title) };
            LoadedTracks { tracks, origin, start_index, shuffle }
        }
        FetchRequest::Album { id, start_index, shuffle } => {
            let album = catalog.album(&id)?;
            let origin =
                QueueOrigin { kind: OriginKind::Album, id: Some(id.0), title: Some(album.summary.title.clone()) };
            LoadedTracks { tracks: album.tracks, origin, start_index, shuffle }
        }
        FetchRequest::Artist { id, shuffle } => {
            let artist = catalog.artist(&id)?;
            let mut tracks = Vec::new();
            if let Some(pl) = &artist.songs_playlist_id {
                match playlist_tracks(catalog, pl, max_len) {
                    Ok((_, t)) => tracks = t,
                    Err(e) => tracing::warn!("artist songs playlist failed, using top songs: {e}"),
                }
            }
            if tracks.is_empty() {
                tracks = artist.top_songs;
            }
            let origin = QueueOrigin { kind: OriginKind::Artist, id: Some(id.0), title: Some(artist.summary.name) };
            LoadedTracks { tracks, origin, start_index: 0, shuffle }
        }
        FetchRequest::Video { id } => {
            let track = track_or_stub(catalog, &id);
            LoadedTracks { tracks: vec![track], origin: QueueOrigin::default(), start_index: 0, shuffle: false }
        }
        FetchRequest::Radio { seed } => {
            let first = track_or_stub(catalog, &seed);
            let radio = catalog.radio(&seed, None)?;
            let title = format!("{} radio", first.title);
            let mut tracks = Vec::with_capacity(radio.len() + 1);
            tracks.push(first);
            tracks.extend(radio.into_iter().filter(|t| t.video_id != seed));
            let origin = QueueOrigin { kind: OriginKind::Radio, id: Some(seed.0), title: Some(title) };
            LoadedTracks { tracks, origin, start_index: 0, shuffle: false }
        }
    };
    Ok(filter_playable(loaded, max_len))
}

/// All pages of a playlist (up to `max_len` tracks). A failing continuation page
/// ends the listing with what was fetched so far.
pub(crate) fn playlist_tracks(catalog: &dyn Catalog, id: &PlaylistId, max_len: usize) -> Result<(String, Vec<Track>)> {
    let first = catalog.playlist(id, None)?;
    let title = first.title;
    let mut tracks = first.tracks;
    let mut continuation = first.continuation;
    let mut pages = 1;
    while let Some(token) = continuation.take() {
        if tracks.len() >= max_len || pages >= MAX_PAGES {
            break;
        }
        match catalog.playlist(id, Some(&token)) {
            Ok(page) => {
                if page.tracks.is_empty() {
                    break;
                }
                tracks.extend(page.tracks);
                continuation = page.continuation.filter(|next| *next != token);
                pages += 1;
            }
            Err(e) => {
                tracing::warn!("playlist {id} continuation failed after {} tracks: {e}", tracks.len());
                break;
            }
        }
    }
    tracks.truncate(max_len);
    Ok((title, tracks))
}

/// Track metadata, or a minimal stub (the stream resolver only needs the id).
fn track_or_stub(catalog: &dyn Catalog, id: &VideoId) -> Track {
    catalog.track(id).unwrap_or_else(|e| {
        tracing::warn!("track metadata for {id} unavailable: {e}");
        Track {
            video_id: id.clone(),
            title: id.0.clone(),
            kind: TrackKind::Unknown,
            available: true,
            ..Default::default()
        }
    })
}

/// Drops unavailable / id-less tracks and remaps the start index onto the
/// remaining list (the next playable track when the start one was dropped).
fn filter_playable(mut loaded: LoadedTracks, max_len: usize) -> LoadedTracks {
    let mut start = None;
    let mut kept = Vec::with_capacity(loaded.tracks.len().min(max_len));
    let honor_flag = has_available(&loaded.tracks);
    for (i, t) in std::mem::take(&mut loaded.tracks).into_iter().enumerate() {
        if (honor_flag && !t.available) || t.video_id.is_empty() {
            continue;
        }
        if start.is_none() && i >= loaded.start_index {
            start = Some(kept.len());
        }
        kept.push(t);
        if kept.len() >= max_len {
            break;
        }
    }
    loaded.start_index = start.unwrap_or(kept.len().saturating_sub(1));
    loaded.tracks = kept;
    loaded
}

/// `Track::available` defaults to `false` for values built with
/// `Default::default()`, so the flag is only trusted when at least one track of
/// the list is marked available (a list where everything is greyed out is played
/// anyway: unplayable entries are skipped by the error handling).
pub(crate) fn has_available(tracks: &[Track]) -> bool {
    tracks.iter().any(|t| t.available)
}

/// Error used when a fetch produced nothing playable.
pub(crate) fn nothing_to_play() -> GengfiError {
    GengfiError::not_found("nothing playable was found")
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_plugin::testing::{MockCatalog, sample_track};

    #[test]
    fn filter_remaps_start_index() {
        let mut tracks: Vec<Track> =
            (0..5).map(|i| Track { available: true, ..sample_track(&format!("v{i}"), "t", "a") }).collect();
        tracks[1].available = false;
        tracks[2].available = false;
        let loaded = LoadedTracks { tracks, origin: QueueOrigin::default(), start_index: 1, shuffle: false };
        let out = filter_playable(loaded, 100);
        assert_eq!(out.tracks.len(), 3);
        assert_eq!(out.tracks[out.start_index].video_id.as_str(), "v3");
        let loaded =
            LoadedTracks { tracks: out.tracks, origin: QueueOrigin::default(), start_index: 99, shuffle: false };
        assert_eq!(filter_playable(loaded, 2).start_index, 1);
    }

    #[test]
    fn radio_starts_with_seed() {
        let cat = MockCatalog::default();
        let out = fetch(&cat, FetchRequest::Radio { seed: VideoId::new("ccccccccccc") }, 100).unwrap();
        assert_eq!(out.tracks[0].video_id.as_str(), "ccccccccccc");
        assert_eq!(out.tracks.len(), 3);
        assert_eq!(out.origin.kind, OriginKind::Radio);
        let pl = fetch(&cat, FetchRequest::Playlist { id: "PL1".into(), start_index: 1, shuffle: false }, 1).unwrap();
        assert_eq!(pl.tracks.len(), 1);
        assert_eq!(pl.start_index, 0);
    }
}
