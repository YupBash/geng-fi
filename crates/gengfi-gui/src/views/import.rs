//! "Import a playlist": a form (a Spotify link, a CSV export or a list of
//! songs), then the import runs in the background. Its progress floats in
//! the top-right corner of the window and can be reduced to a small pill;
//! the rest of the app stays usable meanwhile. At the end, a summary lists
//! the songs that weren't imported.

use crate::i18n::{tr, trf};
use crate::import::{self, Job, Phase, Progress, Reason, Source, Target};
use crate::nav::Route;
use crate::shortcuts::keys;
use crate::theme::{self, Icon, palette};
use crate::views::{Cx, Intent};
use crate::widgets::{buttons, common};
use egui::{
    Align, Align2, Area, CornerRadius, Frame, Id, Layout, Margin, Order, Rect, RichText, Sense, Stroke, Ui, vec2,
};
use gengfi_model::PlaylistId;

/// Width of the progress panel's content.
const PANEL_WIDTH: f32 = 360.0;
/// Where the panel and the pill sit, from the window's top-right corner.
const CORNER_OFFSET: egui::Vec2 = vec2(-16.0, 12.0);
/// Height of a row of the "not imported" list.
const ROW_HEIGHT: f32 = 22.0;

#[derive(Default)]
pub struct ImportDialog {
    /// The form is shown.
    form: bool,
    text: String,
    target: Option<Target>,
    job: Option<Job>,
    /// The progress panel is reduced to a pill in the top-right corner.
    minimized: bool,
    /// The playlist of the current job was reported by [`Self::take_created`].
    created_reported: bool,
}

impl std::fmt::Debug for ImportDialog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImportDialog")
            .field("form", &self.form)
            .field("running", &self.job.as_ref().is_some_and(|j| !j.finished()))
            .finish_non_exhaustive()
    }
}

/// What the user asked from the progress panel.
enum Action {
    Minimize,
    Cancel,
    Close,
    /// Back to the form (after a failure).
    Back,
    /// An empty form.
    NewImport,
    OpenPlaylist(PlaylistId),
    Copy(String),
}

impl ImportDialog {
    /// Opens the form, or brings back the panel of the import in progress.
    pub fn open(&mut self) {
        match &self.job {
            Some(job) if !job.finished() => self.minimized = false,
            _ => {
                self.job = None;
                self.form = true;
            }
        }
    }

    /// `true` once when a finished import created a playlist (the library list is stale).
    pub fn take_created(&mut self) -> bool {
        if self.created_reported {
            return false;
        }
        let created = self.job.as_ref().is_some_and(|job| {
            let p = job.progress.lock();
            p.phase.finished() && p.playlist.is_some()
        });
        self.created_reported = created;
        created
    }

    /// Draws the form, the progress panel or its pill.
    pub fn show(&mut self, ctx: &egui::Context, cx: &mut Cx<'_>) {
        if self.form {
            self.form(ctx, cx);
        }
        let Some(job) = self.job.clone() else { return };
        if self.minimized {
            if pill(ctx, &job.progress.lock()) {
                self.minimized = false;
            }
            return;
        }
        let mut action = None;
        Area::new(Id::unique("import-panel")).order(Order::Foreground).anchor(Align2::RIGHT_TOP, CORNER_OFFSET).show(
            ctx,
            |ui| {
                floating_frame(ui, CornerRadius::same(theme::RADIUS_DIALOG), Margin::same(18)).show(ui, |ui| {
                    ui.set_width(PANEL_WIDTH);
                    action = panel(ui, &job.progress.lock(), job.cancelling());
                });
            },
        );
        match action {
            Some(Action::Minimize) => self.minimized = true,
            Some(Action::Cancel) => job.cancel(),
            Some(Action::Close) => self.job = None,
            Some(Action::Back) => {
                self.job = None;
                self.form = true;
            }
            Some(Action::NewImport) => {
                self.job = None;
                self.text.clear();
                self.form = true;
            }
            Some(Action::OpenPlaylist(id)) => {
                cx.navigate(Route::Playlist(id));
                self.job = None;
            }
            Some(Action::Copy(text)) => cx.emit(Intent::Copy(text)),
            None => {}
        }
    }

    fn form(&mut self, ctx: &egui::Context, cx: &mut Cx<'_>) {
        let mut close = false;
        let modal = common::dialog(ctx, "import-form").show(ctx, |ui| {
            ui.set_width(560.0);
            ui.label(theme::title(tr("Import a playlist"), theme::size::SECTION + 2.0));
            ui.add_space(4.0);
            close = self.form_body(ui, cx);
        });
        if close || modal.should_close() {
            self.form = false;
        }
    }

    fn form_body(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) -> bool {
        let mut close = false;
        ui.add(
            egui::Label::new(
                RichText::new(tr(
                    "Paste a Spotify, Deezer or Apple Music link (playlist, album or song), songs copied from Spotify, a CSV export, or one song per line as \"Artist - Title\".",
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
        hint(
            ui,
            &keys(tr(
                "A Spotify link gives the first 100 songs. For a longer playlist, open it in Spotify, select all the songs (Ctrl+A), copy them (Ctrl+C) and paste them here.",
            )),
        );
        ui.add_space(10.0);
        let target = self.target.unwrap_or_default();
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
            hint(ui, tr("Playlists are saved to your YouTube Music account: sign in first."));
        }
        ui.add_space(12.0);
        let source = import::parse_source(&self.text);
        ui.horizontal(|ui| {
            let client = cx.net.client();
            ui.add_enabled_ui(source.is_some() && client.is_some(), |ui| {
                if buttons::pill_button(ui, Some(Icon::Add), tr("Import"), true).clicked()
                    && let (Some(source), Some(client)) = (source.clone(), client)
                {
                    self.job = Some(import::start(client, source, target, ui.ctx().clone()));
                    self.minimized = false;
                    self.created_reported = false;
                    close = true;
                }
            });
            if buttons::pill_button(ui, None, tr("Cancel"), false).clicked() {
                close = true;
            }
            match &source {
                Some(Source::Spotify(..)) => hint(ui, tr("Spotify link")),
                Some(Source::Deezer(..) | Source::DeezerShare(_)) => hint(ui, tr("Deezer link")),
                Some(Source::AppleMusic(_)) => hint(ui, tr("Apple Music link")),
                Some(Source::SpotifyTracks(links)) => {
                    hint(ui, &trf("{count} Spotify songs", &[("count", &links.len().to_string())]));
                }
                Some(Source::Lines(songs)) => {
                    hint(ui, &trf("{count} songs", &[("count", &songs.len().to_string())]));
                }
                None => {}
            }
        });
        ui.add_space(2.0);
        hint(ui, tr("The import runs in the background: you can keep using Geng-fi."));
        close
    }
}

/// Raised surface with a hairline and a shadow, for what floats over the pages.
fn floating_frame(ui: &Ui, radius: CornerRadius, margin: Margin) -> Frame {
    Frame::new()
        .fill(palette::raised())
        .stroke(Stroke::new(1.0, palette::hairline_strong()))
        .corner_radius(radius)
        .inner_margin(margin)
        .shadow(ui.style().visuals.popup_shadow)
}

/// The step and its completion (`None` = unknown) of an import in progress.
fn step(p: &Progress, cancelling: bool) -> (String, Option<f32>) {
    let (done, total) = match p.phase {
        Phase::Reading => (p.read, p.total),
        Phase::Matching => (p.searched, p.total),
        _ => (p.added, p.to_add),
    };
    let (d, t) = (done.to_string(), total.to_string());
    let values = [("done", d.as_str()), ("total", t.as_str())];
    let text = match p.phase {
        _ if cancelling => tr("Stopping…").to_owned(),
        Phase::Reading if total > 0 => trf("Reading the songs from Spotify: {done} / {total}", &values),
        Phase::Reading => tr("Reading the playlist…").to_owned(),
        Phase::Matching => trf("Searching YouTube Music: song {done} / {total}", &values),
        Phase::Saving if p.target == Target::Queue => tr("Adding to the queue…").to_owned(),
        Phase::Saving => trf("Adding to the playlist: {done} / {total}", &values),
        _ => String::new(),
    };
    let fraction = match p.phase {
        Phase::Reading | Phase::Matching | Phase::Saving if total > 0 => Some(done as f32 / total as f32),
        Phase::Reading | Phase::Matching | Phase::Saving => None,
        _ => Some(1.0),
    };
    (text, fraction)
}

/// "Found: 35", "Not found: 2"… for what happened so far.
fn counts(p: &Progress) -> Vec<String> {
    let finished = p.phase.finished();
    let (not_found, duplicates) = (p.count(&Reason::NotFound), p.count(&Reason::Duplicate));
    let (errors, skipped, unread) = (p.count(&Reason::Error(String::new())), p.count(&Reason::Skipped), p.unread());
    let c = |n: usize| n.to_string();
    [
        (trf("Found: {count}", &[("count", &c(p.found))]), p.found, !finished),
        (trf("Not found: {count}", &[("count", &c(not_found))]), not_found, true),
        (trf("Duplicates: {count}", &[("count", &c(duplicates))]), duplicates, true),
        (trf("Errors: {count}", &[("count", &c(errors))]), errors, true),
        (trf("Not processed: {count}", &[("count", &c(skipped))]), skipped, finished),
        (trf("Not read from Spotify: {count}", &[("count", &c(unread))]), unread, finished),
    ]
    .into_iter()
    .filter(|(_, count, shown)| *shown && *count > 0)
    .map(|(text, _, _)| text)
    .collect()
}

/// The counts, each kept on one line.
fn counts_row(ui: &mut Ui, items: &[String]) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(14.0, 2.0);
        for item in items {
            let text = RichText::new(item).font(theme::regular(theme::size::SECONDARY)).color(palette::text_dim());
            ui.add(egui::Label::new(text).extend());
        }
    });
}

/// The panel's content; returns what the user clicked.
fn panel(ui: &mut Ui, p: &Progress, cancelling: bool) -> Option<Action> {
    let mut action = None;
    let finished = p.phase.finished();
    let title = match &p.phase {
        Phase::Done => tr("Import finished"),
        Phase::Cancelled => tr("Import cancelled"),
        Phase::Failed(_) => tr("Import failed"),
        _ => tr("Importing a playlist"),
    };
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).font(theme::strong(15.0)).color(palette::text()));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if finished && buttons::icon_button(ui, Icon::Close, 11.0, tr("Close")).clicked() {
                action = Some(Action::Close);
            }
            if buttons::icon_button(ui, Icon::Up, 11.0, tr("Minimize")).clicked() {
                action = Some(Action::Minimize);
            }
        });
    });
    if !p.name.is_empty() {
        let name =
            common::elided(ui, &p.name, theme::regular(theme::size::SECONDARY), palette::text_dim(), PANEL_WIDTH);
        ui.label(name);
    }
    ui.add_space(10.0);

    if !finished {
        let (text, fraction) = step(p, cancelling);
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(13.0).color(palette::text_dim()));
            ui.label(RichText::new(text).font(theme::regular(theme::size::SECONDARY)).color(palette::text()));
        });
        ui.add_space(6.0);
        progress_line(ui, fraction, 4.0);
        let counts = counts(p);
        if !counts.is_empty() {
            ui.add_space(6.0);
            counts_row(ui, &counts);
        }
    } else {
        let total = p.total + p.unread();
        let headline = match &p.phase {
            // The title already says the import failed.
            Phase::Failed(e) => sentence(e),
            Phase::Cancelled if p.added == 0 => tr("Nothing was saved.").to_owned(),
            Phase::Cancelled => trf("{count} songs were saved before stopping.", &[("count", &p.added.to_string())]),
            _ => trf(
                "{added} of {total} songs imported.",
                &[("added", &p.added.to_string()), ("total", &total.to_string())],
            ),
        };
        let color = if matches!(p.phase, Phase::Failed(_)) { palette::danger() } else { palette::text() };
        ui.add(egui::Label::new(RichText::new(headline).color(color)).wrap());
        let counts = counts(p);
        if !counts.is_empty() {
            ui.add_space(4.0);
            counts_row(ui, &counts);
        }
    }

    if p.unread() > 0 || p.maybe_truncated {
        ui.add_space(8.0);
        let text = if p.unread() > 0 {
            trf(
                "Spotify's link gives only {read} of the {total} songs. To import them all, open the playlist in Spotify, select all the songs (Ctrl+A), copy them (Ctrl+C) and paste them in a new import.",
                &[("read", &p.total.to_string()), ("total", &(p.total + p.unread()).to_string())],
            )
        } else {
            tr("Spotify's link gives only the first 100 songs. To import them all, open the playlist in Spotify, select all the songs (Ctrl+A), copy them (Ctrl+C) and paste them in a new import.").to_owned()
        };
        ui.horizontal_top(|ui| {
            ui.label(RichText::new(Icon::Warning.glyph()).font(theme::icon_font(12.0)).color(palette::text_dim()));
            hint(ui, &keys(&text));
        });
    }

    if finished && !p.missed.is_empty() {
        ui.add_space(10.0);
        ui.label(
            RichText::new(tr("Not imported:")).font(theme::regular(theme::size::SECONDARY)).color(palette::text_dim()),
        );
        ui.add_space(2.0);
        missed_list(ui, p);
    }

    ui.add_space(14.0);
    ui.horizontal_wrapped(|ui| {
        if !finished {
            if buttons::pill_button(ui, None, tr("Minimize"), false).clicked() {
                action = Some(Action::Minimize);
            }
            ui.add_enabled_ui(!cancelling, |ui| {
                if buttons::pill_button(ui, None, tr("Cancel the import"), false).clicked() {
                    action = Some(Action::Cancel);
                }
            });
            return;
        }
        if let Some(id) = &p.playlist
            && buttons::pill_button(ui, Some(Icon::Playlist), tr("Open the playlist"), true).clicked()
        {
            action = Some(Action::OpenPlaylist(id.clone()));
        }
        if !p.missed.is_empty() && buttons::pill_button(ui, Some(Icon::Copy), tr("Copy the list"), false).clicked() {
            action = Some(Action::Copy(p.missed_text()));
        }
        if matches!(p.phase, Phase::Failed(_)) && buttons::pill_button(ui, None, tr("Back"), false).clicked() {
            action = Some(Action::Back);
        }
        if p.phase == Phase::Done
            && (p.unread() > 0 || p.maybe_truncated)
            && buttons::pill_button(ui, None, tr("New import"), false).clicked()
        {
            action = Some(Action::NewImport);
        }
        if p.playlist.is_none() && buttons::pill_button(ui, None, tr("Close"), false).clicked() {
            action = Some(Action::Close);
        }
    });
    action
}

/// The songs not imported, with the reason in a narrow left column.
fn missed_list(ui: &mut Ui, p: &Progress) {
    let reason_width = 92.0;
    egui::ScrollArea::vertical().max_height(ROW_HEIGHT * 7.5).auto_shrink([false, true]).show_rows(
        ui,
        ROW_HEIGHT,
        p.missed.len(),
        |ui, rows| {
            for m in &p.missed[rows] {
                let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::hover());
                let (reason, detail) = match &m.reason {
                    Reason::NotFound => (tr("not found"), None),
                    Reason::Duplicate => (tr("duplicate"), Some(tr("Same YouTube Music song as an earlier one"))),
                    Reason::Error(e) => (tr("error"), Some(e.as_str())),
                    Reason::Skipped => (tr("not processed"), None),
                };
                let font = theme::regular(theme::size::SECONDARY);
                let y = rect.center().y;
                common::paint_elided(
                    ui,
                    egui::pos2(rect.left(), y),
                    reason,
                    theme::regular(theme::size::CAPTION),
                    palette::text_faint(),
                    reason_width - 8.0,
                );
                let song_x = rect.left() + reason_width;
                common::paint_elided(ui, egui::pos2(song_x, y), &m.song, font, palette::text(), rect.right() - song_x);
                let tip = detail.map_or_else(|| m.song.clone(), |d| format!("{}\n{d}", m.song));
                response.on_hover_text(tip);
            }
        },
    );
}

/// A thin rounded progress line; `None` shows a sliding segment.
fn progress_line(ui: &mut Ui, fraction: Option<f32>, height: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    paint_progress(ui, rect, fraction);
}

fn paint_progress(ui: &Ui, rect: Rect, fraction: Option<f32>) {
    let radius = CornerRadius::same((rect.height() / 2.0) as u8);
    ui.painter().rect_filled(rect, radius, palette::hairline_strong());
    let (from, to) = match fraction {
        Some(f) => (0.0, f.clamp(0.0, 1.0)),
        None => {
            let t = (ui.input(|i| i.time) * 0.6).fract() as f32;
            ui.ctx().request_repaint();
            ((t * 1.3 - 0.3).max(0.0), (t * 1.3).min(1.0))
        }
    };
    if to > from {
        let x = |f: f32| rect.left() + rect.width() * f;
        let bar = Rect::from_x_y_ranges(x(from)..=x(to).max(x(from) + rect.height()), rect.y_range());
        ui.painter().rect_filled(bar, radius, palette::accent());
    }
}

/// The reduced panel: a pill in the top-right corner. Returns `true` when clicked.
fn pill(ctx: &egui::Context, p: &Progress) -> bool {
    let n = |v: usize| v.to_string();
    let text = match &p.phase {
        Phase::Reading if p.total > 0 => {
            trf("Import: reading {done} / {total}", &[("done", &n(p.read)), ("total", &n(p.total))])
        }
        Phase::Reading => tr("Import: reading…").to_owned(),
        Phase::Matching => trf("Import: {done} / {total}", &[("done", &n(p.searched)), ("total", &n(p.total))]),
        Phase::Saving => trf("Import: adding {done} / {total}", &[("done", &n(p.added)), ("total", &n(p.to_add))]),
        Phase::Done => {
            trf("Import finished: {added} / {total}", &[("added", &n(p.added)), ("total", &n(p.total + p.unread()))])
        }
        Phase::Cancelled => tr("Import cancelled").to_owned(),
        Phase::Failed(_) => tr("Import failed").to_owned(),
    };
    let fraction = step(p, false).1;
    let area = Area::new(Id::unique("import-pill")).order(Order::Foreground).anchor(Align2::RIGHT_TOP, CORNER_OFFSET);
    let shown = area.show(ctx, |ui| {
        let frame = floating_frame(ui, CornerRadius::same(theme::RADIUS_PILL), Margin::symmetric(14, 7));
        let inner = frame.show(ui, |ui| {
            ui.horizontal(|ui| {
                match &p.phase {
                    Phase::Done => glyph(ui, Icon::Check, palette::success()),
                    Phase::Failed(_) => glyph(ui, Icon::Warning, palette::danger()),
                    Phase::Cancelled => glyph(ui, Icon::Info, palette::text_dim()),
                    _ => {
                        ui.add(egui::Spinner::new().size(12.0).color(palette::text_dim()));
                    }
                }
                ui.label(RichText::new(text).font(theme::regular(theme::size::SECONDARY)).color(palette::text()));
            });
        });
        if !p.phase.finished() {
            // A hairline of progress along the bottom of the pill.
            let r = inner.response.rect.shrink2(vec2(16.0, 0.0));
            let line = Rect::from_x_y_ranges(r.x_range(), (r.bottom() - 4.0)..=(r.bottom() - 2.0));
            paint_progress(ui, line, fraction);
        }
        inner.response.interact(Sense::click())
    });
    let response = shown.inner.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tr("Show the import"));
    response.clicked()
}

/// `text` with a capital first letter (errors are written to follow a colon).
fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

fn glyph(ui: &mut Ui, icon: Icon, color: egui::Color32) {
    ui.label(RichText::new(icon.glyph()).font(theme::icon_font(12.0)).color(color));
}

fn hint(ui: &mut Ui, text: &str) {
    ui.add(
        egui::Label::new(RichText::new(text).font(theme::regular(theme::size::CAPTION)).color(palette::text_faint()))
            .wrap(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::Missed;

    fn progress(phase: Phase) -> Progress {
        Progress { phase, total: 100, listed_total: Some(253), ..Default::default() }
    }

    #[test]
    fn the_step_follows_the_import() {
        let mut p = Progress { total: 253, read: 88, ..Default::default() };
        let (text, fraction) = step(&p, false);
        assert!(text.contains("88 / 253"), "{text}");
        assert_eq!(fraction, Some(88.0 / 253.0));
        // A playlist link: its size is unknown while it's read.
        p.total = 0;
        assert_eq!(step(&p, false).1, None);

        let mut p = Progress { searched: 37, ..progress(Phase::Matching) };
        assert!(step(&p, false).0.contains("37 / 100"));
        p.phase = Phase::Saving;
        (p.added, p.to_add) = (50, 90);
        assert_eq!(step(&p, false).1, Some(50.0 / 90.0));
        assert!(step(&p, false).0.contains("50 / 90"));
    }

    /// Every song of a 253-song playlist is in the summary: imported, missed or not read.
    #[test]
    fn the_counts_cover_every_song() {
        let missed = |index, reason| Missed { index, song: format!("Artist - Song {index}"), reason };
        let mut p = Progress { found: 92, added: 92, to_add: 92, ..progress(Phase::Matching) };
        p.missed = (0..7).map(|i| missed(i, Reason::NotFound)).collect();
        p.missed.push(missed(9, Reason::Duplicate));
        let running = counts(&p).join(" | ");
        assert!(running.contains("92") && running.contains('7') && !running.contains("153"), "{running}");
        p.phase = Phase::Done;
        let done = counts(&p).join(" | ");
        assert!(!done.contains("92") && done.contains('7') && done.contains("153"), "{done}");
        assert_eq!(p.added + p.missed.len() + p.unread(), 253);
    }

    #[test]
    fn opening_again_brings_back_the_running_import() {
        let mut dialog = ImportDialog::default();
        dialog.open();
        assert!(dialog.form);
        dialog.form = false;
        dialog.job = Some(Job::new(progress(Phase::Matching)));
        dialog.minimized = true;
        dialog.open();
        assert!(!dialog.form && !dialog.minimized && dialog.job.is_some());
        assert!(!dialog.take_created());

        if let Some(job) = &dialog.job {
            let mut p = job.progress.lock();
            p.phase = Phase::Done;
            p.playlist = Some(PlaylistId::new("PLnew"));
        }
        assert!(dialog.take_created(), "the library must load the new playlist");
        assert!(!dialog.take_created());
        // Finished: a new import starts from the form.
        dialog.open();
        assert!(dialog.form && dialog.job.is_none());
    }

    #[test]
    fn errors_read_as_sentences() {
        assert_eq!(sentence("couldn't reach Spotify"), "Couldn't reach Spotify");
        assert_eq!(sentence("échec"), "Échec");
        assert_eq!(sentence(""), "");
    }
}
