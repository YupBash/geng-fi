//! Long lists come page after page: the next one loads by itself as the end
//! gets near.

use crate::state::Loadable;
use gengfi_model::{GengfiError, Page, Playlist, Result, Track};

/// Where a list with more to come stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum More {
    /// The next page loads once the end of the list is near.
    #[default]
    Auto,
    Loading,
    /// The last page didn't come, or came empty: the next try waits for a click.
    Paused,
}

/// A list that grows page after page.
pub trait Paged {
    /// One more page, as the service answers it.
    type Next;
    /// What to ask the next page with (`None`: the list is complete).
    fn continuation(&self) -> Option<&str>;
    /// Adds the next page. Returns `false` if it brought nothing.
    fn append(&mut self, next: Self::Next) -> bool;
}

impl Paged for Playlist {
    type Next = Playlist;

    fn continuation(&self) -> Option<&str> {
        self.continuation.as_deref()
    }

    fn append(&mut self, next: Playlist) -> bool {
        let grew = !next.tracks.is_empty();
        self.tracks.extend(next.tracks);
        self.continuation = next.continuation;
        grew
    }
}

impl<T> Paged for Page<T> {
    type Next = Page<T>;

    fn continuation(&self) -> Option<&str> {
        self.continuation.as_deref()
    }

    fn append(&mut self, next: Page<T>) -> bool {
        let grew = !next.items.is_empty();
        self.items.extend(next.items);
        self.continuation = next.continuation;
        grew
    }
}

/// The songs of a playlist read page after page with `read`, until there are
/// `enough`. A page that doesn't come ends the list with what came before.
pub fn songs(enough: usize, mut read: impl FnMut(Option<&str>) -> Result<Playlist>) -> Result<Vec<Track>> {
    let mut list = read(None)?;
    while list.tracks.len() < enough {
        let Some(after) = list.continuation.take() else { break };
        let Ok(next) = read(Some(&after)) else { break };
        if !list.append(next) {
            break;
        }
    }
    list.tracks.truncate(enough);
    Ok(list.tracks)
}

impl More {
    /// Takes the answer to the request for the page after `token` into `list`
    /// (dropped if the list was loaded again since). Returns the error to
    /// show, if any.
    pub fn apply<L: Paged>(
        &mut self,
        list: &mut Loadable<L>,
        token: &str,
        answer: Result<L::Next>,
    ) -> Option<GengfiError> {
        let list = list.ready_mut().filter(|l| l.continuation() == Some(token))?;
        let (grew, error) = match answer {
            Ok(next) => (list.append(next), None),
            Err(e) => (false, Some(e)),
        };
        *self = if grew { More::Auto } else { More::Paused };
        error
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(items: &[u32], continuation: Option<&str>) -> Page<u32> {
        Page { items: items.to_vec(), continuation: continuation.map(str::to_owned) }
    }

    fn items(list: &Loadable<Page<u32>>) -> &[u32] {
        list.ready().map_or(&[], |p| &p.items)
    }

    #[test]
    fn pages_follow_one_another() {
        let mut list = Loadable::Ready(page(&[1, 2], Some("t1")));
        let mut more = More::Loading;
        assert_eq!(more.apply(&mut list, "t1", Ok(page(&[3], Some("t2")))), None);
        assert_eq!((items(&list), more), (&[1, 2, 3][..], More::Auto));
        assert_eq!(list.ready().and_then(Paged::continuation), Some("t2"));
        more = More::Loading;
        assert_eq!(more.apply(&mut list, "t2", Ok(page(&[4], None))), None);
        assert_eq!((items(&list), more), (&[1, 2, 3, 4][..], More::Auto));
        assert_eq!(list.ready().and_then(Paged::continuation), None, "the last page ends the list");
    }

    #[test]
    fn a_playlist_is_read_until_there_are_enough_songs() {
        let read = |pages: usize, enough: usize| {
            let mut asked = Vec::new();
            let found = songs(enough, |after| {
                asked.push(after.map(str::to_owned));
                let n = asked.len();
                Ok(Playlist {
                    tracks: vec![crate::testing::song(&format!("v{n}"), "Song"); 2],
                    continuation: (n < pages).then(|| format!("t{n}")),
                    ..Default::default()
                })
            });
            (found.unwrap().len(), asked)
        };
        assert_eq!(read(1, 5), (2, vec![None]));
        assert_eq!(read(3, 100), (6, vec![None, Some("t1".into()), Some("t2".into())]));
        assert_eq!(read(9, 4), (4, vec![None, Some("t1".into())]), "no more than needed");
    }

    #[test]
    fn a_missing_page_ends_a_playlist_with_what_came_before() {
        let page = |tracks: usize| Playlist {
            tracks: vec![crate::testing::song("v", "Song"); tracks],
            continuation: Some("more".into()),
            ..Default::default()
        };
        let lost = |after: Option<&str>| if after.is_some() { Err(GengfiError::network("cut")) } else { Ok(page(2)) };
        assert_eq!(songs(10, lost).unwrap().len(), 2);
        assert!(songs(10, |_| Err(GengfiError::network("cut"))).is_err(), "nothing came at all");
        let mut asked = 0;
        let empty = songs(10, |after| {
            asked += 1;
            Ok(page(if after.is_some() { 0 } else { 2 }))
        });
        assert_eq!((empty.unwrap().len(), asked), (2, 2), "an empty page is the last one");
    }

    #[test]
    fn an_answer_for_another_list_is_dropped() {
        // The page was reloaded while its second page was on the way.
        let mut list = Loadable::Ready(page(&[9], Some("new")));
        let mut more = More::Loading;
        assert_eq!(more.apply(&mut list, "old", Ok(page(&[3], None))), None);
        assert_eq!(more.apply(&mut list, "old", Err(GengfiError::network("late"))), None);
        assert_eq!((items(&list), more), (&[9][..], More::Loading), "still waiting for its own page");
        let mut list: Loadable<Page<u32>> = Loadable::Loading;
        assert_eq!(more.apply(&mut list, "old", Ok(page(&[3], None))), None);
        assert!(matches!(list, Loadable::Loading));
    }

    #[test]
    fn a_failed_page_can_be_asked_again() {
        let mut list = Loadable::Ready(page(&[1], Some("t1")));
        let mut more = More::Loading;
        let error = more.apply(&mut list, "t1", Err(GengfiError::network("down")));
        assert_eq!(error.map(|e| e.message).as_deref(), Some("down"));
        assert_eq!(more, More::Paused, "no endless retries");
        assert_eq!(list.ready().and_then(Paged::continuation), Some("t1"), "the rest is not lost");
    }

    #[test]
    fn an_empty_page_does_not_loop() {
        let mut list = Loadable::Ready(page(&[1], Some("t1")));
        let mut more = More::Loading;
        assert_eq!(more.apply(&mut list, "t1", Ok(page(&[], Some("t1")))), None);
        assert_eq!((items(&list), more), (&[1][..], More::Paused));
    }

    #[test]
    fn playlists_grow_too() {
        let songs = |n: usize| vec![gengfi_model::Track::default(); n];
        let first = Playlist { tracks: songs(2), continuation: Some("t1".into()), ..Default::default() };
        let mut list = Loadable::Ready(first);
        let mut more = More::Loading;
        more.apply(&mut list, "t1", Ok(Playlist { tracks: songs(1), ..Default::default() }));
        assert_eq!(list.ready().map(|p| (p.tracks.len(), p.continuation.clone())), Some((3, None)));
    }
}
