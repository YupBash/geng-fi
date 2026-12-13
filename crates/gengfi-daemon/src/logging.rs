//! Logging: daily rolling file in the log directory (7 files kept) plus
//! stderr when a console is attached. Filter syntax is `RUST_LOG`'s
//! (`info`, `gengfi_core=debug,info`, ...); the default level is `info`.

use std::path::Path;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{Builder, Rotation};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::SubscriberExt;

/// Number of daily log files kept.
pub const MAX_LOG_FILES: usize = 7;

/// Filter used when `RUST_LOG` is not set: `info`, minus symphonia's noisy
/// container warnings ("skipped 4 bytes of junk") on every YouTube stream.
pub const DEFAULT_FILTER: &str = "info,symphonia_format_isomp4=error,symphonia_core=error";

/// Keeps the background log writer alive; dropping it flushes the file.
pub struct LogGuard {
    _file: Option<WorkerGuard>,
}

/// Installs the global subscriber. Never fails: without a usable log
/// directory the daemon logs to stderr only.
pub fn init(log_dir: &Path, to_stderr: bool) -> LogGuard {
    let filter = || EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT_FILTER));
    let appender = Builder::new()
        .rotation(Rotation::DAILY)
        .filename_prefix("geng-fi-service")
        .filename_suffix("log")
        .max_log_files(MAX_LOG_FILES)
        .build(log_dir);
    let (file_layer, guard, file_error) = match appender {
        Ok(appender) => {
            let (writer, guard) = tracing_appender::non_blocking::NonBlockingBuilder::default()
                .lossy(true)
                .thread_name("gengfi-log")
                .finish(appender);
            let layer = tracing_subscriber::fmt::layer().with_ansi(false).with_target(true).with_writer(writer);
            (Some(layer), Some(guard), None)
        }
        Err(e) => (None, None, Some(e.to_string())),
    };
    let stderr_layer = to_stderr
        .then(|| tracing_subscriber::fmt::layer().with_ansi(false).with_target(false).with_writer(std::io::stderr));
    // Not `try_init`: that also claims the `log` crate's logger, which the
    // Android app already gave to logcat, and then installed nothing at all.
    let subscriber = tracing_subscriber::registry().with(filter()).with(file_layer).with(stderr_layer);
    if tracing::subscriber::set_global_default(subscriber).is_err() {
        eprintln!("geng-fi-service: a global logger was already installed");
    }
    if let Some(e) = file_error {
        tracing::warn!("cannot open the log directory {}: {e}", log_dir.display());
    }
    LogGuard { _file: guard }
}
