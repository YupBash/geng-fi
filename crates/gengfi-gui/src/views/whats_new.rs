//! "What's new": shown once, at the first start after an update, with the
//! notes of the release (read from GitHub).

use crate::i18n::{tr, trf};
use crate::theme::{self, palette};
use crate::views::{Cx, Intent};
use crate::widgets::buttons;
use egui::{Id, Modal, RichText};
use gengfi_model::release_notes::{self, NoteLine, Platform, parse};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Largest release document accepted.
const MAX_NOTES: u64 = 2 * 1024 * 1024;

/// Whether to show the window, and the version to remember as seen.
/// `seen` is the last version that ran; `welcomed` is false on a first start
/// (nothing is new then). Settings from before this window have no `seen`:
/// those users updated, so they get it once.
pub fn should_show(seen: Option<&str>, welcomed: bool, current: &str) -> bool {
    welcomed && seen.is_none_or(|s| crate::updater::is_newer(current, s))
}

/// The notes of each unread version (newest first), loading or loaded.
type Notes = Arc<Mutex<Option<Result<Vec<(String, Vec<NoteLine>)>, String>>>>;

#[derive(Debug)]
pub struct WhatsNew {
    version: String,
    notes: Notes,
}

impl WhatsNew {
    /// Gathers the notes of every version since `seen` up to `version`: built
    /// into the app, or read from GitHub for the ones that are not.
    pub fn new(ctx: &egui::Context, version: &str, seen: Option<&str>) -> Self {
        let versions = release_notes::unread(seen, version, &[]);
        let missing = versions.iter().any(|v| release_notes::bundled(v).is_none());
        let notes: Notes = Arc::new(Mutex::new((!missing).then(|| Ok(collect(&versions, &[])))));
        if missing {
            let (slot, ctx, seen, version) = (notes.clone(), ctx.clone(), seen.map(str::to_owned), version.to_owned());
            let _ = std::thread::Builder::new().name("gengfi-whats-new".into()).spawn(move || {
                let result = fetch().map(|online| {
                    let known: Vec<String> = online.iter().map(|(v, _)| v.clone()).collect();
                    collect(&release_notes::unread(seen.as_deref(), &version, &known), &online)
                });
                // Offline: still show what the app has.
                let result = match result {
                    Err(_) if versions.iter().any(|v| release_notes::bundled(v).is_some()) => {
                        Ok(collect(&versions, &[]))
                    }
                    other => other,
                };
                *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
                ctx.request_repaint();
            });
        }
        Self { version: version.to_owned(), notes }
    }

    /// Draws the window; returns `false` once it is closed.
    pub fn show(&mut self, ctx: &egui::Context, cx: &mut Cx<'_>) -> bool {
        let notes = self.notes.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let url = release_url(&self.version);
        let mut open = true;
        let modal = Modal::new(Id::unique("whats-new")).show(ctx, |ui| {
            ui.set_width(520.0);
            ui.label(
                RichText::new(trf("What's new in Geng-fi {version}", &[("version", &self.version)]))
                    .font(theme::display(theme::size::SECTION + 2.0)),
            );
            ui.add_space(10.0);
            egui::ScrollArea::vertical().max_height(380.0).auto_shrink([false, true]).show(ui, |ui| match &notes {
                None => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(tr("Loading…")).color(palette::text_dim()));
                    });
                }
                Some(Ok(versions)) if versions.iter().any(|(_, l)| !l.is_empty()) => {
                    let several = versions.len() > 1;
                    for (i, (version, lines)) in versions.iter().enumerate() {
                        if several {
                            if i > 0 {
                                ui.add_space(10.0);
                                ui.separator();
                            }
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(format!("Geng-fi {version}"))
                                    .font(theme::display(theme::size::SECTION))
                                    .color(palette::accent()),
                            );
                        }
                        draw_notes(ui, lines);
                    }
                }
                Some(_) => {
                    ui.label(
                        RichText::new(tr("The notes couldn't be loaded. They are on the release page."))
                            .color(palette::text_dim()),
                    );
                }
            });
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if buttons::pill_button(ui, None, tr("See the release page"), false).clicked() {
                    cx.emit(Intent::OpenUrl(url.clone()));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if buttons::pill_button(ui, None, tr("Got it"), true).clicked() {
                        open = false;
                    }
                });
            });
        });
        open && !modal.should_close()
    }
}

/// The parsed notes of `versions`, from the app or else from `online`
/// (version, body); versions with neither are left out.
fn collect(versions: &[String], online: &[(String, String)]) -> Vec<(String, Vec<NoteLine>)> {
    versions
        .iter()
        .filter_map(|v| {
            let body =
                release_notes::bundled(v).or_else(|| online.iter().find(|(o, _)| o == v).map(|(_, b)| b.as_str()))?;
            Some((v.clone(), parse(body, Platform::Windows)))
        })
        .collect()
}

fn release_url(version: &str) -> String {
    format!("https://github.com/{}/releases/tag/v{version}", gengfi_model::GITHUB_REPO)
}

/// The recent releases on GitHub: (version, notes).
fn fetch() -> Result<Vec<(String, String)>, String> {
    let agent = crate::updater::https_agent(
        Duration::from_secs(5),
        Duration::from_secs(15),
        &format!("Geng-fi/{}", env!("CARGO_PKG_VERSION")),
    );
    let url = format!("https://api.github.com/repos/{}/releases?per_page=30", gengfi_model::GITHUB_REPO);
    let mut resp = agent.get(&url).header("Accept", "application/vnd.github+json").call().map_err(|e| e.to_string())?;
    let doc: serde_json::Value =
        resp.body_mut().with_config().limit(MAX_NOTES).read_json().map_err(|e| e.to_string())?;
    Ok(release_notes::from_github(&doc))
}

fn draw_notes(ui: &mut egui::Ui, lines: &[NoteLine]) {
    for line in lines {
        match line {
            NoteLine::Heading(h) => {
                ui.add_space(6.0);
                ui.label(RichText::new(h).font(theme::display(theme::size::BODY + 1.0)));
                ui.add_space(2.0);
            }
            NoteLine::Bullet(b) => {
                ui.horizontal_top(|ui| {
                    ui.label(RichText::new("•").color(palette::accent()));
                    ui.add(egui::Label::new(RichText::new(b).color(palette::text())).wrap());
                });
            }
            NoteLine::Text(t) => {
                ui.add(egui::Label::new(RichText::new(t).color(palette::text_dim())).wrap());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shown_once_after_an_update_only() {
        assert!(!should_show(None, false, "0.2.1"), "first start: the welcome screen instead");
        assert!(should_show(None, true, "0.2.1"), "updated from a version without this window");
        assert!(should_show(Some("0.2.0"), true, "0.2.1"));
        assert!(!should_show(Some("0.2.1"), true, "0.2.1"), "already seen");
        assert!(!should_show(Some("0.3.0"), true, "0.2.1"), "went back to an older version");
    }
}
