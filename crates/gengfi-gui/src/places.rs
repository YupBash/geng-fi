//! Places: the albums, playlists and artists kept at hand. The last ones
//! played show on Home, the pinned ones in the sidebar. Kept in `gui.toml`,
//! on this computer only.

use crate::i18n::tr;
use crate::nav::Route;
use crate::prefs::GuiPrefs;
use crate::widgets::card::CardTarget;
use gengfi_model::{Command, OriginKind, PlayerSnapshot, Thumbnail};
use serde::{Deserialize, Serialize};

/// Places remembered as played lately.
pub const MAX_RECENT: usize = 12;
pub const MAX_PINNED: usize = 20;
/// Longest text kept: `gui.toml` stays small.
const MAX_TEXT: usize = 600;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaceKind {
    Album,
    Playlist,
    Artist,
}

/// An album, playlist or artist to come back to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub kind: PlaceKind,
    pub id: String,
    pub title: String,
    /// Address of its picture (may be empty).
    #[serde(default)]
    pub image: String,
}

impl Place {
    /// `None` without an id or a name: nothing to come back to.
    pub fn new(kind: PlaceKind, id: &str, title: &str, thumbnails: &[Thumbnail]) -> Option<Self> {
        let image = thumbnails.iter().max_by_key(|t| t.width).map(|t| t.url.clone()).unwrap_or_default();
        let title = title.trim();
        (!id.is_empty() && !title.is_empty() && id.len() <= MAX_TEXT).then(|| Self {
            kind,
            id: id.to_owned(),
            title: title.chars().take(120).collect(),
            image: if image.len() <= MAX_TEXT { image } else { String::new() },
        })
    }

    /// The place a card stands for (`None` for a song).
    pub fn of_card(target: CardTarget<'_>, title: &str, thumbnails: &[Thumbnail]) -> Option<Self> {
        let (kind, id) = match target {
            CardTarget::Album(id) => (PlaceKind::Album, id.as_str()),
            CardTarget::Playlist(id) => (PlaceKind::Playlist, id.as_str()),
            CardTarget::Artist(id) => (PlaceKind::Artist, id.as_str()),
            CardTarget::Track(_) => return None,
        };
        Self::new(kind, id, title, thumbnails)
    }

    pub fn same(&self, other: &Place) -> bool {
        self.is(other.kind, &other.id)
    }

    pub fn is(&self, kind: PlaceKind, id: &str) -> bool {
        self.kind == kind && self.id == id
    }

    pub fn route(&self) -> Route {
        match self.kind {
            PlaceKind::Album => Route::Album(self.id.as_str().into()),
            PlaceKind::Playlist => Route::Playlist(self.id.as_str().into()),
            PlaceKind::Artist => Route::Artist(self.id.as_str().into()),
        }
    }

    pub fn play(&self, shuffle: bool) -> Command {
        let id = self.id.as_str();
        match self.kind {
            PlaceKind::Album => Command::PlayAlbum { album_id: id.into(), start_index: 0, shuffle },
            PlaceKind::Playlist => Command::PlayPlaylist { playlist_id: id.into(), start_index: 0, shuffle },
            PlaceKind::Artist => Command::PlayArtist { artist_id: id.into(), shuffle },
        }
    }

    pub fn kind_label(&self) -> &'static str {
        match self.kind {
            PlaceKind::Album => tr("Album"),
            PlaceKind::Playlist => tr("Playlist"),
            PlaceKind::Artist => tr("Artist"),
        }
    }

    /// Its picture: the user's own cover of a playlist first.
    pub fn thumbnails(&self, prefs: &GuiPrefs) -> Vec<Thumbnail> {
        if self.kind == PlaceKind::Playlist
            && let Some(path) = prefs.playlist_images.get(&self.id)
        {
            return crate::views::playlist_edit::local_thumbnails(path);
        }
        if self.image.is_empty() {
            return Vec::new();
        }
        vec![Thumbnail { url: self.image.clone(), width: 544, height: 544 }]
    }

    /// The song playing comes from here.
    pub fn is_playing_from(&self, snapshot: &PlayerSnapshot) -> bool {
        let origin = snapshot.current.as_ref().and_then(|item| item.origin.as_ref());
        origin.is_some_and(|o| {
            let kind = match o.kind {
                OriginKind::Album => PlaceKind::Album,
                OriginKind::Playlist => PlaceKind::Playlist,
                OriginKind::Artist => PlaceKind::Artist,
                _ => return false,
            };
            // Playlist ids come with or without their "VL" prefix.
            let id = o.id.as_deref().unwrap_or_default();
            self.is(kind, id) || (kind == PlaceKind::Playlist && id.strip_prefix("VL") == Some(&self.id))
        })
    }
}

/// What a play command starts, as (kind, id).
pub fn started(command: &Command) -> Option<(PlaceKind, &str)> {
    match command {
        Command::PlayAlbum { album_id, .. } => Some((PlaceKind::Album, album_id.as_str())),
        Command::PlayPlaylist { playlist_id, .. } => Some((PlaceKind::Playlist, playlist_id.as_str())),
        Command::PlayArtist { artist_id, .. } => Some((PlaceKind::Artist, artist_id.as_str())),
        _ => None,
    }
}

/// Puts `place` first of the recent ones, and refreshes its pin (a playlist
/// may have a new name or picture).
pub fn remember(prefs: &mut GuiPrefs, mut place: Place) {
    let known = prefs.pinned.iter().chain(&prefs.recent_places).find(|p| p.same(&place));
    if place.image.is_empty()
        && let Some(known) = known
    {
        place.image = known.image.clone();
    }
    if let Some(pin) = prefs.pinned.iter_mut().find(|p| p.same(&place)) {
        *pin = place.clone();
    }
    prefs.recent_places.retain(|p| !p.same(&place));
    prefs.recent_places.insert(0, place);
    prefs.recent_places.truncate(MAX_RECENT);
}

/// Pins or unpins `place`. `false` when the list is full.
pub fn set_pinned(prefs: &mut GuiPrefs, place: Place, pinned: bool) -> bool {
    let was = prefs.pinned.iter().any(|p| p.same(&place));
    match (was, pinned) {
        (true, false) => prefs.pinned.retain(|p| !p.same(&place)),
        (false, true) if prefs.pinned.len() >= MAX_PINNED => return false,
        (false, true) => prefs.pinned.push(place),
        _ => {}
    }
    true
}

/// Playlist `id` got the name `title`, or is gone (`None`).
pub fn playlist_edited(prefs: &mut GuiPrefs, id: &str, title: Option<&str>) {
    for list in [&mut prefs.recent_places, &mut prefs.pinned] {
        match title {
            Some(title) => {
                list.iter_mut().filter(|p| p.is(PlaceKind::Playlist, id)).for_each(|p| p.title = title.to_owned())
            }
            None => list.retain(|p| !p.is(PlaceKind::Playlist, id)),
        }
    }
}

/// "Good evening", by the `hour` of the day.
pub fn greeting(hour: u8) -> &'static str {
    match hour {
        5..12 => tr("Good morning"),
        12..18 => tr("Good afternoon"),
        _ => tr("Good evening"),
    }
}

/// The hour on the user's clock (0 to 23).
pub fn local_hour(now_ms: u64) -> u8 {
    let minutes = (now_ms / 60_000) as i64 + i64::from(gengfi_win::utc_offset_minutes());
    (minutes.div_euclid(60).rem_euclid(24)) as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_model::{QueueItem, QueueOrigin};

    fn playlist(id: &str) -> Place {
        Place::new(PlaceKind::Playlist, id, &format!("Mix {id}"), &[]).unwrap()
    }

    #[test]
    fn the_last_played_comes_first_once() {
        let mut prefs = GuiPrefs::default();
        for i in 0..20 {
            remember(&mut prefs, playlist(&format!("PL{i}")));
        }
        assert_eq!(prefs.recent_places.len(), MAX_RECENT);
        remember(&mut prefs, playlist("PL15"));
        assert_eq!(prefs.recent_places.len(), MAX_RECENT);
        assert_eq!((prefs.recent_places[0].id.as_str(), prefs.recent_places[1].id.as_str()), ("PL15", "PL19"));
        // An album may have the id of a playlist: another place.
        remember(&mut prefs, Place { kind: PlaceKind::Album, ..playlist("PL15") });
        assert_eq!(prefs.recent_places.iter().filter(|p| p.id == "PL15").count(), 2);
    }

    #[test]
    fn playing_a_pin_refreshes_it_and_keeps_its_picture() {
        let mut prefs = GuiPrefs::default();
        assert!(set_pinned(&mut prefs, Place { image: "https://x/1".into(), ..playlist("A") }, true));
        assert!(set_pinned(&mut prefs, playlist("A"), true) && prefs.pinned.len() == 1, "pinned once");
        remember(&mut prefs, Place { title: "New name".into(), ..playlist("A") });
        assert_eq!((prefs.pinned[0].title.as_str(), prefs.pinned[0].image.as_str()), ("New name", "https://x/1"));
        assert!(set_pinned(&mut prefs, playlist("A"), false) && prefs.pinned.is_empty());
        assert_eq!(prefs.recent_places.len(), 1, "still a recent one");
    }

    #[test]
    fn pins_have_a_limit() {
        let mut prefs = GuiPrefs::default();
        assert!((0..MAX_PINNED).all(|i| set_pinned(&mut prefs, playlist(&format!("PL{i}")), true)));
        assert!(!set_pinned(&mut prefs, playlist("more"), true));
        assert_eq!(prefs.pinned.len(), MAX_PINNED);
    }

    #[test]
    fn renamed_and_deleted_playlists_follow() {
        let mut prefs = GuiPrefs::default();
        remember(&mut prefs, playlist("A"));
        set_pinned(&mut prefs, playlist("A"), true);
        set_pinned(&mut prefs, playlist("B"), true);
        playlist_edited(&mut prefs, "A", Some("Gym"));
        assert!(prefs.pinned[0].title == "Gym" && prefs.recent_places[0].title == "Gym");
        playlist_edited(&mut prefs, "A", None);
        assert!(prefs.recent_places.is_empty() && prefs.pinned.len() == 1);
    }

    #[test]
    fn nothing_without_a_name_or_an_id() {
        assert!(Place::new(PlaceKind::Album, "", "x", &[]).is_none());
        assert!(Place::new(PlaceKind::Album, "x", "  ", &[]).is_none());
    }

    #[test]
    fn knows_what_is_playing() {
        let origin = |kind, id: &str| {
            let origin = Some(QueueOrigin { kind, id: Some(id.into()), title: None });
            let current = Some(QueueItem { id: 1, track: crate::testing::song("v", "Song"), origin });
            PlayerSnapshot { current, ..Default::default() }
        };
        let place = playlist("PL1");
        assert!(place.is_playing_from(&origin(OriginKind::Playlist, "PL1")));
        assert!(place.is_playing_from(&origin(OriginKind::Playlist, "VLPL1")));
        assert!(!place.is_playing_from(&origin(OriginKind::Album, "PL1")));
        assert!(!place.is_playing_from(&origin(OriginKind::Radio, "PL1")));
        assert!(!place.is_playing_from(&PlayerSnapshot::default()));
    }

    #[test]
    fn greets_by_the_hour() {
        assert_eq!([4, 5, 11, 12, 17, 18, 23].map(greeting), {
            let (m, a, e) = ("Good morning", "Good afternoon", "Good evening");
            [e, m, m, a, a, e, e]
        });
        assert!(local_hour(gengfi_model::time::now_ms()) < 24);
    }
}
