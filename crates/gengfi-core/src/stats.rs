//! Local listening statistics: a recorder thread turns player events into
//! [`ListenRecord`]s appended to yearly JSONL files, and [`StatsStore::report`]
//! aggregates them on demand (streaming, so the whole history never sits in RAM).

use crossbeam_channel::Receiver;
use gengfi_model::stats::{DayStats, GameStats, ListenRecord, StatsRange, StatsReport, TopArtist, TopTrack};
use gengfi_model::time::now_ms;
use gengfi_model::{ArtistId, Event, PlaybackStatus, QueueItem, Result, VideoId};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Plays shorter than this are not recorded (skips).
pub const MIN_RECORDED_MS: u64 = 10_000;
/// Lines longer than this are ignored when reading.
const MAX_LINE_BYTES: usize = 16 * 1024;
/// Entries in each top list.
const TOP_N: usize = 20;
const DAY_MS: u64 = 86_400_000;

/// "Familiar" autoplay: radio tracks by artists you already play come first
/// (most played first, radio order otherwise); tracks by new artists follow,
/// at most half as many as the familiar ones. With fewer than
/// [`FAMILIAR_MIN`] familiar tracks, the radio is kept as it is but reordered.
pub fn familiar_first(tracks: Vec<gengfi_model::Track>, counts: &HashMap<String, u32>) -> Vec<gengfi_model::Track> {
    let score = |t: &gengfi_model::Track| -> u32 {
        t.artists.iter().filter_map(|a| counts.get(&a.name.trim().to_lowercase())).copied().max().unwrap_or(0)
    };
    let mut scored: Vec<(u32, gengfi_model::Track)> = tracks.into_iter().map(|t| (score(&t), t)).collect();
    // Stable: equal scores keep the radio's order.
    scored.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
    let known = scored.iter().filter(|(s, _)| *s > 0).count();
    let keep = if known >= FAMILIAR_MIN { known + known / 2 } else { scored.len() };
    scored.into_iter().take(keep).map(|(_, t)| t).collect()
}

/// Familiar tracks needed before new artists get trimmed.
pub const FAMILIAR_MIN: usize = 6;
/// History looked at for "Familiar" (a year).
pub const FAMILIAR_HISTORY_MS: u64 = 365 * DAY_MS;

/// Returns the local UTC offset in minutes (injected: the platform layer knows it).
pub type UtcOffsetFn = Arc<dyn Fn() -> i32 + Send + Sync>;

/// The on-disk listening log.
#[derive(Clone)]
pub struct StatsStore {
    dir: PathBuf,
    write_lock: Arc<Mutex<()>>,
}

impl StatsStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir, write_lock: Arc::new(Mutex::new(())) }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn file_for_year(&self, year: i64) -> PathBuf {
        self.dir.join(format!("listens-{year}.jsonl"))
    }

    /// Appends one record.
    pub fn append(&self, record: &ListenRecord) -> Result<()> {
        let _guard = self.write_lock.lock();
        std::fs::create_dir_all(&self.dir)?;
        let (year, _, _) = civil_from_days((record.at_ms / DAY_MS) as i64);
        let mut line = serde_json::to_vec(record)?;
        line.push(b'\n');
        let mut f = OpenOptions::new().create(true).append(true).open(self.file_for_year(year))?;
        f.write_all(&line)?;
        Ok(())
    }

    /// Yearly files, oldest first.
    fn files(&self) -> Vec<(i64, PathBuf)> {
        let mut out: Vec<(i64, PathBuf)> = std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let year = name.strip_prefix("listens-")?.strip_suffix(".jsonl")?.parse::<i64>().ok()?;
                Some((year, e.path()))
            })
            .collect();
        out.sort_by_key(|(y, _)| *y);
        out
    }

    /// Calls `f` for every record with `at_ms >= since_ms`.
    pub fn for_each_since(&self, since_ms: u64, mut f: impl FnMut(ListenRecord)) {
        let (since_year, _, _) = civil_from_days((since_ms / DAY_MS) as i64);
        for (year, path) in self.files() {
            if year < since_year {
                continue;
            }
            let Ok(file) = std::fs::File::open(&path) else {
                continue;
            };
            records(file).filter(|r| r.at_ms >= since_ms).for_each(&mut f);
        }
    }

    /// How many times each artist (lower-cased name) was played since `since_ms`.
    pub fn artist_play_counts(&self, since_ms: u64) -> HashMap<String, u32> {
        let mut counts: HashMap<String, u32> = HashMap::new();
        self.for_each_since(since_ms, |rec| {
            for artist in &rec.artists {
                let key = artist.trim().to_lowercase();
                if !key.is_empty() {
                    *counts.entry(key).or_default() += 1;
                }
            }
        });
        counts
    }

    /// First recorded play overall.
    pub fn first_play_ms(&self) -> Option<u64> {
        let (_, path) = self.files().into_iter().next()?;
        let file = std::fs::File::open(path).ok()?;
        records(file).map(|r| r.at_ms).min()
    }

    /// Aggregates the plays of `range` ending at `now_ms`.
    pub fn report(&self, range: StatsRange, now_ms: u64) -> StatsReport {
        let since = range.days().map_or(0, |d| now_ms.saturating_sub(d * DAY_MS));
        let mut agg = Aggregator::default();
        self.for_each_since(since, |r| agg.add(&r));
        let mut report = agg.finish(range);
        report.first_play_ms = self.first_play_ms();
        report
    }
}

/// The records of a file. A line cut short by a crash, even in the middle of a
/// character, is skipped alone.
fn records(file: std::fs::File) -> impl Iterator<Item = ListenRecord> {
    BufReader::new(file)
        .split(b'\n')
        .map_while(std::result::Result::ok)
        .filter(|l| l.len() <= MAX_LINE_BYTES)
        .filter_map(|l| serde_json::from_slice(&l).ok())
}

#[derive(Default)]
struct TrackAgg {
    title: String,
    artist: String,
    thumbnail: Option<String>,
    plays: u32,
    played_ms: u64,
}

#[derive(Default)]
struct ArtistAgg {
    name: String,
    id: Option<ArtistId>,
    plays: u32,
    played_ms: u64,
}

#[derive(Default)]
struct GameAgg {
    played_ms: u64,
    plays: u32,
    artists: HashMap<String, u64>,
    tracks: HashMap<String, u64>,
}

#[derive(Default)]
struct Aggregator {
    total_ms: u64,
    plays: u32,
    tracks: HashMap<VideoId, TrackAgg>,
    artists: HashMap<String, ArtistAgg>,
    by_hour: [u64; 24],
    by_day: HashMap<i64, u64>,
    games: HashMap<String, GameAgg>,
}

impl Aggregator {
    fn add(&mut self, r: &ListenRecord) {
        self.total_ms += r.played_ms;
        self.plays += 1;
        let artist_line = r.artists.join(", ");
        let t = self.tracks.entry(r.video_id.clone()).or_default();
        t.title.clone_from(&r.title);
        t.artist.clone_from(&artist_line);
        if r.thumbnail.is_some() {
            t.thumbnail.clone_from(&r.thumbnail);
        }
        t.plays += 1;
        t.played_ms += r.played_ms;
        for (i, name) in r.artists.iter().enumerate() {
            let id = r.artist_ids.get(i).cloned().flatten();
            let key = id.as_ref().map_or_else(|| name.trim().to_lowercase(), |id| id.as_str().to_owned());
            let a = self.artists.entry(key).or_default();
            a.name.clone_from(name);
            if id.is_some() {
                a.id = id;
            }
            a.plays += 1;
            a.played_ms += r.played_ms;
        }
        let local_ms = r.at_ms as i64 + i64::from(r.utc_offset_min) * 60_000;
        let hour = (local_ms.rem_euclid(DAY_MS as i64) / 3_600_000) as usize;
        self.by_hour[hour.min(23)] += r.played_ms;
        *self.by_day.entry(local_ms.div_euclid(DAY_MS as i64)).or_default() += r.played_ms;
        if let Some(game) = r.game.as_deref().filter(|g| !g.trim().is_empty()) {
            let g = self.games.entry(game.to_owned()).or_default();
            g.played_ms += r.played_ms;
            g.plays += 1;
            if let Some(first) = r.artists.first() {
                *g.artists.entry(first.clone()).or_default() += r.played_ms;
            }
            *g.tracks.entry(r.title.clone()).or_default() += r.played_ms;
        }
    }

    fn finish(self, range: StatsRange) -> StatsReport {
        let distinct_tracks = self.tracks.len() as u32;
        let distinct_artists = self.artists.len() as u32;
        let mut top_tracks: Vec<TopTrack> = self
            .tracks
            .into_iter()
            .map(|(video_id, t)| TopTrack {
                video_id,
                title: t.title,
                artist: t.artist,
                plays: t.plays,
                played_ms: t.played_ms,
                thumbnail: t.thumbnail,
            })
            .collect();
        top_tracks
            .sort_by(|a, b| b.plays.cmp(&a.plays).then(b.played_ms.cmp(&a.played_ms)).then(a.title.cmp(&b.title)));
        top_tracks.truncate(TOP_N);
        let mut top_artists: Vec<TopArtist> = self
            .artists
            .into_values()
            .map(|a| TopArtist { name: a.name, id: a.id, plays: a.plays, played_ms: a.played_ms })
            .collect();
        top_artists.sort_by(|a, b| b.played_ms.cmp(&a.played_ms).then(b.plays.cmp(&a.plays)).then(a.name.cmp(&b.name)));
        top_artists.truncate(TOP_N);
        let mut days: Vec<(i64, u64)> = self.by_day.into_iter().collect();
        days.sort_by_key(|(d, _)| *d);
        let by_day = days
            .into_iter()
            .map(|(d, ms)| {
                let (y, m, day) = civil_from_days(d);
                DayStats { date: format!("{y:04}-{m:02}-{day:02}"), played_ms: ms }
            })
            .collect();
        let best =
            |m: HashMap<String, u64>| m.into_iter().max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0))).map(|(k, _)| k);
        let mut by_game: Vec<GameStats> = self
            .games
            .into_iter()
            .map(|(game, g)| GameStats {
                game,
                played_ms: g.played_ms,
                plays: g.plays,
                top_artist: best(g.artists),
                top_track: best(g.tracks),
            })
            .collect();
        by_game.sort_by(|a, b| b.played_ms.cmp(&a.played_ms).then(a.game.cmp(&b.game)));
        StatsReport {
            range,
            total_played_ms: self.total_ms,
            plays: self.plays,
            distinct_tracks,
            distinct_artists,
            top_tracks,
            top_artists,
            by_hour_ms: self.by_hour.to_vec(),
            by_day,
            by_game,
            first_play_ms: None,
        }
    }
}

/// Days since 1970-01-01 → (year, month, day) in the proleptic Gregorian calendar.
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// What the recorder is currently timing.
struct Current {
    item: QueueItem,
    started_at_ms: u64,
    accumulated: Duration,
    playing_since: Option<Instant>,
    game: Option<String>,
}

/// Turns player events into listening records.
pub struct Recorder {
    store: StatsStore,
    utc_offset: UtcOffsetFn,
    current: Option<Current>,
    status: PlaybackStatus,
    games: Vec<String>,
}

impl Recorder {
    pub fn new(store: StatsStore, utc_offset: UtcOffsetFn) -> Self {
        Self { store, utc_offset, current: None, status: PlaybackStatus::Stopped, games: Vec::new() }
    }

    /// Spawns the recorder on its own thread; it ends with `Event::Shutdown` or
    /// when the subscription closes.
    pub fn spawn(mut self, events: Receiver<Event>) -> Option<JoinHandle<()>> {
        std::thread::Builder::new()
            .name("gengfi-stats".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                for ev in events.iter() {
                    let stop = matches!(ev, Event::Shutdown);
                    self.handle(ev, Instant::now());
                    if stop {
                        break;
                    }
                }
                self.finish_current(Instant::now());
            })
            .map_err(|e| tracing::warn!("cannot start the stats recorder: {e}"))
            .ok()
    }

    fn begin(&mut self, item: Option<QueueItem>, now: Instant) {
        self.current = item.map(|item| Current {
            item,
            started_at_ms: now_ms(),
            accumulated: Duration::ZERO,
            playing_since: (self.status == PlaybackStatus::Playing).then_some(now),
            game: self.games.last().cloned(),
        });
    }

    fn finish_current(&mut self, now: Instant) {
        let Some(mut cur) = self.current.take() else {
            return;
        };
        if let Some(since) = cur.playing_since.take() {
            cur.accumulated += now.saturating_duration_since(since);
        }
        let played_ms = cur.accumulated.as_millis() as u64;
        if played_ms < MIN_RECORDED_MS {
            return;
        }
        let t = &cur.item.track;
        let record = ListenRecord {
            at_ms: cur.started_at_ms,
            video_id: t.video_id.clone(),
            title: t.title.clone(),
            artists: t.artists.iter().map(|a| a.name.clone()).collect(),
            artist_ids: t.artists.iter().map(|a| a.id.clone()).collect(),
            album: t.album.as_ref().map(|a| a.name.clone()),
            played_ms,
            duration_ms: t.duration_ms,
            game: cur.game,
            thumbnail: gengfi_model::pick_thumbnail(&t.thumbnails, 120).map(|th| th.url.clone()),
            utc_offset_min: (self.utc_offset)(),
        };
        if let Err(e) = self.store.append(&record) {
            tracing::warn!("cannot record a play: {e}");
        }
    }

    /// Applies one event (`now` injected for tests).
    pub fn handle(&mut self, ev: Event, now: Instant) {
        match ev {
            Event::Snapshot { snapshot } => {
                self.status = snapshot.status;
                let same = self.current.as_ref().map(|c| c.item.id) == snapshot.current.as_ref().map(|c| c.id);
                if !same {
                    self.finish_current(now);
                    self.begin(snapshot.current, now);
                }
            }
            Event::TrackChanged { item, .. } => {
                self.finish_current(now);
                self.begin(item, now);
            }
            // Repeat one: the same entry plays again, a new listen starts.
            Event::TrackRestarted { item_id, .. } => {
                if let Some(cur) = self.current.as_ref().filter(|c| c.item.id == item_id) {
                    let item = cur.item.clone();
                    self.finish_current(now);
                    self.begin(Some(item), now);
                }
            }
            Event::StatusChanged { status } => {
                self.status = status;
                if let Some(cur) = self.current.as_mut() {
                    match (status == PlaybackStatus::Playing, cur.playing_since) {
                        (true, None) => cur.playing_since = Some(now),
                        (false, Some(since)) => {
                            cur.accumulated += now.saturating_duration_since(since);
                            cur.playing_since = None;
                        }
                        _ => {}
                    }
                }
            }
            Event::GameState { game, running } => {
                self.games.retain(|g| g != &game);
                if running {
                    if let Some(cur) = self.current.as_mut() {
                        cur.game.get_or_insert_with(|| game.clone());
                    }
                    self.games.push(game);
                }
            }
            Event::Shutdown => self.finish_current(now),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_model::{ArtistRef, Track};

    fn by(id: &str, artist: &str) -> Track {
        Track {
            video_id: id.into(),
            title: format!("Title {id}"),
            artists: vec![ArtistRef { name: artist.into(), id: None }],
            ..Default::default()
        }
    }

    fn ids(tracks: &[Track]) -> Vec<&str> {
        tracks.iter().map(|t| t.video_id.as_str()).collect()
    }

    #[test]
    fn familiar_puts_known_artists_first() {
        let counts: HashMap<String, u32> = [("daft punk".to_owned(), 9), ("justice".to_owned(), 2)].into();
        // Few known tracks: everything kept, known artists first, ties in radio order.
        let radio = vec![by("n1", "New One"), by("j1", "Justice"), by("d1", "Daft Punk"), by("n2", "Other")];
        assert_eq!(ids(&familiar_first(radio, &counts)), ["d1", "j1", "n1", "n2"]);

        // Enough known tracks: new artists trimmed to half as many.
        let mut radio: Vec<Track> = (0..8).map(|i| by(&format!("n{i}"), &format!("New {i}"))).collect();
        radio.extend((0..6).map(|i| by(&format!("d{i}"), " DAFT PUNK ")));
        let out = familiar_first(radio, &counts);
        assert_eq!(out.len(), 9);
        assert_eq!(ids(&out[..6]), ["d0", "d1", "d2", "d3", "d4", "d5"]);
        assert_eq!(ids(&out[6..]), ["n0", "n1", "n2"]);
    }

    #[test]
    fn artist_counts_from_the_log() {
        let dir = std::env::temp_dir().join(format!("gengfi-stats-familiar-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = StatsStore::new(dir.clone());
        for (i, artists) in
            [vec!["Daft Punk"], vec!["Daft Punk", "Pharrell Williams"], vec!["Justice"]].into_iter().enumerate()
        {
            let rec = ListenRecord {
                at_ms: 1_700_000_000_000 + i as u64,
                video_id: format!("v{i}").into(),
                artists: artists.into_iter().map(String::from).collect(),
                played_ms: 60_000,
                ..Default::default()
            };
            store.append(&rec).unwrap();
        }
        let counts = store.artist_play_counts(0);
        assert_eq!(counts.get("daft punk"), Some(&2));
        assert_eq!(counts.get("pharrell williams"), Some(&1));
        assert!(store.artist_play_counts(1_800_000_000_000).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn item(id: u64, vid: &str, artist: &str) -> QueueItem {
        QueueItem {
            id,
            track: Track {
                video_id: vid.into(),
                title: format!("Title {vid}"),
                artists: vec![ArtistRef { name: artist.into(), id: None }],
                ..Default::default()
            },
            origin: None,
        }
    }

    fn temp_store(tag: &str) -> StatsStore {
        let dir = std::env::temp_dir().join(format!("gengfi-stats-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        StatsStore::new(dir)
    }

    #[test]
    fn a_line_cut_short_hides_no_other_play() {
        let store = temp_store("torn");
        let play = |at_ms| ListenRecord { at_ms, video_id: "v".into(), played_ms: 60_000, ..Default::default() };
        store.append(&play(1_700_000_000_000)).unwrap();
        let (_, file) = store.files().remove(0);
        // Cut in the middle of the two bytes of an "e" with an accent.
        OpenOptions::new().append(true).open(file).unwrap().write_all(b"{\"title\":\"caf\xC3\n").unwrap();
        store.append(&play(1_700_000_000_001)).unwrap();
        assert_eq!(store.report(StatsRange::All, 1_700_000_001_000).plays, 2);
        let _ = std::fs::remove_dir_all(store.dir());
    }

    #[test]
    fn civil_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_454), (2026, 1, 1));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
        assert_eq!(civil_from_days(11_016), (2000, 2, 29));
    }

    #[test]
    fn recorder_times_only_playing_and_skips_short_plays() {
        let store = temp_store("rec");
        let mut r = Recorder::new(store.clone(), Arc::new(|| 60));
        let t0 = Instant::now();
        r.handle(Event::StatusChanged { status: PlaybackStatus::Playing }, t0);
        r.handle(Event::TrackChanged { item: Some(item(1, "a", "A")), index: Some(0) }, t0);
        r.handle(Event::GameState { game: "Deadlock".into(), running: true }, t0);
        r.handle(Event::StatusChanged { status: PlaybackStatus::Paused }, t0 + Duration::from_secs(20));
        r.handle(Event::StatusChanged { status: PlaybackStatus::Playing }, t0 + Duration::from_secs(100));
        r.handle(Event::TrackChanged { item: Some(item(2, "b", "B")), index: Some(1) }, t0 + Duration::from_secs(105));
        // Skipped after 3 s: not recorded.
        r.handle(Event::TrackChanged { item: Some(item(3, "c", "A")), index: Some(2) }, t0 + Duration::from_secs(108));
        r.handle(Event::Shutdown, t0 + Duration::from_secs(140));
        let mut recs = Vec::new();
        store.for_each_since(0, |rec| recs.push(rec));
        assert_eq!(recs.len(), 2);
        assert_eq!(recs[0].video_id.as_str(), "a");
        assert_eq!(recs[0].played_ms, 25_000, "20 s + 5 s, pause excluded");
        assert_eq!(recs[0].game.as_deref(), Some("Deadlock"));
        assert_eq!(recs[0].utc_offset_min, 60);
        assert_eq!(recs[1].video_id.as_str(), "c");
        assert_eq!(recs[1].played_ms, 32_000);
        let _ = std::fs::remove_dir_all(store.dir());
    }

    #[test]
    fn recorder_counts_each_repeat_one_replay() {
        let store = temp_store("repeat");
        let mut r = Recorder::new(store.clone(), Arc::new(|| 0));
        let t0 = Instant::now();
        r.handle(Event::StatusChanged { status: PlaybackStatus::Playing }, t0);
        r.handle(Event::TrackChanged { item: Some(item(1, "a", "A")), index: Some(0) }, t0);
        let restart = || Event::TrackRestarted { item_id: 1, video_id: "a".into() };
        r.handle(restart(), t0 + Duration::from_secs(60));
        r.handle(restart(), t0 + Duration::from_secs(120));
        // A restart of another entry (stale) changes nothing.
        r.handle(Event::TrackRestarted { item_id: 9, video_id: "z".into() }, t0 + Duration::from_secs(130));
        r.handle(Event::Shutdown, t0 + Duration::from_secs(150));
        let mut recs = Vec::new();
        store.for_each_since(0, |rec| recs.push(rec));
        let played: Vec<u64> = recs.iter().map(|r| r.played_ms).collect();
        assert_eq!(played, [60_000, 60_000, 30_000], "one record per replay");
        assert!(recs.iter().all(|r| r.video_id.as_str() == "a"));
        let _ = std::fs::remove_dir_all(store.dir());
    }

    #[test]
    fn report_aggregates() {
        let store = temp_store("rep");
        let now = 1_795_000_000_000u64;
        let rec = |vid: &str, artist: &str, ago_days: u64, ms: u64, game: Option<&str>| ListenRecord {
            at_ms: now - ago_days * DAY_MS,
            video_id: vid.into(),
            title: vid.to_uppercase(),
            artists: vec![artist.into()],
            played_ms: ms,
            game: game.map(Into::into),
            ..Default::default()
        };
        for r in [
            rec("a", "Alpha", 1, 60_000, Some("Deadlock")),
            rec("a", "Alpha", 2, 60_000, None),
            rec("b", "Beta", 3, 200_000, Some("Deadlock")),
            rec("c", "Gamma", 40, 500_000, None),
        ] {
            store.append(&r).unwrap();
        }
        let week = store.report(StatsRange::Week, now);
        assert_eq!(week.plays, 3);
        assert_eq!(week.total_played_ms, 320_000);
        assert_eq!(week.top_tracks[0].video_id.as_str(), "a", "most plays first");
        assert_eq!(week.top_artists[0].name, "Beta", "most time first");
        assert_eq!(week.by_game.len(), 1);
        assert_eq!(week.by_game[0].played_ms, 260_000);
        assert_eq!(week.by_game[0].top_artist.as_deref(), Some("Beta"));
        assert_eq!(week.by_hour_ms.len(), 24);
        assert_eq!(week.by_hour_ms.iter().sum::<u64>(), 320_000);
        assert_eq!(week.by_day.len(), 3);
        let all = store.report(StatsRange::All, now);
        assert_eq!(all.plays, 4);
        assert_eq!(all.first_play_ms, Some(now - 40 * DAY_MS));
        let _ = std::fs::remove_dir_all(store.dir());
    }
}
