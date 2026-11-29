# Legato in game: the Deadlock companion

Legato can control your music while you play Valve's **Deadlock** (or any other
game) without touching the game. This page explains what the companion does,
why it is safe alongside Valve's anti-cheat, and how to set up hotkeys, the
in-game overlay, the Steam overlay remote, OBS and a second screen.

## TL;DR

1. Run Deadlock in **borderless** or **windowed** mode. Exclusive fullscreen
   hides every other window, the overlay included.
2. Keep the `deadlock` extension enabled (it is on by default). When
   `deadlock.exe` starts, Legato lowers the music by 30 % and shows the overlay.
   When the game exits, it puts both back.
3. Use global hotkeys (e.g. `Ctrl+Alt+P`) or the media keys to control playback
   without alt-tabbing.
4. For more control, open `/remote` in the Steam overlay browser
   (`Shift+Tab`) or on your phone.

## What the companion does

Every 3 seconds the `deadlock` extension lists the names of running programs.
When a configured game appears, it applies the **on start** policy:

| setting | default | effect |
|---|---|---|
| `volume` | unset | set an absolute volume (0-100); takes precedence over `duck_percent` |
| `duck_percent` | `30` | lower the current volume by this percentage (70 → 49) |
| `show_overlay` | `true` | show the in-game mini player |
| `resume_playback` | `false` | start playing if paused with a track loaded |

When the game exits, it applies the **on stop** policy:

| setting | default | effect |
|---|---|---|
| `restore_volume` | `true` | restore the volume it changed, **unless you changed the volume yourself in the meantime** |
| `hide_overlay` | `true` | hide the overlay, if the companion showed it and you did not hide it yourself |
| `pause` | `false` | pause playback |

The companion only undoes what it changed. If you change the volume during the
match, your choice is kept when the game closes.

Each transition publishes a `game_state` event (`{"game": "Deadlock",
"running": true}`). Scripts (`on_game_state`), hooks (`event = "game_state"`)
and anything listening on the event stream can react to it.

Current state: `GET /api/v1/ext/deadlock/status`

```json
{
  "running": { "game": "Deadlock", "since_ms": 1764412345000, "applied": { "...": "what was changed" } },
  "running_for_secs": 754,
  "games": [{ "name": "Deadlock", "processes": ["deadlock.exe"] }],
  "policy": {
    "on_start": { "volume": null, "duck_percent": 30, "show_overlay": true, "resume_playback": false },
    "on_stop": { "restore_volume": true, "hide_overlay": true, "pause": false }
  },
  "poll_secs": 3
}
```

`running` is `null` when no watched game is running.

## Why it is safe with Trusted Mode and anti-cheat

Deadlock's launcher includes Valve's **Trusted Mode** machinery, the same one
CS2 uses, which blocks software that **injects into the game process**. Legato
never does that:

- **No injection.** Legato loads nothing into `deadlock.exe`. No DLLs, no
  hooks, no graphics-API (DirectX/Vulkan) interception.
- **No memory reading.** Game detection asks Windows for the list of process
  *names* (a ToolHelp snapshot, the same list Task Manager shows). The game
  process is never opened.
- **No input hooks.** Hotkeys use `RegisterHotKey`, the standard Windows API
  for global shortcuts. Legato installs no low-level keyboard or mouse hooks and
  never reads game input.
- **The overlay is our own window.** The mini player is an ordinary top-most,
  transparent window owned by `legatod`. Windows composites it above the game.
  The game is not modified and is unaware of it. It never takes focus, so your
  mouse and keyboard stay in the game.
- **No game data.** Deadlock has no Game State Integration (unlike CS2 or
  Dota 2), so Legato does not try to read match state at all.

Because of this design, the overlay is only visible over **borderless or
windowed** games. Drawing inside an exclusive-fullscreen game would require
injecting into it, and that is exactly what Legato refuses to do.

> Legato is not affiliated with Valve. Nobody can guarantee how any anti-cheat
> will behave in the future. Legato limits itself to standard,
> non-invasive Windows features that many apps use (Discord, OBS, Spotify).

## Hotkeys

Global hotkeys work while the game has focus. Bindings map an action to a key
combination in `config.toml`:

```toml
[hotkeys]
toggle_play = "Ctrl+Alt+P"
next = "Ctrl+Alt+Right"
previous = "Ctrl+Alt+Left"
volume_up = "Ctrl+Alt+Up"
volume_down = "Ctrl+Alt+Down"
toggle_like = "Ctrl+Alt+L"
overlay_toggle = "Ctrl+Alt+O"
overlay_interactive = "Ctrl+Alt+I"
```

- Modifiers: `Ctrl`, `Alt`, `Shift`, `Win`. Keys: letters, digits, `F1`-`F24`,
  arrows, `Numpad0`-`Numpad9`, punctuation, and the media keys
  `MediaPlayPause`, `MediaNextTrack`, `MediaPrevTrack`, `MediaStop`,
  `VolumeUp`, `VolumeDown`, `VolumeMute` (usable without modifiers).
- Actions: `play`, `pause`, `toggle_play`, `stop`, `next`, `previous`,
  `seek_forward`, `seek_backward`, `volume_up`, `volume_down`, `toggle_mute`,
  `toggle_shuffle`, `cycle_repeat`, `toggle_like`, `overlay_toggle`,
  `overlay_show`, `overlay_hide`, `overlay_interactive`, `show_window`,
  `shutdown`.
- A registered hotkey belongs to Legato system-wide: the game no longer receives
  that combination. Pick combinations Deadlock does not use. Keys like `F13`-`F24`
  (often available as extra mouse or keyboard buttons) are ideal.
- If another program already owns a combination, Legato logs it and keeps the
  other hotkeys working.

## The in-game overlay

The overlay is a small rounded card with the artwork, title, artists, a progress
bar, and play/pause and like indicators. It has two modes:

- **Click-through** (default): the mouse passes through it, so it can never
  steal a click during a fight.
- **Interactive** (`overlay_interactive` hotkey): the card accepts the mouse.
  Drag it to move it, or use its previous / play-pause / next buttons. Toggle
  back when you are done. Interactive mode is meant for moments when the game
  shows a cursor (shop, menus, between matches).

```toml
[overlay]
position = { anchor = "top_right" }   # top_left | top_right | bottom_left | bottom_right
# position = { anchor = "custom", x = 40, y = 300 }   # logical pixels from the monitor's top-left
monitor = 0             # 0 = primary monitor
margin = 24             # distance from the screen edges (presets)
scale = 1.0             # on top of the monitor's DPI scaling
opacity = 0.94
auto_hide_secs = 8      # hide 8 s after each track change (omit to keep it visible)
respect_taskbar = false
accent = "#ff4d6d"
```

The overlay is per-monitor DPI aware, stays above the game by periodically
re-asserting its top-most position, and never activates itself.

## Steam overlay browser + `/remote`

The Steam overlay (`Shift+Tab`) has a web browser that runs over the game
without alt-tabbing. Open the remote control page there:

```
http://127.0.0.1:38411/remote?token=<your token>
```

The page shows the current track, large previous/play/next buttons, seek and
volume sliders, like, shuffle and repeat, the queue (tap to jump) and a search
box (tap a result to play it, or add it next / at the end of the queue).
Keyboard: `Space` play/pause, `Shift+←/→` previous/next, `↑/↓` volume.

Bookmark it once in the Steam browser. The same page works on a **phone** if
you enable LAN access for the API. Only do this on a trusted network: anyone
with the token can control playback.

### Finding the token

The daemon writes its address and token to
`%LOCALAPPDATA%\Legato\data\runtime.json`. In PowerShell:

```powershell
$rt = Get-Content "$env:LOCALAPPDATA\Legato\data\runtime.json" | ConvertFrom-Json
"$($rt.base_url)/remote?token=$($rt.token)"
"$($rt.base_url)/overlay?token=$($rt.token)"
```

Treat the token like a password. Don't show these URLs on stream.

## OBS browser source + `/overlay`

For streaming, add a **Browser** source in OBS with:

```
http://127.0.0.1:38411/overlay?token=<token>&theme=card
```

The page has a transparent background and updates live from the event stream.
It interpolates the progress bar locally and reconnects automatically if Legato
restarts.

| parameter | values | default |
|---|---|---|
| `theme` | `card` (artwork + details), `compact` (small pill), `bar` (full-width strip) | `card` |
| `scale` | `0.5` - `4` | `1` |
| `accent` | hex colour without `#`, e.g. `1db954` | `ff3d5a` |
| `hide_paused` | `1` to fade out while paused | off |
| `align` | `left` / `right` | `left` |

Suggested source sizes: `card` 460×140, `compact` 360×80, `bar` 1920×56
(at scale 1).

If you prefer OBS **text and image sources**, enable the `now-playing`
extension: it keeps `now_playing.txt`, `now_playing.json` and `cover.jpg` up to
date (see [EXTENSIONS.md](EXTENSIONS.md)).

## Second screen

Open `/overlay?token=…&theme=card&scale=2` in a full-screen browser window on a
second monitor or tablet for a large now-playing display, or `/remote?token=…`
for a touch remote.

## Configuration examples

Default behaviour (Deadlock only, duck by 30 %, show the overlay):

```toml
[extensions.deadlock]
# nothing needed
```

Several games, fixed in-game volume, pause when you stop playing:

```toml
[extensions.deadlock]
games = [
  { name = "Deadlock", processes = ["deadlock.exe"] },
  { name = "Roblox", processes = ["RobloxPlayerBeta.exe"] },
  { name = "Counter-Strike 2", processes = ["cs2.exe"] },
]

[extensions.deadlock.on_start]
volume = 25
show_overlay = true
resume_playback = true

[extensions.deadlock.on_stop]
restore_volume = true
hide_overlay = true
pause = true
```

Music without the overlay, ducked by half:

```toml
[extensions.deadlock.on_start]
duck_percent = 50
show_overlay = false
```

Disable all game handling:

```toml
[extensions.deadlock]
games = []
```

React to game sessions from a script (`scripts/game.rhai`):

```rhai
fn on_game_state(game, running) {
    if running { notify("GL HF in " + game); }
}
```
