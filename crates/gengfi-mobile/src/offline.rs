//! Playlists kept offline, as the phone sees them: the `offline` extension
//! of the player service (the same one as on the computer) downloads their
//! songs in the background; they then play from the phone, without network.

use crate::i18n::tr;
use crate::net::{Msg, Net};
use gengfi_model::PlaylistId;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

/// Extension id of the offline playlists.
const ID: &str = "offline";
/// Status refresh while something is being downloaded.
const BUSY_REFRESH: Duration = Duration::from_secs(3);

/// One kept playlist of `GET /ext/offline/status`.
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

    /// Work is in progress (worth refreshing): downloading, songs waiting, or
    /// a playlist just kept whose songs aren't read yet.
    fn busy(&self) -> bool {
        self.current.is_some()
            || (self.pending > 0 && self.total_bytes < self.max_bytes && self.error.is_none())
            || self.playlists.iter().any(|p| p.synced_ms == 0)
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

/// The phone's copy of the offline status.
#[derive(Debug, Default)]
pub struct Offline {
    pub doc: Option<OfflineDoc>,
    /// The extension is off or missing (the last request failed).
    pub unavailable: Option<String>,
    /// An action is in flight (buttons disabled).
    pub busy: bool,
    loading: bool,
    next_refresh: Option<Instant>,
}

impl Offline {
    /// `true` when `id` is kept offline.
    pub fn pinned(&self, id: &PlaylistId) -> bool {
        self.doc.as_ref().is_some_and(|d| d.playlist(id).is_some())
    }

    /// Loads the status once, then again every few seconds while downloading.
    pub fn ensure(&mut self, net: &Net, ctx: &egui::Context) {
        let due = match (&self.doc, self.next_refresh) {
            _ if self.loading => false,
            (None, _) => self.unavailable.is_none(),
            (Some(_), Some(at)) => Instant::now() >= at,
            (Some(_), None) => false,
        };
        if due {
            self.loading = true;
            self.next_refresh = None;
            net.fetch(|c| Msg::Offline { done: None, result: c.ext_get(ID, "/status") });
        }
        if let Some(at) = self.next_refresh {
            ctx.request_repaint_after(at.saturating_duration_since(Instant::now()));
        }
    }

    pub fn send(&mut self, net: &Net, action: OfflineAction) {
        self.busy = true;
        net.fetch(move |c| {
            let (done, result) = match &action {
                OfflineAction::Pin { id, title, thumbnail } => (
                    tr("Downloading in the background"),
                    c.ext_put(ID, "/pin", &PinBody { id, title, thumbnail: thumbnail.as_deref() }),
                ),
                OfflineAction::Unpin(id) => (tr("Removed from offline"), c.ext_put(ID, "/unpin", &IdBody { id })),
                OfflineAction::Play(id) => (tr("Playing the offline copy"), c.ext_put(ID, "/play", &IdBody { id })),
                OfflineAction::Sync => {
                    (tr("Checking the playlists for new songs"), c.ext_put(ID, "/sync", &serde_json::json!({})))
                }
            };
            Msg::Offline { done: Some(done.to_owned()), result }
        });
    }

    /// Applies a response; returns the message to show.
    pub fn apply(&mut self, done: Option<String>, result: gengfi_model::Result<OfflineDoc>) -> Option<String> {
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
                done
            }
            Err(e) if acted => Some(e.message),
            Err(e) => {
                self.unavailable = Some(e.message);
                None
            }
        }
    }
}

/// "3 of 12 songs offline · 41 MB".
pub fn progress_text(p: &OfflinePlaylist) -> String {
    let songs = if p.synced_ms == 0 && p.tracks == 0 {
        tr("Reading the playlist…").to_owned()
    } else if p.downloaded >= p.tracks {
        tr("{tracks} songs, all offline").replace("{tracks}", &p.tracks.to_string())
    } else {
        tr("{downloaded} of {tracks} songs offline")
            .replace("{downloaded}", &p.downloaded.to_string())
            .replace("{tracks}", &p.tracks.to_string())
    };
    format!("{songs} · {}", size_text(p.bytes))
}

/// The download error as shown: without network, a plain sentence rather
/// than the resolver's technical message.
pub fn error_text(error: &str) -> &str {
    if crate::messages::no_network(error) {
        tr("No network: the downloads go on when you're back online.")
    } else {
        error
    }
}

/// Human size in MB / GB, the way the user's language writes it.
pub fn size_text(bytes: u64) -> String {
    size_in(crate::i18n::code(), bytes)
}

fn size_in(lang: &str, bytes: u64) -> String {
    let (number, unit) = if bytes >= 1_000_000_000 {
        (format!("{:.1}", bytes as f64 / 1e9), "GB")
    } else {
        (((bytes + 500_000) / 1_000_000).to_string(), "MB")
    };
    let number = if lang == "en" { number } else { number.replace('.', ",") };
    let unit = match (lang, unit) {
        ("fr", "GB") => "Go",
        ("fr", _) => "Mo",
        ("ru", "GB") => "ГБ",
        ("ru", _) => "МБ",
        _ => unit,
    };
    format!("{number} {unit}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_and_texts() {
        let doc: OfflineDoc = serde_json::from_value(serde_json::json!({
            "playlists": [{ "id": "PLx", "title": "Mix", "tracks": 12, "downloaded": 3, "bytes": 41_200_000, "synced_ms": 5 }],
            "total_bytes": 41_200_000,
            "max_bytes": 10_000_000_000u64,
            "current": "Song",
            "pending": 9
        }))
        .unwrap();
        assert_eq!(progress_text(doc.playlist(&"PLx".into()).unwrap()), "3 of 12 songs offline · 41 MB");
        let mut state = Offline::default();
        assert_eq!(state.apply(None, Ok(doc)), None);
        assert!(state.pinned(&"PLx".into()) && state.next_refresh.is_some());
        let failed = state.apply(Some("ok".into()), Err(gengfi_model::GengfiError::network("down")));
        assert_eq!(failed.as_deref(), Some("down"));
        assert!(state.doc.is_some(), "a failed action keeps the last status");
        let dns = "Couldn't download X: native:ios: io: failed to lookup address information";
        assert_eq!(error_text(dns), "No network: the downloads go on when you're back online.");
        assert_eq!(error_text("disk full"), "disk full");
    }

    #[test]
    fn sizes_are_written_like_the_user_s_language() {
        assert_eq!(size_in("en", 41_200_000), "41 MB");
        assert_eq!(size_in("en", 2_340_000_000), "2.3 GB");
        assert_eq!(size_in("fr", 41_200_000), "41 Mo");
        assert_eq!(size_in("fr", 2_340_000_000), "2,3 Go");
        assert_eq!(size_in("de", 2_340_000_000), "2,3 GB");
        assert_eq!(size_in("ru", 41_200_000), "41 МБ");
        assert_eq!(size_in("ru", 2_340_000_000), "2,3 ГБ");
    }
}
