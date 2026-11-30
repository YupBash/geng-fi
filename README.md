# Geng-fi

**Music player lightweight.** A YouTube Music client for Windows, written in Rust, built to
play music in the background while you game, with very little RAM. Its mascot is a small
mischievous violet ghost holding a music note (an original character, drawn in code:
`crates/gengfi-gui/src/theme/logo.rs`).

> Geng-fi was called Legato before. The old data folders (`%APPDATA%\Legato`,
> `%LOCALAPPDATA%\Legato`) are moved to `Geng-fi` on first start, so your session and settings are
> kept, and `LEGATO_HOME` is still honored.

- **Headless daemon** (`geng-fi-service`, ~25 MB working set when idle and ~37 MB while playing,
  measured on a debug build) holds the engine, audio, YouTube backend, local API and extensions.
- **Desktop GUI** (`gengfi`, egui). It is a client of the daemon, so you can close it
  while gaming and the music keeps playing.
- **CLI** (`geng-fi-cli`) for scripts, Stream Deck, AutoHotkey...
- **Autoplay tuner** (Settings → Playback → Autoplay): Balanced, Familiar (your most played
  artists first, from the local stats), Discover, Popular or Deep cuts (YouTube Music's own
  tuned radios), plus "songs only".
- **Offline playlists**: "Keep offline" on a playlist downloads every song in the background
  (original AAC/Opus stream, no re-encoding); they then play from disk, with or without a
  connection. See [docs/EXTENSIONS.md](docs/EXTENSIONS.md#offline-playlists-kept-offline).
- **Extensions**: Rust trait, Rhai scripts, or any language through the HTTP API + SSE.
- **Game companion** (every game: Deadlock, CS2, Valorant, LoL, Fortnite, Apex... or any
  fullscreen app): auto volume ducking and an overlay that does not inject into the game.

> Third-party client using YouTube's internal API (InnerTube). Not affiliated with Google.
> Use at your own risk; see "Account safety" below.

## Quick start

```powershell
# Build (Rust stable, x86_64-pc-windows-gnu works without Visual Studio)
cargo build --release
# Run the GUI (it starts the daemon automatically)
target\release\geng-fi.exe
# Or headless
target\release\geng-fi-service.exe
target\release\geng-fi-cli.exe search "daft punk" --play 1
```

Data locations: config `%APPDATA%\Geng-fi\config\config.toml` (created on first run,
fully commented; `geng-fi-service --print-default-config` prints it), data/session/logs/token in
`%LOCALAPPDATA%\Geng-fi\data`, caches in `%LOCALAPPDATA%\Geng-fi\cache`.
Set `GENGFI_HOME=<dir>` (or `--home`) for a portable layout.

## Architecture

```
 gengfi (egui GUI)   geng-fi-cli (CLI)   browser / OBS / Steam overlay   your scripts
          \               |                      |                       /
           +--------- local HTTP API (127.0.0.1, token) + SSE events ---+
                                   |
                              geng-fi-service (daemon)
   +----------+-------------+---------------+-----------------+-------------+
   | gengfi-core            | gengfi-ytm    | gengfi-audio    | gengfi-win  |
   | engine, queue, events, | InnerTube     | range loader -> | hotkeys,    |
   | session, extensions,   | transport,    | symphonia AAC ->| tray, GDI   |
   | artwork cache          | auth, stream  | rubato -> cpal  | overlay,    |
   |                        | resolvers     |                 | DPAPI       |
   +------------------------+---------------+-----------------+-------------+
   gengfi-innertube (pure request builders + parsers)  gengfi-api (tiny_http server)
   gengfi-deadlock, gengfi-extensions (built-in extensions)  gengfi-model / gengfi-plugin (contracts)
```

| crate | role |
|---|---|
| `gengfi-model` | contracts: domain types, `Command`, `Event`, service traits, API DTOs, paths |
| `gengfi-plugin` | `Extension` + `Host` traits, test doubles |
| `gengfi-innertube` | InnerTube request bodies + response parsers (no I/O, fixture-tested) |
| `gengfi-ytm` | HTTP transport, visitor data, auth (browser headers, cookies.txt, OAuth), catalog, stream resolvers |
| `gengfi-audio` | disk-backed HTTP range loader, decode, resample, output, audio cache |
| `gengfi-core` | player engine, queue/shuffle/repeat, autoplay radio, prefetch, session restore, extension host, artwork cache |
| `gengfi-api` | local REST + SSE server, `/overlay` and `/remote` web pages |
| `gengfi-client` | blocking API client (GUI, CLI) |
| `gengfi-win` | Win32: hotkeys, tray, Windows media controls (SMTC), overlay window, process list, memory stats, DPAPI |
| `gengfi-deadlock` | Game companion extension (`game-companion`, formerly `deadlock`) |
| `gengfi-extensions` | `now-playing`, `hooks`, `scripts` (Rhai), `discord` (Rich Presence) |
| `gengfi-daemon` / `gengfi-gui` / `gengfi-cli` | binaries `geng-fi-service` / `gengfi` / `geng-fi-cli` |

### RAM strategy
- No async runtime, no WebView: blocking I/O on a few named threads with small stacks.
- Audio is streamed with HTTP `Range` requests into a sparse temp file and read back in small
  chunks; only ~400 ms of decoded audio lives in RAM (lock-free ring buffer). Finished tracks go
  to an LRU disk cache (512 MB default) for instant replays.
- The output device is closed after 30 s of pause.
- Bounded caches everywhere (metadata TTL cache, artwork disk LRU, GUI texture LRU).
- The GUI repaints only on events/input and is optional: close it while gaming.

### Catalog & streams: options considered
| option | used? | notes |
|---|---|---|
| InnerTube `WEB_REMIX` (music.youtube.com) | **yes**, catalog/library | same API as the website; full search/library/playlists |
| InnerTube player, `VISIONOS` / `IOS_PRODUCER` clients | **yes**, streams | direct AAC URLs, no signature deciphering, no throttling (verified 2026-11) |
| yt-dlp subprocess | fallback (if installed) | most robust long term; needs `yt-dlp` on PATH (`winget install yt-dlp.yt-dlp`) |
| YouTube Data API v3 (official) | no | quotas, no streams, no YT Music library/history |
| Embedded WebView | no | hundreds of MB of RAM |

Client constants live in config (`[[youtube.stream_clients]]`) so you can update them without
recompiling when YouTube changes something.

## Signing in to your account

### One click: sign in with your browser (recommended)
GUI: Settings → Account → **Sign in with browser**. CLI: `geng-fi-cli auth login`.

Geng-fi opens a separate Microsoft Edge window (or Google Chrome, then Brave, whichever is
installed) on the Google sign-in page, using a **fresh temporary profile**: your usual browser
profile, passwords and cookies are never read. Sign in there; as soon as music.youtube.com is
reached, Geng-fi reads the YouTube session cookies through the browser's local DevTools endpoint
(`127.0.0.1`, random port), validates them, stores them encrypted, closes the window and deletes
the temporary profile. Cancel at any time (or just close the window); the flow gives up after
10 minutes. It fails cleanly (with a message) when no supported browser is installed or when
remote debugging is disabled by a company policy: then use a manual method below.

### Manual methods (fallback)
**Browser headers** (same method as ytmusicapi):
1. Open a **private window**, sign in at https://music.youtube.com (in the GUI, "Window didn't
   open? Open the page in my browser" opens it in your default browser).
2. F12 → Network tab → filter `browse` → click any request to `music.youtube.com/youtubei/v1/browse`.
3. Copy the **request headers** (Chrome: right-click → Copy → Copy request headers; Firefox: Raw).
4. GUI: Settings → Account → Other methods → Paste browser headers. Or CLI:
   `geng-fi-cli auth headers headers.txt` (then delete the file).
5. Close the private window **without logging out** (logging out invalidates the cookies).

Other alternatives (GUI: Settings → Account → Other methods): `geng-fi-cli auth cookies cookies.txt`
(Netscape export), or experimental OAuth device flow with your own Google Cloud "TV and Limited
Input" client: `geng-fi-cli auth oauth --client-id ... --client-secret ...`.

Credentials are encrypted at rest with Windows DPAPI and never logged.

### Account safety
- Cookies give full access to your Google account: never share them or the `credentials.bin` file.
- Geng-fi rate-limits itself (5 req/s), caches aggressively and resolves streams **without** your
  account, which limits the exposure. Third-party clients are against YouTube's ToS; account action
  is unlikely for personal use, but if in doubt use a secondary account.

## Keyboard & control

Windows media controls (daemon, `[tray] media_controls`, on by default): Geng-fi shows up in the
media flyout of the volume keys, on the lock screen and in the Game Bar **Media** widget (`Win+G`),
with the cover, the title and working play/pause/next/previous buttons and timeline. This also works
over exclusive-fullscreen games, where the overlay cannot be seen. The media keys then go through
Windows, which sends them to the player it considers current (the one that played last).

Global hotkeys (daemon, `[hotkeys.bindings]`): `Ctrl+Shift+Alt+Up/Down` volume,
`Ctrl+Shift+Alt+L` like, `Ctrl+Shift+Alt+O` overlay, `Ctrl+Shift+Alt+I` overlay interactive mode,
and the media keys when `media_controls = false`. They use `RegisterHotKey`, not keyboard hooks.

GUI: `Space` play/pause, `Ctrl+F` or `/` search, `Ctrl+←/→` prev/next, `Ctrl+↑/↓` volume,
`Ctrl+L` like, `Ctrl+Q` queue panel, `Ctrl+M` mini mode, `Alt+←/→` back/forward, `Esc`.

CLI: `geng-fi-cli --help` (status, toggle, next, vol +5, seek 1:23, search, play-id, queue, radio,
auth, overlay, urls, diagnostics, events, shutdown; `--json` for scripts).

## Extensions

See [docs/EXTENSIONS.md](docs/EXTENSIONS.md). Built-in: `game-companion`, `now-playing` (txt/json/cover
files for OBS, explained step by step in the GUI's Extensions page), `discord` ("Listening to Geng-fi"
on your Discord profile, through the local Discord app; on by default, with a switch in the GUI's
Extensions page), `hooks` (run commands on events), `scripts` (Rhai scripts in
`%APPDATA%\Geng-fi\config\scripts`, examples in `extensions/examples`). Extensions can expose HTTP
routes under `/api/v1/ext/<id>/...`. External programs use the REST API + `GET /api/v1/events` (SSE).

## Game companion

See [docs/GAME-COMPANION.md](docs/GAME-COMPANION.md) (with a Deadlock section). Summary:
- It detects known games (13 presets) and your own executables by reading the process list
  only, or any fullscreen app through the shell's notification state. On game start it ducks
  the volume (−30 % by default) and shows the overlay; on exit it restores both.
- Settings live in the GUI: Extensions → Game companion (checkboxes, "Add a game", duck slider,
  overlay switch). They are saved by the daemon and override `config.toml`.
- The overlay is a separate top-most, click-through window that never takes focus: no injection,
  no memory reading, no input hooks, compatible with Valve's Trusted Mode. Visible in
  **borderless / windowed** mode only.
- Alternatives: `geng-fi-cli urls` → `/overlay` page as an OBS browser source or on a second screen,
  `/remote` page in the Steam overlay browser (Shift+Tab) or on your phone.
- CS2 and Dota 2: match-aware volume through Valve's official Game State Integration (set up in one
  click from the GUI): the music goes down during live rounds and comes back during buy time, when you
  die and on pauses. Deadlock has no Game State Integration (verified).

## Development

```powershell
cargo test --workspace      # ~400 tests, offline (fixtures + mocks + null audio)
cargo clippy --workspace --all-targets -- -D warnings
cargo test -p gengfi-ytm -- --ignored live_   # live YouTube checks (network)
```

Toolchain notes (windows-gnu without MSVC): `~/.cargo/config.toml` points `-C dlltool=` at an LLVM
dlltool, and several crates have a `build.rs` linker workaround for raw-dylib import libraries
(documented in `crates/gengfi-daemon/build.rs`). Research notes: `docs/research/FINDINGS.md`.

## Known limitations
- Library/history/account parsers were written without a signed-in fixture: verify with your account.
- Synced lyrics come from LRCLIB; songs it does not know fall back to YouTube Music's plain text.
- Opus (`Prefer Opus`, off by default) uses a young pure-Rust decoder: switch back to AAC if a track glitches.
- Age-restricted videos need yt-dlp + cookies.
- The overlay is not visible over exclusive fullscreen games: use the Game Bar Media widget instead.
- Opening the GUI from the tray starts a new window each time (no single-instance GUI yet).
- On Windows logoff the session is only saved if you quit Geng-fi first.
- The exe files have no embedded icon: this windows-gnu toolchain has no `windres`/`llvm-rc`.
  The window, taskbar, tray and shortcuts still show the ghost (`assets/geng-fi.ico`, generated
  by `GENGFI_WRITE_ICO=1 cargo test -p gengfi-gui ico_asset_is_current`).
