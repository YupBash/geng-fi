//! Keyboard shortcuts: a pure key → action mapping plus the egui glue that
//! reads (and consumes) the matching key presses of the current frame.

use egui::{Key, Modifiers, PointerButton};

/// Application-level action triggered from the keyboard (or mouse side buttons).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    TogglePlay,
    FocusSearch,
    Previous,
    Next,
    SeekBackward,
    SeekForward,
    VolumeUp,
    VolumeDown,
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
}

impl Action {
    /// Actions that make no sense to auto-repeat while a key is held down.
    fn ignores_repeat(self) -> bool {
        matches!(
            self,
            Action::TogglePlay
                | Action::ToggleLike
                | Action::ToggleQueue
                | Action::ToggleMini
                | Action::Escape
                | Action::Activate
                | Action::FocusSearch
                | Action::Refresh
        )
    }
}

/// Human readable shortcut list (Settings → Keyboard shortcuts).
pub const HELP: &[(&str, &str)] = &[
    (crate::n_!("Space"), crate::n_!("Play / pause (outside text fields)")),
    (crate::n_!("Ctrl+F  or  /"), crate::n_!("Focus the search box")),
    (crate::n_!("Ctrl+Left / Ctrl+Right"), crate::n_!("Previous / next track")),
    (crate::n_!("Shift+Left / Shift+Right"), crate::n_!("Seek 10 s backward / forward")),
    (crate::n_!("Ctrl+Up / Ctrl+Down"), crate::n_!("Volume up / down")),
    ("Ctrl+L", crate::n_!("Like / unlike the current track")),
    ("Ctrl+Q", crate::n_!("Show / hide the queue panel")),
    ("Ctrl+M", crate::n_!("Mini player")),
    (crate::n_!("Alt+Left / Alt+Right"), crate::n_!("Back / forward (also mouse side buttons)")),
    (crate::n_!("Up / Down"), crate::n_!("Move the selection in track lists")),
    (crate::n_!("Enter"), crate::n_!("Play the selected track")),
    (crate::n_!("Esc"), crate::n_!("Close dialogs, clear the search")),
    ("F5", crate::n_!("Reload the current page")),
];

/// Maps one key press to an action. `text_focused` is `true` while a text
/// field has keyboard focus: keys that edit text are then left alone.
pub fn map_key(key: Key, mods: Modifiers, text_focused: bool) -> Option<Action> {
    let ctrl = mods.ctrl || mods.command;
    let plain = !ctrl && !mods.alt && !mods.shift;
    let ctrl_only = ctrl && !mods.alt && !mods.shift;
    let alt_only = mods.alt && !ctrl && !mods.shift;
    let shift_only = mods.shift && !ctrl && !mods.alt;
    let free = !text_focused;
    match key {
        Key::Space if plain && free => Some(Action::TogglePlay),
        Key::F if ctrl_only => Some(Action::FocusSearch),
        Key::Slash if plain && free => Some(Action::FocusSearch),
        Key::ArrowLeft if ctrl_only && free => Some(Action::Previous),
        Key::ArrowRight if ctrl_only && free => Some(Action::Next),
        Key::ArrowLeft if shift_only && free => Some(Action::SeekBackward),
        Key::ArrowRight if shift_only && free => Some(Action::SeekForward),
        Key::ArrowUp if ctrl_only => Some(Action::VolumeUp),
        Key::ArrowDown if ctrl_only => Some(Action::VolumeDown),
        Key::L if ctrl_only => Some(Action::ToggleLike),
        Key::Q if ctrl_only => Some(Action::ToggleQueue),
        Key::M if ctrl_only => Some(Action::ToggleMini),
        Key::ArrowLeft if alt_only => Some(Action::Back),
        Key::ArrowRight if alt_only => Some(Action::Forward),
        Key::Escape => Some(Action::Escape),
        Key::Enter if plain && free => Some(Action::Activate),
        Key::ArrowUp if plain && free => Some(Action::SelectUp),
        Key::ArrowDown if plain && free => Some(Action::SelectDown),
        Key::F5 if plain => Some(Action::Refresh),
        _ => None,
    }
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
        if actions.contains(&Action::FocusSearch) {
            // Do not type the "/" into the search box that is about to get focus.
            input.events.retain(|e| !matches!(e, egui::Event::Text(t) if t == "/"));
        }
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
        assert!(!Action::VolumeUp.ignores_repeat());
        assert!(!Action::SelectDown.ignores_repeat());
    }

    #[test]
    fn help_is_not_empty() {
        assert!(HELP.len() >= 10);
    }
}
