//! `geng-fi-service`: the Geng-fi daemon on its own (see the library).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// The import libraries of `link_imports.rs`, linked right after this
// target's own objects (a build script's `rustc-link-lib` only reaches the
// library target of this package, which comes too late in the link order).
#[cfg(all(windows, target_env = "gnu"))]
#[link(name = "kernel32")]
#[link(name = "ole32")]
#[link(name = "user32")]
#[link(name = "advapi32")]
#[link(name = "shell32")]
#[link(name = "oleaut32")]
unsafe extern "system" {}

fn main() -> std::process::ExitCode {
    gengfi_daemon::run_main()
}
