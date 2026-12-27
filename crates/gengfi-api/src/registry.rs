//! Minimal registry of joinable threads (no extra dependency).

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
        let me = std::thread::current().id();
        for h in handles.into_iter().filter(|h| h.thread().id() != me) {
            while !h.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            if h.is_finished() {
                let _ = h.join();
            }
        }
    }
}
