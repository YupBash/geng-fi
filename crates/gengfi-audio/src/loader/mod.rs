//! Disk-backed sparse stream loader.
//!
//! A [`StreamLoader`] downloads a remote stream with HTTP range requests into a
//! temporary file on a background thread, tracking downloaded byte ranges.
//! [`StreamReader`]s read from that file and block until the bytes they need are
//! present, steering the downloader to their position (priority fetch on seek).
//! Only small fixed buffers live in RAM; completed downloads are moved into the
//! persistent [`AudioCache`] so the next play reads the file directly.

mod cache;
mod download;
mod rangeset;
mod reader;

pub use cache::AudioCache;
pub use rangeset::RangeSet;
pub use reader::{InterruptSlot, ReadError, StreamReader, read_error_of};

use crate::config::AudioConfig;
use gengfi_model::{GengfiError, Result, StreamInfo};
use parking_lot::{Condvar, Mutex};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

/// Partial files older than this are considered leftovers of a crash and deleted.
const STALE_PARTIAL_AGE: Duration = Duration::from_secs(3600);
const DOWNLOAD_STACK: usize = 512 * 1024;
const UNKNOWN: u64 = u64::MAX;

/// Shared settings for every loader of an engine: HTTP agent (connection
/// pooling), cache, temp directory and request size.
#[derive(Clone)]
pub struct LoaderContext {
    agent: ureq::Agent,
    cache: Option<Arc<AudioCache>>,
    temp_dir: PathBuf,
    chunk: u64,
}

impl LoaderContext {
    /// Builds the context from the audio config. Cache problems (unwritable
    /// directory) disable the cache with a warning instead of failing.
    pub fn new(config: &AudioConfig) -> Self {
        let cache = match (&config.cache_dir, config.cache_max_bytes()) {
            (Some(dir), Some(max)) => match AudioCache::new(dir, max) {
                Ok(c) => Some(Arc::new(c)),
                Err(e) => {
                    tracing::warn!(dir = %dir.display(), error = %e, "audio cache disabled");
                    None
                }
            },
            _ => None,
        };
        let temp_dir = match &config.cache_dir {
            Some(dir) => dir.join("partial"),
            None => std::env::temp_dir().join("gengfi-audio"),
        };
        if let Err(e) = fs::create_dir_all(&temp_dir) {
            tracing::warn!(dir = %temp_dir.display(), error = %e, "cannot create audio temp dir");
        }
        clean_stale_partials(&temp_dir);
        Self { agent: download::make_agent(config.proxy.as_deref()), cache, temp_dir, chunk: config.chunk_bytes() }
    }

    /// Downloads `info` completely into `dest` (through a `.part` file next
    /// to it, renamed at the end), bypassing the cache. Blocks; returns the size.
    pub fn download_to(&self, info: &StreamInfo, dest: &Path, timeout: Duration) -> Result<u64> {
        if info.url.is_empty() {
            return Err(GengfiError::invalid("stream has no URL"));
        }
        let part = dest.with_extension("part");
        fs::File::create(&part).map_err(|e| GengfiError::io(format!("cannot create {}: {e}", part.display())))?;
        let total = info.content_length.filter(|&l| l > 0);
        let shared = Arc::new(Shared::new(part.clone(), total, true));
        let job = download::Job {
            shared: shared.clone(),
            agent: self.agent.clone(),
            url: info.url.clone(),
            headers: info.headers.clone(),
            chunk: self.chunk,
            cache: None,
        };
        let loader = StreamLoader { shared, thread: None, cached: false };
        let result = std::thread::Builder::new()
            .name("gengfi-offline-dl".into())
            .stack_size(DOWNLOAD_STACK)
            .spawn(move || download::run(job))
            .map_err(|e| GengfiError::internal(format!("cannot spawn download thread: {e}")))
            .and_then(|thread| {
                let done = loader.wait_complete(timeout);
                if done.is_ok() {
                    // Complete: the thread is returning, release its file handle.
                    let _ = thread.join();
                }
                done
            });
        let len = loader.total_bytes().unwrap_or(0);
        // Dropping the loader cancels a failed download (never joined, so a
        // stalled connection cannot block the caller).
        drop(loader);
        let finished = result.and_then(|()| match fs::metadata(&part) {
            Ok(m) if m.len() > 0 && total.is_none_or(|t| t == m.len()) => Ok(m.len()),
            Ok(m) => Err(GengfiError::network(format!("incomplete download ({} of {len} bytes)", m.len()))),
            Err(e) => Err(GengfiError::io(format!("cannot read {}: {e}", part.display()))),
        });
        match finished {
            Ok(n) => {
                fs::rename(&part, dest)
                    .map_err(|e| GengfiError::io(format!("cannot move {} into place: {e}", dest.display())))?;
                Ok(n)
            }
            Err(e) => {
                let _ = fs::remove_file(&part);
                Err(e)
            }
        }
    }

    /// The persistent cache, when enabled.
    pub fn cache(&self) -> Option<&Arc<AudioCache>> {
        self.cache.as_ref()
    }

    /// Opens `info`: a cache hit returns a complete loader over the cached file;
    /// otherwise a download thread is started. Never blocks on the network.
    pub fn open(&self, info: &StreamInfo) -> Result<StreamLoader> {
        if let Some(path) = &info.local_path {
            return StreamLoader::from_file(path);
        }
        if info.url.is_empty() {
            return Err(GengfiError::invalid("stream has no URL"));
        }
        let key = info.cache_key();
        let ext = info.container.extension().unwrap_or("bin");
        if let Some(cache) = &self.cache
            && let Some(path) = cache.lookup(&key, ext, info.content_length)
        {
            return StreamLoader::from_complete_file(path, true);
        }
        let n = next_temp_id();
        let path = self.temp_dir.join(format!("{}-{}-{n}.part", cache::sanitize(&key), std::process::id()));
        fs::File::create(&path).map_err(|e| GengfiError::io(format!("cannot create {}: {e}", path.display())))?;
        let total = info.content_length.filter(|&l| l > 0);
        let shared = Arc::new(Shared::new(path, total, false));
        let job = download::Job {
            shared: shared.clone(),
            agent: self.agent.clone(),
            url: info.url.clone(),
            headers: info.headers.clone(),
            chunk: self.chunk,
            cache: self.cache.clone().map(|c| (c, key, ext.to_string())),
        };
        let thread = std::thread::Builder::new()
            .name("gengfi-audio-dl".into())
            .stack_size(DOWNLOAD_STACK)
            .spawn(move || download::run(job))
            .map_err(|e| GengfiError::internal(format!("cannot spawn download thread: {e}")))?;
        Ok(StreamLoader { shared, thread: Some(thread), cached: false })
    }
}

fn next_temp_id() -> u64 {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    COUNTER.fetch_add(1, Ordering::Relaxed)
}

fn clean_stale_partials(dir: &Path) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let now = SystemTime::now();
    for entry in rd.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "part") {
            continue;
        }
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age > STALE_PARTIAL_AGE);
        if old {
            let _ = fs::remove_file(&path);
        }
    }
}

/// Mutable loader state, guarded by [`Shared::state`].
#[derive(Debug)]
pub(crate) struct State {
    pub ranges: RangeSet,
    pub total: Option<u64>,
    /// Last position a reader asked for (sequential prefetch starts there).
    pub reader_pos: u64,
    /// Position a blocked reader needs urgently (seek target).
    pub priority: Option<u64>,
    pub error: Option<GengfiError>,
    /// All bytes are on disk.
    pub complete: bool,
    /// Current file location (moves into the cache on completion).
    pub path: PathBuf,
    /// The file belongs to the cache (or the caller) and must not be deleted.
    pub persisted: bool,
}

/// State shared by the loader handle, its download thread and its readers.
#[derive(Debug)]
pub(crate) struct Shared {
    pub state: Mutex<State>,
    pub cond: Condvar,
    pub downloaded: AtomicU64,
    /// Total length, `UNKNOWN` until known (lock-free mirror of `State::total`).
    pub total: AtomicU64,
    pub cancelled: AtomicBool,
}

impl Shared {
    fn new(path: PathBuf, total: Option<u64>, persisted: bool) -> Self {
        Self {
            state: Mutex::new(State {
                ranges: RangeSet::new(),
                total,
                reader_pos: 0,
                priority: None,
                error: None,
                complete: false,
                path,
                persisted,
            }),
            cond: Condvar::new(),
            downloaded: AtomicU64::new(0),
            total: AtomicU64::new(total.unwrap_or(UNKNOWN)),
            cancelled: AtomicBool::new(false),
        }
    }

    pub fn set_total(&self, st: &mut State, total: u64) {
        st.total = Some(total);
        self.total.store(total, Ordering::Relaxed);
    }

    pub fn total(&self) -> Option<u64> {
        match self.total.load(Ordering::Relaxed) {
            UNKNOWN => None,
            t => Some(t),
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        let st = self.state.get_mut();
        if !st.persisted {
            let _ = fs::remove_file(&st.path);
        }
    }
}

/// Lightweight read-only view of a loader's progress (cloneable, `Send`).
#[derive(Clone, Debug)]
pub struct LoadProgress(Arc<Shared>);

impl LoadProgress {
    /// Bytes available locally.
    pub fn downloaded_bytes(&self) -> u64 {
        self.0.downloaded.load(Ordering::Relaxed)
    }

    /// Total stream length, when known.
    pub fn total_bytes(&self) -> Option<u64> {
        self.0.total()
    }
}

/// Handle to one stream being downloaded (or served from the cache / a file).
/// Dropping it cancels the download; the partial file is deleted once the last
/// reader is gone.
#[derive(Debug)]
pub struct StreamLoader {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    cached: bool,
}

impl StreamLoader {
    /// Opens `info` with a one-off [`LoaderContext`] built from `config`.
    /// Engines keep a context instead to share connections and the cache.
    pub fn open(info: &StreamInfo, config: &AudioConfig) -> Result<Self> {
        LoaderContext::new(config).open(info)
    }

    /// A loader over a complete local file (cache hit or local source). The
    /// file is never deleted by the loader.
    pub fn from_file(path: impl Into<PathBuf>) -> Result<Self> {
        Self::from_complete_file(path.into(), false)
    }

    fn from_complete_file(path: PathBuf, cached: bool) -> Result<Self> {
        let len =
            fs::metadata(&path).map_err(|e| GengfiError::io(format!("cannot open {}: {e}", path.display())))?.len();
        let shared = Shared::new(path, Some(len), true);
        {
            let mut st = shared.state.lock();
            st.ranges.insert(0, len);
            st.complete = true;
        }
        shared.downloaded.store(len, Ordering::Relaxed);
        Ok(Self { shared: Arc::new(shared), thread: None, cached })
    }

    /// `true` when the stream is served from the persistent cache.
    pub fn is_cached(&self) -> bool {
        self.cached
    }

    /// A new reader positioned at byte 0.
    pub fn reader(&self) -> Result<StreamReader> {
        StreamReader::new(self.shared.clone())
    }

    /// Progress handle for status reporting.
    pub fn progress(&self) -> LoadProgress {
        LoadProgress(self.shared.clone())
    }

    /// Bytes available locally.
    pub fn downloaded_bytes(&self) -> u64 {
        self.shared.downloaded.load(Ordering::Relaxed)
    }

    /// Total stream length, when known.
    pub fn total_bytes(&self) -> Option<u64> {
        self.shared.total()
    }

    /// `true` once every byte is on disk.
    pub fn is_complete(&self) -> bool {
        self.shared.state.lock().complete
    }

    /// The fatal download error, if any (e.g. `StreamExpired`).
    pub fn error(&self) -> Option<GengfiError> {
        self.shared.state.lock().error.clone()
    }

    /// Current location of the data file (temp file, or cache entry once complete).
    pub fn path(&self) -> PathBuf {
        self.shared.state.lock().path.clone()
    }

    /// Waits until the stream length is known, the download failed or `timeout`
    /// elapsed. Returns the length when known.
    pub fn wait_for_length(&self, timeout: Duration) -> Option<u64> {
        let deadline = Instant::now() + timeout;
        let mut st = self.shared.state.lock();
        loop {
            if st.total.is_some() || st.error.is_some() || st.complete {
                return st.total;
            }
            if self.shared.cond.wait_until(&mut st, deadline).timed_out() {
                return st.total;
            }
        }
    }

    /// Waits until the download completed or failed (tests, prefetch tools).
    pub fn wait_complete(&self, timeout: Duration) -> Result<()> {
        let deadline = Instant::now() + timeout;
        let mut st = self.shared.state.lock();
        loop {
            if st.complete {
                return Ok(());
            }
            if let Some(e) = &st.error {
                return Err(e.clone());
            }
            if self.shared.cond.wait_until(&mut st, deadline).timed_out() {
                return Err(GengfiError::network("download timed out"));
            }
        }
    }
}

impl Drop for StreamLoader {
    fn drop(&mut self) {
        self.shared.cancelled.store(true, Ordering::Relaxed);
        self.shared.cond.notify_all();
        // The thread notices the flag within one read; it is not joined so a
        // stalled connection can never block the caller.
        drop(self.thread.take());
    }
}
