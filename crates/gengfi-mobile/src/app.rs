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
    AlbumId, AlbumSummary, ArtistId, ArtistSummary, Command, HistorySection, Lyrics, PlaybackStatus, PlayerSnapshot,
    PlaylistId, PlaylistSummary, QueueSnapshot, SearchResults, Shelf, StatsRange, StatsReport, Thumbnail, Track,
    VideoId,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub use crate::look::{accent, bg};
pub const SURFACE: Color32 = Color32::from_rgb(0x18, 0x18, 0x1D);
pub const RAISED: Color32 = Color32::from_rgb(0x22, 0x22, 0x29);
pub const TEXT: Color32 = Color32::from_rgb(0xF4, 0xF4, 0xF7);
pub const DIM: Color32 = Color32::from_rgb(0xA3, 0xA3, 0xAE);

const CONNECT_POLL: Duration = Duration::from_millis(600);

/// Something loaded from the engine. Shared, so drawing it each frame copies nothing.
#[derive(Debug, Default)]
pub enum Loadable<T> {
    #[default]
    Idle,
    Loading,
    Ready(Arc<T>),
    Failed(String),
}

impl<T> Clone for Loadable<T> {
    fn clone(&self) -> Self {
        match self {
            Self::Idle => Self::Idle,
            Self::Loading => Self::Loading,
            Self::Ready(v) => Self::Ready(v.clone()),
            Self::Failed(e) => Self::Failed(e.clone()),
        }
    }
}

impl<T> Loadable<T> {
    fn from(r: gengfi_model::Result<T>) -> Self {
        r.map_or_else(|e| Self::Failed(e.message), |v| Self::Ready(Arc::new(v)))
    }

    pub fn is_failed(&self) -> bool {
        matches!(self, Self::Failed(_))
    }

    pub fn is_settled(&self) -> bool {
        matches!(self, Self::Ready(_) | Self::Loading)
    }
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
    Stats,
    More,
    Detail(DetailKey),
    Player,
}

impl Screen {
    /// The five bottom tabs.
    pub fn is_tab(&self) -> bool {
        matches!(self, Screen::Home | Screen::Search | Screen::Library | Screen::Stats | Screen::More)
    }
}

/// A panel sliding up from the bottom.
#[derive(Clone, Debug)]
pub enum Sheet {
    Outputs(Vec<gengfi_audio::output::OutputChoice>),
    Queue,
    Sound,
    Timer,
    WhatsNew,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LibTab {
    Playlists,
    Albums,
    Artists,
    History,
    /// The music files on the phone.
    Local,
    /// Playlists kept offline.
    Offline,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LibSort {
    Recent,
    Az,
    Za,
}

/// How the screen changed last, for its transition.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Move {
    Tab,
    Forward,
    Back,
    Up,
    Down,
}

pub struct MobileApp {
    pub net: Net,
    pub art: Art,
    home: PathBuf,
    files: PathBuf,
    connect_tried: Option<Instant>,
    pub state: Option<PlayerSnapshot>,
    state_at: Instant,
    pub auth: Option<AuthStatus>,
    pub stack: Vec<Screen>,
    pub moved: (Instant, Move),
    pub shelves: Loadable<Vec<Shelf>>,
    pub search_query: String,
    /// What is typed in the search field, and when it last changed.
    pub search_draft: String,
    pub search_typed: Option<Instant>,
    pub sheet: Option<Sheet>,
    pub sheet_at: Instant,
    /// A newer version on GitHub, and its download.
    pub update: crate::update::Shared,
    pub search: Loadable<SearchResults>,
    pub playlists: Loadable<Vec<PlaylistSummary>>,
    pub albums: Loadable<Vec<AlbumSummary>>,
    pub artists: Loadable<Vec<ArtistSummary>>,
    pub history: Loadable<Vec<HistorySection>>,
    pub lib_tab: LibTab,
    pub lib_sort: LibSort,
    /// The order a playlist's songs are shown in, and them in that order.
    /// This version's notes, at the first start after an update; and
    /// whether their sheet was opened.
    pub whats_new: Option<crate::whats_new::Notes>,
    whats_new_opened: bool,
    pub track_sort: gengfi_model::TrackSort,
    pub sorted: gengfi_model::SortedTracks,
    pub stats: Loadable<StatsReport>,
    pub stats_range: StatsRange,
    pub queue: Loadable<QueueSnapshot>,
    queue_version: Option<u64>,
    pub lyrics: Option<(VideoId, Loadable<Option<Lyrics>>)>,
    pub show_lyrics: bool,
    /// The lyrics in the phone's language (when turned on).
    pub translation: Option<(VideoId, Loadable<gengfi_model::LyricsTranslation>)>,
    /// Translation settings, and what is typed in their fields.
    pub tr_settings: Loadable<gengfi_model::LyricsTranslationSettings>,
    pub tr_key: String,
    pub tr_email: String,
    /// The answer to the last save (an error, or "saved").
    pub tr_note: Option<(String, bool)>,
    /// The phone's music files.
    pub local: Loadable<Vec<Track>>,
    pub local_status: Option<gengfi_model::LocalLibraryStatus>,
    /// Playlists kept offline.
    pub offline: crate::offline::Offline,
    local_polled: Option<Instant>,
    /// Likes known for sure (asked, or just changed here).
    likes: std::collections::HashMap<VideoId, gengfi_model::LikeStatus>,
    pub spectrum: crate::spectrum::Spectrum,
    pub detail: Loadable<Detail>,
    pub detail_key: Option<DetailKey>,
    toast: Option<(String, Instant)>,
    login_checked: Option<Instant>,
    /// Position being dragged on the seek bar (0..=1).
    pub seek_drag: Option<f32>,
    pub signing_in: bool,
    last_back: Option<Instant>,
    insets: (Option<Instant>, f32, f32),
    /// Window size (points) and focus when the insets were last read.
    insets_for: (egui::Vec2, bool),
    pub look: crate::look::Look,
}

/// What went wrong saving the translation settings, in the phone's language.
fn saving_error(message: &str) -> &str {
    if message.contains("e-mail") {
        tr("This e-mail address is not valid")
    } else if message.contains("DeepL key") {
        tr("This DeepL key is not valid")
    } else {
        message
    }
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
        cc.egui_ctx.set_fonts(crate::perf::base_fonts());
        cc.egui_ctx.set_zoom_factor(f32::from(look.text_size) / 100.0);
        let whats_new =
            crate::whats_new::after_update(&home, &files).map(|seen| crate::whats_new::fetch(&cc.egui_ctx, seen));
        Self {
            look,
            net: Net::new(cc.egui_ctx.clone()),
            art: Art::default(),
            home,
            files,
            connect_tried: None,
            state: None,
            state_at: Instant::now(),
            auth: None,
            stack: match std::env::var("GENGFI_MOBILE_SCREEN").as_deref() {
                // Desktop preview only (screenshots of a given screen).
                Ok("player") => vec![Screen::Home, Screen::Player],
                Ok("more") => vec![Screen::More],
                Ok("stats") => vec![Screen::Stats],
                Ok("library") => vec![Screen::Library],
                Ok("search") => vec![Screen::Search],
                _ => vec![Screen::Home],
            },
            moved: (Instant::now(), Move::Tab),
            shelves: Loadable::Idle,
            search_query: String::new(),
            search_draft: String::new(),
            search_typed: None,
            sheet: match std::env::var("GENGFI_MOBILE_SHEET").as_deref() {
                Ok("queue") => Some(Sheet::Queue),
                Ok("sound") => Some(Sheet::Sound),
                _ => None,
            },
            sheet_at: Instant::now(),
            update: {
                let shared = crate::update::Shared::default();
                crate::update::check(shared.clone(), cc.egui_ctx.clone());
                shared
            },
            search: Loadable::Idle,
            playlists: Loadable::Idle,
            albums: Loadable::Idle,
            artists: Loadable::Idle,
            history: Loadable::Idle,
            lib_tab: LibTab::Playlists,
            lib_sort: LibSort::Recent,
            whats_new,
            whats_new_opened: false,
            track_sort: gengfi_model::TrackSort::Playlist,
            sorted: gengfi_model::SortedTracks::default(),
            stats: Loadable::Idle,
            stats_range: StatsRange::Month,
            queue: Loadable::Idle,
            queue_version: None,
            lyrics: None,
            show_lyrics: false,
            translation: None,
            tr_settings: Loadable::Idle,
            tr_key: String::new(),
            tr_email: String::new(),
            tr_note: None,
            local: Loadable::Idle,
            local_status: None,
            offline: Default::default(),
            local_polled: None,
            likes: Default::default(),
            spectrum: Default::default(),
            detail: Loadable::Idle,
            detail_key: None,
            toast: None,
            login_checked: None,
            seek_drag: None,
            signing_in: false,
            last_back: None,
            insets: (None, 0.0, 0.0),
            insets_for: (egui::Vec2::ZERO, false),
        }
    }

    pub fn screen(&self) -> &Screen {
        self.stack.last().unwrap_or(&Screen::Home)
    }

    /// Opens a screen; the bottom tabs replace the whole stack.
    pub fn go(&mut self, screen: Screen) {
        if screen.is_tab() {
            if self.stack.len() == 1 && self.screen() == &screen {
                return;
            }
            self.moved = (Instant::now(), Move::Tab);
            self.stack = vec![screen.clone()];
        } else if self.screen() != &screen {
            let how = if screen == Screen::Player { Move::Up } else { Move::Forward };
            self.moved = (Instant::now(), how);
            self.stack.push(screen.clone());
        }
        self.entered(&screen);
    }

    pub fn back(&mut self) {
        if self.stack.len() > 1 {
            let how = if self.screen() == &Screen::Player { Move::Down } else { Move::Back };
            self.moved = (Instant::now(), how);
            self.stack.pop();
        }
    }

    pub fn open_sheet(&mut self, sheet: Sheet) {
        if matches!(sheet, Sheet::Queue) {
            self.load_queue();
        }
        self.sheet = Some(sheet);
        self.sheet_at = Instant::now();
    }

    fn entered(&mut self, screen: &Screen) {
        match screen {
            Screen::Home if matches!(self.shelves, Loadable::Idle | Loadable::Failed(_)) => self.load_home(),
            Screen::Library => self.load_library(false),
            Screen::Stats => self.load_stats(),
            Screen::Detail(key) => self.open_detail(key.clone()),
            Screen::More => self.net.fetch(|c| Msg::Auth(c.auth_status())),
            _ => {}
        }
    }

    pub fn load_home(&mut self) {
        self.shelves = Loadable::Loading;
        self.net.fetch(|c| Msg::Home(c.home()));
    }

    /// The library tab's list (again if `force`).
    pub fn load_library(&mut self, force: bool) {
        // The phone's music needs no account.
        if self.lib_tab == LibTab::Local {
            return self.load_local(force);
        }
        if self.lib_tab == LibTab::Offline {
            if force {
                self.offline = Default::default();
            }
            return;
        }
        if !self.signed_in() {
            return;
        }
        let tab = self.lib_tab;
        let slot_ready = match tab {
            LibTab::Playlists => self.playlists.is_settled(),
            LibTab::Albums => self.albums.is_settled(),
            LibTab::Artists => self.artists.is_settled(),
            LibTab::History => self.history.is_settled(),
            LibTab::Local | LibTab::Offline => return,
        };
        if slot_ready && !force {
            return;
        }
        match tab {
            LibTab::Playlists => {
                self.playlists = Loadable::Loading;
                self.net.fetch(|c| {
                    Msg::Playlists(c.library_playlists(None).map(|mut page| {
                        // Every playlist, not only the first page.
                        for _ in 0..20 {
                            let Some(next) = page.continuation.take() else { break };
                            match c.library_playlists(Some(&next)) {
                                Ok(more) if !more.items.is_empty() => {
                                    page.items.extend(more.items);
                                    page.continuation = more.continuation;
                                }
                                _ => break,
                            }
                        }
                        page
                    }))
                });
            }
            LibTab::Albums => {
                self.albums = Loadable::Loading;
                self.net.fetch(|c| Msg::Albums(c.library_albums(None)));
            }
            LibTab::Artists => {
                self.artists = Loadable::Loading;
                self.net.fetch(|c| Msg::Artists(c.library_artists(None)));
            }
            LibTab::History => {
                self.history = Loadable::Loading;
                self.net.fetch(|c| Msg::History(c.history()));
            }
            LibTab::Local | LibTab::Offline => {}
        }
    }

    pub fn load_stats(&mut self) {
        let range = self.stats_range;
        self.stats = Loadable::Loading;
        self.net.fetch(move |c| Msg::Stats(c.stats(range)));
    }

    pub fn load_queue(&mut self) {
        if self.net.client.is_none() {
            return;
        }
        self.queue_version = self.state.as_ref().map(|s| s.queue_version);
        if !matches!(self.queue, Loadable::Ready(_)) {
            self.queue = Loadable::Loading;
        }
        self.net.fetch(|c| Msg::Queue(c.queue()));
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
            DetailKey::Playlist(id) => self.net.fetch(move |c| {
                Msg::Playlist(whole_playlist(c.playlist(&id, None), |next| c.playlist(&id, Some(next))))
            }),
            DetailKey::Liked => {
                self.net.fetch(|c| Msg::Liked(whole_playlist(c.liked_songs(None), |next| c.liked_songs(Some(next)))))
            }
            DetailKey::Album(id) => self.net.fetch(move |c| Msg::Album(c.album(&id))),
            DetailKey::Artist(id) => self.net.fetch(move |c| Msg::Artist(c.artist(&id))),
        }
    }

    pub fn command(&mut self, command: Command) {
        self.net.command(command);
    }

    /// Changes one playback setting.
    pub fn set_settings(&mut self, change: impl FnOnce(&mut gengfi_model::settings::PlaybackSettings)) {
        let Some(state) = self.state.as_mut() else { return };
        let mut settings = state.settings.clone();
        change(&mut settings);
        if settings != state.settings {
            // Shown at once, before the engine answers.
            state.settings = settings.clone();
            self.command(Command::SetPlaybackSettings { settings });
        }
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
            // At the sound effect's speed (nightcore goes through the song faster).
            let speed = u64::from(s.settings.sound.speed_permille());
            p += self.state_at.elapsed().as_millis() as u64 * speed / 1000;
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
        self.albums = Loadable::Idle;
        self.artists = Loadable::Idle;
        self.history = Loadable::Idle;
        self.shelves = Loadable::Idle;
        self.load_home();
        self.net.fetch(|c| Msg::Auth(c.auth_status()));
    }

    pub fn liked(&self, track: &Track) -> bool {
        self.likes.get(&track.video_id).copied().or(track.like_status) == Some(gengfi_model::LikeStatus::Like)
    }

    /// Likes the song, or takes the like back; shown at once.
    pub fn toggle_like(&mut self, track: &Track) {
        use gengfi_model::LikeStatus;
        if !self.signed_in() {
            self.toast(tr("Sign in to YouTube Music to like songs."));
            return;
        }
        let liked = self.liked(track);
        let rating = if liked { LikeStatus::Indifferent } else { LikeStatus::Like };
        self.likes.insert(track.video_id.clone(), rating);
        self.command(Command::Rate { video_id: Some(track.video_id.clone()), rating });
        self.toast(if liked { tr("Removed from liked songs") } else { tr("Added to liked songs") });
    }

    /// Songs started from the home page or a search come without their
    /// like: ask YouTube Music once per song.
    fn ask_like(&mut self) {
        let Some(track) = self.current() else { return };
        if !self.signed_in() || track.like_status.is_some() || self.likes.contains_key(&track.video_id) {
            return;
        }
        let id = track.video_id.clone();
        // Until the answer: not liked.
        self.likes.insert(id.clone(), gengfi_model::LikeStatus::Indifferent);
        self.net.fetch(move |c| {
            let result = c.track(&id).map(|t| t.like_status);
            Msg::Like { id, result }
        });
    }

    /// The lyrics of the playing song, fetched once per song.
    pub fn want_lyrics(&mut self) {
        let Some(id) = self.current().map(|t| t.video_id.clone()) else { return };
        if self.lyrics.as_ref().is_some_and(|(v, _)| v == &id) {
            return;
        }
        self.lyrics = Some((id.clone(), Loadable::Loading));
        self.net.fetch(move |c| {
            let result = c.lyrics(&id);
            Msg::Lyrics { id, result }
        });
    }

    /// Asks for the playing song's lyrics in the phone's language, once.
    pub fn want_translation(&mut self) {
        if !self.look.lyrics_translate {
            return;
        }
        let Some((id, Loadable::Ready(lyrics))) = self.lyrics.as_ref() else { return };
        if lyrics.is_none() {
            return;
        }
        let id = id.clone();
        if self.translation.as_ref().is_some_and(|(v, _)| v == &id) {
            return;
        }
        self.translation = Some((id.clone(), Loadable::Loading));
        let lang = crate::i18n::code();
        self.net.fetch(move |c| {
            let result = c.lyrics_translation(&id, lang);
            Msg::Translation { id, result }
        });
    }

    /// Loads the translation settings, once.
    pub fn want_translation_settings(&mut self) {
        if matches!(self.tr_settings, Loadable::Idle) {
            self.tr_settings = Loadable::Loading;
            self.net.fetch(|c| Msg::TranslationSettings { result: c.translation_settings(), saved: false });
        }
    }

    /// Saves the translation settings: `None` keeps a value, empty clears it.
    pub fn save_translation_settings(&mut self, key: Option<String>, email: Option<String>) {
        self.tr_note = None;
        self.net.fetch(move |c| Msg::TranslationSettings {
            result: c.set_translation_settings(key.as_deref(), email.as_deref()),
            saved: true,
        });
    }

    /// The phone's music: the library's state and songs. Without folders yet,
    /// the phone's Music and Download folders are scanned.
    pub fn load_local(&mut self, force: bool) {
        if !platform::has_music_access() {
            return;
        }
        if matches!(self.local, Loadable::Idle) || force {
            self.local = Loadable::Loading;
            self.net.fetch(|c| Msg::LocalStatus(c.local_library()));
            self.net.fetch(|c| Msg::LocalTracks(c.local_tracks()));
        }
    }

    /// Scans the phone's music again.
    pub fn rescan_local(&mut self) {
        if let Some(s) = self.local_status.as_mut() {
            s.scanning = true;
        }
        self.net.fetch(|c| Msg::LocalStatus(c.rescan_local()));
    }

    /// While a scan runs, asks how it goes.
    pub fn follow_local_scan(&mut self, ctx: &egui::Context) {
        let poll = std::time::Duration::from_millis(900);
        if self.local_status.as_ref().is_some_and(|s| s.scanning) {
            if self.local_polled.is_none_or(|t| t.elapsed() >= poll) {
                self.local_polled = Some(Instant::now());
                self.net.fetch(|c| Msg::LocalStatus(c.local_library()));
            }
            ctx.request_repaint_after(poll);
        }
    }

    fn apply_local_status(&mut self, status: gengfi_model::LocalLibraryStatus) {
        let was_scanning = self.local_status.as_ref().is_some_and(|s| s.scanning);
        if status.folders.is_empty() && !status.scanning {
            let folders = platform::music_dirs();
            if !folders.is_empty() {
                self.net.fetch(move |c| Msg::LocalStatus(c.set_local_folders(&folders)));
            }
        }
        if was_scanning && !status.scanning {
            self.net.fetch(|c| Msg::LocalTracks(c.local_tracks()));
        }
        self.local_status = Some(status);
    }

    fn connect(&mut self) {
        if self.net.client.is_some() || self.connect_tried.is_some_and(|t| t.elapsed() < CONNECT_POLL) {
            return;
        }
        self.connect_tried = Some(Instant::now());
        if let Ok(client) = Client::discover_in(&AppPaths::portable(self.home.clone())) {
            platform::start_playback(client.base_url(), client.token());
            self.net.client = Some(client);
            self.net.start_polling();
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

    /// Loads the fonts for the scripts in what just came (Japanese titles…).
    fn fonts_for(&self, ctx: &egui::Context, msg: &Msg) {
        use crate::perf::fonts_for_value as f;
        match msg {
            Msg::State(Ok(s)) => {
                if let Some(t) = s.current.as_ref().map(|i| &i.track)
                    && self.current().is_none_or(|c| c.video_id != t.video_id)
                {
                    f(ctx, t);
                }
            }
            Msg::Home(Ok(v)) => f(ctx, v),
            Msg::Search { result: Ok(v), .. } => f(ctx, v),
            Msg::Playlists(Ok(v)) => f(ctx, &v.items),
            Msg::Albums(Ok(v)) => f(ctx, &v.items),
            Msg::Artists(Ok(v)) => f(ctx, &v.items),
            Msg::History(Ok(v)) => f(ctx, v),
            Msg::Stats(Ok(v)) => f(ctx, v),
            Msg::Queue(Ok(v)) => f(ctx, v),
            Msg::Lyrics { result: Ok(v), .. } => f(ctx, v),
            Msg::Liked(Ok(v)) | Msg::Playlist(Ok(v)) => f(ctx, v),
            Msg::Album(Ok(v)) => f(ctx, v),
            Msg::Artist(Ok(v)) => f(ctx, v),
            _ => {}
        }
    }

    fn handle(&mut self, ctx: &egui::Context) {
        for msg in self.net.poll() {
            self.fonts_for(ctx, &msg);
            match msg {
                Msg::State(Ok(s)) => {
                    let queue_moved = self.queue_version.is_some_and(|v| v != s.queue_version);
                    self.state = Some(*s);
                    self.state_at = Instant::now();
                    self.ask_like();
                    if queue_moved && matches!(self.sheet, Some(Sheet::Queue)) {
                        self.load_queue();
                    }
                }
                Msg::State(Err(_)) => {}
                Msg::Home(r) => self.shelves = Loadable::from(r),
                Msg::Search { query, result } => {
                    if query == self.search_query {
                        self.search = Loadable::from(result);
                    }
                }
                Msg::Playlists(r) => self.playlists = Loadable::from(r.map(|p| p.items)),
                Msg::Albums(r) => self.albums = Loadable::from(r.map(|p| p.items)),
                Msg::Artists(r) => self.artists = Loadable::from(r.map(|p| p.items)),
                Msg::History(r) => self.history = Loadable::from(r),
                Msg::Stats(r) => self.stats = Loadable::from(r),
                Msg::Queue(r) => self.queue = Loadable::from(r),
                Msg::Lyrics { id, result } => {
                    if self.lyrics.as_ref().is_some_and(|(v, _)| v == &id) {
                        self.lyrics = Some((id, Loadable::from(result)));
                    }
                }
                Msg::Translation { id, result } => {
                    if self.translation.as_ref().is_some_and(|(v, _)| v == &id) {
                        self.translation = Some((id, Loadable::from(result)));
                    }
                }
                Msg::TranslationSettings { result, saved } => match result {
                    Ok(s) => {
                        self.tr_email.clone_from(&s.email);
                        self.tr_key.clear();
                        if saved {
                            self.tr_note = Some((tr("Saved.").to_owned(), false));
                        }
                        self.tr_settings = Loadable::Ready(std::sync::Arc::new(s));
                    }
                    Err(e) if saved => self.tr_note = Some((saving_error(&e.message).to_owned(), true)),
                    Err(e) => self.tr_settings = Loadable::from(Err(e)),
                },
                Msg::Offline { done, result } => {
                    if let Some(text) = self.offline.apply(done, result) {
                        self.toast(text);
                    }
                }
                Msg::LocalStatus(Ok(s)) => self.apply_local_status(s),
                Msg::LocalStatus(Err(e)) => self.local = Loadable::from(Err(e)),
                Msg::LocalTracks(r) => self.local = Loadable::from(r),
                Msg::Like { id, result } => {
                    if let Ok(Some(status)) = result {
                        self.likes.insert(id, status);
                    }
                }
                Msg::Liked(r) => {
                    if let Ok(p) = &r {
                        for t in &p.tracks {
                            self.likes.insert(t.video_id.clone(), gengfi_model::LikeStatus::Like);
                        }
                    }
                    self.detail = Loadable::from(r.map(|p| Detail {
                        subtitle: p.author.map(|a| a.name).unwrap_or_default(),
                        title: p.title,
                        thumbnails: p.thumbnails,
                        tracks: p.tracks,
                        albums: Vec::new(),
                    }));
                }
                Msg::Playlist(r) => {
                    self.detail = Loadable::from(r.map(|p| Detail {
                        subtitle: p.author.map(|a| a.name).unwrap_or_default(),
                        title: p.title,
                        thumbnails: p.thumbnails,
                        tracks: p.tracks,
                        albums: Vec::new(),
                    }));
                }
                Msg::Album(r) => {
                    self.detail = Loadable::from(r.map(|a| {
                        let artists = a.summary.artists.iter().map(|x| x.name.as_str()).collect::<Vec<_>>().join(", ");
                        let year = a.summary.year.clone().unwrap_or_default();
                        Detail {
                            title: a.summary.title,
                            subtitle: [artists, year]
                                .into_iter()
                                .filter(|s| !s.is_empty())
                                .collect::<Vec<_>>()
                                .join(" · "),
                            thumbnails: a.summary.thumbnails,
                            tracks: a.tracks,
                            albums: Vec::new(),
                        }
                    }));
                }
                Msg::Artist(r) => {
                    self.detail = Loadable::from(r.map(|a| Detail {
                        title: a.summary.name,
                        subtitle: a.summary.subtitle.unwrap_or_default(),
                        thumbnails: a.summary.thumbnails,
                        tracks: a.top_songs,
                        albums: a.albums,
                    }));
                }
                Msg::Auth(Ok(a)) => {
                    let was = self.signed_in();
                    self.auth = Some(a);
                    if !was && self.signed_in() && self.screen() == &Screen::Library {
                        self.load_library(false);
                    }
                }
                Msg::Auth(Err(_)) => {}
                Msg::SignedIn(r) => {
                    self.signing_in = false;
                    match r {
                        Ok(a) if a.signed_in => {
                            self.toast(tr("Signed in"));
                            self.auth = Some(a);
                            self.load_home();
                            self.load_library(true);
                        }
                        Ok(a) => self.toast(a.error.unwrap_or_else(|| tr("Sign-in failed").to_owned())),
                        Err(e) => self.toast(e.message),
                    }
                }
                Msg::Art { url, size, image } => self.art.apply(ctx, url, size, image),
                Msg::Done(Err(e)) => self.toast(e.message),
                Msg::Done(Ok(())) => {}
            }
        }
    }

    /// Android's back button: a sheet, the lyrics, then the previous screen.
    fn on_back(&mut self) {
        if self.sheet.is_some() {
            self.sheet = None;
        } else if self.show_lyrics && self.screen() == &Screen::Player {
            self.show_lyrics = false;
        } else if self.stack.len() > 1 {
            self.back();
        } else if self.screen() != &Screen::Home {
            self.go(Screen::Home);
        } else {
            platform::leave();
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
        self.net.drawn();
        // Redrawn only for what moves: the position while playing (often in
        // the player, where the time shows), else now and then.
        ctx.request_repaint_after(match (self.playing(), self.screen() == &Screen::Player) {
            (true, true) => Duration::from_millis(250),
            (true, false) => Duration::from_millis(1000),
            (false, _) => Duration::from_secs(5),
        });
        // Android's back button (seen by the activity, or as a key by egui).
        let key = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::BrowserBack));
        if (platform::take_back() || key) && self.last_back.is_none_or(|t| t.elapsed() > Duration::from_millis(300)) {
            self.last_back = Some(Instant::now());
            self.on_back();
        }
        // Keep clear of the status bar and the navigation bar.
        // Coming back from another app: read them again right away.
        let now_for = (ctx.content_rect().size(), ctx.input(|i| i.viewport().focused.unwrap_or(true)));
        if now_for != self.insets_for {
            self.insets_for = now_for;
            self.insets.0 = None;
        }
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
            // Once the app is up, so the sheet slides in where it can be seen.
            if self.whats_new.is_some() && !self.whats_new_opened && self.sheet.is_none() {
                self.whats_new_opened = true;
                self.open_sheet(Sheet::WhatsNew);
            }
            views::screen(ui, self);
        });
        if let Some((text, at)) = &self.toast {
            if at.elapsed() > Duration::from_secs(3) {
                self.toast = None;
            } else {
                ctx.request_repaint_after(Duration::from_secs(3).saturating_sub(at.elapsed()));
                views::toast(&ctx, text, self.current().is_some());
            }
        }
    }
}

/// A playlist with all its songs: YouTube Music sends them 100 at a time.
/// A page that fails keeps what came before (up to 10,000 songs).
fn whole_playlist(
    first: gengfi_model::Result<gengfi_model::Playlist>,
    mut more: impl FnMut(&str) -> gengfi_model::Result<gengfi_model::Playlist>,
) -> gengfi_model::Result<gengfi_model::Playlist> {
    let mut playlist = first?;
    for _ in 0..100 {
        let Some(next) = playlist.continuation.take() else { break };
        match more(&next) {
            Ok(page) if !page.tracks.is_empty() => {
                playlist.tracks.extend(page.tracks);
                playlist.continuation = page.continuation.filter(|n| *n != next);
            }
            _ => break,
        }
    }
    Ok(playlist)
}

#[cfg(test)]
mod whole_playlist_tests {
    use super::whole_playlist;
    use gengfi_model::{Playlist, Track, VideoId};

    fn page(from: usize, n: usize, next: Option<&str>) -> Playlist {
        Playlist {
            tracks: (from..from + n)
                .map(|i| Track { video_id: VideoId::new(format!("v{i}")), ..Default::default() })
                .collect(),
            continuation: next.map(str::to_owned),
            ..Default::default()
        }
    }

    #[test]
    fn all_pages_are_fetched() {
        let p = whole_playlist(Ok(page(0, 100, Some("a"))), |next| {
            Ok(match next {
                "a" => page(100, 100, Some("b")),
                _ => page(200, 50, None),
            })
        })
        .unwrap();
        assert_eq!(p.tracks.len(), 250);
        assert_eq!(p.tracks[249].video_id.as_str(), "v249");
        assert!(p.continuation.is_none());
    }

    #[test]
    fn a_failing_page_keeps_the_rest() {
        let p = whole_playlist(Ok(page(0, 100, Some("a"))), |_| Err(gengfi_model::GengfiError::network("x"))).unwrap();
        assert_eq!(p.tracks.len(), 100);
    }
}
