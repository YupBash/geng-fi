//! For tests: draws a part of the interface without a window, and tells what
//! is on screen, where, and what the user's gestures ask for.

use crate::artwork::ArtworkCache;
use crate::net::Net;
use crate::prefs::GuiPrefs;
use crate::state::{LikeOverrides, Loadable, PlayerState};
use crate::theme::{self, palette};
use crate::views::{Cx, Intent};
use egui::{Event, PointerButton, Pos2, RawInput, Rect, Role, Ui, Vec2};
use gengfi_model::{PlaylistSummary, QueueItem, Track};

/// Something on screen with a name (the one screen readers read).
#[derive(Clone, Debug)]
pub struct Item {
    pub role: Role,
    pub label: String,
    pub rect: Rect,
}

/// A song of 3 min 33 s.
pub fn song(id: &str, title: &str) -> Track {
    Track {
        video_id: id.into(),
        title: title.into(),
        duration_ms: Some(213_000),
        available: true,
        ..Default::default()
    }
}

/// Everything a view reads, with nothing playing and no service to answer.
pub struct Stage {
    pub ctx: egui::Context,
    pub player: PlayerState,
    pub prefs: GuiPrefs,
    /// What the views asked for, oldest first.
    pub intents: Vec<Intent>,
    /// On screen after the last frame.
    pub items: Vec<Item>,
    /// Every text painted in the last frame.
    pub texts: Vec<String>,
    /// Where each of them is, letters only.
    places: Vec<Rect>,
    pub now_ms: u64,
    pub size: Vec2,
    pub my_playlists: Loadable<Vec<PlaylistSummary>>,
    pub in_room: bool,
    pub managed: Option<crate::views::Managed>,
    net: Net,
    art: ArtworkCache,
    likes: LikeOverrides,
}

impl Stage {
    pub fn new(size: Vec2) -> Self {
        let ctx = egui::Context::default();
        theme::install(&ctx, &palette::current());
        ctx.enable_accesskit();
        let net = Net::new(ctx.clone());
        let art = ArtworkCache::new(ctx.clone(), net.slot());
        Self {
            ctx,
            player: PlayerState::default(),
            prefs: GuiPrefs::default(),
            intents: Vec::new(),
            items: Vec::new(),
            texts: Vec::new(),
            places: Vec::new(),
            now_ms: 1_000_000,
            size,
            my_playlists: Loadable::default(),
            in_room: false,
            managed: None,
            net,
            art,
            likes: LikeOverrides::default(),
        }
    }

    /// Puts `track` in the player.
    pub fn load(&mut self, track: Track) {
        self.player.snapshot.duration_ms = track.duration_ms;
        self.player.snapshot.current = Some(QueueItem { id: 1, track, origin: None });
    }

    /// Draws one frame, `events` being what the user did since the last one.
    pub fn frame(&mut self, events: Vec<Event>, draw: &mut dyn FnMut(&mut Ui, &mut Cx<'_>)) {
        self.now_ms += 16;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.now_ms as f64 / 1000.0),
            events,
            ..Default::default()
        };
        let mut cx = Cx {
            net: &self.net,
            art: &mut self.art,
            player: &self.player,
            likes: &self.likes,
            out: &mut self.intents,
            list_key: None,
            now_ms: self.now_ms,
            visible: true,
            prefs: &self.prefs,
            offline: &Default::default(),
            update: &Default::default(),
            update_reenabled: false,
            game_mode: &Default::default(),
            my_playlists: &self.my_playlists,
            in_room: self.in_room,
            room_unread: self.in_room,
            managed: self.managed.clone(),
        };
        let mut out = self.ctx.run_ui(input, |ui| draw(ui, &mut cx));
        out.textures_delta.clear();
        let mut painted = Vec::new();
        out.shapes.iter().for_each(|s| texts(&s.shape, &mut painted));
        (self.texts, self.places) = painted.into_iter().unzip();
        self.items = out.platform_output.accesskit_update.map(items).unwrap_or_default();
    }

    /// Turns the wheel over `at`: down when `dy` is negative.
    pub fn wheel(&mut self, at: Pos2, dy: f32, draw: &mut dyn FnMut(&mut Ui, &mut Cx<'_>)) {
        let wheel = Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: Vec2::new(0.0, dy),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: Default::default(),
        };
        self.frame(vec![Event::PointerMoved(at)], draw);
        self.frame(vec![wheel], draw);
    }

    /// Presses and releases `key`.
    pub fn key(&mut self, key: egui::Key, draw: &mut dyn FnMut(&mut Ui, &mut Cx<'_>)) {
        for pressed in [true, false] {
            let event = Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
            self.frame(vec![event], draw);
        }
    }

    /// Lets `ms` pass, the pointer staying where it is.
    pub fn wait(&mut self, ms: u64, draw: &mut dyn FnMut(&mut Ui, &mut Cx<'_>)) {
        let end = self.now_ms + ms;
        while self.now_ms < end {
            self.now_ms += 50.min(end - self.now_ms);
            self.frame(vec![], draw);
        }
    }

    /// Clicks on what is named `label`, then lets the menu it opens settle.
    pub fn click(&mut self, label: &str, draw: &mut dyn FnMut(&mut Ui, &mut Cx<'_>)) {
        self.click_at(self.find(label).rect.center(), draw);
    }

    /// Opens the menu of what is named `label`.
    pub fn right_click(&mut self, label: &str, draw: &mut dyn FnMut(&mut Ui, &mut Cx<'_>)) {
        self.press(self.find(label).rect.center(), PointerButton::Secondary, draw);
    }

    pub fn click_at(&mut self, pos: Pos2, draw: &mut dyn FnMut(&mut Ui, &mut Cx<'_>)) {
        self.press(pos, PointerButton::Primary, draw);
    }

    fn press(&mut self, pos: Pos2, button: PointerButton, draw: &mut dyn FnMut(&mut Ui, &mut Cx<'_>)) {
        let button = |pressed| Event::PointerButton { pos, button, pressed, modifiers: Default::default() };
        self.frame(vec![Event::PointerMoved(pos)], draw);
        self.frame(vec![button(true)], draw);
        self.frame(vec![button(false)], draw);
        self.frame(vec![], draw);
        self.frame(vec![], draw);
    }

    /// What is named `label`; the test fails when nothing is.
    pub fn find(&self, label: &str) -> &Item {
        self.items.iter().find(|i| i.label == label).unwrap_or_else(|| {
            panic!("{label:?} is not on screen: {:?}", self.items.iter().map(|i| &i.label).collect::<Vec<_>>())
        })
    }

    pub fn shows(&self, label: &str) -> bool {
        self.items.iter().any(|i| i.label == label)
    }

    /// Where `text` is painted; the test fails when it isn't.
    pub fn place(&self, text: &str) -> Rect {
        let found = self.texts.iter().position(|t| t == text);
        self.places[found.unwrap_or_else(|| panic!("{text:?} is not painted: {:?}", self.texts))]
    }

    pub fn reads(&self, text: &str) -> bool {
        self.texts.iter().any(|t| t == text)
    }
}

fn texts(shape: &egui::Shape, found: &mut Vec<(String, Rect)>) {
    match shape {
        egui::Shape::Text(t) => found.push((t.galley.text().to_owned(), t.visual_bounding_rect())),
        egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| texts(s, found)),
        _ => {}
    }
}

/// The named elements of a frame.
fn items(update: egui::accesskit::TreeUpdate) -> Vec<Item> {
    let named = |(_, node): (_, egui::accesskit::Node)| {
        let label = node.label().or_else(|| node.value()).filter(|l| !l.is_empty())?.to_owned();
        let b = node.bounds()?;
        let rect = Rect::from_min_max(Pos2::new(b.x0 as f32, b.y0 as f32), Pos2::new(b.x1 as f32, b.y1 as f32));
        Some(Item { role: node.role(), label, rect })
    };
    update.nodes.into_iter().filter_map(named).collect()
}
