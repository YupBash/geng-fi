//! Talks to the engine: each request runs on its own thread and comes back as
//! a [`Msg`] read by the interface on its next frame.

use crate::app::{Detail, DetailKey};
use gengfi_client::Client;
use gengfi_model::PlaybackStatus;
use gengfi_model::service::AuthStatus;
use gengfi_model::{
    AlbumSummary, ArtistSummary, HistorySection, Lyrics, Page, PlayerSnapshot, PlaylistSummary, QueueSnapshot, Result,
    SearchFilter, SearchResults, Shelf, StatsRange, StatsReport, VideoId,
};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub enum Msg {
    State(Result<Box<PlayerSnapshot>>),
    Home(Result<Vec<Shelf>>),
    Search {
        query: String,
        filter: SearchFilter,
        /// The page asked for, after the first one.
        next: Option<String>,
        result: Result<Box<SearchResults>>,
    },
    Playlists(Result<Page<PlaylistSummary>>),
    Albums(Result<Page<AlbumSummary>>),
    Artists(Result<Page<ArtistSummary>>),
    History(Result<Vec<HistorySection>>),
    Stats(StatsRange, Result<StatsReport>),
    Queue(Result<QueueSnapshot>),
    Lyrics {
        id: VideoId,
        result: Result<Option<Lyrics>>,
    },
    /// A playlist, an album or an artist.
    Detail {
        key: DetailKey,
        result: Result<Detail>,
    },
    Auth(Result<AuthStatus>),
    Art {
        url: String,
        /// The size asked for (one of the cover sizes in `art`).
        size: u32,
        image: Option<(egui::ColorImage, egui::Color32)>,
    },
    /// Whether a song is liked (asked when it starts).
    Like {
        id: VideoId,
        result: Result<Option<gengfi_model::LikeStatus>>,
    },
    /// A command or an action finished (errors are shown).
    Done(Result<()>),
    /// Signed in from the sign-in page.
    SignedIn(Result<AuthStatus>),
    /// The song's lyrics in the phone's language.
    Translation {
        id: VideoId,
        result: Result<gengfi_model::LyricsTranslation>,
    },
    /// How lyrics are translated (`saved`: the answer to a change).
    TranslationSettings {
        result: Result<gengfi_model::LyricsTranslationSettings>,
        saved: bool,
    },
    /// The music files of the phone.
    LocalStatus(Result<gengfi_model::LocalLibraryStatus>),
    /// Offline playlists status (`done` = message of a finished action).
    Offline {
        done: Option<String>,
        result: Result<crate::offline::OfflineDoc>,
    },
    LocalTracks(Result<Vec<gengfi_model::Track>>),
    /// The song of a link that was shared or pasted.
    Shared(Result<Box<gengfi_model::Track>>),
    /// The listening room (`turn`: which one it was asked about).
    Room {
        turn: u64,
        asked: crate::views::together::Asked,
        result: Result<Box<gengfi_model::api::RoomStatus>>,
    },
    /// The songs and artists never to play.
    Blocked(Result<gengfi_model::Blocklist>),
    Scrobble(Result<crate::views::scrobble::ScrobbleDoc>),
    /// A playlist of the account was changed.
    PlaylistChanged(Result<(gengfi_model::PlaylistId, crate::playlists::Change)>),
}

pub struct Net {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    pub client: Option<Client>,
    ctx: egui::Context,
    follow: Arc<Follow>,
    polling: bool,
    /// For tests: the commands sent to the player.
    #[cfg(test)]
    pub sent: std::cell::RefCell<Vec<gengfi_model::Command>>,
}

/// What the thread following the player waits for. It sleeps for good while the
/// screen isn't seen: a phone in a pocket has nothing to redraw.
#[derive(Default)]
struct Follow {
    wanted: Mutex<Wanted>,
    changed: Condvar,
}

#[derive(Default)]
struct Wanted {
    /// Ask the player's state now (after a command).
    poke: bool,
    /// When the screen was last drawn.
    drawn: Option<Instant>,
    /// The interface is gone.
    closed: bool,
}

/// A screen not drawn for this long isn't seen.
const UNSEEN: Duration = Duration::from_secs(8);

impl Follow {
    fn change(&self, change: impl FnOnce(&mut Wanted)) {
        change(&mut self.wanted.lock().unwrap_or_else(|e| e.into_inner()));
        self.changed.notify_all();
    }

    /// Waits until the state is to be asked (`next` at the earliest, or at
    /// once when poked: true then); `None` when the interface is gone.
    fn wait(&self, next: Instant) -> Option<bool> {
        let mut wanted = self.wanted.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if wanted.closed {
                return None;
            }
            if std::mem::take(&mut wanted.poke) {
                return Some(true);
            }
            let now = Instant::now();
            wanted = if wanted.drawn.is_none_or(|at| at.elapsed() >= UNSEEN) {
                self.changed.wait(wanted).unwrap_or_else(|e| e.into_inner())
            } else if now >= next {
                return Some(false);
            } else {
                self.changed.wait_timeout(wanted, next - now).unwrap_or_else(|e| e.into_inner()).0
            };
        }
    }
}

type Job = Box<dyn FnOnce() + Send>;

/// A few threads kept for every request (starting one per request costs
/// on a small phone).
fn pool() -> &'static Mutex<Sender<Job>> {
    static POOL: OnceLock<Mutex<Sender<Job>>> = OnceLock::new();
    POOL.get_or_init(|| {
        let (tx, rx) = channel::<Job>();
        let rx = Arc::new(Mutex::new(rx));
        for i in 0..4 {
            let rx = rx.clone();
            let _ = std::thread::Builder::new().name(format!("gengfi-net-{i}")).spawn(move || {
                loop {
                    let job = rx.lock().unwrap_or_else(|e| e.into_inner()).recv();
                    match job {
                        Ok(job) => job(),
                        Err(_) => return,
                    }
                }
            });
        }
        Mutex::new(tx)
    })
}

impl Net {
    pub fn new(ctx: egui::Context) -> Self {
        let (tx, rx) = channel();
        Self {
            tx,
            rx,
            client: None,
            ctx,
            follow: Arc::new(Follow {
                wanted: Mutex::new(Wanted { poke: true, ..Default::default() }),
                ..Default::default()
            }),
            polling: false,
            #[cfg(test)]
            sent: Default::default(),
        }
    }

    /// Runs `job` with the engine's client on a worker (nothing before it is reachable).
    pub fn fetch(&self, job: impl FnOnce(&Client) -> Msg + Send + 'static) {
        let Some(client) = self.client.clone() else { return };
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let _ = pool().lock().unwrap_or_else(|e| e.into_inner()).send(Box::new(move || {
            let msg = job(&client);
            let _ = tx.send(msg);
            ctx.request_repaint();
        }));
    }

    /// The screen was drawn: the player's state is worth following.
    pub fn drawn(&self) {
        let mut wanted = self.follow.wanted.lock().unwrap_or_else(|e| e.into_inner());
        let unseen = wanted.drawn.replace(Instant::now()).is_none_or(|at| at.elapsed() >= UNSEEN);
        if unseen {
            self.follow.changed.notify_all();
        }
    }

    /// Follows the player's state on one thread: asks it every second or so
    /// while the screen is seen, and wakes the interface only when it
    /// changed (not for the position moving on as expected).
    pub fn start_polling(&mut self) {
        let Some(client) = self.client.clone() else { return };
        if std::mem::replace(&mut self.polling, true) {
            return;
        }
        let (tx, ctx, follow) = (self.tx.clone(), self.ctx.clone(), self.follow.clone());
        let _ = std::thread::Builder::new().name("gengfi-state".into()).spawn(move || {
            let mut last: Option<(PlayerSnapshot, Instant)> = None;
            let mut next = Instant::now();
            while let Some(poked) = follow.wait(next) {
                let Ok(state) = client.state() else {
                    next = Instant::now() + Duration::from_millis(1500);
                    continue;
                };
                next = Instant::now()
                    + Duration::from_millis(match state.status {
                        // A song about to start: heard and seen together.
                        PlaybackStatus::Loading | PlaybackStatus::Buffering => 300,
                        PlaybackStatus::Playing => 1000,
                        _ => 1500,
                    });
                let changed = match &last {
                    None => true,
                    Some((old, at)) => {
                        let plain =
                            |s: &PlayerSnapshot| PlayerSnapshot { position_ms: 0, captured_at_ms: 0, ..s.clone() };
                        let expected = old.position_ms
                            + if old.status == PlaybackStatus::Playing { at.elapsed().as_millis() as u64 } else { 0 };
                        plain(old) != plain(&state) || state.position_ms.abs_diff(expected) > 1500
                    }
                };
                if changed || poked {
                    last = Some((state.clone(), Instant::now()));
                    if tx.send(Msg::State(Ok(Box::new(state)))).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            }
        });
    }

    /// What a worker thread needs to answer like [`Net::fetch`].
    pub fn parts(&self) -> Option<(Client, Sender<Msg>, egui::Context)> {
        Some((self.client.clone()?, self.tx.clone(), self.ctx.clone()))
    }

    /// For tests: an answer of the engine.
    #[cfg(test)]
    pub fn answer(&self, msg: Msg) {
        let _ = self.tx.send(msg);
    }

    pub fn command(&self, command: gengfi_model::Command) {
        #[cfg(test)]
        self.sent.borrow_mut().push(command.clone());
        let follow = self.follow.clone();
        self.fetch(move |c| {
            let done = c.command(&command);
            follow.change(|w| w.poke = true);
            Msg::Done(done)
        });
    }

    pub fn poll(&self) -> Vec<Msg> {
        self.rx.try_iter().collect()
    }
}

/// The window was closed (the music may go on): its threads end with it.
impl Drop for Net {
    fn drop(&mut self) {
        self.follow.change(|w| w.closed = true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_player_is_followed_only_while_the_screen_is_seen() {
        let follow = Arc::new(Follow::default());
        let (tx, asked) = channel();
        let thread = std::thread::spawn({
            let follow = follow.clone();
            move || {
                while let Some(poked) = follow.wait(Instant::now()) {
                    let _ = tx.send(poked);
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        });
        let a_moment = Duration::from_millis(60);
        assert!(asked.recv_timeout(a_moment).is_err(), "nothing drawn yet");
        follow.change(|w| w.poke = true);
        assert_eq!(asked.recv_timeout(Duration::from_secs(5)), Ok(true), "a command was sent");
        assert!(asked.recv_timeout(a_moment).is_err(), "once");
        follow.change(|w| w.drawn = Some(Instant::now()));
        assert_eq!(asked.recv_timeout(Duration::from_secs(5)), Ok(false), "on screen");
        follow.change(|w| w.closed = true);
        thread.join().unwrap();
    }
}
