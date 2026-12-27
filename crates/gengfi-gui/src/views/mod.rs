//! Pages of the central view and the shared context they draw with.
//!
//! Views never talk to the app directly: they read state through [`Cx`],
//! start background requests through [`Cx::net`] and emit [`Intent`]s that
//! the app applies after the frame (navigation, commands, toasts...).

pub mod artist;
pub mod blindtest;
pub mod collection;
pub mod connect;
pub mod diagnostics;
pub mod extensions;
pub mod home;
pub mod import;
pub mod library;
pub mod listen_popup;
pub mod local;
pub mod now_playing;
pub mod playback;
pub mod player_bar;
pub mod playlist_edit;
pub mod queue;
pub mod scrobble;
pub mod search;
pub mod settings;
pub mod shortcuts_window;
pub mod sidebar;
pub mod stats;
pub mod stats_badges;
pub mod together;
pub mod translation;
pub mod visualizer;
pub mod welcome;
pub mod whats_new;

use crate::artwork::ArtworkCache;
use crate::nav::Route;
use crate::net::Net;
use crate::prefs::GuiPrefs;
use crate::state::{LikeOverrides, PlayerState};
use crate::theme::{AccentMode, ThemeKind};
use gengfi_model::{AlbumId, Command, EnqueuePosition, MediaItem, PlaylistId, Track, VideoId};

/// Something a view asks the app to do after the frame.
#[derive(Clone, Debug)]
pub enum Intent {
    Navigate(Route),
    /// Play an album, playlist or artist kept at hand.
    PlayPlace(crate::places::Place),
    /// This one was just started: remember it for Home.
    Remember(crate::places::Place),
    /// Take it off Home.
    ForgetPlace(crate::places::Place),
    SetPinned {
        place: crate::places::Place,
        pinned: bool,
    },
    /// Load the user's playlists (for "Add to playlist").
    LoadMyPlaylists,
    /// Add a song to one of the user's playlists.
    AddToPlaylist {
        playlist: gengfi_model::PlaylistId,
        title: String,
        video_id: gengfi_model::VideoId,
    },
    /// Remove a song from the playlist it is listed in.
    RemoveFromPlaylist {
        playlist: gengfi_model::PlaylistId,
        item: gengfi_model::service::PlaylistItemRef,
    },
    /// Create a playlist holding this song.
    NewPlaylistWith {
        title: String,
        video_id: gengfi_model::VideoId,
    },
    Back,
    Forward,
    Command(Command),
    /// Toggle the like of a track (optimistic update + `Rate` command).
    ToggleLike(Box<Track>),
    Toast(String),
    /// A toast with an Undo button that sends these commands.
    UndoToast {
        text: String,
        undo: Vec<Command>,
    },
    /// Adds a whole album or playlist to the queue.
    Enqueue {
        what: Collection,
        position: EnqueuePosition,
    },
    /// Opens Settings scrolled to one of its cards.
    OpenSettings(settings::Section),
    /// The searches offered by the empty search box, newest first (persisted).
    SetRecentSearches(Vec<String>),
    /// Opens the "Import a playlist" dialog (on the Playlists page).
    OpenImport,
    Copy(String),
    /// Propose a song in the listening room's chat.
    Propose(Box<gengfi_model::Track>),
    OpenUrl(String),
    /// Reload the current page.
    Reload,
    ToggleQueuePanel,
    /// Find (or restart) the daemon again.
    Reconnect,
    ToggleMini,
    /// Opens or closes the visualizer window.
    ToggleVisualizer,
    /// Own profile picture (`None`: the account's).
    SetProfilePhoto(Option<String>),
    /// Puts a Geng-fi shortcut on the desktop.
    CreateDesktopShortcut,
    /// Starts a blindtest with the songs of a playlist (id, title).
    StartBlindtest(PlaylistId, String),
    /// Appearance settings (applied live and persisted).
    SetTheme(ThemeKind),
    SetAccent(AccentMode),
    SetCompactSidebar(bool),
    SetDynamicTheme(bool),
    SetLogoNods(bool),
    SetLyricsRomaji(bool),
    SetLyricsTranslate(bool),
    SetBuddy(crate::widgets::buddy::Buddy),
    /// One of the imported companions walks (its folder).
    SetCustomBuddy(String),
    /// Any of the app-wide look choices (size, corners, cover, seek bar, ambient).
    SetLook(Box<crate::prefs::GuiPrefs>),
    SetVisualizer(visualizer::VisualizerStyle, visualizer::VisualizerColors),
    /// Interface language (`None` = the Windows display language).
    SetLanguage(Option<crate::i18n::Lang>),
    /// The first-start screen was closed.
    WelcomeDone,
    /// Opens a local folder in Explorer.
    OpenFolder(String),
    /// Automatic updates on / off (persisted in gui.toml).
    SetAutoUpdate(bool),
    /// Offline playlists: pin, unpin, play, sync.
    Offline(crate::offline::OfflineAction),
    /// Opens the keyboard shortcuts window.
    ShowShortcuts,
    /// Opens the import form, or the panel of the import in progress.
    ImportPlaylist,
    /// Opens a rename, cover or delete dialog for a playlist.
    EditPlaylist(playlist_edit::EditRequest),
    /// Hides a playlist from the library (or shows it again), on this PC.
    HidePlaylist {
        id: String,
        hidden: bool,
    },
    /// Sets (or clears) the custom cover of a playlist, on this PC.
    SetPlaylistImage {
        id: String,
        path: Option<String>,
    },
    /// Sets (or clears) the image behind the pages.
    SetBackground(Option<String>),
}

/// Keyboard navigation request for the page's primary track list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListKey {
    Up,
    Down,
    Activate,
}

/// Shared drawing context handed to every view.
pub struct Cx<'a> {
    pub net: &'a Net,
    pub art: &'a mut ArtworkCache,
    pub player: &'a PlayerState,
    pub likes: &'a LikeOverrides,
    pub out: &'a mut Vec<Intent>,
    /// Pending keyboard navigation, taken by the first primary list drawn.
    pub list_key: Option<ListKey>,
    /// Unix time (ms) of this frame, for position interpolation.
    pub now_ms: u64,
    /// The window is visible (not minimized): small animations may run.
    pub visible: bool,
    pub prefs: &'a GuiPrefs,
    /// Offline playlists status.
    pub offline: &'a crate::offline::OfflineState,
    /// Automatic update status.
    pub update: &'a crate::updater::UpdateState,
    /// Updates were turned back on during this session (a restart applies them).
    pub update_reenabled: bool,
    /// What the Game companion did to the volume.
    pub game_mode: &'a crate::game_mode::GameMode,
    /// The user's playlists, for "Add to playlist".
    pub my_playlists: &'a crate::state::Loadable<Vec<gengfi_model::PlaylistSummary>>,
    /// In a listening room with a chat: songs can be proposed there.
    pub in_room: bool,
    /// Its chat has something new.
    pub room_unread: bool,
    /// The host of the room directs the music here.
    pub managed: Option<Managed>,
}

/// Whose music plays, for a guest of a listening room.
#[derive(Clone, Debug)]
pub struct Managed {
    pub name: String,
    /// Paused on this PC only: play catches up with the host.
    pub paused_here: bool,
}

impl Managed {
    pub fn label(&self) -> String {
        crate::i18n::trf("Managed by {name}", &[("name", &self.name)])
    }

    pub fn why(&self) -> String {
        crate::i18n::trf(
            "{name} manages the music in this room. Right-click a song to propose it.",
            &[("name", &self.name)],
        )
    }
}

impl Cx<'_> {
    /// Queues an intent.
    pub fn emit(&mut self, intent: Intent) {
        self.out.push(intent);
    }

    /// Shortcut for `emit(Intent::Command(..))`.
    pub fn command(&mut self, command: Command) {
        self.out.push(Intent::Command(command));
    }

    /// Shortcut for `emit(Intent::Navigate(..))`.
    pub fn navigate(&mut self, route: Route) {
        self.out.push(Intent::Navigate(route));
    }

    /// `true` when `video_id` is the track currently loaded in the player.
    pub fn is_current(&self, video_id: &VideoId) -> bool {
        self.player.current_video() == Some(video_id)
    }
}

/// Where a track list comes from, which decides what "play row i" does.
#[derive(Clone, Copy, Debug)]
pub enum PlayContext<'a> {
    /// A playlist: the daemon loads every page.
    Playlist(&'a PlaylistId),
    /// An album, played in order from the row.
    Album(&'a AlbumId),
    /// An ad-hoc list (history, top songs...) with an optional "playing from" label.
    List(Option<&'a str>),
    /// A playlist shown in another order: played as a list in that order,
    /// its songs can still be taken out of the playlist.
    Sorted(&'a PlaylistId, Option<&'a str>),
    /// Independent results (search): play the track alone, autoplay continues.
    Single,
}

/// Upper bound on the number of tracks sent with an ad-hoc `PlayTracks`.
pub const MAX_ADHOC_TRACKS: usize = 200;

/// Builds the command that plays row `index` of `tracks` in `context`.
pub fn play_command(context: PlayContext<'_>, tracks: &[Track], index: usize) -> Option<Command> {
    let track = tracks.get(index)?;
    Some(match context {
        PlayContext::Playlist(id) => {
            Command::PlayPlaylist { playlist_id: id.clone(), start_index: index, shuffle: false }
        }
        PlayContext::Album(id) => Command::PlayAlbum { album_id: id.clone(), start_index: index, shuffle: false },
        PlayContext::List(origin) | PlayContext::Sorted(_, origin) => {
            let (slice, start) = if tracks.len() > MAX_ADHOC_TRACKS {
                let end = (index + MAX_ADHOC_TRACKS).min(tracks.len());
                (&tracks[index..end], 0)
            } else {
                (tracks, index)
            };
            Command::PlayTracks { tracks: slice.to_vec(), start_index: start, origin_title: origin.map(str::to_owned) }
        }
        PlayContext::Single => Command::PlayTracks { tracks: vec![track.clone()], start_index: 0, origin_title: None },
    })
}

/// An album or a playlist, songs included.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Collection {
    Album(AlbumId),
    Playlist(PlaylistId),
}

/// What the queue takes of `tracks`: the songs that can be played, at most
/// [`MAX_ADHOC_TRACKS`].
pub fn queueable(tracks: &[Track]) -> Vec<Track> {
    let any = tracks.iter().any(|t| t.available);
    let playable = tracks.iter().filter(|t| (t.available || !any) && !t.video_id.is_empty());
    playable.take(MAX_ADHOC_TRACKS).cloned().collect()
}

/// "Play next" / "Add to queue" command for one track.
pub fn enqueue_command(track: &Track, position: EnqueuePosition) -> Command {
    Command::Enqueue { tracks: vec![track.clone()], position }
}

/// Default action of a media item (click on a card): open its page, or play a track.
pub fn open_media(cx: &mut Cx<'_>, item: &MediaItem) {
    match item {
        MediaItem::Track(t) => {
            if let Some(cmd) = play_command(PlayContext::Single, std::slice::from_ref(t), 0) {
                cx.command(cmd);
            }
        }
        MediaItem::Album(a) => cx.navigate(Route::Album(a.id.clone())),
        MediaItem::Artist(a) => cx.navigate(Route::Artist(a.id.clone())),
        MediaItem::Playlist(p) => cx.navigate(Route::Playlist(p.id.clone())),
    }
}

/// Play action of a media item (play overlay on a card).
pub fn play_media(cx: &mut Cx<'_>, item: &MediaItem, shuffle: bool) {
    let cmd = match item {
        MediaItem::Track(t) => Command::PlayTracks { tracks: vec![t.clone()], start_index: 0, origin_title: None },
        MediaItem::Album(a) => Command::PlayAlbum { album_id: a.id.clone(), start_index: 0, shuffle },
        MediaItem::Artist(a) => Command::PlayArtist { artist_id: a.id.clone(), shuffle },
        MediaItem::Playlist(p) => Command::PlayPlaylist { playlist_id: p.id.clone(), start_index: 0, shuffle },
    };
    cx.command(cmd);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tracks(n: usize) -> Vec<Track> {
        (0..n).map(|i| Track { video_id: format!("v{i}").into(), ..Default::default() }).collect()
    }

    #[test]
    fn play_commands() {
        let list = tracks(3);
        let pl = PlaylistId::new("PL1");
        match play_command(PlayContext::Playlist(&pl), &list, 2) {
            Some(Command::PlayPlaylist { start_index: 2, shuffle: false, .. }) => {}
            other => panic!("unexpected {other:?}"),
        }
        match play_command(PlayContext::List(Some("History")), &list, 1) {
            Some(Command::PlayTracks { tracks, start_index: 1, origin_title: Some(o) }) => {
                assert_eq!(tracks.len(), 3);
                assert_eq!(o, "History");
            }
            other => panic!("unexpected {other:?}"),
        }
        match play_command(PlayContext::Single, &list, 1) {
            Some(Command::PlayTracks { tracks, start_index: 0, .. }) => assert_eq!(tracks[0].video_id.as_str(), "v1"),
            other => panic!("unexpected {other:?}"),
        }
        assert!(play_command(PlayContext::Single, &list, 9).is_none());
    }

    #[test]
    fn songs_that_cannot_be_played_stay_out_of_the_queue() {
        let mut tracks: Vec<Track> = (0..250).map(|i| crate::testing::song(&format!("v{i}"), "Song")).collect();
        tracks[1].available = false;
        let kept = queueable(&tracks);
        assert_eq!((kept[0].video_id.as_str(), kept[1].video_id.as_str()), ("v0", "v2"));
        assert_eq!(kept.len(), MAX_ADHOC_TRACKS);
        // All greyed out: the player tries them, like it does for a playlist.
        tracks.truncate(2);
        tracks[0].available = false;
        assert_eq!(queueable(&tracks).len(), 2);
    }

    #[test]
    fn adhoc_lists_are_capped() {
        let list = tracks(MAX_ADHOC_TRACKS + 50);
        match play_command(PlayContext::List(None), &list, 100) {
            Some(Command::PlayTracks { tracks, start_index: 0, .. }) => {
                assert_eq!(tracks.len(), 150);
                assert_eq!(tracks[0].video_id.as_str(), "v100");
            }
            other => panic!("unexpected {other:?}"),
        }
    }
}
