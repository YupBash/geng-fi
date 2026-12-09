//! Lyrics: time-synced lyrics from LRCLIB (<https://lrclib.net>, free and
//! keyless) with YouTube Music's plain lyrics as the fallback.
//!
//! Only the song's title, artist, album and duration are sent to LRCLIB.
//! Answers (including "not found") are cached in memory per video id.
//!
//! The user may pick another version for a song (another LRCLIB record,
//! YouTube Music's lyrics or none) and shift its timing; these choices are
//! kept per video id in a small JSON file ([`CHOICES_FILE`]).

use gengfi_model::paths::write_atomic;
use gengfi_model::service::Catalog;
use gengfi_model::{
    GengfiError, LYRICS_OFFSET_MAX_MS, LyricLine, Lyrics, LyricsChoice, LyricsPick, LyricsVersion, LyricsVersions,
    Result, Track, VideoId,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

const API: &str = "https://lrclib.net/api";
/// Songs whose LRCLIB answers are kept in memory (up to ~20 records each).
const CACHE_ENTRIES: usize = 32;
/// Versions listed for one song at most.
const MAX_VERSIONS: usize = 30;
/// Per-song choices kept at most (the oldest are forgotten first).
const MAX_CHOICES: usize = 2_000;
/// A choices file larger than this is ignored.
const MAX_CHOICES_FILE: u64 = 1024 * 1024;
/// File name of the per-song choices, in the data directory.
pub const CHOICES_FILE: &str = "lyrics_choices.json";
/// LRCLIB's own matching tolerance on the duration.
const DURATION_TOLERANCE_S: f64 = 3.0;
/// Bodies larger than this are rejected (a song's lyrics are a few KB).
const MAX_BODY: u64 = 512 * 1024;
const SOURCE: &str = "Lyrics from LRCLIB";

/// One LRCLIB record (`/api/get` and `/api/search` items).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Record {
    id: u64,
    track_name: String,
    artist_name: String,
    album_name: String,
    duration: Option<f64>,
    instrumental: bool,
    plain_lyrics: Option<String>,
    synced_lyrics: Option<String>,
}

/// Parses LRC text (`[mm:ss.xx]line`, several tags per line, `[offset:±ms]`)
/// into lines sorted by time. Metadata tags (`[ar:...]`) are skipped.
pub fn parse_lrc(text: &str) -> Vec<LyricLine> {
    let mut offset_ms: i64 = 0;
    let mut lines = Vec::new();
    for raw in text.lines() {
        let mut rest = raw.trim();
        let mut stamps = Vec::new();
        while let Some(inner) = rest.strip_prefix('[') {
            let Some(end) = inner.find(']') else { break };
            let tag = &inner[..end];
            rest = &inner[end + 1..];
            if let Some(v) = tag.strip_prefix("offset:") {
                offset_ms = v.trim().parse().unwrap_or(0);
            } else if let Some(ms) = parse_stamp(tag) {
                stamps.push(ms);
            }
        }
        let text = rest.trim();
        for ms in stamps {
            // A positive offset shows the lyrics earlier.
            let start_ms = (ms as i64 - offset_ms).max(0) as u64;
            lines.push(LyricLine { start_ms, text: text.to_owned() });
        }
    }
    lines.sort_by_key(|l| l.start_ms);
    lines
}

/// `mm:ss`, `mm:ss.x`, `mm:ss.xx`, `mm:ss.xxx` (also `mm:ss:xx`) to ms.
fn parse_stamp(tag: &str) -> Option<u64> {
    let (min, rest) = tag.split_once(':')?;
    let min: u64 = min.trim().parse().ok()?;
    let (sec, frac) = match rest.split_once(['.', ':']) {
        Some((s, f)) => (s, f),
        None => (rest, ""),
    };
    let sec: u64 = sec.trim().parse().ok()?;
    if sec >= 60 || !frac.chars().all(|c| c.is_ascii_digit()) || frac.len() > 3 {
        return None;
    }
    let frac_ms = match frac.len() {
        0 => 0,
        n => frac.parse::<u64>().ok()? * 10u64.pow(3 - n as u32),
    };
    Some(min * 60_000 + sec * 1000 + frac_ms)
}

/// Removes decorations YouTube titles often carry ("(Official Video)", "[Lyrics]",
/// "ft. X") so LRCLIB can match the song.
pub fn clean_title(title: &str) -> String {
    // Word prefixes: "remaster" also matches "remastered", "lyric" matches "lyrics".
    const NOISE: &[&str] = &["official", "video", "audio", "lyric", "visuali", "remaster", "hd", "4k", "mv", "clip"];
    let mut out = String::new();
    let mut rest = title;
    while let Some(open) = rest.find(['(', '[']) {
        let close_char = if rest[open..].starts_with('(') { ')' } else { ']' };
        let Some(len) = rest[open..].find(close_char) else { break };
        let inner = rest[open + 1..open + len].to_ascii_lowercase();
        out.push_str(&rest[..open]);
        if !NOISE.iter().any(|n| inner.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(n)))
            && !inner.starts_with("feat")
            && !inner.starts_with("ft.")
        {
            out.push_str(&rest[open..open + len + 1]);
        }
        rest = &rest[open + len + 1..];
    }
    out.push_str(rest);
    let lower = out.to_ascii_lowercase();
    for sep in [" feat. ", " ft. ", " featuring "] {
        if let Some(i) = lower.find(sep) {
            out.truncate(i);
            break;
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ").trim_end_matches(['-', '|', ' ']).to_owned()
}

fn has_text(s: &Option<String>) -> bool {
    s.as_deref().is_some_and(|s| !s.trim().is_empty())
}

/// The record has something to show (lyrics or the instrumental marker).
fn usable(r: &Record) -> bool {
    r.instrumental || has_text(&r.synced_lyrics) || has_text(&r.plain_lyrics)
}

fn record_to_lyrics(r: &Record) -> Option<Lyrics> {
    if r.instrumental {
        return Some(Lyrics {
            text: "♪ Instrumental".into(),
            source: Some(SOURCE.into()),
            synced: Vec::new(),
            offset_ms: 0,
        });
    }
    let synced = r.synced_lyrics.as_deref().map(parse_lrc).unwrap_or_default();
    let text = match r.plain_lyrics.as_deref().filter(|p| !p.trim().is_empty()) {
        Some(p) => p.to_owned(),
        None if !synced.is_empty() => synced.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n"),
        None => return None,
    };
    Some(Lyrics { text, source: Some(SOURCE.into()), synced, offset_ms: 0 })
}

fn duration_matches(r: &Record, secs: Option<f64>) -> bool {
    match (r.duration, secs) {
        (Some(a), Some(b)) => (a - b).abs() <= DURATION_TOLERANCE_S,
        _ => true,
    }
}

/// Same artist (either name containing the other) and a close duration.
/// `artist` is lowercase.
fn plausible(r: &Record, artist: &str, secs: Option<f64>) -> bool {
    let name = r.artist_name.to_lowercase();
    duration_matches(r, secs) && (artist.is_empty() || name.contains(artist) || artist.contains(&name))
}

/// Ranking of a record: synced first, then plain text, then a close duration.
fn rank(r: &Record, secs: Option<f64>) -> (bool, bool, i64) {
    let closeness = match (r.duration, secs) {
        (Some(a), Some(b)) => 100 - ((a - b).abs() * 10.0).min(100.0) as i64,
        _ => 0,
    };
    (has_text(&r.synced_lyrics), has_text(&r.plain_lyrics) || r.instrumental, closeness)
}

/// Picks the best search result: right artist and duration, synced first.
fn best_match<'a>(records: &'a [Record], artist: &str, secs: Option<f64>) -> Option<&'a Record> {
    let artist = artist.to_lowercase();
    records.iter().filter(|r| plausible(r, &artist, secs)).max_by_key(|r| rank(r, secs))
}

/// Moves every line by `offset_ms` (positive: later), never before the start.
pub fn shift_lines(lines: &mut [LyricLine], offset_ms: i32) {
    if offset_ms == 0 {
        return;
    }
    for line in lines {
        line.start_ms = (line.start_ms as i64 + i64::from(offset_ms)).max(0) as u64;
    }
}

fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// What LRCLIB is asked about a track.
struct Query {
    title: String,
    artist: String,
    album: Option<String>,
    secs: Option<f64>,
}

impl Query {
    fn of(track: &Track) -> Self {
        Self {
            title: clean_title(&track.title),
            artist: track.artists.first().map(|a| a.name.trim().to_owned()).unwrap_or_default(),
            album: track.album.as_ref().map(|a| a.name.trim().to_owned()).filter(|a| !a.is_empty()),
            secs: track.duration_ms.map(|d| d as f64 / 1000.0),
        }
    }
}

/// What is known about one song, fetched on demand (`None`: not asked yet).
/// Failed requests are not remembered, so they are retried next time.
#[derive(Clone, Default)]
struct SongData {
    /// LRCLIB's exact match (`/api/get`).
    exact: Option<Option<Record>>,
    /// LRCLIB's search results.
    search: Option<Vec<Record>>,
    /// YouTube Music's lyrics.
    ytm: Option<Option<Lyrics>>,
    /// Records fetched by id (a chosen record missing from the search results).
    by_id: Vec<Record>,
}

/// A map that forgets its oldest entries past `cap`.
struct Bounded<V> {
    map: HashMap<VideoId, V>,
    order: VecDeque<VideoId>,
    cap: usize,
}

impl<V: Clone> Bounded<V> {
    fn new(cap: usize) -> Self {
        Self { map: HashMap::new(), order: VecDeque::new(), cap }
    }

    fn get(&self, id: &VideoId) -> Option<V> {
        self.map.get(id).cloned()
    }

    fn insert(&mut self, id: &VideoId, value: V) {
        if self.map.insert(id.clone(), value).is_none() {
            self.order.push_back(id.clone());
        }
        while self.order.len() > self.cap {
            if let Some(old) = self.order.pop_front() {
                self.map.remove(&old);
            }
        }
    }
}

/// One saved choice (file format).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct StoredChoice {
    id: VideoId,
    #[serde(default)]
    version: LyricsPick,
    #[serde(default)]
    offset_ms: i32,
}

/// The per-song choices, oldest first, mirrored to a JSON file.
struct ChoiceStore {
    path: Option<PathBuf>,
    entries: Mutex<Vec<StoredChoice>>,
}

impl ChoiceStore {
    /// Loads `path` (missing, oversized or corrupt files start empty).
    fn load(path: Option<PathBuf>) -> Self {
        let entries = path.as_deref().map(read_choices).unwrap_or_default();
        Self { path, entries: Mutex::new(entries) }
    }

    fn get(&self, id: &VideoId) -> LyricsChoice {
        self.entries
            .lock()
            .iter()
            .find(|c| &c.id == id)
            .map(|c| LyricsChoice { version: c.version, offset_ms: c.offset_ms })
            .unwrap_or_default()
    }

    /// Saves the choice of `id` (the default choice removes the entry). The file
    /// is written first, so a failed write changes nothing.
    fn set(&self, id: &VideoId, choice: LyricsChoice) -> Result<()> {
        let mut entries = self.entries.lock();
        let mut next: Vec<StoredChoice> = entries.iter().filter(|c| &c.id != id).cloned().collect();
        if !choice.is_default() {
            next.push(StoredChoice { id: id.clone(), version: choice.version, offset_ms: choice.offset_ms });
        }
        let excess = next.len().saturating_sub(MAX_CHOICES);
        next.drain(..excess);
        if let Some(path) = &self.path {
            write_atomic(path, &serde_json::to_vec(&next)?)?;
        }
        *entries = next;
        Ok(())
    }
}

fn read_choices(path: &Path) -> Vec<StoredChoice> {
    let Ok(meta) = std::fs::metadata(path) else { return Vec::new() };
    if meta.len() > MAX_CHOICES_FILE {
        tracing::warn!("ignoring {}: too large", path.display());
        return Vec::new();
    }
    let items = std::fs::read(path).ok().and_then(|b| serde_json::from_slice::<Vec<serde_json::Value>>(&b).ok());
    let Some(items) = items else {
        tracing::warn!("ignoring {}: unreadable", path.display());
        return Vec::new();
    };
    let mut out: Vec<StoredChoice> = Vec::new();
    for item in items {
        // Bad entries are skipped one by one; a later entry for a song wins.
        let Ok(c) = serde_json::from_value::<StoredChoice>(item) else { continue };
        if c.id.looks_valid() && c.offset_ms.abs() <= LYRICS_OFFSET_MAX_MS {
            out.retain(|o| o.id != c.id);
            out.push(c);
        }
    }
    let excess = out.len().saturating_sub(MAX_CHOICES);
    out.drain(..excess);
    out
}

/// GET of a URL: the body, or `None` on 404.
type Fetch = Box<dyn Fn(&str) -> Result<Option<String>> + Send + Sync>;

fn http_get(agent: &ureq::Agent, url: &str) -> Result<Option<String>> {
    let mut resp = agent.get(url).call().map_err(|e| GengfiError::network(format!("LRCLIB: {e}")))?;
    let status = resp.status().as_u16();
    if status == 404 {
        return Ok(None);
    }
    if status != 200 {
        return Err(GengfiError::network(format!("LRCLIB: HTTP {status}")));
    }
    resp.body_mut()
        .with_config()
        .limit(MAX_BODY)
        .read_to_string()
        .map(Some)
        .map_err(|e| GengfiError::network(format!("LRCLIB: {e}")))
}

/// The LRCLIB lookup, the per-song choices and a small in-memory cache.
pub struct LyricsService {
    fetch: Fetch,
    api: String,
    songs: Mutex<Bounded<SongData>>,
    choices: ChoiceStore,
}

impl Default for LyricsService {
    fn default() -> Self {
        Self::new()
    }
}

impl LyricsService {
    /// Service with choices kept in memory only (see [`Self::with_choices_file`]).
    pub fn new() -> Self {
        Self::with_api(API)
    }

    /// Service talking to another LRCLIB-compatible server (tests).
    pub fn with_api(api: &str) -> Self {
        let agent = crate::store::http_agent(std::time::Duration::from_secs(8));
        Self::with_fetch(api, Box::new(move |url| http_get(&agent, url)))
    }

    fn with_fetch(api: &str, fetch: Fetch) -> Self {
        Self {
            fetch,
            api: api.trim_end_matches('/').to_owned(),
            songs: Mutex::new(Bounded::new(CACHE_ENTRIES)),
            choices: ChoiceStore::load(None),
        }
    }

    /// Keeps the per-song choices in `path` (read now, rewritten on each change).
    pub fn with_choices_file(mut self, path: PathBuf) -> Self {
        self.choices = ChoiceStore::load(Some(path));
        self
    }

    fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<Option<T>> {
        match (self.fetch)(url)? {
            None => Ok(None),
            Some(body) => serde_json::from_str(&body)
                .map(Some)
                .map_err(|e| GengfiError::network(format!("LRCLIB: bad JSON: {e}"))),
        }
    }

    fn fetch_exact(&self, q: &Query) -> Result<Option<Record>> {
        let mut url = format!("{}/get?track_name={}&artist_name={}", self.api, encode(&q.title), encode(&q.artist));
        if let Some(album) = &q.album {
            url.push_str(&format!("&album_name={}", encode(album)));
        }
        if let Some(s) = q.secs {
            url.push_str(&format!("&duration={}", s.round() as u64));
        }
        self.get_json(&url)
    }

    fn fetch_search(&self, q: &Query) -> Result<Vec<Record>> {
        let mut url = format!("{}/search?track_name={}", self.api, encode(&q.title));
        if !q.artist.is_empty() {
            url.push_str(&format!("&artist_name={}", encode(&q.artist)));
        }
        Ok(self.get_json(&url)?.unwrap_or_default())
    }

    /// LRCLIB lyrics for `track` (`None` when LRCLIB does not know the song).
    pub fn lrclib(&self, track: &Track) -> Result<Option<Lyrics>> {
        let q = Query::of(track);
        if q.title.is_empty() {
            return Ok(None);
        }
        if !q.artist.is_empty()
            && let Some(lyrics) = self.fetch_exact(&q)?.as_ref().and_then(record_to_lyrics)
        {
            return Ok(Some(lyrics));
        }
        let records = self.fetch_search(&q)?;
        Ok(best_match(&records, &q.artist, q.secs).and_then(record_to_lyrics))
    }

    fn exact(&self, q: &Query, data: &mut SongData) -> Option<Record> {
        if q.title.is_empty() || q.artist.is_empty() {
            return None;
        }
        if data.exact.is_none() {
            match self.fetch_exact(q) {
                Ok(r) => data.exact = Some(r),
                Err(e) => tracing::debug!("{e}"),
            }
        }
        data.exact.clone().flatten()
    }

    fn search(&self, q: &Query, data: &mut SongData) -> Vec<Record> {
        if q.title.is_empty() {
            return Vec::new();
        }
        if data.search.is_none() {
            match self.fetch_search(q) {
                Ok(r) => data.search = Some(r),
                Err(e) => tracing::debug!("{e}"),
            }
        }
        data.search.clone().unwrap_or_default()
    }

    fn ytm(&self, track: &Track, catalog: &dyn Catalog, data: &mut SongData) -> Result<Option<Lyrics>> {
        if data.ytm.is_none() {
            data.ytm = Some(catalog.lyrics(&track.video_id)?);
        }
        Ok(data.ytm.clone().flatten())
    }

    /// LRCLIB record `id`, from what is known or fetched by id.
    fn record(&self, id: u64, data: &mut SongData) -> Option<Record> {
        let known = data.exact.iter().flatten().chain(data.search.iter().flatten()).chain(&data.by_id);
        if let Some(r) = known.into_iter().find(|r| r.id == id) {
            return Some(r.clone());
        }
        match self.get_json::<Record>(&format!("{}/get/{id}", self.api)) {
            Ok(Some(r)) => {
                if data.by_id.len() >= 4 {
                    data.by_id.remove(0);
                }
                data.by_id.push(r.clone());
                Some(r)
            }
            Ok(None) => None,
            Err(e) => {
                tracing::debug!("{e}");
                None
            }
        }
    }

    /// LRCLIB's best record: the exact match when it has lyrics, else the
    /// best search result.
    fn lrclib_pick(&self, q: &Query, data: &mut SongData) -> Option<Record> {
        if let Some(r) = self.exact(q, data).filter(|r| record_to_lyrics(r).is_some()) {
            return Some(r);
        }
        best_match(&self.search(q, data), &q.artist, q.secs).cloned()
    }

    /// The automatic pick: LRCLIB's synced lyrics when `use_lrclib`, else (or
    /// when it has none) the catalog's, then LRCLIB's plain text.
    fn auto(
        &self,
        track: &Track,
        q: &Query,
        catalog: &dyn Catalog,
        use_lrclib: bool,
        data: &mut SongData,
    ) -> Result<(LyricsPick, Option<Lyrics>)> {
        let from_lrclib = if use_lrclib {
            self.lrclib_pick(q, data).and_then(|r| record_to_lyrics(&r).map(|l| (LyricsPick::Lrclib(r.id), l)))
        } else {
            None
        };
        if let Some((pick, lyrics)) = from_lrclib.as_ref().filter(|(_, l)| !l.synced.is_empty()) {
            return Ok((*pick, Some(lyrics.clone())));
        }
        let other = from_lrclib.map(|(pick, l)| (pick, Some(l)));
        match self.ytm(track, catalog, data) {
            Ok(Some(yt)) => Ok((LyricsPick::Ytm, Some(yt))),
            Ok(None) => Ok(other.unwrap_or((LyricsPick::Off, None))),
            Err(e) => match other {
                Some(found) => {
                    tracing::debug!("catalog lyrics: {e}");
                    Ok(found)
                }
                None => Err(e),
            },
        }
    }

    fn resolve(
        &self,
        track: &Track,
        q: &Query,
        catalog: &dyn Catalog,
        use_lrclib: bool,
        pick: LyricsPick,
        data: &mut SongData,
    ) -> Result<Option<Lyrics>> {
        match pick {
            LyricsPick::Off => Ok(None),
            LyricsPick::Ytm => self.ytm(track, catalog, data),
            // A record LRCLIB no longer has falls back to the automatic pick.
            // With LRCLIB turned off in the settings, LRCLIB choices are ignored.
            LyricsPick::Lrclib(id) if use_lrclib => match self.record(id, data).as_ref().and_then(record_to_lyrics) {
                Some(lyrics) => Ok(Some(lyrics)),
                None => self.auto(track, q, catalog, use_lrclib, data).map(|(_, l)| l),
            },
            LyricsPick::Lrclib(_) | LyricsPick::Auto => self.auto(track, q, catalog, use_lrclib, data).map(|(_, l)| l),
        }
    }

    fn song(&self, id: &VideoId) -> SongData {
        self.songs.lock().get(id).unwrap_or_default()
    }

    fn keep(&self, id: &VideoId, data: SongData) {
        self.songs.lock().insert(id, data);
    }

    /// Lyrics for `track`, following the user's choice for the song (version
    /// and timing). `use_lrclib` is the "synced lyrics" setting.
    pub fn lyrics(&self, track: &Track, catalog: &dyn Catalog, use_lrclib: bool) -> Result<Option<Lyrics>> {
        let choice = self.choices.get(&track.video_id);
        let q = Query::of(track);
        let mut data = self.song(&track.video_id);
        let result = self.resolve(track, &q, catalog, use_lrclib, choice.version, &mut data);
        self.keep(&track.video_id, data);
        let mut lyrics = result?;
        if let Some(l) = &mut lyrics {
            shift_lines(&mut l.synced, choice.offset_ms);
            l.offset_ms = choice.offset_ms;
        }
        Ok(lyrics)
    }

    /// The lyrics versions of `track` (LRCLIB's records, best first, then
    /// YouTube Music's) with the automatic pick marked, and the user's choice.
    pub fn versions(&self, track: &Track, catalog: &dyn Catalog, use_lrclib: bool) -> Result<LyricsVersions> {
        let choice = self.choices.get(&track.video_id);
        let q = Query::of(track);
        let mut data = self.song(&track.video_id);
        let auto = match self.auto(track, &q, catalog, use_lrclib, &mut data) {
            Ok((pick, _)) => pick,
            Err(e) => {
                tracing::debug!("lyrics: {e}");
                LyricsPick::Off
            }
        };
        let mut records = Vec::new();
        if use_lrclib {
            records.extend(self.exact(&q, &mut data));
            records.extend(self.search(&q, &mut data));
            if let LyricsPick::Lrclib(id) = choice.version {
                records.extend(self.record(id, &mut data));
            }
        }
        let ytm = self.ytm(track, catalog, &mut data).unwrap_or_else(|e| {
            tracing::debug!("catalog lyrics: {e}");
            None
        });
        self.keep(&track.video_id, data);
        Ok(LyricsVersions { versions: list_versions(records, ytm.as_ref(), track, &q, auto), choice })
    }

    /// The user's choice for a song (the default when none was made).
    pub fn choice(&self, id: &VideoId) -> LyricsChoice {
        self.choices.get(id)
    }

    /// Saves the user's choice for a song; the next [`Self::lyrics`] call
    /// follows it.
    pub fn set_choice(&self, id: &VideoId, choice: LyricsChoice) -> Result<()> {
        if !id.looks_valid() {
            return Err(GengfiError::invalid(format!("invalid video id {:?}", id.as_str())));
        }
        if choice.offset_ms.abs() > LYRICS_OFFSET_MAX_MS {
            return Err(GengfiError::invalid(format!(
                "offset_ms must be between -{LYRICS_OFFSET_MAX_MS} and {LYRICS_OFFSET_MAX_MS}"
            )));
        }
        self.choices.set(id, choice)
    }
}

/// Builds the versions list: usable LRCLIB records (each once, best first),
/// then YouTube Music's lyrics; the automatic pick goes first.
fn list_versions(
    records: Vec<Record>,
    ytm: Option<&Lyrics>,
    track: &Track,
    q: &Query,
    auto: LyricsPick,
) -> Vec<LyricsVersion> {
    let artist = q.artist.to_lowercase();
    let mut seen = HashSet::new();
    let mut records: Vec<Record> = records.into_iter().filter(|r| usable(r) && seen.insert(r.id)).collect();
    records.sort_by_key(|r| std::cmp::Reverse((plausible(r, &artist, q.secs), rank(r, q.secs))));
    let mut out: Vec<LyricsVersion> = records
        .into_iter()
        .take(MAX_VERSIONS)
        .map(|r| LyricsVersion {
            version: LyricsPick::Lrclib(r.id),
            track: r.track_name,
            artist: r.artist_name,
            album: Some(r.album_name).filter(|a| !a.trim().is_empty()),
            duration_ms: r.duration.filter(|d| *d > 0.0).map(|d| (d * 1000.0).round() as u64),
            synced: has_text(&r.synced_lyrics),
            instrumental: r.instrumental,
            auto: false,
        })
        .collect();
    if let Some(lyrics) = ytm {
        out.push(LyricsVersion {
            version: LyricsPick::Ytm,
            track: track.title.clone(),
            artist: track.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", "),
            album: track.album.as_ref().map(|a| a.name.clone()),
            duration_ms: track.duration_ms,
            synced: !lyrics.synced.is_empty(),
            instrumental: false,
            auto: false,
        });
    }
    for v in &mut out {
        v.auto = v.version == auto;
    }
    out.sort_by_key(|v| !v.auto);
    out
}

/// Index of the line sung at `position_ms` (the last line started before it).
pub fn active_line(lines: &[LyricLine], position_ms: u64) -> Option<usize> {
    match lines.partition_point(|l| l.start_ms <= position_ms) {
        0 => None,
        n => Some(n - 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    // Invented lines only: real song lyrics are never used as fixtures.
    const LRC: &str = "[ar:Test Band]\n[ti:Test Song]\n[offset:+250]\n[00:01.00]First made-up line\n[00:04.5]Second line\n[00:09.120][01:02.00]Chorus words\n[00:20.00]\nnot a lyric line\n[xx:yy]junk";

    #[test]
    fn parses_lrc_with_offset_and_repeats() {
        let lines = parse_lrc(LRC);
        let starts: Vec<u64> = lines.iter().map(|l| l.start_ms).collect();
        assert_eq!(starts, vec![750, 4_250, 8_870, 19_750, 61_750]);
        assert_eq!(lines[0].text, "First made-up line");
        assert_eq!(lines[2].text, "Chorus words");
        assert_eq!(lines[4].text, "Chorus words");
        assert_eq!(lines[3].text, "", "instrumental gaps are kept");
        assert_eq!(parse_stamp("02:03:5"), Some(123_500));
        assert_eq!(parse_stamp("1:75.00"), None);
        assert!(parse_lrc("").is_empty());
    }

    #[test]
    fn active_line_lookup() {
        let lines = parse_lrc("[00:01.00]a\n[00:02.00]b");
        assert_eq!(active_line(&lines, 500), None);
        assert_eq!(active_line(&lines, 1_000), Some(0));
        assert_eq!(active_line(&lines, 9_000), Some(1));
    }

    #[test]
    fn cleans_youtube_titles() {
        assert_eq!(clean_title("Song Name (Official Music Video)"), "Song Name");
        assert_eq!(clean_title("Song Name [Official Audio] (Remastered 2011)"), "Song Name");
        assert_eq!(clean_title("Song (Acoustic Version)"), "Song (Acoustic Version)");
        assert_eq!(clean_title("Song Name (feat. Somebody)"), "Song Name");
        assert_eq!(clean_title("Song Name ft. Somebody - "), "Song Name");
        assert_eq!(clean_title("  Plain  "), "Plain");
    }

    fn record(json: serde_json::Value) -> Record {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn records_and_matching() {
        let synced = record(serde_json::json!({
            "trackName": "Song", "artistName": "Band", "duration": 200.0,
            "plainLyrics": "Made-up line", "syncedLyrics": "[00:01.00]Made-up line"
        }));
        let l = record_to_lyrics(&synced).unwrap();
        assert_eq!(l.synced.len(), 1);
        assert_eq!(l.source.as_deref(), Some(SOURCE));
        let inst = record_to_lyrics(&record(serde_json::json!({"instrumental": true}))).unwrap();
        assert!(inst.text.contains("Instrumental"));
        assert!(record_to_lyrics(&record(serde_json::json!({"trackName": "x"}))).is_none());

        let results = vec![
            record(serde_json::json!({"artistName": "Band", "duration": 260.0, "syncedLyrics": "[00:01.00]x"})),
            record(serde_json::json!({"artistName": "Band", "duration": 201.0, "plainLyrics": "y"})),
            record(serde_json::json!({"artistName": "Band", "duration": 199.0, "syncedLyrics": "[00:01.00]z"})),
            record(serde_json::json!({"artistName": "Other", "duration": 200.0, "syncedLyrics": "[00:01.00]w"})),
        ];
        let best = best_match(&results, "Band", Some(200.0)).unwrap();
        assert_eq!(best.synced_lyrics.as_deref(), Some("[00:01.00]z"), "synced, right artist, close duration");
        assert!(best_match(&[], "Band", None).is_none());
    }

    #[test]
    fn url_encoding() {
        assert_eq!(encode("AC/DC & Co é"), "AC%2FDC%20%26%20Co%20%C3%A9");
    }

    #[test]
    fn shifting_lines() {
        let mut lines = parse_lrc("[00:01.00]a\n[00:03.00]b");
        shift_lines(&mut lines, 500);
        assert_eq!(lines.iter().map(|l| l.start_ms).collect::<Vec<_>>(), vec![1_500, 3_500]);
        shift_lines(&mut lines, -2_000);
        assert_eq!(lines.iter().map(|l| l.start_ms).collect::<Vec<_>>(), vec![0, 1_500], "never before the start");
    }

    /// A fake LRCLIB: an exact match (id 1), search results (ids 1 to 4) and
    /// `/get/<id>` for each of them. Every requested URL is logged.
    fn fake_lrclib() -> (LyricsService, Arc<Mutex<Vec<String>>>) {
        let records = serde_json::json!([
            {"id": 1, "trackName": "Song", "artistName": "Band", "albumName": "Album", "duration": 200.0,
             "plainLyrics": "Exact line", "syncedLyrics": "[00:01.00]Exact line"},
            {"id": 2, "trackName": "Song (Live)", "artistName": "Band", "duration": 240.0,
             "plainLyrics": "Live line", "syncedLyrics": "[00:02.00]Live line"},
            {"id": 3, "trackName": "Song", "artistName": "Band", "duration": 200.0, "plainLyrics": "Plain line"},
            {"id": 4, "trackName": "Song", "artistName": "Somebody else", "duration": 200.0},
            {"id": 1, "trackName": "Song", "artistName": "Band", "duration": 200.0, "syncedLyrics": "[00:01.00]Dup"}
        ]);
        let log = Arc::new(Mutex::new(Vec::new()));
        let seen = log.clone();
        let fetch: Fetch = Box::new(move |url: &str| {
            seen.lock().push(url.to_owned());
            let path = url.strip_prefix("http://lrclib.test/api").unwrap_or(url);
            let body = if path.starts_with("/search?") {
                Some(records.to_string())
            } else if path.starts_with("/get?") {
                Some(records[0].to_string())
            } else if let Some(id) = path.strip_prefix("/get/") {
                let id: u64 = id.parse().unwrap();
                records.as_array().unwrap().iter().find(|r| r["id"] == id).map(|r| r.to_string())
            } else {
                None
            };
            Ok(body)
        });
        (LyricsService::with_fetch("http://lrclib.test/api", fetch), log)
    }

    fn song() -> Track {
        Track {
            video_id: VideoId::new("aaaaaaaaaaa"),
            title: "Song (Official Video)".into(),
            artists: vec![gengfi_model::ArtistRef { id: None, name: "Band".into() }],
            duration_ms: Some(200_000),
            ..Default::default()
        }
    }

    fn first_line(l: Option<Lyrics>) -> Option<(u64, String)> {
        l.and_then(|l| l.synced.first().map(|f| (f.start_ms, f.text.clone())).or(Some((u64::MAX, l.text))))
    }

    #[test]
    fn choices_pick_the_version_and_shift_the_timing() {
        let (service, log) = fake_lrclib();
        let catalog = gengfi_plugin::testing::MockCatalog::default();
        let track = song();
        let id = &track.video_id;
        let get = || first_line(service.lyrics(&track, &catalog, true).unwrap());
        assert_eq!(get(), Some((1_000, "Exact line".into())), "automatic: the exact synced match");

        service.set_choice(id, LyricsChoice { version: LyricsPick::Lrclib(2), offset_ms: 500 }).unwrap();
        assert_eq!(get(), Some((2_500, "Live line".into())), "another record, shown later");
        service.set_choice(id, LyricsChoice { version: LyricsPick::Lrclib(2), offset_ms: -1_500 }).unwrap();
        assert_eq!(get(), Some((500, "Live line".into())), "an offset change is applied at once");
        let shifted = service.lyrics(&track, &catalog, true).unwrap().unwrap();
        assert_eq!(shifted.offset_ms, -1_500, "the lyrics say which shift they carry");
        service.set_choice(id, LyricsChoice { version: LyricsPick::Ytm, offset_ms: 0 }).unwrap();
        assert_eq!(get(), Some((u64::MAX, "La la la".into())), "YouTube Music's lyrics");
        service.set_choice(id, LyricsChoice { version: LyricsPick::Off, offset_ms: 0 }).unwrap();
        assert_eq!(get(), None, "no lyrics");
        service.set_choice(id, LyricsChoice { version: LyricsPick::Lrclib(99), offset_ms: 0 }).unwrap();
        assert_eq!(get(), Some((1_000, "Exact line".into())), "an unknown record falls back to automatic");
        service.set_choice(id, LyricsChoice::default()).unwrap();
        assert_eq!(get(), Some((1_000, "Exact line".into())));

        let urls = log.lock().clone();
        assert_eq!(urls.iter().filter(|u| u.contains("/get?")).count(), 1, "answers are cached: {urls:?}");
        assert_eq!(urls.iter().filter(|u| u.ends_with("/get/99")).count(), 1, "unknown records are asked by id");
        assert!(urls[0].contains("track_name=Song&artist_name=Band&duration=200"), "clean title: {}", urls[0]);
    }

    #[test]
    fn versions_list_marks_the_automatic_pick() {
        let (service, _) = fake_lrclib();
        let catalog = gengfi_plugin::testing::MockCatalog::default();
        let track = song();
        let list = service.versions(&track, &catalog, true).unwrap();
        let picks: Vec<String> = list.versions.iter().map(|v| v.version.to_string()).collect();
        // Record 4 has no lyrics; the duplicate of record 1 is listed once;
        // record 2 has another duration so it ranks below record 3.
        assert_eq!(picks, vec!["lrclib:1", "lrclib:3", "lrclib:2", "ytm"]);
        assert!(list.versions[0].auto && list.versions[0].synced);
        assert_eq!(list.versions[0].album.as_deref(), Some("Album"));
        assert_eq!(list.versions[0].duration_ms, Some(200_000));
        assert!(!list.versions[1].synced && !list.versions[1].auto);
        assert_eq!(list.versions[3].track, "Song (Official Video)");
        assert!(list.choice.is_default());

        let choice = LyricsChoice { version: LyricsPick::Ytm, offset_ms: -500 };
        service.set_choice(&track.video_id, choice).unwrap();
        assert_eq!(service.versions(&track, &catalog, true).unwrap().choice, choice);
        assert_eq!(service.choice(&track.video_id), choice);
    }

    #[test]
    fn lrclib_turned_off_sends_nothing() {
        let (service, log) = fake_lrclib();
        let catalog = gengfi_plugin::testing::MockCatalog::default();
        let track = song();
        service.set_choice(&track.video_id, LyricsChoice { version: LyricsPick::Lrclib(2), offset_ms: 0 }).unwrap();
        assert_eq!(first_line(service.lyrics(&track, &catalog, false).unwrap()), Some((u64::MAX, "La la la".into())));
        let list = service.versions(&track, &catalog, false).unwrap();
        assert_eq!(list.versions.len(), 1);
        assert!(list.versions[0].auto && list.versions[0].version == LyricsPick::Ytm);
        assert!(log.lock().is_empty());
    }

    #[test]
    fn choices_are_validated_saved_and_bounded() {
        let dir = std::env::temp_dir().join(format!("gengfi-lyrics-choices-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join(CHOICES_FILE);
        let id = VideoId::new("aaaaaaaaaaa");
        let choice = LyricsChoice { version: LyricsPick::Lrclib(5), offset_ms: 1_500 };

        let service = LyricsService::new().with_choices_file(path.clone());
        assert!(service.set_choice(&id, LyricsChoice { offset_ms: 5_001, ..choice }).is_err());
        assert!(service.set_choice(&VideoId::new("../x"), choice).is_err());
        service.set_choice(&id, choice).unwrap();
        assert_eq!(LyricsService::new().with_choices_file(path.clone()).choice(&id), choice, "kept on disk");
        service.set_choice(&id, LyricsChoice::default()).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "[]", "the default choice is not stored");

        // Corrupt file: ignored, then replaced by the next save.
        std::fs::write(&path, b"{not json").unwrap();
        let service = LyricsService::new().with_choices_file(path.clone());
        assert!(service.choice(&id).is_default());
        service.set_choice(&id, choice).unwrap();
        assert_eq!(LyricsService::new().with_choices_file(path.clone()).choice(&id), choice);

        // Bad entries are skipped one by one; the last entry of a song wins.
        let other = VideoId::new("bbbbbbbbbbb");
        std::fs::write(
            &path,
            r#"[{"id":"bbbbbbbbbbb","version":"ytm"},{"id":"bad"},{"id":"aaaaaaaaaaa","version":"weird"},
               {"id":"aaaaaaaaaaa","offset_ms":99999},{"id":"bbbbbbbbbbb","version":"none","offset_ms":-200}]"#,
        )
        .unwrap();
        let service = LyricsService::new().with_choices_file(path.clone());
        assert!(service.choice(&id).is_default());
        assert_eq!(service.choice(&other), LyricsChoice { version: LyricsPick::Off, offset_ms: -200 });
        let _ = std::fs::remove_dir_all(&dir);

        // At most MAX_CHOICES songs; the oldest are forgotten.
        let store = ChoiceStore::load(None);
        for i in 0..=MAX_CHOICES {
            store.set(&VideoId::new(format!("{i:011}")), choice).unwrap();
        }
        assert_eq!(store.entries.lock().len(), MAX_CHOICES);
        assert!(store.get(&VideoId::new(format!("{:011}", 0))).is_default());
        assert_eq!(store.get(&VideoId::new(format!("{MAX_CHOICES:011}"))), choice);
    }

    /// `cargo test -p gengfi-core lyrics::tests::live -- --ignored --nocapture`
    /// (network; checks counts only, never prints the lyrics).
    #[test]
    #[ignore = "network"]
    fn live_lrclib_lookup() {
        use gengfi_model::{AlbumRef, ArtistRef};
        let mut track = gengfi_model::Track {
            video_id: VideoId::new("aaaaaaaaaaa"),
            title: "Get Lucky (Official Audio)".into(),
            artists: vec![ArtistRef { id: None, name: "Daft Punk".into() }],
            album: Some(AlbumRef { id: None, name: "Random Access Memories".into() }),
            duration_ms: Some(369_000),
            ..Default::default()
        };
        let service = LyricsService::new();
        let found = service.lrclib(&track).expect("request").expect("known song");
        println!("synced lines: {}, plain chars: {}", found.synced.len(), found.text.len());
        assert!(found.synced.len() > 10);
        assert!(found.synced.windows(2).all(|w| w[0].start_ms <= w[1].start_ms));
        let catalog = gengfi_plugin::testing::MockCatalog::default();
        let versions = service.versions(&track, &catalog, true).expect("versions");
        println!("versions: {}", versions.versions.len());
        assert!(versions.versions.iter().any(|v| v.auto && v.synced));
        track.title = "zzzz no such song qqqq".into();
        track.artists[0].name = "nobody at all xyz".into();
        assert!(service.lrclib(&track).expect("request").is_none());
    }
}
