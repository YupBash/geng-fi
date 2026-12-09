//! The interface: screens, the player under them, and the engine's answers.

use crate::art::Art;
use crate::i18n::tr;
use crate::net::{Msg, Net};
use crate::platform;
use crate::views;
use egui::{Color32, Ui};
use gengfi_client::Client;
use gengfi_model::paths::AppPaths;
use gengfi_model::service::AuthStatus;
use gengfi_model::{
    AlbumId, AlbumSummary, ArtistId, Command, PlaybackStatus, PlayerSnapshot, PlaylistId, PlaylistSummary,
    SearchResults, Shelf, Thumbnail, Track,
};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub use crate::look::{accent, bg};
pub const SURFACE: Color32 = Color32::from_rgb(0x16, 0x16, 0x1A);
pub const TEXT: Color32 = Color32::from_rgb(0xF2, 0xF2, 0xF5);
pub const DIM: Color32 = Color32::from_rgb(0xA0, 0xA0, 0xAA);

const STATE_POLL: Duration = Duration::from_millis(700);
const CONNECT_POLL: Duration = Duration::from_millis(600);

#[derive(Clone, Debug, Default)]
pub enum Loadable<T> {
    #[default]
    Idle,
    Loading,
    Ready(T),
    Failed(String),
}

/// What a detail page shows.
#[derive(Clone, Debug, PartialEq)]
pub enum DetailKey {
    Playlist(PlaylistId),
    Liked,
    Album(AlbumId),
    Artist(ArtistId),
}

/// A list of songs with its header.
#[derive(Clone, Debug, Default)]
pub struct Detail {
    pub title: String,
    pub subtitle: String,
    pub thumbnails: Vec<Thumbnail>,
    pub tracks: Vec<Track>,
    /// An artist's albums.
    pub albums: Vec<AlbumSummary>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Screen {
    Home,
    Search,
    Library,
    Detail(DetailKey),
    Player,
    Settings,
}

pub struct MobileApp {
    pub net: Net,
    pub art: Art,
    home: PathBuf,
    files: PathBuf,
    connect_tried: Option<Instant>,
    state_asked: Option<Instant>,
    pub state: Option<PlayerSnapshot>,
    state_at: Instant,
    pub auth: Option<AuthStatus>,
    pub stack: Vec<Screen>,
    pub shelves: Loadable<Vec<Shelf>>,
    pub search_query: String,
    /// What is typed in the search field, and when it last changed.
    pub search_draft: String,
    pub search_typed: Option<Instant>,
    /// The sound output picker, open with the outputs found.
    pub outputs: Option<Vec<gengfi_audio::output::OutputChoice>>,
    /// A newer version on GitHub, and its download.
    pub update: crate::update::Shared,
    pub search: Loadable<SearchResults>,
    pub playlists: Loadable<Vec<PlaylistSummary>>,
    pub detail: Loadable<Detail>,
    pub detail_key: Option<DetailKey>,
    toast: Option<(String, Instant)>,
    login_checked: Option<Instant>,
    /// Position being dragged on the seek bar (0..=1).
    pub seek_drag: Option<f32>,
    pub signing_in: bool,
    last_back: Option<Instant>,
    insets: (Option<Instant>, f32, f32),
    pub look: crate::look::Look,
}

impl MobileApp {
    /// Downloads and installs the update found at start.
    pub fn start_update(&mut self, ctx: &egui::Context) {
        let release = match &*self.update.lock() {
            crate::update::Update::Available(r) | crate::update::Update::Ready(r) => r.clone(),
            _ => return,
        };
        crate::update::install(self.update.clone(), ctx.clone(), release, self.files.clone());
    }

    /// Keeps and applies a personalization change.
    pub fn set_look(&mut self, ctx: &egui::Context, look: crate::look::Look) {
        if look.text_size != self.look.text_size {
            ctx.set_zoom_factor(f32::from(look.text_size) / 100.0);
        }
        look.apply();
        look.save(&self.home);
        self.look = look;
        views::style(ctx);
    }

    pub fn new(cc: &eframe::CreationContext<'_>, home: PathBuf, files: PathBuf) -> Self {
        crate::i18n::init(platform::language().as_deref());
        let look = crate::look::Look::load(&home);
        look.apply();
        views::style(&cc.egui_ctx);
        cc.egui_ctx.set_zoom_factor(f32::from(look.text_size) / 100.0);
        Self {
            look,
            net: Net::new(cc.egui_ctx.clone()),
            art: Art::default(),
            home,
            files,
            connect_tried: None,
            state_asked: None,
            state: None,
            state_at: Instant::now(),
            auth: None,
            stack: match std::env::var("GENGFI_MOBILE_SCREEN").as_deref() {
                // Desktop preview only (screenshots of a given screen).
                Ok("player") => vec![Screen::Home, Screen::Player],
                Ok("settings") => vec![Screen::Home, Screen::Settings],
                _ => vec![Screen::Home],
            },
            shelves: Loadable::Idle,
            search_query: String::new(),
            search_draft: String::new(),
            search_typed: None,
            outputs: None,
            update: {
                let shared = crate::update::Shared::default();
                crate::update::check(shared.clone(), cc.egui_ctx.clone());
                shared
            },
            search: Loadable::Idle,
            playlists: Loadable::Idle,
            detail: Loadable::Idle,
            detail_key: None,
            toast: None,
            login_checked: None,
            seek_drag: None,
            signing_in: false,
            last_back: None,
            insets: (None, 0.0, 0.0),
        }
    }

    pub fn screen(&self) -> &Screen {
        self.stack.last().unwrap_or(&Screen::Home)
    }

    /// Opens a screen; the bottom tabs replace the whole stack.
    pub fn go(&mut self, screen: Screen) {
        if matches!(screen, Screen::Home | Screen::Search | Screen::Library) {
            self.stack = vec![screen.clone()];
        } else if self.screen() != &screen {
            self.stack.push(screen.clone());
        }
        self.entered(&screen);
    }

    pub fn back(&mut self) {
        if self.stack.len() > 1 {
            self.stack.pop();
        }
    }

    fn entered(&mut self, screen: &Screen) {
        match screen {
            Screen::Home if matches!(self.shelves, Loadable::Idle | Loadable::Failed(_)) => self.load_home(),
            Screen::Library if !matches!(self.playlists, Loadable::Ready(_) | Loadable::Loading) => self.load_library(),
            Screen::Detail(key) => self.open_detail(key.clone()),
            Screen::Settings => self.net.fetch(|c| Msg::Auth(c.auth_status())),
            _ => {}
        }
    }

    pub fn load_home(&mut self) {
        self.shelves = Loadable::Loading;
        self.net.fetch(|c| Msg::Home(c.home()));
    }

    pub fn load_library(&mut self) {
        self.playlists = Loadable::Loading;
        self.net.fetch(|c| Msg::Playlists(c.library_playlists(None)));
    }

    pub fn run_search(&mut self, query: String) {
        let query = query.trim().to_owned();
        if query.is_empty() {
            return;
        }
        self.search_query = query.clone();
        self.search = Loadable::Loading;
        self.net.fetch(move |c| {
            let result = c.search(&query, gengfi_model::SearchFilter::All, None);
            Msg::Search { query, result }
        });
    }

    fn open_detail(&mut self, key: DetailKey) {
        if self.detail_key.as_ref() == Some(&key) && matches!(self.detail, Loadable::Ready(_)) {
            return;
        }
        self.detail_key = Some(key.clone());
        self.detail = Loadable::Loading;
        match key {
            DetailKey::Playlist(id) => self.net.fetch(move |c| Msg::Playlist(c.playlist(&id, None))),
            DetailKey::Liked => self.net.fetch(|c| Msg::Liked(c.liked_songs(None))),
            DetailKey::Album(id) => self.net.fetch(move |c| Msg::Album(c.album(&id))),
            DetailKey::Artist(id) => self.net.fetch(move |c| Msg::Artist(c.artist(&id))),
        }
    }

    pub fn command(&mut self, command: Command) {
        self.net.command(command);
        // See the change at once.
        self.state_asked = None;
    }

    pub fn toast(&mut self, text: impl Into<String>) {
        self.toast = Some((text.into(), Instant::now()));
    }

    pub fn playing(&self) -> bool {
        self.state.as_ref().is_some_and(|s| matches!(s.status, PlaybackStatus::Playing | PlaybackStatus::Buffering))
    }

    pub fn current(&self) -> Option<&Track> {
        self.state.as_ref().and_then(|s| s.current.as_ref()).map(|i| &i.track)
    }

    /// Position now, moving on between two polls while playing.
    pub fn position_ms(&self) -> u64 {
        let Some(s) = &self.state else { return 0 };
        let mut p = s.position_ms;
        if s.status == PlaybackStatus::Playing {
            p += self.state_at.elapsed().as_millis() as u64;
        }
        s.duration_ms.map_or(p, |d| p.min(d))
    }

    pub fn signed_in(&self) -> bool {
        self.auth.as_ref().is_some_and(|a| a.signed_in)
    }

    pub fn sign_in(&mut self) {
        self.signing_in = true;
        platform::start_login();
    }

    pub fn sign_out(&mut self) {
        platform::clear_login();
        self.net.fetch(|c| Msg::Done(c.logout()));
        self.auth = None;
        self.playlists = Loadable::Idle;
        self.shelves = Loadable::Idle;
        self.load_home();
        self.net.fetch(|c| Msg::Auth(c.auth_status()));
    }

    fn connect(&mut self) {
        if self.net.client.is_some() || self.connect_tried.is_some_and(|t| t.elapsed() < CONNECT_POLL) {
            return;
        }
        self.connect_tried = Some(Instant::now());
        if let Ok(client) = Client::discover_in(&AppPaths::portable(self.home.clone())) {
            platform::start_playback(client.base_url(), client.token());
            self.net.client = Some(client);
            self.net.fetch(|c| Msg::Auth(c.auth_status()));
            let screen = self.screen().clone();
            self.entered(&screen);
        }
    }

    /// The sign-in page left the session's cookies in a file.
    fn check_login(&mut self) {
        if self.login_checked.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        self.login_checked = Some(Instant::now());
        let file = self.files.join("login-cookies.txt");
        if let Ok(text) = std::fs::read_to_string(&file) {
            let _ = std::fs::remove_file(&file);
            self.signing_in = true;
            self.net.fetch(move |c| Msg::SignedIn(c.login_cookies(&text)));
        }
    }

    fn handle(&mut self, ctx: &egui::Context) {
        for msg in self.net.poll() {
            match msg {
                Msg::State(Ok(s)) => {
                    self.state = Some(s);
                    self.state_at = Instant::now();
                }
                Msg::State(Err(_)) => {}
                Msg::Home(r) => self.shelves = r.map_or_else(|e| Loadable::Failed(e.message), Loadable::Ready),
                Msg::Search { query, result } => {
                    if query == self.search_query {
                        self.search = result.map_or_else(|e| Loadable::Failed(e.message), Loadable::Ready);
                    }
                }
                Msg::Playlists(r) => {
                    self.playlists = r.map_or_else(|e| Loadable::Failed(e.message), |p| Loadable::Ready(p.items));
                }
                Msg::Liked(r) | Msg::Playlist(r) => {
                    self.detail = r.map_or_else(
                        |e| Loadable::Failed(e.message),
                        |p| {
                            Loadable::Ready(Detail {
                                subtitle: p.author.map(|a| a.name).unwrap_or_default(),
                                title: p.title,
                                thumbnails: p.thumbnails,
                                tracks: p.tracks,
                                albums: Vec::new(),
                            })
                        },
                    );
                }
                Msg::Album(r) => {
                    self.detail = r.map_or_else(
                        |e| Loadable::Failed(e.message),
                        |a| {
                            let artists =
                                a.summary.artists.iter().map(|x| x.name.as_str()).collect::<Vec<_>>().join(", ");
                            let year = a.summary.year.clone().unwrap_or_default();
                            Loadable::Ready(Detail {
                                title: a.summary.title,
                                subtitle: [artists, year]
                                    .into_iter()
                                    .filter(|s| !s.is_empty())
                                    .collect::<Vec<_>>()
                                    .join(" · "),
                                thumbnails: a.summary.thumbnails,
                                tracks: a.tracks,
                                albums: Vec::new(),
                            })
                        },
                    );
                }
                Msg::Artist(r) => {
                    self.detail = r.map_or_else(
                        |e| Loadable::Failed(e.message),
                        |a| {
                            Loadable::Ready(Detail {
                                title: a.summary.name,
                                subtitle: a.summary.subtitle.unwrap_or_default(),
                                thumbnails: a.summary.thumbnails,
                                tracks: a.top_songs,
                                albums: a.albums,
                            })
                        },
                    );
                }
                Msg::Auth(Ok(a)) => self.auth = Some(a),
                Msg::Auth(Err(_)) => {}
                Msg::SignedIn(r) => {
                    self.signing_in = false;
                    match r {
                        Ok(a) if a.signed_in => {
                            self.toast(tr("Signed in"));
                            self.auth = Some(a);
                            self.load_home();
                            self.load_library();
                        }
                        Ok(a) => self.toast(a.error.unwrap_or_else(|| tr("Sign-in failed").to_owned())),
                        Err(e) => self.toast(e.message),
                    }
                }
                Msg::Art { url, image } => self.art.apply(ctx, url, image),
                Msg::Done(Err(e)) => self.toast(e.message),
                Msg::Done(Ok(())) => {}
            }
        }
    }
}

impl eframe::App for MobileApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.art.tick();
        self.connect();
        self.handle(&ctx);
        self.check_login();
        if self.net.client.is_some() && self.state_asked.is_none_or(|t| t.elapsed() >= STATE_POLL) {
            self.state_asked = Some(Instant::now());
            self.net.fetch(|c| Msg::State(c.state()));
        }
        ctx.request_repaint_after(if self.playing() { Duration::from_millis(250) } else { STATE_POLL });
        // Android's back button (seen by the activity, or as a key by egui).
        let key = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::BrowserBack));
        if (platform::take_back() || key) && self.last_back.is_none_or(|t| t.elapsed() > Duration::from_millis(300)) {
            self.last_back = Some(Instant::now());
            if self.outputs.is_some() {
                self.outputs = None;
            } else if self.stack.len() > 1 {
                self.back();
            } else {
                platform::leave();
            }
        }
        // Keep clear of the status bar and the navigation bar.
        if self.insets.0.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
            let (top, bottom) = platform::insets();
            let ppp = ui.pixels_per_point();
            self.insets = (Some(Instant::now()), top as f32 / ppp, bottom as f32 / ppp);
        }
        let margin =
            egui::Margin { top: self.insets.1.round() as i8, bottom: self.insets.2.round() as i8, left: 0, right: 0 };
        egui::CentralPanel::default().frame(egui::Frame::new().fill(bg()).inner_margin(margin)).show(ui, |ui| {
            if self.net.client.is_none() {
                views::starting(ui);
                return;
            }
            match self.screen().clone() {
                Screen::Player => {
                    views::player::full(ui, self);
                    let screen = ui.max_rect();
                    views::player::output_sheet(&ctx, self, screen);
                }
                screen => {
                    let bottom = views::bottom_height(self.current().is_some());
                    let rect = ui.available_rect_before_wrap();
                    let body = egui::Rect::from_min_max(rect.min, egui::pos2(rect.max.x, rect.max.y - bottom));
                    let mut page = ui.new_child(egui::UiBuilder::new().max_rect(body));
                    page.set_clip_rect(body);
                    views::page(&mut page, self, &screen);
                    let bar = egui::Rect::from_min_max(egui::pos2(rect.min.x, body.max.y), rect.max);
                    let mut bottom_ui = ui.new_child(egui::UiBuilder::new().max_rect(bar));
                    views::bottom(&mut bottom_ui, self, &screen);
                }
            }
        });
        if let Some((text, at)) = &self.toast {
            if at.elapsed() > Duration::from_secs(3) {
                self.toast = None;
            } else {
                views::toast(&ctx, text);
            }
        }
    }
}
