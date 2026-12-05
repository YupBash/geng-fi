//! Artist page: header, top songs, albums / singles / videos / related artists.

use crate::i18n::tr;
use crate::nav::Route;
use crate::net::{Msg, Net};
use crate::state::Loadable;
use crate::theme::{self, Icon, palette};
use crate::views::{Cx, Intent, PlayContext};
use crate::widgets::card::{self, CardData};
use crate::widgets::tracks::{TrackListOpts, track_list};
use crate::widgets::{art, buttons, common};
use egui::{RichText, Sense, Ui};
use gengfi_model::{Artist, ArtistId, Command};

/// Artist page state.
#[derive(Debug, Default)]
pub struct ArtistPage {
    pub id: Option<ArtistId>,
    pub data: Loadable<Artist>,
    pub selected: Option<usize>,
    show_bio: bool,
}

impl ArtistPage {
    pub fn open(&mut self, id: &ArtistId, net: &Net) {
        if self.id.as_ref() == Some(id) && !self.data.needs_load() {
            return;
        }
        self.id = Some(id.clone());
        self.reload(net);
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
                if common::error_state(ui, e) {
                    cx.emit(Intent::Reload);
                }
                return;
            }
            Loadable::Ready(a) => a,
        };
        let s = &artist.summary;
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            art::square(ui, cx.art, &s.thumbnails, 200.0, 100, &s.name, Sense::hover());
            ui.add_space(24.0);
            ui.vertical(|ui| {
                ui.add_space(40.0);
                common::caption(ui, tr("Artist"));
                ui.add(egui::Label::new(RichText::new(&s.name).font(theme::display(theme::size::PAGE_TITLE))).wrap());
                if let Some(sub) = s.subtitle.as_deref().filter(|x| !x.is_empty()) {
                    ui.label(RichText::new(sub).color(palette::text_dim()));
                }
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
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
                });
            });
        });
        ui.add_space(theme::GAP);

        if !artist.top_songs.is_empty() {
            ui.horizontal(|ui| {
                common::section_title(ui, tr("Top songs"));
                if let Some(all) = &artist.songs_playlist_id {
                    ui.add_space(12.0);
                    if buttons::text_link(
                        ui,
                        tr("Show all"),
                        theme::regular(theme::size::SECONDARY),
                        palette::text_dim(),
                    )
                    .clicked()
                    {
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
