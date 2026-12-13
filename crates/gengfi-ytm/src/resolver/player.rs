//! Pure interpretation of InnerTube `player` responses: playability mapping and
//! audio format selection.

use crate::util::query_param;
use gengfi_model::{AudioCodec, Container, GengfiError, StreamInfo, StreamPreferences, VideoId};
use serde_json::Value;

/// Message used when a video needs an age-verified account.
pub const AGE_RESTRICTED: &str = "age-restricted (needs sign-in via yt-dlp + cookies)";

/// Why a player response yielded no stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlayerFailure {
    /// "Sign in to confirm you're not a bot": refresh visitor data and retry.
    BotCheck(String),
    /// Any other failure, already mapped to a `GengfiError`.
    Error(GengfiError),
}

impl From<GengfiError> for PlayerFailure {
    fn from(e: GengfiError) -> Self {
        PlayerFailure::Error(e)
    }
}

impl PlayerFailure {
    /// Converts into the error returned to the caller.
    pub fn into_error(self) -> GengfiError {
        match self {
            PlayerFailure::BotCheck(reason) => GengfiError::unavailable(format!("YouTube bot check: {reason}")),
            PlayerFailure::Error(e) => e,
        }
    }
}

/// Everything about the request needed to fill a [`StreamInfo`].
#[derive(Clone, Copy, Debug)]
pub struct PlayerContext<'a> {
    /// Requested video.
    pub video_id: &'a VideoId,
    /// User-Agent of the player client (required by googlevideo for these URLs).
    pub user_agent: &'a str,
    /// Resolver name stored in [`StreamInfo::resolver`].
    pub resolver: &'a str,
    /// Current unix time.
    pub now_secs: u64,
}

fn s<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

fn num_u64(v: &Value, key: &str) -> Option<u64> {
    match v.get(key)? {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn reason_of(ps: &Value) -> String {
    s(ps, "reason")
        .map(str::to_owned)
        .or_else(|| ps.pointer("/errorScreen/playerErrorMessageRenderer/reason").and_then(gengfi_innertube::nav::text))
        .unwrap_or_else(|| "no reason given".to_owned())
}

/// Maps `playabilityStatus` to `Ok(())` (playable) or a failure.
pub fn check_playability(v: &Value) -> Result<(), PlayerFailure> {
    let ps =
        v.get("playabilityStatus").ok_or_else(|| GengfiError::parse("player response has no playabilityStatus"))?;
    let status = s(ps, "status").unwrap_or("");
    let reason = reason_of(ps);
    match status {
        "OK" => Ok(()),
        "LOGIN_REQUIRED" => {
            let lower = reason.to_lowercase();
            let age =
                ["your age", "age-restricted", "age restricted", "inappropriate"].iter().any(|k| lower.contains(k));
            if ps.get("desktopLegacyAgeGateReason").is_some() || age {
                Err(GengfiError::unavailable(AGE_RESTRICTED).into())
            } else if lower.contains("bot") {
                Err(PlayerFailure::BotCheck(reason))
            } else {
                Err(GengfiError::unavailable(format!("sign-in required: {reason}")).into())
            }
        }
        "AGE_CHECK_REQUIRED" | "AGE_VERIFICATION_REQUIRED" | "CONTENT_CHECK_REQUIRED" => {
            Err(GengfiError::unavailable(AGE_RESTRICTED).into())
        }
        "ERROR" => Err(GengfiError::not_found(reason).into()),
        "" => Err(GengfiError::parse("player response has no playability status").into()),
        other => Err(GengfiError::unavailable(format!("{other}: {reason}")).into()),
    }
}

/// One usable audio format.
#[derive(Clone, Debug)]
struct Candidate<'a> {
    format: &'a Value,
    itag: u32,
    codec: AudioCodec,
    bitrate: u32,
}

fn is_he_aac(itag: u32, mime: &str) -> bool {
    itag == 139 || mime.contains("mp4a.40.5") || mime.contains("mp4a.40.29")
}

/// Chooses the best audio format honoring `prefs`: codec order first, then itag
/// 140 for AAC, then the highest bitrate under `max_bitrate`. HE-AAC (itag 139) is
/// never selected; Opus only when listed in `prefs.codecs`.
fn select<'a>(formats: &'a [Value], prefs: &StreamPreferences) -> Result<Candidate<'a>, GengfiError> {
    let wanted: Vec<AudioCodec> = if prefs.codecs.is_empty() { vec![AudioCodec::Aac] } else { prefs.codecs.clone() };
    let mut ciphered = 0usize;
    let mut candidates: Vec<Candidate<'a>> = Vec::new();
    for f in formats {
        let mime = s(f, "mimeType").unwrap_or("");
        if !mime.starts_with("audio/") {
            continue;
        }
        if f.get("url").and_then(Value::as_str).is_none() {
            ciphered += 1;
            continue;
        }
        if f.get("drmFamilies").is_some() {
            continue;
        }
        let Some(itag) = num_u64(f, "itag").and_then(|i| u32::try_from(i).ok()) else { continue };
        let codec = AudioCodec::from_mime(mime);
        if is_he_aac(itag, mime) || !wanted.contains(&codec) {
            continue;
        }
        let bitrate = num_u64(f, "averageBitrate")
            .or_else(|| num_u64(f, "bitrate"))
            .and_then(|b| u32::try_from(b).ok())
            .unwrap_or(0);
        candidates.push(Candidate { format: f, itag, codec, bitrate });
    }
    if candidates.is_empty() {
        return Err(GengfiError::unavailable(if ciphered > 0 {
            "only signature-ciphered formats were returned (unsupported client)"
        } else {
            "no compatible audio format"
        }));
    }
    let within = |c: &Candidate| prefs.max_bitrate.is_none_or(|m| c.bitrate <= m);
    let any_within = candidates.iter().any(within);
    let rank = |c: &Candidate| {
        let codec_rank = wanted.iter().position(|w| *w == c.codec).unwrap_or(usize::MAX);
        let fits = !any_within || within(c);
        // Lower tuple = better.
        (
            !fits,
            codec_rank,
            !(c.codec == AudioCodec::Aac && c.itag == 140),
            if fits { u32::MAX - c.bitrate } else { c.bitrate },
        )
    };
    candidates.into_iter().min_by_key(rank).ok_or_else(|| GengfiError::unavailable("no compatible audio format"))
}

/// Parses a `player` response into a [`StreamInfo`].
pub fn parse_player_response(
    v: &Value,
    prefs: &StreamPreferences,
    ctx: PlayerContext<'_>,
) -> Result<StreamInfo, PlayerFailure> {
    check_playability(v)?;
    let sd = v
        .get("streamingData")
        .ok_or_else(|| GengfiError::unavailable("playable but no streamingData (live or DRM?)"))?;
    let formats = sd.get("adaptiveFormats").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let c = select(formats, prefs)?;
    let f = c.format;
    let url = s(f, "url").unwrap_or_default().to_owned();
    let mime = s(f, "mimeType").unwrap_or_default().to_owned();
    let content_length = num_u64(f, "contentLength").or_else(|| query_param(&url, "clen").and_then(|v| v.parse().ok()));
    let duration_ms = num_u64(f, "approxDurationMs")
        .or_else(|| v.get("videoDetails").and_then(|d| num_u64(d, "lengthSeconds")).map(|secs| secs * 1000));
    let loudness_db = loudness(f, v);
    let expires_at = query_param(&url, "expire")
        .and_then(|e| e.parse::<u64>().ok())
        .or_else(|| num_u64(sd, "expiresInSeconds").map(|s| ctx.now_secs + s));
    Ok(StreamInfo {
        video_id: ctx.video_id.clone(),
        headers: vec![("User-Agent".to_owned(), ctx.user_agent.to_owned())],
        codec: c.codec,
        container: Container::from_mime(&mime),
        mime_type: mime,
        itag: Some(c.itag),
        bitrate: (c.bitrate > 0).then_some(c.bitrate),
        content_length,
        duration_ms,
        sample_rate: num_u64(f, "audioSampleRate").and_then(|r| u32::try_from(r).ok()),
        channels: num_u64(f, "audioChannels").and_then(|c| u16::try_from(c).ok()),
        loudness_db,
        expires_at,
        resolver: ctx.resolver.to_owned(),
        local_path: None,
        url,
    })
}

/// The song's loudness relative to YouTube's reference (dB, positive =
/// louder). Clients report it in different places: per format, in the audio
/// config, or only as an absolute level (LKFS) next to the target.
fn loudness(format: &Value, v: &Value) -> Option<f32> {
    let audio = v.pointer("/playerConfig/audioConfig");
    let num = |key: &str| audio.and_then(|a| a.get(key)).and_then(Value::as_f64);
    format
        .get("loudnessDb")
        .and_then(Value::as_f64)
        .or_else(|| num("loudnessDb"))
        .or_else(|| {
            let absolute = num("trackAbsoluteLoudnessLkfs").or_else(|| num("perceptualLoudnessDb"))?;
            Some(absolute - num("loudnessTargetLkfs").unwrap_or(-14.0))
        })
        .filter(|l| l.is_finite())
        .map(|l| l as f32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_model::ErrorKind;

    fn fixture(name: &str) -> Value {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    fn ctx(id: &VideoId) -> PlayerContext<'_> {
        PlayerContext { video_id: id, user_agent: "UA/visionos", resolver: "native:visionos", now_secs: 1_000 }
    }

    #[test]
    fn visionos_ok_selects_itag_140() {
        let id = VideoId::new("J7p4bzqLvCw");
        let s = parse_player_response(
            &fixture("player_visionos_J7p4bzqLvCw.json"),
            &StreamPreferences::default(),
            ctx(&id),
        )
        .unwrap();
        assert_eq!(s.itag, Some(140));
        assert_eq!(s.codec, AudioCodec::Aac);
        assert_eq!(s.container, Container::Mp4);
        assert_eq!(s.content_length, Some(3_264_188));
        assert_eq!(s.expires_at, Some(1_795_937_000));
        assert_eq!(s.duration_ms, Some(201_573));
        assert_eq!(s.sample_rate, Some(44_100));
        assert_eq!(s.channels, Some(2));
        assert_eq!(s.bitrate, Some(129_548));
        assert_eq!(s.loudness_db, Some(7.29));
        assert_eq!(s.headers, vec![("User-Agent".to_owned(), "UA/visionos".to_owned())]);
        assert_eq!(s.resolver, "native:visionos");
        assert!(s.url.contains("itag=140"));
    }

    #[test]
    fn ios_producer_ok_uses_player_config_loudness() {
        let id = VideoId::new("J7p4bzqLvCw");
        let s = parse_player_response(
            &fixture("player_ios_producer_J7p4bzqLvCw.json"),
            &StreamPreferences::default(),
            ctx(&id),
        )
        .unwrap();
        assert_eq!(s.itag, Some(140));
        assert_eq!(s.loudness_db, Some(7.29));
    }

    #[test]
    fn opus_only_when_requested_and_bitrate_cap() {
        let v = fixture("player_visionos_J7p4bzqLvCw.json");
        let id = VideoId::new("J7p4bzqLvCw");
        let opus = StreamPreferences { codecs: vec![AudioCodec::Opus, AudioCodec::Aac], max_bitrate: None };
        assert_eq!(parse_player_response(&v, &opus, ctx(&id)).unwrap().itag, Some(251));
        let capped = StreamPreferences { codecs: vec![AudioCodec::Opus], max_bitrate: Some(80_000) };
        assert_eq!(parse_player_response(&v, &capped, ctx(&id)).unwrap().itag, Some(250));
        // Nothing fits the cap: AAC 140 is still chosen, never HE-AAC 139.
        let tiny = StreamPreferences { codecs: vec![AudioCodec::Aac], max_bitrate: Some(10_000) };
        assert_eq!(parse_player_response(&v, &tiny, ctx(&id)).unwrap().itag, Some(140));
        let vorbis = StreamPreferences { codecs: vec![AudioCodec::Vorbis], max_bitrate: None };
        let err = parse_player_response(&v, &vorbis, ctx(&id)).unwrap_err().into_error();
        assert_eq!(err.kind, ErrorKind::Unavailable);
    }

    #[test]
    fn age_restricted() {
        let id = VideoId::new("HtVdAasjOgU");
        let err = parse_player_response(
            &fixture("player_visionos_HtVdAasjOgU.json"),
            &StreamPreferences::default(),
            ctx(&id),
        )
        .unwrap_err();
        assert_eq!(err, PlayerFailure::Error(GengfiError::unavailable(AGE_RESTRICTED)));
    }

    #[test]
    fn bot_check_without_visitor_data() {
        let id = VideoId::new("J7p4bzqLvCw");
        let err = parse_player_response(
            &fixture("player_visionos_novd_J7p4bzqLvCw.json"),
            &StreamPreferences::default(),
            ctx(&id),
        )
        .unwrap_err();
        assert!(matches!(err, PlayerFailure::BotCheck(_)), "{err:?}");
        assert_eq!(err.into_error().kind, ErrorKind::Unavailable);
    }

    #[test]
    fn unplayable_and_errors() {
        let id = VideoId::new("J7p4bzqLvCw");
        let err = parse_player_response(
            &fixture("player_web_music_J7p4bzqLvCw.json"),
            &StreamPreferences::default(),
            ctx(&id),
        )
        .unwrap_err()
        .into_error();
        assert_eq!(err.kind, ErrorKind::Unavailable);
        assert!(err.message.contains("reloaded"));
        let v = serde_json::json!({"playabilityStatus": {"status": "ERROR", "reason": "Video unavailable"}});
        let err = parse_player_response(&v, &StreamPreferences::default(), ctx(&id)).unwrap_err().into_error();
        assert_eq!(err.kind, ErrorKind::NotFound);
        let err = parse_player_response(&serde_json::json!({}), &StreamPreferences::default(), ctx(&id))
            .unwrap_err()
            .into_error();
        assert_eq!(err.kind, ErrorKind::Parse);
    }

    #[test]
    fn ciphered_formats_are_reported() {
        let id = VideoId::new("x");
        let v = serde_json::json!({
            "playabilityStatus": {"status": "OK"},
            "streamingData": {"adaptiveFormats": [
                {"itag": 140, "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"", "signatureCipher": "s=..."}
            ]}
        });
        let err = parse_player_response(&v, &StreamPreferences::default(), ctx(&id)).unwrap_err().into_error();
        assert!(err.message.contains("cipher"));
    }

    #[test]
    fn loudness_is_read_wherever_the_client_puts_it() {
        use serde_json::json;
        let f = json!({});
        assert_eq!(loudness(&json!({"loudnessDb": 3.5}), &json!({})), Some(3.5));
        assert_eq!(loudness(&f, &json!({"playerConfig": {"audioConfig": {"loudnessDb": -2.0}}})), Some(-2.0));
        let absolute =
            json!({"playerConfig": {"audioConfig": {"perceptualLoudnessDb": -6.71, "loudnessTargetLkfs": -14}}});
        assert!((loudness(&f, &absolute).unwrap() - 7.29).abs() < 0.01);
        let only = json!({"playerConfig": {"audioConfig": {"trackAbsoluteLoudnessLkfs": -20.0}}});
        assert_eq!(loudness(&f, &only), Some(-6.0));
        assert_eq!(loudness(&f, &json!({})), None);
    }
}
