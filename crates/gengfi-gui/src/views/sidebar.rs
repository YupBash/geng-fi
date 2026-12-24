//! Left navigation sidebar: logo, icon + label items (icons only when
//! compact), a small slur under the active item, and the account chip.

use crate::i18n::tr;
use crate::n_;
use crate::nav::Route;
use crate::theme::{self, Icon, palette};
use crate::views::{Cx, Intent};
use crate::widgets::places::pin_row;
use crate::widgets::{buttons, common, slur};
use egui::{Align2, CursorIcon, Rect, Sense, Stroke, Ui, pos2, vec2};

/// Sidebar width in points.
pub const WIDTH: f32 = 200.0;
/// Width of the icons-only sidebar.
pub const COMPACT_WIDTH: f32 = 64.0;
/// Below this window width the sidebar collapses to icons.
pub const AUTO_COMPACT_BELOW: f32 = 900.0;
const ITEM_HEIGHT: f32 = 34.0;
/// Rows close up to this height before the list scrolls.
const LOW_ITEM_HEIGHT: f32 = 26.0;

/// One page of the list.
type Item = (Icon, &'static str, Route);

/// The list: groups of pages, some with a label.
const GROUPS: [(Option<&str>, &[Item]); 4] = [
    (
        None,
        &[
            (Icon::Home, n_!("Home"), Route::Home),
            (Icon::Search, n_!("Search"), Route::Search),
            (Icon::Music, n_!("Now playing"), Route::NowPlaying),
        ],
    ),
    (
        Some(n_!("Library")),
        &[
            (Icon::Playlist, n_!("Playlists"), Route::LibraryPlaylists),
            (Icon::Heart, n_!("Liked songs"), Route::LikedSongs),
            (Icon::Album, n_!("Albums"), Route::LibraryAlbums),
            (Icon::Artist, n_!("Artists"), Route::LibraryArtists),
            (Icon::History, n_!("History"), Route::History),
            (Icon::Music, n_!("Local files"), Route::LocalFiles),
        ],
    ),
    (
        None,
        &[
            (Icon::Queue, n_!("Queue"), Route::Queue),
            (Icon::Stats, n_!("Stats"), Route::Stats),
            (Icon::Radio, n_!("Listen together"), Route::Together),
        ],
    ),
    (
        None,
        &[(Icon::Settings, n_!("Settings"), Route::Settings), (Icon::Extensions, n_!("Extensions"), Route::Extensions)],
    ),
];

/// The group the pins come after.
const LIBRARY: usize = 1;

fn items() -> usize {
    GROUPS.iter().map(|(_, items)| items.len()).sum()
}

/// Height of a row when the list has `room` points and its groups take `rest`:
/// a little less than usual when that shows every page without scrolling.
fn row_height(room: f32, rest: f32, rows: usize) -> f32 {
    ((room - rest) / rows as f32).floor().clamp(LOW_ITEM_HEIGHT, ITEM_HEIGHT)
}

/// Pinned covers on a line, when their names have no room.
const PINS_PER_LINE: usize = 5;
const PIN_COVER: f32 = 36.0;

/// The pins show as covers side by side: with a row each, the last pages
/// (the settings) would no longer be on screen.
fn covers_only(room: f32, rest: f32, pins: usize) -> bool {
    pins > 0 && rest + LOW_ITEM_HEIGHT * (items() + pins) as f32 > room
}

/// `true` when the sidebar shows icons only.
pub fn is_compact(window_width: f32, user_compact: bool) -> bool {
    user_compact || window_width < AUTO_COMPACT_BELOW
}

/// How long the sidebar takes to fold or unfold.
const FOLD_SECS: f32 = 0.22;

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

fn item(ui: &mut Ui, cx: &mut Cx<'_>, item: &Item, current: &Route, compact: bool, height: f32) {
    let (icon, label, route) = (item.0, tr(item.1), &item.2);
    let selected = route == current;
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    if ui.is_rect_visible(rect) {
        let hovered = response.hovered();
        let fg = if selected || hovered { palette::text() } else { palette::text_dim() };
        let icon_color = if selected { palette::accent() } else { fg };
        let icon_center = if compact { rect.center() } else { pos2(rect.left() + 22.0, rect.center().y) };
        ui.painter().text(icon_center, Align2::CENTER_CENTER, icon.glyph(), theme::icon_font(16.0), icon_color);
        if selected {
            slur::paint_nav_mark(ui.painter(), icon_center.x, icon_center.y + 14.0, 18.0, palette::accent());
        }
        if !compact {
            let font = if selected { theme::strong(14.0) } else { theme::regular(14.0) };
            let x = rect.left() + 44.0;
            common::paint_elided(ui, pos2(x, rect.center().y), label, font, fg, rect.right() - x - 6.0);
        }
    }
    buttons::speak_toggle(&response, egui::Role::Tab, selected, label);
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    let response = if compact { response.on_hover_text(label) } else { response };
    if response.clicked() {
        cx.navigate(route.clone());
    }
}

/// Small dim sentence-case group label (a hairline when compact).
fn group(ui: &mut Ui, label: Option<&str>, compact: bool) {
    ui.add_space(14.0);
    match label.filter(|_| !compact) {
        Some(text) => {
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                common::caption(ui, text);
            });
            ui.add_space(2.0);
        }
        None if compact => {
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
            ui.painter().hline(
                rect.shrink2(vec2(14.0, 0.0)).x_range(),
                rect.center().y,
                Stroke::new(1.0, palette::hairline()),
            );
            ui.add_space(8.0);
        }
        None => {}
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
    ui.add_space(18.0);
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
        .filter(|_| cx.prefs.logo_nods && cx.player.is_playing())
        .map(|t| t.phase_over(snap.position_at(cx.now_ms), crate::widgets::logo::BEATS_PER_LOOP));
    if beat.is_some() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
    }
    crate::widgets::logo::paint_nodding(ui, mark, beat);
    if !compact {
        let name_w = header.right() - 30.0 - (mark.right() + 9.0);
        common::paint_elided(
            ui,
            pos2(mark.right() + 9.0, header.center().y),
            gengfi_model::DISPLAY_NAME,
            theme::display(20.0),
            palette::text(),
            name_w,
        );
        let toggle = Rect::from_center_size(pos2(header.right() - 14.0, header.center().y), vec2(26.0, 26.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(toggle));
        if buttons::icon_button(&mut child, Icon::Menu, 12.0, tr("Collapse the sidebar")).clicked() {
            cx.emit(Intent::SetCompactSidebar(true));
        }
    }
    ui.add_space(if compact { 6.0 } else { 18.0 });
    if compact {
        ui.vertical_centered(|ui| {
            let tip = if auto_compact { tr("Widen the window to show labels") } else { tr("Expand the sidebar") };
            ui.add_enabled_ui(!auto_compact, |ui| {
                if buttons::icon_button(ui, Icon::Menu, 12.0, tip).clicked() {
                    cx.emit(Intent::SetCompactSidebar(false));
                }
            });
        });
        ui.add_space(6.0);
    }

    let bottom_height = 60.0 + HINT_HEIGHT;
    let scroll_height = (ui.available_height() - bottom_height).max(60.0);
    // What the groups took last time: their label follows the font.
    let base_id = ui.scope_id();
    let rest_id = |covers: bool| base_id.with(("sidebar-rest", compact, covers));
    let mut rest = ui.data(|d| d.get_temp(rest_id(false))).unwrap_or(74.0);
    // `prefs` outlives `cx`: the pins stay readable while it draws them.
    let pins = &cx.prefs.pinned;
    let side_by_side = !compact && covers_only(scroll_height, rest, pins.len());
    if side_by_side {
        rest = ui.data(|d| d.get_temp(rest_id(true))).unwrap_or(rest);
    }
    let rest_id = rest_id(side_by_side);
    let pin_lines = if side_by_side { pins.len().div_ceil(PINS_PER_LINE) } else { 0 };
    let covers_height = pin_lines as f32 * PIN_COVER;
    let rows = if side_by_side { items() } else { items() + pins.len() };
    let row = row_height(scroll_height - covers_height, rest, rows);
    let list = egui::ScrollArea::vertical().id_salt("sidebar").max_height(scroll_height).auto_shrink([false, false]);
    let shown = list.show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for (i, (label, items)) in GROUPS.iter().enumerate() {
            if i > 0 {
                group(ui, label.map(tr), compact);
            }
            for entry in *items {
                item(ui, cx, entry, current, compact, row);
            }
            if i == LIBRARY && !pins.is_empty() {
                if side_by_side {
                    // Covers speak for themselves: no label.
                    ui.add_space(6.0);
                    let width = ui.available_width() / PINS_PER_LINE as f32;
                    ui.spacing_mut().item_spacing.x = 0.0;
                    for (line, places) in pins.chunks(PINS_PER_LINE).enumerate() {
                        ui.horizontal(|ui| {
                            for (i, place) in places.iter().enumerate() {
                                ui.allocate_ui(vec2(width, PIN_COVER), |ui| {
                                    let n = line * PINS_PER_LINE + i;
                                    pin_row(ui, cx, place, n, *current == place.route(), true, PIN_COVER);
                                });
                            }
                        });
                    }
                } else {
                    group(ui, Some(tr("Pinned")), compact);
                    for (n, place) in pins.iter().enumerate() {
                        pin_row(ui, cx, place, n, *current == place.route(), compact, row);
                    }
                }
            }
        }
    });
    ui.data_mut(|d| d.insert_temp(rest_id, shown.content_size.y - row * rows as f32 - covers_height));

    shortcuts_hint(ui, cx, compact, bottom_height);
    account_chip(ui, cx, account, photo, compact, bottom_height - HINT_HEIGHT);
}

/// Height of the keyboard shortcuts hint above the account chip.
const HINT_HEIGHT: f32 = 30.0;

/// "Keyboard shortcuts  ?" above the account chip: opens the shortcuts window.
fn shortcuts_hint(ui: &mut Ui, cx: &mut Cx<'_>, compact: bool, bottom_height: f32) {
    let max = ui.max_rect();
    let rect = Rect::from_min_size(pos2(max.left(), max.bottom() - bottom_height), vec2(max.width(), HINT_HEIGHT));
    let response = ui.interact(rect, ui.scope_id().with("shortcuts-hint"), Sense::click());
    let label = tr("Keyboard shortcuts");
    let keys = crate::shortcuts::keys_for(crate::shortcuts::Action::ShowShortcuts);
    let hovered = response.hovered();
    let fg = if hovered { palette::text() } else { palette::text_faint() };
    let icon_center = if compact { rect.center() } else { pos2(rect.left() + 22.0, rect.center().y) };
    ui.painter().text(icon_center, Align2::CENTER_CENTER, Icon::Keyboard.glyph(), theme::icon_font(14.0), fg);
    if !compact {
        let font = theme::regular(theme::size::CAPTION + 0.5);
        let key = ui.painter().layout_no_wrap("?".to_owned(), font.clone(), fg);
        let cap = Rect::from_center_size(
            pos2(rect.right() - 8.0 - (key.size().x + 10.0) / 2.0, rect.center().y),
            vec2(key.size().x + 10.0, 18.0),
        );
        ui.painter().rect_stroke(
            cap,
            egui::CornerRadius::same(4),
            Stroke::new(1.0, palette::hairline_strong()),
            egui::StrokeKind::Inside,
        );
        ui.painter().galley(cap.center() - key.size() / 2.0, key, fg);
        let x = rect.left() + 44.0;
        common::paint_elided(ui, pos2(x, rect.center().y), label, font, fg, cap.left() - x - 6.0);
    }
    buttons::speak(&response, egui::Role::Button, label);
    let response = response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(format!("{label} ({keys})"));
    if response.clicked() {
        cx.emit(Intent::ShowShortcuts);
    }
}

fn account_chip(
    ui: &mut Ui,
    cx: &mut Cx<'_>,
    account: Option<&str>,
    photo: &[gengfi_model::Thumbnail],
    compact: bool,
    bottom_height: f32,
) {
    let max = ui.max_rect();
    let rect = Rect::from_min_size(pos2(max.left(), max.bottom() - bottom_height + 6.0), vec2(max.width(), 44.0));
    ui.painter().hline(max.x_range(), rect.top() - 6.0, Stroke::new(1.0, palette::hairline()));
    let response = ui.interact(rect, ui.scope_id().with("account"), Sense::click());
    let hovered = response.hovered();
    let avatar = if compact { rect.center() } else { pos2(rect.left() + 22.0, rect.center().y) };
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
                ui.painter().text(avatar, Align2::CENTER_CENTER, initial, theme::strong(13.0), palette::text());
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
        let text_w = rect.width() - 56.0;
        let fg = if hovered { palette::text() } else { crate::color::lerp(palette::text_dim(), palette::text(), 0.8) };
        common::paint_elided(
            ui,
            pos2(rect.left() + 46.0, rect.center().y - 8.0),
            &name,
            theme::strong(13.0),
            fg,
            text_w,
        );
        common::paint_elided(
            ui,
            pos2(rect.left() + 46.0, rect.center().y + 9.0),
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
    fn compact_rules() {
        assert!(!is_compact(1280.0, false));
        assert!(is_compact(1280.0, true));
        assert!(is_compact(800.0, false), "narrow windows collapse");
        assert_eq!(folded_at(0.0), (WIDTH, false));
        assert_eq!(folded_at(1.0), (COMPACT_WIDTH, true));
        assert!(folded_at(0.5).0 < WIDTH && folded_at(0.5).0 > COMPACT_WIDTH);
    }

    #[test]
    fn every_page_shows_in_the_default_window() {
        // The list has 524 points there, 74 of them for the groups.
        let row = row_height(524.0, 74.0, items());
        assert!(74.0 + row * items() as f32 <= 524.0, "{row}");
        // With pins, whose group takes 36 points more: covers side by side.
        assert!(!covers_only(524.0, 74.0, 0) && covers_only(524.0, 110.0, 3) && !covers_only(900.0, 110.0, 8));
        let row = row_height(524.0 - PIN_COVER, 80.0, items());
        assert!(80.0 + PIN_COVER + row * items() as f32 <= 524.0, "{row}");
        assert_eq!(row_height(900.0, 74.0, items()), ITEM_HEIGHT, "a tall window keeps the usual rows");
        assert_eq!(row_height(300.0, 74.0, items()), LOW_ITEM_HEIGHT, "a low one scrolls");
    }
}
