//! Process-level helpers: single-instance guard, user locale, console attach.

pub use imp::{SingleInstance, attach_parent_console, user_locale};

#[cfg(windows)]
mod imp {
    use crate::util::{OwnedHandle, from_wide, last_error, wide};
    use legato_model::{LegatoError, Result};
    use crate::ffi::{AttachConsole, CreateMutexW, GetUserDefaultLocaleName, last_error_code};
    use windows_sys::Win32::Foundation::ERROR_ALREADY_EXISTS;
    use windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS;

    /// Holds a named mutex for the lifetime of the value; a second process asking
    /// for the same name gets `None` from [`SingleInstance::acquire`].
    pub struct SingleInstance {
        _handle: OwnedHandle,
        name: String,
    }

    // SAFETY: a mutex handle may be used and closed from any thread.
    unsafe impl Send for SingleInstance {}
    // SAFETY: the handle is never mutated after creation.
    unsafe impl Sync for SingleInstance {}

    impl SingleInstance {
        /// Creates (or opens) the session-local mutex `Local\<name>`. Returns
        /// `Ok(None)` when another process already holds it.
        pub fn acquire(name: &str) -> Result<Option<SingleInstance>> {
            if name.is_empty() || name.contains('\\') {
                return Err(LegatoError::invalid("single-instance name must be non-empty and contain no backslash"));
            }
            let full = format!("Local\\{name}");
            let w = wide(&full);
            // SAFETY: `w` is a valid NUL-terminated string; GetLastError is read
            // immediately after CreateMutexW as documented.
            unsafe {
                let h = CreateMutexW(std::ptr::null(), 0, w.as_ptr());
                let err = last_error_code();
                let handle = OwnedHandle::new(h).ok_or_else(|| last_error("CreateMutexW"))?;
                if err == ERROR_ALREADY_EXISTS {
                    return Ok(None);
                }
                Ok(Some(SingleInstance { _handle: handle, name: full }))
            }
        }

        /// Full kernel object name (`Local\...`).
        pub fn name(&self) -> &str {
            &self.name
        }
    }

    /// The user's locale name (`fr-BE`, `en-US`), if available.
    pub fn user_locale() -> Option<String> {
        let mut buf = [0u16; 85];
        // SAFETY: the buffer length is passed correctly.
        let n = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
        if n <= 0 {
            return None;
        }
        let s = from_wide(&buf);
        (!s.is_empty()).then_some(s)
    }

    /// Attaches to the console of the parent process (so a GUI-subsystem binary
    /// launched from a terminal can print). Returns `true` on success.
    pub fn attach_parent_console() -> bool {
        // SAFETY: no preconditions; fails harmlessly when there is no parent console.
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) != 0 }
    }
}

#[cfg(not(windows))]
mod imp {
    use legato_model::Result;

    /// Portable stub: always acquires.
    pub struct SingleInstance {
        name: String,
    }

    impl SingleInstance {
        pub fn acquire(name: &str) -> Result<Option<SingleInstance>> {
            Ok(Some(SingleInstance { name: name.to_owned() }))
        }
        pub fn name(&self) -> &str {
            &self.name
        }
    }

    /// Reads `LANG` (`fr_BE.UTF-8` -> `fr-BE`).
    pub fn user_locale() -> Option<String> {
        let lang = std::env::var("LANG").ok()?;
        let base = lang.split('.').next()?.replace('_', "-");
        (!base.is_empty() && base != "C").then_some(base)
    }

    pub fn attach_parent_console() -> bool {
        false
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn single_instance_with_unique_name() {
        let name = format!("legato-test-{}-{}", std::process::id(), line!());
        let first = SingleInstance::acquire(&name).unwrap();
        assert!(first.is_some());
        assert!(SingleInstance::acquire(&name).unwrap().is_none());
        drop(first);
        assert!(SingleInstance::acquire(&name).unwrap().is_some());
        assert!(SingleInstance::acquire("bad\\name").is_err());
    }

    #[test]
    fn locale_looks_like_bcp47() {
        let loc = user_locale().unwrap();
        assert!(loc.len() >= 2 && loc.is_ascii(), "{loc}");
    }
}
