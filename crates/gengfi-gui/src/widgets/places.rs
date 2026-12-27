//! Drawing of the places kept at hand: tiles on Home, rows in the sidebar.

use crate::i18n::{tr, trf};
use crate::places::{Place, PlaceKind};
use crate::theme::{self, Icon, palette};
use crate::views::{Cx, Intent};
use crate::widgets::{art, buttons, card, common};
use egui::{CursorIcon, Rect, Sense, Ui, pos2, vec2};
use gengfi_model::Command;

/// Height of a tile.
const TILE: f32 = 56.0;
const GAP: f32 = 8.0;
/// Tiles shown on Home.
const SHOWN: usize = 6;

/// Pin or unpin entry of a menu.
pub fn pin_entry(ui: &mut Ui, cx: &mut Cx<'_>, place: &Place) {
    let pinned = is_pinned(cx, place);
    if ui.button(if pinned { tr("Unpin") } else { tr("Pin to the sidebar") }).clicked() {
        cx.emit(Intent::SetPinned { place: place.clone(), pinned: !pinned });
    }
}

fn is_pinned(cx: &Cx<'_>, place: &Place) -> bool {
    cx.prefs.pinned.iter().any(|p| p.same(place))
}

/// The pin button of a page.
pub fn pin_button(ui: &mut Ui, cx: &mut Cx<'_>, place: Option<Place>) {
    let Some(place) = place else { return };
    let pinned = is_pinned(cx, &place);
    let tip = if pinned { tr("Unpin") } else { tr("Pin to the sidebar") };
    if buttons::icon_toggle(ui, Icon::Pin, 16.0, pinned, tip).clicked() {
        cx.emit(Intent::SetPinned { place, pinned: !pinned });
    }
}

/// Plays `place`, or pauses and resumes it when it is what plays.
fn play(cx: &mut Cx<'_>, place: &Place) {
    if place.is_playing_from(&cx.player.snapshot) {
        cx.command(Command::TogglePlay);
    } else {
        cx.emit(Intent::PlayPlace(place.clone()));
    }
}

fn paint_cover(ui: &Ui, cx: &mut Cx<'_>, rect: Rect, place: &Place, radius: u8) {
    let radius = if place.kind == PlaceKind::Artist { 255 } else { radius };
    let thumbnails = place.thumbnails(cx.prefs);
    art::paint(ui, cx.art, rect, &thumbnails, radius, &place.title);
}

/// The menu of a tile (`recent`) or of a pin.
fn menu(ui: &mut Ui, cx: &mut Cx<'_>, place: &Place, recent: bool) {
    card::place_menu(ui, cx, place);
    if recent {
        ui.separator();
        if ui.button(tr("Remove from Home")).clicked() {
            cx.emit(Intent::ForgetPlace(place.clone()));
        }
    }
}

/// Columns and width of the tiles in `available` points.
fn columns(available: f32) -> (usize, f32) {
    let cols = ((available + GAP) / (250.0 + GAP)).floor().clamp(1.0, 3.0);
    (cols as usize, (available - GAP * (cols - 1.0)) / cols)
}

/// The places played lately, as tiles: a click opens, the round button plays.
pub fn tiles(ui: &mut Ui, cx: &mut Cx<'_>) {
    let places = &cx.prefs.recent_places[..cx.prefs.recent_places.len().min(SHOWN)];
    let (cols, width) = columns(ui.available_width());
    ui.spacing_mut().item_spacing = vec2(GAP, GAP);
    for row in places.chunks(cols) {
        ui.horizontal(|ui| {
            for place in row {
                tile(ui, cx, place, width);
            }
        });
    }
}

fn tile(ui: &mut Ui, cx: &mut Cx<'_>, place: &Place, width: f32) {
    let (rect, response) = ui.allocate_exact_size(vec2(width, TILE), Sense::click());
    let button = Rect::from_center_size(pos2(rect.right() - 30.0, rect.center().y), vec2(38.0, 38.0));
    // Registered after the tile, so it wins the clicks inside its circle.
    let play_response = ui.interact(button, response.id.with("play"), Sense::click());
    let hovered = response.hovered() || play_response.hovered();
    let current = place.is_playing_from(&cx.player.snapshot);
    let playing = current && cx.player.is_playing();
    if ui.is_rect_visible(rect) {
        let p = palette::current();
        let t = ui.ctx().animate_bool_with_time(response.id, hovered, crate::custom::anim(theme::ANIMATION_SECS));
        let radius = theme::radius_control();
        ui.painter().rect_filled(rect, radius, crate::color::lerp(p.hover, p.active, t));
        buttons::focus_ring(ui, &response, rect, radius);
        let cover = Rect::from_min_size(rect.min, vec2(TILE, TILE)).shrink(6.0);
        paint_cover(ui, cx, cover, place, radius.nw.saturating_sub(4));
        let x = cover.right() + 12.0;
        let room = if t > 0.0 || current { button.left() - 8.0 } else { rect.right() - 12.0 } - x;
        let color = if current { p.accent } else { p.text };
        common::paint_elided(
            ui,
            pos2(x, rect.center().y - 9.0),
            &place.title,
            theme::strong(theme::size::LABEL),
            color,
            room,
        );
        common::paint_elided(
            ui,
            pos2(x, rect.center().y + 10.0),
            place.kind_label(),
            theme::regular(theme::size::CAPTION),
            p.text_dim,
            room,
        );
        // The button shows under the pointer, and stays on what plays.
        let t = if current { 1.0 } else { t };
        let fill = if play_response.hovered() { p.accent_hover } else { p.accent };
        ui.painter().circle_filled(button.center(), 19.0 * crate::color::pop(t), fill.gamma_multiply(t));
        let glyph = p.on_accent.gamma_multiply(t);
        for quad in buttons::play_pause_quads(button.center(), 13.0, if playing { 1.0 } else { 0.0 }) {
            ui.painter().add(egui::Shape::convex_polygon(quad.to_vec(), glyph, egui::Stroke::NONE));
        }
    }
    let tip = if playing { tr("Pause") } else { tr("Play") };
    buttons::speak(&response, egui::Role::Button, &place.title);
    buttons::speak(&play_response, egui::Role::Button, &format!("{tip}: {}", place.title));
    if play_response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip).clicked() {
        play(cx, place);
    } else if response.clicked() {
        cx.navigate(place.route());
    }
    response.on_hover_cursor(CursorIcon::PointingHand).context_menu(|ui| menu(ui, cx, place, true));
}

/// One pinned place in the sidebar: its cover, then its name. `n` is its rank,
/// from 0: the first nine have a key.
pub fn pin_row(ui: &mut Ui, cx: &mut Cx<'_>, place: &Place, n: usize, open: bool, compact: bool, height: f32) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let button = Rect::from_center_size(pos2(rect.right() - 13.0, rect.center().y), vec2(26.0, height));
    let play_response = (!compact).then(|| ui.interact(button, response.id.with("play"), Sense::click()));
    let on_button = play_response.as_ref().is_some_and(egui::Response::hovered);
    let hovered = response.hovered() || on_button;
    let current = place.is_playing_from(&cx.player.snapshot);
    if ui.is_rect_visible(rect) {
        crate::views::sidebar::row_fill(ui, &response, rect, open);
        let side = height - 8.0;
        let center =
            if compact { rect.center() } else { pos2(rect.left() + crate::views::sidebar::ICON_X, rect.center().y) };
        let cover = Rect::from_center_size(center, vec2(side, side));
        paint_cover(ui, cx, cover, place, theme::radius_art().min(4));
        let p = palette::current();
        let fg = match (current, open || hovered) {
            (true, _) => p.accent,
            (_, true) => p.text,
            _ => p.text_dim,
        };
        if !compact {
            let x = rect.left() + crate::views::sidebar::LABEL_X;
            let end = if hovered { button.left() } else { rect.right() - 6.0 };
            let font = if open { theme::strong(theme::size::LABEL) } else { theme::regular(theme::size::LABEL) };
            common::paint_elided(ui, pos2(x, rect.center().y), &place.title, font, fg, end - x);
            if hovered {
                let playing = current && cx.player.is_playing();
                let color = if on_button { p.accent } else { p.text_dim };
                for quad in buttons::play_pause_quads(button.center(), 11.0, if playing { 1.0 } else { 0.0 }) {
                    ui.painter().add(egui::Shape::convex_polygon(quad.to_vec(), color, egui::Stroke::NONE));
                }
            }
        } else if current {
            ui.painter().circle_filled(cover.right_bottom(), 3.0, p.accent);
        }
    }
    buttons::speak_toggle(&response, egui::Role::Tab, open, &place.title);
    if let Some(r) = play_response {
        buttons::speak(&r, egui::Role::Button, &format!("{}: {}", tr("Play"), place.title));
        if r.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            play(cx, place);
        }
    }
    if response.clicked() {
        cx.navigate(place.route());
    }
    let tip = if n < 9 {
        let key = (n + 1).to_string();
        let text = trf("{title} (Ctrl+{key} plays it)", &[("title", &place.title), ("key", &key)]);
        crate::shortcuts::keys(&text).into_owned()
    } else {
        place.title.clone()
    };
    response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip).context_menu(|ui| menu(ui, cx, place, false));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Stage;

    fn place(kind: PlaceKind, id: &str, title: &str) -> Place {
        Place::new(kind, id, title, &[]).unwrap()
    }

    fn home() -> Stage {
        let mut stage = Stage::new(vec2(900.0, 700.0));
        stage.prefs.recent_places =
            vec![place(PlaceKind::Playlist, "PL1", "Phonk"), place(PlaceKind::Artist, "UC1", "Stromae")];
        stage.frame(vec![], &mut tiles);
        stage
    }

    #[test]
    fn a_tile_opens_and_its_button_plays() {
        let mut stage = home();
        stage.click("Phonk", &mut tiles);
        assert!(
            matches!(&stage.intents[..], [Intent::Navigate(crate::nav::Route::Playlist(id))] if id.as_str() == "PL1")
        );
        stage.intents.clear();
        stage.click("Play: Stromae", &mut tiles);
        assert!(matches!(&stage.intents[..], [Intent::PlayPlace(p)] if p.id == "UC1"), "{:?}", stage.intents);
    }

    #[test]
    fn the_button_pauses_what_plays() {
        let mut stage = home();
        stage.load(crate::testing::song("v", "Song"));
        stage.player.snapshot.status = gengfi_model::PlaybackStatus::Playing;
        stage.player.snapshot.current.as_mut().unwrap().origin = Some(gengfi_model::QueueOrigin {
            kind: gengfi_model::OriginKind::Playlist,
            id: Some("PL1".into()),
            title: None,
        });
        stage.frame(vec![], &mut tiles);
        stage.click("Pause: Phonk", &mut tiles);
        assert!(matches!(&stage.intents[..], [Intent::Command(Command::TogglePlay)]), "{:?}", stage.intents);
    }

    #[test]
    fn the_menu_pins_and_forgets() {
        let mut stage = home();
        stage.right_click("Phonk", &mut tiles);
        stage.click("Pin to the sidebar", &mut tiles);
        assert!(
            stage.intents.iter().any(|i| matches!(i, Intent::SetPinned { pinned: true, .. })),
            "{:?}",
            stage.intents
        );
        stage.right_click("Phonk", &mut tiles);
        stage.click("Remove from Home", &mut tiles);
        assert!(
            stage.intents.iter().any(|i| matches!(i, Intent::ForgetPlace(p) if p.id == "PL1")),
            "{:?}",
            stage.intents
        );
    }

    #[test]
    fn tiles_fill_the_page() {
        for (width, cols) in [(300.0, 1), (600.0, 2), (1_000.0, 3), (3_000.0, 3)] {
            let (n, w) = columns(width);
            assert_eq!(n, cols, "{width}");
            assert!((w * n as f32 + GAP * (n as f32 - 1.0) - width).abs() < 0.1);
        }
    }
}
