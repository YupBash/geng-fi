//! Keyboard shortcuts: one table ([`SHORTCUTS`]) that both maps key presses
//! to actions and feeds the shortcut list shown to the user, plus the egui
//! glue that reads (and consumes) the matching key presses of the frame.

use crate::i18n::tr;
use egui::{Key, Modifiers, PointerButton};

/// Application-level action triggered from the keyboard (or mouse side buttons).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    TogglePlay,
    ToggleMute,
    FocusSearch,
    Previous,
    Next,
    SeekBackward,
    SeekForward,
    VolumeUp,
    VolumeDown,
    VolumeUpFine,
    VolumeDownFine,
    ToggleShuffle,
    CycleRepeat,
    ToggleLike,
    ToggleQueue,
    ToggleMini,
    Back,
    Forward,
    Escape,
    Activate,
    SelectUp,
    SelectDown,
    Refresh,
    ShowShortcuts,
}

impl Action {
    /// Actions that make no sense to auto-repeat while a key is held down.
    fn ignores_repeat(self) -> bool {
        matches!(
            self,
            Action::TogglePlay
                | Action::ToggleMute
                | Action::ToggleShuffle
                | Action::CycleRepeat
                | Action::ToggleLike
                | Action::ToggleQueue
                | Action::ToggleMini
                | Action::Escape
                | Action::Activate
                | Action::FocusSearch
                | Action::Refresh
                | Action::ShowShortcuts
        )
    }
}

/// Modifier keys a [`Binding`] needs (Ctrl and Cmd count as the same key).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mods {
    /// No modifier.
    None,
    /// No Ctrl or Alt; Shift may be held (for keys typed with Shift, like `?`).
    ShiftOptional,
    /// Any modifiers.
    Any,
    Ctrl,
    Shift,
    Alt,
    CtrlShift,
}

impl Mods {
    fn matches(self, mods: Modifiers) -> bool {
        let ctrl = mods.ctrl || mods.command;
        match self {
            Mods::None => !ctrl && !mods.alt && !mods.shift,
            Mods::ShiftOptional => !ctrl && !mods.alt,
            Mods::Any => true,
            Mods::Ctrl => ctrl && !mods.alt && !mods.shift,
            Mods::Shift => mods.shift && !ctrl && !mods.alt,
            Mods::Alt => mods.alt && !ctrl && !mods.shift,
            Mods::CtrlShift => ctrl && mods.shift && !mods.alt,
        }
    }

    /// Translated prefix shown before the key ("Ctrl+", "Shift+"…).
    fn label(self) -> String {
        match self {
            Mods::None | Mods::ShiftOptional | Mods::Any => String::new(),
            Mods::Ctrl => format!("{}+", tr("Ctrl")),
            Mods::Shift => format!("{}+", tr("Shift")),
            Mods::Alt => "Alt+".to_owned(),
            Mods::CtrlShift => format!("{}+{}+", tr("Ctrl"), tr("Shift")),
        }
    }
}

/// One key combination bound to an action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    pub key: Key,
    pub mods: Mods,
    pub action: Action,
    /// Also active while a text field has keyboard focus. Keys that edit
    /// text (Space, arrows, letters…) must stay `false`.
    pub in_text: bool,
}

impl Binding {
    /// Translated key combination, e.g. "Ctrl+Left".
    pub fn label(&self) -> String {
        format!("{}{}", self.mods.label(), key_label(self.key))
    }
}

const fn bind(key: Key, mods: Mods, action: Action, in_text: bool) -> Binding {
    Binding { key, mods, action, in_text }
}

/// One line of the shortcut list: its bindings and what they do.
#[derive(Clone, Copy, Debug)]
pub struct Shortcut {
    pub bindings: &'static [Binding],
    /// The bindings do the same thing ("Ctrl+F  or  /") rather than
    /// opposite things ("Ctrl+Left / Ctrl+Right").
    pub alternatives: bool,
    /// English description (translate with `tr`).
    pub what: &'static str,
}

impl Shortcut {
    /// Translated keys of the line, e.g. "Ctrl+Left / Ctrl+Right".
    pub fn keys_label(&self) -> String {
        let sep = if self.alternatives { format!("  {}  ", tr("or")) } else { " / ".to_owned() };
        self.bindings.iter().map(Binding::label).collect::<Vec<_>>().join(&sep)
    }
}

/// Translated keys of the line holding `action`, e.g. "?  or  F1".
pub fn keys_for(action: Action) -> String {
    SHORTCUTS
        .iter()
        .find(|s| s.bindings.iter().any(|b| b.action == action))
        .map(Shortcut::keys_label)
        .unwrap_or_default()
}

const fn pair(bindings: &'static [Binding], what: &'static str) -> Shortcut {
    Shortcut { bindings, alternatives: false, what }
}

const fn either(bindings: &'static [Binding], what: &'static str) -> Shortcut {
    Shortcut { bindings, alternatives: true, what }
}

use Action as A;

/// Every keyboard shortcut of the window. [`map_key`] reads it to react to
/// keys and the shortcut list shows it, so the two can't disagree.
pub const SHORTCUTS: &[Shortcut] = &[
    pair(&[bind(Key::Space, Mods::None, A::TogglePlay, false)], crate::n_!("Play / pause")),
    pair(&[bind(Key::M, Mods::None, A::ToggleMute, false)], crate::n_!("Mute / unmute")),
    either(
        &[bind(Key::F, Mods::Ctrl, A::FocusSearch, true), bind(Key::Slash, Mods::None, A::FocusSearch, false)],
        crate::n_!("Focus the search box"),
    ),
    pair(
        &[bind(Key::ArrowLeft, Mods::Ctrl, A::Previous, false), bind(Key::ArrowRight, Mods::Ctrl, A::Next, false)],
        crate::n_!("Previous / next track"),
    ),
    pair(
        &[
            bind(Key::ArrowLeft, Mods::Shift, A::SeekBackward, false),
            bind(Key::ArrowRight, Mods::Shift, A::SeekForward, false),
        ],
        crate::n_!("Seek 10 s backward / forward"),
    ),
    pair(
        &[bind(Key::ArrowUp, Mods::Ctrl, A::VolumeUp, true), bind(Key::ArrowDown, Mods::Ctrl, A::VolumeDown, true)],
        crate::n_!("Volume up / down"),
    ),
    pair(
        &[
            bind(Key::ArrowUp, Mods::CtrlShift, A::VolumeUpFine, true),
            bind(Key::ArrowDown, Mods::CtrlShift, A::VolumeDownFine, true),
        ],
        crate::n_!("Volume up / down by 1"),
    ),
    pair(&[bind(Key::S, Mods::Ctrl, A::ToggleShuffle, true)], crate::n_!("Shuffle on / off")),
    pair(&[bind(Key::R, Mods::Ctrl, A::CycleRepeat, true)], crate::n_!("Repeat: off, all, one")),
    pair(&[bind(Key::L, Mods::Ctrl, A::ToggleLike, true)], crate::n_!("Like / unlike the current track")),
    pair(&[bind(Key::Q, Mods::Ctrl, A::ToggleQueue, true)], crate::n_!("Show / hide the queue panel")),
    pair(&[bind(Key::M, Mods::Ctrl, A::ToggleMini, true)], crate::n_!("Mini player")),
    pair(
        &[bind(Key::ArrowLeft, Mods::Alt, A::Back, true), bind(Key::ArrowRight, Mods::Alt, A::Forward, true)],
        crate::n_!("Back / forward (also mouse side buttons)"),
    ),
    pair(
        &[bind(Key::ArrowUp, Mods::None, A::SelectUp, false), bind(Key::ArrowDown, Mods::None, A::SelectDown, false)],
        crate::n_!("Move the selection in track lists"),
    ),
    pair(&[bind(Key::Enter, Mods::None, A::Activate, false)], crate::n_!("Play the selected track")),
    pair(&[bind(Key::Escape, Mods::Any, A::Escape, true)], crate::n_!("Close dialogs, clear the search")),
    pair(&[bind(Key::F5, Mods::None, A::Refresh, true)], crate::n_!("Reload the current page")),
    either(
        &[
            bind(Key::Questionmark, Mods::ShiftOptional, A::ShowShortcuts, false),
            bind(Key::F1, Mods::None, A::ShowShortcuts, true),
        ],
        crate::n_!("Show the keyboard shortcuts"),
    ),
];

/// Translated name of a key.
fn key_label(key: Key) -> String {
    match key {
        Key::Space => tr("Space").to_owned(),
        Key::ArrowLeft => tr("Left").to_owned(),
        Key::ArrowRight => tr("Right").to_owned(),
        Key::ArrowUp => tr("Up").to_owned(),
        Key::ArrowDown => tr("Down").to_owned(),
        Key::Enter => tr("Enter").to_owned(),
        Key::Escape => tr("Esc").to_owned(),
        Key::Slash => "/".to_owned(),
        Key::Questionmark => "?".to_owned(),
        other => other.name().to_owned(),
    }
}

/// Maps one key press to an action. `text_focused` is `true` while a text
/// field has keyboard focus: keys that edit text are then left alone.
pub fn map_key(key: Key, mods: Modifiers, text_focused: bool) -> Option<Action> {
    SHORTCUTS
        .iter()
        .flat_map(|s| s.bindings)
        .find(|b| b.key == key && b.mods.matches(mods) && (b.in_text || !text_focused))
        .map(|b| b.action)
}

/// Reads this frame's key presses, consumes the ones bound to an action (so
/// widgets do not also react to them) and returns the actions in order.
pub fn collect(ctx: &egui::Context) -> Vec<Action> {
    let text_focused = ctx.text_edit_focused();
    ctx.input_mut(|input| {
        let mut actions = Vec::new();
        let mut consumed = Vec::new();
        for event in &input.events {
            if let egui::Event::Key { key, pressed: true, repeat, modifiers, .. } = event
                && let Some(action) = map_key(*key, *modifiers, text_focused)
                && !(*repeat && action.ignores_repeat())
            {
                actions.push(action);
                consumed.push((*modifiers, *key));
            }
        }
        for (mods, key) in consumed {
            input.consume_key(mods, key);
        }
        // Do not type the "/", "?" or "m" into a field that gets focus this frame.
        let typed = |t: &str| {
            (actions.contains(&Action::FocusSearch) && t == "/")
                || (actions.contains(&Action::ShowShortcuts) && t == "?")
                || (actions.contains(&Action::ToggleMute) && t.eq_ignore_ascii_case("m"))
        };
        input.events.retain(|e| !matches!(e, egui::Event::Text(t) if typed(t)));
        if input.pointer.button_pressed(PointerButton::Extra1) {
            actions.push(Action::Back);
        }
        if input.pointer.button_pressed(PointerButton::Extra2) {
            actions.push(Action::Forward);
        }
        actions
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTRL: Modifiers = Modifiers { alt: false, ctrl: true, shift: false, mac_cmd: false, command: true };
    const CTRL_SHIFT: Modifiers = Modifiers { alt: false, ctrl: true, shift: true, mac_cmd: false, command: true };
    const CTRL_SHIFT_ALT: Modifiers = Modifiers { alt: true, ctrl: true, shift: true, mac_cmd: false, command: true };
    const ALT: Modifiers = Modifiers { alt: true, ctrl: false, shift: false, mac_cmd: false, command: false };
    const SHIFT: Modifiers = Modifiers { alt: false, ctrl: false, shift: true, mac_cmd: false, command: false };
    const NONE: Modifiers = Modifiers::NONE;

    #[test]
    fn transport_keys() {
        assert_eq!(map_key(Key::Space, NONE, false), Some(Action::TogglePlay));
        assert_eq!(map_key(Key::ArrowLeft, CTRL, false), Some(Action::Previous));
        assert_eq!(map_key(Key::ArrowRight, CTRL, false), Some(Action::Next));
        assert_eq!(map_key(Key::ArrowUp, CTRL, false), Some(Action::VolumeUp));
        assert_eq!(map_key(Key::ArrowDown, CTRL, true), Some(Action::VolumeDown));
        assert_eq!(map_key(Key::ArrowLeft, SHIFT, false), Some(Action::SeekBackward));
        assert_eq!(map_key(Key::L, CTRL, false), Some(Action::ToggleLike));
        assert_eq!(map_key(Key::Q, CTRL, false), Some(Action::ToggleQueue));
        assert_eq!(map_key(Key::M, CTRL, false), Some(Action::ToggleMini));
    }

    #[test]
    fn mute_shuffle_repeat_and_fine_volume() {
        assert_eq!(map_key(Key::M, NONE, false), Some(Action::ToggleMute));
        assert_eq!(map_key(Key::M, NONE, true), None, "M types an m in text fields");
        assert_eq!(map_key(Key::M, SHIFT, false), None);
        assert_eq!(map_key(Key::S, CTRL, false), Some(Action::ToggleShuffle));
        assert_eq!(map_key(Key::R, CTRL, true), Some(Action::CycleRepeat));
        assert_eq!(map_key(Key::ArrowUp, CTRL_SHIFT, false), Some(Action::VolumeUpFine));
        assert_eq!(map_key(Key::ArrowDown, CTRL_SHIFT, true), Some(Action::VolumeDownFine));
        // The global volume hotkeys (Ctrl+Shift+Alt+Up/Down) are left to Windows.
        assert_eq!(map_key(Key::ArrowUp, CTRL_SHIFT_ALT, false), None);
        assert_eq!(map_key(Key::S, NONE, false), None);
    }

    #[test]
    fn shortcut_list_keys() {
        assert_eq!(map_key(Key::Questionmark, SHIFT, false), Some(Action::ShowShortcuts));
        assert_eq!(map_key(Key::Questionmark, NONE, false), Some(Action::ShowShortcuts));
        assert_eq!(map_key(Key::Questionmark, NONE, true), None, "? types in text fields");
        assert_eq!(map_key(Key::F1, NONE, true), Some(Action::ShowShortcuts));
        assert_eq!(map_key(Key::Escape, SHIFT, false), Some(Action::Escape));
    }

    #[test]
    fn text_fields_keep_editing_keys() {
        assert_eq!(map_key(Key::Space, NONE, true), None);
        assert_eq!(map_key(Key::Slash, NONE, true), None);
        assert_eq!(map_key(Key::ArrowLeft, CTRL, true), None, "word jump in text fields");
        assert_eq!(map_key(Key::ArrowLeft, SHIFT, true), None, "selection in text fields");
        assert_eq!(map_key(Key::Enter, NONE, true), None);
        assert_eq!(map_key(Key::ArrowDown, NONE, true), None);
        // Still available while typing:
        assert_eq!(map_key(Key::F, CTRL, true), Some(Action::FocusSearch));
        assert_eq!(map_key(Key::Escape, NONE, true), Some(Action::Escape));
        assert_eq!(map_key(Key::ArrowLeft, ALT, true), Some(Action::Back));
    }

    #[test]
    fn navigation_and_lists() {
        assert_eq!(map_key(Key::Slash, NONE, false), Some(Action::FocusSearch));
        assert_eq!(map_key(Key::ArrowRight, ALT, false), Some(Action::Forward));
        assert_eq!(map_key(Key::Enter, NONE, false), Some(Action::Activate));
        assert_eq!(map_key(Key::ArrowUp, NONE, false), Some(Action::SelectUp));
        assert_eq!(map_key(Key::ArrowDown, NONE, false), Some(Action::SelectDown));
        assert_eq!(map_key(Key::F5, NONE, false), Some(Action::Refresh));
        assert_eq!(map_key(Key::Space, CTRL, false), None);
        assert_eq!(map_key(Key::A, NONE, false), None);
    }

    #[test]
    fn repeat_policy() {
        assert!(Action::TogglePlay.ignores_repeat());
        assert!(Action::ToggleMute.ignores_repeat());
        assert!(!Action::VolumeUp.ignores_repeat());
        assert!(!Action::VolumeDownFine.ignores_repeat());
        assert!(!Action::SelectDown.ignores_repeat());
    }

    #[test]
    fn no_two_bindings_clash() {
        let all: Vec<&Binding> = SHORTCUTS.iter().flat_map(|s| s.bindings).collect();
        let samples = [NONE, SHIFT, CTRL, ALT, CTRL_SHIFT, CTRL_SHIFT_ALT];
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                for mods in samples {
                    let both = a.key == b.key && a.mods.matches(mods) && b.mods.matches(mods);
                    assert!(!both || a.action == b.action, "{a:?} and {b:?} clash");
                }
            }
        }
    }

    #[test]
    fn every_binding_is_reachable_and_listed() {
        for shortcut in SHORTCUTS {
            assert!(!shortcut.bindings.is_empty());
            for b in shortcut.bindings {
                let mods = match b.mods {
                    Mods::None | Mods::ShiftOptional | Mods::Any => NONE,
                    Mods::Ctrl => CTRL,
                    Mods::Shift => SHIFT,
                    Mods::Alt => ALT,
                    Mods::CtrlShift => CTRL_SHIFT,
                };
                assert_eq!(map_key(b.key, mods, false), Some(b.action), "{b:?}");
            }
        }
    }

    #[test]
    fn labels() {
        let label = |what: &str| SHORTCUTS.iter().find(|s| s.what == what).unwrap().keys_label();
        assert_eq!(label("Focus the search box"), "Ctrl+F  or  /");
        assert_eq!(label("Previous / next track"), "Ctrl+Left / Ctrl+Right");
        assert_eq!(label("Volume up / down by 1"), "Ctrl+Shift+Up / Ctrl+Shift+Down");
        assert_eq!(label("Mute / unmute"), "M");
        assert_eq!(label("Show the keyboard shortcuts"), "?  or  F1");
        assert_eq!(label("Close dialogs, clear the search"), "Esc");
        assert_eq!(keys_for(Action::ShowShortcuts), "?  or  F1");
        assert_eq!(keys_for(Action::VolumeDown), "Ctrl+Up / Ctrl+Down");
    }
}
