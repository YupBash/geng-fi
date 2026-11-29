//! Left navigation sidebar.

use crate::nav::Route;
use crate::theme::{self, Icon, palette};
use crate::views::Cx;
use crate::widgets::common;
use egui::{Align2, CornerRadius, CursorIcon, Rect, Sense, Ui, pos2, vec2};

/// Sidebar width in points.
pub const WIDTH: f32 = 232.0;

fn item(ui: &mut Ui, cx: &mut Cx<'_>, icon: Icon, label: &str, route: Route, current: &Route, indent: bool) {
    let selected = &route == current;
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::click());
    if ui.is_rect_visible(rect) {
        if selected {
            ui.painter().rect_filled(rect, CornerRadius::same(8), palette::SURFACE_ACTIVE);
            let bar = Rect::from_min_size(pos2(rect.left(), rect.top() + 9.0), vec2(3.0, 20.0));
            ui.painter().rect_filled(bar, CornerRadius::same(2), palette::ACCENT);
        } else if response.hovered() {
            ui.painter().rect_filled(rect, CornerRadius::same(8), palette::SURFACE);
        }
        let x = rect.left() + if indent { 30.0 } else { 14.0 };
        let fg = if selected { palette::TEXT } else { palette::TEXT_DIM };
        let icon_color = if selected { palette::ACCENT } else { fg };
        ui.painter().text(pos2(x + 9.0, rect.center().y), Align2::CENTER_CENTER, icon.glyph(), theme::icon_font(16.0), icon_color);
        let font = if selected { theme::strong(14.0) } else { theme::regular(14.0) };
        common::paint_elided(ui, pos2(x + 30.0, rect.center().y), label, font, fg, rect.right() - x - 36.0);
    }
    if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        cx.navigate(route);
    }
}

fn group_label(ui: &mut Ui, text: &str) {
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        ui.add_space(14.0);
        common::caption(ui, text);
    });
    ui.add_space(2.0);
}

/// Draws the sidebar. `account` is the signed-in account name, if any.
pub fn show(ui: &mut Ui, cx: &mut Cx<'_>, current: &Route, account: Option<&str>) {
    ui.add_space(18.0);
    ui.horizontal(|ui| {
        ui.add_space(14.0);
        let (rect, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
        ui.painter().circle_filled(rect.center(), 15.0, palette::ACCENT);
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, Icon::Music.glyph(), theme::icon_font(15.0), palette::ON_ACCENT);
        ui.add_space(4.0);
        ui.label(egui::RichText::new("Legato").font(theme::strong(21.0)).color(palette::TEXT));
    });
    ui.add_space(18.0);

    let bottom_height = 64.0;
    let scroll_height = (ui.available_height() - bottom_height).max(60.0);
    egui::ScrollArea::vertical().id_salt("sidebar").max_height(scroll_height).auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        item(ui, cx, Icon::Home, "Home", Route::Home, current, false);
        item(ui, cx, Icon::Search, "Search", Route::Search, current, false);
        item(ui, cx, Icon::Music, "Now playing", Route::NowPlaying, current, false);
        group_label(ui, "Library");
        item(ui, cx, Icon::Playlist, "Playlists", Route::LibraryPlaylists, current, false);
        item(ui, cx, Icon::Heart, "Liked songs", Route::LikedSongs, current, false);
        item(ui, cx, Icon::Album, "Albums", Route::LibraryAlbums, current, false);
        item(ui, cx, Icon::Artist, "Artists", Route::LibraryArtists, current, false);
        item(ui, cx, Icon::History, "History", Route::History, current, false);
        group_label(ui, "Playback");
        item(ui, cx, Icon::Queue, "Queue", Route::Queue, current, false);
        group_label(ui, "App");
        item(ui, cx, Icon::Settings, "Settings", Route::Settings, current, false);
        item(ui, cx, Icon::Extensions, "Extensions", Route::Extensions, current, false);
        item(ui, cx, Icon::Diagnostics, "Diagnostics", Route::Diagnostics, current, false);
    });

    // Account chip at the bottom.
    let rect = Rect::from_min_size(pos2(ui.max_rect().left(), ui.max_rect().bottom() - bottom_height + 8.0), vec2(ui.max_rect().width(), 46.0));
    let response = ui.interact(rect, ui.scope_id().with("account"), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(10), palette::SURFACE);
    }
    let avatar = pos2(rect.left() + 28.0, rect.center().y);
    ui.painter().circle_filled(avatar, 15.0, palette::SURFACE_ACTIVE);
    let (name, sub) = match account {
        Some(name) => {
            let initial = name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
            ui.painter().text(avatar, Align2::CENTER_CENTER, initial, theme::strong(14.0), palette::ACCENT);
            (name.to_owned(), "Signed in")
        }
        None => {
            ui.painter().text(avatar, Align2::CENTER_CENTER, Icon::Artist.glyph(), theme::icon_font(14.0), palette::TEXT_DIM);
            ("Not signed in".to_owned(), "Sign in from Settings")
        }
    };
    let text_w = rect.width() - 64.0;
    common::paint_elided(ui, pos2(rect.left() + 52.0, rect.center().y - 8.0), &name, theme::strong(13.5), palette::TEXT, text_w);
    common::paint_elided(ui, pos2(rect.left() + 52.0, rect.center().y + 9.0), sub, theme::regular(12.0), palette::TEXT_FAINT, text_w);
    if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        cx.navigate(Route::Settings);
    }
}
