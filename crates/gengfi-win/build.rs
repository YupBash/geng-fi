//! Link workaround for `x86_64-pc-windows-gnu` with LLVM-dlltool-generated
//! `raw-dylib` import libraries (same fix as `gengfi-daemon/build.rs`).
//!
//! The media controls use `windows-core` (WinRT activation), which embeds a
//! raw-dylib import library for kernel32 / ole32 / oleaut32, next to the ones of
//! `windows-sys` 0.61 and the regular MinGW libraries `std` uses. LLVM dlltool
//! names every import descriptor after the DLL only, so GNU ld keeps the first
//! one and appends the other libraries' thunks after its null terminator: the
//! loader never binds them and the test binaries crash with
//! `STATUS_ACCESS_VIOLATION` before `main`. Declaring these `__imp_*` symbols
//! undefined up front (`-u`) and linking the regular MinGW import libraries
//! first resolves them from unique descriptors. (Integration tests also declare
//! the libraries themselves, see `tests/overlay_render.rs`.)

/// `(import library, functions)` imported through `raw-dylib` by dependencies.
const IMPORTS: &[(&str, &[&str])] = &[
    (
        "kernel32",
        &[
            "CloseHandle",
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
            "GetUserPreferredUILanguages",
            "HeapAlloc",
            "HeapFree",
            "LoadLibraryExA",
            "LocalFree",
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
