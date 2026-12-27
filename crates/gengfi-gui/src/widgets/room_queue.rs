//! The songs that come next in a listening room, on a wooden board planted
//! beside the camp fire.

use crate::artwork::ArtworkCache;
use crate::i18n::{tr, trf};
use crate::theme::{self, palette};
use crate::widgets::{art, buttons, campfire, common};
use egui::{Align2, Color32, Rect, Ui, Vec2, pos2, vec2};
use gengfi_model::Track;

/// A song to come, and who proposed it.
pub struct Next<'a> {
    pub track: &'a Track,
    pub by: Option<&'a str>,
}

/// Width of the board.
pub const WIDTH: f32 = 232.0;
/// Height of a song.
const HEIGHT: f32 = 50.0;
const TITLE: f32 = 32.0;

fn ink(c: u32) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

/// The board in `rect`, on its posts when `planted`. The songs scroll; `total`
/// counts those that aren't in `songs` too. Returns whether the title was
/// clicked, which only the host can do (`opens`).
pub fn show(
    ui: &mut Ui,
    cache: &mut ArtworkCache,
    rect: Rect,
    planted: bool,
    songs: &[Next<'_>],
    total: usize,
    opens: bool,
) -> bool {
    let inside = board(ui, rect, planted).shrink2(vec2(8.0, 4.0));
    let head = inside.with_max_y(inside.top() + TITLE - 4.0);
    let font = theme::strong(theme::size::LABEL);
    ui.painter().text(head.left_center(), Align2::LEFT_CENTER, tr("Up next"), font, campfire::HOST);
    let soft = ink(0xD9BE9C);
    let small = theme::regular(theme::size::CAPTION);
    if total > 0 {
        ui.painter().text(head.right_center(), Align2::RIGHT_CENTER, total.to_string(), small.clone(), soft);
    }
    let mut clicked = false;
    if opens {
        let response = ui.interact(head, ui.scope_id().with("room-queue"), egui::Sense::click());
        buttons::speak(&response, egui::Role::Button, tr("Queue"));
        clicked = response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tr("Queue")).clicked();
    }
    let rows = inside.with_min_y(inside.top() + TITLE);
    if songs.is_empty() {
        let text = tr("Nothing yet. The songs added to the queue show here.").to_owned();
        let text = ui.painter().layout(text, small, soft, rows.width());
        ui.painter().galley(rows.min + vec2(0.0, 6.0), text, soft);
        return clicked;
    }
    // A very long queue ends with how many are left.
    let hidden = total.saturating_sub(songs.len());
    let count = songs.len() + usize::from(hidden > 0);
    ui.scope_builder(egui::UiBuilder::new().max_rect(rows), |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().id_salt("room-songs").auto_shrink([false, false]).show_rows(
            ui,
            HEIGHT,
            count,
            |ui, shown| {
                for n in shown {
                    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), egui::Sense::hover());
                    // Between two planks.
                    ui.painter().rect_filled(row.with_max_y(row.top() + 2.0), 0.0, ink(0x2A190F));
                    let Some(song) = songs.get(n) else {
                        let text = trf("and {count} more", &[("count", &hidden.to_string())]);
                        ui.painter().text(row.left_center(), Align2::LEFT_CENTER, text, small.clone(), soft);
                        continue;
                    };
                    let cover = Rect::from_min_size(row.min + vec2(0.0, 6.0), Vec2::splat(40.0));
                    art::paint(ui, cache, cover, &song.track.thumbnails, 0, &song.track.title);
                    let at = pos2(cover.right() + 10.0, cover.center().y);
                    words(ui, at, row.right() - 8.0 - at.x, song, soft);
                }
            },
        );
    });
    clicked
}

fn words(ui: &Ui, at: egui::Pos2, room: f32, song: &Next<'_>, soft: Color32) {
    let (strong, small) = (theme::strong(theme::size::SECONDARY), theme::regular(theme::size::CAPTION));
    common::paint_elided(ui, at - vec2(0.0, 8.0), &song.track.title, strong, Color32::WHITE, room);
    let (text, color) = match song.by {
        Some(name) => (trf("Proposed by {name}", &[("name", name)]), palette::accent()),
        None => (song.track.artist_line(), soft),
    };
    common::paint_elided(ui, at + vec2(0.0, 9.0), &text, small, color, room);
}

/// Planks nailed on two posts. Returns the part to write on.
fn board(ui: &Ui, rect: Rect, planted: bool) -> Rect {
    let p = ui.painter();
    let mut planks = rect;
    if planted {
        planks = Rect::from_min_max(pos2(rect.left(), rect.top() + rect.height() * 0.10), rect.max - vec2(0.0, 34.0));
        for x in [rect.left() + 22.0, rect.right() - 34.0] {
            let post = Rect::from_min_max(pos2(x, planks.top() - 12.0), pos2(x + 12.0, rect.bottom()));
            p.rect_filled(post, 0.0, ink(0x46291A));
            p.rect_filled(post.with_max_x(x + 4.0), 0.0, ink(0x6B452B));
        }
        p.rect_filled(planks.translate(vec2(0.0, 6.0)), 0.0, ink(0x100E1A));
    }
    // The frame, its corners cut as everything here.
    p.rect_filled(planks.expand2(vec2(4.0, -4.0)), 0.0, ink(0x6B452B));
    p.rect_filled(planks, 0.0, ink(0x6B452B));
    p.rect_filled(planks.with_max_y(planks.top() + 4.0), 0.0, ink(0xA0714A));
    let inside = planks.shrink(8.0);
    p.rect_filled(inside, 0.0, ink(0x3A2417));
    for (x, y) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
        let at = planks.min + vec2(x * (planks.width() - 6.0), y * (planks.height() - 6.0));
        p.rect_filled(Rect::from_min_size(at, Vec2::splat(6.0)), 0.0, ink(0xDDB27C));
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{self, Stage};

    #[test]
    fn every_song_can_be_reached() {
        let tracks: Vec<Track> = (0..30).map(|n| testing::song(&format!("v{n}"), &format!("Song {n}"))).collect();
        let mut stage = Stage::new(vec2(WIDTH, 400.0));
        let mut draw = |ui: &mut Ui, cx: &mut crate::views::Cx<'_>| {
            let next: Vec<Next<'_>> = tracks.iter().map(|track| Next { track, by: None }).collect();
            show(ui, cx.art, ui.max_rect(), true, &next, 30, false);
        };
        stage.frame(vec![], &mut draw);
        assert!(stage.reads("Song 0") && !stage.reads("Song 29"));
        for _ in 0..20 {
            stage.wheel(pos2(WIDTH / 2.0, 250.0), -200.0, &mut draw);
        }
        assert!(stage.reads("Song 29") && !stage.reads("Song 0"));
    }
}
