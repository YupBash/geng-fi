//! Spawns hook commands without a console window and kills them when they
//! exceed their timeout or when the extension stops. Only children spawned
//! here are ever killed.

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// How often a watcher checks its child.
const POLL: Duration = Duration::from_millis(50);

/// A fully rendered command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invocation {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub working_dir: Option<PathBuf>,
    pub timeout: Duration,
}

/// Bounded pool of watched child processes.
pub struct Runner {
    running: Arc<AtomicUsize>,
    shutdown: Arc<AtomicBool>,
    max_concurrent: usize,
}

/// Why an invocation was not started.
#[derive(Debug)]
pub enum SpawnError {
    /// `max_concurrent` children are already running.
    Busy,
    /// The OS refused to start the program.
    Io(std::io::Error),
}

impl std::fmt::Display for SpawnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SpawnError::Busy => f.write_str("too many hook commands are still running"),
            SpawnError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl Runner {
    /// Creates a runner allowing at most `max_concurrent` live children.
    pub fn new(max_concurrent: usize) -> Self {
        Self {
            running: Arc::new(AtomicUsize::new(0)),
            shutdown: Arc::new(AtomicBool::new(false)),
            max_concurrent: max_concurrent.max(1),
        }
    }

    /// Number of children currently alive.
    pub fn running(&self) -> usize {
        self.running.load(Ordering::SeqCst)
    }

    /// Starts `inv` and a watcher thread that enforces its timeout.
    pub fn spawn(&self, inv: &Invocation, label: &str) -> Result<(), SpawnError> {
        if self.running.fetch_add(1, Ordering::SeqCst) >= self.max_concurrent {
            self.running.fetch_sub(1, Ordering::SeqCst);
            return Err(SpawnError::Busy);
        }
        let child = match build_command(inv).spawn() {
            Ok(child) => child,
            Err(e) => {
                self.running.fetch_sub(1, Ordering::SeqCst);
                return Err(SpawnError::Io(e));
            }
        };
        let running = self.running.clone();
        let shutdown = self.shutdown.clone();
        let timeout = inv.timeout;
        let label = label.to_owned();
        let watcher = std::thread::Builder::new()
            .name("legato-hook".into())
            .spawn(move || {
                watch(child, timeout, &shutdown, &label);
                running.fetch_sub(1, Ordering::SeqCst);
            });
        if let Err(e) = watcher {
            // The child was moved into the failed closure and dropped; it keeps
            // running unwatched, which is the best we can do here.
            self.running.fetch_sub(1, Ordering::SeqCst);
            tracing::warn!("hooks: cannot start watcher thread: {e}");
        }
        Ok(())
    }

    /// Kills every child still running (their watchers notice within `POLL`).
    pub fn shutdown(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
    }

    /// Waits up to `limit` for all watchers to finish (used after `shutdown`).
    pub fn wait_idle(&self, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        while self.running() > 0 {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(POLL);
        }
        true
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn build_command(inv: &Invocation) -> Command {
    let mut cmd = Command::new(&inv.program);
    cmd.args(&inv.args)
        .envs(inv.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(dir) = &inv.working_dir {
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        /// `CREATE_NO_WINDOW`: console programs get no visible console.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn watch(mut child: Child, timeout: Duration, shutdown: &AtomicBool, label: &str) {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    tracing::debug!("hooks: `{label}` exited with {status}");
                }
                return;
            }
            Ok(None) => {}
            Err(e) => {
                tracing::warn!("hooks: cannot poll `{label}`: {e}");
                return;
            }
        }
        let stopping = shutdown.load(Ordering::SeqCst);
        if stopping || Instant::now() >= deadline {
            if !stopping {
                tracing::warn!("hooks: `{label}` timed out after {timeout:?}; killing it");
            }
            let _ = child.kill();
            let _ = child.wait();
            return;
        }
        std::thread::sleep(POLL);
    }
}
