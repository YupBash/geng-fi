//! Offline playlists: pinned playlists are downloaded completely into
//! [`AppPaths::offline_dir`](gengfi_model::paths::AppPaths::offline_dir) and
//! played from there, with or without a connection (the engine's resolver
//! reads the same index).
//!
//! A background thread does the network work one step at a time: sync a
//! playlist's track list (again every 6 hours, so added songs follow), then
//! download the missing tracks one by one, spaced out. Failed tracks are retried
//! later with a growing delay. The extension thread only answers HTTP:
//!
//! * `GET /status`: [`OfflineStatus`]
//! * `PUT /pin` `{"id", "title", "thumbnail"}`, `PUT /unpin` `{"id"}`
//! * `PUT /play` `{"id"}`: plays the playlist from the offline copy (answers the status)
//! * `PUT /sync`: re-reads every pinned playlist now
//!
//! Config (`[extensions.offline]`): `max_gb` (default 10), the space the
//! downloads may take.

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use gengfi_model::offline::{OfflineFile, OfflineIndex, PinnedPlaylist, file_name_for, safe_file_name};
use gengfi_model::service::Catalog;
use gengfi_model::time::now_ms;
use gengfi_model::{Command, ErrorKind, GengfiError, PlaylistId, Result, Track, VideoId};
use gengfi_plugin::{ExtHttpRequest, ExtHttpResponse, Extension, ExtensionContext, ExtensionManifest, Host};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub const ID: &str = "offline";
/// Default space the downloads may take.
const DEFAULT_MAX_GB: f64 = 10.0;
/// Playlist track lists are re-read this often.
const RESYNC_MS: u64 = 6 * 3600 * 1000;
/// Pause between two downloads (be gentle with YouTube).
const BETWEEN_STEPS: Duration = Duration::from_millis(1500);
/// Idle wait when there is nothing to do (a pin wakes the thread earlier).
const IDLE_WAIT: Duration = Duration::from_secs(60);
/// First retry delay of a failed track or sync, doubled each time.
const RETRY_BASE: Duration = Duration::from_secs(10 * 60);
const RETRY_MAX: Duration = Duration::from_secs(6 * 3600);
/// Addresses of a track the media server may refuse before the track waits.
const MAX_REFUSED: u32 = 2;
/// Largest playlist kept offline.
const MAX_TRACKS: usize = 1000;
/// Pages read when syncing a playlist (100 tracks each).
const MAX_PAGES: usize = 20;

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default)]
struct OfflineConfig {
    max_gb: f64,
}

impl Default for OfflineConfig {
    fn default() -> Self {
        Self { max_gb: DEFAULT_MAX_GB }
    }
}

/// One pinned playlist in [`OfflineStatus`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlaylistStatus {
    pub id: PlaylistId,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
    pub tracks: usize,
    pub downloaded: usize,
    pub bytes: u64,
    /// 0 while the track list was never read.
    pub synced_ms: u64,
}

/// Body of `GET /status`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OfflineStatus {
    pub playlists: Vec<PlaylistStatus>,
    pub total_bytes: u64,
    pub max_bytes: u64,
    /// What the background thread is doing right now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
    /// Last problem (cleared by the next success).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Tracks still to download.
    pub pending: usize,
}

#[derive(Default)]
struct WorkState {
    current: Option<String>,
    error: Option<String>,
    /// Retry time and failure count of failed tracks / syncs (key: video or playlist id).
    retry: HashMap<String, (Instant, u32)>,
}

impl WorkState {
    fn waiting(&self, key: &str, now: Instant) -> bool {
        self.retry.get(key).is_some_and(|(at, _)| now < *at)
    }

    fn failed(&mut self, key: &str, now: Instant, error: String) {
        let n = self.retry.get(key).map_or(0, |(_, n)| *n) + 1;
        let delay = RETRY_BASE.saturating_mul(1 << (n - 1).min(10)).min(RETRY_MAX);
        self.retry.insert(key.to_owned(), (now + delay, n));
        self.error = Some(error);
    }
}

/// State shared by the extension thread and the download thread.
struct Shared {
    dir: PathBuf,
    max_bytes: u64,
    index: Mutex<OfflineIndex>,
    work: Mutex<WorkState>,
    stop: AtomicBool,
}

impl Shared {
    fn new(dir: PathBuf, max_bytes: u64) -> Self {
        let index = OfflineIndex::load(&dir);
        Self { dir, max_bytes, index: Mutex::new(index), work: Mutex::default(), stop: AtomicBool::new(false) }
    }

    /// Saves the index (called with the lock held, so writes never interleave).
    fn save(&self, index: &OfflineIndex) {
        if let Err(e) = index.save(&self.dir) {
            tracing::warn!("offline: cannot save the index: {e}");
        }
    }

    fn remove_files(&self, names: Vec<String>) {
        for name in names {
            if let Some(safe) = safe_file_name(&name) {
                let _ = std::fs::remove_file(self.dir.join(safe));
            }
        }
    }

    fn status(&self) -> OfflineStatus {
        let index = self.index.lock();
        let work = self.work.lock();
        let playlists = index
            .playlists
            .iter()
            .map(|p| {
                let (downloaded, bytes) = index.progress(p);
                PlaylistStatus {
                    id: p.id.clone(),
                    title: p.title.clone(),
                    thumbnail: p.thumbnail.clone(),
                    tracks: unique_count(&p.tracks),
                    downloaded,
                    bytes,
                    synced_ms: p.synced_ms,
                }
            })
            .collect();
        let pending = index.wanted().iter().filter(|v| !index.files.contains_key(v.as_str())).count();
        OfflineStatus {
            playlists,
            total_bytes: index.total_bytes(),
            max_bytes: self.max_bytes,
            current: work.current.clone(),
            error: work.error.clone(),
            pending,
        }
    }

    fn pin(&self, id: PlaylistId, title: String, thumbnail: Option<String>) {
        let mut index = self.index.lock();
        if index.playlist(&id).is_some() {
            return;
        }
        index.playlists.push(PinnedPlaylist { id, title, thumbnail, pinned_ms: now_ms(), ..Default::default() });
        self.save(&index);
    }

    fn unpin(&self, id: &PlaylistId) -> bool {
        let mut index = self.index.lock();
        let before = index.playlists.len();
        index.playlists.retain(|p| p.id != *id);
        if index.playlists.len() == before {
            return false;
        }
        let unused = index.drop_unused();
        self.save(&index);
        drop(index);
        self.remove_files(unused);
        true
    }

    /// Asks for every playlist to be read again.
    fn resync_all(&self) {
        let mut index = self.index.lock();
        index.playlists.iter_mut().for_each(|p| p.synced_ms = 0);
        self.save(&index);
        let mut work = self.work.lock();
        work.retry.clear();
        work.error = None;
    }
}

fn unique_count(tracks: &[Track]) -> usize {
    let mut seen = std::collections::HashSet::new();
    tracks.iter().filter(|t| seen.insert(&t.video_id)).count()
}

/// Every track of a playlist (all pages, up to [`MAX_TRACKS`]).
fn fetch_tracks(catalog: &dyn Catalog, id: &PlaylistId) -> Result<(String, Vec<Track>)> {
    let liked = id.as_str() == PlaylistId::LIKED_MUSIC;
    let page = |c: Option<&str>| if liked { catalog.liked_songs(c) } else { catalog.playlist(id, c) };
    let first = page(None)?;
    let title = first.title.clone();
    let mut tracks = first.tracks;
    let mut next = first.continuation;
    let mut pages = 1;
    while let Some(token) = next.take() {
        if tracks.len() >= MAX_TRACKS || pages >= MAX_PAGES {
            break;
        }
        let more = page(Some(&token))?;
        if more.tracks.is_empty() {
            break;
        }
        tracks.extend(more.tracks);
        next = more.continuation;
        pages += 1;
    }
    // Greyed-out tracks are skipped, unless the parser flagged none as
    // available (same rule as the engine).
    let honor_flag = tracks.iter().any(|t| t.available);
    tracks.retain(|t| (t.available || !honor_flag) && !t.video_id.is_empty());
    tracks.truncate(MAX_TRACKS);
    Ok((title, tracks))
}

/// One unit of background work. Returns `false` when there was nothing to do.
fn step(host: &dyn Host, shared: &Shared, now: Instant) -> bool {
    // 1. A playlist whose track list is missing or old.
    let due = {
        let index = shared.index.lock();
        let work = shared.work.lock();
        let wall = now_ms();
        index
            .playlists
            .iter()
            .find(|p| {
                (p.synced_ms == 0 || wall.saturating_sub(p.synced_ms) > RESYNC_MS) && !work.waiting(p.id.as_str(), now)
            })
            .map(|p| (p.id.clone(), p.title.clone()))
    };
    if let Some((id, title)) = due {
        shared.work.lock().current = Some(format!("Reading {}", if title.is_empty() { id.as_str() } else { &title }));
        let result = fetch_tracks(&*host.catalog(), &id);
        let mut work = shared.work.lock();
        work.current = None;
        match result {
            Ok((fetched_title, tracks)) => {
                work.retry.remove(id.as_str());
                drop(work);
                let mut index = shared.index.lock();
                let Some(p) = index.playlists.iter_mut().find(|p| p.id == id) else { return true };
                if p.title.is_empty() && !fetched_title.is_empty() {
                    p.title = fetched_title;
                }
                p.tracks = tracks;
                p.synced_ms = now_ms().max(1);
                let unused = index.drop_unused();
                shared.save(&index);
                drop(index);
                shared.remove_files(unused);
            }
            Err(e) => {
                let name = if title.is_empty() { id.as_str().to_owned() } else { title };
                work.failed(id.as_str(), now, format!("Couldn't read {name}: {}", e.message));
            }
        }
        return true;
    }

    // 2. The next missing track.
    let next = {
        let index = shared.index.lock();
        let work = shared.work.lock();
        if index.total_bytes() >= shared.max_bytes {
            None
        } else {
            index.wanted().into_iter().find(|v| !index.files.contains_key(v.as_str()) && !work.waiting(v.as_str(), now))
        }
    };
    let Some(video_id) = next else {
        let index = shared.index.lock();
        let full = index.total_bytes() >= shared.max_bytes
            && index.wanted().iter().any(|v| !index.files.contains_key(v.as_str()));
        drop(index);
        if full {
            shared.work.lock().error = Some(format!(
                "The offline space is full ({:.1} GB): remove a playlist or raise max_gb",
                shared.max_bytes as f64 / 1e9
            ));
        }
        return false;
    };
    let title = track_title(shared, &video_id);
    shared.work.lock().current = Some(format!("Downloading {title}"));
    let result = download(host, shared, &video_id);
    let mut work = shared.work.lock();
    work.current = None;
    match result {
        Ok(()) => {
            work.retry.remove(video_id.as_str());
            // Keep the message while another track still waits for its retry.
            if work.retry.is_empty() {
                work.error = None;
            }
        }
        Err(e) => {
            tracing::debug!("offline: {video_id} failed: {e}");
            work.failed(video_id.as_str(), now, format!("Couldn't download {title}: {}", e.message));
        }
    }
    true
}

fn track_title(shared: &Shared, id: &VideoId) -> String {
    let index = shared.index.lock();
    index
        .playlists
        .iter()
        .flat_map(|p| p.tracks.iter())
        .find(|t| t.video_id == *id)
        .map_or_else(|| id.as_str().to_owned(), |t| t.display_line())
}

fn download(host: &dyn Host, shared: &Shared, id: &VideoId) -> Result<()> {
    std::fs::create_dir_all(&shared.dir)?;
    let mut refused = 0;
    let (stream, name, path, bytes) = loop {
        let stream = host.resolve_stream(id)?;
        if stream.local_path.is_some() {
            return Err(GengfiError::internal("the resolver returned a local copy"));
        }
        let name = file_name_for(&stream);
        let path = shared.dir.join(&name);
        match host.download_stream(&stream, &path) {
            Ok(bytes) => break (stream, name, path, bytes),
            // The next address is asked for another way (see `StreamResolver::refused`).
            Err(e) if e.kind == ErrorKind::StreamExpired && refused < MAX_REFUSED => refused += 1,
            Err(e) => return Err(e),
        }
    };
    let mut index = shared.index.lock();
    if !index.wanted().contains(id) {
        // Unpinned meanwhile.
        drop(index);
        let _ = std::fs::remove_file(&path);
        return Ok(());
    }
    let stream = gengfi_model::StreamInfo { url: String::new(), headers: Vec::new(), expires_at: None, ..stream };
    index.files.insert(id.as_str().to_owned(), OfflineFile { file: name, bytes, stream, downloaded_ms: now_ms() });
    shared.save(&index);
    Ok(())
}

fn run_worker(host: Arc<dyn Host>, shared: Arc<Shared>, wake: Receiver<()>) {
    loop {
        if shared.stop.load(Ordering::Relaxed) {
            return;
        }
        let busy = step(&*host, &shared, Instant::now());
        match wake.recv_timeout(if busy { BETWEEN_STEPS } else { IDLE_WAIT }) {
            Ok(()) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

#[derive(Deserialize)]
struct PinBody {
    id: PlaylistId,
    #[serde(default)]
    title: String,
    #[serde(default)]
    thumbnail: Option<String>,
}

#[derive(Deserialize)]
struct IdBody {
    id: PlaylistId,
}

/// The `offline` extension.
pub struct Offline {
    shared: Option<Arc<Shared>>,
    wake: Option<Sender<()>>,
    /// Tests: no background thread, a custom directory.
    test_dir: Option<PathBuf>,
}

impl Offline {
    pub fn new() -> Self {
        Self { shared: None, wake: None, test_dir: None }
    }

    pub fn factory() -> Box<dyn Extension> {
        Box::new(Self::new())
    }

    fn wake(&self) {
        if let Some(tx) = &self.wake {
            let _ = tx.try_send(());
        }
    }

    fn play(&self, ctx: &ExtensionContext, id: &PlaylistId) -> Result<()> {
        let shared = self.shared.as_ref().ok_or_else(|| GengfiError::internal("not started"))?;
        let (title, tracks) = {
            let index = shared.index.lock();
            let p = index.playlist(id).ok_or_else(|| GengfiError::not_found("this playlist is not kept offline"))?;
            // Downloaded tracks only when some are missing, so nothing stalls offline.
            let local: Vec<Track> =
                p.tracks.iter().filter(|t| index.files.contains_key(t.video_id.as_str())).cloned().collect();
            (p.title.clone(), if local.is_empty() { p.tracks.clone() } else { local })
        };
        if tracks.is_empty() {
            return Err(GengfiError::invalid("nothing downloaded yet"));
        }
        ctx.dispatch(Command::PlayTracks { tracks, start_index: 0, origin_title: Some(title) })
    }
}

impl Default for Offline {
    fn default() -> Self {
        Self::new()
    }
}

fn error_response(e: &GengfiError) -> ExtHttpResponse {
    let status = match e.kind {
        gengfi_model::ErrorKind::InvalidInput => 400,
        gengfi_model::ErrorKind::NotFound => 404,
        _ => 500,
    };
    ExtHttpResponse::text(status, &e.message)
}

impl Extension for Offline {
    fn manifest(&self) -> ExtensionManifest {
        ExtensionManifest::new(ID, "Offline playlists", env!("CARGO_PKG_VERSION"))
            .description("Keeps the playlists you pin on disk, to listen without a connection")
            .author("Geng-fi")
    }

    fn start(&mut self, ctx: &ExtensionContext) -> Result<()> {
        let cfg: OfflineConfig = ctx.config_as()?;
        let max_bytes = (cfg.max_gb.clamp(0.1, 10_000.0) * 1e9) as u64;
        let dir = self.test_dir.clone().unwrap_or_else(|| ctx.host().paths().offline_dir());
        let shared = Arc::new(Shared::new(dir, max_bytes));
        self.shared = Some(shared.clone());
        if self.test_dir.is_none() {
            let (tx, rx) = crossbeam_channel::bounded(1);
            let host = ctx.host().clone();
            std::thread::Builder::new()
                .name("gengfi-offline".into())
                .stack_size(256 * 1024)
                .spawn(move || run_worker(host, shared, rx))
                .map_err(|e| GengfiError::internal(format!("cannot start the download thread: {e}")))?;
            self.wake = Some(tx);
        }
        Ok(())
    }

    fn on_http(&mut self, ctx: &ExtensionContext, req: &ExtHttpRequest) -> Option<ExtHttpResponse> {
        let shared = self.shared.clone()?;
        let put = matches!(req.method.as_str(), "PUT" | "POST");
        Some(match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/status" | "/") => ExtHttpResponse::json(&shared.status()),
            (_, "/pin") if put => match req.json::<PinBody>() {
                Ok(b) if !b.id.as_str().is_empty() => {
                    shared.pin(b.id, b.title, b.thumbnail);
                    self.wake();
                    ExtHttpResponse::json(&shared.status())
                }
                Ok(_) => ExtHttpResponse::text(400, "missing playlist id"),
                Err(e) => error_response(&e),
            },
            (_, "/unpin") if put => match req.json::<IdBody>() {
                Ok(b) if shared.unpin(&b.id) => ExtHttpResponse::json(&shared.status()),
                Ok(_) => ExtHttpResponse::text(404, "this playlist is not kept offline"),
                Err(e) => error_response(&e),
            },
            (_, "/play") if put => match req.json::<IdBody>().and_then(|b| self.play(ctx, &b.id)) {
                Ok(()) => ExtHttpResponse::json(&shared.status()),
                Err(e) => error_response(&e),
            },
            (_, "/sync") if put => {
                shared.resync_all();
                self.wake();
                ExtHttpResponse::json(&shared.status())
            }
            _ => ExtHttpResponse::not_found(),
        })
    }

    fn stop(&mut self, _ctx: &ExtensionContext) {
        if let Some(shared) = &self.shared {
            shared.stop.store(true, Ordering::Relaxed);
        }
        // Dropping the sender ends the thread's wait right away.
        self.wake = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_plugin::testing::MockHost;
    use serde_json::json;

    struct Fixture {
        host: Arc<MockHost>,
        ctx: ExtensionContext,
        ext: Offline,
        dir: PathBuf,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn fixture(tag: &str, config: serde_json::Value) -> Fixture {
        let dir = std::env::temp_dir().join(format!("gengfi-offline-ext-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let host = MockHost::new();
        let ctx = ExtensionContext::new(host.clone(), ID, config, dir.join("data"));
        let mut ext = Offline { test_dir: Some(dir.join("offline")), ..Offline::new() };
        ext.start(&ctx).unwrap();
        Fixture { host, ctx, ext, dir }
    }

    fn call(f: &mut Fixture, path: &str, body: serde_json::Value) -> ExtHttpResponse {
        let req = ExtHttpRequest {
            method: if body.is_null() { "GET" } else { "PUT" }.into(),
            path: path.into(),
            body: if body.is_null() { Vec::new() } else { serde_json::to_vec(&body).unwrap() },
            ..Default::default()
        };
        f.ext.on_http(&f.ctx, &req).expect("routed")
    }

    fn status(f: &mut Fixture) -> OfflineStatus {
        serde_json::from_slice(&call(f, "/status", serde_json::Value::Null).body).unwrap()
    }

    fn run_steps(f: &Fixture, n: usize) {
        let shared = f.ext.shared.clone().unwrap();
        for _ in 0..n {
            step(&*f.host, &shared, Instant::now());
        }
    }

    #[test]
    fn pin_sync_download_play_and_unpin() {
        let mut f = fixture("flow", json!({}));
        assert_eq!(status(&mut f), OfflineStatus { max_bytes: 10_000_000_000, ..Default::default() });

        let s: OfflineStatus =
            serde_json::from_slice(&call(&mut f, "/pin", json!({ "id": "PLx", "title": "" })).body).unwrap();
        assert_eq!(s.playlists.len(), 1);
        assert_eq!(s.playlists[0].synced_ms, 0);

        // Step 1 reads the track list (MockCatalog: two tracks), the next two
        // download them, then there is nothing left to do.
        run_steps(&f, 1);
        let s = status(&mut f);
        assert_eq!((s.playlists[0].title.as_str(), s.playlists[0].tracks, s.pending), ("Mock playlist", 2, 2));
        run_steps(&f, 2);
        let s = status(&mut f);
        assert_eq!((s.playlists[0].downloaded, s.playlists[0].bytes, s.pending, s.total_bytes), (2, 8, 0, 8));
        assert_eq!(*f.host.downloads.lock(), ["aaaaaaaaaaa", "bbbbbbbbbbb"]);
        assert!(!step(&*f.host, f.ext.shared.as_ref().unwrap(), Instant::now()));

        // The engine's resolver finds the copies through the shared index.
        let offline = f.dir.join("offline");
        let index = OfflineIndex::load(&offline);
        let local = index.stream_for(&offline, &"aaaaaaaaaaa".into()).expect("local copy");
        assert!(local.url.is_empty() && local.local_path.is_some());

        assert_eq!(call(&mut f, "/play", json!({ "id": "PLx" })).status, 200);
        match f.host.take_commands().last() {
            Some(Command::PlayTracks { tracks, origin_title, .. }) => {
                assert_eq!(tracks.len(), 2);
                assert_eq!(origin_title.as_deref(), Some("Mock playlist"));
            }
            other => panic!("unexpected {other:?}"),
        }

        // Pinning twice is harmless; unpinning deletes the files.
        call(&mut f, "/pin", json!({ "id": "PLx", "title": "Again" }));
        assert_eq!(status(&mut f).playlists.len(), 1);
        assert_eq!(call(&mut f, "/unpin", json!({ "id": "PLx" })).status, 200);
        assert_eq!(status(&mut f).total_bytes, 0);
        assert!(!offline.join("aaaaaaaaaaa-140.m4a").exists());
        assert_eq!(call(&mut f, "/unpin", json!({ "id": "PLx" })).status, 404);
        assert_eq!(call(&mut f, "/play", json!({ "id": "PLx" })).status, 404);
    }

    /// The media server refuses the address of a song: another one is asked for
    /// at once, but not forever.
    #[test]
    fn a_refused_download_is_tried_again_at_once() {
        let mut f = fixture("refused", json!({}));
        *f.host.refused_downloads.lock() = 2;
        call(&mut f, "/pin", json!({ "id": "PLx", "title": "Mix" }));
        run_steps(&f, 2);
        let s = status(&mut f);
        assert_eq!((s.playlists[0].downloaded, s.error), (1, None));
        assert_eq!(*f.host.downloads.lock(), ["aaaaaaaaaaa"; 3]);

        *f.host.refused_downloads.lock() = u32::MAX;
        run_steps(&f, 1);
        let s = status(&mut f);
        assert_eq!((s.playlists[0].downloaded, s.pending), (1, 1));
        assert!(s.error.as_deref().is_some_and(|e| e.contains("Couldn't download")), "{:?}", s.error);
        assert_eq!(f.host.downloads.lock().len(), 6);
    }

    #[test]
    fn failures_are_retried_later_and_space_is_limited() {
        let mut f = fixture("limits", json!({ "max_gb": 0.1 }));
        f.host.failing_downloads.lock().push("aaaaaaaaaaa".into());
        call(&mut f, "/pin", json!({ "id": "PLx", "title": "Mix" }));
        run_steps(&f, 3);
        let s = status(&mut f);
        assert_eq!((s.playlists[0].downloaded, s.pending), (1, 1));
        assert!(s.error.as_deref().is_some_and(|e| e.contains("Couldn't download")), "{:?}", s.error);
        // The failed track waits for its retry delay instead of looping.
        assert!(!step(&*f.host, f.ext.shared.as_ref().unwrap(), Instant::now()));
        assert_eq!(f.host.downloads.lock().len(), 2);
        // ... and is tried again once the delay is over.
        step(&*f.host, f.ext.shared.as_ref().unwrap(), Instant::now() + RETRY_BASE + Duration::from_secs(1));
        assert_eq!(f.host.downloads.lock().len(), 3);

        // A full space stops the downloads with an explanation.
        let shared = f.ext.shared.clone().unwrap();
        let tiny = Shared::new(f.dir.join("offline"), 4);
        drop(shared);
        assert!(!step(&*f.host, &tiny, Instant::now() + RETRY_BASE * 4));
        assert!(tiny.work.lock().error.as_deref().is_some_and(|e| e.contains("full")));

        assert_eq!(call(&mut f, "/pin", json!({ "title": "no id" })).status, 400);
        assert_eq!(call(&mut f, "/unknown", json!({})).status, 404);
    }
}
