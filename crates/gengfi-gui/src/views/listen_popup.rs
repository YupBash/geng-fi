//! The question a "Listen on Geng-fi" link opens: this song on your own, or
//! along with the person who shared it. Nothing plays and no room is joined
//! before a click; only the song's title and cover are looked up, on YouTube.

use crate::i18n::{tr, trf};
use crate::messages;
use crate::net::Msg;
use crate::state::Loadable;
use crate::theme::{self, Icon, palette};
use crate::views::{Cx, together};
use crate::widgets::{buttons, common};
use egui::RichText;
use gengfi_client::Client;
use gengfi_model::api::{RoomRole, RoomStatus};
use gengfi_model::listen::{ListenLink, MAX_NAME, clean_text};
use gengfi_model::{Command, Result, Track, VideoId};

const COVER: f32 = 96.0;

/// What the popup's requests answer.
#[derive(Debug)]
pub enum Answer {
    Song(VideoId, Result<Box<Track>>),
    Playing(Result<()>),
    Joined(Result<Box<RoomStatus>>),
}

/// What the app does after an answer.
#[derive(Debug, PartialEq)]
pub enum Next {
    Stay,
    Close,
    /// In the room: show it.
    ShowRoom(Box<RoomStatus>),
}

#[derive(Debug)]
pub struct ListenPopup {
    link: ListenLink,
    song: Loadable<Track>,
    /// The name the host will see.
    name: String,
    busy: bool,
    error: Option<String>,
}

impl ListenPopup {
    pub fn new(link: ListenLink, account: Option<&str>) -> Self {
        let name = account.unwrap_or_default().to_owned();
        Self { link, song: Loadable::Idle, name, busy: false, error: None }
    }

    pub fn apply(&mut self, answer: Answer) -> Next {
        match answer {
            Answer::Song(id, result) => {
                if self.link.video_id.as_ref() == Some(&id) {
                    self.song = Loadable::from_result(result.map(|t| *t));
                }
                Next::Stay
            }
            Answer::Playing(Ok(())) => Next::Close,
            Answer::Joined(Ok(status)) => Next::ShowRoom(status),
            // The other choice is still there.
            Answer::Playing(Err(e)) => self.failed(messages::error(&e)),
            Answer::Joined(Err(e)) => self.failed(together::explain(&e.message)),
        }
    }

    fn failed(&mut self, why: String) -> Next {
        self.busy = false;
        self.error = Some(why);
        Next::Stay
    }

    /// Draws the popup; returns `false` once it is closed.
    pub fn show(&mut self, ctx: &egui::Context, cx: &mut Cx<'_>) -> bool {
        if matches!(self.song, Loadable::Idle)
            && let Some(id) = self.link.video_id.clone()
        {
            self.song = Loadable::Loading;
            cx.net.fetch(move |c| {
                let result = c.track(&id).map(Box::new);
                Msg::Listen(Answer::Song(id, result))
            });
        }
        let mut open = true;
        let modal = common::dialog(ctx, "listen-popup").show(ctx, |ui| {
            ui.set_width(460.0);
            ui.label(theme::title(tr("Listen on Geng-fi"), theme::size::SECTION + 2.0));
            ui.add_space(12.0);
            if self.link.video_id.is_some() {
                self.song_row(ui, cx);
                ui.add_space(12.0);
            }
            if self.link.room.is_some() {
                let text = match &self.link.host_name {
                    Some(host) => trf("{host} is sharing their music: your Geng-fi can follow it.", &[("host", host)]),
                    None => tr("Someone is sharing their music: your Geng-fi can follow it.").to_owned(),
                };
                ui.add(egui::Label::new(RichText::new(text).color(palette::text_dim())).wrap());
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr("Your name")).color(palette::text_dim()));
                    ui.add(egui::TextEdit::singleline(&mut self.name).char_limit(MAX_NAME).desired_width(200.0));
                });
                ui.add_space(12.0);
            }
            if let Some(e) = &self.error {
                ui.add(egui::Label::new(RichText::new(e).color(palette::danger())).wrap());
                ui.add_space(8.0);
            }
            open = self.choices(ui, cx);
        });
        open && !modal.should_close()
    }

    fn song_row(&self, ui: &mut egui::Ui, cx: &mut Cx<'_>) {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(COVER), egui::Sense::hover());
            let cover = self.song.ready().and_then(|t| cx.art.texture(&t.thumbnails, COVER));
            match cover {
                Some(texture) => {
                    egui::Image::new((texture, rect.size())).corner_radius(8).paint_at(ui, rect);
                }
                None => {
                    ui.painter().rect_filled(rect, 8, palette::raised());
                    common::paint_icon(ui, rect.center(), Icon::Music, 28.0, palette::text_faint());
                }
            }
            ui.add_space(6.0);
            ui.vertical(|ui| match &self.song {
                Loadable::Ready(t) => {
                    ui.add(egui::Label::new(theme::title(clean_text(&t.title, 120), theme::size::SECTION)).wrap());
                    ui.add(
                        egui::Label::new(RichText::new(clean_text(&t.artist_line(), 120)).color(palette::text_dim()))
                            .wrap(),
                    );
                }
                Loadable::Failed(e) => {
                    let text = trf("Couldn't find this song: {e}", &[("e", &messages::error(e))]);
                    ui.add(egui::Label::new(RichText::new(text).color(palette::danger())).wrap());
                }
                Loadable::Idle | Loadable::Loading => {
                    ui.add(egui::Spinner::new().size(16.0).color(palette::text_dim()));
                }
            });
        });
    }

    /// The buttons; `false` to close.
    fn choices(&mut self, ui: &mut egui::Ui, cx: &mut Cx<'_>) -> bool {
        let mut open = true;
        ui.horizontal_wrapped(|ui| {
            if let Some(room) = &self.link.room {
                let label = match &self.link.host_name {
                    Some(host) => trf("Listen along with {host}", &[("host", host)]),
                    None => tr("Listen along").to_owned(),
                };
                let button =
                    ui.add_enabled_ui(!self.busy, |ui| buttons::pill_button(ui, Some(Icon::Radio), &label, true));
                if button.inner.clicked() {
                    self.busy = true;
                    self.error = None;
                    let link = ListenLink::default().with_room(room.clone(), "").app_url();
                    let name = self.name.clone();
                    cx.net.fetch(move |c| Msg::Listen(Answer::Joined(c.room_join(&link, &name).map(Box::new))));
                }
            }
            if self.link.video_id.is_some() {
                let ready = !self.busy && self.song.ready().is_some();
                let primary = self.link.room.is_none();
                let button = ui.add_enabled_ui(ready, |ui| {
                    buttons::pill_button(ui, Some(Icon::Play), tr("Just this song"), primary)
                });
                if button.inner.clicked()
                    && let Some(song) = self.song.ready().cloned()
                {
                    self.busy = true;
                    self.error = None;
                    let start_ms = u64::from(self.link.start_secs) * 1000;
                    cx.net.fetch(move |c| Msg::Listen(Answer::Playing(play_alone(c, song, start_ms))));
                }
            }
            if buttons::pill_button(ui, None, tr("Cancel"), false).clicked() {
                open = false;
            }
            if self.busy {
                ui.add(egui::Spinner::new().size(14.0).color(palette::text_dim()));
            }
        });
        open
    }
}

/// Plays `song` here, leaving the friend's room we may be in (it would bring
/// the friend's song back). A room of ours stays open.
fn play_alone(c: &Client, song: Track, start_ms: u64) -> Result<()> {
    if c.room()?.role == Some(RoomRole::Guest) {
        c.room_leave()?;
    }
    c.command(&Command::PlayTracks { tracks: vec![song], start_index: 0, origin_title: None })?;
    if start_ms > 0 {
        c.command(&Command::Seek { position_ms: start_ms })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_model::GengfiError;

    #[test]
    fn a_failure_keeps_the_popup_and_the_other_choice() {
        let link = ListenLink::parse(&format!("gengfi://listen?v=dQw4w9WgXcQ&r=a-b.{}&n=Ben", "0".repeat(32))).unwrap();
        let mut p = ListenPopup::new(link, Some("Alex"));
        let track = |id: &str| Track { video_id: VideoId::new(id), ..Default::default() };
        assert_eq!(p.apply(Answer::Song(VideoId::new("other"), Ok(Box::new(track("other"))))), Next::Stay);
        assert!(p.song.ready().is_none(), "the answer to an older link");
        assert_eq!(p.apply(Answer::Song(VideoId::new("dQw4w9WgXcQ"), Ok(Box::new(track("dQw4w9WgXcQ"))))), Next::Stay);
        assert!(p.song.ready().is_some());
        p.busy = true;
        assert_eq!(p.apply(Answer::Joined(Err(GengfiError::invalid("wrong room code")))), Next::Stay);
        assert!(!p.busy && p.error.is_some());
        assert_eq!(p.apply(Answer::Playing(Ok(()))), Next::Close);
        let status = RoomStatus::default();
        assert_eq!(p.apply(Answer::Joined(Ok(Box::new(status.clone())))), Next::ShowRoom(Box::new(status)));
    }
}
