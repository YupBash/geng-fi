//! Human-friendly rendering of daemon responses.

use gengfi_model::diagnostics::{Diagnostics, ExtensionStatus, format_bytes};
use gengfi_model::service::{AuthMethod, AuthStatus};
use gengfi_model::time::format_duration_ms;
use gengfi_model::{Event, MediaItem, PlaybackStatus, PlayerSnapshot, QueueSnapshot, RepeatMode, SearchResults, Track};
use std::fmt::Write as _;

fn status_word(status: PlaybackStatus) -> &'static str {
    match status {
        PlaybackStatus::Stopped => "Stopped",
        PlaybackStatus::Loading => "Loading",
        PlaybackStatus::Buffering => "Buffering",
        PlaybackStatus::Playing => "Playing",
        PlaybackStatus::Paused => "Paused",
    }
}

fn repeat_word(mode: RepeatMode) -> &'static str {
    match mode {
        RepeatMode::Off => "off",
        RepeatMode::All => "all",
        RepeatMode::One => "one",
    }
}

/// `"1:23 / 3:45"` (or just the position when the duration is unknown).
pub fn progress(position_ms: u64, duration_ms: Option<u64>) -> String {
    match duration_ms {
        Some(d) => format!("{} / {}", format_duration_ms(position_ms), format_duration_ms(d)),
        None => format_duration_ms(position_ms),
    }
}

/// Two lines: now playing, then player state.
pub fn status(s: &PlayerSnapshot, now_ms: u64) -> String {
    let mut out = String::new();
    match &s.current {
        Some(item) => {
            let pos = s.position_at(now_ms);
            let dur = s.duration_ms.or(item.track.duration_ms);
            let _ = write!(out, "{}: {}  [{}]", status_word(s.status), item.track.display_line(), progress(pos, dur));
            if let Some(album) = &item.track.album {
                let _ = write!(out, "  ({})", album.name);
            }
        }
        None => out.push_str(status_word(s.status)),
    }
    out.push('\n');
    let mut state = format!(
        "volume {}%{}  shuffle {}  repeat {}  autoplay {}",
        s.volume,
        if s.muted { " (muted)" } else { "" },
        if s.shuffle { "on" } else { "off" },
        repeat_word(s.repeat),
        if s.autoplay { "on" } else { "off" },
    );
    match s.index {
        Some(i) => {
            let _ = write!(state, "  queue {}/{}", i + 1, s.queue_len);
        }
        None => {
            let _ = write!(state, "  queue {}", s.queue_len);
        }
    }
    if let Some(stream) = &s.stream {
        let _ = write!(state, "  {:?}", stream.codec);
        if let Some(b) = stream.bitrate {
            let _ = write!(state, " {} kbps", b / 1000);
        }
        let _ = write!(state, " via {}", stream.resolver);
    }
    out.push_str(&state);
    if let Some(err) = &s.error {
        let _ = write!(out, "\nlast error: {err}");
    }
    out
}

/// One line describing a track.
pub fn track_line(t: &Track) -> String {
    let mut line = t.display_line();
    if let Some(d) = t.duration_ms {
        let _ = write!(line, "  {}", format_duration_ms(d));
    }
    if t.explicit {
        line.push_str("  [E]");
    }
    if !t.available {
        line.push_str("  (unavailable)");
    }
    let _ = write!(line, "  <{}>", t.video_id.as_str());
    line
}

/// One line describing any media item.
pub fn item_line(item: &MediaItem) -> String {
    match item {
        MediaItem::Track(t) => track_line(t),
        MediaItem::Album(a) => {
            let artists: Vec<&str> = a.artists.iter().map(|r| r.name.as_str()).collect();
            let mut line = format!("[album] {}", a.title);
            if !artists.is_empty() {
                let _ = write!(line, " — {}", artists.join(", "));
            }
            if let Some(y) = &a.year {
                let _ = write!(line, " ({y})");
            }
            let _ = write!(line, "  <{}>", a.id.as_str());
            line
        }
        MediaItem::Artist(a) => {
            let mut line = format!("[artist] {}", a.name);
            if let Some(s) = &a.subtitle {
                let _ = write!(line, " ({s})");
            }
            let _ = write!(line, "  <{}>", a.id.as_str());
            line
        }
        MediaItem::Playlist(p) => {
            let mut line = format!("[playlist] {}", p.title);
            if let Some(a) = &p.author {
                let _ = write!(line, " — {a}");
            }
            if let Some(s) = &p.subtitle {
                let _ = write!(line, " ({s})");
            }
            let _ = write!(line, "  <{}>", p.id.as_str());
            line
        }
    }
}

/// Flattened, de-duplicated result items in display order (top result first).
pub fn result_items(r: &SearchResults) -> Vec<&MediaItem> {
    let mut items: Vec<&MediaItem> = Vec::new();
    for item in r.top_result.iter().chain(r.sections.iter().flat_map(|s| s.items.iter())) {
        if !items.contains(&item) {
            items.push(item);
        }
    }
    items
}

/// Numbered result list.
pub fn search(r: &SearchResults) -> String {
    let items = result_items(r);
    let mut out = String::new();
    if let Some(c) = &r.corrected_query {
        let _ = writeln!(out, "Showing results for \"{c}\"");
    }
    if items.is_empty() {
        out.push_str("No results.");
        return out;
    }
    let width = items.len().to_string().len();
    for (i, item) in items.iter().enumerate() {
        let _ = writeln!(out, "{:>width$}. {}", i + 1, item_line(item));
    }
    out.pop();
    out
}

/// Queue listing with the current entry marked.
pub fn queue(q: &QueueSnapshot) -> String {
    if q.items.is_empty() {
        return "The queue is empty.".to_owned();
    }
    let width = q.items.len().to_string().len();
    let mut out = String::new();
    for (i, item) in q.items.iter().enumerate() {
        let mark = if q.current_index == Some(i) { '>' } else { ' ' };
        let _ = writeln!(out, "{mark} {:>width$}. {}", i + 1, track_line(&item.track));
    }
    let _ = write!(
        out,
        "{} entries, shuffle {}, repeat {}",
        q.items.len(),
        if q.shuffle { "on" } else { "off" },
        repeat_word(q.repeat)
    );
    out
}

pub fn auth(s: &AuthStatus) -> String {
    let method = match s.method {
        AuthMethod::None => "none",
        AuthMethod::Browser => "browser window",
        AuthMethod::BrowserHeaders => "browser headers",
        AuthMethod::Cookies => "cookies.txt",
        AuthMethod::OAuth => "OAuth",
    };
    let name = s.account.as_ref().map(|a| a.name.as_str()).unwrap_or("unknown account");
    let mut out = if s.signed_in {
        format!("Signed in as {name} ({method})")
    } else if s.expired {
        format!("Session ended for {name} ({method}): sign in again with `geng-fi-cli auth login`")
    } else {
        format!("Not signed in (method: {method})")
    };
    if let Some(e) = &s.error {
        let _ = write!(out, "\nerror: {e}");
    }
    out
}

pub fn diagnostics(d: &Diagnostics) -> String {
    let mut out = String::new();
    let p = &d.process;
    let _ = writeln!(out, "geng-fi-service {}  pid {}  up {}s", d.version, p.pid, d.uptime_secs);
    let _ = writeln!(
        out,
        "memory: working set {} (peak {}), private {}, threads {}",
        format_bytes(p.working_set_bytes),
        format_bytes(p.peak_working_set_bytes),
        format_bytes(p.private_bytes),
        p.thread_count
    );
    let a = &d.audio;
    let _ = writeln!(
        out,
        "audio: device {} ({} Hz, {} ch, {}), buffer {}/{} ms, underruns {}, resampling {}",
        a.device.as_deref().unwrap_or("-"),
        a.device_sample_rate,
        a.device_channels,
        if a.device_open { "open" } else { "closed" },
        a.buffer_ms,
        a.buffer_capacity_ms,
        a.underruns,
        if a.resampling { "on" } else { "off" },
    );
    let _ = writeln!(
        out,
        "stream: codec {}, source {} Hz, downloaded {}{}",
        a.codec.as_deref().unwrap_or("-"),
        a.source_sample_rate.map_or_else(|| "-".to_owned(), |r| r.to_string()),
        format_bytes(a.stream_downloaded_bytes),
        a.stream_total_bytes.map(|t| format!(" / {}", format_bytes(t))).unwrap_or_default(),
    );
    let n = &d.network;
    let _ = writeln!(
        out,
        "network: {} requests, {} errors, {} received, {}{}",
        n.requests,
        n.errors,
        format_bytes(n.bytes_received),
        if n.online { "online" } else { "offline" },
        n.last_error.as_ref().map(|e| format!(" (last error: {e})")).unwrap_or_default(),
    );
    for c in &d.caches {
        let _ = writeln!(
            out,
            "cache {}: {} entries, {} / {}, {} hits, {} misses",
            c.name,
            c.entries,
            format_bytes(c.bytes),
            format_bytes(c.capacity_bytes),
            c.hits,
            c.misses
        );
    }
    let _ = writeln!(out, "api: {} event-stream clients", d.api_clients);
    out.push_str(&extensions(&d.extensions));
    out
}

pub fn extensions(list: &[ExtensionStatus]) -> String {
    if list.is_empty() {
        return "no extensions".to_owned();
    }
    let mut out = String::new();
    for e in list {
        let _ = write!(out, "{:<12} {:<10} {} {}", e.id, format!("{:?}", e.state).to_lowercase(), e.name, e.version);
        if e.events_dropped > 0 {
            let _ = write!(out, "  ({} events dropped)", e.events_dropped);
        }
        if let Some(err) = &e.last_error {
            let _ = write!(out, "  error: {err}");
        }
        out.push('\n');
    }
    out.pop();
    out
}

/// One line per event for `geng-fi-cli events`.
pub fn event(e: &Event) -> String {
    match e {
        Event::Snapshot { snapshot } => {
            format!("snapshot: {}", status(snapshot, snapshot.captured_at_ms).replace('\n', " | "))
        }
        Event::TrackChanged { item: Some(item), index } => {
            format!("track_changed: {} (#{})", item.track.display_line(), index.map_or(0, |i| i + 1))
        }
        Event::TrackChanged { item: None, .. } => "track_changed: (none)".to_owned(),
        Event::StatusChanged { status } => format!("status_changed: {}", status_word(*status)),
        Event::Position { position_ms, duration_ms } => format!("position: {}", progress(*position_ms, *duration_ms)),
        Event::VolumeChanged { volume, muted } => {
            format!("volume_changed: {volume}%{}", if *muted { " (muted)" } else { "" })
        }
        Event::Error { error, video_id } => match video_id {
            Some(v) => format!("error: {error} <{}>", v.as_str()),
            None => format!("error: {error}"),
        },
        Event::Notice { message } => format!("notice: {message}"),
        other => match serde_json::to_string(other) {
            Ok(json) => format!("{}: {json}", other.name()),
            Err(_) => other.name().to_owned(),
        },
    }
}

/// Block targets in the order `blocklist` prints them (artists, then tracks).
pub fn blocklist_targets(b: &gengfi_model::Blocklist) -> Vec<gengfi_model::BlockTarget> {
    let artists =
        b.artists.iter().map(|a| gengfi_model::BlockTarget::Artist { id: a.id.clone(), name: a.name.clone() });
    let tracks = b.tracks.iter().map(|t| gengfi_model::BlockTarget::Track {
        video_id: t.video_id.clone(),
        title: t.title.clone(),
        artist: t.artist.clone(),
    });
    artists.chain(tracks).collect()
}

pub fn blocklist(b: &gengfi_model::Blocklist) -> String {
    if b.is_empty() {
        return "Nothing is blocked.".into();
    }
    let mut out = String::new();
    let mut n = 0;
    for a in &b.artists {
        n += 1;
        let _ = writeln!(out, "{n:>3}. artist  {}", a.name);
    }
    for t in &b.tracks {
        n += 1;
        let by = if t.artist.is_empty() { String::new() } else { format!(" — {}", t.artist) };
        let _ = writeln!(out, "{n:>3}. track   {}{by}", t.title);
    }
    out.trim_end().to_owned()
}

fn hours_minutes(ms: u64) -> String {
    let mins = ms / 60_000;
    if mins >= 60 { format!("{} h {:02} min", mins / 60, mins % 60) } else { format!("{mins} min") }
}

pub fn stats(r: &gengfi_model::StatsReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{}: {} listened, {} plays, {} tracks, {} artists",
        r.range.label(),
        hours_minutes(r.total_played_ms),
        r.plays,
        r.distinct_tracks,
        r.distinct_artists
    );
    if r.plays == 0 {
        out.push_str("Nothing recorded yet: plays longer than 10 seconds are counted from now on.");
        return out;
    }
    let _ = writeln!(
        out,
        "
Top artists"
    );
    for (i, a) in r.top_artists.iter().take(10).enumerate() {
        let _ = writeln!(out, "{:>3}. {}  ({}, {} plays)", i + 1, a.name, hours_minutes(a.played_ms), a.plays);
    }
    let _ = writeln!(
        out,
        "
Top tracks"
    );
    for (i, t) in r.top_tracks.iter().take(10).enumerate() {
        let _ = writeln!(out, "{:>3}. {} — {}  ({} plays)", i + 1, t.title, t.artist, t.plays);
    }
    if !r.by_game.is_empty() {
        let _ = writeln!(
            out,
            "
While gaming"
        );
        for g in &r.by_game {
            let top = g.top_artist.as_deref().map(|a| format!(", mostly {a}")).unwrap_or_default();
            let _ = writeln!(out, "  {}: {}{top}", g.game, hours_minutes(g.played_ms));
        }
    }
    out.trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_model::{QueueItem, SearchFilter, SearchSection, VideoId};

    fn track(id: &str, title: &str) -> Track {
        Track {
            video_id: VideoId::new(id),
            title: title.into(),
            artists: vec![gengfi_model::ArtistRef { name: "Daft Punk".into(), id: None }],
            duration_ms: Some(225_000),
            available: true,
            ..Default::default()
        }
    }

    #[test]
    fn auth_lines() {
        let account = Some(gengfi_model::AccountInfo { name: "Ada".into(), ..Default::default() });
        let st = AuthStatus { method: AuthMethod::Browser, signed_in: true, account, ..Default::default() };
        assert_eq!(auth(&st), "Signed in as Ada (browser window)");
        let ended = AuthStatus { signed_in: false, expired: true, error: Some("rejected".into()), ..st.clone() };
        assert!(auth(&ended).starts_with("Session ended for Ada (browser window): sign in again"), "{}", auth(&ended));
        assert!(auth(&ended).ends_with("\nerror: rejected"));
        assert_eq!(auth(&AuthStatus::default()), "Not signed in (method: none)");
    }

    #[test]
    fn status_lines() {
        let mut s = PlayerSnapshot { volume: 60, ..Default::default() };
        assert!(status(&s, 0).starts_with("Stopped\nvolume 60%"));
        s.current = Some(QueueItem { id: 1, track: track("aaaaaaaaaaa", "One More Time"), origin: None });
        s.status = PlaybackStatus::Paused;
        s.position_ms = 83_000;
        s.index = Some(0);
        s.queue_len = 3;
        let text = status(&s, 0);
        assert!(text.contains("Paused: Daft Punk — One More Time  [1:23 / 3:45]"), "{text}");
        assert!(text.contains("queue 1/3"), "{text}");
    }

    #[test]
    fn numbered_search_results() {
        let t1 = MediaItem::Track(track("aaaaaaaaaaa", "One"));
        let t2 = MediaItem::Track(track("bbbbbbbbbbb", "Two"));
        let r = SearchResults {
            query: "q".into(),
            filter: SearchFilter::Songs,
            top_result: Some(t1.clone()),
            sections: vec![SearchSection { title: "Songs".into(), kind: None, items: vec![t1, t2] }],
            continuation: None,
            corrected_query: None,
        };
        assert_eq!(result_items(&r).len(), 2);
        let text = search(&r);
        assert!(text.starts_with("1. Daft Punk — One  3:45  <aaaaaaaaaaa>"), "{text}");
        assert!(text.contains("\n2. Daft Punk — Two"), "{text}");
    }

    #[test]
    fn queue_marks_current() {
        let q = QueueSnapshot {
            items: vec![
                QueueItem { id: 1, track: track("aaaaaaaaaaa", "One"), origin: None },
                QueueItem { id: 2, track: track("bbbbbbbbbbb", "Two"), origin: None },
            ],
            current_index: Some(1),
            ..Default::default()
        };
        let text = queue(&q);
        assert!(text.contains("\n> 2. Daft Punk — Two"), "{text}");
        assert!(text.ends_with("2 entries, shuffle off, repeat off"));
    }
}
