# Extending Geng-fi

There are three ways to extend Geng-fi, from the most integrated to the most
decoupled:

| way | language | runs | best for |
|---|---|---|---|
| [Rust extension](#rust-extensions) | Rust | inside `geng-fi-service`, own thread | built-in features, heavy integrations |
| [Rhai script](#rhai-scripts) | Rhai | inside `geng-fi-service`, sandboxed | personal automation, a few lines |
| [Out-of-process client](#out-of-process-http-api--sse) | anything | separate program | bots, dashboards, Stream Deck, home automation |

All three see the same **events** (track changed, play/pause, volume, queue,
game state, ...) and send the same **commands** (play, next, set volume, ...).

Each in-process extension is configured by the `[extensions.<id>]` table of
`config.toml` (`%APPDATA%\Geng-fi\config\config.toml`).

---

## Built-in extensions

### `now-playing`: files for OBS

Writes into a folder (default `%LOCALAPPDATA%\Geng-fi\data\extensions\now-playing`):

- `now_playing.txt`: one line rendered from a template, or `idle_text` when
  nothing is playing,
- `now_playing.json`: `status`, `title`, `artist`, `artists`, `album`,
  `video_id`, `duration_ms`, `liked`, `url`, `thumbnail`,
- `cover.jpg`: the artwork (removed when nothing is playing).

Files are replaced atomically and only when their content changes, so OBS never
reads half-written files.

```toml
[extensions.now-playing]
folder = 'D:\Stream\gengfi'           # optional
template = "{artist} - {title}"
paused_template = "Paused: {title}"   # optional
idle_text = ""
json = true
cover = true
cover_size = 512
```

Placeholders: `{title}`, `{artist}`, `{album}`, `{status}`, `{duration}`,
`{duration_ms}`, `{position}`, `{position_ms}`, `{volume}`, `{muted}`,
`{liked}`, `{video_id}`, `{url}`, `{thumbnail}`. Write `{{` / `}}` for
literal braces. Unknown placeholders are left as they are.

In OBS: *Sources* → *+* → *Text (GDI+)* → *Read from file* → `now_playing.txt`,
and *+* → *Image* → `cover.jpg`. For a ready-made animated widget, use the
`/overlay` browser source instead (see
[GAME-COMPANION.md](GAME-COMPANION.md#obs-browser-source--overlay)).

The GUI explains all this in plain words (Extensions → Now playing files): it
shows the exact folder with **Open folder** / **Copy path** buttons, the OBS
steps, a **Copy overlay URL** button, and lets you edit the template, the
paused template and the idle text. Those edits are saved by the daemon in
`<data>/extensions/now-playing/settings.json` and override the `config.toml`
values. HTTP: `GET /api/v1/ext/now-playing/status` (folder, file paths, current
text and templates) and `PUT /api/v1/ext/now-playing/config`
(`{"template", "paused_template", "idle_text"}`).

### `hooks`: run programs on events

```toml
[extensions.hooks]
max_concurrent = 4          # extra runs are dropped while 4 hooks are alive

[[extensions.hooks.hooks]]
event = "track_changed"     # event name, comma-separated list, or "*"
command = 'C:\Tools\lights.exe'
args = ["--color-from", "{thumbnail}"]
timeout_secs = 10           # the process is killed after this
min_interval_ms = 1000      # rate limit; the latest skipped event runs later

[[extensions.hooks.hooks]]
event = "game_state"
command = "cmd"
args = ["/C", 'C:\Scripts\game.cmd']
```

- The program runs directly, without a shell, without a console window, with no
  stdin/stdout. Use `cmd /C ...` or `powershell -NoProfile -File ...` for
  scripts.
- Environment: `GENGFI_EVENT`, `GENGFI_TITLE`, `GENGFI_ARTIST`,
  `GENGFI_ALBUM`, `GENGFI_VIDEO_ID`, `GENGFI_URL`, `GENGFI_STATUS`,
  `GENGFI_VOLUME`, `GENGFI_MUTED`, `GENGFI_POSITION_MS`,
  `GENGFI_DURATION_MS`, `GENGFI_PAYLOAD` (the event as JSON, max 8 KiB), plus
  `GENGFI_GAME` / `GENGFI_GAME_RUNNING` for `game_state`.
- `args` accept the now-playing placeholders plus `{event}` and `{game}`.
- Anyone can name a YouTube video, so song text is untrusted. When the program
  is a shell or a script interpreter (`cmd`, `powershell`, `pwsh`, `bash`,
  `wsl`, `python`, `node`...), the characters they treat as syntax
  (`& | < > ^ % ! " ' $ ; ( )`, backticks, braces, backslashes, curly quotes)
  are replaced by spaces in the song text put into `args`. To get the exact
  text in a script, read it from the environment instead: `$env:GENGFI_TITLE`
  in a PowerShell `-File` script, or `!GENGFI_TITLE!` after
  `setlocal EnableDelayedExpansion` in a `.cmd` file. Never `%GENGFI_TITLE%`:
  cmd expands it before reading the line, so `&` or `"` in a title runs as code.
- `*` matches every event except the high-frequency `position` and the initial
  `snapshot`.
- Only processes started by the extension are ever killed, either on timeout or
  when Geng-fi stops.
- Counters: `GET /api/v1/ext/hooks/status`.

### `scripts`: Rhai automation

Loads every `*.rhai` file from `%APPDATA%\Geng-fi\config\scripts` (see
[Rhai scripts](#rhai-scripts)).

### `game-companion`: game mode for every game

Detects known games (Deadlock, CS2, Dota 2, Valorant, League of Legends,
Fortnite, Apex, Overwatch, Rocket League, Roblox, GTA V, Elden Ring, Marvel
Rivals), your own executables, or any fullscreen app, then ducks the volume and
shows the overlay. Formerly `deadlock` (old config tables still work). Settings
can be edited from the GUI (Extensions → Game companion). See
[GAME-COMPANION.md](GAME-COMPANION.md).

### `discord`: Discord status (Rich Presence)

Shows "Listening to Geng-fi" on your Discord profile, with the title, the
artist, the cover, a progress bar and a "Listen on YouTube Music" button.
Geng-fi talks to the Discord app running on the same PC through its local pipe
(`\\.\pipe\discord-ipc-0`); nothing goes through the Internet, and Discord
clears the status by itself when Geng-fi stops.

It works out of the box: Geng-fi ships with its own Discord application, so
there is nothing to set up. Turn it off with the **Show on Discord** switch in
the GUI (Extensions → Discord status), or in `config.toml`:

```toml
[extensions.discord]
enabled = true             # false: nothing is ever sent to Discord
client_id = ""             # empty: Geng-fi's application; your own id shows another name
show_when_paused = false   # keep the status, marked "paused", while paused
show_cover = true          # album art (Discord downloads it from YouTube's image servers)
show_button = true         # "Listen on YouTube Music"
```

- To show another name after "Listening to", create an application at
  https://discord.com/developers/applications and paste its **Application ID**
  (General Information page, digits only) as `client_id`.
- While Discord is closed it checks again every 10 s. Updates follow track
  changes, play/pause and seeks only, at most one every 4 s (Discord's limit).
- Nothing on your profile while connected? In Discord: User Settings →
  Activity Privacy → "Share your detected activities with others".
- Settings saved from the GUI go to `<data>/extensions/discord/settings.json`
  and override the `config.toml` table.

### `offline`: playlists kept offline

Open a playlist (or Liked songs) and press **Keep offline**. Every song is
downloaded in the background, one at a time and spaced out, into
`<data>/offline/` (one audio file per song plus `index.json`). From then on
those songs play from your disk, with or without a connection: the engine's
resolver checks the offline index before asking YouTube. Without a connection,
open GUI → Extensions → Offline playlists and press **Play**.

- Downloaded songs are never evicted (unlike the audio cache). **Remove** deletes
  a playlist's files, except songs another kept playlist also contains.
- Pinned playlists are read again every 6 hours: added songs are downloaded,
  removed ones deleted ("Check for new songs" does it now).
- A song that fails (unavailable in your region, network error) is retried later,
  10 minutes first, then less and less often.
- The original stream is kept as is (AAC or Opus, no re-encoding), so quality
  matches streaming. About 3–4 MB per song.

```toml
[extensions.offline]
max_gb = 10               # downloads stop with a message when this is reached
```

| route | |
|---|---|
| `GET /api/v1/ext/offline/status` | kept playlists, progress, space used, current download, last error |
| `PUT /api/v1/ext/offline/pin` | `{"id": "PL…", "title": "…"}` |
| `PUT /api/v1/ext/offline/unpin` | `{"id": "PL…"}` |
| `PUT /api/v1/ext/offline/play` | `{"id": "PL…"}`: plays the downloaded songs |
| `PUT /api/v1/ext/offline/sync` | read every kept playlist again now |

### `usage-ping`: anonymous usage count

Every 5 minutes, and when the service starts or closes, Geng-fi tells its
stats server that this copy is open. It sends a random install id, the
version, the OS and whether music is playing, nothing else. Turn it off in
GUI → Extensions → Anonymous usage count, or with
`[extensions.usage-ping] enabled = false`. The exact format, the routes and
notes for writing the server are in [USAGE-STATS.md](USAGE-STATS.md).

---

## Rhai scripts

[Rhai](https://rhai.rs) is a small scripting language with Rust/JavaScript-like
syntax. Drop a file into the scripts folder and it loads within a couple of
seconds. Saving the file reloads it, and deleting it unloads it.

```rhai
// %APPDATA%\Geng-fi\config\scripts\quiet_evenings.rhai
const MAX_EVENING_VOLUME = 30;

fn on_start() {
    log("quiet evenings loaded");
}

fn on_track_changed(track) {
    if track == () { return; }                  // the queue ended
    if now().hour >= 21 && state().volume > MAX_EVENING_VOLUME {
        set_volume(MAX_EVENING_VOLUME);
    }
    this.count = (if this.count == () { 0 } else { this.count }) + 1;
    if this.count % 10 == 0 { notify(this.count + " tracks this session"); }
}
```

### Handlers

Define any of these. Handlers you don't define cost nothing.

| handler | called when |
|---|---|
| `on_start()` | the script is loaded or reloaded |
| `on_track_changed(track)` | the track changes. `track` is a map (`title`, `artist`, `artists`, `album`, `video_id`, `url`, `duration_ms`, `liked`) or `()` when playback stopped |
| `on_status_changed(status)` | `"playing"`, `"paused"`, `"stopped"`, `"buffering"`, `"loading"` |
| `on_volume_changed(volume, muted)` | volume (0-100) or mute changed |
| `on_game_state(game, running)` | a watched game started/stopped (Game companion) |
| `on_event(name, data)` | any event except `position`; `data` is the event JSON as a map |
| `on_tick()` | every second (only scripts that define it) |

### API

| function | effect |
|---|---|
| `play()`, `pause()`, `toggle()` | transport |
| `next()`, `previous()` | skip |
| `set_volume(n)`, `change_volume(delta)` | volume 0-100 |
| `set_muted(bool)`, `toggle_mute()` | mute |
| `seek(ms)` | jump to a position |
| `like()`, `toggle_like()` | rate the current track |
| `notify(msg)` | show a toast in the GUI / remote |
| `log(msg)`, `print(msg)` | write to the Geng-fi log |
| `state()` | map: `status`, `playing`, `track` (map or `()`), `position_ms`, `duration_ms`, `volume`, `muted`, `shuffle`, `repeat`, `queue_len` |
| `now()` | local time map: `year`, `month`, `day`, `weekday` (0 = Sunday), `hour`, `minute`, `second` |

### State and constants

- Top-level `const` values are visible in every function.
- Functions cannot see top-level `let` variables (a Rhai rule). Keep mutable
  state in `this`, a per-script map that persists between calls and resets when
  the file is reloaded. A missing key reads as `()`.

### Sandbox and errors

Scripts cannot touch files, the network or other programs. `import` and `eval`
are disabled. Each handler call is limited (configurable):

```toml
[extensions.scripts]
dir = 'D:\gengfi-scripts'     # default: <config>\scripts
watch = true                  # reload on file changes
max_operations = 200000       # per call (an infinite loop just fails)
max_call_depth = 32
max_string_size = 65536
max_array_size = 10000
max_map_size = 10000
max_commands_per_call = 16    # player commands one call may send
max_errors = 10               # consecutive failures before a script is disabled
max_scripts = 64
```

A failing script never affects playback or the other scripts. The error is
logged, published as an `extension` event (`name = "script_error"`), and shown by
`GET /api/v1/ext/scripts/status`. After `max_errors` consecutive failures the
script is disabled until you save the file again. `POST
/api/v1/ext/scripts/reload` reloads everything.

### Examples

Ready-to-copy scripts are in [`extensions/examples`](../extensions/examples):

- `night_volume.rhai` caps the volume late at night,
- `sleep_timer.rhai` pauses after 45 minutes of listening,
- `skip_artists.rhai` skips tracks by artists you block,
- `game_volume.rhai` lowers the music while a game runs.

---

## Rust extensions

A Rust extension implements `gengfi_plugin::Extension`. The daemon runs each one
on its own thread, catches panics (a panicking extension is marked `failed`
and stopped, playback continues) and only talks to the player through the
`Host`, so the same code runs in tests with `gengfi_plugin::testing::MockHost`.

```rust
use gengfi_plugin::model::{Command, Event, Result};
use gengfi_plugin::{ExtHttpRequest, ExtHttpResponse, Extension, ExtensionContext, ExtensionManifest};
use serde::Deserialize;
use std::time::Duration;

#[derive(Default, Deserialize)]
#[serde(default)]
struct Config {
    max_volume: u8,
}

#[derive(Default)]
pub struct VolumeGuard {
    config: Config,
    clamps: u32,
}

impl Extension for VolumeGuard {
    fn manifest(&self) -> ExtensionManifest {
        ExtensionManifest::new("volume-guard", "Volume guard", "1.0.0")
            .description("Never lets the volume go above a limit")
    }

    fn start(&mut self, ctx: &ExtensionContext) -> Result<()> {
        self.config = ctx.config_as()?;           // [extensions.volume-guard]
        if self.config.max_volume == 0 {
            self.config.max_volume = 80;
        }
        Ok(())
    }

    fn on_event(&mut self, ctx: &ExtensionContext, event: &Event) {
        if let Event::VolumeChanged { volume, .. } = event {
            if *volume > self.config.max_volume {
                self.clamps += 1;
                let _ = ctx.dispatch(Command::SetVolume { volume: self.config.max_volume });
                ctx.emit("clamped", serde_json::json!({ "count": self.clamps }));
            }
        }
    }

    fn tick_interval(&self) -> Option<Duration> {
        None // or Some(Duration::from_secs(5)) to receive on_tick
    }

    // ANY /api/v1/ext/volume-guard/<path>
    fn on_http(&mut self, _ctx: &ExtensionContext, req: &ExtHttpRequest) -> Option<ExtHttpResponse> {
        match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/stats") => Some(ExtHttpResponse::json(&serde_json::json!({ "clamps": self.clamps }))),
            _ => None, // 404
        }
    }
}
```

Hooks: `start` (once; an error marks the extension failed), `on_event` (every
event), `on_tick` (if `tick_interval` is `Some`), `on_http` and `stop`. Keep
hooks short: they run on the extension's own thread, and a slow extension drops
events rather than slowing down the player.

The context gives you `dispatch(Command)`, `snapshot()`, `config_as::<T>()`,
`data_dir()` (a private persistent folder), `emit(name, payload)` (publishes an
`extension` event) and `host()` for the catalog (search, playlists), artwork,
the queue and diagnostics.

Extensions are compiled into the daemon. Add yours to the daemon's registry
next to `gengfi_extensions::builtin_extensions()` (a list of
`(id, factory)` pairs, with `factory: fn() -> Box<dyn Extension>`).

Testing with the mock host:

```rust
#[test]
fn clamps_loud_volume() {
    use gengfi_plugin::testing::MockHost;
    let host = MockHost::new();
    let ctx = ExtensionContext::new(host.clone(), "volume-guard",
        serde_json::json!({ "max_volume": 50 }), std::env::temp_dir());
    let mut ext = VolumeGuard::default();
    ext.start(&ctx).unwrap();
    ext.on_event(&ctx, &Event::VolumeChanged { volume: 90, muted: false });
    assert_eq!(host.take_commands(), vec![Command::SetVolume { volume: 50 }]);
}
```

### Extension HTTP routes

Every request to `/api/v1/ext/<id>/<rest>` (any method, token required; the
one exception is the game posts below) is
forwarded to that extension's `on_http` with `path = "/<rest>"`, the decoded
query, headers and body. Return `None` for 404. Built-in routes:

| route | returns |
|---|---|
| `GET /api/v1/ext/game-companion/status` | running game, since when, policy |
| `GET` / `PUT /api/v1/ext/game-companion/config` | companion settings + known games (saved settings override `config.toml`) |
| `POST /api/v1/ext/game-companion/gsi` | Game State Integration posts from CS2 / Dota 2 (no API token: the body's `auth.token` must match the GSI key) |
| `GET /api/v1/ext/game-companion/gsi` | games found / set up, last game state received |
| `PUT /api/v1/ext/game-companion/gsi/install` / `.../uninstall` | write or remove the GSI cfg (`{"game": "cs2"}`) |
| `GET /api/v1/ext/now-playing/status` | output folder, file paths, templates |
| `PUT /api/v1/ext/now-playing/config` | edit the text templates |
| `GET /api/v1/ext/hooks/status` | hook count, running processes, counters |
| `GET /api/v1/ext/scripts/status` | loaded scripts, disabled flags, last errors |
| `POST /api/v1/ext/scripts/reload` | reloads all scripts |
| `GET /api/v1/ext/discord/status` | settings, `state` (`off`, `waiting`, `connected`, `error`), Discord user, last error |
| `PUT /api/v1/ext/discord/config` | application id and display options (reconnects when the id changes) |
| `GET /api/v1/ext/usage-ping/status` | on/off, server set, `state` (`off`, `no-server`, `waiting`, `ok`, `error`), last error |
| `PUT /api/v1/ext/usage-ping/config` | `{"enabled": bool}` |

---

## Out-of-process: HTTP API + SSE

Any program can control Geng-fi through the local API on `127.0.0.1`. It needs
the base URL and token from `%LOCALAPPDATA%\Geng-fi\data\runtime.json`:

```json
{ "pid": 1234, "base_url": "http://127.0.0.1:38411", "port": 38411, "token": "…", "version": "…", "api_version": 1 }
```

Send the token as `Authorization: Bearer <token>`, or as `?token=<token>` where
headers are impossible (`EventSource`, `<img>`, OBS URLs).

Main routes (full table in `crates/gengfi-model/src/api.rs`):

| method | path | |
|---|---|---|
| GET | `/api/v1/state` | player snapshot |
| GET | `/api/v1/queue` | queue |
| GET | `/api/v1/events` | Server-Sent Events stream |
| POST | `/api/v1/command` | any command (JSON) |
| POST | `/api/v1/player/{play,pause,toggle,next,previous,stop}` | shortcuts |
| POST | `/api/v1/player/volume` | `{"volume": 40}` / `{"delta": -5}` / `{"muted": true}` |
| GET | `/api/v1/search?q=...&filter=songs` | search |

Commands are JSON objects tagged by `type`:

```json
{"type": "toggle_play"}
{"type": "set_volume", "volume": 40}
{"type": "seek", "position_ms": 90000}
{"type": "play_video", "video_id": "dQw4w9WgXcQ"}
{"type": "overlay", "action": "toggle"}
```

The event stream sends `event: <name>` + `data: <JSON>` (first a full
`snapshot`, then `track_changed`, `track_restarted` (the same entry plays
again, e.g. on repeat one), `status_changed`, `position` (about 1 Hz),
`volume_changed`, `queue_changed`, `mode_changed`, `like_changed`,
`game_state`, `notice`, `error`, `extension`, `shutdown`, ...). After a
reconnect, re-read `/api/v1/state`: slow consumers may miss events.

### curl (Windows 10+ ships `curl.exe`)

```bat
set TOKEN=paste-token-here
curl -H "Authorization: Bearer %TOKEN%" http://127.0.0.1:38411/api/v1/state
curl -X POST -H "Authorization: Bearer %TOKEN%" -H "Content-Type: application/json" ^
     -d "{\"type\":\"next\"}" http://127.0.0.1:38411/api/v1/command
curl -N "http://127.0.0.1:38411/api/v1/events?token=%TOKEN%"
```

### PowerShell

```powershell
$rt = Get-Content "$env:LOCALAPPDATA\Geng-fi\data\runtime.json" | ConvertFrom-Json
$h = @{ Authorization = "Bearer $($rt.token)" }

# What is playing?
$s = Invoke-RestMethod "$($rt.base_url)/api/v1/state" -Headers $h
"$($s.current.track.title) - $($s.status)"

# Lower the volume by 10
Invoke-RestMethod "$($rt.base_url)/api/v1/command" -Method Post -Headers $h `
  -ContentType "application/json" -Body '{"type":"change_volume","delta":-10}'
```

### JavaScript (Node.js 18+)

```js
// gengfi-listen.mjs: node gengfi-listen.mjs
import { readFileSync } from "node:fs";
import { join } from "node:path";

const rt = JSON.parse(readFileSync(join(process.env.LOCALAPPDATA, "Geng-fi", "data", "runtime.json"), "utf8"));
const auth = { Authorization: `Bearer ${rt.token}` };

async function command(cmd) {
  await fetch(`${rt.base_url}/api/v1/command`, {
    method: "POST", headers: { ...auth, "Content-Type": "application/json" }, body: JSON.stringify(cmd),
  });
}

// Minimal SSE reader (Node has no built-in EventSource).
const res = await fetch(`${rt.base_url}/api/v1/events`, { headers: auth });
const decoder = new TextDecoder();
let buffer = "";
for await (const chunk of res.body) {
  buffer += decoder.decode(chunk, { stream: true });
  let end;
  while ((end = buffer.indexOf("\n\n")) >= 0) {
    const block = buffer.slice(0, end);
    buffer = buffer.slice(end + 2);
    const data = block.split("\n").filter((l) => l.startsWith("data:")).map((l) => l.slice(5).trim()).join("\n");
    if (!data) continue; // ": ping" keep-alive comments
    const event = JSON.parse(data);
    if (event.type === "track_changed" && event.item) {
      console.log("Now playing:", event.item.track.title);
    }
  }
}
```

### Browser

Pages served by the daemon (same origin) can use `EventSource` directly. The
bundled `/overlay` and `/remote` pages are complete examples:

```js
const token = new URLSearchParams(location.search).get("token");
const es = new EventSource(`/api/v1/events?token=${encodeURIComponent(token)}`);
es.addEventListener("track_changed", (e) => {
  const { item } = JSON.parse(e.data);
  document.title = item ? item.track.title : "Geng-fi";
});
```

### Security notes

- The API only listens on loopback unless LAN access is enabled, and checks
  the `Host` header against DNS rebinding.
- Anyone with the token controls playback and can read your library. Don't
  put it in screenshots or on stream.
