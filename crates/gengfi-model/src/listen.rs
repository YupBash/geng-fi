//! "Listen on Geng-fi" links: a song and, when its host shares it, the room to
//! listen along in. The desktop app, the Android app and the Discord status
//! all read and write them here.
//!
//! Two spellings of the same thing:
//!
//! * for the web (Discord buttons only take http(s) addresses): a page of the
//!   website, with everything after `#` so that the room never reaches a server
//!   log: `https://yupbash.github.io/geng-fi/listen/#v=ID&t=30&r=ROOM&n=Ben`;
//! * for the apps, which the page opens: `gengfi://listen?v=ID&t=30&r=ROOM&n=Ben`.
//!
//! | field | meaning |
//! |-------|---------|
//! | `v`   | YouTube video id (11 characters) |
//! | `t`   | where to start, in seconds (left out: from the beginning) |
//! | `r`   | the room: its name at the relay or its Cloudflare tunnel's, a dot, its key |
//! | `n`   | name of the room's host, only to be shown |
//!
//! A link is written by a stranger: [`ListenLink::parse`] accepts nothing it
//! doesn't fully understand. In particular the room can only be a
//! place at Geng-fi's relay or a `trycloudflare.com` tunnel, never an address (of this network or another),
//! and opening a link must only ever *ask* the user what to do.

use crate::ids::VideoId;
use serde::{Deserialize, Serialize};

/// The scheme the apps register.
pub const SCHEME: &str = "gengfi";
/// Domain of Cloudflare's quick tunnels, for when the relay can't be used.
pub const TUNNEL_DOMAIN: &str = "trycloudflare.com";
/// Where Geng-fi's own relay answers (`relay/` in the repository), which rooms
/// use first; `None` in a build without one.
pub const RELAY_DOMAIN: Option<&str> = Some("geng-fi-rooms.yupbash.workers.dev");
/// How the name of a room at the relay starts; 32 hex digits follow. Quick
/// tunnels are never named so.
pub const RELAYED: &str = "relay-";
/// Longest address Discord accepts for a button.
pub const MAX_BUTTON_URL: usize = 512;
/// Longest link read.
const MAX_LINK: usize = 1024;
/// Longest name of a host or a guest, in characters.
pub const MAX_NAME: usize = 32;
/// Length of a room key (128 random bits, lowercase hex).
pub const KEY_LEN: usize = 32;
/// Latest start accepted (a day).
const MAX_START_SECS: u32 = 86_400;

/// Where a shared room is, and the key that opens it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomInvite {
    /// Name of the room at the relay ([`RELAYED`]), or of the tunnel:
    /// `<tunnel>.trycloudflare.com`.
    pub tunnel: String,
    pub key: String,
}

impl RoomInvite {
    /// The invitation, when both parts are what they should be.
    pub fn new(tunnel: &str, key: &str) -> Option<RoomInvite> {
        let label = !tunnel.is_empty()
            && tunnel.len() <= 63
            && tunnel.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && !tunnel.starts_with('-')
            && !tunnel.ends_with('-')
            // Cloudflare's own service, never a room.
            && tunnel != "api";
        let hex = key.len() == KEY_LEN && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        (label && hex).then(|| RoomInvite { tunnel: tunnel.to_owned(), key: key.to_owned() })
    }

    /// Whether the room is at the relay, rather than behind a tunnel.
    pub fn relayed(&self) -> bool {
        let id = self.tunnel.strip_prefix(RELAYED);
        id.is_some_and(|id| id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
    }

    /// Host name of the tunnel to connect to (always below [`TUNNEL_DOMAIN`]).
    pub fn host(&self) -> String {
        format!("{}.{TUNNEL_DOMAIN}", self.tunnel)
    }

    fn parse(text: &str) -> Option<RoomInvite> {
        let (tunnel, key) = text.split_once('.')?;
        RoomInvite::new(tunnel, key)
    }
}

/// What a "Listen on Geng-fi" link leads to: a song, a room, or both.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListenLink {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_id: Option<VideoId>,
    #[serde(default)]
    pub start_secs: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<RoomInvite>,
    /// Name of the room's host. Written in the link by whoever made it: to be
    /// shown, never trusted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_name: Option<String>,
}

impl ListenLink {
    /// A link to a song; `None` when it isn't on YouTube (a local file).
    pub fn song(video_id: &str) -> Option<ListenLink> {
        is_video_id(video_id).then(|| ListenLink { video_id: Some(VideoId::new(video_id)), ..Default::default() })
    }

    /// The same link, leading to a room too.
    pub fn with_room(mut self, room: RoomInvite, host_name: &str) -> ListenLink {
        self.room = Some(room);
        self.host_name = Some(clean_name(host_name)).filter(|n| !n.is_empty());
        self
    }

    /// Reads a link in either spelling; `None` for anything else, for an unknown
    /// or repeated value, and for a link that leads nowhere.
    pub fn parse(text: &str) -> Option<ListenLink> {
        let text = text.trim();
        if text.len() > MAX_LINK || !text.is_ascii() || text.bytes().any(|b| b.is_ascii_control() || b == b' ') {
            return None;
        }
        let mut link = ListenLink::default();
        let mut seen = Vec::new();
        for pair in fields(text)?.split('&').filter(|p| !p.is_empty()) {
            let (name, value) = pair.split_once('=')?;
            if seen.contains(&name) {
                return None;
            }
            seen.push(name);
            match name {
                "v" => link.video_id = Some(VideoId::new(is_video_id(value).then_some(value)?)),
                "t" => {
                    let digits = !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit());
                    link.start_secs = digits.then(|| value.parse().ok()).flatten().filter(|t| *t <= MAX_START_SECS)?;
                }
                "r" => link.room = Some(RoomInvite::parse(value)?),
                "n" => link.host_name = Some(clean_name(&percent_decode(value)?)).filter(|n| !n.is_empty()),
                // From a newer version: nothing this one could use.
                _ => {}
            }
        }
        if link.room.is_none() {
            link.host_name = None;
        }
        (link.video_id.is_some() || link.room.is_some()).then_some(link)
    }

    /// The page of the website that opens this link, for Discord and messages.
    pub fn web_url(&self) -> String {
        let url = |host| format!("{}listen/#{}", crate::WEBSITE_URL, self.fields(host));
        let full = url(true);
        // A long name in another alphabet: the link matters more than the name.
        if full.len() <= MAX_BUTTON_URL { full } else { url(false) }
    }

    /// The link the installed app opens.
    pub fn app_url(&self) -> String {
        format!("{SCHEME}://listen?{}", self.fields(true))
    }

    fn fields(&self, with_host: bool) -> String {
        let mut out = Vec::new();
        if let Some(v) = &self.video_id {
            out.push(format!("v={v}"));
        }
        if self.start_secs > 0 {
            out.push(format!("t={}", self.start_secs));
        }
        if let Some(r) = &self.room {
            out.push(format!("r={}.{}", r.tunnel, r.key));
            if let Some(n) = self.host_name.as_ref().filter(|_| with_host) {
                out.push(format!("n={}", percent_encode(n)));
            }
        }
        out.join("&")
    }
}

/// The part of a link that holds the fields, when it is one of ours.
fn fields(text: &str) -> Option<&str> {
    let starts = |prefix: &str| {
        let head = text.get(..prefix.len())?;
        head.eq_ignore_ascii_case(prefix).then(|| &text[prefix.len()..])
    };
    if let Some(rest) = starts("gengfi:") {
        // gengfi://listen?…, gengfi://listen/?… (added by some browsers), gengfi:listen?…
        let rest = rest.strip_prefix("//").unwrap_or(rest);
        let rest = rest.get(..6).filter(|h| h.eq_ignore_ascii_case("listen")).map(|_| &rest[6..])?;
        return rest.strip_prefix('/').unwrap_or(rest).strip_prefix('?');
    }
    let rest = starts(crate::WEBSITE_URL)?;
    rest.strip_prefix("listen/").or_else(|| rest.strip_prefix("listen"))?.strip_prefix('#')
}

/// Whether `id` can be a YouTube video id.
pub fn is_video_id(id: &str) -> bool {
    id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// A name written by someone else, safe to show on one line: no control
/// character, nothing invisible or that turns the text around.
pub fn clean_name(name: &str) -> String {
    clean_text(name, MAX_NAME)
}

/// Same as [`clean_name`], up to `max` characters.
pub fn clean_text(text: &str, max: usize) -> String {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}' | '\u{E0000}'..='\u{E007F}')
    };
    let kept: String = text.chars().filter(|c| !hidden(*c)).take(max).collect();
    kept.trim().to_owned()
}

fn percent_encode(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn percent_decode(text: &str) -> Option<String> {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        if b != b'%' {
            out.push(b);
            continue;
        }
        let digit = |b: Option<u8>| char::from(b?).to_digit(16);
        out.push((digit(bytes.next())? * 16 + digit(bytes.next())?) as u8);
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "00112233445566778899aabbccddeeff";

    fn room() -> RoomInvite {
        RoomInvite::new("four-random-words-here", KEY).unwrap()
    }

    #[test]
    fn links_are_read_back_in_both_spellings() {
        let song = ListenLink::song("dQw4w9WgXcQ").unwrap();
        assert_eq!(song.web_url(), "https://yupbash.github.io/geng-fi/listen/#v=dQw4w9WgXcQ");
        assert_eq!(song.app_url(), "gengfi://listen?v=dQw4w9WgXcQ");
        let along = ListenLink { start_secs: 42, ..song.clone() }.with_room(room(), "Zoé & Ben #1");
        assert_eq!(
            along.app_url(),
            format!("gengfi://listen?v=dQw4w9WgXcQ&t=42&r=four-random-words-here.{KEY}&n=Zo%C3%A9%20%26%20Ben%20%231")
        );
        let invite = ListenLink::default().with_room(room(), "");
        for link in [song, along, invite] {
            assert_eq!(ListenLink::parse(&link.web_url()), Some(link.clone()));
            assert_eq!(ListenLink::parse(&link.app_url()), Some(link.clone()));
        }
        // As browsers and systems may rewrite it.
        for text in ["GENGFI://listen/?v=dQw4w9WgXcQ", " gengfi:listen?v=dQw4w9WgXcQ&new=1\n"] {
            assert_eq!(ListenLink::parse(text), ListenLink::song("dQw4w9WgXcQ"), "{text}");
        }
    }

    #[test]
    fn hostile_links_are_refused() {
        let r = format!("four-words.{KEY}");
        for bad in [
            String::new(),
            "gengfi://listen".into(),
            "gengfi://listen?".into(),
            "gengfi://listen?t=3".into(),
            "gengfi://shutdown?v=dQw4w9WgXcQ".into(),
            "gengfi://listening?v=dQw4w9WgXcQ".into(),
            "https://evil.example/geng-fi/listen/#v=dQw4w9WgXcQ".into(),
            "http://yupbash.github.io/geng-fi/listen/#v=dQw4w9WgXcQ".into(),
            "https://yupbash.github.io/geng-fi/listen/?v=dQw4w9WgXcQ".into(),
            // Not a video id: too short, a path, a file of this PC, a repeated value.
            "gengfi://listen?v=short".into(),
            "gengfi://listen?v=../../../etc".into(),
            "gengfi://listen?v=local:12345".into(),
            "gengfi://listen?v=dQw4w9WgXc%51".into(),
            "gengfi://listen?v=dQw4w9WgXcQ&v=dQw4w9WgXcQ".into(),
            "gengfi://listen?v=dQw4w9WgXcQ&t=-1".into(),
            "gengfi://listen?v=dQw4w9WgXcQ&t=+1".into(),
            "gengfi://listen?v=dQw4w9WgXcQ&t=99999999999999".into(),
            "gengfi://listen?v=dQw4w9WgXcQ\" --service".into(),
            // Rooms only on Cloudflare's tunnels: no address, port, path or other domain.
            format!("gengfi://listen?v=dQw4w9WgXcQ&r=127.0.0.1.{KEY}"),
            format!("gengfi://listen?v=dQw4w9WgXcQ&r=evil.example.{KEY}"),
            format!("gengfi://listen?v=dQw4w9WgXcQ&r=a@evil.{KEY}"),
            format!("gengfi://listen?v=dQw4w9WgXcQ&r=evil/x.{KEY}"),
            format!("gengfi://listen?v=dQw4w9WgXcQ&r=evil:80.{KEY}"),
            format!("gengfi://listen?v=dQw4w9WgXcQ&r=EVIL.{KEY}"),
            format!("gengfi://listen?v=dQw4w9WgXcQ&r=-evil.{KEY}"),
            format!("gengfi://listen?v=dQw4w9WgXcQ&r=api.{KEY}"),
            format!("gengfi://listen?v=dQw4w9WgXcQ&r=.{KEY}"),
            "gengfi://listen?v=dQw4w9WgXcQ&r=four-words".into(),
            "gengfi://listen?v=dQw4w9WgXcQ&r=four-words.short".into(),
            format!("gengfi://listen?r={r}&n=%FF"),
            format!("gengfi://listen?r={r}&n=%4"),
            format!("gengfi://listen?r={r}&n={}", "a".repeat(2000)),
            format!("gengfi://listen?r={r}&n=é"),
        ] {
            assert_eq!(ListenLink::parse(&bad), None, "{bad}");
        }
    }

    #[test]
    fn rooms_at_the_relay_are_told_from_tunnels() {
        let relayed = |name: &str| RoomInvite::new(name, KEY).unwrap().relayed();
        assert!(relayed(&format!("{RELAYED}{KEY}")));
        assert!(!relayed("four-random-words-here") && !relayed("relay-race-words-here"));
        assert!(!relayed(&format!("{RELAYED}{KEY}0")));
    }

    #[test]
    fn names_are_cleaned() {
        let link = ListenLink::parse(&format!("gengfi://listen?r=four-words.{KEY}&n=%E2%80%AEneB%0A%00%20")).unwrap();
        assert_eq!(link.host_name.as_deref(), Some("neB"));
        assert_eq!(clean_name(&"x".repeat(100)).len(), MAX_NAME);
        // Without a room nobody hosts anything.
        assert_eq!(ListenLink::parse("gengfi://listen?v=dQw4w9WgXcQ&n=Ben"), ListenLink::song("dQw4w9WgXcQ"));
        assert_eq!(ListenLink::song("local:abcde"), None);
    }

    #[test]
    fn a_discord_button_always_has_room_for_the_link() {
        let link = ListenLink::song("dQw4w9WgXcQ").unwrap();
        let longest = RoomInvite::new(&"a".repeat(63), KEY).unwrap();
        let named = link.clone().with_room(longest.clone(), &"🎧".repeat(MAX_NAME));
        assert!(named.web_url().len() <= MAX_BUTTON_URL);
        let back = ListenLink::parse(&named.web_url()).unwrap();
        assert_eq!((back.room, back.host_name), (Some(longest), None), "the name goes, not the room");
    }
}
