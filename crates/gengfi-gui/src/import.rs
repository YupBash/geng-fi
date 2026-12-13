//! Brings playlists from elsewhere: a Spotify link (playlist, album or
//! track, read from Spotify's public embed page, no account needed), the
//! song links Spotify copies (Ctrl+A, Ctrl+C in a playlist), a CSV export
//! (Exportify and similar) or a pasted list of "Artist - Title" lines.
//! Each song is looked up on YouTube Music; the matches become a new
//! playlist in the user's library, or the queue.

use crate::i18n::{tr, trf};
use gengfi_client::Client;
use gengfi_model::service::CreatePlaylist;
use gengfi_model::{Command, EnqueuePosition, MediaItem, PlaylistId, Privacy, SearchFilter, Track, VideoId};
use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

/// Most songs taken from one import (keeps memory and time bounded).
pub const MAX_SONGS: usize = 1000;
/// Most characters accepted in the text box.
pub const MAX_INPUT: usize = 512 * 1024;
/// Searches running at once. The service answers the whole app with a few
/// threads and spaces the requests sent to YouTube: two leave room for the rest.
const SEARCH_WORKERS: usize = 2;
/// Waits before searching a song again after an error.
const RETRY_WAITS: [Duration; 2] =
    if cfg!(test) { [Duration::ZERO; 2] } else { [Duration::from_secs(2), Duration::from_secs(6)] };
/// Failed songs in a row after which the import stops (the service or YouTube is down).
const MAX_ERRORS_IN_A_ROW: usize = 6;
/// Songs sent per playlist request.
const ADD_BATCH: usize = 50;
/// Songs sent per queue command (the service caps the size of a request).
const QUEUE_BATCH: usize = 100;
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

/// What a Deezer link points to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeezerKind {
    Playlist,
    Album,
    Track,
}

/// What the user pasted.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Spotify(SpotifyKind, String),
    /// A Deezer playlist, album or song (read from Deezer's public API).
    Deezer(DeezerKind, u64),
    /// A Deezer share link (`link.deezer.com/s/…`), resolved when read.
    DeezerShare(String),
    /// An Apple Music playlist or album page.
    AppleMusic(String),
    /// Song links copied from Spotify, one per line.
    SpotifyTracks(Vec<SongLink>),
    Lines(Vec<Wanted>),
}

/// A line of the song links Spotify copies.
#[derive(Clone, Debug, PartialEq)]
pub enum SongLink {
    /// A Spotify song id: its page gives the title and the artist.
    Track(String),
    /// A local file of the Spotify library: the link holds the song.
    Local(Wanted),
}

/// Reads the text box: a Spotify link, Spotify song links, a CSV or a list of songs.
pub fn parse_source(input: &str) -> Option<Source> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }
    if let Some(link) = spotify_link(input) {
        return Some(Source::Spotify(link.0, link.1));
    }
    if let Some((kind, id)) = deezer_link(input) {
        return Some(Source::Deezer(kind, id));
    }
    if let Some(url) = deezer_share_link(input) {
        return Some(Source::DeezerShare(url));
    }
    if let Some(url) = apple_music_link(input) {
        return Some(Source::AppleMusic(url));
    }
    if let Some(mut links) = song_links(input) {
        links.truncate(MAX_SONGS);
        return Some(Source::SpotifyTracks(links));
    }
    let songs = parse_lines(input);
    (!songs.is_empty()).then_some(Source::Lines(songs))
}

/// The links of a list copied from Spotify (Ctrl+A, Ctrl+C in a playlist), if every line is one.
pub fn song_links(input: &str) -> Option<Vec<SongLink>> {
    let links: Vec<SongLink> = input
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|line| match spotify_link(line) {
            Some((SpotifyKind::Track, id)) => Some(SongLink::Track(id)),
            _ => local_file(line).map(SongLink::Local),
        })
        .collect::<Option<_>>()?;
    (!links.is_empty()).then_some(links)
}

/// `https://open.spotify.com/local/Artist/Album/Title/215` or `spotify:local:Artist:Album:Title:215`.
fn local_file(link: &str) -> Option<Wanted> {
    let parts: Vec<&str> = if let Some(rest) = link.strip_prefix("spotify:local:") {
        rest.split(':').collect()
    } else {
        let rest = link.strip_prefix("https://").or_else(|| link.strip_prefix("http://")).unwrap_or(link);
        rest.strip_prefix("open.spotify.com/local/")?.split(['?', '#']).next()?.split('/').collect()
    };
    let [artist, _album, title, seconds] = parts[..] else { return None };
    let decode = gengfi_model::api::decode_component;
    let title = decode(title).trim().to_owned();
    (!title.is_empty()).then(|| Wanted {
        title,
        artist: decode(artist).trim().to_owned(),
        duration_ms: seconds.parse::<u64>().ok().map(|s| s * 1000),
    })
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

/// The address part of a link (`https://` and query left out), if `text` is one link.
fn link_path<'a>(text: &'a str, hosts: &[&str]) -> Option<&'a str> {
    let text = text.trim();
    if text.contains(char::is_whitespace) {
        return None;
    }
    let rest = text.strip_prefix("https://").or_else(|| text.strip_prefix("http://")).unwrap_or(text);
    let rest = rest.split(['?', '#']).next()?;
    hosts.iter().find_map(|h| rest.strip_prefix(h)?.strip_prefix('/'))
}

/// `https://www.deezer.com/fr/playlist/123`, `/album/123` or `/track/123`.
pub fn deezer_link(text: &str) -> Option<(DeezerKind, u64)> {
    let path = link_path(text, &["www.deezer.com", "deezer.com"])?;
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    // An optional language first (`fr`, `en`, `pt-br`).
    let parts = if parts.first().is_some_and(|p| p.len() <= 5 && !matches!(*p, "album" | "track")) && parts.len() > 2 {
        &parts[1..]
    } else {
        &parts[..]
    };
    let kind = match *parts.first()? {
        "playlist" => DeezerKind::Playlist,
        "album" => DeezerKind::Album,
        "track" => DeezerKind::Track,
        _ => return None,
    };
    Some((kind, parts.get(1)?.parse().ok()?))
}

/// A Deezer share link, which leads to the real one.
pub fn deezer_share_link(text: &str) -> Option<String> {
    let path = link_path(text, &["link.deezer.com", "deezer.page.link"])?;
    let valid = !path.is_empty() && path.chars().all(|c| c.is_ascii_alphanumeric() || c == '/' || c == '-' || c == '_');
    let host = if text.contains("deezer.page.link") { "deezer.page.link" } else { "link.deezer.com" };
    valid.then(|| format!("https://{host}/{path}"))
}

/// `https://music.apple.com/fr/playlist/name/pl.…` or `/album/name/123`.
pub fn apple_music_link(text: &str) -> Option<String> {
    let path = link_path(text, &["music.apple.com"])?;
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    let kind_at = parts.iter().position(|p| matches!(*p, "playlist" | "album"))?;
    let id = parts.last()?;
    let valid = kind_at + 1 < parts.len()
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        && path.chars().all(|c| !c.is_control() && c != '"' && c != '<');
    valid.then(|| format!("https://music.apple.com/{path}"))
}

/// The songs of a Deezer API answer (a playlist's or album's `tracks`, a
/// tracks page, or one track), and the next page's address.
pub fn parse_deezer(body: &str) -> Option<(Option<String>, Vec<Wanted>, Option<String>)> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    if v.get("error").is_some() {
        return None;
    }
    let song = |t: &serde_json::Value| -> Option<Wanted> {
        Some(Wanted {
            title: t.get("title")?.as_str()?.trim().to_owned(),
            artist: t
                .get("artist")
                .and_then(|a| a.get("name"))
                .and_then(|n| n.as_str())
                .unwrap_or("")
                .trim()
                .to_owned(),
            duration_ms: t.get("duration").and_then(|d| d.as_u64()).map(|s| s * 1000),
        })
        .filter(|w| !w.title.is_empty())
    };
    let name = v.get("title").and_then(|t| t.as_str()).map(str::to_owned);
    // A playlist or album holds its tracks; a tracks page is the list itself.
    let list = v.get("tracks").unwrap_or(&v);
    if let Some(items) = list.get("data").and_then(|d| d.as_array()) {
        let next = list.get("next").and_then(|n| n.as_str()).map(str::to_owned);
        let name = if v.get("tracks").is_some() { name } else { None };
        return Some((name, items.iter().filter_map(song).collect(), next));
    }
    // One track.
    Some((None, vec![song(&v)?], None))
}

/// The page's songs and name, from the data an Apple Music page carries
/// (the first section listing songs: the playlist or the album).
pub fn parse_apple_music(page: &str) -> Option<(String, Vec<Wanted>)> {
    let start = page.find("id=\"serialized-server-data\"")?;
    let body_start = start + page[start..].find('>')? + 1;
    let body_end = body_start + page[body_start..].find("</script>")?;
    let data: serde_json::Value = serde_json::from_str(&page[body_start..body_end]).ok()?;
    let sections = data.pointer("/data/0/data/sections")?.as_array()?;
    let songs = sections.iter().find_map(|section| {
        let items = section.get("items")?.as_array()?;
        let songs: Vec<Wanted> = items
            .iter()
            .filter(|i| i.pointer("/contentDescriptor/kind").and_then(|k| k.as_str()) == Some("song"))
            .filter_map(|i| {
                Some(Wanted {
                    title: i.get("title")?.as_str()?.trim().to_owned(),
                    artist: i.get("artistName").and_then(|a| a.as_str()).unwrap_or("").trim().to_owned(),
                    duration_ms: i.get("duration").and_then(|d| d.as_u64()),
                })
            })
            .collect();
        (!songs.is_empty()).then_some(songs)
    })?;
    let title = page.split("<title>").nth(1).and_then(|t| t.split("</title>").next()).unwrap_or("");
    let title = unescape_html(title.trim_start_matches('\u{200e}'));
    let name = title.split(" - ").next().unwrap_or("").trim().to_owned();
    let name = if name.is_empty() { tr("Imported playlist").to_owned() } else { name };
    Some((name, songs))
}

/// Downloads a public page or API answer of `service` (8 MiB at most).
fn fetch_from(agent: &ureq::Agent, url: &str, service: &str) -> Result<String, String> {
    let reach = |e: &dyn std::fmt::Display| {
        trf("couldn't reach {service} ({error})", &[("service", service), ("error", &e.to_string())])
    };
    agent
        .get(url)
        .call()
        .map_err(|e| match e {
            ureq::Error::StatusCode(404) => {
                trf("{service} doesn't know this link (private or deleted?)", &[("service", service)])
            }
            e => reach(&e),
        })?
        .into_body()
        .with_config()
        .limit(8 * 1024 * 1024)
        .read_to_string()
        .map_err(|e| reach(&e))
}

fn read_deezer(kind: DeezerKind, id: u64) -> Result<Listing, String> {
    let agent = spotify_agent(&format!("Geng-fi/{}", env!("CARGO_PKG_VERSION")));
    let path = match kind {
        DeezerKind::Playlist => "playlist",
        DeezerKind::Album => "album",
        DeezerKind::Track => "track",
    };
    let changed = || tr("Deezer's answer changed: paste the song list instead").to_owned();
    let first = fetch_from(&agent, &format!("https://api.deezer.com/{path}/{id}"), "Deezer")?;
    let (name, mut songs, _) = parse_deezer(&first).ok_or_else(|| {
        if first.contains("\"error\"") {
            tr("Deezer doesn't know this link (private or deleted?)").to_owned()
        } else {
            changed()
        }
    })?;
    // A long playlist comes in pages.
    if kind == DeezerKind::Playlist {
        songs.clear();
        let mut next = Some(format!("https://api.deezer.com/playlist/{id}/tracks?limit=100"));
        while let Some(url) =
            next.take().filter(|u| u.starts_with("https://api.deezer.com/") && songs.len() < MAX_SONGS)
        {
            let (_, page, after) = parse_deezer(&fetch_from(&agent, &url, "Deezer")?).ok_or_else(changed)?;
            if page.is_empty() {
                break;
            }
            songs.extend(page);
            next = after;
        }
        songs.truncate(MAX_SONGS);
    }
    let name = name.unwrap_or_else(|| tr("Imported playlist").to_owned());
    Ok(Listing { name, songs, ..Default::default() })
}

/// Follows a Deezer share link to the link it stands for.
fn resolve_deezer_share(url: &str) -> Result<(DeezerKind, u64), String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(15)))
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into();
    let mut at = url.to_owned();
    // A couple of hops at most (share link, then the app link page).
    for _ in 0..3 {
        if let Some(found) = deezer_link(&at) {
            return Ok(found);
        }
        let resp = agent.get(&at).call().map_err(|e| {
            trf("couldn't reach {service} ({error})", &[("service", "Deezer"), ("error", &e.to_string())])
        })?;
        let Some(next) = resp.headers().get("location").and_then(|l| l.to_str().ok()) else { break };
        at = next.to_owned();
    }
    deezer_link(&at).ok_or_else(|| tr("Deezer doesn't know this link (private or deleted?)").to_owned())
}

fn read_apple_music(url: &str) -> Result<Listing, String> {
    let page = fetch_from(&spotify_agent(BROWSER_AGENT), url, "Apple Music")?;
    let (name, mut songs) = parse_apple_music(&page)
        .ok_or_else(|| tr("Apple Music's page changed: paste the song list instead").to_owned())?;
    songs.truncate(MAX_SONGS);
    Ok(Listing { name, songs, ..Default::default() })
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

/// What Spotify's embed pages are asked with (they answer browsers).
const BROWSER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";

fn spotify_agent(user_agent: &str) -> ureq::Agent {
    crate::updater::https_agent(Duration::from_secs(10), Duration::from_secs(30), user_agent)
}

/// Downloads a public Spotify page (8 MiB at most).
fn fetch_page(agent: &ureq::Agent, url: &str) -> Result<String, String> {
    agent
        .get(url)
        .call()
        .map_err(|e| match e {
            ureq::Error::StatusCode(404) => tr("Spotify doesn't know this link (private or deleted?)").to_owned(),
            ureq::Error::StatusCode(429) => {
                tr("Spotify is limiting requests from your connection (HTTP 429). Wait a few minutes, then try again.")
                    .to_owned()
            }
            e => trf("couldn't reach Spotify ({error})", &[("error", &e.to_string())]),
        })?
        .into_body()
        .with_config()
        .limit(8 * 1024 * 1024)
        .read_to_string()
        .map_err(|e| trf("couldn't reach Spotify ({error})", &[("error", &e.to_string())]))
}

/// Reads a public Spotify playlist, album or track.
///
/// The songs come from the embed page, which lists the first
/// [`SPOTIFY_PAGE_LIMIT`] songs only. For a playlist, the public page gives
/// the real number of songs so the ones left out can be reported (Spotify
/// serves it with its metadata to clients that aren't browsers).
fn read_spotify(kind: SpotifyKind, id: &str) -> Result<Listing, String> {
    let kind_path = match kind {
        SpotifyKind::Playlist => "playlist",
        SpotifyKind::Album => "album",
        SpotifyKind::Track => "track",
    };
    let embed = fetch_page(&spotify_agent(BROWSER_AGENT), &format!("https://open.spotify.com/embed/{kind_path}/{id}"))?;
    let page = (kind == SpotifyKind::Playlist)
        .then(|| {
            let agent = spotify_agent(&format!("Geng-fi/{}", env!("CARGO_PKG_VERSION")));
            // Best effort: without it, a list cut at 100 songs is only flagged.
            fetch_page(&agent, &format!("https://open.spotify.com/playlist/{id}")).ok()
        })
        .flatten();
    spotify_listing(kind, &embed, page.as_deref())
        .ok_or_else(|| tr("Spotify's page changed: paste the song list instead").to_owned())
}

/// The songs of a Spotify embed page, with the playlist's size read from its
/// public page when there is one.
pub fn spotify_listing(kind: SpotifyKind, embed: &str, page: Option<&str>) -> Option<Listing> {
    let (name, songs) = parse_spotify_embed(embed)?;
    let listed_total = page.and_then(parse_song_count).filter(|n| *n > songs.len());
    Some(Listing {
        name,
        songs,
        listed_total,
        from_spotify_playlist: kind == SpotifyKind::Playlist,
        failed: Vec::new(),
    })
}

/// The `music:song_count` meta tag of a public playlist page.
pub fn parse_song_count(page: &str) -> Option<usize> {
    let at = page.find("\"music:song_count\"")?;
    let tag_start = page[..at].rfind('<')?;
    let tag_end = at + page[at..].find('>')?;
    let content = page[tag_start..tag_end].split("content=\"").nth(1)?.split('"').next()?;
    content.trim().parse().ok()
}

/// Reads a song from its public page (`open.spotify.com/track/ID`): the
/// title, artist and length Spotify puts in its link preview tags.
pub fn parse_track_page(page: &str) -> Option<Wanted> {
    let meta = |key: &str| {
        let at = page.find(&format!("\"{key}\" content=\""))? + key.len() + 12;
        let end = page[at..].find('"')?;
        Some(unescape_html(&page[at..at + end]))
    };
    let title = meta("og:title").filter(|t| !t.trim().is_empty())?;
    let artist = meta("music:musician_description")
        .or_else(|| meta("og:description").and_then(|d| d.split(" · ").next().map(str::to_owned)))
        .unwrap_or_default();
    let duration_ms = meta("music:duration").and_then(|s| s.trim().parse::<u64>().ok()).map(|s| s * 1000);
    Some(Wanted { title, artist, duration_ms })
}

fn unescape_html(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Target {
    /// A new private playlist in the library (needs to be signed in).
    #[default]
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
    /// Stopped by the user (what was already saved stays).
    Cancelled,
    Failed(String),
}

impl Phase {
    pub fn finished(&self) -> bool {
        matches!(self, Phase::Done | Phase::Cancelled | Phase::Failed(_))
    }
}

/// Why a song of the list isn't in the result.
#[derive(Clone, Debug, PartialEq)]
pub enum Reason {
    /// No close enough song on YouTube Music.
    NotFound,
    /// The same YouTube Music song as an earlier one of the list.
    Duplicate,
    /// The search or the save failed.
    Error(String),
    /// Never looked up or saved: the import was stopped.
    Skipped,
}

/// A song of the list that wasn't imported.
#[derive(Clone, Debug, PartialEq)]
pub struct Missed {
    /// Position in the list.
    pub index: usize,
    /// "Artist - Title", as searched.
    pub song: String,
    pub reason: Reason,
}

/// Progress of an import, shared with the UI.
#[derive(Debug, Default)]
pub struct Progress {
    pub phase: Phase,
    pub target: Target,
    pub name: String,
    /// Songs read from the source (or, while reading song links, links to read).
    pub total: usize,
    /// Song links read so far.
    pub read: usize,
    /// Songs in the source when it holds more than could be read.
    pub listed_total: Option<usize>,
    /// Spotify's page may have cut a longer list (its real size is unknown).
    pub maybe_truncated: bool,
    /// Songs looked up so far.
    pub searched: usize,
    pub found: usize,
    /// Songs to save once matched (found, without duplicates).
    pub to_add: usize,
    /// Songs saved so far.
    pub added: usize,
    /// The songs not imported, in list order once finished.
    pub missed: Vec<Missed>,
    pub playlist: Option<PlaylistId>,
}

impl Progress {
    /// Songs of the source that could not be read (Spotify's page cut the list).
    pub fn unread(&self) -> usize {
        self.listed_total.map_or(0, |n| n.saturating_sub(self.total))
    }

    /// Songs missed for `reason` (errors of any message count together).
    pub fn count(&self, reason: &Reason) -> usize {
        let same = |r: &Reason| std::mem::discriminant(r) == std::mem::discriminant(reason);
        self.missed.iter().filter(|m| same(&m.reason)).count()
    }

    /// The songs not imported, one "Artist - Title" per line: the import box reads it back.
    pub fn missed_text(&self) -> String {
        self.missed.iter().map(|m| m.song.as_str()).collect::<Vec<_>>().join("\n")
    }
}

pub type Shared = Arc<Mutex<Progress>>;

/// A running (or finished) import.
#[derive(Clone, Debug)]
pub struct Job {
    pub progress: Shared,
    cancel: Arc<AtomicBool>,
}

impl Job {
    pub fn new(progress: Progress) -> Self {
        Self { progress: Arc::new(Mutex::new(progress)), cancel: Arc::default() }
    }

    /// Asks the import to stop (after the current song).
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn cancelling(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn finished(&self) -> bool {
        self.progress.lock().phase.finished()
    }
}

/// What an import needs from the player service (a trait so tests can stand in for it).
pub trait Service: Sync {
    /// Songs found on YouTube Music for `query`.
    fn search_songs(&self, query: &str) -> Result<Vec<Track>, String>;
    fn create_playlist(&self, request: &CreatePlaylist) -> Result<PlaylistId, String>;
    fn add_to_playlist(&self, playlist: &PlaylistId, videos: &[VideoId]) -> Result<(), String>;
    fn command(&self, command: &Command) -> Result<(), String>;
}

impl Service for Client {
    fn search_songs(&self, query: &str) -> Result<Vec<Track>, String> {
        let results = self.search(query, SearchFilter::Songs, None).map_err(|e| e.message)?;
        let items = results.top_result.into_iter().chain(results.sections.into_iter().flat_map(|s| s.items));
        Ok(items
            .filter_map(|item| match item {
                MediaItem::Track(t) => Some(t),
                _ => None,
            })
            .collect())
    }

    fn create_playlist(&self, request: &CreatePlaylist) -> Result<PlaylistId, String> {
        Client::create_playlist(self, request).map_err(|e| e.message)
    }

    fn add_to_playlist(&self, playlist: &PlaylistId, videos: &[VideoId]) -> Result<(), String> {
        Client::add_to_playlist(self, playlist, videos).map_err(|e| e.message)
    }

    fn command(&self, command: &Command) -> Result<(), String> {
        Client::command(self, command).map_err(|e| e.message)
    }
}

/// The songs read from the source.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listing {
    pub name: String,
    pub songs: Vec<Wanted>,
    /// Songs in the source when it holds more than were read.
    pub listed_total: Option<usize>,
    /// A Spotify playlist: its public page may have cut a longer list.
    pub from_spotify_playlist: bool,
    /// Songs of the list that couldn't be read (their link stands for them), with the error.
    pub failed: Vec<(usize, String)>,
}

/// Starts an import on a background thread.
pub fn start(client: Client, source: Source, target: Target, ctx: egui::Context) -> Job {
    let job = Job::new(Progress { target, ..Default::default() });
    let worker = job.clone();
    let spawned = std::thread::Builder::new().name("gengfi-import".into()).spawn(move || {
        let notify = || ctx.request_repaint();
        let outcome = read(source, &worker, &notify).and_then(|listing| {
            if worker.cancelling() {
                worker.progress.lock().phase = Phase::Cancelled;
                return Ok(());
            }
            import(&client, listing, target, &worker.progress, &worker.cancel, &notify)
        });
        if let Err(e) = outcome {
            worker.progress.lock().phase = Phase::Failed(e);
        }
        ctx.request_repaint();
    });
    if let Err(e) = spawned {
        job.progress.lock().phase = Phase::Failed(e.to_string());
    }
    job
}

fn read(source: Source, job: &Job, notify: &(dyn Fn() + Sync)) -> Result<Listing, String> {
    match source {
        Source::Spotify(kind, id) => read_spotify(kind, &id),
        Source::Deezer(kind, id) => read_deezer(kind, id),
        Source::DeezerShare(url) => resolve_deezer_share(&url).and_then(|(kind, id)| read_deezer(kind, id)),
        Source::AppleMusic(url) => read_apple_music(&url),
        Source::SpotifyTracks(links) => {
            let embed = spotify_agent(BROWSER_AGENT);
            let public = spotify_agent(&format!("Geng-fi/{}", env!("CARGO_PKG_VERSION")));
            // The embed page first; Spotify throttles it hard (HTTP 429), so
            // the song's public page, which it serves to link previews, next.
            let fetch = |id: &str| {
                // Paced: Spotify answers HTTP 429 to quick series of requests.
                std::thread::sleep(Duration::from_millis(300));
                fetch_page(&embed, &format!("https://open.spotify.com/embed/track/{id}"))
                    .or_else(|_| fetch_page(&public, &format!("https://open.spotify.com/track/{id}")))
            };
            read_links(&links, &fetch, &job.progress, &job.cancel, notify)
        }
        Source::Lines(songs) => Ok(Listing { name: tr("Imported playlist").to_owned(), songs, ..Default::default() }),
    }
}

/// Reads song links from their Spotify pages (`fetch` gives the page of an
/// id), a few at a time. A song that can't be read stays in the list as its
/// link, in [`Listing::failed`].
pub fn read_links(
    links: &[SongLink],
    fetch: &(dyn Fn(&str) -> Result<String, String> + Sync),
    shared: &Shared,
    cancel: &AtomicBool,
    notify: &(dyn Fn() + Sync),
) -> Result<Listing, String> {
    let total = links.len();
    shared.lock().total = total;
    notify();
    let next = AtomicUsize::new(0);
    let errors_in_a_row = AtomicUsize::new(0);
    let gave_up: Mutex<Option<String>> = Mutex::default();
    let read: Mutex<Vec<Option<Result<Wanted, String>>>> = Mutex::new(vec![None; total]);
    std::thread::scope(|scope| {
        for _ in 0..SEARCH_WORKERS.min(total.max(1)) {
            scope.spawn(|| {
                while !cancel.load(Ordering::Relaxed) && gave_up.lock().is_none() {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let song = match links.get(i) {
                        None => break,
                        Some(SongLink::Local(song)) => Ok(song.clone()),
                        Some(SongLink::Track(id)) => {
                            let Some(page) = retrying(|| fetch(id), cancel) else { break };
                            page.and_then(|page| {
                                parse_spotify_embed(&page)
                                    .and_then(|(_, songs)| songs.into_iter().next())
                                    .or_else(|| parse_track_page(&page))
                                    .ok_or_else(|| tr("Spotify's page changed: paste the song list instead").to_owned())
                            })
                        }
                    };
                    match &song {
                        Ok(_) => errors_in_a_row.store(0, Ordering::Relaxed),
                        // Spotify is down or blocks us: stop instead of failing every song.
                        Err(e) if errors_in_a_row.fetch_add(1, Ordering::Relaxed) + 1 >= MAX_ERRORS_IN_A_ROW => {
                            gave_up.lock().get_or_insert_with(|| e.clone());
                        }
                        Err(_) => {}
                    }
                    read.lock()[i] = Some(song);
                    shared.lock().read += 1;
                    notify();
                }
            });
        }
    });
    if let Some(e) = gave_up.into_inner() {
        return Err(e);
    }
    let mut listing = Listing { name: tr("Imported playlist").to_owned(), ..Default::default() };
    for (i, (link, song)) in links.iter().zip(read.into_inner()).enumerate() {
        match song {
            Some(Ok(song)) => listing.songs.push(song),
            Some(Err(e)) => {
                let id = if let SongLink::Track(id) = link { id.as_str() } else { "" };
                let title = format!("https://open.spotify.com/track/{id}");
                listing.songs.push(Wanted { title, artist: String::new(), duration_ms: None });
                listing.failed.push((i, e));
            }
            // Cancelled: nothing is imported.
            None => return Ok(Listing::default()),
        }
    }
    Ok(listing)
}

/// What to search for: "Artist - Title", then the title without its version
/// ("- Remastered 2011", "(feat. …)", "[Live]") if the first search finds nothing.
fn queries(song: &Wanted) -> Vec<String> {
    let first = song.label();
    let mut title = song.title.as_str();
    for cut in [" - ", " (", " ["] {
        if let Some(i) = title.find(cut).filter(|i| *i > 0) {
            title = &title[..i];
        }
    }
    let second = Wanted { title: title.trim().to_owned(), ..song.clone() }.label();
    if second == first { vec![first] } else { vec![first, second] }
}

/// Waits `wait` unless the import is cancelled meanwhile (`false`).
fn pause(wait: Duration, cancel: &AtomicBool) -> bool {
    let until = std::time::Instant::now() + wait;
    while !cancel.load(Ordering::Relaxed) {
        let left = until.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return true;
        }
        std::thread::sleep(left.min(Duration::from_millis(100)));
    }
    false
}

enum Lookup {
    Found(Track),
    NotFound,
    Failed(String),
    Cancelled,
}

/// Runs `call` again after an error (throttling, a slow answer…), waiting a
/// little longer each time. `None` when the import is cancelled meanwhile.
fn retrying<T>(mut call: impl FnMut() -> Result<T, String>, cancel: &AtomicBool) -> Option<Result<T, String>> {
    let mut waits = RETRY_WAITS.iter();
    loop {
        match call() {
            Ok(value) => return Some(Ok(value)),
            Err(e) => match waits.next() {
                Some(wait) if pause(*wait, cancel) => {}
                Some(_) => return None,
                None => return Some(Err(e)),
            },
        }
    }
}

/// Searches one song, trying again after an error.
fn look_up(service: &impl Service, song: &Wanted, cancel: &AtomicBool) -> Lookup {
    for query in queries(song) {
        let tracks = match retrying(|| service.search_songs(&query), cancel) {
            Some(Ok(tracks)) => tracks,
            Some(Err(e)) => return Lookup::Failed(e),
            None => return Lookup::Cancelled,
        };
        if let Some(track) = best_match(song, &tracks) {
            return Lookup::Found(track.clone());
        }
    }
    Lookup::NotFound
}

/// Looks the songs up and saves the matches. Every song of the list ends up
/// saved or in [`Progress::missed`]; the ones the source couldn't give are
/// counted by [`Progress::unread`].
pub fn import(
    service: &impl Service,
    listing: Listing,
    target: Target,
    shared: &Shared,
    cancel: &AtomicBool,
    notify: &(dyn Fn() + Sync),
) -> Result<(), String> {
    let Listing { name, songs, listed_total, from_spotify_playlist, failed } = listing;
    let total = songs.len();
    {
        let mut p = shared.lock();
        p.name = name.clone();
        p.target = target;
        p.total = total;
        p.listed_total = listed_total.filter(|n| *n > total);
        p.maybe_truncated = from_spotify_playlist && p.listed_total.is_none() && total >= SPOTIFY_PAGE_LIMIT;
        p.phase = Phase::Matching;
    }
    notify();
    let miss = |index: usize, reason: Reason| {
        let song = songs[index].label();
        shared.lock().missed.push(Missed { index, song, reason });
    };
    // Songs that couldn't be read aren't looked up.
    let unread: std::collections::HashSet<usize> = failed.iter().map(|(i, _)| *i).collect();
    for (i, e) in failed {
        miss(i, Reason::Error(e));
        shared.lock().searched += 1;
    }

    // A few searches at a time, in order of the list.
    let next = AtomicUsize::new(0);
    let errors_in_a_row = AtomicUsize::new(0);
    let gave_up: Mutex<Option<String>> = Mutex::default();
    let found: Mutex<Vec<Option<Track>>> = Mutex::new(vec![None; total]);
    std::thread::scope(|scope| {
        for _ in 0..SEARCH_WORKERS.min(total.max(1)) {
            scope.spawn(|| {
                while !cancel.load(Ordering::Relaxed) && gave_up.lock().is_none() {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(song) = songs.get(i) else { break };
                    if unread.contains(&i) {
                        continue;
                    }
                    let lookup = look_up(service, song, cancel);
                    let hit = matches!(lookup, Lookup::Found(_));
                    match lookup {
                        Lookup::Found(track) => {
                            errors_in_a_row.store(0, Ordering::Relaxed);
                            found.lock()[i] = Some(track);
                        }
                        Lookup::NotFound => {
                            errors_in_a_row.store(0, Ordering::Relaxed);
                            miss(i, Reason::NotFound);
                        }
                        Lookup::Cancelled => miss(i, Reason::Skipped),
                        Lookup::Failed(e) => {
                            // The service is down or YouTube blocks us: stop instead of failing every song.
                            if errors_in_a_row.fetch_add(1, Ordering::Relaxed) + 1 >= MAX_ERRORS_IN_A_ROW {
                                gave_up.lock().get_or_insert_with(|| e.clone());
                            }
                            miss(i, Reason::Error(e));
                        }
                    }
                    let mut p = shared.lock();
                    p.searched += 1;
                    p.found += usize::from(hit);
                    drop(p);
                    notify();
                }
            });
        }
    });
    for i in (next.into_inner().min(total)..total).filter(|i| !unread.contains(i)) {
        miss(i, Reason::Skipped);
    }
    let sort = || shared.lock().missed.sort_by_key(|m| m.index);
    if cancel.load(Ordering::Relaxed) {
        sort();
        shared.lock().phase = Phase::Cancelled;
        return Ok(());
    }
    if let Some(e) = gave_up.into_inner() {
        sort();
        return Err(trf("YouTube Music isn't answering ({error})", &[("error", &e)]));
    }

    // One entry per YouTube Music song: a playlist refuses a batch that repeats one.
    let mut seen = std::collections::HashSet::new();
    let mut tracks: Vec<(usize, Track)> = Vec::new();
    for (i, track) in found.into_inner().into_iter().enumerate() {
        let Some(track) = track else { continue };
        if seen.insert(track.video_id.clone()) {
            tracks.push((i, track));
        } else {
            miss(i, Reason::Duplicate);
        }
    }
    if tracks.is_empty() {
        sort();
        return Err(tr("none of the songs were found on YouTube Music").to_owned());
    }
    {
        let mut p = shared.lock();
        p.phase = Phase::Saving;
        p.to_add = tracks.len();
    }
    notify();
    let saved = match target {
        Target::Playlist => save_to_playlist(service, &name, &tracks, shared, cancel, notify, &miss),
        Target::Queue => save_to_queue(service, &name, &tracks, shared, cancel, notify, &miss),
    };
    sort();
    saved?;
    shared.lock().phase = if cancel.load(Ordering::Relaxed) { Phase::Cancelled } else { Phase::Done };
    Ok(())
}

/// Creates the playlist with the first songs, then adds the others in batches.
/// A batch that fails is added song by song, so only the faulty songs are left out.
fn save_to_playlist(
    service: &impl Service,
    name: &str,
    tracks: &[(usize, Track)],
    shared: &Shared,
    cancel: &AtomicBool,
    notify: &(dyn Fn() + Sync),
    miss: &dyn Fn(usize, Reason),
) -> Result<(), String> {
    let ids = |batch: &[(usize, Track)]| batch.iter().map(|(_, t)| t.video_id.clone()).collect::<Vec<_>>();
    let mut batches = tracks.chunks(ADD_BATCH);
    let first = batches.next().unwrap_or_default();
    let request = CreatePlaylist {
        title: name.to_owned(),
        description: tr("Imported with Geng-fi").to_owned(),
        privacy: Privacy::Private,
        video_ids: ids(first),
    };
    let id = service
        .create_playlist(&request)
        .map_err(|e| trf("couldn't create the playlist ({error}). Signed in?", &[("error", &e)]))?;
    {
        let mut p = shared.lock();
        p.playlist = Some(id.clone());
        p.added = first.len();
    }
    notify();
    for batch in batches {
        if cancel.load(Ordering::Relaxed) {
            batch.iter().for_each(|(i, _)| miss(*i, Reason::Skipped));
            continue;
        }
        let added = match service.add_to_playlist(&id, &ids(batch)) {
            Ok(()) => batch.len(),
            Err(_) => {
                let mut added = 0;
                for (i, track) in batch {
                    match service.add_to_playlist(&id, std::slice::from_ref(&track.video_id)) {
                        Ok(()) => added += 1,
                        Err(e) => miss(*i, Reason::Error(e)),
                    }
                }
                added
            }
        };
        shared.lock().added += added;
        notify();
    }
    Ok(())
}

/// Plays the first songs and queues the others in batches (the service caps request sizes).
fn save_to_queue(
    service: &impl Service,
    name: &str,
    tracks: &[(usize, Track)],
    shared: &Shared,
    cancel: &AtomicBool,
    notify: &(dyn Fn() + Sync),
    miss: &dyn Fn(usize, Reason),
) -> Result<(), String> {
    for (n, batch) in tracks.chunks(QUEUE_BATCH).enumerate() {
        if cancel.load(Ordering::Relaxed) {
            batch.iter().for_each(|(i, _)| miss(*i, Reason::Skipped));
            continue;
        }
        let list: Vec<Track> = batch.iter().map(|(_, t)| t.clone()).collect();
        let command = if n == 0 {
            Command::PlayTracks { tracks: list, start_index: 0, origin_title: Some(name.to_owned()) }
        } else {
            Command::Enqueue { tracks: list, position: EnqueuePosition::End }
        };
        match service.command(&command) {
            Ok(()) => shared.lock().added += batch.len(),
            Err(e) if n == 0 => return Err(e),
            Err(e) => batch.iter().for_each(|(i, _)| miss(*i, Reason::Error(e.clone()))),
        }
        notify();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Invented songs only.
    #[test]
    fn deezer_and_apple_music_links() {
        assert_eq!(
            deezer_link("https://www.deezer.com/fr/playlist/1109890291?utm=x"),
            Some((DeezerKind::Playlist, 1109890291))
        );
        assert_eq!(deezer_link("deezer.com/album/302127"), Some((DeezerKind::Album, 302127)));
        assert_eq!(deezer_link("https://www.deezer.com/en/track/3135556"), Some((DeezerKind::Track, 3135556)));
        assert_eq!(deezer_link("https://www.deezer.com/fr/artist/27"), None);
        assert_eq!(
            deezer_share_link("https://link.deezer.com/s/31TfEHYO0V4m").as_deref(),
            Some("https://link.deezer.com/s/31TfEHYO0V4m")
        );
        assert_eq!(
            apple_music_link("https://music.apple.com/fr/playlist/my-list/pl.u-abc123").as_deref(),
            Some("https://music.apple.com/fr/playlist/my-list/pl.u-abc123")
        );
        assert!(apple_music_link("https://music.apple.com/fr/album/name/123456?i=7").is_some());
        assert!(apple_music_link("https://music.apple.com/fr/artist/name/123").is_none());
        assert!(matches!(
            parse_source("https://www.deezer.com/fr/album/302127"),
            Some(Source::Deezer(DeezerKind::Album, 302127))
        ));
        assert!(matches!(parse_source("https://music.apple.com/us/album/x/1"), Some(Source::AppleMusic(_))));
    }

    #[test]
    #[ignore = "network"]
    fn live_deezer_and_apple_music() {
        let deezer = read_deezer(DeezerKind::Playlist, 1109890291).unwrap();
        assert!(deezer.songs.len() >= 50, "{}", deezer.songs.len());
        assert!(deezer.songs.iter().all(|s| !s.artist.is_empty()));
        let apple =
            read_apple_music("https://music.apple.com/us/playlist/todays-hits/pl.f4d106fed2bd41149aaacabb233eb5eb")
                .unwrap();
        assert!(apple.songs.len() >= 20, "{}", apple.songs.len());
        eprintln!(
            "deezer {} ({}), apple {} ({}): {:?}",
            deezer.name,
            deezer.songs.len(),
            apple.name,
            apple.songs.len(),
            apple.songs[0]
        );
    }

    #[test]
    fn deezer_answers() {
        let playlist = r#"{"title":"My mix","tracks":{"data":[{"title":"Song A","duration":200,"artist":{"name":"Band"}},{"title":"","artist":{"name":"X"}}],"next":"https://api.deezer.com/playlist/1/tracks?index=100"}}"#;
        let (name, songs, next) = parse_deezer(playlist).unwrap();
        assert_eq!(name.as_deref(), Some("My mix"));
        assert_eq!(songs, vec![Wanted { title: "Song A".into(), artist: "Band".into(), duration_ms: Some(200_000) }]);
        assert!(next.is_some());
        let page = r#"{"data":[{"title":"Song B","duration":60,"artist":{"name":"Solo"}}]}"#;
        assert_eq!(parse_deezer(page).unwrap().1.len(), 1);
        let track = r#"{"title":"Song C","duration":90,"artist":{"name":"Duo"}}"#;
        assert_eq!(parse_deezer(track).unwrap().1[0].artist, "Duo");
        assert!(parse_deezer(r#"{"error":{"code":800}}"#).is_none());
    }

    #[test]
    fn apple_music_pages() {
        let data = r#"{"data":[{"data":{"sections":[{"items":[{"title":"Header"}]},{"items":[{"title":"Song A","artistName":"Band","duration":181000,"contentDescriptor":{"kind":"song"}},{"title":"Other album","artistName":"Band","contentDescriptor":{"kind":"album"}}]},{"items":[{"title":"Later","artistName":"X","contentDescriptor":{"kind":"song"}}]}]}}]}"#;
        let page = format!(
            "<html><title>\u{200e}My List - Playlist - Apple Music</title><script type=\"application/json\" id=\"serialized-server-data\">{data}</script></html>"
        );
        let (name, songs) = parse_apple_music(&page).unwrap();
        assert_eq!(name, "My List");
        assert_eq!(songs, vec![Wanted { title: "Song A".into(), artist: "Band".into(), duration_ms: Some(181_000) }]);
        assert!(parse_apple_music("<html></html>").is_none());
    }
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

    /// A stand-in for the player service: knows `catalog`, fails some searches.
    #[derive(Default)]
    struct Fake {
        catalog: Vec<Track>,
        /// Query -> how many times it fails before answering (`usize::MAX`: always).
        failures: Mutex<std::collections::HashMap<String, usize>>,
        created: Mutex<Vec<CreatePlaylist>>,
        added: Mutex<Vec<Vec<VideoId>>>,
        /// Batches containing this video fail.
        bad_video: Option<VideoId>,
        commands: Mutex<Vec<Command>>,
    }

    impl Fake {
        fn with_songs(titles: impl IntoIterator<Item = String>) -> Self {
            let catalog = titles
                .into_iter()
                .enumerate()
                .map(|(i, title)| Track {
                    video_id: VideoId::new(format!("v{i:010}")),
                    ..track(&title, "Artist", 200_000)
                })
                .collect();
            Self { catalog, ..Default::default() }
        }

        fn fail(self, query: &str, times: usize) -> Self {
            self.failures.lock().insert(query.to_owned(), times);
            self
        }

        /// Every video id saved to the playlist, in order.
        fn saved(&self) -> Vec<VideoId> {
            let created = self.created.lock();
            let mut ids: Vec<VideoId> = created.iter().flat_map(|c| c.video_ids.clone()).collect();
            ids.extend(self.added.lock().iter().flatten().cloned());
            ids
        }
    }

    impl Service for Fake {
        fn search_songs(&self, query: &str) -> Result<Vec<Track>, String> {
            if let Some(left) = self.failures.lock().get_mut(query)
                && *left > 0
            {
                *left = left.saturating_sub(usize::from(*left != usize::MAX));
                return Err("HTTP 429: too many requests".into());
            }
            Ok(self.catalog.iter().filter(|t| query.ends_with(&format!(" - {}", t.title))).cloned().collect())
        }

        fn create_playlist(&self, request: &CreatePlaylist) -> Result<PlaylistId, String> {
            self.created.lock().push(request.clone());
            Ok(PlaylistId::new("PLnew"))
        }

        fn add_to_playlist(&self, _playlist: &PlaylistId, videos: &[VideoId]) -> Result<(), String> {
            if self.bad_video.as_ref().is_some_and(|bad| videos.contains(bad)) {
                return Err("adding to the playlist failed: STATUS_FAILED".into());
            }
            self.added.lock().push(videos.to_vec());
            Ok(())
        }

        fn command(&self, command: &Command) -> Result<(), String> {
            self.commands.lock().push(command.clone());
            Ok(())
        }
    }

    fn fake_embed(name: &str, titles: &[String]) -> String {
        let list: Vec<serde_json::Value> =
            titles.iter().map(|t| serde_json::json!({"title": t, "subtitle": "Artist", "duration": 200_000})).collect();
        let data = serde_json::json!({"props": {"pageProps": {"state": {"data": {"entity": {"name": name, "trackList": list}}}}}});
        format!(r#"<html><script id="__NEXT_DATA__" type="application/json">{data}</script></html>"#)
    }

    fn public_page(count: usize) -> String {
        format!(
            r#"<html><head><meta property="og:title" content="Big"/><meta name="music:song_count" content="{count}"/></head></html>"#
        )
    }

    fn titles(range: std::ops::Range<usize>) -> Vec<String> {
        range.map(|i| format!("Song {i}")).collect()
    }

    fn run_import(fake: &Fake, listing: Listing, target: Target) -> Progress {
        run_cancelled(fake, listing, target, false)
    }

    fn run_cancelled(fake: &Fake, listing: Listing, target: Target, cancelled: bool) -> Progress {
        let shared: Shared = Arc::default();
        let outcome = import(fake, listing, target, &shared, &AtomicBool::new(cancelled), &|| {});
        let mut p = std::mem::take(&mut *shared.lock());
        if let Err(e) = outcome {
            p.phase = Phase::Failed(e);
        }
        p
    }

    /// The reported bug: a 253-song Spotify playlist gave about 90 songs and no
    /// word about the 153 others (Spotify's public page lists the first 100 only).
    #[test]
    fn long_spotify_playlist_is_fully_accounted_for() {
        let listed = titles(1..101);
        // YouTube Music doesn't have 10 of them.
        let fake = Fake::with_songs(listed.iter().filter(|t| !t.ends_with('3')).cloned().collect::<Vec<_>>());
        let listing =
            spotify_listing(SpotifyKind::Playlist, &fake_embed("Big", &listed), Some(&public_page(253))).unwrap();
        assert_eq!(listing.songs.len(), 100);
        let p = run_import(&fake, listing, Target::Playlist);
        assert_eq!(p.phase, Phase::Done);
        assert_eq!(fake.saved().len(), 90);
        assert_eq!(p.missed.len(), 10);
        assert_eq!(p.count(&Reason::NotFound), 10);
        assert_eq!(p.unread(), 153, "the songs Spotify's page left out must be reported");
        assert_eq!(fake.saved().len() + p.missed.len() + p.unread(), 253);
    }

    /// A throttled search is tried again instead of counting as "not found".
    #[test]
    fn failed_searches_are_retried() {
        let songs = titles(0..10);
        let fake = Fake::with_songs(songs.clone()).fail("Artist - Song 3", 2);
        let listing = Listing {
            name: "List".into(),
            songs: songs
                .iter()
                .map(|t| Wanted { title: t.clone(), artist: "Artist".into(), duration_ms: None })
                .collect(),
            ..Default::default()
        };
        let p = run_import(&fake, listing, Target::Playlist);
        assert_eq!(p.phase, Phase::Done);
        assert_eq!(fake.saved().len(), 10, "missed: {:?}", p.missed);

        // A song whose search keeps failing is reported with the error.
        let fake = Fake::with_songs(songs.clone()).fail("Artist - Song 3", usize::MAX);
        let p = run_import(&fake, listing_of(&songs), Target::Playlist);
        assert_eq!(fake.saved().len(), 9);
        assert_eq!(p.missed.len(), 1);
        assert!(matches!(&p.missed[0].reason, Reason::Error(e) if e.contains("429")), "{:?}", p.missed);
    }

    fn listing_of(titles: &[String]) -> Listing {
        Listing {
            name: "List".into(),
            songs: titles
                .iter()
                .map(|t| Wanted { title: t.clone(), artist: "Artist".into(), duration_ms: None })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn the_import_stops_when_the_service_keeps_failing() {
        let songs = titles(0..40);
        let fake = Fake::with_songs(songs.clone());
        for t in &songs {
            fake.failures.lock().insert(format!("Artist - {t}"), usize::MAX);
        }
        let p = run_import(&fake, listing_of(&songs), Target::Playlist);
        assert!(matches!(&p.phase, Phase::Failed(e) if e.contains("429")), "{:?}", p.phase);
        assert!(fake.created.lock().is_empty());
        // Far fewer than 40 songs were tried; the others are still reported.
        assert!(p.searched < 20, "searched {}", p.searched);
        assert_eq!(p.missed.len(), 40);
        assert!(p.missed.windows(2).all(|w| w[0].index < w[1].index));
    }

    /// Long lists are saved in batches YouTube Music accepts, in the list's order.
    #[test]
    fn long_lists_are_saved_in_batches() {
        let songs = titles(0..240);
        let fake = Fake::with_songs(songs.clone());
        let p = run_import(&fake, listing_of(&songs), Target::Playlist);
        assert_eq!(p.phase, Phase::Done);
        assert_eq!((p.added, p.to_add), (240, 240));
        assert_eq!(p.playlist, Some(PlaylistId::new("PLnew")));
        let created = fake.created.lock();
        assert_eq!(created.len(), 1);
        assert_eq!(created[0].video_ids.len(), ADD_BATCH);
        assert!(fake.added.lock().iter().all(|b| b.len() <= ADD_BATCH));
        drop(created);
        let want: Vec<VideoId> = fake.catalog.iter().map(|t| t.video_id.clone()).collect();
        assert_eq!(fake.saved(), want);
    }

    /// A batch refused because of one song is saved song by song: only that one is reported.
    #[test]
    fn a_refused_batch_loses_only_the_faulty_song() {
        let songs = titles(0..120);
        let mut fake = Fake::with_songs(songs.clone());
        fake.bad_video = Some(fake.catalog[77].video_id.clone());
        let p = run_import(&fake, listing_of(&songs), Target::Playlist);
        assert_eq!(p.phase, Phase::Done);
        assert_eq!(p.added, 119);
        assert_eq!(fake.saved().len(), 119);
        assert_eq!(p.missed.len(), 1);
        assert_eq!(p.missed[0].index, 77);
        assert!(matches!(p.missed[0].reason, Reason::Error(_)));
    }

    /// Two songs of the list that are the same YouTube Music song are saved once
    /// (a playlist refuses a batch with a repeated song) and reported.
    #[test]
    fn duplicates_are_saved_once_and_reported() {
        let fake = Fake::with_songs(titles(0..3));
        let mut listing = listing_of(&titles(0..3));
        listing.songs.push(listing.songs[1].clone());
        let p = run_import(&fake, listing, Target::Playlist);
        assert_eq!(fake.saved().len(), 3);
        assert_eq!(p.missed, [Missed { index: 3, song: "Artist - Song 1".into(), reason: Reason::Duplicate }]);
    }

    #[test]
    fn cancelling_saves_nothing_and_reports_every_song() {
        let songs = titles(0..30);
        let fake = Fake::with_songs(songs.clone());
        let p = run_cancelled(&fake, listing_of(&songs), Target::Playlist, true);
        assert_eq!(p.phase, Phase::Cancelled);
        assert!(fake.created.lock().is_empty());
        assert_eq!(p.count(&Reason::Skipped), 30);
        assert_eq!(p.missed_text().lines().next(), Some("Artist - Song 0"));
    }

    /// The queue gets the first songs at once and the others in batches the service accepts.
    #[test]
    fn long_lists_go_to_the_queue_in_batches() {
        let songs = titles(0..250);
        let fake = Fake::with_songs(songs.clone());
        let p = run_import(&fake, listing_of(&songs), Target::Queue);
        assert_eq!((p.phase, p.added), (Phase::Done, 250));
        let commands = fake.commands.lock();
        let sizes: Vec<usize> = commands
            .iter()
            .map(|c| match c {
                Command::PlayTracks { tracks, start_index: 0, origin_title: Some(_) } => tracks.len(),
                Command::Enqueue { tracks, position: EnqueuePosition::End } => tracks.len(),
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert_eq!(sizes, [100, 100, 50]);
        assert!(matches!(commands[0], Command::PlayTracks { .. }));
    }

    #[test]
    fn song_count_of_a_public_page() {
        assert_eq!(parse_song_count(&public_page(253)), Some(253));
        assert_eq!(parse_song_count(r#"<meta content="12" name="music:song_count"/>"#), Some(12));
        assert_eq!(parse_song_count("<html></html>"), None);
        // A playlist that fits in the embed page has nothing unread.
        let listed = titles(0..40);
        let listing = spotify_listing(SpotifyKind::Playlist, &fake_embed("Small", &listed), Some(&public_page(40)));
        assert_eq!(listing.map(|l| l.listed_total), Some(None));
    }

    /// Without the public page, a list cut at 100 songs is flagged.
    #[test]
    fn a_full_spotify_page_without_a_count_is_flagged() {
        let listed = titles(0..100);
        let fake = Fake::with_songs(listed.clone());
        let listing = spotify_listing(SpotifyKind::Playlist, &fake_embed("Big", &listed), None).unwrap();
        let p = run_import(&fake, listing, Target::Queue);
        assert!(p.maybe_truncated);
        assert_eq!(p.unread(), 0);
    }

    /// What Spotify copies with Ctrl+A, Ctrl+C in a playlist: one link per song.
    #[test]
    fn copied_song_links() {
        let text = "https://open.spotify.com/track/39lSeqnyjZJejRuaREfyLL?si=1a2b\n\
                    \n\
                    https://open.spotify.com/intl-fr/track/4uLU6hMCjMI75M1A2tKUQC\n\
                    spotify:track:7ouMYWpwJ422jRcDASZB7P\n\
                    https://open.spotify.com/local/Daft+Punk/Discovery/One+More+Time%21/320";
        let Some(Source::SpotifyTracks(links)) = parse_source(text) else { panic!("{:?}", parse_source(text)) };
        assert_eq!(
            links,
            [
                SongLink::Track("39lSeqnyjZJejRuaREfyLL".into()),
                SongLink::Track("4uLU6hMCjMI75M1A2tKUQC".into()),
                SongLink::Track("7ouMYWpwJ422jRcDASZB7P".into()),
                SongLink::Local(Wanted {
                    title: "One More Time!".into(),
                    artist: "Daft Punk".into(),
                    duration_ms: Some(320_000)
                }),
            ]
        );
        assert_eq!(
            song_links("spotify:local:Justice::D.A.N.C.E:242"),
            Some(vec![SongLink::Local(Wanted {
                title: "D.A.N.C.E".into(),
                artist: "Justice".into(),
                duration_ms: Some(242_000)
            })])
        );
        // A line that isn't a song link: the text is a list of songs.
        let mixed = "https://open.spotify.com/track/39lSeqnyjZJejRuaREfyLL\nDaft Punk - One More Time";
        assert!(matches!(parse_source(mixed), Some(Source::Lines(_))));
        assert_eq!(song_links("https://open.spotify.com/album/4aawyAB9vmqN3uQ7FjRGTy\n"), None);
    }

    fn track_page(title: &str) -> String {
        let data = serde_json::json!({"props": {"pageProps": {"state": {"data": {"entity": {
            "name": title, "title": title, "artists": [{"name": "Artist"}], "duration": 200_000
        }}}}}});
        format!(r#"<html><script id="__NEXT_DATA__" type="application/json">{data}</script></html>"#)
    }

    /// Every pasted link is read in order; one Spotify can't give is reported with its link.
    #[test]
    fn copied_links_are_read_and_every_song_is_accounted_for() {
        let mut links: Vec<SongLink> = (0..12).map(|i| SongLink::Track(format!("id{i:08}"))).collect();
        links.push(SongLink::Local(Wanted { title: "Song 12".into(), artist: "Artist".into(), duration_ms: None }));
        let calls = AtomicUsize::new(0);
        let fetch = |id: &str| {
            calls.fetch_add(1, Ordering::Relaxed);
            match id {
                "id00000005" => Err("couldn't reach Spotify (HTTP 404)".to_owned()),
                id => Ok(track_page(&format!("Song {}", id[2..].parse::<usize>().unwrap()))),
            }
        };
        let shared: Shared = Arc::default();
        let listing = read_links(&links, &fetch, &shared, &AtomicBool::new(false), &|| {}).unwrap();
        assert_eq!(shared.lock().read, 13);
        assert_eq!(listing.songs.len(), 13);
        assert_eq!(listing.songs[4].title, "Song 4");
        assert_eq!(listing.songs[12].title, "Song 12");
        assert_eq!(listing.failed, [(5, "couldn't reach Spotify (HTTP 404)".to_owned())]);
        // Tried again before giving up on it.
        assert_eq!(calls.load(Ordering::Relaxed), 12 + RETRY_WAITS.len());

        let fake = Fake::with_songs(titles(0..13));
        let p = run_import(&fake, listing, Target::Playlist);
        assert_eq!(p.phase, Phase::Done);
        assert_eq!((p.searched, p.added), (13, 12));
        assert_eq!(fake.saved().len(), 12);
        assert_eq!(p.missed.len(), 1);
        assert_eq!(p.missed[0].index, 5);
        assert_eq!(p.missed[0].song, "https://open.spotify.com/track/id00000005");
        assert!(matches!(&p.missed[0].reason, Reason::Error(e) if e.contains("404")));
    }

    #[test]
    fn a_song_is_read_from_its_public_page() {
        let page = r#"<head><meta property="og:title" content="Don&#x27;t Stop Me Now"/><meta property="og:description" content="Queen · Jazz · Song · 1978"/><meta name="music:duration" content="209"/></head>"#;
        let song = parse_track_page(page).unwrap();
        assert_eq!(
            (song.title.as_str(), song.artist.as_str(), song.duration_ms),
            ("Don't Stop Me Now", "Queen", Some(209_000))
        );
        let page = r#"<meta property="og:title" content="Womanizer"/><meta name="music:musician_description" content="Britney Spears"/>"#;
        assert_eq!(parse_track_page(page).unwrap().artist, "Britney Spears");
        assert!(parse_track_page("<html></html>").is_none());

        // Read through `read_links` when the embed page is refused.
        let links = vec![SongLink::Track("id00000001".into())];
        let fetch = |_: &str| Ok(page.to_owned());
        let listing = read_links(&links, &fetch, &Arc::default(), &AtomicBool::new(false), &|| {}).unwrap();
        assert_eq!(listing.songs[0].title, "Womanizer");
    }

    #[test]
    fn reading_links_stops_when_spotify_keeps_failing() {
        let links: Vec<SongLink> = (0..40).map(|i| SongLink::Track(format!("id{i:08}"))).collect();
        let fetch = |_: &str| Err::<String, _>("couldn't reach Spotify (timeout)".to_owned());
        let shared: Shared = Arc::default();
        let outcome = read_links(&links, &fetch, &shared, &AtomicBool::new(false), &|| {});
        assert_eq!(outcome, Err("couldn't reach Spotify (timeout)".to_owned()));
        assert!(shared.lock().read < 20);

        let fetch = |_: &str| Ok(track_page("Song"));
        let listing = read_links(&links, &fetch, &shared, &AtomicBool::new(true), &|| {}).unwrap();
        assert!(listing.songs.is_empty(), "cancelled: nothing to import");
    }

    /// Spotify's real pages: a 150-song playlist gives 100 songs and its size;
    /// copied song links are read one by one.
    #[test]
    #[ignore = "network"]
    fn live_spotify_pages() {
        let listing = read_spotify(SpotifyKind::Playlist, "37i9dQZF1DX4UtSsGT1Sbe").expect("All Out 80s");
        assert_eq!(listing.songs.len(), SPOTIFY_PAGE_LIMIT);
        assert!(listing.listed_total.is_some_and(|n| n > SPOTIFY_PAGE_LIMIT), "{:?}", listing.listed_total);

        let Some(Source::SpotifyTracks(links)) = parse_source(
            "https://open.spotify.com/track/39lSeqnyjZJejRuaREfyLL\nhttps://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC",
        ) else {
            panic!("song links")
        };
        let job = Job::new(Progress::default());
        let listing = read(Source::SpotifyTracks(links), &job, &|| {}).expect("song pages");
        assert!(listing.failed.is_empty(), "{:?}", listing.failed);
        assert_eq!(listing.songs[0].artist, "Duran Duran");
        assert_eq!(listing.songs[1].artist, "Rick Astley");

        // The fallback when the embed page is refused.
        let public = spotify_agent(&format!("Geng-fi/{}", env!("CARGO_PKG_VERSION")));
        let page = fetch_page(&public, "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC").expect("public page");
        let song = parse_track_page(&page).expect("preview tags");
        assert_eq!((song.title.as_str(), song.artist.as_str()), ("Never Gonna Give You Up", "Rick Astley"));
        assert!(song.duration_ms.is_some_and(|d| d > 200_000));
    }

    #[test]
    fn search_queries() {
        let song = |title: &str| Wanted { title: title.into(), artist: "Queen".into(), duration_ms: None };
        assert_eq!(queries(&song("Bohemian Rhapsody")), ["Queen - Bohemian Rhapsody"]);
        assert_eq!(
            queries(&song("Bohemian Rhapsody - Remastered 2011")),
            ["Queen - Bohemian Rhapsody - Remastered 2011", "Queen - Bohemian Rhapsody"]
        );
        assert_eq!(queries(&song("Under Pressure (feat. David Bowie)"))[1], "Queen - Under Pressure");
        assert_eq!(queries(&song("(Untitled)")), ["Queen - (Untitled)"]);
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
