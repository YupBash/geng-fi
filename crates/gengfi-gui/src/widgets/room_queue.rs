//! The songs that come next in a listening room, shown beside the camp fire.

use crate::artwork::ArtworkCache;
use crate::i18n::{tr, trf};

use crate::theme::{self, palette, space};
use crate::widgets::{art, campfire, common};
use egui::{Align2, Color32, Rect, Ui, Vec2, pos2, vec2};
use gengfi_model::Track;

/// A song to come, and who proposed it.
pub struct Next<'a> {
    pub track: &'a Track,
    pub by: Option<&'a str>,
}

/// Where the songs to come are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Plan {
    /// A panel on the right, like the chat on the left.
    #[default]
    Panel,
    /// A wooden board planted on the right.
    Board,
    /// A row of covers along the bottom.
    Row,
}

const WIDTH: f32 = 232.0;
const ROW: f32 = 84.0;

impl Plan {
    /// Cuts the room of the songs out of `area`: theirs, then what is left to
    /// the camp. `None` when the window is too small for both.
    pub fn split(self, area: Rect) -> Option<(Rect, Rect)> {
        let inner = area.shrink(space::M);
        match self {
            Plan::Panel | Plan::Board if area.width() < WIDTH + 330.0 => None,
            Plan::Panel | Plan::Board => {
                let songs = inner.with_min_x(inner.right() - WIDTH);
                Some((songs, area.with_max_x(songs.left())))
            }
            Plan::Row if area.height() < ROW + 330.0 => None,
            Plan::Row => {
                let songs = inner.with_min_y(inner.bottom() - ROW);
                Some((songs, area.with_max_y(songs.top())))
            }
        }
    }
}

/// Draws the songs of `rect`; `total` counts those that aren't in `songs` too.
pub fn paint(ui: &Ui, cache: &mut ArtworkCache, rect: Rect, plan: Plan, songs: &[Next<'_>], total: usize) {
    match plan {
        Plan::Panel => {
            ui.painter().rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(8, 7, 16, 235));
            list(ui, cache, rect.shrink(space::M), songs, total, palette::text_dim());
        }
        Plan::Board => board(ui, cache, rect, songs, total),
        Plan::Row => row(ui, cache, rect, songs, total),
    }
}

fn title(ui: &Ui, at: egui::Pos2) {
    let font = theme::strong(theme::size::LABEL);
    ui.painter().text(at, Align2::LEFT_CENTER, tr("Up next"), font, campfire::HOST);
}

fn empty(ui: &Ui, rect: Rect, color: Color32) {
    let font = theme::regular(theme::size::CAPTION);
    let text = tr("Nothing yet. The songs added to the queue show here.").to_owned();
    let text = ui.painter().layout(text, font, color, rect.width());
    ui.painter().galley(rect.min, text, color);
}

/// One under the other: as many as fit, then how many more.
fn list(ui: &Ui, cache: &mut ArtworkCache, rect: Rect, songs: &[Next<'_>], total: usize, soft: Color32) {
    const HEIGHT: f32 = 50.0;
    title(ui, pos2(rect.left(), rect.top() + 9.0));
    let rows = rect.with_min_y(rect.top() + 28.0);
    if songs.is_empty() {
        return empty(ui, rows, soft);
    }
    let fit = |height: f32| ((height / HEIGHT).floor() as usize).min(songs.len());
    let shown = if total > fit(rows.height()) { fit(rows.height() - 22.0) } else { songs.len() };
    for (n, song) in songs.iter().take(shown).enumerate() {
        let top = rows.top() + n as f32 * HEIGHT;
        let cover = Rect::from_min_size(pos2(rows.left(), top + 4.0), Vec2::splat(40.0));
        art::paint(ui, cache, cover, &song.track.thumbnails, 0, &song.track.title);
        let (x, y) = (cover.right() + 10.0, cover.center().y);
        words(ui, pos2(x, y), rows.right() - x, song, soft);
    }
    if total > shown {
        let text = more(total - shown);
        let at = pos2(rows.left(), rows.top() + shown as f32 * HEIGHT + 12.0);
        ui.painter().text(at, Align2::LEFT_CENTER, text, theme::regular(theme::size::CAPTION), soft);
    }
}

fn more(count: usize) -> String {
    trf("and {count} more", &[("count", &count.to_string())])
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

/// Planks nailed on two posts.
fn board(ui: &Ui, cache: &mut ArtworkCache, rect: Rect, songs: &[Next<'_>], total: usize) {
    let p = ui.painter();
    let ink = |c: u32| Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8);
    let rect = Rect::from_min_max(pos2(rect.left(), rect.top() + rect.height() * 0.10), rect.max);
    for x in [rect.left() + 22.0, rect.right() - 34.0] {
        let post = Rect::from_min_max(pos2(x, rect.top() - 12.0), pos2(x + 12.0, rect.bottom()));
        p.rect_filled(post, 0.0, ink(0x46291A));
        p.rect_filled(post.with_max_x(x + 4.0), 0.0, ink(0x6B452B));
    }
    let planks = rect.with_max_y(rect.bottom() - 34.0);
    p.rect_filled(planks.translate(vec2(0.0, 6.0)), 0.0, ink(0x100E1A));
    p.rect_filled(planks, 0.0, ink(0x3A2417));
    // The frame, its corners cut as everything here.
    p.rect_filled(planks.expand2(vec2(4.0, -4.0)), 0.0, ink(0x6B452B));
    p.rect_filled(planks, 0.0, ink(0x6B452B));
    p.rect_filled(planks.with_max_y(planks.top() + 4.0), 0.0, ink(0xA0714A));
    let inside = planks.shrink(8.0);
    p.rect_filled(inside, 0.0, ink(0x3A2417));
    let mut y = inside.top() + 34.0;
    while y < inside.bottom() {
        p.rect_filled(Rect::from_min_size(pos2(inside.left(), y), vec2(inside.width(), 2.0)), 0.0, ink(0x2A190F));
        y += 50.0;
    }
    for (x, y) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
        let at = planks.min + vec2(x * (planks.width() - 6.0), y * (planks.height() - 6.0));
        p.rect_filled(Rect::from_min_size(at, Vec2::splat(6.0)), 0.0, ink(0xDDB27C));
    }
    list(ui, cache, inside.shrink2(vec2(8.0, 6.0)), songs, total, ink(0xD9BE9C));
}

/// Side by side: as many as fit, then how many more.
fn row(ui: &Ui, cache: &mut ArtworkCache, rect: Rect, songs: &[Next<'_>], total: usize) {
    ui.painter().rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(8, 7, 16, 235));
    let inside = rect.shrink2(vec2(space::M, 8.0));
    title(ui, pos2(inside.left(), inside.top() + 7.0));
    let cards = inside.with_min_y(inside.top() + 22.0);
    if songs.is_empty() {
        return empty(ui, cards, palette::text_dim());
    }
    let count = ((cards.width() / 178.0).floor() as usize).clamp(1, songs.len());
    let width = (cards.width() / count as f32).min(230.0);
    for (n, song) in songs.iter().take(count).enumerate() {
        let left = cards.left() + n as f32 * width;
        let cover = Rect::from_min_size(pos2(left, cards.top()), Vec2::splat(cards.height()));
        art::paint(ui, cache, cover, &song.track.thumbnails, 0, &song.track.title);
        let x = cover.right() + 8.0;
        words(ui, pos2(x, cover.center().y), left + width - 12.0 - x, song, palette::text_dim());
    }
    if total > count {
        let at = pos2(inside.right(), inside.top() + 7.0);
        let font = theme::regular(theme::size::CAPTION);
        ui.painter().text(at, Align2::RIGHT_CENTER, more(total - count), font, palette::text_dim());
    }
}
