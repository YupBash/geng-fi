//! Server-Sent Events parsing and a self-healing listener thread.

use crate::Client;
use legato_model::{Event, LegatoError, Result};
use std::io::{BufRead, BufReader, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

/// Blocking iterator over the daemon's SSE stream. Unknown event types (from a
/// newer daemon) are skipped rather than ending the stream.
pub struct EventStream {
    reader: BufReader<Box<dyn Read + Send>>,
    line: String,
}

impl EventStream {
    pub fn new(reader: impl Read + Send + 'static) -> Self {
        Self { reader: BufReader::with_capacity(16 * 1024, Box::new(reader)), line: String::new() }
    }
}

impl Iterator for EventStream {
    type Item = Result<Event>;

    fn next(&mut self) -> Option<Self::Item> {
        let mut data = String::new();
        loop {
            self.line.clear();
            match self.reader.read_line(&mut self.line) {
                Ok(0) => return None, // stream closed
                Ok(_) => {}
                Err(e) => return Some(Err(LegatoError::network(format!("event stream: {e}")))),
            }
            let line = self.line.trim_end_matches(['\r', '\n']);
            if line.is_empty() {
                if data.is_empty() {
                    continue; // keep-alive or stray blank line
                }
                match serde_json::from_str::<Event>(&data) {
                    Ok(ev) => return Some(Ok(ev)),
                    Err(_) => {
                        data.clear(); // unknown/newer event type: skip
                        continue;
                    }
                }
            }
            if line.starts_with(':') {
                continue; // comment / ping
            }
            if let Some(rest) = line.strip_prefix("data:") {
                if !data.is_empty() {
                    data.push('\n');
                }
                data.push_str(rest.strip_prefix(' ').unwrap_or(rest));
            }
            // `event:`, `id:` and `retry:` fields are not needed: the JSON is self-describing.
        }
    }
}

/// Notifications delivered by [`spawn_event_listener`].
#[derive(Debug, Clone, PartialEq)]
pub enum ClientEvent {
    /// (Re)connected; a `Event::Snapshot` follows immediately.
    Connected,
    Event(Box<Event>),
    /// Connection lost or refused; the listener retries with backoff.
    Disconnected(String),
}

/// Stops the listener when dropped (best effort: the thread exits at its next
/// wake-up or event).
pub struct ListenerHandle {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl ListenerHandle {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }
    pub fn is_running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }
}

impl Drop for ListenerHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Do not join: the thread may be blocked in a read; it is detached and
        // exits on its own when the stream yields or closes.
        let _ = self.thread.take();
    }
}

/// Keeps an event subscription alive in a background thread, reconnecting with
/// exponential backoff (0.5 s → 10 s). `on_event` runs on the listener thread.
pub fn spawn_event_listener<F>(client: Client, mut on_event: F) -> ListenerHandle
where
    F: FnMut(ClientEvent) + Send + 'static,
{
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = stop.clone();
    let thread = std::thread::Builder::new()
        .name("legato-events".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            let mut backoff = Duration::from_millis(500);
            while !stop_flag.load(Ordering::SeqCst) {
                match client.events() {
                    Ok(stream) => {
                        backoff = Duration::from_millis(500);
                        on_event(ClientEvent::Connected);
                        for item in stream {
                            if stop_flag.load(Ordering::SeqCst) {
                                return;
                            }
                            match item {
                                Ok(Event::Shutdown) => {
                                    on_event(ClientEvent::Event(Box::new(Event::Shutdown)));
                                    break;
                                }
                                Ok(ev) => on_event(ClientEvent::Event(Box::new(ev))),
                                Err(e) => {
                                    on_event(ClientEvent::Disconnected(e.message));
                                    break;
                                }
                            }
                        }
                        on_event(ClientEvent::Disconnected("event stream closed".into()));
                    }
                    Err(e) => on_event(ClientEvent::Disconnected(e.message)),
                }
                // Sleep in small slices so `stop()` is honored quickly.
                let mut slept = Duration::ZERO;
                while slept < backoff && !stop_flag.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(100));
                    slept += Duration::from_millis(100);
                }
                backoff = (backoff * 2).min(Duration::from_secs(10));
            }
        })
        .expect("spawn event listener thread");
    ListenerHandle { stop, thread: Some(thread) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use legato_model::PlaybackStatus;

    #[test]
    fn parses_sse_frames() {
        let raw = concat!(
            ": ping\n\n",
            "event: status_changed\n",
            "data: {\"type\":\"status_changed\",\"status\":\"playing\"}\n\n",
            "event: future_event\n",
            "data: {\"type\":\"something_new\"}\n\n",
            "data: {\"type\":\"volume_changed\",\r\n",
            "data: \"volume\":42,\"muted\":false}\r\n\r\n",
        );
        let events: Vec<Event> = EventStream::new(std::io::Cursor::new(raw.as_bytes().to_vec()))
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(
            events,
            vec![
                Event::StatusChanged { status: PlaybackStatus::Playing },
                Event::VolumeChanged { volume: 42, muted: false },
            ]
        );
    }
}
