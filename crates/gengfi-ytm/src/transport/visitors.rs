//! What is known of the visitors YouTube took for robots: a visitor refused
//! once by the player is refused for every song afterwards, so it is dropped
//! for good, and new ones are asked for sparingly.

use gengfi_model::VideoId;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Most new visitors asked for within [`RENEWAL_WINDOW`].
const MAX_RENEWALS: usize = 6;
const RENEWAL_WINDOW: Duration = Duration::from_secs(60);
/// A song refused to a brand new visitor isn't asked for again for this long:
/// it would only cost more visitors.
const SONG_REFUSED_FOR: Duration = Duration::from_secs(5 * 60);
/// Burned visitors remembered (an answer still on its way may bring one back).
const MAX_BURNED: usize = 32;

/// Burned visitors, refused songs and recent renewals (in memory only).
#[derive(Debug, Default)]
pub struct Visitors {
    burned: VecDeque<String>,
    renewals: VecDeque<Instant>,
    songs: Vec<(VideoId, Instant)>,
}

impl Visitors {
    /// Never to be used again.
    pub fn burn(&mut self, visitor: &str) {
        if !self.is_burned(visitor) {
            self.burned.push_back(visitor.to_owned());
            if self.burned.len() > MAX_BURNED {
                self.burned.pop_front();
            }
        }
    }

    /// Whether the player refused this visitor.
    pub fn is_burned(&self, visitor: &str) -> bool {
        self.burned.iter().any(|b| b == visitor)
    }

    /// Counts one more renewal at `now`, or answers `false`: too many lately.
    pub fn may_renew(&mut self, now: Instant) -> bool {
        self.renewals.retain(|at| now.duration_since(*at) < RENEWAL_WINDOW);
        let may = self.renewals.len() < MAX_RENEWALS;
        if may {
            self.renewals.push_back(now);
        }
        may
    }

    /// `song` was refused to a brand new visitor.
    pub fn refuse_song(&mut self, song: &VideoId, now: Instant) {
        self.songs.retain(|(id, at)| id != song && now.duration_since(*at) < SONG_REFUSED_FOR);
        self.songs.push((song.clone(), now));
    }

    /// Whether `song` was refused to a brand new visitor lately.
    pub fn is_song_refused(&self, song: &VideoId, now: Instant) -> bool {
        self.songs.iter().any(|(id, at)| id == song && now.duration_since(*at) < SONG_REFUSED_FOR)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renewals_are_limited_per_minute() {
        let mut v = Visitors::default();
        let start = Instant::now();
        assert!((0..MAX_RENEWALS).all(|_| v.may_renew(start)));
        assert!(!v.may_renew(start + Duration::from_secs(59)));
        assert!(v.may_renew(start + RENEWAL_WINDOW));
    }

    #[test]
    fn a_refused_song_gets_another_chance_later() {
        let mut v = Visitors::default();
        let (song, start) = (VideoId::new("a"), Instant::now());
        v.refuse_song(&song, start);
        assert!(v.is_song_refused(&song, start));
        assert!(!v.is_song_refused(&VideoId::new("b"), start));
        assert!(!v.is_song_refused(&song, start + SONG_REFUSED_FOR));
    }

    #[test]
    fn burned_visitors_are_bounded() {
        let mut v = Visitors::default();
        (0..=MAX_BURNED).for_each(|i| v.burn(&i.to_string()));
        assert!(!v.is_burned("0") && v.is_burned("1") && v.is_burned(&MAX_BURNED.to_string()));
    }
}
