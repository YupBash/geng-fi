//! Link workaround for `x86_64-pc-windows-gnu` with LLVM-dlltool-generated
//! `raw-dylib` import libraries (same fix as `gengfi-daemon/build.rs`).
//!
//! `parking_lot_core` (via `gengfi-plugin`), `windows-sys` and `windows-core`
//! (the media controls of `gengfi-win`) each embed a raw-dylib import library
//! for kernel32 / ole32 / oleaut32. LLVM dlltool names every import descriptor
//! after the DLL only, so GNU ld keeps the first descriptor and appends the
//! other libraries' thunks after its null terminator: the loader never binds
//! them and the test binaries crash with `STATUS_ACCESS_VIOLATION` before
//! `main`. Resolving these `__imp_*` symbols from MinGW's regular import
//! libraries first (`-u` + an early `-l`) means no raw-dylib thunk is pulled in.

/// `(import library, functions)` imported through `raw-dylib` by dependencies.
const IMPORTS: &[(&str, &[&str])] = &[
    (
        "kernel32",
        &[
            "AttachConsole",
            "CloseHandle",
            "CreateMutexW",
            "CreateToolhelp32Snapshot",
            "EncodePointer",
            "FormatMessageW",
            "FreeLibrary",
            "GetConsoleScreenBufferInfo",
            "GetCurrentProcess",
            "GetCurrentProcessId",
            "GetCurrentThreadId",
            "GetLastError",
            "GetModuleHandleA",
            "GetModuleHandleW",
            "GetProcAddress",
            "GetProcessHeap",
            "GetStdHandle",
            "GetUserDefaultLocaleName",
            "GetUserPreferredUILanguages",
            "HeapAlloc",
            "HeapFree",
            "K32GetProcessMemoryInfo",
            "LoadLibraryExA",
            "LocalFree",
            "OpenProcess",
            "Process32FirstW",
            "Process32NextW",
            "SetConsoleTextAttribute",
            "SetLastError",
            "Sleep",
            "TlsGetValue",
            "TlsSetValue",
            "lstrlenW",
        ],
    ),
    ("ole32", &["CoCreateFreeThreadedMarshaler", "CoTaskMemFree"]),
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
