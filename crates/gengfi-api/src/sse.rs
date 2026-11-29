//! Server-Sent Events: `GET /api/v1/events`.
//!
//! Each client gets a writer thread that forwards `Host::subscribe()` events as
//! `event: <name>\ndata: <json>\n\n`, plus a `: ping` comment every 15 s. The
//! response is written straight to the connection (HTTP/1.1 chunked framing,
//! flushed per event) because `tiny_http`'s own chunked encoder buffers 8 KiB,
//! which would delay events indefinitely.

use crossbeam_channel::{Receiver, RecvTimeoutError};
use gengfi_model::Event;
use registry::Registry;
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Keep-alive comment period.
pub const PING_INTERVAL: Duration = Duration::from_secs(15);
/// Maximum simultaneous SSE clients.
pub const MAX_CLIENTS: usize = 32;
/// How often writer threads check for server shutdown.
const POLL: Duration = Duration::from_millis(200);

/// Shared state of all SSE writer threads.
#[derive(Default)]
pub struct SseHub {
    clients: AtomicUsize,
    stop: AtomicBool,
    threads: Registry,
}

/// Decrements the client count when a writer thread ends.
struct ClientGuard(Arc<SseHub>);

impl Drop for ClientGuard {
    fn drop(&mut self) {
        self.0.clients.fetch_sub(1, Ordering::AcqRel);
    }
}

impl SseHub {
    /// Connected clients.
    pub fn clients(&self) -> usize {
        self.clients.load(Ordering::Acquire)
    }

    /// Reserves a client slot; `false` when [`MAX_CLIENTS`] are connected.
    fn try_reserve(&self) -> bool {
        let mut n = self.clients.load(Ordering::Acquire);
        while n < MAX_CLIENTS {
            match self.clients.compare_exchange_weak(n, n + 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return true,
                Err(actual) => n = actual,
            }
        }
        false
    }

    /// Starts streaming `events` to `writer` (the raw connection). Returns
    /// `false` (and drops the writer) when no slot is available.
    pub fn spawn(self: &Arc<Self>, writer: Box<dyn Write + Send>, events: Receiver<Event>) -> std::io::Result<bool> {
        if self.stop.load(Ordering::Acquire) || !self.try_reserve() {
            return Ok(false);
        }
        let guard = ClientGuard(self.clone());
        let hub = self.clone();
        let handle = std::thread::Builder::new().name("gengfi-sse".into()).spawn(move || {
            let _guard = guard;
            stream_events(writer, &events, &hub.stop);
        })?;
        self.threads.push(handle);
        Ok(true)
    }

    /// Ends every stream and waits (bounded) for the writer threads.
    pub fn shutdown(&self, timeout: Duration) {
        self.stop.store(true, Ordering::Release);
        self.threads.join_all(timeout);
    }
}

/// Formats one event as an SSE message (`None` if it cannot be serialized).
pub fn format_event(event: &Event) -> Option<String> {
    let json = serde_json::to_string(event).ok()?;
    Some(format!("event: {}\ndata: {json}\n\n", event.name()))
}

fn write_chunk(w: &mut dyn Write, payload: &[u8]) -> std::io::Result<()> {
    write!(w, "{:X}\r\n", payload.len())?;
    w.write_all(payload)?;
    w.write_all(b"\r\n")?;
    w.flush()
}

fn stream_events(mut w: Box<dyn Write + Send>, events: &Receiver<Event>, stop: &AtomicBool) {
    let head = "HTTP/1.1 200 OK\r\n\
                Content-Type: text/event-stream; charset=utf-8\r\n\
                Cache-Control: no-cache\r\n\
                X-Content-Type-Options: nosniff\r\n\
                Connection: close\r\n\
                Transfer-Encoding: chunked\r\n\r\n";
    if w.write_all(head.as_bytes()).and_then(|_| w.flush()).is_err() {
        return;
    }
    let mut last_write = Instant::now();
    let result: std::io::Result<()> = (|| {
        write_chunk(&mut *w, b"retry: 2000\n\n")?;
        loop {
            if stop.load(Ordering::Acquire) {
                return Ok(());
            }
            match events.recv_timeout(POLL) {
                Ok(event) => {
                    let end = matches!(event, Event::Shutdown);
                    if let Some(msg) = format_event(&event) {
                        write_chunk(&mut *w, msg.as_bytes())?;
                        last_write = Instant::now();
                    }
                    if end {
                        return Ok(());
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    if last_write.elapsed() >= PING_INTERVAL {
                        write_chunk(&mut *w, b": ping\n\n")?;
                        last_write = Instant::now();
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
        }
    })();
    if result.is_ok() {
        // Terminating chunk: the client sees a clean end of stream.
        let _ = w.write_all(b"0\r\n\r\n").and_then(|_| w.flush());
    }
}

/// Minimal registry of joinable threads (no extra dependency).
mod registry {
    use std::sync::Mutex;
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};

    #[derive(Default)]
    pub struct Registry(Mutex<Vec<JoinHandle<()>>>);

    impl Registry {
        /// Adds a handle, dropping (detaching) already finished ones.
        pub fn push(&self, handle: JoinHandle<()>) {
            if let Ok(mut v) = self.0.lock() {
                v.retain(|h| !h.is_finished());
                v.push(handle);
            }
        }

        /// Joins all threads that finish before `timeout`; others are detached.
        pub fn join_all(&self, timeout: Duration) {
            let handles: Vec<JoinHandle<()>> = match self.0.lock() {
                Ok(mut v) => std::mem::take(&mut *v),
                Err(_) => return,
            };
            let deadline = Instant::now() + timeout;
            for h in handles {
                while !h.is_finished() && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(10));
                }
                if h.is_finished() {
                    let _ = h.join();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_model::PlaybackStatus;

    #[test]
    fn event_format() {
        let msg = format_event(&Event::StatusChanged { status: PlaybackStatus::Playing }).unwrap();
        assert_eq!(msg, "event: status_changed\ndata: {\"type\":\"status_changed\",\"status\":\"playing\"}\n\n");
    }

    #[derive(Clone, Default)]
    struct Sink(Arc<std::sync::Mutex<Vec<u8>>>);
    impl Write for Sink {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn streams_until_shutdown_event() {
        let hub = Arc::new(SseHub::default());
        let (tx, rx) = crossbeam_channel::bounded(8);
        let sink = Sink::default();
        assert!(hub.spawn(Box::new(sink.clone()), rx).unwrap());
        assert_eq!(hub.clients(), 1);
        tx.send(Event::Notice { message: "hi".into() }).unwrap();
        tx.send(Event::Shutdown).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while hub.clients() > 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        hub.shutdown(Duration::from_secs(2));
        assert_eq!(hub.clients(), 0);
        let text = String::from_utf8(sink.0.lock().unwrap().clone()).unwrap();
        assert!(text.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(text.contains("event: notice\ndata: {\"type\":\"notice\",\"message\":\"hi\"}\n\n"));
        assert!(text.contains("event: shutdown"));
        assert!(text.ends_with("0\r\n\r\n"));
        // No new clients after shutdown.
        let (_tx, rx) = crossbeam_channel::bounded(1);
        assert!(!hub.spawn(Box::new(Sink::default()), rx).unwrap());
    }
}
