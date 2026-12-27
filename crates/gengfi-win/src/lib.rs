//! # gengfi-win: Windows desktop integration
//!
//! * [`hotkey`]: global hotkeys (`RegisterHotKey`, no keyboard hooks),
//! * [`tray`]: notification-area icon with a context menu,
//! * [`overlay`]: an anti-cheat-safe, click-through, top-most mini player
//!   window owned by our own process (layered window + GDI/DIB painting),
//! * [`process`]: running process names (game detection) and memory stats,
//! * [`audio_meter`]: output level of other apps' audio sessions (voice-chat
//!   ducking), read through the public Core Audio API,
//! * [`dpapi`]: per-user secret encryption,
//! * [`random`]: secure random bytes for secrets (API token, game keys),
//! * [`links`]: `gengfi://` links,
//! * [`child`]: helper programs that never outlive the app,
//! * [`misc`]: single-instance mutex, user locale, console attach.
//!
//! Everything that touches Win32 is behind `cfg(windows)`; other platforms get
//! portable no-op or `Unsupported` stubs with the same API, so dependent crates
//! compile everywhere.
//!
//! None of these features inject into, read from, or hook other processes.

pub mod audio_meter;
pub mod child;
pub mod dpapi;
#[cfg(windows)]
mod ffi;
pub mod hotkey;
pub mod links;
pub mod mac_app;
pub mod media_controls;
pub mod misc;
pub mod overlay;
pub mod process;
pub mod random;
mod sync;
pub mod tray;
mod util;

pub use audio_meter::{SessionMeter, SessionPeak};
pub use hotkey::{Hotkey, HotkeyFailure, HotkeyService, Modifiers, parse_hotkey};
pub use media_controls::{MediaButton, MediaControls, MediaInfo, MediaStatus};
pub use misc::{
    ShowSignal, SingleInstance, attach_parent_console, open_url, user_locale, user_registry_string, user_ui_language,
    utc_offset_minutes,
};
pub use overlay::{
    Artwork, OverlayConfig, OverlayEvent, OverlayModel, OverlayPosition, OverlayService, render_overlay,
};
pub use process::{
    current_process_stats, fullscreen_app_running, is_fullscreen_state, process_stats, running_process_names,
};
pub use tray::{Tray, TrayAction};
