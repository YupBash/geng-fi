//! Process-level helpers: single-instance guard, user locale, console attach,
//! opening a URL in the default browser, reading a per-user registry string.

pub use imp::{
    ShowSignal, SingleInstance, attach_parent_console, open_url, user_locale, user_registry_string, user_ui_language,
    utc_offset_minutes,
};

#[cfg(windows)]
mod imp {
    use crate::ffi::{
        AttachConsole, CreateEventW, CreateMutexW, GetUserDefaultLocaleName, GetUserPreferredUILanguages, OpenEventW,
        SetEvent, WaitForSingleObject, last_error_code,
    };
    use crate::util::{OwnedHandle, from_wide, last_error, wide};
    use gengfi_model::{GengfiError, Result};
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
                return Err(GengfiError::invalid("single-instance name must be non-empty and contain no backslash"));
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

    /// "Show yourself": a named event the running instance waits on, set by
    /// a second launch before it exits.
    pub struct ShowSignal {
        handle: OwnedHandle,
    }

    // SAFETY: an event handle may be waited on from any thread.
    unsafe impl Send for ShowSignal {}

    impl ShowSignal {
        /// Creates the session-local auto-reset event `Local\<name>`.
        pub fn create(name: &str) -> Result<ShowSignal> {
            let w = wide(&format!("Local\\{name}"));
            // SAFETY: `w` is a valid NUL-terminated string.
            let h = unsafe { CreateEventW(std::ptr::null(), 0, 0, w.as_ptr()) };
            let handle = OwnedHandle::new(h).ok_or_else(|| last_error("CreateEventW"))?;
            Ok(ShowSignal { handle })
        }

        /// Blocks until another process calls [`ShowSignal::send`].
        pub fn wait(&self) -> bool {
            const INFINITE: u32 = u32::MAX;
            // SAFETY: the handle is a live event.
            unsafe { WaitForSingleObject(self.handle.0, INFINITE) == 0 }
        }

        /// Asks the running instance to show itself, and lets it take the
        /// foreground (Windows refuses that to a background process otherwise).
        pub fn send(name: &str) -> bool {
            const EVENT_MODIFY_STATE: u32 = 0x0002;
            let w = wide(&format!("Local\\{name}"));
            // SAFETY: valid string; the handle is closed by OwnedHandle.
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(u32::MAX);
                let Some(h) = OwnedHandle::new(OpenEventW(EVENT_MODIFY_STATE, 0, w.as_ptr())) else { return false };
                SetEvent(h.0) != 0
            }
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

    /// Windows display language of the user, first choice (`fr-FR`, `en-US`):
    /// the language Windows menus are in, not the regional format.
    pub fn user_ui_language() -> Option<String> {
        const MUI_LANGUAGE_NAME: u32 = 0x8;
        let (mut count, mut len) = (0u32, 0u32);
        // SAFETY: a null buffer asks for the needed length.
        if unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, std::ptr::null_mut(), &mut len) } == 0
            || len == 0
        {
            return None;
        }
        let mut buf = vec![0u16; len as usize];
        // SAFETY: the buffer holds `len` u16 as reported above.
        if unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, buf.as_mut_ptr(), &mut len) } == 0 {
            return None;
        }
        // A list of NUL-terminated names; the first one is the user's choice.
        let s = from_wide(&buf);
        (!s.is_empty()).then_some(s)
    }

    /// A string value (`REG_SZ`) under `HKEY_CURRENT_USER<subkey>`, e.g.
    /// `user_registry_string(r"Software\Valve\Steam", "SteamPath")`.
    pub fn user_registry_string(subkey: &str, value: &str) -> Option<String> {
        use crate::ffi::RegGetValueW;
        /// `HKEY_CURRENT_USER` (a sign-extended predefined handle).
        const HKEY_CURRENT_USER: isize = -2_147_483_647;
        const RRF_RT_REG_SZ: u32 = 0x0000_0002;
        let (subkey, value) = (wide(subkey), wide(value));
        let hkcu = HKEY_CURRENT_USER as *mut core::ffi::c_void;
        let mut size = 0u32;
        // SAFETY: NUL-terminated strings; a null data pointer asks for the size.
        let rc = unsafe {
            RegGetValueW(
                hkcu,
                subkey.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut size,
            )
        };
        if rc != 0 || size == 0 || size > 64 * 1024 {
            return None;
        }
        let mut buf = vec![0u16; (size as usize).div_ceil(2) + 1];
        let mut bytes = (buf.len() * 2) as u32;
        // SAFETY: `buf` is writable for `bytes` bytes.
        let rc = unsafe {
            RegGetValueW(
                hkcu,
                subkey.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if rc != 0 {
            return None;
        }
        let s = from_wide(&buf);
        (!s.trim().is_empty()).then_some(s)
    }

    /// Current local UTC offset in minutes (e.g. 60 for CET, 120 for CEST),
    /// daylight saving time included.
    pub fn utc_offset_minutes() -> i32 {
        use crate::ffi::GetTimeZoneInformation;
        use windows_sys::Win32::System::Time::TIME_ZONE_INFORMATION;
        const TIME_ZONE_ID_STANDARD: u32 = 1;
        const TIME_ZONE_ID_DAYLIGHT: u32 = 2;
        // SAFETY: TIME_ZONE_INFORMATION is plain data; the pointer is valid for the call.
        let mut tzi: TIME_ZONE_INFORMATION = unsafe { std::mem::zeroed() };
        let id = unsafe { GetTimeZoneInformation(&mut tzi) };
        let extra = match id {
            TIME_ZONE_ID_DAYLIGHT => tzi.DaylightBias,
            TIME_ZONE_ID_STANDARD => tzi.StandardBias,
            _ => 0,
        };
        if id == u32::MAX {
            return 0;
        }
        -(tzi.Bias + extra)
    }

    /// Attaches to the console of the parent process (so a GUI-subsystem binary
    /// launched from a terminal can print). Returns `true` on success.
    pub fn attach_parent_console() -> bool {
        // SAFETY: no preconditions; fails harmlessly when there is no parent console.
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) != 0 }
    }
    /// Opens `url` (`http(s)://` only) in the user's default browser with
    /// `ShellExecuteW` (no shell / `cmd` parsing involved), on a short-lived
    /// thread with its own COM apartment as the Shell requires.
    pub fn open_url(url: &str) -> Result<()> {
        use windows_sys::Win32::System::Com::{
            COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
        };
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        if !(url.starts_with("https://") || url.starts_with("http://")) || url.contains(char::from(0)) {
            return Err(GengfiError::invalid("only http(s) URLs can be opened"));
        }
        let (verb, file) = (wide("open"), wide(url));
        let worker = std::thread::Builder::new().name("open-url".into()).spawn(move || {
            // SAFETY: COM is initialised and uninitialised on this thread only; the
            // strings are NUL-terminated and outlive the call.
            unsafe {
                let hr = CoInitializeEx(std::ptr::null(), (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as _);
                let code = ShellExecuteW(
                    std::ptr::null_mut(),
                    verb.as_ptr(),
                    file.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    SW_SHOWNORMAL,
                ) as isize;
                if hr >= 0 {
                    CoUninitialize();
                }
                code
            }
        });
        let code = worker
            .map_err(|e| GengfiError::internal(format!("cannot spawn the open-url thread: {e}")))?
            .join()
            .map_err(|_| GengfiError::internal("the open-url thread panicked"))?;
        // ShellExecuteW returns a value > 32 on success.
        if code > 32 {
            Ok(())
        } else {
            Err(GengfiError::io(format!("cannot open the URL (ShellExecute error {code})")))
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use gengfi_model::{GengfiError, Result};
    use std::fs::{File, OpenOptions, TryLockError};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;

    /// The per-user file standing for `name` (a lock file or a socket), in
    /// the session's runtime directory.
    fn slot(name: &str, ext: &str) -> PathBuf {
        let dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|d| d.is_dir())
            .unwrap_or_else(std::env::temp_dir);
        let user = std::env::var("USER").unwrap_or_default();
        let safe = |s: &str| -> String {
            s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
        };
        dir.join(format!("{}-{}.{ext}", safe(name), safe(&user)))
    }

    /// Holds an exclusive lock on a per-user file for the lifetime of the
    /// value; a second process asking for the same name gets `None` from
    /// [`SingleInstance::acquire`]. The lock goes with the process.
    pub struct SingleInstance {
        _file: File,
        name: String,
    }

    impl SingleInstance {
        pub fn acquire(name: &str) -> Result<Option<SingleInstance>> {
            let path = slot(name, "lock");
            let file = OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(&path)
                .map_err(|e| GengfiError::io(format!("{}: {e}", path.display())))?;
            match file.try_lock() {
                Ok(()) => Ok(Some(SingleInstance { _file: file, name: name.to_owned() })),
                Err(TryLockError::WouldBlock) => Ok(None),
                Err(TryLockError::Error(e)) => Err(GengfiError::io(format!("{}: {e}", path.display()))),
            }
        }
        pub fn name(&self) -> &str {
            &self.name
        }
    }

    /// "Show yourself": a Unix socket the running instance listens on; a
    /// second launch connects to it before it exits.
    pub struct ShowSignal {
        listener: UnixListener,
    }

    impl ShowSignal {
        /// Listens on the socket `name` (call it while holding the
        /// [`SingleInstance`], which makes a socket left there stale).
        pub fn create(name: &str) -> Result<ShowSignal> {
            let path = slot(name, "sock");
            let _ = std::fs::remove_file(&path);
            let listener =
                UnixListener::bind(&path).map_err(|e| GengfiError::io(format!("{}: {e}", path.display())))?;
            Ok(ShowSignal { listener })
        }

        /// Blocks until another process calls [`ShowSignal::send`].
        pub fn wait(&self) -> bool {
            self.listener.accept().is_ok()
        }

        /// Asks the running instance to show itself.
        pub fn send(name: &str) -> bool {
            UnixStream::connect(slot(name, "sock")).is_ok()
        }
    }

    /// Reads `LANG` (`fr_BE.UTF-8` -> `fr-BE`).
    pub fn user_locale() -> Option<String> {
        let lang = std::env::var("LANG").ok()?;
        let base = lang.split('.').next()?.replace('_', "-");
        (!base.is_empty() && base != "C").then_some(base)
    }

    /// The language macOS is in: `LANG` is only set in terminals, not for an
    /// app opened from the Dock.
    #[cfg(target_os = "macos")]
    pub fn user_ui_language() -> Option<String> {
        let first = objc2_foundation::NSLocale::preferredLanguages().firstObject();
        first.map(|l| l.to_string()).or_else(user_locale)
    }

    /// Same as [`user_locale`] outside Windows and macOS.
    #[cfg(not(target_os = "macos"))]
    pub fn user_ui_language() -> Option<String> {
        user_locale()
    }

    pub fn attach_parent_console() -> bool {
        false
    }

    pub fn user_registry_string(_subkey: &str, _value: &str) -> Option<String> {
        None
    }

    /// Offset of local time from UTC, in minutes (daylight saving included).
    pub fn utc_offset_minutes() -> i32 {
        // SAFETY: `time` takes a null pointer, `tm` is plain data (zeroes are
        // valid) and both pointers live through the call that fills it.
        unsafe {
            let now = libc::time(std::ptr::null_mut());
            let mut local: libc::tm = std::mem::zeroed();
            if libc::localtime_r(&now, &mut local).is_null() {
                return 0;
            }
            i32::try_from(local.tm_gmtoff / 60).unwrap_or(0)
        }
    }

    /// Opens `url` with `xdg-open` / `open`.
    pub fn open_url(url: &str) -> Result<()> {
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return Err(gengfi_model::GengfiError::invalid("only http(s) URLs can be opened"));
        }
        let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        std::process::Command::new(opener)
            .arg(url)
            .spawn()
            .map(|mut child| {
                // Waited for, or it stays in the process list as a zombie.
                let _ = std::thread::Builder::new().name("open-url".into()).spawn(move || child.wait());
            })
            .map_err(|e| gengfi_model::GengfiError::io(format!("cannot run {opener}: {e}")))
    }
}

#[cfg(all(test, not(windows)))]
mod unix_tests {
    use super::*;

    /// A program started while the instance lock is held inherits it for an
    /// instant: these tests take turns.
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn one_instance_at_a_time_and_the_second_can_wake_the_first() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let name = format!("gengfi-test-{}", std::process::id());
        let first = SingleInstance::acquire(&name).unwrap();
        assert!(first.is_some());
        assert!(SingleInstance::acquire(&name).unwrap().is_none(), "already held");
        let signal = ShowSignal::create(&name).unwrap();
        let waiter = std::thread::spawn(move || signal.wait());
        assert!(ShowSignal::send(&name));
        assert!(waiter.join().unwrap());
        drop(first);
        // Programs other tests start at this very moment hold it for an instant.
        let free = (0..100).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            SingleInstance::acquire(&name).unwrap().is_some()
        });
        assert!(free, "free again");
        assert!(!ShowSignal::send(&format!("{name}-nobody")));
    }

    fn output(program: &str, args: &[&str]) -> String {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let out = std::process::Command::new(program).args(args).output().expect(program);
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    #[test]
    fn utc_offset_is_the_one_of_this_computer() {
        let offset: i32 = output("date", &["+%z"]).parse().expect("+hhmm");
        assert_eq!(super::utc_offset_minutes(), offset / 100 * 60 + offset % 100);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_language_is_the_one_of_this_mac() {
        // `LANG` is only set in terminals, not for an app opened from the Dock.
        let languages = output("defaults", &["read", "-g", "AppleLanguages"]);
        let first = languages.split(['"', ',', '\n']).map(str::trim).find(|l| l.len() > 1);
        assert_eq!(super::user_ui_language().as_deref(), first);
    }
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn registry_strings() {
        // Present on every Windows installation.
        let locale = user_registry_string(r"Control Panel\International", "LocaleName").expect("LocaleName");
        assert!(locale.len() >= 2, "{locale}");
        assert_eq!(user_registry_string(r"Software\Geng-fi\No such key", "Nothing"), None);
    }

    #[test]
    fn utc_offset_is_a_real_time_zone() {
        // UTC-12 .. UTC+14, in minutes.
        let offset = super::utc_offset_minutes();
        assert!((-720..=840).contains(&offset), "offset {offset}");
    }

    use super::*;

    #[test]
    fn single_instance_with_unique_name() {
        let name = format!("gengfi-test-{}-{}", std::process::id(), line!());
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
