//! The play queue: entries with stable ids, an original order, an optional
//! shuffled playback order and a current entry.
//!
//! All index-based operations ([`Queue::move_item`], [`QueueSnapshot::current_index`])
//! refer to the *playback order* (the shuffled order when shuffle is on).

use gengfi_model::{EnqueuePosition, LikeStatus, QueueItem, QueueOrigin, QueueSnapshot, RepeatMode, Track, VideoId};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// Shuffles keep two plays of the same song at least this many entries apart
/// (or half the queue, when shorter).
const REPEAT_GAP: usize = 15;

/// Direction of a queue step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Next,
    Previous,
}

/// Result of [`Queue::remove`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RemoveOutcome {
    /// The removed entry was the current one.
    pub was_current: bool,
    /// Current entry after the removal.
    pub current: Option<u64>,
}

/// Serializable queue content (used by session persistence).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct QueueState {
    /// Entries in original (unshuffled) order.
    pub items: Vec<QueueStateItem>,
    /// Shuffled playback order as indices into `items`, when shuffle is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shuffled: Option<Vec<usize>>,
    /// Index into `items` of the current entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<usize>,
}

/// One persisted queue entry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QueueStateItem {
    pub track: Track,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<QueueOrigin>,
    /// Added by hand: plays before the rest of the queue.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub added: bool,
}

/// The play queue.
pub struct Queue {
    items: HashMap<u64, QueueItem>,
    original: Vec<u64>,
    shuffled: Option<Vec<u64>>,
    current: Option<u64>,
    /// Entries added by hand; those right after the current one play first.
    added: HashSet<u64>,
    next_id: u64,
    version: u64,
    max_len: usize,
    rng: fastrand::Rng,
    /// Shuffles avoid the same artist twice in a row when possible.
    spread_artists: bool,
}

impl Queue {
    /// Empty queue holding at most `max_len` entries.
    pub fn new(max_len: usize) -> Self {
        Self::with_rng(max_len, fastrand::Rng::new())
    }

    /// Deterministic shuffling (tests).
    pub fn with_seed(max_len: usize, seed: u64) -> Self {
        Self::with_rng(max_len, fastrand::Rng::with_seed(seed))
    }

    fn with_rng(max_len: usize, rng: fastrand::Rng) -> Self {
        Self {
            items: HashMap::new(),
            original: Vec::new(),
            shuffled: None,
            current: None,
            added: HashSet::new(),
            next_id: 1,
            version: 0,
            max_len: max_len.max(1),
            rng,
            spread_artists: true,
        }
    }

    // ---- accessors -----------------------------------------------------------

    pub fn len(&self) -> usize {
        self.original.len()
    }

    pub fn is_empty(&self) -> bool {
        self.original.is_empty()
    }

    pub fn max_len(&self) -> usize {
        self.max_len
    }

    /// Incremented on every mutation.
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn shuffle(&self) -> bool {
        self.shuffled.is_some()
    }

    /// Entry ids in playback order.
    pub fn order(&self) -> &[u64] {
        self.shuffled.as_deref().unwrap_or(&self.original)
    }

    pub fn current_id(&self) -> Option<u64> {
        self.current
    }

    pub fn current(&self) -> Option<&QueueItem> {
        self.current.and_then(|id| self.items.get(&id))
    }

    /// Index of the current entry in playback order.
    pub fn current_index(&self) -> Option<usize> {
        self.current.and_then(|id| self.index_of(id))
    }

    pub fn get(&self, id: u64) -> Option<&QueueItem> {
        self.items.get(&id)
    }

    pub fn contains(&self, id: u64) -> bool {
        self.items.contains_key(&id)
    }

    /// Index of `id` in playback order.
    pub fn index_of(&self, id: u64) -> Option<usize> {
        self.order().iter().position(|&x| x == id)
    }

    /// Entry at `index` of the playback order.
    pub fn item_at(&self, index: usize) -> Option<&QueueItem> {
        self.order().get(index).and_then(|id| self.items.get(id))
    }

    /// Entries in playback order.
    pub fn iter(&self) -> impl Iterator<Item = &QueueItem> {
        self.order().iter().filter_map(|id| self.items.get(id))
    }

    /// The entries added by hand that come right after the current one.
    fn added_next(&self) -> &[u64] {
        let start = self.current_index().map_or(0, |i| i + 1);
        let rest = &self.order()[start..];
        &rest[..rest.iter().take_while(|id| self.added.contains(id)).count()]
    }

    /// Marks the `count` entries after the current one as added by hand.
    pub fn mark_added(&mut self, count: usize) {
        let start = self.current_index().map_or(0, |i| i + 1);
        let ids: Vec<u64> = self.order().iter().skip(start).take(count).copied().collect();
        self.added.extend(ids);
    }

    /// Video ids of the last `n` entries in playback order.
    pub fn recent_video_ids(&self, n: usize) -> Vec<VideoId> {
        let order = self.order();
        let start = order.len().saturating_sub(n);
        order[start..].iter().filter_map(|id| self.items.get(id)).map(|i| i.track.video_id.clone()).collect()
    }

    // ---- mutations -------------------------------------------------------------

    fn bump(&mut self) {
        self.version = self.version.wrapping_add(1);
    }

    fn make_item(&mut self, track: Track, origin: Option<QueueOrigin>) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.items.insert(id, QueueItem { id, track, origin });
        id
    }

    /// Replaces the whole queue and makes `tracks[start_index]` current (clamped).
    /// Shuffle mode is kept: the new start entry comes first in the new permutation.
    /// Returns the new current id (`None` for an empty list).
    pub fn replace(&mut self, tracks: Vec<Track>, origin: Option<QueueOrigin>, start_index: usize) -> Option<u64> {
        let shuffle = self.shuffle();
        self.items.clear();
        self.added.clear();
        self.original.clear();
        self.shuffled = None;
        self.current = None;
        for track in tracks.into_iter().take(self.max_len) {
            let id = self.make_item(track, origin.clone());
            self.original.push(id);
        }
        if !self.original.is_empty() {
            let idx = start_index.min(self.original.len() - 1);
            self.current = Some(self.original[idx]);
        }
        if shuffle {
            self.shuffled = Some(self.build_shuffle());
        }
        self.bump();
        self.current
    }

    /// Adds `tracks` right after the current entry, after the ones added by hand
    /// before, or at the end. Entries beyond
    /// `max_len` are ignored. Returns the ids of the added entries.
    pub fn enqueue(&mut self, tracks: Vec<Track>, origin: Option<QueueOrigin>, position: EnqueuePosition) -> Vec<u64> {
        let room = self.max_len.saturating_sub(self.len());
        let ids: Vec<u64> = tracks.into_iter().take(room).map(|t| self.make_item(t, origin.clone())).collect();
        if ids.is_empty() {
            return ids;
        }
        match position {
            EnqueuePosition::End => {
                self.original.extend_from_slice(&ids);
                if let Some(sh) = self.shuffled.as_mut() {
                    sh.extend_from_slice(&ids);
                }
            }
            EnqueuePosition::Added => {
                let after = self.added_next().last().copied().or(self.current);
                insert_after(&mut self.original, after, &ids);
                if let Some(sh) = self.shuffled.as_mut() {
                    insert_after(sh, after, &ids);
                }
                self.added.extend(&ids);
            }
            EnqueuePosition::Next => {
                // Songs added afterwards wait for this one, not for a whole playlist.
                if let [id] = ids[..] {
                    self.added.insert(id);
                }
                let cur = self.current;
                insert_after(&mut self.original, cur, &ids);
                if let Some(sh) = self.shuffled.as_mut() {
                    insert_after(sh, cur, &ids);
                }
            }
        }
        self.bump();
        ids
    }

    /// Removes an entry. When it was current, the following entry (playback
    /// order) becomes current, or none if it was the last one.
    pub fn remove(&mut self, id: u64) -> Option<RemoveOutcome> {
        self.items.remove(&id)?;
        self.added.remove(&id);
        let was_current = self.current == Some(id);
        if was_current {
            let order = self.order();
            let next = order.iter().position(|&x| x == id).and_then(|i| order.get(i + 1)).copied();
            self.current = next;
        }
        self.original.retain(|&x| x != id);
        if let Some(sh) = self.shuffled.as_mut() {
            sh.retain(|&x| x != id);
        }
        self.bump();
        Some(RemoveOutcome { was_current, current: self.current })
    }

    /// Moves an entry to `to_index` of the playback order (clamped to the end).
    pub fn move_item(&mut self, id: u64, to_index: usize) -> bool {
        let first = self.added_next().to_vec();
        let order = match self.shuffled.as_mut() {
            Some(sh) => sh,
            None => &mut self.original,
        };
        let Some(from) = order.iter().position(|&x| x == id) else {
            return false;
        };
        order.remove(from);
        let to = to_index.min(order.len());
        order.insert(to, id);
        // Put among those added by hand: one of them now.
        let next = order.get(to + 1).copied();
        if next.is_some_and(|n| n != id && first.contains(&n)) {
            self.added.insert(id);
        }
        self.bump();
        true
    }

    /// Clears the queue, optionally keeping only the current entry.
    pub fn clear(&mut self, keep_current: bool) {
        let kept = if keep_current { self.current.and_then(|id| self.items.remove(&id)) } else { None };
        self.items.clear();
        self.added.clear();
        self.original.clear();
        self.shuffled = self.shuffled.as_ref().map(|_| Vec::new());
        self.current = None;
        if let Some(item) = kept {
            let id = item.id;
            self.items.insert(id, item);
            self.original.push(id);
            if let Some(sh) = self.shuffled.as_mut() {
                sh.push(id);
            }
            self.current = Some(id);
        }
        self.bump();
    }

    /// Makes `id` the current entry.
    pub fn jump(&mut self, id: u64) -> bool {
        if !self.items.contains_key(&id) {
            return false;
        }
        if self.current != Some(id) {
            self.current = Some(id);
            self.bump();
        }
        true
    }

    /// The entry a step would land on, without moving.
    ///
    /// * `RepeatMode::One` stays on the current entry,
    /// * `RepeatMode::All` wraps around at both ends,
    /// * `RepeatMode::Off` returns `None` past either end.
    ///
    /// Without a current entry, any step lands on the first entry.
    pub fn target(&self, step: Step, repeat: RepeatMode) -> Option<u64> {
        let order = self.order();
        let first = *order.first()?;
        let Some(idx) = self.current_index() else {
            return Some(first);
        };
        if repeat == RepeatMode::One {
            return Some(order[idx]);
        }
        let wrap = repeat == RepeatMode::All;
        match step {
            Step::Next if idx + 1 < order.len() => Some(order[idx + 1]),
            Step::Next => wrap.then_some(first),
            Step::Previous if idx > 0 => Some(order[idx - 1]),
            Step::Previous => wrap.then(|| order[order.len() - 1]),
        }
    }

    /// Moves to [`Queue::target`]. Returns the new current id; on `None` the
    /// current entry is left unchanged (end of queue).
    pub fn advance(&mut self, step: Step, repeat: RepeatMode) -> Option<u64> {
        // Shuffle + repeat all: wrapping around starts a fresh permutation
        // instead of replaying the same one, spaced from the tail just heard.
        if step == Step::Next
            && repeat == RepeatMode::All
            && self.shuffle()
            && self.len() > 2
            && self.current_index().is_some_and(|i| i + 1 == self.len())
        {
            let previous = self.order().to_vec();
            let mut fresh = previous.clone();
            self.rng.shuffle(&mut fresh);
            if self.spread_artists {
                let prev = self.current.map(|c| self.artist_key(c));
                self.spread(&mut fresh, prev);
            }
            self.space_repeats(&mut fresh, &previous);
            let first = fresh[0];
            self.shuffled = Some(fresh);
            self.current = Some(first);
            self.bump();
            return Some(first);
        }
        let target = self.target(step, repeat)?;
        if self.current != Some(target) {
            self.current = Some(target);
            self.bump();
        }
        Some(target)
    }

    /// What the next automatic advance would play (for prefetching).
    pub fn peek_next(&self, repeat: RepeatMode) -> Option<&QueueItem> {
        self.target(Step::Next, repeat).and_then(|id| self.items.get(&id))
    }

    /// Whether shuffles spread artists apart.
    pub fn set_spread_artists(&mut self, spread: bool) {
        self.spread_artists = spread;
    }

    /// Lower-cased key of an entry's main artist (empty when unknown).
    fn artist_key(&self, id: u64) -> String {
        self.items
            .get(&id)
            .and_then(|i| i.track.artists.first())
            .map(|a| match &a.id {
                Some(aid) => aid.as_str().to_owned(),
                None => a.name.trim().to_lowercase(),
            })
            .unwrap_or_default()
    }

    /// Reorders `ids` (already shuffled) so that consecutive entries have
    /// different artists whenever another artist is available further on.
    /// `previous` is the artist key of the entry played right before `ids[0]`.
    fn spread(&self, ids: &mut [u64], previous: Option<String>) {
        let keys: Vec<String> = ids.iter().map(|&id| self.artist_key(id)).collect();
        let mut order: Vec<usize> = (0..ids.len()).collect();
        let mut prev = previous.unwrap_or_default();
        for i in 0..order.len() {
            let key = &keys[order[i]];
            if !key.is_empty()
                && *key == prev
                && let Some(j) = (i + 1..order.len()).find(|&j| keys[order[j]] != prev)
            {
                order.swap(i, j);
            }
            prev = keys[order[i]].clone();
        }
        let original: Vec<u64> = ids.to_vec();
        for (slot, idx) in ids.iter_mut().zip(order) {
            *slot = original[idx];
        }
    }

    /// Identity of the song behind an entry: the same track often sits twice in a
    /// playlist under two ids (audio and music video), so the normalised title and
    /// main artist count as well as the video id.
    fn song_keys(&self, id: u64) -> [String; 2] {
        let Some(item) = self.items.get(&id) else { return [String::new(), String::new()] };
        let t = &item.track;
        let title: String = t
            .title
            .split(['(', '['])
            .next()
            .unwrap_or_default()
            .chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect();
        let artist = t.artists.first().map(|a| a.name.trim().to_lowercase()).unwrap_or_default();
        [t.video_id.as_str().to_owned(), if title.is_empty() { String::new() } else { format!("{title}\u{1}{artist}") }]
    }

    /// Reorders `ids` (already shuffled) so that the same song does not come back
    /// within a short window: half the queue, at most [`REPEAT_GAP`] entries.
    /// `before` is what plays right before `ids[0]` (oldest first).
    fn space_repeats(&self, ids: &mut [u64], before: &[u64]) {
        let gap = REPEAT_GAP.min(ids.len() / 2);
        if gap == 0 {
            return;
        }
        let keys: Vec<[String; 2]> = ids.iter().map(|&id| self.song_keys(id)).collect();
        let mut recent: Vec<[String; 2]> =
            before[before.len().saturating_sub(gap)..].iter().map(|&id| self.song_keys(id)).collect();
        let same = |a: &[String; 2], b: &[String; 2]| (0..2).any(|k| !a[k].is_empty() && a[k] == b[k]);
        let clashes = |k: &[String; 2], recent: &[[String; 2]]| recent.iter().rev().take(gap).any(|r| same(k, r));
        let ctx = recent.len();
        let mut pool: Vec<usize> = (0..ids.len()).collect();
        let mut out: Vec<usize> = Vec::with_capacity(ids.len());
        let mut stuck: Vec<usize> = Vec::new();
        while !pool.is_empty() {
            match pool.iter().position(|&i| !clashes(&keys[i], &recent)) {
                Some(p) => {
                    let i = pool.remove(p);
                    recent.push(keys[i].clone());
                    out.push(i);
                }
                // Nothing fits right now: park the first one for later.
                None => stuck.push(pool.remove(0)),
            }
        }
        // Parked entries go to the first slot with no copy within `gap` on either side.
        for i in stuck {
            let fits = |at: usize| {
                let lo = at.saturating_sub(gap);
                let hi = (at + gap).min(out.len());
                out[lo..hi].iter().all(|&o| !same(&keys[i], &keys[o]))
                    && (at >= gap || !clashes(&keys[i], &recent[..ctx]))
            };
            let at = (0..=out.len()).find(|&at| fits(at)).unwrap_or(out.len());
            out.insert(at, i);
        }
        let original: Vec<u64> = ids.to_vec();
        for (slot, idx) in ids.iter_mut().zip(out) {
            *slot = original[idx];
        }
    }

    /// Shuffles the entries after the current one in the playback order, once
    /// (shuffle mode is unchanged). Returns `true` if anything moved.
    pub fn shuffle_upcoming(&mut self) -> bool {
        // The songs added by hand keep their turn.
        let start = self.current_index().map_or(0, |i| i + 1) + self.added_next().len();
        if self.order().len().saturating_sub(start) < 2 {
            return false;
        }
        let mut tail: Vec<u64> = self.order()[start..].to_vec();
        self.rng.shuffle(&mut tail);
        if self.spread_artists {
            let prev = start.checked_sub(1).map(|i| self.artist_key(self.order()[i]));
            self.spread(&mut tail, prev);
        }
        let before = self.order()[..start].to_vec();
        self.space_repeats(&mut tail, &before);
        let active = match self.shuffled.as_mut() {
            Some(v) => v,
            None => &mut self.original,
        };
        active.truncate(start);
        active.extend(tail);
        self.bump();
        true
    }

    fn build_shuffle(&mut self) -> Vec<u64> {
        // The songs added by hand keep their turn.
        let first = self.added_next().to_vec();
        let mut rest: Vec<u64> =
            self.original.iter().copied().filter(|x| Some(*x) != self.current && !first.contains(x)).collect();
        self.rng.shuffle(&mut rest);
        if self.spread_artists {
            let prev = self.current.map(|c| self.artist_key(c));
            self.spread(&mut rest, prev);
        }
        let before: Vec<u64> = self.current.into_iter().collect();
        self.space_repeats(&mut rest, &before);
        let mut out = Vec::with_capacity(self.original.len());
        if let Some(cur) = self.current.filter(|c| self.items.contains_key(c)) {
            out.push(cur);
        }
        out.extend(first);
        out.extend(rest);
        out
    }

    /// Enables shuffle (random permutation with the current entry first) or
    /// disables it (back to the original order). Returns `true` if it changed.
    pub fn set_shuffle(&mut self, enabled: bool) -> bool {
        if enabled == self.shuffle() {
            return false;
        }
        self.shuffled = if enabled { Some(self.build_shuffle()) } else { None };
        self.bump();
        true
    }

    /// Updates the like status of every entry of `video_id`.
    pub fn set_like(&mut self, video_id: &VideoId, status: LikeStatus) -> bool {
        let mut changed = false;
        for item in self.items.values_mut().filter(|i| &i.track.video_id == video_id) {
            item.track.like_status = Some(status);
            changed = true;
        }
        if changed {
            self.bump();
        }
        changed
    }

    /// Full listing in playback order.
    pub fn snapshot(&self, repeat: RepeatMode) -> QueueSnapshot {
        QueueSnapshot {
            items: self.iter().cloned().collect(),
            current_index: self.current_index(),
            version: self.version,
            shuffle: self.shuffle(),
            repeat,
            added: self.added_next().len(),
        }
    }

    // ---- persistence -------------------------------------------------------------

    /// Exports the content for session persistence.
    pub fn to_state(&self) -> QueueState {
        let pos: HashMap<u64, usize> = self.original.iter().enumerate().map(|(i, &id)| (id, i)).collect();
        QueueState {
            items: self
                .original
                .iter()
                .filter_map(|id| self.items.get(id))
                .map(|i| QueueStateItem {
                    track: i.track.clone(),
                    origin: i.origin.clone(),
                    added: self.added.contains(&i.id),
                })
                .collect(),
            shuffled: self.shuffled.as_ref().map(|sh| sh.iter().filter_map(|id| pos.get(id).copied()).collect()),
            current: self.current.and_then(|id| pos.get(&id).copied()),
        }
    }

    /// Replaces the content with a persisted state (new ids are assigned). An
    /// invalid shuffle permutation is replaced by a fresh one.
    pub fn restore_state(&mut self, state: QueueState) {
        self.items.clear();
        self.added.clear();
        self.original.clear();
        self.shuffled = None;
        self.current = None;
        for item in state.items.into_iter().take(self.max_len) {
            let id = self.make_item(item.track, item.origin);
            if item.added {
                self.added.insert(id);
            }
            self.original.push(id);
        }
        self.current = state.current.and_then(|i| self.original.get(i).copied());
        if let Some(perm) = state.shuffled {
            let n = self.original.len();
            let mut seen = vec![false; n];
            let valid = perm.len() == n && perm.iter().all(|&i| i < n && !std::mem::replace(&mut seen[i], true));
            self.shuffled =
                Some(if valid { perm.iter().map(|&i| self.original[i]).collect() } else { self.build_shuffle() });
        }
        self.bump();
    }
}

fn insert_after(list: &mut Vec<u64>, anchor: Option<u64>, ids: &[u64]) {
    let at = anchor.and_then(|a| list.iter().position(|&x| x == a)).map(|i| i + 1).unwrap_or(0);
    list.splice(at..at, ids.iter().copied());
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_plugin::testing::sample_track;

    fn tracks(n: usize) -> Vec<Track> {
        (0..n).map(|i| sample_track(&format!("vid{i:08}"), &format!("T{i}"), "A")).collect()
    }

    fn titles(q: &Queue) -> Vec<String> {
        q.iter().map(|i| i.track.title.clone()).collect()
    }

    fn current_title(q: &Queue) -> Option<String> {
        q.current().map(|i| i.track.title.clone())
    }

    #[test]
    fn shuffle_spaces_out_the_same_song() {
        for seed in 0..50 {
            let mut list = tracks(40);
            // The same song twice under another id, plus an exact duplicate.
            list.push(sample_track("dupaudio01", "T3 (Official Video)", "A"));
            list.push(sample_track("vid00000005", "T5", "A"));
            let mut q = Queue::with_seed(100, seed);
            q.replace(list, None, 0);
            q.set_shuffle(true);
            let order: Vec<String> = q.iter().map(|i| i.track.title.split(' ').next().unwrap().to_owned()).collect();
            for (i, t) in order.iter().enumerate() {
                let near = &order[i + 1..(i + 1 + REPEAT_GAP).min(order.len())];
                assert!(!near.contains(t), "seed {seed}: {t} repeats too soon in {order:?}");
            }
        }
    }

    #[test]
    fn repeat_all_reshuffles_on_wrap() {
        let mut q = Queue::with_seed(100, 7);
        q.replace(tracks(30), None, 0);
        q.set_shuffle(true);
        let first_pass: Vec<u64> = q.order().to_vec();
        for _ in 0..29 {
            q.advance(Step::Next, RepeatMode::All);
        }
        let last = q.current_id();
        let next = q.advance(Step::Next, RepeatMode::All).unwrap();
        assert_ne!(Some(next), last);
        assert_eq!(q.len(), 30);
        assert_ne!(q.order(), &first_pass[..]);
        assert_eq!(q.current_index(), Some(0));
        let tail: Vec<u64> = first_pass[30 - REPEAT_GAP..].to_vec();
        assert!(!tail.contains(&next), "wrap restarted with a song just heard");
    }

    #[test]
    fn empty_queue_edge_cases() {
        let mut q = Queue::with_seed(10, 1);
        assert!(q.is_empty());
        assert_eq!(q.advance(Step::Next, RepeatMode::All), None);
        assert_eq!(q.advance(Step::Previous, RepeatMode::One), None);
        assert!(q.peek_next(RepeatMode::All).is_none());
        assert!(!q.jump(1));
        assert!(q.remove(1).is_none());
        assert!(!q.move_item(1, 0));
        assert!(q.set_shuffle(true));
        assert!(q.shuffle());
        q.clear(true);
        assert!(q.is_empty());
        assert_eq!(q.replace(Vec::new(), None, 3), None);
        assert_eq!(q.snapshot(RepeatMode::Off).current_index, None);
    }

    #[test]
    fn ids_are_unique_and_stable() {
        let mut q = Queue::with_seed(10, 1);
        q.replace(tracks(3), None, 0);
        let first: Vec<u64> = q.order().to_vec();
        q.replace(tracks(3), None, 0);
        assert!(q.order().iter().all(|id| !first.contains(id)));
        let added = q.enqueue(tracks(2), None, EnqueuePosition::End);
        assert_eq!(added.len(), 2);
        let mut all: Vec<u64> = q.order().to_vec();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), 5);
    }

    #[test]
    fn replace_clamps_start_and_truncates() {
        let mut q = Queue::with_seed(4, 1);
        q.replace(tracks(6), None, 99);
        assert_eq!(q.len(), 4);
        assert_eq!(current_title(&q).as_deref(), Some("T3"));
        assert_eq!(q.enqueue(tracks(2), None, EnqueuePosition::End).len(), 0);
    }

    #[test]
    fn single_item_repeat_modes() {
        let mut q = Queue::with_seed(10, 1);
        let id = q.replace(tracks(1), None, 0).unwrap();
        assert_eq!(q.advance(Step::Next, RepeatMode::Off), None);
        assert_eq!(q.current_id(), Some(id));
        assert_eq!(q.advance(Step::Next, RepeatMode::All), Some(id));
        assert_eq!(q.advance(Step::Previous, RepeatMode::All), Some(id));
        assert_eq!(q.advance(Step::Next, RepeatMode::One), Some(id));
    }

    #[test]
    fn advance_honors_repeat() {
        let mut q = Queue::with_seed(10, 1);
        q.replace(tracks(3), None, 0);
        assert_eq!(q.advance(Step::Previous, RepeatMode::Off), None);
        assert_eq!(current_title(&q).as_deref(), Some("T0"));
        q.advance(Step::Previous, RepeatMode::All);
        assert_eq!(current_title(&q).as_deref(), Some("T2"));
        assert_eq!(q.advance(Step::Next, RepeatMode::Off), None);
        assert_eq!(current_title(&q).as_deref(), Some("T2"));
        q.advance(Step::Next, RepeatMode::All);
        assert_eq!(current_title(&q).as_deref(), Some("T0"));
        q.advance(Step::Next, RepeatMode::One);
        assert_eq!(current_title(&q).as_deref(), Some("T0"));
        q.advance(Step::Next, RepeatMode::Off);
        assert_eq!(current_title(&q).as_deref(), Some("T1"));
        assert_eq!(q.peek_next(RepeatMode::Off).map(|i| i.track.title.as_str()), Some("T2"));
        assert_eq!(q.current_id(), q.order().get(1).copied(), "peek does not move");
    }

    #[test]
    fn enqueue_next_and_end() {
        let mut q = Queue::with_seed(10, 1);
        q.replace(tracks(3), None, 1);
        let mut extra = tracks(2);
        extra[0].title = "N0".into();
        extra[1].title = "N1".into();
        q.enqueue(extra, None, EnqueuePosition::Next);
        assert_eq!(titles(&q), ["T0", "T1", "N0", "N1", "T2"]);
        let mut e = tracks(1);
        e[0].title = "E".into();
        q.enqueue(e, None, EnqueuePosition::End);
        assert_eq!(titles(&q), ["T0", "T1", "N0", "N1", "T2", "E"]);
        // Without current, "next" goes to the front.
        let mut q2 = Queue::with_seed(10, 1);
        q2.enqueue(tracks(2), None, EnqueuePosition::Next);
        assert_eq!(titles(&q2), ["T0", "T1"]);
        assert_eq!(q2.current_id(), None);
        assert_eq!(q2.advance(Step::Next, RepeatMode::Off), q2.order().first().copied());
    }

    #[test]
    fn remove_current_and_others() {
        let mut q = Queue::with_seed(10, 1);
        q.replace(tracks(3), None, 1);
        let ids = q.order().to_vec();
        let out = q.remove(ids[1]).unwrap();
        assert!(out.was_current);
        assert_eq!(out.current, Some(ids[2]));
        let out = q.remove(ids[0]).unwrap();
        assert!(!out.was_current);
        assert_eq!(q.current_index(), Some(0));
        // Removing the last (current) entry leaves no current.
        let out = q.remove(ids[2]).unwrap();
        assert!(out.was_current);
        assert_eq!(out.current, None);
        assert!(q.is_empty());
    }

    #[test]
    fn move_items_including_current() {
        let mut q = Queue::with_seed(10, 1);
        q.replace(tracks(4), None, 0);
        let ids = q.order().to_vec();
        assert!(q.move_item(ids[0], 2));
        assert_eq!(titles(&q), ["T1", "T2", "T0", "T3"]);
        assert_eq!(q.current_index(), Some(2));
        assert_eq!(current_title(&q).as_deref(), Some("T0"));
        assert!(q.move_item(ids[3], 0));
        assert_eq!(titles(&q), ["T3", "T1", "T2", "T0"]);
        assert!(q.move_item(ids[1], 100));
        assert_eq!(titles(&q), ["T3", "T2", "T0", "T1"]);
        assert!(!q.move_item(999, 0));
    }

    #[test]
    fn clear_keep_current() {
        let mut q = Queue::with_seed(10, 1);
        q.replace(tracks(3), None, 2);
        let v = q.version();
        q.clear(true);
        assert_eq!(titles(&q), ["T2"]);
        assert_eq!(q.current_index(), Some(0));
        assert!(q.version() > v);
        q.clear(false);
        assert!(q.is_empty());
        assert_eq!(q.current_id(), None);
    }

    #[test]
    fn jump() {
        let mut q = Queue::with_seed(10, 1);
        q.replace(tracks(3), None, 0);
        let ids = q.order().to_vec();
        assert!(q.jump(ids[2]));
        assert_eq!(q.current_index(), Some(2));
        assert!(!q.jump(12345));
    }

    #[test]
    fn shuffle_keeps_current_first_and_restores_order() {
        let mut q = Queue::with_seed(50, 7);
        q.replace(tracks(20), None, 5);
        let original = titles(&q);
        assert!(q.set_shuffle(true));
        assert!(!q.set_shuffle(true));
        assert_eq!(q.current_index(), Some(0));
        assert_eq!(current_title(&q).as_deref(), Some("T5"));
        let shuffled = titles(&q);
        assert_ne!(shuffled, original);
        let mut sorted = shuffled.clone();
        sorted.sort();
        let mut orig_sorted = original.clone();
        orig_sorted.sort();
        assert_eq!(sorted, orig_sorted, "a permutation");
        q.advance(Step::Next, RepeatMode::Off);
        let cur = current_title(&q);
        assert!(q.set_shuffle(false));
        assert_eq!(titles(&q), original);
        assert_eq!(current_title(&q), cur, "current entry kept");
    }

    #[test]
    fn shuffle_with_repeat_all_wraps_through_permutation() {
        let mut q = Queue::with_seed(10, 3);
        q.replace(tracks(4), None, 0);
        q.set_shuffle(true);
        let order = q.order().to_vec();
        let mut seen = vec![q.current_id().unwrap()];
        for _ in 0..3 {
            seen.push(q.advance(Step::Next, RepeatMode::All).unwrap());
        }
        assert_eq!(seen, order);
        // Wrapping starts a fresh permutation of the same entries.
        let first = q.advance(Step::Next, RepeatMode::All).unwrap();
        assert_ne!(first, order[3]);
        assert_eq!(q.current_index(), Some(0));
        let mut again = q.order().to_vec();
        again.sort_unstable();
        let mut sorted = order.clone();
        sorted.sort_unstable();
        assert_eq!(again, sorted);
        let last = *q.order().last().unwrap();
        assert_eq!(q.advance(Step::Previous, RepeatMode::All), Some(last));
        // Enqueue while shuffled appends to the playback order too.
        let added = q.enqueue(tracks(1), None, EnqueuePosition::End);
        assert_eq!(q.order().last(), added.last());
        // Replace keeps shuffle on, with the start entry first.
        q.replace(tracks(5), None, 3);
        assert!(q.shuffle());
        assert_eq!(current_title(&q).as_deref(), Some("T3"));
        assert_eq!(q.current_index(), Some(0));
    }

    #[test]
    fn like_status_and_recent_ids() {
        let mut q = Queue::with_seed(10, 1);
        q.replace(tracks(3), None, 0);
        let vid = q.item_at(1).unwrap().track.video_id.clone();
        assert!(q.set_like(&vid, LikeStatus::Like));
        assert_eq!(q.item_at(1).unwrap().track.like_status, Some(LikeStatus::Like));
        assert!(!q.set_like(&VideoId::new("nope"), LikeStatus::Like));
        let recent = q.recent_video_ids(2);
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[1], q.item_at(2).unwrap().track.video_id);
    }

    #[test]
    fn state_roundtrip() {
        let mut q = Queue::with_seed(10, 9);
        q.replace(tracks(5), Some(QueueOrigin { title: Some("Mix".into()), ..Default::default() }), 2);
        q.set_shuffle(true);
        let state = q.to_state();
        let json = serde_json::to_string(&state).unwrap();
        let back: QueueState = serde_json::from_str(&json).unwrap();
        let mut r = Queue::with_seed(10, 1);
        r.restore_state(back);
        assert_eq!(titles(&r), titles(&q));
        assert_eq!(current_title(&r), current_title(&q));
        assert!(r.shuffle());
        assert_eq!(r.item_at(0).unwrap().origin.as_ref().unwrap().title.as_deref(), Some("Mix"));
        // A corrupt permutation is replaced by a valid one.
        let mut bad = q.to_state();
        bad.shuffled = Some(vec![0, 0, 1, 2, 3]);
        r.restore_state(bad);
        let mut idx: Vec<u64> = r.order().to_vec();
        idx.sort_unstable();
        idx.dedup();
        assert_eq!(idx.len(), 5);
    }

    fn artist_track(id: &str, artist: &str) -> Track {
        Track {
            video_id: id.into(),
            title: id.into(),
            artists: vec![gengfi_model::ArtistRef { name: artist.into(), id: None }],
            ..Default::default()
        }
    }

    #[test]
    fn shuffle_upcoming_keeps_current_and_spreads_artists() {
        let mut q = Queue::with_seed(100, 7);
        let mut tracks = Vec::new();
        for i in 0..6 {
            tracks.push(artist_track(&format!("a{i}"), "A"));
            tracks.push(artist_track(&format!("b{i}"), "B"));
        }
        q.replace(tracks, None, 2);
        let cur = q.current_id();
        let before: Vec<u64> = q.order().to_vec();
        assert!(q.shuffle_upcoming());
        assert_eq!(q.current_id(), cur);
        assert_eq!(q.current_index(), Some(2), "current entry stays in place");
        assert_eq!(&q.order()[..3], &before[..3], "played entries untouched");
        let mut sorted = q.order().to_vec();
        sorted.sort_unstable();
        let mut expected = before.clone();
        expected.sort_unstable();
        assert_eq!(sorted, expected, "same entries");
        let keys: Vec<String> = q.order()[2..].iter().map(|&id| q.artist_key(id)).collect();
        assert!(keys.windows(2).all(|w| w[0] != w[1]), "artists alternate: {keys:?}");
    }

    #[test]
    fn shuffle_mode_spreads_artists() {
        let mut q = Queue::with_seed(100, 3);
        let mut tracks = Vec::new();
        for i in 0..5 {
            tracks.push(artist_track(&format!("a{i}"), "A"));
            tracks.push(artist_track(&format!("b{i}"), "B"));
        }
        q.replace(tracks, None, 0);
        q.set_shuffle(true);
        let keys: Vec<String> = q.order().iter().map(|&id| q.artist_key(id)).collect();
        assert!(keys.windows(2).all(|w| w[0] != w[1]), "{keys:?}");
        assert!(!Queue::with_seed(10, 1).shuffle_upcoming(), "empty queue");
    }

    fn add(q: &mut Queue, title: &str) {
        let track = sample_track(&format!("add{title:0>8}"), title, "B");
        assert_eq!(q.enqueue(vec![track], None, EnqueuePosition::Added).len(), 1);
    }

    #[test]
    fn added_songs_wait_their_turn_before_the_playlist() {
        let mut q = Queue::with_seed(500, 1);
        q.replace(tracks(200), None, 0);
        for t in ["a", "b", "c"] {
            add(&mut q, t);
        }
        assert_eq!(titles(&q)[..5], ["T0", "a", "b", "c", "T1"]);
        assert_eq!(q.snapshot(RepeatMode::Off).added, 3);
        // One of them plays: the next one still goes after the others.
        q.advance(Step::Next, RepeatMode::Off);
        add(&mut q, "d");
        assert_eq!(titles(&q)[..6], ["T0", "a", "b", "c", "d", "T1"]);
        // "Play next" goes first; the following ones wait behind all.
        q.enqueue(vec![sample_track("nextnextnex", "now", "C")], None, EnqueuePosition::Next);
        add(&mut q, "e");
        assert_eq!(titles(&q)[1..8], ["a", "now", "b", "c", "d", "e", "T1"]);
        // All played: back to right after the current song.
        while current_title(&q).as_deref() != Some("T1") {
            q.advance(Step::Next, RepeatMode::Off);
        }
        add(&mut q, "f");
        assert_eq!(titles(&q)[7..10], ["T1", "f", "T2"]);
    }

    #[test]
    fn shuffling_and_restarting_keep_the_added_songs_first() {
        let mut q = Queue::with_seed(500, 3);
        q.replace(tracks(50), None, 10);
        add(&mut q, "a");
        add(&mut q, "b");
        q.set_shuffle(true);
        assert_eq!(titles(&q)[..3], ["T10", "a", "b"]);
        add(&mut q, "c");
        q.shuffle_upcoming();
        assert_eq!(titles(&q)[..4], ["T10", "a", "b", "c"]);
        let mut back = Queue::with_seed(500, 4);
        back.restore_state(q.to_state());
        add(&mut back, "d");
        assert_eq!(titles(&back)[..5], ["T10", "a", "b", "c", "d"]);
        back.set_shuffle(false);
        assert_eq!(titles(&back)[9..16], ["T9", "T10", "a", "b", "c", "d", "T11"]);
        assert_eq!(back.len(), 54);
    }

    #[test]
    fn added_songs_can_be_moved_and_removed() {
        let mut q = Queue::with_seed(500, 1);
        q.replace(tracks(6), None, 0);
        add(&mut q, "a");
        add(&mut q, "b");
        // T3 dragged between them.
        let t3 = q.iter().find(|i| i.track.title == "T3").unwrap().id;
        q.move_item(t3, 2);
        add(&mut q, "c");
        assert_eq!(titles(&q)[..6], ["T0", "a", "T3", "b", "c", "T1"]);
        q.remove(q.item_at(1).unwrap().id);
        add(&mut q, "d");
        assert_eq!(titles(&q)[..6], ["T0", "T3", "b", "c", "d", "T1"]);
        let mut empty = Queue::with_seed(10, 1);
        add(&mut empty, "x");
        add(&mut empty, "y");
        assert_eq!(titles(&empty), ["x", "y"]);
    }
}
