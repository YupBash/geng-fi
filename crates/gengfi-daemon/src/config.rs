//! Daemon configuration (`config.toml`).
//!
//! The file is optional: a missing file, a missing section or a missing key all
//! fall back to defaults. Problems never abort start-up: a syntax error, a
//! section with a wrong type or an unknown key produce a warning (logged by the
//! caller) and the affected part keeps its default value.

use gengfi_api::ApiConfig;
use gengfi_audio::AudioConfig;
use gengfi_core::EngineConfig;
use gengfi_model::Command;
use gengfi_win::OverlayConfig;
use gengfi_ytm::YtmConfig;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::collections::BTreeMap;
use std::path::Path;

/// Extensions enabled when the config does not say otherwise.
/// `discord` only talks to the local Discord app (switch it off in the GUI);
/// `offline` downloads nothing until a playlist is pinned; `usage-ping` sends a
/// random id to the stats server built into release builds (switch it off in the GUI);
/// `scrobble` sends nothing until an account is connected.
pub const DEFAULT_EXTENSIONS: &[&str] =
    &["game-companion", "now-playing", "scripts", "discord", "offline", "usage-ping", "scrobble"];

/// Former extension ids still accepted in `extensions.enabled` and as
/// `[extensions.<old id>]` tables: `(old id, current id)`.
pub const EXTENSION_ALIASES: &[(&str, &str)] = &[(gengfi_deadlock::LEGACY_ID, gengfi_deadlock::ID)];

/// The current id for `id` (resolves [`EXTENSION_ALIASES`]).
pub fn canonical_extension_id(id: &str) -> &str {
    EXTENSION_ALIASES.iter().find(|(old, _)| *old == id).map_or(id, |(_, new)| new)
}

/// Default hotkey bindings (`action name` -> key combo).
pub const DEFAULT_BINDINGS: &[(&str, &str)] = &[
    ("toggle_play", "MediaPlayPause"),
    ("next", "MediaNextTrack"),
    ("previous", "MediaPrevTrack"),
    ("volume_up", "Ctrl+Shift+Alt+Up"),
    ("volume_down", "Ctrl+Shift+Alt+Down"),
    ("toggle_like", "Ctrl+Shift+Alt+L"),
    ("overlay_toggle", "Ctrl+Shift+Alt+O"),
    ("overlay_interactive", "Ctrl+Shift+Alt+I"),
];

/// The whole daemon configuration.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub audio: AudioConfig,
    pub youtube: YtmConfig,
    pub playback: EngineConfig,
    pub api: ApiConfig,
    pub hotkeys: HotkeysConfig,
    pub overlay: OverlayConfig,
    pub tray: TrayConfig,
    pub extensions: ExtensionsConfig,
}

/// `[hotkeys]`: global hotkeys (`RegisterHotKey`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HotkeysConfig {
    pub enabled: bool,
    /// `action name` (see [`Command::ACTION_NAMES`]) -> combo. An empty combo
    /// disables that binding.
    pub bindings: BTreeMap<String, String>,
}

impl Default for HotkeysConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            bindings: DEFAULT_BINDINGS.iter().map(|(a, c)| ((*a).to_owned(), (*c).to_owned())).collect(),
        }
    }
}

impl HotkeysConfig {
    /// Active `(action, combo)` pairs (empty combos removed).
    pub fn active_bindings(&self) -> Vec<(String, String)> {
        self.bindings
            .iter()
            .filter(|(_, combo)| !combo.trim().is_empty())
            .map(|(a, c)| (a.clone(), c.clone()))
            .collect()
    }
}

/// `[tray]`: notification-area icon and Windows media controls.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TrayConfig {
    pub enabled: bool,
    /// Windows media controls (media flyout, lock screen, Game Bar). While they
    /// run, the bare media keys go through Windows instead of global hotkeys.
    pub media_controls: bool,
}

impl Default for TrayConfig {
    fn default() -> Self {
        Self { enabled: true, media_controls: true }
    }
}

/// `[extensions]`: which extensions run, plus one free-form table per extension.
#[derive(Clone, Debug, PartialEq)]
pub struct ExtensionsConfig {
    pub enabled: Vec<String>,
    /// `[extensions.<id>]` tables converted to JSON (passed to the extension).
    pub settings: BTreeMap<String, serde_json::Value>,
}

impl Default for ExtensionsConfig {
    fn default() -> Self {
        Self { enabled: DEFAULT_EXTENSIONS.iter().map(|s| (*s).to_owned()).collect(), settings: BTreeMap::new() }
    }
}

impl ExtensionsConfig {
    pub fn is_enabled(&self, id: &str) -> bool {
        self.enabled.iter().any(|e| e == id)
    }

    /// Config table of `id`, `Null` when absent.
    pub fn settings_for(&self, id: &str) -> serde_json::Value {
        self.settings.get(id).cloned().unwrap_or(serde_json::Value::Null)
    }
}

/// Result of [`load`]: the effective config and every problem found.
#[derive(Debug, Default)]
pub struct Loaded {
    pub config: Config,
    pub warnings: Vec<String>,
    /// `false` when the file does not exist.
    pub file_exists: bool,
}

/// Loads `path`. Never fails: problems are reported in [`Loaded::warnings`].
pub fn load(path: &Path) -> Loaded {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let (config, warnings) = parse(&text);
            Loaded { config, warnings, file_exists: true }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Loaded::default(),
        Err(e) => Loaded {
            config: Config::default(),
            warnings: vec![format!("cannot read {}: {e}; using defaults", path.display())],
            file_exists: true,
        },
    }
}

/// Parses TOML text into a config, collecting warnings.
pub fn parse(text: &str) -> (Config, Vec<String>) {
    let mut warnings = Vec::new();
    let mut root = match toml::from_str::<toml::Table>(text) {
        Ok(t) => t,
        Err(e) => {
            warnings.push(format!("config.toml is not valid TOML ({}); using defaults", e.message()));
            return (Config::default(), warnings);
        }
    };
    let mut cfg = Config {
        audio: section(&mut root, "audio", &["device", "cache_dir"], &mut warnings),
        youtube: section(&mut root, "youtube", &["proxy", "ytdlp_path"], &mut warnings),
        playback: section(&mut root, "playback", &[], &mut warnings),
        api: section(&mut root, "api", &[], &mut warnings),
        overlay: section(&mut root, "overlay", &["auto_hide_secs"], &mut warnings),
        ..Config::default()
    };
    if let Some(v) = root.remove("hotkeys") {
        cfg.hotkeys = parse_hotkeys(v, &mut warnings);
    }
    if let Some(v) = root.remove("tray") {
        cfg.tray = parse_tray(v, &mut warnings);
    }
    if let Some(v) = root.remove("extensions") {
        cfg.extensions = parse_extensions(v, &mut warnings);
    }
    for key in root.keys() {
        warnings.push(format!("unknown config section or key `{key}` (ignored)"));
    }
    (cfg, warnings)
}

/// Deserializes one standard section, warning about unknown keys and falling
/// back to the default on type errors.
fn section<T>(root: &mut toml::Table, name: &str, optional_keys: &[&str], warnings: &mut Vec<String>) -> T
where
    T: DeserializeOwned + Serialize + Default,
{
    let Some(value) = root.remove(name) else { return T::default() };
    let toml::Value::Table(table) = value else {
        warnings.push(format!("[{name}] must be a table; using defaults"));
        return T::default();
    };
    if let Ok(toml::Value::Table(known)) = toml::Value::try_from(T::default()) {
        for key in table.keys() {
            if !known.contains_key(key) && !optional_keys.contains(&key.as_str()) {
                warnings.push(format!("unknown key `{name}.{key}` (ignored)"));
            }
        }
    }
    match toml::Value::Table(table).try_into::<T>() {
        Ok(v) => v,
        Err(e) => {
            warnings.push(format!("invalid [{name}] section ({}); using defaults for it", e.message().trim()));
            T::default()
        }
    }
}

fn parse_hotkeys(value: toml::Value, warnings: &mut Vec<String>) -> HotkeysConfig {
    let mut cfg = HotkeysConfig::default();
    let toml::Value::Table(table) = value else {
        warnings.push("[hotkeys] must be a table; using defaults".into());
        return cfg;
    };
    for (key, v) in table {
        match (key.as_str(), v) {
            ("enabled", toml::Value::Boolean(b)) => cfg.enabled = b,
            ("bindings", toml::Value::Table(bindings)) => {
                for (action, combo) in bindings {
                    if Command::from_action_name(&action).is_none() {
                        warnings.push(format!(
                            "unknown hotkey action `{action}` (valid: {})",
                            Command::ACTION_NAMES.join(", ")
                        ));
                        continue;
                    }
                    match combo {
                        toml::Value::String(s) => {
                            cfg.bindings.insert(action, s);
                        }
                        _ => warnings.push(format!("hotkeys.bindings.{action} must be a string")),
                    }
                }
            }
            (other, _) => warnings.push(format!("unknown or invalid key `hotkeys.{other}` (ignored)")),
        }
    }
    cfg
}

fn parse_tray(value: toml::Value, warnings: &mut Vec<String>) -> TrayConfig {
    let mut cfg = TrayConfig::default();
    let toml::Value::Table(table) = value else {
        warnings.push("[tray] must be a table; using defaults".into());
        return cfg;
    };
    for (key, v) in table {
        match (key.as_str(), v) {
            ("enabled", toml::Value::Boolean(b)) => cfg.enabled = b,
            ("media_controls", toml::Value::Boolean(b)) => cfg.media_controls = b,
            (other, _) => warnings.push(format!("unknown or invalid key `tray.{other}` (ignored)")),
        }
    }
    cfg
}

fn parse_extensions(value: toml::Value, warnings: &mut Vec<String>) -> ExtensionsConfig {
    let mut cfg = ExtensionsConfig::default();
    let toml::Value::Table(table) = value else {
        warnings.push("[extensions] must be a table; using defaults".into());
        return cfg;
    };
    // Current ids whose settings came from a legacy table (a current-id table replaces them).
    let mut legacy: Vec<String> = Vec::new();
    for (key, v) in table {
        match (key.as_str(), v) {
            ("enabled", toml::Value::Array(items)) => {
                cfg.enabled = items
                    .into_iter()
                    .filter_map(|item| match item {
                        toml::Value::String(s) => Some(canonical_extension_id(&s).to_owned()),
                        other => {
                            warnings.push(format!("extensions.enabled: ignoring non-string entry {other}"));
                            None
                        }
                    })
                    .collect();
            }
            ("enabled", _) => warnings.push("extensions.enabled must be an array of strings".into()),
            (id, toml::Value::Table(t)) => match serde_json::to_value(&t) {
                Ok(json) => {
                    let canonical = canonical_extension_id(id);
                    if canonical == id {
                        // A current-id table always wins over its legacy alias.
                        if legacy.contains(&canonical.to_owned()) {
                            warnings.push(format!(
                                "[extensions.{canonical}] replaces the older table with the same settings"
                            ));
                        }
                        cfg.settings.insert(canonical.to_owned(), json);
                    } else if cfg.settings.contains_key(canonical) {
                        warnings.push(format!("[extensions.{id}] is ignored: [extensions.{canonical}] replaces it"));
                    } else {
                        cfg.settings.insert(canonical.to_owned(), json);
                        legacy.push(canonical.to_owned());
                    }
                }
                Err(e) => warnings.push(format!("[extensions.{id}] cannot be converted: {e}")),
            },
            (other, _) => warnings.push(format!("unknown key `extensions.{other}` (expected a table)")),
        }
    }
    cfg
}

// ---------------------------------------------------------------------------
// Default file
// ---------------------------------------------------------------------------

/// Serialized shape of the default file (only used for rendering).
#[derive(Serialize)]
struct DefaultFile<'a> {
    audio: &'a AudioConfig,
    youtube: &'a YtmConfig,
    playback: &'a EngineConfig,
    api: &'a ApiConfig,
    hotkeys: &'a HotkeysConfig,
    overlay: &'a OverlayConfig,
    tray: &'a TrayConfig,
    extensions: DefaultExtensions,
}

#[derive(Serialize)]
struct DefaultExtensions {
    enabled: Vec<String>,
    #[serde(rename = "game-companion")]
    game_companion: gengfi_deadlock::CompanionConfig,
}

/// Section descriptions.
const SECTION_DOCS: &[(&str, &str)] = &[
    ("audio", "Audio output and streaming buffers."),
    ("youtube", "YouTube Music backend (InnerTube)."),
    ("youtube.stream_clients", "InnerTube player clients tried in order to resolve audio streams."),
    ("playback", "Player engine behaviour."),
    ("api", "Local HTTP API used by the GUI, geng-fi-cli, the web overlay and extensions."),
    ("hotkeys", "Global hotkeys. Set a binding to \"\" to disable it."),
    (
        "hotkeys.bindings",
        "action = \"combo\". Actions: toggle_play, play, pause, stop, next, previous, seek_forward, seek_backward,\n\
         volume_up, volume_down, toggle_mute, toggle_shuffle, cycle_repeat, toggle_like, overlay_toggle,\n\
         overlay_show, overlay_hide, overlay_interactive, show_window, shutdown.",
    ),
    ("overlay", "In-game overlay: a click-through, top-most mini player window owned by Geng-fi."),
    ("overlay.position", "anchor = top_left | top_right | bottom_left | bottom_right | custom (with x, y)."),
    ("tray", "Notification-area icon and Windows media controls."),
    (
        "extensions",
        "Built-in extensions: game-companion (formerly deadlock), now-playing, hooks, scripts, discord, offline. Per-extension settings go in [extensions.<id>].",
    ),
    (
        "extensions.game-companion",
        "Game companion: game mode while a known game (or any fullscreen app) runs. Settings saved from the GUI\n\
         (Extensions page) are stored in <data>/extensions/game-companion/config.json and override this table.",
    ),
    (
        "extensions.game-companion.on_start",
        "When a game starts: duck_percent lowers the volume, volume sets it outright.",
    ),
    ("extensions.game-companion.on_stop", "When the game stops."),
    (
        "extensions.game-companion.match_volume",
        "CS2 / Dota 2 match-aware volume (Valve Game State Integration). Set the games up in the GUI:\n\
         Extensions → Game companion → Match-aware volume.",
    ),
];

/// Key descriptions (`section`, `key`, text).
const KEY_DOCS: &[(&str, &str, &str)] = &[
    ("audio", "output", "\"auto\" = system device, \"null\" = no device (headless)."),
    ("audio", "buffer_ms", "Decoded audio buffered ahead of the device (50..5000)."),
    ("audio", "chunk_kib", "Size of each HTTP range request, KiB."),
    ("audio", "cache_max_mb", "Persistent audio cache budget in MiB (0 disables it)."),
    ("audio", "close_device_after_idle_secs", "Release the output device after this many idle seconds."),
    ("audio", "resampler", "\"fast\" or \"high\"."),
    ("youtube", "language", "Interface language (hl); \"auto\" = OS locale."),
    ("youtube", "region", "Content region (gl); \"auto\" = detected."),
    ("youtube", "request_timeout_secs", "Timeout of one HTTP call."),
    ("youtube", "max_requests_per_second", "Rate limit for requests sent to YouTube."),
    ("youtube", "use_ytdlp", "yt-dlp fallback resolver: \"auto\" (when found), \"always\", \"never\"."),
    ("youtube", "ytdlp_cookies", "Pass the signed-in cookies to yt-dlp (age-restricted videos)."),
    ("youtube", "report_history", "Report plays to the account history."),
    ("youtube", "cache_ttl_secs", "Lifetime of cached catalog responses (0 disables the cache)."),
    ("youtube", "cache_max_entries", "Maximum number of cached catalog responses."),
    ("playback", "default_volume", "Volume (0..100) when no session is restored."),
    ("playback", "normalize", "Attenuate loud tracks using YouTube loudness metadata."),
    ("playback", "autoplay", "Append radio recommendations when the queue runs out."),
    ("playback", "prefetch_secs", "Preload the next track this many seconds before the end."),
    ("playback", "report_history", "Report plays to the account history (see also youtube.report_history)."),
    ("playback", "history_after_secs", "Seconds of playback after which a play is reported."),
    ("playback", "restore_session", "Restore the previous queue (paused) at start-up."),
    ("playback", "max_queue_len", "Upper bound on queue entries."),
    ("api", "enabled", "Disable only if nothing needs remote control (the GUI and geng-fi-cli use it)."),
    ("api", "bind", "Loopback address to bind."),
    ("api", "port", "TCP port (0 = random). A busy port falls back to a random one."),
    ("api", "allow_lan", "Accept connections from the local network (the token is still required)."),
    ("api", "max_body_kib", "Maximum request body size."),
    ("overlay", "monitor", "0 = primary monitor, then the others in system order."),
    ("overlay", "margin", "Distance from the monitor edges (logical px)."),
    ("overlay", "scale", "Extra scale on top of the monitor DPI scale (0.5..3)."),
    ("overlay", "opacity", "Window opacity (0.1..1)."),
    ("overlay", "respect_taskbar", "Keep clear of the taskbar."),
    ("overlay", "accent", "Accent color #rrggbb."),
    ("overlay", "topmost_interval_ms", "How often the top-most state is re-asserted."),
    ("overlay", "lyrics", "Show the current line of synced lyrics in place of the artists."),
    ("tray", "enabled", "Show the notification-area icon."),
    (
        "tray",
        "media_controls",
        "Show Geng-fi in the Windows media flyout, on the lock screen and in the Game Bar Media widget (Win+G).\n\
         The media keys then go through Windows, which sends them to the player it considers current;\n\
         set to false to have Geng-fi grab them as global hotkeys instead.",
    ),
    ("extensions", "enabled", "Extensions to run."),
    (
        "extensions.game-companion",
        "detect_known_games",
        "Watch the built-in list of known games (Deadlock, CS2, Dota 2, Valorant, LoL, Fortnite, Apex, ...).",
    ),
    (
        "extensions.game-companion",
        "disabled_presets",
        "Known games to ignore, by id (deadlock, cs2, dota2, valorant, league, fortnite, apex, overwatch, ...).",
    ),
    ("extensions.game-companion", "games", "Your own games: [{ name = \"My game\", processes = [\"mygame.exe\"] }]."),
    (
        "extensions.game-companion",
        "detect_fullscreen",
        "Treat any fullscreen app as a game (\"Fullscreen app\"); uses the shell's notification state only.",
    ),
    ("extensions.game-companion", "poll_secs", "Process list poll period (read-only, no game process is ever opened)."),
    ("extensions.game-companion.match_volume", "enabled", "Follow the game state once a game is set up."),
    (
        "extensions.game-companion.match_volume",
        "duck_percent",
        "How much lower the music plays during a live round / while your hero is alive (0..90).",
    ),
];

const EXTRA_EXAMPLES: &str = "\
# Write now_playing.txt / now_playing.json / cover.jpg for OBS text and image sources.
# [extensions.now-playing]
# folder = \"C:/obs/gengfi\"            # default: <data>/extensions/now-playing
# template = \"{artist} - {title}\"
# idle_text = \"\"
# json = true
# cover = true
# cover_size = 512

# Discord status (\"Listening to Geng-fi\"), through the Discord app on this PC. On by
# default with Geng-fi's own Discord application (GUI → Extensions → Discord status).
# [extensions.discord]
# enabled = true
# client_id = \"\"              # your own application id, to show another name
# show_when_paused = false
# show_cover = true
# show_button = true

# Playlists kept for offline listening (pin them in the GUI: playlist page → Keep offline).
# [extensions.offline]
# max_gb = 10               # space the downloads may take

# Sandboxed Rhai automation scripts (default folder: <config>/scripts).
# [extensions.scripts]
# watch = true
# max_operations = 200000

# Run programs on player events (enable with extensions.enabled = [..., \"hooks\"]).
# [[extensions.hooks.hooks]]
# event = \"track_changed\"
# command = \"C:/tools/notify.exe\"
# args = [\"{title}\"]
";

/// The commented default `config.toml` (every value commented out, so the
/// file behaves exactly like the built-in defaults).
pub fn default_config_text() -> String {
    let defaults = Config::default();
    let file = DefaultFile {
        audio: &defaults.audio,
        youtube: &defaults.youtube,
        playback: &defaults.playback,
        api: &defaults.api,
        hotkeys: &defaults.hotkeys,
        overlay: &defaults.overlay,
        tray: &defaults.tray,
        extensions: DefaultExtensions {
            enabled: defaults.extensions.enabled.clone(),
            game_companion: gengfi_deadlock::CompanionConfig::default(),
        },
    };
    let body = toml::to_string(&file).unwrap_or_else(|e| format!("# (cannot render defaults: {e})\n"));
    let mut out = String::with_capacity(body.len() * 2);
    out.push_str(
        "# Geng-fi daemon configuration (geng-fi-service).\n\
         #\n\
         # Every setting below is commented out and shows its default value.\n\
         # Uncomment and edit a line to change it; missing keys keep their defaults.\n\
         # Unknown keys are reported in the log and ignored. Restart geng-fi-service to apply.\n",
    );
    let mut current = String::new();
    let mut documented: Vec<String> = Vec::new();
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            push_optional_hints(&mut out, &current);
            current = trimmed.trim_matches(|c| c == '[' || c == ']').to_owned();
            out.push('\n');
            if documented.contains(&current) {
                // Repeated array-of-tables header: documented once.
            } else if let Some((_, doc)) = SECTION_DOCS.iter().find(|(s, _)| *s == current) {
                documented.push(current.clone());
                for d in doc.lines() {
                    out.push_str("## ");
                    out.push_str(d.trim_start());
                    out.push('\n');
                }
            }
        } else if let Some((key, _)) = trimmed.split_once(" = ")
            && let Some((_, _, doc)) = KEY_DOCS.iter().find(|(s, k, _)| *s == current && *k == key)
        {
            for d in doc.lines() {
                out.push_str("## ");
                out.push_str(d.trim_start());
                out.push('\n');
            }
        }
        if trimmed.is_empty() {
            continue;
        }
        out.push_str("# ");
        out.push_str(line);
        out.push('\n');
    }
    push_optional_hints(&mut out, &current);
    out.push('\n');
    out.push_str(EXTRA_EXAMPLES);
    out
}

/// Optional keys (no default value) shown as examples: `(section, doc, line)`.
const OPTIONAL_HINTS: &[(&str, &str, &str)] = &[
    ("audio", "Output device name substring (default: the system default device).", "device = \"Speakers\""),
    ("audio", "Persistent audio cache folder (default: <cache>/audio).", "cache_dir = \"D:/GengfiCache/audio\""),
    ("youtube", "HTTP(S) or SOCKS proxy for YouTube requests.", "proxy = \"http://127.0.0.1:8080\""),
    ("youtube", "Explicit yt-dlp executable (default: searched on PATH).", "ytdlp_path = \"C:/tools/yt-dlp.exe\""),
    ("overlay", "Hide the overlay this many seconds after a track change.", "auto_hide_secs = 8"),
];

fn push_optional_hints(out: &mut String, section: &str) {
    for (_, doc, line) in OPTIONAL_HINTS.iter().filter(|(s, _, _)| *s == section) {
        out.push_str("## ");
        out.push_str(doc);
        out.push_str("\n# ");
        out.push_str(line);
        out.push('\n');
    }
}

/// Writes the default file to `path` when it does not exist yet (best effort).
pub fn write_default_if_absent(path: &Path) -> std::io::Result<bool> {
    if path.exists() {
        return Ok(false);
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    gengfi_model::paths::write_atomic(path, default_config_text().as_bytes())
        .map_err(|e| std::io::Error::other(e.message))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_commented_default_parse_to_defaults() {
        let (cfg, warnings) = parse("");
        assert_eq!(cfg, Config::default());
        assert!(warnings.is_empty());
        let text = default_config_text();
        let (cfg, warnings) = parse(&text);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(cfg, Config::default());
        assert!(text.contains("# [audio]") && text.contains("# [extensions.game-companion]"));
        assert!(text.contains("toggle_play = \"MediaPlayPause\""));
    }

    #[test]
    fn uncommented_default_roundtrips() {
        // Removing the comment markers yields the same effective config.
        let full = default_config_text();
        let generated = full.strip_suffix(EXTRA_EXAMPLES).unwrap_or(&full);
        let text: String = generated
            .lines()
            .filter(|l| l.starts_with("# ") && !l.starts_with("## "))
            .map(|l| &l[2..])
            .filter(|l| l.starts_with('[') || l.contains(" = "))
            .filter(|l| !l.contains("#"))
            .filter(|l| !OPTIONAL_HINTS.iter().any(|(_, _, hint)| hint == l))
            .collect::<Vec<_>>()
            .join("\n");
        let (cfg, warnings) = parse(&text);
        assert!(warnings.is_empty(), "{warnings:?}\n{text}");
        assert_eq!(cfg.audio, AudioConfig::default());
        assert_eq!(cfg.youtube, YtmConfig::default());
        assert_eq!(cfg.hotkeys, HotkeysConfig::default());
        assert_eq!(cfg.extensions.enabled, ExtensionsConfig::default().enabled);
        assert!(cfg.extensions.settings.contains_key("game-companion"));
    }

    #[test]
    fn partial_values_and_unknown_keys() {
        let (cfg, warnings) = parse(
            r#"
            bogus = 1
            [audio]
            buffer_ms = 250
            device = "Speakers"
            what = true
            [api]
            port = 0
            [hotkeys]
            enabled = false
            [hotkeys.bindings]
            next = "Ctrl+Alt+N"
            previous = ""
            nonsense = "F1"
            [tray]
            enabled = false
            media_controls = false
            [extensions]
            enabled = ["now-playing"]
            [extensions.now-playing]
            template = "{title}"
            "#,
        );
        assert_eq!(cfg.audio.buffer_ms, 250);
        assert_eq!(cfg.audio.device.as_deref(), Some("Speakers"));
        assert_eq!(cfg.api.port, 0);
        assert!(!cfg.hotkeys.enabled);
        assert_eq!(cfg.hotkeys.bindings["next"], "Ctrl+Alt+N");
        assert_eq!(cfg.hotkeys.bindings["toggle_play"], "MediaPlayPause");
        assert!(!cfg.hotkeys.active_bindings().iter().any(|(a, _)| a == "previous"));
        assert!(!cfg.tray.enabled && !cfg.tray.media_controls);
        assert!(cfg.extensions.is_enabled("now-playing") && !cfg.extensions.is_enabled("game-companion"));
        assert_eq!(cfg.extensions.settings_for("now-playing")["template"], "{title}");
        assert!(cfg.extensions.settings_for("game-companion").is_null());
        let joined = warnings.join("\n");
        assert!(joined.contains("bogus"), "{joined}");
        assert!(joined.contains("audio.what"), "{joined}");
        assert!(joined.contains("nonsense"), "{joined}");
        assert!(!joined.contains("audio.device"), "{joined}");
        assert_eq!(warnings.len(), 3, "{joined}");
    }

    #[test]
    fn invalid_input_never_fails() {
        let (cfg, warnings) = parse("this is not toml = = =");
        assert_eq!(cfg, Config::default());
        assert_eq!(warnings.len(), 1);
        let (cfg, warnings) = parse("[audio]\nbuffer_ms = \"big\"\n[playback]\ndefault_volume = 20\naudio = 3");
        assert_eq!(cfg.audio, AudioConfig::default());
        assert_eq!(cfg.playback.default_volume, 20);
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        let (_, warnings) = parse("audio = 5");
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn legacy_deadlock_config_is_accepted() {
        let (cfg, warnings) = parse(
            r#"
            [extensions]
            enabled = ["deadlock", "now-playing"]
            [extensions.deadlock]
            poll_secs = 5
            [[extensions.deadlock.games]]
            name = "Roblox"
            processes = ["RobloxPlayerBeta"]
            "#,
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(cfg.extensions.is_enabled("game-companion"));
        assert!(!cfg.extensions.is_enabled("deadlock"));
        let table = cfg.extensions.settings_for("game-companion");
        assert_eq!(table["poll_secs"], 5);
        let parsed: gengfi_deadlock::CompanionConfig = serde_json::from_value(table).expect("old table still parses");
        assert_eq!(parsed.games[0].name, "Roblox");
        assert!(parsed.detect_known_games);

        // Both tables: the new one wins (whatever the order), with a warning.
        for text in [
            "[extensions.deadlock]\npoll_secs = 5\n[extensions.game-companion]\npoll_secs = 9\n",
            "[extensions.game-companion]\npoll_secs = 9\n[extensions.deadlock]\npoll_secs = 5\n",
        ] {
            let (cfg, warnings) = parse(text);
            assert_eq!(cfg.extensions.settings_for("game-companion")["poll_secs"], 9, "{text}");
            assert_eq!(warnings.len(), 1, "{warnings:?}");
        }
        assert_eq!(canonical_extension_id("deadlock"), "game-companion");
        assert_eq!(canonical_extension_id("now-playing"), "now-playing");
    }

    #[test]
    fn default_bindings_use_valid_action_names() {
        for (action, _) in DEFAULT_BINDINGS {
            assert!(Command::ACTION_NAMES.contains(action), "{action}");
        }
    }
}
