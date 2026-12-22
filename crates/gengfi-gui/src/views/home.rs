//! Home: personalised shelves as horizontal card rows.

use crate::i18n::tr;
use crate::net::{Msg, Net};
use crate::state::Loadable;
use crate::theme::Icon;
use crate::views::{Cx, Intent};
use crate::widgets::card::{self, CardData};
use crate::widgets::common;
use egui::Ui;
use gengfi_model::Shelf;

/// Home page state.
#[derive(Debug, Default)]
pub struct HomePage {
    pub shelves: Loadable<Vec<Shelf>>,
}

impl HomePage {
    /// (Re)loads the shelves.
    pub fn load(&mut self, net: &Net) {
        self.shelves = Loadable::Loading;
        net.fetch(|c| Msg::Home(c.home()));
    }

    /// Loads once.
    pub fn ensure(&mut self, net: &Net) {
        if matches!(self.shelves, Loadable::Idle) {
            self.load(net);
        }
    }

    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        common::page_title(ui, tr("Home"), Some(tr("Fresh picks from YouTube Music")));
        match &self.shelves {
            Loadable::Idle | Loadable::Loading => common::loading(ui, tr("Loading your home page…")),
            Loadable::Failed(e) => {
                if common::error_state(ui, cx, e) {
                    cx.emit(Intent::Reload);
                }
            }
            Loadable::Ready(shelves) if shelves.is_empty() => {
                if common::empty_state_action(
                    ui,
                    Icon::Home,
                    tr("Nothing here yet"),
                    tr("Sign in to get personalised shelves, or search for something to play."),
                    tr("Open settings"),
                ) {
                    cx.navigate(crate::nav::Route::Settings);
                }
            }
            Loadable::Ready(shelves) => {
                for (i, shelf) in shelves.iter().enumerate() {
                    if shelf.items.is_empty() {
                        continue;
                    }
                    common::section_title(ui, &shelf.title);
                    if let Some(sub) = shelf.subtitle.as_deref().filter(|s| !s.is_empty()) {
                        ui.label(egui::RichText::new(sub).color(crate::theme::palette::text_dim()));
                        ui.add_space(4.0);
                    }
                    card::shelf(ui, cx, ("home", i), shelf.items.iter().map(CardData::from_item));
                }
            }
        }
    }
}
