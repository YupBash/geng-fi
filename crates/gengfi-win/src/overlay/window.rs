//! The overlay window service (own thread, layered top-most popup).

use super::{OverlayConfig, OverlayEvent, OverlayModel};

/// Requests sent to the overlay thread.
#[derive(Debug)]
#[cfg_attr(not(windows), allow(dead_code))]
enum Msg {
    Update(Box<OverlayModel>),
    Show,
    Hide,
    Toggle,
    SetInteractive(bool),
    ToggleInteractive,
    SetConfig(Box<OverlayConfig>),
}

pub use imp::OverlayService;

/// Compile-time check that the callback type is what the docs promise.
#[allow(dead_code)]
type EventCallback = Box<dyn Fn(OverlayEvent) + Send>;

#[cfg(windows)]
mod imp {
    use super::{EventCallback, Msg};
    use crate::overlay::layout::Layout;
    use crate::overlay::paint::paint;
    use crate::overlay::raster::Pixmap;
    use crate::overlay::text::{Dib, TextRenderer};
    use crate::overlay::{OverlayButton, OverlayConfig, OverlayEvent, OverlayModel, OverlayPosition};
    use crate::util::window::{attach_state, drop_state, guard, instance, register_class, state};
    use crate::util::{last_error, wide};
    use gengfi_model::{GengfiError, Result};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
    };
    use windows_sys::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI, SetThreadDpiAwarenessContext,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    const CLASS: &str = "GengfiOverlayWindow";
    const WM_WAKE: u32 = WM_APP + 10;
    const WM_STOP: u32 = WM_APP + 11;
    /// `WM_MOUSELEAVE` (declared in a windows-sys feature we do not enable).
    const WM_MOUSELEAVE: u32 = 0x02A3;
    const TIMER_ID: usize = 1;
    const TIMER_MS: u32 = 250;
    const QUEUE: usize = 64;
    const STATEFUL: [u32; 12] = [
        WM_WAKE,
        WM_TIMER,
        WM_NCHITTEST,
        WM_MOUSEMOVE,
        WM_MOUSELEAVE,
        WM_NCMOUSEMOVE,
        WM_LBUTTONUP,
        WM_RBUTTONUP,
        WM_NCRBUTTONUP,
        WM_EXITSIZEMOVE,
        WM_DPICHANGED,
        WM_DISPLAYCHANGE,
    ];

    /// Flags readable from any thread.
    #[derive(Default)]
    struct Shared {
        visible: AtomicBool,
        interactive: AtomicBool,
    }

    /// Handle to the overlay thread. Dropping it destroys the window.
    pub struct OverlayService {
        hwnd: isize,
        tx: crossbeam_channel::Sender<Msg>,
        thread: Option<JoinHandle<()>>,
        shared: Arc<Shared>,
    }

    impl OverlayService {
        /// Creates the (hidden) overlay window on its own thread. `on_event` is
        /// called from that thread for button clicks, drags and state changes.
        ///
        /// Opens a real window: never call this from tests.
        pub fn start(
            config: OverlayConfig,
            on_event: impl Fn(OverlayEvent) + Send + 'static,
        ) -> Result<OverlayService> {
            let (tx, rx) = crossbeam_channel::bounded::<Msg>(QUEUE);
            let (ready_tx, ready_rx) = crossbeam_channel::bounded::<Result<isize>>(1);
            let shared = Arc::new(Shared::default());
            let sh = shared.clone();
            let cb: EventCallback = Box::new(on_event);
            let thread = std::thread::Builder::new()
                .name("gengfi-overlay".into())
                .spawn(move || run(config, cb, rx, sh, ready_tx))
                .map_err(|e| GengfiError::internal(format!("cannot spawn overlay thread: {e}")))?;
            let hwnd = ready_rx
                .recv_timeout(Duration::from_secs(5))
                .map_err(|_| GengfiError::internal("overlay thread did not start"))??;
            Ok(OverlayService { hwnd, tx, thread: Some(thread), shared })
        }

        fn send(&self, msg: Msg) {
            if self.tx.try_send(msg).is_ok() {
                // SAFETY: PostMessageW is thread-safe; a destroyed hwnd just fails.
                unsafe {
                    PostMessageW(self.hwnd as HWND, WM_WAKE, 0, 0);
                }
            }
        }

        /// Replaces the displayed content.
        pub fn update(&self, model: OverlayModel) {
            self.send(Msg::Update(Box::new(model)));
        }
        pub fn show(&self) {
            self.send(Msg::Show);
        }
        pub fn hide(&self) {
            self.send(Msg::Hide);
        }
        pub fn toggle(&self) {
            self.send(Msg::Toggle);
        }
        /// Interactive = buttons and dragging; otherwise fully click-through.
        pub fn set_interactive(&self, interactive: bool) {
            self.send(Msg::SetInteractive(interactive));
        }
        pub fn toggle_interactive(&self) {
            self.send(Msg::ToggleInteractive);
        }
        /// Applies new settings (position, size, opacity, ...).
        pub fn set_config(&self, config: OverlayConfig) {
            self.send(Msg::SetConfig(Box::new(config)));
        }
        /// Whether the overlay is (logically) shown.
        pub fn is_visible(&self) -> bool {
            self.shared.visible.load(Ordering::Relaxed)
        }
        pub fn is_interactive(&self) -> bool {
            self.shared.interactive.load(Ordering::Relaxed)
        }

        /// Destroys the window and joins the thread.
        pub fn stop(mut self) {
            self.shutdown();
        }

        fn shutdown(&mut self) {
            if let Some(t) = self.thread.take() {
                // SAFETY: see `send`.
                unsafe {
                    PostMessageW(self.hwnd as HWND, WM_STOP, 0, 0);
                }
                let _ = t.join();
            }
        }
    }

    impl Drop for OverlayService {
        fn drop(&mut self) {
            self.shutdown();
        }
    }

    #[derive(Clone, Copy)]
    struct Monitor {
        area: RECT,
        full: RECT,
        dpi_scale: f32,
    }

    struct State {
        cfg: OverlayConfig,
        model: OverlayModel,
        model_at: Instant,
        visible: bool,
        auto_hidden: bool,
        shown: bool,
        interactive: bool,
        hovered: Option<OverlayButton>,
        tracking_mouse: bool,
        last_track_key: String,
        last_track_change: Instant,
        last_topmost: Instant,
        last_second: u64,
        pos: (i32, i32),
        size: (u32, u32),
        monitor: usize,
        scale: f32,
        dib: Option<Dib>,
        text: TextRenderer,
        rx: crossbeam_channel::Receiver<Msg>,
        on_event: EventCallback,
        shared: Arc<Shared>,
    }

    impl State {
        fn emit(&self, e: OverlayEvent) {
            guard(|| (self.on_event)(e));
        }
        fn emit_state(&self) {
            self.shared.visible.store(self.visible, Ordering::Relaxed);
            self.shared.interactive.store(self.interactive, Ordering::Relaxed);
            self.emit(OverlayEvent::StateChanged { visible: self.visible, interactive: self.interactive });
        }
        /// Position extrapolated since the last update while playing.
        fn current_model(&self) -> OverlayModel {
            let mut m = self.model.clone();
            if m.playing {
                let elapsed = self.model_at.elapsed().as_millis() as u64;
                m.position_ms = m.position_ms.saturating_add(elapsed);
                if let Some(d) = m.duration_ms {
                    m.position_ms = m.position_ms.min(d);
                }
            }
            m.interactive = self.interactive;
            m.hovered = if self.interactive { self.hovered } else { None };
            m.accent = self.cfg.accent_rgb();
            m
        }
    }

    fn monitors() -> Vec<Monitor> {
        unsafe extern "system" fn collect(
            hmon: HMONITOR,
            _dc: HDC,
            _r: *mut RECT,
            data: LPARAM,
        ) -> windows_sys::core::BOOL {
            // SAFETY: `data` is the &mut Vec passed below, alive for the whole enumeration.
            unsafe {
                let out = &mut *(data as *mut Vec<(bool, Monitor)>);
                let mut mi: MONITORINFO = std::mem::zeroed();
                mi.cbSize = size_of::<MONITORINFO>() as u32;
                if GetMonitorInfoW(hmon, &mut mi) != 0 {
                    let (mut dx, mut dy) = (96u32, 96u32);
                    let dpi =
                        if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) >= 0 { dx.max(48) } else { 96 };
                    out.push((
                        mi.dwFlags & MONITORINFOF_PRIMARY != 0,
                        Monitor { area: mi.rcWork, full: mi.rcMonitor, dpi_scale: dpi as f32 / 96.0 },
                    ));
                }
            }
            1
        }
        let mut list: Vec<(bool, Monitor)> = Vec::new();
        // SAFETY: the callback only touches `list` during the call.
        unsafe {
            EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(collect), (&raw mut list) as LPARAM);
        }
        // Primary first, others keep system order.
        list.sort_by_key(|(primary, _)| !*primary);
        list.into_iter().map(|(_, m)| m).collect()
    }

    /// Computes position, size and DPI scale from the config.
    fn place(st: &mut State) {
        let mons = monitors();
        let idx = if st.cfg.monitor < mons.len() { st.cfg.monitor } else { 0 };
        let mon = mons.get(idx).copied().unwrap_or(Monitor {
            area: RECT { left: 0, top: 0, right: 1920, bottom: 1080 },
            full: RECT { left: 0, top: 0, right: 1920, bottom: 1080 },
            dpi_scale: 1.0,
        });
        let area = if st.cfg.respect_taskbar { mon.area } else { mon.full };
        let (w, h) = st.cfg.physical_size(mon.dpi_scale);
        let (wi, hi) = (w as i32, h as i32);
        let m = (st.cfg.margin.clamp(0, 2000) as f32 * mon.dpi_scale).round() as i32;
        let (x, y) = match st.cfg.position {
            OverlayPosition::TopLeft => (area.left + m, area.top + m),
            OverlayPosition::TopRight => (area.right - m - wi, area.top + m),
            OverlayPosition::BottomLeft => (area.left + m, area.bottom - m - hi),
            OverlayPosition::BottomRight => (area.right - m - wi, area.bottom - m - hi),
            OverlayPosition::Custom { x, y } => {
                let px = area.left + (x as f32 * mon.dpi_scale).round() as i32;
                let py = area.top + (y as f32 * mon.dpi_scale).round() as i32;
                (
                    px.clamp(area.left, (area.right - wi).max(area.left)),
                    py.clamp(area.top, (area.bottom - hi).max(area.top)),
                )
            }
        };
        st.monitor = idx;
        st.pos = (x, y);
        st.size = (w, h);
        st.scale = mon.dpi_scale * st.cfg.effective_scale();
    }

    fn present(hwnd: HWND, st: &mut State) {
        let (w, h) = (st.size.0 as usize, st.size.1 as usize);
        if st.dib.as_ref().is_none_or(|d| d.w != w || d.h != h) {
            st.dib = Dib::new(w, h);
        }
        let model = st.current_model();
        let scale = st.scale;
        let Some(dib) = st.dib.as_mut() else { return };
        {
            let mut pix = Pixmap { w, h, px: dib.pixels_mut() };
            paint(&mut pix, &mut st.text, &model, scale);
        }
        let dst = POINT { x: st.pos.0, y: st.pos.1 };
        let size = SIZE { cx: w as i32, cy: h as i32 };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: st.cfg.alpha_byte(),
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // SAFETY: the DIB's DC is valid and holds a premultiplied 32-bpp bitmap.
        unsafe {
            if UpdateLayeredWindow(hwnd, std::ptr::null_mut(), &dst, &size, dib.dc, &src, 0, &blend, ULW_ALPHA) == 0 {
                tracing::debug!("{}", last_error("UpdateLayeredWindow").message);
            }
        }
        st.last_second = model.position_ms / 1000;
    }

    fn apply_visibility(hwnd: HWND, st: &mut State) {
        let want = st.visible && !st.auto_hidden;
        // SAFETY: plain window calls on the owning thread.
        unsafe {
            if want {
                present(hwnd, st);
                if !st.shown {
                    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                }
                SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
                st.last_topmost = Instant::now();
            } else if st.shown {
                ShowWindow(hwnd, SW_HIDE);
            }
        }
        st.shown = want;
    }

    fn set_interactive(hwnd: HWND, st: &mut State, on: bool) {
        st.interactive = on;
        if on {
            st.auto_hidden = false;
        } else {
            st.hovered = None;
        }
        // SAFETY: style change on our own window.
        unsafe {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            let ex = if on { ex & !WS_EX_TRANSPARENT } else { ex | WS_EX_TRANSPARENT };
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex as isize);
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
        apply_visibility(hwnd, st);
        st.emit_state();
    }

    fn handle(hwnd: HWND, st: &mut State, msg: Msg) {
        match msg {
            Msg::Update(model) => {
                if model.track_key != st.last_track_key {
                    st.last_track_key = model.track_key.clone();
                    st.last_track_change = Instant::now();
                    st.auto_hidden = false;
                }
                st.model = *model;
                st.model_at = Instant::now();
                apply_visibility(hwnd, st);
            }
            Msg::Show => {
                st.visible = true;
                st.auto_hidden = false;
                st.last_track_change = Instant::now();
                apply_visibility(hwnd, st);
                st.emit_state();
            }
            Msg::Hide => {
                st.visible = false;
                apply_visibility(hwnd, st);
                st.emit_state();
            }
            Msg::Toggle => {
                let next = if st.visible { Msg::Hide } else { Msg::Show };
                handle(hwnd, st, next);
            }
            Msg::SetInteractive(on) => set_interactive(hwnd, st, on),
            Msg::ToggleInteractive => {
                let on = !st.interactive;
                set_interactive(hwnd, st, on);
            }
            Msg::SetConfig(cfg) => {
                st.cfg = *cfg;
                place(st);
                apply_visibility(hwnd, st);
            }
        }
    }

    fn on_timer(hwnd: HWND, st: &mut State) {
        if !st.shown {
            return;
        }
        if let Some(secs) = st.cfg.auto_hide_secs
            && !st.interactive
            && st.last_track_change.elapsed() >= Duration::from_secs(u64::from(secs))
        {
            st.auto_hidden = true;
            apply_visibility(hwnd, st);
            return;
        }
        let interval = Duration::from_millis(u64::from(st.cfg.topmost_interval_ms.max(250)));
        if st.last_topmost.elapsed() >= interval {
            // SAFETY: z-order change on our own window, never activates it.
            unsafe {
                SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
            st.last_topmost = Instant::now();
        }
        if st.model.playing && st.current_model().position_ms / 1000 != st.last_second {
            present(hwnd, st);
        }
    }

    /// Stores the dragged position as a custom position on the monitor under it.
    fn on_moved(hwnd: HWND, st: &mut State) {
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: valid hwnd and out pointer.
        if unsafe { GetWindowRect(hwnd, &mut r) } == 0 {
            return;
        }
        st.pos = (r.left, r.top);
        let (cx, cy) = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
        let mons = monitors();
        let Some((idx, mon)) = mons
            .iter()
            .enumerate()
            .find(|(_, m)| cx >= m.full.left && cx < m.full.right && cy >= m.full.top && cy < m.full.bottom)
        else {
            return;
        };
        let area = if st.cfg.respect_taskbar { mon.area } else { mon.full };
        let x = ((r.left - area.left) as f32 / mon.dpi_scale).round() as i32;
        let y = ((r.top - area.top) as f32 / mon.dpi_scale).round() as i32;
        st.cfg.monitor = idx;
        st.cfg.position = OverlayPosition::Custom { x, y };
        place(st);
        present(hwnd, st);
        st.emit(OverlayEvent::Moved { monitor: idx, position: st.cfg.position });
    }

    fn lparam_point(lparam: LPARAM) -> (i32, i32) {
        (i32::from((lparam & 0xFFFF) as u16 as i16), i32::from(((lparam >> 16) & 0xFFFF) as u16 as i16))
    }

    fn run(
        cfg: OverlayConfig,
        on_event: EventCallback,
        rx: crossbeam_channel::Receiver<Msg>,
        shared: Arc<Shared>,
        ready: crossbeam_channel::Sender<Result<isize>>,
    ) {
        // SAFETY: affects only windows created by this thread.
        unsafe {
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        let class = wide(CLASS);
        if let Err(e) = register_class(&class, Some(wndproc)) {
            let _ = ready.send(Err(e));
            return;
        }
        let now = Instant::now();
        let mut st = Box::new(State {
            cfg,
            model: OverlayModel::default(),
            model_at: now,
            visible: false,
            auto_hidden: false,
            shown: false,
            interactive: false,
            hovered: None,
            tracking_mouse: false,
            last_track_key: String::new(),
            last_track_change: now,
            last_topmost: now,
            last_second: 0,
            pos: (0, 0),
            size: (1, 1),
            monitor: 0,
            scale: 1.0,
            dib: None,
            text: TextRenderer::new(),
            rx,
            on_event,
            shared,
        });
        place(&mut st);
        let (x, y, w, h) = (st.pos.0, st.pos.1, st.size.0 as i32, st.size.1 as i32);
        let title = wide("Geng-fi overlay");
        let raw = Box::into_raw(st);
        // SAFETY: window creation with our boxed state (freed on WM_NCDESTROY).
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                x,
                y,
                w,
                h,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance(),
                raw.cast(),
            );
            if hwnd.is_null() {
                drop(Box::from_raw(raw));
                let _ = ready.send(Err(last_error("CreateWindowExW (overlay)")));
                return;
            }
            SetTimer(hwnd, TIMER_ID, TIMER_MS, None);
            let _ = ready.send(Ok(hwnd as isize));
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        // SAFETY: called by the system on the overlay thread; the state pointer
        // is installed on WM_NCCREATE and freed on WM_NCDESTROY.
        unsafe {
            match msg {
                WM_NCCREATE => {
                    attach_state(hwnd, lparam);
                    return DefWindowProcW(hwnd, msg, wparam, lparam);
                }
                WM_NCDESTROY => {
                    drop_state::<State>(hwnd);
                    return DefWindowProcW(hwnd, msg, wparam, lparam);
                }
                WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
                WM_STOP => {
                    KillTimer(hwnd, TIMER_ID);
                    DestroyWindow(hwnd);
                    return 0;
                }
                WM_DESTROY => {
                    PostQuitMessage(0);
                    return 0;
                }
                // Only the messages below touch the state, so nested (sent)
                // messages never alias the mutable borrow.
                m if !STATEFUL.contains(&m) => return DefWindowProcW(hwnd, msg, wparam, lparam),
                _ => {}
            }
            let Some(st) = state::<State>(hwnd) else {
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            };
            match msg {
                WM_WAKE => {
                    while let Ok(m) = st.rx.try_recv() {
                        handle(hwnd, st, m);
                    }
                    0
                }
                WM_TIMER => {
                    on_timer(hwnd, st);
                    0
                }
                WM_NCHITTEST => {
                    if !st.interactive {
                        return HTTRANSPARENT as LRESULT;
                    }
                    let (sx, sy) = lparam_point(lparam);
                    let layout = Layout::compute(st.size.0, st.size.1, st.scale);
                    match layout.hit((sx - st.pos.0) as f32, (sy - st.pos.1) as f32) {
                        Some(_) => HTCLIENT as LRESULT,
                        None => HTCAPTION as LRESULT,
                    }
                }
                WM_MOUSEMOVE => {
                    let (x, y) = lparam_point(lparam);
                    let hovered = Layout::compute(st.size.0, st.size.1, st.scale).hit(x as f32, y as f32);
                    if !st.tracking_mouse {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        st.tracking_mouse = TrackMouseEvent(&mut tme) != 0;
                    }
                    if hovered != st.hovered {
                        st.hovered = hovered;
                        present(hwnd, st);
                    }
                    0
                }
                WM_MOUSELEAVE | WM_NCMOUSEMOVE => {
                    if msg == WM_MOUSELEAVE {
                        st.tracking_mouse = false;
                    }
                    if st.hovered.take().is_some() {
                        present(hwnd, st);
                    }
                    if msg == WM_NCMOUSEMOVE { DefWindowProcW(hwnd, msg, wparam, lparam) } else { 0 }
                }
                WM_LBUTTONUP => {
                    let (x, y) = lparam_point(lparam);
                    if st.interactive
                        && let Some(b) = Layout::compute(st.size.0, st.size.1, st.scale).hit(x as f32, y as f32)
                    {
                        st.emit(OverlayEvent::Command(b.command()));
                    }
                    0
                }
                WM_RBUTTONUP | WM_NCRBUTTONUP => {
                    // Right click leaves interactive mode (back to click-through).
                    set_interactive(hwnd, st, false);
                    0
                }
                WM_EXITSIZEMOVE => {
                    on_moved(hwnd, st);
                    0
                }
                WM_DPICHANGED | WM_DISPLAYCHANGE => {
                    place(st);
                    if st.shown {
                        present(hwnd, st);
                    }
                    0
                }
                _ => DefWindowProcW(hwnd, msg, wparam, lparam),
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{EventCallback, Msg};
    use crate::overlay::{OverlayConfig, OverlayEvent, OverlayModel};
    use crate::sync::Mutex;
    use gengfi_model::Result;

    /// Portable stub: tracks state, shows nothing.
    pub struct OverlayService {
        state: Mutex<(bool, bool)>,
        /// Locked so the stub is `Sync` like the real service, which keeps
        /// the callback on its window thread.
        on_event: Mutex<EventCallback>,
    }

    impl OverlayService {
        pub fn start(
            _config: OverlayConfig,
            on_event: impl Fn(OverlayEvent) + Send + 'static,
        ) -> Result<OverlayService> {
            Ok(OverlayService { state: Mutex::new((false, false)), on_event: Mutex::new(Box::new(on_event)) })
        }
        fn apply(&self, msg: Msg) {
            let (visible, interactive) = {
                let mut s = self.state.lock();
                match msg {
                    Msg::Show => s.0 = true,
                    Msg::Hide => s.0 = false,
                    Msg::Toggle => s.0 = !s.0,
                    Msg::SetInteractive(b) => s.1 = b,
                    Msg::ToggleInteractive => s.1 = !s.1,
                    Msg::Update(_) | Msg::SetConfig(_) => return,
                }
                *s
            };
            (self.on_event.lock())(OverlayEvent::StateChanged { visible, interactive });
        }
        pub fn update(&self, model: OverlayModel) {
            self.apply(Msg::Update(Box::new(model)));
        }
        pub fn show(&self) {
            self.apply(Msg::Show);
        }
        pub fn hide(&self) {
            self.apply(Msg::Hide);
        }
        pub fn toggle(&self) {
            self.apply(Msg::Toggle);
        }
        pub fn set_interactive(&self, interactive: bool) {
            self.apply(Msg::SetInteractive(interactive));
        }
        pub fn toggle_interactive(&self) {
            self.apply(Msg::ToggleInteractive);
        }
        pub fn set_config(&self, config: OverlayConfig) {
            self.apply(Msg::SetConfig(Box::new(config)));
        }
        pub fn is_visible(&self) -> bool {
            self.state.lock().0
        }
        pub fn is_interactive(&self) -> bool {
            self.state.lock().1
        }
        pub fn stop(self) {}
    }
}
