//! Memory usage of the GUI process itself (Diagnostics page).

/// Working set and private bytes of this process.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GuiMemory {
    pub working_set_bytes: u64,
    pub private_bytes: u64,
}

/// Reads the current process memory counters (`None` if unavailable).
#[cfg(windows)]
pub fn current() -> Option<GuiMemory> {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..Default::default()
    };
    // SAFETY: `GetCurrentProcess` returns a pseudo handle that needs no closing;
    // the pointer refers to a properly sized, writable PROCESS_MEMORY_COUNTERS_EX
    // whose `cb` field announces that size.
    let ok = unsafe {
        K32GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&mut counters as *mut PROCESS_MEMORY_COUNTERS_EX).cast::<PROCESS_MEMORY_COUNTERS>(),
            counters.cb,
        )
    };
    (ok != 0).then_some(GuiMemory {
        working_set_bytes: counters.WorkingSetSize as u64,
        private_bytes: counters.PrivateUsage as u64,
    })
}

/// Reads the current process memory counters (`None` if unavailable).
#[cfg(not(windows))]
pub fn current() -> Option<GuiMemory> {
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_own_memory() {
        if let Some(m) = super::current() {
            assert!(m.working_set_bytes > 0);
        }
    }
}
