//! Strongly typed identifiers. They are thin `String` wrappers serialized
//! transparently, so `VideoId("abc")` is just `"abc"` on the wire.

use serde::{Deserialize, Serialize};
use std::fmt;

macro_rules! id_type {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub String);

        impl $name {
            pub fn new(id: impl Into<String>) -> Self {
                Self(id.into())
            }
            pub fn as_str(&self) -> &str {
                &self.0
            }
            pub fn is_empty(&self) -> bool {
                self.0.is_empty()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl From<&str> for $name {
            fn from(s: &str) -> Self {
                Self(s.to_owned())
            }
        }

        impl From<String> for $name {
            fn from(s: String) -> Self {
                Self(s)
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }
    };
}

id_type!(
    /// YouTube video id (11 characters), e.g. `dQw4w9WgXcQ`.
    VideoId
);
id_type!(
    /// Playlist id WITHOUT the `VL` browse prefix, e.g. `PL…`, `OLAK5uy_…` (album
    /// audio playlist), `RDAMVM…` (radio), `LM` (liked music).
    PlaylistId
);
id_type!(
    /// Album browse id, e.g. `MPREb_…`.
    AlbumId
);
id_type!(
    /// Artist channel / browse id, e.g. `UC…`.
    ArtistId
);

impl PlaylistId {
    /// The special "Liked music" playlist of the signed-in account.
    pub const LIKED_MUSIC: &'static str = "LM";

    /// Browse id for this playlist (`VL` + id), as used by the `browse` endpoint.
    pub fn browse_id(&self) -> String {
        if self.0.starts_with("VL") { self.0.clone() } else { format!("VL{}", self.0) }
    }

    /// Accepts either a raw playlist id or a `VL`-prefixed browse id.
    pub fn from_browse_id(id: &str) -> Self {
        Self(id.strip_prefix("VL").unwrap_or(id).to_owned())
    }

    pub fn liked_music() -> Self {
        Self(Self::LIKED_MUSIC.to_owned())
    }
}

impl VideoId {
    /// Prefix of the ids of the user's own music files.
    pub const LOCAL_PREFIX: &'static str = "local:";

    /// `true` for a music file of the user's (not on YouTube Music).
    pub fn is_local(&self) -> bool {
        self.0.starts_with(Self::LOCAL_PREFIX)
    }

    /// Cheap structural validation (11 chars of `[A-Za-z0-9_-]`).
    pub fn looks_valid(&self) -> bool {
        self.0.len() == 11 && self.0.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    }

    /// Extracts a video id from a bare id or a YouTube / YouTube Music URL
    /// (`watch?v=`, `youtu.be/`, `/shorts/`, `/embed/`).
    pub fn parse_any(input: &str) -> Option<Self> {
        let s = input.trim();
        let candidate = if let Some(pos) = s.find("v=") {
            &s[pos + 2..]
        } else if let Some(pos) = s.find("youtu.be/") {
            &s[pos + 9..]
        } else if let Some(pos) = s.find("/shorts/") {
            &s[pos + 8..]
        } else if let Some(pos) = s.find("/embed/") {
            &s[pos + 7..]
        } else {
            s
        };
        let id: String =
            candidate.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
        let id = VideoId(id);
        id.looks_valid().then_some(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlist_browse_id_roundtrip() {
        let p = PlaylistId::new("PL123");
        assert_eq!(p.browse_id(), "VLPL123");
        assert_eq!(PlaylistId::from_browse_id("VLPL123"), p);
        assert_eq!(PlaylistId::from_browse_id("PL123"), p);
    }

    #[test]
    fn video_id_parsing() {
        let expect = Some(VideoId::new("dQw4w9WgXcQ"));
        assert_eq!(VideoId::parse_any("dQw4w9WgXcQ"), expect);
        assert_eq!(VideoId::parse_any("https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=3"), expect);
        assert_eq!(VideoId::parse_any("https://music.youtube.com/watch?v=dQw4w9WgXcQ&list=RD"), expect);
        assert_eq!(VideoId::parse_any("https://youtu.be/dQw4w9WgXcQ?si=x"), expect);
        assert_eq!(VideoId::parse_any("not an id"), None);
    }

    #[test]
    fn ids_serialize_transparently() {
        let v = VideoId::new("abc");
        assert_eq!(serde_json::to_string(&v).unwrap(), "\"abc\"");
    }
}
