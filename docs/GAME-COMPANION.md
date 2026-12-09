# Geng-fi in game: the Game companion

Geng-fi can control your music while you play **any game** (Deadlock, CS2,
Valorant, League of Legends, Fortnite, Apex... or any fullscreen app) without
touching the game. This page explains what the companion does, why it is safe
alongside anti-cheats, and how to set up hotkeys, the in-game overlay, the
Steam overlay remote, OBS and a second screen. A [Deadlock](#deadlock) section
covers the game the companion was first built for.

## TL;DR

1. Keep the `game-companion` extension enabled (it is on by default; the old id
   `deadlock` still works). When a known game starts, Geng-fi lowers the music
   by 30 %. When the game exits, it puts the volume back. The in-game overlay
   is off by default: turn it on in **Settings → In-game overlay**.
2. Pick your games and the volume in the GUI: **Extensions → Game companion**
   (known games with checkboxes, "Add a game" by executable name, "Any
   fullscreen app", the duck slider and the overlay switch). Click **Save**.
3. Run games in **borderless** or **windowed** mode if you want to see the
   overlay. Exclusive fullscreen hides every other window, the overlay included.
4. Use global hotkeys (e.g. `Ctrl+Alt+P`) or the media keys to control playback
   without alt-tabbing. In exclusive fullscreen, press `Win+G`: Geng-fi is in the
   Game Bar **Media** widget (Windows media controls). For more control, open
   `/remote` in the Steam overlay browser (`Shift+Tab`) or on your phone.

## Detection modes

**Known games.** Every 3 seconds the companion lists the names of running
programs (read-only) and compares them with:

| id | game | executables |
|---|---|---|
| `deadlock` | Deadlock | `deadlock.exe` |
| `cs2` | Counter-Strike 2 | `cs2.exe` |
| `dota2` | Dota 2 | `dota2.exe` |
| `valorant` | Valorant | `VALORANT-Win64-Shipping.exe` |
| `league` | League of Legends | `League of Legends.exe` |
| `fortnite` | Fortnite | `FortniteClient-Win64-Shipping.exe` |
| `apex` | Apex Legends | `r5apex.exe`, `r5apex_dx12.exe` |
| `overwatch` | Overwatch 2 | `Overwatch.exe` |
| `rocket-league` | Rocket League | `RocketLeague.exe` |
| `roblox` | Roblox | `RobloxPlayerBeta.exe` |
| `gta5` | GTA V | `GTA5.exe` |
| `elden-ring` | Elden Ring | `eldenring.exe` |
| `marvel-rivals` | Marvel Rivals | `Marvel-Win64-Shipping.exe` |
| `pubg` | PUBG: Battlegrounds | `TslGame.exe` |
| `rainbow-six` | Rainbow Six Siege | `RainbowSix.exe`, `RainbowSix_Vulkan.exe` |
| `call-of-duty` | Call of Duty | `cod.exe` |
| `battlefield-6` | Battlefield 6 | `bf6.exe` |
| `the-finals` | The Finals | `Discovery.exe` |
| `tarkov` | Escape from Tarkov | `EscapeFromTarkov.exe` |
| `rust` | Rust | `RustClient.exe` |
| `destiny-2` | Destiny 2 | `destiny2.exe` |
| `helldivers-2` | Helldivers 2 | `helldivers2.exe` |
| `warframe` | Warframe | `Warframe.x64.exe` |
| `tf2` | Team Fortress 2 | `tf_win64.exe` |
| `halo-infinite` | Halo Infinite | `HaloInfinite.exe` |
| `minecraft-bedrock` | Minecraft (Bedrock) | `Minecraft.Windows.exe` |
| `wow` | World of Warcraft | `Wow.exe`, `WowClassic.exe` |
| `path-of-exile` | Path of Exile | `PathOfExile.exe`, `PathOfExile_x64.exe`, `PathOfExileSteam.exe`, `PathOfExile_x64Steam.exe` |
| `diablo-4` | Diablo IV | `Diablo IV.exe` |
| `hearthstone` | Hearthstone | `Hearthstone.exe` |
| `starcraft-2` | StarCraft II | `SC2_x64.exe` |
| `osu` | osu! | `osu!.exe` |
| `bg3` | Baldur's Gate 3 | `bg3.exe`, `bg3_dx11.exe` |
| `cyberpunk-2077` | Cyberpunk 2077 | `Cyberpunk2077.exe` |
| `monster-hunter-wilds` | Monster Hunter Wilds | `MonsterHunterWilds.exe` |
| `dead-by-daylight` | Dead by Daylight | `DeadByDaylight-Win64-Shipping.exe` |
| `sea-of-thieves` | Sea of Thieves | `SoTGame.exe` |
| `genshin` | Genshin Impact | `GenshinImpact.exe` |
| `star-rail` | Honkai: Star Rail | `StarRail.exe` |
| `ea-fc` | EA Sports FC | `FC25.exe`, `FC26.exe` |

Plus your own games (`games = [...]`, or "Add a game" in the GUI). Minecraft
Java Edition is not in the list on purpose: `javaw.exe` is used by many other
Java programs; add it yourself if you want it (the Bedrock edition is in).

**Any fullscreen app** (off by default). Asks Windows whether a fullscreen app
owns the screen (`SHQueryUserNotificationState`: exclusive Direct3D fullscreen
or a borderless fullscreen window). The game is reported as `Fullscreen app`.
It also triggers for fullscreen videos and presentations. A known game, when
one is running, wins over this generic label.

## Settings saved from the GUI

The Extensions page reads and writes the settings through the daemon
(`GET`/`PUT /api/v1/ext/game-companion/config`). Saved settings go to
`%LOCALAPPDATA%\Geng-fi\data\extensions\game-companion\config.json` and
**override** `[extensions.game-companion]` in `config.toml`. Delete that file to
go back to `config.toml` only.

## What the companion does

When a watched game appears (or a fullscreen app, in that mode), the companion
applies the **on start** policy:

| setting | default | effect |
|---|---|---|
| `volume` | unset | set an absolute volume (0-100); takes precedence over `duck_percent` |
| `duck_percent` | `30` | lower the current volume by this percentage (70 → 49) |
| `show_overlay` | `false` | show the in-game mini player |
| `resume_playback` | `false` | start playing if paused with a track loaded |
| `equalizer` | `"competitive"` | equalizer preset while the game runs (`"competitive"`, `"low_volume"`, `"vocal"`...); unset keeps your equalizer |
| `keep_my_equalizer` | `true` | if your own equalizer is on, it stays on: the preset only replaces an equalizer that is off |

Changing your equalizer during a game always wins: the game preset is dropped
until the next game. The Equalizer card says when a game preset is playing and
has a **Use my equalizer in game** button.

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

Current state: `GET /api/v1/ext/game-companion/status` (the old `/ext/deadlock/...` path is gone; use the new id)

```json
{
  "running": { "game": "Deadlock", "since_ms": 1764412345000, "applied": { "...": "what was changed" } },
  "running_for_secs": 754,
  "games": [{ "name": "Deadlock", "processes": ["deadlock.exe"], "enabled": true }, "..."],
  "detect_fullscreen": false,
  "policy": {
    "on_start": { "volume": null, "duck_percent": 30, "show_overlay": false, "resume_playback": false },
    "on_stop": { "restore_volume": true, "hide_overlay": true, "pause": false }
  },
  "poll_secs": 3
}
```

`running` is `null` when no watched game is running.

## Why it is safe with anti-cheats (Trusted Mode, VAC, Vanguard, EAC...)

Anti-cheats block software that **injects into the game process** or reads its
memory. Geng-fi never does that:

- **No injection.** Geng-fi loads nothing into the game. No DLLs, no
  hooks, no graphics-API (DirectX/Vulkan) interception.
- **No memory reading.** Game detection asks Windows for the list of process
  *names* (a ToolHelp snapshot, the same list Task Manager shows), and the
  fullscreen mode only asks the shell for its notification state. The game
  process is never opened.
- **No input hooks.** Hotkeys use `RegisterHotKey`, the standard Windows API
  for global shortcuts. Geng-fi installs no low-level keyboard or mouse hooks and
  never reads game input.
- **The overlay is our own window.** The mini player is an ordinary top-most,
  transparent window owned by `geng-fi-service`. Windows composites it above the game.
  The game is not modified and is unaware of it. It never takes focus, so your
  mouse and keyboard stay in the game.
- **No game data taken.** Geng-fi never reads match state out of a game. The
  only match state it knows is what CS2 and Dota 2 *send* through Valve's own
  Game State Integration, once you set it up (see below).

Because of this design, the overlay is only visible over **borderless or
windowed** games. Drawing inside an exclusive-fullscreen game would require
injecting into it, and that is exactly what Geng-fi refuses to do.

> Geng-fi is not affiliated with Valve. Nobody can guarantee how any anti-cheat
> will behave in the future. Geng-fi limits itself to standard,
> non-invasive Windows features that many apps use (Discord, OBS, Spotify).

## Match-aware volume: CS2, Dota 2 and League of Legends

Counter-Strike 2 and Dota 2 can report their state to other programs through
Valve's official **Game State Integration** (GSI), the feature SteelSeries GG,
Medal and RGB keyboards use. With it, the music follows the match:

| moment | music |
|---|---|
| CS2: round live and you're alive | lowered by `duck_percent` (50 % by default) |
| CS2: buy time, round over, dead or spectating, warmup, end of match | back to normal |
| Dota 2: game in progress, your hero alive | lowered |
| Dota 2: hero dead, game paused, draft, pre-game horn | back to normal |
| main menu | normal, match over |

Set it up once per game in the GUI: **Extensions → Game companion →
Match-aware volume → Set up**. Geng-fi finds the game in your Steam libraries
and writes `gamestate_integration_gengfi.cfg` into its `cfg` folder (CS2:
`game\csgo\cfg`, Dota 2: `game\dota\cfg\gamestate_integration`). The file tells
the game to post its state to Geng-fi's local API (`127.0.0.1`) along with a
GSI-only key; **Remove** deletes it. Restart the game after setting it up.

- **Dota 2** only reads these files when started with `-gamestateintegration`:
  Steam → right-click Dota 2 → Properties → Launch options.
- Moving the volume yourself during the action leaves it alone until the end of
  the match; moving it during a calm moment sets the new "normal" level.
- If the game stops posting for 30 s (crash, closed), the music comes back.
- Works on top of the game mode above: the game mode volume is the "normal"
  level, and the companion still restores your own volume when the game closes.
- If Geng-fi's API ever moves to another port, the installed files are
  rewritten at the next start.
- The file never holds the API token. Its key (random, made once, kept in
  `<data>/extensions/game-companion/gsi_secret`) only lets a program post game
  states, which is all `POST /api/v1/ext/game-companion/gsi` accepts without
  the API token. Files written by older versions, which carried the API token,
  are rewritten at the next start.
- Settings: `[extensions.game-companion.match_volume]` (`enabled`,
  `duck_percent`, `league`), or the switches and slider in the GUI.
- HTTP: `GET /api/v1/ext/game-companion/gsi` (games found / set up, last state
  received), `PUT .../gsi/install` and `.../gsi/uninstall` with
  `{"game": "cs2"}` or `{"game": "dota2"}`.

### League of Legends: nothing to set up

While a match runs, the League game client serves read-only match data on
`https://127.0.0.1:2999/liveclientdata/`: Riot's official, documented
[Live Client Data API](https://developer.riotgames.com/docs/lol#game-client-api),
the one Riot-approved apps use. It needs no file and no launch option, so
League works as soon as the match starts.

| moment | music |
|---|---|
| your champion is alive | lowered by `duck_percent` |
| you're dead, waiting to respawn | back to normal |
| the nexus has fallen (end screen) | back to normal |
| spectating, Teamfight Tactics | normal |

- Geng-fi reads `/allgamedata` once per poll (every 3 s by default), only while
  `League of Legends.exe` runs. It only reads: it never sends anything to the
  game, never opens its process and never reads its memory, so it is safe with
  Vanguard.
- The game uses a certificate signed by Riot's own authority, so Geng-fi skips
  the certificate check for this loopback address only. The request never
  leaves your PC and carries nothing secret.
- Turn it off with `league = false` under
  `[extensions.game-companion.match_volume]`, or the League switch in the GUI.

## Voice chat: lower only the music while friends talk

Discord's own "attenuation" lowers every other app while someone talks, the
game included, so you lose footsteps exactly when your team calls them out.
With **Extensions → Game companion → Voice chat** on, Geng-fi lowers only the
music while someone talks in Discord, TeamSpeak or Mumble, then brings it back
once they are quiet.

- The music goes down after about 80 ms of voice (short clicks and
  notification sounds are ignored) and comes back after 700 ms of silence, so
  it doesn't pump between words. Both changes are smooth fades.
- `level_percent` (35 % by default) is the music level while someone talks, on
  the same scale as the volume slider. Your volume itself never changes: the
  slider, the saved session and the game mode volume stay yours.
- `sensitivity` (0 to 100, 50 by default) sets how quiet a voice can be and
  still count: raise it if quiet friends don't lower the music, lower it if
  other sounds from the voice app (a shared stream, a soundboard) do.
- `apps` lists the executables listened to: `Discord.exe`, `DiscordPTB.exe`,
  `DiscordCanary.exe`, `ts3client_win64.exe`, `TeamSpeak.exe` and `mumble.exe`
  by default. Add a client like `Vesktop.exe` in the config file.
- How it works: every 50 ms Geng-fi reads the output level of those apps'
  audio sessions through the public Windows Core Audio API, the same meter the
  Windows volume mixer shows. Nothing is recorded or captured, no process is
  opened, and the game is never touched. Listening only runs while the switch
  is on.
- The GUI shows who is talking ("Someone is talking in Discord").
  `GET /api/v1/ext/game-companion/status` has the same in `voice`
  (`enabled`, `talking`, `app`).
- Off by default. It works with or without a game running.

```toml
[extensions.game-companion.voice]
enabled = true
level_percent = 35   # music level while someone talks, in % of the volume
sensitivity = 50     # 0..100, higher reacts to quieter voices
apps = ["Discord.exe", "ts3client_win64.exe", "mumble.exe", "Vesktop.exe"]
```

## Hotkeys

Global hotkeys work while the game has focus. Bindings map an action to a key
combination in `config.toml`:

```toml
[hotkeys.bindings]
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
  `VolumeUp`, `VolumeDown`, `VolumeMute` (usable without modifiers). While the
  Windows media controls run (`[tray] media_controls = true`, the default), the
  bare media keys bound to `toggle_play`, `next`, `previous` and `stop` are left
  to Windows instead of being registered.
- Actions: `play`, `pause`, `toggle_play`, `stop`, `next`, `previous`,
  `seek_forward`, `seek_backward`, `volume_up`, `volume_down`, `toggle_mute`,
  `toggle_shuffle`, `cycle_repeat`, `toggle_like`, `overlay_toggle`,
  `overlay_show`, `overlay_hide`, `overlay_interactive`, `show_window`,
  `shutdown`.
- A registered hotkey belongs to Geng-fi system-wide: the game no longer receives
  that combination. Pick combinations your games do not use. Keys like `F13`-`F24`
  (often available as extra mouse or keyboard buttons) are ideal.
- If another program already owns a combination, Geng-fi logs it and keeps the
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
accent = "#a78bfa"      # default: the Ghost violet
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
`%LOCALAPPDATA%\Geng-fi\data\runtime.json`. In PowerShell:

```powershell
$rt = Get-Content "$env:LOCALAPPDATA\Geng-fi\data\runtime.json" | ConvertFrom-Json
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
It interpolates the progress bar locally and reconnects automatically if Geng-fi
restarts.

| parameter | values | default |
|---|---|---|
| `theme` | `card` (artwork + details), `compact` (small pill), `bar` (full-width strip) | `card` |
| `scale` | `0.5` - `4` | `1` |
| `accent` | hex colour without `#`, e.g. `1db954` | `a78bfa` (Ghost violet) |
| `hide_paused` | `1` to fade out while paused | off |
| `align` | `left` / `right` | `left` |

Suggested source sizes: `card` 460×140, `compact` 360×80, `bar` 1920×56
(at scale 1).

If you prefer OBS **text and image sources**, use the `now-playing`
extension: it keeps `now_playing.txt`, `now_playing.json` and `cover.jpg` up to
date. The GUI (Extensions → Now playing files) shows the folder, opens it, and
walks you through the OBS setup (see also [EXTENSIONS.md](EXTENSIONS.md)).

## Second screen

Open `/overlay?token=…&theme=card&scale=2` in a full-screen browser window on a
second monitor or tablet for a large now-playing display, or `/remote?token=…`
for a touch remote.

## Configuration examples

Default behaviour (every known game, duck by 30 %, show the overlay):

```toml
[extensions.game-companion]
# nothing needed
```

Only some known games, plus your own, and any fullscreen app:

```toml
[extensions.game-companion]
disabled_presets = ["roblox", "gta5"]
detect_fullscreen = true
games = [{ name = "My game", processes = ["mygame.exe"] }]
```

Your games only, fixed in-game volume, pause when you stop playing:

```toml
[extensions.game-companion]
detect_known_games = false
games = [
  { name = "Deadlock", processes = ["deadlock.exe"] },
  { name = "Minecraft", processes = ["javaw.exe"] },
]

[extensions.game-companion.on_start]
volume = 25
show_overlay = true
resume_playback = true

[extensions.game-companion.on_stop]
restore_volume = true
hide_overlay = true
pause = true
```

Music without the overlay, ducked by half:

```toml
[extensions.game-companion.on_start]
duck_percent = 50
show_overlay = false
```

Disable all game handling: remove `game-companion` from `[extensions] enabled`,
or turn off both detection modes:

```toml
[extensions.game-companion]
detect_known_games = false
detect_fullscreen = false
games = []
```

Old `[extensions.deadlock]` tables (and `"deadlock"` in `extensions.enabled`)
are still read as `game-companion`. When both tables exist, the new one wins.

React to game sessions from a script (`scripts/game.rhai`):

```rhai
fn on_game_state(game, running) {
    if running { notify("GL HF in " + game); }
}
```

## Deadlock

The companion started as the Deadlock companion, and Deadlock remains a
first-class preset (`deadlock.exe`, id `deadlock`).

- Deadlock's launcher includes Valve's **Trusted Mode** machinery, the same one
  CS2 uses. Geng-fi only lists process names and draws its own window, which
  is compatible with it.
- Deadlock has no Game State Integration (verified), so the match-aware volume
  (CS2 and Dota 2 only) isn't possible for it yet.
- Run it in **borderless** or **windowed** mode to see the overlay.
