# Verified research findings (2026-11-29)

Everything below was **verified on this machine** on 2026-11-29 (live unauthenticated
requests from a Belgian IP, local builds) unless marked *unverified*. This is the
spec the implementation follows. Raw material: `innertube_player_clients.js`
(client constants copied from yt-dlp master, 2026-11-19) and
`symphonia06_decode_probe.rs` (compiled + ran against a real itag 140 file).

## Toolchain
- Rust 1.100.1 stable, host `x86_64-pc-windows-gnu`. No MSVC, no C compiler:
  only pure-Rust crates (TLS = `native-tls`/SChannel). `~/.cargo/config.toml`
  sets `-C dlltool=` to an LLVM dlltool (copy of `llvm-ar.exe`) for `raw-dylib`.
- This full dependency set **compiled** on that toolchain (probe project):
  symphonia 0.6.1 (`aac`,`isomp4`,`mkv`,`opt-simd`), symphonia-opus 0.1.3 (pure Rust Opus),
  cpal 0.18.2, rubato 5.1.0, rtrb 0.4.1, ringbuf 0.6.0, ureq 3.5.2 (`native-tls`,`gzip`,`json`,`socks-proxy`),
  tiny_http 0.12.0, eframe/egui/egui_extras 0.37.0 (eframe `glow`,`default_fonts`,`clipboard`),
  egui-phosphor 0.14.0, image 0.25.10 (`jpeg`,`png`,`webp`), rhai 1.27.0 (`sync`,`serde`),
  toml 1.2.3, directories 6.0.0, crossbeam-channel 0.5.17, parking_lot 0.13.0, tracing 0.1.44,
  tracing-subscriber 0.3.23 (`env-filter`), tracing-appender 0.2.5, thiserror 2.0.21, anyhow 1.0.105,
  sha1 0.11.0, sha1_smol 1.0.1, base64 0.23.1, fastrand 2.5.0, url 2.5.9, percent-encoding 2.3.2,
  httpdate 1.0.3, libloading 0.9.1, clap 4.6.10 (`derive`), windows-sys 0.61.2, windows 0.62.2, souvlaki 0.9.3.
  The probe used `rust-version = "1.95"` (some of these need >= 1.9x).
- APIs changed in these majors — read the source in `~/.cargo/registry/src/*/<crate>-<ver>/`
  before use: **symphonia 0.6** (see probe file), **cpal 0.18** (`UPGRADING.md` in the crate),
  **rubato 5** (README + `src/lib.rs`), **egui/eframe 0.37**, ureq 3.

## InnerTube (music.youtube.com, client WEB_REMIX)
- `POST https://music.youtube.com/youtubei/v1/<endpoint>?prettyPrint=false`, JSON body
  `{"context":{"client":{"clientName":"WEB_REMIX","clientVersion":"1.20261124.13.00","hl":"en","gl":"US"}}, ...}`.
  A **minimal** header set works (Content-Type JSON + a browser User-Agent); also send
  `Origin: https://music.youtube.com`, `X-Goog-Visitor-Id` when known, `X-YouTube-Client-Name: 67`,
  `X-YouTube-Client-Version`. Responses are brotli/gzip: request `Accept-Encoding: gzip` only
  (ureq decodes gzip).
- Regular YouTube (WEB client, for `SearchFilter::YoutubeVideos`):
  `POST https://www.youtube.com/youtubei/v1/search`, clientName `WEB`, clientVersion `2.20261125.00.00`, X-YouTube-Client-Name 1.
- **EU consent:** `GET https://music.youtube.com/` from Belgium answers **302 → consent page**.
  `GET https://music.youtube.com/?hl=en&ucbcb=1` answers 200. The page embeds
  `ytcfg.set({...})` with `INNERTUBE_CLIENT_VERSION`, `INNERTUBE_API_KEY`, `GL`, `HL`.
- **Visitor data:** take it from `responseContext.visitorData` of an InnerTube answer (about 90 characters),
  not from the page. On 2026-12-25 the page had no `VISITOR_DATA` any more, only `EOM_VISITOR_DATA` (same
  value in `INNERTUBE_CONTEXT.client.visitorData`), a token of 568 characters. On a Windows PC the player
  refused it with "not a bot", even brand new, while a short one was accepted from the same IP; on a Mac
  the same day it still accepted both. So the bootstrap sends a `FEmusic_home` browse without visitor data
  and keeps the one of the answer; anything over 256 characters is dropped, also from the saved state.
- **A bot check burns the visitor** (same PC, same day): with a brand new visitor the player refused
  `tfvG0TIE5js` (VISIONOS and IOS_PRODUCER) and accepted `ghEpW5vgCJc`, but after that one refusal the same
  visitor was refused for `ghEpW5vgCJc` too. From a Mac, three new visitors out of three played both songs. So a refused visitor is dropped at once, also from the saved state; the song is tried once more with
  a new one, then left to yt-dlp for 5 minutes; at most 6 new visitors are asked for per minute.
- The client version changes often: scrape it at startup (cache ~1 day), fallback to the constant above.
- Continuations (all verified 200):
  - search (filtered) → query params `&ctoken=<tok>&continuation=<tok>&type=next` on `search`, body = context only.
  - playlist (`browse`) → body `{"continuation": tok}` **or** the ctoken query-param form.
  - home (`browse`) → body `{"continuation": tok}`.
  - `next` (radio) → body `{"playlistId":..., "isAudioOnly":true, "enablePersistentPlaylistPanel":true, "tunerSettingValue":"AUTOMIX_SETTING_NORMAL", "continuation": tok}`.
- Artist discography: `browse {"browseId":"MPADUC…","params":"ggMIegYIARoCAQI%3D"}` (`artist_albums.json`).
- Search filter params (ytmusicapi): songs `EgWKAQIIAWoMEA4QChADEAQQCRAF`, videos `EgWKAQIQAWoMEA4QChADEAQQCRAF`,
  albums `EgWKAQIYAWoMEA4QChADEAQQCRAF`, artists `EgWKAQIgAWoMEA4QChADEAQQCRAF`,
  community playlists `EgeKAQQoAEABagwQDhAKEAMQBBAJEAU%3D` (URL-decode `%3D` → `=` in JSON bodies),
  featured playlists `EgeKAQQoADgBagwQDhAKEAMQBBAJEAU%3D`, podcasts `EgWKAQJQAWoMEA4QChADEAQQCRAF`,
  episodes `EgWKAQJIAWoMEA4QChADEAQQCRAF`, profiles `EgWKAQJYAWoMEA4QChADEAQQCRAF` (*the last four unverified*).
- Fixtures (sanitized: tracking params + responseContext removed, minified) in
  `crates/gengfi-innertube/tests/fixtures/`: search_all, search_all_fr (hl=fr), search_songs,
  search_songs_continuation, search_videos, search_albums, search_artists, search_playlists,
  suggestions, album, artist, artist_albums, user_channel, playlist, playlist_continuation,
  next, next_continuation, lyrics, home, home_continuation, yt_search (WEB client).
  Labels are localized (`hl=fr` gives "Titre", "Vidéo"...): classify items by
  navigation endpoints / `pageType` / `musicVideoType`, never by label text.

## Stream resolution (verified)
- `POST https://www.youtube.com/youtubei/v1/player?prettyPrint=false` with body
  `{"context":{"client":{<client ctx>,"hl":"en","timeZone":"UTC","utcOffsetMinutes":0}},"videoId":…,"playbackContext":{"contentPlaybackContext":{"html5Preference":"HTML5_PREF_WANTS"}},"contentCheckOk":true,"racyCheckOk":true}`
  and headers `User-Agent: <client UA>`, `X-YouTube-Client-Name: <id>`, `X-YouTube-Client-Version`,
  `Origin: https://www.youtube.com`, `X-Goog-Visitor-Id: <visitor data>` (**required**: without it
  → `LOGIN_REQUIRED "Sign in to confirm you're not a bot"`).
- **VISIONOS** (id 101): `{"clientName":"VISIONOS","clientVersion":"1.02","deviceMake":"Apple","deviceModel":"RealityDevice17,1","userAgent":"Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15","osName":"visionOS","osVersion":"26.5.23O471"}`
  → status OK, direct `url` (no signatureCipher) for itags 139/140 (AAC) and 249/250/251 (Opus);
  `expiresInSeconds` 21540; full itag-140 download with 1 MiB `Range` requests at ~17 MB/s
  (no throttling, no n-param transform needed); a single `Range: bytes=0-` request also works (206, whole file).
  `playerConfig.audioConfig.loudnessDb` absent but `perceptualLoudnessDb` (-6.71) and per-format
  `loudnessDb` (7.29) present. **Recommended primary client.**
- **IOS_PRODUCER** (id 92, `clientVersion 0.147.945`, UA `com.google.ios.youtubeproducer/0.147.945 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)`,
  deviceMake Apple, deviceModel iPhone16,2, osName iPhone, osVersion 18.3.2.22D82): OK, direct urls for
  139/140 only, random-offset ranges work, `playerConfig.audioConfig.loudnessDb` 7.29. **Fallback client.**
- ANDROID_VR: urls returned but **403 after the first 1 MiB** (GVS PO token enforcement) → not usable.
- **Addresses refused halfway** (seen on 2026-12-22; it comes and goes): with some visitor data (5 new ones
  out of 23 one morning, none out of 30 that afternoon), VISIONOS addresses gave the first 1 MiB, then 403,
  just like ANDROID_VR. IOS_PRODUCER addresses for the same visitor data worked to the end. So a 403 before
  `expire` puts the resolver of that address last for 6 h (`StreamResolver::refused`, `ChainResolver`): the
  rest of the song and the next ones come from another resolver. Back on 2026-12-24 (4 visitors out of 6),
  even from the first byte; IOS_PRODUCER made up for it each time. As the visitor data outlives the app, the
  refusals are kept in `<data>/refused_streams.json`. `tests/live_refused.rs` (daemon) shows today's state.
- WEB_REMIX / MWEB / TVHTML5 / TVHTML5_SIMPLY need `signatureTimestamp` from the player JS and
  return ciphered/SABR-only formats → not usable without a JS engine. WEB_EMBEDDED_PLAYER: error.
- Age-restricted video → `LOGIN_REQUIRED "Sign in to confirm your age"` (needs cookies → yt-dlp fallback).
- Format fields: `itag`, `url`, `mimeType` (`audio/mp4; codecs="mp4a.40.2"`), `contentLength` (string),
  `averageBitrate`, `audioSampleRate` (string "44100"), `audioChannels`, `loudnessDb`, `approxDurationMs`.
  The URL carries `expire=<unix>`; 403 from googlevideo = expired/blocked → re-resolve.
- yt-dlp is **not installed**. Fallback resolver invocation (*from docs, unverified here*):
  `yt-dlp -J --no-playlist --no-warnings -f "140/bestaudio[ext=m4a]/bestaudio" [--cookies FILE] -- <id>`
  → JSON `url`, `http_headers`, `filesize`, `format_id`, `acodec`, `asr`, `duration`. Recent yt-dlp needs
  an external JS runtime (deno/node) for YouTube challenges; node 24 is installed here.

## Audio decoding (verified with symphonia 0.6.1, aac + isomp4)
- YouTube itag 140 is fragmented DASH MP4 (`ftyp`, `moov` with `mvex`, `sidx`, then `moof`/`mdat` pairs).
- Full decode of a 3.26 MB / 201.6 s track: 8683 packets, 44100 Hz stereo, **0 errors, 136 ms** (~1500× realtime).
- Opening (probe + reader), seekable source: reads only bytes **0..3072** (+ `seek(End)` for the length).
  Sequential (non-seekable) source works the same way. First 5 s of audio need bytes up to ~98 KB.
- `seek(SeekTo::Time 60 s)` on a seekable source: walks moof headers forward from the start (≈660 KB
  touched in small scattered reads), lands at 59.977 s. A disk-backed sparse loader with on-demand
  range fetch handles this well.
- Decoded peaks reach **1.29**: clamp/soft-clip before output (normalization usually lowers the gain anyway).
- Opus (itag 251, 48 kHz) could be supported later via `symphonia-opus` (pure Rust, compiled).

## Deadlock (Valve)
- Process `deadlock.exe` (Source 2 launcher, pdb `source2launcher_citadel\…\deadlock.pdb`); game dir `game/citadel`.
- **No Game State Integration**: the SteamDB GameTracking dumps of Deadlock's convars/commands contain no
  `gamestate_integration` (CS2 and Dota 2 client binaries do). Companion features must rely on safe process
  detection (ToolHelp snapshot), hotkeys, the local API and external overlays.
- The launcher includes Valve's **Trusted Mode** machinery (`-allow_third_party_software`, `-insecure`,
  `-trusted`, file trust checks), like CS2: software that injects into the game is blocked. A separate
  top-most window drawn by another process (our overlay) is not injection and is unaffected; it is visible
  over **borderless/windowed** games, not over exclusive fullscreen.
