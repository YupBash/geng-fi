//! "Import a playlist" dialog: a Spotify link, a CSV export or a list of
//! songs becomes a YouTube Music playlist (or the queue).

use crate::i18n::{tr, trf};
use crate::import::{self, Phase, Source, Target};
use crate::nav::Route;
use crate::theme::{self, Icon, palette};
use crate::views::Cx;
use crate::widgets::buttons;
use egui::{Id, Modal, RichText, Ui};

#[derive(Default)]
pub struct ImportDialog {
    pub open: bool,
    text: String,
    target: Option<Target>,
    running: Option<import::Shared>,
    /// A playlist was created: the library list must be fetched again.
    pub created: bool,
}

impl std::fmt::Debug for ImportDialog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImportDialog").field("open", &self.open).finish_non_exhaustive()
    }
}

impl ImportDialog {
    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        if !self.open {
            return;
        }
        let mut close = false;
        let modal = Modal::new(Id::unique("import-dialog")).show(ui.ctx(), |ui| {
            ui.set_width(560.0);
            ui.label(RichText::new(tr("Import a playlist")).font(theme::display(theme::size::SECTION + 2.0)));
            ui.add_space(4.0);
            match self.running.clone() {
                None => close = self.form(ui, cx),
                Some(shared) => close = self.progress(ui, cx, &shared),
            }
        });
        if close || (modal.should_close() && self.running.as_ref().is_none_or(|s| finished(&s.lock().phase))) {
            self.open = false;
            self.running = None;
        }
    }

    fn form(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) -> bool {
        let mut close = false;
        ui.add(
            egui::Label::new(
                RichText::new(tr(
                    "Paste a Spotify link (playlist, album or song), a CSV export, or one song per line as \"Artist - Title\".",
                ))
                .color(palette::text_dim()),
            )
            .wrap(),
        );
        ui.add_space(8.0);
        egui::ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut self.text)
                    .hint_text(tr(
                        "https://open.spotify.com/playlist/…\nor\nDaft Punk - One More Time\nJustice - D.A.N.C.E",
                    ))
                    .char_limit(import::MAX_INPUT)
                    .desired_rows(7)
                    .desired_width(f32::INFINITY),
            );
        });
        ui.add_space(4.0);
        ui.label(
            RichText::new(tr(
                "Spotify's public page gives the first 100 songs. For longer playlists, export a CSV with exportify.app and paste it here.",
            ))
            .font(theme::regular(theme::size::CAPTION))
            .color(palette::text_faint()),
        );
        ui.add_space(10.0);
        let target = self.target.unwrap_or(Target::Playlist);
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("Put the songs in")).color(palette::text_dim()));
            if buttons::chip(ui, tr("A new playlist"), target == Target::Playlist).clicked() {
                self.target = Some(Target::Playlist);
            }
            if buttons::chip(ui, tr("The queue"), target == Target::Queue).clicked() {
                self.target = Some(Target::Queue);
            }
        });
        if target == Target::Playlist {
            ui.label(
                RichText::new(tr("Playlists are saved to your YouTube Music account: sign in first."))
                    .font(theme::regular(theme::size::CAPTION))
                    .color(palette::text_faint()),
            );
        }
        ui.add_space(12.0);
        let source = import::parse_source(&self.text);
        ui.horizontal(|ui| {
            let client = cx.net.client();
            ui.add_enabled_ui(source.is_some() && client.is_some(), |ui| {
                if buttons::pill_button(ui, Some(Icon::Add), tr("Import"), true).clicked()
                    && let (Some(source), Some(client)) = (source.clone(), client)
                {
                    self.running = Some(import::start(client, source, target, ui.ctx().clone()));
                }
            });
            if buttons::pill_button(ui, None, tr("Cancel"), false).clicked() {
                close = true;
            }
            match &source {
                Some(Source::Spotify(..)) => hint(ui, tr("Spotify link")),
                Some(Source::Lines(songs)) => {
                    hint(ui, &trf("{count} songs", &[("count", &songs.len().to_string())]));
                }
                None => {}
            }
        });
        close
    }

    fn progress(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, shared: &import::Shared) -> bool {
        let p = shared.lock();
        let mut close = false;
        if !p.name.is_empty() {
            ui.label(RichText::new(&p.name).font(theme::strong(15.0)).color(palette::text()));
        }
        ui.add_space(6.0);
        match &p.phase {
            Phase::Reading => {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().color(palette::text_dim()));
                    ui.label(tr("Reading the list…"));
                });
            }
            Phase::Matching | Phase::Saving => {
                let fraction = if p.total > 0 { p.done as f32 / p.total as f32 } else { 0.0 };
                ui.add(egui::ProgressBar::new(fraction).desired_width(f32::INFINITY).animate(true));
                ui.add_space(4.0);
                let text = if p.phase == Phase::Saving {
                    tr("Saving…").to_owned()
                } else {
                    trf(
                        "Looking for the songs on YouTube Music: {done} of {total}",
                        &[("done", &p.done.to_string()), ("total", &p.total.to_string())],
                    )
                };
                hint(ui, &text);
            }
            Phase::Done => {
                ui.label(
                    RichText::new(trf(
                        "{found} of {total} songs found.",
                        &[("found", &p.found.to_string()), ("total", &p.total.to_string())],
                    ))
                    .color(palette::text()),
                );
                if p.maybe_truncated {
                    hint(ui, tr("Spotify gave only the first 100 songs: for the rest, use a CSV export."));
                }
                if !p.missing.is_empty() {
                    ui.add_space(6.0);
                    ui.label(RichText::new(tr("Not found:")).color(palette::text_dim()));
                    egui::ScrollArea::vertical().max_height(140.0).show(ui, |ui| {
                        for song in &p.missing {
                            hint(ui, song);
                        }
                    });
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if let Some(id) = &p.playlist {
                        if buttons::pill_button(ui, Some(Icon::Playlist), tr("Open the playlist"), true).clicked() {
                            cx.navigate(Route::Playlist(id.clone()));
                            close = true;
                        }
                        self.created = true;
                    }
                    if buttons::pill_button(ui, None, tr("Close"), p.playlist.is_none()).clicked() {
                        close = true;
                    }
                });
            }
            Phase::Failed(e) => {
                ui.label(RichText::new(trf("Import failed: {error}", &[("error", e)])).color(palette::danger()));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if buttons::pill_button(ui, None, tr("Back"), true).clicked() {
                        self.running = None;
                    }
                    if buttons::pill_button(ui, None, tr("Close"), false).clicked() {
                        close = true;
                    }
                });
            }
        }
        let busy = !finished(&p.phase);
        drop(p);
        if busy {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        }
        close
    }
}

fn finished(phase: &Phase) -> bool {
    matches!(phase, Phase::Done | Phase::Failed(_))
}

fn hint(ui: &mut Ui, text: &str) {
    ui.add(
        egui::Label::new(RichText::new(text).font(theme::regular(theme::size::CAPTION)).color(palette::text_faint()))
            .wrap(),
    );
}
