//! Background networking: every daemon call runs on a small worker pool and
//! reports back to the UI thread through [`Msg`]s (the UI never blocks).
//!
//! Two lanes are used: a single-threaded *control* lane for player commands
//! (so volume/seek/transport requests are applied in order) and a 3-thread
//! *fetch* lane for catalog/library/diagnostics requests.

use crate::i18n::tr;
use crate::messages;
use crossbeam_channel::{Receiver, Sender, TrySendError};
use gengfi_client::{Client, ClientEvent};
use gengfi_model::diagnostics::{Diagnostics, ExtensionStatus};
use gengfi_model::paths::AppPaths;
use gengfi_model::service::{AuthStatus, BrowserLoginState, DeviceCode, OAuthPoll};
use gengfi_model::{
    Album, AlbumId, AlbumSummary, Artist, ArtistId, ArtistSummary, Command, HistorySection, Lyrics, Page, Playlist,
    PlaylistId, PlaylistSummary, QueueSnapshot, Result, SearchFilter, SearchResults, SearchSuggestion, Shelf, VideoId,
};
use parking_lot::RwLock;
use std::sync::Arc;
use std::time::Duration;

/// The connected client, shared with worker threads (`None` until connected).
pub type ClientSlot = Arc<RwLock<Option<Client>>>;

/// How long to wait for a freshly started daemon to answer.
const DAEMON_START_TIMEOUT: Duration = Duration::from_secs(15);
const FETCH_WORKERS: usize = 3;
const FETCH_QUEUE: usize = 128;
const CONTROL_QUEUE: usize = 64;
const RESULT_QUEUE: usize = 512;
const WORKER_STACK: usize = 512 * 1024;

/// The continuation a page of a long list was asked with (`None`: its start).
pub type After = Option<String>;

/// Results delivered to the UI thread.
#[derive(Debug)]
pub enum Msg {
    Connected(Client),
    /// Automatic update check finished.
    /// Version of the daemon this window connected to.
    DaemonVersion(String),
    /// The outdated daemon stopped (after an update): connect again.
    DaemonRestarted,
    ConnectFailed(String),
    Event(ClientEvent),
    /// A background request failed; shown as a toast.
    Failure(String),
    /// A playlist was renamed or deleted: the confirmation text, or the error.
    /// A playlist was renamed (`title`) or deleted (`None`); the text says so.
    PlaylistEdited {
        id: PlaylistId,
        title: Option<String>,
        result: Result<String>,
    },
    /// Songs of the blindtest's playlist.
    BlindtestTracks(Result<Vec<gengfi_model::Track>>),
    /// A song was added to a playlist (its title, for the message).
    AddedToPlaylist {
        playlist: PlaylistId,
        title: String,
        result: Result<()>,
    },
    /// A whole album or playlist went to the queue (the service says so itself).
    Enqueued(Result<()>),
    /// A song was removed from a playlist.
    RemovedFromPlaylist {
        playlist: gengfi_model::PlaylistId,
        set_video_id: String,
        result: Result<()>,
    },
    /// A playlist was created with a song.
    PlaylistCreated {
        title: String,
        result: Result<gengfi_model::PlaylistId>,
    },
    /// The listening room's status (after a poll, open, join or leave).
    Room(Result<gengfi_model::api::RoomStatus>),
    /// A song was proposed in the room.
    Proposed(Box<gengfi_model::api::RoomStatus>),
    /// An answer to the "Listen on Geng-fi" popup.
    Listen(crate::views::listen_popup::Answer),
    /// Spectrum levels for the visualizer.
    Spectrum(Result<Vec<f32>>),
    Home(Result<Vec<Shelf>>),
    Search {
        query: String,
        filter: SearchFilter,
        after: After,
        result: Result<SearchResults>,
    },
    Suggestions {
        input: String,
        result: Result<Vec<SearchSuggestion>>,
    },
    Playlist {
        id: PlaylistId,
        after: After,
        result: Result<Playlist>,
    },
    Album {
        id: AlbumId,
        result: Result<Album>,
    },
    Artist {
        id: ArtistId,
        result: Result<Artist>,
    },
    LibraryPlaylists {
        after: After,
        result: Result<Page<PlaylistSummary>>,
    },
    Liked {
        after: After,
        result: Result<Playlist>,
    },
    LibraryAlbums {
        after: After,
        result: Result<Page<AlbumSummary>>,
    },
    LibraryArtists {
        after: After,
        result: Result<Page<ArtistSummary>>,
    },
    History(Result<Vec<HistorySection>>),
    Queue(Result<QueueSnapshot>),
    /// Snapshot asked for to catch up with missed events.
    Resync {
        mark: crate::state::ResyncMark,
        result: Result<Box<gengfi_model::PlayerSnapshot>>,
    },
    Lyrics {
        video_id: VideoId,
        result: Result<Option<Lyrics>>,
    },
    /// The lyrics versions of a song ("Wrong lyrics?" menu).
    LyricsVersions {
        video_id: VideoId,
        result: Result<gengfi_model::LyricsVersions>,
    },
    /// The translation settings (`saved`: the answer to a change).
    TranslationSettings {
        result: Result<gengfi_model::LyricsTranslationSettings>,
        saved: bool,
    },
    /// The local library's state.
    LocalStatus(Result<gengfi_model::LocalLibraryStatus>),
    /// The local library's tracks.
    LocalTracks(Result<Vec<gengfi_model::Track>>),
    /// The song's lyrics in the interface's language.
    LyricsTranslation {
        video_id: VideoId,
        lang: String,
        result: Result<gengfi_model::LyricsTranslation>,
    },
    /// A saved lyrics choice and the song's lyrics that follow it.
    LyricsChoice {
        video_id: VideoId,
        result: Result<(gengfi_model::LyricsChoice, Option<Lyrics>)>,
    },
    Auth(Result<AuthStatus>),
    OAuthStarted(Result<DeviceCode>),
    OAuthPolled(Result<OAuthPoll>),
    /// Browser sign-in state (start / status / cancel responses).
    BrowserLogin(Result<BrowserLoginState>),
    /// `open_url` through the daemon; on failure the GUI opens `url` itself.
    UrlOpened {
        url: String,
        result: Result<()>,
    },
    Diagnostics(Result<Diagnostics>),
    Stats {
        range: gengfi_model::StatsRange,
        result: Result<gengfi_model::StatsReport>,
    },
    Blocklist(Result<gengfi_model::Blocklist>),
    Extensions(Result<Vec<ExtensionStatus>>),
    /// Game companion settings (`saved` = answer to a save).
    Companion {
        saved: bool,
        result: Result<crate::views::extensions::CompanionDoc>,
    },
    /// Game companion status (game mode badge and toasts).
    GameStatus(Result<crate::game_mode::StatusDoc>),
    /// Now-playing files status (`saved` = answer to a save).
    NowPlaying {
        saved: bool,
        result: Result<crate::views::extensions::NowPlayingDoc>,
    },
    /// Offline playlists status (`done` = toast text of a finished action).
    Offline {
        done: Option<String>,
        result: Result<crate::offline::OfflineDoc>,
    },
    /// Match-aware volume status (`done` = toast text of a finished install / removal).
    Gsi {
        done: Option<String>,
        result: Result<crate::views::extensions::GsiDoc>,
    },
    /// Rocket League Stats API state, setup or undo (`done` = toast on success).
    Rocket {
        done: Option<String>,
        result: Result<crate::views::extensions::RocketDoc>,
    },
    /// Game companion status (the live voice-chat line).
    CompanionStatus(Result<crate::views::extensions::CompanionStatusDoc>),
    /// Discord status extension settings and connection (`saved` = answer to a save).
    Discord {
        saved: bool,
        result: Result<crate::views::extensions::DiscordDoc>,
    },
    /// Anonymous usage count switch (`saved` = answer to a switch change).
    Scrobble(Result<crate::views::scrobble::ScrobbleDoc>),
    UsagePing {
        saved: bool,
        result: Result<crate::views::extensions::UsagePingDoc>,
    },
}

type Job = Box<dyn FnOnce(&Client) -> Option<Msg> + Send>;

/// Handle to the worker pool; owned by the app.
pub struct Net {
    slot: ClientSlot,
    control: Sender<Job>,
    fetch: Sender<Job>,
    results_tx: Sender<Msg>,
    results: Receiver<Msg>,
    ctx: egui::Context,
}

impl Net {
    /// Spawns the worker threads. `ctx` is used to wake the UI when results arrive.
    pub fn new(ctx: egui::Context) -> Self {
        let slot: ClientSlot = Arc::new(RwLock::new(None));
        let (results_tx, results) = crossbeam_channel::bounded(RESULT_QUEUE);
        let (control, control_rx) = crossbeam_channel::bounded::<Job>(CONTROL_QUEUE);
        let (fetch, fetch_rx) = crossbeam_channel::bounded::<Job>(FETCH_QUEUE);
        spawn_worker("gengfi-gui-control", control_rx, slot.clone(), results_tx.clone(), ctx.clone());
        for i in 0..FETCH_WORKERS {
            spawn_worker(
                &format!("gengfi-gui-fetch-{i}"),
                fetch_rx.clone(),
                slot.clone(),
                results_tx.clone(),
                ctx.clone(),
            );
        }
        Self { slot, control, fetch, results_tx, results, ctx }
    }

    /// The shared client slot (for the artwork loader).
    pub fn slot(&self) -> ClientSlot {
        self.slot.clone()
    }

    /// The connected client, if any.
    pub fn client(&self) -> Option<Client> {
        self.slot.read().clone()
    }

    /// Installs (or replaces) the connected client.
    pub fn set_client(&self, client: Option<Client>) {
        *self.slot.write() = client;
    }

    /// Next pending result, if any (non-blocking).
    pub fn try_recv(&self) -> Option<Msg> {
        self.results.try_recv().ok()
    }

    /// A sender for producers outside the pool (event listener).
    pub fn sender(&self) -> Sender<Msg> {
        self.results_tx.clone()
    }

    /// Finds or starts the daemon on a background thread; answers with
    /// [`Msg::Connected`] or [`Msg::ConnectFailed`].
    pub fn connect(&self) {
        let tx = self.results_tx.clone();
        let ctx = self.ctx.clone();
        let spawned =
            std::thread::Builder::new().name("gengfi-gui-connect".into()).stack_size(WORKER_STACK).spawn(move || {
                let msg = match AppPaths::discover()
                    .and_then(|paths| gengfi_client::launch::wait_daemon(&paths, DAEMON_START_TIMEOUT))
                {
                    Ok(client) => Msg::Connected(client),
                    Err(e) => Msg::ConnectFailed(e.message),
                };
                let _ = tx.send(msg);
                ctx.request_repaint();
            });
        if let Err(e) = spawned {
            let _ = self.results_tx.try_send(Msg::ConnectFailed(format!("cannot start a thread: {e}")));
        }
    }

    fn submit(&self, lane: &Sender<Job>, job: Job) {
        match lane.try_send(job) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                let _ = self.results_tx.try_send(Msg::Failure(tr("Too many pending requests, try again").into()));
            }
            Err(TrySendError::Disconnected(_)) => {
                let _ = self.results_tx.try_send(Msg::Failure(tr("Background workers stopped").into()));
            }
        }
    }

    /// Runs a catalog/library request on the fetch lane.
    pub fn fetch(&self, f: impl FnOnce(&Client) -> Msg + Send + 'static) {
        self.submit(&self.fetch, Box::new(move |c| Some(f(c))));
    }

    /// Sends a player command on the ordered control lane; failures become toasts.
    pub fn command(&self, command: Command) {
        self.submit(
            &self.control,
            Box::new(move |c| c.command(&command).err().map(|e| Msg::Failure(messages::error(&e)))),
        );
    }
}

fn spawn_worker(name: &str, jobs: Receiver<Job>, slot: ClientSlot, results: Sender<Msg>, ctx: egui::Context) {
    let spawned = std::thread::Builder::new().name(name.to_owned()).stack_size(WORKER_STACK).spawn(move || {
        // Exits when the `Net` (and thus every job sender) is dropped.
        while let Ok(job) = jobs.recv() {
            let client = slot.read().clone();
            let msg = match client {
                Some(client) => job(&client),
                None => Some(Msg::Failure(
                    tr("Not connected to the Geng-fi service yet. Wait a moment and try again.").into(),
                )),
            };
            if let Some(msg) = msg {
                if results.send(msg).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        }
    });
    if let Err(e) = spawned {
        let _ = results_try_report(&e);
    }
}

/// Thread creation failures are extremely unlikely; they are only logged to stderr
/// (the pool keeps working with fewer threads).
fn results_try_report(e: &std::io::Error) -> std::io::Result<()> {
    use std::io::Write;
    writeln!(std::io::stderr(), "gengfi: cannot spawn a worker thread: {e}")
}
