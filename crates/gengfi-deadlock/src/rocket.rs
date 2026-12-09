//! Rocket League's official Stats API.
//!
//! Once `PacketSendRate` and `Port` are set in the game's
//! `TAGame\Config\TAStatsAPI.ini` (section `[TAGame.MatchStatsExporter_TA]`),
//! Rocket League listens on `127.0.0.1:<Port>` (49123 by default) and sends
//! every client the match events as JSON (documented by Psyonix:
//! <https://www.rocketleague.com/developer/stats-api>). Nothing reads the
//! game's memory or touches its process. The game only reads the file at
//! start, so it must be restarted after [`setup`].
//!
//! The stream has no delimiter: JSON objects arrive back to back
//! (`…}{"Event":…`), and `Data` is either an object or an escaped JSON string
//! ([`StreamDecoder`]). [`MatchTracker`] turns the events into a [`Moment`]:
//! `action` while the ball is in play, `calm` during goal replays, pauses
//! and once the match has ended (`MatchEnded`, `PodiumStart`), `idle` when
//! you leave the match (`MatchDestroyed`).
//!
//! [`RocketWatch`] is the reader thread: it connects while the game runs,
//! reconnects with a growing delay and hands the moments over a channel.

use crate::gsi::Moment;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Read;
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Name of the Rocket League preset in [`crate::config::PRESETS`]: the API
/// is only read while that game runs.
pub const GAME_NAME: &str = "Rocket League";
/// The game's default `Port`.
pub const DEFAULT_PORT: u16 = 49123;
/// Section of the Stats API settings.
pub const SECTION: &str = "TAGame.MatchStatsExporter_TA";
/// The settings file the game reads (it then ignores [`DEFAULT_INI_FILE`]).
pub const INI_FILE: &str = "TAStatsAPI.ini";
/// The shipped defaults, read when [`INI_FILE`] does not exist.
pub const DEFAULT_INI_FILE: &str = "DefaultStatsAPI.ini";
/// Steam application id.
pub const STEAM_APPID: u32 = 252950;
/// Steam `installdir` used when the manifest has none.
const STEAM_INSTALLDIR: &str = "rocketleague";
/// `AppName` of Rocket League in the Epic Games launcher manifests.
pub const EPIC_APP_NAME: &str = "Sugar";
/// `PacketSendRate` written when the API is off (updates per second; the
/// events matter here, not the rate).
const PACKET_SEND_RATE: &str = "30";
/// Bytes kept while waiting for the end of a JSON object.
const MAX_PENDING: usize = 1024 * 1024;
/// Largest Epic manifest read.
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

// ---- The event stream -------------------------------------------------------

/// Splits the concatenated JSON stream into `(event, data)` pairs.
#[derive(Debug, Default)]
pub struct StreamDecoder {
    pending: Vec<u8>,
}

impl StreamDecoder {
    /// Feeds bytes read from the socket; returns the complete messages.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<(String, Value)> {
        self.pending.extend_from_slice(bytes);
        let mut out = Vec::new();
        let mut used = 0;
        loop {
            let Some(start) = self.pending[used..].iter().position(|b| *b == b'{') else {
                used = self.pending.len();
                break;
            };
            used += start;
            let mut values = serde_json::Deserializer::from_slice(&self.pending[used..]).into_iter::<Value>();
            match values.next() {
                Some(Ok(value)) => {
                    used += values.byte_offset();
                    out.extend(envelope(value));
                }
                // The rest of the object is still on its way.
                Some(Err(e)) if e.is_eof() => break,
                // Garbage: look for the next object.
                Some(Err(_)) => used += 1,
                None => break,
            }
        }
        self.pending.drain(..used);
        if self.pending.len() > MAX_PENDING {
            self.pending.clear();
        }
        out
    }
}

/// `(event, data)` of a `{"Event": ..., "Data": ...}` envelope; `Data` sent
/// as an escaped JSON string is parsed.
pub fn envelope(value: Value) -> Option<(String, Value)> {
    let event = value["Event"].as_str()?.to_owned();
    let data = match &value["Data"] {
        Value::String(text) => serde_json::from_str(text).unwrap_or(Value::Null),
        other => other.clone(),
    };
    Some((event, data))
}

/// Follows a match through its events.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MatchTracker {
    /// A match is known to be on.
    seen: bool,
    in_play: bool,
    replay: bool,
    paused: bool,
    ended: bool,
}

impl MatchTracker {
    /// Applies one event; returns what the match means for the music now,
    /// or `None` while no match is known.
    pub fn update(&mut self, event: &str, data: &Value) -> Option<Moment> {
        match event {
            "MatchCreated" | "MatchInitialized" => *self = MatchTracker { seen: true, ..MatchTracker::default() },
            "CountdownBegin" | "RoundStarted" => {
                self.seen = true;
                self.in_play = true;
                self.replay = false;
            }
            "GoalScored" => {
                self.seen = true;
                self.in_play = false;
            }
            "GoalReplayStart" | "ReplayCreated" => {
                self.seen = true;
                self.in_play = false;
                self.replay = true;
            }
            "GoalReplayEnd" => self.replay = false,
            "MatchPaused" => self.paused = true,
            "MatchUnpaused" => self.paused = false,
            "MatchEnded" | "PodiumStart" => {
                self.seen = true;
                self.ended = true;
            }
            "MatchDestroyed" => {
                *self = MatchTracker::default();
                return Some(Moment::Idle);
            }
            _ => {
                // Joined while a match was already on (Geng-fi started late).
                if !self.seen {
                    self.seen = true;
                    self.in_play = true;
                }
                if event == "UpdateState" {
                    let game = &data["Game"];
                    if game["bReplay"].as_bool() == Some(true) {
                        self.replay = true;
                        self.in_play = false;
                    }
                    if game["bHasWinner"].as_bool() == Some(true) {
                        self.ended = true;
                    }
                }
            }
        }
        self.moment()
    }

    /// The current moment, `None` while no match is known.
    pub fn moment(&self) -> Option<Moment> {
        if !self.seen {
            None
        } else if self.in_play && !self.replay && !self.paused && !self.ended {
            Some(Moment::Action)
        } else {
            Some(Moment::Calm)
        }
    }
}

// ---- The reader thread ------------------------------------------------------

/// First delay before connecting again.
const RETRY_FIRST: Duration = Duration::from_secs(1);
/// Longest delay between two connection attempts.
const RETRY_MAX: Duration = Duration::from_secs(15);
/// The same moment is sent again this often, so a long round does not look
/// like a silent game.
const REPEAT: Duration = Duration::from_secs(2);
/// Socket read timeout (how fast the thread notices it must stop).
const READ_TIMEOUT: Duration = Duration::from_millis(250);

/// Connection state shown in the status.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct LinkStatus {
    /// Connected to the game right now.
    pub connected: bool,
    /// Port the thread connects to.
    pub port: u16,
}

/// The Stats API reader thread, while Rocket League runs.
pub struct RocketWatch {
    stop: Arc<AtomicBool>,
    link: Arc<Mutex<LinkStatus>>,
    moments: Receiver<Moment>,
    port: u16,
    handle: Option<JoinHandle<()>>,
}

impl RocketWatch {
    /// Starts reading `127.0.0.1:port`.
    pub fn start(port: u16) -> std::io::Result<RocketWatch> {
        let stop = Arc::new(AtomicBool::new(false));
        let link = Arc::new(Mutex::new(LinkStatus { connected: false, port }));
        let (tx, moments) = channel();
        let handle = std::thread::Builder::new().name("rocket-league-stats".into()).spawn({
            let (stop, link) = (stop.clone(), link.clone());
            move || run(port, &stop, &link, &tx)
        })?;
        Ok(RocketWatch { stop, link, moments, port, handle: Some(handle) })
    }

    /// The port read.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Moments received since the last call, oldest first.
    pub fn drain(&self) -> Vec<Moment> {
        self.moments.try_iter().collect()
    }

    pub fn status(&self) -> LinkStatus {
        *self.link.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Stops the thread (within [`READ_TIMEOUT`] or a connection attempt).
    pub fn stop(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for RocketWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Sleeps `total`, waking up early when asked to stop.
fn nap(stop: &AtomicBool, total: Duration) {
    let until = Instant::now() + total;
    while !stop.load(Ordering::Relaxed) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50).min(until.saturating_duration_since(Instant::now())));
    }
}

fn run(port: u16, stop: &AtomicBool, link: &Mutex<LinkStatus>, tx: &Sender<Moment>) {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut retry = RETRY_FIRST;
    while !stop.load(Ordering::Relaxed) {
        if let Ok(stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(500)) {
            tracing::info!("rocket league: connected to the Stats API on port {port}");
            link.lock().unwrap_or_else(PoisonError::into_inner).connected = true;
            retry = RETRY_FIRST;
            let saw_match = read_stream(stream, stop, tx);
            link.lock().unwrap_or_else(PoisonError::into_inner).connected = false;
            tracing::info!("rocket league: Stats API connection closed");
            if saw_match {
                let _ = tx.send(Moment::Idle);
            }
        }
        nap(stop, retry);
        retry = (retry * 2).min(RETRY_MAX);
    }
}

/// Reads until the game closes the connection; returns whether a match was
/// seen (so it can be ended).
fn read_stream(mut stream: TcpStream, stop: &AtomicBool, tx: &Sender<Moment>) -> bool {
    if stream.set_read_timeout(Some(READ_TIMEOUT)).is_err() {
        return false;
    }
    let mut decoder = StreamDecoder::default();
    let mut tracker = MatchTracker::default();
    let mut last: Option<(Moment, Instant)> = None;
    let mut buf = vec![0u8; 16 * 1024];
    while !stop.load(Ordering::Relaxed) {
        let n = match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => continue,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        for (event, data) in decoder.push(&buf[..n]) {
            let Some(moment) = tracker.update(&event, &data) else { continue };
            if last.is_none_or(|(m, at)| m != moment || at.elapsed() >= REPEAT) {
                if tx.send(moment).is_err() {
                    return false;
                }
                last = Some((moment, Instant::now()));
            }
        }
    }
    last.is_some_and(|(m, _)| m != Moment::Idle)
}

// ---- Setting up the game ----------------------------------------------------

/// The value of `key` in `[section]` of an ini text.
pub fn ini_value(text: &str, section: &str, key: &str) -> Option<String> {
    let mut inside = false;
    for line in text.lines() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            inside = name.trim().eq_ignore_ascii_case(section);
        } else if inside
            && let Some((k, v)) = line.split_once('=')
            && k.trim().eq_ignore_ascii_case(key)
        {
            return Some(v.trim().to_owned());
        }
    }
    None
}

/// `text` with `values` set in `[section]`: existing keys replaced in place,
/// missing ones added at the end of the section, the section added when
/// missing. Everything else (and the line endings) is kept.
pub fn set_ini_values(text: &str, section: &str, values: &[(&str, &str)]) -> String {
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let mut done = vec![false; values.len()];
    let mut inside = false;
    let mut section_end = None;
    for (i, line) in lines.iter_mut().enumerate() {
        let trimmed = line.trim();
        if let Some(name) = trimmed.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            inside = name.trim().eq_ignore_ascii_case(section);
            if inside {
                section_end = Some(i + 1);
            }
            continue;
        }
        if !inside {
            continue;
        }
        if !trimmed.is_empty() {
            section_end = Some(i + 1);
        }
        if let Some((k, _)) = trimmed.split_once('=')
            && let Some(j) = values.iter().position(|(key, _)| k.trim().eq_ignore_ascii_case(key))
        {
            *line = format!("{}={}", values[j].0, values[j].1);
            done[j] = true;
        }
    }
    let missing = values.iter().zip(&done).filter(|(_, d)| !**d).map(|((k, v), _)| format!("{k}={v}"));
    match section_end {
        Some(at) => {
            let added: Vec<String> = missing.collect();
            lines.splice(at..at, added);
        }
        None => {
            if lines.last().is_some_and(|l| !l.trim().is_empty()) {
                lines.push(String::new());
            }
            lines.push(format!("[{section}]"));
            lines.extend(missing);
        }
    }
    let mut out = lines.join(eol);
    out.push_str(eol);
    out
}

/// The port the API listens on when `text` (the ini the game reads) turns
/// it on, `None` when it is off.
pub fn configured_port(text: &str) -> Option<u16> {
    let rate: f64 = ini_value(text, SECTION, "PacketSendRate")?.parse().ok()?;
    if rate <= 0.0 {
        return None;
    }
    match ini_value(text, SECTION, "Port") {
        None => Some(DEFAULT_PORT),
        Some(port) => port.parse::<u16>().ok().filter(|p| *p != 0),
    }
}

/// The ini text with the API on: a rate or port already set is kept.
pub fn setup_text(existing: &str) -> String {
    let rate = ini_value(existing, SECTION, "PacketSendRate").filter(|r| r.parse::<f64>().is_ok_and(|r| r > 0.0));
    let port = ini_value(existing, SECTION, "Port")
        .filter(|p| p.parse::<u16>().is_ok_and(|p| p != 0 && p != web_port(existing)));
    let rate = rate.unwrap_or_else(|| PACKET_SEND_RATE.to_owned());
    let port = port.unwrap_or_else(|| DEFAULT_PORT.to_string());
    set_ini_values(existing, SECTION, &[("PacketSendRate", &rate), ("Port", &port)])
}

/// `WebPort` (must differ from `Port`), 0 when not set.
fn web_port(text: &str) -> u16 {
    ini_value(text, SECTION, "WebPort").and_then(|p| p.parse().ok()).unwrap_or(0)
}

/// `<install>\TAGame\Config`.
pub fn config_dir(install: &Path) -> PathBuf {
    install.join("TAGame").join("Config")
}

/// The ini text the game reads in `config_dir` ([`INI_FILE`], or the
/// shipped [`DEFAULT_INI_FILE`] when it is missing).
pub fn effective_ini(config_dir: &Path) -> Option<String> {
    std::fs::read_to_string(config_dir.join(INI_FILE))
        .or_else(|_| std::fs::read_to_string(config_dir.join(DEFAULT_INI_FILE)))
        .ok()
}

/// Rocket League's folder in the Steam `libraries`, if installed there.
pub fn steam_install(libraries: &[PathBuf]) -> Option<PathBuf> {
    crate::gsi::find_app(STEAM_APPID, STEAM_INSTALLDIR, libraries)
}

/// The Epic Games launcher's manifest folder.
pub fn epic_manifest_dir() -> Option<PathBuf> {
    let data = std::env::var_os("ProgramData")?;
    Some(PathBuf::from(data).join("Epic").join("EpicGamesLauncher").join("Data").join("Manifests"))
}

/// The install folder named by an Epic `.item` manifest when it is
/// Rocket League's (complete) install.
pub fn epic_install_from_manifest(text: &str) -> Option<PathBuf> {
    let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    if v["AppName"].as_str() != Some(EPIC_APP_NAME) || v["bIsIncompleteInstall"].as_bool() == Some(true) {
        return None;
    }
    v["InstallLocation"].as_str().filter(|l| !l.trim().is_empty()).map(PathBuf::from)
}

/// Rocket League's folders listed in the Epic manifests of `dir`.
pub fn epic_installs(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("item")) {
            continue;
        }
        let Ok(file) = std::fs::File::open(&path) else { continue };
        let mut text = String::new();
        if file.take(MAX_MANIFEST_BYTES).read_to_string(&mut text).is_err() {
            continue;
        }
        if let Some(install) = epic_install_from_manifest(&text).filter(|p| p.is_dir()) {
            out.push(install);
        }
    }
    out.sort();
    out
}

/// A file [`setup`] changed, to put back with [`undo`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Backup {
    pub path: PathBuf,
    /// Its content before, `None` when Geng-fi created it.
    pub previous: Option<String>,
}

/// Turns the API on in every install's [`INI_FILE`]. Returns the backups of
/// the files changed (files already set up are left alone).
pub fn setup(installs: &[PathBuf]) -> Result<Vec<Backup>, String> {
    let mut backups = Vec::new();
    for install in installs {
        let dir = config_dir(install);
        if !dir.is_dir() {
            return Err(format!("{} is missing. Repair the game, then try again.", dir.display()));
        }
        let path = dir.join(INI_FILE);
        let previous = std::fs::read_to_string(&path).ok();
        let base = previous.clone().or_else(|| std::fs::read_to_string(dir.join(DEFAULT_INI_FILE)).ok());
        let text = setup_text(base.as_deref().unwrap_or_default());
        if previous.as_deref() == Some(text.as_str()) {
            continue;
        }
        std::fs::write(&path, &text).map_err(|e| format!("Couldn't write {} ({e}).", path.display()))?;
        tracing::info!("rocket league: Stats API turned on in {}", path.display());
        backups.push(Backup { path, previous });
    }
    Ok(backups)
}

/// Puts the files [`setup`] changed back as they were.
pub fn undo(backups: &[Backup]) -> Result<(), String> {
    for b in backups {
        let done = match &b.previous {
            Some(text) => std::fs::write(&b.path, text),
            None => match std::fs::remove_file(&b.path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                other => other,
            },
        };
        done.map_err(|e| format!("Couldn't restore {} ({e}).", b.path.display()))?;
        tracing::info!("rocket league: restored {}", b.path.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Real bytes from a played online match (rlstatsapi `raw_clump.json`,
    /// abridged): `Data` as escaped strings, objects back to back.
    const CLUMP: &str = r#"{"Event":"UpdateState","Data":"{\"MatchGuid\":\"1F7ED23011F1435166EBAB919DB5566D\",\"Players\":[{\"Name\":\"nickm\",\"PrimaryId\":\"Steam|76561197960409023|0\",\"Shortcut\":1,\"TeamNum\":0,\"Score\":0,\"bOnGround\":true,\"bHasCar\":true,\"Speed\":0.0097,\"Boost\":33}],\"Game\":{\"TimeSeconds\":81,\"bOvertime\":false,\"Ball\":{\"Speed\":50.03,\"TeamNum\":1},\"bReplay\":false,\"bHasWinner\":false,\"Winner\":\"\",\"Arena\":\"cs_p\",\"bHasTarget\":true,\"Target\":{\"Name\":\"nickm\",\"Shortcut\":1,\"TeamNum\":0}}}"}{"Event":"UpdateState","Data":"{\"MatchGuid\":\"1F7ED23011F1435166EBAB919DB5566D\",\"Game\":{\"bReplay\":false,\"bHasWinner\":false}}"}"#;

    #[test]
    fn decodes_concatenated_objects_and_string_data() {
        let mut d = StreamDecoder::default();
        let got = d.push(CLUMP.as_bytes());
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].0, "UpdateState");
        assert_eq!(got[0].1["Game"]["Arena"], "cs_p");
        assert_eq!(got[0].1["Players"][0]["Name"], "nickm");
        // The official sample, with Data as an object.
        let got = d.push(
            br#"{"Event":"MatchEnded","Data":{"MatchGuid":"A1B2C3D4E5F6G7H8I9J0K1L2M3N4O5P6","WinnerTeamNum":0}}"#,
        );
        assert_eq!(
            got,
            vec![(
                "MatchEnded".to_string(),
                json!({"MatchGuid": "A1B2C3D4E5F6G7H8I9J0K1L2M3N4O5P6", "WinnerTeamNum": 0})
            )]
        );
    }

    #[test]
    fn objects_split_across_reads_are_joined() {
        let mut d = StreamDecoder::default();
        let bytes = format!(r#"{CLUMP}{{"Event":"GoalReplayStart","Data":{{"MatchGuid":"X"}}}}"#);
        let mut events = Vec::new();
        for chunk in bytes.as_bytes().chunks(7) {
            events.extend(d.push(chunk).into_iter().map(|(e, _)| e));
        }
        assert_eq!(events, ["UpdateState", "UpdateState", "GoalReplayStart"]);
        assert!(d.pending.is_empty());
    }

    #[test]
    fn garbage_is_skipped() {
        let mut d = StreamDecoder::default();
        let got = d.push(br#"  {"Event":} xx {"no":"event"}{"Event":"RoundStarted","Data":"{\"MatchGuid\":\"\"}"}"#);
        assert_eq!(got, vec![("RoundStarted".to_string(), json!({"MatchGuid": ""}))]);
        let got = d.push(br#"{"Event":"BallHit","Data":"not json"}"#);
        assert_eq!(got, vec![("BallHit".to_string(), Value::Null)]);
    }

    fn feed(t: &mut MatchTracker, events: &[&str]) -> Vec<Option<Moment>> {
        events.iter().map(|e| t.update(e, &json!({"MatchGuid": "G"}))).collect()
    }

    #[test]
    fn a_match_from_kickoff_to_podium() {
        use Moment::*;
        let mut t = MatchTracker::default();
        assert_eq!(t.moment(), None);
        assert_eq!(
            feed(
                &mut t,
                &[
                    "MatchCreated",
                    "MatchInitialized",
                    "CountdownBegin",
                    "RoundStarted",
                    "BallHit",
                    "GoalScored",
                    "GoalReplayStart",
                    "GoalReplayWillEnd",
                    "GoalReplayEnd",
                    "CountdownBegin",
                    "RoundStarted",
                    "MatchPaused",
                    "MatchUnpaused",
                    "MatchEnded",
                    "PodiumStart",
                    "MatchDestroyed",
                ]
            ),
            [
                Some(Calm),
                Some(Calm),
                Some(Action),
                Some(Action),
                Some(Action),
                Some(Calm),
                Some(Calm),
                Some(Calm),
                Some(Calm),
                Some(Action),
                Some(Action),
                Some(Calm),
                Some(Action),
                Some(Calm),
                Some(Calm),
                Some(Idle),
            ]
        );
        assert_eq!(t.moment(), None, "back to the menu");
    }

    #[test]
    fn joining_mid_match_and_update_state_flags() {
        let mut t = MatchTracker::default();
        let mut d = StreamDecoder::default();
        let moments: Vec<_> = d.push(CLUMP.as_bytes()).iter().map(|(e, data)| t.update(e, data)).collect();
        assert_eq!(moments, [Some(Moment::Action), Some(Moment::Action)], "the ball is in play");
        let replay = json!({"Game": {"bReplay": true, "bHasWinner": false}});
        assert_eq!(t.update("UpdateState", &replay), Some(Moment::Calm), "a goal replay");
        assert_eq!(t.update("RoundStarted", &Value::Null), Some(Moment::Action));
        let won = json!({"Game": {"bReplay": false, "bHasWinner": true, "Winner": "Blue"}});
        assert_eq!(t.update("UpdateState", &won), Some(Moment::Calm), "the match has a winner");
        assert_eq!(t.update("MatchCreated", &Value::Null), Some(Moment::Calm), "a new match");
    }

    #[test]
    fn ini_editing() {
        let shipped = "[TAGame.MatchStatsExporter_TA]\r\nPacketSendRate=0\r\nPort=49123\r\n";
        assert_eq!(configured_port(shipped), None, "off by default");
        let on = setup_text(shipped);
        assert_eq!(on, "[TAGame.MatchStatsExporter_TA]\r\nPacketSendRate=30\r\nPort=49123\r\n");
        assert_eq!(configured_port(&on), Some(49123));
        // Values the user set for another tool are kept.
        let theirs = "[Other]\nPort=1\n\n[TAGame.MatchStatsExporter_TA]\nPort=50000\nPacketSendRate=60\nWebPort=49124\n\n[Next]\nA=1\n";
        assert_eq!(setup_text(theirs), theirs);
        assert_eq!(configured_port(theirs), Some(50000));
        // A missing section or key is added.
        assert_eq!(setup_text(""), "[TAGame.MatchStatsExporter_TA]\nPacketSendRate=30\nPort=49123\n");
        assert_eq!(
            setup_text("[Core]\nA=1\n"),
            "[Core]\nA=1\n\n[TAGame.MatchStatsExporter_TA]\nPacketSendRate=30\nPort=49123\n"
        );
        assert_eq!(
            setup_text("[TAGame.MatchStatsExporter_TA]\nWebPort=49124\n\n[Next]\n"),
            "[TAGame.MatchStatsExporter_TA]\nWebPort=49124\nPacketSendRate=30\nPort=49123\n\n[Next]\n"
        );
        // Port 0 (off) or equal to WebPort is replaced.
        assert_eq!(configured_port("[TAGame.MatchStatsExporter_TA]\nPacketSendRate=60\nPort=0\n"), None);
        let clash = setup_text("[TAGame.MatchStatsExporter_TA]\nPacketSendRate=60\nPort=49124\nWebPort=49124\n");
        assert_eq!(ini_value(&clash, SECTION, "port").as_deref(), Some("49123"));
        assert_eq!(configured_port("[TAGame.MatchStatsExporter_TA]\nPacketSendRate=60\n"), Some(DEFAULT_PORT));
    }

    #[test]
    fn epic_manifests() {
        let rl = "\u{feff}{\"AppName\": \"Sugar\", \"DisplayName\": \"Rocket League\", \"InstallLocation\": \"D:\\\\Epic\\\\rocketleague\", \"MandatoryAppFolderName\": \"rocketleague\", \"bIsIncompleteInstall\": false}";
        assert_eq!(epic_install_from_manifest(rl), Some(PathBuf::from("D:\\Epic\\rocketleague")));
        assert_eq!(epic_install_from_manifest(r#"{"AppName": "Fortnite", "InstallLocation": "D:\\F"}"#), None);
        assert_eq!(
            epic_install_from_manifest(
                r#"{"AppName": "Sugar", "InstallLocation": "D:\\R", "bIsIncompleteInstall": true}"#
            ),
            None
        );
        assert_eq!(epic_install_from_manifest("{"), None);
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gengfi-rl-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn installs_setup_and_undo() {
        let root = temp("setup");
        // Steam: the manifest names the folder.
        let lib = root.join("Steam");
        let steam_game = lib.join("steamapps").join("common").join("rocketleague");
        std::fs::create_dir_all(config_dir(&steam_game)).unwrap();
        std::fs::write(
            lib.join("steamapps").join(format!("appmanifest_{STEAM_APPID}.acf")),
            "\"AppState\"\n{\n\t\"appid\"\t\t\"252950\"\n\t\"installdir\"\t\t\"rocketleague\"\n}\n",
        )
        .unwrap();
        assert_eq!(steam_install(std::slice::from_ref(&lib)), Some(steam_game.clone()));
        std::fs::write(
            config_dir(&steam_game).join(DEFAULT_INI_FILE),
            "[TAGame.MatchStatsExporter_TA]\nPacketSendRate=0\n",
        )
        .unwrap();
        // Epic: a manifest points to the folder, which has a TAStatsAPI.ini.
        let epic_game = root.join("Epic Games").join("rocketleague");
        std::fs::create_dir_all(config_dir(&epic_game)).unwrap();
        let mine = "; mine\n[TAGame.MatchStatsExporter_TA]\nPacketSendRate=0\nPort=49200\n";
        std::fs::write(config_dir(&epic_game).join(INI_FILE), mine).unwrap();
        let manifests = root.join("Manifests");
        std::fs::create_dir_all(&manifests).unwrap();
        let item = json!({"AppName": EPIC_APP_NAME, "InstallLocation": epic_game, "bIsIncompleteInstall": false});
        std::fs::write(manifests.join("ABC.item"), item.to_string()).unwrap();
        std::fs::write(manifests.join("other.item"), json!({"AppName": "Fortnite"}).to_string()).unwrap();
        assert_eq!(epic_installs(&manifests), vec![epic_game.clone()]);

        let installs = [steam_game.clone(), epic_game.clone()];
        let backups = setup(&installs).unwrap();
        assert_eq!(backups.len(), 2);
        let steam_ini = config_dir(&steam_game).join(INI_FILE);
        assert_eq!(configured_port(&std::fs::read_to_string(&steam_ini).unwrap()), Some(DEFAULT_PORT), "created");
        let epic_ini = std::fs::read_to_string(config_dir(&epic_game).join(INI_FILE)).unwrap();
        assert!(epic_ini.starts_with("; mine\n"), "{epic_ini}");
        assert_eq!(configured_port(&epic_ini), Some(49200), "their port kept");
        assert_eq!(effective_ini(&config_dir(&epic_game)).as_deref(), Some(epic_ini.as_str()));
        assert!(setup(&installs).unwrap().is_empty(), "already set up");

        undo(&backups).unwrap();
        assert!(!steam_ini.exists(), "the file Geng-fi created is gone");
        assert_eq!(std::fs::read_to_string(config_dir(&epic_game).join(INI_FILE)).unwrap(), mine);
        assert!(setup(&[root.join("nowhere")]).unwrap_err().contains("Repair the game"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_thread_reads_the_game_and_reconnects() {
        use std::io::Write;
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let watch = RocketWatch::start(port).unwrap();
        let wait = |what: &str, f: &dyn Fn() -> bool| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !f() {
                assert!(Instant::now() < deadline, "timed out waiting for {what}");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let (mut game, _) = listener.accept().unwrap();
        wait("connected", &|| watch.status().connected);
        let mut got = Vec::new();
        game.write_all(br#"{"Event":"RoundStarted","Data":{"MatchGuid":"G"}}{"Event":"GoalRepl"#).unwrap();
        game.write_all(br#"ayStart","Data":"{\"MatchGuid\":\"G\"}"}"#).unwrap();
        let collected = std::cell::RefCell::new(Vec::new());
        wait("two moments", &|| {
            collected.borrow_mut().extend(watch.drain());
            collected.borrow().len() >= 2
        });
        got.extend(collected.take());
        assert_eq!(got, [Moment::Action, Moment::Calm]);
        // The game closes: the match ends, then the thread connects again.
        drop(game);
        wait("idle", &|| {
            collected.borrow_mut().extend(watch.drain());
            collected.borrow().contains(&Moment::Idle)
        });
        let (_game, _) = listener.accept().unwrap();
        wait("reconnected", &|| watch.status().connected);
        assert_eq!(watch.status().port, port);
        watch.stop();
    }
}
