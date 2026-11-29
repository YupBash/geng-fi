//! Lightweight diagnostics (memory, buffers, caches, network, extensions) exposed
//! by the daemon at `GET /api/v1/diagnostics` and shown in the GUI.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Diagnostics {
    pub version: String,
    pub uptime_secs: u64,
    pub process: ProcessStats,
    pub audio: AudioDiagnostics,
    #[serde(default)]
    pub caches: Vec<CacheStats>,
    pub network: NetworkStats,
    #[serde(default)]
    pub extensions: Vec<ExtensionStatus>,
    /// Number of connected event-stream (SSE) clients.
    #[serde(default)]
    pub api_clients: u32,
}

/// Process memory as reported by the OS (Windows: `GetProcessMemoryInfo`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessStats {
    pub pid: u32,
    /// Resident memory (Task Manager "Working set").
    pub working_set_bytes: u64,
    pub peak_working_set_bytes: u64,
    /// Committed private memory (Task Manager "Commit size" / "Memory" column).
    pub private_bytes: u64,
    pub thread_count: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AudioDiagnostics {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    pub device_sample_rate: u32,
    pub device_channels: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_sample_rate: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codec: Option<String>,
    /// Decoded audio currently queued for the device.
    pub buffer_ms: u32,
    pub buffer_capacity_ms: u32,
    pub underruns: u64,
    /// Bytes downloaded for the current source.
    pub stream_downloaded_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_total_bytes: Option<u64>,
    /// `true` while the output device stream is open.
    pub device_open: bool,
    /// Resampling active (source rate != device rate).
    pub resampling: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheStats {
    pub name: String,
    pub entries: u64,
    pub bytes: u64,
    pub capacity_bytes: u64,
    pub hits: u64,
    pub misses: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkStats {
    pub requests: u64,
    pub errors: u64,
    pub bytes_received: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// `true` when the last request succeeded (simple online indicator).
    pub online: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionState {
    #[default]
    Registered,
    Running,
    Stopped,
    /// Failed to start or panicked; see `last_error`.
    Failed,
    Disabled,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionStatus {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    pub state: ExtensionState,
    /// Events dropped because the extension was too slow to consume them.
    #[serde(default)]
    pub events_dropped: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

/// Formats a byte count for humans (`12.3 MB`).
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_formatting() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(25 * 1024 * 1024), "25.0 MB");
    }
}
