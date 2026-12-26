//! Managing playlists: what changes on the YouTube Music account (rename,
//! delete, create, add and remove songs), and what stays on this phone (pins
//! and custom covers, in `<home>/playlists.json`).

use gengfi_client::Client;
use gengfi_model::service::{CreatePlaylist, PlaylistItemRef};
use gengfi_model::{MediaItem, PlaylistId, PlaylistSummary, Result, Thumbnail, VideoId};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const MAX_PINNED: usize = 20;
/// Longest name YouTube Music takes.
pub const MAX_TITLE: usize = 150;
/// Prefix of a thumbnail address that is a file of this phone.
const LOCAL_PREFIX: &str = "local:";
const FILE: &str = "playlists.json";
const COVERS: &str = "playlist-covers";
/// Between the picture picker (`MainActivity.pickCover`) and the app: whom the
/// picture is for, the picture, then what came of it.
const PICK_FOR: &str = "cover-for.txt";
const PICKED: &str = "cover-picked.jpg";
const PICK_DONE: &str = "cover-done.txt";

/// A playlist a menu is about.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub id: PlaylistId,
    pub title: String,
    pub thumbnails: Vec<Thumbnail>,
}

impl From<&PlaylistSummary> for Target {
    fn from(p: &PlaylistSummary) -> Self {
        Self { id: p.id.clone(), title: p.title.clone(), thumbnails: p.thumbnails.clone() }
    }
}

/// What was done to a playlist of the account.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    Renamed(String),
    Deleted(String),
    Created(String),
    Added(String),
    Removed(PlaylistItemRef),
}

/// What is kept in the file.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    pinned: Vec<PlaylistSummary>,
    /// Playlist id -> file name in the covers' folder.
    covers: HashMap<String, String>,
}

/// The pins and the custom covers.
#[derive(Debug, Default)]
pub struct Mine {
    home: PathBuf,
    kept: Kept,
    /// The custom covers, as thumbnails to draw.
    covers: HashMap<String, Vec<Thumbnail>>,
}

/// YouTube Music gives a playlist's id with or without its "VL" prefix.
fn bare(id: &PlaylistId) -> &str {
    id.as_str().strip_prefix("VL").unwrap_or(id.as_str())
}

pub fn same(a: &PlaylistId, b: &PlaylistId) -> bool {
    bare(a) == bare(b)
}

impl Mine {
    pub fn load(home: &Path) -> Self {
        let kept = std::fs::read_to_string(home.join(FILE)).ok().and_then(|t| serde_json::from_str(&t).ok());
        let mut mine = Self { home: home.to_owned(), kept: kept.unwrap_or_default(), covers: HashMap::new() };
        mine.index_covers();
        mine
    }

    fn save(&self) {
        let Ok(text) = serde_json::to_string_pretty(&self.kept) else { return };
        // Whole or not at all: a cut write would lose every pin.
        let part = self.home.join(format!("{FILE}.part"));
        let written = std::fs::write(&part, text).and_then(|()| std::fs::rename(&part, self.home.join(FILE)));
        if let Err(e) = written {
            tracing::warn!("cannot save the pinned playlists: {e}");
        }
    }

    fn index_covers(&mut self) {
        let dir = self.home.join(COVERS);
        let thumb = |name: &String| {
            let url = format!("{LOCAL_PREFIX}{}", dir.join(name).display());
            vec![Thumbnail { url, width: 0, height: 0 }]
        };
        self.covers = self.kept.covers.iter().map(|(id, name)| (id.clone(), thumb(name))).collect();
    }

    pub fn pinned(&self) -> &[PlaylistSummary] {
        &self.kept.pinned
    }

    pub fn is_pinned(&self, id: &PlaylistId) -> bool {
        self.kept.pinned.iter().any(|p| same(&p.id, id))
    }

    /// Pins or unpins a playlist; false when there is no room left.
    pub fn toggle_pin(&mut self, target: &Target) -> bool {
        if self.is_pinned(&target.id) {
            self.kept.pinned.retain(|p| !same(&p.id, &target.id));
        } else if self.kept.pinned.len() >= MAX_PINNED {
            return false;
        } else {
            self.kept.pinned.push(PlaylistSummary {
                id: target.id.clone(),
                title: target.title.clone(),
                thumbnails: target.thumbnails.clone(),
                ..Default::default()
            });
        }
        self.save();
        true
    }

    /// A pinned playlist just seen may have a new name or picture.
    pub fn seen(&mut self, id: &PlaylistId, title: &str, thumbnails: &[Thumbnail]) {
        let Some(pin) = self.kept.pinned.iter_mut().find(|p| same(&p.id, id)) else { return };
        if title.is_empty() || (pin.title == title && pin.thumbnails == thumbnails) {
            return;
        }
        pin.title = title.to_owned();
        if !thumbnails.is_empty() {
            pin.thumbnails = thumbnails.to_vec();
        }
        self.save();
    }

    pub fn renamed(&mut self, id: &PlaylistId, title: &str) {
        self.seen(id, title, &[]);
    }

    pub fn deleted(&mut self, id: &PlaylistId) {
        self.kept.pinned.retain(|p| !same(&p.id, id));
        self.drop_cover(id);
        self.save();
    }

    /// The user's own cover of a playlist.
    pub fn cover(&self, id: &PlaylistId) -> Option<&[Thumbnail]> {
        self.covers.get(bare(id)).map(Vec::as_slice)
    }

    /// The picture to show for `item`: the user's own cover first.
    pub fn thumbnails<'a>(&'a self, item: &'a MediaItem) -> &'a [Thumbnail] {
        let own = if let MediaItem::Playlist(p) = item { self.cover(&p.id) } else { None };
        own.unwrap_or_else(|| item.thumbnails())
    }

    /// Back to the cover of YouTube Music.
    pub fn clear_cover(&mut self, id: &PlaylistId) {
        self.drop_cover(id);
        self.save();
    }

    fn drop_cover(&mut self, id: &PlaylistId) {
        if let Some(name) = self.kept.covers.remove(bare(id)) {
            let _ = std::fs::remove_file(self.home.join(COVERS).join(name));
        }
        self.index_covers();
    }

    /// Makes the picture `file` the cover of a playlist (moves it).
    fn set_cover(&mut self, id: &PlaylistId, file: &Path) -> std::io::Result<()> {
        let dir = self.home.join(COVERS);
        std::fs::create_dir_all(&dir)?;
        // A new name each time: the pictures already loaded go by it.
        let safe: String = bare(id).chars().filter(|c| c.is_ascii_alphanumeric() || "-_".contains(*c)).collect();
        let name = format!("{safe}-{}.jpg", gengfi_model::time::now_ms());
        std::fs::rename(file, dir.join(&name))?;
        self.drop_cover(id);
        self.kept.covers.insert(bare(id).to_owned(), name);
        self.index_covers();
        self.save();
        Ok(())
    }

    /// Before Android's picture picker opens for a playlist. Kept in a file:
    /// Android may close the app while the picker is in front of it.
    pub fn pick_for(files: &Path, id: &PlaylistId) -> std::io::Result<()> {
        for left in [PICKED, PICK_DONE] {
            let _ = std::fs::remove_file(files.join(left));
        }
        std::fs::write(files.join(PICK_FOR), id.as_str())
    }

    /// What came out of the picker, once: a cover set, or a failure (nothing
    /// when the user gave up).
    pub fn picked(&mut self, files: &Path) -> Option<Picked> {
        let done = std::fs::read_to_string(files.join(PICK_DONE)).ok()?;
        let id = std::fs::read_to_string(files.join(PICK_FOR)).ok();
        let picture = files.join(PICKED);
        let result = match (done.trim(), id) {
            ("ok", Some(id)) => match self.set_cover(&PlaylistId::new(id.trim()), &picture) {
                Ok(()) => Picked::Set,
                Err(e) => {
                    tracing::warn!("cannot keep the cover: {e}");
                    Picked::Failed
                }
            },
            ("cancelled", _) | (_, None) => Picked::Cancelled,
            _ => Picked::Failed,
        };
        for left in [PICK_DONE, PICK_FOR, PICKED] {
            let _ = std::fs::remove_file(files.join(left));
        }
        Some(result)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picked {
    Set,
    Cancelled,
    Failed,
}

/// The file of a thumbnail that is on this phone.
pub fn local_file(url: &str) -> Option<&Path> {
    url.strip_prefix(LOCAL_PREFIX).map(Path::new)
}

pub fn create(c: &Client, title: &str, song: Option<VideoId>) -> Result<PlaylistId> {
    c.create_playlist(&CreatePlaylist {
        title: title.to_owned(),
        video_ids: song.into_iter().collect(),
        ..Default::default()
    })
}

/// Takes a song out of a playlist. The entry it carries may be out of date (a
/// playlist changed elsewhere): once refused, the playlist is read again. A
/// song no longer in it counts as removed.
pub fn remove_song(c: &Client, playlist: &PlaylistId, item: &PlaylistItemRef) -> Result<()> {
    let Err(error) = c.remove_from_playlist(playlist, std::slice::from_ref(item)) else { return Ok(()) };
    let mut next: Option<String> = None;
    for _ in 0..50 {
        let Ok(page) = c.playlist(playlist, next.as_deref()) else { return Err(error) };
        let fresh = page.tracks.iter().find(|t| t.video_id == item.video_id).and_then(|t| t.set_video_id.clone());
        if let Some(set_video_id) = fresh {
            if set_video_id == item.set_video_id {
                return Err(error);
            }
            let fresh = PlaylistItemRef { video_id: item.video_id.clone(), set_video_id };
            return c.remove_from_playlist(playlist, std::slice::from_ref(&fresh));
        }
        next = page.continuation;
        if next.is_none() {
            return Ok(());
        }
    }
    Err(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("geng-fi-playlists-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn target(id: &str) -> Target {
        Target { id: id.into(), title: format!("Mix {id}"), thumbnails: Vec::new() }
    }

    #[test]
    fn pins_survive_a_restart_and_have_a_limit() {
        let home = home("pins");
        let mut mine = Mine::load(&home);
        assert!((0..MAX_PINNED).all(|i| mine.toggle_pin(&target(&format!("PL{i}")))));
        assert!(!mine.toggle_pin(&target("more")), "full");
        assert!(mine.toggle_pin(&target("VLPL3")), "the same one, with its prefix: unpinned");
        mine.renamed(&"PL4".into(), "Gym");
        mine.deleted(&"PL5".into());
        let again = Mine::load(&home);
        assert_eq!(again.pinned().len(), MAX_PINNED - 2);
        assert!(!again.is_pinned(&"PL3".into()) && !again.is_pinned(&"PL5".into()));
        assert!(again.pinned().iter().any(|p| p.title == "Gym"));
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn a_picked_picture_becomes_the_cover_even_after_a_restart() {
        let home = home("covers");
        let id: PlaylistId = "PL1".into();
        let mut mine = Mine::load(&home);
        assert_eq!(mine.picked(&home), None, "nothing picked yet");
        let mut files = Vec::new();
        for picture in [b"one", b"two"] {
            Mine::pick_for(&home, &id).unwrap();
            std::fs::write(home.join(PICKED), picture).unwrap();
            std::fs::write(home.join(PICK_DONE), "ok").unwrap();
            // Android closed the app meanwhile.
            mine = Mine::load(&home);
            assert_eq!(mine.picked(&home), Some(Picked::Set));
            assert_eq!(mine.picked(&home), None, "once");
            let file = local_file(&mine.cover(&id).unwrap()[0].url).unwrap().to_owned();
            assert_eq!(std::fs::read(&file).unwrap(), picture);
            files.push(file);
            std::thread::sleep(std::time::Duration::from_millis(3));
        }
        assert!(!files[0].exists(), "the cover before is gone");
        mine.clear_cover(&id);
        assert!(!files[1].exists() && Mine::load(&home).cover(&id).is_none());
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn giving_up_on_a_picture_changes_nothing() {
        let home = home("cancel");
        let mut mine = Mine::load(&home);
        Mine::pick_for(&home, &"PL1".into()).unwrap();
        std::fs::write(home.join(PICK_DONE), "cancelled").unwrap();
        assert_eq!(mine.picked(&home), Some(Picked::Cancelled));
        Mine::pick_for(&home, &"PL1".into()).unwrap();
        std::fs::write(home.join(PICK_DONE), "failed").unwrap();
        assert_eq!(mine.picked(&home), Some(Picked::Failed));
        assert!(mine.cover(&"PL1".into()).is_none());
        let _ = std::fs::remove_dir_all(home);
    }
}
