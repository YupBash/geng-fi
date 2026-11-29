//! Application state and the per-frame message loop.
//!
//! Each frame: drain worker results and daemon events ([`LegatoApp::logic`]),
//! map shortcuts to actions, draw the layout (views emit [`Intent`]s), then
//! apply the intents. Repaints happen only on input, events, or timers
//! (250 ms while playing and visible, 2 s for Diagnostics, debounce/toasts).

use crate::artwork::ArtworkCache;
use crate::nav::{NavHistory, Route};
use crate::net::{Msg, Net};
use crate::shortcuts::{self, Action};
use crate::state::{LikeOverrides, PlayerState};
use crate::theme::{self, FontReport, Icon, palette};
use crate::views::artist::ArtistPage;
use crate::views::collection::{AlbumPage, PlaylistPage};
use crate::views::connect::{self, Phase};
use crate::views::diagnostics::{DiagnosticsPage, GuiStats};
use crate::views::extensions::ExtensionsPage;
use crate::views::home::HomePage;
use crate::views::library::{LibraryPages, Shelf};
use crate::views::now_playing::NowPlayingPage;
use crate::views::player_bar::{self, BarState, MiniAction};
use crate::views::queue::QueueView;
use crate::views::search::SearchPage;
use crate::views::settings::{DaemonInfo, SettingsPage};
use crate::views::{Cx, Intent, ListKey, sidebar};
use crate::widgets::buttons;
use crate::widgets::toast::{ToastKind, Toasts};
use egui::{Align, CentralPanel, Frame, Layout, Margin, Panel, ScrollArea, Stroke, Ui, ViewportCommand, WindowLevel};
use legato_client::{ClientEvent, ListenerHandle};
use legato_model::paths::AppPaths;
use legato_model::{Command, Event, PlaybackStatus};
use std::time::{Duration, Instant};

/// Repaint period while audio plays (progress bar / lyrics).
const PLAYING_REPAINT: Duration = Duration::from_millis(250);
/// Size of the window in mini mode.
const MINI_SIZE: egui::Vec2 = egui::vec2(420.0, 136.0);
/// Minimum size of the full window.
pub const MIN_SIZE: egui::Vec2 = egui::vec2(880.0, 560.0);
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
    settings: SettingsPage,
    extensions: ExtensionsPage,
    diagnostics: DiagnosticsPage,
}

/// The eframe application.
pub struct LegatoApp {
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
    toasts: Toasts,
    bar: BarState,
    queue_open: bool,
    /// Window size to restore when leaving mini mode (`Some` = mini mode on).
    mini: Option<egui::Vec2>,
    mini_on_top: bool,
    pages: Pages,
    fonts: FontReport,
    intents: Vec<Intent>,
    window_title: String,
}

impl LegatoApp {
    /// Creates the app, applies the theme and starts connecting to the daemon.
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let ctx = cc.egui_ctx.clone();
        let fonts = theme::install(&ctx);
        let net = Net::new(ctx.clone());
        let art = ArtworkCache::new(ctx.clone(), net.slot());
        let daemon = DaemonInfo {
            config_file: AppPaths::discover().ok().map(|p| p.config_file().display().to_string()),
            ..Default::default()
        };
        net.connect();
        Self {
            ctx,
            net,
            art,
            listener: None,
            conn: Conn::Connecting,
            link_down_since: None,
            daemon,
            player: PlayerState::default(),
            likes: LikeOverrides::default(),
            nav: NavHistory::default(),
            route_changed: true,
            toasts: Toasts::default(),
            bar: BarState::default(),
            queue_open: false,
            mini: None,
            mini_on_top: true,
            pages: Pages::default(),
            fonts,
            intents: Vec::new(),
            window_title: String::new(),
        }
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
                self.listener = Some(legato_client::spawn_event_listener(client, move |event| {
                    // Never block the listener: drop events if the UI is far behind.
                    if tx.try_send(Msg::Event(event)).is_ok() {
                        ctx.request_repaint();
                    }
                }));
                self.conn = Conn::Online;
                self.link_down_since = None;
                self.pages.settings.refresh_auth(&self.net);
                let route = self.nav.current().clone();
                self.enter(&route);
            }
            Msg::ConnectFailed(reason) => self.conn = Conn::Offline(reason),
            Msg::Event(ClientEvent::Connected) => self.link_down_since = None,
            Msg::Event(ClientEvent::Disconnected(_)) => {
                self.link_down_since.get_or_insert_with(Instant::now);
            }
            Msg::Event(ClientEvent::Event(event)) => self.on_event(*event),
            Msg::Failure(e) => self.toast(ToastKind::Error, e),
            Msg::Home(result) => self.pages.home.shelves = crate::state::Loadable::from_result(result),
            Msg::Search { query, filter, append, result } => {
                if let Some(e) = self.pages.search.apply_results(query, filter, append, result) {
                    self.toast(ToastKind::Error, e);
                }
            }
            Msg::Suggestions { input, result } => self.pages.search.apply_suggestions(input, result),
            Msg::Playlist { id, append, result } => {
                if let Some(e) = self.pages.playlist.apply(&id, append, result) {
                    self.toast(ToastKind::Error, e);
                }
            }
            Msg::Album { id, result } => self.pages.album.apply(&id, result),
            Msg::Artist { id, result } => self.pages.artist.apply(&id, result),
            msg @ (Msg::LibraryPlaylists { .. }
            | Msg::LibraryAlbums { .. }
            | Msg::LibraryArtists { .. }
            | Msg::Liked { .. }
            | Msg::History(_)) => {
                if let Some(e) = self.pages.library.apply(msg) {
                    self.toast(ToastKind::Error, e);
                }
            }
            Msg::Queue(result) => self.pages.queue.apply(result),
            Msg::Lyrics { video_id, result } => self.pages.now_playing.apply(&video_id, result),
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
                if result.is_err() {
                    self.ctx.open_url(egui::OpenUrl::new_tab(url));
                }
            }
            Msg::Diagnostics(result) => self.pages.diagnostics.apply(result),
            Msg::Extensions(result) => self.pages.extensions.apply(result),
        }
    }

    fn on_event(&mut self, event: Event) {
        self.link_down_since = None;
        self.player.apply(&event, legato_model::time::now_ms());
        match event {
            Event::LikeChanged { video_id, status } => self.likes.set(video_id, status),
            Event::AuthChanged { status } => {
                self.pages.settings.set_auth(status);
                // Personalised pages change with the account.
                self.pages.home = HomePage::default();
                self.pages.library = LibraryPages::default();
                let route = self.nav.current().clone();
                self.enter(&route);
            }
            Event::Error { error, .. } => self.toast(ToastKind::Error, error.message),
            Event::Notice { message } => self.toast(ToastKind::Info, message),
            Event::Shutdown => self.go_offline("The Legato service stopped."),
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

    fn reconnect(&mut self) {
        if let Some(listener) = self.listener.take() {
            listener.stop();
        }
        self.conn = Conn::Connecting;
        self.net.connect();
    }

    // ---- navigation -------------------------------------------------------------

    /// Starts the loads a page needs when it becomes visible.
    fn enter(&mut self, route: &Route) {
        if !matches!(self.conn, Conn::Online) {
            return;
        }
        let p = &mut self.pages;
        let net = &self.net;
        match route {
            Route::Home => p.home.ensure(net),
            Route::LibraryPlaylists => p.library.ensure(Shelf::Playlists, net),
            Route::LikedSongs => p.library.ensure(Shelf::Liked, net),
            Route::LibraryAlbums => p.library.ensure(Shelf::Albums, net),
            Route::LibraryArtists => p.library.ensure(Shelf::Artists, net),
            Route::History => p.library.reload(Shelf::History, net),
            Route::Playlist(id) => p.playlist.open(id, net),
            Route::Album(id) => p.album.open(id, net),
            Route::Artist(id) => p.artist.open(id, net),
            Route::Settings => p.settings.refresh_auth(net),
            Route::Extensions => p.extensions.reload(net),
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
            Route::Playlist(_) => p.playlist.reload(net),
            Route::Album(_) => p.album.reload(net),
            Route::Artist(_) => p.artist.reload(net),
            Route::Queue => p.queue.invalidate(),
            Route::NowPlaying => {}
            Route::Settings => p.settings.refresh_auth(net),
            Route::Extensions => p.extensions.reload(net),
            Route::Diagnostics => p.diagnostics.reload(),
        }
    }

    fn navigate(&mut self, route: Route) {
        if self.nav.push(route.clone()) {
            self.route_changed = true;
            self.enter(&route);
        }
    }

    fn back(&mut self) {
        if self.nav.back() {
            self.route_changed = true;
            let route = self.nav.current().clone();
            self.enter(&route);
        }
    }

    fn forward(&mut self) {
        if self.nav.forward() {
            self.route_changed = true;
            let route = self.nav.current().clone();
            self.enter(&route);
        }
    }

    // ---- actions & intents --------------------------------------------------------

    fn command(&mut self, command: Command) {
        // Optimistic updates so sliders do not jump back while the event is in flight.
        let s = &mut self.player.snapshot;
        match &command {
            Command::Seek { position_ms } => {
                s.position_ms = *position_ms;
                s.captured_at_ms = legato_model::time::now_ms();
            }
            Command::SetVolume { volume } => s.volume = (*volume).min(100),
            Command::SetMuted { muted } => s.muted = *muted,
            _ => {}
        }
        self.net.command(command);
    }

    fn toggle_like_current(&mut self) {
        if let Some(track) = self.player.current_track().cloned() {
            self.intents.push(Intent::ToggleLike(Box::new(track)));
        }
    }

    /// Applies keyboard actions; returns the list navigation for the page.
    /// While a modal dialog is open only Esc is honoured.
    fn apply_actions(&mut self, actions: Vec<Action>) -> Option<ListKey> {
        let mut list_key = None;
        let dialog = self.pages.settings.dialog_open();
        for action in actions {
            if dialog && action != Action::Escape {
                continue;
            }
            match action {
                Action::TogglePlay => self.command(Command::TogglePlay),
                Action::Previous => self.command(Command::Previous),
                Action::Next => self.command(Command::Next),
                Action::SeekBackward => self.command(Command::SeekBy { delta_ms: -SEEK_STEP_MS }),
                Action::SeekForward => self.command(Command::SeekBy { delta_ms: SEEK_STEP_MS }),
                Action::VolumeUp => self.command(Command::ChangeVolume { delta: VOLUME_STEP }),
                Action::VolumeDown => self.command(Command::ChangeVolume { delta: -VOLUME_STEP }),
                Action::ToggleLike => self.toggle_like_current(),
                Action::ToggleQueue => self.queue_open = !self.queue_open,
                Action::ToggleMini => self.set_mini(self.mini.is_none()),
                Action::Back => self.back(),
                Action::Forward => self.forward(),
                Action::FocusSearch => {
                    if self.mini.is_some() {
                        self.set_mini(false);
                    }
                    self.pages.search.request_focus();
                }
                Action::Escape => {
                    if !self.pages.settings.escape() {
                        let ctx = self.ctx.clone();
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

    fn apply_intents(&mut self) {
        let intents = std::mem::take(&mut self.intents);
        for intent in intents {
            match intent {
                Intent::Navigate(route) => {
                    if self.mini.is_some() {
                        self.set_mini(false);
                    }
                    self.navigate(route);
                }
                Intent::Back => self.back(),
                Intent::Forward => self.forward(),
                Intent::Command(cmd) => self.command(cmd),
                Intent::ToggleLike(track) => {
                    let rating = self.likes.toggled(&track);
                    self.likes.set(track.video_id.clone(), rating);
                    let message = if rating == legato_model::LikeStatus::Like { "Added to liked songs" } else { "Removed from liked songs" };
                    self.toast(ToastKind::Info, message);
                    self.command(Command::Rate { video_id: Some(track.video_id.clone()), rating });
                }
                Intent::Toast(text) => self.toast(ToastKind::Info, text),
                Intent::Copy(text) => {
                    self.ctx.copy_text(text);
                    self.toast(ToastKind::Info, "Copied to the clipboard");
                }
                Intent::OpenUrl(url) => self.ctx.open_url(egui::OpenUrl::new_tab(url)),
                Intent::Reload => self.reload_current(),
                Intent::ToggleQueuePanel => self.queue_open = !self.queue_open,
                Intent::Reconnect => self.reconnect(),
                Intent::ToggleMini => self.set_mini(self.mini.is_none()),
            }
        }
    }

    // ---- window -------------------------------------------------------------------

    fn set_mini(&mut self, on: bool) {
        let ctx = &self.ctx;
        if on && self.mini.is_none() {
            let size = ctx.input(|i| i.viewport().inner_rect.map(|r| r.size())).unwrap_or(egui::vec2(1280.0, 800.0));
            self.mini = Some(size);
            ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(egui::vec2(320.0, 110.0)));
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(MINI_SIZE));
            if self.mini_on_top {
                ctx.send_viewport_cmd(ViewportCommand::WindowLevel(WindowLevel::AlwaysOnTop));
            }
        } else if !on && let Some(size) = self.mini.take() {
            ctx.send_viewport_cmd(ViewportCommand::WindowLevel(WindowLevel::Normal));
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(size.max(MIN_SIZE)));
            ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(MIN_SIZE));
        }
    }

    fn update_title(&mut self) {
        let title = match self.player.current_track() {
            Some(t) => {
                let artists = t.artist_line();
                if artists.is_empty() { format!("{} · Legato", t.title) } else { format!("{} — {artists} · Legato", t.title) }
            }
            None => "Legato".to_owned(),
        };
        if title != self.window_title {
            self.ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.window_title = title;
        }
    }

    fn schedule_repaint(&self) {
        let visible = !self.ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        if visible && self.player.snapshot.status == PlaybackStatus::Playing {
            self.ctx.request_repaint_after(PLAYING_REPAINT);
        }
    }

    // ---- drawing ------------------------------------------------------------------

    fn draw(&mut self, ui: &mut Ui, list_key: Option<ListKey>) {
        let now_ms = legato_model::time::now_ms();
        let route = self.nav.current().clone();
        let route_changed = std::mem::replace(&mut self.route_changed, false);
        let queue_visible = self.queue_open || route == Route::Queue;
        if queue_visible {
            self.pages.queue.ensure(&self.net, self.player.snapshot.queue_version);
        }
        if route == Route::NowPlaying {
            let video = self.player.current_video().cloned();
            self.pages.now_playing.ensure(&self.net, video.as_ref());
        }
        let (textures, texture_bytes) = self.art.stats();
        let gui = GuiStats { textures, texture_bytes, fonts: self.fonts.clone() };
        let account = self.pages.settings.account_name().map(str::to_owned);
        let link_down = self.link_down_since.is_some_and(|t| t.elapsed() > Duration::from_secs(2));
        let can_back = self.nav.can_go_back();
        let can_forward = self.nav.can_go_forward();
        let queue_open = self.queue_open;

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
        };

        if self.mini.is_some() {
            CentralPanel::default().frame(Frame::new().fill(palette::BAR)).show(ui, |ui| {
                match player_bar::show_mini(ui, &mut cx, self.mini_on_top) {
                    MiniAction::Exit => cx.emit(Intent::ToggleMini),
                    MiniAction::ToggleOnTop => {
                        self.mini_on_top = !self.mini_on_top;
                        let level = if self.mini_on_top { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal };
                        ui.ctx().send_viewport_cmd(ViewportCommand::WindowLevel(level));
                    }
                    MiniAction::None => {}
                }
            });
            return;
        }

        Panel::bottom("player-bar")
            .exact_size(player_bar::HEIGHT)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().fill(palette::BAR))
            .show(ui, |ui| {
                let top = ui.max_rect().top();
                ui.painter().hline(ui.max_rect().x_range(), top, Stroke::new(1.0, palette::BORDER));
                player_bar::show(ui, &mut cx, &mut self.bar, queue_open);
            });
        Panel::left("sidebar")
            .exact_size(sidebar::WIDTH)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().fill(palette::SIDEBAR).inner_margin(Margin::symmetric(10, 0)))
            .show(ui, |ui| sidebar::show(ui, &mut cx, &route, account.as_deref()));
        if queue_open {
            Panel::right("queue-panel")
                .resizable(true)
                .default_size(340.0)
                .size_range(280.0..=520.0)
                .show_separator_line(false)
                .frame(Frame::new().fill(palette::SIDEBAR).inner_margin(Margin::symmetric(14, 16)))
                .show(ui, |ui| pages.queue.show(ui, &mut cx, true));
        }
        CentralPanel::default().frame(Frame::new().fill(palette::BG)).show(ui, |ui| {
            top_bar(ui, &mut cx, &mut pages.search, can_back, can_forward, link_down);
            let margin = Margin { left: theme::PAGE_MARGIN, right: theme::PAGE_MARGIN, top: 4, bottom: 28 };
            if route == Route::Queue {
                Frame::new().inner_margin(margin).show(ui, |ui| pages.queue.show(ui, &mut cx, false));
                return;
            }
            let mut scroll = ScrollArea::vertical().id_salt(("page", route.title())).auto_shrink([false, false]);
            if route_changed {
                scroll = scroll.vertical_scroll_offset(0.0);
            }
            scroll.show(ui, |ui| {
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
                        Route::NowPlaying => pages.now_playing.show(ui, &mut cx),
                        Route::Playlist(_) => pages.playlist.show(ui, &mut cx),
                        Route::Album(_) => pages.album.show(ui, &mut cx),
                        Route::Artist(_) => pages.artist.show(ui, &mut cx),
                        Route::Settings => pages.settings.show(ui, &mut cx, daemon),
                        Route::Extensions => pages.extensions.show(ui, &mut cx),
                        Route::Diagnostics => pages.diagnostics.show(ui, &mut cx, &gui),
                        Route::Queue => {}
                    }
                });
            });
        });
    }
}

/// Back/forward buttons, the search box and the connection indicator.
fn top_bar(ui: &mut Ui, cx: &mut Cx<'_>, search: &mut SearchPage, can_back: bool, can_forward: bool, link_down: bool) {
    Frame::new().inner_margin(Margin { left: 18, right: theme::PAGE_MARGIN, top: 14, bottom: 10 }).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.add_enabled_ui(can_back, |ui| {
                if buttons::icon_button(ui, Icon::Back, 14.0, "Back (Alt+Left)").clicked() {
                    cx.emit(Intent::Back);
                }
            });
            ui.add_enabled_ui(can_forward, |ui| {
                if buttons::icon_button(ui, Icon::Forward, 14.0, "Forward (Alt+Right)").clicked() {
                    cx.emit(Intent::Forward);
                }
            });
            ui.add_space(10.0);
            let width = (ui.available_width() - 180.0).clamp(240.0, 560.0);
            search.search_box(ui, cx, width);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if link_down {
                    let pill = Frame::new()
                        .fill(palette::ACCENT_SOFT)
                        .corner_radius(egui::CornerRadius::same(theme::RADIUS_PILL))
                        .inner_margin(Margin::symmetric(12, 5))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.add(egui::Spinner::new().size(12.0).color(palette::ACCENT));
                                ui.label(egui::RichText::new("Reconnecting…").color(palette::ACCENT));
                            });
                        })
                        .response
                        .interact(egui::Sense::click())
                        .on_hover_text("Lost the connection to the Legato service. Click to find or restart it.");
                    if pill.clicked() {
                        cx.emit(Intent::Reconnect);
                    }
                }
            });
        });
    });
}

impl eframe::App for LegatoApp {
    fn logic(&mut self, _ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Bounded per frame so a burst of results never stalls a frame.
        for _ in 0..256 {
            match self.net.try_recv() {
                Some(msg) => self.handle(msg),
                None => break,
            }
        }
        self.art.drain();
        self.update_title();
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.art.set_pixels_per_point(ctx.pixels_per_point());
        match &self.conn {
            Conn::Online => {}
            Conn::Connecting | Conn::Offline(_) => {
                let phase = match &self.conn {
                    Conn::Offline(reason) => Phase::Offline(reason.clone()),
                    _ => Phase::Connecting,
                };
                let mut retry = false;
                CentralPanel::default().frame(Frame::new().fill(palette::BG)).show(ui, |ui| retry = connect::show(ui, &phase));
                if retry {
                    self.reconnect();
                }
                self.toasts.show(&ctx, 0.0);
                return;
            }
        }
        let actions = shortcuts::collect(&ctx);
        let list_key = self.apply_actions(actions);
        self.draw(ui, list_key);
        self.apply_intents();
        let bottom = if self.mini.is_some() { 0.0 } else { player_bar::HEIGHT };
        self.toasts.show(&ctx, bottom);
        self.schedule_repaint();
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        palette::BG.to_normalized_gamma_f32()
    }
}
