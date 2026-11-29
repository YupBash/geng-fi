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

#[cfg(not(windows))]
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
