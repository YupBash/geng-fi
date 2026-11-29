//! Link workaround for `x86_64-pc-windows-gnu` with LLVM-dlltool-generated
//! `raw-dylib` import libraries (same fix as `gengfi-gui/build.rs`, extended to
//! the COM functions `windows-core` imports for cpal).
//!
//! Several crates in the daemon graph (`windows-sys` 0.61, `windows`/
//! `windows-core` via cpal, `parking_lot_core` via `windows-link`) each embed a
//! raw-dylib import library for the same DLLs. LLVM dlltool names every import
//! descriptor after the DLL only, so GNU ld keeps the first one and appends the
//! other libraries' thunks after its null terminator: the loader never binds
//! them and the binaries crash with `STATUS_ACCESS_VIOLATION` before `main`.
//! Declaring these `__imp_*` symbols undefined up front (`-u`) and linking the
//! regular MinGW import libraries first resolves them from unique descriptors.
//! The `pecheck` unit test guards against new orphaned imports.

/// `(import library, functions)` imported through `raw-dylib` by dependencies.
const IMPORTS: &[(&str, &[&str])] = &[
    (
        "kernel32",
        &[
            "AttachConsole",
            "CloseHandle",
            "CreateEventW",
            "CreateFileW",
            "CreateMutexW",
            "CreateToolhelp32Snapshot",
            "CreateWaitableTimerExW",
            "FormatMessageW",
            "FreeLibrary",
            "GetConsoleMode",
            "GetConsoleScreenBufferInfo",
            "GetCurrentProcess",
            "GetCurrentProcessId",
            "GetCurrentThread",
            "GetCurrentThreadId",
            "GetLastError",
            "GetLocalTime",
            "GetTimeZoneInformation",
            "GetModuleHandleA",
            "GetModuleHandleW",
            "GetProcAddress",
            "GetProcessHeap",
            "GetStdHandle",
            "GetUserDefaultLocaleName",
            "HeapAlloc",
            "HeapFree",
            "K32GetProcessMemoryInfo",
            "LoadLibraryExA",
            "LocalFree",
            "OpenProcess",
            "Process32FirstW",
            "Process32NextW",
            "SetConsoleMode",
            "SetConsoleTextAttribute",
            "SetLastError",
            "Sleep",
            "TlsGetValue",
            "TlsSetValue",
            "lstrlenW",
        ],
    ),
    ("ole32", &["CoCreateFreeThreadedMarshaler"]),
    // Browser sign-in (gengfi-ytm): closing the sign-in window, default browser lookup.
    ("user32", &["EnumWindows", "GetWindowThreadProcessId", "IsWindowVisible", "PostMessageW", "GetWindowTextW"]),
    // Tray icon from the bundled .ico (gengfi-win::tray).
    ("user32", &["CreateIconFromResourceEx", "GetSystemMetrics"]),
    ("advapi32", &["RegCloseKey", "RegOpenKeyExW", "RegQueryValueExW"]),
    // SHQueryUserNotificationState: the Game companion's "any fullscreen app" probe.
    ("shell32", &["SHGetKnownFolderPath", "SHQueryUserNotificationState", "ShellExecuteW", "Shell_NotifyIconW"]),
    ("oleaut32", &["GetErrorInfo", "SetErrorInfo", "SysAllocStringLen", "SysFreeString", "SysStringLen"]),
];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if os != "windows" || env != "gnu" {
        return;
    }
    for (lib, names) in IMPORTS {
        println!("cargo:rustc-link-lib=dylib={lib}");
        for name in *names {
            println!("cargo:rustc-link-arg=-Wl,-u,__imp_{name}");
        }
    }
}
