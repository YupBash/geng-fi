//! symphonia 0.6 decoding: container probing, packet decoding to interleaved
//! `f32`, sample-accurate seeking and end-of-stream mapping.

use crate::loader::{ReadError, read_error_of};
use gengfi_model::{ErrorKind, GengfiError};
use symphonia::core::codecs::CodecParameters;
use symphonia::core::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions};
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::common::Tier;
use symphonia::core::errors::{Error as SymError, SeekErrorKind};
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::{Time, TimeBase};

/// Consecutive undecodable packets tolerated before giving up on a stream.
const MAX_CONSECUTIVE_ERRORS: u32 = 32;
/// Read-ahead buffer of the media source stream (power of two, > 32 KiB).
const MSS_BUFFER: usize = 64 * 1024;

/// Why decoding stopped.
#[derive(Clone, Debug, PartialEq)]
pub enum DecodeError {
    /// A blocked read was interrupted to process commands. The decoder state is
    /// undefined afterwards: reopen the source and seek to [`Decoder::position_frames`].
    Interrupted,
    /// The source failed (download error such as `StreamExpired`, cancellation).
    Source(GengfiError),
    /// Unsupported or corrupt media, or a local I/O error.
    Fatal(GengfiError),
}

impl DecodeError {
    /// Converts into the error reported to the engine.
    pub fn into_gengfi(self) -> GengfiError {
        match self {
            DecodeError::Interrupted => GengfiError::new(ErrorKind::Cancelled, "decoding interrupted"),
            DecodeError::Source(e) | DecodeError::Fatal(e) => e,
        }
    }
}

impl From<SymError> for DecodeError {
    fn from(e: SymError) -> Self {
        match e {
            SymError::IoError(io) => match read_error_of(&io) {
                Some(ReadError::Interrupted) => DecodeError::Interrupted,
                Some(ReadError::Cancelled) => {
                    DecodeError::Source(GengfiError::new(ErrorKind::Cancelled, "download cancelled"))
                }
                Some(ReadError::Failed(err)) => DecodeError::Source(err.clone()),
                None => DecodeError::Fatal(GengfiError::io(format!("reading media: {io}"))),
            },
            SymError::Unsupported(what) => {
                DecodeError::Fatal(GengfiError::unsupported(format!("unsupported media: {what}")))
            }
            other => DecodeError::Fatal(GengfiError::audio(format!("decoder: {other}"))),
        }
    }
}

/// Interleaved decoded audio.
#[derive(Debug)]
pub struct Chunk<'a> {
    pub samples: &'a [f32],
    pub channels: usize,
    pub rate: u32,
}

/// A container reader plus the decoder of its first playable audio track.
pub struct Decoder {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    params: AudioCodecParameters,
    track_id: u32,
    time_base: Option<TimeBase>,
    sample_rate: u32,
    channels: usize,
    duration_ms: Option<u64>,
    codec: String,
    /// Interleaved scratch buffer (one packet; reused).
    buf: Vec<f32>,
    /// Drop decoded frames before this source frame (accurate seek).
    skip_until_frame: Option<u64>,
    /// Source frame index of the next frame handed out.
    position_frames: u64,
    consecutive_errors: u32,
    /// Total undecodable packets skipped.
    errors: u64,
    eof: bool,
}

impl std::fmt::Debug for Decoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Decoder")
            .field("codec", &self.codec)
            .field("sample_rate", &self.sample_rate)
            .field("channels", &self.channels)
            .field("position_frames", &self.position_frames)
            .finish_non_exhaustive()
    }
}

impl Decoder {
    /// Probes `source` (using the file extension `hint`, e.g. `m4a`) and prepares
    /// a decoder for the first audio track with a known codec.
    pub fn open(source: Box<dyn MediaSource>, hint: Option<&str>) -> Result<Self, DecodeError> {
        let mss = MediaSourceStream::new(source, MediaSourceStreamOptions { buffer_len: MSS_BUFFER });
        let mut h = Hint::new();
        if let Some(ext) = hint {
            h.with_extension(ext);
        }
        let format = symphonia::default::get_probe()
            .probe(&h, mss, FormatOptions::default(), MetadataOptions::default())
            .map_err(|e| match DecodeError::from(e) {
                DecodeError::Fatal(e) => {
                    DecodeError::Fatal(GengfiError::unsupported(format!("cannot open media: {}", e.message)))
                }
                other => other,
            })?;
        let track = format
            .first_track_known_codec(TrackType::Audio)
            .ok_or_else(|| DecodeError::Fatal(GengfiError::unsupported("no decodable audio track")))?
            .clone();
        let params = match &track.codec_params {
            Some(CodecParameters::Audio(p)) => p.clone(),
            _ => return Err(DecodeError::Fatal(GengfiError::unsupported("track is not audio"))),
        };
        let decoder = make_decoder(&params)?;
        let codec = decoder.codec_info().short_name.to_string();
        let sample_rate = params.sample_rate.unwrap_or(0);
        let channels = params.channels.as_ref().map(|c| c.count()).unwrap_or(0);
        let duration_ms = match (track.duration, track.time_base) {
            (Some(d), Some(tb)) => Some(ts_to_ms(d.get(), tb)),
            _ => match (track.num_frames, sample_rate) {
                (Some(n), r) if r > 0 => Some(n.saturating_mul(1000) / u64::from(r)),
                _ => None,
            },
        };
        Ok(Self {
            format,
            decoder,
            params,
            track_id: track.id,
            time_base: track.time_base,
            sample_rate,
            channels,
            duration_ms: duration_ms.filter(|&d| d > 0),
            codec,
            buf: Vec::new(),
            skip_until_frame: None,
            position_frames: 0,
            consecutive_errors: 0,
            errors: 0,
            eof: false,
        })
    }

    /// Source sample rate (0 if the container did not say; known after the first chunk).
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Source channel count (0 if unknown before the first chunk).
    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Track duration, when the container declares it.
    pub fn duration_ms(&self) -> Option<u64> {
        self.duration_ms
    }

    /// Short codec name (`aac`, `pcm_s16le`, ...).
    pub fn codec(&self) -> &str {
        &self.codec
    }

    /// Source frame index of the next frame [`Decoder::next_chunk`] returns.
    pub fn position_frames(&self) -> u64 {
        self.position_frames
    }

    /// Position of the next frame in milliseconds.
    pub fn position_ms(&self) -> u64 {
        frames_to_ms(self.position_frames, self.sample_rate)
    }

    /// Number of corrupt packets skipped so far.
    pub fn errors(&self) -> u64 {
        self.errors
    }

    /// Decodes the next packet of the track. `Ok(None)` is the end of the stream.
    /// Peaks may exceed 1.0 (AAC overshoot): the output stage clamps.
    pub fn next_chunk(&mut self) -> Result<Option<Chunk<'_>>, DecodeError> {
        loop {
            if self.eof {
                return Ok(None);
            }
            let packet = match self.format.next_packet() {
                Ok(Some(p)) => p,
                Ok(None) => {
                    self.eof = true;
                    return Ok(None);
                }
                Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    self.eof = true;
                    return Ok(None);
                }
                Err(SymError::ResetRequired) => {
                    self.decoder = make_decoder(&self.params)?;
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            if packet.track_id != self.track_id {
                continue;
            }
            let pts_frame = self.ts_to_frames(packet.pts.get());
            let trim_start = self.ts_to_frames(i64::try_from(packet.trim_start.get()).unwrap_or(0));
            let trim_end = self.ts_to_frames(i64::try_from(packet.trim_end.get()).unwrap_or(0));
            let decoded = match self.decoder.decode(&packet) {
                Ok(b) => b,
                Err(SymError::DecodeError(msg)) => {
                    self.errors += 1;
                    self.consecutive_errors += 1;
                    tracing::debug!(msg, "skipping undecodable packet");
                    if self.consecutive_errors > MAX_CONSECUTIVE_ERRORS {
                        return Err(DecodeError::Fatal(GengfiError::audio(format!("stream is corrupt: {msg}"))));
                    }
                    continue;
                }
                Err(SymError::ResetRequired) => {
                    self.decoder = make_decoder(&self.params)?;
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            self.consecutive_errors = 0;
            let frames = decoded.frames();
            if frames == 0 {
                continue;
            }
            let channels = decoded.spec().channels().count().max(1);
            let rate = decoded.spec().rate();
            let n = decoded.samples_interleaved();
            if self.buf.len() < n {
                self.buf.resize(n, 0.0);
            }
            decoded.copy_to_slice_interleaved::<f32, _>(&mut self.buf[..n]);
            if rate > 0 && rate != self.sample_rate {
                self.sample_rate = rate;
            }
            self.channels = channels;

            // Frames to drop: encoder delay/padding trims and the accurate-seek preroll.
            let mut skip_front = usize::try_from(trim_start).unwrap_or(frames).min(frames);
            let skip_back = usize::try_from(trim_end).unwrap_or(frames).min(frames);
            if let Some(target) = self.skip_until_frame {
                if pts_frame + (frames as u64) <= target {
                    continue;
                }
                let preroll = usize::try_from(target.saturating_sub(pts_frame)).unwrap_or(frames);
                skip_front = skip_front.max(preroll);
                self.skip_until_frame = None;
            }
            let end = frames - skip_back;
            if skip_front >= end {
                continue;
            }
            self.position_frames = pts_frame + end as u64;
            return Ok(Some(Chunk {
                samples: &self.buf[skip_front * channels..end * channels],
                channels,
                rate: self.sample_rate,
            }));
        }
    }

    /// Seeks to `position_ms` (sample-accurate: frames before the target are
    /// dropped by [`Decoder::next_chunk`]). Returns the position reached. A
    /// target past the end positions the decoder at the end of the stream.
    pub fn seek(&mut self, position_ms: u64) -> Result<u64, DecodeError> {
        let time = Time::try_from_secs_f64(position_ms as f64 / 1000.0)
            .ok_or_else(|| DecodeError::Fatal(GengfiError::invalid("seek position out of range")))?;
        match self.format.seek(SeekMode::Accurate, SeekTo::Time { time, track_id: Some(self.track_id) }) {
            Ok(to) => {
                self.decoder.reset();
                let target = self.ts_to_frames(to.required_ts.get());
                self.skip_until_frame = Some(target);
                self.position_frames = target;
                self.eof = false;
                Ok(frames_to_ms(target, self.sample_rate))
            }
            Err(SymError::SeekError(SeekErrorKind::OutOfRange)) => {
                self.eof = true;
                let end = self.duration_ms.unwrap_or(position_ms);
                self.position_frames = ms_to_frames(end, self.sample_rate);
                Ok(end)
            }
            Err(e) => Err(e.into()),
        }
    }

    /// Seeks to a source frame index (used to resume after an interruption).
    pub fn seek_to_frame(&mut self, frame: u64) -> Result<(), DecodeError> {
        if frame == 0 {
            return Ok(());
        }
        let ms = frames_to_ms(frame, self.sample_rate);
        self.seek(ms)?;
        // Refine to the exact frame (the ms conversion rounds down).
        self.skip_until_frame = Some(frame);
        self.position_frames = frame;
        Ok(())
    }

    fn ts_to_frames(&self, ts: i64) -> u64 {
        let ts = u64::try_from(ts).unwrap_or(0);
        match self.time_base {
            Some(tb) if self.sample_rate > 0 => {
                let (num, den) = (u128::from(tb.numer.get()), u128::from(tb.denom.get()));
                if num == 1 && den == u128::from(self.sample_rate) {
                    ts
                } else {
                    u64::try_from(u128::from(ts) * num * u128::from(self.sample_rate) / den).unwrap_or(u64::MAX)
                }
            }
            _ => ts,
        }
    }
}

/// The codecs symphonia ships (AAC) plus the pure-Rust Opus decoder (WebM, itag 251).
fn codecs() -> &'static CodecRegistry {
    static CODECS: std::sync::LazyLock<CodecRegistry> = std::sync::LazyLock::new(|| {
        let mut registry = CodecRegistry::new();
        symphonia::default::register_enabled_codecs(&mut registry);
        registry.register_audio_decoder_at_tier::<symphonia_opus::OpusDecoder>(Tier::Fallback);
        registry
    });
    &CODECS
}

fn make_decoder(params: &AudioCodecParameters) -> Result<Box<dyn AudioDecoder>, DecodeError> {
    codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .map_err(|e| DecodeError::Fatal(GengfiError::unsupported(format!("no decoder for codec: {e}"))))
}

fn ts_to_ms(ts: u64, tb: TimeBase) -> u64 {
    let v = u128::from(ts) * u128::from(tb.numer.get()) * 1000 / u128::from(tb.denom.get());
    u64::try_from(v).unwrap_or(u64::MAX)
}

/// Frames at `rate` to milliseconds (0 when the rate is unknown).
pub fn frames_to_ms(frames: u64, rate: u32) -> u64 {
    if rate == 0 { 0 } else { u64::try_from(u128::from(frames) * 1000 / u128::from(rate)).unwrap_or(u64::MAX) }
}

/// Milliseconds to frames at `rate`.
pub fn ms_to_frames(ms: u64, rate: u32) -> u64 {
    u64::try_from(u128::from(ms) * u128::from(rate) / 1000).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversions() {
        assert_eq!(frames_to_ms(44_100, 44_100), 1000);
        assert_eq!(frames_to_ms(10, 0), 0);
        assert_eq!(ms_to_frames(1500, 48_000), 72_000);
    }

    #[test]
    fn garbage_is_unsupported() {
        let data = vec![0x5au8; 4096];
        let src = Box::new(std::io::Cursor::new(data)) as Box<dyn MediaSource>;
        let err = Decoder::open(src, Some("m4a")).unwrap_err();
        match err {
            DecodeError::Fatal(e) => assert_eq!(e.kind, ErrorKind::Unsupported),
            other => panic!("unexpected {other:?}"),
        }
    }
}
