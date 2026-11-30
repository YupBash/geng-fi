//! Playlists kept for offline listening: the on-disk index shared by the
//! `offline` extension (which downloads) and the engine's resolver (which plays
//! the local copies).
//!
//! Layout of [`crate::paths::AppPaths::offline_dir`]: `index.json` plus one
//! audio file per track (`<video id>-<itag>.<ext>`).

use crate::ids::{PlaylistId, VideoId};
use crate::media::Track;
use crate::stream::StreamInfo;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

/// Name of the index file inside the offline directory.
pub const INDEX_FILE: &str = "index.json";

/// A playlist the user asked to keep offline.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PinnedPlaylist {
    pub id: PlaylistId,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
    /// Tracks of the playlist at the last sync, in playlist order.
    pub tracks: Vec<Track>,
    pub pinned_ms: u64,
    /// Last successful sync with YouTube Music (0 = never).
    pub synced_ms: u64,
}

/// One downloaded track.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OfflineFile {
    /// File name inside the offline directory.
    pub file: String,
    pub bytes: u64,
    /// Stream description at download time (`url` and headers cleared).
    pub stream: StreamInfo,
    pub downloaded_ms: u64,
}

/// `index.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OfflineIndex {
    pub playlists: Vec<PinnedPlaylist>,
    /// Downloaded tracks by video id.
    pub files: BTreeMap<String, OfflineFile>,
}

impl OfflineIndex {
    /// Reads `<dir>/index.json`; a missing or unreadable index is empty.
    pub fn load(dir: &Path) -> Self {
        std::fs::read(dir.join(INDEX_FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// Writes `<dir>/index.json` atomically (temp file + rename).
    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let tmp = dir.join(format!("{INDEX_FILE}.tmp"));
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, dir.join(INDEX_FILE))
    }

    pub fn playlist(&self, id: &PlaylistId) -> Option<&PinnedPlaylist> {
        self.playlists.iter().find(|p| p.id == *id)
    }

    /// The local stream for `id` when its file is complete on disk.
    pub fn stream_for(&self, dir: &Path, id: &VideoId) -> Option<StreamInfo> {
        let f = self.files.get(id.as_str())?;
        let path = dir.join(safe_file_name(&f.file)?);
        let len = std::fs::metadata(&path).ok()?.len();
        (len == f.bytes && len > 0).then(|| StreamInfo {
            url: String::new(),
            headers: Vec::new(),
            expires_at: None,
            resolver: "offline".into(),
            local_path: Some(path),
            ..f.stream.clone()
        })
    }

    /// Video ids of every pinned track, without duplicates, in pin order.
    pub fn wanted(&self) -> Vec<VideoId> {
        let mut seen = HashSet::new();
        self.playlists
            .iter()
            .flat_map(|p| p.tracks.iter())
            .filter(|t| !t.video_id.is_empty() && seen.insert(t.video_id.clone()))
            .map(|t| t.video_id.clone())
            .collect()
    }

    /// Removes the files no pinned playlist needs any more; returns the file
    /// names to delete from disk.
    pub fn drop_unused(&mut self) -> Vec<String> {
        let wanted: HashSet<String> = self.wanted().into_iter().map(|v| v.as_str().to_owned()).collect();
        let unused: Vec<String> = self.files.keys().filter(|k| !wanted.contains(*k)).cloned().collect();
        unused.into_iter().filter_map(|k| self.files.remove(&k)).map(|f| f.file).collect()
    }

    /// Total size of the downloaded files.
    pub fn total_bytes(&self) -> u64 {
        self.files.values().map(|f| f.bytes).sum()
    }

    /// Downloaded tracks of a playlist and their size.
    pub fn progress(&self, playlist: &PinnedPlaylist) -> (usize, u64) {
        let mut seen = HashSet::new();
        playlist
            .tracks
            .iter()
            .filter(|t| seen.insert(t.video_id.clone()))
            .filter_map(|t| self.files.get(t.video_id.as_str()))
            .fold((0, 0), |(n, b), f| (n + 1, b + f.bytes))
    }
}

/// `name` when it is a plain file name (no directory part), so an edited index
/// can never point outside the offline directory.
pub fn safe_file_name(name: &str) -> Option<PathBuf> {
    let ok = !name.is_empty() && !name.contains(['/', '\\', ':']) && name != "." && name != ".." && name != INDEX_FILE;
    ok.then(|| PathBuf::from(name))
}

/// File name for a downloaded stream.
pub fn file_name_for(stream: &StreamInfo) -> String {
    let clean = |s: &str| s.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).collect::<String>();
    let ext = stream.container.extension().unwrap_or("bin");
    format!("{}.{}", clean(&stream.cache_key()), clean(ext))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::ArtistRef;
    use crate::stream::{AudioCodec, Container};

    fn track(id: &str) -> Track {
        Track {
            video_id: id.into(),
            title: format!("T {id}"),
            artists: vec![ArtistRef { name: "A".into(), id: None }],
            ..Default::default()
        }
    }

    #[test]
    fn index_round_trip_streams_and_cleanup() {
        let dir = std::env::temp_dir().join(format!("gengfi-offline-index-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let stream = StreamInfo {
            video_id: "aaaaaaaaaaa".into(),
            url: "https://example.invalid/x".into(),
            codec: AudioCodec::Aac,
            container: Container::Mp4,
            itag: Some(140),
            loudness_db: Some(-3.0),
            ..Default::default()
        };
        let name = file_name_for(&stream);
        assert_eq!(name, "aaaaaaaaaaa-140.m4a");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(&name), b"0123456789").unwrap();

        let mut index = OfflineIndex {
            playlists: vec![
                PinnedPlaylist {
                    id: "PL1".into(),
                    tracks: vec![track("aaaaaaaaaaa"), track("bbbbbbbbbbb")],
                    ..Default::default()
                },
                PinnedPlaylist { id: "PL2".into(), tracks: vec![track("aaaaaaaaaaa")], ..Default::default() },
            ],
            files: BTreeMap::new(),
        };
        index.files.insert(
            "aaaaaaaaaaa".into(),
            OfflineFile { file: name.clone(), bytes: 10, stream: stream.clone(), downloaded_ms: 1 },
        );
        index.files.insert(
            "zzzzzzzzzzz".into(),
            OfflineFile { file: "zzzzzzzzzzz-140.m4a".into(), bytes: 5, ..Default::default() },
        );
        index.save(&dir).unwrap();
        let back = OfflineIndex::load(&dir);
        assert_eq!(back, index);

        let local = back.stream_for(&dir, &"aaaaaaaaaaa".into()).unwrap();
        assert_eq!(local.local_path.as_deref(), Some(dir.join(&name).as_path()));
        assert!(local.url.is_empty() && local.expires_at.is_none());
        assert_eq!(local.loudness_db, Some(-3.0));
        // Not downloaded, or the file is missing / truncated.
        assert!(back.stream_for(&dir, &"bbbbbbbbbbb".into()).is_none());
        assert!(back.stream_for(&dir, &"zzzzzzzzzzz".into()).is_none());

        assert_eq!(index.wanted().len(), 2);
        assert_eq!(index.progress(&index.playlists[0]), (1, 10));
        assert_eq!(index.drop_unused(), vec!["zzzzzzzzzzz-140.m4a".to_owned()]);
        assert_eq!(index.total_bytes(), 10);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_names_stay_inside_the_directory() {
        assert!(safe_file_name("abc-140.m4a").is_some());
        for bad in ["", "..", "../x.m4a", "a/b", "a\\b", "C:x", INDEX_FILE] {
            assert!(safe_file_name(bad).is_none(), "{bad}");
        }
    }
}
