//! Artist page: header, top songs, albums / singles / videos / related artists.

use crate::i18n::tr;
use crate::nav::Route;
use crate::net::{Msg, Net};
use crate::places::{Place, PlaceKind};
use crate::recent::Recent;
use crate::state::Loadable;
use crate::theme::{self, Icon, palette, space};
use crate::views::{Cx, Intent, PlayContext};
use crate::widgets::card::{self, CardData};
use crate::widgets::tracks::{TrackListOpts, track_list};
use crate::widgets::{art, buttons, common};
use egui::{RichText, Sense, Ui};
use gengfi_model::{Artist, ArtistId, Command};
use std::time::Instant;

/// Artist page state.
#[derive(Debug, Default)]
pub struct ArtistPage {
    pub id: Option<ArtistId>,
    pub data: Loadable<Artist>,
    pub selected: Option<usize>,
    show_bio: bool,
    left: Recent<ArtistId, LeftArtist>,
}

/// An artist page as it was when left.
#[derive(Debug)]
struct LeftArtist {
    artist: Artist,
    selected: Option<usize>,
    show_bio: bool,
}

impl ArtistPage {
    /// The artist on the page, once loaded.
    pub fn place(&self) -> Option<Place> {
        let s = &self.data.ready()?.summary;
        Place::new(PlaceKind::Artist, s.id.as_str(), &s.name, &s.thumbnails)
    }

    pub fn open(&mut self, id: &ArtistId, net: &Net) {
        if self.id.as_ref() == Some(id) && !self.data.needs_load() {
            return;
        }
        self.leave();
        self.id = Some(id.clone());
        self.reload(net);
    }

    /// Puts the page shown aside, to show it again at once when coming back.
    fn leave(&mut self) {
        let (selected, show_bio) = (self.selected.take(), std::mem::take(&mut self.show_bio));
        if let (Some(id), Loadable::Ready(artist)) = (self.id.take(), std::mem::take(&mut self.data)) {
            let tracks = artist.top_songs.len() + artist.videos.len();
            self.left.keep(id, LeftArtist { artist, selected, show_bio }, tracks, Instant::now());
        }
    }

    /// Shows artist `id` as it was when left. Returns `false` if it has to be
    /// loaded.
    pub fn restore(&mut self, id: &ArtistId) -> bool {
        if self.id.as_ref() == Some(id) {
            return !self.data.needs_load();
        }
        let Some(left) = self.left.take(id, Instant::now()) else { return false };
        self.leave();
        (self.id, self.data) = (Some(id.clone()), Loadable::Ready(left.artist));
        (self.selected, self.show_bio) = (left.selected, left.show_bio);
        true
    }

    pub fn reload(&mut self, net: &Net) {
        let Some(id) = self.id.clone() else { return };
        self.data = Loadable::Loading;
        self.selected = None;
        self.show_bio = false;
        net.fetch(move |c| {
            let result = c.artist(&id);
            Msg::Artist { id, result }
        });
    }

    pub fn apply(&mut self, id: &ArtistId, result: gengfi_model::Result<Artist>) {
        if self.id.as_ref() == Some(id) {
            self.data = Loadable::from_result(result);
        }
    }

    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let artist = match &self.data {
            Loadable::Idle | Loadable::Loading => return common::loading(ui, tr("Loading the artist…")),
            Loadable::Failed(e) => {
                if common::error_state(ui, cx, e) {
                    cx.emit(Intent::Reload);
                }
                return;
            }
            Loadable::Ready(a) => a,
        };
        let s = &artist.summary;
        ui.add_space(space::S);
        let narrow = ui.available_width() < 640.0;
        let (side, size) = if narrow { (112.0, theme::size::PAGE_TITLE) } else { (184.0, theme::size::HERO) };
        ui.horizontal(|ui| {
            art::square(ui, cx.art, &s.thumbnails, side, (side / 2.0) as u8, &s.name, Sense::hover());
            ui.add_space(if narrow { space::S } else { space::L });
            ui.vertical(|ui| {
                ui.add_space(if narrow { 0.0 } else { space::XXL });
                ui.add(egui::Label::new(theme::title(&s.name, size)).wrap());
                if let Some(sub) = s.subtitle.as_deref().filter(|x| !x.is_empty()) {
                    ui.label(RichText::new(sub).color(palette::text_dim()));
                }
                ui.add_space(space::M);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::Vec2::splat(space::S);
                    if buttons::pill_button(ui, Some(Icon::Shuffle), tr("Shuffle"), true).clicked() {
                        cx.command(Command::PlayArtist { artist_id: s.id.clone(), shuffle: true });
                    }
                    if buttons::pill_button(ui, Some(Icon::Play), tr("Play"), false).clicked() {
                        cx.command(Command::PlayArtist { artist_id: s.id.clone(), shuffle: false });
                    }
                    if let Some(radio) = &artist.radio_playlist_id
                        && buttons::pill_button(ui, Some(Icon::Radio), tr("Radio"), false).clicked()
                    {
                        cx.command(Command::PlayPlaylist {
                            playlist_id: radio.clone(),
                            start_index: 0,
                            shuffle: false,
                        });
                    }
                    crate::widgets::places::pin_button(ui, cx, self.place());
                });
            });
        });
        ui.add_space(theme::GAP);

        if !artist.top_songs.is_empty() {
            common::section_title_with(ui, tr("Top songs"), |ui| {
                if let Some(all) = &artist.songs_playlist_id {
                    ui.add_space(12.0);
                    let font = theme::regular(theme::size::SECONDARY);
                    if buttons::text_link(ui, tr("Show all"), font, palette::text_dim()).clicked() {
                        cx.navigate(Route::Playlist(all.clone()));
                    }
                }
            });
            track_list(
                ui,
                cx,
                &artist.top_songs,
                TrackListOpts::new(PlayContext::List(Some(&s.name))),
                &mut self.selected,
            );
        }
        if !artist.albums.is_empty() {
            common::section_title(ui, tr("Albums"));
            card::shelf(ui, cx, "artist-albums", artist.albums.iter().map(CardData::from_album));
        }
        if !artist.singles.is_empty() {
            common::section_title(ui, tr("Singles & EPs"));
            card::shelf(ui, cx, "artist-singles", artist.singles.iter().map(CardData::from_album));
        }
        if !artist.videos.is_empty() {
            common::section_title(ui, tr("Videos"));
            card::shelf(ui, cx, "artist-videos", artist.videos.iter().map(CardData::from_track));
        }
        if !artist.related.is_empty() {
            common::section_title(ui, tr("Fans also like"));
            card::shelf(ui, cx, "artist-related", artist.related.iter().map(CardData::from_artist));
        }
        if let Some(bio) = artist.description.as_deref().filter(|d| !d.trim().is_empty()) {
            common::section_title(ui, tr("About"));
            let text = if self.show_bio { bio.to_owned() } else { crate::format::ellipsize(bio, 420) };
            ui.add(egui::Label::new(RichText::new(text).color(palette::text_dim())).wrap());
            if bio.chars().count() > 420 {
                let label = if self.show_bio { tr("Show less") } else { tr("Read more") };
                if buttons::text_link(ui, label, theme::strong(theme::size::SECONDARY), palette::text_dim()).clicked() {
                    self.show_bio = !self.show_bio;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn going_back_shows_the_artist_as_it_was() {
        let net = Net::new(egui::Context::default());
        let mut page = ArtistPage::default();
        let artist = |bio: &str| Ok(Artist { description: Some(bio.into()), ..Default::default() });
        page.open(&"A".into(), &net);
        page.apply(&"A".into(), artist("first"));
        (page.selected, page.show_bio) = (Some(2), true);
        page.open(&"B".into(), &net);
        assert!(matches!(page.data, Loadable::Loading) && page.selected.is_none() && !page.show_bio);
        page.apply(&"B".into(), artist("second"));
        assert!(page.restore(&"A".into()));
        assert_eq!(page.data.ready().and_then(|a| a.description.as_deref()), Some("first"));
        assert_eq!((page.selected, page.show_bio), (Some(2), true));
        assert!(page.restore(&"B".into()) && !page.restore(&"C".into()));
    }
}
