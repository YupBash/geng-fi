//! Parsing of command-line value specs (volume, seek, search filter).

use gengfi_model::{SearchFilter, time};

/// A volume request: absolute or relative.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VolumeSpec {
    Set(u8),
    Change(i8),
}

/// Parses `0..100`, `+5`, `-5`.
pub fn parse_volume(spec: &str) -> Result<VolumeSpec, String> {
    let s = spec.trim().trim_end_matches('%');
    let err = || format!("invalid volume {spec:?} (expected 0-100, +N or -N)");
    if let Some(rest) = s.strip_prefix('+') {
        let d: u8 = rest.parse().map_err(|_| err())?;
        return Ok(VolumeSpec::Change(i8::try_from(d.min(100)).map_err(|_| err())?));
    }
    if let Some(rest) = s.strip_prefix('-') {
        let d: u8 = rest.parse().map_err(|_| err())?;
        let d = i8::try_from(d.min(100)).map_err(|_| err())?;
        return Ok(VolumeSpec::Change(-d));
    }
    let v: u8 = s.parse().map_err(|_| err())?;
    if v > 100 {
        return Err(err());
    }
    Ok(VolumeSpec::Set(v))
}

/// A seek request: absolute position or relative delta (ms).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeekSpec {
    To(u64),
    By(i64),
}

/// Parses `+10`, `-10`, `1:23`, `83` (seconds; `m:ss` / `h:mm:ss` accepted).
pub fn parse_seek(spec: &str) -> Result<SeekSpec, String> {
    let s = spec.trim();
    let err = || format!("invalid seek target {spec:?} (expected +SECS, -SECS, SECS or M:SS)");
    let ms = |t: &str| time::parse_duration_text(t).and_then(|v| i64::try_from(v).ok()).ok_or_else(err);
    if let Some(rest) = s.strip_prefix('+') {
        return Ok(SeekSpec::By(ms(rest)?));
    }
    if let Some(rest) = s.strip_prefix('-') {
        return Ok(SeekSpec::By(-ms(rest)?));
    }
    time::parse_duration_text(s).map(SeekSpec::To).ok_or_else(err)
}

/// Maps a CLI filter name to a search filter. Friendly aliases first, then the
/// machine names of [`SearchFilter::parse`].
pub fn parse_filter(name: &str) -> Result<SearchFilter, String> {
    let f = match name.trim().to_ascii_lowercase().as_str() {
        "all" | "" => SearchFilter::All,
        "songs" | "song" => SearchFilter::Songs,
        "videos" | "video" => SearchFilter::Videos,
        "albums" | "album" => SearchFilter::Albums,
        "artists" | "artist" => SearchFilter::Artists,
        "playlists" | "playlist" | "community" => SearchFilter::CommunityPlaylists,
        "featured" => SearchFilter::FeaturedPlaylists,
        "youtube" | "yt" => SearchFilter::YoutubeVideos,
        other => {
            return SearchFilter::parse(other).ok_or_else(|| {
                format!("unknown filter {name:?} (songs, videos, albums, artists, playlists, featured, youtube, all)")
            });
        }
    };
    Ok(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volumes() {
        assert_eq!(parse_volume("40"), Ok(VolumeSpec::Set(40)));
        assert_eq!(parse_volume("100%"), Ok(VolumeSpec::Set(100)));
        assert_eq!(parse_volume("+5"), Ok(VolumeSpec::Change(5)));
        assert_eq!(parse_volume("-15"), Ok(VolumeSpec::Change(-15)));
        assert_eq!(parse_volume("+250"), Ok(VolumeSpec::Change(100)));
        assert!(parse_volume("101").is_err());
        assert!(parse_volume("loud").is_err());
    }

    #[test]
    fn seeks() {
        assert_eq!(parse_seek("+10"), Ok(SeekSpec::By(10_000)));
        assert_eq!(parse_seek("-10"), Ok(SeekSpec::By(-10_000)));
        assert_eq!(parse_seek("1:23"), Ok(SeekSpec::To(83_000)));
        assert_eq!(parse_seek("90"), Ok(SeekSpec::To(90_000)));
        assert_eq!(parse_seek("+1:00"), Ok(SeekSpec::By(60_000)));
        assert!(parse_seek("soon").is_err());
    }

    #[test]
    fn filters() {
        assert_eq!(parse_filter("songs"), Ok(SearchFilter::Songs));
        assert_eq!(parse_filter("Playlists"), Ok(SearchFilter::CommunityPlaylists));
        assert_eq!(parse_filter("youtube"), Ok(SearchFilter::YoutubeVideos));
        assert_eq!(parse_filter("featured_playlists"), Ok(SearchFilter::FeaturedPlaylists));
        assert!(parse_filter("nope").is_err());
    }
}
