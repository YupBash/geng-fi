//! The small "Updating Geng-fi" window shown at start-up when GitHub has a
//! newer version: it downloads and installs it, then starts the new version
//! and closes, so the old version never opens.

use crate::i18n::{tr, trf};
use crate::prefs::GuiPrefs;
use crate::theme::{self, Palette, palette};
use crate::updater::{self, Release};
use egui::{Align, Layout, RichText, vec2};
use parking_lot::Mutex;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Default)]
struct Shared {
    done: AtomicU64,
    total: AtomicU64,
    /// Set once a version was started (`Ok`), or nothing could be.
    result: Mutex<Option<Result<(), String>>>,
}

struct UpdateApp {
    version: String,
    shared: Arc<Shared>,
    /// Set when the new process could not be started.
    error: Option<String>,
}

/// Runs the update window until the new version is started. `instance` is
/// this process's one-window lock: let go just before the new version starts,
/// which waits for it (holding it, the new version would think a window is
/// already open and quit, leaving none).
pub fn run(
    exe: PathBuf,
    release: Release,
    prefs: &GuiPrefs,
    instance: Option<gengfi_win::SingleInstance>,
) -> eframe::Result {
    let shared = Arc::new(Shared { total: AtomicU64::new(release.size), ..Default::default() });
    let palette = Palette::new(prefs.theme, prefs.accent.fixed().unwrap_or(palette::GHOST));
    let options = eframe::NativeOptions {
        viewport: theme::with_window_icon(egui::ViewportBuilder::default())
            .with_title(gengfi_model::DISPLAY_NAME)
            .with_inner_size([440.0, 250.0])
            .with_resizable(false),
        centered: true,
        ..Default::default()
    };
    let version = release.version.clone();
    crate::run_native(
        options,
        prefs.directx,
        Box::new(move |cc| {
            theme::install(&cc.egui_ctx, &palette);
            let worker = shared.clone();
            let target = exe;
            let ctx = cc.egui_ctx.clone();
            std::thread::Builder::new()
                .name("gengfi-update".into())
                .spawn(move || {
                    let installed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        updater::download_and_install(&target, &release, |done, total| {
                            worker.done.store(done, Ordering::Relaxed);
                            if total > 0 {
                                worker.total.store(total, Ordering::Relaxed);
                            }
                            ctx.request_repaint();
                        })
                    }))
                    .unwrap_or_else(|_| Err("the updater stopped unexpectedly".to_owned()));
                    // Success: start the new version (or the previous one
                    // again if it fails to start). Failure: open this one
                    // again, which tells Settings what went wrong.
                    drop(instance);
                    let started = match installed {
                        Ok(()) => updater::launch_new_version(&target, &release.version),
                        Err(e) => updater::relaunch(&target, &format!("!{e}")),
                    };
                    // A version is running: this one is done. Quit from here
                    // rather than on the next frame: macOS doesn't redraw a
                    // window the new one covers, so that frame may never come.
                    if started.is_ok() {
                        std::process::exit(0);
                    }
                    *worker.result.lock() = Some(started);
                    ctx.request_repaint();
                })
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?;
            Ok(Box::new(UpdateApp { version, shared, error: None }))
        }),
    )
}

impl eframe::App for UpdateApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.error.is_none()
            && let Some(started) = self.shared.result.lock().take()
        {
            match started {
                Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                Err(e) => self.error = Some(e),
            }
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(palette::bg())).show(ui, |ui| {
            ui.with_layout(Layout::top_down(Align::Center), |ui| {
                ui.add_space(22.0);
                let (rect, _) = ui.allocate_exact_size(vec2(64.0, 64.0), egui::Sense::hover());
                crate::widgets::logo::paint(ui, rect);
                ui.add_space(12.0);
                ui.label(
                    RichText::new(tr("Updating Geng-fi"))
                        .font(theme::display(theme::size::SECTION))
                        .color(palette::text()),
                );
                ui.label(
                    RichText::new(trf(
                        "Version {old} → {new}",
                        &[("old", env!("CARGO_PKG_VERSION")), ("new", &self.version)],
                    ))
                    .color(palette::text_dim()),
                );
                ui.add_space(14.0);
                if let Some(e) = &self.error {
                    ui.label(RichText::new(e).color(palette::danger()));
                    return;
                }
                let (done, total) =
                    (self.shared.done.load(Ordering::Relaxed), self.shared.total.load(Ordering::Relaxed));
                let fraction = if total > 0 { done as f32 / total as f32 } else { 0.0 };
                ui.add(egui::ProgressBar::new(fraction.clamp(0.0, 1.0)).desired_width(320.0).animate(true));
                ui.add_space(8.0);
                ui.label(
                    RichText::new(tr("Geng-fi opens by itself when it's done."))
                        .font(theme::regular(theme::size::CAPTION))
                        .color(palette::text_faint()),
                );
            });
        });
    }
}
