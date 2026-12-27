//! The user's own music files: folders scanned for music, each file a track
//! with a `local:` id that plays from disk. Nothing about these tracks is
//! sent to YouTube; lyrics are still looked up by title and artist.

use gengfi_model::service::Catalog;
use gengfi_model::service::StreamResolver;
use gengfi_model::{
    AlbumRef, ArtistRef, AudioCodec, Container, GengfiError, Result, StreamInfo, StreamPreferences, Thumbnail, Track,
    VideoId,
};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub const PREFIX: &str = VideoId::LOCAL_PREFIX;
/// Address of a local file's cover, for the artwork route.
pub const COVER_PREFIX: &str = "local-cover:";
const INDEX_FILE: &str = "local_library.json";
/// Most files kept (a scan stops there).
const MAX_FILES: usize = 50_000;
const MAX_DEPTH: usize = 16;
const MAX_FOLDERS: usize = 20;

/// `true` for the id of a local file.
pub fn is_local(id: &VideoId) -> bool {
    id.is_local()
}

/// What a file's tags say (see `gengfi_audio::tags`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileInfo {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_ms: Option<u64>,
    pub has_cover: bool,
}

/// Reads a file's tags.
pub type ReadInfo = Arc<dyn Fn(&Path) -> Option<FileInfo> + Send + Sync>;
/// Reads a file's cover: its MIME type and bytes.
pub type ReadCover = Arc<dyn Fn(&Path) -> Option<(String, Vec<u8>)> + Send + Sync>;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalFile {
    pub id: String,
    pub path: PathBuf,
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub has_cover: bool,
    /// Size and modification time when read: an unchanged file is not read again.
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub modified_s: u64,
}

impl LocalFile {
    pub fn track(&self) -> Track {
        Track {
            video_id: VideoId::new(&self.id),
            title: self.title.clone(),
            artists: if self.artist.is_empty() {
                Vec::new()
            } else {
                vec![ArtistRef { name: self.artist.clone(), id: None }]
            },
            album: self.album.clone().map(|name| AlbumRef { name, id: None }),
            duration_ms: self.duration_ms,
            thumbnails: if self.has_cover {
                vec![Thumbnail { url: format!("{COVER_PREFIX}{}", self.id), width: 512, height: 512 }]
            } else {
                Vec::new()
            },
            available: true,
            ..Default::default()
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Index {
    folders: Vec<PathBuf>,
    files: Vec<LocalFile>,
}

/// The local library: its folders, its files and their index on disk.
pub struct LocalLibrary {
    path: Option<PathBuf>,
    index: RwLock<Index>,
    scanning: AtomicBool,
    read_info: ReadInfo,
    read_cover: ReadCover,
}

pub use gengfi_model::LocalLibraryStatus as LocalStatus;

/// A stable id for the file at `path`.
fn file_id(path: &Path) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(path.to_string_lossy().as_bytes());
    let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!("{PREFIX}{hex}")
}

/// Title and artist from a file name like `Artist - Title.mp3`.
fn from_file_name(path: &Path) -> (String, String) {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    // A leading track number ("01 - ", "01. ") is not part of the title.
    let stem = stem.trim_start_matches(|c: char| c.is_ascii_digit()).trim_start_matches(['.', '-', ' ', '_']);
    let stem = if stem.is_empty() {
        path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    } else {
        stem.to_owned()
    };
    match stem.split_once(" - ") {
        Some((artist, title)) if !artist.trim().is_empty() && !title.trim().is_empty() => {
            (title.trim().to_owned(), artist.trim().to_owned())
        }
        _ => (stem.trim().to_owned(), String::new()),
    }
}

fn stream_for(file: &LocalFile) -> StreamInfo {
    let ext = file.path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let (codec, container) = match ext.as_str() {
        "mp3" => (AudioCodec::Mp3, Container::Mp3),
        "flac" => (AudioCodec::Flac, Container::Unknown),
        "m4a" | "mp4" | "aac" => (AudioCodec::Aac, Container::Mp4),
        "ogg" => (AudioCodec::Vorbis, Container::Ogg),
        "opus" => (AudioCodec::Opus, Container::Ogg),
        "webm" => (AudioCodec::Opus, Container::WebM),
        "wav" => (AudioCodec::Pcm, Container::Wav),
        _ => (AudioCodec::Unknown, Container::Unknown),
    };
    StreamInfo {
        video_id: VideoId::new(&file.id),
        codec,
        container,
        content_length: Some(file.bytes).filter(|b| *b > 0),
        duration_ms: file.duration_ms,
        local_path: Some(file.path.clone()),
        resolver: "local".to_owned(),
        ..Default::default()
    }
}

impl LocalLibrary {
    /// The library whose index is kept in `data_dir` (`None`: memory only).
    pub fn new(data_dir: Option<&Path>, read_info: ReadInfo, read_cover: ReadCover) -> Self {
        let path = data_dir.map(|d| d.join(INDEX_FILE));
        let index = path
            .as_deref()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice::<Index>(&b).ok())
            .unwrap_or_default();
        Self { path, index: RwLock::new(index), scanning: AtomicBool::new(false), read_info, read_cover }
    }

    pub fn status(&self) -> LocalStatus {
        let index = self.index.read();
        LocalStatus {
            folders: index.folders.clone(),
            tracks: index.files.len(),
            scanning: self.scanning.load(Ordering::Relaxed),
        }
    }

    /// Every track, sorted by artist, album and title.
    pub fn tracks(&self) -> Vec<Track> {
        let index = self.index.read();
        let mut files: Vec<&LocalFile> = index.files.iter().collect();
        files.sort_by_cached_key(|f| {
            (gengfi_model::fold(&f.artist), f.album.as_deref().map(gengfi_model::fold), gengfi_model::fold(&f.title))
        });
        files.into_iter().map(LocalFile::track).collect()
    }

    fn file(&self, id: &VideoId) -> Option<LocalFile> {
        self.index.read().files.iter().find(|f| f.id == id.as_str()).cloned()
    }

    pub fn track(&self, id: &VideoId) -> Option<Track> {
        self.file(id).map(|f| f.track())
    }

    /// The file's stream, when it is still there.
    pub fn stream(&self, id: &VideoId) -> Result<StreamInfo> {
        let file = self.file(id).ok_or_else(|| GengfiError::not_found("this file is no longer in the library"))?;
        if !file.path.is_file() {
            return Err(GengfiError::not_found(format!("{} was moved or deleted", file.path.display())));
        }
        Ok(stream_for(&file))
    }

    /// The cover of a file, by its cover address or id.
    pub fn cover(&self, id: &str) -> Option<(String, Vec<u8>)> {
        let id = id.strip_prefix(COVER_PREFIX).unwrap_or(id);
        let file = self.file(&VideoId::new(id))?;
        (self.read_cover)(&file.path)
    }

    /// Sets the folders and scans them on a background thread.
    pub fn set_folders_in_background(self: &Arc<Self>, folders: Vec<PathBuf>) -> Result<LocalStatus> {
        self.store_folders(folders)?;
        Ok(self.rescan_in_background())
    }

    /// Starts a scan on a background thread (unless one is running).
    pub fn rescan_in_background(self: &Arc<Self>) -> LocalStatus {
        if !self.scanning.swap(true, Ordering::AcqRel) {
            let library = self.clone();
            let spawned = std::thread::Builder::new().name("gengfi-local-scan".into()).spawn(move || library.scan());
            if spawned.is_err() {
                self.scanning.store(false, Ordering::Release);
            }
        }
        self.status()
    }

    /// Sets the folders, then scans them.
    pub fn set_folders(&self, folders: Vec<PathBuf>) -> Result<LocalStatus> {
        self.store_folders(folders)?;
        self.rescan()
    }

    fn store_folders(&self, folders: Vec<PathBuf>) -> Result<()> {
        let mut clean: Vec<PathBuf> = Vec::new();
        for f in folders.into_iter().take(MAX_FOLDERS) {
            if !f.is_absolute() {
                return Err(GengfiError::invalid(format!("{} is not a full folder path", f.display())));
            }
            if !clean.contains(&f) {
                clean.push(f);
            }
        }
        self.index.write().folders = clean;
        self.save();
        Ok(())
    }

    /// Reads the folders again: new files are added, changed ones read again,
    /// missing ones removed.
    pub fn rescan(&self) -> Result<LocalStatus> {
        if self.scanning.swap(true, Ordering::AcqRel) {
            return Ok(self.status());
        }
        self.scan();
        Ok(self.status())
    }

    /// The scan itself; clears the scanning flag when done.
    fn scan(&self) {
        let (folders, known) = {
            let index = self.index.read();
            let known: HashMap<PathBuf, LocalFile> = index.files.iter().map(|f| (f.path.clone(), f.clone())).collect();
            (index.folders.clone(), known)
        };
        let mut found = Vec::new();
        for folder in &folders {
            walk(folder, 0, &mut found);
        }
        found.sort();
        found.dedup();
        found.truncate(MAX_FILES);
        let files: Vec<LocalFile> = found
            .into_iter()
            .filter_map(|path| {
                let meta = std::fs::metadata(&path).ok()?;
                let bytes = meta.len();
                let modified_s = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs());
                if let Some(same) = known.get(&path).filter(|f| f.bytes == bytes && f.modified_s == modified_s) {
                    return Some(same.clone());
                }
                // A damaged file can make the decoder panic: the scan goes on.
                let info = catch_unwind(AssertUnwindSafe(|| (self.read_info)(&path))).unwrap_or_else(|_| {
                    tracing::warn!("local library: cannot read {}", path.display());
                    None
                })?;
                let (name_title, name_artist) = from_file_name(&path);
                Some(LocalFile {
                    id: file_id(&path),
                    title: info.title.unwrap_or(name_title),
                    artist: info.artist.unwrap_or(name_artist),
                    album: info.album,
                    duration_ms: info.duration_ms,
                    has_cover: info.has_cover,
                    path,
                    bytes,
                    modified_s,
                })
            })
            .collect();
        {
            let mut index = self.index.write();
            // Folders changed meanwhile: keep only the files still inside them.
            let current = index.folders.clone();
            index.files = files.into_iter().filter(|f| current.iter().any(|d| f.path.starts_with(d))).collect();
        }
        self.save();
        self.scanning.store(false, Ordering::Release);
    }

    fn save(&self) {
        let Some(path) = &self.path else { return };
        let bytes = match serde_json::to_vec(&*self.index.read()) {
            Ok(b) => b,
            Err(e) => return tracing::warn!("local library: {e}"),
        };
        if let Err(e) = gengfi_model::paths::write_atomic(path, &bytes) {
            tracing::warn!("local library: cannot save {}: {e}", path.display());
        }
    }
}

/// Music files below `dir` (hidden folders skipped).
fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > MAX_DEPTH || out.len() >= MAX_FILES {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let hidden = entry.file_name().to_string_lossy().starts_with('.');
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() && !hidden {
            walk(&path, depth + 1, out);
        } else if kind.is_file() && !hidden && is_music_file(&path) {
            out.push(path);
        }
        if out.len() >= MAX_FILES {
            return;
        }
    }
}

/// File extensions read as music (the formats the player decodes).
pub const EXTENSIONS: [&str; 9] = ["mp3", "flac", "m4a", "mp4", "aac", "ogg", "opus", "wav", "webm"];

pub fn is_music_file(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// Plays local files from disk and asks `inner` for everything else.
pub struct LocalResolver {
    inner: Arc<dyn StreamResolver>,
    library: Arc<LocalLibrary>,
}

impl LocalResolver {
    pub fn new(inner: Arc<dyn StreamResolver>, library: Arc<LocalLibrary>) -> Self {
        Self { inner, library }
    }
}

impl StreamResolver for LocalResolver {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn resolve(&self, id: &VideoId, prefs: &StreamPreferences) -> Result<StreamInfo> {
        if is_local(id) { self.library.stream(id) } else { self.inner.resolve(id, prefs) }
    }

    fn refused(&self, stream: &StreamInfo) {
        self.inner.refused(stream);
    }
}

/// The catalog with the local files: their tracks come from the library, and
/// nothing about them reaches YouTube (no like, history or lyrics request).
pub struct LocalCatalog {
    inner: Arc<dyn Catalog>,
    library: Arc<LocalLibrary>,
}

impl LocalCatalog {
    pub fn new(inner: Arc<dyn Catalog>, library: Arc<LocalLibrary>) -> Self {
        Self { inner, library }
    }
}

fn not_on_youtube() -> GengfiError {
    GengfiError::unsupported("a local file is not on YouTube Music")
}

impl Catalog for LocalCatalog {
    fn search(
        &self,
        query: &str,
        filter: gengfi_model::SearchFilter,
        continuation: Option<&str>,
    ) -> Result<gengfi_model::SearchResults> {
        self.inner.search(query, filter, continuation)
    }
    fn suggestions(&self, input: &str) -> Result<Vec<gengfi_model::SearchSuggestion>> {
        self.inner.suggestions(input)
    }
    fn home(&self) -> Result<Vec<gengfi_model::Shelf>> {
        self.inner.home()
    }
    fn playlist(&self, id: &gengfi_model::PlaylistId, continuation: Option<&str>) -> Result<gengfi_model::Playlist> {
        self.inner.playlist(id, continuation)
    }
    fn album(&self, id: &gengfi_model::AlbumId) -> Result<gengfi_model::Album> {
        self.inner.album(id)
    }
    fn artist(&self, id: &gengfi_model::ArtistId) -> Result<gengfi_model::Artist> {
        self.inner.artist(id)
    }
    fn track(&self, id: &VideoId) -> Result<Track> {
        if is_local(id) {
            self.library.track(id).ok_or_else(|| GengfiError::not_found("this file is no longer in the library"))
        } else {
            self.inner.track(id)
        }
    }
    /// After a local file: other files of the library, by the same artist first.
    fn radio(&self, seed: &VideoId, playlist: Option<&gengfi_model::PlaylistId>) -> Result<Vec<Track>> {
        if !is_local(seed) {
            return self.inner.radio(seed, playlist);
        }
        let artist = self.library.track(seed).and_then(|t| t.artists.first().map(|a| a.name.clone()));
        let mut others: Vec<Track> = self.library.tracks().into_iter().filter(|t| &t.video_id != seed).collect();
        fastrand::shuffle(&mut others);
        others.sort_by_key(|t| t.artists.first().map(|a| a.name.clone()) != artist);
        others.truncate(50);
        Ok(others)
    }
    fn lyrics(&self, id: &VideoId) -> Result<Option<gengfi_model::Lyrics>> {
        if is_local(id) { Ok(None) } else { self.inner.lyrics(id) }
    }
    fn library_playlists(
        &self,
        continuation: Option<&str>,
    ) -> Result<gengfi_model::Page<gengfi_model::PlaylistSummary>> {
        self.inner.library_playlists(continuation)
    }
    fn liked_songs(&self, continuation: Option<&str>) -> Result<gengfi_model::Playlist> {
        self.inner.liked_songs(continuation)
    }
    fn library_albums(&self, continuation: Option<&str>) -> Result<gengfi_model::Page<gengfi_model::AlbumSummary>> {
        self.inner.library_albums(continuation)
    }
    fn library_artists(&self, continuation: Option<&str>) -> Result<gengfi_model::Page<gengfi_model::ArtistSummary>> {
        self.inner.library_artists(continuation)
    }
    fn history(&self) -> Result<Vec<gengfi_model::HistorySection>> {
        self.inner.history()
    }
    fn rate(&self, id: &VideoId, rating: gengfi_model::LikeStatus) -> Result<()> {
        if is_local(id) { Err(not_on_youtube()) } else { self.inner.rate(id, rating) }
    }
    fn create_playlist(&self, request: &gengfi_model::service::CreatePlaylist) -> Result<gengfi_model::PlaylistId> {
        self.inner.create_playlist(request)
    }
    fn add_to_playlist(&self, playlist: &gengfi_model::PlaylistId, videos: &[VideoId]) -> Result<()> {
        if videos.iter().any(is_local) {
            return Err(not_on_youtube());
        }
        self.inner.add_to_playlist(playlist, videos)
    }
    fn remove_from_playlist(
        &self,
        playlist: &gengfi_model::PlaylistId,
        items: &[gengfi_model::service::PlaylistItemRef],
    ) -> Result<()> {
        self.inner.remove_from_playlist(playlist, items)
    }
    fn delete_playlist(&self, playlist: &gengfi_model::PlaylistId) -> Result<()> {
        self.inner.delete_playlist(playlist)
    }
    fn rename_playlist(&self, playlist: &gengfi_model::PlaylistId, title: &str) -> Result<()> {
        self.inner.rename_playlist(playlist, title)
    }
    fn report_playback(&self, id: &VideoId) -> Result<()> {
        if is_local(id) { Ok(()) } else { self.inner.report_playback(id) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_panics_the_decoder_does_not_end_the_scan() {
        let dir = std::env::temp_dir().join(format!("gengfi-local-panic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["damaged.mp3", "good.mp3"] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        let (info, cover) = fake_reader();
        let library = LocalLibrary::new(None, info, cover);
        let status = library.set_folders(vec![dir.clone()]).unwrap();
        assert_eq!((status.tracks, status.scanning), (1, false));
        let _ = std::fs::remove_dir_all(dir);
    }

    fn fake_reader() -> (ReadInfo, ReadCover) {
        let info: ReadInfo = Arc::new(|p: &Path| {
            let name = p.file_name()?.to_str()?;
            if name.starts_with("broken") {
                return None;
            }
            assert!(!name.starts_with("damaged"), "the decoder panics");
            Some(FileInfo {
                title: name.starts_with("tagged").then(|| "Tagged title".to_owned()),
                artist: name.starts_with("tagged").then(|| "Tagged artist".to_owned()),
                album: None,
                duration_ms: Some(1000),
                has_cover: name.starts_with("tagged"),
            })
        });
        let cover: ReadCover = Arc::new(|_: &Path| Some(("image/png".to_owned(), vec![1, 2, 3])));
        (info, cover)
    }

    #[test]
    fn file_names_give_title_and_artist() {
        assert_eq!(from_file_name(Path::new("/m/Band - Song.mp3")), ("Song".into(), "Band".into()));
        assert_eq!(from_file_name(Path::new("/m/03 - Song.flac")), ("Song".into(), String::new()));
        assert_eq!(from_file_name(Path::new("/m/01. Band - Song.flac")), ("Song".into(), "Band".into()));
        assert_eq!(from_file_name(Path::new("/m/1999.mp3")), ("1999".into(), String::new()));
    }

    #[test]
    fn folders_are_scanned_and_files_play_from_disk() {
        let dir = std::env::temp_dir().join(format!("gengfi-local-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let music = dir.join("music");
        std::fs::create_dir_all(music.join("album")).unwrap();
        std::fs::create_dir_all(music.join(".hidden")).unwrap();
        for f in ["Band - One.mp3", "album/tagged.flac", "album/cover.jpg", "broken.mp3", ".hidden/x.mp3"] {
            std::fs::write(music.join(f), b"data").unwrap();
        }
        let (info, cover) = fake_reader();
        let library = Arc::new(LocalLibrary::new(Some(&dir), info.clone(), cover.clone()));
        let status = library.set_folders(vec![music.clone()]).unwrap();
        assert_eq!(status.tracks, 2, "music files only, readable, not hidden");
        let tracks = library.tracks();
        assert_eq!(tracks[0].title, "One");
        assert_eq!(tracks[0].artists[0].name, "Band");
        assert_eq!(tracks[1].title, "Tagged title");
        assert!(tracks.iter().all(|t| is_local(&t.video_id) && t.available));
        assert_eq!(tracks[1].thumbnails[0].url, format!("{COVER_PREFIX}{}", tracks[1].video_id.as_str()));
        assert_eq!(library.cover(&tracks[1].thumbnails[0].url).unwrap().1, vec![1, 2, 3]);

        let stream = library.stream(&tracks[0].video_id).unwrap();
        assert_eq!(stream.local_path, Some(music.join("Band - One.mp3")));
        assert_eq!(stream.codec, AudioCodec::Mp3);

        // Kept on disk, same ids after a restart.
        let again = LocalLibrary::new(Some(&dir), info, cover);
        assert_eq!(again.tracks(), tracks);
        // A deleted file disappears at the next scan.
        std::fs::remove_file(music.join("Band - One.mp3")).unwrap();
        assert!(library.stream(&tracks[0].video_id).is_err());
        assert_eq!(library.rescan().unwrap().tracks, 1);
        assert!(library.set_folders(vec![PathBuf::from("relative")]).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_network_resolver_is_told_of_a_refused_stream() {
        let (info, cover) = fake_reader();
        let inner = crate::testing::MockResolver::new();
        let resolver = LocalResolver::new(inner.clone(), Arc::new(LocalLibrary::new(None, info, cover)));
        let id = VideoId::new("aaaaaaaaaaa");
        resolver.refused(&StreamInfo { video_id: id.clone(), ..Default::default() });
        assert_eq!(*inner.refused.lock(), [id]);
    }

    #[test]
    fn local_tracks_never_reach_youtube() {
        let (info, cover) = fake_reader();
        let library = Arc::new(LocalLibrary::new(None, info, cover));
        let inner = Arc::new(gengfi_plugin::testing::MockCatalog::default());
        let catalog = LocalCatalog::new(inner, library);
        let id = VideoId::new("local:0123456789abcdef");
        assert!(catalog.report_playback(&id).is_ok());
        assert!(catalog.rate(&id, gengfi_model::LikeStatus::Like).is_err());
        assert_eq!(catalog.lyrics(&id).unwrap(), None);
        assert!(catalog.radio(&id, None).unwrap().is_empty());
    }
}
