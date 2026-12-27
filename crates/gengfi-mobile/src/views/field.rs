//! A text field. On the phone, the keyboard writes in a real Android text
//! field hidden under the interface (accents, suggestions, swiped words:
//! none of them reach a window drawn by the app itself), and this one shows
//! what it holds. In the desktop preview and the tests, it is egui's own.

use crate::app::{DIM, MobileApp, TEXT};
use egui::{FontId, Ui};

/// What a field is for, and how it is used.
#[derive(Clone, Copy)]
pub struct Field<'a> {
    /// Its name, unlike any other's.
    pub name: &'static str,
    pub hint: &'a str,
    /// Shown as dots (a key, a password).
    pub secret: bool,
    /// Most characters it takes.
    pub longest: usize,
    /// The keyboard opens with it.
    pub open: bool,
}

impl<'a> Field<'a> {
    pub fn new(name: &'static str, hint: &'a str) -> Self {
        Self { name, hint, secret: false, longest: 200, open: false }
    }
}

/// What came of a field in a frame.
#[derive(Default)]
pub struct Said {
    pub changed: bool,
    /// "Enter" was pressed.
    pub entered: bool,
}

/// The field being typed in.
#[derive(Clone, Copy, PartialEq, Debug)]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub struct Typing {
    name: &'static str,
    caret: usize,
    /// Drawn in this frame: a field that isn't any more closes the keyboard.
    drawn: bool,
}

const FONT: f32 = 16.0;

#[cfg(not(target_os = "android"))]
pub fn show(ui: &mut Ui, _app: &mut MobileApp, value: &mut String, field: Field<'_>) -> Said {
    let edit = egui::TextEdit::singleline(value)
        .id_salt(field.name)
        .hint_text(egui::RichText::new(field.hint).color(DIM))
        .password(field.secret)
        .char_limit(field.longest)
        .font(FontId::proportional(FONT))
        .text_color(TEXT)
        .frame(egui::Frame::NONE)
        .align(egui::Align2::LEFT_CENTER)
        .margin(egui::Margin::ZERO);
    let r = ui.add_sized(ui.available_size(), edit);
    if field.open {
        r.request_focus();
    }
    let entered = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    Said { changed: r.changed(), entered }
}

/// The same with a filled background, on a line of its own.
pub fn boxed(ui: &mut Ui, app: &mut MobileApp, value: &mut String, field: Field<'_>) -> Said {
    let (rect, r) = ui.allocate_exact_size(egui::vec2(ui.available_width(), super::TOUCH + 2.0), egui::Sense::click());
    ui.painter().rect_filled(rect, 8.0, crate::app::RAISED);
    let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(egui::vec2(16.0, 13.0))));
    show(&mut inner, app, value, Field { open: field.open || r.clicked(), ..field })
}

#[cfg(target_os = "android")]
pub fn show(ui: &mut Ui, app: &mut MobileApp, value: &mut String, field: Field<'_>) -> Said {
    use crate::platform;
    use egui::{Rect, Sense, pos2, vec2};
    let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
    // The whole height of a finger, whatever the height of the words.
    let touch = rect.expand2(vec2(12.0, ((super::TOUCH - rect.height()) / 2.0).max(0.0)));
    let r = ui.interact(touch, ui.scope_id().with(field.name), Sense::click());
    let mut said = Said::default();
    let mut typing = app.typing.filter(|t| t.name == field.name);
    if let Some(t) = &mut typing {
        if let Some(typed) = platform::typed() {
            said.changed = typed.text != *value;
            said.entered = typed.entered;
            *value = typed.text;
            t.caret = typed.caret;
        }
        // Keys of a real keyboard come to the app itself.
        let keys = ui.input(|i| i.events.clone());
        let count = value.chars().count();
        t.caret = t.caret.min(count);
        let at = |value: &str, n: usize| value.char_indices().nth(n).map_or(value.len(), |(i, _)| i);
        let mut keyed = false;
        for event in keys {
            match event {
                egui::Event::Text(text) if count + text.chars().count() <= field.longest => {
                    value.insert_str(at(value, t.caret), &text);
                    t.caret += text.chars().count();
                    keyed = true;
                }
                egui::Event::Key { key: egui::Key::Backspace, pressed: true, .. } if t.caret > 0 => {
                    t.caret -= 1;
                    value.remove(at(value, t.caret));
                    keyed = true;
                }
                egui::Event::Key { key: egui::Key::Enter, pressed: true, .. } => said.entered = true,
                _ => {}
            }
        }
        if keyed {
            said.changed = true;
            platform::start_typing(value, t.caret, field.secret, field.longest);
        }
        t.drawn = true;
    }
    let shown = if field.secret { "•".repeat(value.chars().count()) } else { value.clone() };
    let galley = ui.painter().layout_no_wrap(shown, FontId::proportional(FONT), TEXT);
    // The caret stays in sight in a text longer than the field.
    let caret_x = typing.map_or(0.0, |t| galley.pos_from_cursor(egui::text::CCursor::new(t.caret)).min.x);
    let shift = (caret_x - rect.width() + 4.0).max(0.0);
    let text_at = pos2(rect.min.x - shift, rect.center().y - galley.size().y / 2.0);
    if field.open || r.clicked() {
        let end = value.chars().count();
        let caret = match r.interact_pointer_pos() {
            Some(p) if r.clicked() && typing.is_some() => galley.cursor_from_pos(p - text_at).index.0,
            _ => end,
        };
        platform::start_typing(value, caret, field.secret, field.longest);
        typing = Some(Typing { name: field.name, caret, drawn: true });
        r.scroll_to_me(None);
    }
    let painter = ui.painter().with_clip_rect(rect.expand2(vec2(1.0, 8.0)).intersect(ui.clip_rect()));
    if value.is_empty() {
        let hint = super::cut(ui, field.hint, FONT, DIM, rect.width());
        painter.galley(pos2(rect.min.x, rect.center().y - hint.size().y / 2.0), hint, DIM);
    } else {
        painter.galley(text_at, galley, TEXT);
    }
    if typing.is_some() {
        // On for half a second, off for as long.
        let time = ui.input(|i| i.time);
        if time.fract() < 0.5 {
            let line = Rect::from_center_size(pos2(rect.min.x + caret_x - shift, rect.center().y), vec2(2.0, 20.0));
            painter.rect_filled(line, 1.0, crate::app::accent());
        }
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        app.typing = typing;
    }
    if said.entered {
        close(app);
    }
    said
}

/// The keyboard is no longer wanted.
pub fn close(app: &mut MobileApp) {
    if app.typing.take().is_some() {
        crate::platform::stop_typing();
    }
}

/// At the end of a frame: the page of the field was left.
pub fn left(app: &mut MobileApp) {
    match &mut app.typing {
        Some(typing) if typing.drawn => typing.drawn = false,
        Some(_) => close(app),
        None => {}
    }
}
