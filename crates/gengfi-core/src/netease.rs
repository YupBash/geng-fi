//! Lyrics from NetEase Cloud Music (keyless public API): many songs are timed
//! word by word there (its "YRC" format), and Japanese songs often come with
//! their romaji. Only the song's title and artist are sent, like to LRCLIB.

use crate::lyrics::parse_lrc;
use gengfi_model::{LyricLine, LyricWord, Lyrics};
use serde::Deserialize;

pub const API: &str = "https://music.163.com/api";
pub const SOURCE: &str = "Lyrics from NetEase Cloud Music";
/// Duration difference accepted between the song played and NetEase's.
const DURATION_TOLERANCE_MS: u64 = 3_000;
/// Romaji lines are matched to lyrics lines this close in time.
const ROMAJI_MATCH_MS: u64 = 400;

/// One search result.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Song {
    pub id: u64,
    pub name: String,
    pub artists: Vec<Artist>,
    /// Milliseconds.
    pub duration: u64,
    pub album: Option<Album>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Artist {
    pub name: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Album {
    pub name: String,
}

impl Song {
    pub fn artist_line(&self) -> String {
        self.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ")
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct SearchDoc {
    result: SearchResult,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct SearchResult {
    songs: Vec<Song>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct LyricDoc {
    lrc: Text,
    yrc: Text,
    romalrc: Text,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Text {
    lyric: String,
}

pub fn search_url(api: &str, title: &str, artist: &str) -> String {
    let q = if artist.is_empty() { title.to_owned() } else { format!("{title} {artist}") };
    format!("{api}/search/get?s={}&type=1&limit=10", crate::lyrics::encode(&q))
}

pub fn lyric_url(api: &str, id: u64) -> String {
    format!("{api}/song/lyric/v1?id={id}&lv=1&yv=1&rv=1&tv=-1")
}

pub fn parse_search(body: &str) -> Vec<Song> {
    serde_json::from_str::<SearchDoc>(body).map(|d| d.result.songs).unwrap_or_default()
}

/// Letters and digits only, lower case: for comparing names loosely.
fn key(s: &str) -> String {
    gengfi_model::fold(s).chars().filter(|c| c.is_alphanumeric()).collect()
}

/// The search result that is this song: same title, an artist in common
/// (when known) and the same duration (when known).
pub fn best_match<'a>(songs: &'a [Song], title: &str, artist: &str, duration_ms: Option<u64>) -> Option<&'a Song> {
    let (title, artist) = (key(title), key(artist));
    songs
        .iter()
        .filter(|s| {
            let name = key(s.name.split(['(', '（', '[']).next().unwrap_or(&s.name));
            let same_title =
                !name.is_empty() && (name == title || title.starts_with(&name) || name.starts_with(&title));
            let same_length =
                duration_ms.is_none_or(|d| s.duration == 0 || s.duration.abs_diff(d) <= DURATION_TOLERANCE_MS);
            same_title && same_length && (artist.is_empty() || artist_score(s, &artist) > 0)
        })
        // The artist named exactly first, then the closest duration.
        .max_by_key(|s| {
            let gap = duration_ms.map_or(0, |d| s.duration.abs_diff(d));
            (artist_score(s, &artist), std::cmp::Reverse(gap), std::cmp::Reverse(s.id))
        })
}

/// 2: an artist named exactly, 1: one name containing the other, 0: none.
fn artist_score(s: &Song, artist: &str) -> u8 {
    s.artists
        .iter()
        .map(|a| {
            let a = key(&a.name);
            if a.is_empty() || artist.is_empty() {
                0
            } else if a == artist {
                2
            } else {
                u8::from(a.contains(artist) || artist.contains(&a))
            }
        })
        .max()
        .unwrap_or(0)
}

/// Credit lines NetEase puts at the top ("作词 : …").
fn is_credit(text: &str) -> bool {
    let t = text.trim();
    [
        "作词",
        "作曲",
        "编曲",
        "制作人",
        "混音",
        "母带",
        "和声",
        "吉他",
        "贝斯",
        "鼓",
        "监制",
        "录音",
        "Lyrics by",
        "Composed by",
    ]
    .iter()
    .any(|k| t.starts_with(k) && t[k.len()..].trim_start().starts_with([':', '：']))
}

/// YRC: `[start,duration](word start,word duration,0)word…` per line.
pub fn parse_yrc(text: &str) -> Vec<LyricLine> {
    let mut lines = Vec::new();
    for raw in text.lines().map(str::trim) {
        let Some(rest) = raw.strip_prefix('[') else { continue };
        let Some((head, mut body)) = rest.split_once(']') else { continue };
        let Some(start) = head.split(',').next().and_then(|s| s.trim().parse::<u64>().ok()) else { continue };
        let mut words = Vec::new();
        while let Some(inner) = body.strip_prefix('(') {
            let Some((stamp, after)) = inner.split_once(')') else { break };
            let mut nums = stamp.split(',').map(|n| n.trim().parse::<u64>().ok());
            let (Some(Some(ws)), Some(Some(wd))) = (nums.next(), nums.next()) else { break };
            let end = after.find('(').unwrap_or(after.len());
            let word = &after[..end];
            body = &after[end..];
            // One space between words, however the source spaced them.
            let after_space = words.last().is_none_or(|w: &LyricWord| w.text.ends_with(' '));
            let mut word = if after_space { word.trim_start() } else { word }.replace(char::is_whitespace, " ");
            while word.ends_with("  ") {
                word.pop();
            }
            if !word.is_empty() {
                words.push(LyricWord { start_ms: ws, end_ms: ws + wd, text: word });
            }
        }
        let text: String = words.iter().map(|w| w.text.as_str()).collect::<String>().trim().to_owned();
        if text.is_empty() || is_credit(&text) {
            continue;
        }
        lines.push(LyricLine { start_ms: start, text, words, romaji: None });
    }
    lines.sort_by_key(|l| l.start_ms);
    lines
}

/// The lyrics of a NetEase lyric document: word-timed when it has YRC, else
/// line-timed; romaji added from its romaji LRC, else read from the kana.
pub fn parse_lyrics(body: &str) -> Option<Lyrics> {
    let doc: LyricDoc = serde_json::from_str(body).ok()?;
    let mut synced = parse_yrc(&doc.yrc.lyric);
    if synced.is_empty() {
        synced = parse_lrc(&doc.lrc.lyric).into_iter().filter(|l| !is_credit(&l.text)).collect();
    }
    if synced.iter().all(|l| l.text.trim().is_empty()) {
        return None;
    }
    let romaji = parse_lrc(&doc.romalrc.lyric);
    for line in &mut synced {
        let from_source = romaji
            .iter()
            .filter(|r| !r.text.trim().is_empty() && r.start_ms.abs_diff(line.start_ms) <= ROMAJI_MATCH_MS)
            .min_by_key(|r| r.start_ms.abs_diff(line.start_ms))
            .map(|r| crate::romaji::latin_punctuation(r.text.trim()));
        line.romaji = from_source.or_else(|| crate::romaji::line(&line.text));
    }
    let text = synced.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n");
    Some(Lyrics { text, source: Some(SOURCE.into()), synced, offset_ms: 0 })
}

/// Gives `lines` (another source's) the romaji of the same lines in `from`:
/// same text first, else the line starting closest in time.
pub fn borrow_romaji(lines: &mut [LyricLine], from: &[LyricLine]) {
    if !from.iter().any(|l| l.romaji.is_some()) {
        return;
    }
    for line in lines.iter_mut().filter(|l| l.romaji.is_none() && !l.text.trim().is_empty()) {
        let text = key(&line.text);
        let same_text = from.iter().filter(|f| key(&f.text) == text).min_by_key(|f| f.start_ms.abs_diff(line.start_ms));
        let close = || {
            from.iter()
                .filter(|f| f.start_ms.abs_diff(line.start_ms) <= 1_500)
                .min_by_key(|f| f.start_ms.abs_diff(line.start_ms))
        };
        line.romaji = same_text.or_else(close).and_then(|f| f.romaji.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Invented lines only: real song lyrics are never used as fixtures.
    const YRC: &str = "{\"t\":0,\"c\":[{\"tx\":\"作词: \"},{\"tx\":\"Someone\"}]}\n[1000,1500](1000,400,0)Made (1400,300,0)up (1700,800,0)words\n[3000,900](3000,900,0)Again(3500,100,0)  (3600,200,0) twice\n[500,200](500,200,0)作词 : Someone";

    #[test]
    fn yrc_lines_keep_their_word_timing() {
        let lines = parse_yrc(YRC);
        assert_eq!(lines.len(), 2, "credits dropped: {lines:?}");
        assert_eq!(lines[0].start_ms, 1000);
        assert_eq!(lines[0].text, "Made up words");
        let words: Vec<(u64, u64, &str)> =
            lines[0].words.iter().map(|w| (w.start_ms, w.end_ms, w.text.as_str())).collect();
        assert_eq!(words, vec![(1000, 1400, "Made "), (1400, 1700, "up "), (1700, 2500, "words")]);
        assert_eq!(lines[1].text, "Again twice", "spaces collapsed");
        let progress: Vec<f32> = lines[0].word_progress(1550).map(|(_, p)| p).collect();
        assert_eq!(progress, vec![1.0, 0.5, 0.0]);
    }

    #[test]
    fn documents_fall_back_to_line_timing_and_add_romaji() {
        let doc = serde_json::json!({
            "lrc": {"lyric": "[00:00.50]作词 : Someone\n[00:01.00]ありがとう\n[00:03.00]漢字の行"},
            "romalrc": {"lyric": "[00:03.10]kanji no gyou"}
        });
        let l = parse_lyrics(&doc.to_string()).unwrap();
        assert_eq!(l.synced.len(), 2);
        assert!(l.synced[0].words.is_empty());
        assert_eq!(l.synced[0].romaji.as_deref(), Some("arigatou"), "read from the kana");
        assert_eq!(l.synced[1].romaji.as_deref(), Some("kanji no gyou"), "NetEase's romaji");
        assert_eq!(l.source.as_deref(), Some(SOURCE));
        assert!(parse_lyrics("{\"lrc\":{\"lyric\":\"\"}}").is_none());
        assert!(parse_lyrics("not json").is_none());
    }

    #[test]
    fn romaji_is_borrowed_by_text_then_by_time() {
        let line = |ms, text: &str, romaji: Option<&str>| LyricLine {
            start_ms: ms,
            text: text.into(),
            romaji: romaji.map(Into::into),
            ..Default::default()
        };
        let from = vec![line(1_000, "一行目", Some("ichi gyou me")), line(5_000, "二行目", Some("ni gyou me"))];
        let mut lines = vec![line(1_300, "一行目", None), line(4_200, "別の字", None), line(9_000, "遠い", None)];
        borrow_romaji(&mut lines, &from);
        assert_eq!(lines[0].romaji.as_deref(), Some("ichi gyou me"));
        assert_eq!(lines[1].romaji.as_deref(), Some("ni gyou me"));
        assert_eq!(lines[2].romaji, None);
    }

    #[test]
    fn the_right_song_is_picked() {
        let song = |id, name: &str, artist: &str, duration| Song {
            id,
            name: name.into(),
            artists: vec![Artist { name: artist.into() }],
            duration,
            album: None,
        };
        let songs = vec![
            song(1, "Other Song", "Band", 200_000),
            song(2, "Song", "Cover Band", 200_000),
            song(3, "Song (Live)", "Band", 260_000),
            song(4, "Song", "Band", 201_500),
        ];
        assert_eq!(best_match(&songs, "Song", "Band", Some(200_000)).map(|s| s.id), Some(4));
        assert_eq!(best_match(&songs, "Song", "Nobody", Some(200_000)).map(|s| s.id), None);
        assert_eq!(best_match(&songs, "song", "", None).map(|s| s.id), Some(2));
    }
}
