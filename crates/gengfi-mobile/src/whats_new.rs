//! "What's new": once, at the first start after an update, the notes of the
//! release (read from GitHub) slide up in a sheet.

use crate::app::{DIM, MobileApp, TEXT, accent};
use crate::i18n::tr;
use egui::{FontId, RichText, Ui, vec2};
use gengfi_model::release_notes::{NoteLine, Platform, parse};
use parking_lot::Mutex;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// The notes, loading or loaded.
pub type Notes = Arc<Mutex<Option<Result<Vec<NoteLine>, String>>>>;

/// The last version that ran, in the app's folder.
const SEEN: &str = "seen-version";

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Whether this start is the first after an update; remembers this version.
/// Phones that updated before this file existed have the update they
/// installed left in `files` (a first install has none).
pub fn after_update(home: &Path, files: &Path) -> bool {
    let seen = std::fs::read_to_string(home.join(SEEN)).ok();
    if seen.as_deref().map(str::trim) != Some(VERSION) {
        let _ = std::fs::write(home.join(SEEN), VERSION);
    }
    should_show(seen.as_deref().map(str::trim), files.join("update.apk").exists())
}

fn should_show(seen: Option<&str>, updated_before: bool) -> bool {
    match seen {
        Some(seen) => crate::update::is_newer(VERSION, seen),
        None => updated_before,
    }
}

/// Starts reading this version's notes from GitHub.
pub fn fetch(ctx: &egui::Context) -> Notes {
    let notes: Notes = Arc::default();
    let (slot, ctx) = (notes.clone(), ctx.clone());
    std::thread::spawn(move || {
        let url = format!("https://api.github.com/repos/{}/releases/tags/v{VERSION}", gengfi_model::GITHUB_REPO);
        let result = crate::update::agent(Duration::from_secs(15))
            .get(&url)
            .header("Accept", "application/vnd.github+json")
            .call()
            .map_err(|e| e.to_string())
            .and_then(|mut r| r.body_mut().read_json::<serde_json::Value>().map_err(|e| e.to_string()))
            .map(|doc| parse(doc["body"].as_str().unwrap_or_default(), Platform::Android));
        *slot.lock() = Some(result);
        ctx.request_repaint();
    });
    notes
}

fn release_url() -> String {
    format!("https://github.com/{}/releases/tag/v{VERSION}", gengfi_model::GITHUB_REPO)
}

/// The sheet's content: the notes scrolling, then the buttons. True once
/// "Got it" is tapped.
pub fn body(ui: &mut Ui, app: &mut MobileApp) -> bool {
    let pad = crate::views::PAD + 8.0;
    ui.horizontal(|ui| {
        ui.add_space(pad);
        ui.label(
            RichText::new(tr("What's new in Geng-fi {version}").replace("{version}", VERSION))
                .font(FontId::proportional(21.0))
                .strong(),
        );
    });
    ui.add_space(6.0);
    let notes = app.whats_new.as_ref().and_then(|n| n.lock().clone());
    let buttons_h = 80.0;
    let area = ui.available_rect_before_wrap();
    let list = egui::Rect::from_min_max(area.min, egui::pos2(area.max.x, area.max.y - buttons_h));
    let step = crate::views::touch_scroll(ui, "whats-new-scroll", list);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(list));
    egui::ScrollArea::vertical()
        .id_salt("whats-new")
        .animated(step == 0.0)
        .auto_shrink([false, false])
        .max_height(list.height())
        .scroll_source(egui::scroll_area::ScrollSource {
            drag: egui::scroll_area::DragScroll::Never,
            ..Default::default()
        })
        .show(&mut child, |ui| {
            if step != 0.0 {
                ui.scroll_with_delta_animation(vec2(0.0, step), egui::style::ScrollAnimation::none());
            }
            egui::Frame::new().inner_margin(egui::Margin::symmetric(pad as i8, 0)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                match &notes {
                    None => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new(tr("Loading…")).color(DIM));
                        });
                    }
                    Some(Ok(lines)) if !lines.is_empty() => draw(ui, lines),
                    Some(_) => {
                        ui.label(
                            RichText::new(tr("The notes couldn't be loaded. They are on the release page.")).color(DIM),
                        );
                    }
                }
                ui.add_space(12.0);
            });
        });
    let row = egui::Rect::from_min_max(egui::pos2(area.min.x + pad, area.max.y - buttons_h + 14.0), area.max);
    let mut done = false;
    ui.scope_builder(egui::UiBuilder::new().max_rect(row), |ui| {
        ui.horizontal(|ui| {
            if crate::views::pages::pill(ui, tr("See the release page"), false).clicked() {
                crate::platform::open_url(&release_url());
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                ui.add_space(pad);
                if crate::views::pages::pill(ui, tr("Got it"), true).clicked() {
                    done = true;
                }
            });
        });
    });
    done
}

fn draw(ui: &mut Ui, lines: &[NoteLine]) {
    for line in lines {
        match line {
            NoteLine::Heading(h) => {
                ui.add_space(8.0);
                ui.label(RichText::new(h).font(FontId::proportional(18.0)).strong().color(TEXT));
                ui.add_space(2.0);
            }
            NoteLine::Bullet(b) => {
                ui.horizontal_top(|ui| {
                    ui.label(RichText::new("•").color(accent()));
                    ui.add(egui::Label::new(RichText::new(b).color(TEXT)).wrap());
                });
            }
            NoteLine::Text(t) => {
                ui.add(egui::Label::new(RichText::new(t).color(DIM)).wrap());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::should_show;

    #[test]
    fn shown_once_after_an_update_only() {
        assert!(!should_show(None, false), "first install");
        assert!(should_show(None, true), "updated from a version without the file");
        assert!(should_show(Some("0.0.1"), false));
        assert!(!should_show(Some(super::VERSION), true), "already seen");
        assert!(!should_show(Some("999.0.0"), false), "went back to an older version");
    }
}
