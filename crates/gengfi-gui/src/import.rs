//! Brings playlists from elsewhere: a Spotify link (playlist, album or
//! track, read from Spotify's public embed page, no account needed), a CSV
//! export (Exportify and similar) or a pasted list of "Artist - Title" lines.
//! Each song is looked up on YouTube Music; the matches become a new
//! playlist in the user's library, or the queue.

use crate::i18n::{tr, trf};
use gengfi_client::Client;
use gengfi_model::service::CreatePlaylist;
use gengfi_model::{MediaItem, PlaylistId, Privacy, SearchFilter, Track};
use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

/// Most songs taken from one import (keeps memory and time bounded).
pub const MAX_SONGS: usize = 1000;
/// Most characters accepted in the text box.
pub const MAX_INPUT: usize = 512 * 1024;
const SEARCH_WORKERS: usize = 4;
/// Spotify's public page lists this many songs at most.
pub const SPOTIFY_PAGE_LIMIT: usize = 100;

/// A song to find.
#[derive(Clone, Debug, PartialEq)]
pub struct Wanted {
    pub title: String,
    pub artist: String,
    pub duration_ms: Option<u64>,
}

impl Wanted {
    fn label(&self) -> String {
        if self.artist.is_empty() { self.title.clone() } else { format!("{} - {}", self.artist, self.title) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpotifyKind {
    Playlist,
    Album,
    Track,
}

/// What the user pasted.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Spotify(SpotifyKind, String),
    Lines(Vec<Wanted>),
}

/// Reads the text box: a Spotify link, a CSV or a list of songs.
pub fn parse_source(input: &str) -> Option<Source> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }
    if let Some(link) = spotify_link(input) {
        return Some(Source::Spotify(link.0, link.1));
    }
    let songs = parse_lines(input);
    (!songs.is_empty()).then_some(Source::Lines(songs))
}

/// `https://open.spotify.com/intl-fr/playlist/ID?si=…` or `spotify:album:ID`.
pub fn spotify_link(text: &str) -> Option<(SpotifyKind, String)> {
    let text = text.trim();
    if text.contains(char::is_whitespace) {
        return None;
    }
    let parts: Vec<&str> = if let Some(rest) = text.strip_prefix("spotify:") {
        rest.split(':').collect()
    } else {
        let rest = text.strip_prefix("https://").or_else(|| text.strip_prefix("http://")).unwrap_or(text);
        let rest = rest.strip_prefix("open.spotify.com/")?;
        let path = rest.split(['?', '#']).next()?;
        path.split('/').filter(|p| !p.starts_with("intl-") && *p != "embed" && !p.is_empty()).collect()
    };
    let (kind, id) = (parts.first()?, parts.get(1)?);
    let kind = match *kind {
        "playlist" => SpotifyKind::Playlist,
        "album" => SpotifyKind::Album,
        "track" => SpotifyKind::Track,
        _ => return None,
    };
    let valid = (10..=40).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric());
    valid.then(|| (kind, (*id).to_owned()))
}

/// Splits one CSV line (quotes, doubled quotes).
fn csv_fields(line: &str, sep: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            c if c == sep && !quoted => out.push(std::mem::take(&mut cur)),
            c => cur.push(c),
        }
    }
    out.push(cur);
    out.into_iter().map(|f| f.trim().to_owned()).collect()
}

/// Songs from pasted text: a CSV with a header (Exportify, TuneMyMusic…) or
/// one song per line ("Artist - Title", "Title by Artist", "Artist<TAB>Title").
pub fn parse_lines(text: &str) -> Vec<Wanted> {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let Some(first) = lines.first() else { return Vec::new() };
    let sep = [',', ';', '\t'].into_iter().max_by_key(|s| first.matches(*s).count()).unwrap_or(',');
    let header: Vec<String> = csv_fields(first, sep).iter().map(|h| h.to_lowercase()).collect();
    let col = |names: &[&str]| header.iter().position(|h| names.iter().any(|n| h == n));
    let title_col = col(&["track name", "title", "track", "name", "song", "song name", "track title"]);
    let artist_col = col(&["artist name(s)", "artist name", "artist", "artists", "artist(s)"]);
    let duration_col = col(&["duration (ms)", "duration_ms", "track duration (ms)"]);
    let mut out = Vec::new();
    if let (Some(t), Some(a)) = (title_col, artist_col) {
        for line in &lines[1..] {
            let f = csv_fields(line, sep);
            let title = f.get(t).cloned().unwrap_or_default();
            if title.is_empty() {
                continue;
            }
            // Exportify separates several artists with commas or semicolons.
            let artist = f.get(a).map(|a| a.split([';', ',']).next().unwrap_or("").trim().to_owned());
            let duration_ms = duration_col.and_then(|d| f.get(d)).and_then(|d| d.parse().ok());
            out.push(Wanted { title, artist: artist.unwrap_or_default(), duration_ms });
        }
    } else {
        for line in lines {
            let line = line.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ')').trim();
            let (artist, title) = if let Some((a, t)) = line.split_once(" - ").or_else(|| line.split_once(" – ")) {
                (a, t)
            } else if let Some((t, a)) = line.rsplit_once(" by ") {
                (a, t)
            } else if let Some((a, t)) = line.split_once('\t') {
                (a, t)
            } else {
                ("", line)
            };
            if !title.trim().is_empty() {
                out.push(Wanted {
                    title: title.trim().to_owned(),
                    artist: artist.trim().to_owned(),
                    duration_ms: None,
                });
            }
        }
    }
    out.truncate(MAX_SONGS);
    out
}

/// Reads a public Spotify playlist, album or track: (name, songs).
pub fn fetch_spotify(kind: SpotifyKind, id: &str) -> Result<(String, Vec<Wanted>), String> {
    let kind_path = match kind {
        SpotifyKind::Playlist => "playlist",
        SpotifyKind::Album => "album",
        SpotifyKind::Track => "track",
    };
    let url = format!("https://open.spotify.com/embed/{kind_path}/{id}");
    let agent = crate::updater::https_agent(
        Duration::from_secs(10),
        Duration::from_secs(30),
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36",
    );
    let page = agent
        .get(&url)
        .call()
        .map_err(|e| match e {
            ureq::Error::StatusCode(404) => tr("Spotify doesn't know this link (private or deleted?)").to_owned(),
            e => trf("couldn't reach Spotify ({error})", &[("error", &e.to_string())]),
        })?
        .into_body()
        .with_config()
        .limit(8 * 1024 * 1024)
        .read_to_string()
        .map_err(|e| trf("couldn't reach Spotify ({error})", &[("error", &e.to_string())]))?;
    parse_spotify_embed(&page).ok_or_else(|| tr("Spotify's page changed: paste the song list instead").to_owned())
}

/// Reads the `__NEXT_DATA__` JSON of an embed page.
pub fn parse_spotify_embed(page: &str) -> Option<(String, Vec<Wanted>)> {
    let start_tag = page.find("id=\"__NEXT_DATA__\"")?;
    let start = start_tag + page[start_tag..].find('>')? + 1;
    let end = start + page[start..].find("</script>")?;
    let json: serde_json::Value = serde_json::from_str(&page[start..end]).ok()?;
    let entity = json.pointer("/props/pageProps/state/data/entity")?;
    let name = entity.get("name").or_else(|| entity.get("title"))?.as_str()?.to_owned();
    let song = |t: &serde_json::Value| {
        Some(Wanted {
            title: t.get("title").or_else(|| t.get("name"))?.as_str()?.to_owned(),
            artist: t
                .get("subtitle")
                .and_then(|s| s.as_str())
                .map(|s| s.split(',').next().unwrap_or("").trim().to_owned())
                .or_else(|| t.pointer("/artists/0/name").and_then(|n| n.as_str()).map(str::to_owned))
                .unwrap_or_default(),
            duration_ms: t.get("duration").and_then(|d| d.as_u64()),
        })
    };
    let songs: Vec<Wanted> = match entity.get("trackList").and_then(|l| l.as_array()) {
        Some(list) => list.iter().filter_map(song).take(MAX_SONGS).collect(),
        None => song(entity).into_iter().collect(),
    };
    (!songs.is_empty()).then_some((name, songs))
}

/// Lower-case words only, without "(feat. …)", "- Remastered 2011" and the like.
fn normalize(s: &str) -> String {
    let mut s = s.to_lowercase();
    for cut in [" (feat", " [feat", " feat.", " ft.", " (with ", " - remaster", " - live", " (remaster", " - single"] {
        if let Some(i) = s.find(cut) {
            s.truncate(i);
        }
    }
    s.chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn words(s: &str) -> std::collections::HashSet<String> {
    normalize(s).split(' ').filter(|w| !w.is_empty()).map(str::to_owned).collect()
}

/// Share of `wanted`'s words found in `found` (0..=1).
fn overlap(wanted: &str, found: &str) -> f32 {
    let w = words(wanted);
    if w.is_empty() {
        return 0.0;
    }
    let f = words(found);
    w.iter().filter(|x| f.contains(*x)).count() as f32 / w.len() as f32
}

/// Score of a search result for `wanted` (higher is better; < 0.5 = no match).
pub fn score(wanted: &Wanted, track: &Track) -> f32 {
    let title = overlap(&wanted.title, &track.title).max(if normalize(&wanted.title) == normalize(&track.title) {
        1.0
    } else {
        0.0
    });
    let artists: String = track.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(" ");
    let artist = if wanted.artist.is_empty() { 0.5 } else { overlap(&wanted.artist, &artists) };
    let duration = match (wanted.duration_ms, track.duration_ms) {
        (Some(a), Some(b)) => {
            let diff = a.abs_diff(b);
            if diff < 5_000 {
                0.2
            } else if diff > 30_000 {
                -0.3
            } else {
                0.0
            }
        }
        _ => 0.0,
    };
    title * 0.6 + artist * 0.4 + duration
}

/// The best search result for `wanted`, if one is close enough.
pub fn best_match<'a>(wanted: &Wanted, candidates: impl IntoIterator<Item = &'a Track>) -> Option<&'a Track> {
    candidates
        .into_iter()
        .map(|t| (score(wanted, t), t))
        .filter(|(s, _)| *s >= 0.5)
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, t)| t)
}

/// Where the matched songs go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// A new private playlist in the library (needs to be signed in).
    Playlist,
    /// Replace the queue and play.
    Queue,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Phase {
    #[default]
    Reading,
    Matching,
    Saving,
    Done,
    Failed(String),
}

/// Progress of an import, shared with the UI.
#[derive(Debug, Default)]
pub struct Progress {
    pub phase: Phase,
    pub name: String,
    pub total: usize,
    pub done: usize,
    pub found: usize,
    /// The songs not found, as searched.
    pub missing: Vec<String>,
    pub playlist: Option<PlaylistId>,
    /// True when Spotify's page may have cut a longer list.
    pub maybe_truncated: bool,
}

pub type Shared = Arc<Mutex<Progress>>;

/// Starts an import on a background thread.
pub fn start(client: Client, source: Source, target: Target, ctx: egui::Context) -> Shared {
    let shared: Shared = Arc::default();
    let worker = shared.clone();
    let spawned = std::thread::Builder::new().name("gengfi-import".into()).spawn(move || {
        let outcome = run(&client, source, target, &worker, &ctx);
        if let Err(e) = outcome {
            worker.lock().phase = Phase::Failed(e);
        }
        ctx.request_repaint();
    });
    if let Err(e) = spawned {
        shared.lock().phase = Phase::Failed(e.to_string());
    }
    shared
}

fn run(client: &Client, source: Source, target: Target, shared: &Shared, ctx: &egui::Context) -> Result<(), String> {
    let (name, songs, from_spotify) = match source {
        Source::Spotify(kind, id) => {
            let (name, songs) = fetch_spotify(kind, &id)?;
            (name, songs, kind == SpotifyKind::Playlist)
        }
        Source::Lines(songs) => (tr("Imported playlist").to_owned(), songs, false),
    };
    let total = songs.len();
    {
        let mut p = shared.lock();
        p.name = name.clone();
        p.total = total;
        p.phase = Phase::Matching;
        p.maybe_truncated = from_spotify && total == SPOTIFY_PAGE_LIMIT;
    }
    ctx.request_repaint();

    // A few searches at a time, in order of the list.
    let next = AtomicUsize::new(0);
    let found: Mutex<Vec<Option<Track>>> = Mutex::new(vec![None; total]);
    let not_found: Mutex<Vec<(usize, String)>> = Mutex::default();
    std::thread::scope(|scope| {
        for _ in 0..SEARCH_WORKERS.min(total.max(1)) {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(song) = songs.get(i) else { break };
                    let query = song.label();
                    let hit = client.search(&query, SearchFilter::Songs, None).ok().and_then(|r| {
                        let tracks =
                            r.top_result.iter().chain(r.sections.iter().flat_map(|s| s.items.iter())).filter_map(
                                |item| match item {
                                    MediaItem::Track(t) => Some(t),
                                    _ => None,
                                },
                            );
                        best_match(song, tracks).cloned()
                    });
                    let hit_found = hit.is_some();
                    match hit {
                        Some(t) => found.lock()[i] = Some(t),
                        None => not_found.lock().push((i, query)),
                    }
                    let mut p = shared.lock();
                    p.done += 1;
                    p.found += usize::from(hit_found);
                    drop(p);
                    ctx.request_repaint();
                }
            });
        }
    });
    let found = found.into_inner();
    let mut not_found = not_found.into_inner();
    not_found.sort_by_key(|(i, _)| *i);
    shared.lock().missing = not_found.into_iter().map(|(_, q)| q).collect();
    let tracks: Vec<Track> = found.into_iter().flatten().collect();
    if tracks.is_empty() {
        return Err(tr("none of the songs were found on YouTube Music").to_owned());
    }
    shared.lock().phase = Phase::Saving;
    ctx.request_repaint();
    match target {
        Target::Playlist => {
            let request = CreatePlaylist {
                title: name,
                description: tr("Imported with Geng-fi").to_owned(),
                privacy: Privacy::Private,
                video_ids: tracks.iter().map(|t| t.video_id.clone()).collect(),
            };
            let id = client
                .create_playlist(&request)
                .map_err(|e| trf("couldn't create the playlist ({error}). Signed in?", &[("error", &e.to_string())]))?;
            shared.lock().playlist = Some(id);
        }
        Target::Queue => {
            client
                .command(&gengfi_model::Command::PlayTracks { tracks, start_index: 0, origin_title: Some(name) })
                .map_err(|e| e.to_string())?;
        }
    }
    shared.lock().phase = Phase::Done;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_model::{ArtistRef, VideoId};

    fn track(title: &str, artist: &str, ms: u64) -> Track {
        Track {
            video_id: VideoId::new("abcdefghijk"),
            title: title.into(),
            artists: vec![ArtistRef { name: artist.into(), id: None }],
            duration_ms: Some(ms),
            ..Default::default()
        }
    }

    #[test]
    fn spotify_links() {
        let id = "37i9dQZF1DXcBWIGoYBM5M";
        let want = Some((SpotifyKind::Playlist, id.to_owned()));
        assert_eq!(spotify_link(&format!("https://open.spotify.com/playlist/{id}?si=abc")), want);
        assert_eq!(spotify_link(&format!("https://open.spotify.com/intl-fr/playlist/{id}")), want);
        assert_eq!(spotify_link(&format!("open.spotify.com/embed/playlist/{id}")), want);
        assert_eq!(spotify_link(&format!("spotify:playlist:{id}")), want);
        assert_eq!(
            spotify_link("https://open.spotify.com/album/4aawyAB9vmqN3uQ7FjRGTy").map(|l| l.0),
            Some(SpotifyKind::Album)
        );
        assert_eq!(spotify_link("https://example.com/playlist/37i9dQZF1DXcBWIGoYBM5M"), None);
        assert_eq!(spotify_link("https://open.spotify.com/user/someone"), None);
    }

    #[test]
    fn song_lists() {
        let songs =
            parse_lines("1. Daft Punk - One More Time\nAround the World by Daft Punk\nJustice\tD.A.N.C.E\n\nGenesis");
        let pairs: Vec<(&str, &str)> = songs.iter().map(|s| (s.artist.as_str(), s.title.as_str())).collect();
        assert_eq!(
            pairs,
            [
                ("Daft Punk", "One More Time"),
                ("Daft Punk", "Around the World"),
                ("Justice", "D.A.N.C.E"),
                ("", "Genesis")
            ]
        );
    }

    #[test]
    fn exportify_csv() {
        let csv = "\"Track URI\",\"Track Name\",\"Artist Name(s)\",\"Album Name\",\"Duration (ms)\"\n\
                   \"spotify:track:x\",\"Get Lucky (feat. Pharrell)\",\"Daft Punk,Pharrell Williams\",\"RAM\",\"369626\"\n\
                   \"spotify:track:y\",\"Say \"\"Hi\"\"\",\"Someone\",\"A\",\"1000\"";
        let songs = parse_lines(csv);
        assert_eq!(songs.len(), 2);
        assert_eq!(songs[0].artist, "Daft Punk");
        assert_eq!(songs[0].duration_ms, Some(369_626));
        assert_eq!(songs[1].title, "Say \"Hi\"");
    }

    #[test]
    fn embed_page() {
        let page = r#"<html><script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"state":{"data":{"entity":{"name":"Mix","trackList":[{"title":"DtMF","subtitle":"Bad Bunny","duration":237117},{"title":"Two","subtitle":"A, B"}]}}}}}}</script></html>"#;
        let (name, songs) = parse_spotify_embed(page).unwrap();
        assert_eq!(name, "Mix");
        assert_eq!(songs[1].artist, "A");
        assert_eq!(songs[0].duration_ms, Some(237_117));
        assert!(parse_spotify_embed("<html></html>").is_none());
    }

    #[test]
    fn matching_prefers_the_right_song() {
        let wanted = Wanted {
            title: "Get Lucky (feat. Pharrell Williams)".into(),
            artist: "Daft Punk".into(),
            duration_ms: Some(369_000),
        };
        let candidates = [
            track("Get Lucky (Cover)", "Some Band", 250_000),
            track("Get Lucky", "Daft Punk", 368_000),
            track("Lose Yourself to Dance", "Daft Punk", 353_000),
        ];
        assert_eq!(best_match(&wanted, &candidates).map(|t| t.title.as_str()), Some("Get Lucky"));
        let nothing = Wanted { title: "Completely Different".into(), artist: "Nobody".into(), duration_ms: None };
        assert!(best_match(&nothing, &candidates).is_none());
    }
}
