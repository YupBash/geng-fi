//! For tests: draws what the phone shows to PNG files, without a phone or a
//! graphics card, to look at the interface:
//!
//!   GENGFI_SHOTS=/some/folder cargo test -p gengfi-mobile shots -- --ignored

use crate::app::{Detail, DetailKey, LibTab, Loadable, Screen, Sheet};
use crate::net::Msg;
use crate::testing::Phone;
use egui::epaint::{ClippedPrimitive, ImageData, ImageDelta, Mesh, Primitive};
use egui::{Color32, ColorImage, TextureId, Vec2, vec2};
use gengfi_model::service::AuthStatus;
use gengfi_model::{
    AlbumRef, AlbumSummary, ArtistRef, LyricLine, Lyrics, MediaItem, PlaylistSummary, QueueItem, QueueSnapshot,
    SearchFilter, SearchResults, SearchSection, Shelf, Thumbnail, Track,
};
use std::collections::HashMap;
use std::sync::Arc;

/// Pixels per point of the pictures.
pub const PPP: f32 = 2.0;

/// The textures egui uploaded, as a graphics card would keep them.
#[derive(Default)]
pub struct Textures(HashMap<TextureId, ColorImage>);

impl Textures {
    pub fn set(&mut self, id: TextureId, delta: &ImageDelta) {
        let ImageData::Color(image) = &delta.image;
        let Some([x0, y0]) = delta.pos else {
            self.0.insert(id, (**image).clone());
            return;
        };
        let Some(whole) = self.0.get_mut(&id) else { return };
        let ([w, h], stride) = (image.size, whole.size[0]);
        for y in 0..h {
            let to = (y0 + y) * stride + x0;
            whole.pixels[to..to + w].copy_from_slice(&image.pixels[y * w..(y + 1) * w]);
        }
    }

    /// `primitives` drawn on a screen of `size` points.
    pub fn draw(&self, primitives: &[ClippedPrimitive], size: Vec2) -> image::RgbaImage {
        let (w, h) = ((size.x * PPP) as usize, (size.y * PPP) as usize);
        let mut out = vec![Color32::BLACK; w * h];
        for p in primitives {
            let Primitive::Mesh(mesh) = &p.primitive else { continue };
            let Some(texture) = self.0.get(&mesh.texture_id) else { continue };
            let clip = p.clip_rect * PPP;
            let limits = [
                clip.min.x.max(0.0).round() as usize,
                clip.min.y.max(0.0).round() as usize,
                (clip.max.x.max(0.0).round() as usize).min(w),
                (clip.max.y.max(0.0).round() as usize).min(h),
            ];
            fill(&mut out, w, limits, mesh, texture);
        }
        image::RgbaImage::from_fn(w as u32, h as u32, |x, y| {
            let c = out[y as usize * w + x as usize];
            image::Rgba([c.r(), c.g(), c.b(), 255])
        })
    }
}

fn fill(out: &mut [Color32], stride: usize, [x0, y0, x1, y1]: [usize; 4], mesh: &Mesh, texture: &ColorImage) {
    for triangle in mesh.indices.as_chunks::<3>().0 {
        let [a, b, c] = [0, 1, 2].map(|i| &mesh.vertices[triangle[i] as usize]);
        let [pa, pb, pc] = [a, b, c].map(|v| v.pos.to_vec2() * PPP);
        let area = (pb - pa).x * (pc - pa).y - (pb - pa).y * (pc - pa).x;
        if area.abs() < 1e-6 {
            continue;
        }
        let low = pa.min(pb).min(pc);
        let high = pa.max(pb).max(pc);
        for y in (low.y.floor().max(0.0) as usize).max(y0)..(high.y.ceil().max(0.0) as usize).min(y1) {
            for x in (low.x.floor().max(0.0) as usize).max(x0)..(high.x.ceil().max(0.0) as usize).min(x1) {
                let p = vec2(x as f32 + 0.5, y as f32 + 0.5);
                let side = |from: Vec2, to: Vec2| ((to - from).x * (p - from).y - (to - from).y * (p - from).x) / area;
                let (wa, wb, wc) = (side(pb, pc), side(pc, pa), side(pa, pb));
                if wa < 0.0 || wb < 0.0 || wc < 0.0 {
                    continue;
                }
                let uv = a.uv.to_vec2() * wa + b.uv.to_vec2() * wb + c.uv.to_vec2() * wc;
                let texel = sample(texture, uv);
                let at = &mut out[y * stride + x];
                let mut mixed = [0u8; 4];
                let alpha = {
                    let tint = f32::from(a.color.a()) * wa + f32::from(b.color.a()) * wb + f32::from(c.color.a()) * wc;
                    texel[3] * tint / 255.0
                };
                for (k, m) in mixed.iter_mut().enumerate().take(3) {
                    let tint = f32::from(a.color[k]) * wa + f32::from(b.color[k]) * wb + f32::from(c.color[k]) * wc;
                    *m = (texel[k] * tint / 255.0 + f32::from(at[k]) * (1.0 - alpha / 255.0)).clamp(0.0, 255.0) as u8;
                }
                *at = Color32::from_rgb(mixed[0], mixed[1], mixed[2]);
            }
        }
    }
}

/// The texture at `uv`, smoothed between its four nearest pixels.
fn sample(t: &ColorImage, uv: Vec2) -> [f32; 4] {
    let [w, h] = t.size;
    let (x, y) = ((uv.x * w as f32 - 0.5).max(0.0), (uv.y * h as f32 - 0.5).max(0.0));
    let (x0, y0) = ((x as usize).min(w - 1), (y as usize).min(h - 1));
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (x.fract(), y.fract());
    let at = |x: usize, y: usize| t.pixels[y * w + x];
    let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
    std::array::from_fn(|k| {
        let mix = |p: Color32, q: Color32| f32::from(p[k]) * (1.0 - fx) + f32::from(q[k]) * fx;
        mix(a, b) * (1.0 - fy) + mix(c, d) * fy
    })
}

const TITLES: [&str; 12] = [
    "Aerials",
    "Nuit blanche",
    "The Long Way Home from Everywhere We Went",
    "Paper Moons",
    "Été 91",
    "Glass Harbor",
    "Second Sun",
    "Low Tide",
    "Cinnamon",
    "Northbound",
    "Slow Machine",
    "Velvet Static",
];
const ARTISTS: [&str; 6] = ["Ada Lune", "The Quiet Hours", "Marlo", "Kestrel & Sons", "Ines Varga", "Harbour Lights"];

fn cover(i: usize) -> Vec<Thumbnail> {
    vec![Thumbnail { url: format!("made-up://{}", i % 12), width: 544, height: 544 }]
}

fn track(i: usize) -> Track {
    Track {
        video_id: format!("v{i}").into(),
        title: TITLES[i % 12].into(),
        duration_ms: Some(150_000 + i as u64 * 7_300),
        artists: vec![ArtistRef { name: ARTISTS[i % 6].into(), id: Some("UC1".into()) }],
        album: Some(AlbumRef { name: "Harbour Songs".into(), id: Some("MPRE1".into()) }),
        thumbnails: cover(i),
        ..Default::default()
    }
}

/// A made-up cover: two flat colors and a shape.
fn picture(i: usize, side: usize) -> ColorImage {
    const COLORS: [(u32, u32); 12] = [
        (0xD9482B, 0xF6D8A8),
        (0x1E4FA3, 0xF2C14E),
        (0x1F7A5C, 0xE8E4D0),
        (0xB23A6F, 0x2B1B3D),
        (0xF0A202, 0x202C59),
        (0x3C6E71, 0xD9D9D9),
        (0x7A2E8E, 0xF4B6C2),
        (0x0B7189, 0xF7F3E3),
        (0xA44A3F, 0xF19C79),
        (0x2D3142, 0xEF8354),
        (0x586F3D, 0xF5E663),
        (0x8C8C94, 0x1C1C20),
    ];
    let (ground, shape) = COLORS[i % 12];
    let half = side as f32 / 2.0;
    let pixels = (0..side * side).map(|n| {
        let (x, y) = ((n % side) as f32 / half - 1.0, (n / side) as f32 / half - 1.0);
        let inside = match i % 4 {
            0 => (x * x + y * y).sqrt() < 0.6,
            1 => y > x * 0.6,
            2 => (x.abs() + y.abs()) < 0.7,
            _ => ((y + 1.0) * 3.0) as i32 % 2 == 0,
        };
        crate::look::rgb(if inside { shape } else { ground })
    });
    ColorImage::new([side, side], pixels.collect())
}

/// A phone in use: signed in, a song playing, everything loaded.
fn in_use(size: Vec2) -> Phone {
    let mut phone = Phone::playing(track(0));
    phone.size = size;
    phone.start_drawing();
    let ctx = phone.ctx().clone();
    for i in 0..12 {
        for side in [128u32, 256, 544] {
            let image = picture(i, side as usize);
            let (ground, middle) = (image.pixels[0], image.pixels[image.pixels.len() / 2]);
            let mean = crate::views::lerp_color(ground, middle, 0.4);
            phone.app.art.apply(&ctx, format!("made-up://{i}"), side, Some((image, mean)));
        }
    }
    let app = &mut phone.app;
    app.auth = Some(AuthStatus { signed_in: true, ..Default::default() });
    if let Some(state) = app.state.as_mut() {
        state.position_ms = 71_000;
    }
    let songs = |from: usize| (from..from + 7).map(|i| MediaItem::Track(track(i))).collect();
    let shelf = |title: &str, from| Shelf { title: title.into(), items: songs(from), ..Default::default() };
    app.shelves =
        Loadable::Ready(Arc::new(vec![shelf("Listen again", 0), shelf("Mixed for you", 4), shelf("New releases", 8)]));
    let list = |i: usize| PlaylistSummary {
        id: format!("PL{i}").into(),
        title: ["Road trip", "Sleep", "Sunday cooking", "Deep focus", "Friday"][i % 5].into(),
        subtitle: Some(format!("{} songs", 12 + i * 9)),
        thumbnails: cover(i + 3),
        ..Default::default()
    };
    app.playlists = Loadable::Ready(Arc::new((0..5).map(list).collect()));
    let items = (0..20).map(|i| QueueItem { id: i as u64 + 1, track: track(i), origin: None });
    app.queue = Loadable::Ready(Arc::new(QueueSnapshot {
        items: items.collect(),
        current_index: Some(0),
        ..Default::default()
    }));
    phone.frame(vec![]);
    phone
}

fn save(phone: &mut Phone, name: &str) {
    phone.wait(1.0);
    let folder = std::env::var("GENGFI_SHOTS").expect("GENGFI_SHOTS: where to put the pictures");
    phone.picture().save(std::path::Path::new(&folder).join(format!("{name}.png"))).unwrap();
}

fn detail(phone: &mut Phone) {
    let key = DetailKey::Playlist("PL1".into());
    phone.app.go(Screen::Detail(key.clone()));
    let page = Detail {
        title: "Sunday cooking".into(),
        subtitle: "Ada Lune".into(),
        thumbnails: cover(5),
        tracks: (0..30).map(track).collect(),
        editable: true,
        ..Default::default()
    };
    phone.app.net.answer(Msg::Detail { key, result: Ok(page) });
    phone.app.offline.doc = Some(Default::default());
    phone.frame(vec![]);
}

fn lyrics(phone: &mut Phone) {
    let words = [
        "The harbour lights go out by one",
        "And I am walking home alone",
        "The tide has nothing left to say",
        "So neither do I",
        "Hold the night a little longer",
        "Hold it till the morning comes",
        "We were never any stronger",
        "Than the sound of distant drums",
        "Low tide, low tide",
    ];
    let line = |(i, text): (usize, &&str)| LyricLine {
        start_ms: 50_000 + i as u64 * 7_000,
        text: (*text).into(),
        ..Default::default()
    };
    let synced = words.iter().enumerate().map(line).collect();
    phone.app.lyrics = Some(("v0".into(), Loadable::Ready(Arc::new(Some(Lyrics { synced, ..Default::default() })))));
    phone.app.show_lyrics = true;
}

fn results(phone: &mut Phone) {
    phone.app.go(Screen::Search);
    phone.app.search_draft = "harbour".into();
    phone.app.run_search("harbour".into());
    let album = |i: usize| {
        MediaItem::Album(AlbumSummary {
            id: format!("MPRE{i}").into(),
            title: TITLES[i].into(),
            thumbnails: cover(i),
            artists: vec![ArtistRef { name: ARTISTS[i % 6].into(), id: None }],
            ..Default::default()
        })
    };
    let songs = (0..5).map(|i| MediaItem::Track(track(i))).collect();
    let found = SearchResults {
        sections: vec![
            SearchSection { title: "Songs".into(), kind: Some(SearchFilter::Songs), items: songs },
            SearchSection { title: "Albums".into(), kind: Some(SearchFilter::Albums), items: vec![album(5), album(6)] },
        ],
        ..Default::default()
    };
    let filter = SearchFilter::All;
    phone.app.net.answer(Msg::Search { query: "harbour".into(), filter, next: None, result: Ok(Box::new(found)) });
    phone.frame(vec![]);
}

const PHONE: Vec2 = crate::testing::SIZE;

#[test]
#[ignore = "writes pictures"]
fn shots() {
    let mut phone = in_use(PHONE);
    save(&mut phone, "home");
    detail(&mut phone);
    save(&mut phone, "playlist");
    phone.app.go(Screen::Library);
    phone.app.lib_tab = LibTab::Playlists;
    save(&mut phone, "library");
    results(&mut phone);
    save(&mut phone, "search");
    phone.app.open_sheet(Sheet::Song(Box::new(track(2))));
    save(&mut phone, "song-menu");
    phone.app.sheet = None;
    phone.app.go(Screen::More);
    save(&mut phone, "settings");
    phone.app.go(Screen::Together);
    save(&mut phone, "room-join");
    phone.app.room.status = crate::views::together::tests::in_room();
    phone.size.y = 1200.0;
    save(&mut phone, "room");
    phone.size.y = crate::testing::SIZE.y;
    phone.app.room.status = Default::default();
    let link = format!("gengfi://listen?v=dQw4w9WgXcQ&r=a-b.{}&n=Ben", "0".repeat(32));
    phone.app.open_link(crate::links::find(&link).expect("a room"));
    save(&mut phone, "room-invitation");
    phone.app.sheet = None;
    phone.app.go(Screen::Player);
    save(&mut phone, "player");
    phone.app.sheet = Some(Sheet::Queue);
    save(&mut phone, "queue");
    phone.app.sheet = None;
    lyrics(&mut phone);
    save(&mut phone, "lyrics");

    let mut empty = Phone::new();
    empty.start_drawing();
    let offline = gengfi_model::GengfiError::network("io: failed to lookup address information");
    empty.app.shelves = Loadable::Failed(offline);
    save(&mut empty, "home-offline");
    empty.app.go(Screen::Search);
    save(&mut empty, "search-empty");
    empty.app.go(Screen::Library);
    save(&mut empty, "library-signed-out");
    empty.app.go(Screen::Stats);
    empty.app.net.answer(Msg::Stats(empty.app.stats_range, Ok(Default::default())));
    save(&mut empty, "stats-empty");
}

/// The player on small, wide and turned screens, and with large text.
#[test]
#[ignore = "writes pictures"]
fn shots_of_every_size() {
    let sizes = [
        ("small", vec2(320.0, 568.0)),
        ("large-text", vec2(277.0, 540.0)),
        ("landscape", vec2(844.0, 366.0)),
        ("tablet", vec2(800.0, 1200.0)),
    ];
    for (name, size) in sizes {
        let mut phone = in_use(size);
        save(&mut phone, &format!("{name}-home"));
        phone.app.go(Screen::Player);
        save(&mut phone, &format!("{name}-player"));
        lyrics(&mut phone);
        save(&mut phone, &format!("{name}-lyrics"));
        phone.app.show_lyrics = false;
        phone.app.sheet = Some(Sheet::Queue);
        save(&mut phone, &format!("{name}-queue"));
    }
}
