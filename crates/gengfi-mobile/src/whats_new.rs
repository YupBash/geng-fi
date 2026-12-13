//! "What's new": once, at the first start after an update, the notes of the
//! release (read from GitHub) slide up in a sheet.

use crate::app::{DIM, MobileApp, TEXT, accent};
use crate::i18n::tr;
use egui::{FontId, RichText, Ui, vec2};
use gengfi_model::release_notes::{self, NoteLine, Platform, parse};
use parking_lot::Mutex;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// The notes of each unread version (newest first), loading or loaded.
pub type Notes = Arc<Mutex<Option<Result<Vec<(String, Vec<NoteLine>)>, String>>>>;

/// The last version that ran, in the app's folder.
const SEEN: &str = "seen-version";

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// After an update, the version that ran before (`Some(None)` when unknown);
/// `None` when nothing is new. Remembers this version. Phones that updated
/// before this file existed have the update they installed left in `files`
/// (a first install has none).
pub fn after_update(home: &Path, files: &Path) -> Option<Option<String>> {
    let seen = std::fs::read_to_string(home.join(SEEN)).ok().map(|s| s.trim().to_owned());
    if seen.as_deref() != Some(VERSION) {
        let _ = std::fs::write(home.join(SEEN), VERSION);
    }
    should_show(seen.as_deref(), files.join("update.apk").exists()).then_some(seen)
}

fn should_show(seen: Option<&str>, updated_before: bool) -> bool {
    match seen {
        Some(seen) => crate::update::is_newer(VERSION, seen),
        None => updated_before,
    }
}

/// The notes of every version since `seen`: built into the app, or read from
/// GitHub for the ones that are not.
pub fn fetch(ctx: &egui::Context, seen: Option<String>) -> Notes {
    let versions = release_notes::unread(seen.as_deref(), VERSION, &[]);
    if versions.iter().all(|v| release_notes::bundled(v).is_some()) {
        return Arc::new(Mutex::new(Some(Ok(collect(&versions, &[])))));
    }
    let notes: Notes = Arc::default();
    let (slot, ctx) = (notes.clone(), ctx.clone());
    std::thread::spawn(move || {
        let url = format!("https://api.github.com/repos/{}/releases?per_page=30", gengfi_model::GITHUB_REPO);
        let result = crate::update::agent(Duration::from_secs(15))
            .get(&url)
            .header("Accept", "application/vnd.github+json")
            .call()
            .map_err(|e| e.to_string())
            .and_then(|mut r| {
                r.body_mut()
                    .with_config()
                    .limit(2 * 1024 * 1024)
                    .read_json::<serde_json::Value>()
                    .map_err(|e| e.to_string())
            })
            .map(|doc| {
                let online = release_notes::from_github(&doc);
                let known: Vec<String> = online.iter().map(|(v, _)| v.clone()).collect();
                collect(&release_notes::unread(seen.as_deref(), VERSION, &known), &online)
            });
        let result = match result {
            Err(_) if versions.iter().any(|v| release_notes::bundled(v).is_some()) => Ok(collect(&versions, &[])),
            other => other,
        };
        *slot.lock() = Some(result);
        ctx.request_repaint();
    });
    notes
}

/// The parsed notes of `versions`, from the app or else from `online`.
fn collect(versions: &[String], online: &[(String, String)]) -> Vec<(String, Vec<NoteLine>)> {
    versions
        .iter()
        .filter_map(|v| {
            let body =
                release_notes::bundled(v).or_else(|| online.iter().find(|(o, _)| o == v).map(|(_, b)| b.as_str()))?;
            Some((v.clone(), parse(body, Platform::Android)))
        })
        .collect()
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
                    Some(Ok(versions)) if versions.iter().any(|(_, l)| !l.is_empty()) => {
                        let several = versions.len() > 1;
                        for (i, (version, lines)) in versions.iter().enumerate() {
                            if several {
                                ui.add_space(if i > 0 { 18.0 } else { 4.0 });
                                ui.label(
                                    RichText::new(format!("Geng-fi {version}"))
                                        .font(FontId::proportional(19.0))
                                        .strong()
                                        .color(accent()),
                                );
                            }
                            draw(ui, lines);
                        }
                    }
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
