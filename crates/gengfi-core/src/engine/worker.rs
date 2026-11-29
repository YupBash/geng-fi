//! Small worker pool for blocking backend calls (catalog, resolver). Results are
//! posted back to the engine loop through a channel.

use crossbeam_channel::{Receiver, Sender, TrySendError};
use std::panic::{AssertUnwindSafe, catch_unwind};

/// Maximum number of queued (not yet running) jobs.
const QUEUE_CAPACITY: usize = 64;

/// A unit of blocking work producing a result of type `R`.
pub(crate) type Job<R> = Box<dyn FnOnce() -> R + Send + 'static>;

/// Fixed-size pool. Dropping it lets the threads exit once their current job
/// finishes (they are not joined: a job may be stuck in a network call).
pub(crate) struct WorkerPool<R: Send + 'static> {
    tx: Sender<Job<R>>,
    threads: usize,
}

impl<R: Send + 'static> WorkerPool<R> {
    /// Spawns `threads` workers; `on_panic` converts a panicking job into a result.
    pub(crate) fn new(threads: usize, results: Sender<R>, on_panic: fn(String) -> R) -> Self {
        let (tx, rx) = crossbeam_channel::bounded::<Job<R>>(QUEUE_CAPACITY);
        let mut spawned = 0;
        for i in 0..threads {
            let rx: Receiver<Job<R>> = rx.clone();
            let results = results.clone();
            let builder = std::thread::Builder::new().name(format!("gengfi-worker-{i}"));
            let res = builder.spawn(move || {
                while let Ok(job) = rx.recv() {
                    let out = catch_unwind(AssertUnwindSafe(job)).unwrap_or_else(|p| on_panic(panic_message(&*p)));
                    if results.send(out).is_err() {
                        break;
                    }
                }
            });
            match res {
                Ok(_) => spawned += 1,
                Err(e) => tracing::error!("cannot spawn worker thread: {e}"),
            }
        }
        Self { tx, threads: spawned }
    }

    /// Queues a job; `false` when the pool is saturated or has no threads.
    pub(crate) fn submit(&self, job: Job<R>) -> bool {
        if self.threads == 0 {
            return false;
        }
        match self.tx.try_send(job) {
            Ok(()) => true,
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => false,
        }
    }
}

/// Best-effort text of a panic payload.
pub(crate) fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "panic".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn runs_jobs_and_survives_panics() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let pool = WorkerPool::new(2, tx, |m| format!("panicked: {m}"));
        assert!(pool.submit(Box::new(|| "a".to_string())));
        assert!(pool.submit(Box::new(|| panic!("boom"))));
        assert!(pool.submit(Box::new(|| "b".to_string())));
        let mut got: Vec<String> = (0..3).map(|_| rx.recv_timeout(Duration::from_secs(5)).unwrap()).collect();
        got.sort();
        assert_eq!(got, ["a", "b", "panicked: boom"]);
    }
}
