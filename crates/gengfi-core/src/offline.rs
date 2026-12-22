//! Playback of tracks kept offline: [`OfflineResolver`] answers with the local
//! copy listed in the offline index (written by the `offline` extension) and
//! asks the wrapped resolver otherwise.

use gengfi_model::offline::{INDEX_FILE, OfflineIndex};
use gengfi_model::service::StreamResolver;
use gengfi_model::{Result, StreamInfo, StreamPreferences, VideoId};
use parking_lot::Mutex;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

/// Resolver decorator serving offline copies first.
pub struct OfflineResolver {
    inner: Arc<dyn StreamResolver>,
    dir: PathBuf,
    /// Index and the modification time it was read at.
    index: Mutex<(Option<SystemTime>, OfflineIndex)>,
}

impl OfflineResolver {
    pub fn new(inner: Arc<dyn StreamResolver>, dir: PathBuf) -> Arc<Self> {
        Arc::new(Self { inner, dir, index: Mutex::new((None, OfflineIndex::default())) })
    }

    /// The local copy of `id`, re-reading the index when it changed on disk.
    pub fn local(&self, id: &VideoId) -> Option<StreamInfo> {
        let mtime = std::fs::metadata(self.dir.join(INDEX_FILE)).and_then(|m| m.modified()).ok();
        let mut cached = self.index.lock();
        if cached.0 != mtime {
            *cached = (mtime, if mtime.is_some() { OfflineIndex::load(&self.dir) } else { OfflineIndex::default() });
        }
        cached.1.stream_for(&self.dir, id)
    }
}

impl StreamResolver for OfflineResolver {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn resolve(&self, id: &VideoId, prefs: &StreamPreferences) -> Result<StreamInfo> {
        match self.local(id) {
            Some(stream) => Ok(stream),
            None => self.inner.resolve(id, prefs),
        }
    }

    fn refused(&self, stream: &StreamInfo) {
        self.inner.refused(stream);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::MockResolver;
    use gengfi_model::offline::OfflineFile;

    #[test]
    fn the_network_resolver_is_told_of_a_refused_stream() {
        let inner = MockResolver::new();
        let resolver = OfflineResolver::new(inner.clone(), std::env::temp_dir().join("gengfi-no-offline-copies"));
        let id = VideoId::new("aaaaaaaaaaa");
        resolver.refused(&StreamInfo { video_id: id.clone(), ..Default::default() });
        assert_eq!(*inner.refused.lock(), [id]);
    }

    #[test]
    fn local_copies_first_then_the_network() {
        let dir = std::env::temp_dir().join(format!("gengfi-offline-resolver-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let inner = MockResolver::new();
        let resolver = OfflineResolver::new(inner.clone(), dir.clone());
        let id: VideoId = "aaaaaaaaaaa".into();
        let prefs = StreamPreferences::default();

        // No index yet: the network resolver answers.
        assert!(resolver.resolve(&id, &prefs).unwrap().local_path.is_none());
        assert_eq!(inner.calls_for("aaaaaaaaaaa"), 1);

        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.m4a"), b"abcd").unwrap();
        let mut index = OfflineIndex::default();
        index.files.insert(
            id.as_str().to_owned(),
            OfflineFile { file: "a.m4a".into(), bytes: 4, stream: StreamInfo::default(), downloaded_ms: 0 },
        );
        index.save(&dir).unwrap();
        let local = resolver.resolve(&id, &prefs).unwrap();
        assert_eq!(local.local_path, Some(dir.join("a.m4a")));
        assert_eq!(local.resolver, "offline");
        assert_eq!(inner.calls_for("aaaaaaaaaaa"), 1, "no network for an offline track");

        // The index is removed (playlist unpinned): back to the network.
        std::fs::remove_file(dir.join(INDEX_FILE)).unwrap();
        assert!(resolver.resolve(&id, &prefs).unwrap().local_path.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
