//! Catalog domain types: tracks, albums, artists, playlists, shelves, lyrics, account.
//!
//! These types are produced by the catalog backend (`gengfi-ytm`), stored in the
//! queue/session, sent over the local API and rendered by clients. Keep them small:
//! they are cloned into queues and caches.

use crate::ids::{AlbumId, ArtistId, PlaylistId, VideoId};
use serde::{Deserialize, Serialize};

/// One image rendition. YouTube returns several sizes per item.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Thumbnail {
    pub url: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
}

/// Picks the smallest thumbnail whose width is >= `target_px`, or the largest one.
pub fn pick_thumbnail(thumbs: &[Thumbnail], target_px: u32) -> Option<&Thumbnail> {
    thumbs
        .iter()
        .filter(|t| t.width >= target_px)
        .min_by_key(|t| t.width)
        .or_else(|| thumbs.iter().max_by_key(|t| t.width))
}

/// Rewrites a Google image-server URL (`lh3.googleusercontent.com`, `yt3.ggpht.com`,
/// `yt3.googleusercontent.com`) to request a square rendition of `px` pixels.
/// Other URLs (e.g. `i.ytimg.com/vi/<id>/…jpg`) are returned unchanged.
pub fn resize_thumbnail_url(url: &str, px: u32) -> String {
    let is_google_image = url.contains("googleusercontent.com") || url.contains("ggpht.com");
    if !is_google_image {
        return url.to_owned();
    }
    // Size parameters follow the last '=' (e.g. "=w60-h60-l90-rj" or "=s120").
    match url.rfind('=') {
        Some(pos) if !url[pos + 1..].contains('/') => {
            format!("{}=w{px}-h{px}-l90-rj", &url[..pos])
        }
        _ => format!("{url}=w{px}-h{px}-l90-rj"),
    }
}

/// Reference to an artist as it appears in a byline.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ArtistRef {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<ArtistId>,
}

/// Reference to an album as it appears in a byline.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AlbumRef {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<AlbumId>,
}

/// What kind of playable item a track is. Derived from `musicVideoType`
/// (locale independent), never from localized labels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackKind {
    /// Audio-only "Art Track" (`MUSIC_VIDEO_TYPE_ATV`).
    Song,
    /// Official music video (`MUSIC_VIDEO_TYPE_OMV`).
    MusicVideo,
    /// User generated content / regular YouTube video (`MUSIC_VIDEO_TYPE_UGC`).
    Video,
    /// Podcast episode (`MUSIC_VIDEO_TYPE_PODCAST_EPISODE`).
    Episode,
    /// Track uploaded by the user (`MUSIC_VIDEO_TYPE_PRIVATELY_OWNED_TRACK`).
    Upload,
    #[default]
    Unknown,
}

impl TrackKind {
    pub fn from_music_video_type(t: &str) -> Self {
        match t {
            "MUSIC_VIDEO_TYPE_ATV" => Self::Song,
            "MUSIC_VIDEO_TYPE_OMV" | "MUSIC_VIDEO_TYPE_OFFICIAL_SOURCE_MUSIC" => Self::MusicVideo,
            "MUSIC_VIDEO_TYPE_UGC" => Self::Video,
            "MUSIC_VIDEO_TYPE_PODCAST_EPISODE" => Self::Episode,
            "MUSIC_VIDEO_TYPE_PRIVATELY_OWNED_TRACK" => Self::Upload,
            _ => Self::Unknown,
        }
    }
}

/// Rating of a track by the signed-in user.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LikeStatus {
    Like,
    Dislike,
    #[default]
    Indifferent,
}

impl LikeStatus {
    /// Parses InnerTube's `likeStatus` values ("LIKE", "DISLIKE", "INDIFFERENT").
    pub fn from_innertube(s: &str) -> Option<Self> {
        match s {
            "LIKE" => Some(Self::Like),
            "DISLIKE" => Some(Self::Dislike),
            "INDIFFERENT" => Some(Self::Indifferent),
            _ => None,
        }
    }
}

/// A playable item (song, video, episode).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub video_id: VideoId,
    pub title: String,
    #[serde(default)]
    pub artists: Vec<ArtistRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album: Option<AlbumRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub thumbnails: Vec<Thumbnail>,
    #[serde(default)]
    pub explicit: bool,
    #[serde(default)]
    pub kind: TrackKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub like_status: Option<LikeStatus>,
    /// Playlist item id (`playlistSetVideoId`), needed to remove/move the item in
    /// a playlist the user owns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set_video_id: Option<String>,
    /// `false` when YouTube greys the item out (region-blocked, removed, ...).
    #[serde(default = "default_true")]
    pub available: bool,
    /// Display-only extra info (views / plays / year), already localized by YouTube.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
}

fn default_true() -> bool {
    true
}

impl Track {
    /// Whether every word of `query` is in the title, an artist or the album
    /// (case and accents ignored). An empty query matches everything.
    pub fn matches(&self, query: &str) -> bool {
        let words: Vec<String> = query.split_whitespace().map(fold).collect();
        if words.is_empty() {
            return true;
        }
        let mut hay = fold(&self.title);
        for a in &self.artists {
            hay.push(' ');
            hay.push_str(&fold(&a.name));
        }
        if let Some(album) = &self.album {
            hay.push(' ');
            hay.push_str(&fold(&album.name));
        }
        words.iter().all(|w| hay.contains(w.as_str()))
    }

    /// "Artist A, Artist B" (or empty).
    pub fn artist_line(&self) -> String {
        let mut out = String::new();
        for (i, a) in self.artists.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            out.push_str(&a.name);
        }
        out
    }

    /// "Artist — Title" for compact displays (tray, overlay, now-playing files).
    pub fn display_line(&self) -> String {
        let artists = self.artist_line();
        if artists.is_empty() { self.title.clone() } else { format!("{artists} — {}", self.title) }
    }

    pub fn thumbnail(&self, target_px: u32) -> Option<&Thumbnail> {
        pick_thumbnail(&self.thumbnails, target_px)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlbumKind {
    Album,
    Single,
    Ep,
    #[default]
    Unknown,
}

/// Album as listed in search results, artist pages and the library.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AlbumSummary {
    pub id: AlbumId,
    pub title: String,
    #[serde(default)]
    pub artists: Vec<ArtistRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<String>,
    #[serde(default)]
    pub kind: AlbumKind,
    #[serde(default)]
    pub thumbnails: Vec<Thumbnail>,
    #[serde(default)]
    pub explicit: bool,
    /// Audio playlist id (`OLAK5uy_…`) usable to play the whole album.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playlist_id: Option<PlaylistId>,
}

/// Full album page.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Album {
    #[serde(flatten)]
    pub summary: AlbumSummary,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_count: Option<u32>,
    /// Localized total duration text, e.g. "42 minutes".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_text: Option<String>,
    #[serde(default)]
    pub tracks: Vec<Track>,
}

/// Artist as listed in search results and the library.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ArtistSummary {
    pub id: ArtistId,
    pub name: String,
    #[serde(default)]
    pub thumbnails: Vec<Thumbnail>,
    /// Localized subscriber / listener count text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
}

/// Full artist page.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Artist {
    #[serde(flatten)]
    pub summary: ArtistSummary,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub top_songs: Vec<Track>,
    /// Playlist containing all songs of the artist ("See all" on the songs shelf).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub songs_playlist_id: Option<PlaylistId>,
    #[serde(default)]
    pub albums: Vec<AlbumSummary>,
    #[serde(default)]
    pub singles: Vec<AlbumSummary>,
    #[serde(default)]
    pub videos: Vec<Track>,
    #[serde(default)]
    pub related: Vec<ArtistSummary>,
    /// Radio / shuffle playlist ids offered by the artist header.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radio_playlist_id: Option<PlaylistId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shuffle_playlist_id: Option<PlaylistId>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Privacy {
    Public,
    Unlisted,
    #[default]
    Private,
}

impl Privacy {
    pub fn as_innertube(self) -> &'static str {
        match self {
            Privacy::Public => "PUBLIC",
            Privacy::Unlisted => "UNLISTED",
            Privacy::Private => "PRIVATE",
        }
    }
}

/// Playlist as listed in search results, home shelves and the library.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlaylistSummary {
    pub id: PlaylistId,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// Localized count text, e.g. "120 songs".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_count: Option<u32>,
    #[serde(default)]
    pub thumbnails: Vec<Thumbnail>,
}

/// One page of a playlist. The first page carries the header fields; continuation
/// pages only carry `tracks` and the next `continuation`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Playlist {
    pub id: PlaylistId,
    #[serde(default)]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<ArtistRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privacy: Option<Privacy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_text: Option<String>,
    #[serde(default)]
    pub thumbnails: Vec<Thumbnail>,
    /// `true` when the signed-in user can edit the playlist.
    #[serde(default)]
    pub editable: bool,
    #[serde(default)]
    pub tracks: Vec<Track>,
    /// Opaque token to fetch the next page of tracks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuation: Option<String>,
}

/// Generic paginated list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuation: Option<String>,
}

impl<T> Default for Page<T> {
    fn default() -> Self {
        Self { items: Vec::new(), continuation: None }
    }
}

/// Anything that can appear in a search result list, a home shelf or a grid.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MediaItem {
    Track(Track),
    Album(AlbumSummary),
    Artist(ArtistSummary),
    Playlist(PlaylistSummary),
}

impl MediaItem {
    pub fn title(&self) -> &str {
        match self {
            MediaItem::Track(t) => &t.title,
            MediaItem::Album(a) => &a.title,
            MediaItem::Artist(a) => &a.name,
            MediaItem::Playlist(p) => &p.title,
        }
    }

    pub fn thumbnails(&self) -> &[Thumbnail] {
        match self {
            MediaItem::Track(t) => &t.thumbnails,
            MediaItem::Album(a) => &a.thumbnails,
            MediaItem::Artist(a) => &a.thumbnails,
            MediaItem::Playlist(p) => &p.thumbnails,
        }
    }
}

/// A titled row of items (home page carousels, artist page sections, ...).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Shelf {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    pub items: Vec<MediaItem>,
}

/// History grouped the way YouTube Music shows it ("Today", "Yesterday", ...).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HistorySection {
    pub title: String,
    pub tracks: Vec<Track>,
}

/// One synchronized lyrics line.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricLine {
    pub start_ms: u64,
    pub text: String,
    /// Word-by-word timing, when the source has it (karaoke highlighting).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<LyricWord>,
    /// The line in Latin letters (Japanese read as romaji), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub romaji: Option<String>,
}

/// One sung word (or syllable) of a line; `text` keeps its trailing space.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricWord {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

impl LyricLine {
    /// How much of the line is sung at `position_ms`, word by word: for each
    /// word, 0 (not yet) to 1 (sung). Empty without word timing.
    pub fn word_progress(&self, position_ms: u64) -> impl Iterator<Item = (&LyricWord, f32)> {
        self.words.iter().map(move |w| {
            let p = if position_ms <= w.start_ms {
                0.0
            } else if position_ms >= w.end_ms {
                1.0
            } else {
                (position_ms - w.start_ms) as f32 / (w.end_ms - w.start_ms).max(1) as f32
            };
            (w, p)
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lyrics {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Present only when time-synced lyrics are available.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub synced: Vec<LyricLine>,
    /// The timing shift already applied to `synced` (the song's
    /// [`LyricsChoice::offset_ms`]).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub offset_ms: i32,
}

/// How lyrics are translated (see the core's `translate` module).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricsTranslationSettings {
    /// The user's DeepL key (shown hidden but for its end); empty: none.
    #[serde(default)]
    pub deepl_key: String,
    /// Given to MyMemory for a larger daily allowance; empty: none.
    #[serde(default)]
    pub email: String,
}

/// The local music library's state.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalLibraryStatus {
    /// The folders scanned for music.
    pub folders: Vec<std::path::PathBuf>,
    /// Music files found.
    pub tracks: usize,
    /// A scan is running.
    pub scanning: bool,
}

/// Lyrics in another language, line by line: aligned with
/// [`Lyrics::synced`] when the lyrics are synced, else with the text's lines.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricsTranslation {
    /// The language translated into (`fr`, `en`…).
    pub lang: String,
    /// The language the lyrics were read as, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_lang: Option<String>,
    /// `None`: a blank line, or no translation for it.
    pub lines: Vec<Option<String>>,
}

impl LyricsTranslation {
    /// `true` when the lyrics already are in the target language.
    pub fn same_language(&self) -> bool {
        self.lines.iter().all(Option::is_none)
    }
}

fn is_zero(n: &i32) -> bool {
    *n == 0
}

/// Which lyrics a song uses. On the wire: `"auto"`, `"none"`, `"ytm"` or
/// `"lrclib:<record id>"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum LyricsPick {
    /// The player picks (LRCLIB's synced lyrics first, then YouTube Music's).
    #[default]
    Auto,
    /// No lyrics for this song.
    Off,
    /// YouTube Music's own lyrics.
    Ytm,
    /// One LRCLIB record.
    Lrclib(u64),
    /// One NetEase Cloud Music song (often timed word by word).
    Netease(u64),
}

impl std::fmt::Display for LyricsPick {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LyricsPick::Auto => f.write_str("auto"),
            LyricsPick::Off => f.write_str("none"),
            LyricsPick::Ytm => f.write_str("ytm"),
            LyricsPick::Lrclib(id) => write!(f, "lrclib:{id}"),
            LyricsPick::Netease(id) => write!(f, "netease:{id}"),
        }
    }
}

impl std::str::FromStr for LyricsPick {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim() {
            "auto" | "" => Ok(LyricsPick::Auto),
            "none" => Ok(LyricsPick::Off),
            "ytm" => Ok(LyricsPick::Ytm),
            other => other
                .strip_prefix("lrclib:")
                .and_then(|id| id.parse().ok())
                .map(LyricsPick::Lrclib)
                .or_else(|| other.strip_prefix("netease:").and_then(|id| id.parse().ok()).map(LyricsPick::Netease))
                .ok_or_else(|| {
                    format!("unknown lyrics version {other:?} (auto, none, ytm, lrclib:<id> or netease:<id>)")
                }),
        }
    }
}

impl TryFrom<String> for LyricsPick {
    type Error = String;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        s.parse()
    }
}

impl From<LyricsPick> for String {
    fn from(p: LyricsPick) -> String {
        p.to_string()
    }
}

/// Largest timing shift of a song's lyrics, either way (ms).
pub const LYRICS_OFFSET_MAX_MS: i32 = 5_000;

/// The user's lyrics choice for one song.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricsChoice {
    #[serde(default)]
    pub version: LyricsPick,
    /// Added to the start of every synced line: positive shows the lyrics
    /// later, negative earlier. Within ±[`LYRICS_OFFSET_MAX_MS`].
    #[serde(default)]
    pub offset_ms: i32,
}

impl LyricsChoice {
    /// The default: automatic pick, no shift.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// One lyrics version available for a song.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricsVersion {
    pub version: LyricsPick,
    pub track: String,
    pub artist: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Time-synced lines (otherwise plain text only).
    #[serde(default)]
    pub synced: bool,
    #[serde(default)]
    pub instrumental: bool,
    /// The version the automatic pick uses.
    #[serde(default)]
    pub auto: bool,
}

/// The lyrics versions of a song and the user's current choice.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricsVersions {
    pub versions: Vec<LyricsVersion>,
    pub choice: LyricsChoice,
}

/// Public information about the signed-in account (never the email address).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountInfo {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<String>,
    #[serde(default)]
    pub photo: Vec<Thumbnail>,
}

/// An order a playlist's songs can be shown in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackSort {
    /// The playlist's own order.
    #[default]
    Playlist,
    /// The playlist's order, last first.
    Reversed,
    Title,
    Artist,
    Album,
    /// Shortest first.
    Duration,
}

impl TrackSort {
    pub const ALL: [TrackSort; 6] = [
        TrackSort::Playlist,
        TrackSort::Reversed,
        TrackSort::Title,
        TrackSort::Artist,
        TrackSort::Album,
        TrackSort::Duration,
    ];

    /// English name, for the interfaces to translate.
    pub fn label(self) -> &'static str {
        match self {
            TrackSort::Playlist => "Playlist order",
            TrackSort::Reversed => "Reverse order",
            TrackSort::Title => "Title",
            TrackSort::Artist => "Artist",
            TrackSort::Album => "Album",
            TrackSort::Duration => "Duration",
        }
    }

    /// The next one, for a button that cycles through them.
    pub fn next(self) -> TrackSort {
        let i = Self::ALL.iter().position(|s| *s == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }

    /// `tracks` in this order (a stable sort: equal songs keep the
    /// playlist's order; songs without the key go last).
    pub fn sorted(self, tracks: &[Track]) -> Vec<Track> {
        let mut out = tracks.to_vec();
        let text = |s: &str| s.trim().to_lowercase();
        match self {
            TrackSort::Playlist => {}
            TrackSort::Reversed => out.reverse(),
            TrackSort::Title => out.sort_by_cached_key(|t| text(&t.title)),
            TrackSort::Artist => out.sort_by_cached_key(|t| {
                let a = text(&t.artist_line());
                (a.is_empty(), a, text(&t.title))
            }),
            TrackSort::Album => out.sort_by_cached_key(|t| {
                let a = t.album.as_ref().map(|a| text(&a.name)).unwrap_or_default();
                (a.is_empty(), a)
            }),
            TrackSort::Duration => out.sort_by_key(|t| (t.duration_ms.is_none(), t.duration_ms.unwrap_or(0))),
        }
        out
    }
}

/// A playlist's songs in a chosen order, sorted again only when the order
/// or the songs change (not on every frame).
#[derive(Debug, Default)]
pub struct SortedTracks {
    key: Option<(TrackSort, usize, Option<VideoId>, Option<VideoId>)>,
    tracks: Vec<Track>,
}

impl SortedTracks {
    pub fn get<'a>(&'a mut self, sort: TrackSort, tracks: &'a [Track]) -> &'a [Track] {
        if sort == TrackSort::Playlist {
            return tracks;
        }
        let key = Some((
            sort,
            tracks.len(),
            tracks.first().map(|t| t.video_id.clone()),
            tracks.last().map(|t| t.video_id.clone()),
        ));
        if self.key != key {
            self.tracks = sort.sorted(tracks);
            self.key = key;
        }
        &self.tracks
    }
}

/// Lower case without the common Latin accents, for loose text matching.
pub fn fold(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'ç' => 'c',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ñ' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ý' | 'ÿ' => 'y',
            c => c,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn tracks_match_loose_queries() {
        let t = Track {
            title: "Trinity Encore".into(),
            artists: vec![ArtistRef { name: "Beyoncé".into(), id: None }],
            album: Some(AlbumRef { name: "Live".into(), id: None }),
            ..Default::default()
        };
        assert!(t.matches(""));
        assert!(t.matches("  trinity "));
        assert!(t.matches("encore BEYONCE"));
        assert!(t.matches("live"));
        assert!(!t.matches("trinity daft"));
    }

    #[test]
    fn track_sorts() {
        let t = |title: &str, artist: &str, ms: Option<u64>| Track {
            video_id: VideoId::new(title),
            title: title.into(),
            artists: vec![ArtistRef { name: artist.into(), id: None }],
            duration_ms: ms,
            ..Default::default()
        };
        let list = vec![t("b", "Zed", Some(200)), t("A", "", None), t("c", "amy", Some(100))];
        let titles = |s: TrackSort| s.sorted(&list).into_iter().map(|t| t.title).collect::<Vec<_>>().join("");
        assert_eq!(titles(TrackSort::Playlist), "bAc");
        assert_eq!(titles(TrackSort::Reversed), "cAb");
        assert_eq!(titles(TrackSort::Title), "Abc");
        assert_eq!(titles(TrackSort::Artist), "cbA");
        assert_eq!(titles(TrackSort::Duration), "cbA");
        assert_eq!(TrackSort::Duration.next(), TrackSort::Playlist);
        let mut view = SortedTracks::default();
        assert_eq!(view.get(TrackSort::Title, &list).len(), 3);
        assert_eq!(view.get(TrackSort::Title, &list[..2])[0].title, "A");
    }

    use super::*;

    #[test]
    fn thumbnail_resize() {
        let u = "https://lh3.googleusercontent.com/abc=w60-h60-l90-rj";
        assert_eq!(resize_thumbnail_url(u, 226), "https://lh3.googleusercontent.com/abc=w226-h226-l90-rj");
        let yt = "https://i.ytimg.com/vi/x/hqdefault.jpg";
        assert_eq!(resize_thumbnail_url(yt, 120), yt);
    }

    #[test]
    fn lyrics_choice_wire_format() {
        for (text, pick) in [
            ("auto", LyricsPick::Auto),
            ("none", LyricsPick::Off),
            ("ytm", LyricsPick::Ytm),
            ("lrclib:42", LyricsPick::Lrclib(42)),
        ] {
            assert_eq!(text.parse::<LyricsPick>().unwrap(), pick);
            assert_eq!(pick.to_string(), text);
        }
        assert!("lrclib:x".parse::<LyricsPick>().is_err());
        assert!("spotify".parse::<LyricsPick>().is_err());
        let c: LyricsChoice = serde_json::from_str(r#"{"version":"lrclib:7","offset_ms":-500}"#).unwrap();
        assert_eq!(c, LyricsChoice { version: LyricsPick::Lrclib(7), offset_ms: -500 });
        assert_eq!(serde_json::to_string(&c).unwrap(), r#"{"version":"lrclib:7","offset_ms":-500}"#);
        let empty: LyricsChoice = serde_json::from_str("{}").unwrap();
        assert!(empty.is_default());
        assert!(serde_json::from_str::<LyricsChoice>(r#"{"version":"nope"}"#).is_err());
    }

    #[test]
    fn pick_best_thumbnail() {
        let t = |w| Thumbnail { url: format!("u{w}"), width: w, height: w };
        let thumbs = vec![t(60), t(120), t(544)];
        assert_eq!(pick_thumbnail(&thumbs, 100).unwrap().width, 120);
        assert_eq!(pick_thumbnail(&thumbs, 1000).unwrap().width, 544);
        assert!(pick_thumbnail(&[], 10).is_none());
    }

    #[test]
    fn media_item_tagging() {
        let item = MediaItem::Track(Track { video_id: "abc".into(), title: "T".into(), ..Default::default() });
        let json = serde_json::to_value(&item).unwrap();
        assert_eq!(json["type"], "track");
        assert_eq!(json["video_id"], "abc");
        let back: MediaItem = serde_json::from_value(json).unwrap();
        assert_eq!(back, item);
    }

    #[test]
    fn track_lines() {
        let t = Track {
            title: "One More Time".into(),
            artists: vec![ArtistRef { name: "Daft Punk".into(), id: None }],
            ..Default::default()
        };
        assert_eq!(t.display_line(), "Daft Punk — One More Time");
    }
}
