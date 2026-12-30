//! The interface: screens, the player under them, and the engine's answers.

use crate::art::Art;
use crate::i18n::tr;
use crate::messages;
use crate::net::{Msg, Net};
use crate::platform;
use crate::playlists::{self, Change, Mine, Picked, Target};
use crate::views;
use crate::views::playlist_menu::Naming;
use egui::{Color32, Ui};
use gengfi_client::Client;
use gengfi_model::paths::AppPaths;
use gengfi_model::service::AuthStatus;
use gengfi_model::{
    Album, AlbumId, AlbumSummary, Artist, ArtistId, ArtistSummary, Command, GengfiError, HistorySection, Lyrics, Page,
    PlaybackStatus, PlayerSnapshot, Playlist, PlaylistId, PlaylistSummary, QueueSnapshot, SearchFilter, SearchResults,
    Shelf, StatsRange, StatsReport, Thumbnail, Track, VideoId,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub use crate::look::{accent, bg};
/// Panels, sheets, fields: one step above the black.
pub const SURFACE: Color32 = Color32::from_rgb(0x12, 0x12, 0x13);
/// What is to be tapped on them: chips, tiles.
pub const RAISED: Color32 = Color32::from_rgb(0x20, 0x20, 0x22);
pub const TEXT: Color32 = Color32::from_rgb(0xF2, 0xF2, 0xF2);
pub const DIM: Color32 = Color32::from_rgb(0xA6, 0xA6, 0xA9);

/// Between two looks for what an Android page left (sign-in, picture).
const LOOK_EVERY: Duration = Duration::from_secs(1);
const CONNECT_POLL: Duration = Duration::from_millis(600);

/// Something loaded from the engine. Shared, so drawing it each frame copies nothing.
#[derive(Debug, Default)]
pub enum Loadable<T> {
    #[default]
    Idle,
    Loading,
    Ready(Arc<T>),
    Failed(GengfiError),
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
        r.map_or_else(Self::Failed, |v| Self::Ready(Arc::new(v)))
    }

    /// Asked again: what is there stays on screen until the answer comes.
    fn ask(&mut self) {
        if !matches!(self, Self::Ready(_)) {
            *self = Self::Loading;
        }
    }

    /// The answer. One that failed doesn't take away what was there: its
    /// error is given back, to be said.
    fn answer(&mut self, r: gengfi_model::Result<T>) -> Option<GengfiError> {
        match r {
            Err(e) if matches!(self, Self::Ready(_)) => Some(e),
            r => {
                *self = Self::from(r);
                None
            }
        }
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
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct Detail {
    pub title: String,
    pub subtitle: String,
    pub thumbnails: Vec<Thumbnail>,
    pub tracks: Vec<Track>,
    /// An artist's albums.
    pub albums: Vec<AlbumSummary>,
    /// The user's own playlist.
    pub editable: bool,
}

impl From<Playlist> for Detail {
    fn from(p: Playlist) -> Self {
        Detail {
            subtitle: p.author.map(|a| a.name).unwrap_or_default(),
            title: p.title,
            thumbnails: p.thumbnails,
            tracks: p.tracks,
            albums: Vec::new(),
            editable: p.editable,
        }
    }
}

impl From<Album> for Detail {
    fn from(a: Album) -> Self {
        let artists = a.summary.artists.iter().map(|x| x.name.as_str()).collect::<Vec<_>>().join(", ");
        let year = a.summary.year.clone().unwrap_or_default();
        Detail {
            title: a.summary.title,
            subtitle: [artists, year].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · "),
            thumbnails: a.summary.thumbnails,
            tracks: a.tracks,
            ..Default::default()
        }
    }
}

impl From<Artist> for Detail {
    fn from(a: Artist) -> Self {
        Detail {
            title: a.summary.name,
            subtitle: a.summary.subtitle.unwrap_or_default(),
            thumbnails: a.summary.thumbnails,
            tracks: a.top_songs,
            albums: a.albums,
            editable: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Screen {
    Home,
    Search,
    Library,
    Stats,
    More,
    Detail(DetailKey),
    /// A friend's listening room.
    Together,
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
    /// What can be done with a song.
    Song(Box<Track>),
    /// What can be done with a playlist.
    Playlist(Target),
    NamePlaylist(Naming),
    DeletePlaylist(Target),
    /// The playlists a song can go to.
    AddTo(Box<Track>),
    /// An invitation to a friend's room.
    Listen(Box<gengfi_model::listen::ListenLink>),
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
    /// The kind of results shown.
    pub search_filter: SearchFilter,
    /// The page of results asked for last, after the first one; and whether
    /// it failed (the user may ask again).
    search_next: Option<String>,
    pub search_stuck: bool,
    /// Where a finger moves the page.
    pub reach: egui::Rect,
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
    /// The playlists, albums and artists opened lately, the last one at the
    /// end: going back to one of them shows it at once.
    details: Vec<(DetailKey, Loadable<Detail>)>,
    toast: Option<(String, Instant)>,
    login_checked: Option<Instant>,
    /// Position being dragged on the seek bar (0..=1).
    pub seek_drag: Option<f32>,
    pub signing_in: bool,
    last_back: Option<Instant>,
    /// What the bars and the camera take of the screen, in points, and when
    /// it was last read.
    insets: (Option<Instant>, egui::Margin),
    /// Window size (points) and focus when the insets were last read.
    insets_for: (egui::Vec2, bool),
    pub look: crate::look::Look,
    /// Pinned playlists and their custom covers.
    pub mine: Mine,
    /// The playlist name being typed.
    pub name_draft: String,
    /// Android's picture picker is open: its answer is looked for often.
    picking: bool,
    /// The text field the keyboard writes in.
    pub typing: Option<views::field::Typing>,
    /// The keyboard's height, in points from the bottom of the screen.
    pub keyboard: f32,
    /// The page was pulled down: loading again since then.
    pub refreshing: Option<Instant>,
    /// When Home last came.
    home_at: Option<Instant>,
    /// The last searches, the latest first.
    pub searches: Vec<String>,
    /// A link shared by another app, until the engine is ready; and the song
    /// of the last one.
    link: Option<crate::links::Link>,
    pub shared: Option<VideoId>,
    /// What is looked for in the playlist on screen.
    pub find: Option<(DetailKey, String)>,
    /// What is never played, as listed in the settings (of that many entries).
    pub blocked: (usize, Loadable<gengfi_model::Blocklist>),
    pub scrobble: views::scrobble::Scrobble,
    pub room: views::together::Together,
    /// When the sign-in page was opened, and since when the app is in front.
    login_opened: Option<Instant>,
    in_front: Option<Instant>,
}

/// The file of the last searches.
const SEARCHES: &str = "searches.json";

fn read_searches(home: &std::path::Path) -> Vec<String> {
    let text = std::fs::read_to_string(home.join(SEARCHES)).ok();
    text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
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
        let whats_new =
            crate::whats_new::after_update(&home, &files).map(|seen| crate::whats_new::fetch(&cc.egui_ctx, seen));
        let app = Self { whats_new, ..Self::start(&cc.egui_ctx, home, files) };
        crate::update::check(app.update.clone(), cc.egui_ctx.clone());
        platform::set_screen(&cc.egui_ctx);
        app
    }

    /// The app before anything is asked to the engine or to GitHub.
    pub(crate) fn start(ctx: &egui::Context, home: PathBuf, files: PathBuf) -> Self {
        let look = crate::look::Look::load(&home);
        look.apply();
        views::style(ctx);
        ctx.set_fonts(crate::perf::base_fonts());
        ctx.set_zoom_factor(f32::from(look.text_size) / 100.0);
        Self {
            look,
            searches: read_searches(&home),
            mine: Mine::load(&home),
            name_draft: String::new(),
            picking: false,
            typing: None,
            keyboard: 0.0,
            refreshing: None,
            home_at: None,
            link: None,
            shared: None,
            find: None,
            blocked: Default::default(),
            scrobble: Default::default(),
            room: Default::default(),
            login_opened: None,
            in_front: None,
            net: Net::new(ctx.clone()),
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
            search_filter: SearchFilter::All,
            search_next: None,
            search_stuck: false,
            reach: egui::Rect::NOTHING,
            search_draft: String::new(),
            search_typed: None,
            sheet: match std::env::var("GENGFI_MOBILE_SHEET").as_deref() {
                Ok("queue") => Some(Sheet::Queue),
                Ok("sound") => Some(Sheet::Sound),
                _ => None,
            },
            sheet_at: Instant::now(),
            update: Default::default(),
            search: Loadable::Idle,
            playlists: Loadable::Idle,
            albums: Loadable::Idle,
            artists: Loadable::Idle,
            history: Loadable::Idle,
            lib_tab: LibTab::Playlists,
            lib_sort: LibSort::Recent,
            whats_new: None,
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
            details: Vec::new(),
            toast: None,
            login_checked: None,
            seek_drag: None,
            signing_in: false,
            last_back: None,
            insets: (None, egui::Margin::ZERO),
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
            // A page opened too long ago to be kept, or that had failed.
            if let Screen::Detail(key) = self.screen().clone()
                && !self.detail(&key).is_settled()
            {
                self.load_detail(key);
            }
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
            Screen::Detail(key) => self.load_detail(key.clone()),
            Screen::More => self.net.fetch(|c| Msg::Auth(c.auth_status())),
            _ => {}
        }
    }

    pub fn load_home(&mut self) {
        self.shelves.ask();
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
                self.load_playlists();
            }
            LibTab::Albums => {
                self.albums.ask();
                self.net
                    .fetch(|c| Msg::Albums(every_page(c.library_albums(None), |next| c.library_albums(Some(next)))));
            }
            LibTab::Artists => {
                self.artists.ask();
                self.net
                    .fetch(|c| Msg::Artists(every_page(c.library_artists(None), |next| c.library_artists(Some(next)))));
            }
            LibTab::History => {
                self.history.ask();
                self.net.fetch(|c| Msg::History(c.history()));
            }
            LibTab::Local | LibTab::Offline => {}
        }
    }

    /// Loads the page on screen again (it was pulled down).
    pub fn refresh(&mut self, screen: &Screen) {
        self.refreshing = Some(Instant::now());
        match screen {
            Screen::Home => self.load_home(),
            Screen::Library => self.load_library(true),
            Screen::Stats => self.load_stats(),
            Screen::Detail(key) => self.load_detail(key.clone()),
            _ => self.refreshing = None,
        }
    }

    /// Whether pulling `screen` down does something.
    pub fn refreshes(&self, screen: &Screen) -> bool {
        match screen {
            Screen::Home | Screen::Stats | Screen::Detail(_) => true,
            Screen::Library => self.lib_tab != LibTab::Offline && (self.signed_in() || self.lib_tab == LibTab::Local),
            _ => false,
        }
    }

    /// Back in front of the app: Home again when it is old, or had failed.
    fn freshen(&mut self) {
        const OLD: Duration = Duration::from_secs(60 * 60);
        let old = self.home_at.is_none_or(|t| t.elapsed() > OLD);
        if self.net.client.is_some() && old && !matches!(self.shelves, Loadable::Idle | Loadable::Loading) {
            // Not again before a while, should it fail too.
            self.home_at = Some(Instant::now());
            self.load_home();
        }
    }

    pub fn load_playlists(&mut self) {
        self.playlists.ask();
        self.net
            .fetch(|c| Msg::Playlists(every_page(c.library_playlists(None), |next| c.library_playlists(Some(next)))));
    }

    /// Whether the user may rename or delete a playlist: known for sure once
    /// it was opened; before, one of the library's.
    pub fn can_edit(&self, id: &PlaylistId) -> bool {
        if !self.signed_in() || id.as_str() == PlaylistId::LIKED_MUSIC {
            return false;
        }
        if let Loadable::Ready(page) = self.detail(&DetailKey::Playlist(id.clone())) {
            return page.editable;
        }
        matches!(&self.playlists, Loadable::Ready(list) if list.iter().any(|p| playlists::same(&p.id, id)))
    }

    /// Opens a playlist's menu.
    pub fn playlist_menu(&mut self, target: Target) {
        // Whether it is the user's own: the library tells.
        if self.signed_in() && !self.playlists.is_settled() {
            self.load_playlists();
        }
        self.open_sheet(Sheet::Playlist(target));
    }

    /// Asks which playlist `track` goes to.
    pub fn choose_playlist(&mut self, track: &Track) {
        if !self.signed_in() {
            self.toast(tr("Sign in to YouTube Music to manage playlists."));
            return;
        }
        if !self.playlists.is_settled() {
            self.load_playlists();
        }
        self.open_sheet(Sheet::AddTo(Box::new(track.clone())));
    }

    /// Changes a playlist of the account; shown once YouTube Music did it.
    fn change_playlist(
        &self,
        id: &PlaylistId,
        change: Change,
        job: impl FnOnce(&Client, &PlaylistId) -> gengfi_model::Result<()> + Send + 'static,
    ) {
        let id = id.clone();
        self.net.fetch(move |c| Msg::PlaylistChanged(job(c, &id).map(|()| (id, change))));
    }

    pub fn rename_playlist(&self, id: &PlaylistId, title: String) {
        self.change_playlist(id, Change::Renamed(title.clone()), move |c, id| c.rename_playlist(id, &title));
    }

    pub fn delete_playlist(&self, id: &PlaylistId, title: String) {
        self.change_playlist(id, Change::Deleted(title), |c, id| c.delete_playlist(id));
    }

    pub fn add_song(&self, id: &PlaylistId, title: String, song: VideoId) {
        self.change_playlist(id, Change::Added(title), move |c, id| c.add_to_playlist(id, &[song]));
    }

    pub fn remove_song(&self, id: &PlaylistId, item: gengfi_model::service::PlaylistItemRef) {
        self.change_playlist(id, Change::Removed(item.clone()), move |c, id| playlists::remove_song(c, id, &item));
    }

    pub fn create_playlist(&self, title: String, song: Option<VideoId>) {
        self.net.fetch(move |c| {
            Msg::PlaylistChanged(playlists::create(c, &title, song).map(|id| (id, Change::Created(title))))
        });
    }

    /// Opens Android's picture picker for a playlist's cover.
    pub fn pick_cover(&mut self, id: &PlaylistId) {
        match Mine::pick_for(&self.files, id) {
            Ok(()) => {
                self.picking = true;
                platform::pick_cover();
            }
            Err(e) => self.toast(e.to_string()),
        }
    }

    fn check_picked(&mut self) {
        let Some(picked) = self.mine.picked(&self.files) else { return };
        self.picking = false;
        match picked {
            Picked::Set => self.toast(tr("Picture changed on this phone. YouTube Music keeps its own.")),
            Picked::Failed => self.toast(tr("This picture can't be used. Try another one.")),
            Picked::Cancelled => {}
        }
    }

    /// Shows a change made on the account. The lists on screen are changed in
    /// place: YouTube Music takes a while to give them up to date.
    fn playlist_changed(&mut self, id: &PlaylistId, change: Change) {
        let ours = |key: &DetailKey| matches!(key, DetailKey::Playlist(p) if playlists::same(p, id));
        let mut nothing = Vec::new();
        let library = match &mut self.playlists {
            Loadable::Ready(list) => Arc::make_mut(list),
            _ => &mut nothing,
        };
        let page = self.details.iter_mut().find(|(key, _)| ours(key)).and_then(|(_, page)| match page {
            Loadable::Ready(page) => Some(Arc::make_mut(page)),
            _ => None,
        });
        let said = match change {
            Change::Renamed(title) => {
                library.iter_mut().filter(|p| playlists::same(&p.id, id)).for_each(|p| p.title.clone_from(&title));
                if let Some(page) = page {
                    page.title.clone_from(&title);
                }
                self.mine.renamed(id, &title);
                tr("Renamed to “{title}”").replace("{title}", &title)
            }
            Change::Deleted(title) => {
                library.retain(|p| !playlists::same(&p.id, id));
                self.details.retain(|(key, _)| !ours(key));
                self.mine.deleted(id);
                if self.offline.pinned(id) {
                    self.offline.send(&self.net, crate::offline::OfflineAction::Unpin(id.clone()));
                }
                if matches!(self.screen(), Screen::Detail(key) if ours(key)) {
                    self.back();
                }
                self.stack.retain(|s| !matches!(s, Screen::Detail(key) if ours(key)));
                tr("“{title}” deleted").replace("{title}", &title)
            }
            Change::Created(title) => {
                let new = PlaylistSummary { id: id.clone(), title: title.clone(), ..Default::default() };
                library.insert(0, new);
                tr("“{title}” created").replace("{title}", &title)
            }
            Change::Added(title) => {
                // Read again the next time it is opened, or now.
                self.details.retain(|(key, _)| !ours(key));
                if let Screen::Detail(key) = self.screen().clone()
                    && ours(&key)
                {
                    self.load_detail(key);
                }
                tr("Added to “{title}”").replace("{title}", &title)
            }
            Change::Removed(item) => {
                if let Some(page) = page {
                    page.tracks.retain(|t| t.set_video_id.as_ref() != Some(&item.set_video_id));
                }
                tr("Removed from the playlist").to_owned()
            }
        };
        self.sorted = Default::default();
        self.toast(said);
    }

    pub fn load_stats(&mut self) {
        let range = self.stats_range;
        self.stats = Loadable::Loading;
        self.net.fetch(move |c| Msg::Stats(range, c.stats(range)));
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

    /// Keeps the search on screen among the last ones: it was of use.
    pub fn keep_search(&mut self) {
        const KEPT: usize = 10;
        let query = self.search_query.clone();
        if !self.look.recent_searches || query.is_empty() || self.searches.first() == Some(&query) {
            return;
        }
        self.searches.retain(|s| *s != query);
        self.searches.insert(0, query);
        self.searches.truncate(KEPT);
        self.save_searches();
    }

    pub fn save_searches(&self) {
        let file = self.home.join(SEARCHES);
        if self.searches.is_empty() {
            let _ = std::fs::remove_file(file);
        } else if let Ok(text) = serde_json::to_string(&self.searches) {
            let _ = std::fs::write(file, text);
        }
    }

    /// Opens a link to YouTube: the song's menu, or the playlist.
    pub fn open_link(&mut self, link: crate::links::Link) {
        use crate::links::Link;
        if self.net.client.is_none() && !cfg!(test) {
            self.link = Some(link);
            return;
        }
        match link {
            Link::Song(id) => {
                self.toast(tr("Opening the link…"));
                self.net.fetch(move |c| Msg::Shared(c.track(&id).map(Box::new)));
            }
            Link::Playlist(id) => self.go(Screen::Detail(DetailKey::Playlist(id))),
            Link::Room(link) => self.open_sheet(Sheet::Listen(link)),
        }
    }

    /// What another app shared to Geng-fi.
    fn check_shared(&mut self) {
        if let Some(text) = platform::take_shared() {
            match crate::links::find(&text) {
                Some(link) => self.open_link(link),
                None => self.toast(tr("There is no YouTube link in what was shared.")),
            }
        } else if self.net.client.is_some()
            && let Some(link) = self.link.take()
        {
            self.open_link(link);
        }
    }

    /// The list of what is never played, again when it changed.
    pub fn want_blocked(&mut self) {
        let count = self.state.as_ref().map_or(0, |s| s.blocked_count);
        if count != self.blocked.0 || (count > 0 && matches!(self.blocked.1, Loadable::Idle)) {
            self.blocked.0 = count;
            if !matches!(self.blocked.1, Loadable::Ready(_)) {
                self.blocked.1 = Loadable::Loading;
            }
            self.net.fetch(|c| Msg::Blocked(c.blocklist()));
        }
    }

    /// Moves a song of the queue; shown at once, before the engine answers.
    pub fn move_queued(&mut self, item_id: u64, from: usize, to: usize) {
        if from == to || self.refused(&Command::MoveInQueue { item_id, to_index: to }) {
            return;
        }
        if let Loadable::Ready(queue) = &mut self.queue
            && from < queue.items.len()
        {
            let items = &mut Arc::make_mut(queue).items;
            let item = items.remove(from);
            items.insert(to.min(items.len()), item);
        }
        self.command(Command::MoveInQueue { item_id, to_index: to });
    }

    pub fn run_search(&mut self, query: String) {
        let query = query.trim().to_owned();
        if query.is_empty() {
            return;
        }
        self.search_query = query;
        self.filter_search(SearchFilter::All);
    }

    /// Searches again for one kind of results, or for every kind.
    pub fn filter_search(&mut self, filter: SearchFilter) {
        self.search_filter = filter;
        self.search = Loadable::Loading;
        self.load_results(None);
    }

    /// The end of the results is near: asks for the next ones, once.
    pub fn more_results(&mut self) {
        let Loadable::Ready(results) = &self.search else { return };
        let next = results.continuation.clone();
        if next.is_some() && next != self.search_next {
            self.load_results(next);
        }
    }

    fn load_results(&mut self, next: Option<String>) {
        self.search_next = next.clone();
        self.search_stuck = false;
        let (query, filter) = (self.search_query.clone(), self.search_filter);
        self.net.fetch(move |c| {
            let result = c.search(&query, filter, next.as_deref()).map(Box::new);
            Msg::Search { query, filter, next, result }
        });
    }

    /// Adds the page of results `next` after the ones on screen.
    fn append_results(&mut self, next: String, result: gengfi_model::Result<Box<SearchResults>>) {
        let Loadable::Ready(shown) = &mut self.search else { return };
        if shown.continuation.as_ref() != Some(&next) {
            return;
        }
        match result {
            Ok(more) => {
                let shown = Arc::make_mut(shown);
                shown.continuation = more.continuation.filter(|n| *n != next && !more.sections.is_empty());
                shown.sections.extend(more.sections);
            }
            Err(_) => self.search_stuck = true,
        }
    }

    /// The page of `key`, as far as it is loaded.
    pub fn detail(&self, key: &DetailKey) -> Loadable<Detail> {
        self.details.iter().find(|(k, _)| k == key).map_or(Loadable::Idle, |(_, page)| page.clone())
    }

    /// Asks for the page of `key`. One already there stays on screen until
    /// the answer comes.
    pub fn load_detail(&mut self, key: DetailKey) {
        /// Pages kept: a long way back.
        const KEPT: usize = 8;
        let page = match self.detail(&key) {
            Loadable::Loading => return,
            Loadable::Ready(page) => Loadable::Ready(page),
            _ => Loadable::Loading,
        };
        self.details.retain(|(k, _)| *k != key);
        self.details.push((key.clone(), page));
        if self.details.len() > KEPT {
            self.details.remove(0);
        }
        self.net.fetch(move |c| {
            let result = match &key {
                DetailKey::Playlist(id) => {
                    whole_playlist(c.playlist(id, None), |next| c.playlist(id, Some(next))).map(Detail::from)
                }
                DetailKey::Liked => {
                    whole_playlist(c.liked_songs(None), |next| c.liked_songs(Some(next))).map(Detail::from)
                }
                DetailKey::Album(id) => c.album(id).map(Detail::from),
                DetailKey::Artist(id) => c.artist(id).map(Detail::from),
            };
            Msg::Detail { key, result }
        });
    }

    pub fn command(&mut self, command: Command) {
        if self.refused(&command) {
            return;
        }
        self.net.command(command);
    }

    /// Goes to `position_ms` in the song; shown at once, before the engine answers.
    pub fn seek(&mut self, position_ms: u64) {
        if self.refused(&Command::Seek { position_ms }) {
            return;
        }
        if let Some(state) = self.state.as_mut() {
            state.position_ms = position_ms;
            self.state_at = Instant::now();
        }
        self.command(Command::Seek { position_ms });
    }

    /// Changes one playback setting.
    pub fn set_settings(&mut self, change: impl FnOnce(&mut gengfi_model::settings::PlaybackSettings)) {
        let Some(state) = self.state.as_ref() else { return };
        let mut settings = state.settings.clone();
        change(&mut settings);
        if self.refused(&Command::SetPlaybackSettings { settings: settings.clone() }) {
            return;
        }
        let Some(state) = self.state.as_mut() else { return };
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
        self.state.as_ref().is_some_and(|s| {
            matches!(s.status, PlaybackStatus::Playing | PlaybackStatus::Buffering | PlaybackStatus::Loading)
        })
    }

    /// The song is on its way: found, then downloaded.
    pub fn waiting(&self) -> bool {
        self.state.as_ref().is_some_and(|s| matches!(s.status, PlaybackStatus::Loading | PlaybackStatus::Buffering))
    }

    /// Plays or pauses; shown at once, before the engine answers.
    pub fn toggle_play(&mut self) {
        let position = self.position_ms();
        // In a friend's room: for this phone only.
        let command = match (self.follows_friend(), self.playing()) {
            (false, _) => Command::TogglePlay,
            (true, true) => Command::Pause,
            (true, false) => Command::Play,
        };
        if let Some(state) = self.state.as_mut() {
            state.position_ms = position;
            state.status = match state.status {
                PlaybackStatus::Paused | PlaybackStatus::Stopped => PlaybackStatus::Buffering,
                _ => PlaybackStatus::Paused,
            };
            self.state_at = Instant::now();
        }
        self.command(command);
    }

    /// Shuffle and repeat, shown at once too.
    pub fn toggle_shuffle(&mut self) {
        if self.refused(&Command::ToggleShuffle) {
            return;
        }
        if let Some(state) = self.state.as_mut() {
            state.shuffle = !state.shuffle;
        }
        self.command(Command::ToggleShuffle);
    }

    pub fn cycle_repeat(&mut self) {
        if self.refused(&Command::CycleRepeat) {
            return;
        }
        if let Some(state) = self.state.as_mut() {
            state.repeat = state.repeat.cycle();
        }
        self.command(Command::CycleRepeat);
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
        self.login_opened = Some(Instant::now());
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
        self.home_at = None;
        self.details.clear();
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

    pub fn disliked(&self, track: &Track) -> bool {
        self.likes.get(&track.video_id).copied().or(track.like_status) == Some(gengfi_model::LikeStatus::Dislike)
    }

    /// Tells YouTube Music to play less of this, or takes it back.
    pub fn toggle_dislike(&mut self, track: &Track) {
        use gengfi_model::LikeStatus;
        if !self.signed_in() {
            self.toast(tr("Sign in to YouTube Music to dislike songs."));
            return;
        }
        let was = self.disliked(track);
        let rating = if was { LikeStatus::Indifferent } else { LikeStatus::Dislike };
        self.likes.insert(track.video_id.clone(), rating);
        self.command(Command::Rate { video_id: Some(track.video_id.clone()), rating });
        self.toast(if was { tr("Dislike taken back") } else { tr("Disliked: YouTube Music will suggest less of it") });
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
        if self.login_checked.is_some_and(|t| t.elapsed() < LOOK_EVERY) {
            return;
        }
        self.login_checked = Some(Instant::now());
        self.check_picked();
        let file = self.files.join("login-cookies.txt");
        if let Ok(text) = std::fs::read_to_string(&file) {
            let _ = std::fs::remove_file(&file);
            self.signing_in = true;
            self.login_opened = None;
            self.net.fetch(move |c| Msg::SignedIn(c.login_cookies(&text)));
        } else if let (Some(opened), Some(front)) = (self.login_opened, self.in_front)
            && front > opened
            && front.elapsed() > LOOK_EVERY * 2
        {
            // Back from the sign-in page without signing in.
            self.signing_in = false;
            self.login_opened = None;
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
            Msg::Stats(_, Ok(v)) => f(ctx, v),
            Msg::Queue(Ok(v)) => f(ctx, v),
            Msg::Lyrics { result: Ok(v), .. } => f(ctx, v),
            Msg::Detail { result: Ok(v), .. } => f(ctx, v),
            Msg::Shared(Ok(v)) => f(ctx, v),
            Msg::Blocked(Ok(v)) => f(ctx, v),
            Msg::Room { result: Ok(v), .. } => f(ctx, v),
            _ => {}
        }
    }

    pub(crate) fn handle(&mut self, ctx: &egui::Context) {
        for msg in self.net.poll() {
            self.fonts_for(ctx, &msg);
            match msg {
                Msg::State(Ok(s)) => {
                    let queue_moved = self.queue_version.is_some_and(|v| v != s.queue_version);
                    let old = self.state.as_ref();
                    if let Some(error) = &s.error
                        && old.and_then(|old| old.error.as_ref()) != Some(error)
                    {
                        // The player may have gone to the next song already.
                        let song = s.current.as_ref();
                        let same = song.map(|i| i.id) == old.and_then(|old| old.current.as_ref()).map(|i| i.id);
                        let title = song.filter(|_| same).map(|i| i.track.title.as_str());
                        self.toast(messages::playback_error(error, title));
                    }
                    self.state = Some(*s);
                    self.state_at = Instant::now();
                    self.ask_like();
                    if queue_moved && matches!(self.sheet, Some(Sheet::Queue)) {
                        self.load_queue();
                    }
                }
                Msg::State(Err(_)) => {}
                Msg::Home(r) => {
                    if r.is_ok() {
                        self.home_at = Some(Instant::now());
                    }
                    let error = self.shelves.answer(r);
                    self.refreshed(error);
                }
                Msg::Search { query, filter, next, result } => {
                    if query == self.search_query && filter == self.search_filter {
                        match next {
                            None => self.search = Loadable::from(result.map(|r| *r)),
                            Some(next) => self.append_results(next, result),
                        }
                    }
                }
                Msg::Shared(Ok(track)) => {
                    self.toast = None;
                    self.shared = Some(track.video_id.clone());
                    self.open_sheet(Sheet::Song(track));
                }
                Msg::Shared(Err(e)) => self.toast(messages::error(&e)),
                Msg::Blocked(r) => self.blocked.1 = Loadable::from(r),
                Msg::Room { turn, asked, result } => self.room_answered(turn, asked, result),
                Msg::Scrobble(r) => self.scrobble.doc = Loadable::from(r),
                Msg::Playlists(r) => {
                    if let Ok(list) = &r {
                        list.items.iter().for_each(|p| self.mine.seen(&p.id, &p.title, &p.thumbnails));
                    }
                    let error = self.playlists.answer(r.map(|p| p.items));
                    self.refreshed(error);
                }
                Msg::PlaylistChanged(Ok((id, change))) => self.playlist_changed(&id, change),
                Msg::PlaylistChanged(Err(e)) => self.toast(messages::error(&e)),
                Msg::Albums(r) => {
                    let error = self.albums.answer(r.map(|p| p.items));
                    self.refreshed(error);
                }
                Msg::Artists(r) => {
                    let error = self.artists.answer(r.map(|p| p.items));
                    self.refreshed(error);
                }
                Msg::History(r) => {
                    let error = self.history.answer(r);
                    self.refreshed(error);
                }
                Msg::Stats(range, r) => {
                    self.refreshing = None;
                    if range == self.stats_range {
                        self.stats = Loadable::from(r);
                    }
                }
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
                Msg::LocalTracks(r) => {
                    self.refreshing = None;
                    self.local = Loadable::from(r);
                }
                Msg::Like { id, result } => {
                    if let Ok(Some(status)) = result {
                        self.likes.insert(id, status);
                    }
                }
                Msg::Detail { key, result } => {
                    if let (DetailKey::Liked, Ok(liked)) = (&key, &result) {
                        for t in &liked.tracks {
                            self.likes.insert(t.video_id.clone(), gengfi_model::LikeStatus::Like);
                        }
                    }
                    if let (DetailKey::Playlist(id), Ok(page)) = (&key, &result) {
                        self.mine.seen(id, &page.title, &page.thumbnails);
                    }
                    self.refreshed(result.as_ref().err().cloned().filter(|_| self.refreshing.is_some()));
                    // Not for the page on screen when the user moved on since.
                    if let Some((_, page)) = self.details.iter_mut().find(|(k, _)| *k == key)
                        && (result.is_ok() || !matches!(page, Loadable::Ready(_)))
                    {
                        *page = Loadable::from(result);
                    }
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
                            self.shelves = Loadable::Idle;
                            self.load_home();
                            self.load_library(true);
                        }
                        Ok(a) => self.toast(a.error.unwrap_or_else(|| tr("Sign-in failed").to_owned())),
                        Err(e) => self.toast(messages::error(&e)),
                    }
                }
                Msg::Art { url, size, image } => self.art.apply(ctx, url, size, image),
                Msg::Done(Err(e)) => self.toast(messages::error(&e)),
                Msg::Done(Ok(())) => {}
            }
        }
    }

    /// What was loading again came, or not: `error` says why.
    fn refreshed(&mut self, error: Option<GengfiError>) {
        if let Some(e) = error
            && self.refreshing.is_some()
        {
            self.toast(messages::error(&e));
        }
        self.refreshing = None;
    }

    /// Android's back button: a sheet, the lyrics, then the previous screen.
    fn on_back(&mut self) {
        views::field::close(self);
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
        self.check_shared();
        self.follow_room(&ctx);
        self.net.drawn();
        // Redrawn only for what moves: the position while playing (often in
        // the player, where the time shows), else now and then.
        ctx.request_repaint_after(match (self.playing(), self.screen() == &Screen::Player) {
            (true, true) => Duration::from_millis(250),
            (true, false) => Duration::from_millis(1000),
            (false, _) => Duration::from_secs(5),
        });
        if self.picking || self.login_opened.is_some() {
            ctx.request_repaint_after(LOOK_EVERY);
        }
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
            if now_for.1 != self.insets_for.1 {
                self.in_front = now_for.1.then(Instant::now);
                if now_for.1 {
                    self.freshen();
                }
            }
            self.insets_for = now_for;
            self.insets.0 = None;
        }
        // The keyboard slides in and out: followed closely while it is wanted.
        let every = Duration::from_millis(if self.typing.is_some() || self.keyboard > 0.0 { 60 } else { 1000 });
        if self.insets.0.is_none_or(|t| t.elapsed() > every) {
            let ppp = ui.pixels_per_point();
            let sizes = platform::insets().map(|px| px as f32 / ppp);
            let [top, bottom, left, right, _] = sizes.map(|pt| pt.round().min(120.0) as i8);
            self.insets = (Some(Instant::now()), egui::Margin { top, bottom, left, right });
            if (self.keyboard - sizes[4]).abs() > 0.5 {
                self.keyboard = sizes[4];
                ctx.request_repaint();
            }
        }
        let margin = self.insets.1;
        egui::CentralPanel::default().frame(egui::Frame::new().fill(bg()).inner_margin(margin)).show(ui, |ui| {
            if self.net.client.is_none() {
                views::starting(ui, self);
                return;
            }
            // Once the app is up, so the sheet slides in where it can be seen.
            if self.whats_new.is_some() && !self.whats_new_opened && self.sheet.is_none() {
                self.whats_new_opened = true;
                self.open_sheet(Sheet::WhatsNew);
            }
            views::screen(ui, self);
        });
        views::field::left(self);
        if let Some((text, at)) = &self.toast {
            if at.elapsed() > Duration::from_secs(3) {
                self.toast = None;
            } else {
                ctx.request_repaint_after(Duration::from_secs(3).saturating_sub(at.elapsed()));
                let lift = self.keyboard.max(f32::from(margin.bottom));
                views::toast(&ctx, text, self.current().is_some() && self.keyboard == 0.0, lift);
            }
        }
    }
}

/// A list of the library with all its pages: YouTube Music sends it by parts.
/// A page that fails keeps what came before.
fn every_page<T>(
    first: gengfi_model::Result<Page<T>>,
    mut more: impl FnMut(&str) -> gengfi_model::Result<Page<T>>,
) -> gengfi_model::Result<Page<T>> {
    let mut list = first?;
    for _ in 0..40 {
        let Some(next) = list.continuation.take() else { break };
        match more(&next) {
            Ok(page) if !page.items.is_empty() => {
                list.items.extend(page.items);
                list.continuation = page.continuation.filter(|n| *n != next);
            }
            _ => break,
        }
    }
    Ok(list)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Phone, song};
    use egui::{pos2, vec2};

    fn page(title: &str) -> Detail {
        Detail { title: title.into(), tracks: vec![song(title, &format!("A song of {title}"))], ..Default::default() }
    }

    fn open(phone: &mut Phone, key: DetailKey) {
        phone.app.go(Screen::Detail(key));
        phone.frame(vec![]);
    }

    fn answer(phone: &mut Phone, key: DetailKey, result: gengfi_model::Result<Detail>) {
        phone.app.net.answer(Msg::Detail { key, result });
        phone.frame(vec![]);
    }

    #[test]
    fn going_back_from_an_album_shows_its_artist_again() {
        let (artist, album) = (DetailKey::Artist("UC1".into()), DetailKey::Album("MPRE1".into()));
        let mut phone = Phone::new();
        open(&mut phone, artist.clone());
        answer(&mut phone, artist, Ok(page("Ada")));
        assert!(phone.reads("Ada"));
        open(&mut phone, album.clone());
        assert!(!phone.reads("Ada"), "the album is loading");
        answer(&mut phone, album, Ok(page("Aerials")));
        assert!(phone.reads("Aerials"));
        phone.app.back();
        phone.frame(vec![]);
        assert!(phone.reads("Ada") && !phone.reads("Aerials"), "{:?}", phone.texts());
    }

    #[test]
    fn a_late_answer_does_not_replace_the_page_on_screen() {
        let (slow, quick) = (DetailKey::Playlist("PLslow".into()), DetailKey::Album("MPRE1".into()));
        let mut phone = Phone::new();
        open(&mut phone, slow.clone());
        phone.app.back();
        open(&mut phone, quick.clone());
        answer(&mut phone, quick, Ok(page("Aerials")));
        answer(&mut phone, slow, Ok(page("Slow list")));
        assert!(phone.reads("Aerials") && !phone.reads("Slow list"), "{:?}", phone.texts());
    }

    #[test]
    fn a_page_that_failed_can_be_asked_again() {
        let key = DetailKey::Album("MPRE1".into());
        let mut phone = Phone::new();
        open(&mut phone, key.clone());
        answer(
            &mut phone,
            key.clone(),
            Err(gengfi_model::GengfiError::network("io: Connection refused (os error 61)")),
        );
        assert!(phone.texts().iter().all(|t| !t.contains("os error")), "{:?}", phone.texts());
        phone.tap_text("Try again");
        assert!(!phone.reads("Try again"), "loading");
        answer(&mut phone, key, Ok(page("Aerials")));
        assert!(phone.reads("Aerials"));
    }

    #[test]
    fn a_song_that_cannot_play_says_why() {
        let mut phone = Phone::playing(song("v1", "Aerials"));
        let mut state = phone.app.state.clone().unwrap();
        state.error = Some("android_vr: UNPLAYABLE: This video is not available in your country".into());
        for _ in 0..2 {
            phone.app.net.answer(Msg::State(Ok(Box::new(state.clone()))));
            phone.frame(vec![]);
        }
        let said = phone.app.toast.as_ref().map(|(text, _)| text.clone());
        assert_eq!(said.as_deref(), Some("“Aerials” isn't available in your country."));
        // Said once, not at each answer of the player.
        phone.app.toast = None;
        phone.app.net.answer(Msg::State(Ok(Box::new(state))));
        phone.frame(vec![]);
        assert!(phone.app.toast.is_none());
    }

    #[test]
    fn the_period_chosen_last_is_the_one_shown() {
        let mut phone = Phone::new();
        let report = |plays| StatsReport { plays, ..Default::default() };
        phone.app.go(Screen::Stats);
        phone.app.stats_range = StatsRange::Week;
        phone.app.load_stats();
        phone.app.net.answer(Msg::Stats(StatsRange::Week, Ok(report(7))));
        phone.app.net.answer(Msg::Stats(StatsRange::Month, Ok(report(30))));
        phone.frame(vec![]);
        assert!(matches!(&phone.app.stats, Loadable::Ready(r) if r.plays == 7), "the month came late");
    }

    #[test]
    fn every_page_of_the_library_is_read() {
        let page = |from: u32, next: Option<&str>| Page {
            items: (from..from + 25).collect(),
            continuation: next.map(str::to_owned),
        };
        let all = every_page(Ok(page(0, Some("a"))), |next| match next {
            "a" => Ok(page(25, Some("b"))),
            _ => Ok(page(50, None)),
        });
        assert_eq!(all.unwrap().items, (0..75).collect::<Vec<_>>());
        let cut = every_page(Ok(page(0, Some("a"))), |_| Err(GengfiError::network("x")));
        assert_eq!(cut.unwrap().items.len(), 25);
    }

    #[test]
    fn swiping_the_mini_player_leaves_the_page_still() {
        let mut phone = Phone::playing(song("v1", "Aerials"));
        let shelf = |i: u32| Shelf { title: format!("Shelf {i}"), items: Vec::new(), ..Default::default() };
        phone.app.shelves = Loadable::Ready(Arc::new((0..60).map(shelf).collect()));
        phone.frame(vec![]);
        let title = phone.place("Shelf 3").top();
        // Too short to open the player, long enough to scroll.
        phone.swipe(phone.place("Aerials").center(), vec2(0.0, -18.0));
        assert_eq!(phone.app.screen(), &Screen::Home);
        assert_eq!(phone.place("Shelf 3").top(), title);
        phone.swipe(pos2(200.0, 500.0), vec2(0.0, -180.0));
        assert!(!phone.reads("Shelf 3") || phone.place("Shelf 3").top() < title - 100.0, "the page itself scrolls");
    }

    #[test]
    fn swiping_the_mini_player_changes_the_song_or_opens_it() {
        let mut phone = Phone::playing(song("v1", "Aerials"));
        let card = phone.place("Aerials").center();
        phone.swipe(card, vec2(-120.0, 5.0));
        assert_eq!(phone.sent(), vec![Command::Next]);
        phone.swipe(card, vec2(120.0, 5.0));
        assert_eq!(phone.sent(), vec![Command::Previous]);
        phone.swipe(card, vec2(-25.0, 0.0));
        assert_eq!(phone.sent(), vec![], "too short");
        assert_eq!(phone.app.screen(), &Screen::Home);
        phone.swipe(card, vec2(5.0, -150.0));
        assert_eq!(phone.app.screen(), &Screen::Player);
    }

    #[test]
    fn swiping_the_player_changes_the_song_or_closes_it() {
        let mut phone = Phone::playing(song("v1", "Aerials"));
        phone.app.go(Screen::Player);
        phone.frame(vec![]);
        let cover = pos2(206.0, 330.0);
        phone.swipe(cover, vec2(-150.0, 5.0));
        assert_eq!(phone.sent(), vec![Command::Next]);
        phone.swipe(cover, vec2(5.0, 200.0));
        assert_eq!(phone.app.screen(), &Screen::Home, "down on the cover");
        phone.app.go(Screen::Player);
        phone.frame(vec![]);
        phone.swipe(phone.place("Aerials").center(), vec2(5.0, 150.0));
        assert_eq!(phone.app.screen(), &Screen::Home, "down on the title");
    }

    #[test]
    fn letting_the_seek_bar_go_moves_the_song_at_once() {
        let mut phone = Phone::playing(song("v1", "Aerials"));
        phone.app.go(Screen::Player);
        phone.frame(vec![]);
        // To the middle of the screen, halfway through the song.
        phone.swipe(pos2(100.0, 710.0), vec2(106.0, 0.0));
        let sent = phone.sent();
        assert!(matches!(sent[..], [Command::Seek { position_ms: 100_000..=113_000 }]), "{sent:?}");
        assert!((100_000..=115_000).contains(&phone.app.position_ms()), "before the engine answers");
    }

    #[test]
    fn scrolling_the_lyrics_keeps_the_player_open() {
        let mut phone = Phone::playing(song("v1", "Aerials"));
        let text = (0..80).map(|i| format!("Line {i}")).collect::<Vec<_>>().join("\n");
        phone.app.lyrics = Some(("v1".into(), Loadable::Ready(Arc::new(Some(Lyrics { text, ..Default::default() })))));
        phone.app.show_lyrics = true;
        phone.app.go(Screen::Player);
        phone.frame(vec![]);
        phone.swipe(pos2(206.0, 250.0), vec2(5.0, 250.0));
        assert_eq!(phone.app.screen(), &Screen::Player);
    }

    /// The player open on a queue of 40 songs.
    fn with_queue() -> Phone {
        let mut phone = Phone::playing(song("v1", "Aerials"));
        let items = (0..40).map(|i| gengfi_model::QueueItem {
            id: i,
            track: song(&format!("v{i}"), &format!("Song {i}")),
            origin: None,
        });
        let queue = QueueSnapshot { items: items.collect(), current_index: Some(0), ..Default::default() };
        phone.app.queue = Loadable::Ready(Arc::new(queue));
        phone.app.go(Screen::Player);
        phone.app.sheet = Some(Sheet::Queue);
        phone.frame(vec![]);
        phone.frame(vec![]);
        phone
    }

    #[test]
    fn a_finger_stopping_the_queue_plays_nothing() {
        let mut phone = with_queue();
        let finger = phone.place("Queue").center() + vec2(0.0, 300.0);
        phone.swipe(finger, vec2(0.0, -200.0));
        for _ in 0..3 {
            phone.frame(vec![]);
        }
        phone.tap(finger);
        assert_eq!(phone.sent(), vec![], "it only stopped the queue");
        phone.wait(1.0);
        phone.tap(finger);
        assert_eq!(phone.sent().len(), 1, "a tap on a queue at rest plays the song");
    }

    #[test]
    fn a_sheet_closes_when_its_top_is_pulled_down() {
        let mut phone = with_queue();
        let title = phone.place("Queue").center();
        phone.swipe(title + vec2(0.0, 300.0), vec2(0.0, -200.0));
        assert!(phone.app.sheet.is_some() && !phone.reads("Song 0"), "the list scrolled");
        phone.swipe(title + vec2(0.0, 100.0), vec2(0.0, 150.0));
        assert!(phone.app.sheet.is_some(), "scrolling back up doesn't close it");
        phone.swipe(title, vec2(0.0, 150.0));
        assert!(phone.app.sheet.is_none());
    }
}
