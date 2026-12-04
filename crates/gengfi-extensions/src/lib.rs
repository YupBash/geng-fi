//! # gengfi-extensions — built-in extensions
//!
//! * [`now_playing`] (`now-playing`): `now_playing.txt` / `.json` / `cover.jpg`
//!   for OBS text and image sources,
//! * [`hooks`] (`hooks`): runs configured programs on player events,
//! * [`scripts`] (`scripts`): sandboxed Rhai automation scripts,
//! * [`discord`] (`discord`): Discord Rich Presence through the local Discord app,
//! * [`usage_ping`] (`usage-ping`): anonymous count of the copies in use.
//!
//! Each implements [`gengfi_plugin::Extension`]; the daemon registers them via
//! [`builtin_extensions`] and configures them from `[extensions.<id>]`.

pub mod discord;
pub mod hooks;
pub mod info;
pub mod now_playing;
pub mod offline;
pub mod scripts;
pub mod usage_ping;

pub use discord::Discord;
pub use hooks::Hooks;
pub use now_playing::NowPlaying;
pub use offline::Offline;
pub use scripts::Scripts;
pub use usage_ping::UsagePing;

use gengfi_plugin::ExtensionFactory;

/// `(id, factory)` of every built-in extension of this crate.
pub fn builtin_extensions() -> Vec<(&'static str, ExtensionFactory)> {
    vec![
        (now_playing::ID, NowPlaying::factory),
        (hooks::ID, Hooks::factory),
        (scripts::ID, Scripts::factory),
        (discord::ID, Discord::factory),
        (offline::ID, Offline::factory),
        (usage_ping::ID, UsagePing::factory),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_ids_match_manifests() {
        let list = builtin_extensions();
        assert_eq!(list.len(), 6);
        for (id, factory) in list {
            assert_eq!(factory().manifest().id, id);
        }
    }
}
