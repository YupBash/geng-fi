//! Pure text formatting helpers for the UI.

use crate::i18n::{Lang, current, tr};
use gengfi_model::diagnostics::format_bytes;
use gengfi_model::time::format_duration_ms;
use gengfi_model::{AlbumKind, AlbumSummary, ArtistRef, Track};

/// `m:ss` / `h:mm:ss`, or an en dash when unknown.
pub fn duration(ms: Option<u64>) -> String {
    ms.map(format_duration_ms).unwrap_or_else(|| "–".to_owned())
}

/// `1:23 / 4:56` style progress label.
pub fn progress(position_ms: u64, duration_ms: Option<u64>) -> (String, String) {
    (format_duration_ms(position_ms), duration(duration_ms))
}

/// A number with one decimal at most, as the user's language writes it:
/// `44.1` or `44,1`, `48`.
pub fn decimal(n: f64) -> String {
    decimal_in(current(), n)
}

fn decimal_in(lang: Lang, n: f64) -> String {
    let text = format!("{n:.1}");
    let text = text.strip_suffix(".0").unwrap_or(&text);
    if lang == Lang::En { text.to_owned() } else { text.replace('.', ",") }
}

/// Human byte count (`12.3 MB`).
pub fn bytes(n: u64) -> String {
    bytes_in(current(), n)
}

fn bytes_in(lang: Lang, n: u64) -> String {
    let text = format_bytes(n);
    let (number, unit) = text.split_once(' ').unwrap_or((&text, ""));
    let number = if lang == Lang::En { number.to_owned() } else { number.replace('.', ",") };
    format!("{number} {}", byte_unit_in(lang, unit))
}

/// `MB` the way the user's language writes it (`Mo`).
pub fn byte_unit(unit: &str) -> String {
    byte_unit_in(current(), unit)
}

fn byte_unit_in(lang: Lang, unit: &str) -> String {
    match lang {
        Lang::Fr => unit.replace('B', "o"),
        Lang::Ru => {
            let cyrillic = |c| match c {
                'B' => 'Б',
                'K' => 'К',
                'M' => 'М',
                'G' => 'Г',
                'T' => 'Т',
                c => c,
            };
            unit.chars().map(cyrillic).collect()
        }
        _ => unit.to_owned(),
    }
}

/// How long music played, in few characters: `42 min`, `3 h 05`, `127 h`.
pub fn listening_time(ms: u64) -> String {
    let minutes = ms / 60_000;
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        (h, m) if h < 10 => format!("{h} h {m:02}"),
        (h, _) => format!("{h} h"),
    }
}

/// `1 track` / `12 tracks`.
/// `singular` and `plural` are already translated (`tr("track")`).
pub fn count(n: u64, singular: &str, plural: &str) -> String {
    if n == 1 { format!("1 {singular}") } else { format!("{n} {plural}") }
}

/// Joins artist names with commas.
pub fn artists(artists: &[ArtistRef]) -> String {
    artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ")
}

/// Secondary line of a track: artists, else the subtitle YouTube provided.
pub fn track_subtitle(track: &Track) -> String {
    let line = track.artist_line();
    if line.is_empty() { track.subtitle.clone().unwrap_or_default() } else { line }
}

/// "Album • 2013" / "Single • Daft Punk".
pub fn album_subtitle(album: &AlbumSummary) -> String {
    let kind = match album.kind {
        AlbumKind::Album => tr("Album"),
        AlbumKind::Single => tr("Single"),
        AlbumKind::Ep => "EP",
        AlbumKind::Unknown => "",
    };
    let mut parts: Vec<String> = Vec::new();
    if !kind.is_empty() {
        parts.push(kind.to_owned());
    }
    let names = artists(&album.artists);
    if !names.is_empty() {
        parts.push(names);
    }
    if let Some(year) = album.year.as_deref().filter(|y| !y.is_empty()) {
        parts.push(year.to_owned());
    }
    parts.join(" • ")
}

/// Shortens `text` to at most `max_chars` characters, adding an ellipsis.
pub fn ellipsize(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// `1 h 02 min` style uptime.
pub fn uptime(secs: u64) -> String {
    let (d, h, m, s) = (secs / 86_400, (secs % 86_400) / 3600, (secs % 3600) / 60, secs % 60);
    if d > 0 {
        format!("{d} d {h} h")
    } else if h > 0 {
        format!("{h} h {m:02} min")
    } else if m > 0 {
        format!("{m} min {s:02} s")
    } else {
        format!("{s} s")
    }
}

/// `128 kbps`.
pub fn bitrate(bps: Option<u32>) -> String {
    match bps {
        Some(b) if b > 0 => format!("{} kbps", (b + 500) / 1000),
        _ => "–".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_model::ArtistRef;

    #[test]
    fn bytes_as_each_language_writes_them() {
        assert_eq!(bytes_in(Lang::En, 1536), "1.5 KB");
        assert_eq!(bytes_in(Lang::De, 25 * 1024 * 1024), "25,0 MB");
        assert_eq!(bytes_in(Lang::Fr, 25 * 1024 * 1024), "25,0 Mo");
        assert_eq!(bytes_in(Lang::Fr, 12), "12 o");
        assert_eq!(bytes_in(Lang::Ru, 3 << 30), "3,0 ГБ");
    }

    #[test]
    fn durations_and_counts() {
        assert_eq!(duration(Some(65_000)), "1:05");
        assert_eq!(duration(Some(3_723_000)), "1:02:03");
        assert_eq!(duration(None), "–");
        assert_eq!(progress(5_000, Some(200_000)), ("0:05".to_owned(), "3:20".to_owned()));
        assert_eq!(count(1, "track", "tracks"), "1 track");
        assert_eq!(count(12, "track", "tracks"), "12 tracks");
    }

    #[test]
    fn numbers_follow_the_language() {
        assert_eq!(decimal_in(Lang::En, 44.1), "44.1");
        assert_eq!(decimal_in(Lang::Fr, 44.1), "44,1");
        assert_eq!(decimal_in(Lang::Fr, 48.0), "48", "no useless zero");
    }

    #[test]
    fn listening_times_are_short() {
        const MIN: u64 = 60_000;
        assert_eq!(listening_time(20_000), "0 min");
        assert_eq!(listening_time(42 * MIN), "42 min");
        assert_eq!(listening_time(185 * MIN), "3 h 05");
        assert_eq!(listening_time(127 * 60 * MIN + 40 * MIN), "127 h");
    }

    #[test]
    fn subtitles() {
        let album = AlbumSummary {
            title: "RAM".into(),
            kind: AlbumKind::Album,
            year: Some("2013".into()),
            artists: vec![ArtistRef { name: "Daft Punk".into(), id: None }],
            ..Default::default()
        };
        assert_eq!(album_subtitle(&album), "Album • Daft Punk • 2013");
        let bare = AlbumSummary::default();
        assert_eq!(album_subtitle(&bare), "");
        let t = Track { subtitle: Some("Video • 3M views".into()), ..Default::default() };
        assert_eq!(track_subtitle(&t), "Video • 3M views");
    }

    #[test]
    fn misc() {
        assert_eq!(ellipsize("hello", 10), "hello");
        assert_eq!(ellipsize("hello world", 6), "hello…");
        assert_eq!(uptime(42), "42 s");
        assert_eq!(uptime(3 * 3600 + 120), "3 h 02 min");
        assert_eq!(uptime(2 * 86_400 + 5), "2 d 0 h");
        assert_eq!(bitrate(Some(129_500)), "130 kbps");
        assert_eq!(bitrate(None), "–");
    }
}
