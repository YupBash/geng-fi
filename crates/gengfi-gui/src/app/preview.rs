//! The whole window without a window: every page is drawn with made-up music,
//! and can be saved as a picture. Nothing is opened, played or contacted.

use super::*;
use crate::state::Loadable;
use egui::epaint::{ImageData, Primitive, Vertex};
use egui::{Pos2, Rect, TextureId, Vec2, vec2};
use gengfi_model::{AlbumSummary, ArtistRef, ArtistSummary, MediaItem, PlaylistSummary, QueueItem, Shelf, Thumbnail};
use std::collections::HashMap;
use std::path::Path;

const PPP: f32 = 1.5;

/// A made-up cover: flat shapes, a different picture for each `n`.
fn cover(dir: &Path, n: u8) -> Vec<Thumbnail> {
    let path = dir.join(format!("cover-{n}.png"));
    if !path.exists() {
        draw_cover(n).save(&path).unwrap();
    }
    crate::views::playlist_edit::local_thumbnails(&path.display().to_string())
}

fn draw_cover(n: u8) -> image::RgbImage {
    /// Ground, shape and detail of a sleeve.
    const INKS: [[u32; 3]; 8] = [
        [0xD9482B, 0xF6C667, 0x2B1A2E],
        [0x1F3A5F, 0xE8E1CF, 0xE0633A],
        [0x0E5C4A, 0xF2B5A7, 0xF4EFE3],
        [0xE9DFC9, 0x20242B, 0xC5352C],
        [0x5B2A86, 0xF08A4B, 0xF7E6C4],
        [0x15171C, 0x9FB7C9, 0xE6E6E6],
        [0xF2C230, 0x1D4E89, 0xD7263D],
        [0x7A8F5A, 0xF5EBD8, 0x33401F],
    ];
    let [ground, shape, detail] = INKS[usize::from(n) % INKS.len()].map(palette::rgb_color);
    let side = 300.0f32;
    image::RgbImage::from_fn(300, 300, |x, y| {
        let (x, y) = (x as f32, y as f32);
        let c = match (n / 3) % 6 {
            // A sun over the sea.
            0 if y > side * 0.62 => detail,
            0 if (x - 150.0).hypot(y - 170.0) < 96.0 => shape,
            // Stripes, one of them another colour.
            1 if x > 40.0 && x < 260.0 && (y / 22.0) as u32 % 2 == 1 => {
                if (y / 22.0) as u32 == 5 {
                    detail
                } else {
                    shape
                }
            }
            // Rings.
            2 if (((x - 210.0).hypot(y - 90.0) / 30.0) as u32).is_multiple_of(2)
                && (x - 210.0).hypot(y - 90.0) < 210.0 =>
            {
                shape
            }
            // A diagonal.
            3 if x + y > 330.0 => shape,
            3 if x < 70.0 && y < 70.0 => detail,
            // Blocks.
            4 if x < 150.0 && y < 200.0 => shape,
            4 if x > 180.0 && y > 230.0 => detail,
            // A figure.
            5 if (x - 150.0).hypot(y - 110.0) < 52.0 => shape,
            5 if y > 180.0 && (x - 150.0).abs() < (y - 180.0) * 0.4 + 70.0 => detail,
            _ => ground,
        };
        image::Rgb([c.r(), c.g(), c.b()])
    })
}

fn song(dir: &Path, n: u8, title: &str, artist: &str) -> gengfi_model::Track {
    let mut track = crate::testing::song(&format!("v{n}"), title);
    track.artists = vec![ArtistRef { name: artist.into(), id: Some(format!("UC{artist}").into()) }];
    track.duration_ms = Some(134_000 + u64::from(n) * 7_300 % 190_000);
    track.album = Some(gengfi_model::AlbumRef { name: title.into(), id: Some(format!("AL{n}").into()) });
    track.thumbnails = cover(dir, n);
    track
}

/// Songs of made-up artists, some in other scripts.
const SONGS: [(&str, &str); 14] = [
    ("Slow Harbour", "Mira Volt"),
    ("Été indien", "Les Marées"),
    ("Paper Lanterns (Live at the Old Observatory, Extended Version)", "The Quiet Engines, Mira Volt, Oslo Winter"),
    ("夜のドライブ", "ミナト"),
    ("Nuit blanche", "Colette Roy"),
    ("Kitchen Radio", "Sam Orlando"),
    ("서울의 밤", "하루"),
    ("Half Past Never", "Oslo Winter"),
    ("ليل", "نور"),
    ("Tin Roof", "Dover & Sons"),
    ("Осень", "Белый шум"),
    ("Glass Animals of the Sea", "Neptune's Daughter"),
    ("Midnight Bakery", "Les Marées"),
    ("Long Way Down 🌊", "Sam Orlando"),
];

fn songs(dir: &Path, count: usize) -> Vec<gengfi_model::Track> {
    (0..count)
        .map(|i| {
            let (title, artist) = SONGS[i % SONGS.len()];
            let mut t = song(dir, (i % 24) as u8, title, artist);
            t.video_id = format!("s{i}").into();
            t
        })
        .collect()
}

struct Preview {
    app: GengfiApp,
    size: Vec2,
    ppp: f32,
    time: f64,
    textures: HashMap<TextureId, egui::ColorImage>,
    pointer: Option<Pos2>,
    /// Texts wholly on screen.
    texts: Vec<String>,
}

impl Preview {
    fn new(dir: &Path, size: Vec2, mut prefs: GuiPrefs) -> Self {
        prefs.welcome_done = true;
        std::fs::create_dir_all(dir).unwrap();
        let cc = eframe::CreationContext::_new_kittest(egui::Context::default());
        let mut app = GengfiApp::unconnected(&cc, prefs, None, Default::default());
        app.conn = Conn::Online;
        app.nav = NavHistory::new(Route::Home);
        app.pages.whats_new = None;
        let place = |kind, id: &str, title: &str, n| Place::new(kind, id, title, &cover(dir, n)).unwrap();
        app.prefs.recent_places = vec![
            place(PlaceKind::Playlist, "PL1", "Late trains", 1),
            place(PlaceKind::Album, "AL1", "Harbour Songs", 2),
            place(PlaceKind::Artist, "UC1", "Mira Volt", 3),
            place(PlaceKind::Playlist, "PL2", "Une playlist au nom vraiment très long pour voir", 4),
            place(PlaceKind::Artist, "UC2", "Oslo Winter", 5),
        ];
        app.prefs.pinned = app.prefs.recent_places[..3].to_vec();
        let track = song(dir, 0, "Slow Harbour", "Mira Volt");
        let snap = &mut app.player.snapshot;
        snap.duration_ms = track.duration_ms;
        let id = Some("PL1".to_owned());
        let origin = Some(gengfi_model::QueueOrigin { kind: gengfi_model::OriginKind::Playlist, id, title: None });
        snap.current = Some(QueueItem { id: 1, track, origin });
        snap.status = gengfi_model::PlaybackStatus::Playing;
        snap.tempo = Some(gengfi_model::Tempo { bpm: 120.0, beat_ms: 0 });
        let name = |n: u8| SONGS[usize::from(n) % SONGS.len()].0.to_owned();
        let items = |from: u8| {
            (from..from + 8)
                .map(|n| match n % 4 {
                    0 => MediaItem::Track(song(dir, n, &name(n), "Oslo Winter")),
                    1 => MediaItem::Album(AlbumSummary {
                        id: format!("AL{n}").into(),
                        title: name(n),
                        thumbnails: cover(dir, n),
                        ..Default::default()
                    }),
                    2 => MediaItem::Artist(ArtistSummary {
                        id: format!("UC{n}").into(),
                        name: name(n),
                        thumbnails: cover(dir, n),
                        ..Default::default()
                    }),
                    _ => MediaItem::Playlist(PlaylistSummary {
                        id: format!("PL{n}").into(),
                        title: name(n),
                        thumbnails: cover(dir, n),
                        ..Default::default()
                    }),
                })
                .collect()
        };
        app.pages.home.shelves = Loadable::Ready(vec![
            Shelf { title: "Musique pour faire la fête".into(), subtitle: None, items: items(10) },
            Shelf { title: "À redécouvrir".into(), subtitle: None, items: items(20) },
        ]);
        Self { app, size, ppp: PPP, time: 1.0, textures: HashMap::new(), pointer: None, texts: Vec::new() }
    }

    fn frame(&mut self) -> Vec<egui::ClippedPrimitive> {
        self.time += 0.05;
        let ctx = self.app.ctx.clone();
        let screen = Rect::from_min_size(Pos2::ZERO, self.size);
        let mut input = egui::RawInput { screen_rect: Some(screen), time: Some(self.time), ..Default::default() };
        let viewport = input.viewports.entry(egui::ViewportId::ROOT).or_default();
        viewport.native_pixels_per_point = Some(self.ppp);
        viewport.inner_rect = Some(screen);
        input.events.extend(self.pointer.map(egui::Event::PointerMoved));
        self.app.art.drain();
        self.app.art.set_pixels_per_point(self.ppp);
        self.app.update_palette();
        let mut out = ctx.run_ui(input, |ui| {
            self.app.draw(ui, None);
            self.app.intents.clear();
        });
        for (id, delta) in std::mem::take(&mut out.textures_delta.set)
            .into_iter()
            .flat_map(|(id, all)| all.into_iter().map(move |d| (id, d)))
        {
            let ImageData::Color(image) = delta.image;
            match delta.pos {
                None => drop(self.textures.insert(id, (*image).clone())),
                Some([x, y]) => {
                    let whole = self.textures.get_mut(&id).unwrap();
                    for row in 0..image.size[1] {
                        let to = (y + row) * whole.size[0] + x;
                        let from = row * image.size[0];
                        whole.pixels[to..to + image.size[0]].copy_from_slice(&image.pixels[from..from + image.size[0]]);
                    }
                }
            }
        }
        self.texts.clear();
        for shape in &out.shapes {
            if let egui::Shape::Text(t) = &shape.shape
                && shape.clip_rect.contains_rect(t.visual_bounding_rect())
            {
                self.texts.push(t.galley.text().to_owned());
            }
        }
        ctx.tessellate(out.shapes, out.pixels_per_point)
    }

    /// Lets the covers load and the animations end.
    fn settle(&mut self) -> Vec<egui::ClippedPrimitive> {
        for _ in 0..40 {
            self.frame();
            std::thread::sleep(Duration::from_millis(30));
        }
        self.frame()
    }

    fn save(&mut self, path: &Path) {
        let shapes = self.settle();
        paint(&shapes, &self.textures, self.size, self.ppp).save(path).unwrap();
    }
}

/// Draws triangles as the graphics card does.
fn paint(
    shapes: &[egui::ClippedPrimitive],
    textures: &HashMap<TextureId, egui::ColorImage>,
    size: Vec2,
    ppp: f32,
) -> image::RgbImage {
    let (w, h) = ((size.x * ppp) as usize, (size.y * ppp) as usize);
    let mut out = vec![[0.0f32; 3]; w * h];
    for shape in shapes {
        let Primitive::Mesh(mesh) = &shape.primitive else { continue };
        let Some(texture) = textures.get(&mesh.texture_id) else { continue };
        for t in mesh.indices.as_chunks::<3>().0 {
            let v = [0, 1, 2].map(|i| mesh.vertices[t[i] as usize]);
            triangle(&mut out, [w, h], ppp, shape.clip_rect, v, texture);
        }
    }
    image::RgbImage::from_fn(w as u32, h as u32, |x, y| image::Rgb(out[y as usize * w + x as usize].map(|c| c as u8)))
}

fn triangle(
    out: &mut [[f32; 3]],
    [w, h]: [usize; 2],
    ppp: f32,
    clip: Rect,
    v: [Vertex; 3],
    texture: &egui::ColorImage,
) {
    let p = v.map(|v| v.pos * ppp);
    let side = |a: Pos2, b: Pos2, x: f32, y: f32| (b.x - a.x) * (y - a.y) - (b.y - a.y) * (x - a.x);
    let area = side(p[0], p[1], p[2].x, p[2].y);
    if area.abs() < 1e-6 {
        return;
    }
    let (min, max) = ((clip.min * ppp).round(), (clip.max * ppp).round());
    let low =
        |f: fn(Pos2) -> f32, edge: f32| p.iter().map(|p| f(*p)).fold(f32::MAX, f32::min).max(edge).max(0.0) as usize;
    let high = |f: fn(Pos2) -> f32, edge: f32| {
        p.iter().map(|p| f(*p)).fold(f32::MIN, f32::max).min(edge).max(0.0).ceil() as usize
    };
    for y in low(|p| p.y, min.y)..high(|p| p.y, max.y).min(h) {
        for x in low(|p| p.x, min.x)..high(|p| p.x, max.x).min(w) {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let k = [side(p[1], p[2], fx, fy), side(p[2], p[0], fx, fy), side(p[0], p[1], fx, fy)].map(|s| s / area);
            // A shared edge belongs to one triangle only.
            let edge = |i: usize| {
                let (a, b) = (p[(i + 1) % 3], p[(i + 2) % 3]);
                let (dx, dy) = if area > 0.0 { (b.x - a.x, b.y - a.y) } else { (a.x - b.x, a.y - b.y) };
                dy < 0.0 || (dy == 0.0 && dx > 0.0)
            };
            if (0..3).any(|i| k[i] < 0.0 || (k[i] == 0.0 && !edge(i))) {
                continue;
            }
            let mix = |f: &dyn Fn(&Vertex) -> f32| (0..3).map(|i| k[i] * f(&v[i])).sum::<f32>();
            let sampled = sample(texture, mix(&|v| v.uv.x), mix(&|v| v.uv.y));
            let c: [f32; 4] = std::array::from_fn(|i| mix(&|v| f32::from(v.color.to_array()[i])) * sampled[i] / 255.0);
            let under = &mut out[y * w + x];
            for i in 0..3 {
                under[i] = (c[i] + under[i] * (1.0 - c[3] / 255.0)).clamp(0.0, 255.0);
            }
        }
    }
}

/// The color of `texture` at (`u`, `v`), smoothed between its pixels.
fn sample(texture: &egui::ColorImage, u: f32, v: f32) -> [f32; 4] {
    let [w, h] = texture.size;
    let (x, y) = ((u * w as f32 - 0.5).clamp(0.0, w as f32 - 1.0), (v * h as f32 - 0.5).clamp(0.0, h as f32 - 1.0));
    let (x0, y0) = (x as usize, y as usize);
    let at = |x: usize, y: usize| texture.pixels[y.min(h - 1) * w + x.min(w - 1)].to_array().map(f32::from);
    let (tx, ty) = (x.fract(), y.fract());
    let [a, b, c, d] = [at(x0, y0), at(x0 + 1, y0), at(x0, y0 + 1), at(x0 + 1, y0 + 1)];
    std::array::from_fn(|i| (a[i] * (1.0 - tx) + b[i] * tx) * (1.0 - ty) + (c[i] * (1.0 - tx) + d[i] * tx) * ty)
}

fn temp(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("gengfi-preview-{}-{name}", std::process::id()))
}

/// Every page draws in both looks and in every theme, songs or not.
#[test]
fn every_page_draws_in_every_look() {
    let dir = temp("pages");
    for (glass, theme) in
        [(false, theme::ThemeKind::TrueBlack), (true, theme::ThemeKind::TrueBlack), (true, theme::ThemeKind::Light)]
    {
        let prefs = GuiPrefs { glass, theme, ..Default::default() };
        let mut p = Preview::new(&dir, vec2(1100.0, 700.0), prefs);
        for route in [Route::Home, Route::NowPlaying, Route::Settings, Route::Queue, Route::Diagnostics, Route::Home] {
            p.app.nav.push(route);
            p.app.route_changed = true;
            p.app.queue_open = !p.app.queue_open;
            p.app.player.snapshot.current =
                p.app.player.snapshot.current.take().filter(|_| !matches!(p.app.nav.current(), Route::Diagnostics));
            assert!(!p.frame().is_empty());
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// Pins never push the last pages out of the sidebar, in a window of the
/// usual size.
#[test]
fn the_settings_stay_in_the_sidebar_with_pins() {
    let dir = temp("pins");
    for glass in [false, true] {
        let mut p = Preview::new(&dir, vec2(1280.0, 800.0), GuiPrefs { glass, ..Default::default() });
        for pins in [0, 3, 5] {
            p.app.prefs.pinned = p.app.prefs.recent_places[..pins].to_vec();
            (0..4).for_each(|_| drop(p.frame()));
            for page in ["Settings", "Extensions"] {
                assert!(p.texts.iter().any(|t| t == tr(page)), "{page}, glass {glass}, {pins} pins: {:?}", p.texts);
            }
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// Fills every page with made-up music.
fn furnish(p: &mut Preview, dir: &Path) {
    use gengfi_model::diagnostics::{ExtensionState, ExtensionStatus};
    use gengfi_model::stats::{TopArtist, TopTrack};
    use gengfi_model::{Album, Artist, HistorySection, LyricLine, Lyrics, Page, Playlist, QueueSnapshot};
    use gengfi_model::{SearchFilter, SearchResults, SearchSection, StatsReport};
    let app = &mut p.app;
    let titles =
        ["Late trains", "Sunday cooking", "Focus", "Rain on the window", "Old friends", "Running, mostly uphill"];
    let playlists: Vec<PlaylistSummary> = (0..18u8)
        .map(|n| PlaylistSummary {
            id: format!("PL{n}").into(),
            title: titles[usize::from(n) % titles.len()].into(),
            thumbnails: cover(dir, n + 1),
            ..Default::default()
        })
        .collect();
    let albums: Vec<AlbumSummary> = (0..14u8)
        .map(|n| AlbumSummary {
            id: format!("AL{n}").into(),
            title: SONGS[usize::from(n)].0.into(),
            artists: vec![ArtistRef { name: SONGS[usize::from(n)].1.into(), id: None }],
            thumbnails: cover(dir, n + 3),
            ..Default::default()
        })
        .collect();
    let artists: Vec<ArtistSummary> = (0..12u8)
        .map(|n| ArtistSummary {
            id: format!("UC{n}").into(),
            name: SONGS[usize::from(n)].1.into(),
            thumbnails: cover(dir, n + 5),
            ..Default::default()
        })
        .collect();
    app.my_playlists = Loadable::Ready(playlists.clone());
    app.pages.library.playlists.data = Loadable::Ready(Page { items: playlists.clone(), continuation: None });
    app.pages.library.albums.data = Loadable::Ready(Page { items: albums.clone(), continuation: None });
    app.pages.library.artists.data = Loadable::Ready(Page { items: artists.clone(), continuation: None });
    let playlist = |id: &str, title: &str, count: usize| Playlist {
        id: id.into(),
        title: title.into(),
        track_count: Some(count as u32),
        thumbnails: cover(dir, 6),
        tracks: songs(dir, count),
        ..Default::default()
    };
    app.pages.library.liked = Loadable::Ready(playlist("LM", "Liked songs", 40));
    app.pages.library.history = Loadable::Ready(vec![
        HistorySection { title: "Today".into(), tracks: songs(dir, 5) },
        HistorySection { title: "Yesterday".into(), tracks: songs(dir, 9) },
    ]);
    app.pages.playlist.open(&"PL1".into(), &app.net);
    app.pages.playlist.apply(&"PL1".into(), None, Ok(playlist("PL1", "Late trains", 60)));
    app.pages.album.open(&"AL2".into(), &app.net);
    let album = Album { summary: albums[2].clone(), track_count: Some(9), tracks: songs(dir, 9), ..Default::default() };
    app.pages.album.apply(&"AL2".into(), Ok(album));
    app.pages.artist.open(&"UC0".into(), &app.net);
    app.pages.artist.apply(
        &"UC0".into(),
        Ok(Artist {
            summary: artists[0].clone(),
            top_songs: songs(dir, 5),
            albums: albums.clone(),
            related: artists.clone(),
            ..Default::default()
        }),
    );
    app.pages.search.input = "harbour".into();
    app.pages.search.submitted = Some("harbour".into());
    let results = SearchResults {
        query: "harbour".into(),
        top_result: Some(MediaItem::Track(song(dir, 0, "Slow Harbour", "Mira Volt"))),
        sections: vec![
            SearchSection {
                title: "Songs".into(),
                kind: Some(SearchFilter::Songs),
                items: songs(dir, 4).into_iter().map(MediaItem::Track).collect(),
            },
            SearchSection {
                title: "Albums".into(),
                kind: Some(SearchFilter::Albums),
                items: albums.iter().take(6).cloned().map(MediaItem::Album).collect(),
            },
        ],
        ..Default::default()
    };
    app.pages.search.apply_results("harbour".into(), SearchFilter::All, None, Ok(results));
    let queue: Vec<QueueItem> = songs(dir, 30)
        .into_iter()
        .enumerate()
        .map(|(i, track)| QueueItem { id: i as u64 + 1, track, origin: None })
        .collect();
    app.pages.queue.apply(Ok(QueueSnapshot { items: queue, current_index: Some(0), ..Default::default() }));
    let lines = [
        "The ferry lights are going out",
        "One by one along the quay",
        "And somebody is playing slow",
        "A song they never sang to me",
        "",
        "Oh, slow harbour",
        "Keep a window warm",
        "I am only half an hour",
        "And a hundred years from home",
        "",
        "The gulls have gone to sleep on ropes",
        "The clock has given up on time",
        "There is a coat upon a chair that could be yours, or could be mine",
        "Oh, slow harbour",
        "Keep a window warm",
    ];
    let line = |(i, text): (usize, &&str)| LyricLine {
        start_ms: i as u64 * 4_000,
        text: (*text).to_owned(),
        ..Default::default()
    };
    let lyrics = Lyrics {
        synced: lines.iter().enumerate().map(line).collect(),
        source: Some("LRCLIB".into()),
        ..Default::default()
    };
    let video = app.player.current_video().cloned();
    app.pages.now_playing.ensure(&app.net, video.as_ref());
    app.pages.now_playing.apply(&"v0".into(), Ok(Some(lyrics)));
    app.player.snapshot.position_ms = 25_000;
    app.player.snapshot.captured_at_ms = gengfi_model::time::now_ms();
    app.player.snapshot.volume = 60;
    let report = StatsReport {
        total_played_ms: 92_340_000,
        plays: 431,
        distinct_tracks: 118,
        distinct_artists: 37,
        top_tracks: (0..10)
            .map(|i| TopTrack {
                video_id: format!("s{i}").into(),
                title: SONGS[i].0.into(),
                artist: SONGS[i].1.into(),
                plays: 40 - 3 * i as u32,
                played_ms: 9_000_000 - 800_000 * i as u64,
                thumbnail: cover(dir, i as u8).first().map(|t| t.url.clone()),
            })
            .collect(),
        top_artists: (0..10)
            .map(|i| TopArtist {
                name: SONGS[i].1.into(),
                id: None,
                plays: 60 - 4 * i as u32,
                played_ms: 15_000_000 - 1_300_000 * i as u64,
            })
            .collect(),
        by_hour_ms: (0..24u64).map(|h| (h * 7 % 13) * (h.min(20)) * 40_000).collect(),
        ..Default::default()
    };
    app.pages.stats.apply(Default::default(), Ok(report));
    let extension = |id: &str, name: &str, description: &str, state| ExtensionStatus {
        id: id.into(),
        name: name.into(),
        version: "0.2.41".into(),
        description: description.into(),
        state,
        events_dropped: 0,
        last_error: None,
    };
    use ExtensionState::{Disabled, Failed, Running};
    // Not the paths of this computer: the pictures are shown to others.
    app.daemon = crate::views::settings::DaemonInfo {
        base_url: "http://127.0.0.1:26538".into(),
        overlay_url: "http://127.0.0.1:26538/overlay?token=example".into(),
        remote_url: "http://127.0.0.1:26538/remote?token=example".into(),
        config_file: Some("Geng-fi/config.toml".into()),
    };
    app.pages.extensions.apply_companion(false, Ok(Default::default()));
    app.pages.extensions.apply_discord(false, Ok(Default::default()));
    app.pages.extensions.apply_usage_ping(false, Ok(Default::default()));
    app.pages.extensions.apply(Ok(vec![
        extension("game-companion", "Game companion", "Lowers the music while you play and shows an overlay", Running),
        extension("now-playing", "Now playing", "Shows the current song in OBS", Running),
        extension("discord", "Discord", "Shows what you listen to on your profile", Disabled),
        extension("offline", "Offline playlists", "Keeps playlists on this computer", Failed),
    ]));
    app.pages.settings.set_auth(gengfi_model::service::AuthStatus::default());
}

/// A picture to save: its name, the window, and what is on it.
struct Shot {
    name: &'static str,
    route: Route,
    size: Vec2,
    ppp: f32,
    set: fn(&mut Preview),
}

fn preview_room(p: &mut Preview, guests: u8) {
    use gengfi_model::api::{RoomMessage, RoomRole, RoomStatus, RoomStep, RoomSync, TunnelState};
    let dir = temp("room");
    std::fs::create_dir_all(&dir).unwrap();
    let names = ["Lea", "Nox", "Timo", "Sam", "Ana", "MaximeLongUsername", "Ines", "Jo", "Kim", "Louis", "Zoe", "Hugo"];
    let photo = |n: u8| Some(cover(&dir, n)[0].url.clone());
    let say =
        |id, name: &str, host, text: &str, track| RoomMessage { id, name: name.into(), host, text: text.into(), track };
    let chat = if guests == 0 {
        vec![]
    } else {
        vec![
            say(1, "Lea", false, "Hi!", None),
            say(2, "YupBash", true, "Starting the playlist, tell me what you want to hear next", None),
            say(3, "Nox", false, "", Some(song(&dir, 1, "Night Drive", "Oslo Winter"))),
            say(4, "Timo", false, "Yes, that one", None),
            say(5, "Lea", false, "", Some(song(&dir, 2, "Paper Boats", "Sunday Cooking"))),
        ]
    };
    let room = RoomStatus {
        role: Some(RoomRole::Host),
        host_name: "YupBash".into(),
        host_photo: photo(4),
        members: names.iter().take(guests.into()).map(|n| (*n).to_owned()).collect(),
        // One of them has no photo.
        photos: (0..guests).map(|n| if n == 2 { None } else { photo(n) }).collect(),
        connected: true,
        can_chat: true,
        chat,
        syncs: vec![RoomSync { step: RoomStep::InStep, offset_ms: 90 }; guests.into()],
        sync: RoomSync { step: RoomStep::InStep, offset_ms: 90 },
        queue: [
            ("Paper Boats", "Sunday Cooking"),
            ("Midnight Bakery", "Oslo Winter"),
            ("Long Way Down", "Mira Volt"),
            ("Glass Animals of the Sea", "Harbour Songs"),
            ("Été indien", "Rain Club"),
            ("Old Friends", "Late Trains"),
            ("Focus", "Sunday Cooking"),
            ("Running, Mostly Uphill", "Oslo Winter"),
            ("Slow Lights", "Mira Volt"),
            ("Satellites", "Rain Club"),
            ("Cold Coffee", "Late Trains"),
            ("Northern Line", "Harbour Songs"),
        ]
        .iter()
        .enumerate()
        .map(|(n, (title, artist))| song(&dir, if n == 0 { 2 } else { n as u8 + 10 }, title, artist))
        .collect(),
        queue_len: 12,
        queue_added: 3,
        queue_from: Some("Late night drive".into()),
        member_ids: (1..=guests.into()).collect(),
        can_lead: vec![true; guests.into()],
        tunnel: TunnelState::Ready,
        invite: gengfi_model::listen::RoomInvite::new("four-random-words", &"0a".repeat(16)),
        ..Default::default()
    };
    p.app.pages.together.apply(Ok(room.clone()));
    if guests > 0 {
        // Said just now: bubbles.
        let mut room = room;
        room.chat.push(say(6, "Nox", false, "♥", None));
        room.chat.push(say(7, "Lea", false, "I love this one", None));
        p.app.pages.together.apply(Ok(room));
    }
}

fn shots() -> Vec<Shot> {
    let usual = vec2(1280.0, 800.0);
    let shot = |name, route| Shot { name, route, size: usual, ppp: PPP, set: |_| {} };
    let with = |name, route, set| Shot { set, ..shot(name, route) };
    let sized = |name, route, w, h, ppp| Shot { size: vec2(w, h), ppp, ..shot(name, route) };
    vec![
        shot("home", Route::Home),
        with("home-first-start", Route::Home, |p| {
            p.app.prefs.recent_places.clear();
            p.app.prefs.pinned.clear();
            p.app.my_playlists = Loadable::Idle;
            p.app.player.snapshot.current = None;
        }),
        with("home-offline", Route::Home, |p| {
            let e = gengfi_model::GengfiError::network("io: Connection refused (os error 61)");
            p.app.pages.home.shelves = Loadable::Failed(e);
        }),
        shot("now-playing", Route::NowPlaying),
        with("now-playing-queue", Route::NowPlaying, |p| p.app.queue_open = true),
        with("now-playing-no-lyrics", Route::NowPlaying, |p| {
            p.app.pages.now_playing.apply(&"v0".into(), Ok(None));
        }),
        with("now-playing-nothing", Route::NowPlaying, |p| p.app.player.snapshot.current = None),
        sized("now-playing-wide", Route::NowPlaying, 1920.0, 1080.0, 1.0),
        sized("now-playing-small", Route::NowPlaying, 720.0, 540.0, 2.0),
        shot("search", Route::Search),
        shot("playlists", Route::LibraryPlaylists),
        shot("albums", Route::LibraryAlbums),
        shot("artists", Route::LibraryArtists),
        shot("liked", Route::LikedSongs),
        shot("history", Route::History),
        shot("playlist", Route::Playlist("PL1".into())),
        shot("album", Route::Album("AL2".into())),
        shot("artist", Route::Artist("UC0".into())),
        shot("local", Route::LocalFiles),
        shot("queue", Route::Queue),
        shot("stats", Route::Stats),
        shot("together", Route::Together),
        with("room", Route::Together, |p| preview_room(p, 3)),
        with("room-full", Route::Together, |p| preview_room(p, 12)),
        with("room-lead", Route::Together, |p| {
            preview_room(p, 3);
            let mut room = p.app.pages.together.status().clone();
            (room.lead, room.lead_at) = (Some("Lea".into()), Some(0));
            p.app.pages.together.apply(Ok(room));
        }),
        with("room-guest", Route::Together, |p| {
            preview_room(p, 3);
            let mut room = p.app.pages.together.status().clone();
            room.role = Some(gengfi_model::api::RoomRole::Guest);
            room.invite = None;
            p.app.pages.together.apply(Ok(room));
        }),
        with("room-alone", Route::Together, |p| preview_room(p, 0)),
        Shot { set: |p| preview_room(p, 5), ..sized("room-small", Route::Together, 720.0, 540.0, 2.0) },
        shot("extensions", Route::Extensions),
        shot("diagnostics", Route::Diagnostics),
        shot("settings", Route::Settings),
        sized("settings-tall", Route::Settings, 1280.0, 6200.0, 1.0),
        sized("settings-small", Route::Settings, 720.0, 540.0, 2.0),
        with("settings-search", Route::Settings, |p| p.app.pages.settings.search("music")),
        with("settings-search-nothing", Route::Settings, |p| p.app.pages.settings.search("zebra")),
        with("welcome", Route::Home, |p| p.app.prefs.welcome_done = false),
        // The smallest window with the interface at 150 %.
        sized("home-tiny", Route::Home, 480.0, 360.0, 3.0),
        sized("now-playing-tiny", Route::NowPlaying, 480.0, 360.0, 3.0),
        sized("playlist-tiny", Route::Playlist("PL1".into()), 480.0, 360.0, 3.0),
        sized("settings-tiny", Route::Settings, 480.0, 360.0, 3.0),
        sized("home-small", Route::Home, 720.0, 540.0, 2.0),
        sized("home-wide", Route::Home, 1920.0, 1080.0, 1.0),
        with("home-light", Route::Home, |p| p.app.prefs.theme = theme::ThemeKind::Light),
        with("home-dark", Route::Home, |p| p.app.prefs.theme = theme::ThemeKind::Dark),
        with("home-glass", Route::Home, |p| p.app.prefs.glass = true),
        with("home-german", Route::Home, |_| crate::i18n::apply(Some(crate::i18n::Lang::De))),
        with("settings-light", Route::Settings, |p| p.app.prefs.theme = theme::ThemeKind::Light),
        with("now-playing-light", Route::NowPlaying, |p| p.app.prefs.theme = theme::ThemeKind::Light),
        with("now-playing-glass", Route::NowPlaying, |p| p.app.prefs.glass = true),
    ]
}

/// Saves pictures of every page in the folder `GENGFI_PREVIEW`:
/// `GENGFI_PREVIEW=/tmp/x cargo test -p gengfi-gui save_pictures -- --ignored`
/// (`GENGFI_PREVIEW_ONLY=home,queue` for those only).
#[test]
#[ignore = "writes pictures"]
fn save_pictures() {
    let dir = PathBuf::from(std::env::var("GENGFI_PREVIEW").expect("GENGFI_PREVIEW"));
    let only = std::env::var("GENGFI_PREVIEW_ONLY").unwrap_or_default();
    let covers = dir.join("covers");
    std::fs::create_dir_all(&covers).unwrap();
    for shot in shots() {
        if !only.is_empty() && !only.split(',').any(|o| o == shot.name) {
            continue;
        }
        crate::i18n::apply(Some(crate::i18n::Lang::En));
        let mut p = Preview::new(&covers, shot.size, GuiPrefs { logo_nods: false, ..Default::default() });
        p.ppp = shot.ppp;
        furnish(&mut p, &covers);
        p.app.nav.push(shot.route);
        p.app.route_changed = true;
        (shot.set)(&mut p);
        p.save(&dir.join(format!("{}.png", shot.name)));
    }
    crate::i18n::apply(None);
}
