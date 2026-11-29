//! Small Win32 helpers shared by the modules of this crate.

#![cfg(windows)]

use gengfi_model::GengfiError;
use crate::ffi::{CloseHandle, last_error_code};
use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};

/// Encodes `s` as a NUL-terminated UTF-16 string.
pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Copies `s` (truncated, always NUL-terminated) into a fixed UTF-16 buffer.
pub(crate) fn copy_wide(dst: &mut [u16], s: &str) {
    if dst.is_empty() {
        return;
    }
    let max = dst.len() - 1;
    let mut n = 0;
    for unit in s.encode_utf16().take(max) {
        dst[n] = unit;
        n += 1;
    }
    dst[n..].iter_mut().for_each(|u| *u = 0);
}

/// Decodes a NUL-terminated UTF-16 buffer.
pub(crate) fn from_wide(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

/// Builds an error from `GetLastError()` with context.
pub(crate) fn last_error(context: &str) -> GengfiError {
    let code = last_error_code();
    GengfiError::io(format!("{context} failed (Win32 error {code})"))
}

/// Owned kernel handle, closed on drop.
pub(crate) struct OwnedHandle(pub HANDLE);

impl OwnedHandle {
    /// Wraps `h`, returning `None` for null / `INVALID_HANDLE_VALUE`.
    pub(crate) fn new(h: HANDLE) -> Option<Self> {
        if h.is_null() || h == INVALID_HANDLE_VALUE { None } else { Some(Self(h)) }
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: the handle is valid and owned by us.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_helpers() {
        let w = wide("ab");
        assert_eq!(w, vec![97, 98, 0]);
        let mut buf = [1u16; 4];
        copy_wide(&mut buf, "hello");
        assert_eq!(buf, [104, 101, 108, 0]);
        assert_eq!(from_wide(&buf), "hel");
    }
}

pub(crate) mod window {
    //! Shared plumbing for the hidden/overlay windows: class registration and a
    //! boxed per-window state stored in `GWLP_USERDATA`.

    use super::last_error;
    use gengfi_model::Result;
    use crate::ffi::{GetModuleHandleW, last_error_code};
    use windows_sys::Win32::Foundation::{ERROR_CLASS_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CREATESTRUCTW, GWLP_USERDATA, GetWindowLongPtrW, IDC_ARROW, LoadCursorW, RegisterClassExW, SetWindowLongPtrW,
        WNDCLASSEXW, WNDPROC,
    };

    /// Module handle of the current executable.
    pub(crate) fn instance() -> HINSTANCE {
        // SAFETY: a null module name returns the handle of the calling executable.
        unsafe { GetModuleHandleW(std::ptr::null()) }
    }

    /// Registers a window class once (re-registration is not an error).
    pub(crate) fn register_class(name: &[u16], proc: WNDPROC) -> Result<()> {
        // SAFETY: `name` is NUL-terminated and outlives the call; the class keeps
        // a pointer to it only for lookups by name (static class names are used).
        unsafe {
            let mut wc: WNDCLASSEXW = std::mem::zeroed();
            wc.cbSize = size_of::<WNDCLASSEXW>() as u32;
            wc.lpfnWndProc = proc;
            wc.hInstance = instance();
            wc.hCursor = LoadCursorW(std::ptr::null_mut(), IDC_ARROW);
            wc.lpszClassName = name.as_ptr();
            if RegisterClassExW(&wc) == 0 && last_error_code() != ERROR_CLASS_ALREADY_EXISTS {
                return Err(last_error("RegisterClassExW"));
            }
        }
        Ok(())
    }

    /// Stores the `lpCreateParams` pointer of `WM_NCCREATE` in `GWLP_USERDATA`.
    ///
    /// # Safety
    /// `lparam` must be the `CREATESTRUCTW` pointer of a `WM_NCCREATE` message.
    pub(crate) unsafe fn attach_state(hwnd: HWND, lparam: LPARAM) {
        // SAFETY: guaranteed by the caller.
        unsafe {
            let cs = &*(lparam as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        }
    }

    /// Borrows the state stored by [`attach_state`].
    ///
    /// # Safety
    /// The window's user data must be null or a live `*mut T` created with
    /// `Box::into_raw`, accessed only from the window's thread.
    pub(crate) unsafe fn state<'a, T>(hwnd: HWND) -> Option<&'a mut T> {
        // SAFETY: guaranteed by the caller.
        unsafe { (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut T).as_mut() }
    }

    /// Detaches and drops the state (call on `WM_NCDESTROY`).
    ///
    /// # Safety
    /// Same as [`state`]; the pointer must not be used afterwards.
    pub(crate) unsafe fn drop_state<T>(hwnd: HWND) {
        // SAFETY: guaranteed by the caller.
        unsafe {
            let ptr = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) as *mut T;
            if !ptr.is_null() {
                drop(Box::from_raw(ptr));
            }
        }
    }

    /// Runs `f`, swallowing panics (unwinding across `extern "system"` aborts).
    pub(crate) fn guard(f: impl FnOnce()) {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).is_err() {
            tracing::error!("panic inside a window callback was caught");
        }
    }
}
