//! Global hotkeys.
//!
//! Bindings are written as `Ctrl+Alt+P`, `Ctrl+Shift+Alt+Right`, `MediaPlayPause`
//! or `F13` (case-insensitive, `+`-separated, exactly one non-modifier key).
//! [`parse_hotkey`] is portable; [`HotkeyService`] registers the bindings with
//! `RegisterHotKey` on a dedicated thread (Windows only; a no-op elsewhere).
//!
//! `RegisterHotKey` is a documented, system-wide mechanism: it does not hook the
//! keyboard and never touches other processes, so it is safe to use while games
//! with anti-cheat run. A combo already owned by another application fails to
//! register and is reported through [`HotkeyService::failures`].

use gengfi_model::{GengfiError, Result};
use std::fmt;

/// Modifier bit flags (same values as the Win32 `MOD_*` constants).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Modifiers(u32);

impl Modifiers {
    pub const NONE: Modifiers = Modifiers(0);
    pub const ALT: Modifiers = Modifiers(0x0001);
    pub const CTRL: Modifiers = Modifiers(0x0002);
    pub const SHIFT: Modifiers = Modifiers(0x0004);
    pub const WIN: Modifiers = Modifiers(0x0008);

    /// Raw `MOD_*` bits.
    pub fn bits(self) -> u32 {
        self.0
    }

    /// `true` when every flag of `other` is set.
    pub fn contains(self, other: Modifiers) -> bool {
        self.0 & other.0 == other.0 && other.0 != 0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl std::ops::BitOr for Modifiers {
    type Output = Modifiers;
    fn bitor(self, rhs: Modifiers) -> Modifiers {
        Modifiers(self.0 | rhs.0)
    }
}

/// A parsed key combination.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Hotkey {
    pub modifiers: Modifiers,
    /// Win32 virtual-key code.
    pub vk: u16,
    /// Canonical key name (e.g. `P`, `Right`, `MediaPlayPause`).
    pub key: &'static str,
}

impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (flag, name) in
            [(Modifiers::CTRL, "Ctrl"), (Modifiers::SHIFT, "Shift"), (Modifiers::ALT, "Alt"), (Modifiers::WIN, "Win")]
        {
            if self.modifiers.contains(flag) {
                write!(f, "{name}+")?;
            }
        }
        f.write_str(self.key)
    }
}

/// How a key may be bound.
#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyClass {
    /// Usable without modifiers (function, media and lock keys).
    Standalone,
    /// Needs at least one modifier, otherwise it would swallow normal typing.
    NeedsModifier,
}

struct KeyDef {
    name: &'static str,
    aliases: &'static [&'static str],
    vk: u16,
    class: KeyClass,
}

const fn key(name: &'static str, aliases: &'static [&'static str], vk: u16, class: KeyClass) -> KeyDef {
    KeyDef { name, aliases, vk, class }
}

use KeyClass::{NeedsModifier as M, Standalone as S};

/// Named keys (letters, digits and F-keys are handled programmatically).
const NAMED_KEYS: &[KeyDef] = &[
    key("Left", &["arrowleft"], 0x25, M),
    key("Up", &["arrowup"], 0x26, M),
    key("Right", &["arrowright"], 0x27, M),
    key("Down", &["arrowdown"], 0x28, M),
    key("Space", &["spacebar"], 0x20, M),
    key("Enter", &["return"], 0x0D, M),
    key("Tab", &[], 0x09, M),
    key("Escape", &["esc"], 0x1B, M),
    key("Backspace", &["back"], 0x08, M),
    key("Insert", &["ins"], 0x2D, M),
    key("Delete", &["del"], 0x2E, M),
    key("Home", &[], 0x24, M),
    key("End", &[], 0x23, M),
    key("PageUp", &["pgup", "prior"], 0x21, M),
    key("PageDown", &["pgdn", "next"], 0x22, M),
    key("Pause", &["break"], 0x13, S),
    key("ScrollLock", &["scroll"], 0x91, S),
    key("PrintScreen", &["prtsc", "snapshot"], 0x2C, M),
    key("NumpadAdd", &["add", "numpadplus"], 0x6B, M),
    key("NumpadSubtract", &["subtract", "numpadminus"], 0x6D, M),
    key("NumpadMultiply", &["multiply"], 0x6A, M),
    key("NumpadDivide", &["divide"], 0x6F, M),
    key("NumpadDecimal", &["decimal"], 0x6E, M),
    key("Plus", &["=", "equal", "equals"], 0xBB, M),
    key("Minus", &["-"], 0xBD, M),
    key("Comma", &[","], 0xBC, M),
    key("Period", &["."], 0xBE, M),
    key("Semicolon", &[";"], 0xBA, M),
    key("Slash", &["/"], 0xBF, M),
    key("Backquote", &["`", "grave", "tilde"], 0xC0, M),
    key("BracketLeft", &["["], 0xDB, M),
    key("Backslash", &["\\"], 0xDC, M),
    key("BracketRight", &["]"], 0xDD, M),
    key("Quote", &["'", "apostrophe"], 0xDE, M),
    key("MediaPlayPause", &["playpause", "mediaplay"], 0xB3, S),
    key("MediaNextTrack", &["medianext", "nexttrack"], 0xB0, S),
    key("MediaPrevTrack", &["mediaprevioustrack", "mediaprev", "prevtrack", "previoustrack"], 0xB1, S),
    key("MediaStop", &["stop"], 0xB2, S),
    key("VolumeUp", &["volup"], 0xAF, S),
    key("VolumeDown", &["voldown"], 0xAE, S),
    key("VolumeMute", &["mute"], 0xAD, S),
];

const LETTERS: [&str; 26] = [
    "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S", "T", "U", "V", "W",
    "X", "Y", "Z",
];
const DIGITS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
const NUMPAD: [&str; 10] =
    ["Numpad0", "Numpad1", "Numpad2", "Numpad3", "Numpad4", "Numpad5", "Numpad6", "Numpad7", "Numpad8", "Numpad9"];
const FKEYS: [&str; 24] = [
    "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12", "F13", "F14", "F15", "F16", "F17",
    "F18", "F19", "F20", "F21", "F22", "F23", "F24",
];

/// Resolves a key token (already lower-cased) to (canonical name, vk, class).
fn lookup_key(token: &str) -> Option<(&'static str, u16, KeyClass)> {
    let bytes = token.as_bytes();
    if bytes.len() == 1 {
        let c = bytes[0];
        if c.is_ascii_lowercase() {
            let i = usize::from(c - b'a');
            return Some((LETTERS[i], u16::from(c.to_ascii_uppercase()), M));
        }
        if c.is_ascii_digit() {
            let i = usize::from(c - b'0');
            return Some((DIGITS[i], u16::from(c), M));
        }
    }
    if let Some(n) = token.strip_prefix('f').and_then(|n| n.parse::<usize>().ok())
        && (1..=24).contains(&n)
        && !token[1..].starts_with('0')
    {
        return Some((FKEYS[n - 1], 0x70 + (n as u16 - 1), S));
    }
    for prefix in ["numpad", "num"] {
        if let Some(n) = token.strip_prefix(prefix).and_then(|n| n.parse::<usize>().ok())
            && n <= 9
            && token.len() == prefix.len() + 1
        {
            return Some((NUMPAD[n], 0x60 + n as u16, M));
        }
    }
    NAMED_KEYS
        .iter()
        .find(|k| k.name.eq_ignore_ascii_case(token) || k.aliases.contains(&token))
        .map(|k| (k.name, k.vk, k.class))
}

fn lookup_modifier(token: &str) -> Option<Modifiers> {
    Some(match token {
        "ctrl" | "control" | "ctl" => Modifiers::CTRL,
        "alt" | "menu" | "option" => Modifiers::ALT,
        "shift" => Modifiers::SHIFT,
        "win" | "windows" | "super" | "meta" | "cmd" => Modifiers::WIN,
        _ => return None,
    })
}

/// Parses a binding such as `Ctrl+Alt+P` or `MediaNextTrack`.
pub fn parse_hotkey(combo: &str) -> Result<Hotkey> {
    let trimmed = combo.trim();
    if trimmed.is_empty() {
        return Err(GengfiError::invalid("empty hotkey"));
    }
    // A trailing "+" means the Plus key itself ("Ctrl++").
    let (body, plus_key) = match trimmed.strip_suffix("++") {
        Some(rest) => (rest, true),
        None => (trimmed, false),
    };
    let mut modifiers = Modifiers::NONE;
    let mut key: Option<(&'static str, u16, KeyClass)> = None;
    let mut tokens: Vec<&str> = body.split('+').map(str::trim).collect();
    if plus_key {
        tokens.push("plus");
    }
    for raw in tokens {
        if raw.is_empty() {
            return Err(GengfiError::invalid(format!("invalid hotkey \"{combo}\": empty key between '+'")));
        }
        let token = raw.to_ascii_lowercase();
        if let Some(m) = lookup_modifier(&token) {
            if modifiers.contains(m) {
                return Err(GengfiError::invalid(format!("invalid hotkey \"{combo}\": modifier {raw} repeated")));
            }
            modifiers = modifiers | m;
        } else if let Some(k) = lookup_key(&token) {
            if let Some((existing, ..)) = key {
                return Err(GengfiError::invalid(format!(
                    "invalid hotkey \"{combo}\": two keys ({existing} and {raw}); use exactly one key plus modifiers"
                )));
            }
            key = Some(k);
        } else {
            return Err(GengfiError::invalid(format!(
                "invalid hotkey \"{combo}\": unknown key \"{raw}\" (examples: Ctrl+Alt+P, Ctrl+Shift+Right, MediaPlayPause, F13)"
            )));
        }
    }
    let Some((name, vk, class)) = key else {
        return Err(GengfiError::invalid(format!("invalid hotkey \"{combo}\": modifiers only, a key is missing")));
    };
    if class == KeyClass::NeedsModifier && modifiers.is_empty() {
        return Err(GengfiError::invalid(format!(
            "invalid hotkey \"{combo}\": {name} needs a modifier (Ctrl, Alt, Shift or Win) so normal typing keeps working"
        )));
    }
    Ok(Hotkey { modifiers, vk, key: name })
}

/// A binding that could not be activated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HotkeyFailure {
    pub action: String,
    pub combo: String,
    pub reason: String,
}

/// Parses all bindings, separating valid ones from failures (parse errors and
/// duplicate combos). Exposed for config validation (`geng-fi-cli doctor`, GUI).
pub fn validate_bindings(bindings: &[(String, String)]) -> (Vec<(String, Hotkey)>, Vec<HotkeyFailure>) {
    let mut ok: Vec<(String, Hotkey)> = Vec::new();
    let mut failed = Vec::new();
    for (action, combo) in bindings {
        match parse_hotkey(combo) {
            Ok(hk) => {
                if let Some((other, _)) = ok.iter().find(|(_, h)| h.modifiers == hk.modifiers && h.vk == hk.vk) {
                    failed.push(HotkeyFailure {
                        action: action.clone(),
                        combo: combo.clone(),
                        reason: format!("{hk} is already bound to \"{other}\""),
                    });
                } else {
                    ok.push((action.clone(), hk));
                }
            }
            Err(e) => failed.push(HotkeyFailure { action: action.clone(), combo: combo.clone(), reason: e.message }),
        }
    }
    (ok, failed)
}

pub use imp::HotkeyService;

#[cfg(windows)]
mod imp {
    use super::{Hotkey, HotkeyFailure, validate_bindings};
    use crate::ffi::GetCurrentThreadId;
    use crate::sync::Mutex;
    use gengfi_model::{GengfiError, Result};
    use std::sync::Arc;
    use std::thread::JoinHandle;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_HOTKEY, WM_QUIT, WM_USER,
    };

    /// Running hotkey registration thread. Dropping it stops it.
    pub struct HotkeyService {
        thread_id: u32,
        thread: Option<JoinHandle<()>>,
        failures: Arc<Mutex<Vec<HotkeyFailure>>>,
        registered: Arc<Mutex<Vec<(String, String)>>>,
    }

    impl HotkeyService {
        /// Registers `bindings` (`(action, combo)` pairs) on a dedicated thread and
        /// calls `on_action(action)` from that thread whenever one is pressed.
        /// Invalid or unavailable combos are reported by [`HotkeyService::failures`];
        /// only a thread-creation failure is an error.
        pub fn start(
            bindings: Vec<(String, String)>,
            on_action: impl Fn(String) + Send + 'static,
        ) -> Result<HotkeyService> {
            let (valid, parse_failures) = validate_bindings(&bindings);
            let failures = Arc::new(Mutex::new(parse_failures));
            let registered = Arc::new(Mutex::new(Vec::new()));
            let (ready_tx, ready_rx) = crossbeam_channel::bounded::<u32>(1);
            let (f2, r2) = (failures.clone(), registered.clone());
            let thread = std::thread::Builder::new()
                .name("gengfi-hotkeys".into())
                .spawn(move || run(valid, on_action, f2, r2, ready_tx))
                .map_err(|e| GengfiError::internal(format!("cannot spawn hotkey thread: {e}")))?;
            let thread_id = ready_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .map_err(|_| GengfiError::internal("hotkey thread did not start"))?;
            Ok(HotkeyService { thread_id, thread: Some(thread), failures, registered })
        }

        /// Bindings that could not be activated (invalid, duplicated, or owned by
        /// another application).
        pub fn failures(&self) -> Vec<HotkeyFailure> {
            self.failures.lock().clone()
        }

        /// Successfully registered `(action, canonical combo)` pairs.
        pub fn registered(&self) -> Vec<(String, String)> {
            self.registered.lock().clone()
        }

        /// Unregisters every hotkey and joins the thread.
        pub fn stop(mut self) {
            self.shutdown();
        }

        fn shutdown(&mut self) {
            if let Some(t) = self.thread.take() {
                // SAFETY: posting to a thread id we created; harmless if it already exited.
                unsafe {
                    PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0);
                }
                let _ = t.join();
            }
        }
    }

    impl Drop for HotkeyService {
        fn drop(&mut self) {
            self.shutdown();
        }
    }

    fn run(
        valid: Vec<(String, Hotkey)>,
        on_action: impl Fn(String),
        failures: Arc<Mutex<Vec<HotkeyFailure>>>,
        registered: Arc<Mutex<Vec<(String, String)>>>,
        ready: crossbeam_channel::Sender<u32>,
    ) {
        // SAFETY: plain Win32 calls on this thread; MSG is a POD written by the OS.
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            // Force creation of the thread message queue before announcing the id.
            PeekMessageW(&mut msg, std::ptr::null_mut(), WM_USER, WM_USER, PM_NOREMOVE);
            let mut ids: Vec<(i32, String)> = Vec::new();
            for (i, (action, hk)) in valid.into_iter().enumerate() {
                let id = i as i32 + 1;
                if RegisterHotKey(std::ptr::null_mut(), id, hk.modifiers.bits() | MOD_NOREPEAT, u32::from(hk.vk)) != 0 {
                    registered.lock().push((action.clone(), hk.to_string()));
                    ids.push((id, action));
                } else {
                    let err = crate::util::last_error("RegisterHotKey");
                    tracing::warn!("hotkey {hk} for {action} unavailable: {err}");
                    failures.lock().push(HotkeyFailure {
                        action,
                        combo: hk.to_string(),
                        reason: "already registered by another application".into(),
                    });
                }
            }
            let _ = ready.send(GetCurrentThreadId());
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                if msg.message == WM_HOTKEY
                    && let Some((_, action)) = ids.iter().find(|(id, _)| *id as usize == msg.wParam)
                {
                    on_action(action.clone());
                }
            }
            for (id, _) in &ids {
                UnregisterHotKey(std::ptr::null_mut(), *id);
            }
        }
    }
}

/// The macOS virtual key code (`kVK_*`) of a Windows virtual-key code, when
/// the Mac keyboard has that key. Media keys have none: they go through Now
/// Playing on macOS.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn mac_keycode(vk: u16) -> Option<u32> {
    const LETTERS: [u32; 26] = [
        0x00, 0x0B, 0x08, 0x02, 0x0E, 0x03, 0x05, 0x04, 0x22, 0x26, 0x28, 0x25, 0x2E, 0x2D, 0x1F, 0x23, 0x0C, 0x0F,
        0x01, 0x11, 0x20, 0x09, 0x0D, 0x07, 0x10, 0x06,
    ];
    const DIGITS: [u32; 10] = [0x1D, 0x12, 0x13, 0x14, 0x15, 0x17, 0x16, 0x1A, 0x1C, 0x19];
    const NUMPAD: [u32; 10] = [0x52, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5B, 0x5C];
    const FKEYS: [u32; 20] = [
        0x7A, 0x78, 0x63, 0x76, 0x60, 0x61, 0x62, 0x64, 0x65, 0x6D, 0x67, 0x6F, 0x69, 0x6B, 0x71, 0x6A, 0x40, 0x4F,
        0x50, 0x5A,
    ];
    let vk = u32::from(vk);
    Some(match vk {
        0x41..=0x5A => LETTERS[(vk - 0x41) as usize],
        0x30..=0x39 => DIGITS[(vk - 0x30) as usize],
        0x60..=0x69 => NUMPAD[(vk - 0x60) as usize],
        0x70..=0x83 => FKEYS[(vk - 0x70) as usize],
        0x25 => 0x7B, // Left
        0x26 => 0x7E, // Up
        0x27 => 0x7C, // Right
        0x28 => 0x7D, // Down
        0x20 => 0x31, // Space
        0x0D => 0x24, // Return
        0x09 => 0x30, // Tab
        0x1B => 0x35, // Escape
        0x08 => 0x33, // Delete (backspace)
        0x2D => 0x72, // Insert = Help
        0x2E => 0x75, // Forward delete
        0x24 => 0x73, // Home
        0x23 => 0x77, // End
        0x21 => 0x74, // Page up
        0x22 => 0x79, // Page down
        0x6B => 0x45, // Numpad +
        0x6D => 0x4E, // Numpad -
        0x6A => 0x43, // Numpad *
        0x6F => 0x4B, // Numpad /
        0x6E => 0x41, // Numpad .
        0xBB => 0x18, // =
        0xBD => 0x1B, // -
        0xBC => 0x2B, // ,
        0xBE => 0x2F, // .
        0xBA => 0x29, // ;
        0xBF => 0x2C, // /
        0xC0 => 0x32, // `
        0xDB => 0x21, // [
        0xDC => 0x2A, // backslash
        0xDD => 0x1E, // ]
        0xDE => 0x27, // '
        _ => return None,
    })
}

/// Carbon modifier flags for `m`: Ctrl = Control, Alt = Option, Win = Command.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn mac_modifiers(m: Modifiers) -> u32 {
    let mut out = 0;
    for (flag, carbon) in
        [(Modifiers::WIN, 0x0100), (Modifiers::SHIFT, 0x0200), (Modifiers::ALT, 0x0800), (Modifiers::CTRL, 0x1000)]
    {
        if m.contains(flag) {
            out |= carbon;
        }
    }
    out
}

#[cfg(target_os = "macos")]
mod imp {
    //! macOS: Carbon's `RegisterEventHotKey`, the documented way to get a
    //! system-wide shortcut. It needs no Accessibility permission and never
    //! sees other keys. Registered on the main thread, whose event loop
    //! delivers the presses.
    use super::{Hotkey, HotkeyFailure, mac_keycode, mac_modifiers, validate_bindings};
    use crate::mac_app::on_main;
    use gengfi_model::Result;
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
    use std::time::Duration;

    #[repr(C)]
    struct EventTypeSpec {
        class: u32,
        kind: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct EventHotKeyId {
        signature: u32,
        id: u32,
    }

    type Handler = extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32;

    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        fn GetApplicationEventTarget() -> *mut c_void;
        fn InstallEventHandler(
            target: *mut c_void,
            handler: Handler,
            count: u32,
            types: *const EventTypeSpec,
            user_data: *mut c_void,
            out: *mut *mut c_void,
        ) -> i32;
        fn RegisterEventHotKey(
            key_code: u32,
            modifiers: u32,
            id: EventHotKeyId,
            target: *mut c_void,
            options: u32,
            out: *mut *mut c_void,
        ) -> i32;
        fn UnregisterEventHotKey(hot_key: *mut c_void) -> i32;
        fn GetEventParameter(
            event: *mut c_void,
            name: u32,
            desired_type: u32,
            actual_type: *mut u32,
            size: usize,
            actual_size: *mut usize,
            data: *mut c_void,
        ) -> i32;
    }

    const fn four(c: &[u8; 4]) -> u32 {
        u32::from_be_bytes(*c)
    }
    const SIGNATURE: u32 = four(b"GgFi");
    const CLASS_KEYBOARD: u32 = four(b"keyb");
    const HOT_KEY_PRESSED: u32 = 5;
    const PARAM_DIRECT_OBJECT: u32 = four(b"----");
    const TYPE_HOT_KEY_ID: u32 = four(b"hkid");
    /// How long `start` waits for the main thread to say what registered.
    const READY_WAIT: Duration = Duration::from_secs(2);

    type OnAction = Arc<Mutex<Box<dyn Fn(String) + Send>>>;

    /// Hotkey id -> (action, callback), read by the event handler.
    static ACTIONS: Mutex<Option<HashMap<u32, (String, OnAction)>>> = Mutex::new(None);
    /// Ids are unique across services (a config reload starts a new one).
    static NEXT_ID: AtomicU32 = AtomicU32::new(1);

    fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
        m.lock().unwrap_or_else(PoisonError::into_inner)
    }

    thread_local! {
        /// Installed the keyboard event handler (main thread).
        static INSTALLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// Registered hotkey refs by id (main thread).
        static REFS: std::cell::RefCell<HashMap<u32, usize>> = std::cell::RefCell::new(HashMap::new());
    }

    extern "C" fn on_hot_key(_next: *mut c_void, event: *mut c_void, _user: *mut c_void) -> i32 {
        let mut id = EventHotKeyId { signature: 0, id: 0 };
        // SAFETY: reads the hotkey id Carbon attached to the event.
        let status = unsafe {
            GetEventParameter(
                event,
                PARAM_DIRECT_OBJECT,
                TYPE_HOT_KEY_ID,
                std::ptr::null_mut(),
                std::mem::size_of::<EventHotKeyId>(),
                std::ptr::null_mut(),
                (&raw mut id).cast(),
            )
        };
        if status != 0 || id.signature != SIGNATURE {
            return -9874; // eventNotHandledErr
        }
        let found = lock(&ACTIONS).as_ref().and_then(|m| m.get(&id.id).cloned());
        if let Some((action, on_action)) = found {
            (lock(&on_action))(action);
        }
        0
    }

    /// Registered shortcuts; dropping the value unregisters them.
    pub struct HotkeyService {
        ids: Vec<u32>,
        failures: Vec<HotkeyFailure>,
        registered: Arc<Mutex<Vec<(String, String)>>>,
    }

    impl HotkeyService {
        pub fn start(
            bindings: Vec<(String, String)>,
            on_action: impl Fn(String) + Send + 'static,
        ) -> Result<HotkeyService> {
            let (valid, mut failures) = validate_bindings(&bindings);
            let on_action: OnAction = Arc::new(Mutex::new(Box::new(on_action)));
            let mut wanted: Vec<(u32, String, Hotkey, u32)> = Vec::new();
            for (action, hk) in valid {
                match mac_keycode(hk.vk) {
                    Some(code) => wanted.push((NEXT_ID.fetch_add(1, Ordering::Relaxed), action, hk, code)),
                    None => failures.push(HotkeyFailure {
                        action,
                        combo: hk.to_string(),
                        reason: "this key isn't on Mac keyboards (media keys go through Now Playing)".into(),
                    }),
                }
            }
            {
                let mut actions = lock(&ACTIONS);
                let map = actions.get_or_insert_with(HashMap::new);
                for (id, action, ..) in &wanted {
                    map.insert(*id, (action.clone(), on_action.clone()));
                }
            }
            let ids: Vec<u32> = wanted.iter().map(|(id, ..)| *id).collect();
            let registered = Arc::new(Mutex::new(Vec::new()));
            let (tx, rx) = crossbeam_channel::bounded(1);
            let jobs: Vec<(u32, String, String, u32, u32)> = wanted
                .into_iter()
                .map(|(id, action, hk, code)| (id, action, hk.to_string(), code, mac_modifiers(hk.modifiers)))
                .collect();
            let reg = registered.clone();
            on_main(move || {
                let failed = register(jobs, &reg);
                let _ = tx.send(failed);
            });
            // The main thread may be busy (or waiting for us): don't wait long.
            if let Ok(failed) = rx.recv_timeout(READY_WAIT) {
                failures.extend(failed);
            }
            Ok(HotkeyService { ids, failures, registered })
        }

        pub fn failures(&self) -> Vec<HotkeyFailure> {
            self.failures.clone()
        }

        pub fn registered(&self) -> Vec<(String, String)> {
            lock(&self.registered).clone()
        }

        pub fn stop(self) {}
    }

    impl Drop for HotkeyService {
        fn drop(&mut self) {
            let ids = std::mem::take(&mut self.ids);
            if let Some(map) = lock(&ACTIONS).as_mut() {
                for id in &ids {
                    map.remove(id);
                }
            }
            on_main(move || {
                REFS.with_borrow_mut(|refs| {
                    for id in ids {
                        if let Some(r) = refs.remove(&id) {
                            // SAFETY: a ref RegisterEventHotKey returned, unregistered once.
                            unsafe { UnregisterEventHotKey(r as *mut c_void) };
                        }
                    }
                });
            });
        }
    }

    /// Registers `jobs` (main thread); returns the ones that failed.
    fn register(
        jobs: Vec<(u32, String, String, u32, u32)>,
        registered: &Mutex<Vec<(String, String)>>,
    ) -> Vec<HotkeyFailure> {
        let mut failed = Vec::new();
        // SAFETY: Carbon calls on the main thread with valid out-pointers.
        unsafe {
            let target = GetApplicationEventTarget();
            if !INSTALLED.get() {
                let spec = EventTypeSpec { class: CLASS_KEYBOARD, kind: HOT_KEY_PRESSED };
                let mut handler = std::ptr::null_mut();
                if InstallEventHandler(target, on_hot_key, 1, &spec, std::ptr::null_mut(), &mut handler) == 0 {
                    INSTALLED.set(true);
                }
            }
            for (id, action, combo, code, modifiers) in jobs {
                let mut out = std::ptr::null_mut();
                let status = RegisterEventHotKey(
                    code,
                    modifiers,
                    EventHotKeyId { signature: SIGNATURE, id },
                    target,
                    0,
                    &mut out,
                );
                if status == 0 && !out.is_null() {
                    REFS.with_borrow_mut(|refs| refs.insert(id, out as usize));
                    lock(registered).push((action, combo));
                } else {
                    tracing::warn!("hotkey {combo} for {action} unavailable (Carbon status {status})");
                    failed.push(HotkeyFailure { action, combo, reason: "already used by another application".into() });
                }
            }
        }
        failed
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    use super::{HotkeyFailure, validate_bindings};
    use gengfi_model::Result;

    /// Portable stub: nothing is registered; every valid binding is reported as
    /// unsupported on this platform.
    pub struct HotkeyService {
        failures: Vec<HotkeyFailure>,
    }

    impl HotkeyService {
        pub fn start(
            bindings: Vec<(String, String)>,
            _on_action: impl Fn(String) + Send + 'static,
        ) -> Result<HotkeyService> {
            let (valid, mut failures) = validate_bindings(&bindings);
            failures.extend(valid.into_iter().map(|(action, hk)| HotkeyFailure {
                action,
                combo: hk.to_string(),
                reason: "global hotkeys are only supported on Windows".into(),
            }));
            Ok(HotkeyService { failures })
        }
        pub fn failures(&self) -> Vec<HotkeyFailure> {
            self.failures.clone()
        }
        pub fn registered(&self) -> Vec<(String, String)> {
            Vec::new()
        }
        pub fn stop(self) {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_key_codes() {
        let code = |combo: &str| mac_keycode(parse_hotkey(combo).unwrap().vk);
        assert_eq!(code("Ctrl+A"), Some(0x00));
        assert_eq!(code("Ctrl+Z"), Some(0x06));
        assert_eq!(code("Ctrl+L"), Some(0x25));
        assert_eq!(code("Ctrl+O"), Some(0x1F));
        assert_eq!(code("Ctrl+I"), Some(0x22));
        assert_eq!(code("Ctrl+0"), Some(0x1D));
        assert_eq!(code("Ctrl+5"), Some(0x17));
        assert_eq!(code("Ctrl+Up"), Some(0x7E));
        assert_eq!(code("Ctrl+Down"), Some(0x7D));
        assert_eq!(code("F1"), Some(0x7A));
        assert_eq!(code("F12"), Some(0x6F));
        assert_eq!(code("F20"), Some(0x5A));
        assert_eq!(code("F21"), None);
        assert_eq!(code("MediaPlayPause"), None);
        assert_eq!(mac_modifiers(parse_hotkey("Ctrl+Shift+Alt+Up").unwrap().modifiers), 0x1000 | 0x0200 | 0x0800);
        assert_eq!(mac_modifiers(parse_hotkey("Cmd+P").unwrap().modifiers), 0x0100);
    }

    #[test]
    fn parses_common_bindings() {
        let hk = parse_hotkey("Ctrl+Alt+P").unwrap();
        assert_eq!(hk.modifiers, Modifiers::CTRL | Modifiers::ALT);
        assert_eq!(hk.vk, b'P' as u16);
        assert_eq!(hk.to_string(), "Ctrl+Alt+P");

        let hk = parse_hotkey("ctrl + shift + alt + right").unwrap();
        assert_eq!(hk.modifiers, Modifiers::CTRL | Modifiers::SHIFT | Modifiers::ALT);
        assert_eq!(hk.vk, 0x27);
        assert_eq!(hk.to_string(), "Ctrl+Shift+Alt+Right");

        assert_eq!(parse_hotkey("MediaPlayPause").unwrap().vk, 0xB3);
        assert_eq!(parse_hotkey("MediaNextTrack").unwrap().vk, 0xB0);
        assert_eq!(parse_hotkey("MediaPreviousTrack").unwrap().key, "MediaPrevTrack");
        assert_eq!(parse_hotkey("F13").unwrap().vk, 0x7C);
        assert_eq!(parse_hotkey("F1").unwrap().vk, 0x70);
        assert_eq!(parse_hotkey("F24").unwrap().vk, 0x87);
        assert_eq!(parse_hotkey("Win+Shift+5").unwrap().vk, b'5' as u16);
        assert_eq!(parse_hotkey("Ctrl+Numpad7").unwrap().vk, 0x67);
        assert_eq!(parse_hotkey("Ctrl+Alt+PgUp").unwrap().key, "PageUp");
        assert_eq!(parse_hotkey("Ctrl++").unwrap().key, "Plus");
        assert_eq!(parse_hotkey("Alt+-").unwrap().key, "Minus");
    }

    #[test]
    fn rejects_bad_bindings() {
        for (combo, needle) in [
            ("", "empty"),
            ("Ctrl+Alt", "key is missing"),
            ("Ctrl+P+Q", "two keys"),
            ("Ctrl+Hyper+P", "unknown key"),
            ("P", "needs a modifier"),
            ("Space", "needs a modifier"),
            ("Ctrl+Ctrl+P", "repeated"),
            ("Ctrl++P", "empty key"),
            ("F25", "unknown key"),
            ("F0", "unknown key"),
            ("F01", "unknown key"),
        ] {
            let err = parse_hotkey(combo).unwrap_err();
            assert!(err.message.contains(needle), "{combo}: {}", err.message);
        }
    }

    #[test]
    fn validation_reports_duplicates() {
        let bindings = vec![
            ("toggle_play".to_string(), "Ctrl+Alt+P".to_string()),
            ("next".to_string(), "ctrl+alt+p".to_string()),
            ("previous".to_string(), "Nope+X".to_string()),
            ("volume_up".to_string(), "Ctrl+Alt+Up".to_string()),
        ];
        let (ok, failed) = validate_bindings(&bindings);
        assert_eq!(ok.len(), 2);
        assert_eq!(failed.len(), 2);
        assert!(failed[0].reason.contains("toggle_play"));
        assert_eq!(failed[1].action, "previous");
    }
}
