<p align="center">
  <img src="assets/banner.svg" alt="Geng-fi, music player lightweight" width="100%">
</p>

<p align="center">
  <b>YouTube Music for people who game.</b><br>
  A tiny Windows player that stays out of your way, sips RAM, and turns the music down when the round goes live.
</p>

<p align="center">
  <a href="https://github.com/YupBash/geng-fi/releases/latest"><img alt="Download" src="https://img.shields.io/github/v/release/YupBash/geng-fi?label=download&style=for-the-badge&color=A78BFA&labelColor=120B22"></a>
  <img alt="Windows 10/11" src="https://img.shields.io/badge/Windows-10%20%7C%2011-C4B5FD?style=for-the-badge&labelColor=120B22">
  <img alt="Rust" src="https://img.shields.io/badge/made%20with-Rust-C4B5FD?style=for-the-badge&labelColor=120B22">
  <a href="LICENSE"><img alt="MIT license" src="https://img.shields.io/badge/license-MIT-C4B5FD?style=for-the-badge&labelColor=120B22"></a>
</p>

<p align="center">
  <a href="#-get-it">Get it</a> ·
  <a href="#-what-it-does">What it does</a> ·
  <a href="#-while-you-play">While you play</a> ·
  <a href="#-under-the-hood">Under the hood</a> ·
  <a href="#-build-it-yourself">Build</a>
</p>

---

## 👻 Get it

1. Download **[`geng-fi.exe`](https://github.com/YupBash/geng-fi/releases/latest/download/geng-fi.exe)** (one file, nothing to install).
2. Put it wherever you like (a `Geng-fi` folder in Documents works great) and double-click it.
3. Search a song, press play. Sign in to your YouTube Music account from **Settings → Account** to get your playlists, likes and history.

Geng-fi **updates itself**: at each start it quietly checks this page for a new release, downloads it in
the background and uses it the next time you open it. You can turn that off (and back on) in
**Settings → Updates**.

> Windows SmartScreen may warn about an unknown publisher the first time: click **More info → Run anyway**.
> The whole source code is here, and every release is built from it.

## 🎧 What it does

<table>
<tr>
<td width="50%" valign="top">

**A real player, featherweight**
- Search, albums, artists, playlists, your library, likes and history
- Gapless playback, crossfade, 10-band equalizer, loudness normalization
- Synced lyrics, in the app and on the overlays
- Sleep timer, smart shuffle that spreads artists out, blocklist
- About **25 MB of RAM** idle; close the window and it keeps playing

</td>
<td width="50%" valign="top">

**Tuned to you**
- **Autoplay tuner**: Balanced, Familiar, Discover, Popular or Deep cuts
- **Offline playlists**: press *Keep offline*, listen without a connection
- **Local stats**: your top artists and songs, by day and by game
- SponsorBlock skips the non-music parts of music videos
- Windows media keys, lock screen and Game Bar media widget

</td>
</tr>
</table>

## 🎮 While you play

- **Game mode** for Deadlock, CS2, Valorant, League, Fortnite, Apex, or any fullscreen app: the
  volume goes down when the game starts and comes back when it closes.
- **Match-aware volume** for **CS2** and **Dota 2**, through Valve's official Game State Integration:
  quieter during live rounds, back up for buy time, when you die and on pauses.
- **Overlay**: a small click-through now-playing card on top of borderless games. No injection, no
  memory reading, no input hooks: safe with VAC, Trusted Mode, Vanguard and EAC.
- **Discord**: *Listening to Geng-fi* on your profile, with the cover and a progress bar. On by
  default, one switch to turn it off.
- **OBS and second screens**: a browser-source overlay, a phone remote and now-playing text files.

Details: [docs/GAME-COMPANION.md](docs/GAME-COMPANION.md).

## 🧩 Make it yours

Extensions in Rust, sandboxed **Rhai** scripts, or any language through the local HTTP API and its
live event stream. The built-in ones (game companion, Discord status, offline playlists, OBS files,
hooks) are documented in [docs/EXTENSIONS.md](docs/EXTENSIONS.md).

```powershell
geng-fi-cli search "daft punk" --play 1
geng-fi-cli vol +5
geng-fi-cli events --json     # every player event, live
```

## 🔧 Under the hood

```
   geng-fi window     geng-fi-cli     OBS · phone · Steam overlay     your scripts
          \               |                     |                        /
           +------ local HTTP API (127.0.0.1 + token) and live events ------+
                                       |
                             the Geng-fi service
     engine & queue · YouTube Music backend · audio pipeline · Windows integration
```

- One download, two roles: `geng-fi.exe` is the window, and it starts itself again as the
  background service (`geng-fi.exe --service`) that actually plays. Close the window while gaming:
  the music goes on.
- No browser engine, no async runtime: a few small threads, streams read in small HTTP ranges into a
  disk-backed buffer, only ~400 ms of decoded audio in memory.
- Your account cookies are encrypted with Windows DPAPI and never leave your PC.

> Geng-fi is an independent, unofficial client of YouTube Music. It is not affiliated with Google or
> YouTube. Use it for personal listening.

<details>
<summary><b>Signing in, data folders, keyboard shortcuts</b></summary>

**Sign in**: Settings → Account → *Sign in with browser*. A separate browser window opens on a fresh,
temporary profile (your usual browser is never read); sign in to Google and it closes by itself.
Manual methods (browser headers, cookies.txt) are in the same menu.

**Folders**: settings in `%APPDATA%\Geng-fi\config` (`config.toml`, fully commented), data in
`%LOCALAPPDATA%\Geng-fi\data`, caches in `%LOCALAPPDATA%\Geng-fi\cache`. Set `GENGFI_HOME` for a
portable install.

**Shortcuts**: `Space` play/pause · `Ctrl+F` search · `Ctrl+←/→` previous/next · `Ctrl+↑/↓` volume ·
`Ctrl+L` like · `Ctrl+Q` queue · `Ctrl+M` mini player. Global: `Ctrl+Shift+Alt+↑/↓` volume,
`Ctrl+Shift+Alt+O` overlay.

</details>

## 🛠 Build it yourself

```powershell
cargo build --release            # Rust stable, Windows
target\release\geng-fi.exe
cargo test --workspace           # offline tests: fixtures, mocks, silent audio
```

The workspace is split into small crates: `gengfi-model` (contracts), `gengfi-innertube` and
`gengfi-ytm` (YouTube Music), `gengfi-audio` (loader, decoders, DSP, output), `gengfi-core` (engine),
`gengfi-api` / `gengfi-client` (local API), `gengfi-win` (Windows integration), `gengfi-deadlock`
and `gengfi-extensions` (built-in extensions), and the `gengfi-daemon`, `gengfi-gui` and `gengfi-cli`
programs. Research notes: [docs/research/FINDINGS.md](docs/research/FINDINGS.md).

**Publishing a release** (updates everyone): bump `version` in `Cargo.toml`, then run
`scripts\release.ps1`. It builds, tags `vX.Y.Z` and uploads `geng-fi.exe` to GitHub Releases, where
every copy of Geng-fi picks it up at its next start.

## 💜 License

[MIT](LICENSE). The ghost is an original character, drawn in code
(`crates/gengfi-gui/src/theme/logo.rs`, exported as [`assets/logo.svg`](assets/logo.svg)).
