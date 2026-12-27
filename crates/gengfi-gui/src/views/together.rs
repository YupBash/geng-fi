//! "Listen together": open a room on this PC or join a friend's, and follow
//! the host's music.

use crate::i18n::{tr, trf};
use crate::n_;
use crate::net::Msg;
use crate::theme::{self, Icon, palette, space};
use crate::views::Cx;
use crate::widgets::campfire::{self, Person, Reaction, Says, Song};
use crate::widgets::{art, buttons, common, room_queue};
use egui::{Color32, Rect, RichText, Ui, pos2, vec2};
use gengfi_model::api::{RoomHostRequest, RoomMessage, RoomRole, RoomSayRequest, RoomStatus, RoomStep, TunnelState};
use gengfi_model::command::EnqueuePosition;
use gengfi_model::listen::ListenLink;
use gengfi_model::{Command, Track};
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(700);
/// The same while another page shows.
const POLL_AWAY: Duration = Duration::from_secs(3);
const CHAT_WIDTH: f32 = 320.0;
/// How long a bubble stays above who spoke.
const BUBBLE: Duration = Duration::from_secs(6);

#[derive(Debug, Default)]
pub struct TogetherPage {
    status: RoomStatus,
    name: String,
    code: String,
    /// Being written in the chat.
    draft: String,
    /// Opening, joining or leaving.
    busy: bool,
    error: Option<String>,
    polled: Option<Instant>,
    /// What was copied last.
    copied: Option<String>,
    /// The last message each side of the picture knows: seen here, and when the
    /// new ones came (for the bubbles).
    seen: u64,
    heard: Vec<(u64, Instant)>,
}

impl TogetherPage {
    pub fn apply(&mut self, result: gengfi_model::Result<RoomStatus>) {
        self.busy = false;
        match result {
            Ok(s) => {
                if s.role.is_some() {
                    self.error = None;
                }
                let same_room = self.status.role.is_some() && self.status.host_name == s.host_name;
                let known = self.status.chat.last().map_or(0, |m| m.id);
                if same_room {
                    self.heard.retain(|(_, at)| at.elapsed() < BUBBLE);
                    self.heard.extend(s.chat.iter().filter(|m| m.id > known).map(|m| (m.id, Instant::now())));
                } else {
                    self.heard.clear();
                    self.seen = 0;
                }
                self.status = s;
            }
            Err(e) => self.error = Some(explain(&e.message)),
        }
    }

    #[cfg(test)]
    pub fn status(&self) -> &RoomStatus {
        &self.status
    }

    /// Something was said since the room was last looked at.
    pub fn unread(&self) -> bool {
        self.status.role.is_some() && self.status.chat.last().is_some_and(|m| m.id > self.seen)
    }

    /// Keeps up with the room while another page shows. Returns when to look
    /// again.
    pub fn follow(&mut self, net: &crate::net::Net) -> Option<Duration> {
        self.status.role?;
        if self.polled.is_none_or(|t| t.elapsed() >= POLL_AWAY) && !self.busy {
            self.polled = Some(Instant::now());
            net.fetch(|c| Msg::Room(c.room()));
        }
        Some(POLL_AWAY)
    }

    /// What `name` said a moment ago.
    fn just_said(&self, name: &str, host: bool) -> Option<Says<'_>> {
        let recent = |id| self.heard.iter().any(|(n, at)| *n == id && at.elapsed() < BUBBLE);
        let message = self.status.chat.iter().rev().find(|m| m.host == host && m.name == name && recent(m.id))?;
        Some(match (Reaction::read(&message.text), &message.track) {
            (Some(reaction), _) => Says::Reaction(reaction),
            (None, Some(track)) if message.text.is_empty() => Says::Words(&track.title),
            _ => Says::Words(&message.text),
        })
    }

    /// In a room whose chat takes proposals.
    pub fn can_propose(&self) -> bool {
        self.status.role.is_some() && self.status.connected && self.status.can_chat
    }

    /// Set for a guest: the host directs the music.
    pub fn managed(&self) -> Option<crate::views::Managed> {
        let name = self.status.managed_by()?.to_owned();
        Some(crate::views::Managed { name, paused_here: self.status.paused_here })
    }

    /// Why `command` can't be given in this room, if it can't.
    pub fn refusal(&self, command: &Command, settings: &gengfi_model::PlaybackSettings) -> Option<String> {
        self.managed().filter(|_| self.status.refuses(command, settings)).map(|managed| managed.why())
    }

    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, account: Option<&str>) {
        if self.polled.is_none_or(|t| t.elapsed() >= POLL) && !self.busy {
            self.polled = Some(Instant::now());
            cx.net.fetch(|c| Msg::Room(c.room()));
        }
        ui.ctx().request_repaint_after(POLL);
        if self.name.is_empty() {
            self.name = account.unwrap_or_default().to_owned();
        }
        if self.status.role.is_some() {
            self.seen = self.status.chat.last().map_or(0, |m| m.id);
            self.room(ui, cx);
            self.error_line(ui);
            return;
        }
        common::page_title(ui, tr("Listen together"), None);
        ui.scope(|ui| {
            ui.set_max_width(640.0);
            ui.add(egui::Label::new(
            RichText::new(tr(
                "One of you opens a room, the others join with its link and hear the same music at the same moment. Each Geng-fi plays the songs on its own: only the song and its position are shared.",
            ))
            .color(palette::text_dim()),
        ).wrap());
        });
        ui.add_space(space::XL);
        self.lobby(ui, cx);
        self.error_line(ui);
    }

    fn error_line(&self, ui: &mut Ui) {
        if let Some(e) = &self.error {
            ui.add_space(space::S);
            ui.add(egui::Label::new(RichText::new(e).color(palette::danger())).wrap());
        }
    }

    fn lobby(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        if let Some(e) = &self.status.error {
            ui.label(RichText::new(explain(e)).color(palette::text_dim()));
            ui.add_space(space::S);
        }
        ui.scope(|ui| {
            ui.set_max_width(640.0);
            let name = ui.label(RichText::new(tr("Your name")).color(palette::text_dim()));
            ui.add(egui::TextEdit::singleline(&mut self.name).char_limit(32).desired_width(260.0)).labelled_by(name.id);
            ui.add_space(space::XL);
            ui.label(theme::title(tr("Open a room"), theme::size::SECTION));
            ui.label(
                RichText::new(tr("Your friends follow your music. Keep Geng-fi open while the room lasts."))
                    .color(palette::text_dim()),
            );
            ui.add_space(space::S);
            let open = ui
                .add_enabled_ui(!self.busy, |ui| buttons::pill_button(ui, Some(Icon::Radio), tr("Open a room"), true));
            if open.inner.clicked() {
                self.open(cx);
            }
            ui.add_space(space::S);
            faint(
                ui,
                tr(
                    "It goes through Cloudflare, so it works behind any router and your address stays hidden. The first time, Geng-fi downloads Cloudflare's program (20 to 55 MB); it only runs while a room is open.",
                ),
            );
            ui.add_space(space::XXL);
            ui.label(theme::title(tr("Join a friend"), theme::size::SECTION));
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.code)
                        .hint_text(tr("Paste the link"))
                        .desired_width(360.0),
                );
                let ok = !self.busy && is_invitation(self.code.trim());
                if ui.add_enabled_ui(ok, |ui| buttons::pill_button(ui, None, tr("Join"), false)).inner.clicked() {
                    self.busy = true;
                    self.error = None;
                    let (code, name) = (self.code.trim().to_owned(), self.name.clone());
                    cx.net.fetch(move |c| Msg::Room(c.room_join(&code, &name)));
                }
            });
            if self.busy {
                ui.add_space(space::S);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new(tr("One moment…")).color(palette::text_dim()));
                });
            }
        });
    }

    /// The room: everybody around the fire, and the chat.
    fn room(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let status = self.status.clone();
        let host = status.role == Some(RoomRole::Host);
        ui.horizontal(|ui| {
            let title = trf("{name}'s room", &[("name", &status.host_name)]);
            let close = match (host, status.connected || status.reconnecting) {
                (true, _) => tr("Close the room"),
                (false, true) => tr("Leave the room"),
                (false, false) => tr("Close"),
            };
            let room = (ui.available_width() - 380.0).max(120.0);
            let title = common::elided_text(ui, &title, theme::display(theme::size::PAGE_TITLE), room);
            ui.label(theme::title(title, theme::size::PAGE_TITLE));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if buttons::pill_button(ui, None, close, false).clicked() {
                    self.leave(cx);
                }
                if let Some(link) = status.invite_link().filter(|_| status.tunnel == TunnelState::Ready) {
                    let copied = self.copied.as_deref() == Some(link.as_str());
                    let label = if copied { tr("Copied") } else { tr("Copy the link") };
                    if buttons::pill_button(ui, Some(Icon::Copy), label, true).clicked() {
                        ui.ctx().copy_text(link.clone());
                        self.copied = Some(link);
                    }
                }
            });
        });
        self.state_line(ui, &status);
        lead_line(ui, cx, &status);
        ui.add_space(space::S);

        let height = (ui.clip_rect().bottom() - ui.cursor().top() - 28.0).max(420.0);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::hover());
        // The chat lies on the picture, or under it when there is no room beside.
        let wide = rect.width() >= 760.0;
        let (scene, area, chat, songs, planted) = if wide {
            let chat = Rect::from_min_max(
                pos2(rect.left() + space::M, rect.top() + space::M),
                pos2(rect.left() + space::M + CHAT_WIDTH, rect.bottom() - space::M),
            );
            let area = rect.with_min_x(chat.right());
            let least = if status.members.len() > 6 { 600.0 } else { 330.0 };
            if area.width() >= room_queue::WIDTH + least {
                let songs = area.shrink(space::M).with_min_x(area.right() - space::M - room_queue::WIDTH);
                (rect, area.with_max_x(songs.left()), chat, songs, true)
            } else {
                // The camp needs its width: the songs are above the chat.
                let split = chat.top() + chat.height() * 0.4;
                (rect, area, chat.with_min_y(split + space::M), chat.with_max_y(split), false)
            }
        } else {
            let split = rect.top() + height * 0.6;
            let scene = rect.with_max_y(split);
            let below = rect.with_min_y(split + space::S);
            let songs = below.with_min_x(below.right() - (below.width() * 0.4).min(room_queue::WIDTH));
            (scene, scene, below.with_max_x(songs.left() - space::M), songs.shrink2(vec2(4.0, 0.0)), false)
        };
        let photo = |n: usize| status.photos.get(n).and_then(Option::as_deref);
        let guests: Vec<Person<'_>> = status
            .members
            .iter()
            .enumerate()
            .map(|(n, name)| Person {
                name,
                photo: photo(n),
                says: self.just_said(name, false),
                leads: status.lead_at == Some(n),
            })
            .collect();
        let me = Person {
            name: &status.host_name,
            photo: status.host_photo.as_deref(),
            says: self.just_said(&status.host_name, true),
            leads: false,
        };
        let moving = cx.visible && !crate::custom::still();
        let beat = if moving { cx.now_ms / campfire::FRAME_MS } else { 0 };
        if moving {
            ui.ctx().request_repaint_after(Duration::from_millis(campfire::FRAME_MS));
        }
        let track = cx.player.current_track();
        let artist = track.map(Track::artist_line).unwrap_or_default();
        let song = track.map(|t| Song {
            title: &t.title,
            artist: &artist,
            cover: &t.thumbnails,
            progress: t.duration_ms.map_or(0.0, |d| cx.player.position(cx.now_ms) as f32 / d.max(1) as f32),
        });
        let places = campfire::paint(ui, cx.art, scene, area, &me, &guests, song.as_ref(), beat);
        let sky = places.song;
        if host {
            for (n, photo) in places.guests.iter().enumerate() {
                let (Some(id), Some(name)) = (status.member_ids.get(n), status.members.get(n)) else { continue };
                let response = ui.interact(*photo, ui.scope_id().with(("room-guest", id)), egui::Sense::click());
                buttons::speak(&response, egui::Role::Button, name);
                let response = response.on_hover_cursor(egui::CursorIcon::ContextMenu);
                response.context_menu(|ui| guest_menu(ui, cx, &status, n));
            }
            if status.lead.is_some() {
                let id = ui.scope_id().with("room-host");
                ui.interact(places.host, id, egui::Sense::click()).context_menu(|ui| lead_back(ui, cx));
            }
        }
        if let Some(song) = &song {
            let response = ui.interact(sky, ui.scope_id().with("room-song"), egui::Sense::click());
            buttons::speak(&response, egui::Role::Button, song.title);
            if response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tr("Now playing")).clicked() {
                cx.navigate(crate::nav::Route::NowPlaying);
            }
        }
        {
            // The songs added, and the one the playlist goes on with.
            let next: Vec<room_queue::Next<'_>> = status
                .queue
                .iter()
                .take(status.queue_added + 1)
                .map(|track| {
                    let said = |m: &&RoomMessage| m.track.as_ref().is_some_and(|t| t.video_id == track.video_id);
                    let by = status.chat.iter().rev().filter(|m| !m.host).find(said).map(|m| m.name.as_str());
                    room_queue::Next { track, by }
                })
                .collect();
            let (added, then) = next.split_at(status.queue_added.min(next.len()));
            let then = then.first().map(|song| (song, status.queue_from.as_deref()));
            if room_queue::show(ui, cx.art, songs, planted, added, then, status.directs()) {
                cx.navigate(crate::nav::Route::Queue);
            }
        }
        ui.scope_builder(egui::UiBuilder::new().max_rect(chat), |ui| self.chat(ui, cx, &status, status.directs()));
    }

    /// What the picture doesn't say: how far the link is, a lost connection.
    fn state_line(&self, ui: &mut Ui, status: &RoomStatus) {
        if status.role == Some(RoomRole::Host) {
            self.link_part(ui, status);
            if status.public {
                let text = tr("Open to anyone who sees your Discord profile. Closing the room also turns that off.");
                ui.add(egui::Label::new(RichText::new(text).color(palette::text_dim())).wrap());
            } else if status.tunnel == TunnelState::Ready && status.members.is_empty() {
                let text = tr("Nobody has joined yet: send the link to your friends.");
                ui.label(RichText::new(text).color(palette::text_dim()));
            }
            if let Some(text) = guests_sync(status) {
                ui.add(egui::Label::new(RichText::new(text).color(palette::text_dim())).truncate());
            }
        } else if status.reconnecting {
            ui.label(RichText::new(tr("Connection lost: trying again…")).color(palette::text_dim()));
        } else if let Some(e) = &status.error {
            ui.label(RichText::new(explain(e)).color(palette::danger()));
        } else if let Some(text) = own_sync(status) {
            ui.label(RichText::new(text).color(palette::text_dim()));
        }
    }

    fn chat(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, status: &RoomStatus, host: bool) {
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(8, 7, 16, 235));
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect.shrink(space::M)), |ui| {
            let writes = status.can_chat && status.connected;
            let gaps = 3.0 * ui.spacing().item_spacing.y;
            let reactions = if writes { REACTION + space::S + gaps } else { 0.0 };
            let lines = ui.available_height() - theme::CONTROL_HEIGHT - space::S - reactions;
            egui::ScrollArea::vertical()
                .id_salt("room-chat")
                .max_height(lines)
                .min_scrolled_height(lines)
                .auto_shrink([false, false])
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    if !status.can_chat && status.connected {
                        faint(ui, tr("The host needs a newer Geng-fi for the chat."));
                    } else if status.chat.is_empty() {
                        faint(ui, tr("Say something, or right-click a song to propose it here."));
                    }
                    for message in &status.chat {
                        // Further down, in the host's playlist: it can still go first.
                        let waiting =
                            |t: &Track| status.queue.iter().take(status.queue_added).any(|q| q.video_id == t.video_id);
                        line(ui, cx, message, host, message.track.as_ref().is_some_and(waiting));
                    }
                });
            ui.add_space(space::S);
            if writes {
                reactions_row(ui, cx);
                ui.add_space(space::S);
                self.write(ui, cx);
            }
        });
    }

    /// The field to write in.
    fn write(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        ui.horizontal(|ui| {
            let send = buttons::pill_width(ui, tr("Send"));
            let field = egui::TextEdit::singleline(&mut self.draft)
                .char_limit(gengfi_model::api::MAX_ROOM_TEXT)
                .hint_text(tr("Write to the room"))
                .min_size(vec2(0.0, theme::CONTROL_HEIGHT))
                .align(egui::Align2::LEFT_CENTER)
                .desired_width(ui.available_width() - send - space::S - 10.0);
            let field = ui.add(field);
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let ready = !self.draft.trim().is_empty();
            let clicked =
                ui.add_enabled_ui(ready, |ui| buttons::pill_button(ui, None, tr("Send"), true)).inner.clicked();
            if ready && (enter || clicked) {
                let request = RoomSayRequest { text: std::mem::take(&mut self.draft), track: None };
                cx.net.fetch(move |c| Msg::Room(c.room_say(&request)));
            }
            if enter {
                field.request_focus();
            }
        });
    }

    fn open(&mut self, cx: &mut Cx<'_>) {
        self.busy = true;
        self.error = None;
        let request = RoomHostRequest { name: self.name.clone(), tunnel: true, direct: false, public: false };
        cx.net.fetch(move |c| Msg::Room(c.room_host(&request)));
    }

    /// The invitation link, or how far it is.
    fn link_part(&self, ui: &mut Ui, status: &RoomStatus) {
        let waiting = |ui: &mut Ui, text: &str| {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(14.0).color(palette::text_dim()));
                ui.label(RichText::new(text).color(palette::text_dim()));
            });
        };
        match status.tunnel {
            TunnelState::Downloading => waiting(
                ui,
                &trf(
                    "Downloading Cloudflare's program… {percent} %",
                    &[("percent", &status.tunnel_progress.to_string())],
                ),
            ),
            TunnelState::Starting => waiting(ui, tr("Asking Cloudflare for a link…")),
            TunnelState::Off | TunnelState::Ready => {}
            TunnelState::Failed => {
                let e = status.tunnel_error.as_deref().unwrap_or_default();
                let text = trf("The link isn't ready: {e}. Geng-fi keeps trying.", &[("e", e)]);
                ui.add(egui::Label::new(RichText::new(text).color(palette::danger())).wrap());
            }
        }
    }

    fn leave(&mut self, cx: &mut Cx<'_>) {
        self.busy = true;
        self.copied = None;
        cx.net.fetch(|c| Msg::Room(c.room_leave()));
    }
}

/// Something the service can join: checked for good there.
fn is_invitation(text: &str) -> bool {
    text.starts_with("GF1.") || ListenLink::parse(text).is_some_and(|l| l.room.is_some())
}

fn faint(ui: &mut Ui, text: &str) {
    let text = RichText::new(text).font(theme::regular(theme::size::CAPTION)).color(palette::text_faint());
    ui.add(egui::Label::new(text).wrap());
}

/// Side of the reaction buttons.
const REACTION: f32 = 32.0;

/// The quick answers.
fn reactions_row(ui: &mut Ui, cx: &mut Cx<'_>) {
    ui.horizontal(|ui| {
        for reaction in Reaction::ALL {
            let label = match reaction {
                Reaction::Heart => tr("Send a heart"),
                Reaction::Star => tr("Send a star"),
                Reaction::Note => tr("Send a note"),
            };
            let (rect, response) = ui.allocate_exact_size(vec2(44.0, REACTION), egui::Sense::click());
            let p = palette::current();
            let fill = if response.hovered() { p.active } else { p.hover };
            ui.painter().rect_filled(rect, theme::radius_control(), fill);
            buttons::focus_ring(ui, &response, rect, theme::radius_control());
            reaction.paint(ui.painter(), rect.center(), 16.0);
            buttons::speak(&response, egui::Role::Button, label);
            if response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(label).clicked() {
                let request = RoomSayRequest { text: reaction.text().to_owned(), track: None };
                cx.net.fetch(move |c| Msg::Room(c.room_say(&request)));
            }
        }
    });
}

/// A message of the chat: words, and the song it proposes.
fn line(ui: &mut Ui, cx: &mut Cx<'_>, message: &RoomMessage, host: bool, waiting: bool) {
    let mut text = egui::text::LayoutJob::default();
    let mut add = |t: &str, font, color| text.append(t, 0.0, egui::TextFormat::simple(font, color));
    let name_color = if message.host { campfire::HOST } else { palette::accent() };
    add(&message.name, theme::strong(theme::size::LABEL), name_color);
    if let Some(reaction) = Reaction::read(&message.text) {
        ui.horizontal(|ui| {
            ui.label(text);
            let (rect, _) = ui.allocate_exact_size(vec2(20.0, 20.0), egui::Sense::hover());
            reaction.paint(ui.painter(), rect.center(), 16.0);
        });
        ui.add_space(space::S);
        return;
    }
    let mut add = |t: &str, font, color| text.append(t, 0.0, egui::TextFormat::simple(font, color));
    let words = if message.text.is_empty() { tr("proposes a song") } else { &message.text };
    let color = if message.text.is_empty() { palette::text_dim() } else { palette::text() };
    add(&format!("  {words}"), theme::regular(theme::size::LABEL), color);
    ui.add(egui::Label::new(text).wrap());
    if let Some(track) = &message.track {
        proposal(ui, cx, track, host, waiting);
    }
    ui.add_space(space::S);
}

/// A proposed song; the host plays it from there, or lets it wait its turn.
fn proposal(ui: &mut Ui, cx: &mut Cx<'_>, track: &Track, host: bool, waiting: bool) {
    let height = if host { 48.0 + theme::CONTROL_HEIGHT + 6.0 } else { 48.0 };
    let (all, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::hover());
    ui.painter().rect_filled(all, theme::radius_control(), palette::current().hover);
    let rect = all.with_max_y(all.top() + 48.0);
    let cover = Rect::from_min_size(rect.min + vec2(6.0, 6.0), vec2(36.0, 36.0));
    art::paint(ui, cx.art, cover, &track.thumbnails, 0, &track.title);
    let right = rect.right() - space::S;
    if host {
        let row = Rect::from_min_max(pos2(cover.left(), rect.bottom()), all.max - vec2(6.0, 6.0));
        let mut child =
            ui.new_child(egui::UiBuilder::new().max_rect(row).layout(egui::Layout::left_to_right(egui::Align::Center)));
        child.spacing_mut().item_spacing.x = 6.0;
        if buttons::pill_button(&mut child, None, tr("Play"), true).clicked() {
            play_now(cx, track);
        }
        let label = if waiting { tr("In the queue") } else { tr("Add to queue") };
        let add = child.add_enabled_ui(!waiting, |ui| buttons::pill_button(ui, None, label, false)).inner;
        if add.clicked() {
            cx.command(crate::views::enqueue_command(track, EnqueuePosition::Added));
        }
    }
    let x = cover.right() + 10.0;
    let y = rect.center().y;
    let (strong, small) = (theme::strong(theme::size::SECONDARY), theme::regular(theme::size::CAPTION));
    common::paint_elided(ui, pos2(x, y - 8.0), &track.title, strong, palette::text(), right - x);
    common::paint_elided(ui, pos2(x, y + 9.0), &track.artist_line(), small, palette::text_dim(), right - x);
}

/// Plays a song at once, the queue going on after it.
fn play_now(cx: &mut Cx<'_>, track: &Track) {
    let tracks = vec![track.clone()];
    if cx.player.current_track().is_none() {
        cx.command(Command::PlayTracks { tracks, start_index: 0, origin_title: None });
    } else {
        cx.command(Command::Enqueue { tracks, position: EnqueuePosition::Next });
        cx.command(Command::Next);
    }
}

/// Who leads the music, when it isn't the host.
fn lead_line(ui: &mut Ui, cx: &mut Cx<'_>, status: &RoomStatus) {
    let Some(name) = &status.lead else { return };
    ui.horizontal(|ui| {
        if status.leading {
            ui.label(RichText::new(tr("You lead the music: everyone hears what you play.")).color(campfire::HOST));
            return;
        }
        ui.label(RichText::new(trf("{name} leads the music.", &[("name", name)])).color(campfire::HOST));
        if status.role == Some(RoomRole::Host)
            && buttons::pill_button(ui, None, tr("Take the lead back"), false).clicked()
        {
            cx.net.fetch(|c| Msg::Room(c.room_lead(None)));
        }
    });
}

fn lead_back(ui: &mut Ui, cx: &mut Cx<'_>) {
    if ui.button(tr("Take the lead back")).clicked() {
        cx.net.fetch(|c| Msg::Room(c.room_lead(None)));
        ui.close();
    }
}

/// For the host, a right click on a guest's photo.
fn guest_menu(ui: &mut Ui, cx: &mut Cx<'_>, status: &RoomStatus, n: usize) {
    let Some(&id) = status.member_ids.get(n) else { return };
    if status.lead_at == Some(n) {
        lead_back(ui, cx);
    } else {
        let can = status.can_lead.get(n).copied().unwrap_or(false);
        let give = ui.add_enabled(can, egui::Button::new(tr("Give the lead")));
        if give.on_disabled_hover_text(tr("They need a newer Geng-fi.")).clicked() {
            cx.net.fetch(move |c| Msg::Room(c.room_lead(Some(id))));
            ui.close();
        }
    }
    ui.separator();
    // Asked again: it can't be undone while the room is open.
    ui.menu_button(tr("Remove from the room"), |ui| {
        if ui.button(tr("Yes, they can't come back")).clicked() {
            cx.net.fetch(move |c| Msg::Room(c.room_remove(id)));
            ui.close();
        }
    });
}

/// The service's (English) reasons, in the interface's language.
pub fn explain(e: &str) -> String {
    let known = [
        ("the host closed the room", tr("The host closed the room.")),
        ("the host removed you from the room", tr("The host removed you from the room.")),
        ("this guest left the room", tr("This guest left the room.")),
        ("this guest needs a newer Geng-fi", tr("They need a newer Geng-fi.")),
        ("lost the connection to the host", tr("Lost the connection to the host.")),
        ("wrong room code", tr("This invitation no longer works: the room was closed.")),
        ("not in a room", tr("The room is closed.")),
        ("only songs from YouTube can be proposed", tr("Only songs from YouTube can be proposed.")),
        ("too old for the chat", tr("The host needs a newer Geng-fi for the chat.")),
        ("the room is full", tr("The room is full.")),
        ("this room code isn't valid", tr("This isn't an invitation link or a room code.")),
        ("this is your own room", tr("This is your own room.")),
        (
            "can't reach the room's host",
            tr("Can't reach the host: the room may be closed, or their router keeps friends out."),
        ),
        ("the room's host didn't answer", tr("The host didn't answer. Try again.")),
    ];
    known.iter().find(|(k, _)| e.contains(k)).map_or_else(|| e.to_owned(), |(_, t)| (*t).to_owned())
}

/// For a guest: whether what plays here is what the host hears.
fn own_sync(status: &RoomStatus) -> Option<String> {
    let name = [("name", status.managed_by()?)];
    match status.sync.step {
        RoomStep::InStep => Some(trf("In sync with {name}", &name)),
        RoomStep::CatchingUp => Some(trf("Catching up with {name}…", &name)),
        RoomStep::Unplayable => Some(tr("This song doesn't play on this device. The next one will follow.").to_owned()),
        RoomStep::Paused | RoomStep::Unknown => None,
    }
}

/// For the host: whether everybody hears the same thing, or who doesn't.
fn guests_sync(status: &RoomStatus) -> Option<String> {
    let who = |step| {
        let names = status.members.iter().zip(&status.syncs).filter(|(_, s)| s.step == step);
        names.map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", ")
    };
    for (step, text) in [
        (RoomStep::Unplayable, n_!("The song doesn't play for: {names}")),
        (RoomStep::CatchingUp, n_!("Catching up: {names}")),
        (RoomStep::Paused, n_!("Paused on their side: {names}")),
    ] {
        let names = who(step);
        if !names.is_empty() {
            return Some(trf(text, &[("names", &names)]));
        }
    }
    let all = !status.members.is_empty()
        && status.syncs.len() == status.members.len()
        && status.syncs.iter().all(|s| s.step == RoomStep::InStep);
    all.then(|| tr("Everyone hears the same thing.").to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_messages_show_as_a_bubble_and_in_the_menu() {
        let message =
            |id, name: &str, text: &str| RoomMessage { id, name: name.into(), text: text.into(), ..Default::default() };
        let room =
            |chat| RoomStatus { role: Some(RoomRole::Host), host_name: "Ben".into(), chat, ..Default::default() };
        let mut page = TogetherPage::default();
        assert!(!page.unread());
        // Said before we looked: no bubble.
        page.apply(Ok(room(vec![message(1, "Lea", "old")])));
        assert!(page.unread() && page.just_said("Lea", false).is_none());
        page.seen = 1;
        page.apply(Ok(room(vec![message(1, "Lea", "old"), message(2, "Lea", "♥")])));
        assert!(page.unread());
        assert!(matches!(page.just_said("Lea", false), Some(Says::Reaction(Reaction::Heart))));
        assert!(page.just_said("Lea", true).is_none() && page.just_said("Nox", false).is_none());
        // Out of the room, nothing is left to read.
        page.apply(Ok(RoomStatus::default()));
        assert!(!page.unread());
    }

    #[test]
    fn links_and_codes_are_invitations() {
        let link = format!("https://yupbash.github.io/geng-fi/listen/#r=a-b.{}", "0".repeat(32));
        assert!(is_invitation(&link) && is_invitation("GF1.abc"));
        assert!(!is_invitation("gengfi://listen?v=dQw4w9WgXcQ") && !is_invitation("hello"), "no room there");
    }

    #[test]
    fn reasons_are_translated() {
        assert_eq!(
            explain("can't reach the room's host (timed out)"),
            tr("Can't reach the host: the room may be closed, or their router keeps friends out.")
        );
        assert_eq!(explain("something else"), "something else");
    }
}
