//! Talks to the engine: each request runs on its own thread and comes back as
//! a [`Msg`] read by the interface on its next frame.

use gengfi_client::Client;
use gengfi_model::service::AuthStatus;
use gengfi_model::{
    Album, AlbumSummary, Artist, ArtistSummary, HistorySection, Lyrics, Page, PlayerSnapshot, Playlist,
    PlaylistSummary, QueueSnapshot, Result, SearchResults, Shelf, StatsReport, VideoId,
};
use std::sync::mpsc::{Receiver, Sender, channel};

pub enum Msg {
    State(Result<PlayerSnapshot>),
    Home(Result<Vec<Shelf>>),
    Search {
        query: String,
        result: Result<SearchResults>,
    },
    Playlists(Result<Page<PlaylistSummary>>),
    Albums(Result<Page<AlbumSummary>>),
    Artists(Result<Page<ArtistSummary>>),
    History(Result<Vec<HistorySection>>),
    Stats(Result<StatsReport>),
    Queue(Result<QueueSnapshot>),
    Lyrics {
        id: VideoId,
        result: Result<Option<Lyrics>>,
    },
    Liked(Result<Playlist>),
    Playlist(Result<Playlist>),
    Album(Result<Album>),
    Artist(Result<Artist>),
    Auth(Result<AuthStatus>),
    Art {
        url: String,
        image: Option<(egui::ColorImage, egui::Color32)>,
    },
    /// A command or an action finished (errors are shown).
    Done(Result<()>),
    /// Signed in from the sign-in page.
    SignedIn(Result<AuthStatus>),
}

pub struct Net {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    pub client: Option<Client>,
    ctx: egui::Context,
}

impl Net {
    pub fn new(ctx: egui::Context) -> Self {
        let (tx, rx) = channel();
        Self { tx, rx, client: None, ctx }
    }

    /// Runs `job` on a thread with the engine's client (nothing before it is reachable).
    pub fn fetch(&self, job: impl FnOnce(&Client) -> Msg + Send + 'static) {
        let Some(client) = self.client.clone() else { return };
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let msg = job(&client);
            let _ = tx.send(msg);
            ctx.request_repaint();
        });
    }

    /// What a worker thread needs to answer like [`Net::fetch`].
    pub fn parts(&self) -> Option<(Client, Sender<Msg>, egui::Context)> {
        Some((self.client.clone()?, self.tx.clone(), self.ctx.clone()))
    }

    pub fn command(&self, command: gengfi_model::Command) {
        self.fetch(move |c| Msg::Done(c.command(&command)));
    }

    pub fn poll(&self) -> Vec<Msg> {
        self.rx.try_iter().collect()
    }
}
