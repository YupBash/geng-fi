//! Links to YouTube and YouTube Music: shared to Geng-fi by another app, or
//! pasted in the search field. "Listen on Geng-fi" links open their song too.

use gengfi_model::listen::ListenLink;
use gengfi_model::{PlaylistId, VideoId};

#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    Song(VideoId),
    Playlist(PlaylistId),
    /// An invitation to a friend's room, with the song they were at.
    Room(Box<ListenLink>),
}

/// The first link in `text` (apps share a title with it).
pub fn find(text: &str) -> Option<Link> {
    if let Some(link) = text.split_whitespace().find_map(ListenLink::parse) {
        if link.room.is_some() {
            return Some(Link::Room(Box::new(link)));
        }
        return link.video_id.map(Link::Song);
    }
    text.split_whitespace().filter(|w| w.contains("youtube.com/") || w.contains("youtu.be/")).find_map(|word| {
        if let Some(id) = VideoId::parse_any(word) {
            return Some(Link::Song(id));
        }
        let (_, list) = word.split_once("list=")?;
        let id: String = list.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')).collect();
        (id.len() >= 2).then(|| Link::Playlist(PlaylistId::new(id)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_found_in_what_apps_share() {
        let song = Some(Link::Song("dQw4w9WgXcQ".into()));
        assert_eq!(find("https://music.youtube.com/watch?v=dQw4w9WgXcQ&si=abc"), song);
        assert_eq!(find("Listen to this: https://youtu.be/dQw4w9WgXcQ?si=x thanks"), song);
        assert_eq!(find("https://www.youtube.com/shorts/dQw4w9WgXcQ"), song);
        let playlist = Some(Link::Playlist("PL12_ab-3".into()));
        assert_eq!(find("https://music.youtube.com/playlist?list=PL12_ab-3&feature=share"), playlist);
        assert_eq!(find("gengfi://listen?v=dQw4w9WgXcQ&t=12"), song);
        assert_eq!(find("https://yupbash.github.io/geng-fi/listen/#v=dQw4w9WgXcQ"), song);
        let room = format!("https://yupbash.github.io/geng-fi/listen/#v=dQw4w9WgXcQ&r=a-b.{}&n=Ben", "0".repeat(32));
        let Some(Link::Room(link)) = find(&format!("Join me: {room}")) else { panic!("a room") };
        assert_eq!((link.host_name.as_deref(), link.video_id.is_some()), (Some("Ben"), true));
        for nothing in
            ["gengfi://listen?v=../x", "", "dQw4w9WgXcQ", "never gonna give", "https://example.com/watch?v=dQw4w9WgXcQ"]
        {
            assert_eq!(find(nothing), None, "{nothing}");
        }
    }
}
