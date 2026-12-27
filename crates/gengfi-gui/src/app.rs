//! Application state and the per-frame message loop.
//!
//! Each frame: drain worker results and daemon events ([`GengfiApp::logic`]),
//! map shortcuts to actions, draw the layout (views emit [`Intent`]s), then
//! apply the intents. Repaints happen only on input, events, or timers
//! (250 ms while playing and visible, 2 s for Diagnostics, debounce/toasts).

use crate::artwork::ArtworkCache;
use crate::i18n::{tr, trf};
use crate::messages;
use crate::nav::{NavHistory, Route};
use crate::net::{Msg, Net};
use crate::paging;
use crate::places::{Place, PlaceKind};
use crate::prefs::GuiPrefs;
use crate::shortcuts::{self, Action};
use crate::state::{LikeOverrides, PlayerState};
use crate::theme::transition::Transition;
use crate::theme::{self, FontReport, Icon, Palette, palette};
use crate::views::artist::ArtistPage;
use crate::views::collection::{AlbumPage, PlaylistPage};
use crate::views::connect::{self, Phase};
use crate::views::diagnostics::{DiagnosticsPage, GuiStats};
use crate::views::extensions::ExtensionsPage;
use crate::views::home::HomePage;
use crate::views::import::ImportDialog;
use crate::views::library::{LibraryPages, Shelf};
use crate::views::now_playing::NowPlayingPage;
use crate::views::player_bar::{self, BarState, MiniAction};
use crate::views::queue::QueueView;
use crate::views::search::SearchPage;
use crate::views::settings::{DaemonInfo, SettingsPage};
use crate::views::stats::StatsPage;
use crate::views::{Collection, Cx, Intent, ListKey, MAX_ADHOC_TRACKS, queueable, sidebar};
use crate::widgets::buttons;
use crate::widgets::toast::{ToastKind, Toasts};
use egui::{Align, CentralPanel, Frame, Layout, Margin, Panel, ScrollArea, Stroke, Ui, ViewportCommand, WindowLevel};
use gengfi_client::{ClientEvent, ListenerHandle};
use gengfi_model::paths::AppPaths;
use gengfi_model::{Command, Event, PlaybackStatus};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Repaint period while audio plays (progress bar / lyrics).
const PLAYING_REPAINT: Duration = Duration::from_millis(250);
/// Size of the window in mini mode.
const MINI_SIZE: egui::Vec2 = egui::vec2(440.0, 150.0);
/// Minimum size of the full window (the sidebar collapses below 900 points).
pub const MIN_SIZE: egui::Vec2 = egui::vec2(720.0, 540.0);
/// Default size of the full window.
pub const DEFAULT_SIZE: egui::Vec2 = egui::vec2(1280.0, 800.0);
const VOLUME_STEP: i8 = 5;
const SEEK_STEP_MS: i64 = 10_000;

/// Connection state with the daemon.
#[derive(Debug)]
enum Conn {
    Connecting,
    Offline(String),
    Online,
}

/// Every page's state.
#[derive(Debug, Default)]
struct Pages {
    home: HomePage,
    search: SearchPage,
    playlist: PlaylistPage,
    album: AlbumPage,
    artist: ArtistPage,
    library: LibraryPages,
    queue: QueueView,
    now_playing: NowPlayingPage,
    local: crate::views::local::LocalPage,
    settings: SettingsPage,
    extensions: ExtensionsPage,
    diagnostics: DiagnosticsPage,
    stats: StatsPage,
    welcome: crate::views::welcome::WelcomePage,
    /// The playlist import: its form and, while it runs, its progress panel over every page.
    importer: ImportDialog,
    /// The rename / cover / delete dialog of a playlist.
    playlist_edit: Option<crate::views::playlist_edit::EditDialog>,
    /// The visualizer window, while open.
    visualizer: crate::views::visualizer::VisualizerPage,
    together: crate::views::together::TogetherPage,
    /// The question a "Listen on Geng-fi" link opened.
    listen: Option<crate::views::listen_popup::ListenPopup>,
    /// "What's new", at the first start after an update.
    whats_new: Option<crate::views::whats_new::WhatsNew>,
    blindtest: Option<crate::views::blindtest::Blindtest>,
    /// A blindtest asked from a menu, started on the next frame (it needs a `Cx`).
    blindtest_request: Option<(gengfi_model::PlaylistId, String)>,
    /// The blindtest's songs, handed over on the next frame.
    blindtest_tracks: Option<gengfi_model::Result<Vec<gengfi_model::Track>>>,
}

/// The eframe application.
pub struct GengfiApp {
    ctx: egui::Context,
    net: Net,
    art: ArtworkCache,
    listener: Option<ListenerHandle>,
    conn: Conn,
    link_down_since: Option<Instant>,
    daemon: DaemonInfo,
    player: PlayerState,
    likes: LikeOverrides,
    nav: NavHistory,
    route_changed: bool,
    page_scroll: crate::page_scroll::PageScroll,
    toasts: Toasts,
    bar: BarState,
    queue_open: bool,
    /// The mini player is open: a small window of its own, next to this one.
    mini: bool,
    /// Keys pressed in the mini player, applied with the main window's next.
    mini_actions: Vec<shortcuts::Action>,
    /// Where the mini player opened (moving it afterwards is the window's own business).
    mini_start: Option<[f32; 2]>,
    prefs: GuiPrefs,
    prefs_path: Option<PathBuf>,
    /// Displayed palette (fades on theme and accent changes).
    palette: Transition,
    /// Last accent taken from artwork (kept while the next track's art loads).
    artwork_accent: egui::Color32,
    /// The background image's texture, with the path it was loaded from.
    /// The user's playlists, for "Add to playlist" (follows the library page).
    my_playlists: crate::state::Loadable<Vec<gengfi_model::PlaylistSummary>>,
    background: Option<((String, egui::Color32), Option<egui::TextureHandle>)>,
    glass: crate::glass::Glass,
    /// When the page on screen opened: it fades in.
    page_since: Instant,
    pages: Pages,
    fonts: FontReport,
    intents: Vec<Intent>,
    window_title: String,
    offline: crate::offline::OfflineState,
    update: crate::updater::UpdateState,
    update_reenabled: bool,
    /// Playback was running when the outdated service was restarted: play again.
    resume_after_restart: bool,
    game_mode: crate::game_mode::GameMode,
    /// The keyboard shortcuts window is open.
    shortcuts_open: bool,
}

impl GengfiApp {
    /// Creates the app, applies the theme and starts connecting to the daemon.
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        prefs: GuiPrefs,
        prefs_path: Option<PathBuf>,
        update: crate::updater::UpdateState,
    ) -> Self {
        let app = Self::unconnected(cc, prefs, prefs_path, update);
        app.net.connect();
        app
    }

    /// The app before it looks for the daemon.
    fn unconnected(
        cc: &eframe::CreationContext<'_>,
        mut prefs: GuiPrefs,
        prefs_path: Option<PathBuf>,
        update: crate::updater::UpdateState,
    ) -> Self {
        let version = env!("CARGO_PKG_VERSION");
        let screenshots = std::env::var_os("GENGFI_START_PAGE").is_some();
        let whats_new = (!screenshots
            && crate::views::whats_new::should_show(prefs.seen_version.as_deref(), prefs.welcome_done, version))
        .then(|| crate::views::whats_new::WhatsNew::new(&cc.egui_ctx, version, prefs.seen_version.as_deref()));
        let record_version = prefs.seen_version.as_deref() != Some(version);
        prefs.seen_version = Some(version.to_owned());
        let ctx = cc.egui_ctx.clone();
        let initial = Palette::new(prefs.theme, prefs.accent.fixed().unwrap_or(palette::GHOST));
        let fonts = theme::install(&ctx, &initial);
        crate::custom::set_corners(prefs.corners);
        crate::custom::set_motion_and_density(&ctx, prefs.motion, prefs.density);
        ctx.set_zoom_factor(f32::from(prefs.ui_scale) / 100.0);
        let net = Net::new(ctx.clone());
        let art = ArtworkCache::new(ctx.clone(), net.slot());
        let daemon = DaemonInfo {
            config_file: AppPaths::discover().ok().map(|p| p.config_file().display().to_string()),
            ..Default::default()
        };
        let app = Self {
            ctx,
            net,
            art,
            listener: None,
            conn: Conn::Connecting,
            link_down_since: None,
            daemon,
            player: PlayerState::default(),
            likes: LikeOverrides::default(),
            nav: NavHistory::new(crate::nav::start_page()),
            route_changed: true,
            page_scroll: Default::default(),
            toasts: Toasts::default(),
            bar: BarState::default(),
            queue_open: false,
            mini: false,
            mini_actions: Vec::new(),
            mini_start: None,
            prefs,
            prefs_path,
            palette: Transition::new(initial),
            artwork_accent: palette::GHOST,
            background: None,
            glass: Default::default(),
            page_since: Instant::now(),
            my_playlists: Default::default(),
            pages: Pages::default(),
            fonts,
            // `GENGFI_START_PAGE=mini` opens the mini player (README screenshots).
            intents: match std::env::var("GENGFI_START_PAGE").unwrap_or_default().trim() {
                "mini" => vec![Intent::ToggleMini],
                page if page.starts_with("blindtest:") => vec![Intent::StartBlindtest(
                    gengfi_model::PlaylistId::new(&page["blindtest:".len()..]),
                    tr("Blindtest").to_owned(),
                )],
                _ => Vec::new(),
            },
            window_title: String::new(),
            offline: Default::default(),
            update,
            update_reenabled: false,
            resume_after_restart: false,
            game_mode: Default::default(),
            shortcuts_open: false,
        };
        let mut app = app;
        if let crate::updater::UpdateState::Done(crate::updater::Outcome::Available(v)) = &app.update {
            let text = trf("Geng-fi {version} is out: see Settings, Updates", &[("version", v)]);
            app.toast(ToastKind::Info, text);
        }
        app.pages.whats_new = whats_new;
        if record_version {
            app.save_prefs();
        }
        app
    }

    fn toast(&mut self, kind: ToastKind, text: impl Into<String>) {
        self.toasts.push(kind, text, Instant::now());
    }

    // ---- messages ---------------------------------------------------------------

    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Connected(client) => {
                self.daemon.base_url = client.base_url().to_owned();
                self.daemon.overlay_url = client.overlay_url();
                self.daemon.remote_url = client.remote_url();
                self.net.set_client(Some(client.clone()));
                let tx = self.net.sender();
                let ctx = self.ctx.clone();
                let dropped = self.player.dropped_events();
                self.listener = Some(gengfi_client::spawn_event_listener(client, move |event| {
                    // Never block the listener: drop events if the UI is far
                    // behind (it catches up with a snapshot).
                    if tx.try_send(Msg::Event(event)).is_err() {
                        dropped.fetch_add(1, std::sync::atomic::Ordering::Release);
                    }
                    ctx.request_repaint();
                }));
                self.conn = Conn::Online;
                self.offline.reset();
                self.net.fetch(|c| match c.health() {
                    Ok(h) => Msg::DaemonVersion(h.version),
                    Err(_) => Msg::DaemonVersion(String::new()),
                });
                self.link_down_since = None;
                self.game_mode.on_connected(Instant::now());
                if std::mem::take(&mut self.resume_after_restart) {
                    self.net.command(gengfi_model::Command::Play);
                }
                self.pages.settings.refresh_auth(&self.net);
                let route = self.nav.current().clone();
                self.enter(&route, false);
            }
            Msg::ConnectFailed(reason) => self.conn = Conn::Offline(reason),
            Msg::Event(ClientEvent::Connected) => self.link_down_since = None,
            Msg::Event(ClientEvent::Disconnected(_)) => {
                self.link_down_since.get_or_insert_with(Instant::now);
            }
            Msg::Event(ClientEvent::Event(event)) => self.on_event(*event),
            Msg::Failure(e) => {
                self.player.not_answered();
                self.toast(ToastKind::Error, e);
            }
            Msg::BlindtestTracks(result) => self.pages.blindtest_tracks = Some(result),
            Msg::Spectrum(result) => self.pages.visualizer.apply(result),
            Msg::Room(result) => self.pages.together.apply(result),
            Msg::Proposed(status) => {
                self.pages.together.apply(Ok(*status));
                self.toast(ToastKind::Info, tr("Proposed to the room"));
            }
            Msg::Listen(answer) => {
                use crate::views::listen_popup::Next;
                match self.pages.listen.as_mut().map_or(Next::Stay, |p| p.apply(answer)) {
                    Next::Stay => {}
                    Next::Close => self.pages.listen = None,
                    Next::ShowRoom(status) => {
                        self.pages.listen = None;
                        self.pages.together.apply(Ok(*status));
                        self.intents.push(Intent::Navigate(Route::Together));
                    }
                }
            }
            Msg::PlaylistEdited { id, title, result } => match result {
                Ok(text) => {
                    crate::places::playlist_edited(&mut self.prefs, id.as_str(), title.as_deref());
                    self.save_prefs();
                    self.toast(ToastKind::Info, text);
                    self.pages.library.reload(Shelf::Playlists, &self.net);
                    self.playlist_changed(None);
                }
                Err(e) => self.toast(ToastKind::Error, messages::error(&e)),
            },
            Msg::Home(result) => self.pages.home.shelves = crate::state::Loadable::from_result(result),
            Msg::Search { query, filter, after, result } => {
                if let Some(e) = self.pages.search.apply_results(query, filter, after, result) {
                    self.toast(ToastKind::Error, messages::error(&e));
                }
            }
            Msg::Suggestions { input, result } => self.pages.search.apply_suggestions(input, result),
            Msg::Playlist { id, after, result } => {
                if let Some(e) = self.pages.playlist.apply(&id, after, result) {
                    self.toast(ToastKind::Error, messages::error(&e));
                }
            }
            Msg::Album { id, result } => self.pages.album.apply(&id, result),
            Msg::Artist { id, result } => self.pages.artist.apply(&id, result),
            msg @ (Msg::LibraryPlaylists { .. }
            | Msg::LibraryAlbums { .. }
            | Msg::LibraryArtists { .. }
            | Msg::Liked { .. }
            | Msg::History(_)) => {
                if let Some(e) = self.pages.library.apply(msg, &self.net) {
                    self.toast(ToastKind::Error, messages::error(&e));
                }
                self.sync_my_playlists();
            }
            Msg::AddedToPlaylist { playlist, title, result } => match result {
                Ok(()) => {
                    self.toast(ToastKind::Info, trf("Added to {title}", &[("title", &title)]));
                    self.playlist_changed(Some(&playlist));
                }
                Err(e) => self.toast(
                    ToastKind::Error,
                    trf("Couldn't add to {title}: {error}", &[("title", &title), ("error", &messages::error(&e))]),
                ),
            },
            Msg::RemovedFromPlaylist { playlist, set_video_id, result } => match result {
                Ok(()) => {
                    self.toast(ToastKind::Info, tr("Removed from the playlist"));
                    // Taken out of the page as it is: a reload would scroll back to the top.
                    self.pages.playlist.remove_item(&playlist, &set_video_id);
                }
                Err(e) => self.toast(ToastKind::Error, messages::error(&e)),
            },
            Msg::Enqueued(Ok(())) => {}
            Msg::Enqueued(Err(e)) => self.toast(ToastKind::Error, messages::error(&e)),
            Msg::PlaylistCreated { title, result } => match result {
                Ok(_) => {
                    self.toast(ToastKind::Info, trf("Created {title}", &[("title", &title)]));
                    self.pages.library.reload(Shelf::Playlists, &self.net);
                    self.sync_my_playlists();
                }
                Err(e) => self.toast(ToastKind::Error, messages::error(&e)),
            },
            Msg::Queue(result) => self.pages.queue.apply(result),
            Msg::Resync { mark, result } => {
                if let Ok(snapshot) = result {
                    self.player.resync(*snapshot, mark);
                }
            }
            Msg::Lyrics { video_id, result } => self.pages.now_playing.apply(&video_id, result),
            Msg::LocalStatus(result) => self.pages.local.apply_status(result, &self.net),
            Msg::LocalTracks(result) => self.pages.local.apply_tracks(result),
            Msg::LyricsVersions { video_id, result } => self.pages.now_playing.apply_versions(&video_id, result),
            Msg::LyricsTranslation { video_id, lang, result } => {
                self.pages.now_playing.apply_translation(&video_id, &lang, result)
            }
            Msg::LyricsChoice { video_id, result } => {
                if let Some(e) = self.pages.now_playing.apply_choice(&video_id, result) {
                    self.toast(ToastKind::Error, e);
                }
            }
            Msg::Auth(result) => {
                if let Some(e) = self.pages.settings.apply_auth(result) {
                    self.toast(ToastKind::Error, e);
                }
            }
            Msg::OAuthStarted(result) => {
                if let Some(e) = self.pages.settings.apply_oauth_start(result) {
                    self.toast(ToastKind::Error, e);
                }
            }
            Msg::OAuthPolled(result) => {
                if let Some(m) = self.pages.settings.apply_oauth_poll(result) {
                    self.toast(ToastKind::Info, m);
                }
            }
            Msg::BrowserLogin(result) => match self.pages.settings.apply_browser_login(result) {
                Some(Ok(m)) => self.toast(ToastKind::Info, m),
                Some(Err(e)) => self.toast(ToastKind::Error, e),
                None => {}
            },
            Msg::UrlOpened { url, result } => {
                // The daemon could not open it (older daemon, no shell): open it from here.
                if result.is_err()
                    && let Err(e) = gengfi_win::open_url(&url)
                {
                    self.toast(ToastKind::Error, messages::error(&e));
                }
            }
            Msg::Diagnostics(result) => self.pages.diagnostics.apply(result),
            Msg::Stats { range, result } => self.pages.stats.apply(range, result),
            Msg::Blocklist(result) => self.pages.settings.playback.apply_blocklist(result),
            Msg::Extensions(result) => self.pages.extensions.apply(result),
            Msg::Companion { saved, result } => match self.pages.extensions.apply_companion(saved, result) {
                Some(Ok(m)) => self.toast(ToastKind::Info, m),
                Some(Err(e)) => self.toast(ToastKind::Error, e),
                None => {}
            },
            Msg::GameStatus(result) => {
                if let Some(text) = self.game_mode.apply(result, Instant::now()) {
                    self.toast(ToastKind::Info, text);
                }
            }
            Msg::NowPlaying { saved, result } => match self.pages.extensions.apply_now_playing(saved, result) {
                Some(Ok(m)) => self.toast(ToastKind::Info, m),
                Some(Err(e)) => self.toast(ToastKind::Error, e),
                None => {}
            },
            Msg::DaemonVersion(version) => self.restart_outdated_daemon(&version),
            Msg::DaemonRestarted => self.reconnect(),
            Msg::Offline { done, result } => match self.offline.apply(done, result) {
                Some(Ok(m)) => self.toast(ToastKind::Info, m),
                Some(Err(e)) => self.toast(ToastKind::Error, e),
                None => {}
            },
            Msg::Gsi { done, result } => match self.pages.extensions.apply_gsi(done, result) {
                Some(Ok(m)) => self.toast(ToastKind::Info, m),
                Some(Err(e)) => self.toast(ToastKind::Error, e),
                None => {}
            },
            Msg::Rocket { done, result } => match self.pages.extensions.apply_rocket(done, result) {
                Some(Ok(m)) => self.toast(ToastKind::Info, m),
                Some(Err(e)) => self.toast(ToastKind::Error, e),
                None => {}
            },
            Msg::CompanionStatus(result) => self.pages.extensions.apply_companion_status(result),
            Msg::Discord { saved, result } => match self.pages.extensions.apply_discord(saved, result) {
                Some(Ok(m)) => self.toast(ToastKind::Info, m),
                Some(Err(e)) => self.toast(ToastKind::Error, e),
                None => {}
            },
            Msg::Scrobble(result) => self.pages.settings.scrobble.apply(result),
            Msg::TranslationSettings { result, saved } => self.pages.settings.translation.apply(result, saved),
            Msg::UsagePing { saved, result } => match self.pages.extensions.apply_usage_ping(saved, result) {
                Some(Ok(m)) => self.toast(ToastKind::Info, m),
                Some(Err(e)) => self.toast(ToastKind::Error, e),
                None => {}
            },
        }
    }

    fn on_event(&mut self, event: Event) {
        self.link_down_since = None;
        self.player.apply(&event, gengfi_model::time::now_ms());
        match event {
            Event::LikeChanged { video_id, status } => {
                self.likes.set(video_id, status);
                self.pages.library.liked_changed();
            }
            Event::AuthChanged { status } => {
                if let Some(m) = self.pages.settings.set_auth(status) {
                    self.toast(ToastKind::Error, m);
                }
                // Personalised pages change with the account.
                self.pages.home = HomePage::default();
                self.pages.library = LibraryPages::default();
                self.pages.playlist.changed(None, false, &self.net);
                let route = self.nav.current().clone();
                self.enter(&route, false);
            }
            Event::Error { error, video_id } => {
                self.toast(ToastKind::Error, self.player.explain(&error, video_id.as_ref()))
            }
            Event::Notice { message } => self.toast(ToastKind::Info, messages::notice(&message)),
            Event::SegmentSkipped { from_ms, to_ms, .. } => {
                let secs = to_ms.saturating_sub(from_ms).div_ceil(1000);
                self.toast(ToastKind::Info, trf("Skipped {secs} s of non-music", &[("secs", &secs.to_string())]));
            }
            Event::BlocklistChanged { .. } => self.pages.settings.playback.invalidate_blocklist(),
            Event::GameState { game, running } => {
                if let Some(text) = self.game_mode.on_game_state(&game, running, Instant::now()) {
                    self.toast(ToastKind::Info, text);
                }
            }
            Event::VolumeChanged { .. } => self.game_mode.on_volume_changed(Instant::now()),
            // From a second launch, which read the link already.
            Event::ListenLink { link } => crate::links::opened(link),
            Event::Shutdown => self.go_offline(tr("The Geng-fi service stopped. Click Retry to start it again.")),
            _ => {}
        }
    }

    fn go_offline(&mut self, reason: &str) {
        if let Some(listener) = self.listener.take() {
            listener.stop();
        }
        self.net.set_client(None);
        self.conn = Conn::Offline(reason.to_owned());
    }

    /// After an update the background service may still run the previous
    /// version: when nothing is playing, stop it so the new one starts.
    fn restart_outdated_daemon(&mut self, daemon_version: &str) {
        let ours = env!("CARGO_PKG_VERSION");
        if daemon_version.is_empty() || !crate::updater::is_newer(ours, daemon_version) {
            return;
        }
        // Right after an update the new version must run now (new service
        // features); otherwise a playing service is left alone until later.
        let just_updated =
            matches!(self.update, crate::updater::UpdateState::Done(crate::updater::Outcome::Installed(_)));
        let playing = self.player.snapshot.status == gengfi_model::PlaybackStatus::Playing;
        if playing && !just_updated {
            return;
        }
        // The service saves the queue and position when it stops and restores
        // them paused: resume once the new one answers.
        self.resume_after_restart = playing;
        let Some(client) = self.net.client() else { return };
        let tx = self.net.sender();
        let repaint = self.ctx.clone();
        let _ = std::thread::Builder::new().name("gengfi-daemon-restart".into()).spawn(move || {
            let _ = client.command(&gengfi_model::Command::Shutdown);
            // Wait (bounded) until the old service is gone.
            for _ in 0..50 {
                std::thread::sleep(Duration::from_millis(100));
                if client.health().is_err() {
                    break;
                }
            }
            let _ = tx.send(Msg::DaemonRestarted);
            repaint.request_repaint();
        });
    }

    fn reconnect(&mut self) {
        if let Some(listener) = self.listener.take() {
            listener.stop();
        }
        self.conn = Conn::Connecting;
        self.net.connect();
    }

    // ---- navigation -------------------------------------------------------------

    /// Playlist `id` (`None`: any of them) changed: its page has to show it.
    fn playlist_changed(&mut self, id: Option<&gengfi_model::PlaylistId>) {
        let on_screen = matches!(self.nav.current(), Route::Playlist(_));
        self.pages.playlist.changed(id, on_screen, &self.net);
    }

    /// Starts the loads a page needs when it becomes visible. A page gone
    /// `back` (or forward) to shows as it was left.
    fn enter(&mut self, route: &Route, back: bool) {
        if !matches!(self.conn, Conn::Online) {
            return;
        }
        let p = &mut self.pages;
        let net = &self.net;
        match route {
            Route::Playlist(id) if back && p.playlist.restore(id) => {}
            Route::Album(id) if back && p.album.restore(id) => {}
            Route::Artist(id) if back && p.artist.restore(id) => {}
            Route::Home => p.home.ensure(net),
            Route::LibraryPlaylists => p.library.ensure(Shelf::Playlists, net),
            Route::LikedSongs => p.library.open_liked(back, net),
            Route::LibraryAlbums => p.library.ensure(Shelf::Albums, net),
            Route::LibraryArtists => p.library.ensure(Shelf::Artists, net),
            Route::History => p.library.reload(Shelf::History, net),
            Route::LocalFiles => p.local.ensure(net),
            Route::Playlist(id) => p.playlist.open(id, net),
            Route::Album(id) => p.album.open(id, net),
            Route::Artist(id) => p.artist.open(id, net),
            Route::Settings => {
                p.settings.refresh_auth(net);
                p.settings.playback.invalidate_blocklist();
            }
            Route::Stats => p.stats.load(net),
            Route::Together | Route::Visualizer => {}
            Route::Extensions => {
                p.extensions.reload(net);
                self.offline.reset();
            }
            Route::Diagnostics => p.diagnostics.reload(),
            Route::Search => p.search.request_focus(),
            Route::Queue | Route::NowPlaying => {}
        }
    }

    /// Reloads the current page (F5 / retry buttons).
    fn reload_current(&mut self) {
        let route = self.nav.current().clone();
        let p = &mut self.pages;
        let net = &self.net;
        match &route {
            Route::Home => p.home.load(net),
            Route::Search => p.search.reload(net),
            Route::LibraryPlaylists => p.library.reload(Shelf::Playlists, net),
            Route::LikedSongs => p.library.reload(Shelf::Liked, net),
            Route::LibraryAlbums => p.library.reload(Shelf::Albums, net),
            Route::LibraryArtists => p.library.reload(Shelf::Artists, net),
            Route::History => p.library.reload(Shelf::History, net),
            Route::LocalFiles => p.local.reload(net),
            Route::Playlist(_) => {
                p.playlist.reload(net);
                self.offline.reset();
            }
            Route::Album(_) => p.album.reload(net),
            Route::Artist(_) => p.artist.reload(net),
            Route::Queue => p.queue.invalidate(),
            Route::NowPlaying => {}
            Route::Settings => {
                p.settings.refresh_auth(net);
                p.settings.playback.invalidate_blocklist();
            }
            Route::Stats => p.stats.load(net),
            Route::Together | Route::Visualizer => {}
            Route::Extensions => p.extensions.reload(net),
            Route::Diagnostics => p.diagnostics.reload(),
        }
    }

    fn navigate(&mut self, route: Route) {
        if self.nav.push(route.clone()) {
            self.route_changed = true;
            self.enter(&route, false);
        }
    }

    fn back(&mut self) {
        if self.nav.back() {
            self.revisit();
        }
    }

    fn forward(&mut self) {
        if self.nav.forward() {
            self.revisit();
        }
    }

    /// Shows the page gone back (or forward) to.
    fn revisit(&mut self) {
        self.route_changed = true;
        let route = self.nav.current().clone();
        self.enter(&route, true);
    }

    // ---- actions & intents --------------------------------------------------------

    fn command(&mut self, command: Command) {
        if let Some(why) = self.pages.together.refusal(&command, &self.player.snapshot.settings) {
            self.toast(ToastKind::Info, why);
            return;
        }
        self.player.optimistic(&command, gengfi_model::time::now_ms());
        self.net.command(command);
    }

    /// The album, playlist or artist `command` starts, when its page is loaded.
    fn place_started(&self, command: &Command) -> Option<Place> {
        let (kind, id) = crate::places::started(command)?;
        let p = &self.pages;
        let place = match kind {
            PlaceKind::Album => p.album.place(),
            PlaceKind::Playlist => p.playlist.place(),
            PlaceKind::Artist => p.artist.place(),
        };
        place.filter(|place| place.is(kind, id))
    }

    fn remember(&mut self, place: Place) {
        crate::places::remember(&mut self.prefs, place);
        self.save_prefs();
    }

    fn play_place(&mut self, place: Place) {
        self.command(place.play(false));
        self.remember(place);
    }

    fn toggle_like_current(&mut self) {
        if let Some(track) = self.player.current_track().cloned() {
            self.intents.push(Intent::ToggleLike(Box::new(track)));
        }
    }

    /// Applies keyboard actions; returns the list navigation for the page.
    fn apply_actions(&mut self, actions: Vec<Action>) -> Option<ListKey> {
        let mut list_key = None;
        for action in actions {
            match action {
                Action::TogglePlay => self.command(Command::TogglePlay),
                Action::ToggleMute => self.command(Command::SetMuted { muted: !self.player.snapshot.muted }),
                Action::VolumeUpFine => self.command(Command::ChangeVolume { delta: 1 }),
                Action::VolumeDownFine => self.command(Command::ChangeVolume { delta: -1 }),
                Action::ToggleShuffle => self.command(Command::ToggleShuffle),
                Action::CycleRepeat => self.command(Command::CycleRepeat),
                Action::ShowShortcuts => self.shortcuts_open = !self.shortcuts_open,
                Action::Previous => self.command(Command::Previous),
                Action::Next => self.command(Command::Next),
                Action::SeekBackward => self.command(Command::SeekBy { delta_ms: -SEEK_STEP_MS }),
                Action::SeekForward => self.command(Command::SeekBy { delta_ms: SEEK_STEP_MS }),
                Action::VolumeUp => self.command(Command::ChangeVolume { delta: VOLUME_STEP }),
                Action::VolumeDown => self.command(Command::ChangeVolume { delta: -VOLUME_STEP }),
                Action::ToggleLike => self.toggle_like_current(),
                Action::PlayPin(n) => {
                    if let Some(place) = self.prefs.pinned.get(usize::from(n)).cloned() {
                        self.toast(ToastKind::Info, trf("Playing {title}", &[("title", &place.title)]));
                        self.play_place(place);
                    }
                }
                Action::ToggleQueue => self.queue_open = !self.queue_open,
                Action::ToggleMini => self.set_mini(!self.mini),
                Action::Back => self.back(),
                Action::Forward => self.forward(),
                Action::FocusSearch => {
                    self.pages.search.request_focus();
                }
                Action::Escape => {
                    let ctx = self.ctx.clone();
                    if self.pages.search.in_use(&ctx) || !self.clear_page_search() {
                        self.pages.search.escape(&ctx);
                    }
                }
                Action::Refresh => self.reload_current(),
                Action::SelectUp => list_key = Some(ListKey::Up),
                Action::SelectDown => list_key = Some(ListKey::Down),
                Action::Activate => list_key = Some(ListKey::Activate),
            }
        }
        list_key
    }

    /// Clears the search inside the playlist on screen. Returns `false` if
    /// there was none.
    fn clear_page_search(&mut self) -> bool {
        match self.nav.current() {
            Route::Playlist(_) => self.pages.playlist.sort.clear_search(),
            Route::LikedSongs => self.pages.library.clear_liked_search(),
            _ => false,
        }
    }

    fn apply_intents(&mut self) {
        let intents = std::mem::take(&mut self.intents);
        for intent in intents {
            match intent {
                Intent::Navigate(route) => self.navigate(route),
                Intent::Back => self.back(),
                Intent::Forward => self.forward(),
                Intent::Command(cmd) => {
                    if let Some(place) = self.place_started(&cmd) {
                        self.remember(place);
                    }
                    self.command(cmd);
                }
                Intent::PlayPlace(place) => self.play_place(place),
                Intent::Remember(place) => self.remember(place),
                Intent::ForgetPlace(place) => {
                    self.prefs.recent_places.retain(|p| !p.same(&place));
                    self.save_prefs();
                }
                Intent::SetPinned { place, pinned } => {
                    if crate::places::set_pinned(&mut self.prefs, place, pinned) {
                        self.save_prefs();
                    } else {
                        self.toast(ToastKind::Info, tr("The sidebar is full: unpin something first"));
                    }
                }
                Intent::ToggleLike(track) if track.video_id.is_local() => {
                    self.toast(ToastKind::Info, tr("A file of this computer can't be liked on YouTube Music"));
                }
                Intent::ToggleLike(track) => {
                    let rating = self.likes.toggled(&track);
                    self.likes.set(track.video_id.clone(), rating);
                    let message = if rating == gengfi_model::LikeStatus::Like {
                        self.bar.liked_at = Some(Instant::now());
                        tr("Added to liked songs")
                    } else {
                        tr("Removed from liked songs")
                    };
                    self.toast(ToastKind::Info, message);
                    self.command(Command::Rate { video_id: Some(track.video_id.clone()), rating });
                }
                Intent::Enqueue { what, position } => {
                    self.net.fetch(move |c| Msg::Enqueued(enqueue(c, &what, position)));
                }
                Intent::Toast(text) => self.toast(ToastKind::Info, text),
                Intent::UndoToast { text, undo } => self.toasts.push_undo(text, undo, Instant::now()),
                Intent::OpenSettings(section) => {
                    self.navigate(Route::Settings);
                    self.pages.settings.reveal(section);
                }
                Intent::OpenImport => {
                    self.navigate(Route::LibraryPlaylists);
                    self.pages.importer.open();
                }
                Intent::LoadMyPlaylists => {
                    self.pages.library.ensure(Shelf::Playlists, &self.net);
                    self.sync_my_playlists();
                }
                Intent::AddToPlaylist { playlist, title, video_id } => {
                    self.net.fetch(move |c| Msg::AddedToPlaylist {
                        result: c.add_to_playlist(&playlist, std::slice::from_ref(&video_id)),
                        playlist,
                        title,
                    });
                }
                Intent::RemoveFromPlaylist { playlist, item } => {
                    self.net.fetch(move |c| {
                        let result = remove_from_playlist(c, &playlist, &item);
                        Msg::RemovedFromPlaylist { playlist, set_video_id: item.set_video_id, result }
                    });
                }
                Intent::NewPlaylistWith { title, video_id } => {
                    let request = gengfi_model::service::CreatePlaylist {
                        title: title.clone(),
                        video_ids: vec![video_id],
                        ..Default::default()
                    };
                    self.net.fetch(move |c| Msg::PlaylistCreated { result: c.create_playlist(&request), title });
                }
                Intent::Propose(track) => {
                    let request = gengfi_model::api::RoomSayRequest { track: Some(*track), ..Default::default() };
                    self.net.fetch(move |c| match c.room_say(&request) {
                        Ok(status) => Msg::Proposed(Box::new(status)),
                        Err(e) => Msg::Failure(crate::views::together::explain(&e.message)),
                    });
                }
                Intent::Copy(text) => {
                    self.ctx.copy_text(text);
                    self.toast(ToastKind::Info, tr("Copied to the clipboard"));
                }
                // egui's own `open_url` does nothing here (eframe is built
                // without its `links` feature): the shell opens it.
                Intent::OpenUrl(url) => {
                    if let Err(e) = gengfi_win::open_url(&url) {
                        self.toast(ToastKind::Error, messages::error(&e));
                    }
                }
                Intent::Reload => self.reload_current(),
                Intent::Offline(action) => self.offline.send(&self.net, action),
                Intent::ImportPlaylist => self.pages.importer.open(),
                Intent::EditPlaylist(request) => {
                    self.pages.playlist_edit = Some(crate::views::playlist_edit::EditDialog::new(request));
                }
                Intent::HidePlaylist { id, hidden } => {
                    self.prefs.hidden_playlists.retain(|h| *h != id);
                    if hidden {
                        self.prefs.hidden_playlists.push(id);
                    }
                    self.save_prefs();
                }
                Intent::SetProfilePhoto(path) => {
                    if let Some(old) = std::mem::replace(&mut self.prefs.profile_photo, path)
                        && Some(&old) != self.prefs.profile_photo.as_ref()
                    {
                        let _ = std::fs::remove_file(old);
                    }
                    self.save_prefs();
                }
                Intent::CreateDesktopShortcut => match crate::shortcut::create_on_desktop() {
                    Ok(done) => self.toast(ToastKind::Info, done),
                    Err(e) => self.toast(ToastKind::Error, e),
                },
                Intent::SetBackground(path) => {
                    if let Some(old) = std::mem::replace(&mut self.prefs.background_image, path)
                        && Some(&old) != self.prefs.background_image.as_ref()
                    {
                        let _ = std::fs::remove_file(old);
                    }
                    self.save_prefs();
                }
                Intent::SetPlaylistImage { id, path } => {
                    match path {
                        Some(path) => {
                            self.prefs.playlist_images.insert(id, path);
                        }
                        None => {
                            if let Some(old) = self.prefs.playlist_images.remove(&id) {
                                let _ = std::fs::remove_file(old);
                            }
                        }
                    }
                    self.save_prefs();
                }
                Intent::SetAutoUpdate(on) => {
                    if on && !self.prefs.auto_update {
                        self.update_reenabled = true;
                    }
                    self.prefs.auto_update = on;
                    self.save_prefs();
                }
                Intent::ToggleQueuePanel => self.queue_open = !self.queue_open,
                Intent::Reconnect => self.reconnect(),
                Intent::ToggleMini => self.set_mini(!self.mini),
                Intent::StartBlindtest(id, title) => self.pages.blindtest_request = Some((id, title)),
                Intent::ToggleVisualizer => {
                    if *self.nav.current() == Route::Visualizer {
                        self.intents.push(Intent::Back);
                    } else {
                        self.intents.push(Intent::Navigate(Route::Visualizer));
                    }
                }
                Intent::WelcomeDone => {
                    self.prefs.welcome_done = true;
                    self.save_prefs();
                }
                Intent::SetLanguage(language) => {
                    self.prefs.language = language;
                    crate::i18n::apply(language);
                    self.ctx.request_repaint();
                    self.save_prefs();
                }
                Intent::SetTheme(theme) => {
                    self.prefs.theme = theme;
                    self.ctx.request_repaint();
                    self.save_prefs();
                }
                Intent::SetLyricsTranslate(on) => {
                    self.prefs.lyrics_translate = on;
                    self.save_prefs();
                }
                Intent::SetLyricsRomaji(on) => {
                    self.prefs.lyrics_romaji = on;
                    self.save_prefs();
                }
                Intent::SetLogoNods(on) => {
                    self.prefs.logo_nods = on;
                    self.save_prefs();
                }
                Intent::SetDynamicTheme(on) => {
                    self.prefs.dynamic_theme = on;
                    self.ctx.request_repaint();
                    self.save_prefs();
                }
                Intent::SetAccent(accent) => {
                    self.prefs.accent = accent;
                    self.ctx.request_repaint();
                    self.save_prefs();
                }
                Intent::OpenFolder(folder) => {
                    if let Err(e) = open_folder(&folder) {
                        self.toast(ToastKind::Error, e);
                    }
                }
                Intent::ShowShortcuts => self.shortcuts_open = true,
                Intent::SetVisualizer(style, colors) => {
                    self.prefs.visualizer_style = style;
                    self.prefs.visualizer_colors = colors;
                    self.save_prefs();
                }
                Intent::SetLook(look) => {
                    if look.ui_scale != self.prefs.ui_scale {
                        self.ctx.set_zoom_factor(f32::from(look.ui_scale) / 100.0);
                    }
                    crate::custom::set_corners(look.corners);
                    self.prefs.ui_scale = look.ui_scale;
                    self.prefs.corners = look.corners;
                    self.prefs.cover_style = look.cover_style;
                    self.prefs.seek_shape = look.seek_shape;
                    self.prefs.ambient = look.ambient;
                    self.prefs.cover_tint = look.cover_tint;
                    self.prefs.glass = look.glass;
                    self.prefs.lyrics_size = look.lyrics_size;
                    self.prefs.lyrics_center = look.lyrics_center;
                    self.prefs.motion = look.motion;
                    self.prefs.directx = look.directx;
                    self.prefs.density = look.density;
                    crate::custom::set_motion_and_density(&self.ctx, look.motion, look.density);
                    self.ctx.request_repaint();
                    self.save_prefs();
                }
                Intent::SetBuddy(buddy) => {
                    self.prefs.buddy = buddy;
                    self.ctx.request_repaint();
                    self.save_prefs();
                }
                Intent::SetCustomBuddy(slot) => {
                    self.prefs.buddy = crate::widgets::buddy::Buddy::Custom;
                    self.prefs.custom_buddy = Some(slot);
                    self.ctx.request_repaint();
                    self.save_prefs();
                }
                Intent::SetRecentSearches(searches) => {
                    self.prefs.recent_searches = searches;
                    self.save_prefs();
                }
                Intent::SetCompactSidebar(compact) => {
                    self.prefs.compact_sidebar = compact;
                    self.ctx.request_repaint();
                    self.save_prefs();
                }
            }
        }
    }

    // ---- window -------------------------------------------------------------------

    /// Opens or closes the mini player. The main window stays where it is;
    /// closing the mini player brings it to the front.
    fn set_mini(&mut self, on: bool) {
        if on == self.mini {
            return;
        }
        self.mini = on;
        self.mini_start = self.prefs.mini_position;
        if !on {
            let root = egui::ViewportId::ROOT;
            self.ctx.send_viewport_cmd_to(root, ViewportCommand::Minimized(false));
            self.ctx.send_viewport_cmd_to(root, ViewportCommand::Focus);
        }
        self.save_prefs();
        self.ctx.request_repaint();
    }

    /// Remembers the window geometry (saved on exit and mode switches).
    fn track_geometry(&mut self) {
        let inner = self.ctx.input(|i| i.viewport().inner_rect);
        if let Some(r) = inner.filter(|r| r.width() >= MIN_SIZE.x - 1.0) {
            self.prefs.window_size = Some(r.size().into());
        }
    }

    /// Copies the library's playlists for "Add to playlist".
    fn sync_my_playlists(&mut self) {
        use crate::state::Loadable;
        self.my_playlists = match &self.pages.library.playlists.data {
            Loadable::Idle => Loadable::Idle,
            Loadable::Loading => Loadable::Loading,
            Loadable::Ready(page) => Loadable::Ready(page.items.clone()),
            Loadable::Failed(e) => Loadable::Failed(e.clone()),
        };
    }

    /// The background image's texture, loaded when the setting changes.
    fn background_texture(&mut self) -> Option<egui::TextureHandle> {
        let wanted = (self.prefs.background_image.clone()?, palette::bg());
        if self.background.as_ref().is_none_or(|(key, _)| *key != wanted) {
            let texture =
                std::fs::read(&wanted.0).ok().and_then(|bytes| image::load_from_memory(&bytes).ok()).map(|img| {
                    // Plenty for a window background, and light on memory.
                    let mut img = img.thumbnail(1920, 1200).to_rgba8();
                    veil(&mut img, wanted.1);
                    let size = [img.width() as usize, img.height() as usize];
                    let color = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
                    // Mipmaps: no shimmering when the image is drawn smaller.
                    let options = egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear));
                    self.ctx.load_texture("page-background", color, options)
                });
            self.background = Some((wanted, texture));
        }
        self.background.as_ref().and_then(|(_, t)| t.clone())
    }

    fn save_prefs(&self) {
        if let Some(path) = &self.prefs_path {
            // Preferences are a convenience: a failed write must never disturb playback.
            let _ = self.prefs.save(path);
        }
    }

    /// The accent the palette should fade to.
    fn target_accent(&mut self) -> egui::Color32 {
        if let Some(fixed) = self.prefs.accent.fixed().filter(|_| !self.prefs.dynamic_theme) {
            return fixed;
        }
        let Some(track) = self.player.current_track() else {
            return palette::GHOST;
        };
        match self.art.accent(&track.thumbnails) {
            Some(found) => {
                self.artwork_accent = found.unwrap_or(palette::GHOST);
                self.artwork_accent
            }
            // Keep the previous track's accent until this artwork is decoded.
            None => self.artwork_accent,
        }
    }

    /// Moves the palette towards the current theme and accent, repainting while it fades.
    fn update_palette(&mut self) {
        let now = Instant::now();
        let accent = self.target_accent();
        let mut target = Palette::new(self.prefs.theme, accent);
        // The Ghost violet stands for "no artwork": no tint then.
        if self.prefs.dynamic_theme && self.player.current_track().is_some() && accent != palette::GHOST {
            target.tint(accent);
        }
        if self.prefs.glass {
            target.glass();
        }
        self.palette.retarget(target, now);
        let shown = self.palette.at(now);
        if shown != palette::current() {
            theme::apply_palette(&self.ctx, &shown);
        }
        if self.palette.animating(now) {
            self.ctx.request_repaint();
        }
    }

    fn update_title(&mut self) {
        let title = window_title(self.player.current_track());
        if title != self.window_title {
            self.ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.window_title = title;
        }
    }

    /// Fetches the Game companion status when it is due.
    fn poll_game_mode(&mut self) {
        if !matches!(self.conn, Conn::Online) {
            return;
        }
        let now = Instant::now();
        if self.game_mode.poll(now) {
            self.net.fetch(|c| Msg::GameStatus(c.ext_get(crate::views::extensions::COMPANION_ID, "/status")));
        }
        if let Some(due) = self.game_mode.next_due() {
            self.ctx.request_repaint_after(due.saturating_duration_since(now));
        }
    }

    fn schedule_repaint(&self) {
        let visible = !self.ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        if (visible || self.mini) && self.player.snapshot.status == PlaybackStatus::Playing {
            self.ctx.request_repaint_after(PLAYING_REPAINT);
        }
    }

    // ---- drawing ------------------------------------------------------------------

    fn draw(&mut self, ui: &mut Ui, list_key: Option<ListKey>) {
        let now_ms = gengfi_model::time::now_ms();
        let route = self.nav.current().clone();
        if std::mem::take(&mut self.route_changed) {
            self.page_scroll.go_to(self.nav.scroll(), Instant::now());
            self.page_since = Instant::now();
        }
        let queue_visible = self.queue_open || route == Route::Queue;
        if queue_visible {
            self.pages.queue.ensure(&self.net, self.player.snapshot.queue_version);
        }
        if route == Route::NowPlaying {
            let video = self.player.current_video().cloned();
            self.pages.now_playing.ensure(&self.net, video.as_ref());
        }
        if matches!(self.conn, Conn::Online)
            && matches!(route, Route::Playlist(_) | Route::LikedSongs | Route::Extensions)
            && let Some(at) = self.offline.ensure(&self.net)
        {
            self.ctx.request_repaint_after(at.saturating_duration_since(Instant::now()));
        }
        let (textures, texture_bytes) = self.art.stats();
        let gui = GuiStats { textures, texture_bytes, fonts: self.fonts.clone() };
        let account = self.pages.settings.account_name().map(str::to_owned);
        let photo = match &self.prefs.profile_photo {
            Some(path) => crate::views::playlist_edit::local_thumbnails(path),
            None => self.pages.settings.account_photo().to_vec(),
        };
        let link_down = self.link_down_since.is_some_and(|t| t.elapsed() > Duration::from_secs(2));
        let can_back = self.nav.can_go_back();
        let can_forward = self.nav.can_go_forward();
        let queue_open = self.queue_open;
        let visible = self.mini || !self.ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        let window_width = self.ctx.input(|i| i.viewport().inner_rect.map_or(DEFAULT_SIZE.x, |r| r.width()));
        let auto_compact = window_width < sidebar::AUTO_COMPACT_BELOW;
        let compact = sidebar::is_compact(window_width, self.prefs.compact_sidebar);
        let background = self.background_texture();

        let pages = &mut self.pages;
        let daemon = &self.daemon;
        let mut cx = Cx {
            net: &self.net,
            art: &mut self.art,
            player: &self.player,
            likes: &self.likes,
            out: &mut self.intents,
            list_key,
            now_ms,
            visible,
            prefs: &self.prefs,
            offline: &self.offline,
            update: &self.update,
            update_reenabled: self.update_reenabled,
            game_mode: &self.game_mode,
            my_playlists: &self.my_playlists,
            in_room: pages.together.can_propose(),
            room_unread: pages.together.unread(),
            managed: pages.together.managed(),
        };

        if !self.prefs.welcome_done {
            CentralPanel::default()
                .frame(Frame::new().fill(palette::bg()))
                .show(ui, |ui| crate::views::welcome::show(ui, &mut cx, &mut pages.welcome, &mut pages.extensions));
            return;
        }

        let glass = self.prefs.glass;
        if glass {
            let track = cx.player.current_track();
            self.glass.paint(ui, cx.art, track, background.as_ref());
        }
        // Glass: rounded panes with room around them. Otherwise no frames:
        // panels are separated by hairlines (the bar by its slur).
        let pane_frame = |margin: Margin| Frame::new().inner_margin(margin);
        let gap = crate::glass::GAP;
        let glass_width = if glass { f32::from(gap) + 6.0 } else { 0.0 };
        let hairline = Stroke::new(1.0, palette::hairline());
        Panel::bottom("player-bar")
            .exact_size(player_bar::HEIGHT + if glass { f32::from(gap) } else { 0.0 })
            .resizable(false)
            .show_separator_line(false)
            .frame(if glass {
                pane_frame(Margin { left: gap, right: gap, top: 0, bottom: gap })
            } else {
                Frame::new().fill(palette::panel())
            })
            .show(ui, |ui| {
                if glass {
                    crate::glass::pane(ui, ui.max_rect());
                }
                player_bar::show(ui, &mut cx, &mut self.bar, queue_open, route == Route::Visualizer)
            });
        let (sidebar_width, folded) = sidebar::animated_width(ui.ctx(), compact);
        Panel::left("sidebar")
            .exact_size(sidebar_width + glass_width)
            .resizable(false)
            .show_separator_line(false)
            .frame(if glass {
                pane_frame(Margin { left: gap + 7, right: 7, top: gap, bottom: gap })
            } else {
                Frame::new().fill(palette::panel()).inner_margin(Margin::symmetric(8, 0))
            })
            .show(ui, |ui| {
                let r = ui.max_rect();
                if glass {
                    crate::glass::pane(ui, r.expand2(egui::vec2(7.0, 0.0)));
                } else {
                    ui.painter().vline(r.right() + 7.5, r.y_range(), hairline);
                }
                sidebar::show(ui, &mut cx, &route, account.as_deref(), &photo, folded, auto_compact);
            });
        // The queue panel slides in and out (dragging it narrow closes it).
        let mut queue_shown = queue_open;
        Panel::right("queue-panel")
            .resizable(true)
            .default_size(340.0)
            .size_range(280.0..=520.0)
            .show_separator_line(false)
            .frame(if glass {
                pane_frame(Margin { left: 14, right: 14 + gap, top: 14 + gap, bottom: 14 + gap })
            } else {
                Frame::new().fill(palette::panel()).inner_margin(Margin::symmetric(16, 18))
            })
            .show_collapsible(ui, &mut queue_shown, |ui| {
                let r = ui.max_rect();
                if glass {
                    crate::glass::pane(ui, r.expand(14.0));
                } else {
                    ui.painter().vline(r.left() - 15.5, (r.top() - 18.0)..=(r.bottom() + 18.0), hairline);
                }
                pages.queue.show(ui, &mut cx, true);
            });
        if queue_shown != queue_open {
            cx.emit(Intent::ToggleQueuePanel);
        }
        // The visualizer draws its own backdrop: the wallpaper showing through it
        // whenever the cover changes size or loads made it flicker.
        let background = background.filter(|_| route != Route::Visualizer);
        let tinted = (cx.prefs.ambient || cx.prefs.cover_tint && route == Route::NowPlaying) && !cx.prefs.dynamic_theme;
        let page_fill = if glass || background.is_some() {
            egui::Color32::TRANSPARENT
        } else if tinted {
            cover_tint(ui.ctx(), &mut cx)
        } else {
            palette::bg()
        };
        CentralPanel::default().frame(Frame::new().fill(page_fill)).show(ui, |ui| {
            if glass {
                // The backdrop is behind the whole window already.
            } else if let Some(texture) = &background {
                paint_background(ui, texture);
            }
            top_bar(ui, &mut cx, &mut pages.search, can_back, can_forward, link_down);
            // A page fades in when it opens.
            let fade = crate::custom::anim(0.12);
            let shown = self.page_since.elapsed().as_secs_f32();
            if shown < fade {
                ui.set_opacity((shown / fade).clamp(0.05, 1.0));
                ui.ctx().request_repaint();
            }
            let margin = Margin { left: theme::PAGE_MARGIN, right: theme::PAGE_MARGIN, top: 4, bottom: 28 };
            if route == Route::Visualizer {
                // Full page, no scrolling.
                pages.visualizer.show(ui, &mut cx);
                return;
            }
            if route == Route::Queue {
                Frame::new().inner_margin(margin).show(ui, |ui| pages.queue.show(ui, &mut cx, false));
                return;
            }
            let mut scroll = ScrollArea::vertical().id_salt(("page", route.title())).auto_shrink([false, false]);
            // Long track lists get a wide bar, always shown: drag its handle
            // (or click along it) to go far down at once.
            let long_list = matches!(route, Route::Playlist(_) | Route::LikedSongs | Route::Album(_) | Route::History);
            if long_list {
                scroll = scroll.scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible);
                ui.spacing_mut().scroll = egui::style::ScrollStyle {
                    bar_width: 10.0,
                    handle_min_length: 40.0,
                    bar_outer_margin: 2.0,
                    dormant_background_opacity: 0.25,
                    dormant_handle_opacity: 0.55,
                    active_handle_opacity: 0.8,
                    ..egui::style::ScrollStyle::solid()
                };
            }
            let at = self.page_scroll.show(ui, scroll, Instant::now(), |ui| {
                if long_list {
                    // Menus and lists inside the page keep the usual thin bars.
                    ui.spacing_mut().scroll = ui.ctx().global_style().spacing.scroll;
                }
                Frame::new().inner_margin(margin).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    match &route {
                        Route::Home => pages.home.show(ui, &mut cx),
                        Route::Search => pages.search.show(ui, &mut cx),
                        Route::LibraryPlaylists => pages.library.show(ui, &mut cx, Shelf::Playlists),
                        Route::LikedSongs => pages.library.show(ui, &mut cx, Shelf::Liked),
                        Route::LibraryAlbums => pages.library.show(ui, &mut cx, Shelf::Albums),
                        Route::LibraryArtists => pages.library.show(ui, &mut cx, Shelf::Artists),
                        Route::History => pages.library.show(ui, &mut cx, Shelf::History),
                        Route::LocalFiles => pages.local.show(ui, &mut cx),
                        Route::NowPlaying => pages.now_playing.show(ui, &mut cx),
                        Route::Playlist(_) => pages.playlist.show(ui, &mut cx),
                        Route::Album(_) => pages.album.show(ui, &mut cx),
                        Route::Artist(_) => pages.artist.show(ui, &mut cx),
                        Route::Settings => pages.settings.show(ui, &mut cx, daemon, &mut pages.extensions),
                        Route::Stats => pages.stats.show(ui, &mut cx),
                        Route::Together => pages.together.show(ui, &mut cx, account.as_deref()),
                        Route::Extensions => pages.extensions.show(ui, &mut cx, &daemon.overlay_url),
                        Route::Diagnostics => pages.diagnostics.show(ui, &mut cx, &gui),
                        Route::Queue | Route::Visualizer => {}
                    }
                });
            });
            if let Some(at) = at {
                self.nav.set_scroll(at);
            }
        });
        pages.importer.show(ui.ctx(), &mut cx);
        if let Some(dialog) = pages.playlist_edit.as_mut()
            && !dialog.show(ui.ctx(), &mut cx)
        {
            pages.playlist_edit = None;
        }
        if let Some(popup) = pages.listen.as_mut()
            && !popup.show(ui.ctx(), &mut cx)
        {
            pages.listen = None;
        }
        if let Some((id, title)) = pages.blindtest_request.take() {
            pages.blindtest = Some(crate::views::blindtest::Blindtest::new(&mut cx, id, title));
        }
        if let Some(result) = pages.blindtest_tracks.take()
            && let Some(b) = pages.blindtest.as_mut()
        {
            b.apply(&mut cx, result);
        }
        if let Some(b) = pages.blindtest.as_mut()
            && !b.show(ui.ctx(), &mut cx)
        {
            pages.blindtest = None;
        }
        if let Some(w) = pages.whats_new.as_mut()
            && !w.show(ui.ctx(), &mut cx)
        {
            pages.whats_new = None;
        }
        if pages.importer.take_created() {
            pages.library.reload(Shelf::Playlists, cx.net);
        }
        if self.mini {
            let mini = show_mini_window(ui.ctx(), &mut cx, &mut self.bar, &self.prefs, self.mini_start);
            self.mini_actions.extend(mini.keys);
            if let Some(position) = mini.position {
                self.prefs.mini_position = Some(position);
            }
            if mini.toggle_on_top {
                self.prefs.mini_on_top = !self.prefs.mini_on_top;
                self.save_prefs();
            }
            if mini.close {
                self.set_mini(false);
            }
        }
    }
}

/// What the mini player's window asked for this frame.
#[derive(Default)]
struct MiniOutput {
    close: bool,
    toggle_on_top: bool,
    /// Its outer position, to open it there next time.
    position: Option<[f32; 2]>,
    keys: Vec<shortcuts::Action>,
}

/// The mini player: a small borderless window of its own (the main window
/// stays as it is, where it is).
fn show_mini_window(
    ctx: &egui::Context,
    cx: &mut Cx<'_>,
    bar: &mut player_bar::BarState,
    prefs: &GuiPrefs,
    start: Option<[f32; 2]>,
) -> MiniOutput {
    // The same builder every frame but for the level: egui only sends what changed.
    let mut builder = theme::with_window_icon(egui::ViewportBuilder::default())
        .with_title("Geng-fi")
        .with_app_id("gengfi")
        .with_inner_size(MINI_SIZE)
        .with_min_inner_size(MINI_SIZE)
        .with_resizable(false)
        .with_decorations(false)
        .with_window_level(if prefs.mini_on_top { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal });
    if let Some([x, y]) = start {
        builder = builder.with_position(egui::pos2(x, y));
    }
    let on_top = prefs.mini_on_top;
    ctx.show_viewport_immediate(egui::ViewportId::from_hash_of("gengfi-mini"), builder, |ui, _class| {
        let mut out = MiniOutput::default();
        let ctx = ui.ctx().clone();
        out.close = ctx.input(|i| i.viewport().close_requested());
        out.position = ctx.input(|i| i.viewport().outer_rect).map(|r| r.min.into());
        for action in shortcuts::collect(&ctx) {
            // Ctrl+M there closes it; the other keys work as in the main window.
            if action == shortcuts::Action::ToggleMini {
                out.close = true;
            } else {
                out.keys.push(action);
            }
        }
        CentralPanel::default().frame(Frame::new().fill(palette::panel())).show(ui, |ui| {
            match player_bar::show_mini(ui, cx, bar, on_top) {
                MiniAction::Exit => out.close = true,
                // The builder's level follows on the next frame.
                MiniAction::ToggleOnTop => out.toggle_on_top = true,
                MiniAction::None => {}
            }
        });
        out
    })
}

/// Draws `texture` over the whole page (cropped to fill it), under a veil of
/// the page color so the text stays readable.
/// Darkens the image towards the page color once, on load, and makes it
/// opaque: the page then draws a single plain image, nothing see-through.
fn veil(img: &mut image::RgbaImage, bg: egui::Color32) {
    const KEEP: f32 = 0.14;
    let base = [bg.r(), bg.g(), bg.b()].map(f32::from);
    for p in img.pixels_mut() {
        let a = f32::from(p[3]) / 255.0 * KEEP;
        for c in 0..3 {
            p[c] = (f32::from(p[c]) * a + base[c] * (1.0 - a)).round() as u8;
        }
        p[3] = 255;
    }
}

/// The flat color of the page, taken from the song's cover. It glides to the
/// next song's.
fn cover_tint(ctx: &egui::Context, cx: &mut Cx<'_>) -> egui::Color32 {
    let id = egui::Id::unique("cover-tint");
    let shown = ctx.data(|d| d.get_temp::<egui::Color32>(id));
    let target = match cx.player.current_track().map(|t| cx.art.accent(&t.thumbnails)) {
        Some(Some(Some(color))) => crate::color::cover_tint(color, palette::bg()),
        // The cover isn't there yet: the page keeps the last color meanwhile.
        Some(None) => shown.unwrap_or(palette::bg()),
        Some(Some(None)) | None => palette::bg(),
    };
    ctx.data_mut(|d| d.insert_temp(id, target));
    let secs = crate::custom::anim(0.2);
    let [r, g, b, _] = target.to_array();
    let [r, g, b] = [("r", r), ("g", g), ("b", b)]
        .map(|(name, v)| ctx.animate_value_with_time(id.with(name), f32::from(v), secs).round() as u8);
    egui::Color32::from_rgb(r, g, b)
}

/// Draws the background image under everything else of the page (call it first).
fn paint_background(ui: &Ui, texture: &egui::TextureHandle) {
    let rect = ui.max_rect();
    let [w, h] = texture.size().map(|v| v as f32);
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    // "Cover": scale to fill, crop the overflow evenly.
    let scale = (rect.width() / w).max(rect.height() / h);
    let (u, v) = (rect.width() / (w * scale), rect.height() / (h * scale));
    let uv = egui::Rect::from_min_max(
        egui::pos2((1.0 - u) / 2.0, (1.0 - v) / 2.0),
        egui::pos2((1.0 + u) / 2.0, (1.0 + v) / 2.0),
    );
    // Same layer as the page, drawn before anything else of it: always behind
    // the page (a separate layer can be put in front of it by egui).
    ui.painter().with_clip_rect(rect).image(texture.id(), rect, uv, egui::Color32::WHITE);
}

/// Window title: `<title> — <artist> · Geng-fi` while a track is loaded,
/// `Geng-fi · Music player lightweight` otherwise.
/// The window title: always the app name and tagline (the track is shown in the player bar).
pub fn window_title(_track: Option<&gengfi_model::Track>) -> String {
    gengfi_model::DISPLAY_NAME.to_owned()
}

/// Opens an existing local folder in Explorer. Errors are user-facing sentences.
fn open_folder(folder: &str) -> Result<(), String> {
    let path = std::path::Path::new(folder);
    if !path.is_dir() {
        return Err(trf(
            "The folder {folder} doesn't exist yet. Play a track once, then try again.",
            &[("folder", folder)],
        ));
    }
    let opener = if cfg!(windows) {
        "explorer.exe"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(opener)
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| trf("Couldn't open the folder ({e}). Copy the path instead.", &[("e", &e.to_string())]))
}

/// Back/forward buttons, the search box and the connection indicator.
fn top_bar(ui: &mut Ui, cx: &mut Cx<'_>, search: &mut SearchPage, can_back: bool, can_forward: bool, link_down: bool) {
    Frame::new().inner_margin(Margin { left: 20, right: theme::PAGE_MARGIN, top: 14, bottom: 10 }).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.add_enabled_ui(can_back, |ui| {
                if buttons::icon_button(ui, Icon::Back, 14.0, tr("Back (Alt+Left)")).clicked() {
                    cx.emit(Intent::Back);
                }
            });
            ui.add_enabled_ui(can_forward, |ui| {
                if buttons::icon_button(ui, Icon::Forward, 14.0, tr("Forward (Alt+Right)")).clicked() {
                    cx.emit(Intent::Forward);
                }
            });
            ui.add_space(10.0);
            let width = (ui.available_width() - 180.0).clamp(240.0, 560.0);
            search.search_box(ui, cx, width);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if link_down {
                    let pill = Frame::new()
                        .fill(palette::current().control)
                        .corner_radius(theme::radius_control())
                        .inner_margin(Margin::symmetric(12, 6))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.add(egui::Spinner::new().size(12.0).color(palette::text_dim()));
                                ui.label(
                                    egui::RichText::new(tr("Reconnecting…"))
                                        .font(theme::regular(theme::size::SECONDARY))
                                        .color(palette::text()),
                                );
                            });
                        })
                        .response
                        .interact(egui::Sense::click())
                        .on_hover_text(tr("Lost the connection to the Geng-fi service. Click to find or restart it."));
                    if pill.clicked() {
                        cx.emit(Intent::Reconnect);
                    }
                }
            });
        });
    });
}

impl eframe::App for GengfiApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Bounded per frame so a burst of results never stalls a frame.
        for _ in 0..256 {
            match self.net.try_recv() {
                Some(msg) => self.handle(msg),
                None => break,
            }
        }
        if matches!(self.conn, Conn::Online)
            && let Some(mark) = self.player.resync_due(gengfi_model::time::now_ms(), Instant::now())
        {
            self.net.fetch(move |c| Msg::Resync { mark, result: c.state().map(Box::new) });
        }
        if let Some(link) = crate::links::take() {
            let popup = crate::views::listen_popup::ListenPopup::new(link, self.pages.settings.account_name());
            self.pages.listen = Some(popup);
        }
        if let Some(next) = self.pages.together.follow(&self.net) {
            ctx.request_repaint_after(next);
        }
        self.art.drain();
        self.poll_game_mode();
        self.update_title();
        self.update_palette();
        self.track_geometry();
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // On Windows closing hides the window (the music and the tray icon
        // stay): building a new window later is what could hang. On macOS it
        // hides the app, as Cmd+H does: the music and the menu bar icon stay,
        // and the Dock icon brings the window back.
        use std::sync::atomic::Ordering::Relaxed;
        if (cfg!(windows) || cfg!(target_os = "macos"))
            && !crate::QUITTING.load(Relaxed)
            && ctx.input(|i| i.viewport().close_requested())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.track_geometry();
            self.save_prefs();
            if cfg!(windows) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                crate::HIDDEN.store(true, Relaxed);
            } else {
                gengfi_win::mac_app::hide();
            }
        }
        if crate::HIDDEN.load(Relaxed) {
            return;
        }
        self.art.set_pixels_per_point(ctx.pixels_per_point());
        match &self.conn {
            Conn::Online => {}
            Conn::Connecting | Conn::Offline(_) => {
                let phase = match &self.conn {
                    Conn::Offline(reason) => Phase::Offline(reason.clone()),
                    _ => Phase::Connecting,
                };
                let mut retry = false;
                CentralPanel::default()
                    .frame(Frame::new().fill(palette::bg()))
                    .show(ui, |ui| retry = connect::show(ui, &phase));
                if retry {
                    self.reconnect();
                }
                // Nothing to undo while the service is unreachable.
                let _ = self.toasts.show(&ctx, 0.0);
                return;
            }
        }
        let mut actions = shortcuts::collect(&ctx);
        actions.append(&mut self.mini_actions);
        let list_key = self.apply_actions(actions);
        self.draw(ui, list_key);
        if self.shortcuts_open && !crate::views::shortcuts_window::show(&ctx) {
            self.shortcuts_open = false;
        }
        self.apply_intents();
        if let Some(undo) = self.toasts.show(&ctx, player_bar::HEIGHT) {
            for command in undo {
                self.command(command);
            }
        }
        self.schedule_repaint();
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        palette::bg().to_normalized_gamma_f32()
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.track_geometry();
        self.save_prefs();
    }
}

/// Adds a whole album or playlist to the queue.
fn enqueue(
    c: &gengfi_client::Client,
    what: &Collection,
    position: gengfi_model::EnqueuePosition,
) -> gengfi_model::Result<()> {
    let tracks = match what {
        Collection::Album(id) => c.album(id)?.tracks,
        Collection::Playlist(id) => paging::songs(MAX_ADHOC_TRACKS, |after| c.playlist(id, after))?,
    };
    let tracks = queueable(&tracks);
    if tracks.is_empty() {
        return Err(gengfi_model::GengfiError::not_found("nothing playable was found"));
    }
    c.command(&Command::Enqueue { tracks, position })
}

/// Takes a song out of a playlist. The entry id the song carries can be stale
/// (a queue restored from a past session, a playlist edited elsewhere since it
/// was loaded): when YouTube refuses it, the playlist is read again and the
/// removal retried with the song's current entry id. A song no longer in the
/// playlist counts as removed.
fn remove_from_playlist(
    c: &gengfi_client::Client,
    playlist: &gengfi_model::PlaylistId,
    item: &gengfi_model::service::PlaylistItemRef,
) -> gengfi_model::Result<()> {
    let first = c.remove_from_playlist(playlist, std::slice::from_ref(item));
    let Err(error) = first else { return Ok(()) };
    let mut continuation: Option<String> = None;
    for _ in 0..50 {
        let Ok(page) = c.playlist(playlist, continuation.as_deref()) else { return Err(error) };
        let fresh = page.tracks.iter().find(|t| t.video_id == item.video_id).and_then(|t| t.set_video_id.clone());
        if let Some(set_video_id) = fresh {
            if set_video_id == item.set_video_id {
                return Err(error);
            }
            let fresh = gengfi_model::service::PlaylistItemRef { video_id: item.video_id.clone(), set_video_id };
            return c.remove_from_playlist(playlist, std::slice::from_ref(&fresh));
        }
        match page.continuation {
            Some(next) => continuation = Some(next),
            None => return Ok(()),
        }
    }
    Err(error)
}

#[cfg(test)]
mod preview;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_background_veil_is_opaque_and_dark() {
        let mut img = image::RgbaImage::from_pixel(2, 1, image::Rgba([255, 255, 255, 255]));
        img.put_pixel(1, 0, image::Rgba([255, 255, 255, 0]));
        veil(&mut img, egui::Color32::from_rgb(10, 10, 10));
        assert_eq!(img.get_pixel(0, 0).0, [44, 44, 44, 255]);
        assert_eq!(img.get_pixel(1, 0).0, [10, 10, 10, 255], "transparent parts show the page color");
    }

    #[test]
    fn window_titles() {
        assert_eq!(window_title(None), "Geng-fi");
        let t = gengfi_model::Track { title: "Song".into(), ..Default::default() };
        assert_eq!(window_title(Some(&t)), "Geng-fi");
    }
}
