//! The whole window without a window: every page is drawn with made-up music,
//! and can be saved as a picture. Nothing is opened, played or contacted.

use super::*;
use crate::color;
use crate::state::Loadable;
use egui::epaint::{ImageData, Primitive, Vertex};
use egui::{Color32, Pos2, Rect, TextureId, Vec2, pos2, vec2};
use gengfi_model::{AlbumSummary, ArtistRef, ArtistSummary, MediaItem, PlaylistSummary, QueueItem, Shelf, Thumbnail};
use std::collections::HashMap;
use std::path::Path;

const PPP: f32 = 1.5;

/// A made-up cover: two colors and a disc.
fn cover(dir: &Path, n: u8) -> Vec<Thumbnail> {
    let path = dir.join(format!("cover-{n}.png"));
    let hue = f32::from(n) * 0.13;
    let (a, b) = (color::from_hsl(hue, 0.7, 0.45), color::from_hsl(hue + 0.17, 0.8, 0.22));
    let img = image::RgbImage::from_fn(300, 300, |x, y| {
        let disc = (x as f32 - 190.0).hypot(y as f32 - 120.0) < 70.0;
        let c = if disc { Color32::from_gray(235) } else { color::lerp(a, b, (x + y) as f32 / 600.0) };
        image::Rgb([c.r(), c.g(), c.b()])
    });
    img.save(&path).unwrap();
    crate::views::playlist_edit::local_thumbnails(&path.display().to_string())
}

fn song(dir: &Path, n: u8, title: &str, artist: &str) -> gengfi_model::Track {
    let mut track = crate::testing::song(&format!("v{n}"), title);
    track.artists = vec![ArtistRef { name: artist.into(), id: None }];
    track.thumbnails = cover(dir, n);
    track
}

struct Preview {
    app: GengfiApp,
    size: Vec2,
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
            place(PlaceKind::Playlist, "PL1", "Phonk de minuit", 1),
            place(PlaceKind::Album, "AL1", "Racine carrée", 2),
            place(PlaceKind::Artist, "UC1", "Stromae", 3),
            place(PlaceKind::Playlist, "PL2", "Une playlist au nom vraiment très long pour voir", 4),
            place(PlaceKind::Artist, "UC2", "Gotye", 5),
        ];
        app.prefs.pinned = app.prefs.recent_places[..3].to_vec();
        let track = song(dir, 7, "Somebody That I Used to Know", "Gotye");
        let snap = &mut app.player.snapshot;
        snap.duration_ms = track.duration_ms;
        let id = Some("PL1".to_owned());
        let origin = Some(gengfi_model::QueueOrigin { kind: gengfi_model::OriginKind::Playlist, id, title: None });
        snap.current = Some(QueueItem { id: 1, track, origin });
        snap.status = gengfi_model::PlaybackStatus::Playing;
        snap.tempo = Some(gengfi_model::Tempo { bpm: 120.0, beat_ms: 0 });
        let name =
            |n: u8| ["Nuit blanche", "Été indien", "Alors on danse", "Midnight City"][usize::from(n) % 4].to_owned();
        let items = |from: u8| {
            (from..from + 8)
                .map(|n| match n % 4 {
                    0 => MediaItem::Track(song(dir, n, &name(n), "M83")),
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
        Self { app, size, time: 1.0, textures: HashMap::new(), pointer: None, texts: Vec::new() }
    }

    fn frame(&mut self) -> Vec<egui::ClippedPrimitive> {
        self.time += 0.05;
        let ctx = self.app.ctx.clone();
        let screen = Rect::from_min_size(Pos2::ZERO, self.size);
        let mut input = egui::RawInput { screen_rect: Some(screen), time: Some(self.time), ..Default::default() };
        let viewport = input.viewports.entry(egui::ViewportId::ROOT).or_default();
        viewport.native_pixels_per_point = Some(PPP);
        viewport.inner_rect = Some(screen);
        input.events.extend(self.pointer.map(egui::Event::PointerMoved));
        self.app.art.drain();
        self.app.art.set_pixels_per_point(PPP);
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
        paint(&shapes, &self.textures, self.size).save(path).unwrap();
    }
}

/// Draws triangles as the graphics card does.
fn paint(
    shapes: &[egui::ClippedPrimitive],
    textures: &HashMap<TextureId, egui::ColorImage>,
    size: Vec2,
) -> image::RgbImage {
    let (w, h) = ((size.x * PPP) as usize, (size.y * PPP) as usize);
    let mut out = vec![[0.0f32; 3]; w * h];
    for shape in shapes {
        let Primitive::Mesh(mesh) = &shape.primitive else { continue };
        let Some(texture) = textures.get(&mesh.texture_id) else { continue };
        for t in mesh.indices.as_chunks::<3>().0 {
            let v = [0, 1, 2].map(|i| mesh.vertices[t[i] as usize]);
            triangle(&mut out, w, h, shape.clip_rect, v, texture);
        }
    }
    image::RgbImage::from_fn(w as u32, h as u32, |x, y| image::Rgb(out[y as usize * w + x as usize].map(|c| c as u8)))
}

fn triangle(out: &mut [[f32; 3]], w: usize, h: usize, clip: Rect, v: [Vertex; 3], texture: &egui::ColorImage) {
    let p = v.map(|v| v.pos * PPP);
    let side = |a: Pos2, b: Pos2, x: f32, y: f32| (b.x - a.x) * (y - a.y) - (b.y - a.y) * (x - a.x);
    let area = side(p[0], p[1], p[2].x, p[2].y);
    if area.abs() < 1e-6 {
        return;
    }
    let (min, max) = ((clip.min * PPP).round(), (clip.max * PPP).round());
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

/// Saves pictures of the interface in the folder `GENGFI_PREVIEW`:
/// `GENGFI_PREVIEW=/tmp/x cargo test -p gengfi-gui save_pictures -- --ignored`
/// (`GENGFI_PREVIEW_LOOK=glass` for one look only).
#[test]
#[ignore = "writes pictures"]
fn save_pictures() {
    let dir = PathBuf::from(std::env::var("GENGFI_PREVIEW").expect("GENGFI_PREVIEW"));
    let size = vec2(1280.0, 800.0);
    for (name, glass, theme) in [
        ("black", false, theme::ThemeKind::TrueBlack),
        ("glass", true, theme::ThemeKind::TrueBlack),
        ("glass-light", true, theme::ThemeKind::Light),
    ] {
        if std::env::var("GENGFI_PREVIEW_LOOK").is_ok_and(|only| only != name) {
            continue;
        }
        crate::i18n::apply(None);
        let mut p = Preview::new(&dir, size, GuiPrefs { glass, theme, ..Default::default() });
        p.pointer = Some(pos2(500.0, 130.0));
        p.save(&dir.join(format!("{name}-home.png")));
        p.app.nav.push(Route::NowPlaying);
        p.app.queue_open = true;
        p.save(&dir.join(format!("{name}-playing.png")));
        // The hearts of a like, a third of the way.
        p.app.bar.liked_at = Some(Instant::now().checked_sub(Duration::from_millis(300)).unwrap());
        let shapes = p.frame();
        paint(&shapes, &p.textures, size).save(dir.join(format!("{name}-hearts.png"))).unwrap();
        p.app.nav.push(Route::Settings);
        p.app.queue_open = false;
        p.save(&dir.join(format!("{name}-settings.png")));
    }
}
