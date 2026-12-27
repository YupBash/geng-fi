//! "Listen together": open a room on this PC or join a friend's, and follow
//! the host's music.

use crate::i18n::{tr, trf};
use crate::net::Msg;
use crate::theme::{self, Icon, palette, space};
use crate::views::Cx;
use crate::widgets::{buttons, common};
use egui::{RichText, Ui};
use gengfi_model::api::{RoomHostRequest, RoomRole, RoomStatus, TunnelState};
use gengfi_model::listen::ListenLink;
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_secs(1);

#[derive(Debug, Default)]
pub struct TogetherPage {
    status: RoomStatus,
    name: String,
    code: String,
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

    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, account: Option<&str>) {
        if self.polled.is_none_or(|t| t.elapsed() >= POLL) && !self.busy {
            self.polled = Some(Instant::now());
            cx.net.fetch(|c| Msg::Room(c.room()));
        }
        ui.ctx().request_repaint_after(POLL);
        if self.name.is_empty() {
            self.name = account.unwrap_or_default().to_owned();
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
        match self.status.role {
            None => self.lobby(ui, cx),
            Some(RoomRole::Host) => self.hosting(ui, cx),
            Some(RoomRole::Guest) => self.guesting(ui, cx),
        }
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
                self.open(cx, false);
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
                        .hint_text(tr("Paste the link or the room code"))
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

    fn hosting(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let status = self.status.clone();
        ui.scope(|ui| {
            ui.set_max_width(640.0);
            ui.label(
                RichText::new(tr("Your room is open"))
                    .font(theme::display(theme::size::SECTION))
                    .color(palette::text()),
            );
            ui.add_space(space::S);
            self.link_part(ui, &status);
            if status.public {
                ui.add_space(space::S);
                ui.add(
                    egui::Label::new(
                        RichText::new(tr(
                            "Open to anyone who sees your Discord profile. Closing the room also turns that off.",
                        ))
                        .color(palette::text()),
                    )
                    .wrap(),
                );
            }
            ui.add_space(10.0);
            self.direct_part(ui, cx, &status);
            ui.add_space(10.0);
            members(ui, &status.members);
            ui.add_space(12.0);
            if buttons::pill_button(ui, None, tr("Close the room"), false).clicked() {
                self.leave(cx);
            }
        });
    }

    fn open(&mut self, cx: &mut Cx<'_>, direct: bool) {
        self.busy = true;
        self.error = None;
        let request = RoomHostRequest { name: self.name.clone(), tunnel: !direct, direct, public: false };
        cx.net.fetch(move |c| Msg::Room(c.room_host(&request)));
    }

    /// The invitation link, or how far it is.
    fn link_part(&mut self, ui: &mut Ui, status: &RoomStatus) {
        let waiting = |ui: &mut Ui, text: &str| {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(14.0).color(palette::text_dim()));
                ui.label(RichText::new(text).color(palette::text_dim()));
            });
        };
        match status.tunnel {
            TunnelState::Off => {}
            TunnelState::Downloading => waiting(
                ui,
                &trf(
                    "Downloading Cloudflare's program… {percent} %",
                    &[("percent", &status.tunnel_progress.to_string())],
                ),
            ),
            TunnelState::Starting => waiting(ui, tr("Asking Cloudflare for a link…")),
            TunnelState::Ready => {
                let Some(link) = status.invite_link() else { return };
                ui.label(
                    RichText::new(tr("Send this link to your friends (Discord, messages…):"))
                        .color(palette::text_dim()),
                );
                self.copy_row(ui, &link, tr("Copy the link"), true);
            }
            TunnelState::Failed => {
                let e = status.tunnel_error.as_deref().unwrap_or_default();
                let text = trf("The link isn't ready: {e}. Geng-fi keeps trying.", &[("e", e)]);
                ui.add(egui::Label::new(RichText::new(text).color(palette::danger())).wrap());
            }
        }
    }

    /// The way in without Cloudflare, for friends only.
    fn direct_part(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, status: &RoomStatus) {
        let Some(code) = &status.code else {
            let open = ui.add_enabled_ui(!self.busy, |ui| {
                buttons::pill_button(ui, None, tr("Get a direct code (without Cloudflare)"), false)
            });
            if open.inner.clicked() {
                self.open(cx, true);
            }
            return;
        };
        faint(ui, tr("Direct code, without Cloudflare. It holds your IP address: only send it to friends."));
        self.copy_row(ui, code, tr("Copy the code"), false);
        for line in reach_lines(&status.reachability) {
            ui.add(egui::Label::new(RichText::new(line.0).color(line.1)).wrap());
        }
    }

    fn copy_row(&mut self, ui: &mut Ui, text: &str, label: &str, primary: bool) {
        ui.horizontal(|ui| {
            ui.label(RichText::new(crate::format::ellipsize(text, 48)).font(egui::FontId::monospace(13.0)));
            let label = if self.copied.as_deref() == Some(text) { tr("Copied") } else { label };
            if buttons::pill_button(ui, Some(Icon::Copy), label, primary).clicked() {
                ui.ctx().copy_text(text.to_owned());
                self.copied = Some(text.to_owned());
            }
        });
    }

    fn guesting(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let status = self.status.clone();
        ui.scope(|ui| {
            ui.set_max_width(640.0);
            let title = trf("Listening with {host}", &[("host", &status.host_name)]);
            ui.label(RichText::new(title).font(theme::display(theme::size::SECTION)).color(palette::text()));
            if status.connected {
                ui.label(RichText::new(tr("Your music follows the host's.")).color(palette::text_dim()));
            } else if status.reconnecting {
                ui.label(RichText::new(tr("Connection lost: trying again…")).color(palette::text_dim()));
            } else if let Some(e) = &status.error {
                ui.label(RichText::new(explain(e)).color(palette::danger()));
            }
            ui.add_space(space::S);
            members(ui, &status.members);
            ui.add_space(12.0);
            let label = if status.connected || status.reconnecting { tr("Leave the room") } else { tr("Close") };
            if buttons::pill_button(ui, None, label, false).clicked() {
                self.leave(cx);
            }
        });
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

fn members(ui: &mut Ui, names: &[String]) {
    let title = if names.is_empty() {
        tr("Nobody has joined yet.").to_owned()
    } else {
        trf("In the room ({n}):", &[("n", &names.len().to_string())])
    };
    ui.label(RichText::new(title).color(palette::text_dim()));
    for n in names {
        ui.label(RichText::new(n).font(theme::strong(theme::size::LABEL)).color(palette::text()));
    }
}

/// Sentences about how friends can reach this PC.
fn reach_lines(reach: &[String]) -> Vec<(String, egui::Color32)> {
    let mut out = Vec::new();
    if reach.iter().any(|r| r.starts_with("router:")) {
        out.push((tr("Your router opened the way: friends can join from anywhere.").to_owned(), palette::text_dim()));
    } else if reach.iter().any(|r| r.starts_with("ipv6:")) {
        out.push((
            tr("Your router didn't open a port, but friends with IPv6 (most French boxes) can still join, as can friends on your Wi-Fi.").to_owned(),
            palette::text_dim(),
        ));
    } else {
        out.push((
            tr("Your router didn't let Geng-fi open the way (UPnP off, or a shared address). Only friends on your Wi-Fi can join: ask a friend to open the room instead.").to_owned(),
            palette::danger(),
        ));
    }
    out
}

/// The service's (English) reasons, in the interface's language.
pub fn explain(e: &str) -> String {
    let known = [
        ("the host closed the room", tr("The host closed the room.")),
        ("lost the connection to the host", tr("Lost the connection to the host.")),
        ("wrong room code", tr("This invitation no longer works: the room was closed.")),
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
    fn reasons_are_translated_and_reach_is_explained() {
        assert_eq!(
            explain("can't reach the room's host (timed out)"),
            tr("Can't reach the host: the room may be closed, or their router keeps friends out.")
        );
        assert_eq!(explain("something else"), "something else");
        assert_eq!(reach_lines(&["router:203.0.113.4".into()]).len(), 1);
        assert_eq!(reach_lines(&["router-closed".into()])[0].1, palette::danger());
    }
}
