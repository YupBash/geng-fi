//! "Listen together": open a room on this PC or join a friend's, and follow
//! the host's music.

use crate::i18n::{tr, trf};
use crate::net::Msg;
use crate::theme::{self, Icon, palette, space};
use crate::views::Cx;
use crate::widgets::campfire::{self, Person};
use crate::widgets::{art, buttons, common};
use egui::{Color32, Rect, RichText, Ui, pos2, vec2};
use gengfi_model::api::{RoomHostRequest, RoomMessage, RoomRole, RoomSayRequest, RoomStatus, TunnelState};
use gengfi_model::command::EnqueuePosition;
use gengfi_model::listen::ListenLink;
use gengfi_model::{Command, Track};
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(700);
const CHAT_WIDTH: f32 = 320.0;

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
}

impl TogetherPage {
    pub fn apply(&mut self, result: gengfi_model::Result<RoomStatus>) {
        self.busy = false;
        match result {
            Ok(s) => {
                if s.role.is_some() {
                    self.error = None;
                }
                self.status = s;
            }
            Err(e) => self.error = Some(explain(&e.message)),
        }
    }

    /// In a room whose chat takes proposals.
    pub fn can_propose(&self) -> bool {
        self.status.role.is_some() && self.status.connected && self.status.can_chat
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
        ui.add_space(space::S);

        let height = (ui.clip_rect().bottom() - ui.cursor().top() - 28.0).max(420.0);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::hover());
        // The chat lies on the picture, or under it when there is no room beside.
        let wide = rect.width() >= 760.0;
        let (scene, area, chat) = if wide {
            let chat = Rect::from_min_max(
                pos2(rect.left() + space::M, rect.top() + (height * 0.3).max(space::M)),
                pos2(rect.left() + space::M + CHAT_WIDTH, rect.bottom() - space::M),
            );
            (rect, rect.with_min_x(chat.right()), chat)
        } else {
            let split = rect.top() + height * 0.6;
            (rect.with_max_y(split), rect.with_max_y(split), rect.with_min_y(split + space::S))
        };
        let photo = |n: usize| status.photos.get(n).and_then(Option::as_deref);
        let guests: Vec<Person<'_>> =
            status.members.iter().enumerate().map(|(n, name)| Person { name, photo: photo(n) }).collect();
        let me = Person { name: &status.host_name, photo: status.host_photo.as_deref() };
        let moving = cx.visible && !crate::custom::still();
        let beat = if moving { cx.now_ms / campfire::FRAME_MS } else { 0 };
        if moving {
            ui.ctx().request_repaint_after(Duration::from_millis(campfire::FRAME_MS));
        }
        campfire::paint(ui, cx.art, scene, area, &me, &guests, beat);
        ui.scope_builder(egui::UiBuilder::new().max_rect(chat), |ui| self.chat(ui, cx, &status, host));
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
        } else if status.reconnecting {
            ui.label(RichText::new(tr("Connection lost: trying again…")).color(palette::text_dim()));
        } else if let Some(e) = &status.error {
            ui.label(RichText::new(explain(e)).color(palette::danger()));
        }
    }

    fn chat(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, status: &RoomStatus, host: bool) {
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(8, 7, 16, 235));
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect.shrink(space::M)), |ui| {
            let lines = ui.available_height() - theme::CONTROL_HEIGHT - space::S;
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
                        line(ui, cx, message, host);
                    }
                });
            ui.add_space(space::S);
            if status.can_chat && status.connected {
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

/// A message of the chat: words, and the song it proposes.
fn line(ui: &mut Ui, cx: &mut Cx<'_>, message: &RoomMessage, can_play: bool) {
    let mut text = egui::text::LayoutJob::default();
    let mut add = |t: &str, font, color| text.append(t, 0.0, egui::TextFormat::simple(font, color));
    let name_color = if message.host { campfire::HOST } else { palette::accent() };
    add(&message.name, theme::strong(theme::size::LABEL), name_color);
    let words = if message.text.is_empty() { tr("proposes a song") } else { &message.text };
    let color = if message.text.is_empty() { palette::text_dim() } else { palette::text() };
    add(&format!("  {words}"), theme::regular(theme::size::LABEL), color);
    ui.add(egui::Label::new(text).wrap());
    if let Some(track) = &message.track {
        proposal(ui, cx, track, can_play);
    }
    ui.add_space(space::S);
}

/// A proposed song; the host plays it from there.
fn proposal(ui: &mut Ui, cx: &mut Cx<'_>, track: &Track, can_play: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, theme::radius_control(), palette::current().hover);
    let cover = Rect::from_min_size(rect.min + vec2(6.0, 6.0), vec2(36.0, 36.0));
    art::paint(ui, cx.art, cover, &track.thumbnails, 0, &track.title);
    let mut right = rect.right() - space::S;
    if can_play {
        let label = tr("Play");
        let width = buttons::pill_width(ui, label);
        let at = Rect::from_center_size(pos2(right - width / 2.0, rect.center().y), vec2(width, theme::CONTROL_HEIGHT));
        right = at.left() - space::S;
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(at));
        if buttons::pill_button(&mut child, None, label, true).clicked() {
            play_now(cx, track);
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

/// The service's (English) reasons, in the interface's language.
pub fn explain(e: &str) -> String {
    let known = [
        ("the host closed the room", tr("The host closed the room.")),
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

#[cfg(test)]
mod tests {
    use super::*;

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
