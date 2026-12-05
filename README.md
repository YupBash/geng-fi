<p align="center">
  <img src="assets/banner.png" alt="Geng-fi, a YouTube Music desktop app for Windows" width="100%">
</p>

<h1 align="center">Geng-fi: YouTube Music desktop app for Windows</h1>

<p align="center">
  A small YouTube Music player for Windows that I use while gaming.<br>
  It takes about 25 MB of RAM and lowers the music when a game or a round starts.
</p>

<p align="center">
  <a href="https://github.com/YupBash/geng-fi/releases/latest"><img alt="Downloads" src="https://img.shields.io/github/downloads/YupBash/geng-fi/total?label=downloads&style=for-the-badge&color=A78BFA&labelColor=120B22"></a>
  <img alt="Windows 10 and 11" src="https://img.shields.io/badge/Windows-10%20%7C%2011-C4B5FD?style=for-the-badge&labelColor=120B22">
  <img alt="Rust" src="https://img.shields.io/badge/made%20with-Rust-C4B5FD?style=for-the-badge&labelColor=120B22">
</p>

Geng-fi is a free, open-source YouTube Music app for the Windows desktop. It plays YouTube Music without a browser tab, with no ads and in the background, even without Premium. It can sign in to your own account for your playlists, likes, library and history. It's written in Rust, so it stays light while a game is running.

## Download

Get [`geng-fi.exe`](https://github.com/YupBash/geng-fi/releases/latest/download/geng-fi.exe). It is a single file with nothing to install: put it in a folder of your choice and run it.

The first time, Windows SmartScreen will probably say the publisher is unknown, because the exe isn't signed. Click "More info", then "Run anyway". Every release is built from the code in this repo.

To see your playlists, likes and history, sign in from Settings → Account. You can search and play without an account.

Geng-fi checks for a new release each time it starts. If there is one, it downloads it in the background and you get it the next time you open the app. You can switch this off in Settings → Updates.

## Features

Playback:
- search, albums, artists, playlists, library, likes and history
- gapless playback, crossfade, a 10-band equalizer and volume normalization
- synced lyrics
- sleep timer, a shuffle that keeps the same artist from playing twice in a row, and a blocklist
- autoplay you can tune: Balanced, Familiar, Discover, Popular or Deep cuts
- offline playlists: press "Keep offline" on a playlist and it plays without a connection
- local listening stats (top artists and songs, per day and per game)
- SponsorBlock, to skip the talking parts of music videos
- media keys, the Windows volume flyout, the lock screen and the Game Bar media widget

The window is optional. Close it while you play and the music keeps going in the background.

## In games

When a game starts (Deadlock, CS2, Valorant, League, Fortnite, Apex, or anything fullscreen), Geng-fi lowers the volume, and puts it back when the game closes.

In CS2 and Dota 2 it can go further, using Valve's Game State Integration: the music drops during live rounds and comes back during buy time, when you die, and when the game is paused.

There is also a small now-playing overlay for games in borderless or windowed mode. It's a separate click-through window. Geng-fi never injects anything into the game, never reads its memory and doesn't hook your keyboard, so it's fine with VAC, Trusted Mode, Vanguard and EAC.

Discord shows "Listening to Geng-fi" on your profile, with the cover and a progress bar. You can turn it off in Extensions.

For streaming, there's an OBS overlay page, a remote you can open on your phone, and now-playing text files.

More in [docs/GAME-COMPANION.md](docs/GAME-COMPANION.md).

## Extensions and scripting

You can extend Geng-fi in Rust, with Rhai scripts, or from any language through its local HTTP API and event stream. The built-in extensions are documented in [docs/EXTENSIONS.md](docs/EXTENSIONS.md).

There's also a command-line remote, `geng-fi-cli.exe`, attached to each release:

```powershell
geng-fi-cli search "daft punk" --play 1
geng-fi-cli vol +5
geng-fi-cli events --json
```

## How it works

```
   geng-fi window     geng-fi-cli     OBS · phone · Steam overlay     your scripts
          \               |                     |                        /
           +------ local HTTP API (127.0.0.1 + token) and live events ------+
                                       |
                             the Geng-fi service
     engine & queue · YouTube Music backend · audio pipeline · Windows integration
```

`geng-fi.exe` is both the window and the background service: when you open it, it starts a second copy of itself with `--service`, and that copy does the playing. The window is just a remote control.

There's no embedded browser and no async runtime. Audio is fetched in small HTTP range requests into a file on disk, and only about 400 ms of decoded sound sits in memory. Your account cookies are encrypted with Windows DPAPI and stay on your PC.

Geng-fi is an unofficial YouTube Music client, not affiliated with Google or YouTube.

## Questions

**Is this an official YouTube Music app?** No. Google doesn't make a Windows program for YouTube Music, only the website and its installable web app. Geng-fi is an independent client for the same service.

**Do I need an account or YouTube Music Premium?** No. Search and playback work without signing in. Signing in adds your playlists, likes, library and history.

**Will I hear ads without Premium?** No. Geng-fi doesn't run YouTube's web player: it downloads the song's audio itself and plays it, so the ads YouTube Music normally inserts are never loaded. Playing with the window closed or the screen locked also works without Premium.

**Is it safe with anti-cheat?** It never touches the game: the overlay is a separate window, and CS2 and Dota 2 send match info through Valve's official Game State Integration.

**Mac or Linux?** Not for now. Geng-fi runs on Windows 10 and 11.

**Does it send anything about me?** No. To count how many people use Geng-fi, it sends a random ID made on your PC, its version, and whether music is playing, every few minutes while it runs. It never sends your account, your name or what you listen to. You can turn it off in Extensions → Anonymous usage count. Details are in [docs/USAGE-STATS.md](docs/USAGE-STATS.md).

<details>
<summary>Signing in, data folders and shortcuts</summary>

Sign in: Settings → Account → "Sign in with browser". A separate browser window opens with a new, empty profile, so your usual browser data is never read. Once you're signed in to Google, it closes on its own. If that doesn't work, the same menu has manual options (browser headers or a cookies.txt file).

Folders: settings are in `%APPDATA%\Geng-fi\config` (`config.toml` explains every option), data in `%LOCALAPPDATA%\Geng-fi\data` and caches in `%LOCALAPPDATA%\Geng-fi\cache`. Set `GENGFI_HOME` to keep everything in one folder instead.

Shortcuts in the window: `Space` play/pause, `Ctrl+F` search, `Ctrl+←/→` previous/next, `Ctrl+↑/↓` volume, `Ctrl+L` like, `Ctrl+Q` queue, `Ctrl+M` mini player. Anywhere in Windows: `Ctrl+Shift+Alt+↑/↓` volume and `Ctrl+Shift+Alt+O` for the overlay.

</details>

## Building

```powershell
cargo build --release
target\release\geng-fi.exe
cargo test --workspace
```

The tests run offline, against saved YouTube responses, mocks and a silent audio output.

The code is split into crates: `gengfi-model` holds the shared types, `gengfi-innertube` and `gengfi-ytm` talk to YouTube Music, `gengfi-audio` loads, decodes and plays the sound, `gengfi-core` is the player engine, `gengfi-api` and `gengfi-client` are the local API, `gengfi-win` covers Windows integration, `gengfi-deadlock` and `gengfi-extensions` are the built-in extensions, and `gengfi-daemon`, `gengfi-gui` and `gengfi-cli` are the programs. Notes on how YouTube Music's API was worked out are in [docs/research/FINDINGS.md](docs/research/FINDINGS.md).

To publish a release, raise `version` in `Cargo.toml`, commit, then run `scripts\release.ps1`. It builds the exe, tags the version and uploads `geng-fi.exe` to GitHub Releases, and installed copies update themselves at their next start.
