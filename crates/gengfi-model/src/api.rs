//! Local HTTP API contract shared by the server (`gengfi-api`) and the client
//! (`gengfi-client`). JSON everywhere, UTF-8, `snake_case` fields.
//!
//! ## Authentication
//! Every route except `GET /api/v1/health` requires the daemon token, either as
//! `Authorization: Bearer <token>` or as a `token=<token>` query parameter (for
//! browser pages and `EventSource`, which cannot set headers). The token lives in
//! the runtime file (see [`crate::paths::RuntimeInfo`]). The server also validates
//! the `Host` header (DNS-rebinding protection) and only binds to loopback unless
//! LAN access is explicitly enabled.
//!
//! ## Routes (v1)
//! | method | path | body | response |
//! |---|---|---|---|
//! | GET | `/api/v1/health` | – | [`Health`] |
//! | GET | `/api/v1/state` | – | [`crate::PlayerSnapshot`] |
//! | GET | `/api/v1/queue` | – | [`crate::QueueSnapshot`] |
//! | GET | `/api/v1/events` | – | `text/event-stream`: `event: <Event::name()>`, `data: <Event JSON>`; first event is `snapshot`; `: ping` comments every 15 s |
//! | POST | `/api/v1/command` | [`crate::Command`] | [`Ack`] |
//! | POST | `/api/v1/player/{play,pause,toggle,next,previous,stop}` | – | [`Ack`] |
//! | POST | `/api/v1/player/seek` | [`SeekRequest`] | [`Ack`] |
//! | POST | `/api/v1/player/volume` | [`VolumeRequest`] | [`Ack`] |
//! | GET | `/api/v1/search?q=&filter=&continuation=` | – | [`crate::SearchResults`] |
//! | GET | `/api/v1/search/suggestions?q=` | – | `Vec<`[`crate::SearchSuggestion`]`>` |
//! | GET | `/api/v1/home` | – | `Vec<`[`crate::Shelf`]`>` |
//! | GET | `/api/v1/track/{video_id}` | – | [`crate::Track`] |
//! | GET | `/api/v1/playlist/{playlist_id}?continuation=` | – | [`crate::Playlist`] |
//! | GET | `/api/v1/album/{album_id}` | – | [`crate::Album`] |
//! | GET | `/api/v1/artist/{artist_id}` | – | [`crate::Artist`] |
//! | GET | `/api/v1/radio/{video_id}` | – | `Vec<`[`crate::Track`]`>` |
//! | GET | `/api/v1/lyrics/{video_id}` | – | `Option<`[`crate::Lyrics`]`>` |
//! | GET | `/api/v1/lyrics/{video_id}/versions` | – | [`crate::LyricsVersions`] (LRCLIB records and YouTube Music's lyrics; the user's choice) |
//! | PUT | `/api/v1/lyrics/{video_id}/choice` | [`crate::LyricsChoice`] | [`Ack`] (per-song version and timing; `offset_ms` within ±5000) |
//! | GET | `/api/v1/library/playlists?continuation=` | – | `Page<PlaylistSummary>` |
//! | GET | `/api/v1/library/liked?continuation=` | – | [`crate::Playlist`] |
//! | GET | `/api/v1/library/albums?continuation=` | – | `Page<AlbumSummary>` |
//! | GET | `/api/v1/library/artists?continuation=` | – | `Page<ArtistSummary>` |
//! | GET | `/api/v1/library/history` | – | `Vec<HistorySection>` |
//! | POST | `/api/v1/rate` | [`RateRequest`] | [`Ack`] |
//! | POST | `/api/v1/playlists` | [`crate::service::CreatePlaylist`] | [`CreatedPlaylist`] |
//! | POST | `/api/v1/playlist/{playlist_id}/add` | [`PlaylistAddRequest`] | [`Ack`] |
//! | POST | `/api/v1/playlist/{playlist_id}/remove` | [`PlaylistRemoveRequest`] | [`Ack`] |
//! | DELETE | `/api/v1/playlist/{playlist_id}` | – | [`Ack`] |
//! | GET | `/api/v1/artwork?url=&size=` | – | image bytes (disk cached, `Cache-Control: max-age`) |
//! | GET | `/api/v1/auth` | – | [`crate::service::AuthStatus`] |
//! | POST | `/api/v1/auth/headers` | [`LoginHeadersRequest`] | `AuthStatus` |
//! | POST | `/api/v1/auth/cookies` | [`LoginCookiesRequest`] | `AuthStatus` |
//! | POST | `/api/v1/auth/oauth/start` | [`OAuthStartRequest`] | [`crate::service::DeviceCode`] |
//! | POST | `/api/v1/auth/oauth/poll` | – | [`crate::service::OAuthPoll`] |
//! | POST | `/api/v1/auth/browser/start` | – | [`crate::service::BrowserLoginState`] |
//! | GET | `/api/v1/auth/browser/status` | – | `BrowserLoginState` |
//! | POST | `/api/v1/auth/browser/cancel` | – | [`Ack`] |
//! | POST | `/api/v1/auth/browser/finish` | – | [`Ack`] ("Done": closes the sign-in window, then the session is read) |
//! | POST | `/api/v1/open_url` | [`OpenUrlRequest`] | [`Ack`] (opens the URL in the user's default browser; only [`is_allowed_open_url`] URLs) |
//! | POST | `/api/v1/auth/refresh` | – | `AuthStatus` |
//! | POST | `/api/v1/auth/logout` | – | [`Ack`] |
//! | GET | `/api/v1/room` | – | [`RoomStatus`] |
//! | POST | `/api/v1/room/host` | [`RoomHostRequest`] | [`RoomStatus`] |
//! | POST | `/api/v1/room/join` | [`RoomJoinRequest`] | [`RoomStatus`] |
//! | POST | `/api/v1/room/leave` | – | [`RoomStatus`] |
//! | POST | `/api/v1/listen` | [`ListenRequest`] | [`Ack`] (announces `Event::ListenLink`; the app asks the user before anything plays) |
//! | GET | `/api/v1/diagnostics` | – | [`crate::diagnostics::Diagnostics`] |
//! | GET | `/api/v1/extensions` | – | `Vec<ExtensionStatus>` |
//! | GET | `/api/v1/stats?range=` (week, month, year, all) | – | `StatsReport` (local listening statistics) |
//! | GET | `/api/v1/blocklist` | – | `Blocklist` |
//! | any | `/api/v1/ext/{extension_id}/{rest...}` | raw | forwarded to the extension's HTTP hook |
//! | POST | `/api/v1/overlay` | [`crate::OverlayAction`] | [`Ack`] |
//! | POST | `/api/v1/shutdown` | – | [`Ack`] |
//! | GET | `/overlay` | – | HTML mini player for OBS / second screen (`?token=&theme=&scale=`) |
//! | GET | `/remote` | – | HTML remote control (phone, Steam overlay browser) |
//!
//! Errors are returned with a non-2xx status and an [`ApiErrorBody`].

use crate::error::GengfiError;
use crate::ids::{PlaylistId, VideoId};
use crate::media::LikeStatus;
use crate::service::PlaylistItemRef;
use serde::{Deserialize, Serialize};

pub const API_PREFIX: &str = "/api/v1";
pub const TOKEN_QUERY_PARAM: &str = "token";
/// Default TCP port of the local API (falls back to a random free port if busy).
pub const DEFAULT_PORT: u16 = 38411;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Health {
    pub ok: bool,
    pub version: String,
    pub api_version: u32,
    pub pid: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ack {
    pub ok: bool,
}

impl Ack {
    pub const OK: Ack = Ack { ok: true };
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiErrorBody {
    pub error: GengfiError,
}

/// Either an absolute position or a relative delta.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeekRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_ms: Option<i64>,
}

/// Any combination of absolute volume, relative delta and mute flag.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VolumeRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta: Option<i8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub muted: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RateRequest {
    pub video_id: VideoId,
    pub rating: LikeStatus,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginHeadersRequest {
    /// Raw request headers copied from the browser dev tools.
    pub headers: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginCookiesRequest {
    /// Netscape cookies.txt content.
    pub cookies: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthStartRequest {
    pub client_id: String,
    pub client_secret: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenUrlRequest {
    pub url: String,
}

/// Origins `POST /api/v1/open_url` may open.
pub const OPEN_URL_ALLOWED_ORIGINS: &[&str] = &["https://music.youtube.com", "https://accounts.google.com"];

/// `true` for an `https://music.youtube.com` / `https://accounts.google.com` URL
/// without whitespace, quotes or control characters.
pub fn is_allowed_open_url(url: &str) -> bool {
    if url.len() > 2048
        || url.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '\\' | '<' | '>' | '^' | '`'))
    {
        return false;
    }
    OPEN_URL_ALLOWED_ORIGINS.iter().any(|origin| match url.strip_prefix(origin) {
        Some(rest) => rest.is_empty() || rest.starts_with(['/', '?', '#']),
        None => false,
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedPlaylist {
    pub playlist_id: PlaylistId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistRenameRequest {
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistAddRequest {
    pub video_ids: Vec<VideoId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistRemoveRequest {
    pub items: Vec<PlaylistItemRef>,
}

/// Percent-encodes a path segment or query value (RFC 3986 unreserved set kept).
pub fn encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Decodes `%XX` sequences and `+` (as space) in a query component.
pub fn decode_component(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok());
                match hex {
                    Some(v) => {
                        out.push(v);
                        i += 3;
                    }
                    None => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            other => {
                out.push(other);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parses `a=1&b=x%20y` into decoded pairs.
pub fn parse_query(query: &str) -> Vec<(String, String)> {
    query
        .trim_start_matches('?')
        .split('&')
        .filter(|kv| !kv.is_empty())
        .map(|kv| match kv.split_once('=') {
            Some((k, v)) => (decode_component(k), decode_component(v)),
            None => (decode_component(kv), String::new()),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn component_roundtrip() {
        let s = "daft punk & co/é?=";
        let enc = encode_component(s);
        assert!(!enc.contains(' ') && !enc.contains('&') && !enc.contains('/'));
        assert_eq!(decode_component(&enc), s);
        assert_eq!(decode_component("a+b%2"), "a b%2");
        assert_eq!(decode_component("%zz"), "%zz");
    }

    #[test]
    fn open_url_allow_list() {
        assert!(is_allowed_open_url("https://music.youtube.com"));
        assert!(is_allowed_open_url("https://music.youtube.com/library"));
        assert!(is_allowed_open_url("https://accounts.google.com/ServiceLogin?service=youtube&continue=x"));
        assert!(!is_allowed_open_url("https://music.youtube.com.evil.example/"));
        assert!(!is_allowed_open_url("http://music.youtube.com/"));
        assert!(!is_allowed_open_url("https://example.com/"));
        assert!(!is_allowed_open_url("https://music.youtube.com/\" & calc"));
        assert!(!is_allowed_open_url("https://music.youtube.com/ x"));
        assert!(!is_allowed_open_url("file:///C:/Windows"));
    }

    #[test]
    fn query_parsing() {
        let q = parse_query("?q=daft%20punk&filter=songs&flag");
        assert_eq!(
            q,
            vec![("q".into(), "daft punk".into()), ("filter".into(), "songs".into()), ("flag".into(), String::new())]
        );
    }
}

/// This PC's part in a listening room.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoomRole {
    /// Opened the room: the others follow its music.
    Host,
    /// Follows the host's music.
    Guest,
}

/// How far the way in through Cloudflare is (host only).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TunnelState {
    /// Not asked for.
    #[default]
    Off,
    /// Fetching Cloudflare's program (the first time only).
    Downloading,
    /// Waiting for Cloudflare.
    Starting,
    /// Friends can come in: [`RoomStatus::invite`] is set.
    Ready,
    /// It didn't work ([`RoomStatus::tunnel_error`]); tried again by itself.
    Failed,
}

/// The listening room, as `GET /api/v1/room` reports it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RoomStatus {
    /// `None` when not in a room.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<RoomRole>,
    /// Code of the direct connection (host only). It holds this PC's addresses:
    /// for friends, never to be published.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// Name of the host.
    #[serde(default)]
    pub host_name: String,
    /// Names of the guests connected.
    #[serde(default)]
    pub members: Vec<String>,
    /// Address of the host's profile photo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_photo: Option<String>,
    /// Those of the guests, in the order of `members`. May be shorter.
    #[serde(default)]
    pub photos: Vec<Option<String>>,
    /// How friends can reach this PC directly (host only), e.g. "router port opened".
    #[serde(default)]
    pub reachability: Vec<String>,
    /// `false` while joining, or once the host left.
    #[serde(default)]
    pub connected: bool,
    /// Why the room ended or couldn't be joined.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The way in through Cloudflare (host only).
    #[serde(default)]
    pub tunnel: TunnelState,
    /// Percent of Cloudflare's program fetched ([`TunnelState::Downloading`]).
    #[serde(default)]
    pub tunnel_progress: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tunnel_error: Option<String>,
    /// What a link needs to lead here (host only, once the tunnel is ready).
    /// It holds no address of this PC.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invite: Option<crate::listen::RoomInvite>,
    /// The invitation is on the user's Discord profile: anyone may come.
    #[serde(default)]
    pub public: bool,
    /// The connection to the host was lost and is being made again (guest only).
    #[serde(default)]
    pub reconnecting: bool,
    /// What was said lately, oldest first.
    #[serde(default)]
    pub chat: Vec<RoomMessage>,
    /// `false` when the host's Geng-fi is too old for the chat.
    #[serde(default)]
    pub can_chat: bool,
    /// Paused on this PC only (sleep timer, headphones unplugged...) while the
    /// host plays: `play` catches up with the host (guest only).
    #[serde(default)]
    pub paused_here: bool,
    /// How this PC follows the host (guest only).
    #[serde(default)]
    pub sync: RoomSync,
    /// How the guests follow, in the order of `members` (host only).
    #[serde(default)]
    pub syncs: Vec<RoomSync>,
    /// The host's songs to come, the first ones.
    #[serde(default)]
    pub queue: Vec<crate::Track>,
    /// How many there are in all.
    #[serde(default)]
    pub queue_len: usize,
    /// How many of the first ones were added by hand, one by one.
    #[serde(default)]
    pub queue_added: usize,
    /// Name of the playlist (album…) that goes on after them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_from: Option<String>,
    /// The guest the music was handed to; `None` when it is still the host's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead: Option<String>,
    /// Their place in `members`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead_at: Option<usize>,
    /// That guest is this PC (guest only).
    #[serde(default)]
    pub leading: bool,
    /// The guests, to name one in a request (host only), and whether their
    /// Geng-fi can take the music.
    #[serde(default)]
    pub member_ids: Vec<u64>,
    #[serde(default)]
    pub can_lead: Vec<bool>,
}

/// Body of `POST /api/v1/room/lead` (`None`: the host's again) and of
/// `POST /api/v1/room/remove`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomMemberRequest {
    /// One of [`RoomStatus::member_ids`].
    #[serde(default)]
    pub member: Option<u64>,
}

/// How a guest follows the host's music, checked all the time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSync {
    #[serde(default)]
    pub step: RoomStep,
    /// How far ahead of the host the guest plays (negative: behind).
    #[serde(default)]
    pub offset_ms: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoomStep {
    /// The same song at the same place, playing or paused like the host.
    InStep,
    /// Loading the song, or getting back to the host's place.
    CatchingUp,
    /// Paused on the guest's side.
    Paused,
    /// The host's song doesn't play there.
    Unplayable,
    /// Nothing to compare, or a guest too old to tell.
    #[default]
    #[serde(other)]
    Unknown,
}

impl RoomStatus {
    /// The room plays this PC's music.
    pub fn directs(&self) -> bool {
        match self.role {
            Some(RoomRole::Host) => self.lead.is_none(),
            Some(RoomRole::Guest) => self.leading,
            None => false,
        }
    }

    /// Name of whoever's music plays here, when it isn't this PC's.
    pub fn managed_by(&self) -> Option<&str> {
        let away = self.role.is_some() && !self.directs() && (self.connected || self.reconnecting);
        away.then_some(self.lead.as_ref().unwrap_or(&self.host_name))
    }

    /// `command` is the host's to give, not this PC's.
    pub fn refuses(&self, command: &crate::Command, current: &crate::PlaybackSettings) -> bool {
        let catches_up = self.paused_here && matches!(command, crate::Command::Play | crate::Command::TogglePlay);
        self.managed_by().is_some() && !catches_up && command.directs_music(current)
    }
}

/// Songs to come shown in a room: all of them, but for endless queues.
pub const ROOM_QUEUE: usize = 200;

/// Longest message of a room's chat, in characters.
pub const MAX_ROOM_TEXT: usize = 300;

/// A line of a room's chat: words, or a song proposed to the host.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RoomMessage {
    /// Grows with each message of the room.
    #[serde(default)]
    pub id: u64,
    /// Who said it.
    #[serde(default)]
    pub name: String,
    /// The host said it.
    #[serde(default)]
    pub host: bool,
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<crate::Track>,
}

/// Body of `POST /api/v1/room/say`: words, a song to propose, or both.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RoomSayRequest {
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<crate::Track>,
}

impl RoomStatus {
    /// The link that invites to this room, for messages (host only).
    pub fn invite_link(&self) -> Option<String> {
        let invite = self.invite.clone()?;
        Some(crate::listen::ListenLink::default().with_room(invite, &self.host_name).web_url())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomHostRequest {
    /// Name shown to the guests.
    pub name: String,
    /// Let friends in through a Cloudflare tunnel.
    #[serde(default)]
    pub tunnel: bool,
    /// Let friends in directly: on the same network, and from the Internet when
    /// the router agrees. The default when no way in is named (older clients).
    #[serde(default)]
    pub direct: bool,
    /// The invitation goes on the user's Discord profile.
    #[serde(default)]
    pub public: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomJoinRequest {
    /// An invitation link ([`crate::listen::ListenLink`]) or a room code (`GF1.…`).
    pub code: String,
    /// Name shown to the host.
    pub name: String,
}

/// Body of `POST /api/v1/listen`: a "Listen on Geng-fi" link opened on this PC.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListenRequest {
    pub link: String,
}
