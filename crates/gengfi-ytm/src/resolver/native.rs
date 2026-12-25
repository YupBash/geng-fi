//! Native resolver: InnerTube `player` endpoint with an Apple-device client that
//! returns direct (unciphered) googlevideo URLs. See docs/research/FINDINGS.md.

use super::player::{PlayerContext, PlayerFailure, parse_player_response};
use crate::transport::{InnerTubeClient, YOUTUBE_ORIGIN};
use gengfi_model::service::StreamResolver;
use gengfi_model::time::now_secs;
use gengfi_model::{Result, StreamInfo, StreamPreferences, VideoId};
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
        ask_player(&*self.client, id, |visitor| self.attempt(id, prefs, visitor))
    }
}

/// Where the visitors come from (the transport, but in tests).
trait VisitorSource {
    /// A visitor, and whether it is brand new.
    fn visitor(&self) -> Result<(String, bool)>;
    fn burn(&self, visitor: &str);
    fn refuse_song(&self, song: &VideoId);
    fn is_song_refused(&self, song: &VideoId) -> bool;
}

impl VisitorSource for InnerTubeClient {
    fn visitor(&self) -> Result<(String, bool)> {
        self.visitor_data()
    }
    fn burn(&self, visitor: &str) {
        self.burn_visitor_data(visitor);
    }
    fn refuse_song(&self, song: &VideoId) {
        InnerTubeClient::refuse_song(self, song);
    }
    fn is_song_refused(&self, song: &VideoId) -> bool {
        InnerTubeClient::is_song_refused(self, song)
    }
}

/// Asks the player for `song`, a second time with another visitor after a bot
/// check. A visitor refused once is refused for every song: it is never used
/// again. A song refused to a brand new one is left to the resolvers that need
/// no visitor (yt-dlp) for a few minutes.
fn ask_player<T>(
    source: &impl VisitorSource,
    song: &VideoId,
    mut attempt: impl FnMut(&str) -> Result<T, PlayerFailure>,
) -> Result<T> {
    let mut last = "this song was refused to a new visitor lately".to_owned();
    for _ in 0..2 {
        if source.is_song_refused(song) {
            break;
        }
        let (visitor, new) = source.visitor()?;
        match attempt(&visitor) {
            Ok(found) => return Ok(found),
            Err(PlayerFailure::BotCheck(reason)) => {
                tracing::info!(video = %song.as_str(), new, "bot check ({reason}): dropping this visitor");
                source.burn(&visitor);
                if new {
                    source.refuse_song(song);
                }
                last = reason;
            }
            Err(e) => return Err(e.into_error()),
        }
    }
    Err(PlayerFailure::BotCheck(last).into_error())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::HashSet;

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

    /// YouTube as seen from a Windows PC on 2026-12-25: some songs are refused
    /// to any visitor, who is then refused for all songs.
    #[derive(Default)]
    struct Suspicious {
        current: RefCell<Option<String>>,
        given: Cell<u32>,
        distrusted: RefCell<HashSet<String>>,
        songs: RefCell<HashSet<String>>,
        asked: Cell<u32>,
    }

    impl VisitorSource for Suspicious {
        fn visitor(&self) -> Result<(String, bool)> {
            if let Some(v) = self.current.borrow().clone() {
                return Ok((v, false));
            }
            self.given.set(self.given.get() + 1);
            let v = format!("v{}", self.given.get());
            *self.current.borrow_mut() = Some(v.clone());
            Ok((v, true))
        }
        fn burn(&self, visitor: &str) {
            self.current.borrow_mut().take_if(|v| v == visitor);
        }
        fn refuse_song(&self, song: &VideoId) {
            self.songs.borrow_mut().insert(song.as_str().to_owned());
        }
        fn is_song_refused(&self, song: &VideoId) -> bool {
            self.songs.borrow().contains(song.as_str())
        }
    }

    impl Suspicious {
        fn play(&self, song: &str) -> Result<()> {
            ask_player(self, &VideoId::new(song), |visitor| {
                self.asked.set(self.asked.get() + 1);
                if song == "bad" {
                    self.distrusted.borrow_mut().insert(visitor.to_owned());
                }
                if self.distrusted.borrow().contains(visitor) {
                    return Err(PlayerFailure::BotCheck("not a bot".into()));
                }
                Ok(())
            })
        }
    }

    #[test]
    fn a_refused_song_does_not_spoil_the_next_ones() {
        let youtube = Suspicious::default();
        youtube.play("good").unwrap();
        let e = youtube.play("bad").unwrap_err();
        assert!(e.message.contains("bot check"), "{e}");
        assert_eq!((youtube.given.get(), youtube.asked.get()), (2, 3), "tried with the old visitor, then a new one");
        // The next client, then the user trying again: no more visitor wasted.
        assert!(youtube.play("bad").unwrap_err().message.contains("bot check"));
        assert_eq!((youtube.given.get(), youtube.asked.get()), (2, 3));
        youtube.play("good").unwrap();
        youtube.play("other").unwrap();
        assert_eq!((youtube.given.get(), youtube.asked.get()), (3, 5));
    }

    #[test]
    fn a_visitor_burned_earlier_costs_one_more_try_only() {
        let youtube = Suspicious::default();
        youtube.play("good").unwrap();
        youtube.distrusted.borrow_mut().insert("v1".into());
        youtube.play("good").unwrap();
        assert_eq!((youtube.given.get(), youtube.asked.get()), (2, 3));
        assert!(!youtube.is_song_refused(&VideoId::new("good")));
    }

    #[test]
    fn spec_serde_roundtrip() {
        let spec = PlayerClientSpec { android_sdk_version: Some(32), ..PlayerClientSpec::visionos() };
        let json = serde_json::to_string(&spec).unwrap();
        assert_eq!(serde_json::from_str::<PlayerClientSpec>(&json).unwrap(), spec);
        assert_eq!(spec.client_context("en")["androidSdkVersion"], 32);
    }
}
