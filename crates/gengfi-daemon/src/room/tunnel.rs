//! The way into a room when the [`relay`] can't be used: a "quick tunnel" of
//! Cloudflare's, free and without
//! an account. Cloudflare's own program, cloudflared, connects out to
//! Cloudflare (so no router has to open anything) and passes what arrives at
//! `https://<random words>.trycloudflare.com` on to one port of this PC, on
//! which only the room listens.
//!
//! cloudflared isn't part of Geng-fi. The first time a room is opened this way
//! it is fetched from Cloudflare's releases on GitHub ([`program`]), checked,
//! and kept in the data folder. It only runs while the room is open, and never
//! outlives Geng-fi ([`gengfi_win::child::TiedChild`]).
//!
//! Limits of quick tunnels (Cloudflare's documentation, December 2026): 200
//! requests at once, no Server-Sent Events, no promise of availability, and
//! another name each time. That name may take many minutes to work
//! (cloudflared issue 1835): the invitation is only shown once it does. A room
//! is one WebSocket per guest.

use super::conn::Conn;
use super::{Board, Shared, relay, sleep_unless};
use gengfi_model::api::TunnelState;
use gengfi_model::listen::{RoomInvite, TUNNEL_DOMAIN};
use gengfi_model::{GengfiError, Result};
use gengfi_win::child::TiedChild;
use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// How long Cloudflare has to give a name and accept the connection.
const OPENING: Duration = Duration::from_secs(45);
/// Waits between two tries: Cloudflare limits how often tunnels are asked for.
const RETRIES: [u64; 5] = [5, 20, 60, 180, 600];
/// A tunnel that lasted this long was fine: start again from the first wait.
const LASTED: Duration = Duration::from_secs(300);
/// Between two looks at whether the tunnel's name works.
const LOOK_EVERY: Duration = Duration::from_secs(3);
/// Longest line of cloudflared's log read.
const MAX_LINE: u64 = 16 * 1024;

pub struct Tunnel {
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Tunnel {
    /// Opens the room at the relay or, if that fails, a tunnel to `port` of this
    /// PC, in the background; the room's status says how it goes.
    pub(super) fn open(
        relay: Option<relay::Server>,
        dir: &Path,
        port: u16,
        shared: Arc<Shared>,
        board: Arc<Board>,
    ) -> Tunnel {
        shared.status.lock().tunnel = TunnelState::Starting;
        let (dir, state) = (dir.to_owned(), shared.clone());
        let thread = std::thread::Builder::new()
            .name("gengfi-room-tunnel".into())
            .stack_size(super::STACK)
            .spawn(move || {
                if let Some(server) = relay {
                    match relay::keep_open(&server, &state, &board) {
                        Ok(()) => return,
                        Err(e) => tracing::warn!("room: no relay ({e}); opening a tunnel"),
                    }
                }
                keep_open(&dir, port, &state, &board);
            })
            .map_err(|e| {
                let mut status = shared.status.lock();
                status.tunnel = TunnelState::Failed;
                status.tunnel_error = Some(format!("cannot start a thread: {e}"));
            })
            .ok();
        Tunnel { shared, thread }
    }

    /// Closes the tunnel; cloudflared is gone when this returns.
    pub fn close(mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Keeps a tunnel open until the room closes.
fn keep_open(dir: &Path, port: u16, shared: &Arc<Shared>, board: &Board) {
    let mut failures = 0;
    while !shared.stop.load(Ordering::Relaxed) {
        let since = Instant::now();
        let result = program::ready(dir, &shared.stop, |percent| {
            let mut status = shared.status.lock();
            status.tunnel = TunnelState::Downloading;
            status.tunnel_progress = percent;
        })
        .and_then(|exe| {
            shared.status.lock().tunnel = TunnelState::Starting;
            run(&exe, dir, port, shared, board)
        });
        if shared.stop.load(Ordering::Relaxed) {
            break;
        }
        let why = match result {
            Ok(()) => "the tunnel closed".to_owned(),
            Err(e) => e.message,
        };
        tracing::warn!("room: {why}");
        {
            let mut status = shared.status.lock();
            status.invite = None;
            status.tunnel = TunnelState::Failed;
            status.tunnel_error = Some(why);
        }
        if since.elapsed() >= LASTED {
            failures = 0;
        }
        sleep_unless(&shared.stop, Duration::from_secs(RETRIES[failures.min(RETRIES.len() - 1)]));
        failures += 1;
    }
    let mut status = shared.status.lock();
    status.invite = None;
    status.tunnel = TunnelState::Off;
}

/// Runs cloudflared until it ends or the room closes.
fn run(exe: &Path, dir: &Path, port: u16, shared: &Arc<Shared>, board: &Board) -> Result<()> {
    // Its own, empty settings: the user's (a tunnel of theirs) would be used
    // otherwise, and make a quick tunnel impossible.
    let config = dir.join("empty.yml");
    std::fs::write(&config, "")?;
    let origin = format!("http://127.0.0.1:{port}");
    let args: Vec<&OsStr> = [
        "tunnel".as_ref(),
        "--config".as_ref(),
        config.as_os_str(),
        "--no-autoupdate".as_ref(),
        "--metrics".as_ref(),
        "127.0.0.1:0".as_ref(),
        "--grace-period".as_ref(),
        "1s".as_ref(),
        "--url".as_ref(),
        origin.as_ref(),
    ]
    .into();
    // cloudflared also reads its options from TUNNEL_* variables.
    let (mut child, stderr) = TiedChild::spawn(exe, &args, |name| name.starts_with("TUNNEL_"))
        .map_err(|e| GengfiError::io(format!("cannot start cloudflared: {e}")))?;
    let (lines_tx, lines) = crossbeam_channel::bounded::<String>(64);
    // Ends with cloudflared, which `child` stops on every way out of here.
    super::spawn("gengfi-room-tunnel-log", move || read_lines(stderr, &lines_tx));

    let started = Instant::now();
    let mut name = None;
    let mut connected = false;
    let mut last_error = None;
    // Says that the tunnel's name works; dropped with this cloudflared.
    let works = Arc::new(AtomicBool::new(false));
    let mut looking = false;
    loop {
        if shared.stop.load(Ordering::Relaxed) {
            child.stop();
            return Ok(());
        }
        let line = match lines.recv_timeout(Duration::from_millis(100)) {
            Ok(line) => line,
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                if !connected && started.elapsed() > OPENING {
                    return Err(GengfiError::network(
                        last_error.unwrap_or_else(|| "Cloudflare can't be reached from this network".into()),
                    ));
                }
                if works.load(Ordering::Relaxed) {
                    show(name.as_deref(), started, shared, board);
                }
                continue;
            }
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                return Err(GengfiError::network(last_error.unwrap_or_else(|| "cloudflared stopped".into())));
            }
        };
        tracing::debug!("cloudflared: {line}");
        if name.is_none() {
            name = tunnel_name(&line).map(str::to_owned);
        }
        if line.contains("Registered tunnel connection") {
            connected = true;
        }
        if line.contains(" ERR ") {
            last_error = Some(brief(&line));
        }
        if connected
            && !looking
            && let Some(invite) = name.as_deref().and_then(|n| RoomInvite::new(n, &board.tunnel_key.lock()))
        {
            looking = true;
            let (works, shared) = (Arc::downgrade(&works), shared.clone());
            super::spawn("gengfi-room-tunnel-look", move || {
                while !shared.stop.load(Ordering::Relaxed)
                    && let Some(works) = works.upgrade()
                {
                    match Conn::try_tunnel(&invite) {
                        Ok(()) => return works.store(true, Ordering::Relaxed),
                        Err(e) => tracing::debug!("room: the tunnel doesn't work yet ({e})"),
                    }
                    drop(works);
                    sleep_unless(&shared.stop, LOOK_EVERY);
                }
            });
        }
    }
}

/// The tunnel works: friends can be invited.
fn show(name: Option<&str>, started: Instant, shared: &Shared, board: &Board) {
    let mut status = shared.status.lock();
    if status.invite.is_none()
        && let Some(name) = name
    {
        tracing::info!("room: open through Cloudflare after {} ms", started.elapsed().as_millis());
        status.invite = RoomInvite::new(name, &board.tunnel_key.lock());
        status.tunnel = TunnelState::Ready;
        status.tunnel_error = None;
    }
}

fn read_lines(stderr: impl Read, lines: &crossbeam_channel::Sender<String>) {
    let mut reader = BufReader::new(stderr);
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.by_ref().take(MAX_LINE).read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {
                if lines.send(String::from_utf8_lossy(&line).trim_end().to_owned()).is_err() {
                    return;
                }
            }
        }
    }
}

/// The name in a line such as `|  https://four-random-words.trycloudflare.com  |`.
/// The address of Cloudflare's own service, which errors mention, isn't one.
fn tunnel_name(line: &str) -> Option<&str> {
    let rest = &line[line.find("https://")? + "https://".len()..];
    let name = &rest[..rest.find('.')?];
    let domain = rest[name.len() + 1..].strip_prefix(TUNNEL_DOMAIN)?;
    let ends = domain.chars().next().is_none_or(|c| c.is_whitespace() || c == '|');
    // Checked like any invitation's.
    (ends && RoomInvite::new(name, &"0".repeat(gengfi_model::listen::KEY_LEN)).is_some()).then_some(name)
}

/// The message of a log line, without its date and level.
fn brief(line: &str) -> String {
    let message = line.split_once(" ERR ").map_or(line, |(_, m)| m);
    gengfi_model::listen::clean_text(message, 160)
}

/// cloudflared itself: fetched from Cloudflare, checked, kept up to date.
pub(super) mod program {
    use super::*;
    use gengfi_model::paths::write_atomic;
    use serde::{Deserialize, Serialize};
    use sha2::{Digest, Sha256};

    const LATEST: &str = "https://api.github.com/repos/cloudflare/cloudflared/releases/latest";
    /// Where the files of a release are, and nowhere else.
    const DOWNLOADS: &str = "https://github.com/cloudflare/cloudflared/releases/download/";
    /// Largest file accepted (the biggest is 56 MB).
    const MAX_SIZE: u64 = 150 * 1024 * 1024;
    const MAX_DOC: u64 = 2 * 1024 * 1024;
    /// A newer version is looked for this often (Cloudflare stops supporting
    /// those older than a year).
    const LOOK_AGAIN_SECS: u64 = 30 * 86_400;
    /// Cloudflare's developer id with Apple.
    #[cfg(target_os = "macos")]
    const APPLE_TEAM: &str = "68WVV388M8";

    /// What is installed (`installed.json`).
    #[derive(Debug, Default, Serialize, Deserialize)]
    struct Installed {
        version: String,
        /// Of the program, checked before every start.
        sha256: String,
        checked_at: u64,
    }

    /// The release file for this system.
    pub fn asset_name() -> Option<&'static str> {
        Some(match (std::env::consts::OS, std::env::consts::ARCH) {
            ("macos", "aarch64") => "cloudflared-darwin-arm64.tgz",
            ("macos", "x86_64") => "cloudflared-darwin-amd64.tgz",
            ("linux", "aarch64") => "cloudflared-linux-arm64",
            ("linux", "x86_64") => "cloudflared-linux-amd64",
            // Windows on ARM runs it too.
            ("windows", _) => "cloudflared-windows-amd64.exe",
            _ => return None,
        })
    }

    /// The program, ready to run: the one in `dir`, else a fresh one.
    /// `progress` gets the percentage fetched.
    pub fn ready(dir: &Path, stop: &AtomicBool, progress: impl Fn(u8)) -> Result<PathBuf> {
        let asset =
            asset_name().ok_or_else(|| GengfiError::unsupported("Cloudflare has no tunnel program for this system"))?;
        let exe = dir.join(if cfg!(windows) { "cloudflared.exe" } else { "cloudflared" });
        let record = dir.join("installed.json");
        let now = gengfi_model::time::now_secs();
        let installed: Option<Installed> = std::fs::read(&record)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .filter(|i: &Installed| file_sha256(&exe).is_ok_and(|sum| sum == i.sha256));
        if let Some(i) = &installed
            && now.saturating_sub(i.checked_at) < LOOK_AGAIN_SECS
        {
            return Ok(exe);
        }
        let agent = agent();
        let save = |version: &str, sha256: String| -> Result<()> {
            let done = Installed { version: version.to_owned(), sha256, checked_at: now };
            write_atomic(&record, &serde_json::to_vec_pretty(&done)?)
        };
        let fresh = latest(&agent, asset).and_then(|release| {
            if let Some(i) = &installed
                && i.version == release.version
            {
                return save(&i.version, i.sha256.clone());
            }
            progress(0);
            std::fs::create_dir_all(dir)?;
            let sum = install(&agent, &release, dir, &exe, stop, &progress)?;
            tracing::info!("room: installed cloudflared {}", release.version);
            save(&release.version, sum)
        });
        match fresh {
            Ok(()) => Ok(exe),
            // The one already here still works.
            Err(e) if installed.is_some() => {
                tracing::info!("room: no newer cloudflared ({e})");
                Ok(exe)
            }
            Err(e) => Err(e),
        }
    }

    fn agent() -> ureq::Agent {
        ureq::Agent::config_builder()
            .https_only(true)
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_global(Some(Duration::from_secs(900)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .user_agent(concat!("Geng-fi/", env!("CARGO_PKG_VERSION")))
            // The system's TLS and certificates: rustls is not compiled in.
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .provider(ureq::tls::TlsProvider::NativeTls)
                    .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                    .build(),
            )
            .build()
            .into()
    }

    /// A file of a release, with the checksums published for it.
    #[derive(Debug, PartialEq, Eq)]
    pub struct Release {
        pub version: String,
        pub url: String,
        pub size: u64,
        /// Of the file as downloaded (computed by GitHub).
        pub file_sha256: String,
        /// Of the program (Cloudflare's release notes; the one inside the
        /// archive for macOS).
        pub program_sha256: String,
        pub packed: bool,
    }

    fn latest(agent: &ureq::Agent, asset: &str) -> Result<Release> {
        let failed = |e: ureq::Error| GengfiError::network(format!("can't reach GitHub for cloudflared ({e})"));
        let mut resp = agent.get(LATEST).header("Accept", "application/vnd.github+json").call().map_err(failed)?;
        let doc: serde_json::Value = resp.body_mut().with_config().limit(MAX_DOC).read_json().map_err(failed)?;
        read_release(&doc, asset)
    }

    /// Reads GitHub's description of a release. Without both checksums the
    /// file isn't used.
    pub fn read_release(doc: &serde_json::Value, asset: &str) -> Result<Release> {
        let bad = |what: &str| GengfiError::parse(format!("cloudflared's release has no {what}"));
        let version = doc["tag_name"]
            .as_str()
            .filter(|v| !v.is_empty() && v.len() <= 32 && v.bytes().all(|b| b.is_ascii_digit() || b == b'.'))
            .ok_or_else(|| bad("version"))?;
        let file = doc["assets"]
            .as_array()
            .and_then(|a| a.iter().find(|f| f["name"] == asset))
            .ok_or_else(|| bad("file for this system"))?;
        let url = format!("{DOWNLOADS}{version}/{asset}");
        if file["browser_download_url"] != url.as_str() {
            return Err(bad("usual address"));
        }
        let size = file["size"].as_u64().filter(|s| (1..=MAX_SIZE).contains(s)).ok_or_else(|| bad("sensible size"))?;
        let file_sha256 = file["digest"]
            .as_str()
            .and_then(|d| d.strip_prefix("sha256:"))
            .and_then(checksum)
            .ok_or_else(|| bad("checksum on GitHub"))?;
        let program_sha256 = doc["body"]
            .as_str()
            .unwrap_or_default()
            .lines()
            .find_map(|l| l.trim().strip_prefix(asset)?.trim_start().strip_prefix(':').and_then(|s| checksum(s.trim())))
            .ok_or_else(|| bad("checksum in its notes"))?;
        Ok(Release {
            version: version.to_owned(),
            url,
            size,
            file_sha256,
            program_sha256,
            packed: asset.ends_with(".tgz"),
        })
    }

    fn checksum(text: &str) -> Option<String> {
        (text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())).then(|| text.to_ascii_lowercase())
    }

    /// Downloads, checks, then puts the program in place; its checksum.
    fn install(
        agent: &ureq::Agent,
        release: &Release,
        dir: &Path,
        exe: &Path,
        stop: &AtomicBool,
        progress: &impl Fn(u8),
    ) -> Result<String> {
        let work = dir.join("new");
        let _ = std::fs::remove_dir_all(&work);
        std::fs::create_dir_all(&work)?;
        let done = fetch_checked(agent, release, &work, stop, progress).and_then(|(program, sum)| {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))?;
            }
            // An older one is replaced (it isn't running: we are about to start it).
            #[cfg(windows)]
            let _ = std::fs::remove_file(exe);
            std::fs::rename(&program, exe)?;
            Ok(sum)
        });
        let _ = std::fs::remove_dir_all(&work);
        done
    }

    fn fetch_checked(
        agent: &ureq::Agent,
        release: &Release,
        work: &Path,
        stop: &AtomicBool,
        progress: &impl Fn(u8),
    ) -> Result<(PathBuf, String)> {
        use std::io::Write;
        let failed = |e: String| GengfiError::network(format!("couldn't download cloudflared ({e})"));
        let resp = agent.get(&release.url).call().map_err(|e| failed(e.to_string()))?;
        let mut body = resp.into_body().into_with_config().limit(release.size + 1).reader();
        let download = work.join("download");
        let mut out = std::fs::File::create(&download)?;
        let mut sum = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        let mut got = 0u64;
        loop {
            if stop.load(Ordering::Relaxed) {
                return Err(GengfiError::new(gengfi_model::ErrorKind::Cancelled, "the room was closed"));
            }
            let n = body.read(&mut buf).map_err(|e| failed(e.to_string()))?;
            if n == 0 {
                break;
            }
            sum.update(&buf[..n]);
            out.write_all(&buf[..n])?;
            got += n as u64;
            progress((got * 100 / release.size).min(100) as u8);
        }
        out.sync_all()?;
        drop(out);
        if got != release.size || hex(&sum.finalize()) != release.file_sha256 {
            return Err(failed("the file isn't the one GitHub announced".into()));
        }
        let program = if release.packed { unpack(&download, work)? } else { download };
        let sum = file_sha256(&program)?;
        if sum != release.program_sha256 {
            return Err(failed("its checksum isn't the one Cloudflare published".into()));
        }
        #[cfg(target_os = "macos")]
        signed_by_cloudflare(&program)?;
        Ok((program, sum))
    }

    /// Takes the program out of the macOS archive (already checked), with the
    /// system's own tar.
    fn unpack(archive: &Path, work: &Path) -> Result<PathBuf> {
        let out = work.join("unpacked");
        std::fs::create_dir_all(&out)?;
        let status = std::process::Command::new("/usr/bin/tar")
            .arg("-xzf")
            .arg(archive)
            .arg("-C")
            .arg(&out)
            .arg("cloudflared")
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()?;
        let program = out.join("cloudflared");
        let plain = std::fs::symlink_metadata(&program).is_ok_and(|m| m.is_file());
        if status.success() && plain { Ok(program) } else { Err(GengfiError::io("couldn't unpack cloudflared")) }
    }

    /// Signed by Cloudflare's own certificate, which GitHub doesn't hold.
    #[cfg(target_os = "macos")]
    fn signed_by_cloudflare(program: &Path) -> Result<()> {
        let rule = format!("=anchor apple generic and certificate leaf[subject.OU] = \"{APPLE_TEAM}\"");
        let status = std::process::Command::new("/usr/bin/codesign")
            .args(["--verify", "--strict", "-R", &rule])
            .arg(program)
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()?;
        if status.success() { Ok(()) } else { Err(GengfiError::io("cloudflared isn't signed by Cloudflare")) }
    }

    fn file_sha256(path: &Path) -> Result<String> {
        let mut file = std::fs::File::open(path)?;
        let mut sum = Sha256::new();
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            match file.read(&mut buf)? {
                0 => return Ok(hex(&sum.finalize())),
                n => sum.update(&buf[..n]),
            }
        }
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use serde_json::json;

        const NAME: &str = "cloudflared-darwin-arm64.tgz";

        fn doc() -> serde_json::Value {
            json!({
                "tag_name": "2026.12.2",
                "assets": [{
                    "name": NAME,
                    "browser_download_url": format!("{DOWNLOADS}2026.12.2/{NAME}"),
                    "size": 20_120_113,
                    "digest": format!("sha256:{}", "9a".repeat(32)),
                }],
                "body": format!("### SHA256 Checksums:\n```\n{NAME}.old: {}\n{NAME}: {}\n```", "00".repeat(32), "FC".repeat(32)),
            })
        }

        #[test]
        fn a_release_is_read_with_both_checksums() {
            let r = read_release(&doc(), NAME).unwrap();
            assert_eq!((r.version.as_str(), r.size, r.packed), ("2026.12.2", 20_120_113, true));
            assert_eq!(r.file_sha256, "9a".repeat(32));
            assert_eq!(r.program_sha256, "fc".repeat(32), "the line of this file, not of another");
        }

        #[test]
        fn a_release_that_cant_be_checked_is_refused() {
            let set = |path: &str, value: serde_json::Value| {
                let mut d = doc();
                *d.pointer_mut(path).unwrap() = value;
                read_release(&d, NAME)
            };
            for (path, value) in [
                ("/tag_name", json!("../../evil")),
                ("/assets/0/name", json!("other")),
                ("/assets/0/browser_download_url", json!("https://evil.example/cloudflared")),
                ("/assets/0/size", json!(9_000_000_000u64)),
                ("/assets/0/digest", json!(null)),
                ("/assets/0/digest", json!("md5:abc")),
                ("/body", json!("no checksums")),
            ] {
                assert!(set(path, value.clone()).is_err(), "{path} = {value}");
            }
        }

        #[test]
        fn a_changed_program_is_not_run() {
            let dir = std::env::temp_dir().join(format!("gengfi-cloudflared-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let exe = dir.join("x");
            std::fs::write(&exe, b"abc").unwrap();
            assert_eq!(file_sha256(&exe).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tunnels_name_is_found_in_the_log() {
        let line =
            "2026-12-27T03:00:00Z INF |  https://four-random-words-here.trycloudflare.com                       |";
        assert_eq!(tunnel_name(line), Some("four-random-words-here"));
        for other in [
            "INF Thank you for trying Cloudflare Tunnel. https://developers.cloudflare.com/x",
            "ERR failed to request quick Tunnel: Post \"https://api.trycloudflare.com/tunnel\": timeout",
            "INF https://a.trycloudflare.com.evil.example",
            "INF https://UPPER.trycloudflare.com",
            "INF https://",
        ] {
            assert_eq!(tunnel_name(other), None, "{other}");
        }
        assert_eq!(brief("2026-12-27T03:00:00Z ERR no route"), "no route");
    }
}
