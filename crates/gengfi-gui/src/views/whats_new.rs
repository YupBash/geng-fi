//! "What's new": shown once, at the first start after an update, with the
//! notes of the release (read from GitHub).

use crate::i18n::{tr, trf};
use crate::theme::{self, palette};
use crate::views::{Cx, Intent};
use crate::widgets::buttons;
use egui::{Id, Modal, RichText};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Largest notes text accepted.
const MAX_NOTES: u64 = 256 * 1024;

/// Whether to show the window, and the version to remember as seen.
/// `seen` is the last version that ran; `welcomed` is false on a first start
/// (nothing is new then). Settings from before this window have no `seen`:
/// those users updated, so they get it once.
pub fn should_show(seen: Option<&str>, welcomed: bool, current: &str) -> bool {
    welcomed && seen.is_none_or(|s| crate::updater::is_newer(current, s))
}

/// The notes, loading or loaded.
type Notes = Arc<Mutex<Option<Result<String, String>>>>;

#[derive(Debug)]
pub struct WhatsNew {
    version: String,
    notes: Notes,
}

impl WhatsNew {
    /// Starts reading the notes of `version` from GitHub.
    pub fn new(ctx: &egui::Context, version: &str) -> Self {
        let notes: Notes = Arc::default();
        let (slot, ctx, tag) = (notes.clone(), ctx.clone(), format!("v{version}"));
        let _ = std::thread::Builder::new().name("gengfi-whats-new".into()).spawn(move || {
            let result = fetch(&tag);
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
            ctx.request_repaint();
        });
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
                Some(Ok(text)) if !text.trim().is_empty() => draw_notes(ui, text),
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

fn release_url(version: &str) -> String {
    format!("https://github.com/{}/releases/tag/v{version}", gengfi_model::GITHUB_REPO)
}

fn fetch(tag: &str) -> Result<String, String> {
    let agent = crate::updater::https_agent(
        Duration::from_secs(5),
        Duration::from_secs(15),
        &format!("Geng-fi/{}", env!("CARGO_PKG_VERSION")),
    );
    let url = format!("https://api.github.com/repos/{}/releases/tags/{tag}", gengfi_model::GITHUB_REPO);
    let mut resp = agent.get(&url).header("Accept", "application/vnd.github+json").call().map_err(|e| e.to_string())?;
    let doc: serde_json::Value =
        resp.body_mut().with_config().limit(MAX_NOTES).read_json().map_err(|e| e.to_string())?;
    Ok(notes_from(&doc))
}

/// The release body without the download line and the CLI footnote (the
/// user already has both).
fn notes_from(doc: &serde_json::Value) -> String {
    doc["body"]
        .as_str()
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.contains("releases/download/") && !l.contains("geng-fi-cli.exe"))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

/// One line of the notes, as drawn.
#[derive(Debug, PartialEq)]
enum Line {
    Heading(String),
    Bullet(String),
    Text(String),
}

/// Reads the little Markdown the release notes use: `###` headings, `-`
/// bullets, `**bold**`, `` `code` `` and `[text](url)` links (kept as text).
fn parse(text: &str) -> Vec<Line> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| {
            if let Some(h) = l.strip_prefix('#') {
                Line::Heading(plain(h.trim_start_matches('#').trim()))
            } else if let Some(b) = l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")) {
                Line::Bullet(plain(b))
            } else {
                Line::Text(plain(l))
            }
        })
        .collect()
}

fn plain(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find("](").and_then(|close| after[close..].find(')').map(|end| (close, close + end))) {
            Some((close, end)) => {
                out.push_str(&after[..close]);
                rest = &after[end + 1..];
            }
            None => {
                out.push('[');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out.replace("**", "").replace('`', "")
}

fn draw_notes(ui: &mut egui::Ui, text: &str) {
    for line in parse(text) {
        match line {
            Line::Heading(h) => {
                ui.add_space(6.0);
                ui.label(RichText::new(h).font(theme::display(theme::size::BODY + 1.0)));
                ui.add_space(2.0);
            }
            Line::Bullet(b) => {
                ui.horizontal_top(|ui| {
                    ui.label(RichText::new("•").color(palette::accent()));
                    ui.add(egui::Label::new(RichText::new(b).color(palette::text())).wrap());
                });
            }
            Line::Text(t) => {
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

    #[test]
    fn notes_drop_the_download_lines_and_read_the_markdown() {
        let doc = serde_json::json!({ "body": "**Download [geng-fi.exe](https://x/releases/download/v1/geng-fi.exe)** and run it.\r\n\r\n### New\r\n- **Visualizer**: bars\r\n- Shortcuts (`?`), see [the site](https://y)\r\n\r\n`geng-fi-cli.exe` is optional." });
        let notes = notes_from(&doc);
        assert_eq!(
            parse(&notes),
            vec![
                Line::Heading("New".into()),
                Line::Bullet("Visualizer: bars".into()),
                Line::Bullet("Shortcuts (?), see the site".into()),
            ]
        );
        assert_eq!(plain("a [b] c"), "a [b] c");
    }
}
