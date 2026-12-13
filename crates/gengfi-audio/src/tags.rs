//! What a music file says about itself: title, artist, album, duration and
//! cover, from its tags (ID3, Vorbis comments, MP4 atoms…).

use std::path::Path;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::{MetadataOptions, StandardTag, StandardVisualKey, Visual};

/// File extensions read as music.
pub const EXTENSIONS: [&str; 9] = ["mp3", "flac", "m4a", "mp4", "aac", "ogg", "opus", "wav", "webm"];

/// Tags of a music file; empty fields when the file has none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileTags {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration_ms: Option<u64>,
    /// The front cover (or the first picture), with its MIME type.
    pub cover: Option<(String, Vec<u8>)>,
}

/// `true` for a file name with a music extension.
pub fn is_music_file(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// Reads the tags of `path`; `None` when it can't be opened as audio.
pub fn read(path: &Path) -> Option<FileTags> {
    let file = std::fs::File::open(path).ok()?;
    let mss = MediaSourceStream::new(Box::new(file), MediaSourceStreamOptions::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let mut format =
        symphonia::default::get_probe().probe(&hint, mss, FormatOptions::default(), MetadataOptions::default()).ok()?;
    let track = format.first_track_known_codec(TrackType::Audio).or_else(|| format.default_track(TrackType::Audio))?;
    let duration_ms = match (track.duration, track.time_base) {
        (Some(d), Some(tb)) => {
            let v = u128::from(d.get()) * u128::from(tb.numer.get()) * 1000 / u128::from(tb.denom.get());
            u64::try_from(v).ok()
        }
        _ => None,
    };
    let mut tags = FileTags { duration_ms: duration_ms.filter(|d| *d > 0), ..Default::default() };
    let mut meta = format.metadata();
    let mut visuals: Vec<Visual> = Vec::new();
    while let Some(rev) = meta.current() {
        for tag in &rev.media.tags {
            let text = |s: &str| Some(s.trim().to_owned()).filter(|s| !s.is_empty());
            match &tag.std {
                Some(StandardTag::TrackTitle(s)) if tags.title.is_none() => tags.title = text(s),
                Some(StandardTag::Artist(s)) if tags.artist.is_none() => tags.artist = text(s),
                Some(StandardTag::AlbumArtist(s)) if tags.artist.is_none() => tags.artist = text(s),
                Some(StandardTag::Album(s)) if tags.album.is_none() => tags.album = text(s),
                _ => {}
            }
        }
        visuals.extend(rev.media.visuals.iter().cloned());
        if meta.pop().is_none() {
            break;
        }
    }
    let front = visuals.iter().position(|v| v.usage == Some(StandardVisualKey::FrontCover)).unwrap_or(0);
    tags.cover = visuals
        .into_iter()
        .nth(front)
        .filter(|v| !v.data.is_empty() && v.data.len() <= 8 * 1024 * 1024)
        .map(|v| (v.media_type.unwrap_or_else(|| "image/jpeg".to_owned()), v.data.into_vec()));
    Some(tags)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn music_files_by_extension() {
        assert!(is_music_file(Path::new("a/b/Song.MP3")));
        assert!(is_music_file(Path::new("x.flac")));
        assert!(!is_music_file(Path::new("cover.jpg")));
        assert!(!is_music_file(Path::new("noext")));
    }

    #[test]
    fn a_wav_file_gives_its_duration() {
        // One second of silence, 8 kHz mono 16-bit.
        let dir = std::env::temp_dir().join(format!("gengfi-tags-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("silence.wav");
        let (rate, samples) = (8_000u32, 8_000u32);
        let data = samples * 2;
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&rate.to_le_bytes());
        wav.extend_from_slice(&(rate * 2).to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data.to_le_bytes());
        wav.resize(wav.len() + data as usize, 0);
        std::fs::write(&path, wav).unwrap();
        let tags = read(&path).expect("a wav file opens");
        assert_eq!(tags.duration_ms, Some(1000));
        assert_eq!(tags.title, None);
        assert!(read(&dir.join("missing.mp3")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
