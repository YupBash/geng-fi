//! "Listen together": a friend's room, joined from the phone, whose music
//! plays here too. Rooms are opened on a computer.

use super::field::{self, Field};
use super::{CHIPS, PAD, RED, TOUCH, card, chip, dim, header, padded, pages, section, strong, text_line};
use crate::app::{DIM, MobileApp, RAISED, Screen, Sheet, TEXT, accent};
use crate::i18n::tr;
use crate::icons::{self, Icon};
use crate::net::Msg;
use egui::{Color32, Rect, RichText, Sense, Ui, pos2, vec2};
use gengfi_client::Client;
use gengfi_model::api::{MAX_ROOM_TEXT, RoomMessage, RoomSayRequest, RoomStatus, RoomStep};
use gengfi_model::listen::{ListenLink, MAX_NAME};
use gengfi_model::{Command, Result, Thumbnail, Track};
use std::time::{Duration, Instant};

/// How often the room is looked at, on its page and elsewhere.
const POLL: Duration = Duration::from_secs(1);
const POLL_AWAY: Duration = Duration::from_secs(3);
/// The quick answers, drawn by the computer's Geng-fi.
const REACTIONS: [&str; 3] = ["♥", "★", "♪"];

/// What was asked about the room.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Asked {
    Look,
    Say,
    Propose,
    Join,
    Leave,
}

#[derive(Default)]
pub struct Together {
    pub status: RoomStatus,
    /// The name the host sees; the account's, until another one is typed.
    name: String,
    named: bool,
    /// The invitation being typed or pasted.
    code: String,
    /// The message being typed.
    draft: String,
    /// Joining or leaving.
    busy: bool,
    error: Option<String>,
    polled: Option<Instant>,
    /// Grows with each room joined or left: older answers are of another room.
    turn: u64,
    /// The last message seen on the page.
    seen: u64,
}

impl Together {
    fn unread(&self) -> bool {
        self.status.chat.last().is_some_and(|m| m.id > self.seen)
    }

    /// The room takes songs proposed by this phone.
    pub fn can_propose(&self) -> bool {
        self.status.role.is_some() && self.status.connected && self.status.can_chat
    }
}

impl MobileApp {
    fn ask_room(&mut self, asked: Asked, job: impl FnOnce(&Client) -> Result<RoomStatus> + Send + 'static) {
        if matches!(asked, Asked::Join | Asked::Leave) {
            self.room.turn += 1;
            self.room.busy = true;
            self.room.error = None;
        }
        let turn = self.room.turn;
        self.net.fetch(move |c| Msg::Room { turn, asked, result: job(c).map(Box::new) });
    }

    /// Keeps up with the room: once at start (the engine may have stayed in
    /// one), then for as long as it lasts.
    pub fn follow_room(&mut self, ctx: &egui::Context) {
        if self.net.client.is_none() || (self.room.status.role.is_none() && self.room.polled.is_some()) {
            return;
        }
        let every = if self.screen() == &Screen::Together { POLL } else { POLL_AWAY };
        if !self.room.busy && self.room.polled.is_none_or(|t| t.elapsed() >= every) {
            self.room.polled = Some(Instant::now());
            self.ask_room(Asked::Look, Client::room);
        }
        ctx.request_repaint_after(every);
    }

    pub fn room_answered(&mut self, turn: u64, asked: Asked, result: Result<Box<RoomStatus>>) {
        if turn != self.room.turn {
            return;
        }
        if matches!(asked, Asked::Join | Asked::Leave) {
            self.room.busy = false;
        }
        let status = match result {
            Ok(status) => *status,
            Err(_) if asked == Asked::Look => return,
            Err(e) => {
                let why = explain(&e.message);
                let shown = matches!(self.sheet, Some(Sheet::Listen(_))) || self.screen() == &Screen::Together;
                if asked == Asked::Join && shown {
                    self.room.error = Some(why);
                } else {
                    self.toast(why);
                }
                return;
            }
        };
        let was_in = self.room.status.connected || self.room.status.reconnecting;
        if was_in
            && !status.connected
            && !status.reconnecting
            && self.screen() != &Screen::Together
            && let Some(e) = &status.error
        {
            self.toast(explain(e));
        }
        self.room.status = status;
        match asked {
            Asked::Join => {
                self.room.seen = 0;
                self.room.code.clear();
                if matches!(self.sheet, Some(Sheet::Listen(_))) {
                    self.sheet = None;
                }
                self.go(Screen::Together);
            }
            Asked::Propose => self.toast(tr("Proposed to the room")),
            Asked::Look | Asked::Say | Asked::Leave => {}
        }
    }

    fn join_room(&mut self, code: String) {
        if self.room.busy {
            return;
        }
        field::close(self);
        let name = self.room.name.trim().to_owned();
        self.ask_room(Asked::Join, move |c| c.room_join(&code, &name));
    }

    fn say(&mut self, text: String) {
        self.ask_room(Asked::Say, move |c| c.room_say(&RoomSayRequest { text, track: None }));
    }

    pub fn propose(&mut self, track: &Track) {
        let request = RoomSayRequest { text: String::new(), track: Some(track.clone()) };
        self.ask_room(Asked::Propose, move |c| c.room_say(&request));
    }

    /// A friend's music plays here: theirs to direct.
    pub fn follows_friend(&self) -> bool {
        self.room.status.managed_by().is_some()
    }

    /// `command` is the host's to give: says so. Play and pause are for this
    /// phone only.
    pub fn refused(&mut self, command: &Command) -> bool {
        if matches!(command, Command::Play | Command::Pause) {
            return false;
        }
        let settings = self.state.as_ref().map(|s| s.settings.clone()).unwrap_or_default();
        if !self.room.status.refuses(command, &settings) {
            return false;
        }
        let name = self.room.status.managed_by().unwrap_or_default().to_owned();
        self.toast(tr("{name} chooses the music. To propose a song, open its menu.").replace("{name}", &name));
        true
    }
}

/// The way to the room, or to join one.
pub fn door(ui: &mut Ui, app: &mut MobileApp) {
    let status = &app.room.status;
    let (title, detail) = if status.role.is_some() {
        let title = tr("{name}'s room").replace("{name}", &status.host_name);
        (title, if app.room.unread() { tr("New message").to_owned() } else { state(status).0 })
    } else {
        (tr("Listen together").to_owned(), tr("Join a friend and hear their music at the same moment.").to_owned())
    };
    let r = card(ui, |ui| {
        let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), TOUCH), Sense::click());
        if r.is_pointer_button_down_on() {
            ui.painter().rect_filled(rect.expand2(vec2(8.0, 4.0)), super::MEDIUM, super::PRESSED);
        }
        text_line(ui, rect.min + vec2(0.0, 4.0), &title, 16.0, TEXT, rect.width());
        text_line(ui, rect.min + vec2(0.0, 27.0), &detail, 13.5, DIM, rect.width());
        r
    });
    if r.clicked() {
        app.go(Screen::Together);
    }
}

pub fn show(ui: &mut Ui, app: &mut MobileApp) {
    if app.room.status.role.is_some() {
        app.room.seen = app.room.status.chat.last().map_or(0, |m| m.id);
        room(ui, app);
    } else {
        lobby(ui, app);
    }
}

fn lobby(ui: &mut Ui, app: &mut MobileApp) {
    header(ui, app, tr("Listen together"), true);
    dim(ui, tr("Paste the link a friend sent you: their music plays here too, at the same moment."));
    dim(ui, tr("For now, a room is opened from Geng-fi on a computer."));
    ui.add_space(8.0);
    name_field(ui, app);
    let mut code = std::mem::take(&mut app.room.code);
    let said = padded(ui, |ui| {
        ui.label(RichText::new(tr("Invitation link")).color(DIM).size(14.0));
        field::boxed(ui, app, &mut code, Field { longest: 1000, ..Field::new("room-code", tr("Paste the link")) })
    });
    let mut join = said.entered;
    padded(ui, |ui| {
        if chip(ui, tr("Paste"), false).clicked() {
            match crate::platform::clipboard().as_deref().and_then(invitation) {
                Some(link) => code = link,
                None => app.toast(tr("Copy the invitation link first.")),
            }
        }
    });
    problem(ui, app);
    let label = if app.room.busy { tr("One moment…") } else { tr("Join") };
    join |= main_button(ui, label).clicked();
    if join && !app.room.busy {
        match invitation(&code) {
            Some(link) => app.join_room(link),
            None => app.room.error = Some(tr("This isn't an invitation link or a room code.").to_owned()),
        }
    }
    app.room.code = code;
}

/// The invitation in `text`, which may come with other words.
fn invitation(text: &str) -> Option<String> {
    let invites = |w: &&str| w.starts_with("GF1.") || ListenLink::parse(w).is_some_and(|l| l.room.is_some());
    text.split_whitespace().find(invites).map(str::to_owned)
}

fn name_field(ui: &mut Ui, app: &mut MobileApp) {
    if !app.room.named
        && let Some(account) = app.auth.as_ref().and_then(|a| a.account.as_ref())
    {
        app.room.name = account.name.chars().take(MAX_NAME).collect();
        app.room.named = true;
    }
    let mut name = std::mem::take(&mut app.room.name);
    let said = padded(ui, |ui| {
        ui.label(RichText::new(tr("Your name")).color(DIM).size(14.0));
        field::boxed(ui, app, &mut name, Field { longest: MAX_NAME, ..Field::new("room-name", "Geng-fi") })
    });
    app.room.named |= said.changed;
    app.room.name = name;
}

/// Why the room couldn't be joined.
fn problem(ui: &mut Ui, app: &MobileApp) {
    if let Some(e) = &app.room.error {
        padded(ui, |ui| ui.label(RichText::new(e).color(RED)));
    }
}

/// The question an invitation opens. No room is joined before a tap. True
/// once the sheet is to close.
pub fn ask(ui: &mut Ui, app: &mut MobileApp, link: &ListenLink) -> bool {
    super::player::sheet_title(ui, tr("Listen together"));
    let (text, label) = match &link.host_name {
        Some(host) => (
            tr("{host} is sharing their music: your Geng-fi can follow it.").replace("{host}", host),
            tr("Listen along with {host}").replace("{host}", host),
        ),
        None => (
            tr("Someone is sharing their music: your Geng-fi can follow it.").to_owned(),
            tr("Listen along").to_owned(),
        ),
    };
    dim(ui, &text);
    name_field(ui, app);
    problem(ui, app);
    let label = if app.room.busy { tr("One moment…") } else { &label };
    if main_button(ui, label).clicked()
        && let Some(room) = &link.room
    {
        app.join_room(ListenLink::default().with_room(room.clone(), "").app_url());
    }
    if let Some(id) = &link.video_id
        && pages::big_button(ui, tr("Just this song")).clicked()
    {
        app.open_link(crate::links::Link::Song(id.clone()));
        return true;
    }
    false
}

/// How this phone follows the room, and whether something is wrong.
fn state(status: &RoomStatus) -> (String, bool) {
    if status.reconnecting {
        return (tr("Connection lost: trying again…").to_owned(), false);
    }
    if let Some(e) = &status.error {
        return (explain(e), true);
    }
    if status.leading {
        return (tr("You lead the music: everyone hears what you play.").to_owned(), false);
    }
    let Some(name) = status.managed_by() else { return (tr("The room is closed.").to_owned(), false) };
    let text = match status.sync.step {
        _ if status.paused_here => tr("Paused on this phone. Press play to catch up with {name}."),
        RoomStep::CatchingUp => tr("Catching up with {name}…"),
        RoomStep::Unplayable => tr("This song doesn't play on this device. The next one will follow."),
        RoomStep::InStep => tr("In sync with {name}"),
        RoomStep::Paused | RoomStep::Unknown => tr("{name} leads the music."),
    };
    (text.replace("{name}", name), false)
}

fn room(ui: &mut Ui, app: &mut MobileApp) {
    let status = app.room.status.clone();
    header(ui, app, &tr("{name}'s room").replace("{name}", &status.host_name), true);
    let (text, wrong) = state(&status);
    padded(ui, |ui| {
        ui.label(RichText::new(text).color(if wrong { RED } else { DIM }));
        let there = status.connected || status.reconnecting;
        let label = match there {
            _ if app.room.busy => tr("One moment…"),
            true => tr("Leave the room"),
            false => tr("Close"),
        };
        if chip(ui, label, false).clicked() && !app.room.busy {
            app.ask_room(Asked::Leave, Client::room_leave);
        }
    });
    section(ui, tr("In the room"));
    person(ui, app, &status.host_name, status.host_photo.as_deref(), Some(tr("Host")));
    for (n, name) in status.members.iter().enumerate() {
        let leads = (status.lead_at == Some(n)).then(|| tr("Leads the music"));
        person(ui, app, name, status.photos.get(n).and_then(Option::as_deref), leads);
    }
    // The songs added, and the one the playlist goes on with.
    if !status.queue.is_empty() {
        section(ui, tr("Up next"));
        for track in status.queue.iter().take((status.queue_added + 1).min(5)) {
            song(ui, app, track);
        }
    }
    section(ui, tr("Chat"));
    if !status.can_chat && status.connected {
        dim(ui, tr("The host needs a newer Geng-fi for the chat."));
        return;
    }
    if status.connected {
        write(ui, app);
    }
    if status.chat.is_empty() {
        dim(ui, tr("Say something, or propose a song from its menu."));
    }
    // The latest first, right under the field.
    for message in status.chat.iter().rev() {
        said(ui, app, message);
    }
}

fn write(ui: &mut Ui, app: &mut MobileApp) {
    let mut draft = std::mem::take(&mut app.room.draft);
    padded(ui, |ui| {
        let asked = Field { longest: MAX_ROOM_TEXT, ..Field::new("room-chat", tr("Write to the room")) };
        let mut send = field::boxed(ui, app, &mut draft, asked).entered;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = CHIPS;
            send |= chip(ui, tr("Send"), true).clicked();
            for reaction in REACTIONS {
                // Room for a finger; the sign is drawn over it.
                let r = chip(ui, "    ", false);
                sign(ui, r.rect.center(), reaction);
                if r.clicked() {
                    app.say(reaction.to_owned());
                }
            }
        });
        if send && !draft.trim().is_empty() {
            app.say(draft.trim().to_owned());
            draft.clear();
            // The keyboard writes in a field of its own: closed with the text.
            field::close(app);
        }
    });
    app.room.draft = draft;
}

/// A quick answer, drawn: the phone's fonts lack the heart and the star.
fn sign(ui: &Ui, at: egui::Pos2, reaction: &str) {
    let rect = Rect::from_center_size(at, vec2(18.0, 18.0));
    match reaction {
        "♥" => icons::paint(ui.painter(), rect, Icon::HeartFilled, RED),
        "★" => {
            let color = Color32::from_rgb(0xFB, 0xC8, 0x4C);
            let point = |i: u8| {
                let far = if i.is_multiple_of(2) { 9.5 } else { 4.0 };
                at + far * egui::Vec2::angled(std::f32::consts::PI * (f32::from(i) / 5.0 - 0.5))
            };
            let mut star = egui::Mesh::default();
            star.colored_vertex(at, color);
            (0..10).for_each(|i| star.colored_vertex(point(i), color));
            (0..10).for_each(|i| star.add_triangle(0, i + 1, (i + 1) % 10 + 1));
            ui.painter().add(star);
        }
        _ => {
            ui.painter().text(at, egui::Align2::CENTER_CENTER, reaction, egui::FontId::proportional(19.0), accent());
        }
    }
}

/// What the page is for: across the screen, in the accent color.
fn main_button(ui: &mut Ui, label: &str) -> egui::Response {
    padded(ui, |ui| {
        let text = RichText::new(label).font(strong(16.0)).color(super::INK);
        let button = egui::Button::new(text).fill(accent()).corner_radius(TOUCH / 2.0);
        ui.add_sized([ui.available_width(), TOUCH], button)
    })
}

/// Someone of the room: photo (or first letter), name, and what they are.
fn person(ui: &mut Ui, app: &mut MobileApp, name: &str, photo: Option<&str>, what: Option<&str>) {
    const SIDE: f32 = 40.0;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), TOUCH), Sense::hover());
    let face = Rect::from_center_size(pos2(rect.min.x + PAD + SIDE / 2.0, rect.center().y), vec2(SIDE, SIDE));
    match photo {
        Some(url) => {
            let photo = [Thumbnail { url: url.to_owned(), width: 88, height: 88 }];
            app.art.paint(ui, &app.net, face, &photo, SIDE / 2.0);
        }
        None => {
            ui.painter().circle_filled(face.center(), SIDE / 2.0, RAISED);
            let letter = name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
            ui.painter().text(face.center(), egui::Align2::CENTER_CENTER, letter, strong(17.0), TEXT);
        }
    }
    let x = face.max.x + 12.0;
    let width = rect.max.x - PAD - x;
    match what {
        Some(what) => {
            text_line(ui, pos2(x, rect.min.y + 4.0), name, 16.0, TEXT, width);
            text_line(ui, pos2(x, rect.min.y + 26.0), what, 13.0, accent(), width);
        }
        None => text_line(ui, pos2(x, rect.center().y - 10.0), name, 16.0, TEXT, width),
    }
}

/// A song of the room: a tap opens its menu (it isn't ours to play).
fn song(ui: &mut Ui, app: &mut MobileApp, track: &Track) {
    if super::row(ui, app, &track.thumbnails, &track.title, &super::artists(track), false, false).clicked() {
        app.open_sheet(Sheet::Song(Box::new(track.clone())));
    }
}

fn said(ui: &mut Ui, app: &mut MobileApp, message: &RoomMessage) {
    padded(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let color = if message.host { accent() } else { TEXT };
            ui.label(RichText::new(&message.name).font(strong(15.0)).color(color));
            if REACTIONS.contains(&message.text.as_str()) {
                let (rect, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
                sign(ui, rect.center(), &message.text);
                return;
            }
            let (words, color) =
                if message.text.is_empty() { (tr("proposes a song"), DIM) } else { (message.text.as_str(), TEXT) };
            ui.label(RichText::new(words).size(15.0).color(color));
        });
    });
    if let Some(track) = &message.track {
        song(ui, app, track);
    }
}

/// The engine's (English) reasons, in the phone's language.
pub fn explain(e: &str) -> String {
    let known = [
        ("the host closed the room", tr("The host closed the room.")),
        ("the host removed you from the room", tr("The host removed you from the room.")),
        ("lost the connection to the host", tr("Lost the connection to the host.")),
        ("wrong room code", tr("This invitation no longer works: the room was closed.")),
        ("not in a room", tr("The room is closed.")),
        ("only songs from YouTube can be proposed", tr("Only songs from YouTube can be proposed.")),
        ("too old for the chat", tr("The host needs a newer Geng-fi for the chat.")),
        ("the room is full", tr("The room is full.")),
        ("this room code isn't valid", tr("This isn't an invitation link or a room code.")),
        (
            "can't reach the room's host",
            tr("Can't reach the host: the room may be closed, or not ready yet. Try again in a moment."),
        ),
        ("the room's host didn't answer", tr("The host didn't answer. Try again.")),
        ("the room's host manages the music", tr("The host chooses the music.")),
    ];
    known.iter().find(|(k, _)| e.contains(k)).map_or_else(|| e.to_owned(), |(_, t)| (*t).to_owned())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::links::{Link, find};
    use crate::testing::{Phone, song};
    use gengfi_model::GengfiError;
    use gengfi_model::api::{RoomRole, RoomSync};

    pub fn in_room() -> RoomStatus {
        RoomStatus {
            role: Some(RoomRole::Guest),
            host_name: "Ben".into(),
            members: vec!["Alex".into(), "Sam".into()],
            connected: true,
            can_chat: true,
            sync: RoomSync { step: RoomStep::InStep, offset_ms: 0 },
            queue: vec![song("aaaaaaaaaaa", "Aerials")],
            chat: vec![
                RoomMessage { id: 1, name: "Ben".into(), host: true, text: "hello".into(), track: None },
                RoomMessage { id: 3, name: "Alex".into(), text: "♥".into(), ..Default::default() },
                RoomMessage { id: 4, name: "Alex".into(), text: "★".into(), ..Default::default() },
                RoomMessage {
                    id: 2,
                    name: "Sam".into(),
                    track: Some(song("bbbbbbbbbbb", "Toxicity")),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
    }

    fn answer(phone: &mut Phone, asked: Asked, result: Result<RoomStatus>) {
        let turn = phone.app.room.turn;
        phone.app.net.answer(Msg::Room { turn, asked, result: result.map(Box::new) });
        phone.frame(vec![]);
        phone.frame(vec![]);
    }

    fn invited() -> Phone {
        let mut phone = Phone::playing(song("ccccccccccc", "Mine"));
        let link = format!("gengfi://listen?v=dQw4w9WgXcQ&r=a-b.{}&n=Ben", "0".repeat(32));
        let Some(link @ Link::Room(_)) = find(&link) else { panic!("a room") };
        phone.app.open_link(link);
        phone.frame(vec![]);
        phone.frame(vec![]);
        phone
    }

    #[test]
    fn an_invitation_asks_before_joining() {
        let mut phone = invited();
        assert!(phone.reads("Listen along with Ben") && phone.reads("Just this song"), "{:?}", phone.texts());
        assert!(!phone.app.room.busy, "nothing joined before a tap");
        phone.tap_text("Listen along with Ben");
        assert!(phone.app.room.busy && phone.reads("One moment…"), "{:?}", phone.texts());
        answer(&mut phone, Asked::Join, Err(GengfiError::invalid("wrong room code")));
        assert!(phone.reads("This invitation no longer works: the room was closed."), "{:?}", phone.texts());
        phone.tap_text("Listen along with Ben");
        answer(&mut phone, Asked::Join, Ok(in_room()));
        assert!(phone.app.sheet.is_none() && phone.app.screen() == &Screen::Together);
        for text in ["Ben's room", "In sync with Ben", "Alex", "Sam", "Aerials"] {
            assert!(phone.reads(text), "{text}: {:?}", phone.texts());
        }
    }

    #[test]
    fn the_host_directs_the_music_but_the_phone_can_pause() {
        let mut phone = invited();
        phone.app.sheet = None;
        answer(&mut phone, Asked::Join, Ok(in_room()));
        phone.sent();
        phone.app.command(Command::Next);
        phone.app.seek(5_000);
        phone.app.toggle_shuffle();
        assert!(phone.sent().is_empty(), "the host's to give");
        assert_ne!(phone.app.state.as_ref().unwrap().position_ms, 5_000, "nor shown as done");
        phone.app.toggle_play();
        assert_eq!(phone.sent(), [Command::Pause]);
        phone.app.toggle_play();
        assert_eq!(phone.sent(), [Command::Play]);
        // Their own music again once out.
        answer(&mut phone, Asked::Leave, Ok(RoomStatus::default()));
        assert!(phone.reads("Join"), "{:?}", phone.texts());
        phone.app.command(Command::Next);
        assert_eq!(phone.sent(), [Command::Next]);
    }

    #[test]
    fn a_song_is_proposed_from_its_menu() {
        let mut phone = invited();
        phone.app.sheet = None;
        answer(&mut phone, Asked::Join, Ok(in_room()));
        phone.app.open_sheet(Sheet::Song(Box::new(song("ddddddddddd", "Chop Suey"))));
        phone.frame(vec![]);
        phone.frame(vec![]);
        assert!(phone.reads("Propose to the room") && !phone.reads("Play next"), "{:?}", phone.texts());
        phone.tap_text("Propose to the room");
        assert!(phone.app.sheet.is_none());
    }

    #[test]
    fn an_answer_about_the_room_just_left_is_ignored() {
        let mut phone = invited();
        phone.app.sheet = None;
        answer(&mut phone, Asked::Join, Ok(in_room()));
        let turn = phone.app.room.turn;
        phone.tap_text("Leave the room");
        assert_eq!(phone.app.room.turn, turn + 1);
        phone.app.net.answer(Msg::Room { turn, asked: Asked::Look, result: Ok(Box::new(in_room())) });
        answer(&mut phone, Asked::Leave, Ok(RoomStatus::default()));
        assert!(phone.app.room.status.role.is_none());
    }

    #[test]
    fn an_invitation_is_found_among_other_words() {
        let link = format!("https://yupbash.github.io/geng-fi/listen/#r=a-b.{}", "0".repeat(32));
        assert_eq!(invitation(&format!("viens ! {link} vite")), Some(link));
        assert_eq!(invitation("GF1.abc"), Some("GF1.abc".into()));
        assert_eq!(invitation("https://youtu.be/dQw4w9WgXcQ"), None);
    }
}
