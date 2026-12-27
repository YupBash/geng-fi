//! kernel32 imports linked through the toolchain's regular `libkernel32.a`.
//!
//! Why not windows-sys for these: on `x86_64-pc-windows-gnu`, windows-sys 0.61
//! links through `raw-dylib`, and mixing its generated `kernel32.dll` import
//! library with the one the CRT and `std` already use corrupted the import
//! table of our test binaries (they crashed with `STATUS_ACCESS_VIOLATION`
//! before `main`: entries such as `TlsGetValue`/`HeapFree` vanished). Using the
//! same import library as `std` for every kernel32 function avoids that.
//! windows-sys is still used for types, constants and the user32 / gdi32 /
//! shell32 / crypt32 / shcore functions, which the CRT does not import.

#![cfg(windows)]
#![allow(non_snake_case, clippy::upper_case_acronyms)]

use core::ffi::c_void;
use windows_sys::Win32::Foundation::{HANDLE, HMODULE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::PROCESSENTRY32W;
use windows_sys::Win32::System::ProcessStatus::PROCESS_MEMORY_COUNTERS;
use windows_sys::core::BOOL;

#[link(name = "kernel32")]
unsafe extern "system" {
    pub(crate) fn CloseHandle(handle: HANDLE) -> BOOL;
    pub(crate) fn GetCurrentThreadId() -> u32;
    pub(crate) fn GetModuleHandleW(name: *const u16) -> HMODULE;
    pub(crate) fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> HANDLE;
    pub(crate) fn Process32FirstW(snapshot: HANDLE, entry: *mut PROCESSENTRY32W) -> BOOL;
    pub(crate) fn Process32NextW(snapshot: HANDLE, entry: *mut PROCESSENTRY32W) -> BOOL;
    pub(crate) fn K32GetProcessMemoryInfo(process: HANDLE, counters: *mut PROCESS_MEMORY_COUNTERS, cb: u32) -> BOOL;
    pub(crate) fn OpenProcess(access: u32, inherit: BOOL, pid: u32) -> HANDLE;
    pub(crate) fn LocalFree(mem: *mut c_void) -> *mut c_void;
    pub(crate) fn CreateMutexW(attributes: *const c_void, initial_owner: BOOL, name: *const u16) -> HANDLE;
    pub(crate) fn CreateEventW(
        attributes: *const c_void,
        manual_reset: BOOL,
        initial_state: BOOL,
        name: *const u16,
    ) -> HANDLE;
    pub(crate) fn OpenEventW(access: u32, inherit: BOOL, name: *const u16) -> HANDLE;
    pub(crate) fn SetEvent(event: HANDLE) -> BOOL;
    pub(crate) fn WaitForSingleObject(handle: HANDLE, millis: u32) -> u32;
    pub(crate) fn GetUserDefaultLocaleName(buffer: *mut u16, len: i32) -> i32;
    pub(crate) fn GetUserPreferredUILanguages(flags: u32, count: *mut u32, buffer: *mut u16, len: *mut u32) -> BOOL;
    pub(crate) fn AttachConsole(pid: u32) -> BOOL;
    pub(crate) fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> HANDLE;
    pub(crate) fn SetInformationJobObject(job: HANDLE, class: i32, info: *const c_void, size: u32) -> BOOL;
    pub(crate) fn AssignProcessToJobObject(job: HANDLE, process: HANDLE) -> BOOL;
    pub(crate) fn GetTimeZoneInformation(info: *mut windows_sys::Win32::System::Time::TIME_ZONE_INFORMATION) -> u32;
}

// advapi32 through the regular import library too (gengfi-ytm imports other
// registry functions through windows-sys; the daemon's build.rs reconciles them).
#[link(name = "advapi32")]
unsafe extern "system" {
    pub(crate) fn RegGetValueW(
        key: *mut c_void,
        subkey: *const u16,
        value: *const u16,
        flags: u32,
        kind: *mut u32,
        data: *mut c_void,
        size: *mut u32,
    ) -> u32;
    pub(crate) fn RegSetKeyValueW(
        key: *mut c_void,
        subkey: *const u16,
        value: *const u16,
        kind: u32,
        data: *const c_void,
        size: u32,
    ) -> u32;
}

/// Pseudo handle of the current process (what `GetCurrentProcess` returns).
pub(crate) const CURRENT_PROCESS: HANDLE = -1isize as HANDLE;

/// `GetLastError()` through `std` (same import as the runtime).
pub(crate) fn last_error_code() -> u32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32
}
