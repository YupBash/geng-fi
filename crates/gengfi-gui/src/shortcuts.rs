//! Keyboard shortcuts: one table ([`SHORTCUTS`]) that both maps key presses
//! to actions and feeds the shortcut list shown to the user, plus the egui
//! glue that reads (and consumes) the matching key presses of the frame.

use crate::i18n::tr;
use egui::{Key, Modifiers, PointerButton};
use std::borrow::Cow;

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
    /// Play what is pinned at this rank (from 0).
    PlayPin(u8),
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
                | Action::PlayPin(_)
        )
    }

    /// Actions that still work with a dialog open: they leave the page behind
    /// it alone.
    fn works_over_dialogs(self) -> bool {
        matches!(
            self,
            Action::VolumeUp
                | Action::VolumeDown
                | Action::VolumeUpFine
                | Action::VolumeDownFine
                | Action::ToggleMute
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

/// `text` with the shortcuts it names written as on this computer.
pub fn keys(text: &str) -> Cow<'_, str> {
    keys_on(text, tr("Ctrl"), cfg!(target_os = "macos"))
}

/// macOS keeps Ctrl with the arrows for itself: Cmd, which does the same here,
/// is the one to show. Except with Q, which quits. `ctrl`: the key's name in
/// the language of `text`.
fn keys_on<'a>(text: &'a str, ctrl: &str, mac: bool) -> Cow<'a, str> {
    let ctrl = format!("{ctrl}+");
    if !mac || !text.contains(&ctrl) {
        return Cow::Borrowed(text);
    }
    Cow::Owned(text.replace(&ctrl, "Cmd+").replace("Cmd+Q", &format!("{ctrl}Q")))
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
        keys(&format!("{}{}", self.mods.label(), key_label(self.key))).into_owned()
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
        if let [first, _, .., last] = self.bindings
            && !self.alternatives
        {
            return format!("{} … {}", first.label(), last.label());
        }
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
        &[bind(Key::F, Mods::Ctrl, A::FocusSearch, true), bind(Key::Slash, Mods::ShiftOptional, A::FocusSearch, false)],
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
    pair(
        &[
            bind(Key::Num1, Mods::Ctrl, A::PlayPin(0), true),
            bind(Key::Num2, Mods::Ctrl, A::PlayPin(1), true),
            bind(Key::Num3, Mods::Ctrl, A::PlayPin(2), true),
            bind(Key::Num4, Mods::Ctrl, A::PlayPin(3), true),
            bind(Key::Num5, Mods::Ctrl, A::PlayPin(4), true),
            bind(Key::Num6, Mods::Ctrl, A::PlayPin(5), true),
            bind(Key::Num7, Mods::Ctrl, A::PlayPin(6), true),
            bind(Key::Num8, Mods::Ctrl, A::PlayPin(7), true),
            bind(Key::Num9, Mods::Ctrl, A::PlayPin(8), true),
        ],
        crate::n_!("Play what is pinned in the sidebar"),
    ),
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

/// The digit of the top row pressed with Ctrl, wherever the layout puts the
/// digits: on AZERTY these keys type `&`, `é`, `-`…
fn digit_key(physical: Option<Key>, mods: Modifiers) -> Option<Key> {
    use Key::*;
    let digits = [Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9];
    physical.filter(|key| Mods::Ctrl.matches(mods) && digits.contains(key))
}

/// Reads this frame's key presses, consumes the ones bound to an action (so
/// widgets do not also react to them) and returns the actions in order.
///
/// A menu or a dialog on top gets Esc, which closes it, and the plain keys
/// that move in it (arrows, Enter, Space). The page behind a dialog does not
/// react to the other keys either.
pub fn collect(ctx: &egui::Context) -> Vec<Action> {
    let text_focused = ctx.text_edit_focused();
    let dialog = ctx.memory(|m| m.top_modal_layer().is_some());
    let menu = egui::Popup::is_any_open(ctx);
    ctx.input_mut(|input| {
        let mut actions = Vec::new();
        let mut consumed = Vec::new();
        for event in &input.events {
            let egui::Event::Key { key, physical_key, pressed: true, repeat, modifiers } = event else { continue };
            let meant = digit_key(*physical_key, *modifiers).unwrap_or(*key);
            let Some(action) = map_key(meant, *modifiers, text_focused) else { continue };
            let page_only = !action.works_over_dialogs();
            let plain = action == Action::Escape || *modifiers == Modifiers::NONE;
            if (dialog || menu) && page_only && plain {
                continue;
            }
            // A held key too: egui has its own Ctrl+Q, which closes the window.
            consumed.push((*modifiers, *key));
            if !(dialog && page_only || *repeat && action.ignores_repeat()) {
                actions.push(action);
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
        if !dialog && input.pointer.button_pressed(PointerButton::Extra1) {
            actions.push(Action::Back);
        }
        if !dialog && input.pointer.button_pressed(PointerButton::Extra2) {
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
    fn a_mac_has_its_own_keys() {
        let mac = |text, ctrl| keys_on(text, ctrl, true).into_owned();
        // macOS keeps Ctrl with the arrows for itself; Cmd does the same here.
        assert_eq!(mac("Previous (Ctrl+Left)", "Ctrl"), "Previous (Cmd+Left)");
        assert_eq!(mac("Zurück (Strg+Links)", "Strg"), "Zurück (Cmd+Links)");
        assert_eq!(mac("(Ctrl+Shift+N, in Firefox Ctrl+Shift+P)", "Ctrl"), "(Cmd+Shift+N, in Firefox Cmd+Shift+P)");
        assert_eq!(mac("Queue (Ctrl+Q)", "Ctrl"), "Queue (Ctrl+Q)", "Cmd+Q quits");
        assert_eq!(mac("Mute (M)", "Ctrl"), "Mute (M)");
        assert_eq!(keys_on("Previous (Ctrl+Left)", "Ctrl", false), "Previous (Ctrl+Left)");
    }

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
        assert_eq!(
            map_key(Key::Slash, SHIFT, false),
            Some(Action::FocusSearch),
            "typed with Shift on AZERTY and QWERTZ"
        );
        assert_eq!(map_key(Key::ArrowRight, ALT, false), Some(Action::Forward));
        assert_eq!(map_key(Key::Enter, NONE, false), Some(Action::Activate));
        assert_eq!(map_key(Key::ArrowUp, NONE, false), Some(Action::SelectUp));
        assert_eq!(map_key(Key::ArrowDown, NONE, false), Some(Action::SelectDown));
        assert_eq!(map_key(Key::F5, NONE, false), Some(Action::Refresh));
        assert_eq!(map_key(Key::Space, CTRL, false), None);
        assert_eq!(map_key(Key::A, NONE, false), None);
    }

    #[test]
    fn pins_have_the_digits_on_every_layout() {
        assert_eq!(map_key(Key::Num1, CTRL, true), Some(Action::PlayPin(0)));
        assert_eq!(map_key(Key::Num9, CTRL, false), Some(Action::PlayPin(8)));
        assert_eq!(map_key(Key::Num1, NONE, false), None);
        // The sixth key of the row types "-" on a French keyboard.
        assert_eq!(digit_key(Some(Key::Num6), CTRL), Some(Key::Num6));
        assert_eq!(digit_key(Some(Key::Num6), NONE), None);
        assert_eq!(digit_key(Some(Key::Q), CTRL), None);
        assert_eq!(keys_on(&keys_for(Action::PlayPin(3)), "Ctrl", false), keys("Ctrl+1 … Ctrl+9"));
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

    /// A key going down (egui itself tells a held key from a new press).
    fn press(key: Key, modifiers: Modifiers) -> egui::Event {
        egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    fn release(key: Key) -> egui::Event {
        egui::Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers: NONE }
    }

    /// Runs a frame: the keys are collected, then `draw` shows the page. Returns
    /// the actions and whether egui asked to close the window.
    fn frame(
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        mut draw: impl FnMut(&mut egui::Ui),
    ) -> (Vec<Action>, bool) {
        let mut actions = Vec::new();
        let mut out = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
            actions.append(&mut collect(ui.ctx()));
            draw(ui);
        });
        out.textures_delta.clear();
        let close = egui::ViewportCommand::Close;
        (actions, out.viewport_output.values().any(|v| v.commands.contains(&close)))
    }

    #[test]
    fn esc_closes_the_open_dialog() {
        let ctx = egui::Context::default();
        let mut closed = false;
        let mut dialog = |ui: &mut egui::Ui| {
            closed |= egui::Modal::new(egui::Id::unique("dialog")).show(ui.ctx(), |ui| ui.label("hi")).should_close();
        };
        frame(&ctx, vec![], &mut dialog);
        let (actions, _) = frame(&ctx, vec![press(Key::Escape, NONE)], &mut dialog);
        assert!(closed, "the dialog gets the key");
        assert_eq!(actions, [], "and nothing behind it does");
    }

    #[test]
    fn a_dialog_suspends_the_page_behind_it() {
        let ctx = egui::Context::default();
        let mut enter = false;
        let mut dialog = |ui: &mut egui::Ui| {
            egui::Modal::new(egui::Id::unique("dialog")).show(ui.ctx(), |ui| ui.label("hi"));
            enter |= ui.input(|i| i.key_pressed(Key::Enter));
        };
        frame(&ctx, vec![], &mut dialog);
        let page = [(Key::Enter, NONE), (Key::Space, NONE), (Key::ArrowLeft, ALT), (Key::ArrowRight, CTRL)];
        let (actions, _) = frame(&ctx, page.map(|(k, m)| press(k, m)).to_vec(), &mut dialog);
        assert_eq!(actions, []);
        let (actions, close) = frame(&ctx, vec![press(Key::Q, CTRL)], &mut dialog);
        assert_eq!((actions, close), (vec![], false), "Ctrl+Q must not fall through to egui, which would quit");
        let sound = [(Key::ArrowUp, CTRL), (Key::ArrowDown, CTRL_SHIFT), (Key::M, NONE), (Key::F1, NONE)];
        let (actions, _) = frame(&ctx, sound.map(|(k, m)| press(k, m)).to_vec(), &mut dialog);
        assert_eq!(actions, [Action::VolumeUp, Action::VolumeDownFine, Action::ToggleMute, Action::ShowShortcuts]);
        assert!(enter, "Enter still presses the dialog's focused button");
    }

    #[test]
    fn an_open_menu_gets_its_keys() {
        let ctx = egui::Context::default();
        let (mut shown, mut down) = (false, false);
        let mut menu = |ui: &mut egui::Ui| {
            down |= ui.input(|i| i.key_pressed(Key::ArrowDown));
            let button = ui.button("menu");
            shown = egui::Popup::menu(&button).show(|ui| ui.label("item")).is_some();
            if ui.input(|i| i.key_pressed(Key::F9)) {
                egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&button));
            }
        };
        frame(&ctx, vec![press(Key::F9, NONE)], &mut menu);
        frame(&ctx, vec![], &mut menu);
        let (actions, _) = frame(&ctx, vec![press(Key::ArrowDown, NONE), press(Key::Enter, NONE)], &mut menu);
        assert_eq!(actions, [], "the arrows and Enter move in the menu, not in the page behind it");
        let (actions, _) = frame(&ctx, vec![press(Key::ArrowUp, CTRL)], &mut menu);
        assert_eq!(actions, [Action::VolumeUp]);
        let (actions, _) = frame(&ctx, vec![press(Key::Escape, NONE)], &mut menu);
        assert_eq!(actions, [], "Esc is for the menu");
        frame(&ctx, vec![release(Key::Escape)], &mut menu);
        assert!(!shown && down, "which closes");
        let (actions, _) = frame(&ctx, vec![press(Key::Escape, NONE)], |_| {});
        assert_eq!(actions, [Action::Escape], "then Esc is for the page again");
    }

    #[test]
    fn a_held_key_acts_once_and_never_quits() {
        let ctx = egui::Context::default();
        let (actions, close) = frame(&ctx, vec![press(Key::Q, CTRL)], |_| {});
        assert_eq!((actions, close), (vec![Action::ToggleQueue], false));
        let (actions, close) = frame(&ctx, vec![press(Key::Q, CTRL)], |_| {});
        assert_eq!((actions, close), (vec![], false), "Ctrl+Q held: egui must not close the window");
    }

    #[test]
    fn labels() {
        let label = |what: &str| SHORTCUTS.iter().find(|s| s.what == what).unwrap().keys_label();
        assert_eq!(label("Focus the search box"), keys("Ctrl+F  or  /"));
        assert_eq!(label("Previous / next track"), keys("Ctrl+Left / Ctrl+Right"));
        assert_eq!(label("Volume up / down by 1"), keys("Ctrl+Shift+Up / Ctrl+Shift+Down"));
        assert_eq!(label("Mute / unmute"), "M");
        assert_eq!(label("Show the keyboard shortcuts"), "?  or  F1");
        assert_eq!(label("Close dialogs, clear the search"), "Esc");
        assert_eq!(keys_for(Action::ShowShortcuts), "?  or  F1");
        assert_eq!(keys_for(Action::VolumeDown), keys("Ctrl+Up / Ctrl+Down"));
    }
}
