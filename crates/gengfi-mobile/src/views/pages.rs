//! Home, search, library, a playlist / album / artist, settings.

use super::{PAD, dim, header, loading, open_item, row, section};
use crate::app::{DIM, DetailKey, Loadable, MobileApp, SURFACE, Screen, accent};
use crate::i18n::tr;
use crate::platform;
use egui::{FontId, Rect, RichText, Sense, Ui, pos2, vec2};
use gengfi_model::settings::SoundEffect;
use gengfi_model::{Command, PlaylistId};

pub fn home(ui: &mut Ui, app: &mut MobileApp) {
    header(ui, app, tr("Home"), false);
    update_card(ui, app);
    match app.shelves.clone() {
        Loadable::Idle | Loadable::Loading => loading(ui),
        Loadable::Failed(e) => {
            dim(ui, &e);
            if big_button(ui, tr("Try again")).clicked() {
                app.load_home();
            }
        }
        Loadable::Ready(shelves) => {
            for (s, shelf) in shelves.iter().enumerate() {
                section(ui, &shelf.title);
                // Cards in a row, swiped sideways.
                // The row never takes the finger itself: a vertical swipe on a
                // card scrolls the page, a sideways one moves the row (below).
                let id = ui.make_persistent_id(("shelf-x", s));
                let x: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(0.0);
                let out = egui::ScrollArea::horizontal()
                    .id_salt(("shelf", s))
                    .auto_shrink([false, true])
                    .scroll_source(egui::scroll_area::ScrollSource {
                        drag: egui::scroll_area::DragScroll::Never,
                        ..Default::default()
                    })
                    .horizontal_scroll_offset(x)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.add_space(PAD - 10.0);
                            for item in &shelf.items {
                                let round = matches!(item, gengfi_model::MediaItem::Artist(_));
                                let (rect, r) = ui.allocate_exact_size(vec2(148.0, 200.0), Sense::click());
                                let art = Rect::from_min_size(rect.min, vec2(148.0, 148.0));
                                app.art.paint(ui, &app.net, art, item.thumbnails(), if round { 74.0 } else { 10.0 });
                                super::text_line(
                                    ui,
                                    pos2(rect.min.x, art.max.y + 8.0),
                                    item.title(),
                                    14.0,
                                    crate::app::TEXT,
                                    148.0,
                                );
                                super::text_line(
                                    ui,
                                    pos2(rect.min.x, art.max.y + 28.0),
                                    &super::item_subtitle(item),
                                    12.5,
                                    DIM,
                                    148.0,
                                );
                                if r.clicked() {
                                    open_item(app, item);
                                }
                            }
                            ui.add_space(PAD);
                        });
                    });
                let area = out.inner_rect;
                let max = (out.content_size.x - area.width()).max(0.0);
                let dx = ui.input(|i| {
                    let p = &i.pointer;
                    match (p.press_origin(), p.interact_pos()) {
                        (Some(from), Some(now)) if p.primary_down() && area.contains(from) => {
                            let moved = now - from;
                            (moved.x.abs() > moved.y.abs() && moved.x.abs() > 10.0).then(|| p.delta().x)
                        }
                        _ => None,
                    }
                });
                let x = match dx {
                    Some(dx) => {
                        ui.ctx().request_repaint();
                        (out.state.clamped_offset().x - dx).clamp(0.0, max)
                    }
                    None => out.state.clamped_offset().x,
                };
                ui.data_mut(|d| d.insert_temp(id, x));
            }
        }
    }
}

pub fn search(ui: &mut Ui, app: &mut MobileApp) {
    header(ui, app, tr("Search"), false);
    // Typed in place with the phone's keyboard; searches as you type.
    ui.horizontal(|ui| {
        ui.add_space(PAD);
        let w = ui.available_width() - PAD;
        let (rect, r) = ui.allocate_exact_size(vec2(w, 50.0), Sense::click());
        ui.painter().rect_filled(rect, 25.0, SURFACE);
        crate::icons::paint(
            ui.painter(),
            Rect::from_center_size(pos2(rect.min.x + 26.0, rect.center().y), vec2(22.0, 22.0)),
            crate::icons::Icon::Search,
            DIM,
        );
        let field = Rect::from_min_max(
            pos2(rect.min.x + 46.0, rect.center().y - 11.0),
            pos2(rect.max.x - 16.0, rect.center().y + 11.0),
        );
        let edit = egui::TextEdit::singleline(&mut app.search_draft)
            .id_salt("search-field")
            .hint_text(RichText::new(tr("Songs, artists, albums…")).color(DIM))
            .font(FontId::proportional(16.0))
            .text_color(crate::app::TEXT)
            .frame(egui::Frame::NONE)
            .desired_width(field.width());
        let out = ui.put(field, edit);
        if r.clicked() {
            out.request_focus();
        }
        if out.changed() {
            app.search_typed = Some(std::time::Instant::now());
        }
        let entered = out.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let paused = app.search_typed.is_some_and(|t| t.elapsed() >= std::time::Duration::from_millis(600));
        let draft = app.search_draft.trim().to_owned();
        if (entered || paused) && !draft.is_empty() && draft != app.search_query {
            app.search_typed = None;
            app.run_search(draft);
        } else if app.search_typed.is_some() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));
        }
        if entered {
            out.surrender_focus();
        }
    });
    ui.add_space(6.0);
    match app.search.clone() {
        Loadable::Idle => dim(ui, tr("Find any song on YouTube Music.")),
        Loadable::Loading => loading(ui),
        Loadable::Failed(e) => dim(ui, &e),
        Loadable::Ready(results) => {
            if let Some(top) = &results.top_result {
                section(ui, tr("Top result"));
                let round = matches!(top, gengfi_model::MediaItem::Artist(_));
                if row(ui, app, top.thumbnails(), top.title(), &super::item_subtitle(top), round, false).clicked() {
                    open_item(app, top);
                }
            }
            for s in &results.sections {
                if s.items.is_empty() {
                    continue;
                }
                section(ui, &s.title);
                for item in s.items.iter().take(8) {
                    let round = matches!(item, gengfi_model::MediaItem::Artist(_));
                    if row(ui, app, item.thumbnails(), item.title(), &super::item_subtitle(item), round, false)
                        .clicked()
                    {
                        open_item(app, item);
                    }
                }
            }
        }
    }
}

pub fn library(ui: &mut Ui, app: &mut MobileApp) {
    header(ui, app, tr("Library"), false);
    if !app.signed_in() {
        dim(ui, tr("Sign in to YouTube Music to see your playlists and liked songs."));
        ui.add_space(6.0);
        if big_button(ui, tr("Sign in")).clicked() {
            app.sign_in();
        }
        return;
    }
    if row(ui, app, &[], tr("Liked songs"), tr("Your likes on YouTube Music"), false, false).clicked() {
        app.go(Screen::Detail(DetailKey::Liked));
    }
    section(ui, tr("Playlists"));
    match app.playlists.clone() {
        Loadable::Idle | Loadable::Loading => loading(ui),
        Loadable::Failed(e) => {
            dim(ui, &e);
            if big_button(ui, tr("Try again")).clicked() {
                app.load_library();
            }
        }
        Loadable::Ready(list) if list.is_empty() => dim(ui, tr("No playlists yet")),
        Loadable::Ready(list) => {
            for p in &list {
                let sub = p.subtitle.clone().or_else(|| p.author.clone()).unwrap_or_default();
                if row(ui, app, &p.thumbnails, &p.title, &sub, false, false).clicked() {
                    app.go(Screen::Detail(DetailKey::Playlist(p.id.clone())));
                }
            }
        }
    }
}

pub fn detail(ui: &mut Ui, app: &mut MobileApp) {
    let key = app.detail_key.clone();
    header(ui, app, "", true);
    let detail = match app.detail.clone() {
        Loadable::Ready(d) => d,
        Loadable::Failed(e) => return dim(ui, &e),
        _ => return loading(ui),
    };
    // Cover and title.
    ui.vertical_centered(|ui| {
        let side = (ui.available_width() * 0.6).min(260.0);
        let (rect, _) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
        let round = matches!(key, Some(DetailKey::Artist(_)));
        app.art.paint(ui, &app.net, rect, &detail.thumbnails, if round { side / 2.0 } else { 12.0 });
        ui.add_space(6.0);
        ui.label(RichText::new(&detail.title).font(FontId::proportional(22.0)).strong());
        if !detail.subtitle.is_empty() {
            ui.label(RichText::new(&detail.subtitle).color(DIM));
        }
    });
    ui.add_space(8.0);
    // Play and shuffle.
    let play = |shuffle: bool, start: usize| -> Option<Command> {
        match &key {
            Some(DetailKey::Playlist(id)) => {
                Some(Command::PlayPlaylist { playlist_id: id.clone(), start_index: start, shuffle })
            }
            Some(DetailKey::Liked) => {
                Some(Command::PlayPlaylist { playlist_id: PlaylistId::new("LM"), start_index: start, shuffle })
            }
            Some(DetailKey::Album(id)) => {
                Some(Command::PlayAlbum { album_id: id.clone(), start_index: start, shuffle })
            }
            _ => None,
        }
    };
    let tracks = detail.tracks.clone();
    let title = detail.title.clone();
    let list_play = move |i: usize| Command::PlayTracks {
        tracks: tracks.clone(),
        start_index: i,
        origin_title: Some(title.clone()),
    };
    ui.columns(2, |cols| {
        if pill(&mut cols[0], tr("Play"), true).clicked() {
            let c = play(false, 0).unwrap_or_else(|| list_play(0));
            app.command(c);
        }
        if pill(&mut cols[1], tr("Shuffle"), false).clicked() {
            let c = play(true, 0).unwrap_or_else(|| {
                let mut c = list_play(0);
                if let Command::PlayTracks { tracks, .. } = &mut c {
                    shuffle(tracks);
                }
                c
            });
            app.command(c);
        }
    });
    ui.add_space(6.0);
    if matches!(key, Some(DetailKey::Artist(_))) && !detail.tracks.is_empty() {
        section(ui, tr("Top songs"));
    }
    let tracks = detail.tracks.clone();
    super::tracks(ui, app, &tracks, |i| play(false, i).unwrap_or_else(|| list_play(i)));
    if !detail.albums.is_empty() {
        section(ui, tr("Albums"));
        for a in &detail.albums {
            if row(ui, app, &a.thumbnails, &a.title, a.year.as_deref().unwrap_or(""), false, false).clicked() {
                app.go(Screen::Detail(DetailKey::Album(a.id.clone())));
            }
        }
    }
}

pub fn settings(ui: &mut Ui, app: &mut MobileApp) {
    header(ui, app, tr("Settings"), true);
    section(ui, tr("Account"));
    match &app.auth {
        Some(a) if a.signed_in => {
            let name = a.account.as_ref().map(|x| x.name.clone()).unwrap_or_default();
            dim(ui, &format!("{} {name}", tr("Signed in as")));
            if big_button(ui, tr("Sign out")).clicked() {
                app.sign_out();
            }
        }
        _ => {
            dim(ui, tr("Sign in to YouTube Music to see your playlists and liked songs."));
            let label = if app.signing_in { tr("Signing in…") } else { tr("Sign in") };
            if big_button(ui, label).clicked() {
                app.sign_in();
            }
        }
    }
    section(ui, tr("Sound effects"));
    let current = app.state.as_ref().map(|s| s.settings.sound).unwrap_or_default();
    super::padded(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            for e in SoundEffect::ALL {
                let label = match e {
                    SoundEffect::None => tr("None"),
                    SoundEffect::SlowedReverb => tr("Slowed + Reverb"),
                    SoundEffect::Nightcore => tr("Nightcore"),
                    SoundEffect::BassBoost => tr("Bass Boosted"),
                };
                if pill(ui, label, current == e).clicked()
                    && current != e
                    && let Some(s) = app.state.as_ref().map(|s| s.settings.clone())
                {
                    app.command(Command::SetPlaybackSettings {
                        settings: gengfi_model::settings::PlaybackSettings { sound: e, ..s },
                    });
                }
            }
        })
    });
    personalization(ui, app);
    section(ui, tr("About"));
    dim(ui, &format!("Geng-fi {}", env!("CARGO_PKG_VERSION")));
    update_card(ui, app);
    if big_button(ui, tr("Website")).clicked() {
        platform::open_url("https://github.com/YupBash/geng-fi");
    }
}

/// Accent color, background, cover style, companion, text size.
fn personalization(ui: &mut Ui, app: &mut MobileApp) {
    use crate::look::{ACCENTS, Buddy, Cover, SIZES, rgb};
    section(ui, tr("Personalization"));
    let mut look = app.look.clone();
    let label = |ui: &mut Ui, text: &str| {
        ui.add_space(6.0);
        ui.label(RichText::new(text).color(DIM));
        ui.add_space(4.0);
    };
    super::padded(ui, |ui| {
        ui.vertical(|ui| {
            label(ui, tr("Accent color"));
            ui.horizontal_wrapped(|ui| {
                for c in ACCENTS {
                    let (rect, r) = ui.allocate_exact_size(vec2(44.0, 44.0), Sense::click());
                    ui.painter().circle_filled(rect.center(), 18.0, rgb(c));
                    if look.accent == c {
                        ui.painter().circle_stroke(rect.center(), 21.0, egui::Stroke::new(2.5, crate::app::TEXT));
                    }
                    if r.clicked() {
                        look.accent = c;
                    }
                }
            });
            label(ui, tr("Background"));
            ui.horizontal_wrapped(|ui| {
                for (black, text) in [(false, tr("Dark")), (true, tr("Black"))] {
                    if pill(ui, text, look.black == black).clicked() {
                        look.black = black;
                    }
                }
            });
            label(ui, tr("Cover of the playing song"));
            ui.horizontal_wrapped(|ui| {
                for c in Cover::ALL {
                    if pill(ui, c.label(), look.cover == c).clicked() {
                        look.cover = c;
                    }
                }
            });
            label(ui, tr("Seek bar companion"));
            ui.horizontal_wrapped(|ui| {
                for b in Buddy::ALL {
                    if pill(ui, b.label(), look.buddy == b).clicked() {
                        look.buddy = b;
                    }
                }
            });
            label(ui, tr("Text size"));
            ui.horizontal_wrapped(|ui| {
                for s in SIZES {
                    if pill(ui, &format!("{s} %"), look.text_size == s).clicked() {
                        look.text_size = s;
                    }
                }
            });
        });
    });
    if look != app.look {
        let ctx = ui.ctx().clone();
        app.set_look(&ctx, look);
    }
}

/// "A new version is out": one tap downloads it and opens Android's
/// installer. Hidden when up to date.
pub fn update_card(ui: &mut Ui, app: &mut MobileApp) {
    use crate::update::Update;
    let state = app.update.lock().clone();
    let (title, detail, button) = match &state {
        Update::None => return,
        Update::Available(r) => (
            format!("{} {}", tr("New version"), r.version),
            tr("Your settings and sign-in are kept.").to_owned(),
            Some(tr("Update")),
        ),
        Update::Downloading(done, total) => (
            tr("Downloading the update…").to_owned(),
            if *total > 0 { format!("{} %", done * 100 / total) } else { format!("{} Mo", done >> 20) },
            None,
        ),
        Update::Ready(r) => (
            format!("{} {}", tr("New version"), r.version),
            tr("Confirm with Update in the window Android opened.").to_owned(),
            Some(tr("Install")),
        ),
        Update::Failed(e) => (tr("The update failed").to_owned(), e.clone(), Some(tr("Try again"))),
    };
    ui.add_space(4.0);
    let mut clicked = false;
    super::padded(ui, |ui| {
        egui::Frame::new().fill(SURFACE).corner_radius(16.0).inner_margin(16.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).strong().size(17.0));
            ui.label(RichText::new(detail).color(DIM));
            if let Update::Downloading(done, total) = state
                && total > 0
            {
                ui.add(egui::ProgressBar::new(done as f32 / total as f32).fill(accent()));
            }
            if let Some(button) = button {
                ui.add_space(4.0);
                clicked = pill(ui, button, true).clicked();
            }
        });
    });
    if clicked {
        if let Update::Failed(_) = state {
            *app.update.lock() = Update::None;
            crate::update::check(app.update.clone(), ui.ctx().clone());
        } else {
            let ctx = ui.ctx().clone();
            app.start_update(&ctx);
        }
    }
}

/// A wide rounded button.
pub fn big_button(ui: &mut Ui, label: &str) -> egui::Response {
    let mut r = None;
    ui.horizontal(|ui| {
        ui.add_space(PAD);
        let w = ui.available_width() - PAD;
        r = Some(
            ui.add_sized([w, 50.0], egui::Button::new(RichText::new(label).strong()).fill(SURFACE).corner_radius(25.0)),
        );
    });
    r.expect("button")
}

/// A pill: filled with the accent when `on`.
pub fn pill(ui: &mut Ui, label: &str, on: bool) -> egui::Response {
    let text = RichText::new(label).strong().color(if on { egui::Color32::BLACK } else { crate::app::TEXT });
    ui.add(
        egui::Button::new(text).fill(if on { accent() } else { SURFACE }).corner_radius(22.0).min_size(vec2(0.0, 44.0)),
    )
}

/// Fisher–Yates with a clock seed (good enough to mix a list).
fn shuffle<T>(v: &mut [T]) {
    let mut seed =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64) | 1;
    for i in (1..v.len()).rev() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        v.swap(i, (seed % (i as u64 + 1)) as usize);
    }
}
