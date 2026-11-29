//! Process inspection: names of running processes (for game detection) and
//! memory statistics (for diagnostics). Read-only ToolHelp / PSAPI queries: no
//! handle to another process is ever opened with more than
//! `PROCESS_QUERY_LIMITED_INFORMATION`, and no memory is read.

use gengfi_model::Result;
use gengfi_model::diagnostics::ProcessStats;

/// A running process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessEntry {
    pub pid: u32,
    /// Lower-cased executable file name (`deadlock.exe`).
    pub name: String,
    pub threads: u32,
}

/// Lower-cased executable names of every running process (sorted, deduplicated).
pub fn running_process_names() -> Result<Vec<String>> {
    let mut names: Vec<String> = running_processes()?.into_iter().map(|p| p.name).collect();
    names.sort_unstable();
    names.dedup();
    Ok(names)
}

/// Memory statistics of the current process.
pub fn current_process_stats() -> Result<ProcessStats> {
    process_stats(std::process::id())
}

pub use imp::{process_stats, running_processes};

/// Whether a full-screen app (typically a game) owns the screen, from the
/// shell's notification state (`SHQueryUserNotificationState`): `true` for
/// `QUNS_RUNNING_D3D_FULL_SCREEN` (exclusive full screen) and `QUNS_BUSY`
/// (a borderless full-screen window). Read-only: no other process is touched.
pub fn fullscreen_app_running() -> Result<bool> {
    imp_fullscreen::query()
}

/// Maps a `QUERY_USER_NOTIFICATION_STATE` value to "a full-screen app runs".
pub fn is_fullscreen_state(state: i32) -> bool {
    // QUNS_BUSY = 2, QUNS_RUNNING_D3D_FULL_SCREEN = 3.
    matches!(state, 2 | 3)
}

#[cfg(windows)]
mod imp_fullscreen {
    use gengfi_model::{GengfiError, Result};
    use windows_sys::Win32::UI::Shell::{QUERY_USER_NOTIFICATION_STATE, SHQueryUserNotificationState};

    pub fn query() -> Result<bool> {
        let mut state: QUERY_USER_NOTIFICATION_STATE = 0;
        // SAFETY: `state` is a valid out pointer for the duration of the call.
        let hr = unsafe { SHQueryUserNotificationState(&mut state) };
        if hr < 0 {
            return Err(GengfiError::io(format!("SHQueryUserNotificationState failed (HRESULT {hr:#x})")));
        }
        Ok(super::is_fullscreen_state(state))
    }
}

#[cfg(not(windows))]
mod imp_fullscreen {
    pub fn query() -> gengfi_model::Result<bool> {
        Ok(false)
    }
}

#[cfg(windows)]
mod imp {
    use super::ProcessEntry;
    use crate::ffi::{
        CURRENT_PROCESS, CreateToolhelp32Snapshot, K32GetProcessMemoryInfo, OpenProcess, Process32FirstW,
        Process32NextW,
    };
    use crate::util::{OwnedHandle, from_wide, last_error};
    use gengfi_model::diagnostics::ProcessStats;
    use gengfi_model::{GengfiError, Result};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    use windows_sys::Win32::System::ProcessStatus::{PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
    use windows_sys::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION;

    /// Every running process (ToolHelp process snapshot).
    pub fn running_processes() -> Result<Vec<ProcessEntry>> {
        // SAFETY: the snapshot handle is owned and closed by OwnedHandle; the entry
        // struct is initialised with its size as required by the API.
        unsafe {
            let snap = OwnedHandle::new(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0))
                .ok_or_else(|| last_error("CreateToolhelp32Snapshot"))?;
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            let mut out = Vec::with_capacity(256);
            if Process32FirstW(snap.0, &mut entry) == 0 {
                return Err(last_error("Process32FirstW"));
            }
            loop {
                out.push(ProcessEntry {
                    pid: entry.th32ProcessID,
                    name: from_wide(&entry.szExeFile).to_lowercase(),
                    threads: entry.cntThreads,
                });
                if Process32NextW(snap.0, &mut entry) == 0 {
                    break;
                }
            }
            Ok(out)
        }
    }

    /// Working set, peak working set, private bytes and thread count of `pid`
    /// (the thread count comes from a ToolHelp snapshot).
    pub fn process_stats(pid: u32) -> Result<ProcessStats> {
        // SAFETY: the counters struct is sized correctly; the process handle (when
        // not the current-process pseudo handle) is owned and closed.
        let (working, peak, private) = unsafe {
            let owned;
            let handle = if pid == std::process::id() {
                CURRENT_PROCESS
            } else {
                owned = OwnedHandle::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid))
                    .ok_or_else(|| last_error("OpenProcess"))?;
                owned.0
            };
            let mut counters: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
            counters.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
            if K32GetProcessMemoryInfo(handle, (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(), counters.cb) == 0
            {
                return Err(last_error("GetProcessMemoryInfo"));
            }
            (counters.WorkingSetSize as u64, counters.PeakWorkingSetSize as u64, counters.PrivateUsage as u64)
        };
        let thread_count = running_processes()?
            .into_iter()
            .find(|p| p.pid == pid)
            .map(|p| p.threads)
            .ok_or_else(|| GengfiError::not_found(format!("process {pid}")))?;
        Ok(ProcessStats {
            pid,
            working_set_bytes: working,
            peak_working_set_bytes: peak,
            private_bytes: private,
            thread_count,
        })
    }
}

#[cfg(not(windows))]
mod imp {
    use super::ProcessEntry;
    use gengfi_model::diagnostics::ProcessStats;
    use gengfi_model::{GengfiError, Result};

    /// Unsupported on this platform.
    pub fn running_processes() -> Result<Vec<ProcessEntry>> {
        Err(GengfiError::unsupported("process listing is only implemented on Windows"))
    }

    /// Unsupported on this platform.
    pub fn process_stats(_pid: u32) -> Result<ProcessStats> {
        Err(GengfiError::unsupported("process statistics are only implemented on Windows"))
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn current_executable_is_listed() {
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().to_string_lossy().to_lowercase();
        let names = running_process_names().unwrap();
        assert!(names.contains(&name), "{name} not in {} processes", names.len());
    }

    #[test]
    fn current_process_has_memory_and_threads() {
        let stats = current_process_stats().unwrap();
        assert_eq!(stats.pid, std::process::id());
        assert!(stats.working_set_bytes > 0);
        assert!(stats.peak_working_set_bytes >= stats.working_set_bytes);
        assert!(stats.private_bytes > 0);
        assert!(stats.thread_count >= 1);
    }
}
