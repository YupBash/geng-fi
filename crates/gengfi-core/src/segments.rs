//! Non-music segments of music videos (intros, outros, skits) from the community
//! SponsorBlock database, category `music_offtopic`.
//!
//! Privacy: only the first 4 hex characters of the SHA-256 of the video id are
//! sent (k-anonymity); the matching video is picked locally from the answer.

use gengfi_model::{GengfiError, Result, VideoId};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// SponsorBlock API base.
pub const API_BASE: &str = "https://sponsor.ajay.app/api/skipSegments/";
/// Segments shorter than this are ignored (not worth a seek).
const MIN_SEGMENT_MS: u64 = 1_000;
/// Largest response accepted.
const MAX_RESPONSE_BYTES: u64 = 2 * 1024 * 1024;

/// A segment to skip, in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    pub start_ms: u64,
    pub end_ms: u64,
}

/// First 4 hex characters of SHA-256(video id).
pub fn hash_prefix(video_id: &VideoId) -> String {
    let digest = Sha256::digest(video_id.as_str().as_bytes());
    digest.iter().take(2).map(|b| format!("{b:02x}")).collect()
}

/// Request URL for `video_id`.
pub fn request_url(video_id: &VideoId) -> String {
    format!("{API_BASE}{}?categories=%5B%22music_offtopic%22%5D&actionTypes=%5B%22skip%22%5D", hash_prefix(video_id))
}

/// Extracts the `music_offtopic` segments of `video_id` from an API answer,
/// merged and sorted.
pub fn parse_segments(json: &Value, video_id: &VideoId) -> Vec<Segment> {
    let mut out: Vec<Segment> = json
        .as_array()
        .into_iter()
        .flatten()
        .filter(|v| v.get("videoID").and_then(Value::as_str) == Some(video_id.as_str()))
        .filter_map(|v| v.get("segments").and_then(Value::as_array))
        .flatten()
        .filter(|s| s.get("category").and_then(Value::as_str).is_none_or(|c| c == "music_offtopic"))
        .filter(|s| s.get("actionType").and_then(Value::as_str).is_none_or(|a| a == "skip"))
        .filter_map(|s| {
            let pair = s.get("segment")?.as_array()?;
            let start = pair.first()?.as_f64()?;
            let end = pair.get(1)?.as_f64()?;
            if !(start.is_finite() && end.is_finite()) || start < 0.0 || end <= start {
                return None;
            }
            Some(Segment { start_ms: (start * 1000.0) as u64, end_ms: (end * 1000.0) as u64 })
        })
        .filter(|s| s.end_ms - s.start_ms >= MIN_SEGMENT_MS)
        .collect();
    out.sort_by_key(|s| s.start_ms);
    let mut merged: Vec<Segment> = Vec::with_capacity(out.len());
    for s in out {
        match merged.last_mut() {
            Some(last) if s.start_ms <= last.end_ms => last.end_ms = last.end_ms.max(s.end_ms),
            _ => merged.push(s),
        }
    }
    merged
}

/// Fetches the segments of `video_id` (empty when the video has none).
pub fn fetch(agent: &ureq::Agent, video_id: &VideoId) -> Result<Vec<Segment>> {
    let mut resp =
        agent.get(&request_url(video_id)).call().map_err(|e| GengfiError::network(format!("SponsorBlock: {e}")))?;
    match resp.status().as_u16() {
        200 => {}
        404 => return Ok(Vec::new()),
        s => return Err(GengfiError::http(s, "SponsorBlock request failed")),
    }
    let body = resp
        .body_mut()
        .with_config()
        .limit(MAX_RESPONSE_BYTES)
        .read_to_vec()
        .map_err(|e| GengfiError::network(format!("SponsorBlock: {e}")))?;
    let json: Value = serde_json::from_slice(&body)?;
    Ok(parse_segments(&json, video_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn prefix_is_sha256() {
        // SHA-256("abc") = ba7816bf...
        assert_eq!(hash_prefix(&"abc".into()), "ba78");
        assert!(request_url(&"abc".into()).starts_with("https://sponsor.ajay.app/api/skipSegments/ba78?"));
    }

    #[test]
    fn parses_merges_and_filters() {
        let v = json!([
            {"videoID": "other", "segments": [{"category": "music_offtopic", "segment": [0.0, 30.0]}]},
            {"videoID": "vid", "segments": [
                {"category": "music_offtopic", "actionType": "skip", "segment": [200.5, 230.0]},
                {"category": "music_offtopic", "segment": [0.0, 12.0]},
                {"category": "music_offtopic", "segment": [10.0, 15.0]},
                {"category": "music_offtopic", "segment": [50.0, 50.4]},
                {"category": "sponsor", "segment": [60.0, 90.0]},
                {"category": "music_offtopic", "segment": [99.0, 98.0]}
            ]}
        ]);
        let segs = parse_segments(&v, &"vid".into());
        assert_eq!(segs, vec![Segment { start_ms: 0, end_ms: 15_000 }, Segment { start_ms: 200_500, end_ms: 230_000 }]);
        assert!(parse_segments(&json!({}), &"vid".into()).is_empty());
    }
}
