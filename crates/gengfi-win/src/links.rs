//! `gengfi://` links: telling the system that this copy of Geng-fi opens them,
//! for the current user only (no administrator rights), and receiving them.
//!
//! * Windows: `HKEY_CURRENT_USER\Software\Classes\gengfi`, pointing at the
//!   running executable. Written again whenever the executable moved, so it
//!   works for a portable copy. The link arrives as the first argument.
//! * macOS: the app's `Info.plist` announces the scheme; the link arrives as an
//!   Apple event ([`on_open`]), also when the app is already running.
//! * Linux: a `.desktop` file in the user's applications, normally the one
//!   `packaging/linux/install.sh` installs. A copy installed before links
//!   existed writes its own. The link arrives as the first argument.

use gengfi_model::Result;
use gengfi_model::listen::SCHEME;
use std::path::Path;

/// Makes `exe` (the running executable) open `gengfi://` links. Does nothing
/// when it already does; `Ok(true)` when something was written.
pub fn register(exe: &Path) -> Result<bool> {
    imp::register(exe)
}

/// Calls `open` with every link macOS hands to the app (the one that started it
/// too). Call it once, from the main thread, before the window opens. Elsewhere
/// links arrive on the command line and this does nothing.
pub fn on_open(open: impl Fn(String) + Send + 'static) {
    #[cfg(target_os = "macos")]
    mac::on_open(Box::new(open));
    #[cfg(not(target_os = "macos"))]
    let _ = open;
}

#[cfg(windows)]
mod imp {
    use super::SCHEME;
    use crate::ffi::RegSetKeyValueW;
    use crate::user_registry_string;
    use crate::util::wide;
    use gengfi_model::{GengfiError, Result};
    use std::path::Path;

    /// `HKEY_CURRENT_USER` (a sign-extended predefined handle).
    const HKEY_CURRENT_USER: isize = -2_147_483_647;
    const REG_SZ: u32 = 1;

    fn set(subkey: &str, name: &str, value: &str) -> Result<()> {
        let (key, name, data) = (wide(subkey), wide(name), wide(value));
        // SAFETY: NUL-terminated strings, and the size covers the value with its
        // terminator, as REG_SZ asks. The key is created when missing.
        let rc = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER as *mut core::ffi::c_void,
                key.as_ptr(),
                name.as_ptr(),
                REG_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            )
        };
        if rc == 0 { Ok(()) } else { Err(GengfiError::io(format!("cannot write the registry (error {rc})"))) }
    }

    pub(super) fn register(exe: &Path) -> Result<bool> {
        let exe = exe.display().to_string();
        if exe.contains('"') {
            return Err(GengfiError::invalid("the executable's path contains a quote"));
        }
        let root = format!(r"Software\Classes\{SCHEME}");
        let open = format!(r"{root}\shell\open\command");
        // `%1` is the link. Browsers never leave a quote in it, and only the
        // first argument is read, as a link.
        let command = format!("\"{exe}\" \"%1\"");
        if user_registry_string(&open, "").as_deref() == Some(command.as_str()) {
            return Ok(false);
        }
        set(&root, "", "URL:Geng-fi")?;
        set(&root, "URL Protocol", "")?;
        set(&format!(r"{root}\DefaultIcon"), "", &format!("\"{exe}\",0"))?;
        set(&open, "", &command)?;
        Ok(true)
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use gengfi_model::{GengfiError, Result};
    use std::ffi::{CString, c_void};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    #[link(name = "CoreServices", kind = "framework")]
    unsafe extern "C" {
        fn LSRegisterURL(url: *const c_void, update: u8) -> i32;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFURLCreateFromFileSystemRepresentation(
            allocator: *const c_void,
            path: *const u8,
            len: isize,
            directory: u8,
        ) -> *const c_void;
        fn CFRelease(object: *const c_void);
    }

    /// macOS reads the scheme in the app's `Info.plist` by itself when the app
    /// is first seen; after an in-app update it is told to read it again.
    pub(super) fn register(exe: &Path) -> Result<bool> {
        let Some(app) = exe.ancestors().nth(3).filter(|a| a.extension().is_some_and(|e| e == "app")) else {
            return Ok(false); // not in an app: nothing announces the scheme
        };
        let path = CString::new(app.as_os_str().as_bytes()).map_err(|e| GengfiError::invalid(e.to_string()))?;
        // SAFETY: the path is valid for the given length; the URL is released once.
        let rc = unsafe {
            let bytes = path.as_bytes();
            let url =
                CFURLCreateFromFileSystemRepresentation(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize, 1);
            if url.is_null() {
                return Err(GengfiError::io("cannot name the app"));
            }
            let rc = LSRegisterURL(url, 0);
            CFRelease(url);
            rc
        };
        if rc == 0 { Ok(true) } else { Err(GengfiError::io(format!("Launch Services refused the app (error {rc})"))) }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use super::SCHEME;
    use gengfi_model::paths::write_atomic;
    use gengfi_model::{GengfiError, Result};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    /// The user's own applications.
    fn applications() -> Option<PathBuf> {
        let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
        Some(data.or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share")))?.join("applications"))
    }

    pub(super) fn register(exe: &Path) -> Result<bool> {
        if cfg!(target_os = "android") {
            return Ok(false); // the manifest does it
        }
        let dir = applications().ok_or_else(|| GengfiError::io("no home folder"))?;
        let ours = format!("x-scheme-handler/{SCHEME}");
        let announced = std::fs::read_to_string(dir.join("geng-fi.desktop")).is_ok_and(|t| t.contains(&ours));
        let name = if announced { "geng-fi.desktop" } else { "geng-fi-links.desktop" };
        let mut written = false;
        if !announced {
            let entry = super::desktop_entry(exe)?;
            let path = dir.join(name);
            if std::fs::read_to_string(&path).is_ok_and(|t| t == entry) {
                return Ok(false);
            }
            write_atomic(&path, entry.as_bytes())?;
            written = true;
        } else if std::fs::read_to_string(dir.join("mimeinfo.cache")).is_ok_and(|t| t.contains(&ours)) {
            return Ok(false);
        }
        let run = |program: &str, args: &[&str]| {
            let _ = Command::new(program)
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        };
        run("update-desktop-database", &[&dir.to_string_lossy()]);
        run("xdg-mime", &["default", name, &ours]);
        Ok(written)
    }
}

/// The entry of a copy of Geng-fi whose menu entry doesn't open links.
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
fn desktop_entry(exe: &Path) -> Result<String> {
    let exe = exe.display().to_string();
    if exe.chars().any(char::is_control) {
        return Err(gengfi_model::GengfiError::invalid("the executable's path has a control character"));
    }
    // Quoted as the Desktop Entry Specification asks: these four are escaped in
    // a quoted argument, the backslash once more as in any string, and a
    // percent sign is doubled.
    let mut quoted = String::new();
    for c in exe.chars() {
        match c {
            '\\' => quoted.push_str(r"\\\\"),
            '"' | '`' | '$' => {
                quoted.push_str(r"\\");
                quoted.push(c);
            }
            '%' => quoted.push_str("%%"),
            c => quoted.push(c),
        }
    }
    Ok(format!(
        "[Desktop Entry]\nType=Application\nName=Geng-fi\nExec=\"{quoted}\" %u\nIcon=geng-fi\nTerminal=false\n\
         NoDisplay=true\nMimeType=x-scheme-handler/{SCHEME};\n"
    ))
}

#[cfg(target_os = "macos")]
mod mac {
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObject};
    use objc2::{AnyThread, class, define_class, msg_send, sel};
    use objc2_foundation::{NSNotification, NSNotificationCenter, NSString};
    use std::sync::Mutex;

    type Open = Box<dyn Fn(String) + Send>;
    static OPEN: Mutex<Option<Open>> = Mutex::new(None);

    /// `kInternetEventClass` and `kAEGetURL`, the same four letters.
    const GURL: u32 = u32::from_be_bytes(*b"GURL");
    /// `keyDirectObject`: the link itself.
    const DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");

    define_class!(
        /// Receives "open this link" events.
        #[unsafe(super(NSObject))]
        #[name = "GengfiLinkTarget"]
        struct Target;

        impl Target {
            #[unsafe(method(open:reply:))]
            fn open(&self, event: &AnyObject, _reply: Option<&AnyObject>) {
                // SAFETY: `event` is an NSAppleEventDescriptor: both messages
                // exist and return an object or nil.
                let text: Option<Retained<NSString>> = unsafe {
                    let link: Option<Retained<AnyObject>> = msg_send![event, paramDescriptorForKeyword: DIRECT_OBJECT];
                    link.and_then(|l| msg_send![&*l, stringValue])
                };
                if let (Some(text), Ok(open)) = (text, OPEN.lock())
                    && let Some(open) = open.as_ref()
                {
                    open(text.to_string());
                }
            }
        }
    );

    pub(super) fn on_open(open: Open) {
        if let Ok(mut slot) = OPEN.lock() {
            *slot = Some(open);
        }
        // AppKit sets its own handlers while the app finishes launching, and the
        // link that started the app comes right after: ours goes in between.
        let block = block2::RcBlock::new(|_: std::ptr::NonNull<NSNotification>| {
            // SAFETY: a plain object creation.
            let target: Retained<Target> = unsafe { msg_send![Target::alloc(), init] };
            // SAFETY: the selector exists on the target and takes the two event
            // descriptors; the target is kept for the life of the app.
            unsafe {
                let manager: Retained<AnyObject> = msg_send![class!(NSAppleEventManager), sharedAppleEventManager];
                let _: () = msg_send![
                    &*manager,
                    setEventHandler: &*target,
                    andSelector: sel!(open:reply:),
                    forEventClass: GURL,
                    andEventID: GURL,
                ];
            }
            std::mem::forget(target);
        });
        let name = NSString::from_str("NSApplicationWillFinishLaunchingNotification");
        // SAFETY: a plain observer block; the token lives as long as the app.
        let token = unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(&name),
                None,
                None,
                &block,
            )
        };
        std::mem::forget(token);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_desktop_entry_quotes_the_path() {
        let entry = desktop_entry(Path::new(r#"/home/a b/100% "$x`\/geng-fi"#)).unwrap();
        assert!(entry.contains("\nExec=\"/home/a b/100%% \\\\\"\\\\$x\\\\`\\\\\\\\/geng-fi\" %u\n"), "{entry}");
        assert!(entry.contains("\nMimeType=x-scheme-handler/gengfi;\n"));
        assert!(desktop_entry(Path::new("/tmp/a\nExec=evil")).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn the_scheme_points_at_the_executable() {
        // The real key, put back as it was (the test runs on a build machine).
        let key = r"Software\Classes\gengfi\shell\open\command";
        let before = crate::user_registry_string(key, "");
        assert!(register(Path::new(r"C:\Some folder\geng-fi.exe")).unwrap());
        assert_eq!(crate::user_registry_string(key, "").as_deref(), Some(r#""C:\Some folder\geng-fi.exe" "%1""#));
        assert!(!register(Path::new(r"C:\Some folder\geng-fi.exe")).unwrap(), "already there");
        if let Some(exe) = before.as_deref().and_then(|b| b.strip_prefix('"')).and_then(|b| b.split_once('"')) {
            register(Path::new(exe.0)).unwrap();
        }
    }
}
