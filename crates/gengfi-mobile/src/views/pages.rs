//! Home, search, and a playlist / album / artist.

use super::{PAD, TEXT, deepen, dim, glow, gradient, header, loading, open_item, row, section, text_line};
use crate::app::{DIM, DetailKey, Loadable, MobileApp, RAISED, SURFACE, Screen, accent};
use crate::i18n::tr;
use crate::icons::{self, Icon};
use egui::{Color32, FontId, Rect, RichText, Sense, Ui, pos2, vec2};
use gengfi_model::{Command, MediaItem, PlaylistId, TrackSort};

pub fn home(ui: &mut Ui, app: &mut MobileApp) {
    glow(ui, accent(), 260.0);
    header(ui, app, tr("Home"), false);
    update_card(ui, app);
    let shelves = match app.shelves.clone() {
        Loadable::Idle | Loadable::Loading => return loading(ui),
        Loadable::Failed(e) => {
            dim(ui, &e);
            if big_button(ui, tr("Try again")).clicked() {
                app.load_home();
            }
            return;
        }
        Loadable::Ready(shelves) => shelves,
    };
    // Six songs or playlists to start right away, two per line.
    if let Some(first) = shelves.first() {
        quick_grid(ui, app, &first.items);
    }
    for (s, shelf) in shelves.iter().enumerate().skip(usize::from(shelves.first().is_some_and(|f| f.items.len() >= 4)))
    {
        section(ui, &shelf.title);
        shelf_row(ui, app, s, &shelf.items);
    }
}

/// Up to six tiles: cover on the left, title beside it.
fn quick_grid(ui: &mut Ui, app: &mut MobileApp, items: &[MediaItem]) {
    let items: Vec<&MediaItem> = items.iter().take(6).collect();
    if items.len() < 4 {
        return;
    }
    ui.add_space(4.0);
    let gap = 8.0;
    let w = (ui.available_width() - PAD * 2.0 - gap) / 2.0;
    let h = 56.0;
    let (area, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), (h + gap) * items.len().div_ceil(2) as f32), Sense::hover());
    for (i, item) in items.into_iter().enumerate() {
        let x = area.min.x + PAD + (i % 2) as f32 * (w + gap);
        let y = area.min.y + (i / 2) as f32 * (h + gap);
        let tile = Rect::from_min_size(pos2(x, y), vec2(w, h));
        let r = ui.interact(tile, ui.scope_id().with(("quick", i)), Sense::click());
        let fill = if r.is_pointer_button_down_on() { SURFACE } else { RAISED };
        ui.painter().rect_filled(tile, 8.0, fill);
        let art = Rect::from_min_size(tile.min, vec2(h, h));
        app.art.paint(ui, &app.net, art, item.thumbnails(), 8.0);
        text_line(ui, pos2(art.max.x + 10.0, tile.center().y - 9.0), item.title(), 14.0, TEXT, w - h - 16.0);
        if r.clicked() {
            open_item(app, item);
        }
    }
}

/// Cards in a row, swiped sideways. The row never takes the finger itself:
/// a vertical swipe on a card scrolls the page, a sideways one the row.
fn shelf_row(ui: &mut Ui, app: &mut MobileApp, s: usize, items: &[MediaItem]) {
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
                for item in items {
                    let round = matches!(item, MediaItem::Artist(_));
                    let (rect, r) = ui.allocate_exact_size(vec2(150.0, 204.0), Sense::click());
                    // Off screen (sideways or not): nothing to draw.
                    if !ui.is_rect_visible(rect) {
                        continue;
                    }
                    let press = if r.is_pointer_button_down_on() { 4.0 } else { 0.0 };
                    let art = Rect::from_min_size(rect.min, vec2(150.0, 150.0)).shrink(press);
                    app.art.paint(ui, &app.net, art, item.thumbnails(), if round { 75.0 } else { 10.0 });
                    text_line(ui, pos2(rect.min.x, rect.min.y + 158.0), item.title(), 14.0, TEXT, 150.0);
                    text_line(ui, pos2(rect.min.x, rect.min.y + 178.0), &super::item_subtitle(item), 12.5, DIM, 150.0);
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
            let results = &*results;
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

pub fn detail(ui: &mut Ui, app: &mut MobileApp) {
    let key = app.detail_key.clone();
    let detail = match app.detail.clone() {
        Loadable::Ready(d) => d,
        Loadable::Failed(e) => {
            header(ui, app, "", true);
            return dim(ui, &e);
        }
        _ => {
            header(ui, app, "", true);
            return loading(ui);
        }
    };
    // The cover's color behind the top of the page.
    let tint = app.art.accent(&detail.thumbnails).unwrap_or(accent());
    let top = ui.max_rect();
    gradient(ui, Rect::from_min_size(top.min, vec2(top.width(), 420.0)), deepen(tint, 120.0), Color32::TRANSPARENT);
    header(ui, app, "", true);
    let round = matches!(key, Some(DetailKey::Artist(_)));
    ui.vertical_centered(|ui| {
        let side = (ui.available_width() * 0.62).min(250.0);
        let (rect, _) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
        app.art.paint(ui, &app.net, rect, &detail.thumbnails, if round { side / 2.0 } else { 10.0 });
    });
    ui.add_space(14.0);
    super::padded(ui, |ui| {
        ui.label(RichText::new(&detail.title).font(FontId::proportional(24.0)).strong());
        if !detail.subtitle.is_empty() {
            ui.label(RichText::new(&detail.subtitle).color(DIM));
        }
    });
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
    // A playlist's songs can be shown in another order, then played in it.
    let sortable = matches!(key, Some(DetailKey::Playlist(_) | DetailKey::Liked));
    let order = if sortable { app.track_sort } else { TrackSort::Playlist };
    let mut view = std::mem::take(&mut app.sorted);
    let shown = view.get(order, &detail.tracks);
    let sorted = order != TrackSort::Playlist;
    let play = |shuffle: bool, start: usize| if sorted && !shuffle { None } else { play(shuffle, start) };
    let list_play = |i: usize, shuffled: bool| {
        let mut tracks = shown.to_vec();
        if shuffled {
            shuffle(&mut tracks);
        }
        Command::PlayTracks { tracks, start_index: i, origin_title: Some(detail.title.clone()) }
    };
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add_space(PAD);
        let count = detail.tracks.len();
        if count > 0 {
            ui.label(RichText::new(format!("{count} {}", tr("songs"))).color(DIM).size(14.0));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(PAD);
            let (big, r) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::click());
            let k = if r.is_pointer_button_down_on() { 0.92 } else { 1.0 };
            ui.painter().circle_filled(big.center(), 28.0 * k, accent());
            icons::paint(ui.painter(), big.shrink(17.0), Icon::Play, Color32::from_rgb(0x0E, 0x0E, 0x12));
            if r.clicked() {
                let c = play(false, 0).unwrap_or_else(|| list_play(0, false));
                app.command(c);
            }
            ui.add_space(6.0);
            if super::icon_button(ui, Icon::Shuffle, 48.0, TEXT).clicked() {
                let c = play(true, 0).unwrap_or_else(|| list_play(0, true));
                app.command(c);
            }
        });
    });
    ui.add_space(4.0);
    let offline_id = match &key {
        Some(DetailKey::Playlist(id)) => Some(id.clone()),
        Some(DetailKey::Liked) => Some(PlaylistId::new("LM")),
        _ => None,
    };
    if let Some(id) = offline_id {
        offline_button(ui, app, &id, &detail);
    }
    if sortable && detail.tracks.len() > 1 {
        sort_button(ui, app);
    }
    if matches!(key, Some(DetailKey::Artist(_))) && !detail.tracks.is_empty() {
        section(ui, tr("Top songs"));
    }
    super::tracks(ui, app, shown, |i| play(false, i).unwrap_or_else(|| list_play(i, false)));
    app.sorted = view;
    if !detail.albums.is_empty() {
        section(ui, tr("Albums"));
        for a in &detail.albums {
            if row(ui, app, &a.thumbnails, &a.title, a.year.as_deref().unwrap_or(""), false, false).clicked() {
                app.go(Screen::Detail(DetailKey::Album(a.id.clone())));
            }
        }
    }
}

/// The order of a playlist's songs; a tap goes to the next one.
fn sort_button(ui: &mut Ui, app: &mut MobileApp) {
    ui.horizontal(|ui| {
        ui.add_space(PAD - 4.0);
        let label = match app.track_sort {
            TrackSort::Playlist => tr("Playlist order"),
            TrackSort::Reversed => tr("Reverse order"),
            TrackSort::Title => tr("Title"),
            TrackSort::Artist => tr("Artist"),
            TrackSort::Album => tr("Album"),
            TrackSort::Duration => tr("Duration"),
        };
        let (rect, r) = ui.allocate_exact_size(vec2(240.0, 36.0), Sense::click());
        let lit = app.track_sort != TrackSort::Playlist;
        icons::paint(
            ui.painter(),
            Rect::from_center_size(pos2(rect.min.x + 16.0, rect.center().y), vec2(18.0, 18.0)),
            Icon::Sort,
            if lit { accent() } else { TEXT },
        );
        ui.painter().text(
            pos2(rect.min.x + 34.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            FontId::proportional(14.5),
            if r.is_pointer_button_down_on() {
                DIM
            } else if lit {
                accent()
            } else {
                TEXT
            },
        );
        if r.clicked() {
            app.track_sort = app.track_sort.next();
        }
    });
}

/// "A new version is out": one tap downloads it and opens Android's
/// installer. Hidden when up to date.
/// "Keep offline" on a playlist, and how far its download is.
fn offline_button(ui: &mut Ui, app: &mut MobileApp, id: &PlaylistId, detail: &crate::app::Detail) {
    use crate::offline::{OfflineAction, progress_text};
    let ctx = ui.ctx().clone();
    app.offline.ensure(&app.net, &ctx);
    if app.offline.doc.is_none() {
        return;
    }
    let pinned = app.offline.pinned(id);
    ui.horizontal(|ui| {
        ui.add_space(PAD);
        let label = if pinned { tr("Kept offline") } else { tr("Keep offline") };
        if pill(ui, label, pinned).clicked() && !app.offline.busy {
            let action = if pinned {
                OfflineAction::Unpin(id.clone())
            } else {
                OfflineAction::Pin {
                    id: id.clone(),
                    title: detail.title.clone(),
                    thumbnail: detail.thumbnails.last().map(|t| t.url.clone()),
                }
            };
            app.offline.send(&app.net, action);
        }
    });
    if let Some(p) = app.offline.doc.as_ref().and_then(|d| d.playlist(id)) {
        let text = progress_text(p);
        ui.add_space(2.0);
        dim(ui, &text);
    }
    ui.add_space(4.0);
}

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
