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
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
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
    /// A playlist of the account was changed.
    PlaylistChanged(Result<(gengfi_model::PlaylistId, crate::playlists::Change)>),
}

pub struct Net {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    pub client: Option<Client>,
    ctx: egui::Context,
    /// Ask the player's state now (after a command).
    poke: Arc<AtomicBool>,
    /// When the screen was last drawn (ms since 1970): no polling unseen.
    drawn: Arc<AtomicU64>,
    polling: bool,
    /// For tests: the commands sent to the player.
    #[cfg(test)]
    pub sent: std::cell::RefCell<Vec<gengfi_model::Command>>,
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

fn now_ms() -> u64 {
    gengfi_model::time::now_ms()
}

impl Net {
    pub fn new(ctx: egui::Context) -> Self {
        let (tx, rx) = channel();
        Self {
            tx,
            rx,
            client: None,
            ctx,
            poke: Arc::new(AtomicBool::new(true)),
            drawn: Arc::new(AtomicU64::new(now_ms())),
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
        self.drawn.store(now_ms(), Ordering::Relaxed);
    }

    /// Ask the player's state at once (something was just changed).
    pub fn poke(&self) {
        self.poke.store(true, Ordering::Relaxed);
    }

    /// Follows the player's state on one thread: asks it every second or so
    /// while the screen is seen, and wakes the interface only when it
    /// changed (not for the position moving on as expected).
    pub fn start_polling(&mut self) {
        let Some(client) = self.client.clone() else { return };
        if std::mem::replace(&mut self.polling, true) {
            return;
        }
        let (tx, ctx, poke, drawn) = (self.tx.clone(), self.ctx.clone(), self.poke.clone(), self.drawn.clone());
        let _ = std::thread::Builder::new().name("gengfi-state".into()).spawn(move || {
            let mut last: Option<(PlayerSnapshot, Instant)> = None;
            let mut next = Instant::now();
            loop {
                std::thread::sleep(Duration::from_millis(40));
                let poked = poke.swap(false, Ordering::Relaxed);
                let seen = now_ms().saturating_sub(drawn.load(Ordering::Relaxed)) < 8_000;
                if !poked && (Instant::now() < next || !seen) {
                    continue;
                }
                let Ok(state) = client.state() else {
                    next = Instant::now() + Duration::from_millis(1500);
                    continue;
                };
                let playing = state.status == PlaybackStatus::Playing;
                next = Instant::now() + Duration::from_millis(if playing { 1000 } else { 1500 });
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
        let poke = self.poke.clone();
        self.fetch(move |c| {
            let done = c.command(&command);
            poke.store(true, Ordering::Relaxed);
            Msg::Done(done)
        });
    }

    pub fn poll(&self) -> Vec<Msg> {
        self.rx.try_iter().collect()
    }
}
