//! Lyrics: time-synced lyrics from LRCLIB (<https://lrclib.net>, free and
//! keyless) with YouTube Music's plain lyrics as the fallback.
//!
//! Only the song's title, artist, album and duration are sent to LRCLIB.
//! Results (including "not found") are cached in memory per video id.

use gengfi_model::service::Catalog;
use gengfi_model::{GengfiError, LyricLine, Lyrics, Result, Track, VideoId};
use parking_lot::Mutex;
use serde::Deserialize;
use std::collections::{HashMap, VecDeque};

const API: &str = "https://lrclib.net/api";
/// Lyrics kept in memory (a few KB each).
const CACHE_ENTRIES: usize = 64;
/// LRCLIB's own matching tolerance on the duration.
const DURATION_TOLERANCE_S: f64 = 3.0;
/// Bodies larger than this are rejected (a song's lyrics are a few KB).
const MAX_BODY: u64 = 512 * 1024;
const SOURCE: &str = "Lyrics from LRCLIB";

/// One LRCLIB record (`/api/get` and `/api/search` items).
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Record {
    track_name: String,
    artist_name: String,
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

fn record_to_lyrics(r: Record) -> Option<Lyrics> {
    if r.instrumental {
        return Some(Lyrics { text: "♪ Instrumental".into(), source: Some(SOURCE.into()), synced: Vec::new() });
    }
    let synced = r.synced_lyrics.as_deref().map(parse_lrc).unwrap_or_default();
    let plain = r.plain_lyrics.filter(|p| !p.trim().is_empty());
    let text = match plain {
        Some(p) => p,
        None if !synced.is_empty() => synced.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n"),
        None => return None,
    };
    Some(Lyrics { text, source: Some(SOURCE.into()), synced })
}

fn duration_matches(r: &Record, secs: Option<f64>) -> bool {
    match (r.duration, secs) {
        (Some(a), Some(b)) => (a - b).abs() <= DURATION_TOLERANCE_S,
        _ => true,
    }
}

/// Picks the best search result: synced first, then a close duration.
fn best_match(records: Vec<Record>, artist: &str, secs: Option<f64>) -> Option<Record> {
    let artist = artist.to_lowercase();
    records
        .into_iter()
        .filter(|r| duration_matches(r, secs))
        .filter(|r| {
            artist.is_empty()
                || r.artist_name.to_lowercase().contains(&artist)
                || artist.contains(&r.artist_name.to_lowercase())
        })
        .max_by_key(|r| {
            let synced = r.synced_lyrics.as_deref().is_some_and(|s| !s.trim().is_empty());
            let plain = r.plain_lyrics.as_deref().is_some_and(|s| !s.trim().is_empty());
            let closeness = match (r.duration, secs) {
                (Some(a), Some(b)) => 100 - ((a - b).abs() * 10.0).min(100.0) as i64,
                _ => 0,
            };
            (synced, plain || r.instrumental, closeness)
        })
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

/// Cached results by video id, plus their insertion order (oldest first).
type Cache = (HashMap<VideoId, Option<Lyrics>>, VecDeque<VideoId>);

/// The LRCLIB lookup plus a small in-memory cache.
pub struct LyricsService {
    agent: ureq::Agent,
    cache: Mutex<Cache>,
    api: String,
}

impl Default for LyricsService {
    fn default() -> Self {
        Self::new()
    }
}

impl LyricsService {
    pub fn new() -> Self {
        Self::with_api(API)
    }

    /// Service talking to another LRCLIB-compatible server (tests).
    pub fn with_api(api: &str) -> Self {
        Self {
            agent: crate::store::http_agent(std::time::Duration::from_secs(8)),
            cache: Mutex::new((HashMap::new(), VecDeque::new())),
            api: api.trim_end_matches('/').to_owned(),
        }
    }

    fn get_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Result<Option<T>> {
        let mut resp = self.agent.get(url).call().map_err(|e| GengfiError::network(format!("LRCLIB: {e}")))?;
        let status = resp.status().as_u16();
        if status == 404 {
            return Ok(None);
        }
        if status != 200 {
            return Err(GengfiError::network(format!("LRCLIB: HTTP {status}")));
        }
        let body = resp
            .body_mut()
            .with_config()
            .limit(MAX_BODY)
            .read_to_string()
            .map_err(|e| GengfiError::network(format!("LRCLIB: {e}")))?;
        serde_json::from_str(&body).map(Some).map_err(|e| GengfiError::network(format!("LRCLIB: bad JSON: {e}")))
    }

    /// LRCLIB lyrics for `track` (`None` when LRCLIB does not know the song).
    pub fn lrclib(&self, track: &Track) -> Result<Option<Lyrics>> {
        let title = clean_title(&track.title);
        let artist = track.artists.first().map(|a| a.name.trim().to_owned()).unwrap_or_default();
        if title.is_empty() {
            return Ok(None);
        }
        let secs = track.duration_ms.map(|d| d as f64 / 1000.0);
        if !artist.is_empty() {
            let mut url = format!("{}/get?track_name={}&artist_name={}", self.api, encode(&title), encode(&artist));
            if let Some(album) = track.album.as_ref().map(|a| a.name.trim()).filter(|a| !a.is_empty()) {
                url.push_str(&format!("&album_name={}", encode(album)));
            }
            if let Some(s) = secs {
                url.push_str(&format!("&duration={}", s.round() as u64));
            }
            if let Some(record) = self.get_json::<Record>(&url)?
                && let Some(lyrics) = record_to_lyrics(record)
            {
                return Ok(Some(lyrics));
            }
        }
        let mut url = format!("{}/search?track_name={}", self.api, encode(&title));
        if !artist.is_empty() {
            url.push_str(&format!("&artist_name={}", encode(&artist)));
        }
        let records = self.get_json::<Vec<Record>>(&url)?.unwrap_or_default();
        Ok(best_match(records, &artist, secs).and_then(record_to_lyrics))
    }

    fn cached(&self, id: &VideoId) -> Option<Option<Lyrics>> {
        self.cache.lock().0.get(id).cloned()
    }

    fn remember(&self, id: &VideoId, lyrics: &Option<Lyrics>) {
        let mut guard = self.cache.lock();
        let (map, order) = &mut *guard;
        if map.insert(id.clone(), lyrics.clone()).is_none() {
            order.push_back(id.clone());
        }
        while order.len() > CACHE_ENTRIES {
            if let Some(old) = order.pop_front() {
                map.remove(&old);
            }
        }
    }

    /// Lyrics for `track`: LRCLIB's synced lyrics when `use_lrclib`, else (or
    /// when it has none) the catalog's, then LRCLIB's plain text.
    pub fn lyrics(&self, track: &Track, catalog: &dyn Catalog, use_lrclib: bool) -> Result<Option<Lyrics>> {
        if let Some(hit) = self.cached(&track.video_id) {
            return Ok(hit);
        }
        let from_lrclib = if use_lrclib {
            self.lrclib(track).unwrap_or_else(|e| {
                tracing::debug!("{e}");
                None
            })
        } else {
            None
        };
        let result = match from_lrclib {
            Some(l) if !l.synced.is_empty() => Some(l),
            other => match catalog.lyrics(&track.video_id) {
                Ok(Some(yt)) => Some(yt),
                Ok(None) => other,
                Err(e) if other.is_some() => {
                    tracing::debug!("catalog lyrics: {e}");
                    other
                }
                Err(e) => return Err(e),
            },
        };
        self.remember(&track.video_id, &result);
        Ok(result)
    }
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
        let l = record_to_lyrics(synced).unwrap();
        assert_eq!(l.synced.len(), 1);
        assert_eq!(l.source.as_deref(), Some(SOURCE));
        let inst = record_to_lyrics(record(serde_json::json!({"instrumental": true}))).unwrap();
        assert!(inst.text.contains("Instrumental"));
        assert!(record_to_lyrics(record(serde_json::json!({"trackName": "x"}))).is_none());

        let results = vec![
            record(serde_json::json!({"artistName": "Band", "duration": 260.0, "syncedLyrics": "[00:01.00]x"})),
            record(serde_json::json!({"artistName": "Band", "duration": 201.0, "plainLyrics": "y"})),
            record(serde_json::json!({"artistName": "Band", "duration": 199.0, "syncedLyrics": "[00:01.00]z"})),
            record(serde_json::json!({"artistName": "Other", "duration": 200.0, "syncedLyrics": "[00:01.00]w"})),
        ];
        let best = best_match(results, "Band", Some(200.0)).unwrap();
        assert_eq!(best.synced_lyrics.as_deref(), Some("[00:01.00]z"), "synced, right artist, close duration");
        assert!(best_match(Vec::new(), "Band", None).is_none());
    }

    #[test]
    fn url_encoding() {
        assert_eq!(encode("AC/DC & Co é"), "AC%2FDC%20%26%20Co%20%C3%A9");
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
        track.title = "zzzz no such song qqqq".into();
        track.artists[0].name = "nobody at all xyz".into();
        assert!(service.lrclib(&track).expect("request").is_none());
    }
}
