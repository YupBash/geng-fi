//! `hooks`: runs user-configured programs when player events happen.
//!
//! ```toml
//! [extensions.hooks]
//! max_concurrent = 4
//!
//! [[extensions.hooks.hooks]]
//! event = "track_changed"            # an event name, a comma list, or "*"
//! command = 'C:\Tools\notify.exe'
//! args = ["{artist}", "{title}"]     # same placeholders as now-playing
//! timeout_secs = 10                  # killed after this
//! min_interval_ms = 1000             # rate limit (the latest event is replayed later)
//! ```
//!
//! Programs run directly (no shell: use `command = "cmd"`, `args = ["/C", ...]`
//! for shell syntax). Anyone can name a YouTube video, so when the program is
//! a shell or a script interpreter (cmd, PowerShell, bash, Python, Node...),
//! the characters they treat as syntax (`& | < > ^ % ! " ' $ ; ( )`...) are
//! replaced by spaces in the song metadata put into `args`: a title such as
//! `x & del ...` can't run anything. They run without a console window, with stdin/stdout/stderr
//! detached and these environment variables: `GENGFI_EVENT`, `GENGFI_TITLE`,
//! `GENGFI_ARTIST`, `GENGFI_ALBUM`, `GENGFI_VIDEO_ID`, `GENGFI_URL`,
//! `GENGFI_STATUS`, `GENGFI_VOLUME`, `GENGFI_MUTED`, `GENGFI_POSITION_MS`,
//! `GENGFI_DURATION_MS`, `GENGFI_GAME` / `GENGFI_GAME_RUNNING` (game events)
//! and `GENGFI_PAYLOAD` (the event as JSON, truncated to 8 KiB).
//!
//! `GET /api/v1/ext/hooks/status` returns counters.

mod runner;

use crate::info::NowInfo;
use gengfi_model::{Event, GengfiError, Result};
use gengfi_plugin::{ExtHttpRequest, ExtHttpResponse, Extension, ExtensionContext, ExtensionManifest};
use runner::{Invocation, Runner, SpawnError};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Extension id.
pub const ID: &str = "hooks";
const MAX_HOOKS: usize = 64;
const MAX_PAYLOAD_BYTES: usize = 8 * 1024;
const TICK: Duration = Duration::from_secs(1);

/// `[extensions.hooks]` table.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct HooksConfig {
    pub hooks: Vec<HookDef>,
    /// Maximum number of hook processes alive at once (extra runs are dropped).
    pub max_concurrent: usize,
}

impl Default for HooksConfig {
    fn default() -> Self {
        Self { hooks: Vec::new(), max_concurrent: 4 }
    }
}

/// One `[[extensions.hooks.hooks]]` entry.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct HookDef {
    /// Event name (`track_changed`, `status_changed`, `volume_changed`,
    /// `game_state`, ...), several separated by commas, or `*` for every event
    /// except `position` and `snapshot`.
    pub event: String,
    /// Program to run (absolute path or a name found on `PATH`).
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub working_dir: Option<PathBuf>,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
    #[serde(default = "default_interval")]
    pub min_interval_ms: u64,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_timeout() -> u64 {
    10
}
fn default_interval() -> u64 {
    1000
}
fn default_true() -> bool {
    true
}

impl HookDef {
    fn matches(&self, event: &Event) -> bool {
        let name = event.name();
        self.event
            .split(',')
            .map(str::trim)
            .any(|e| e == name || (e == "*" && !matches!(name, "position" | "snapshot")))
    }

    fn validate(&self, index: usize) -> Result<()> {
        if self.command.trim().is_empty() {
            return Err(GengfiError::invalid(format!("hooks[{index}]: `command` is empty")));
        }
        for e in self.event.split(',').map(str::trim) {
            if e != "*" && !Event::NAMES.contains(&e) {
                return Err(GengfiError::invalid(format!(
                    "hooks[{index}]: unknown event `{e}` (expected one of {} or *)",
                    Event::NAMES.join(", ")
                )));
            }
        }
        Ok(())
    }
}

/// Counters exposed by `GET /status`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct HookStats {
    pub spawned: u64,
    /// Runs postponed by the rate limit (only the latest one is kept).
    pub deferred: u64,
    /// Runs dropped because `max_concurrent` processes were alive.
    pub dropped_busy: u64,
    pub failed: u64,
}

struct HookState {
    def: HookDef,
    last_run: Option<Instant>,
    pending: Option<Invocation>,
}

impl HookState {
    fn ready(&self, now: Instant) -> bool {
        self.last_run.is_none_or(|t| now.duration_since(t) >= Duration::from_millis(self.def.min_interval_ms))
    }
}

/// The `hooks` extension.
#[derive(Default)]
pub struct Hooks {
    hooks: Vec<HookState>,
    runner: Option<Runner>,
    stats: HookStats,
}

impl Hooks {
    /// Creates the extension (configured in `start`).
    pub fn new() -> Self {
        Self::default()
    }

    /// [`gengfi_plugin::ExtensionFactory`] for the built-in registry.
    pub fn factory() -> Box<dyn Extension> {
        Box::new(Self::new())
    }

    /// Current counters.
    pub fn stats(&self) -> HookStats {
        self.stats
    }

    fn handle_at(&mut self, ctx: &ExtensionContext, event: &Event, now: Instant) {
        if !self.hooks.iter().any(|h| h.def.enabled && h.def.matches(event)) {
            return;
        }
        let info = NowInfo::from_event(&ctx.snapshot(), event);
        let env = environment(&info, event);
        for i in 0..self.hooks.len() {
            let hook = &self.hooks[i];
            if !hook.def.enabled || !hook.def.matches(event) {
                continue;
            }
            let inv = invocation(&hook.def, &info, event, env.clone());
            if hook.ready(now) {
                self.run(i, inv, now);
            } else {
                self.hooks[i].pending = Some(inv);
                self.stats.deferred += 1;
            }
        }
    }

    fn flush_pending_at(&mut self, now: Instant) {
        for i in 0..self.hooks.len() {
            if self.hooks[i].pending.is_some()
                && self.hooks[i].ready(now)
                && let Some(inv) = self.hooks[i].pending.take()
            {
                self.run(i, inv, now);
            }
        }
    }

    fn run(&mut self, index: usize, inv: Invocation, now: Instant) {
        let Some(runner) = &self.runner else { return };
        self.hooks[index].last_run = Some(now);
        match runner.spawn(&inv, &inv.program) {
            Ok(()) => self.stats.spawned += 1,
            Err(SpawnError::Busy) => {
                self.stats.dropped_busy += 1;
                tracing::warn!("hooks: dropped `{}`: too many hook commands running", inv.program);
            }
            Err(e) => {
                self.stats.failed += 1;
                tracing::warn!("hooks: cannot run `{}`: {e}", inv.program);
            }
        }
    }
}

/// Environment passed to every hook process.
fn environment(info: &NowInfo, event: &Event) -> Vec<(String, String)> {
    let mut env = vec![
        ("GENGFI_EVENT", event.name().to_owned()),
        ("GENGFI_TITLE", info.title.clone()),
        ("GENGFI_ARTIST", info.artist.clone()),
        ("GENGFI_ALBUM", info.album.clone()),
        ("GENGFI_VIDEO_ID", info.video_id.clone()),
        ("GENGFI_URL", info.url.clone()),
        ("GENGFI_STATUS", info.status.to_owned()),
        ("GENGFI_VOLUME", info.volume.to_string()),
        ("GENGFI_MUTED", info.muted.to_string()),
        ("GENGFI_POSITION_MS", info.position_ms.to_string()),
        ("GENGFI_DURATION_MS", info.duration_ms.map(|d| d.to_string()).unwrap_or_default()),
        ("GENGFI_PAYLOAD", truncate(serde_json::to_string(event).unwrap_or_default(), MAX_PAYLOAD_BYTES)),
    ];
    if let Event::GameState { game, running } = event {
        env.push(("GENGFI_GAME", game.clone()));
        env.push(("GENGFI_GAME_RUNNING", running.to_string()));
    }
    // NUL characters would make process creation fail.
    env.into_iter().map(|(k, v)| (k.to_owned(), v.replace('\0', ""))).collect()
}

/// Programs that read their arguments as code.
const SHELLS: &[&str] = &[
    "cmd",
    "powershell",
    "pwsh",
    "bash",
    "sh",
    "zsh",
    "dash",
    "ksh",
    "fish",
    "wsl",
    "osascript",
    "env",
    "python",
    "pythonw",
    "py",
    "node",
    "perl",
    "ruby",
    "php",
    "lua",
    "wscript",
    "cscript",
    "mshta",
];

/// Whether `command` names a shell or a script interpreter (path and `.exe` optional).
fn is_shell(command: &str) -> bool {
    let command = command.trim().trim_matches('"');
    let name = command.rsplit(['\\', '/']).next().unwrap_or(command).to_ascii_lowercase();
    // Windows runs batch files through `cmd`.
    if name.ends_with(".bat") || name.ends_with(".cmd") {
        return true;
    }
    // "python3.12", "lua5.4": the same interpreters.
    let name = name.strip_suffix(".exe").unwrap_or(&name).trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    SHELLS.contains(&name)
}

/// `text` with the characters shells and interpreters treat as syntax (and
/// the Unicode quotes PowerShell accepts) replaced by spaces.
fn defang(text: &str) -> String {
    const SYNTAX: &str = "&|<>^%!\"'`$;(){}\\\u{2018}\u{2019}\u{201A}\u{201B}\u{201C}\u{201D}\u{201E}";
    text.chars().map(|c| if c.is_control() || SYNTAX.contains(c) { ' ' } else { c }).collect()
}

/// The song metadata, safe to put into a shell command line.
fn defanged(info: &NowInfo) -> NowInfo {
    let mut safe = info.clone();
    safe.title = defang(&info.title);
    safe.artist = defang(&info.artist);
    safe.artists = info.artists.iter().map(|a| defang(a)).collect();
    safe.album = defang(&info.album);
    safe.video_id = defang(&info.video_id);
    safe
}

fn invocation(def: &HookDef, info: &NowInfo, event: &Event, env: Vec<(String, String)>) -> Invocation {
    let safe;
    let info = if is_shell(&def.command) {
        safe = defanged(info);
        &safe
    } else {
        info
    };
    let game = match event {
        Event::GameState { game, .. } => game.as_str(),
        _ => "",
    };
    let args = def
        .args
        .iter()
        .map(|a| info.render(&a.replace("{event}", event.name()).replace("{game}", game)).replace('\0', ""))
        .collect();
    Invocation {
        program: def.command.clone(),
        args,
        env,
        working_dir: def.working_dir.clone(),
        timeout: Duration::from_secs(def.timeout_secs.clamp(1, 3600)),
    }
}

fn truncate(mut s: String, max: usize) -> String {
    if s.len() > max {
        let mut cut = max;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
    }
    s
}

impl Extension for Hooks {
    fn manifest(&self) -> ExtensionManifest {
        ExtensionManifest::new(ID, "Command hooks", env!("CARGO_PKG_VERSION"))
            .description("Runs configured programs when player events happen")
            .author("Geng-fi")
    }

    fn start(&mut self, ctx: &ExtensionContext) -> Result<()> {
        let config: HooksConfig = ctx.config_as()?;
        if config.hooks.len() > MAX_HOOKS {
            return Err(GengfiError::invalid(format!("at most {MAX_HOOKS} hooks are supported")));
        }
        for (i, def) in config.hooks.iter().enumerate() {
            def.validate(i)?;
        }
        self.hooks = config.hooks.into_iter().map(|def| HookState { def, last_run: None, pending: None }).collect();
        self.runner = Some(Runner::new(config.max_concurrent));
        Ok(())
    }

    fn on_event(&mut self, ctx: &ExtensionContext, event: &Event) {
        self.handle_at(ctx, event, Instant::now());
    }

    fn tick_interval(&self) -> Option<Duration> {
        (!self.hooks.is_empty()).then_some(TICK)
    }

    fn on_tick(&mut self, _ctx: &ExtensionContext) {
        self.flush_pending_at(Instant::now());
    }

    fn on_http(&mut self, _ctx: &ExtensionContext, req: &ExtHttpRequest) -> Option<ExtHttpResponse> {
        match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/status" | "/") => Some(ExtHttpResponse::json(&serde_json::json!({
                "hooks": self.hooks.len(),
                "running": self.runner.as_ref().map_or(0, Runner::running),
                "stats": self.stats,
            }))),
            _ => None,
        }
    }

    fn stop(&mut self, _ctx: &ExtensionContext) {
        if let Some(runner) = self.runner.take() {
            runner.shutdown();
            if !runner.wait_idle(Duration::from_secs(2)) {
                tracing::warn!("hooks: some hook processes did not exit in time");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_model::PlaybackStatus;
    #[cfg(windows)]
    use gengfi_plugin::Host;
    use gengfi_plugin::testing::{MockHost, sample_track};

    fn ctx(config: serde_json::Value) -> (std::sync::Arc<MockHost>, ExtensionContext) {
        let host = MockHost::new();
        let ctx = ExtensionContext::new(host.clone(), ID, config, std::env::temp_dir());
        (host, ctx)
    }

    #[test]
    fn config_validation() {
        let (_, good) = ctx(serde_json::json!({ "hooks": [
            { "event": "track_changed, status_changed", "command": "x" },
            { "event": "*", "command": "y", "args": ["{title}"] }
        ]}));
        let mut ext = Hooks::new();
        ext.start(&good).unwrap();
        assert_eq!(ext.tick_interval(), Some(TICK));
        let (_, empty) = ctx(serde_json::Value::Null);
        let mut ext = Hooks::new();
        ext.start(&empty).unwrap();
        assert_eq!(ext.tick_interval(), None);
        for bad in [
            serde_json::json!({ "hooks": [{ "event": "nope", "command": "x" }] }),
            serde_json::json!({ "hooks": [{ "event": "track_changed", "command": " " }] }),
            serde_json::json!({ "hooks": [{ "event": "track_changed" }] }),
        ] {
            let (_, c) = ctx(bad);
            assert!(Hooks::new().start(&c).is_err());
        }
    }

    #[test]
    fn matching_env_and_args() {
        let def: HookDef = serde_json::from_value(serde_json::json!({
            "event": "*", "command": "prog", "args": ["{event}: {artist} - {title}", "{game}"]
        }))
        .unwrap();
        assert!(def.matches(&Event::StatusChanged { status: PlaybackStatus::Paused }));
        assert!(!def.matches(&Event::Position { position_ms: 1, duration_ms: None }));
        let event = Event::GameState { game: "Deadlock".into(), running: true };
        let mut snap = gengfi_model::PlayerSnapshot { volume: 55, ..Default::default() };
        snap.current = Some(gengfi_model::QueueItem { id: 1, track: sample_track("v", "T\0", "A"), origin: None });
        let info = NowInfo::from_event(&snap, &event);
        let env = environment(&info, &event);
        let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("GENGFI_EVENT"), Some("game_state"));
        assert_eq!(get("GENGFI_TITLE"), Some("T"));
        assert_eq!(get("GENGFI_VOLUME"), Some("55"));
        assert_eq!(get("GENGFI_GAME_RUNNING"), Some("true"));
        let inv = invocation(&def, &info, &event, env);
        assert_eq!(inv.args, vec!["game_state: A - T".to_owned(), "Deadlock".to_owned()]);
        assert_eq!(truncate("héllo".into(), 2), "h");
    }

    #[cfg(windows)]
    #[test]
    fn runs_harmless_command_with_rate_limit() {
        let (host, ctx) = ctx(serde_json::json!({ "hooks": [
            { "event": "track_changed", "command": "cmd", "args": ["/C", "exit 0"], "min_interval_ms": 60000 }
        ]}));
        let mut ext = Hooks::new();
        ext.start(&ctx).unwrap();
        host.set_playing(sample_track("a", "A", "X"));
        let t0 = Instant::now();
        let ev = Event::TrackChanged { item: host.snapshot().current, index: Some(0) };
        ext.handle_at(&ctx, &ev, t0);
        ext.handle_at(&ctx, &ev, t0 + Duration::from_millis(10));
        assert_eq!(ext.stats().spawned, 1);
        assert_eq!(ext.stats().deferred, 1);
        ext.flush_pending_at(t0 + Duration::from_secs(1));
        assert_eq!(ext.stats().spawned, 1, "still rate limited");
        ext.flush_pending_at(t0 + Duration::from_secs(61));
        assert_eq!(ext.stats().spawned, 2, "pending run replayed");
        assert_eq!(ext.stats().failed, 0);
        let status =
            ext.on_http(&ctx, &ExtHttpRequest { method: "GET".into(), path: "/status".into(), ..Default::default() });
        assert_eq!(status.map(|r| r.status), Some(200));
        ext.stop(&ctx);
    }

    #[cfg(windows)]
    #[test]
    fn timeout_kills_own_child() {
        let runner = Runner::new(2);
        // `ping -n 30` waits ~30 s; the 1 s timeout must kill it.
        let inv = Invocation {
            program: "ping".into(),
            args: vec!["-n".into(), "30".into(), "127.0.0.1".into()],
            env: Vec::new(),
            working_dir: None,
            timeout: Duration::from_secs(1),
        };
        runner.spawn(&inv, "ping").unwrap();
        assert_eq!(runner.running(), 1);
        assert!(runner.wait_idle(Duration::from_secs(5)), "child killed after its timeout");
        let missing = Invocation { program: "gengfi-definitely-missing-program".into(), ..inv };
        assert!(matches!(runner.spawn(&missing, "missing"), Err(SpawnError::Io(_))));
        assert_eq!(runner.running(), 0);
    }

    #[test]
    fn metadata_cannot_inject_into_shell_commands() {
        let info = NowInfo {
            title: "x\" & calc.exe & echo \"".into(),
            artist: "A|B $(rm -rf ~) `x` ; y".into(),
            album: "100% ^Pure^ ‘Hits’".into(),
            ..Default::default()
        };
        let event = Event::StatusChanged { status: PlaybackStatus::Playing };
        let hook = |command: &str| -> HookDef {
            serde_json::from_value(serde_json::json!({
                "event": "*", "command": command, "args": ["/C", "echo {title} - {artist} - {album}"]
            }))
            .unwrap()
        };
        for shell in [
            "cmd",
            "C:\\Windows\\System32\\CMD.EXE",
            "\"C:\\Program Files\\PowerShell\\7\\pwsh.exe\"",
            "wsl.exe",
            "python",
        ] {
            let inv = invocation(&hook(shell), &info, &event, Vec::new());
            assert_eq!(inv.args[0], "/C", "the user's own text is kept");
            let line = &inv.args[1];
            assert!(
                !line.contains(['&', '|', '"', '$', '`', '(', ')', ';', '%', '^', '\u{2018}', '\u{2019}']),
                "{shell}: {line}"
            );
            assert!(line.contains("calc.exe") && line.contains("A B") && line.contains("Pure"), "{line}");
        }
        let inv = invocation(&hook("C:\\Tools\\notify.exe"), &info, &event, Vec::new());
        assert!(inv.args[1].contains("x\" & calc.exe"), "other programs get the exact text");
        assert!(!is_shell("cmdtool.exe") && !is_shell("") && is_shell("PowerShell.exe"));
        for shell in ["/bin/zsh", "fish", "/usr/bin/osascript", "/usr/bin/env", "python3.12", r"C:\x\Run.BAT"] {
            assert!(is_shell(shell), "{shell}");
        }
    }
}
