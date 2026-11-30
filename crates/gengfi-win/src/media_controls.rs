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

#[cfg(not(windows))]
mod imp {
    use super::{MediaButton, MediaInfo};
    use gengfi_model::{GengfiError, Result};

    /// Portable stub: there are no system media controls.
    pub struct MediaControls;

    impl MediaControls {
        pub fn start(_on_button: impl Fn(MediaButton) + Send + Sync + 'static) -> Result<MediaControls> {
            Err(GengfiError::unsupported("system media controls are only available on Windows"))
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
