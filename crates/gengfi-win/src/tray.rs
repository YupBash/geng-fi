//! Notification-area (tray) icon with a context menu.
//!
//! The icon lives on its own thread with a hidden top-level window (message-only
//! windows do not receive the `TaskbarCreated` broadcast, which is needed to
//! re-add the icon after Explorer restarts). Left click = "Show Geng-fi", right
//! click = menu.

use gengfi_model::{Command, OverlayAction};

/// The Geng-fi icon (`assets/geng-fi.ico`, PNG entries), used for the tray
/// when the executable has no icon resource.
pub const APP_ICO: &[u8] = include_bytes!("../../../assets/geng-fi.ico");

/// Image bytes of the smallest entry of an `.ico` file at least `want` px wide
/// (the largest one otherwise).
pub fn ico_entry(ico: &[u8], want: u32) -> Option<&[u8]> {
    if ico.len() < 6 || ico[..4] != [0, 0, 1, 0] {
        return None;
    }
    let count = usize::from(u16::from_le_bytes([ico[4], ico[5]]));
    let mut best: Option<(u32, &[u8])> = None;
    for i in 0..count {
        let e = ico.get(6 + 16 * i..22 + 16 * i)?;
        let size = if e[0] == 0 { 256 } else { u32::from(e[0]) };
        let len = u32::from_le_bytes([e[8], e[9], e[10], e[11]]) as usize;
        let offset = u32::from_le_bytes([e[12], e[13], e[14], e[15]]) as usize;
        let data = ico.get(offset..offset.checked_add(len)?)?;
        let better = match best {
            None => true,
            Some((b, _)) => (size >= want && (b < want || size < b)) || (b < want && size > b),
        };
        if better {
            best = Some((size, data));
        }
    }
    best.map(|(_, d)| d)
}

/// Menu entries of the tray icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrayAction {
    Show,
    PlayPause,
    Next,
    Previous,
    ToggleOverlay,
    Quit,
}

impl TrayAction {
    /// All actions in menu order.
    pub const ALL: [TrayAction; 6] = [
        TrayAction::Show,
        TrayAction::PlayPause,
        TrayAction::Next,
        TrayAction::Previous,
        TrayAction::ToggleOverlay,
        TrayAction::Quit,
    ];

    /// Menu label.
    pub fn label(self) -> &'static str {
        match self {
            TrayAction::Show => "Show Geng-fi",
            TrayAction::PlayPause => "Play/Pause",
            TrayAction::Next => "Next",
            TrayAction::Previous => "Previous",
            TrayAction::ToggleOverlay => "Toggle overlay",
            TrayAction::Quit => "Quit",
        }
    }

    /// Equivalent daemon command.
    pub fn command(self) -> Command {
        match self {
            TrayAction::Show => Command::ShowWindow,
            TrayAction::PlayPause => Command::TogglePlay,
            TrayAction::Next => Command::Next,
            TrayAction::Previous => Command::Previous,
            TrayAction::ToggleOverlay => Command::Overlay(OverlayAction::Toggle),
            TrayAction::Quit => Command::Shutdown,
        }
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    fn menu_id(self) -> usize {
        Self::ALL.iter().position(|a| *a == self).unwrap_or(0) + 1
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    fn from_menu_id(id: usize) -> Option<TrayAction> {
        id.checked_sub(1).and_then(|i| Self::ALL.get(i).copied())
    }
}

/// Truncates a tooltip to the 127 UTF-16 units Windows accepts.
#[cfg_attr(not(windows), allow(dead_code))]
fn clamp_tooltip(text: &str) -> String {
    let mut out = String::new();
    let mut units = 0;
    for c in text.chars() {
        units += c.len_utf16();
        if units > 127 {
            break;
        }
        out.push(c);
    }
    out
}

pub use imp::Tray;

#[cfg(windows)]
mod imp {
    use super::{TrayAction, clamp_tooltip};
    use crate::sync::Mutex;
    use crate::util::window::{attach_state, drop_state, guard, instance, register_class, state};
    use crate::util::{copy_wide, wide};
    use gengfi_model::{GengfiError, Result};
    use std::sync::Arc;
    use std::thread::JoinHandle;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    const CLASS: &str = "GengfiTrayWindow";
    const WM_TRAY: u32 = WM_APP + 1;
    const WM_SET_TOOLTIP: u32 = WM_APP + 2;
    const WM_CLOSE_TRAY: u32 = WM_APP + 3;
    const ICON_ID: u32 = 1;

    struct State {
        on_menu: Box<dyn Fn(TrayAction) + Send>,
        tooltip: Arc<Mutex<String>>,
        taskbar_created: u32,
        icon: HICON,
        added: bool,
    }

    /// Running tray icon. Dropping it removes the icon.
    pub struct Tray {
        hwnd: isize,
        thread: Option<JoinHandle<()>>,
        tooltip: Arc<Mutex<String>>,
    }

    impl Tray {
        /// Adds the icon (default application icon) with `tooltip` and calls
        /// `on_menu` (from the tray thread) for every clicked entry.
        pub fn start(tooltip: &str, on_menu: impl Fn(TrayAction) + Send + 'static) -> Result<Tray> {
            let tooltip = Arc::new(Mutex::new(clamp_tooltip(tooltip)));
            let (tx, rx) = crossbeam_channel::bounded::<Result<isize>>(1);
            let tip = tooltip.clone();
            let thread = std::thread::Builder::new()
                .name("gengfi-tray".into())
                .spawn(move || run(Box::new(on_menu), tip, tx))
                .map_err(|e| GengfiError::internal(format!("cannot spawn tray thread: {e}")))?;
            let hwnd = rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .map_err(|_| GengfiError::internal("tray thread did not start"))??;
            Ok(Tray { hwnd, thread: Some(thread), tooltip })
        }

        /// Replaces the tooltip (e.g. "Artist - Title").
        pub fn set_tooltip(&self, text: &str) {
            *self.tooltip.lock() = clamp_tooltip(text);
            // SAFETY: PostMessageW is thread-safe; a stale hwnd just fails.
            unsafe {
                PostMessageW(self.hwnd as HWND, WM_SET_TOOLTIP, 0, 0);
            }
        }

        /// Removes the icon and joins the thread.
        pub fn stop(mut self) {
            self.shutdown();
        }

        fn shutdown(&mut self) {
            if let Some(t) = self.thread.take() {
                // SAFETY: see set_tooltip.
                unsafe {
                    PostMessageW(self.hwnd as HWND, WM_CLOSE_TRAY, 0, 0);
                }
                let _ = t.join();
            }
        }
    }

    impl Drop for Tray {
        fn drop(&mut self) {
            self.shutdown();
        }
    }

    fn notify_data(hwnd: HWND, st: &State) -> NOTIFYICONDATAW {
        // SAFETY: NOTIFYICONDATAW is a plain C struct; zero is a valid initial state.
        let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = ICON_ID;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY;
        nid.hIcon = st.icon;
        copy_wide(&mut nid.szTip, &st.tooltip.lock());
        nid
    }

    fn add_icon(hwnd: HWND, st: &mut State) {
        let nid = notify_data(hwnd, st);
        // SAFETY: nid is fully initialised.
        st.added = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) } != 0;
        if !st.added {
            tracing::warn!("Shell_NotifyIconW(NIM_ADD) failed; tray icon unavailable until Explorer restarts");
        }
    }

    fn run(
        on_menu: Box<dyn Fn(TrayAction) + Send>,
        tooltip: Arc<Mutex<String>>,
        ready: crossbeam_channel::Sender<Result<isize>>,
    ) {
        let class = wide(CLASS);
        if let Err(e) = register_class(&class, Some(wndproc)) {
            let _ = ready.send(Err(e));
            return;
        }
        // SAFETY: standard window creation; the boxed state is owned by the window
        // (freed on WM_NCDESTROY) and only used on this thread.
        unsafe {
            // Resource icon if the exe embeds one, else the Geng-fi ghost from the
            // bundled .ico, else the stock application icon.
            let mut icon = LoadIconW(instance(), 1 as _);
            if icon.is_null() {
                let want = u32::try_from(GetSystemMetrics(SM_CXSMICON)).unwrap_or(16).max(16);
                if let Some(png) = super::ico_entry(super::APP_ICO, want) {
                    icon =
                        CreateIconFromResourceEx(png.as_ptr(), png.len() as u32, 1, 0x0003_0000, 0, 0, LR_DEFAULTCOLOR);
                }
            }
            if icon.is_null() {
                icon = LoadIconW(std::ptr::null_mut(), IDI_APPLICATION);
            }
            let st = Box::new(State {
                on_menu,
                tooltip,
                taskbar_created: RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()),
                icon,
                added: false,
            });
            let title = wide("Geng-fi tray");
            let raw = Box::into_raw(st);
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
                raw.cast(),
            );
            if hwnd.is_null() {
                drop(Box::from_raw(raw));
                let _ = ready.send(Err(crate::util::last_error("CreateWindowExW (tray)")));
                return;
            }
            if let Some(st) = state::<State>(hwnd) {
                add_icon(hwnd, st);
            }
            let _ = ready.send(Ok(hwnd as isize));
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    fn show_menu(hwnd: HWND) -> Option<TrayAction> {
        // SAFETY: menu handle created and destroyed here; SetForegroundWindow +
        // WM_NULL is the documented workaround for menus that do not close.
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return None;
            }
            for action in TrayAction::ALL {
                if action == TrayAction::Quit || action == TrayAction::ToggleOverlay {
                    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
                }
                let label = wide(action.label());
                AppendMenuW(menu, MF_STRING, action.menu_id(), label.as_ptr());
            }
            SetMenuDefaultItem(menu, TrayAction::Show.menu_id() as u32, 0);
            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            SetForegroundWindow(hwnd);
            let id = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                0,
                hwnd,
                std::ptr::null(),
            );
            PostMessageW(hwnd, WM_NULL, 0, 0);
            DestroyMenu(menu);
            TrayAction::from_menu_id(id as usize)
        }
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        // SAFETY: called by the system on the tray thread; the state pointer was
        // installed on WM_NCCREATE and is freed on WM_NCDESTROY.
        unsafe {
            if msg == WM_NCCREATE {
                attach_state(hwnd, lparam);
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            if msg == WM_NCDESTROY {
                drop_state::<State>(hwnd);
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            if msg == WM_TRAY {
                // The menu runs a modal loop that dispatches other messages to
                // this procedure: borrow the state only after it returns.
                let action = match lparam as u32 {
                    WM_LBUTTONUP => Some(TrayAction::Show),
                    WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(hwnd),
                    _ => None,
                };
                if let (Some(a), Some(st)) = (action, state::<State>(hwnd)) {
                    guard(|| (st.on_menu)(a));
                }
                return 0;
            }
            if msg == WM_DESTROY {
                PostQuitMessage(0);
                return 0;
            }
            let Some(st) = state::<State>(hwnd) else {
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            };
            match msg {
                WM_SET_TOOLTIP => {
                    if st.added {
                        let nid = notify_data(hwnd, st);
                        Shell_NotifyIconW(NIM_MODIFY, &nid);
                    }
                    0
                }
                WM_CLOSE_TRAY => {
                    if st.added {
                        let nid = notify_data(hwnd, st);
                        Shell_NotifyIconW(NIM_DELETE, &nid);
                        st.added = false;
                    }
                    DestroyWindow(hwnd);
                    0
                }
                m if m == st.taskbar_created && m != 0 => {
                    add_icon(hwnd, st);
                    0
                }
                _ => DefWindowProcW(hwnd, msg, wparam, lparam),
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::TrayAction;
    use gengfi_model::Result;

    /// Portable stub: no icon is shown.
    pub struct Tray;

    impl Tray {
        pub fn start(_tooltip: &str, _on_menu: impl Fn(TrayAction) + Send + 'static) -> Result<Tray> {
            Ok(Tray)
        }
        pub fn set_tooltip(&self, _text: &str) {}
        pub fn stop(self) {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_ids_roundtrip() {
        for a in TrayAction::ALL {
            assert_eq!(TrayAction::from_menu_id(a.menu_id()), Some(a));
        }
        assert_eq!(TrayAction::from_menu_id(0), None);
        assert_eq!(TrayAction::from_menu_id(99), None);
        assert_eq!(TrayAction::Quit.command(), Command::Shutdown);
    }

    #[test]
    fn tooltip_is_clamped() {
        let long = "é".repeat(300);
        assert_eq!(clamp_tooltip(&long).chars().count(), 127);
        assert_eq!(clamp_tooltip("short"), "short");
    }
}

#[cfg(test)]
mod ico_tests {
    use super::*;

    #[test]
    fn bundled_icon_entries() {
        let small = ico_entry(APP_ICO, 16).expect("16 px entry");
        assert!(small.starts_with(b"\x89PNG"));
        let big = ico_entry(APP_ICO, 40).expect("48 px entry");
        assert!(big.len() > small.len());
        assert!(ico_entry(APP_ICO, 1000).is_some(), "falls back to the largest");
        assert!(ico_entry(b"nope", 16).is_none());
    }
}
