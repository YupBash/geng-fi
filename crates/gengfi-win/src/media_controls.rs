//! Windows media controls (System Media Transport Controls): the media flyout
//! of the volume / media keys, the lock screen and the Xbox Game Bar's Media
//! widget show the current track and control playback.
//!
//! The controls are bound to a hidden top-level window owned by a dedicated
//! thread (`ISystemMediaTransportControlsInterop::GetForWindow`), the way Win32
//! apps get an SMTC session. Updates are posted to that thread; button presses
//! arrive on a system thread and are forwarded to the callback.
//!
//! Only WinRT activation (`windows-core`) is used from the `windows` crate; all
//! Win32 calls stay on windows-sys / the std import libraries (see `ffi.rs`).

/// A button pressed in the media flyout, on the lock screen or in Game Bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaButton {
    Play,
    Pause,
    Stop,
    Next,
    Previous,
    /// Seek requested from the timeline, in ms.
    Seek(u64),
}

/// Playback state shown by Windows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MediaStatus {
    /// Nothing loaded: the session is hidden.
    #[default]
    Closed,
    Stopped,
    Changing,
    Playing,
    Paused,
}

/// What Windows displays.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MediaInfo {
    pub title: String,
    pub artist: String,
    pub album: String,
    /// HTTPS artwork; Windows downloads it itself.
    pub thumbnail_url: Option<String>,
    pub duration_ms: Option<u64>,
    pub position_ms: u64,
    pub status: MediaStatus,
    pub can_next: bool,
    pub can_previous: bool,
}

impl MediaInfo {
    /// `true` when the displayed metadata (not the position) differs.
    pub fn same_metadata(&self, other: &MediaInfo) -> bool {
        self.title == other.title
            && self.artist == other.artist
            && self.album == other.album
            && self.thumbnail_url == other.thumbnail_url
    }
}

/// 100-ns ticks (WinRT `TimeSpan`) to ms and back.
pub fn ticks_to_ms(ticks: i64) -> u64 {
    u64::try_from(ticks.max(0) / 10_000).unwrap_or(0)
}

pub fn ms_to_ticks(ms: u64) -> i64 {
    i64::try_from(ms).unwrap_or(i64::MAX / 10_000).saturating_mul(10_000)
}

pub use imp::MediaControls;

#[cfg(windows)]
mod imp {
    use super::{MediaButton, MediaInfo, MediaStatus, ms_to_ticks, ticks_to_ms};
    use crate::sync::Mutex;
    use crate::util::wide;
    use crate::util::window::{drop_state, guard, instance, register_class, state};
    use gengfi_model::{GengfiError, Result};
    use std::sync::Arc;
    use std::thread::JoinHandle;
    use windows::Foundation::{TimeSpan, TypedEventHandler, Uri};
    use windows::Media::{
        MediaPlaybackStatus, MediaPlaybackType, PlaybackPositionChangeRequestedEventArgs, SystemMediaTransportControls,
        SystemMediaTransportControlsButton, SystemMediaTransportControlsButtonPressedEventArgs,
        SystemMediaTransportControlsTimelineProperties,
    };
    use windows::Storage::Streams::RandomAccessStreamReference;
    use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
    use windows::core::HSTRING;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    const CLASS: &str = "GengfiMediaControls";
    const WM_UPDATE: u32 = WM_APP + 1;
    const WM_CLOSE_CONTROLS: u32 = WM_APP + 2;

    type OnButton = Arc<dyn Fn(MediaButton) + Send + Sync>;

    struct State {
        smtc: SystemMediaTransportControls,
        pending: Arc<Mutex<Option<MediaInfo>>>,
        shown: Option<MediaInfo>,
        /// An update already failed (only the first failure is a warning).
        failed: bool,
    }

    /// Running media controls; dropping them removes the session.
    pub struct MediaControls {
        hwnd: isize,
        thread: Option<JoinHandle<()>>,
        pending: Arc<Mutex<Option<MediaInfo>>>,
    }

    impl MediaControls {
        /// Registers the session (hidden until the first update with a track).
        /// `on_button` runs on a system thread.
        pub fn start(on_button: impl Fn(MediaButton) + Send + Sync + 'static) -> Result<MediaControls> {
            let pending = Arc::new(Mutex::new(None));
            let (tx, rx) = crossbeam_channel::bounded::<Result<isize>>(1);
            let (p, cb): (_, OnButton) = (pending.clone(), Arc::new(on_button));
            let thread = std::thread::Builder::new()
                .name("gengfi-media-controls".into())
                .spawn(move || run(cb, p, tx))
                .map_err(|e| GengfiError::internal(format!("cannot spawn the media controls thread: {e}")))?;
            let hwnd = rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .map_err(|_| GengfiError::internal("media controls did not start"))??;
            Ok(MediaControls { hwnd, thread: Some(thread), pending })
        }

        /// Shows `info` (the newest update wins if several are queued).
        pub fn update(&self, info: MediaInfo) {
            *self.pending.lock() = Some(info);
            // SAFETY: PostMessageW is thread-safe; a stale hwnd just fails.
            unsafe {
                PostMessageW(self.hwnd as HWND, WM_UPDATE, 0, 0);
            }
        }

        /// Removes the session and joins the thread.
        pub fn stop(mut self) {
            self.shutdown();
        }

        fn shutdown(&mut self) {
            if let Some(t) = self.thread.take() {
                // SAFETY: see `update`.
                unsafe {
                    PostMessageW(self.hwnd as HWND, WM_CLOSE_CONTROLS, 0, 0);
                }
                let _ = t.join();
            }
        }
    }

    impl Drop for MediaControls {
        fn drop(&mut self) {
            self.shutdown();
        }
    }

    fn button(b: SystemMediaTransportControlsButton) -> Option<MediaButton> {
        Some(match b {
            SystemMediaTransportControlsButton::Play => MediaButton::Play,
            SystemMediaTransportControlsButton::Pause => MediaButton::Pause,
            SystemMediaTransportControlsButton::Stop => MediaButton::Stop,
            SystemMediaTransportControlsButton::Next => MediaButton::Next,
            SystemMediaTransportControlsButton::Previous => MediaButton::Previous,
            _ => return None,
        })
    }

    /// Gets the window's controls and wires the buttons.
    fn setup(hwnd: HWND, on_button: &OnButton) -> windows::core::Result<SystemMediaTransportControls> {
        let interop = windows::core::factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?;
        // SAFETY: `hwnd` is a live top-level window of this thread.
        let smtc: SystemMediaTransportControls =
            unsafe { interop.GetForWindow(windows::Win32::Foundation::HWND(hwnd.cast())) }?;
        smtc.SetIsEnabled(false)?;
        smtc.SetIsPlayEnabled(true)?;
        smtc.SetIsPauseEnabled(true)?;
        smtc.SetIsStopEnabled(true)?;
        let cb = on_button.clone();
        smtc.ButtonPressed(&TypedEventHandler::<
            SystemMediaTransportControls,
            SystemMediaTransportControlsButtonPressedEventArgs,
        >::new(move |_, args| {
            if let Some(b) = button(args.ok()?.Button()?) {
                cb(b);
            }
            Ok(())
        }))?;
        let cb = on_button.clone();
        smtc.PlaybackPositionChangeRequested(&TypedEventHandler::<
            SystemMediaTransportControls,
            PlaybackPositionChangeRequestedEventArgs,
        >::new(move |_, args| {
            let ticks = args.ok()?.RequestedPlaybackPosition()?.Duration;
            cb(MediaButton::Seek(ticks_to_ms(ticks)));
            Ok(())
        }))?;
        smtc.DisplayUpdater()?.SetType(MediaPlaybackType::Music)?;
        Ok(smtc)
    }

    fn apply(st: &mut State, info: MediaInfo) -> windows::core::Result<()> {
        let smtc = &st.smtc;
        if info.status == MediaStatus::Closed {
            if st.shown.take().is_some() {
                smtc.SetPlaybackStatus(MediaPlaybackStatus::Closed)?;
                smtc.SetIsEnabled(false)?;
            }
            return Ok(());
        }
        if st.shown.as_ref().is_none_or(|s| s.status == MediaStatus::Closed) {
            smtc.SetIsEnabled(true)?;
        }
        if st.shown.as_ref().is_none_or(|s| !s.same_metadata(&info)) {
            let updater = smtc.DisplayUpdater()?;
            // Starts from scratch so a track without artwork does not keep the
            // previous track's thumbnail.
            updater.ClearAll()?;
            updater.SetType(MediaPlaybackType::Music)?;
            let props = updater.MusicProperties()?;
            props.SetTitle(&HSTRING::from(info.title.as_str()))?;
            props.SetArtist(&HSTRING::from(info.artist.as_str()))?;
            props.SetAlbumTitle(&HSTRING::from(info.album.as_str()))?;
            if let Some(url) = info.thumbnail_url.as_deref().filter(|u| u.starts_with("https://")) {
                let uri = Uri::CreateUri(&HSTRING::from(url))?;
                updater.SetThumbnail(&RandomAccessStreamReference::CreateFromUri(&uri)?)?;
            }
            updater.Update()?;
        }
        smtc.SetPlaybackStatus(match info.status {
            MediaStatus::Playing => MediaPlaybackStatus::Playing,
            MediaStatus::Paused => MediaPlaybackStatus::Paused,
            MediaStatus::Changing => MediaPlaybackStatus::Changing,
            MediaStatus::Stopped | MediaStatus::Closed => MediaPlaybackStatus::Stopped,
        })?;
        smtc.SetIsNextEnabled(info.can_next)?;
        smtc.SetIsPreviousEnabled(info.can_previous)?;
        if let Some(d) = info.duration_ms.filter(|d| *d > 0) {
            let tl = SystemMediaTransportControlsTimelineProperties::new()?;
            let end = TimeSpan { Duration: ms_to_ticks(d) };
            tl.SetStartTime(TimeSpan { Duration: 0 })?;
            tl.SetMinSeekTime(TimeSpan { Duration: 0 })?;
            tl.SetEndTime(end)?;
            tl.SetMaxSeekTime(end)?;
            tl.SetPosition(TimeSpan { Duration: ms_to_ticks(info.position_ms.min(d)) })?;
            smtc.UpdateTimelineProperties(&tl)?;
        }
        st.shown = Some(info);
        Ok(())
    }

    fn run(
        on_button: OnButton,
        pending: Arc<Mutex<Option<MediaInfo>>>,
        ready: crossbeam_channel::Sender<Result<isize>>,
    ) {
        // SAFETY: plain COM initialisation of this thread (WinRT needs an apartment).
        let com = unsafe { CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32) };
        let class = wide(CLASS);
        if let Err(e) = register_class(&class, Some(wndproc)) {
            let _ = ready.send(Err(e));
            return;
        }
        // SAFETY: standard window creation on this thread; the state box is owned
        // by the window (freed on WM_NCDESTROY).
        unsafe {
            let title = wide("Geng-fi");
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance(),
                std::ptr::null(),
            );
            if hwnd.is_null() {
                let _ = ready.send(Err(crate::util::last_error("CreateWindowExW (media controls)")));
                return;
            }
            let smtc = match setup(hwnd, &on_button) {
                Ok(s) => s,
                Err(e) => {
                    DestroyWindow(hwnd);
                    let _ = ready.send(Err(GengfiError::unsupported(format!("Windows media controls: {e}"))));
                    return;
                }
            };
            let st = Box::new(State { smtc, pending, shown: None, failed: false });
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(st) as isize);
            let _ = ready.send(Ok(hwnd as isize));
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if com >= 0 {
                CoUninitialize();
            }
        }
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        // SAFETY: called by the system on the controls thread; the state pointer
        // is attached after creation and freed on WM_NCDESTROY.
        unsafe {
            if msg == WM_NCDESTROY {
                drop_state::<State>(hwnd);
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            if msg == WM_DESTROY {
                PostQuitMessage(0);
                return 0;
            }
            let Some(st) = state::<State>(hwnd) else {
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            };
            match msg {
                WM_UPDATE => {
                    let next = st.pending.lock().take();
                    if let Some(info) = next {
                        guard(|| {
                            if let Err(e) = apply(st, info) {
                                if std::mem::replace(&mut st.failed, true) {
                                    tracing::debug!("media controls update failed: {e}");
                                } else {
                                    tracing::warn!("Windows media controls update failed: {e}");
                                }
                            }
                        });
                    }
                    0
                }
                WM_CLOSE_CONTROLS => {
                    let _ = st.smtc.SetIsEnabled(false);
                    DestroyWindow(hwnd);
                    0
                }
                _ => DefWindowProcW(hwnd, msg, wparam, lparam),
            }
        }
    }
}

/// MPRIS on D-Bus: desktop media widgets (GNOME, KDE…), media keys and
/// `playerctl` show the current track and control playback.
#[cfg(target_os = "linux")]
mod imp {
    use super::{MediaButton, MediaInfo, MediaStatus};
    use gengfi_model::{GengfiError, Result};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
    use std::time::Instant;
    use zbus::object_server::SignalEmitter;
    use zbus::zvariant::{ObjectPath, OwnedValue, Value};

    const PATH: &str = "/org/mpris/MediaPlayer2";
    const BUS_NAME: &str = "org.mpris.MediaPlayer2.gengfi";
    /// A position this far from where playback should be is a seek.
    const SEEK_JUMP_MS: u64 = 1_500;

    type OnButton = Arc<dyn Fn(MediaButton) + Send + Sync>;

    /// What the desktop is shown, and when it was told.
    #[derive(Default)]
    struct Shown {
        info: MediaInfo,
        /// Bumped with each track, for its MPRIS track id.
        track: u64,
        at: Option<Instant>,
    }

    impl Shown {
        /// The position now, moving on from the last update while playing.
        fn position_ms(&self) -> u64 {
            let elapsed = match (self.info.status, self.at) {
                (MediaStatus::Playing, Some(at)) => u64::try_from(at.elapsed().as_millis()).unwrap_or(0),
                _ => 0,
            };
            let p = self.info.position_ms.saturating_add(elapsed);
            self.info.duration_ms.map_or(p, |d| p.min(d))
        }
    }

    fn lock(shown: &Mutex<Shown>) -> MutexGuard<'_, Shown> {
        shown.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn value<'a>(v: impl Into<Value<'a>>) -> Option<OwnedValue> {
        OwnedValue::try_from(v.into()).ok()
    }

    fn us(ms: u64) -> i64 {
        i64::try_from(ms).unwrap_or(i64::MAX / 1000).saturating_mul(1000)
    }

    struct Root;

    #[zbus::interface(name = "org.mpris.MediaPlayer2")]
    impl Root {
        fn raise(&self) {}
        fn quit(&self) {}
        #[zbus(property)]
        fn can_quit(&self) -> bool {
            false
        }
        #[zbus(property)]
        fn can_raise(&self) -> bool {
            false
        }
        #[zbus(property)]
        fn has_track_list(&self) -> bool {
            false
        }
        #[zbus(property)]
        fn identity(&self) -> &str {
            "Geng-fi"
        }
        #[zbus(property)]
        fn desktop_entry(&self) -> &str {
            "geng-fi"
        }
        #[zbus(property)]
        fn supported_uri_schemes(&self) -> Vec<String> {
            Vec::new()
        }
        #[zbus(property)]
        fn supported_mime_types(&self) -> Vec<String> {
            Vec::new()
        }
    }

    struct Player {
        shown: Arc<Mutex<Shown>>,
        on_button: OnButton,
    }

    #[zbus::interface(name = "org.mpris.MediaPlayer2.Player")]
    impl Player {
        fn next(&self) {
            (self.on_button)(MediaButton::Next);
        }
        fn previous(&self) {
            (self.on_button)(MediaButton::Previous);
        }
        fn pause(&self) {
            (self.on_button)(MediaButton::Pause);
        }
        fn play(&self) {
            (self.on_button)(MediaButton::Play);
        }
        fn stop(&self) {
            (self.on_button)(MediaButton::Stop);
        }
        fn play_pause(&self) {
            let playing = lock(&self.shown).info.status == MediaStatus::Playing;
            (self.on_button)(if playing { MediaButton::Pause } else { MediaButton::Play });
        }
        /// Moves by `offset` µs.
        fn seek(&self, offset: i64) {
            let now = i64::try_from(lock(&self.shown).position_ms()).unwrap_or(0);
            let to = now.saturating_add(offset / 1000).max(0);
            (self.on_button)(MediaButton::Seek(u64::try_from(to).unwrap_or(0)));
        }
        fn set_position(&self, _track_id: ObjectPath<'_>, position: i64) {
            if let Ok(us) = u64::try_from(position) {
                (self.on_button)(MediaButton::Seek(us / 1000));
            }
        }
        fn open_uri(&self, _uri: &str) {}

        #[zbus(signal)]
        async fn seeked(emitter: &SignalEmitter<'_>, position: i64) -> zbus::Result<()>;

        #[zbus(property)]
        fn playback_status(&self) -> &str {
            match lock(&self.shown).info.status {
                MediaStatus::Playing | MediaStatus::Changing => "Playing",
                MediaStatus::Paused => "Paused",
                MediaStatus::Stopped | MediaStatus::Closed => "Stopped",
            }
        }
        #[zbus(property)]
        fn rate(&self) -> f64 {
            1.0
        }
        #[zbus(property)]
        fn minimum_rate(&self) -> f64 {
            1.0
        }
        #[zbus(property)]
        fn maximum_rate(&self) -> f64 {
            1.0
        }
        #[zbus(property)]
        fn volume(&self) -> f64 {
            1.0
        }
        #[zbus(property(emits_changed_signal = "false"))]
        fn position(&self) -> i64 {
            us(lock(&self.shown).position_ms())
        }
        #[zbus(property)]
        fn metadata(&self) -> HashMap<String, OwnedValue> {
            let s = lock(&self.shown);
            let mut m = HashMap::new();
            let track = if s.info.status == MediaStatus::Closed {
                "/org/mpris/MediaPlayer2/TrackList/NoTrack".to_owned()
            } else {
                format!("/org/gengfi/track/{}", s.track)
            };
            if let Some(v) = ObjectPath::try_from(track).ok().and_then(value) {
                m.insert("mpris:trackid".to_owned(), v);
            }
            if s.info.status == MediaStatus::Closed {
                return m;
            }
            let mut put = |k: &str, v: Option<OwnedValue>| {
                if let Some(v) = v {
                    m.insert(k.to_owned(), v);
                }
            };
            put("xesam:title", value(s.info.title.clone()));
            put("xesam:artist", value(vec![s.info.artist.clone()]));
            if !s.info.album.is_empty() {
                put("xesam:album", value(s.info.album.clone()));
            }
            put("mpris:length", s.info.duration_ms.and_then(|d| value(us(d))));
            put("mpris:artUrl", s.info.thumbnail_url.clone().and_then(value));
            m
        }
        #[zbus(property)]
        fn can_go_next(&self) -> bool {
            lock(&self.shown).info.can_next
        }
        #[zbus(property)]
        fn can_go_previous(&self) -> bool {
            lock(&self.shown).info.can_previous
        }
        #[zbus(property)]
        fn can_play(&self) -> bool {
            lock(&self.shown).info.status != MediaStatus::Closed
        }
        #[zbus(property)]
        fn can_pause(&self) -> bool {
            lock(&self.shown).info.status != MediaStatus::Closed
        }
        #[zbus(property)]
        fn can_seek(&self) -> bool {
            lock(&self.shown).info.duration_ms.is_some()
        }
        #[zbus(property)]
        fn can_control(&self) -> bool {
            true
        }
    }

    /// The MPRIS player on the session bus, for as long as the value lives.
    pub struct MediaControls {
        conn: zbus::blocking::Connection,
        shown: Arc<Mutex<Shown>>,
    }

    fn bus_error(e: zbus::Error) -> GengfiError {
        GengfiError::unsupported(format!("MPRIS: {e}"))
    }

    impl MediaControls {
        pub fn start(on_button: impl Fn(MediaButton) + Send + Sync + 'static) -> Result<MediaControls> {
            let shown = Arc::new(Mutex::new(Shown::default()));
            let player = Player { shown: shown.clone(), on_button: Arc::new(on_button) };
            let conn = zbus::blocking::connection::Builder::session()
                .and_then(|b| b.serve_at(PATH, Root))
                .and_then(|b| b.serve_at(PATH, player))
                .and_then(|b| b.build())
                .map_err(bus_error)?;
            // A second player (another data folder) gets its own name.
            if conn.request_name(BUS_NAME).is_err() {
                let name = format!("{BUS_NAME}.instance{}", std::process::id());
                conn.request_name(name.as_str()).map_err(bus_error)?;
            }
            Ok(MediaControls { conn, shown })
        }

        pub fn update(&self, info: MediaInfo) {
            let (metadata, status, caps, seeked) = {
                let mut s = lock(&self.shown);
                let expected = s.position_ms();
                let metadata = !s.info.same_metadata(&info) || s.info.duration_ms != info.duration_ms;
                if metadata {
                    s.track += 1;
                }
                let status = s.info.status != info.status;
                let caps =
                    status || metadata || (s.info.can_next, s.info.can_previous) != (info.can_next, info.can_previous);
                let seeked = (!metadata && s.at.is_some() && info.position_ms.abs_diff(expected) > SEEK_JUMP_MS)
                    .then_some(info.position_ms);
                s.info = info;
                s.at = Some(Instant::now());
                (metadata, status, caps, seeked)
            };
            let Ok(iface) = self.conn.object_server().interface::<_, Player>(PATH) else { return };
            let emitter = iface.signal_emitter();
            let player = iface.get();
            zbus::block_on(async {
                if metadata {
                    let _ = player.metadata_changed(emitter).await;
                }
                if status {
                    let _ = player.playback_status_changed(emitter).await;
                }
                if caps {
                    let _ = player.can_go_next_changed(emitter).await;
                    let _ = player.can_go_previous_changed(emitter).await;
                    let _ = player.can_play_changed(emitter).await;
                    let _ = player.can_pause_changed(emitter).await;
                    let _ = player.can_seek_changed(emitter).await;
                }
                if let Some(ms) = seeked {
                    let _ = Player::seeked(emitter, us(ms)).await;
                }
            });
        }

        pub fn stop(self) {}
    }
}

#[cfg(target_os = "macos")]
mod imp {
    //! macOS: Now Playing (Control Center, the lock screen) and the media keys,
    //! AirPods and Touch Bar buttons (`MPNowPlayingInfoCenter`,
    //! `MPRemoteCommandCenter`). Everything is done on the main thread; the
    //! artwork is downloaded on a short-lived thread.
    use super::{MediaButton, MediaInfo, MediaStatus};
    use crate::mac_app::on_main;
    use block2::RcBlock;
    use gengfi_model::Result;
    use objc2::AnyThread;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2_app_kit::NSImage;
    use objc2_core_foundation::CGSize;
    use objc2_foundation::{NSData, NSDictionary, NSNumber, NSString, NSURL};
    use objc2_media_player::{
        MPChangePlaybackPositionCommandEvent, MPMediaItemArtwork, MPMediaItemPropertyAlbumTitle,
        MPMediaItemPropertyArtist, MPMediaItemPropertyArtwork, MPMediaItemPropertyPlaybackDuration,
        MPMediaItemPropertyTitle, MPNowPlayingInfoCenter, MPNowPlayingInfoPropertyElapsedPlaybackTime,
        MPNowPlayingInfoPropertyPlaybackRate, MPNowPlayingPlaybackState, MPRemoteCommand, MPRemoteCommandCenter,
        MPRemoteCommandEvent, MPRemoteCommandHandlerStatus,
    };
    use std::ptr::NonNull;
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

    type OnButton = Arc<dyn Fn(MediaButton) + Send + Sync>;

    /// What macOS is shown, and the artwork of `art_url` once downloaded.
    #[derive(Default)]
    struct Shown {
        info: MediaInfo,
        art_url: Option<String>,
        art: Option<Arc<Vec<u8>>>,
        stopped: bool,
    }

    fn lock(shown: &Mutex<Shown>) -> MutexGuard<'_, Shown> {
        shown.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The Now Playing session, for as long as the value lives.
    pub struct MediaControls {
        shown: Arc<Mutex<Shown>>,
    }

    impl MediaControls {
        pub fn start(on_button: impl Fn(MediaButton) + Send + Sync + 'static) -> Result<MediaControls> {
            let shown = Arc::new(Mutex::new(Shown::default()));
            let on_button: OnButton = Arc::new(on_button);
            let state = shown.clone();
            on_main(move || register(on_button, state));
            Ok(MediaControls { shown })
        }

        pub fn update(&self, info: MediaInfo) {
            let fetch = {
                let mut s = lock(&self.shown);
                let fetch = (s.art_url != info.thumbnail_url).then(|| info.thumbnail_url.clone()).flatten();
                if s.art_url != info.thumbnail_url {
                    s.art_url = info.thumbnail_url.clone();
                    s.art = None;
                }
                s.info = info;
                fetch
            };
            show(&self.shown);
            if let Some(url) = fetch {
                fetch_art(self.shown.clone(), url);
            }
        }

        pub fn stop(self) {}
    }

    impl Drop for MediaControls {
        fn drop(&mut self) {
            lock(&self.shown).stopped = true;
            on_main(|| {
                // SAFETY: main thread; removes every handler this app added.
                unsafe {
                    let center = MPRemoteCommandCenter::sharedCommandCenter();
                    for command in commands(&center) {
                        command.removeTarget(None);
                    }
                    center.changePlaybackPositionCommand().removeTarget(None);
                    let info = MPNowPlayingInfoCenter::defaultCenter();
                    info.setNowPlayingInfo(None);
                    info.setPlaybackState(MPNowPlayingPlaybackState::Stopped);
                }
            });
        }
    }

    /// Play, pause, toggle, stop, next, previous.
    unsafe fn commands(center: &MPRemoteCommandCenter) -> [Retained<MPRemoteCommand>; 6] {
        unsafe {
            [
                center.playCommand(),
                center.pauseCommand(),
                center.togglePlayPauseCommand(),
                center.stopCommand(),
                center.nextTrackCommand(),
                center.previousTrackCommand(),
            ]
        }
    }

    fn register(on_button: OnButton, shown: Arc<Mutex<Shown>>) {
        // SAFETY: main thread; the blocks only call `on_button`.
        unsafe {
            let center = MPRemoteCommandCenter::sharedCommandCenter();
            let [play, pause, toggle, stop, next, previous] = commands(&center);
            let add = |command: &MPRemoteCommand, button: Box<dyn Fn() -> MediaButton>| {
                let on_button = on_button.clone();
                let block = RcBlock::new(move |_: NonNull<MPRemoteCommandEvent>| {
                    on_button(button());
                    MPRemoteCommandHandlerStatus::Success
                });
                command.addTargetWithHandler(&block);
                command.setEnabled(true);
            };
            add(&play, Box::new(|| MediaButton::Play));
            add(&pause, Box::new(|| MediaButton::Pause));
            add(&stop, Box::new(|| MediaButton::Stop));
            add(&next, Box::new(|| MediaButton::Next));
            add(&previous, Box::new(|| MediaButton::Previous));
            let state = shown.clone();
            add(
                &toggle,
                Box::new(move || match lock(&state).info.status {
                    MediaStatus::Playing | MediaStatus::Changing => MediaButton::Pause,
                    _ => MediaButton::Play,
                }),
            );
            let seek = center.changePlaybackPositionCommand();
            let on_seek = on_button.clone();
            let block = RcBlock::new(move |event: NonNull<MPRemoteCommandEvent>| {
                let event = event.cast::<MPChangePlaybackPositionCommandEvent>();
                let seconds = event.as_ref().positionTime();
                on_seek(MediaButton::Seek((seconds.max(0.0) * 1000.0) as u64));
                MPRemoteCommandHandlerStatus::Success
            });
            seek.addTargetWithHandler(&block);
            seek.setEnabled(true);
        }
    }

    /// Tells macOS what `shown` holds now (on the main thread).
    fn show(shown: &Arc<Mutex<Shown>>) {
        let shown = shown.clone();
        on_main(move || {
            let s = lock(&shown);
            if s.stopped {
                return;
            }
            // SAFETY: main thread; plain Foundation objects.
            unsafe {
                let center = MPNowPlayingInfoCenter::defaultCenter();
                let commands = MPRemoteCommandCenter::sharedCommandCenter();
                commands.nextTrackCommand().setEnabled(s.info.can_next);
                commands.previousTrackCommand().setEnabled(s.info.can_previous);
                commands.changePlaybackPositionCommand().setEnabled(s.info.duration_ms.is_some());
                if s.info.status == MediaStatus::Closed {
                    center.setNowPlayingInfo(None);
                    center.setPlaybackState(MPNowPlayingPlaybackState::Stopped);
                    return;
                }
                center.setNowPlayingInfo(Some(&now_playing(&s)));
                center.setPlaybackState(match s.info.status {
                    MediaStatus::Playing | MediaStatus::Changing => MPNowPlayingPlaybackState::Playing,
                    MediaStatus::Paused => MPNowPlayingPlaybackState::Paused,
                    MediaStatus::Stopped | MediaStatus::Closed => MPNowPlayingPlaybackState::Stopped,
                });
            }
        });
    }

    /// The Now Playing dictionary of `s`.
    unsafe fn now_playing(s: &Shown) -> Retained<NSDictionary<NSString, AnyObject>> {
        let info = &s.info;
        let rate = if info.status == MediaStatus::Playing { 1.0 } else { 0.0 };
        let mut keys: Vec<&NSString> = Vec::new();
        let mut values: Vec<Retained<AnyObject>> = Vec::new();
        // SAFETY: the keys are MediaPlayer's constants.
        unsafe {
            keys.push(MPMediaItemPropertyTitle);
            values.push(NSString::from_str(&info.title).into());
            keys.push(MPMediaItemPropertyArtist);
            values.push(NSString::from_str(&info.artist).into());
            if !info.album.is_empty() {
                keys.push(MPMediaItemPropertyAlbumTitle);
                values.push(NSString::from_str(&info.album).into());
            }
            if let Some(ms) = info.duration_ms {
                keys.push(MPMediaItemPropertyPlaybackDuration);
                values.push(NSNumber::new_f64(ms as f64 / 1000.0).into());
            }
            keys.push(MPNowPlayingInfoPropertyElapsedPlaybackTime);
            values.push(NSNumber::new_f64(info.position_ms as f64 / 1000.0).into());
            keys.push(MPNowPlayingInfoPropertyPlaybackRate);
            values.push(NSNumber::new_f64(rate).into());
            if let Some(artwork) = s.art.as_deref().and_then(|bytes| artwork(bytes)) {
                keys.push(MPMediaItemPropertyArtwork);
                values.push(artwork.into());
            }
        }
        let values: Vec<&AnyObject> = values.iter().map(|v| &**v).collect();
        NSDictionary::from_slices(&keys, &values)
    }

    /// The artwork object for an image file's bytes.
    fn artwork(bytes: &[u8]) -> Option<Retained<MPMediaItemArtwork>> {
        let image = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(bytes))?;
        let size = image.size();
        let handler = RcBlock::new(move |_: CGSize| -> NonNull<NSImage> { NonNull::from(&*image) });
        // SAFETY: the block keeps the image alive and hands it out at any size.
        Some(unsafe {
            MPMediaItemArtwork::initWithBoundsSize_requestHandler(
                MPMediaItemArtwork::alloc(),
                CGSize { width: size.width, height: size.height },
                &handler,
            )
        })
    }

    /// Downloads the artwork at `url`, then shows it if it's still current.
    fn fetch_art(shown: Arc<Mutex<Shown>>, url: String) {
        let _ = std::thread::Builder::new().name("gengfi-nowplaying-art".into()).spawn(move || {
            let bytes = NSURL::URLWithString(&NSString::from_str(&url))
                .and_then(|u| NSData::dataWithContentsOfURL(&u))
                .map(|d| d.to_vec());
            let Some(bytes) = bytes.filter(|b| !b.is_empty()) else { return };
            {
                let mut s = lock(&shown);
                if s.art_url.as_deref() != Some(url.as_str()) {
                    return;
                }
                s.art = Some(Arc::new(bytes));
            }
            show(&shown);
        });
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod imp {
    use super::{MediaButton, MediaInfo};
    use gengfi_model::{GengfiError, Result};

    /// Portable stub: there are no system media controls.
    pub struct MediaControls;

    impl MediaControls {
        pub fn start(_on_button: impl Fn(MediaButton) + Send + Sync + 'static) -> Result<MediaControls> {
            Err(GengfiError::unsupported("system media controls are only available on Windows and Linux"))
        }
        pub fn update(&self, _info: MediaInfo) {}
        pub fn stop(self) {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_conversions() {
        assert_eq!(ms_to_ticks(1_500), 15_000_000);
        assert_eq!(ticks_to_ms(15_000_000), 1_500);
        assert_eq!(ticks_to_ms(-5), 0);
        assert_eq!(ms_to_ticks(u64::MAX), (i64::MAX / 10_000) * 10_000);
    }

    #[test]
    fn metadata_comparison_ignores_position() {
        let a = MediaInfo { title: "Song".into(), position_ms: 1, ..Default::default() };
        let b = MediaInfo { position_ms: 99, status: MediaStatus::Playing, ..a.clone() };
        assert!(a.same_metadata(&b));
        assert!(!a.same_metadata(&MediaInfo { title: "Other".into(), ..a.clone() }));
    }

    /// WinRT activation and the hidden window work; nothing is shown (a
    /// `Closed` update keeps the session disabled).
    #[cfg(windows)]
    #[test]
    fn starts_and_stops_without_showing_anything() {
        let controls = MediaControls::start(|_| {}).expect("media controls");
        controls.update(MediaInfo::default());
        controls.stop();
    }

    /// Reads the session back through Windows' own session manager (what the
    /// media flyout and Game Bar use). Shows a test track for about a second.
    #[cfg(windows)]
    #[test]
    #[ignore = "shows a test session in the Windows media flyout for a moment"]
    fn session_is_visible_to_windows() {
        use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager as Manager;
        const TITLE: &str = "Geng-fi media controls test";
        let controls = MediaControls::start(|_| {}).expect("media controls");
        controls.update(MediaInfo {
            title: TITLE.into(),
            artist: "Test artist".into(),
            album: "Test album".into(),
            duration_ms: Some(200_000),
            position_ms: 12_000,
            status: MediaStatus::Paused,
            can_next: true,
            can_previous: true,
            ..Default::default()
        });
        let found = (0..20).find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(250));
            let sessions = Manager::RequestAsync().ok()?.join().ok()?.GetSessions().ok()?;
            sessions.into_iter().find_map(|s| {
                let props = s.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
                (props.Title().ok()? == TITLE).then(|| props.Artist().map(|a| a.to_string()).unwrap_or_default())
            })
        });
        controls.stop();
        assert_eq!(found.as_deref(), Some("Test artist"), "the session never showed up in Windows");
    }
}
