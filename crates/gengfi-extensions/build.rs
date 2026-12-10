//! Link workaround for `x86_64-pc-windows-gnu` with LLVM-dlltool-generated
//! `raw-dylib` import libraries (same fix as `gengfi-gui/build.rs`).
//!
//! `parking_lot_core` (via `gengfi-plugin`) and `windows-sys` each embed a
//! raw-dylib import library for `kernel32.dll`. LLVM dlltool names every import
//! descriptor after the DLL only, so GNU ld keeps the first descriptor and
//! appends the other library's thunks after its null terminator: the loader
//! never binds them and the test binaries crash with
//! `STATUS_ACCESS_VIOLATION` before `main`. Resolving these `__imp_*` symbols
//! from MinGW's regular `libkernel32.a` first (`-u` + an early `-lkernel32`)
//! means no raw-dylib kernel32 thunk is ever pulled in.

/// kernel32 functions imported through `raw-dylib` by our dependency graph.
const KERNEL32: &[&str] = &[
    "AttachConsole",
    "CloseHandle",
    "CreateMutexW",
    "CreateToolhelp32Snapshot",
    "GetCurrentProcess",
    "GetCurrentProcessId",
    "GetCurrentThreadId",
    "GetLocalTime",
    "GetLastError",
    "GetModuleHandleA",
    "GetModuleHandleW",
    "GetProcAddress",
    "GetUserDefaultLocaleName",
    "GetUserPreferredUILanguages",
    "HeapFree",
    "K32GetProcessMemoryInfo",
    "LocalFree",
    "OpenProcess",
    "Process32FirstW",
    "Process32NextW",
    "SetLastError",
    "Sleep",
    "TlsGetValue",
    "TlsSetValue",
];

// The extensions also pull in `gengfi-win` (overlay, media controls) and the
// COM / shell functions the daemon lists.
include!("../gengfi-daemon/link_imports.rs");

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../gengfi-daemon/link_imports.rs");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if os != "windows" || env != "gnu" {
        return;
    }
    println!("cargo:rustc-link-lib=dylib=kernel32");
    for name in KERNEL32 {
        println!("cargo:rustc-link-arg=-Wl,-u,__imp_{name}");
    }
    for (lib, names) in IMPORTS {
        println!("cargo:rustc-link-lib=dylib={lib}");
        for name in *names {
            println!("cargo:rustc-link-arg=-Wl,-u,__imp_{name}");
        }
    }
}
