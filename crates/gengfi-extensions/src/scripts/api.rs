//! The sandboxed Rhai engine and the functions scripts can call.
//!
//! Scripts have no file, network or process access: the engine only exposes
//! Rhai's standard packages (math, strings, arrays, maps) plus the player API
//! below. Every call is bounded by operation, call-depth and size limits.

use super::ScriptsConfig;
use crate::info::{NowInfo, local_time, status_name};
use gengfi_model::{Command, Event, LikeStatus, PlayerSnapshot, RepeatMode};
use gengfi_plugin::Host;
use parking_lot::Mutex;
use rhai::{Dynamic, Engine, EvalAltResult, Map};
use std::sync::Arc;

/// Longest message accepted by `notify` / `log`.
const MAX_MESSAGE_CHARS: usize = 500;

/// State shared between the extension and the registered functions.
#[derive(Default)]
pub struct Bridge {
    host: Option<Arc<dyn Host>>,
    /// Script currently executing (for log messages).
    script: String,
    /// Top-level constants of the executing script (visible in every function).
    consts: Arc<Map>,
    commands: u32,
    max_commands: u32,
}

impl Bridge {
    /// Connects the bridge to the host.
    pub fn attach(&mut self, host: Arc<dyn Host>, max_commands: u32) {
        self.host = Some(host);
        self.max_commands = max_commands;
    }

    /// Marks the start of a handler call (resets the per-call command budget).
    pub fn begin(&mut self, script: &str, consts: &Arc<Map>) {
        script.clone_into(&mut self.script);
        self.consts = consts.clone();
        self.commands = 0;
    }

    /// Emits an event through the host (no-op when detached).
    pub fn emit(&self, event: Event) {
        if let Some(host) = &self.host {
            host.emit(event);
        }
    }

    fn dispatch(&mut self, command: Command) -> Result<(), Box<EvalAltResult>> {
        if self.commands >= self.max_commands {
            return Err(format!("more than {} player commands in one handler call", self.max_commands).into());
        }
        self.commands += 1;
        let host = self.host.as_ref().ok_or("the script host is not running")?;
        host.dispatch(command).map_err(|e| e.to_string().into())
    }

    fn snapshot(&self) -> PlayerSnapshot {
        self.host.as_ref().map(|h| h.snapshot()).unwrap_or_default()
    }
}

/// Shared handle to the [`Bridge`].
pub type SharedBridge = Arc<Mutex<Bridge>>;

/// Builds the sandboxed engine with the player API registered.
pub fn build_engine(config: &ScriptsConfig, bridge: &SharedBridge) -> Engine {
    let mut engine = Engine::new();
    engine
        .set_max_operations(config.max_operations)
        .set_max_call_levels(config.max_call_depth)
        .set_max_expr_depths(64, 32)
        .set_max_string_size(config.max_string_size)
        .set_max_array_size(config.max_array_size)
        .set_max_map_size(config.max_map_size)
        .set_max_variables(1_000)
        .set_max_functions(256)
        // No `import`: scripts cannot load other files.
        .set_max_modules(0);
    engine.disable_symbol("eval");

    register_const_resolver(&mut engine, bridge);
    let b = bridge.clone();
    engine.on_print(move |text| tracing::info!(target: "gengfi::scripts", "[{}] {text}", b.lock().script));
    let b = bridge.clone();
    engine.on_debug(move |text, _source, pos| {
        tracing::debug!(target: "gengfi::scripts", "[{}] {pos:?}: {text}", b.lock().script);
    });

    register_command(&mut engine, bridge, "play", || Command::Play);
    register_command(&mut engine, bridge, "pause", || Command::Pause);
    register_command(&mut engine, bridge, "toggle", || Command::TogglePlay);
    register_command(&mut engine, bridge, "next", || Command::Next);
    register_command(&mut engine, bridge, "previous", || Command::Previous);
    register_command(&mut engine, bridge, "like", || Command::Rate { video_id: None, rating: LikeStatus::Like });
    register_command(&mut engine, bridge, "toggle_like", || Command::ToggleLikeCurrent);
    register_command(&mut engine, bridge, "toggle_mute", || Command::ToggleMute);

    let b = bridge.clone();
    engine.register_fn("set_volume", move |v: i64| b.lock().dispatch(Command::SetVolume { volume: clamp_u8(v, 100) }));
    let b = bridge.clone();
    engine.register_fn("change_volume", move |d: i64| {
        let delta = i8::try_from(d.clamp(-100, 100)).unwrap_or(0);
        b.lock().dispatch(Command::ChangeVolume { delta })
    });
    let b = bridge.clone();
    engine.register_fn("set_muted", move |m: bool| b.lock().dispatch(Command::SetMuted { muted: m }));
    let b = bridge.clone();
    engine.register_fn("seek", move |ms: i64| {
        b.lock().dispatch(Command::Seek { position_ms: u64::try_from(ms.max(0)).unwrap_or(0) })
    });
    let b = bridge.clone();
    engine.register_fn("notify", move |msg: &str| {
        let bridge = b.lock();
        bridge.emit(Event::Notice { message: clip(msg) });
    });
    let b = bridge.clone();
    engine.register_fn("log", move |msg: &str| {
        tracing::info!(target: "gengfi::scripts", "[{}] {}", b.lock().script, clip(msg));
    });
    let b = bridge.clone();
    engine.register_fn("state", move || state_map(&b.lock().snapshot()));
    engine.register_fn("now", now_map);
    engine
}

/// Rhai functions cannot see the caller scope: expose the executing script
/// top-level constants to every function (a local variable of the same name
/// wins).
// `on_var` is flagged "volatile" (not actually deprecated) by Rhai.
#[allow(deprecated)]
fn register_const_resolver(engine: &mut Engine, bridge: &SharedBridge) {
    let b = bridge.clone();
    engine.on_var(move |name, _index, context| {
        let value = b.lock().consts.get(name).cloned();
        match value {
            Some(v) if !context.scope().contains(name) => Ok(Some(v)),
            _ => Ok(None),
        }
    });
}

fn register_command(engine: &mut Engine, bridge: &SharedBridge, name: &str, make: fn() -> Command) {
    let b = bridge.clone();
    engine.register_fn(name, move || b.lock().dispatch(make()));
}

fn clamp_u8(v: i64, max: u8) -> u8 {
    u8::try_from(v.clamp(0, i64::from(max))).unwrap_or(max)
}

fn clip(msg: &str) -> String {
    msg.chars().take(MAX_MESSAGE_CHARS).collect()
}

/// Track map passed to `on_track_changed` (`()` when nothing plays).
pub fn track_value(info: &NowInfo) -> Dynamic {
    if !info.has_track() {
        return Dynamic::UNIT;
    }
    let mut m = Map::new();
    m.insert("title".into(), info.title.clone().into());
    m.insert("artist".into(), info.artist.clone().into());
    m.insert("artists".into(), info.artists.iter().cloned().map(Dynamic::from).collect::<rhai::Array>().into());
    m.insert("album".into(), info.album.clone().into());
    m.insert("video_id".into(), info.video_id.clone().into());
    m.insert("url".into(), info.url.clone().into());
    m.insert("duration_ms".into(), info.duration_ms.map_or(Dynamic::UNIT, |d| to_int(d).into()));
    m.insert("liked".into(), info.liked.into());
    m.into()
}

/// Map returned by `state()`.
pub fn state_map(snapshot: &PlayerSnapshot) -> Map {
    let info = NowInfo::from_snapshot(snapshot);
    let mut m = Map::new();
    m.insert("status".into(), status_name(snapshot.status).into());
    m.insert("playing".into(), (snapshot.status == gengfi_model::PlaybackStatus::Playing).into());
    m.insert("track".into(), track_value(&info));
    m.insert("position_ms".into(), to_int(info.position_ms).into());
    m.insert("duration_ms".into(), info.duration_ms.map_or(Dynamic::UNIT, |d| to_int(d).into()));
    m.insert("volume".into(), i64::from(snapshot.volume).into());
    m.insert("muted".into(), snapshot.muted.into());
    m.insert("shuffle".into(), snapshot.shuffle.into());
    let repeat = match snapshot.repeat {
        RepeatMode::Off => "off",
        RepeatMode::All => "all",
        RepeatMode::One => "one",
    };
    m.insert("repeat".into(), repeat.into());
    m.insert("queue_len".into(), to_int(snapshot.queue_len as u64).into());
    m
}

/// Map returned by `now()`: local date and time.
fn now_map() -> Map {
    let t = local_time();
    let mut m = Map::new();
    m.insert("year".into(), i64::from(t.year).into());
    m.insert("month".into(), i64::from(t.month).into());
    m.insert("day".into(), i64::from(t.day).into());
    m.insert("weekday".into(), i64::from(t.weekday).into());
    m.insert("hour".into(), i64::from(t.hour).into());
    m.insert("minute".into(), i64::from(t.minute).into());
    m.insert("second".into(), i64::from(t.second).into());
    m
}

fn to_int(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}
