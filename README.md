<p align="center">
  <img src="assets/banner.png" alt="Geng-fi logo: a pixel-art head with headphones" width="100%">
</p>

<h1 align="center">Geng-fi</h1>

<p align="center">
  <b>YouTube Music for Windows, made for gaming.</b><br>
  No ads, even without Premium. About 25 MB of RAM. Your music goes down when a game starts.
</p>

<p align="center">
  <a href="https://github.com/YupBash/geng-fi/releases/latest/download/geng-fi.exe"><img alt="Download geng-fi.exe" src="https://img.shields.io/badge/Download-geng--fi.exe-A78BFA?style=for-the-badge&logo=windows&logoColor=white&labelColor=120B22"></a>
</p>

<p align="center">
  <a href="https://github.com/YupBash/geng-fi/releases/latest"><img alt="Latest version" src="https://img.shields.io/github/v/release/YupBash/geng-fi?label=version&style=flat-square&color=C4B5FD&labelColor=120B22"></a>
  <a href="https://github.com/YupBash/geng-fi/releases"><img alt="Downloads" src="https://img.shields.io/github/downloads/YupBash/geng-fi/total?label=downloads&style=flat-square&color=C4B5FD&labelColor=120B22"></a>
  <img alt="Windows 10 and 11" src="https://img.shields.io/badge/Windows-10%20%7C%2011-C4B5FD?style=flat-square&labelColor=120B22">
  <img alt="Made with Rust" src="https://img.shields.io/badge/made%20with-Rust-C4B5FD?style=flat-square&labelColor=120B22">
  <a href="LICENSE"><img alt="MIT license" src="https://img.shields.io/badge/license-MIT-C4B5FD?style=flat-square&labelColor=120B22"></a>
</p>

<p align="center">
  <img src="assets/screenshots/now-playing.png" alt="Geng-fi playing a song with synced lyrics" width="92%">
</p>

Geng-fi is a free, open-source YouTube Music app for the Windows desktop. It plays YouTube Music in its own small window, without a browser tab, and you can sign in to get your playlists, likes, library and history.

I made it because I listen to music while I play. Geng-fi is written in Rust, so it stays light while a game runs, and it knows when a game starts: it lowers the music, and in CS2, Dota 2 and League of Legends it even follows the match.

## Why Geng-fi

|  |  |
|---|---|
| **No ads, no Premium needed** | Geng-fi doesn't run YouTube's web player. It fetches the song's audio and plays it itself, so the ads YouTube Music normally inserts are never loaded. Playing with the window closed or the screen locked works without Premium too. |
| **Light** | About 25 MB of RAM. No embedded browser, no Electron. |
| **Made for games** | The music goes down when a game starts and comes back when it closes. In CS2 and Dota 2 it drops during live rounds and comes back during buy time, when you die and on pauses. In League of Legends it comes back while you wait to respawn. |
| **Safe with anti-cheat** | It never touches the game: no injection, no memory reading, no keyboard hook. Fine with VAC, Vanguard and EAC. |
| **Synced lyrics** | Lyrics follow the song, line by line, in the app and in the in-game overlay. |
| **Free and open** | MIT license, no account required, every release built from this repo. |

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

### Listening

- Search songs, albums, artists, playlists and videos
- Your library when signed in: playlists, liked songs, albums, artists, history
- **Import from Spotify**: paste a Spotify playlist, album or song link (or a CSV export, or a list of "Artist - Title" lines) in **Library → Playlists** and Geng-fi finds every song on YouTube Music and makes a playlist of it, or plays it right away
- **Scrobbling** to **Last.fm** and **ListenBrainz** (Settings → Scrobbling)
- **Synced lyrics** that scroll with the song (from LRCLIB)
- Gapless playback, crossfade and volume normalization
- 10-band **equalizer** with presets (Bass boost, Vocal, Rock, Electronic, Competitive...)
- **Autoplay you can tune**: Balanced, Familiar, Discover, Popular or Deep cuts
- **Offline playlists**: press "Keep offline" on a playlist and it plays without a connection
- **Sleep timer**
- A shuffle that keeps the same artist from playing twice in a row
- A **blocklist** for artists and songs you never want to hear
- **SponsorBlock**: skips the talking parts of music videos
- Optional Opus audio (better sound at the same size)
- Your listening **stats**: top artists and songs, per day and per game
- A **mini player** (`Ctrl+M`) and a queue panel (`Ctrl+Q`)

### On Windows

- Media keys, the Windows volume flyout, the lock screen and the Game Bar media widget (`Win+G`)
- Close the window and the music keeps playing; an icon stays in the notification area
- Global hotkeys that work in every app, even in a game: `Ctrl+Shift+Alt+↑/↓` for the volume
- True black theme for OLED screens, or dark; pick an accent color or let it follow the cover

### In games

- **Game mode**: lowers the music when a game starts (40 games known out of the box: Deadlock, CS2, Dota 2, Valorant, League of Legends, Fortnite, Apex, Overwatch 2, Rocket League, Marvel Rivals, PUBG, Rainbow Six Siege, Call of Duty, Battlefield 6, The Finals, Tarkov, Rust, Helldivers 2, World of Warcraft, Path of Exile, Minecraft Bedrock, osu!, Genshin Impact and more; any game you add, or anything fullscreen) and puts it back when it closes
- **Match-aware volume in CS2 and Dota 2**, through Valve's official Game State Integration. One click in Geng-fi sets it up (Dota 2 also needs the `-gamestateintegration` launch option)
- **Match-aware volume in League of Legends**, through Riot's official Live Client Data API, with nothing to set up: the music comes back while you're dead and when the nexus falls
- A **Competitive** equalizer while you play, which turns down the music where footsteps and voice chat are. If you turned on your own equalizer, it stays on in game
- An **in-game overlay**: a small click-through card with the cover, the current lyrics line and the progress bar. It's off by default: turn it on in **Settings → In-game overlay**, or show it anytime with `Ctrl+Shift+Alt+O`. It works in borderless and windowed mode.
- A remote control page for the **Steam overlay browser** (`Shift+Tab`) or your phone

More in [docs/GAME-COMPANION.md](docs/GAME-COMPANION.md).

### Streaming and Discord

- Discord shows **"Listening to Geng-fi"** with the cover, the song and a progress bar (turn it off in Extensions)
- An **OBS overlay** page with three styles (card, compact pill, full-width bar)
- Now-playing text files and cover image for OBS text and image sources

### For tinkerers

- A local HTTP API with a live event stream, usable from any language
- **Rhai scripts** (examples: game volume, night volume, skip artists, sleep timer) and **hooks** that run programs on events
- Extensions in Rust
- `geng-fi-cli.exe`, a command-line remote attached to each release:

```powershell
geng-fi-cli search "daft punk" --play 1
geng-fi-cli vol +5
geng-fi-cli events --json
```

The extensions are documented in [docs/EXTENSIONS.md](docs/EXTENSIONS.md).

## Geng-fi or the YouTube Music website?

| | YouTube Music website (free) | Geng-fi |
|---|:---:|:---:|
| Ads | Yes | **No** |
| Keeps playing with the window closed | Only while the browser stays open | **Yes** |
| Memory used | A full browser tab | **About 25 MB** |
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

**Mac or Linux?** Not for now. Geng-fi runs on Windows 10 and 11.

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
  <sub>Geng-fi is an unofficial YouTube Music client. It is not affiliated with, endorsed by or connected to Google or YouTube. YouTube Music is a trademark of Google LLC.</sub>
</p>
