//! Home: personalised shelves as horizontal card rows.

use crate::i18n::tr;
use crate::net::{Msg, Net};
use crate::state::Loadable;
use crate::theme::{self, Icon};
use crate::views::{Cx, Intent};
use crate::widgets::card::{self, CardData};
use crate::widgets::{buttons, common};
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
        let hello = crate::places::greeting(crate::places::local_hour(cx.now_ms));
        // One's own music first, there at once whatever YouTube Music does.
        common::page_title(ui, hello, None);
        if !cx.prefs.recent_places.is_empty() {
            ui.scope(|ui| crate::widgets::places::tiles(ui, cx));
        }
        own_playlists(ui, cx);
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
                    if let Some(sub) = shelf.subtitle.as_deref().filter(|s| !is_shouted(s)) {
                        let sub = egui::RichText::new(sub).font(theme::regular(theme::size::SECONDARY));
                        ui.label(sub.color(theme::palette::text_dim()));
                        ui.add_space(theme::space::S);
                    }
                    card::shelf(ui, cx, ("home", i), shelf.items.iter().map(CardData::from_item));
                }
            }
        }
    }
}

/// Playlists shown on Home before "Show all".
const OWN_PLAYLISTS: usize = 12;

/// The account's playlists, when they are known.
fn own_playlists(ui: &mut Ui, cx: &mut Cx<'_>) {
    let (prefs, playlists) = (cx.prefs, cx.my_playlists);
    let Loadable::Ready(all) = playlists else { return };
    let shown = |p: &&gengfi_model::PlaylistSummary| !prefs.hidden_playlists.iter().any(|h| h == p.id.as_str());
    let mine: Vec<_> = all
        .iter()
        .filter(shown)
        .take(OWN_PLAYLISTS)
        .map(|p| (p, prefs.playlist_images.get(p.id.as_str()).map(|c| super::playlist_edit::local_thumbnails(c))))
        .collect();
    if mine.is_empty() {
        return;
    }
    let mut all_of_them = false;
    common::section_title_with(ui, tr("Your playlists"), |ui| {
        ui.add_space(theme::space::S);
        let font = theme::regular(theme::size::SECONDARY);
        all_of_them = buttons::text_link(ui, tr("Show all"), font, theme::palette::text_dim()).clicked();
    });
    let cards = mine.iter().map(|(p, cover)| CardData {
        thumbnails: cover.as_deref().unwrap_or(&p.thumbnails),
        ..CardData::from_playlist(p)
    });
    card::shelf(ui, cx, "own-playlists", cards);
    if all_of_them {
        cx.navigate(crate::nav::Route::LibraryPlaylists);
    }
}

/// YouTube Music writes some straplines in capitals ("START RADIO FROM A
/// SONG"): they shout and say little next to the title.
fn is_shouted(text: &str) -> bool {
    !text.chars().any(char::is_lowercase) && !text.chars().any(|c| c.is_alphabetic() && !c.is_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn straplines_in_capitals_are_left_out() {
        assert!(is_shouted("START RADIO FROM A SONG") && is_shouted("") && is_shouted("ÉCOUTEZ 2 TITRES"));
        assert!(!is_shouted("Because you listened to M83") && !is_shouted("深夜のプレイリスト"));
    }
}
