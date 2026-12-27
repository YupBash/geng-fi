//! For tests: the phone's interface without a phone, an engine or a network.
//! Draws its frames and does what a finger does.

use crate::app::MobileApp;
use egui::{Event, PointerButton, Pos2, RawInput, Rect, Vec2, vec2};
use gengfi_model::{Command, PlaybackStatus, PlayerSnapshot, QueueItem, Track};
use std::time::{Duration, Instant};

pub const SIZE: Vec2 = vec2(412.0, 892.0);

/// A song of 3 min 33 s.
pub fn song(id: &str, title: &str) -> Track {
    Track { video_id: id.into(), title: title.into(), duration_ms: Some(213_000), ..Default::default() }
}

pub struct Phone {
    pub app: MobileApp,
    /// Of the screen, in points.
    pub size: Vec2,
    ctx: egui::Context,
    /// Every text painted in the last frame, and where.
    painted: Vec<(String, Rect)>,
    time: f64,
    /// What the graphics card would hold, once pictures are asked for.
    textures: Option<crate::shots::Textures>,
    drawn: Vec<egui::ClippedPrimitive>,
}

impl Phone {
    /// The app as it starts, with nothing playing.
    pub fn new() -> Self {
        let ctx = egui::Context::default();
        let home = std::env::temp_dir().join(format!("geng-fi-phone-test-{}", std::process::id()));
        let app = MobileApp::start(&ctx, home.clone(), home);
        let mut phone =
            Self { app, size: SIZE, ctx, painted: Vec::new(), time: 1.0, textures: None, drawn: Vec::new() };
        phone.frame(vec![]);
        phone
    }

    /// The same, playing `track`.
    pub fn playing(track: Track) -> Self {
        let mut phone = Self::new();
        phone.app.state = Some(PlayerSnapshot {
            status: PlaybackStatus::Playing,
            duration_ms: track.duration_ms,
            current: Some(QueueItem { id: 1, track, origin: None }),
            ..Default::default()
        });
        phone.frame(vec![]);
        phone
    }

    /// Draws one frame, `events` being what the finger did since the last one.
    pub fn frame(&mut self, events: Vec<Event>) {
        self.time += 0.016;
        // The animations between two screens are over.
        let over = Instant::now().checked_sub(Duration::from_secs(5)).expect("a computer on for 5 s");
        (self.app.moved.0, self.app.sheet_at) = (over, over);
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let app = &mut self.app;
        app.handle(&self.ctx);
        let mut out = self.ctx.run_ui(input, |ui| crate::views::screen(ui, app));
        if let Some(textures) = &mut self.textures {
            for (id, deltas) in &out.textures_delta.set {
                deltas.iter().for_each(|delta| textures.set(*id, delta));
            }
            self.drawn = self.ctx.tessellate(out.shapes.clone(), out.pixels_per_point);
        }
        out.textures_delta.clear();
        self.painted.clear();
        out.shapes.iter().for_each(|s| texts(&s.shape, &mut self.painted));
    }

    pub fn ctx(&self) -> &egui::Context {
        &self.ctx
    }

    /// From now on, what is drawn is kept for [`Phone::picture`].
    pub fn start_drawing(&mut self) {
        self.textures = Some(Default::default());
        self.ctx.set_pixels_per_point(crate::shots::PPP);
        // The letters are uploaded again, from the start.
        self.ctx.set_fonts(crate::perf::base_fonts());
        self.frame(vec![]);
    }

    /// The last frame, as a picture.
    pub fn picture(&self) -> image::RgbaImage {
        self.textures.as_ref().expect("start_drawing").draw(&self.drawn, self.size)
    }

    /// Lets `secs` pass, the finger staying as it is.
    pub fn wait(&mut self, secs: f64) {
        for _ in 0..10 {
            self.time += secs / 10.0;
            self.frame(vec![]);
        }
    }

    fn press(&mut self, at: Pos2) {
        let id = (egui::TouchDeviceId(1), egui::TouchId(1));
        let touch = Event::Touch { device_id: id.0, id: id.1, phase: egui::TouchPhase::Start, pos: at, force: None };
        self.frame(vec![touch, Event::PointerMoved(at), button(at, true)]);
    }

    /// The finger lifted: the pointer is gone with it.
    fn lift(&mut self, at: Pos2) {
        let id = (egui::TouchDeviceId(1), egui::TouchId(1));
        let touch = Event::Touch { device_id: id.0, id: id.1, phase: egui::TouchPhase::End, pos: at, force: None };
        self.frame(vec![touch, button(at, false), Event::PointerGone]);
        self.frame(vec![]);
        self.frame(vec![]);
    }

    pub fn tap(&mut self, at: Pos2) {
        self.press(at);
        self.lift(at);
    }

    pub fn tap_text(&mut self, text: &str) {
        self.tap(self.place(text).center());
    }

    /// A finger resting on `at`.
    pub fn hold(&mut self, at: Pos2) {
        self.press(at);
        self.wait(1.2);
        self.lift(at);
    }

    /// A finger going down on `from` and lifting `by` further.
    pub fn swipe(&mut self, from: Pos2, by: Vec2) {
        self.drag(from, by);
        self.lift(from + by);
    }

    /// The same, the finger staying there.
    pub fn drag(&mut self, from: Pos2, by: Vec2) {
        self.press(from);
        for step in 1..=8 {
            self.frame(vec![Event::PointerMoved(from + by * step as f32 / 8.0)]);
        }
    }

    /// Where `text` is painted; the test fails when it isn't.
    pub fn place(&self, text: &str) -> Rect {
        let found = self.painted.iter().find(|(t, _)| t == text);
        found.unwrap_or_else(|| panic!("{text:?} is not on screen: {:?}", self.texts())).1
    }

    pub fn reads(&self, text: &str) -> bool {
        self.painted.iter().any(|(t, _)| t == text)
    }

    pub fn texts(&self) -> Vec<&str> {
        self.painted.iter().map(|(t, _)| t.as_str()).collect()
    }

    /// The commands sent to the player since the last call.
    pub fn sent(&mut self) -> Vec<Command> {
        self.app.net.sent.take()
    }
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() }
}

fn texts(shape: &egui::Shape, found: &mut Vec<(String, Rect)>) {
    match shape {
        // As it reads on the screen: all of its rows, or cut short.
        egui::Shape::Text(t) => {
            found.push((t.galley.rows.iter().map(|r| r.text()).collect(), t.visual_bounding_rect()));
        }
        egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| texts(s, found)),
        _ => {}
    }
}
