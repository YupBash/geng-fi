//! "Listen together": open a room on this PC or join a friend's, and follow
//! the host's music.

use crate::i18n::{tr, trf};
use crate::net::Msg;
use crate::theme::{self, Icon, palette, space};
use crate::views::Cx;
use crate::widgets::{buttons, common};
use egui::{RichText, Ui};
use gengfi_model::api::{RoomRole, RoomStatus};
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
    copied: bool,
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
                "One of you opens a room, the others join with its code and hear the same music at the same moment. Each Geng-fi plays the songs on its own: only the song and its position are shared.",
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
                self.busy = true;
                self.error = None;
                let name = self.name.clone();
                cx.net.fetch(move |c| Msg::Room(c.room_host(&name)));
            }
            ui.add_space(space::XXL);
            ui.label(theme::title(tr("Join a friend"), theme::size::SECTION));
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.code)
                        .hint_text(tr("Paste the room code (GF1.…)"))
                        .desired_width(360.0),
                );
                let ok = !self.busy && self.code.trim().starts_with("GF1.");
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
            ui.label(
                RichText::new(tr("Send this code to your friends (Discord, messages…):")).color(palette::text_dim()),
            );
            if let Some(code) = &status.code {
                ui.horizontal(|ui| {
                    let shown = crate::format::ellipsize(code, 48);
                    ui.label(RichText::new(shown).font(egui::FontId::monospace(13.0)));
                    let label = if self.copied { tr("Copied") } else { tr("Copy the code") };
                    if buttons::pill_button(ui, Some(Icon::Copy), label, true).clicked() {
                        ui.ctx().copy_text(code.clone());
                        self.copied = true;
                    }
                });
            }
            ui.add_space(8.0);
            for line in reach_lines(&status.reachability) {
                ui.add(egui::Label::new(RichText::new(line.0).color(line.1)).wrap());
            }
            ui.add_space(space::S);
            members(ui, &status.members);
            ui.add_space(12.0);
            if buttons::pill_button(ui, None, tr("Close the room"), false).clicked() {
                self.leave(cx);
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
            } else if let Some(e) = &status.error {
                ui.label(RichText::new(explain(e)).color(palette::danger()));
            }
            ui.add_space(space::S);
            members(ui, &status.members);
            ui.add_space(12.0);
            let label = if status.connected { tr("Leave the room") } else { tr("Close") };
            if buttons::pill_button(ui, None, label, false).clicked() {
                self.leave(cx);
            }
        });
    }

    fn leave(&mut self, cx: &mut Cx<'_>) {
        self.busy = true;
        self.copied = false;
        cx.net.fetch(|c| Msg::Room(c.room_leave()));
    }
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
fn explain(e: &str) -> String {
    let known = [
        ("the host closed the room", tr("The host closed the room.")),
        ("lost the connection to the host", tr("Lost the connection to the host.")),
        ("wrong room code", tr("This code is wrong or the room was closed.")),
        ("the room is full", tr("The room is full.")),
        ("this room code isn't valid", tr("This isn't a room code. It starts with GF1.")),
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
