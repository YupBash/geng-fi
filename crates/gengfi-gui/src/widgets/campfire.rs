//! The listening room's picture: everybody's profile photo around a camp fire,
//! at night, in big pixels.

use crate::artwork::ArtworkCache;
use crate::i18n::tr;
use crate::theme::{self, space};
use crate::widgets::{art, common};
use egui::{Align2, Color32, Rect, Ui, Vec2, pos2, vec2};
use gengfi_model::Thumbnail;

const SKY: Color32 = Color32::from_rgb(0x0B, 0x0A, 0x18);
const TREES: Color32 = Color32::from_rgb(0x14, 0x15, 0x26);
const GROUND: Color32 = Color32::from_rgb(0x1A, 0x1A, 0x2C);
const STAR: Color32 = Color32::from_rgb(0x8A, 0x86, 0xA8);
const MOON: Color32 = Color32::from_rgb(0xF2, 0xE6, 0xBC);
const LOG: Color32 = Color32::from_rgb(0x5A, 0x3A, 0x24);
const LOG_LIGHT: Color32 = Color32::from_rgb(0x7A, 0x52, 0x33);
const FLAME: [Color32; 3] =
    [Color32::from_rgb(0xD9, 0x4E, 0x2A), Color32::from_rgb(0xFA, 0x96, 0x42), Color32::from_rgb(0xFF, 0xD4, 0x79)];
/// The host's name and frame.
pub const HOST: Color32 = FLAME[2];
/// Where the ground starts, from the top.
const HORIZON: f32 = 0.44;
/// How often the fire moves, in ms.
pub const FRAME_MS: u64 = 140;

/// Someone in the room.
pub struct Person<'a> {
    pub name: &'a str,
    pub photo: Option<&'a str>,
}

/// Where everybody sits: the host's photo, the guests', and their side.
struct Seats {
    host: Rect,
    guests: Vec<Rect>,
    fire: Rect,
}

/// A photo with the log under it and the name.
fn tile(photo: Rect) -> Rect {
    let side = photo.width();
    Rect::from_min_max(photo.min - vec2(12.0, 4.0), photo.max + vec2(12.0, if side > 60.0 { 40.0 } else { 28.0 }))
}

/// Seats `guests` people in `area` around the fire: as big as they fit.
fn seats(area: Rect, guests: usize) -> Seats {
    let mut found = None;
    for side in [64.0f32, 56.0, 48.0, 42.0, 36.0, 30.0, 26.0, 22.0, 18.0] {
        let seats = seats_of(area, guests, side);
        let tiles: Vec<Rect> = seats.guests.iter().chain([&seats.host]).map(|r| tile(*r)).collect();
        let free = |i: usize| {
            area.contains_rect(tiles[i])
                && !tiles[i].intersects(seats.fire)
                && tiles[..i].iter().all(|t| !t.intersects(tiles[i]))
        };
        let fits = (0..tiles.len()).all(free);
        found = Some(seats);
        if fits {
            break;
        }
    }
    found.unwrap_or_else(|| seats_of(area, guests, 18.0))
}

fn seats_of(area: Rect, guests: usize, side: f32) -> Seats {
    let big = side * 1.5;
    let center = pos2(area.center().x, area.top() + area.height() * if guests > 8 { 0.58 } else { 0.66 });
    let fire = Rect::from_center_size(center, Vec2::splat((side * 1.1).max(48.0)));
    // The host behind the fire, facing everybody.
    let host = Rect::from_center_size(pos2(center.x, fire.top() - 42.0 - big / 2.0), Vec2::splat(big));
    let reach = vec2(
        (area.width() / 2.0 - side / 2.0 - 14.0).min(area.height() * 0.95),
        (area.bottom() - center.y - side / 2.0 - 30.0).max(0.0),
    );
    // Clockwise from the host's side; nobody sits where the host is.
    let gap = if guests <= 2 { 90.0 } else { 62.0 };
    let at = |degrees: f32| center + vec2(degrees.to_radians().cos() * reach.x, degrees.to_radians().sin() * reach.y);
    // As far from each other along the circle, which is wider than high.
    let steps: Vec<egui::Pos2> = (0..=180).map(|i| at(270.0 + gap + i as f32 / 180.0 * (360.0 - 2.0 * gap))).collect();
    let length: f32 = steps.windows(2).map(|w| w[0].distance(w[1])).sum();
    let place = |share: f32| {
        let mut left = length * share;
        for w in steps.windows(2) {
            let step = w[0].distance(w[1]);
            if left <= step {
                return w[0] + (w[1] - w[0]) * (left / step.max(0.001));
            }
            left -= step;
        }
        steps[steps.len() - 1]
    };
    let guests = (0..guests)
        .map(|i| {
            let share = if guests == 1 { 0.0 } else { i as f32 / (guests - 1) as f32 };
            Rect::from_center_size(place(share), Vec2::splat(side))
        })
        .collect();
    Seats { host, guests, fire }
}

/// Draws the room in `rect`; people sit in `area`, the part nothing covers.
/// `beat` moves the fire: a count of [`FRAME_MS`].
pub fn paint(
    ui: &Ui,
    cache: &mut ArtworkCache,
    rect: Rect,
    area: Rect,
    host: &Person<'_>,
    guests: &[Person<'_>],
    beat: u64,
) {
    if !ui.is_rect_visible(rect) {
        return;
    }
    let seats = seats(area.shrink(6.0), guests.len());
    let px = (rect.height() / 150.0).round().clamp(2.0, 6.0);
    scenery(ui, rect, px);
    glow(ui, rect, seats.fire, px);
    // Those at the back first: a name may touch the seat behind.
    person(ui, cache, seats.host, host, true, px);
    let mut order: Vec<usize> = (0..guests.len()).collect();
    order.sort_by(|a, b| seats.guests[*a].top().total_cmp(&seats.guests[*b].top()));
    let mut fire_drawn = false;
    for i in order {
        if !fire_drawn && seats.guests[i].top() > seats.fire.top() {
            fire(ui, seats.fire, beat);
            fire_drawn = true;
        }
        person(ui, cache, seats.guests[i], &guests[i], false, px);
    }
    if !fire_drawn {
        fire(ui, seats.fire, beat);
    }
}

fn scenery(ui: &Ui, rect: Rect, px: f32) {
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let block = |x: f32, y: f32, w: f32, h: f32, color| {
        p.rect_filled(Rect::from_min_size(rect.min + vec2(x, y) * px, vec2(w, h) * px), 0.0, color);
    };
    let (w, h) = ((rect.width() / px).ceil(), (rect.height() / px).ceil());
    let horizon = (h * HORIZON).round();
    p.rect_filled(rect, 0.0, SKY);
    for i in 0..46u32 {
        let (x, y) = ((i * 73 + 11) % 331, (i * 37 + 5) % 61);
        let (x, y) = ((x as f32 / 331.0 * w).round(), (y as f32 / 61.0 * horizon * 0.8).round());
        // None on the moon.
        if x > w * 0.82 && x < w * 0.95 && y < 22.0 {
            continue;
        }
        block(x, y, 1.0, 1.0, if i % 5 == 0 { MOON } else { STAR.gamma_multiply(0.7) });
    }
    // A crescent, row by row: (start, width).
    let moon = [(3, 5), (1, 5), (0, 5), (0, 4), (0, 4), (0, 4), (0, 5), (1, 5), (3, 5)];
    for (row, (x, wide)) in moon.into_iter().enumerate() {
        block((w * 0.86).round() + x as f32, 8.0 + row as f32, wide as f32, 1.0, MOON);
    }
    // Pines of uneven heights.
    let mut x = -4.0;
    let mut n = 3u32;
    while x < w {
        n = (n * 29 + 7) % 97;
        let tall = 16.0 + (n % 17) as f32;
        let mut row = 0.0;
        while row < tall {
            // Branches in tiers, each wider than the one above.
            let half = (row / 5.0).floor() + (row % 8.0 / 2.0).floor();
            block(x + 7.0 - half, horizon - tall + row, half * 2.0 + 1.0, 2.0, TREES);
            row += 2.0;
        }
        x += 9.0 + (n % 6) as f32;
    }
    block(0.0, horizon, w, h - horizon, GROUND);
    // Tufts of grass.
    for i in 0..34u32 {
        let (x, y) = ((i * 59 + 17) % 317, (i * 43 + 9) % 71);
        let (x, y) = (x as f32 / 317.0 * w, horizon + 4.0 + y as f32 / 71.0 * (h - horizon - 6.0));
        block(x.round(), y.round(), 2.0, 1.0, Color32::from_rgb(0x26, 0x28, 0x3E));
    }
}

/// The light on the ground, in steps.
fn glow(ui: &Ui, rect: Rect, fire: Rect, px: f32) {
    let ground = Rect::from_min_max(pos2(rect.left(), rect.top() + rect.height() * HORIZON), rect.max);
    let p = ui.painter().with_clip_rect(ground.intersect(ui.clip_rect()));
    let step = px * 2.0;
    for (radius, alpha) in [(4.4, 14), (3.0, 18), (1.7, 24)] {
        let (rx, ry) = (fire.width() * radius, fire.width() * radius * 0.42);
        let rows = (ry / step) as i32;
        for row in -rows..=rows {
            let y = row as f32 * step;
            let half = ((1.0 - (y / ry).powi(2)).max(0.0).sqrt() * rx / step).round() * step;
            let line = Rect::from_min_size(pos2(fire.center().x - half, fire.bottom() + y), vec2(half * 2.0, step));
            p.rect_filled(line, 0.0, Color32::from_rgba_unmultiplied(0xFA, 0x96, 0x42, alpha));
        }
    }
}

/// The fire: flames of a few shapes, taken in turn, on two logs.
fn fire(ui: &Ui, rect: Rect, beat: u64) {
    let unit = rect.width() / 16.0;
    let block = |x: f32, y: f32, w: f32, h: f32, color| {
        ui.painter().rect_filled(Rect::from_min_size(rect.min + vec2(x, y) * unit, vec2(w, h) * unit), 0.0, color);
    };
    // Height of each column, from the ground up, for the three colours.
    const SHAPES: [[[u8; 8]; 3]; 3] = [
        [[3, 6, 9, 13, 11, 8, 6, 3], [0, 3, 6, 9, 8, 5, 2, 0], [0, 0, 3, 5, 4, 2, 0, 0]],
        [[4, 7, 11, 10, 13, 9, 5, 2], [0, 4, 7, 7, 9, 6, 2, 0], [0, 0, 3, 4, 5, 3, 0, 0]],
        [[2, 5, 8, 11, 12, 10, 7, 4], [0, 2, 5, 8, 8, 7, 4, 0], [0, 0, 2, 5, 5, 3, 0, 0]],
    ];
    let shape = &SHAPES[(beat % 3) as usize];
    for (columns, color) in shape.iter().zip(FLAME) {
        for (n, tall) in columns.iter().enumerate() {
            let tall = f32::from(*tall);
            block(n as f32 * 2.0, 13.0 - tall, 2.0, tall, color);
        }
    }
    // Sparks.
    for i in 0..3u64 {
        let age = (beat + i * 5) % 14;
        block(5.0 + i as f32 * 3.0, 1.0 - age as f32, 0.7, 0.7, FLAME[1].gamma_multiply(1.0 - age as f32 / 14.0));
    }
    block(-1.0, 13.0, 18.0, 2.0, LOG);
    block(1.0, 12.0, 14.0, 1.5, LOG_LIGHT);
}

/// A photo in a pixel frame, on its log, and the name.
fn person(ui: &Ui, cache: &mut ArtworkCache, photo: Rect, person: &Person<'_>, host: bool, px: f32) {
    let p = ui.painter();
    let edge = px.min(4.0);
    let log = Rect::from_min_max(photo.left_bottom() + vec2(-8.0, -edge), photo.right_bottom() + vec2(8.0, edge * 1.5));
    p.rect_filled(log, 0.0, LOG);
    p.rect_filled(log.with_max_y(log.top() + edge), 0.0, LOG_LIGHT);
    // The frame leaves its corners out.
    let frame = if host { HOST } else { Color32::from_rgb(0xE8, 0xE4, 0xF2) };
    p.rect_filled(photo.expand2(vec2(edge, 0.0)), 0.0, frame);
    p.rect_filled(photo.expand2(vec2(0.0, edge)), 0.0, frame);
    match person.photo {
        Some(url) => {
            let side = photo.width() as u32;
            let photos = [Thumbnail { url: url.to_owned(), width: side, height: side }];
            art::paint(ui, cache, photo, &photos, 0, person.name);
        }
        None => {
            p.rect_filled(photo, 0.0, theme::placeholder_color(person.name));
            let initial: String = person.name.chars().take(1).flat_map(char::to_uppercase).collect();
            let font = theme::strong(theme::fonts::snap_coarse(photo.height() * 0.45));
            p.text(photo.center(), Align2::CENTER_CENTER, initial, font, Color32::WHITE);
        }
    }
    let top = log.bottom() + 2.0;
    let (font, color) = if host {
        (theme::strong(theme::size::SECTION), Color32::WHITE)
    } else {
        (theme::strong(theme::size::SECONDARY), Color32::from_rgb(0xE8, 0xE4, 0xF2))
    };
    let role = host.then(|| common::elided(ui, &format!(" ({})", tr("host")), font.clone(), HOST, 120.0));
    let room = if host { 220.0 } else { photo.width() + 24.0 };
    let name = common::elided(ui, person.name, font, color, room);
    let width = name.size().x + role.as_ref().map_or(0.0, |r| r.size().x);
    let at = pos2(photo.center().x - width / 2.0, top);
    let end = at + vec2(name.size().x, 0.0);
    // Readable over the fire's light and the trees.
    let back = Rect::from_min_size(at, vec2(width, name.size().y)).expand2(vec2(space::XS, 0.0));
    p.rect_filled(back, 0.0, Color32::from_black_alpha(150));
    p.galley(at, name, color);
    if let Some(role) = role {
        p.galley(end, role, HOST);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everybody_has_a_seat_however_many() {
        // A large window, a laptop's and the smallest one.
        for (w, h) in [(900.0, 620.0), (640.0, 520.0), (560.0, 400.0)] {
            let area = Rect::from_min_size(pos2(10.0, 20.0), vec2(w, h));
            for guests in 0..=12 {
                let s = seats(area, guests);
                assert_eq!(s.guests.len(), guests);
                let tiles: Vec<Rect> = s.guests.iter().chain([&s.host]).map(|r| tile(*r)).collect();
                for (i, t) in tiles.iter().enumerate() {
                    assert!(area.contains_rect(*t), "{guests} in {w}x{h}: {t:?}");
                    assert!(!t.intersects(s.fire), "{guests} in {w}x{h}: in the fire");
                    assert!(tiles[..i].iter().all(|o| !o.intersects(*t)), "{guests} in {w}x{h}: on each other");
                }
                assert!(s.guests.iter().all(|g| g.width() < s.host.width()), "the host is bigger");
            }
        }
    }
}
