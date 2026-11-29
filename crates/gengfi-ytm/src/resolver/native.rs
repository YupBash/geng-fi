//! Native resolver: InnerTube `player` endpoint with an Apple-device client that
//! returns direct (unciphered) googlevideo URLs. See docs/research/FINDINGS.md.

use super::player::{PlayerContext, PlayerFailure, parse_player_response};
use crate::transport::{InnerTubeClient, YOUTUBE_ORIGIN};
use gengfi_model::service::StreamResolver;
use gengfi_model::time::now_secs;
use gengfi_model::{GengfiError, Result, StreamInfo, StreamPreferences, VideoId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::Arc;

/// Player endpoint (www.youtube.com host, verified).
pub const PLAYER_URL: &str = "https://www.youtube.com/youtubei/v1/player?prettyPrint=false";

/// An InnerTube player client identity (constants from yt-dlp, see
/// docs/research/innertube_player_clients.js).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerClientSpec {
    /// Short key used in resolver names (`visionos`, `ios_producer`).
    pub key: String,
    /// `context.client.clientName`.
    pub client_name: String,
    /// `context.client.clientVersion`.
    pub client_version: String,
    /// Numeric client id (`X-YouTube-Client-Name`).
    pub client_id: u32,
    /// User-Agent of the client (also required when downloading the stream).
    pub user_agent: String,
    /// `context.client.deviceMake`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_make: Option<String>,
    /// `context.client.deviceModel`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_model: Option<String>,
    /// `context.client.osName`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os_name: Option<String>,
    /// `context.client.osVersion`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os_version: Option<String>,
    /// `context.client.androidSdkVersion` (Android clients only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub android_sdk_version: Option<u32>,
}

impl PlayerClientSpec {
    /// VISIONOS (id 101): recommended primary client (AAC + Opus, direct URLs).
    pub fn visionos() -> Self {
        Self {
            key: "visionos".into(),
            client_name: "VISIONOS".into(),
            client_version: "1.02".into(),
            client_id: 101,
            user_agent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15".into(),
            device_make: Some("Apple".into()),
            device_model: Some("RealityDevice17,1".into()),
            os_name: Some("visionOS".into()),
            os_version: Some("26.5.23O471".into()),
            android_sdk_version: None,
        }
    }

    /// IOS_PRODUCER (id 92): fallback client (AAC only).
    pub fn ios_producer() -> Self {
        Self {
            key: "ios_producer".into(),
            client_name: "IOS_PRODUCER".into(),
            client_version: "0.147.945".into(),
            client_id: 92,
            user_agent: "com.google.ios.youtubeproducer/0.147.945 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)"
                .into(),
            device_make: Some("Apple".into()),
            device_model: Some("iPhone16,2".into()),
            os_name: Some("iPhone".into()),
            os_version: Some("18.3.2.22D82".into()),
            android_sdk_version: None,
        }
    }

    /// Default chain: `[VISIONOS, IOS_PRODUCER]`.
    pub fn defaults() -> Vec<Self> {
        vec![Self::visionos(), Self::ios_producer()]
    }

    /// `context.client` object of a player request.
    pub fn client_context(&self, hl: &str) -> Value {
        let mut c = json!({
            "clientName": self.client_name,
            "clientVersion": self.client_version,
            "userAgent": self.user_agent,
            "hl": hl,
            "timeZone": "UTC",
            "utcOffsetMinutes": 0,
        });
        let opt = [
            ("deviceMake", &self.device_make),
            ("deviceModel", &self.device_model),
            ("osName", &self.os_name),
            ("osVersion", &self.os_version),
        ];
        for (k, v) in opt {
            if let Some(v) = v {
                c[k] = Value::from(v.as_str());
            }
        }
        if let Some(sdk) = self.android_sdk_version {
            c["androidSdkVersion"] = Value::from(sdk);
        }
        c
    }

    /// Headers and body of a player request (exact shape verified in FINDINGS.md).
    pub fn player_request(&self, video_id: &VideoId, visitor_data: &str) -> (Vec<(String, String)>, Value) {
        let mut client = self.client_context("en");
        client["visitorData"] = Value::from(visitor_data);
        let body = json!({
            "context": { "client": client },
            "videoId": video_id.as_str(),
            "playbackContext": { "contentPlaybackContext": { "html5Preference": "HTML5_PREF_WANTS" } },
            "contentCheckOk": true,
            "racyCheckOk": true,
        });
        let headers = vec![
            ("User-Agent".to_owned(), self.user_agent.clone()),
            ("Content-Type".to_owned(), "application/json".to_owned()),
            ("Accept".to_owned(), "*/*".to_owned()),
            ("X-YouTube-Client-Name".to_owned(), self.client_id.to_string()),
            ("X-YouTube-Client-Version".to_owned(), self.client_version.clone()),
            ("Origin".to_owned(), YOUTUBE_ORIGIN.to_owned()),
            ("X-Goog-Visitor-Id".to_owned(), visitor_data.to_owned()),
        ];
        (headers, body)
    }
}

/// [`StreamResolver`] using one InnerTube player client.
pub struct NativeResolver {
    client: Arc<InnerTubeClient>,
    spec: PlayerClientSpec,
    name: String,
}

impl NativeResolver {
    /// Resolver named `native:<spec.key>`.
    pub fn new(client: Arc<InnerTubeClient>, spec: PlayerClientSpec) -> Self {
        let name = format!("native:{}", spec.key);
        Self { client, spec, name }
    }

    fn attempt(&self, id: &VideoId, prefs: &StreamPreferences, visitor: &str) -> Result<StreamInfo, PlayerFailure> {
        let (headers, body) = self.spec.player_request(id, visitor);
        let v = self.client.post_json(PLAYER_URL, &headers, &body)?;
        let ctx = PlayerContext {
            video_id: id,
            user_agent: &self.spec.user_agent,
            resolver: &self.name,
            now_secs: now_secs(),
        };
        parse_player_response(&v, prefs, ctx)
    }
}

impl StreamResolver for NativeResolver {
    fn name(&self) -> &str {
        &self.name
    }

    fn resolve(&self, id: &VideoId, prefs: &StreamPreferences) -> Result<StreamInfo> {
        let visitor = self
            .client
            .visitor_data()
            .ok_or_else(|| GengfiError::unavailable("no YouTube visitor data (session bootstrap failed)"))?;
        match self.attempt(id, prefs, &visitor) {
            Ok(s) => Ok(s),
            Err(PlayerFailure::BotCheck(reason)) => {
                tracing::info!(resolver = %self.name, "bot check ({reason}): refreshing visitor data");
                if !self.client.refresh_session() {
                    return Err(PlayerFailure::BotCheck(reason).into_error());
                }
                let visitor = self
                    .client
                    .visitor_data()
                    .ok_or_else(|| GengfiError::unavailable("no YouTube visitor data after refresh"))?;
                self.attempt(id, prefs, &visitor).map_err(PlayerFailure::into_error)
            }
            Err(e) => Err(e.into_error()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_request_matches_findings() {
        let (headers, body) = PlayerClientSpec::visionos().player_request(&VideoId::new("abc"), "VD");
        let c = &body["context"]["client"];
        assert_eq!(c["clientName"], "VISIONOS");
        assert_eq!(c["clientVersion"], "1.02");
        assert_eq!(c["deviceModel"], "RealityDevice17,1");
        assert_eq!(c["osVersion"], "26.5.23O471");
        assert_eq!(c["hl"], "en");
        assert_eq!(c["timeZone"], "UTC");
        assert_eq!(c["utcOffsetMinutes"], 0);
        assert_eq!(c["visitorData"], "VD");
        assert!(c.get("androidSdkVersion").is_none());
        assert_eq!(body["videoId"], "abc");
        assert_eq!(body["playbackContext"]["contentPlaybackContext"]["html5Preference"], "HTML5_PREF_WANTS");
        assert_eq!(body["contentCheckOk"], true);
        assert_eq!(body["racyCheckOk"], true);
        let h = |n: &str| headers.iter().find(|(k, _)| k == n).map(|(_, v)| v.as_str());
        assert_eq!(h("X-YouTube-Client-Name"), Some("101"));
        assert_eq!(h("X-Goog-Visitor-Id"), Some("VD"));
        assert_eq!(h("Origin"), Some("https://www.youtube.com"));
        assert!(h("User-Agent").unwrap().contains("Version/26.0 Safari"));

        let ios = PlayerClientSpec::ios_producer();
        assert_eq!(ios.client_id, 92);
        assert_eq!(ios.client_context("en")["osName"], "iPhone");
    }

    #[test]
    fn spec_serde_roundtrip() {
        let spec = PlayerClientSpec { android_sdk_version: Some(32), ..PlayerClientSpec::visionos() };
        let json = serde_json::to_string(&spec).unwrap();
        assert_eq!(serde_json::from_str::<PlayerClientSpec>(&json).unwrap(), spec);
        assert_eq!(spec.client_context("en")["androidSdkVersion"], 32);
    }
}
