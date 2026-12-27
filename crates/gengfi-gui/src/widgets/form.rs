//! Lines of settings: what it is and one sentence on what it does at the
//! left, its control at the right, a hairline between two lines. The same
//! lines can be searched: those that don't match are left out, with the title
//! of the sections that have none left.

use crate::theme::{self, palette, space};
use crate::widgets::{buttons, common};
use egui::{Align, Color32, Galley, Layout, Rect, Sense, Ui, UiBuilder, pos2, vec2};
use std::sync::Arc;

/// Room above and below a line.
const PAD: f32 = space::M;
/// Under this width the controls go below their text.
const NARROW: f32 = 480.0;
/// The least room texts keep beside a control.
const MIN_TEXT: f32 = 220.0;

/// The lines being drawn, and the words looked for.
pub struct Form {
    words: Vec<String>,
    /// Title of the section begun, until its first line shows.
    heading: Option<String>,
    /// The title of the section matches: all its lines show.
    whole: bool,
    found: usize,
}

/// `text` in small letters, without accents: "egaliseur" finds "Égaliseur".
fn plain(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .filter(|c| !('\u{300}'..='\u{36F}').contains(c))
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'ç' => 'c',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ñ' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ё' => 'е',
            '’' => '\'',
            c => c,
        })
        .collect()
}

impl Form {
    /// The lines matching every word of `query` (all of them when empty).
    pub fn new(query: &str) -> Self {
        let words = plain(query).split_whitespace().map(str::to_owned).collect();
        Self { words, heading: None, whole: false, found: 0 }
    }

    /// Lines drawn so far.
    pub fn found(&self) -> usize {
        self.found
    }

    fn matches(&self, texts: &[&str]) -> bool {
        let text = plain(&texts.join(" "));
        self.words.iter().all(|w| text.contains(w.as_str()))
    }

    /// The lines of `add` under `title`.
    pub fn section(&mut self, ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui, &mut Self)) {
        self.whole = self.matches(&[title]);
        self.heading = Some(title.to_owned());
        ui.spacing_mut().item_spacing.y = 0.0;
        add(ui, self);
        if self.heading.take().is_none() {
            ui.add_space(space::XXL);
        }
        self.whole = false;
    }

    /// Starts a line about `texts`: `false` when it is not one looked for.
    fn begin(&mut self, ui: &mut Ui, texts: &[&str]) -> bool {
        if !self.whole && !self.matches(texts) {
            return false;
        }
        self.found += 1;
        match self.heading.take() {
            Some(title) => {
                ui.label(theme::title(title, theme::size::SECTION));
                ui.add_space(space::XS);
            }
            None => common::hairline(ui),
        }
        true
    }

    /// An option turned on and off with one click, anywhere on its line.
    /// Returns `true` when clicked.
    pub fn switch(&mut self, ui: &mut Ui, title: &str, help: &str, on: bool) -> bool {
        if !self.begin(ui, &[title, help]) {
            return false;
        }
        let texts = Texts::new(ui, title, help, ui.available_width() - 38.0 - space::XL);
        let (rect, line) = ui.allocate_exact_size(
            vec2(ui.available_width(), texts.height() + 2.0 * PAD),
            // Not a stop for the keyboard: the switch is.
            Sense::CLICK,
        );
        if ui.is_enabled() && line.hovered() {
            let fill = rect.expand2(vec2(space::S, 0.0));
            ui.painter().rect_filled(fill, theme::radius_control(), palette::hover());
        }
        texts.paint(ui, rect);
        let at = Rect::from_center_size(pos2(rect.right() - 19.0, rect.center().y), vec2(38.0, 22.0));
        let mut child = ui.new_child(UiBuilder::new().max_rect(at).id_salt(title));
        let clicked = buttons::switch(&mut child, on, title).clicked() || line.clicked();
        line.on_hover_cursor(egui::CursorIcon::PointingHand);
        clicked
    }

    /// A choice between a few values: the one just picked, if any.
    pub fn choice<T: PartialEq + Copy>(
        &mut self,
        ui: &mut Ui,
        title: &str,
        help: &str,
        options: &[(T, &str)],
        current: Option<T>,
    ) -> Option<T> {
        self.choice_among(ui, title, help, options, current, |_| None)
    }

    /// The same, some values being greyed out: `refused` says why.
    pub fn choice_among<T: PartialEq + Copy>(
        &mut self,
        ui: &mut Ui,
        title: &str,
        help: &str,
        options: &[(T, &str)],
        current: Option<T>,
        refused: impl Fn(T) -> Option<String>,
    ) -> Option<T> {
        let labels = options.iter().map(|(_, label)| *label).collect::<Vec<_>>().join(" ");
        if !self.begin(ui, &[title, help, &labels]) {
            return None;
        }
        let mut picked = None;
        let width = options.iter().map(|(_, label)| buttons::chip_width(ui, label) + space::S).sum::<f32>() - space::S;
        control(ui, title, help, width, Layout::left_to_right(Align::Center), |ui| {
            for (value, label) in options {
                let selected = current == Some(*value);
                let why = refused(*value);
                let chip = ui.add_enabled_ui(why.is_none(), |ui| buttons::chip(ui, label, selected)).inner;
                if chip.on_disabled_hover_text(why.unwrap_or_default()).clicked() && !selected {
                    picked = Some(*value);
                }
            }
        });
        picked
    }

    /// A line with a control of its own, `width` points wide at most. What
    /// `add` draws first is at the right edge.
    pub fn row(&mut self, ui: &mut Ui, title: &str, help: &str, width: f32, add: impl FnOnce(&mut Ui)) {
        if self.begin(ui, &[title, help]) {
            control(ui, title, help, width, Layout::right_to_left(Align::Center), add);
        }
    }

    /// Anything else, `words` being what it is found by.
    pub fn block(&mut self, ui: &mut Ui, words: &[&str], add: impl FnOnce(&mut Ui)) {
        if !self.begin(ui, words) {
            return;
        }
        ui.add_space(PAD);
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing = vec2(space::S, space::S);
            ui.set_width(ui.available_width());
            add(ui);
        });
        ui.add_space(PAD);
    }
}

/// The title of a line and its sentence, wrapped.
struct Texts {
    title: Arc<Galley>,
    help: Option<Arc<Galley>>,
}

impl Texts {
    fn new(ui: &Ui, title: &str, help: &str, width: f32) -> Self {
        let (title_color, help_color) = if ui.is_enabled() {
            (palette::text(), palette::text_dim())
        } else {
            (palette::text_faint(), palette::text_faint())
        };
        let lay = |text: &str, font, color: Color32| ui.painter().layout(text.to_owned(), font, color, width.max(80.0));
        Self {
            title: lay(title, theme::strong(theme::size::LABEL), title_color),
            help: (!help.is_empty()).then(|| lay(help, theme::regular(theme::size::SECONDARY), help_color)),
        }
    }

    fn height(&self) -> f32 {
        let help = self.help.as_ref().map_or(0.0, |h| 2.0 + h.size().y);
        (self.title.size().y + help).max(24.0)
    }

    /// Painted at the left of `line`, centered in its height.
    fn paint(self, ui: &Ui, line: Rect) {
        let all = self.title.size().y + self.help.as_ref().map_or(0.0, |h| 2.0 + h.size().y);
        let at = pos2(line.left(), line.center().y - all / 2.0);
        let below = at + vec2(0.0, self.title.size().y + 2.0);
        ui.painter().galley(at, self.title, Color32::PLACEHOLDER);
        if let Some(help) = self.help {
            ui.painter().galley(below, help, Color32::PLACEHOLDER);
        }
    }
}

/// Draws `add` at the right of its texts, or below when there is no room.
fn control(ui: &mut Ui, title: &str, help: &str, width: f32, layout: Layout, add: impl FnOnce(&mut Ui)) {
    let room = ui.available_width();
    let beside = room >= NARROW && width + space::XL + MIN_TEXT <= room;
    let texts = Texts::new(ui, title, help, if beside { room - width - space::XL } else { room });
    let height = texts.height();
    if beside {
        let (rect, _) =
            ui.allocate_exact_size(vec2(room, height.max(theme::CONTROL_HEIGHT_SMALL) + 2.0 * PAD), Sense::hover());
        texts.paint(ui, rect);
        let at = Rect::from_min_max(pos2(rect.right() - width, rect.top()), rect.max);
        let mut child = ui.new_child(UiBuilder::new().max_rect(at).layout(layout).id_salt(title));
        child.spacing_mut().item_spacing = vec2(space::S, space::S);
        add(&mut child);
    } else {
        ui.add_space(PAD);
        let (rect, _) = ui.allocate_exact_size(vec2(room, height), Sense::hover());
        texts.paint(ui, rect);
        ui.add_space(space::S);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(space::S, space::S);
            add(ui);
        });
        ui.add_space(PAD);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Stage;

    /// The page of an app with two sections.
    fn draw(ui: &mut Ui, query: &str) -> (usize, bool) {
        let mut form = Form::new(query);
        let mut clicked = false;
        form.section(ui, "Playback", |ui, form| {
            clicked |= form.switch(ui, "Gapless", "No silence between songs", true);
            form.switch(ui, "Égaliseur", "Shapes the sound", false);
        });
        form.section(ui, "Appearance", |ui, form| {
            form.choice(ui, "Corners", "", &[(0, "Square"), (1, "Round")], Some(0));
        });
        (form.found(), clicked)
    }

    fn shown(query: &str) -> (usize, Vec<String>) {
        let mut stage = Stage::new(vec2(700.0, 500.0));
        let mut found = 0;
        stage.frame(vec![], &mut |ui, _| found = draw(ui, query).0);
        (found, stage.texts)
    }

    #[test]
    fn a_search_leaves_only_what_matches() {
        assert_eq!(shown("").0, 3);
        let (found, texts) = shown("silence gap");
        assert_eq!(found, 1);
        let has = |t: &str| texts.iter().any(|x| x == t);
        assert!(has("Playback") && has("Gapless") && !has("Appearance") && !has("Corners"), "{texts:?}");
        assert_eq!(shown("egaliseur").0, 1, "without the accent");
        assert_eq!(shown("round").0, 1, "one of its values");
        assert_eq!(shown("playback").0, 2, "a whole section");
        assert_eq!(shown("nothing like it").0, 0);
    }

    #[test]
    fn an_option_is_switched_from_anywhere_on_its_line() {
        let mut stage = Stage::new(vec2(700.0, 500.0));
        stage.frame(vec![], &mut |ui, _| {
            draw(ui, "");
        });
        let at = stage.place("No silence between songs").center();
        let mut clicked = 0;
        stage.click_at(at, &mut |ui, _| clicked += usize::from(draw(ui, "").1));
        assert_eq!(clicked, 1, "once");
    }
}
