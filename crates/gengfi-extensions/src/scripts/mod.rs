//! `scripts`: user automation in [Rhai](https://rhai.rs).
//!
//! Every `*.rhai` file in the scripts folder (default `<config>/scripts`) is
//! loaded on start and reloaded when it changes. A script defines any of these
//! handlers:
//!
//! | handler | called |
//! |---|---|
//! | `on_start()` | after the script is (re)loaded |
//! | `on_track_changed(track)` | new track (`track` is a map, or `()` when stopped) |
//! | `on_status_changed(status)` | `"playing"`, `"paused"`, `"stopped"`, `"buffering"`, `"loading"` |
//! | `on_volume_changed(volume, muted)` | volume 0-100 / mute changes |
//! | `on_game_state(game, running)` | a watched game started / stopped |
//! | `on_event(name, data)` | every event except `position` (data = event as a map) |
//! | `on_tick()` | every second (only if defined) |
//!
//! and calls `play()`, `pause()`, `toggle()`, `next()`, `previous()`,
//! `set_volume(n)`, `change_volume(d)`, `set_muted(b)`, `toggle_mute()`,
//! `seek(ms)`, `like()`, `toggle_like()`, `notify(msg)`, `log(msg)`,
//! `state()` and `now()`. Top-level `const` values are visible in every
//! function; handlers keep mutable state across calls in `this` (a map).
//!
//! ```toml
//! [extensions.scripts]
//! dir = 'D:\gengfi-scripts'   # default: <config>/scripts
//! max_operations = 200000     # per handler call
//! ```

mod api;
mod script;

use api::{Bridge, SharedBridge, build_engine, track_value};
use gengfi_model::{Event, GengfiError, Result};
use gengfi_plugin::{ExtHttpRequest, ExtHttpResponse, Extension, ExtensionContext, ExtensionManifest};
use parking_lot::Mutex;
use rhai::{Dynamic, Engine};
use script::{Script, Stamp};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Extension id.
pub const ID: &str = "scripts";
const TICK: Duration = Duration::from_secs(1);
/// Minimum delay between two scans of the scripts folder.
const RESCAN: Duration = Duration::from_secs(2);

/// `[extensions.scripts]` table.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ScriptsConfig {
    /// Scripts folder (default: `<config>/scripts`).
    pub dir: Option<PathBuf>,
    /// Reload scripts when files are added, changed or removed.
    pub watch: bool,
    /// Rhai operations allowed per handler call.
    pub max_operations: u64,
    /// Maximum function call depth.
    pub max_call_depth: usize,
    /// Maximum string length (bytes).
    pub max_string_size: usize,
    pub max_array_size: usize,
    pub max_map_size: usize,
    /// Player commands allowed per handler call.
    pub max_commands_per_call: u32,
    /// Consecutive failing calls before a script is disabled until it changes.
    pub max_errors: u32,
    /// Maximum number of scripts loaded.
    pub max_scripts: usize,
}

impl Default for ScriptsConfig {
    fn default() -> Self {
        Self {
            dir: None,
            watch: true,
            max_operations: 200_000,
            max_call_depth: 32,
            max_string_size: 64 * 1024,
            max_array_size: 10_000,
            max_map_size: 10_000,
            max_commands_per_call: 16,
            max_errors: 10,
            max_scripts: 64,
        }
    }
}

/// The `scripts` extension.
pub struct Scripts {
    config: ScriptsConfig,
    dir: PathBuf,
    bridge: SharedBridge,
    engine: Option<Engine>,
    scripts: Vec<Script>,
    last_scan: Option<Instant>,
}

impl Default for Scripts {
    fn default() -> Self {
        Self {
            config: ScriptsConfig::default(),
            dir: PathBuf::new(),
            bridge: Arc::new(Mutex::new(Bridge::default())),
            engine: None,
            scripts: Vec::new(),
            last_scan: None,
        }
    }
}

impl Scripts {
    /// Creates the extension (configured in `start`).
    pub fn new() -> Self {
        Self::default()
    }

    /// [`gengfi_plugin::ExtensionFactory`] for the built-in registry.
    pub fn factory() -> Box<dyn Extension> {
        Box::new(Self::new())
    }

    /// Scripts folder in use.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Names of the loaded scripts (including failed ones).
    pub fn script_names(&self) -> Vec<String> {
        self.scripts.iter().map(|s| s.name.clone()).collect()
    }

    /// `*.rhai` files of the folder, sorted, at most `max_scripts`.
    fn list_files(&self) -> Vec<PathBuf> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return Vec::new() };
        let mut files: Vec<PathBuf> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("rhai")))
            .collect();
        files.sort();
        if files.len() > self.config.max_scripts {
            tracing::warn!("scripts: only the first {} scripts are loaded", self.config.max_scripts);
            files.truncate(self.config.max_scripts);
        }
        files
    }

    /// Loads new/changed scripts and drops deleted ones.
    fn rescan(&mut self) {
        let Some(engine) = &self.engine else { return };
        let files = self.list_files();
        self.scripts.retain(|s| files.contains(&s.path));
        for path in files {
            let stamp = Stamp::of(&path);
            let existing = self.scripts.iter().position(|s| s.path == path);
            if let Some(i) = existing
                && self.scripts[i].stamp == stamp
            {
                continue;
            }
            let mut script = Script::load(engine, &self.bridge, &path, self.config.max_errors);
            script.call(engine, &self.bridge, "on_start", 0, ());
            match existing {
                Some(i) => self.scripts[i] = script,
                None => self.scripts.push(script),
            }
        }
        self.last_scan = Some(Instant::now());
    }

    fn call_all(&mut self, name: &str, arity: usize, args: impl rhai::FuncArgs + Clone) {
        let Some(engine) = &self.engine else { return };
        for script in &mut self.scripts {
            script.call(engine, &self.bridge, name, arity, args.clone());
        }
    }

    fn any_handler(&self, name: &str, arity: usize) -> bool {
        self.scripts.iter().any(|s| s.has_handler(name, arity))
    }
}

impl Extension for Scripts {
    fn manifest(&self) -> ExtensionManifest {
        ExtensionManifest::new(ID, "Rhai scripts", env!("CARGO_PKG_VERSION"))
            .description("Runs *.rhai automation scripts from the scripts folder")
            .author("Geng-fi")
    }

    fn start(&mut self, ctx: &ExtensionContext) -> Result<()> {
        self.config = ctx.config_as()?;
        if self.config.max_operations == 0 || self.config.max_call_depth == 0 {
            return Err(GengfiError::invalid("max_operations and max_call_depth must be positive"));
        }
        self.dir = self.config.dir.clone().unwrap_or_else(|| ctx.host().paths().scripts_dir());
        if let Err(e) = std::fs::create_dir_all(&self.dir) {
            tracing::warn!("scripts: cannot create {}: {e}", self.dir.display());
        }
        self.bridge.lock().attach(ctx.host().clone(), self.config.max_commands_per_call.max(1));
        self.engine = Some(build_engine(&self.config, &self.bridge));
        self.rescan();
        Ok(())
    }

    fn on_event(&mut self, ctx: &ExtensionContext, event: &Event) {
        match event {
            Event::TrackChanged { .. } => {
                let info = crate::info::NowInfo::from_event(&ctx.snapshot(), event);
                self.call_all("on_track_changed", 1, (track_value(&info),));
            }
            Event::StatusChanged { status } => {
                let status = crate::info::status_name(*status).to_owned();
                self.call_all("on_status_changed", 1, (status,));
            }
            Event::VolumeChanged { volume, muted } => {
                self.call_all("on_volume_changed", 2, (i64::from(*volume), *muted));
            }
            Event::GameState { game, running } => {
                self.call_all("on_game_state", 2, (game.clone(), *running));
            }
            _ => {}
        }
        if !matches!(event, Event::Position { .. }) && self.any_handler("on_event", 2) {
            let data = rhai::serde::to_dynamic(event).unwrap_or(Dynamic::UNIT);
            self.call_all("on_event", 2, (event.name().to_owned(), data));
        }
    }

    fn tick_interval(&self) -> Option<Duration> {
        if self.any_handler("on_tick", 0) { Some(TICK) } else { self.config.watch.then_some(RESCAN) }
    }

    fn on_tick(&mut self, _ctx: &ExtensionContext) {
        if self.config.watch && self.last_scan.is_none_or(|t| t.elapsed() >= RESCAN) {
            self.rescan();
        }
        self.call_all("on_tick", 0, ());
    }

    fn on_http(&mut self, _ctx: &ExtensionContext, req: &ExtHttpRequest) -> Option<ExtHttpResponse> {
        match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/status" | "/") => {
                let scripts: Vec<_> = self
                    .scripts
                    .iter()
                    .map(|s| {
                        serde_json::json!({
                            "name": s.name,
                            "path": s.path,
                            "disabled": s.is_disabled(),
                            "last_error": s.last_error,
                        })
                    })
                    .collect();
                Some(ExtHttpResponse::json(&serde_json::json!({ "dir": self.dir, "scripts": scripts })))
            }
            ("POST", "/reload") => {
                for s in &mut self.scripts {
                    s.stamp = None;
                }
                self.rescan();
                Some(ExtHttpResponse::no_content())
            }
            _ => None,
        }
    }

    fn stop(&mut self, _ctx: &ExtensionContext) {
        self.scripts.clear();
        self.engine = None;
    }
}

#[cfg(test)]
mod tests;
