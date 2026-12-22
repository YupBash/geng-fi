//! Offline playlists as the GUI sees them: the `offline` extension's status,
//! refreshed while downloads are in progress, and the actions sent to it.

use crate::i18n::{tr, trf};
use crate::messages;
use crate::net::{Msg, Net};
use gengfi_model::PlaylistId;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

/// Extension id of the offline playlists.
pub const OFFLINE_ID: &str = "offline";
/// Status refresh while something is being downloaded.
const BUSY_REFRESH: Duration = Duration::from_secs(4);

/// One pinned playlist of `GET /ext/offline/status`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct OfflinePlaylist {
    pub id: PlaylistId,
    pub title: String,
    pub thumbnail: Option<String>,
    pub tracks: usize,
    pub downloaded: usize,
    pub bytes: u64,
    pub synced_ms: u64,
}

/// `GET /ext/offline/status`.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct OfflineDoc {
    pub playlists: Vec<OfflinePlaylist>,
    pub total_bytes: u64,
    pub max_bytes: u64,
    pub current: Option<String>,
    pub error: Option<String>,
    pub pending: usize,
}

impl OfflineDoc {
    pub fn playlist(&self, id: &PlaylistId) -> Option<&OfflinePlaylist> {
        self.playlists.iter().find(|p| p.id == *id)
    }

    /// Work is in progress (worth refreshing).
    pub fn busy(&self) -> bool {
        self.current.is_some() || (self.pending > 0 && self.total_bytes < self.max_bytes && self.error.is_none())
    }
}

/// What the user asked for.
#[derive(Clone, Debug, PartialEq)]
pub enum OfflineAction {
    Pin { id: PlaylistId, title: String, thumbnail: Option<String> },
    Unpin(PlaylistId),
    Play(PlaylistId),
    Sync,
}

#[derive(Serialize)]
struct PinBody<'a> {
    id: &'a PlaylistId,
    title: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    thumbnail: Option<&'a str>,
}

#[derive(Serialize)]
struct IdBody<'a> {
    id: &'a PlaylistId,
}

/// The GUI's copy of the offline status.
#[derive(Debug, Default)]
pub struct OfflineState {
    pub doc: Option<OfflineDoc>,
    /// The extension is off or missing (the last request failed).
    pub unavailable: Option<String>,
    loading: bool,
    /// An action is in flight (buttons disabled).
    pub busy: bool,
    next_refresh: Option<Instant>,
}

impl OfflineState {
    /// `true` when `id` is kept offline.
    pub fn pinned(&self, id: &PlaylistId) -> bool {
        self.doc.as_ref().is_some_and(|d| d.playlist(id).is_some())
    }

    /// Loads the status once, then again every few seconds while downloading.
    /// Returns the time of the next refresh, for a repaint.
    pub fn ensure(&mut self, net: &Net) -> Option<Instant> {
        let due = match (&self.doc, self.next_refresh) {
            _ if self.loading => false,
            (None, _) => self.unavailable.is_none(),
            (Some(_), Some(at)) => Instant::now() >= at,
            (Some(_), None) => false,
        };
        if due {
            self.loading = true;
            self.next_refresh = None;
            net.fetch(|c| Msg::Offline { done: None, result: c.ext_get(OFFLINE_ID, "/status") });
        }
        self.next_refresh
    }

    /// Forgets the status (reconnection, F5).
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn send(&mut self, net: &Net, action: OfflineAction) {
        self.busy = true;
        net.fetch(move |c| {
            let (done, result) = match &action {
                OfflineAction::Pin { id, title, thumbnail } => (
                    trf("Keeping {title} offline: downloading in the background", &[("title", (display(title)))]),
                    c.ext_put(OFFLINE_ID, "/pin", &PinBody { id, title, thumbnail: thumbnail.as_deref() }),
                ),
                OfflineAction::Unpin(id) => {
                    (tr("Removed from offline").to_owned(), c.ext_put(OFFLINE_ID, "/unpin", &IdBody { id }))
                }
                OfflineAction::Play(id) => {
                    (tr("Playing the offline copy").to_owned(), c.ext_put(OFFLINE_ID, "/play", &IdBody { id }))
                }
                OfflineAction::Sync => (
                    tr("Checking the playlists for new songs").to_owned(),
                    c.ext_put(OFFLINE_ID, "/sync", &serde_json::json!({})),
                ),
            };
            Msg::Offline { done: Some(done), result }
        });
    }

    /// Applies a response; returns the toast to show (`Err` = error toast).
    pub fn apply(
        &mut self,
        done: Option<String>,
        result: gengfi_model::Result<OfflineDoc>,
    ) -> Option<Result<String, String>> {
        self.loading = false;
        let acted = done.is_some();
        if acted {
            self.busy = false;
        }
        match result {
            Ok(doc) => {
                self.next_refresh = doc.busy().then(|| Instant::now() + BUSY_REFRESH);
                self.doc = Some(doc);
                self.unavailable = None;
                done.map(Ok)
            }
            Err(e) if acted => Some(Err(messages::error(&e))),
            Err(e) => {
                self.unavailable = Some(messages::error(&e));
                None
            }
        }
    }
}

fn display(title: &str) -> &str {
    if title.trim().is_empty() { tr("this playlist") } else { title }
}

/// "3 of 12 songs · 41 MB".
pub fn progress_text(p: &OfflinePlaylist) -> String {
    let songs = if p.synced_ms == 0 && p.tracks == 0 {
        tr("Reading the playlist…").to_owned()
    } else if p.downloaded >= p.tracks {
        trf("{tracks} songs, all offline", &[("tracks", &p.tracks.to_string())])
    } else {
        trf(
            "{downloaded} of {tracks} songs offline",
            &[("downloaded", &p.downloaded.to_string()), ("tracks", &p.tracks.to_string())],
        )
    };
    format!("{songs} · {}", size_text(p.bytes))
}

/// Human size in megabytes or gigabytes.
pub fn size_text(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{} {}", crate::format::decimal(bytes as f64 / 1e9), crate::format::byte_unit("GB"))
    } else {
        format!("{} {}", (bytes + 500_000) / 1_000_000, crate::format::byte_unit("MB"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_parsing_and_texts() {
        let doc: OfflineDoc = serde_json::from_value(serde_json::json!({
            "playlists": [{ "id": "PLx", "title": "Mix", "tracks": 12, "downloaded": 3, "bytes": 41_200_000, "synced_ms": 5 }],
            "total_bytes": 41_200_000,
            "max_bytes": 10_000_000_000u64,
            "current": "Downloading Song",
            "pending": 9
        }))
        .unwrap();
        let p = doc.playlist(&"PLx".into()).unwrap();
        assert_eq!(progress_text(p), "3 of 12 songs offline · 41 MB");
        assert!(doc.busy());
        let fresh = OfflinePlaylist { id: "PLy".into(), ..Default::default() };
        assert_eq!(progress_text(&fresh), "Reading the playlist… · 0 MB");
        let done =
            OfflinePlaylist { tracks: 2, downloaded: 2, bytes: 2_500_000_000, synced_ms: 1, ..Default::default() };
        assert_eq!(progress_text(&done), "2 songs, all offline · 2.5 GB");

        let mut state = OfflineState::default();
        assert!(!state.pinned(&"PLx".into()));
        assert_eq!(state.apply(None, Ok(doc.clone())), None);
        assert!(state.pinned(&"PLx".into()) && state.next_refresh.is_some());
        assert_eq!(
            state.apply(Some("ok".into()), Err(gengfi_model::GengfiError::network("down"))),
            Some(Err(messages::error(&gengfi_model::GengfiError::network("down"))))
        );
        assert!(state.doc.is_some(), "a failed action keeps the last status");
        state.apply(None, Err(gengfi_model::GengfiError::not_found("no such extension")));
        assert!(state.unavailable.is_some());
    }
}
