//! geng-fi-cli: command-line remote for the Geng-fi daemon.
//!
//! Talks to `geng-fi-service` exclusively through the local API (`gengfi-client`).
//! Commands that need the daemon start it on demand; `status --no-start`,
//! `shutdown` and `urls --no-start` never do.

mod format;
mod spec;

use clap::{Parser, Subcommand};
use gengfi_client::Client;
use gengfi_client::launch::ensure_daemon;
use gengfi_model::paths::{AppPaths, HOME_ENV};
use gengfi_model::service::OAuthPoll;
use gengfi_model::{
    Command, GengfiError, MediaItem, OverlayAction, PlaylistId, Result, SearchFilter, Track, VideoId, time,
};
use serde::Serialize;
use spec::{SeekSpec, VolumeSpec};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

/// How long to wait for an auto-started daemon.
const START_TIMEOUT: Duration = Duration::from_secs(15);
/// How long `shutdown` waits for the daemon to exit.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(10);

#[derive(Debug, Parser)]
#[command(
    name = "geng-fi-cli",
    version,
    about = "Command-line remote for the Geng-fi daemon (geng-fi-service). Geng-fi: music player lightweight"
)]
struct Cli {
    /// Machine-readable JSON output.
    #[arg(long, global = true)]
    json: bool,
    /// Portable data directory of the daemon (sets GENGFI_HOME).
    #[arg(long, global = true, value_name = "DIR")]
    home: Option<PathBuf>,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Debug, Subcommand)]
enum Cmd {
    /// Show what is playing and the player state.
    Status {
        /// Do not start the daemon if it is not running.
        #[arg(long)]
        no_start: bool,
    },
    /// Resume playback.
    Play,
    /// Pause playback.
    Pause,
    /// Toggle play/pause.
    Toggle,
    /// Next track.
    Next,
    /// Previous track (or restart the current one).
    Prev,
    /// Stop playback.
    Stop,
    /// Seek: +10 / -10 (seconds, relative), 1:23 or 83 (absolute).
    Seek {
        #[arg(allow_hyphen_values = true)]
        target: String,
    },
    /// Volume: 0-100, +5 or -5.
    Vol {
        #[arg(allow_hyphen_values = true)]
        level: String,
    },
    /// Toggle mute.
    Mute,
    /// Like the current track (or remove the like).
    Like,
    /// Toggle shuffle.
    Shuffle,
    /// Cycle repeat (off -> all -> one).
    Repeat,
    /// Search the catalog (numbered results).
    Search {
        /// Search terms.
        #[arg(required = true, num_args = 1..)]
        query: Vec<String>,
        /// songs, videos, albums, artists, playlists, featured, youtube or all.
        #[arg(long, short, default_value = "all")]
        filter: String,
        /// Play result number N (tracks: the remaining track results are queued too).
        #[arg(long, value_name = "N")]
        play: Option<usize>,
    },
    /// Play a video id or a YouTube / YouTube Music URL.
    PlayId { id: String },
    /// Play a playlist (or album playlist) by id.
    Playlist {
        id: String,
        /// Shuffle the playlist.
        #[arg(long)]
        shuffle: bool,
    },
    /// List the queue.
    Queue,
    /// Start a radio from a video id (default: the current track).
    Radio { id: Option<String> },
    /// Sign in / out of YouTube Music.
    Auth {
        #[command(subcommand)]
        action: AuthCmd,
    },
    /// Control the in-game overlay.
    Overlay { action: OverlayCmd },
    /// Print the web overlay and remote-control URLs (they contain the API token).
    Urls,
    /// Memory, audio, cache and network diagnostics.
    Diagnostics,
    /// List extensions and their state.
    Extensions,
    /// Follow the daemon's event stream (Ctrl+C to stop).
    Events,
    /// Sleep timer: minutes (e.g. 30), "end" (end of the current track) or "off".
    Sleep { when: String },
    /// Shuffle the upcoming tracks once.
    ShuffleQueue,
    /// Never play the current track (or its artist) again.
    Block {
        #[arg(value_enum)]
        what: BlockWhat,
    },
    /// List blocked artists and tracks.
    Blocklist,
    /// Unblock entry N of `blocklist`.
    Unblock { number: usize },
    /// Local listening statistics.
    Stats {
        /// week, month, year or all.
        #[arg(long, default_value = "month")]
        range: String,
    },
    /// Stop the daemon (saves the session).
    Shutdown,
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
enum BlockWhat {
    Track,
    Artist,
}

#[derive(Debug, Subcommand)]
enum AuthCmd {
    /// Sign in with a browser window (Edge, Chrome or Brave) and wait until done.
    Login,
    /// Sign in with raw request headers copied from a signed-in browser ("-" = stdin).
    Headers { file: String },
    /// Sign in with a Netscape cookies.txt export.
    Cookies { file: PathBuf },
    /// Sign in with OAuth (device flow) using your own Google Cloud client.
    Oauth {
        #[arg(long)]
        client_id: String,
        #[arg(long)]
        client_secret: String,
    },
    /// Show the sign-in state.
    Status,
    /// Forget the stored credentials.
    Logout,
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
enum OverlayCmd {
    Toggle,
    Show,
    Hide,
    Interactive,
}

impl OverlayCmd {
    fn action(self) -> OverlayAction {
        match self {
            OverlayCmd::Toggle => OverlayAction::Toggle,
            OverlayCmd::Show => OverlayAction::Show,
            OverlayCmd::Hide => OverlayAction::Hide,
            OverlayCmd::Interactive => OverlayAction::ToggleInteractive,
        }
    }
}

/// Output helper honouring `--json`.
struct Out {
    json: bool,
}

impl Out {
    /// Prints `value` as JSON, or `human()` otherwise.
    fn show<T: Serialize>(&self, value: &T, human: impl FnOnce() -> String) -> Result<()> {
        let text = if self.json { serde_json::to_string_pretty(value)? } else { human() };
        let mut stdout = std::io::stdout().lock();
        let _ = writeln!(stdout, "{text}");
        Ok(())
    }

    /// Acknowledges a fire-and-forget command.
    fn ok(&self, message: &str) -> Result<()> {
        self.show(&gengfi_model::api::Ack::OK, || message.to_owned())
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Some(home) = &cli.home {
        let home = std::path::absolute(home).unwrap_or_else(|_| home.clone());
        // SAFETY: single-threaded at this point; an auto-started daemon inherits it.
        unsafe { std::env::set_var(HOME_ENV, home) };
    }
    let out = Out { json: cli.json };
    match run(cli.command, &out) {
        Ok(code) => code,
        Err(e) => {
            if out.json {
                let body = gengfi_model::api::ApiErrorBody { error: e };
                eprintln!("{}", serde_json::to_string(&body).unwrap_or_default());
            } else {
                eprintln!("error: {e}");
            }
            ExitCode::FAILURE
        }
    }
}

fn paths() -> Result<AppPaths> {
    AppPaths::discover()
}

/// Client for the running daemon, starting it when needed.
fn connect() -> Result<Client> {
    ensure_daemon(&paths()?, START_TIMEOUT)
}

/// Client for the running daemon, never starting it.
fn connect_existing() -> Option<Client> {
    paths().ok().and_then(|p| Client::discover_in(&p).ok())
}

fn run(command: Cmd, out: &Out) -> Result<ExitCode> {
    match command {
        Cmd::Status { no_start } => {
            let client = if no_start {
                match connect_existing() {
                    Some(c) => c,
                    None => {
                        out.show(&serde_json::json!({ "running": false }), || "Geng-fi daemon is not running.".into())?;
                        return Ok(ExitCode::from(3));
                    }
                }
            } else {
                connect()?
            };
            let snap = client.state()?;
            out.show(&snap, || format::status(&snap, time::now_ms()))?;
        }
        Cmd::Play => simple(out, "Playing.", |c| c.play())?,
        Cmd::Pause => simple(out, "Paused.", |c| c.pause())?,
        Cmd::Toggle => simple(out, "Toggled play/pause.", |c| c.toggle())?,
        Cmd::Next => simple(out, "Next track.", |c| c.next())?,
        Cmd::Prev => simple(out, "Previous track.", |c| c.previous())?,
        Cmd::Stop => simple(out, "Stopped.", |c| c.stop())?,
        Cmd::Seek { target } => {
            let spec = spec::parse_seek(&target).map_err(GengfiError::invalid)?;
            let client = connect()?;
            match spec {
                SeekSpec::To(ms) => client.seek(ms)?,
                SeekSpec::By(delta) => client.seek_by(delta)?,
            }
            out.ok(&format!("Seek {target}."))?;
        }
        Cmd::Vol { level } => {
            let spec = spec::parse_volume(&level).map_err(GengfiError::invalid)?;
            let client = connect()?;
            match spec {
                VolumeSpec::Set(v) => client.set_volume(v)?,
                VolumeSpec::Change(d) => client.change_volume(d)?,
            }
            out.ok(&format!("Volume {level}."))?;
        }
        Cmd::Mute => command_ok(out, Command::ToggleMute, "Toggled mute.")?,
        Cmd::Like => command_ok(out, Command::ToggleLikeCurrent, "Toggled like on the current track.")?,
        Cmd::Shuffle => command_ok(out, Command::ToggleShuffle, "Toggled shuffle.")?,
        Cmd::Repeat => command_ok(out, Command::CycleRepeat, "Cycled repeat mode.")?,
        Cmd::Search { query, filter, play } => search(out, &query.join(" "), &filter, play)?,
        Cmd::PlayId { id } => {
            let video_id = VideoId::parse_any(&id)
                .ok_or_else(|| GengfiError::invalid(format!("{id:?} is not a video id or YouTube URL")))?;
            connect()?.command(&Command::PlayVideo { video_id: video_id.clone() })?;
            out.ok(&format!("Playing {}.", video_id.as_str()))?;
        }
        Cmd::Playlist { id, shuffle } => {
            let playlist_id = PlaylistId::from_browse_id(id.trim());
            connect()?.command(&Command::PlayPlaylist { playlist_id, start_index: 0, shuffle })?;
            out.ok("Loading the playlist.")?;
        }
        Cmd::Queue => {
            let q = connect()?.queue()?;
            out.show(&q, || format::queue(&q))?;
        }
        Cmd::Radio { id } => {
            let client = connect()?;
            let video_id = match id {
                Some(id) => VideoId::parse_any(&id)
                    .ok_or_else(|| GengfiError::invalid(format!("{id:?} is not a video id or YouTube URL")))?,
                None => client
                    .state()?
                    .current
                    .map(|i| i.track.video_id)
                    .ok_or_else(|| GengfiError::invalid("nothing is playing; pass a video id"))?,
            };
            client.command(&Command::StartRadio { video_id })?;
            out.ok("Starting radio.")?;
        }
        Cmd::Auth { action } => auth(out, action)?,
        Cmd::Overlay { action } => {
            connect()?.overlay(action.action())?;
            out.ok("Overlay updated.")?;
        }
        Cmd::Urls => {
            let client = connect()?;
            let urls = serde_json::json!({ "overlay": client.overlay_url(), "remote": client.remote_url() });
            out.show(&urls, || format!("overlay: {}\nremote:  {}", client.overlay_url(), client.remote_url()))?;
        }
        Cmd::Diagnostics => {
            let d = connect()?.diagnostics()?;
            out.show(&d, || format::diagnostics(&d))?;
        }
        Cmd::Extensions => {
            let list = connect()?.extensions()?;
            out.show(&list, || format::extensions(&list))?;
        }
        Cmd::Events => events(out)?,
        Cmd::Sleep { when } => {
            let (minutes, end_of_track, msg) = match when.trim().to_ascii_lowercase().as_str() {
                "off" | "cancel" | "0" => (None, false, "Sleep timer cancelled.".to_owned()),
                "end" | "track" => (None, true, "Playback will pause at the end of this track.".to_owned()),
                n => match n.parse::<u32>() {
                    Ok(m) if m > 0 => (Some(m), false, format!("Playback will pause in {m} min.")),
                    _ => {
                        return Err(GengfiError::invalid("use a number of minutes, \"end\" or \"off\""));
                    }
                },
            };
            command_ok(out, Command::SetSleepTimer { minutes, end_of_track }, &msg)?
        }
        Cmd::ShuffleQueue => command_ok(out, Command::ShuffleQueue, "Shuffled the upcoming tracks.")?,
        Cmd::Block { what } => {
            let client = connect()?;
            let current = client.state()?.current.ok_or_else(|| GengfiError::invalid("nothing is playing"))?;
            let t = current.track;
            let target = match what {
                BlockWhat::Track => gengfi_model::BlockTarget::Track {
                    video_id: t.video_id.clone(),
                    title: t.title.clone(),
                    artist: t.artist_line(),
                },
                BlockWhat::Artist => {
                    let a = t.artists.first().ok_or_else(|| GengfiError::invalid("this track has no artist"))?;
                    gengfi_model::BlockTarget::Artist { id: a.id.clone(), name: a.name.clone() }
                }
            };
            client.command(&Command::Block { target })?;
            out.show(&serde_json::json!({ "ok": true }), || "Blocked.".into())?;
        }
        Cmd::Blocklist => {
            let list = connect()?.blocklist()?;
            out.show(&list, || format::blocklist(&list))?;
        }
        Cmd::Unblock { number } => {
            let client = connect()?;
            let list = client.blocklist()?;
            let target = format::blocklist_targets(&list)
                .into_iter()
                .nth(number.saturating_sub(1))
                .ok_or_else(|| GengfiError::invalid("no such entry (see `blocklist`)"))?;
            client.command(&Command::Unblock { target })?;
            out.show(&serde_json::json!({ "ok": true }), || "Unblocked.".into())?;
        }
        Cmd::Stats { range } => {
            let range = gengfi_model::StatsRange::parse(&range)
                .ok_or_else(|| GengfiError::invalid("range must be week, month, year or all"))?;
            let report = connect()?.stats(range)?;
            out.show(&report, || format::stats(&report))?;
        }
        Cmd::Shutdown => return shutdown(out),
    }
    Ok(ExitCode::SUCCESS)
}

fn simple(out: &Out, message: &str, f: impl FnOnce(&Client) -> Result<()>) -> Result<()> {
    f(&connect()?)?;
    out.ok(message)
}

fn command_ok(out: &Out, command: Command, message: &str) -> Result<()> {
    connect()?.command(&command)?;
    out.ok(message)
}

fn search(out: &Out, query: &str, filter: &str, play: Option<usize>) -> Result<()> {
    let filter: SearchFilter = spec::parse_filter(filter).map_err(GengfiError::invalid)?;
    let client = connect()?;
    let results = client.search(query, filter, None)?;
    let Some(n) = play else {
        return out.show(&results, || format::search(&results));
    };
    let items = format::result_items(&results);
    let item = n
        .checked_sub(1)
        .and_then(|i| items.get(i))
        .ok_or_else(|| GengfiError::invalid(format!("no result number {n} ({} results)", items.len())))?;
    let command = play_command(item, &items, query);
    let title = item.title().to_owned();
    client.command(&command)?;
    out.show(&serde_json::json!({ "ok": true, "playing": title }), || format!("Playing {title}."))
}

/// Command that plays `item`. For a track, every playable track of the
/// results is queued, starting at `item`.
fn play_command(item: &MediaItem, items: &[&MediaItem], query: &str) -> Command {
    match item {
        MediaItem::Track(chosen) => {
            let tracks: Vec<Track> = items
                .iter()
                .filter_map(|i| match i {
                    MediaItem::Track(t) if t.available => Some(t.clone()),
                    _ => None,
                })
                .collect();
            let start_index = tracks.iter().position(|t| t.video_id == chosen.video_id);
            match start_index {
                Some(start_index) => {
                    Command::PlayTracks { tracks, start_index, origin_title: Some(format!("Search: {query}")) }
                }
                None => Command::PlayVideo { video_id: chosen.video_id.clone() },
            }
        }
        MediaItem::Album(a) => Command::PlayAlbum { album_id: a.id.clone(), start_index: 0, shuffle: false },
        MediaItem::Artist(a) => Command::PlayArtist { artist_id: a.id.clone(), shuffle: true },
        MediaItem::Playlist(p) => Command::PlayPlaylist { playlist_id: p.id.clone(), start_index: 0, shuffle: false },
    }
}

fn read_input(file: &str) -> Result<String> {
    if file == "-" {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s)?;
        Ok(s)
    } else {
        Ok(std::fs::read_to_string(file)?)
    }
}

fn auth(out: &Out, action: AuthCmd) -> Result<()> {
    match action {
        AuthCmd::Login => browser_login(out),
        AuthCmd::Headers { file } => {
            let headers = read_input(&file)?;
            let st = connect()?.login_headers(&headers)?;
            out.show(&st, || format::auth(&st))
        }
        AuthCmd::Cookies { file } => {
            let cookies = std::fs::read_to_string(&file)?;
            let st = connect()?.login_cookies(&cookies)?;
            out.show(&st, || format::auth(&st))
        }
        AuthCmd::Oauth { client_id, client_secret } => {
            let client = connect()?;
            let code = client.oauth_start(&client_id, &client_secret)?;
            eprintln!("Open {} and enter the code {}", code.verification_url, code.user_code);
            let deadline = Instant::now() + Duration::from_secs(code.expires_in_secs.max(30));
            let interval = Duration::from_secs(code.interval_secs.clamp(1, 30));
            while Instant::now() < deadline {
                std::thread::sleep(interval);
                match client.oauth_poll()? {
                    OAuthPoll::Pending => continue,
                    OAuthPoll::Done { status } => {
                        return out.show(&status, || format::auth(&status));
                    }
                    OAuthPoll::Expired => {
                        return Err(GengfiError::auth("the code expired; run the command again"));
                    }
                    OAuthPoll::Denied => return Err(GengfiError::auth("access was denied")),
                }
            }
            Err(GengfiError::auth("the code expired; run the command again"))
        }
        AuthCmd::Status => {
            let st = connect()?.auth_status()?;
            out.show(&st, || format::auth(&st))
        }
        AuthCmd::Logout => {
            connect()?.logout()?;
            out.ok("Signed out.")
        }
    }
}

/// Runs the one-click browser sign-in and waits for it, printing progress on stderr.
fn browser_login(out: &Out) -> Result<()> {
    use gengfi_model::service::BrowserLoginPhase;
    let client = connect()?;
    let started = client.browser_login_start().map_err(|e| {
        if e.kind == gengfi_model::ErrorKind::Unsupported {
            let hint = "Alternatives: `geng-fi-cli auth headers <file>` or `geng-fi-cli auth cookies <file>`.";
            GengfiError::new(e.kind, format!("{}\n{hint}", e.message))
        } else {
            e
        }
    })?;
    let browser = started.browser.clone().unwrap_or_else(|| "browser".to_owned());
    eprintln!("Sign in to Google in the {browser} window that opened.");
    eprintln!("When YouTube Music has loaded, close that window or press Enter here (Ctrl+C to stop waiting).");
    // Enter = "Done". EOF (no console) never finishes the flow.
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        let mut line = String::new();
        if std::io::stdin().read_line(&mut line).is_ok_and(|n| n > 0) {
            let _ = done_tx.send(());
        }
    });
    let mut last_message = started.message.clone();
    let deadline = Instant::now() + Duration::from_secs(11 * 60);
    while Instant::now() < deadline {
        if done_rx.recv_timeout(Duration::from_millis(1000)).is_ok() {
            eprintln!("Closing the {browser} window…");
            client.browser_login_finish()?;
        }
        let st = client.browser_login_status()?;
        if st.message != last_message {
            if let Some(m) = &st.message {
                eprintln!("{m}");
            }
            last_message = st.message.clone();
        }
        match st.state {
            BrowserLoginPhase::WaitingForUser | BrowserLoginPhase::Idle => continue,
            BrowserLoginPhase::Done => {
                let status = match st.status {
                    Some(s) => s,
                    None => client.auth_status()?,
                };
                return out.show(&status, || format::auth(&status));
            }
            BrowserLoginPhase::Cancelled => {
                return Err(GengfiError::new(
                    gengfi_model::ErrorKind::Cancelled,
                    st.message.unwrap_or_else(|| "sign-in cancelled".into()),
                ));
            }
            BrowserLoginPhase::Failed => {
                return Err(GengfiError::auth(st.message.unwrap_or_else(|| "browser sign-in failed".into())));
            }
        }
    }
    let _ = client.browser_login_cancel();
    Err(GengfiError::auth("the browser sign-in timed out"))
}

fn events(out: &Out) -> Result<()> {
    let client = connect()?;
    let mut stdout = std::io::stdout().lock();
    for event in client.events()? {
        let event = event?;
        let line = if out.json { serde_json::to_string(&event)? } else { format::event(&event) };
        if writeln!(stdout, "{line}").and_then(|()| stdout.flush()).is_err() {
            break; // stdout closed (e.g. piped into `head`)
        }
        if matches!(event, gengfi_model::Event::Shutdown) {
            break;
        }
    }
    Ok(())
}

fn shutdown(out: &Out) -> Result<ExitCode> {
    let Some(client) = connect_existing() else {
        out.show(&serde_json::json!({ "running": false }), || "Geng-fi daemon is not running.".into())?;
        return Ok(ExitCode::SUCCESS);
    };
    client.shutdown()?;
    let deadline = Instant::now() + SHUTDOWN_WAIT;
    while Instant::now() < deadline {
        if client.health().is_err() {
            out.ok("Geng-fi daemon stopped.")?;
            return Ok(ExitCode::SUCCESS);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err(GengfiError::internal("the daemon acknowledged the shutdown but is still answering"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn parses_hyphen_values_and_flags() {
        let cli = Cli::try_parse_from(["geng-fi-cli", "vol", "-5"]).unwrap();
        assert!(matches!(cli.command, Cmd::Vol { level } if level == "-5"));
        let cli = Cli::try_parse_from(["geng-fi-cli", "seek", "-10", "--json"]).unwrap();
        assert!(cli.json && matches!(cli.command, Cmd::Seek { target } if target == "-10"));
        let cli =
            Cli::try_parse_from(["geng-fi-cli", "search", "daft", "punk", "--filter", "songs", "--play", "1"]).unwrap();
        assert!(
            matches!(cli.command, Cmd::Search { query, filter, play: Some(1) } if query.join(" ") == "daft punk" && filter == "songs")
        );
        let cli = Cli::try_parse_from(["geng-fi-cli", "status", "--no-start"]).unwrap();
        assert!(matches!(cli.command, Cmd::Status { no_start: true }));
        let cli = Cli::try_parse_from(["geng-fi-cli", "overlay", "interactive"]).unwrap();
        assert!(matches!(cli.command, Cmd::Overlay { action: OverlayCmd::Interactive }));
        let cli = Cli::try_parse_from(["geng-fi-cli", "auth", "login"]).unwrap();
        assert!(matches!(cli.command, Cmd::Auth { action: AuthCmd::Login }));
        let cli =
            Cli::try_parse_from(["geng-fi-cli", "auth", "oauth", "--client-id", "a", "--client-secret", "b"]).unwrap();
        assert!(matches!(cli.command, Cmd::Auth { action: AuthCmd::Oauth { .. } }));
    }

    #[test]
    fn playing_a_track_result_queues_the_other_tracks() {
        let t = |id: &str| MediaItem::Track(gengfi_plugin_free_track(id));
        let album = MediaItem::Album(gengfi_model::AlbumSummary {
            id: "MPREb_x".into(),
            title: "A".into(),
            ..Default::default()
        });
        let (a, b, c) = (t("aaaaaaaaaaa"), t("bbbbbbbbbbb"), t("ccccccccccc"));
        let items = vec![&a, &album, &b, &c];
        match play_command(&b, &items, "q") {
            Command::PlayTracks { tracks, start_index, .. } => {
                assert_eq!(tracks.len(), 3);
                assert_eq!(start_index, 1);
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(matches!(play_command(&album, &items, "q"), Command::PlayAlbum { .. }));
    }

    fn gengfi_plugin_free_track(id: &str) -> Track {
        Track { video_id: VideoId::new(id), title: id.into(), available: true, ..Default::default() }
    }
}
