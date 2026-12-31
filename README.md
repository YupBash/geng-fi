<p align="center">
  <img src="assets/banner.png" alt="Geng-fi logo: a pixel-art head with headphones" width="100%">
</p>

<h1 align="center">Geng-fi</h1>

<p align="center">
  <b>YouTube Music for Windows, made for gaming.</b><br>
  No ads, even without Premium. Light: no browser, no Electron. Your music goes down when a game starts.
</p>

<p align="center">
  <a href="https://github.com/YupBash/geng-fi/releases/latest/download/geng-fi.exe"><img alt="Download geng-fi.exe" src="https://img.shields.io/badge/Download-geng--fi.exe-A78BFA?style=for-the-badge&logo=windows&logoColor=white&labelColor=120B22"></a>
  <a href="https://github.com/YupBash/geng-fi/releases/latest/download/geng-fi.apk"><img alt="Download geng-fi.apk" src="https://img.shields.io/badge/Download-geng--fi.apk-A78BFA?style=for-the-badge&logo=android&logoColor=white&labelColor=120B22"></a>
  <a href="#macos-and-linux"><img alt="macOS and Linux" src="https://img.shields.io/badge/macOS%20%26%20Linux-one%20line-A78BFA?style=for-the-badge&logo=apple&logoColor=white&labelColor=120B22"></a>
</p>

<p align="center">
  <a href="https://yupbash.github.io/geng-fi/">Website</a> · <a href="https://github.com/YupBash/geng-fi/releases/latest">Releases</a> · <a href="#questions">Questions</a>
</p>

<p align="center">
  <a href="https://github.com/YupBash/geng-fi/releases/latest"><img alt="Latest version" src="https://img.shields.io/github/v/release/YupBash/geng-fi?label=version&style=flat-square&color=C4B5FD&labelColor=120B22"></a>
  <a href="https://github.com/YupBash/geng-fi/releases"><img alt="Downloads" src="https://raw.githubusercontent.com/YupBash/geng-fi/badges/downloads.svg"></a>
  <img alt="Windows 10 and 11" src="https://img.shields.io/badge/Windows-10%20%7C%2011-C4B5FD?style=flat-square&labelColor=120B22">
  <a href="https://github.com/YupBash/geng-fi/actions/workflows/ci.yml"><img alt="Build" src="https://img.shields.io/github/actions/workflow/status/YupBash/geng-fi/ci.yml?branch=main&label=build&style=flat-square&color=C4B5FD&labelColor=120B22"></a>
  <img alt="Made with Rust" src="https://img.shields.io/badge/made%20with-Rust-C4B5FD?style=flat-square&labelColor=120B22">
  <a href="LICENSE"><img alt="MIT license" src="https://img.shields.io/badge/license-MIT-C4B5FD?style=flat-square&labelColor=120B22"></a>
</p>

<p align="center">
  <img src="assets/screenshots/now-playing.png" alt="Geng-fi playing a song with synced lyrics" width="92%">
</p>

Geng-fi is a free, open-source YouTube Music app for the Windows desktop. It plays YouTube Music in its own small window, without a browser tab, and you can sign in to get your playlists, likes, library and history.

I made it because I listen to music while I play. Geng-fi is written in Rust, so it stays light while a game runs, and it knows when a game starts: it lowers the music, and in CS2, Dota 2 and League of Legends it even follows the match.

## Why Geng-fi

<table>
<tr>
<td width="33%" valign="top">🚫 <b>No ads, no Premium</b><br>Geng-fi plays the audio itself, so YouTube's ads never load. Works with the window closed too.</td>
<td width="33%" valign="top">🪶 <b>Light</b><br>A native app written in Rust. No browser, no Electron.</td>
<td width="33%" valign="top">🎮 <b>Made for games</b><br>The music goes down when a game starts, and follows the match in CS2, Dota 2 and League.</td>
</tr>
<tr>
<td valign="top">🎙️ <b>Hear your friends</b><br>Only the music goes down while someone talks in Discord, TeamSpeak or Mumble.</td>
<td valign="top">🛡️ <b>Safe with anti-cheat</b><br>Never touches the game: no injection, no memory reading. Fine with VAC, Vanguard and EAC.</td>
<td valign="top">💜 <b>Free and open</b><br>MIT license, no account needed, every release built from this repo.</td>
</tr>
</table>

## Install

1. Download [`geng-fi.exe`](https://github.com/YupBash/geng-fi/releases/latest/download/geng-fi.exe). It's a single file, there is nothing to install.
2. Put it in a folder of your choice and run it.
3. Windows SmartScreen will probably say the publisher is unknown, because the exe isn't signed. Click **More info**, then **Run anyway**.

With [Scoop](https://scoop.sh), it's two commands (Scoop then keeps it up to date):

```powershell
scoop bucket add geng-fi https://github.com/YupBash/geng-fi
scoop install geng-fi/geng-fi
```

That's it: search a song and play it. To see your own playlists and likes, sign in from **Settings → Account**.

Geng-fi updates itself. When a new version is out, it installs it as it starts (a small window shows the progress) and opens the new version directly. You can switch this off in **Settings → Updates**.

### Android

Download [`geng-fi.apk`](https://github.com/YupBash/geng-fi/releases/latest/download/geng-fi.apk) on your phone (Android 8 or newer, 64-bit) and open it. Android asks to allow installs from your browser the first time; Geng-fi isn't on the Play Store. From the player, the button at the top right sends the sound to the phone, headphones or a Bluetooth device such as your car. From 0.2.9 the app offers new versions itself (tap Update, then confirm Android's prompt). Step by step on [the website](https://yupbash.github.io/geng-fi/#android).

### macOS and Linux

Open a terminal (on a Mac: Terminal, in Applications → Utilities), paste this line and press Enter:

```sh
curl -fsSL https://github.com/YupBash/geng-fi/releases/latest/download/install.sh | sh
```

On a Mac it puts Geng-fi in Applications (Apple Silicon and Intel, macOS 11 or newer) and opens it. On Linux (x86_64 or ARM64) it adds Geng-fi to the app menu, without root. After that, Geng-fi updates itself like on Windows: when a new version is out, it installs it as it starts and opens it. (A copy it can't replace, such as the app opened straight from Downloads, tells you in **Settings → Updates** instead: run the same line again.)

Rather download it yourself? On a Mac, take [`Geng-fi-mac.zip`](https://github.com/YupBash/geng-fi/releases/latest/download/Geng-fi-mac.zip), open it and drag Geng-fi to Applications. The app isn't signed by Apple, so macOS refuses to open it the first time: go to **System Settings → Privacy & Security** and press **Open Anyway** (the line above avoids this step). On Linux, the `geng-fi-linux-*.tar.gz` files on the [release page](https://github.com/YupBash/geng-fi/releases/latest) hold an `install.sh` to run.

The app speaks English, French, Spanish, German, Portuguese, Italian and Russian. It follows the Windows display language; pick another one in **Settings → Appearance**.

## Screenshots

<table>
  <tr>
    <td width="50%"><img src="assets/screenshots/home.png" alt="Home page with YouTube Music mixes"></td>
    <td width="50%"><img src="assets/screenshots/settings.png" alt="Settings: theme, accent color, in-game overlay, updates"></td>
  </tr>
  <tr>
    <td align="center">Home: YouTube Music's mixes and new releases</td>
    <td align="center">Settings: true black or dark theme, accent color, overlay</td>
  </tr>
  <tr>
    <td width="50%"><img src="assets/screenshots/extensions.png" alt="Game companion settings: known games, volume while playing, equalizer"></td>
    <td width="50%" align="center"><img src="assets/screenshots/overlay.png" alt="In-game overlay with the current lyrics line"><br><br>The in-game overlay: cover, current lyrics line, progress</td>
  </tr>
  <tr>
    <td align="center">Game companion: pick your games and what happens</td>
    <td></td>
  </tr>
</table>

## Everything it does

<table>
<tr><td align="center">🎵</td><td>Search, your library once signed in, <b>synced lyrics</b> (pick another version if they're wrong), gapless, crossfade, 10-band <b>equalizer</b></td></tr>
<tr><td align="center">📥</td><td><b>Import Spotify playlists</b> in the background, with a progress panel</td></tr>
<tr><td align="center">📴</td><td><b>Offline playlists</b>, sleep timer, blocklist, tunable autoplay, <b>listening stats</b></td></tr>
<tr><td align="center">🎮</td><td><b>Game mode</b> for 40+ games or anything fullscreen; <b>match-aware volume</b> in CS2, Dota 2 and League of Legends</td></tr>
<tr><td align="center">🎙️</td><td><b>Voice chat ducking</b>: only the music goes down while friends talk</td></tr>
<tr><td align="center">🖼️</td><td><b>In-game overlay</b> with the cover and the lyrics line (<code>Ctrl+Shift+Alt+O</code>), and a remote page for the Steam overlay or your phone</td></tr>
<tr><td align="center">👥</td><td><b>Listen together</b>: open a room, send its link, everyone hears the same song at the same moment (on Android: join a room)</td></tr>
<tr><td align="center">💬</td><td><b>Discord</b> "Listening to Geng-fi" with a button that opens the song, <b>OBS</b> overlays, <b>Last.fm</b> and <b>ListenBrainz</b> scrobbling</td></tr>
<tr><td align="center">⌨️</td><td>Media keys, Windows media flyout, global hotkeys that work in games, mini player (<code>Ctrl+M</code>), shortcuts list on <code>?</code></td></tr>
<tr><td align="center">🛠️</td><td>Local HTTP API, Rhai scripts, hooks, extensions in Rust, and <code>geng-fi-cli.exe</code></td></tr>
</table>

Details: [game companion](docs/GAME-COMPANION.md) · [extensions and API](docs/EXTENSIONS.md)

## Geng-fi or the YouTube Music website?

| | YouTube Music website (free) | Geng-fi |
|---|:---:|:---:|
| Ads | Yes | **No** |
| Keeps playing with the window closed | Only while the browser stays open | **Yes** |
| Runs without a browser | No | **Yes** |
| Lowers the music in games | No | **Yes** |
| CS2 / Dota 2 / League match-aware volume | No | **Yes** |
| In-game overlay with lyrics | No | **Yes** |
| Discord status | No | **Yes** |
| Last.fm and ListenBrainz scrobbling | No | **Yes** |
| Import Spotify playlists | No | **Yes** |
| Media keys and Windows media flyout | Yes | **Yes** |
| Your playlists, likes and library | Yes | **Yes**, once signed in |

## Questions

**Is it really free, with no ads?** Yes. Geng-fi is free and open source, and you won't hear ads, with or without Premium. It doesn't run YouTube's player, it downloads the audio of the song and plays it.

**Do I need an account or YouTube Music Premium?** No. Search and playback work without signing in. Signing in adds your playlists, likes, library and history.

**Does it have lyrics?** Yes, synced lyrics that scroll with the song. They come from LRCLIB, a free lyrics database. You can turn them off in Settings → Playback.

**Is it an official YouTube Music app?** No. Google doesn't make a Windows program for YouTube Music, only the website and its installable web app. Geng-fi is an independent client for the same service.

**Is it safe with anti-cheat?** It never touches the game: the overlay is a separate window, CS2 and Dota 2 send match info through Valve's official Game State Integration, and League of Legends through Riot's official Live Client Data API.

**Where is the overlay? I don't see it.** It's off by default. Turn it on in Settings → In-game overlay, or press `Ctrl+Shift+Alt+O`. Games in exclusive fullscreen hide every other window, so use borderless or windowed mode.

**Windows says the app is unknown. Is it a virus?** No. The exe isn't signed, because a certificate costs money, so SmartScreen doesn't know it yet. Every release is built from the code in this repo, and you can build it yourself (see below).

**Can I bring my Spotify playlists?** Yes. In Library → Playlists, press "Import from Spotify or a list" and paste the playlist link. Spotify's public page gives the first 100 songs; for longer playlists, export a CSV with [Exportify](https://exportify.app) and paste it instead. Creating the playlist needs you to be signed in; otherwise the songs can go straight to the queue.

**Does it scrobble to Last.fm?** Yes, and to ListenBrainz. Connect them in Settings → Scrobbling. A song counts once you've heard half of it or 4 minutes, like on Last.fm. If you're offline, the listens wait and are sent later.

**Mac or Linux?** Yes, see [macOS and Linux](#macos-and-linux). On Linux, Geng-fi needs a desktop with OpenGL and sound (PipeWire or PulseAudio), which any usual install has.

**Something doesn't work?** [Report a problem](https://github.com/YupBash/geng-fi/issues/new/choose): a short form asks what happened and which version (Settings → Updates). Any language is fine. On Windows, the logs in `%LOCALAPPDATA%\Geng-fi\data\logs` help a lot. Ideas go there too.

**Does it send anything about me?** No. To count how many people use Geng-fi, it sends a random ID made on your PC, its version, and whether music is playing, every few minutes while it runs. It never sends your account, your name or what you listen to. You can turn it off in Extensions → Anonymous usage count. Details are in [docs/USAGE-STATS.md](docs/USAGE-STATS.md).

<details>
<summary><b>Signing in, data folders and shortcuts</b></summary>

<br>

Sign in: Settings → Account → "Sign in with …" (your default browser when it is Chrome, Edge, Brave, Vivaldi or Opera). A separate window of that browser opens with a new, empty profile, so your usual browser data (session, passwords) is never read: you sign in to Google there once. Once YouTube Music shows up, it closes on its own. Geng-fi keeps that window's profile, so signing in again later is one click: the window opens already signed in and closes by itself. Signing out deletes it. Geng-fi then has a session of its own, which your usual browser can't end. If that doesn't work, the same menu has manual options (browser headers or a cookies.txt file): copy them from a private window and close it afterwards, because headers copied from your everyday window stop working as soon as that browser renews its cookies. If YouTube ends the session anyway, Geng-fi tells you and keeps it until you sign in again. Your account cookies are encrypted with Windows DPAPI and stay on your PC.

Folders: settings are in `%APPDATA%\Geng-fi\config` (`config.toml` explains every option), data in `%LOCALAPPDATA%\Geng-fi\data` and caches in `%LOCALAPPDATA%\Geng-fi\cache`. Set `GENGFI_HOME` to keep everything in one folder instead.

| In the window | |
|---|---|
| `Space` | Play / pause |
| `Ctrl+F` or `/` | Search |
| `Ctrl+←` / `Ctrl+→` | Previous / next song |
| `Shift+←` / `Shift+→` | Back / forward 10 seconds |
| `Ctrl+↑` / `Ctrl+↓` | Volume |
| `Ctrl+L` | Like |
| `Ctrl+Q` | Queue |
| `Ctrl+M` | Mini player |

| Anywhere in Windows, even in a game | |
|---|---|
| `Ctrl+Shift+Alt+↑` / `↓` | Volume |
| `Ctrl+Shift+Alt+O` | Show / hide the overlay |
| `Ctrl+Shift+Alt+I` | Make the overlay clickable, to move it |

</details>

<details>
<summary><b>How it works</b></summary>

<br>

```
   geng-fi window     geng-fi-cli     OBS · phone · Steam overlay     your scripts
          \               |                     |                        /
           +------ local HTTP API (127.0.0.1 + token) and live events ------+
                                       |
                             the Geng-fi service
     engine & queue · YouTube Music backend · audio pipeline · Windows integration
```

`geng-fi.exe` is both the window and the background service: when you open it, it starts a second copy of itself with `--service`, and that copy does the playing. The window is just a remote control.

There's no embedded browser and no async runtime. Audio is fetched in small HTTP range requests into a file on disk, and only about 400 ms of decoded sound sits in memory.

</details>

<details>
<summary><b>Building from source</b></summary>

<br>

```powershell
cargo build --release
target\release\geng-fi.exe
cargo test --workspace
```

The tests run offline, against saved YouTube responses, mocks and a silent audio output.

The code is split into crates: `gengfi-model` holds the shared types, `gengfi-innertube` and `gengfi-ytm` talk to YouTube Music, `gengfi-audio` loads, decodes and plays the sound, `gengfi-core` is the player engine, `gengfi-api` and `gengfi-client` are the local API, `gengfi-win` covers Windows integration, `gengfi-deadlock` and `gengfi-extensions` are the built-in extensions, and `gengfi-daemon`, `gengfi-gui` and `gengfi-cli` are the programs. Notes on how YouTube Music's API was worked out are in [docs/research/FINDINGS.md](docs/research/FINDINGS.md).

The screenshots in this README come from `scripts\screenshots.ps1`, which runs a clean, signed-out copy of Geng-fi.

To publish a release, raise `version` in `Cargo.toml`, commit, then run `scripts\release.ps1`. It builds the exe, tags the version and uploads `geng-fi.exe` to GitHub Releases, and installed copies update themselves at their next start.

</details>

---

<p align="center">
  <sub>Made by <a href="https://yupbash.vip">BASH</a>.</sub><br>
  <sub>Geng-fi is an unofficial YouTube Music client. It is not affiliated with, endorsed by or connected to Google or YouTube. YouTube Music is a trademark of Google LLC.</sub>
</p>
