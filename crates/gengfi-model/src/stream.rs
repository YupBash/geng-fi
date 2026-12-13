//! Audio stream descriptions exchanged between the stream resolvers
//! (`gengfi-ytm`) and the audio engine (`gengfi-audio`).

use crate::ids::VideoId;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioCodec {
    /// AAC-LC in MP4 (YouTube itag 140 / 141).
    Aac,
    /// Opus in WebM (YouTube itag 249/250/251).
    Opus,
    Vorbis,
    Mp3,
    Flac,
    Pcm,
    #[default]
    Unknown,
}

impl AudioCodec {
    /// Parses the codec part of a MIME type, e.g. `audio/mp4; codecs="mp4a.40.2"`.
    pub fn from_mime(mime: &str) -> Self {
        let m = mime.to_ascii_lowercase();
        if m.contains("mp4a") {
            AudioCodec::Aac
        } else if m.contains("opus") {
            AudioCodec::Opus
        } else if m.contains("vorbis") {
            AudioCodec::Vorbis
        } else if m.contains("mpeg") || m.contains("mp3") {
            AudioCodec::Mp3
        } else if m.contains("flac") {
            AudioCodec::Flac
        } else {
            AudioCodec::Unknown
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Container {
    /// ISO BMFF / MP4 (YouTube serves fragmented DASH MP4).
    Mp4,
    WebM,
    Ogg,
    Mp3,
    Wav,
    #[default]
    Unknown,
}

impl Container {
    pub fn from_mime(mime: &str) -> Self {
        let m = mime.to_ascii_lowercase();
        if m.starts_with("audio/mp4") || m.starts_with("video/mp4") {
            Container::Mp4
        } else if m.contains("webm") {
            Container::WebM
        } else if m.contains("ogg") {
            Container::Ogg
        } else if m.contains("mpeg") {
            Container::Mp3
        } else if m.contains("wav") {
            Container::Wav
        } else {
            Container::Unknown
        }
    }

    /// File extension hint for decoders (`symphonia::core::probe::Hint`).
    pub fn extension(self) -> Option<&'static str> {
        match self {
            Container::Mp4 => Some("m4a"),
            Container::WebM => Some("webm"),
            Container::Ogg => Some("ogg"),
            Container::Mp3 => Some("mp3"),
            Container::Wav => Some("wav"),
            Container::Unknown => None,
        }
    }
}

/// A resolved, directly downloadable audio stream.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StreamInfo {
    pub video_id: VideoId,
    pub url: String,
    /// Extra HTTP headers required by the CDN (e.g. a specific User-Agent).
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    pub codec: AudioCodec,
    pub container: Container,
    #[serde(default)]
    pub mime_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub itag: Option<u32>,
    /// Average bitrate in bits per second.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitrate: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_length: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_rate: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channels: Option<u16>,
    /// YouTube loudness relative to its reference level (positive = louder).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loudness_db: Option<f32>,
    /// Unix time (seconds) after which the URL stops working.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
    /// Name of the resolver that produced this stream.
    #[serde(default)]
    pub resolver: String,
    /// Complete local copy (a track kept offline): played from disk, `url` is unused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_path: Option<PathBuf>,
}

impl StreamInfo {
    /// `true` if the URL expires within `margin_secs` of `now_secs` (unix).
    pub fn is_expired(&self, now_secs: u64, margin_secs: u64) -> bool {
        matches!(self.expires_at, Some(exp) if now_secs + margin_secs >= exp)
    }

    /// Key for the on-disk audio cache: identical bytes for identical video + format.
    pub fn cache_key(&self) -> String {
        match self.itag {
            Some(itag) => format!("{}-{itag}", self.video_id),
            None => format!("{}-{:?}", self.video_id, self.codec).to_ascii_lowercase(),
        }
    }
}

/// What the engine would like the resolver to pick.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StreamPreferences {
    /// Codecs in order of preference. Only codecs the audio engine can decode
    /// should be listed (AAC is always decodable; Opus only if a decoder is built in).
    pub codecs: Vec<AudioCodec>,
    /// Upper bound on bitrate (bps), `None` = best available.
    pub max_bitrate: Option<u32>,
}

impl Default for StreamPreferences {
    fn default() -> Self {
        Self { codecs: vec![AudioCodec::Aac], max_bitrate: None }
    }
}

/// What the audio engine should play.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
// One per track load: boxing the stream would only add an allocation.
#[allow(clippy::large_enum_variant)]
pub enum AudioSource {
    /// Remote stream (downloaded progressively through the disk-backed loader).
    Stream(StreamInfo),
    /// Local file (tests, cached files, future local-library support).
    File { path: PathBuf },
}

/// A request to load a track into the audio engine.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LoadRequest {
    /// Opaque key chosen by the engine (queue item id). Echoed in audio events so
    /// stale events from a previous track can be ignored.
    pub key: u64,
    pub source: AudioSource,
    /// Start position (resume / restore session).
    #[serde(default)]
    pub start_ms: u64,
    /// Start playing as soon as enough data is buffered.
    #[serde(default = "default_true")]
    pub autoplay: bool,
    /// Per-track gain (loudness normalization), in dB.
    #[serde(default)]
    pub gain_db: f32,
    /// The loudness is unknown: measure it while playing and even it out.
    #[serde(default)]
    pub auto_gain: bool,
}

fn default_true() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mime_parsing() {
        assert_eq!(AudioCodec::from_mime("audio/mp4; codecs=\"mp4a.40.2\""), AudioCodec::Aac);
        assert_eq!(Container::from_mime("audio/mp4; codecs=\"mp4a.40.2\""), Container::Mp4);
        assert_eq!(AudioCodec::from_mime("audio/webm; codecs=\"opus\""), AudioCodec::Opus);
        assert_eq!(Container::from_mime("audio/webm; codecs=\"opus\""), Container::WebM);
    }

    #[test]
    fn expiry() {
        let s = StreamInfo { expires_at: Some(1_000), ..Default::default() };
        assert!(!s.is_expired(500, 300));
        assert!(s.is_expired(800, 300));
        let never = StreamInfo::default();
        assert!(!never.is_expired(u64::MAX - 10, 5));
    }
}
