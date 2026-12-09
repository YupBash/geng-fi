//! Your library: playlists, albums, artists and what you listened to, sorted
//! as you like.

use super::{PAD, chip, dim, glow, header, loading, row, section};
use crate::app::{DIM, DetailKey, LibSort, LibTab, Loadable, MobileApp, Screen, TEXT, accent};
use crate::i18n::tr;
use crate::icons::{self, Icon};
use egui::{Color32, Rect, Sense, Ui, pos2, vec2};

/// Sorts `items` by their title as asked ("Recent" keeps YouTube Music's order).
fn sorted<'a, T>(items: &'a [T], sort: LibSort, title: impl Fn(&T) -> &str) -> Vec<&'a T> {
    let mut v: Vec<&T> = items.iter().collect();
    match sort {
        LibSort::Recent => {}
        LibSort::Az => v.sort_by_cached_key(|x| title(x).to_lowercase()),
        LibSort::Za => {
            v.sort_by_cached_key(|x| title(x).to_lowercase());
            v.reverse();
        }
    }
    v
}

pub fn show(ui: &mut Ui, app: &mut MobileApp) {
    glow(ui, accent(), 200.0);
    header(ui, app, tr("Library"), false);
    if !app.signed_in() {
        dim(ui, tr("Sign in to YouTube Music to see your playlists and liked songs."));
        ui.add_space(6.0);
        if super::pages::big_button(ui, tr("Sign in")).clicked() {
            app.sign_in();
        }
        return;
    }
    // Which list, and in what order.
    ui.horizontal(|ui| {
        ui.add_space(PAD);
        ui.spacing_mut().item_spacing.x = 8.0;
        for (tab, label) in [
            (LibTab::Playlists, tr("Playlists")),
            (LibTab::Albums, tr("Albums")),
            (LibTab::Artists, tr("Artists")),
            (LibTab::History, tr("History")),
        ] {
            if chip(ui, label, app.lib_tab == tab).clicked() && app.lib_tab != tab {
                app.lib_tab = tab;
                app.load_library(false);
            }
        }
    });
    if app.lib_tab != LibTab::History {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add_space(PAD - 4.0);
            let label = match app.lib_sort {
                LibSort::Recent => tr("Recently added"),
                LibSort::Az => tr("A to Z"),
                LibSort::Za => tr("Z to A"),
            };
            let (rect, r) = ui.allocate_exact_size(vec2(220.0, 36.0), Sense::click());
            icons::paint(
                ui.painter(),
                Rect::from_center_size(pos2(rect.min.x + 16.0, rect.center().y), vec2(18.0, 18.0)),
                Icon::Sort,
                TEXT,
            );
            ui.painter().text(
                pos2(rect.min.x + 34.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                label,
                egui::FontId::proportional(14.5),
                if r.is_pointer_button_down_on() { DIM } else { TEXT },
            );
            if r.clicked() {
                app.lib_sort = match app.lib_sort {
                    LibSort::Recent => LibSort::Az,
                    LibSort::Az => LibSort::Za,
                    LibSort::Za => LibSort::Recent,
                };
            }
        });
    }
    ui.add_space(4.0);
    let sort = app.lib_sort;
    match app.lib_tab {
        LibTab::Playlists => {
            liked_row(ui, app);
            match app.playlists.clone() {
                Loadable::Ready(list) if list.is_empty() => dim(ui, tr("No playlists yet")),
                Loadable::Ready(list) => {
                    for p in sorted(&list, sort, |p| &p.title) {
                        let sub = p.subtitle.clone().or_else(|| p.author.clone()).unwrap_or_default();
                        if row(ui, app, &p.thumbnails, &p.title, &sub, false, false).clicked() {
                            app.go(Screen::Detail(DetailKey::Playlist(p.id.clone())));
                        }
                    }
                }
                other => status(ui, app, other.is_failed()),
            }
        }
        LibTab::Albums => match app.albums.clone() {
            Loadable::Ready(list) if list.is_empty() => dim(ui, tr("No albums yet")),
            Loadable::Ready(list) => {
                for a in sorted(&list, sort, |a| &a.title) {
                    let sub = a.artists.iter().map(|x| x.name.as_str()).collect::<Vec<_>>().join(", ");
                    if row(ui, app, &a.thumbnails, &a.title, &sub, false, false).clicked() {
                        app.go(Screen::Detail(DetailKey::Album(a.id.clone())));
                    }
                }
            }
            other => status(ui, app, other.is_failed()),
        },
        LibTab::Artists => match app.artists.clone() {
            Loadable::Ready(list) if list.is_empty() => dim(ui, tr("No artists yet")),
            Loadable::Ready(list) => {
                for a in sorted(&list, sort, |a| &a.name) {
                    let sub = a.subtitle.clone().unwrap_or_else(|| tr("Artist").to_owned());
                    if row(ui, app, &a.thumbnails, &a.name, &sub, true, false).clicked() {
                        app.go(Screen::Detail(DetailKey::Artist(a.id.clone())));
                    }
                }
            }
            other => status(ui, app, other.is_failed()),
        },
        LibTab::History => match app.history.clone() {
            Loadable::Ready(sections) => {
                for s in sections.iter() {
                    section(ui, &s.title);
                    let tracks = s.tracks.clone();
                    super::tracks(ui, app, &s.tracks, |i| gengfi_model::Command::PlayTracks {
                        tracks: tracks.clone(),
                        start_index: i,
                        origin_title: None,
                    });
                }
            }
            other => status(ui, app, other.is_failed()),
        },
    }
}

/// "Liked songs" first, on a tile in the accent color.
fn liked_row(ui: &mut Ui, app: &mut MobileApp) {
    let w = ui.available_width();
    let (rect, r) = ui.allocate_exact_size(vec2(w, 64.0), Sense::click());
    if r.is_pointer_button_down_on() {
        ui.painter().rect_filled(rect, 0.0, Color32::from_white_alpha(10));
    }
    let art = Rect::from_min_size(pos2(rect.min.x + PAD, rect.min.y + 6.0), vec2(52.0, 52.0));
    super::gradient(ui, art, accent(), super::deepen(accent(), 90.0));
    icons::paint(ui.painter(), art.shrink(15.0), Icon::HeartFilled, TEXT);
    let x = art.max.x + 12.0;
    super::text_line(ui, pos2(x, rect.min.y + 12.0), tr("Liked songs"), 16.0, TEXT, w - x - PAD);
    super::text_line(ui, pos2(x, rect.min.y + 35.0), tr("Your likes on YouTube Music"), 14.0, DIM, w - x - PAD);
    if r.clicked() {
        app.go(Screen::Detail(DetailKey::Liked));
    }
}

fn status(ui: &mut Ui, app: &mut MobileApp, failed: bool) {
    if failed {
        dim(ui, tr("Couldn't load this list."));
        if super::pages::big_button(ui, tr("Try again")).clicked() {
            app.load_library(true);
        }
    } else {
        loading(ui);
    }
}
