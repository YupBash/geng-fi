//! Output level of other apps' audio sessions (voice-chat ducking).
//!
//! [`SessionMeter`] reports the current peak of every audio session on every
//! active playback device, with the executable name of the process that owns
//! it: the same information the Windows volume mixer shows. It goes through
//! the public Core Audio API (`IAudioSessionManager2`, `IAudioMeterInformation`);
//! no other process is opened beyond reading its name, nothing is injected or
//! hooked, and the audio itself is never captured.
//!
//! The session list is cached and rebuilt every [`REFRESH`] (new sessions,
//! devices plugged in or removed) and right after a session stops answering.
//! Off Windows the meter reports nothing.

use std::time::Duration;

/// How often the list of devices and sessions is rebuilt.
pub const REFRESH: Duration = Duration::from_secs(2);

/// The current level of one audio session.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionPeak {
    pub pid: u32,
    /// Lower-cased executable file name (`discord.exe`).
    pub exe: String,
    /// Peak sample of the last device period, 0.0..=1.0.
    pub peak: f32,
}

/// Reads the level of the audio sessions of other apps.
///
/// On Windows it initialises COM (multithreaded apartment) on the thread that
/// creates it and must stay on that thread: create it on the polling thread.
pub struct SessionMeter {
    imp: imp::Meter,
}

impl SessionMeter {
    /// A meter for the calling thread. The device list is read on the first
    /// call to [`SessionMeter::peaks`].
    pub fn new() -> Self {
        Self { imp: imp::Meter::new() }
    }

    /// Peaks of the sessions whose executable name (lower-cased) passes
    /// `wanted`. Sessions of this process are skipped. Errors are not fatal:
    /// a session or device that fails is left out until the next refresh.
    pub fn peaks(&mut self, wanted: &dyn Fn(&str) -> bool) -> Vec<SessionPeak> {
        self.imp.peaks(wanted)
    }
}

impl Default for SessionMeter {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(windows)]
mod imp {
    use super::{REFRESH, SessionPeak};
    use std::collections::HashMap;
    use std::time::Instant;
    use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
    use windows::Win32::Media::Audio::{
        AudioSessionStateExpired, DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2,
        IMMDeviceEnumerator, MMDeviceEnumerator, eRender,
    };
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    };
    use windows::core::Interface;

    struct Session {
        pid: u32,
        exe: String,
        meter: IAudioMeterInformation,
    }

    pub(super) struct Meter {
        /// `CoInitializeEx` succeeded: `CoUninitialize` on drop.
        com: bool,
        enumerator: Option<IMMDeviceEnumerator>,
        sessions: Vec<Session>,
        refreshed_at: Option<Instant>,
        own_pid: u32,
    }

    impl Meter {
        pub(super) fn new() -> Self {
            // SAFETY: plain COM initialisation of this thread. RPC_E_CHANGED_MODE
            // (the thread already has another apartment) still lets us use COM,
            // but then we must not uninitialise it.
            let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
            Self { com, enumerator: None, sessions: Vec::new(), refreshed_at: None, own_pid: std::process::id() }
        }

        pub(super) fn peaks(&mut self, wanted: &dyn Fn(&str) -> bool) -> Vec<SessionPeak> {
            if self.refreshed_at.is_none_or(|t| t.elapsed() >= REFRESH) {
                self.refresh();
            }
            let mut out = Vec::new();
            let mut lost = false;
            for s in self.sessions.iter().filter(|s| wanted(&s.exe)) {
                // SAFETY: `meter` is a live interface pointer owned by `s`.
                match unsafe { s.meter.GetPeakValue() } {
                    Ok(peak) => out.push(SessionPeak { pid: s.pid, exe: s.exe.clone(), peak: peak.clamp(0.0, 1.0) }),
                    // The device went away (AUDCLNT_E_DEVICE_INVALIDATED...).
                    Err(_) => lost = true,
                }
            }
            if lost {
                self.refreshed_at = None;
            }
            out
        }

        /// Rebuilds the session list of every active playback device.
        fn refresh(&mut self) {
            self.refreshed_at = Some(Instant::now());
            self.sessions.clear();
            let enumerator = match self.enumerator.clone() {
                Some(e) => e,
                // SAFETY: standard creation of the MMDevice enumerator.
                None => match unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) } {
                    Ok(e) => e,
                    Err(e) => {
                        tracing::debug!("audio meter: no device enumerator: {e}");
                        return;
                    }
                },
            };
            let names: HashMap<u32, String> = crate::process::running_processes()
                .map(|list| list.into_iter().map(|p| (p.pid, p.name)).collect())
                .unwrap_or_default();
            match self.read_sessions(&enumerator, &names) {
                Ok(sessions) => {
                    self.sessions = sessions;
                    self.enumerator = Some(enumerator);
                }
                Err(e) => {
                    tracing::debug!("audio meter: cannot list the playback devices: {e}");
                    self.enumerator = None;
                }
            }
        }

        fn read_sessions(
            &self,
            enumerator: &IMMDeviceEnumerator,
            names: &HashMap<u32, String>,
        ) -> windows::core::Result<Vec<Session>> {
            let mut out = Vec::new();
            // SAFETY: COM calls on live interfaces; every returned interface is
            // reference-counted by the `windows` crate.
            unsafe {
                let devices = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
                for i in 0..devices.GetCount()? {
                    let manager = devices.Item(i).and_then(|d| d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None));
                    let list = match manager.and_then(|m| m.GetSessionEnumerator()) {
                        Ok(list) => list,
                        Err(e) => {
                            // A device can disappear while we enumerate.
                            tracing::debug!("audio meter: skipping device {i}: {e}");
                            continue;
                        }
                    };
                    for j in 0..list.GetCount().unwrap_or(0) {
                        let Ok(control) = list.GetSession(j) else { continue };
                        let Ok(control) = control.cast::<IAudioSessionControl2>() else { continue };
                        if control.GetState().is_ok_and(|s| s == AudioSessionStateExpired) {
                            continue;
                        }
                        // System sounds have pid 0; skip our own sessions too.
                        let Ok(pid) = control.GetProcessId() else { continue };
                        if pid == 0 || pid == self.own_pid {
                            continue;
                        }
                        let Some(exe) = names.get(&pid) else { continue };
                        let Ok(meter) = control.cast::<IAudioMeterInformation>() else { continue };
                        out.push(Session { pid, exe: exe.clone(), meter });
                    }
                }
            }
            Ok(out)
        }
    }

    impl Drop for Meter {
        fn drop(&mut self) {
            // Release every interface before leaving the apartment.
            self.sessions.clear();
            self.enumerator = None;
            if self.com {
                // SAFETY: balances the successful CoInitializeEx of this thread.
                unsafe { CoUninitialize() };
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::SessionPeak;

    pub(super) struct Meter;

    impl Meter {
        pub(super) fn new() -> Self {
            Self
        }

        pub(super) fn peaks(&mut self, _wanted: &dyn Fn(&str) -> bool) -> Vec<SessionPeak> {
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meter_reads_without_failing() {
        let mut meter = SessionMeter::new();
        let all = meter.peaks(&|_| true);
        assert!(all.iter().all(|s| (0.0..=1.0).contains(&s.peak) && !s.exe.is_empty()));
        assert!(all.iter().all(|s| s.pid != std::process::id()), "our own sessions are skipped");
        assert!(meter.peaks(&|_| false).is_empty(), "the filter applies");
        #[cfg(not(windows))]
        assert!(all.is_empty());
    }
}
