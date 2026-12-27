//! Your library: playlists, albums, artists and what you listened to, sorted
//! as you like.

use super::{PAD, PRESSED, TOUCH, chip, dim, empty, header, loading, row, section};
use crate::app::{DIM, DetailKey, LibSort, LibTab, Loadable, MobileApp, Screen, Sheet, TEXT, accent};
use crate::i18n::tr;
use crate::icons::{self, Icon};
use egui::{Color32, Rect, Sense, Ui, pos2, vec2};

/// Sorts `items` by their title as asked ("Recent" keeps YouTube Music's order).
fn sorted<T>(items: &[T], sort: LibSort, title: impl Fn(&T) -> &str) -> Vec<&T> {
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
    header(ui, app, tr("Library"), false);
    if !app.signed_in() && !matches!(app.lib_tab, LibTab::Local | LibTab::Offline) {
        let why = tr("Sign in to YouTube Music to see your playlists and liked songs.");
        empty(ui, app, tr("Your music, everywhere"), why);
        if super::pages::big_button(ui, tr("Sign in")).clicked() {
            app.sign_in();
        }
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.add_space(PAD);
            if chip(ui, tr("On this phone"), false).clicked() {
                app.lib_tab = LibTab::Local;
                app.load_library(false);
            }
            ui.add_space(8.0);
            if chip(ui, tr("Offline"), false).clicked() {
                app.lib_tab = LibTab::Offline;
            }
        });
        return;
    }
    // Which list, and in what order (on two lines when they don't fit).
    egui::Frame::NONE.inner_margin(egui::Margin::symmetric(PAD as i8, 0)).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = super::CHIPS;
            for (tab, label) in [
                (LibTab::Playlists, tr("Playlists")),
                (LibTab::Albums, tr("Albums")),
                (LibTab::Artists, tr("Artists")),
                (LibTab::History, tr("History")),
                (LibTab::Local, tr("On this phone")),
                (LibTab::Offline, tr("Offline")),
            ] {
                if chip(ui, label, app.lib_tab == tab).clicked() && app.lib_tab != tab {
                    app.lib_tab = tab;
                    app.load_library(false);
                }
            }
        })
    });
    if !matches!(app.lib_tab, LibTab::History | LibTab::Local | LibTab::Offline) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add_space(PAD - 4.0);
            let label = match app.lib_sort {
                LibSort::Recent => tr("Recently added"),
                LibSort::Az => tr("A to Z"),
                LibSort::Za => tr("Z to A"),
            };
            let (rect, r) = ui.allocate_exact_size(vec2(180.0, TOUCH), Sense::click());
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
            if app.lib_tab == LibTab::Playlists {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(PAD);
                    if chip(ui, tr("New playlist"), false).clicked() {
                        app.name_draft.clear();
                        app.open_sheet(Sheet::NamePlaylist(super::playlist_menu::Naming::New(None)));
                    }
                });
            }
        });
    }
    ui.add_space(4.0);
    let sort = app.lib_sort;
    match app.lib_tab {
        LibTab::Playlists => {
            liked_row(ui, app);
            pinned(ui, app);
            match app.playlists.clone() {
                Loadable::Ready(list) if list.is_empty() => empty(
                    ui,
                    app,
                    tr("No playlists yet"),
                    tr("Make one with New playlist, or add a song to one from its menu."),
                ),
                Loadable::Ready(list) => {
                    for p in sorted(&list, sort, |p| &p.title) {
                        if !app.mine.is_pinned(&p.id) {
                            super::playlist_row(ui, app, p);
                        }
                    }
                }
                Loadable::Failed(e) => failed(ui, app, &e),
                _ => loading(ui),
            }
        }
        LibTab::Albums => match app.albums.clone() {
            Loadable::Ready(list) if list.is_empty() => {
                empty(ui, app, tr("No albums yet"), tr("Albums you save on YouTube Music come here."))
            }
            Loadable::Ready(list) => {
                for a in sorted(&list, sort, |a| &a.title) {
                    let sub = a.artists.iter().map(|x| x.name.as_str()).collect::<Vec<_>>().join(", ");
                    if row(ui, app, &a.thumbnails, &a.title, &sub, false, false).clicked() {
                        app.go(Screen::Detail(DetailKey::Album(a.id.clone())));
                    }
                }
            }
            Loadable::Failed(e) => failed(ui, app, &e),
            _ => loading(ui),
        },
        LibTab::Artists => match app.artists.clone() {
            Loadable::Ready(list) if list.is_empty() => {
                empty(ui, app, tr("No artists yet"), tr("Artists you follow on YouTube Music come here."))
            }
            Loadable::Ready(list) => {
                for a in sorted(&list, sort, |a| &a.name) {
                    let sub = a.subtitle.clone().unwrap_or_else(|| tr("Artist").to_owned());
                    if row(ui, app, &a.thumbnails, &a.name, &sub, true, false).clicked() {
                        app.go(Screen::Detail(DetailKey::Artist(a.id.clone())));
                    }
                }
            }
            Loadable::Failed(e) => failed(ui, app, &e),
            _ => loading(ui),
        },
        LibTab::History => match app.history.clone() {
            Loadable::Ready(sections) if sections.is_empty() => empty(ui, app, tr("Nothing played yet"), ""),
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
            Loadable::Failed(e) => failed(ui, app, &e),
            _ => loading(ui),
        },
        LibTab::Local => local(ui, app),
        LibTab::Offline => offline(ui, app),
    }
}

/// The music files on the phone: asks for access first, then lists them.
fn local(ui: &mut Ui, app: &mut MobileApp) {
    if !crate::platform::has_music_access() {
        ui.add_space(8.0);
        dim(
            ui,
            tr(
                "Play the music files on your phone (MP3, FLAC, M4A, OGG, Opus, WAV), with lyrics. Geng-fi needs your permission to read them.",
            ),
        );
        ui.add_space(6.0);
        if super::pages::big_button(ui, tr("Allow access to my music")).clicked() {
            crate::platform::ask_music_access();
        }
        // Answered in Android's window: looked at again in a moment.
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(700));
        return;
    }
    app.load_local(false);
    let ctx = ui.ctx().clone();
    app.follow_local_scan(&ctx);
    let scanning = app.local_status.as_ref().is_some_and(|s| s.scanning);
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add_space(PAD);
        let label = if scanning { tr("Looking for music files…") } else { tr("Scan again") };
        if chip(ui, label, false).clicked() && !scanning {
            app.rescan_local();
        }
    });
    ui.add_space(4.0);
    match app.local.clone() {
        Loadable::Ready(list) if list.is_empty() => {
            if !scanning {
                empty(ui, app, tr("No music files"), tr("No music files in the Music and Download folders."));
            }
        }
        Loadable::Ready(list) => {
            let tracks: Vec<gengfi_model::Track> = list.to_vec();
            super::tracks(ui, app, &list, |i| gengfi_model::Command::PlayTracks {
                tracks: tracks.clone(),
                start_index: i,
                origin_title: Some(tr("On this phone").to_owned()),
            });
        }
        Loadable::Failed(e) => failed(ui, app, &e),
        _ => loading(ui),
    }
}

/// Playlists kept offline: their progress, and play / remove.
fn offline(ui: &mut Ui, app: &mut MobileApp) {
    use crate::offline::{OfflineAction, progress_text, size_text};
    let ctx = ui.ctx().clone();
    app.offline.ensure(&app.net, &ctx);
    ui.add_space(6.0);
    let Some(doc) = app.offline.doc.clone() else {
        match app.offline.unavailable.clone() {
            Some(e) => dim(ui, &e),
            None => super::loading(ui),
        }
        return;
    };
    if doc.playlists.is_empty() {
        empty(
            ui,
            app,
            tr("Nothing kept offline"),
            tr(
                "Open a playlist and press Keep offline: its songs are downloaded in the background, then play even without network.",
            ),
        );
        return;
    }
    let busy = app.offline.busy;
    for p in &doc.playlists {
        let thumbs: Vec<gengfi_model::Thumbnail> =
            p.thumbnail.iter().map(|url| gengfi_model::Thumbnail { url: url.clone(), width: 0, height: 0 }).collect();
        let title = if p.title.is_empty() { p.id.as_str() } else { p.title.as_str() };
        if super::row(ui, app, &thumbs, title, &progress_text(p), false, false).clicked() && !busy {
            if p.downloaded > 0 {
                app.offline.send(&app.net, OfflineAction::Play(p.id.clone()));
            } else {
                app.toast(tr("Nothing downloaded yet"));
            }
        }
    }
    ui.add_space(8.0);
    let mut line = tr("{total_bytes} used of {max_bytes}")
        .replace("{total_bytes}", &size_text(doc.total_bytes))
        .replace("{max_bytes}", &size_text(doc.max_bytes));
    if let Some(current) = &doc.current {
        line.push_str(&format!(" · {current}"));
    } else if doc.pending > 0 {
        line.push_str(&tr(" · {pending} songs waiting").replace("{pending}", &doc.pending.to_string()));
    }
    dim(ui, &line);
    if let Some(e) = &doc.error {
        dim(ui, crate::offline::error_text(e));
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add_space(PAD);
        if chip(ui, tr("Check for new songs"), false).clicked() && !busy {
            app.offline.send(&app.net, OfflineAction::Sync);
        }
    });
}

/// The pinned playlists, before the others.
fn pinned(ui: &mut Ui, app: &mut MobileApp) {
    let pins = app.mine.pinned().to_vec();
    if pins.is_empty() {
        return;
    }
    section(ui, tr("Pinned"));
    for p in &pins {
        super::playlist_row(ui, app, p);
    }
    section(ui, tr("Playlists"));
}

/// "Liked songs" first, on a tile in the accent color.
fn liked_row(ui: &mut Ui, app: &mut MobileApp) {
    let (rect, r) = super::whole_line(ui, 64.0);
    let w = rect.width();
    if r.is_pointer_button_down_on() {
        ui.painter().rect_filled(rect, 0.0, PRESSED);
    }
    let art = Rect::from_min_size(pos2(rect.min.x + PAD, rect.min.y + 6.0), vec2(52.0, 52.0));
    ui.painter().rect_filled(art, super::SMALL, accent());
    icons::paint(ui.painter(), art.shrink(15.0), Icon::HeartFilled, super::INK);
    let x = art.max.x + 12.0;
    super::text_line(ui, pos2(x, rect.min.y + 12.0), tr("Liked songs"), 16.0, TEXT, w - x - PAD);
    super::text_line(ui, pos2(x, rect.min.y + 35.0), tr("Your likes on YouTube Music"), 14.0, DIM, w - x - PAD);
    if r.clicked() {
        app.go(Screen::Detail(DetailKey::Liked));
    }
}

/// Why the list isn't there, and "Try again".
fn failed(ui: &mut Ui, app: &mut MobileApp, error: &gengfi_model::GengfiError) {
    if super::failure(ui, error) {
        app.load_library(true);
    }
}
