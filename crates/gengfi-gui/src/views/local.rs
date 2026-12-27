//! "Local files": the music files of folders on this PC, played like the
//! rest (never sent to YouTube).

use crate::i18n::{tr, trf};
use crate::net::{Msg, Net};
use crate::state::Loadable;
use crate::theme::{self, Icon, palette};
use crate::views::{Cx, PlayContext};
use crate::widgets::tracks::{TrackListOpts, track_list};
use crate::widgets::{buttons, common};
use egui::{RichText, Ui};
use gengfi_model::{LocalLibraryStatus, Track};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How often the state is asked while a scan runs.
const SCAN_POLL: Duration = Duration::from_millis(800);

type Picked = Arc<parking_lot::Mutex<Option<PathBuf>>>;

#[derive(Debug, Default)]
pub struct LocalPage {
    status: Loadable<LocalLibraryStatus>,
    tracks: Loadable<Vec<Track>>,
    selected: Option<usize>,
    query: String,
    polled: Option<Instant>,
    picked: Picked,
}

impl LocalPage {
    /// Loads the library's state and tracks, once.
    pub fn ensure(&mut self, net: &Net) {
        if matches!(self.status, Loadable::Idle) {
            self.reload(net);
        }
    }

    pub fn reload(&mut self, net: &Net) {
        self.status = Loadable::Loading;
        self.tracks = Loadable::Loading;
        net.fetch(|c| Msg::LocalStatus(c.local_library()));
        net.fetch(|c| Msg::LocalTracks(c.local_tracks()));
    }

    pub fn apply_status(&mut self, result: gengfi_model::Result<LocalLibraryStatus>, net: &Net) {
        let was_scanning = self.status.ready().is_some_and(|s| s.scanning);
        if let Ok(s) = &result
            && was_scanning
            && !s.scanning
        {
            // The scan just ended: the new list.
            net.fetch(|c| Msg::LocalTracks(c.local_tracks()));
        }
        self.status = Loadable::from_result(result);
    }

    pub fn apply_tracks(&mut self, result: gengfi_model::Result<Vec<Track>>) {
        self.tracks = Loadable::from_result(result);
        self.selected = None;
    }

    fn set_folders(&mut self, net: &Net, folders: Vec<PathBuf>) {
        if let Some(s) = self.status.ready_mut() {
            s.scanning = true;
            s.folders.clone_from(&folders);
        }
        net.fetch(move |c| Msg::LocalStatus(c.set_local_folders(&folders)));
    }

    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        crate::views::library::header(ui, cx, &crate::nav::Route::LocalFiles);
        common::caption(ui, tr("Music files on this computer, never sent to YouTube"));
        ui.add_space(theme::space::S);
        let picked = self.picked.lock().take();
        if let Some(path) = picked
            && let Some(s) = self.status.ready()
        {
            let mut folders = s.folders.clone();
            if !folders.contains(&path) {
                folders.push(path);
                self.set_folders(cx.net, folders);
            }
        }
        let status = match &self.status {
            Loadable::Idle | Loadable::Loading => return common::loading(ui, tr("Loading…")),
            Loadable::Failed(e) => {
                if common::error_state(ui, cx, e) {
                    self.reload(cx.net);
                }
                return;
            }
            Loadable::Ready(s) => s.clone(),
        };
        if status.scanning {
            if self.polled.is_none_or(|t| t.elapsed() >= SCAN_POLL) {
                self.polled = Some(Instant::now());
                cx.net.fetch(|c| Msg::LocalStatus(c.local_library()));
            }
            ui.ctx().request_repaint_after(SCAN_POLL);
        }
        self.folders_ui(ui, cx, &status);
        ui.add_space(14.0);
        if status.folders.is_empty() {
            if common::empty_state_action(
                ui,
                Icon::Music,
                tr("Your music files, here"),
                tr("Add a folder with MP3, FLAC, M4A, OGG, Opus or WAV files: they play like the rest, with lyrics."),
                tr("Add a folder"),
            ) {
                browse(ui.ctx(), &self.picked);
            }
            return;
        }
        match &self.tracks {
            Loadable::Idle | Loadable::Loading => common::loading(ui, tr("Loading…")),
            Loadable::Failed(e) => {
                if common::error_state(ui, cx, e) {
                    self.reload(cx.net);
                }
            }
            Loadable::Ready(tracks) if tracks.is_empty() => {
                let text = if status.scanning {
                    tr("Looking for music files…")
                } else {
                    tr("No music files in these folders.")
                };
                ui.label(RichText::new(text).color(palette::text_dim()));
            }
            Loadable::Ready(tracks) => {
                ui.horizontal(|ui| {
                    if crate::views::collection::playlist_search(ui, &mut self.query) {
                        self.selected = None;
                    }
                    ui.label(
                        RichText::new(trf("{count} songs", &[("count", &tracks.len().to_string())]))
                            .font(theme::regular(theme::size::SECONDARY))
                            .color(palette::text_faint()),
                    );
                });
                ui.add_space(8.0);
                let shown: Vec<Track> = if self.query.trim().is_empty() {
                    tracks.clone()
                } else {
                    tracks.iter().filter(|t| t.matches(&self.query)).cloned().collect()
                };
                let opts = TrackListOpts::new(PlayContext::List(Some(tr("Local files"))));
                track_list(ui, cx, &shown, opts, &mut self.selected);
            }
        }
    }

    fn folders_ui(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, status: &LocalLibraryStatus) {
        let mut remove = None;
        for (i, folder) in status.folders.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(folder.display().to_string())
                        .font(theme::regular(theme::size::SECONDARY))
                        .color(palette::text_dim()),
                );
                if buttons::chip(ui, tr("Remove"), false).clicked() {
                    remove = Some(i);
                }
            });
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if !status.folders.is_empty()
                && buttons::pill_button(ui, Some(Icon::Add), tr("Add a folder"), false).clicked()
            {
                browse(ui.ctx(), &self.picked);
            }
            if !status.folders.is_empty() {
                let label = if status.scanning { tr("Scanning…") } else { tr("Scan again") };
                ui.add_enabled_ui(!status.scanning, |ui| {
                    if buttons::pill_button(ui, Some(Icon::Refresh), label, false).clicked() {
                        if let Some(s) = self.status.ready_mut() {
                            s.scanning = true;
                        }
                        cx.net.fetch(|c| Msg::LocalStatus(c.rescan_local()));
                    }
                });
            }
        });
        if let Some(i) = remove {
            let mut folders = status.folders.clone();
            folders.remove(i);
            self.set_folders(cx.net, folders);
        }
    }
}

/// Opens the system's folder picker; the answer lands in `picked`.
fn browse(ctx: &egui::Context, picked: &Picked) {
    let dialog = rfd::FileDialog::new().set_title(tr("Choose a music folder"));
    let slot = picked.clone();
    let ctx = ctx.clone();
    let run = move || {
        if let Some(path) = dialog.pick_folder() {
            *slot.lock() = Some(path);
        }
        ctx.request_repaint();
    };
    // Windows: off the interface thread, so the window keeps drawing.
    // (macOS wants its dialogs on the main thread.)
    if cfg!(windows) {
        std::thread::spawn(run);
    } else {
        run();
    }
}
