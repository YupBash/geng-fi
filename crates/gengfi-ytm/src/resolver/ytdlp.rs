//! yt-dlp fallback resolver (external process).

use crate::util::{query_param, truncate};
use gengfi_model::service::StreamResolver;
use gengfi_model::time::now_secs;
use gengfi_model::{AudioCodec, Container, GengfiError, Result, StreamInfo, StreamPreferences, VideoId};
use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Maximum run time of one yt-dlp invocation.
pub const YTDLP_TIMEOUT: Duration = Duration::from_secs(45);
/// Largest JSON accepted on stdout.
const MAX_STDOUT: u64 = 32 * 1024 * 1024;
/// Largest stderr kept (for the error message).
const MAX_STDERR: u64 = 64 * 1024;

/// Supplies the `Cookie` header of the signed-in session (when cookies may be
/// passed to yt-dlp).
pub type CookieSource = Box<dyn Fn() -> Option<String> + Send + Sync>;

/// Locates yt-dlp: the configured path when it exists, else `yt-dlp(.exe)` on `PATH`.
pub fn locate_ytdlp(configured: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = configured {
        return p.is_file().then(|| p.to_path_buf());
    }
    let names: &[&str] = if cfg!(windows) { &["yt-dlp.exe", "yt-dlp"] } else { &["yt-dlp"] };
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).flat_map(|dir| names.iter().map(move |n| dir.join(n))).find(|p| p.is_file())
}

/// [`StreamResolver`] running `yt-dlp -J`.
pub struct YtDlpResolver {
    executable: Option<PathBuf>,
    cookies: Option<CookieSource>,
    temp_dir: PathBuf,
}

impl YtDlpResolver {
    /// `executable` = result of [`locate_ytdlp`] (`None`: every resolve fails with
    /// `Unavailable`). `cookies` is consulted on each resolve; the cookie file is
    /// written to `temp_dir` and deleted right after the run.
    pub fn new(executable: Option<PathBuf>, cookies: Option<CookieSource>, temp_dir: PathBuf) -> Self {
        Self { executable, cookies, temp_dir }
    }

    /// Format selector honoring the codec preferences (AAC itag 140 first by default).
    pub fn format_selector(prefs: &StreamPreferences) -> &'static str {
        if prefs.codecs.first() == Some(&AudioCodec::Opus) {
            "bestaudio[acodec=opus]/140/bestaudio[ext=m4a]/bestaudio"
        } else {
            "140/bestaudio[ext=m4a]/bestaudio"
        }
    }

    fn run(&self, exe: &Path, id: &VideoId, prefs: &StreamPreferences) -> Result<Vec<u8>> {
        let mut cmd = Command::new(exe);
        cmd.args(["-J", "--no-playlist", "--no-warnings", "-f", Self::format_selector(prefs)]);
        let cookie_file = match self.cookies.as_ref().and_then(|c| c()) {
            Some(cookie) => {
                let path =
                    self.temp_dir.join(format!("ytdlp-cookies-{}-{}.txt", std::process::id(), fastrand::u32(..)));
                gengfi_model::paths::write_atomic(&path, crate::auth::cookies_txt::to_cookies_txt(&cookie).as_bytes())?;
                cmd.arg("--cookies").arg(&path);
                Some(path)
            }
            None => None,
        };
        cmd.arg("--").arg(id.as_str());
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let result = run_with_timeout(cmd, YTDLP_TIMEOUT);
        if let Some(path) = cookie_file {
            let _ = std::fs::remove_file(path);
        }
        let (success, stdout, stderr) = result?;
        if !success {
            let msg = String::from_utf8_lossy(&stderr);
            let line = msg
                .lines()
                .rev()
                .find(|l| l.contains("ERROR"))
                .or_else(|| msg.lines().rev().find(|l| !l.trim().is_empty()))
                .unwrap_or("yt-dlp failed");
            let message = format!("yt-dlp: {}", truncate(line.trim(), 300));
            // An outage must not pass for a song that can't be played.
            return Err(if is_outage(line) {
                GengfiError::network(message)
            } else {
                GengfiError::unavailable(message)
            });
        }
        Ok(stdout)
    }
}

/// `true` when yt-dlp's error says that YouTube couldn't be reached at all.
fn is_outage(error: &str) -> bool {
    const SIGNS: &[&str] = &[
        "failed to resolve",
        "getaddrinfo failed",
        "nodename nor servname",
        "name or service not known",
        "name resolution",
        "network is unreachable",
        "network is down",
        "no route to host",
        "connection refused",
        "connection reset",
        "timed out",
    ];
    let error = error.to_ascii_lowercase();
    !error.contains("http error") && SIGNS.iter().any(|s| error.contains(s))
}

/// Runs `cmd`, collecting stdout/stderr on helper threads; kills the child (and only
/// it) when `timeout` elapses.
fn run_with_timeout(mut cmd: Command, timeout: Duration) -> Result<(bool, Vec<u8>, Vec<u8>)> {
    let mut child = cmd.spawn().map_err(|e| GengfiError::unavailable(format!("cannot start yt-dlp: {e}")))?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let out_thread = std::thread::spawn(move || read_capped(stdout, MAX_STDOUT));
    let err_thread = std::thread::spawn(move || read_capped(stderr, MAX_STDERR));
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(GengfiError::network("yt-dlp timed out"));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(GengfiError::io(format!("waiting for yt-dlp: {e}")));
            }
        }
    };
    // Not waited for after a failure: a process yt-dlp started may hold the
    // pipes open much longer.
    let status = status?;
    let stdout = out_thread.join().unwrap_or_default();
    let stderr = err_thread.join().unwrap_or_default();
    Ok((status.success(), stdout, stderr))
}

fn read_capped(r: Option<impl Read>, cap: u64) -> Vec<u8> {
    let mut buf = Vec::new();
    if let Some(mut r) = r {
        let _ = r.by_ref().take(cap).read_to_end(&mut buf);
        // Drain the rest so the child never blocks on a full pipe.
        let _ = std::io::copy(&mut r, &mut std::io::sink());
    }
    buf
}

fn f64_of(v: &Value, key: &str) -> Option<f64> {
    v.get(key).and_then(Value::as_f64).filter(|x| x.is_finite() && *x >= 0.0)
}

/// Parses `yt-dlp -J` output into a [`StreamInfo`].
pub fn parse_ytdlp_json(v: &Value, id: &VideoId, resolver: &str, now: u64) -> Result<StreamInfo> {
    // With a merged selection the chosen formats are in `requested_formats`.
    let fmt = if v.get("url").and_then(Value::as_str).is_some() {
        v
    } else {
        v.get("requested_formats")
            .and_then(Value::as_array)
            .and_then(|fs| fs.iter().find(|f| f.get("acodec").and_then(Value::as_str).is_some_and(|a| a != "none")))
            .ok_or_else(|| GengfiError::parse("yt-dlp output has no url"))?
    };
    let url = fmt
        .get("url")
        .and_then(Value::as_str)
        .filter(|u| u.starts_with("http"))
        .ok_or_else(|| GengfiError::parse("yt-dlp output has no http url"))?
        .to_owned();
    let acodec = fmt.get("acodec").and_then(Value::as_str).unwrap_or("");
    let ext = fmt.get("ext").and_then(Value::as_str).unwrap_or("");
    let codec = AudioCodec::from_mime(acodec);
    let container = match ext {
        "m4a" | "mp4" => Container::Mp4,
        "webm" => Container::WebM,
        "ogg" | "opus" => Container::Ogg,
        "mp3" => Container::Mp3,
        _ => Container::Unknown,
    };
    let mime_type = match container {
        Container::Mp4 => format!("audio/mp4; codecs=\"{acodec}\""),
        Container::WebM => format!("audio/webm; codecs=\"{acodec}\""),
        _ => String::new(),
    };
    let headers = fmt
        .get("http_headers")
        .and_then(Value::as_object)
        .map(|m| m.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_owned()))).collect())
        .unwrap_or_default();
    let duration = f64_of(fmt, "duration").or_else(|| f64_of(v, "duration"));
    Ok(StreamInfo {
        video_id: id.clone(),
        headers,
        codec,
        container,
        mime_type,
        itag: fmt.get("format_id").and_then(Value::as_str).and_then(|f| f.parse().ok()),
        bitrate: f64_of(fmt, "abr").map(|kbps| (kbps * 1000.0) as u32),
        // Exact or nothing (`filesize_approx` is a guess): the download relies on it.
        content_length: f64_of(fmt, "filesize")
            .map(|b| b as u64)
            .or_else(|| query_param(&url, "clen").and_then(|c| c.parse().ok())),
        duration_ms: duration.map(|d| (d * 1000.0) as u64),
        sample_rate: f64_of(fmt, "asr").map(|r| r as u32),
        channels: f64_of(fmt, "audio_channels").map(|c| c as u16),
        loudness_db: None,
        expires_at: query_param(&url, "expire").and_then(|e| e.parse().ok()).or(Some(now + 6 * 3600)),
        resolver: resolver.to_owned(),
        local_path: None,
        url,
    })
}

impl StreamResolver for YtDlpResolver {
    fn name(&self) -> &str {
        "yt-dlp"
    }

    fn resolve(&self, id: &VideoId, prefs: &StreamPreferences) -> Result<StreamInfo> {
        let exe = self.executable.as_deref().ok_or_else(|| GengfiError::unavailable("yt-dlp is not installed"))?;
        if !id.looks_valid() {
            return Err(GengfiError::invalid(format!("invalid video id {:?}", id.as_str())));
        }
        let out = self.run(exe, id, prefs)?;
        let v: Value = serde_json::from_slice(&out)
            .map_err(|e| GengfiError::parse(format!("yt-dlp printed invalid JSON: {e}")))?;
        parse_ytdlp_json(&v, id, self.name(), now_secs())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_synthetic_output() {
        let v = json!({
            "id": "J7p4bzqLvCw",
            "duration": 201.573,
            "format_id": "140",
            "url": "https://rr1---sn-x.googlevideo.com/videoplayback?expire=1795937000&itag=140",
            "ext": "m4a",
            "acodec": "mp4a.40.2",
            "asr": 44100,
            "audio_channels": 2,
            "abr": 129.548,
            "filesize": 3264188,
            "http_headers": {"User-Agent": "Mozilla/5.0", "Accept": "*/*"}
        });
        let id = VideoId::new("J7p4bzqLvCw");
        let s = parse_ytdlp_json(&v, &id, "yt-dlp", 0).unwrap();
        assert_eq!(s.itag, Some(140));
        assert_eq!(s.codec, AudioCodec::Aac);
        assert_eq!(s.container, Container::Mp4);
        assert_eq!(s.content_length, Some(3_264_188));
        assert_eq!(s.duration_ms, Some(201_573));
        assert_eq!(s.sample_rate, Some(44_100));
        assert_eq!(s.channels, Some(2));
        assert_eq!(s.bitrate, Some(129_548));
        assert_eq!(s.expires_at, Some(1_795_937_000));
        assert!(s.headers.iter().any(|(k, v)| k == "User-Agent" && v == "Mozilla/5.0"));
        assert_eq!(s.mime_type, "audio/mp4; codecs=\"mp4a.40.2\"");
    }

    #[test]
    fn approx_size_requested_formats_and_errors() {
        let v = json!({"duration": 10.0, "requested_formats": [
            {"acodec": "none", "url": "https://v"},
            {"acodec": "opus", "ext": "webm", "url": "https://a", "filesize_approx": 1000.0, "format_id": "251"}
        ]});
        let s = parse_ytdlp_json(&v, &VideoId::new("x"), "yt-dlp", 100).unwrap();
        assert_eq!((s.codec, s.container, s.itag), (AudioCodec::Opus, Container::WebM, Some(251)));
        assert_eq!(s.content_length, None, "an estimate is no length");
        assert_eq!(s.duration_ms, Some(10_000));
        assert_eq!(s.expires_at, Some(100 + 6 * 3600));
        assert!(parse_ytdlp_json(&json!({"title": "x"}), &VideoId::new("x"), "yt-dlp", 0).is_err());
    }

    #[test]
    fn an_outage_is_told_from_an_unplayable_song() {
        assert!(is_outage(
            "ERROR: [youtube] x: Unable to download API page: Failed to resolve 'www.youtube.com' \
             ([Errno 8] nodename nor servname provided, or not known)"
        ));
        assert!(is_outage("ERROR: [youtube] x: Unable to download API page: The read operation timed out"));
        assert!(!is_outage("ERROR: [youtube] x: Video unavailable. This video is private"));
        assert!(!is_outage("ERROR: unable to download video data: HTTP Error 403: Forbidden"));
        assert!(!is_outage("ERROR: [youtube] x: Sign in to confirm you're not a bot"));
    }

    #[cfg(unix)]
    #[test]
    fn a_timeout_does_not_wait_for_the_processes_left_behind() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 5 & sleep 5"]);
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let t0 = Instant::now();
        let e = run_with_timeout(cmd, Duration::from_millis(200)).unwrap_err();
        assert_eq!(e.kind, gengfi_model::ErrorKind::Network);
        assert!(t0.elapsed() < Duration::from_secs(3), "took {:?}", t0.elapsed());
    }

    #[test]
    fn missing_executable_is_unavailable() {
        let r = YtDlpResolver::new(None, None, std::env::temp_dir());
        let e = r.resolve(&VideoId::new("J7p4bzqLvCw"), &StreamPreferences::default()).unwrap_err();
        assert_eq!(e.kind, gengfi_model::ErrorKind::Unavailable);
        assert!(locate_ytdlp(Some(Path::new("Z:/definitely/missing/yt-dlp.exe"))).is_none());
        assert_eq!(YtDlpResolver::format_selector(&StreamPreferences::default()), "140/bestaudio[ext=m4a]/bestaudio");
    }
}
