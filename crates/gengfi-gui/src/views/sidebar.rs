//! Left navigation sidebar: the logo, the pages to listen from, one's pins and
//! playlists, then the pages about the app and the account at the bottom.
//! Icons and covers only when compact.

use crate::i18n::tr;
use crate::n_;
use crate::nav::Route;
use crate::places::{Place, PlaceKind};
use crate::state::Loadable;
use crate::theme::{self, Icon, palette, space};
use crate::views::{Cx, Intent};
use crate::widgets::places::pin_row;
use crate::widgets::{buttons, common};
use egui::{Align2, CursorIcon, Rect, Sense, Stroke, Ui, pos2, vec2};

/// Sidebar width in points.
pub const WIDTH: f32 = 232.0;
/// Width of the icons-only sidebar.
pub const COMPACT_WIDTH: f32 = 64.0;
/// Below this window width the sidebar collapses to icons.
pub const AUTO_COMPACT_BELOW: f32 = 900.0;
/// Height of the rows where there is room: they breathe.
const ITEM_HEIGHT: f32 = 38.0;
/// Their least height, in a short window.
const SHORT_ITEM_HEIGHT: f32 = 24.0;
/// Room taken by the label of the library and the margins around it.
const GROUPS: f32 = 60.0;
/// The same for a first pin or playlist under them.
const FIRST_PLACE: f32 = 80.0;
/// The rows aren't made smaller than this only to show it.
const AIRY: f32 = 30.0;
/// Height of the pins and playlists, which have a cover.
const PLACE_HEIGHT: f32 = 40.0;
/// Centre of the icons and covers, from the left edge of a row.
pub const ICON_X: f32 = 22.0;
/// Start of the labels.
pub const LABEL_X: f32 = 48.0;

/// One page of the list.
type Item = (Icon, &'static str, Route);

/// What to listen to, always at the top.
const LISTEN: [Item; 5] = [
    (Icon::Home, n_!("Home"), Route::Home),
    (Icon::Search, n_!("Search"), Route::Search),
    (Icon::Music, n_!("Now playing"), Route::NowPlaying),
    (Icon::Queue, n_!("Queue"), Route::Queue),
    (Icon::Radio, n_!("Listen together"), Route::Together),
];

/// One's own music.
const MINE: [Item; 7] = [
    (Icon::Playlist, n_!("Playlists"), Route::LibraryPlaylists),
    (Icon::Heart, n_!("Liked songs"), Route::LikedSongs),
    (Icon::Album, n_!("Albums"), Route::LibraryAlbums),
    (Icon::Artist, n_!("Artists"), Route::LibraryArtists),
    (Icon::History, n_!("History"), Route::History),
    (Icon::Music, n_!("Local files"), Route::LocalFiles),
    (Icon::Stats, n_!("Stats"), Route::Stats),
];

/// The app itself, always at the bottom.
const APP: [Item; 3] = [
    (Icon::Extensions, n_!("Extensions"), Route::Extensions),
    (Icon::Diagnostics, n_!("Diagnostics"), Route::Diagnostics),
    (Icon::Settings, n_!("Settings"), Route::Settings),
];

/// Height of the account line, with its hairline and margins.
const ACCOUNT_HEIGHT: f32 = 60.0;

/// `true` when the sidebar shows icons only.
pub fn is_compact(window_width: f32, user_compact: bool) -> bool {
    user_compact || window_width < AUTO_COMPACT_BELOW
}

/// How long the sidebar takes to fold or unfold.
const FOLD_SECS: f32 = 0.18;

/// The sidebar's width this frame, gliding to the full or compact width, and
/// whether to draw it folded (icons only) at that width.
pub fn animated_width(ctx: &egui::Context, compact: bool) -> (f32, bool) {
    let t = ctx.animate_bool_with_time_and_easing(
        egui::Id::unique("sidebar-fold"),
        compact,
        crate::custom::anim(FOLD_SECS),
        egui::emath::easing::cubic_in_out,
    );
    folded_at(t)
}

/// Width and folded look at `t` (0 = full, 1 = compact): labels show once
/// there is room for them.
fn folded_at(t: f32) -> (f32, bool) {
    let w = WIDTH + (COMPACT_WIDTH - WIDTH) * t;
    (w, w < (WIDTH + COMPACT_WIDTH) / 2.0 + 30.0)
}

/// Fill of a row: the open page, or the one under the pointer.
pub fn row_fill(ui: &Ui, response: &egui::Response, rect: Rect, open: bool) {
    let p = palette::current();
    let fill = match (open, response.is_pointer_button_down_on(), response.hovered()) {
        (true, ..) | (_, true, _) => p.active,
        (_, _, true) => p.hover,
        _ => egui::Color32::TRANSPARENT,
    };
    ui.painter().rect_filled(rect, theme::radius_control(), fill);
    buttons::focus_ring(ui, response, rect, theme::radius_control());
}

fn item(ui: &mut Ui, cx: &mut Cx<'_>, item: &Item, current: &Route, compact: bool, height: f32) {
    let (icon, label, route) = (item.0, tr(item.1), &item.2);
    let selected = route == current;
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    if ui.is_rect_visible(rect) {
        row_fill(ui, &response, rect, selected);
        let fg = if selected || response.hovered() { palette::text() } else { palette::text_dim() };
        let icon_color = if selected { palette::accent() } else { fg };
        let icon_center = if compact { rect.center() } else { pos2(rect.left() + ICON_X, rect.center().y) };
        common::paint_icon(ui, icon_center, icon, 16.0, icon_color);
        if *route == Route::Together && cx.room_unread && !selected {
            let at = if compact { icon_center + vec2(10.0, -8.0) } else { pos2(rect.right() - 14.0, rect.center().y) };
            ui.painter().circle_filled(at, 4.0, palette::accent());
        }
        if !compact {
            let font = if selected { theme::strong(theme::size::LABEL) } else { theme::regular(theme::size::LABEL) };
            let x = rect.left() + LABEL_X;
            common::paint_elided(ui, pos2(x, rect.center().y), label, font, fg, rect.right() - x - space::S);
        }
    }
    buttons::speak_toggle(&response, egui::Role::Tab, selected, label);
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    let response = if compact { response.on_hover_text(label) } else { response };
    if response.clicked() {
        cx.navigate(route.clone());
    }
}

/// Room between two groups: their label, or a hairline when compact.
fn group(ui: &mut Ui, label: Option<&str>, compact: bool) {
    ui.add_space(space::L);
    if compact {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
        let x = rect.shrink2(vec2(space::M, 0.0)).x_range();
        ui.painter().hline(x, rect.center().y, Stroke::new(1.0, palette::hairline()));
        ui.add_space(space::S);
    } else if let Some(text) = label {
        ui.horizontal(|ui| {
            ui.add_space(space::M);
            common::caption(ui, text);
        });
        ui.add_space(space::S);
    }
}

/// The pins, then the other playlists of the account. Rows out of sight only
/// take their room.
fn own_places(ui: &mut Ui, cx: &mut Cx<'_>, current: &Route, compact: bool) {
    let row = |ui: &mut Ui, cx: &mut Cx<'_>, n: usize, place: &dyn Fn() -> Option<Place>| {
        let rect = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), PLACE_HEIGHT));
        match ui.is_rect_visible(rect).then(place).flatten() {
            Some(place) => pin_row(ui, cx, &place, n, *current == place.route(), compact, PLACE_HEIGHT),
            None => {
                ui.allocate_space(rect.size());
            }
        }
    };
    // `prefs` and the playlists outlive `cx`: readable while it draws them.
    let (prefs, playlists) = (cx.prefs, cx.my_playlists);
    if !prefs.pinned.is_empty() {
        group(ui, Some(tr("Pinned")), compact);
        for (n, place) in prefs.pinned.iter().enumerate() {
            row(ui, cx, n, &|| Some(place.clone()));
        }
    }
    let others = playlists.ready().into_iter().flatten().filter(|p| {
        let id = p.id.as_str();
        // Liked songs have their own row.
        id != "LM"
            && !prefs.hidden_playlists.iter().any(|h| h == id)
            && !prefs.pinned.iter().any(|pin| pin.is(PlaceKind::Playlist, id))
    });
    let mut others = others.peekable();
    if others.peek().is_some() {
        group(ui, Some(tr("Playlists")), compact);
        for p in others {
            row(ui, cx, usize::MAX, &|| Place::new(PlaceKind::Playlist, p.id.as_str(), &p.title, &p.thumbnails));
        }
    }
}

/// Draws the sidebar. `account` is the signed-in account name, if any;
/// `auto_compact` is set when the window is too narrow for labels.
pub fn show(
    ui: &mut Ui,
    cx: &mut Cx<'_>,
    current: &Route,
    account: Option<&str>,
    photo: &[gengfi_model::Thumbnail],
    compact: bool,
    auto_compact: bool,
) {
    ui.add_space(space::L);
    // Logo: the ghost mascot (or the custom logo), then the name in Bricolage.
    let header = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover()).0;
    let mark = if compact {
        Rect::from_center_size(header.center(), vec2(30.0, 30.0))
    } else {
        Rect::from_min_size(pos2(header.left() + 7.0, header.top()), vec2(30.0, 30.0))
    };
    // The mascot bobs its head to the beat while a song plays.
    let snap = &cx.player.snapshot;
    let beat = snap
        .tempo
        .filter(|_| cx.prefs.logo_nods && cx.player.is_playing() && cx.visible && !crate::custom::still())
        .map(|t| t.phase_over(snap.position_at(cx.now_ms), crate::widgets::logo::BEATS_PER_LOOP));
    if beat.is_some() {
        ui.ctx().request_repaint_after(crate::widgets::logo::NOD_FRAME);
    }
    crate::widgets::logo::paint_nodding(ui, mark, beat);
    if !compact {
        let name_w = header.right() - 30.0 - (mark.right() + 9.0);
        common::paint_elided(
            ui,
            pos2(mark.right() + 9.0, header.center().y),
            gengfi_model::DISPLAY_NAME,
            theme::display(theme::size::SECTION),
            palette::text(),
            name_w,
        );
        let toggle = Rect::from_center_size(pos2(header.right() - 14.0, header.center().y), vec2(26.0, 26.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(toggle));
        if buttons::icon_button(&mut child, Icon::Menu, 12.0, tr("Collapse the sidebar")).clicked() {
            cx.emit(Intent::SetCompactSidebar(true));
        }
    }
    ui.add_space(if compact { space::XS } else { space::M });
    if compact {
        ui.vertical_centered(|ui| {
            let tip = if auto_compact { tr("Widen the window to show labels") } else { tr("Expand the sidebar") };
            ui.add_enabled_ui(!auto_compact, |ui| {
                if buttons::icon_button(ui, Icon::Menu, 12.0, tip).clicked() {
                    cx.emit(Intent::SetCompactSidebar(false));
                }
            });
        });
        ui.add_space(space::XS);
    }

    // The account's playlists, asked once.
    if account.is_some() && matches!(cx.my_playlists, Loadable::Idle) {
        cx.emit(Intent::LoadMyPlaylists);
    }
    ui.spacing_mut().item_spacing.y = 0.0;
    let places = !cx.prefs.pinned.is_empty() || cx.my_playlists.ready().is_some_and(|p| !p.is_empty());
    let height = item_height(ui.available_height() - 2.0 * space::S - ACCOUNT_HEIGHT, places);
    let app_rows = APP.len() as f32 * height + 2.0 * space::S;
    // A window with no room for both groups scrolls through them as one.
    let one_list = ui.available_height() - app_rows - ACCOUNT_HEIGHT < LISTEN.len() as f32 * height;
    let bottom = ACCOUNT_HEIGHT + if one_list { 0.0 } else { app_rows };
    let room = (ui.available_height() - bottom).max(height);
    let list = egui::ScrollArea::vertical().id_salt("sidebar").max_height(room).auto_shrink([false, false]);
    list.show(ui, |ui| {
        for entry in &LISTEN {
            item(ui, cx, entry, current, compact, height);
        }
        group(ui, Some(tr("Library")), compact);
        for entry in &MINE {
            item(ui, cx, entry, current, compact, height);
        }
        own_places(ui, cx, current, compact);
        if one_list {
            group(ui, None, compact);
            for entry in &APP {
                item(ui, cx, entry, current, compact, height);
            }
        }
        ui.add_space(space::S);
    });
    if one_list {
        account_line(ui, cx, account, photo, compact);
        return;
    }
    let max = ui.max_rect();
    let rows = Rect::from_min_max(pos2(max.left(), max.bottom() - bottom), max.right_bottom());
    ui.painter().hline(rows.x_range(), rows.top(), Stroke::new(1.0, palette::hairline()));
    ui.scope_builder(egui::UiBuilder::new().max_rect(rows.shrink2(vec2(0.0, space::S))), |ui| {
        for entry in &APP {
            item(ui, cx, entry, current, compact, height);
        }
    });
    account_line(ui, cx, account, photo, compact);
}

/// Height of the rows with `room` points for them all: as airy as the window
/// allows, with every page in sight.
fn item_height(room: f32, places: bool) -> f32 {
    let rows = (LISTEN.len() + MINE.len() + APP.len()) as f32;
    let fits = |room: f32| (room / rows).floor().clamp(SHORT_ITEM_HEIGHT, ITEM_HEIGHT);
    let pages = fits(room - GROUPS);
    if places { fits(room - GROUPS - FIRST_PLACE).max(pages.min(AIRY)) } else { pages }
}

/// The account, which opens its settings, and the keyboard shortcuts.
fn account_line(ui: &mut Ui, cx: &mut Cx<'_>, account: Option<&str>, photo: &[gengfi_model::Thumbnail], compact: bool) {
    let max = ui.max_rect();
    let line = Rect::from_min_max(pos2(max.left(), max.bottom() - ACCOUNT_HEIGHT), max.right_bottom());
    ui.painter().hline(line.x_range(), line.top(), Stroke::new(1.0, palette::hairline()));
    let line = line.shrink2(vec2(0.0, space::S));
    let help = if compact { 0.0 } else { 32.0 };
    let rect = Rect::from_min_max(line.min, pos2(line.right() - help, line.bottom()));
    if !compact {
        let at = Rect::from_center_size(pos2(line.right() - help / 2.0, line.center().y), vec2(28.0, 28.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(at));
        let keys = crate::shortcuts::keys_for(crate::shortcuts::Action::ShowShortcuts);
        let tip = format!("{} ({keys})", tr("Keyboard shortcuts"));
        if buttons::icon_button(&mut child, Icon::Keyboard, 14.0, &tip).clicked() {
            cx.emit(Intent::ShowShortcuts);
        }
    }
    let response = ui.interact(rect, ui.scope_id().with("account"), Sense::click());
    row_fill(ui, &response, rect, false);
    let hovered = response.hovered();
    let avatar = if compact { rect.center() } else { pos2(rect.left() + ICON_X, rect.center().y) };
    let ring = if hovered { palette::text_dim() } else { palette::hairline_strong() };
    let has_photo = !photo.is_empty();
    if has_photo {
        let r = Rect::from_center_size(avatar, vec2(28.0, 28.0));
        crate::widgets::art::paint(ui, cx.art, r, photo, 255, account.unwrap_or("profile"));
    }
    ui.painter().circle_stroke(avatar, 14.0, Stroke::new(1.0, ring));
    let (name, sub) = match account {
        Some(name) => {
            if !has_photo {
                let initial = name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
                ui.painter().text(
                    avatar,
                    Align2::CENTER_CENTER,
                    initial,
                    theme::strong(theme::size::SECONDARY),
                    palette::text(),
                );
            }
            (name.to_owned(), tr("Signed in"))
        }
        None => {
            if !has_photo {
                ui.painter().text(
                    avatar,
                    Align2::CENTER_CENTER,
                    Icon::Artist.glyph(),
                    theme::icon_font(13.0),
                    palette::text_dim(),
                );
            }
            (tr("Not signed in").to_owned(), tr("Sign in"))
        }
    };
    if !compact {
        let text_w = rect.width() - LABEL_X - space::S;
        let fg = if hovered { palette::text() } else { crate::color::lerp(palette::text_dim(), palette::text(), 0.8) };
        common::paint_elided(
            ui,
            pos2(rect.left() + LABEL_X, rect.center().y - 8.0),
            &name,
            theme::strong(theme::size::SECONDARY),
            fg,
            text_w,
        );
        common::paint_elided(
            ui,
            pos2(rect.left() + LABEL_X, rect.center().y + 9.0),
            sub,
            theme::regular(theme::size::CAPTION),
            palette::text_faint(),
            text_w,
        );
    }
    buttons::speak(&response, egui::Role::Button, &format!("{name}: {sub}"));
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    let response = if compact { response.on_hover_text(format!("{name}: {sub}")) } else { response };
    if response.clicked() {
        cx.emit(Intent::OpenSettings(crate::views::settings::Section::Account));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_shows_in_a_laptops_window() {
        // The window without the player bar, the logo and the menu button.
        let room = 720.0 - crate::views::player_bar::HEIGHT - 80.0 - ACCOUNT_HEIGHT - 2.0 * space::S;
        let rows = (LISTEN.len() + MINE.len() + APP.len()) as f32 * item_height(room, false);
        assert!(rows + GROUPS <= room, "{rows} in {room}");
        assert_eq!(item_height(700.0, false), ITEM_HEIGHT);
        assert_eq!((item_height(560.0, false), item_height(560.0, true)), (33.0, AIRY), "in between: what fits");
        assert_eq!(item_height(300.0, false), SHORT_ITEM_HEIGHT, "the smallest window scrolls");
    }

    #[test]
    fn compact_rules() {
        assert!(!is_compact(1280.0, false));
        assert!(is_compact(1280.0, true));
        assert!(is_compact(800.0, false), "narrow windows collapse");
        assert_eq!(folded_at(0.0), (WIDTH, false));
        assert_eq!(folded_at(1.0), (COMPACT_WIDTH, true));
        assert!(folded_at(0.5).0 < WIDTH && folded_at(0.5).0 > COMPACT_WIDTH);
    }

    #[test]
    fn every_page_of_the_library_has_its_row() {
        for (_, tab) in crate::views::library::TABS {
            assert_eq!(MINE.iter().filter(|i| i.2 == tab).count(), 1, "{tab:?}");
        }
    }

    #[test]
    fn the_playlists_of_the_account_are_one_click_away() {
        let playlist = |id: &str, title: &str| gengfi_model::PlaylistSummary {
            id: id.into(),
            title: title.into(),
            ..Default::default()
        };
        let mut stage = crate::testing::Stage::new(vec2(WIDTH, 960.0));
        stage.prefs.pinned = vec![Place::new(PlaceKind::Playlist, "PL1", "Pinned one", &[]).unwrap()];
        stage.prefs.hidden_playlists = vec!["PL3".into()];
        let mine = [("LM", "Liked music"), ("PL1", "Pinned one"), ("PL2", "Slow songs"), ("PL3", "Hidden")];
        stage.my_playlists = Loadable::Ready(mine.map(|(id, title)| playlist(id, title)).into());
        let mut draw = |ui: &mut Ui, cx: &mut Cx<'_>| show(ui, cx, &Route::Home, Some("Someone"), &[], false, false);
        stage.frame(vec![], &mut draw);
        assert_eq!(stage.texts.iter().filter(|t| t.contains("Pinned one")).count(), 1, "{:?}", stage.texts);
        assert!(!stage.reads("Liked music") && !stage.reads("Hidden"));
        stage.click("Slow songs", &mut draw);
        assert!(
            matches!(&stage.intents[..], [Intent::Navigate(Route::Playlist(id))] if id.as_str() == "PL2"),
            "{:?}",
            stage.intents
        );
    }
}
