//! Test helpers: an in-process HTTP range server and WAV generation.
#![allow(dead_code)]

// Link workaround (see build.rs): make the MinGW import libraries native
// libraries of this test crate itself, so the linker searches them before any
// dependency rlib that embeds a raw-dylib import library for the same DLLs
// (otherwise the binary crashes with STATUS_ACCESS_VIOLATION before main).
#[cfg(all(windows, target_env = "gnu"))]
#[link(name = "kernel32")]
#[link(name = "ole32")]
#[link(name = "oleaut32")]
unsafe extern "system" {}

use gengfi_audio::{AudioConfig, OutputKind};
use gengfi_model::{AudioCodec, Container, StreamInfo, VideoId};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

/// Behaviour knobs of the test server.
#[derive(Clone, Debug, Default)]
pub struct ServerOptions {
    /// Sleep this long after every 16 KiB written.
    pub slow: Option<Duration>,
    /// Answer 403 to requests starting at or after this byte.
    pub forbid_from: Option<u64>,
    /// Ignore Range headers (always 200 with the whole body).
    pub no_ranges: bool,
    /// While set, connections are dropped instead of answered (an outage).
    pub down: Arc<AtomicBool>,
}

/// Serves one byte vector over HTTP/1.1 with Range support.
pub struct TestServer {
    port: u16,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    /// Number of requests served.
    pub requests: Arc<AtomicU64>,
}

impl TestServer {
    pub fn start(data: Vec<u8>, opts: ServerOptions) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        listener.set_nonblocking(true).expect("nonblocking");
        let stop = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(AtomicU64::new(0));
        let data = Arc::new(data);
        let (stop2, req2) = (stop.clone(), requests.clone());
        let handle = std::thread::spawn(move || {
            let mut workers = Vec::new();
            while !stop2.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let (data, opts, stop, reqs) = (data.clone(), opts.clone(), stop2.clone(), req2.clone());
                        workers.push(std::thread::spawn(move || serve(stream, &data, &opts, &stop, &reqs)));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(2)),
                }
            }
            for w in workers {
                let _ = w.join();
            }
        });
        Self { port, stop, handle: Some(handle), requests }
    }

    pub fn url(&self, name: &str) -> String {
        format!("http://127.0.0.1:{}/{name}", self.port)
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn serve(stream: TcpStream, data: &[u8], opts: &ServerOptions, stop: &AtomicBool, reqs: &AtomicU64) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
    let Ok(write_half) = stream.try_clone() else { return };
    let mut out = write_half;
    let mut reader = BufReader::new(stream);
    loop {
        // Read one request head.
        let mut head = Vec::new();
        let mut line = String::new();
        loop {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => return,
                Ok(_) => {
                    if line == "\r\n" || line == "\n" {
                        break;
                    }
                    head.push(line.trim_end().to_string());
                    if head.len() > 100 {
                        return;
                    }
                }
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                    if head.is_empty() {
                        continue;
                    }
                }
                Err(_) => return,
            }
        }
        reqs.fetch_add(1, Ordering::Relaxed);
        if opts.down.load(Ordering::Relaxed) {
            return;
        }
        let range = head.iter().find_map(|h| {
            let (k, v) = h.split_once(':')?;
            if !k.eq_ignore_ascii_case("range") {
                return None;
            }
            let spec = v.trim().strip_prefix("bytes=")?;
            let (a, b) = spec.split_once('-')?;
            let a: u64 = a.parse().ok()?;
            let b: Option<u64> = if b.is_empty() { None } else { b.parse().ok() };
            Some((a, b))
        });
        let len = data.len() as u64;
        let (status, start, end) = match range {
            Some((a, b)) if !opts.no_ranges => {
                if opts.forbid_from.is_some_and(|f| a >= f) {
                    let _ = out.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n");
                    continue;
                }
                if a >= len {
                    let _ = out.write_all(format!("HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{len}\r\nContent-Length: 0\r\n\r\n").as_bytes());
                    continue;
                }
                let e = b.map_or(len - 1, |b| b.min(len - 1));
                (206, a, e + 1)
            }
            _ => (200, 0, len),
        };
        let mut resp = if status == 206 {
            format!("HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{}/{len}\r\n", end - 1)
        } else {
            "HTTP/1.1 200 OK\r\n".to_string()
        };
        resp.push_str(&format!("Content-Length: {}\r\nContent-Type: application/octet-stream\r\n\r\n", end - start));
        if out.write_all(resp.as_bytes()).is_err() {
            return;
        }
        for piece in data[start as usize..end as usize].chunks(16 * 1024) {
            if stop.load(Ordering::Relaxed) || opts.down.load(Ordering::Relaxed) || out.write_all(piece).is_err() {
                return;
            }
            if let Some(d) = opts.slow {
                std::thread::sleep(d);
            }
        }
        let _ = out.flush();
    }
}

/// 16-bit PCM WAV with a sine tone.
pub fn wav_sine(rate: u32, channels: u16, secs: f32, freq: f32) -> Vec<u8> {
    let frames = (rate as f32 * secs) as u32;
    let data_len = frames * u32::from(channels) * 2;
    let mut v = Vec::with_capacity(44 + data_len as usize);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + data_len).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&channels.to_le_bytes());
    v.extend_from_slice(&rate.to_le_bytes());
    v.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
    v.extend_from_slice(&(channels * 2).to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&data_len.to_le_bytes());
    for i in 0..frames {
        let s = ((i as f32 * freq * std::f32::consts::TAU / rate as f32).sin() * 0.5 * 32767.0) as i16;
        for _ in 0..channels {
            v.extend_from_slice(&s.to_le_bytes());
        }
    }
    v
}

/// Pseudo-random bytes (deterministic).
pub fn random_bytes(len: usize, seed: u64) -> Vec<u8> {
    let mut rng = fastrand::Rng::with_seed(seed);
    (0..len).map(|_| rng.u8(..)).collect()
}

/// A stream description pointing at `url`.
pub fn stream_info(id: &str, url: String, container: Container, len: Option<u64>) -> StreamInfo {
    StreamInfo {
        video_id: VideoId::new(id),
        url,
        codec: if container == Container::Wav { AudioCodec::Pcm } else { AudioCodec::Aac },
        container,
        itag: Some(140),
        content_length: len,
        ..Default::default()
    }
}

/// A fresh per-test directory under the system temp dir.
pub fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("gengfi-audio-it-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).expect("temp dir");
    d
}

/// Null-output config (never touches a real device).
pub fn null_config(fast: bool, cache_dir: Option<PathBuf>) -> AudioConfig {
    AudioConfig {
        output: OutputKind::Null,
        null_fast: fast,
        chunk_kib: 64,
        cache_dir,
        close_device_after_idle_secs: 1,
        ..Default::default()
    }
}

/// Reads a whole reader into memory (test sizes only).
pub fn read_all(mut r: impl Read) -> std::io::Result<Vec<u8>> {
    let mut v = Vec::new();
    r.read_to_end(&mut v)?;
    Ok(v)
}
