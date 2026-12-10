//! Console control events (Ctrl+C, Ctrl+Break, console close, logoff, system
//! shutdown) mapped to a graceful shutdown request, plus console attachment.

use crate::host::{ShutdownReason, ShutdownSignal};
use std::sync::OnceLock;

static SIGNAL: OnceLock<ShutdownSignal> = OnceLock::new();

/// Routes console control events to `signal`. Call once.
pub fn install(signal: ShutdownSignal) {
    if SIGNAL.set(signal).is_err() {
        return;
    }
    imp::install();
}

/// Tells a pending console-close handler that the shutdown finished, so the
/// process may be terminated.
pub fn mark_done() {
    imp::mark_done();
}

/// Attaches to the parent's console, or allocates one (release builds use the
/// Windows subsystem and start without a console). Debug builds already have one.
pub fn attach_console() {
    if cfg!(debug_assertions) {
        return;
    }
    if !gengfi_win::attach_parent_console() {
        imp::alloc_console();
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn request(reason: ShutdownReason) {
    if let Some(s) = SIGNAL.get() {
        s.request(reason);
    }
}

#[cfg(windows)]
mod imp {
    use super::request;
    use crate::host::ShutdownReason;
    use std::sync::{Condvar, Mutex};
    use std::time::Duration;

    const CTRL_C_EVENT: u32 = 0;
    const CTRL_BREAK_EVENT: u32 = 1;
    /// Windows kills the process about 5 s after a close/logoff/shutdown event.
    const CLOSE_WAIT: Duration = Duration::from_millis(4500);

    type HandlerRoutine = unsafe extern "system" fn(ctrl_type: u32) -> i32;

    // kernel32 is linked through the toolchain's import library, like std
    // (see gengfi-win's ffi module for why windows-sys is not used here).
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetConsoleCtrlHandler(handler: Option<HandlerRoutine>, add: i32) -> i32;
        fn AllocConsole() -> i32;
    }

    static DONE: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

    unsafe extern "system" fn handler(ctrl_type: u32) -> i32 {
        request(ShutdownReason::Signal);
        if ctrl_type != CTRL_C_EVENT && ctrl_type != CTRL_BREAK_EVENT {
            // Returning lets Windows terminate the process: wait for the
            // graceful shutdown to finish first (bounded).
            let (lock, cvar) = &DONE;
            if let Ok(guard) = lock.lock() {
                let _ = cvar.wait_timeout_while(guard, CLOSE_WAIT, |done| !*done);
            }
        }
        1
    }

    pub(super) fn install() {
        // SAFETY: `handler` is a valid `extern "system"` routine for the whole
        // process lifetime.
        let ok = unsafe { SetConsoleCtrlHandler(Some(handler), 1) };
        if ok == 0 {
            tracing::debug!("SetConsoleCtrlHandler failed");
        }
    }

    pub(super) fn mark_done() {
        let (lock, cvar) = &DONE;
        if let Ok(mut done) = lock.lock() {
            *done = true;
            cvar.notify_all();
        }
    }

    pub(super) fn alloc_console() {
        // SAFETY: plain Win32 call without pointers.
        unsafe {
            AllocConsole();
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub(super) fn install() {}
    pub(super) fn mark_done() {}
    pub(super) fn alloc_console() {}
}
