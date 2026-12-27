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
const CLOUD: Color32 = Color32::from_rgb(0x34, 0x33, 0x52);
const CLOUD_DARK: Color32 = Color32::from_rgb(0x25, 0x24, 0x3E);
const LOG: Color32 = Color32::from_rgb(0x5A, 0x3A, 0x24);
const LOG_LIGHT: Color32 = Color32::from_rgb(0x7A, 0x52, 0x33);
const FLAME: [Color32; 3] =
    [Color32::from_rgb(0xD9, 0x4E, 0x2A), Color32::from_rgb(0xFA, 0x96, 0x42), Color32::from_rgb(0xFF, 0xD4, 0x79)];
/// The host's name and frame.
pub const HOST: Color32 = FLAME[2];
/// Where the ground starts, from the top.
const HORIZON: f32 = 0.42;
/// How much the ground is flattened by looking at it from the side.
const FLATTER: f32 = 0.5;
/// Half the thickness of a log, for a photo of 1.
const THICK: f32 = 0.17;
/// How often the fire moves, in ms.
pub const FRAME_MS: u64 = 140;

/// Someone in the room.
pub struct Person<'a> {
    pub name: &'a str,
    pub photo: Option<&'a str>,
    /// What this person just said.
    pub says: Option<Says<'a>>,
    /// The host handed them the music.
    pub leads: bool,
}

/// Where the picture put things.
pub struct Places {
    pub song: Rect,
    pub host: Rect,
    pub guests: Vec<Rect>,
}

/// What a bubble holds.
#[derive(Clone, Copy)]
pub enum Says<'a> {
    Words(&'a str),
    Reaction(Reaction),
}

/// A quick answer. It travels as one character of the chat, which every
/// version shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reaction {
    Heart,
    Star,
    Note,
}

impl Reaction {
    pub const ALL: [Reaction; 3] = [Reaction::Heart, Reaction::Star, Reaction::Note];

    pub fn text(self) -> &'static str {
        match self {
            Reaction::Heart => "♥",
            Reaction::Star => "★",
            Reaction::Note => "♪",
        }
    }

    pub fn read(text: &str) -> Option<Reaction> {
        Reaction::ALL.into_iter().find(|r| r.text() == text)
    }

    /// Draws it centred on `at`, `size` high.
    pub fn paint(self, painter: &egui::Painter, at: egui::Pos2, size: f32) {
        let (rows, color): (&[&str], _) = match self {
            Reaction::Heart => (&[".##.##.", "#######", "#######", ".#####.", "..###..", "...#..."], FLAME[0]),
            Reaction::Star => {
                (&["...#...", "...#...", "#######", ".#####.", "..###..", ".##.##.", "#.....#"], FLAME[2])
            }
            Reaction::Note => (
                &["..#####", "..#...#", "..#...#", "..#...#", ".##..##", "###.###", ".#...#."],
                Color32::from_rgb(0xC4, 0xB5, 0xFD),
            ),
        };
        let unit = size / 7.0;
        let from = at - vec2(7.0, rows.len() as f32) * unit / 2.0;
        sprite(painter, from, unit, rows, &[('#', color)]);
    }
}

/// The song playing, written in the sky.
pub struct Song<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub cover: &'a [Thumbnail],
    /// How far it is, from 0 to 1.
    pub progress: f32,
}

/// Draws `rows` of characters as squares of `unit`; `inks` gives the colour of
/// each character, the others are see-through.
fn sprite(p: &egui::Painter, from: egui::Pos2, unit: f32, rows: &[&str], inks: &[(char, Color32)]) {
    for (y, row) in rows.iter().enumerate() {
        let row = row.as_bytes();
        let mut x = 0;
        while x < row.len() {
            // Neighbours of one colour make one rectangle.
            let same = row[x..].iter().take_while(|c| **c == row[x]).count();
            if let Some((_, color)) = inks.iter().find(|(c, _)| *c == char::from(row[x])) {
                let at = from + vec2(x as f32, y as f32) * unit;
                p.rect_filled(Rect::from_min_size(at, vec2(same as f32, 1.0) * unit), 0.0, *color);
            }
            x += same;
        }
    }
}

/// Where everybody sits: the host's photo, the guests', and their side.
struct Seats {
    host: Rect,
    guests: Vec<Rect>,
    fire: Rect,
}

/// A log on the ground, turned as its place around the fire asks.
#[derive(Clone, Copy)]
struct Log {
    center: egui::Pos2,
    /// From the centre to the sawn end, the one nearer to us.
    axis: Vec2,
    /// Half its thickness.
    thick: f32,
}

impl Log {
    /// The log under `photo`, facing the fire: along the circle, seen from
    /// above at an angle.
    fn under(photo: Rect, fire: Rect) -> Log {
        // Not end on: the photo would hide all of it but a stump.
        const STEEPEST: f32 = 0.80;
        let side = photo.width();
        let thick = side * THICK;
        let center = pos2(photo.center().x, photo.bottom() + thick * 0.75);
        let from_fire = center - foot(fire);
        let ground = vec2(from_fire.x, from_fire.y / FLATTER);
        let seen = vec2(ground.y, -ground.x * FLATTER);
        let seen = if seen.x < 0.0 { -seen } else { seen };
        let mut axis = Vec2::angled(seen.angle().clamp(-STEEPEST, STEEPEST)) * side * 0.92;
        if axis.y < -0.5 {
            axis = -axis;
        }
        Log { center, axis, thick }
    }

    fn bounds(&self) -> Rect {
        let across = self.axis.normalized().rot90().abs() * self.thick;
        Rect::from_center_size(self.center, (self.axis.abs() + across) * 2.0)
    }

    /// Bark, and the sawn end with its rings, square by square.
    fn paint(&self, p: &egui::Painter) {
        let ink = |c: u32| Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8);
        let unit = self.thick / 4.0;
        let (along, half) = (self.axis.normalized(), self.axis.length() / unit);
        // Across the trunk, the light coming from above.
        let across = if along.x < 0.0 { -along.rot90() } else { along.rot90() };
        let color = |x: f32, y: f32| -> Option<Color32> {
            let at = vec2(x, y);
            let (u, v) = (at.dot(along), at.dot(across) * if across.y > 0.0 { 1.0 } else { -1.0 });
            let from_end = |u: f32| ((u / 2.4).powi(2) + (v / 4.0).powi(2)).sqrt();
            let end = from_end(u - (half - 2.4));
            if end <= 1.0 {
                // The rings.
                return Some(ink(match end {
                    e if e > 0.80 => 0x8A5C38,
                    e if e > 0.52 => 0xDDB27C,
                    e if e > 0.28 => 0xB98850,
                    _ => 0xEBC896,
                }));
            }
            let trunk = v.abs() <= 4.0 && u.abs() <= half - 2.4 || from_end(u + half - 2.4) <= 1.0;
            if !trunk {
                return None;
            }
            // Cracks run along the bark.
            let (piece, line) = (((u + half) / 4.0).floor() as i32, (v + 4.0).floor() as i32);
            let crack = (3..=5).contains(&line) && (piece * 5 + line * 3) % 7 < 2;
            let moss = v < -1.8 && (-half + 2.0..-half + 7.0).contains(&u);
            Some(ink(match v {
                _ if moss => 0x4F7A4A,
                _ if crack => 0x4B2D1B,
                v if v < -2.6 => 0xA0714A,
                v if v < -1.4 => 0x85592F,
                v if v > 2.2 => 0x46291A,
                _ => 0x6B452B,
            }))
        };
        let size = self.bounds().size() / unit / 2.0;
        let (w, h) = (size.x.ceil() as i32 + 1, size.y.ceil() as i32 + 1);
        let run = |x: i32, y: i32, long: i32, color| {
            let from = self.center + vec2(x as f32, y as f32) * unit;
            p.rect_filled(Rect::from_min_size(from, vec2(long as f32, 1.0) * unit), 0.0, color);
        };
        for shadow in [true, false] {
            for y in -h..=h {
                let mut x = -w;
                while x <= w {
                    let here = |x: i32| color(x as f32 + 0.5, y as f32 + 0.5);
                    let Some(ink) = here(x) else {
                        x += 1;
                        continue;
                    };
                    let mut long = 1;
                    while here(x + long).is_some_and(|c| shadow || c == ink) {
                        long += 1;
                    }
                    if shadow {
                        run(x, y + 1, long, Color32::from_rgb(0x10, 0x0E, 0x1A));
                    } else {
                        run(x, y, long, ink);
                    }
                    x += long;
                }
            }
        }
    }
}

/// Height of the host's name, above the photo: under it, it would hide the fire.
const HOST_NAME: f32 = 30.0;

/// A photo with the log under it and the name.
fn tile(photo: Rect, fire: Rect, host: bool) -> Rect {
    let log = Log::under(photo, fire).bounds();
    let all = photo.expand(4.0).union(log);
    let (above, below, least) = if host { (HOST_NAME, 0.0, 84.0) } else { (0.0, 20.0, photo.width() / 2.0 + 12.0) };
    let wide = (all.width() / 2.0).max(least);
    let (left, right) = (photo.center().x - wide, photo.center().x + wide);
    Rect::from_x_y_ranges(left..=right, all.top() - above..=log.bottom() + below)
}

/// Where the fire touches the ground: the middle of the circle.
fn foot(fire: Rect) -> egui::Pos2 {
    pos2(fire.center().x, fire.bottom() - fire.height() * 0.2)
}

/// How people are placed: in front of the fire, all around it, or in two rows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Plan {
    Front,
    Around,
    Rows,
    /// Two rows, the outer one all around: for small windows.
    Packed,
}

/// Seats `guests` people in `area` around the fire: as big as they fit, on the
/// grass (it starts at `ground`), and none in `sky`.
fn seats(area: Rect, sky: Rect, ground: f32, guests: usize) -> Seats {
    let fits = |seats: &Seats| {
        let photos = seats.guests.iter().map(|r| (*r, false)).chain([(seats.host, true)]);
        let tiles: Vec<Rect> = photos.clone().map(|(r, host)| tile(r, seats.fire, host)).collect();
        photos.clone().all(|(r, _)| Log::under(r, seats.fire).bounds().top() >= ground)
            && (0..tiles.len()).all(|i| {
                area.contains_rect(tiles[i])
                    && !tiles[i].intersects(seats.fire)
                    && !tiles[i].intersects(sky)
                    && tiles[..i].iter().all(|t| !t.intersects(tiles[i]))
            })
    };
    let plans: &[Plan] =
        if guests > 6 { &[Plan::Front, Plan::Around, Plan::Rows, Plan::Packed] } else { &[Plan::Front] };
    for side in (14..=64).rev().step_by(2) {
        // The fire where it looks best, or nearer to the trees to make room.
        for up in [0.62, 0.58, 0.54, 0.50] {
            for plan in plans {
                let seats = seats_of(area, ground, guests, side as f32, up, *plan);
                if fits(&seats) {
                    return seats;
                }
            }
        }
    }
    seats_of(area, ground, guests, 14.0, 0.5, Plan::Packed)
}

fn seats_of(area: Rect, ground: f32, guests: usize, side: f32, up: f32, plan: Plan) -> Seats {
    let big = side * 1.5;
    let size = (side * 1.1).max(48.0);
    // Room behind the fire for the host's log, on the grass too.
    let behind = big * THICK * 2.0 + 10.0;
    let top = (area.top() + area.height() * up - size / 2.0).max(ground + behind + 2.0);
    let fire = Rect::from_min_size(pos2(area.center().x - size / 2.0, top), Vec2::splat(size));
    let middle = foot(fire);
    // A photo whose log lies at `at`.
    let photo = |at: egui::Pos2, side: f32| {
        Rect::from_center_size(pos2(at.x, at.y - side * (0.5 + THICK * 0.75)), Vec2::splat(side))
    };
    let host = photo(pos2(middle.x, fire.top() - 8.0 - big * THICK), big);
    let reach_y = (area.bottom() - middle.y - side * THICK - 22.0).max(0.0);
    let reach_x = (area.width() / 2.0 - (side * 0.92).max(side / 2.0 + 12.0) - 4.0).min(reach_y / FLATTER * 1.25);
    let reach = vec2(reach_x, reach_y);
    let guests = match plan {
        Plan::Front => ring(middle, reach, guests, false),
        Plan::Around => ring(middle, reach, guests, true),
        Plan::Rows | Plan::Packed => {
            let inner = guests * 2 / 5;
            let nearer = vec2(reach.x * 0.66, reach.y - side * (1.0 + 2.0 * THICK) - 24.0);
            let mut all = ring(middle, nearer.max(Vec2::ZERO), inner, false);
            all.extend(ring(middle, reach, guests - inner, plan == Plan::Packed));
            all
        }
    };
    Seats { host, guests: guests.into_iter().map(|at| photo(at, side)).collect(), fire }
}

/// `count` places along a circle seen at an angle, as far from each other as
/// can be. Nobody sits level with the fire, where a log would be seen end on;
/// `back` allows the places on each side of the host.
fn ring(middle: egui::Pos2, reach: Vec2, count: usize, back: bool) -> Vec<egui::Pos2> {
    const LEVEL: i32 = 27;
    let first = if back { -52 } else { LEVEL };
    let at = |degrees: i32| {
        let angle = (degrees as f32).to_radians();
        middle + vec2(angle.cos() * reach.x, angle.sin() * reach.y)
    };
    let steps: Vec<(egui::Pos2, egui::Pos2)> = (first..180 - first)
        .filter(|d| !(-LEVEL..LEVEL).contains(d) && !(180 - LEVEL..180 + LEVEL).contains(d))
        .map(|d| (at(d), at(d + 1)))
        .collect();
    let length: f32 = steps.iter().map(|(a, b)| a.distance(*b)).sum();
    let place = |share: f32| {
        let mut left = length * share;
        for (a, b) in &steps {
            let step = a.distance(*b);
            if left <= step {
                return *a + (*b - *a) * (left / step.max(0.001));
            }
            left -= step;
        }
        steps.last().map_or(middle, |s| s.1)
    };
    (0..count).map(|i| place(if count == 1 { 0.0 } else { i as f32 / (count - 1) as f32 })).collect()
}

/// Draws the room in `rect`; people sit in `area`, the part nothing covers.
/// `beat` moves the fire: a count of [`FRAME_MS`]. Returns where things are.
#[allow(clippy::too_many_arguments)]
pub fn paint(
    ui: &Ui,
    cache: &mut ArtworkCache,
    rect: Rect,
    area: Rect,
    host: &Person<'_>,
    guests: &[Person<'_>],
    song: Option<&Song<'_>>,
    beat: u64,
) -> Places {
    let sky = song_place(area);
    let seats = seats(area.shrink(6.0), sky, rect.top() + rect.height() * HORIZON, guests.len());
    if !ui.is_rect_visible(rect) {
        return Places { song: sky, host: seats.host, guests: seats.guests };
    }
    let px = (rect.height() / 150.0).round().clamp(2.0, 6.0);
    scenery(ui, rect, px, beat);
    camp(ui, rect, area, px, beat);
    glow(ui, rect, seats.fire, px);
    song_cloud(ui, cache, sky, song);
    // Those at the back first: a name may touch the seat behind.
    person(ui, cache, seats.host, seats.fire, host, true, px);
    let mut order: Vec<usize> = (0..guests.len()).collect();
    order.sort_by(|a, b| seats.guests[*a].top().total_cmp(&seats.guests[*b].top()));
    let mut fire_drawn = false;
    for i in order {
        if !fire_drawn && seats.guests[i].top() > seats.fire.top() {
            fire(ui, seats.fire, beat);
            fire_drawn = true;
        }
        person(ui, cache, seats.guests[i], seats.fire, &guests[i], false, px);
    }
    if !fire_drawn {
        fire(ui, seats.fire, beat);
    }
    // Bubbles over everything else.
    for (photo, person) in seats.guests.iter().zip(guests).chain([(&seats.host, host)]) {
        if let Some(says) = person.says {
            let above = if std::ptr::eq(photo, &seats.host) { HOST_NAME } else { 0.0 };
            bubble(ui, area, photo.with_min_y(photo.top() - above), says);
        }
    }
    Places { song: sky, host: seats.host, guests: seats.guests }
}

/// Where the song is written: the top of the sky, as big as there is room.
fn song_place(area: Rect) -> Rect {
    if area.height() < 330.0 {
        // A small window: beside the host, who needs the height.
        let wide = (area.width() / 2.0 - 124.0).clamp(130.0, 250.0);
        return Rect::from_min_size(area.min + vec2(20.0, 16.0), vec2(wide, 56.0));
    }
    let high = if area.height() > 480.0 { 88.0 } else { 56.0 };
    let wide = (area.width() - 110.0).clamp(180.0, if high > 60.0 { 340.0 } else { 250.0 });
    let top = area.top() + if high > 60.0 { 22.0 } else { 12.0 };
    Rect::from_min_size(pos2(area.center().x - wide / 2.0, top), vec2(wide, high))
}

/// A cloud with the cover, the title, the artist and how far the song is.
fn song_cloud(ui: &Ui, cache: &mut ArtworkCache, rect: Rect, song: Option<&Song<'_>>) {
    let p = ui.painter();
    let step = 6.0;
    // Bumps above and below, then the body, whose corners are cut in steps.
    let part = |x: f32, y: f32, w: f32, h: f32, color| {
        let from = rect.min + vec2(rect.width() * x, y);
        p.rect_filled(Rect::from_min_size(from, vec2(rect.width() * w, h)), 0.0, color);
    };
    let high = rect.height();
    part(0.10, high, 0.26, step, CLOUD_DARK);
    part(0.48, high, 0.38, step, CLOUD_DARK);
    part(0.16, -step, 0.30, step, CLOUD);
    part(0.22, -2.0 * step, 0.15, step, CLOUD);
    part(0.54, -step, 0.26, step, CLOUD);
    p.rect_filled(rect.expand2(vec2(2.0 * step, -2.0 * step)), 0.0, CLOUD);
    p.rect_filled(rect.expand2(vec2(step, -step)), 0.0, CLOUD);
    p.rect_filled(rect, 0.0, CLOUD);
    p.rect_filled(rect.with_min_y(rect.bottom() - step), 0.0, CLOUD_DARK);
    let inside = rect.shrink2(vec2(8.0, 10.0));
    let Some(song) = song else {
        let font = theme::strong(theme::size::LABEL);
        p.text(rect.center(), Align2::CENTER_CENTER, tr("Nothing is playing"), font, Color32::WHITE);
        return;
    };
    let side = inside.height() - step;
    let cover = Rect::from_min_size(inside.min, Vec2::splat(side));
    art::paint(ui, cache, cover, song.cover, 0, song.title);
    let (x, room) = (cover.right() + 12.0, inside.right() - cover.right() - 12.0);
    let tall = high > 60.0;
    let (big, small) =
        if tall { (theme::size::SECTION, theme::size::SECONDARY) } else { (theme::size::LABEL, theme::size::CAPTION) };
    let y = cover.top() + side * 0.24;
    common::paint_elided(ui, pos2(x, y), song.title, theme::strong(big), Color32::WHITE, room);
    let soft = Color32::from_rgb(0xC9, 0xC6, 0xDE);
    let y = cover.top() + side * if tall { 0.60 } else { 0.72 };
    common::paint_elided(ui, pos2(x, y), song.artist, theme::regular(small), soft, room);
    if tall {
        let line = Rect::from_min_size(pos2(x, cover.bottom() - 6.0), vec2(room, 4.0));
        p.rect_filled(line, 0.0, CLOUD_DARK);
        let done = (room * song.progress.clamp(0.0, 1.0) / 4.0).round() * 4.0;
        p.rect_filled(line.with_max_x(x + done), 0.0, HOST);
    }
}

/// What someone just said, above their photo.
fn bubble(ui: &Ui, area: Rect, photo: Rect, says: Says<'_>) {
    let p = ui.painter();
    let ink = Color32::from_rgb(0x14, 0x12, 0x20);
    let paper = Color32::from_rgb(0xF4, 0xF1, 0xFA);
    let words = match says {
        Says::Words(text) => Some(common::elided(ui, text, theme::strong(theme::size::SECONDARY), ink, 190.0)),
        Says::Reaction(_) => None,
    };
    let size = words.as_ref().map_or(vec2(26.0, 24.0), |g| g.size()) + vec2(16.0, 10.0);
    let mut rect = Rect::from_center_size(pos2(photo.center().x, photo.top() - 12.0 - size.y / 2.0), size);
    let (left, right) = (area.left() + 6.0, area.right() - 6.0);
    rect = rect.translate(vec2((left - rect.left()).max(0.0) - (rect.right() - right).max(0.0), 0.0));
    p.rect_filled(rect.expand2(vec2(3.0, -3.0)), 0.0, paper);
    p.rect_filled(rect, 0.0, paper);
    let tip = pos2(photo.center().x, rect.bottom());
    p.rect_filled(Rect::from_min_size(tip - vec2(6.0, 0.0), vec2(9.0, 3.0)), 0.0, paper);
    p.rect_filled(Rect::from_min_size(tip - vec2(6.0, -3.0), vec2(4.0, 3.0)), 0.0, paper);
    match (words, says) {
        (Some(text), _) => {
            p.galley(rect.center() - text.size() / 2.0, text, ink);
        }
        (None, Says::Reaction(reaction)) => reaction.paint(p, rect.center(), 22.0),
        (None, Says::Words(_)) => {}
    }
}

/// The camp: tents under a string of lights, and what lies around.
fn camp(ui: &Ui, rect: Rect, area: Rect, px: f32, beat: u64) {
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let ground = rect.top() + rect.height() * HORIZON;
    let across = |x: f32| area.left() + area.width() * x;
    // Tents, their feet on the grass.
    let tall = (area.width() / px * 0.13).clamp(14.0, 26.0).round();
    let foot = ground + 7.0 * px;
    tent(&p, pos2(across(0.21), foot), px, tall, [0x4F7A5A, 0x36573F, 0x24402D], true);
    tent(&p, pos2(across(0.80), foot + 2.0 * px), px, tall - 2.0, [0xA85A3C, 0x7C3F2A, 0x4E2619], false);

    // The string of lights hangs between two poles.
    let (from, to) = (across(0.05), across(0.95));
    let top = ground - (tall + 9.0) * px;
    let cord = Color32::from_rgb(0x3A, 0x36, 0x52);
    for x in [from, to] {
        p.rect_filled(Rect::from_min_max(pos2(x, top), pos2(x + px, foot)), 0.0, LOG);
    }
    let count = ((to - from) / px) as i32;
    for i in 0..count {
        // Three sags from pole to pole.
        let share = i as f32 / count as f32 * 3.0;
        let sag = (share.fract() * std::f32::consts::PI).sin() * 7.0;
        let at = pos2(from + i as f32 * px, top + sag.round() * px);
        p.rect_filled(Rect::from_min_size(at, Vec2::splat(px)), 0.0, cord);
        if i % 9 == 5 {
            let lit = !(beat / 6 + (i / 9) as u64).is_multiple_of(5);
            let color = if lit { FLAME[2] } else { FLAME[1].gamma_multiply(0.6) };
            let lamp = Rect::from_min_size(at + vec2(0.0, px), vec2(px, px * 2.0));
            p.rect_filled(lamp.expand(px * 1.5), 0.0, FLAME[1].gamma_multiply(0.10));
            p.rect_filled(lamp, 0.0, color);
        }
    }

    let ink = |c: u32| Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8);
    let floor = |y: f32| ground + (rect.bottom() - ground) * y;
    // A guitar leaning on the first tent, a lantern by the other one.
    let guitar = ["....#", "....o", "...o.", "...o.", "..o..", ".##..", "####.", "#k##.", "####.", ".##.."];
    let inks = [('#', ink(0xB8733A)), ('o', ink(0x6B4427)), ('k', ink(0x2A1A10))];
    sprite(&p, pos2(across(0.21) + (tall + 3.0) * px, foot - 9.0 * px), px, &guitar, &inks);
    let lantern = [".kk.", "k..k", "kkkk", "kyyk", "kyyk", "kkkk"];
    let at = pos2(across(0.80) - (tall + 7.0) * px, foot - 3.0 * px);
    p.rect_filled(Rect::from_min_size(at, vec2(4.0, 6.0) * px).expand(px * 3.0), 0.0, FLAME[1].gamma_multiply(0.10));
    sprite(&p, at, px, &lantern, &[('k', ink(0x4A4660)), ('y', FLAME[2])]);
    // Bushes, stones and mushrooms, away from the seats.
    let bush = ["...##...", ".######.", "##g###g#", "########"];
    let stone = [".###.", "#####", "#ddd#"];
    let mushroom = [".rr.", "rwrr", ".ss.", ".ss."];
    let greens = [('#', ink(0x22392E)), ('g', ink(0x2F4E3D))];
    let greys = [('#', ink(0x3C3C52)), ('d', ink(0x2C2C40))];
    let reds = [('r', ink(0xB5483A)), ('w', ink(0xE8D9CC)), ('s', ink(0xBFAF9C))];
    for (x, y) in [(0.02, 0.10), (0.43, 0.02), (0.60, 0.03), (0.93, 0.12)] {
        sprite(&p, pos2(across(x), floor(y) - 2.0 * px), px, &bush, &greens);
    }
    for (x, y) in [(0.33, 0.93), (0.71, 0.90), (0.03, 0.66)] {
        sprite(&p, pos2(across(x), floor(y) - 2.0 * px), px, &stone, &greys);
    }
    for (x, y) in [(0.05, 0.92), (0.09, 0.95), (0.95, 0.84)] {
        sprite(&p, pos2(across(x), floor(y) - 4.0 * px), px, &mushroom, &reds);
    }
}

/// A tent `tall` squares high standing on `foot`, open in front.
fn tent(p: &egui::Painter, foot: egui::Pos2, px: f32, tall: f32, [light, dark, inside]: [u32; 3], lamp: bool) {
    let ink = |c: u32| Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8);
    let row = |y: f32, from: f32, to: f32, color| {
        let at = pos2(foot.x + from * px, foot.y - (tall - y) * px);
        p.rect_filled(Rect::from_min_size(at, vec2((to - from) * px, px)), 0.0, color);
    };
    for i in 0..tall as i32 {
        let y = i as f32;
        let half = (y * 0.95).round() + 1.0;
        row(y, -half, 0.0, ink(light));
        row(y, 0.0, half, ink(dark));
        // The seams, and the opening.
        row(y, -half, -half + 1.0, ink(dark));
        let open = ((y - tall * 0.32) * 0.5).round();
        if open > 0.0 {
            row(y, -open, open, ink(inside));
            if lamp && y > tall * 0.6 {
                row(y, -open + 1.0, open - 1.0, FLAME[1].gamma_multiply(0.55));
            }
        }
    }
    // The pole's end, and the pegs.
    row(-1.0, -0.5, 0.5, LOG_LIGHT);
    row(tall - 1.0, -tall - 2.0, -tall, LOG_LIGHT);
    row(tall - 1.0, tall, tall + 2.0, LOG_LIGHT);
}

fn scenery(ui: &Ui, rect: Rect, px: f32, beat: u64) {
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
    // Clouds going by, slowly.
    for (start, y, wide) in [(20.0, 0.10, 26.0), (150.0, 0.24, 18.0), (260.0, 0.05, 20.0)] {
        let x = (start + (beat / 12) as f32) % (w + wide) - wide;
        let y = (horizon * y).round();
        let faint = CLOUD.gamma_multiply(0.45);
        block(x + 5.0, y, wide - 12.0, 2.0, faint);
        block(x, y + 2.0, wide, 2.0, faint);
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
fn person(ui: &Ui, cache: &mut ArtworkCache, photo: Rect, fire: Rect, person: &Person<'_>, host: bool, px: f32) {
    let p = ui.painter();
    let edge = px.min(4.0);
    let log = Log::under(photo, fire);
    log.paint(p);
    // The frame leaves its corners out.
    let frame = if host || person.leads { HOST } else { Color32::from_rgb(0xE8, 0xE4, 0xF2) };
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
    if person.leads {
        // Whose music it is.
        let side = (photo.width() * 0.4).clamp(16.0, 26.0);
        let mark = Rect::from_center_size(photo.right_top(), Vec2::splat(side));
        p.rect_filled(mark.expand(2.0), 0.0, HOST);
        p.rect_filled(mark, 0.0, Color32::from_rgb(0x1A, 0x16, 0x2C));
        Reaction::Note.paint(p, mark.center(), side * 0.75);
    }
    let top = if host { photo.top() - HOST_NAME } else { log.bounds().bottom() + 4.0 };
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
                let sky = song_place(area);
                let ground = area.top() + h * HORIZON;
                let s = seats(area, sky, ground, guests);
                assert_eq!(s.guests.len(), guests);
                let tiles: Vec<Rect> =
                    s.guests.iter().map(|r| tile(*r, s.fire, false)).chain([tile(s.host, s.fire, true)]).collect();
                for photo in s.guests.iter().chain([&s.host]) {
                    let log = Log::under(*photo, s.fire);
                    assert!(log.bounds().top() >= ground, "{guests} in {w}x{h}: a log in the air");
                    // Square to the way to the fire, on the ground.
                    let way = log.center - foot(s.fire);
                    let (way, lies) = (vec2(way.x, way.y / FLATTER), vec2(log.axis.x, log.axis.y / FLATTER));
                    let cos = way.normalized().dot(lies.normalized()).abs();
                    assert!(cos < 0.2, "{guests} in {w}x{h}: {cos} off the fire");
                }
                for (i, t) in tiles.iter().enumerate() {
                    assert!(area.contains_rect(*t), "{guests} in {w}x{h}: {t:?}");
                    assert!(!t.intersects(sky), "{guests} in {w}x{h}: in the sky");
                    assert!(!t.intersects(s.fire), "{guests} in {w}x{h}: in the fire");
                    assert!(tiles[..i].iter().all(|o| !o.intersects(*t)), "{guests} in {w}x{h}: on each other");
                }
                assert!(s.guests.iter().all(|g| g.width() < s.host.width()), "the host is bigger");
            }
        }
    }

    #[test]
    fn a_small_window_keeps_faces_large_enough() {
        // What is left for the camp when the chat goes under it.
        let area = Rect::from_min_size(pos2(6.0, 6.0), vec2(580.0, 240.0));
        let (sky, ground) = (song_place(area), area.top() + area.height() * HORIZON);
        for guests in 0..=6 {
            let s = seats(area, sky, ground, guests);
            assert!(s.host.width() >= 30.0, "{guests}: {}", s.host.width());
            assert!(!tile(s.host, s.fire, true).intersects(sky), "{guests}: on the cloud");
            let tiles: Vec<Rect> = s.guests.iter().map(|r| tile(*r, s.fire, false)).collect();
            assert!((0..guests).all(|i| tiles[..i].iter().all(|t| !t.intersects(tiles[i]))), "{guests}: on each other");
        }
    }

    #[test]
    fn a_reaction_is_one_character_of_the_chat() {
        for r in Reaction::ALL {
            assert_eq!(Reaction::read(r.text()), Some(r));
            assert_eq!(r.text().chars().count(), 1);
        }
        assert_eq!(Reaction::read("♥♥"), None);
    }

    #[test]
    fn logs_face_the_fire() {
        let fire = Rect::from_center_size(pos2(400.0, 300.0), Vec2::splat(60.0));
        let slope = |x: f32, y: f32| {
            let axis = Log::under(Rect::from_center_size(pos2(x, y), Vec2::splat(50.0)), fire).axis;
            axis.y / axis.x
        };
        // Level behind and in front of it.
        assert!(slope(400.0, 150.0).abs() < 0.05 && slope(400.0, 450.0).abs() < 0.05);
        // Like the sides of a circle elsewhere: "/" or "\\", the same on both sides.
        for (y, sign) in [(200.0, 1.0), (400.0, -1.0)] {
            let (left, right) = (slope(150.0, y), slope(650.0, y));
            assert!(right * sign > 0.3, "{right}");
            assert!((left + right).abs() < 0.01, "{left} {right}");
        }
    }
}
