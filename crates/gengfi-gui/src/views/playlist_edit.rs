//! Managing your playlists: rename and delete (on the YouTube Music account),
//! a custom cover and hiding from the library (on this PC only).

use crate::i18n::{tr, trf};
use crate::net::Msg;
use crate::theme::{self, Icon, palette};
use crate::views::{Cx, Intent};
use crate::widgets::{buttons, common};
use egui::{Align, Layout, RichText};
use gengfi_model::{PlaylistId, Thumbnail};
use std::path::{Path, PathBuf};

/// Prefix of a thumbnail URL that points to a file on this PC.
pub const LOCAL_PREFIX: &str = "local:";
/// Largest cover file accepted.
const MAX_IMAGE_BYTES: u64 = 20 * 1024 * 1024;
/// Image types the cover accepts.
const IMAGE_EXTENSIONS: [&str; 5] = ["png", "jpg", "jpeg", "webp", "gif"];

/// What a playlist menu asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    Rename,
    Image,
    Delete,
}

/// An edit dialog asked from a playlist's menu.
#[derive(Clone, Debug)]
pub struct EditRequest {
    pub kind: EditKind,
    pub id: PlaylistId,
    pub title: String,
}

/// The open dialog and its draft.
#[derive(Debug)]
pub struct EditDialog {
    request: EditRequest,
    /// New title, or the image path being typed.
    text: String,
    error: Option<String>,
}

impl EditDialog {
    pub fn new(request: EditRequest) -> Self {
        let text = if request.kind == EditKind::Rename { request.title.clone() } else { String::new() };
        Self { request, text, error: None }
    }

    /// Draws the dialog; returns `false` once it is closed.
    pub fn show(&mut self, ctx: &egui::Context, cx: &mut Cx<'_>) -> bool {
        let mut open = true;
        if self.request.kind == EditKind::Image {
            // A file dropped anywhere on the window while the dialog is open.
            if let Some(path) = ctx.input(|i| {
                i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).find(|p| !p.as_os_str().is_empty())
            }) {
                self.text = path.display().to_string();
            }
        }
        let modal = common::dialog(ctx, ("playlist-edit", self.request.id.as_str())).show(ctx, |ui| {
            ui.set_width(440.0);
            let heading = match self.request.kind {
                EditKind::Rename => tr("Rename the playlist"),
                EditKind::Image => tr("Custom cover"),
                EditKind::Delete => tr("Delete the playlist?"),
            };
            ui.label(theme::title(heading, theme::size::SECTION + 2.0));
            ui.add_space(8.0);
            match self.request.kind {
                EditKind::Rename => open = self.rename_body(ui, cx),
                EditKind::Image => open = self.image_body(ui, cx),
                EditKind::Delete => open = self.delete_body(ui, cx),
            }
            if let Some(e) = &self.error {
                ui.add_space(6.0);
                ui.label(RichText::new(e).color(palette::danger()));
            }
        });
        open && !modal.should_close()
    }

    fn rename_body(&mut self, ui: &mut egui::Ui, cx: &mut Cx<'_>) -> bool {
        let edit = ui.add(egui::TextEdit::singleline(&mut self.text).char_limit(150).desired_width(f32::INFINITY));
        if !edit.has_focus() && self.error.is_none() && self.text == self.request.title {
            edit.request_focus();
        }
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        ui.add_space(4.0);
        hint(ui, tr("Also renamed on YouTube Music."));
        ui.add_space(10.0);
        let (save, cancel) = actions(ui, tr("Rename"), false);
        if (save || enter) && self.valid_title().is_some() {
            let title = self.valid_title().unwrap_or_default().to_owned();
            let id = self.request.id.clone();
            let done = trf("Renamed to \"{title}\"", &[("title", &title)]);
            cx.net.fetch(move |c| {
                let result = c.rename_playlist(&id, &title).map(|()| done);
                Msg::PlaylistEdited { id, title: Some(title), result }
            });
            return false;
        }
        !cancel
    }

    fn valid_title(&self) -> Option<&str> {
        let t = self.text.trim();
        (!t.is_empty() && t != self.request.title).then_some(t)
    }

    fn delete_body(&mut self, ui: &mut egui::Ui, cx: &mut Cx<'_>) -> bool {
        ui.add(
            egui::Label::new(trf(
                "\"{title}\" will be deleted from your YouTube Music account. This can't be undone.",
                &[("title", &self.request.title)],
            ))
            .wrap(),
        );
        ui.add_space(12.0);
        let (delete, cancel) = actions(ui, tr("Delete"), true);
        if delete {
            let id = self.request.id.clone();
            let done = trf("Deleted \"{title}\"", &[("title", &self.request.title)]);
            cx.net.fetch(move |c| {
                let result = c.delete_playlist(&id).map(|()| done);
                Msg::PlaylistEdited { id, title: None, result }
            });
            cx.emit(Intent::SetPlaylistImage { id: self.request.id.as_str().to_owned(), path: None });
            return false;
        }
        !cancel
    }

    fn image_body(&mut self, ui: &mut egui::Ui, cx: &mut Cx<'_>) -> bool {
        ui.add(
            egui::Label::new(
                RichText::new(tr("Drop an image on this window, or paste the path of a PNG, JPEG or WebP file."))
                    .color(palette::text_dim()),
            )
            .wrap(),
        );
        ui.add_space(8.0);
        ui.add(
            egui::TextEdit::singleline(&mut self.text)
                .hint_text(r"C:\Users\…\Pictures\cover.png")
                .desired_width(f32::INFINITY),
        );
        ui.add_space(4.0);
        hint(ui, tr("Only on this PC: YouTube Music keeps its own cover."));
        ui.add_space(10.0);
        let has_custom = cx.prefs.playlist_images.contains_key(self.request.id.as_str());
        let mut keep_open = true;
        ui.horizontal(|ui| {
            if has_custom && buttons::pill_button(ui, None, tr("Use the original cover"), false).clicked() {
                cx.emit(Intent::SetPlaylistImage { id: self.request.id.as_str().to_owned(), path: None });
                keep_open = false;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if buttons::pill_button(ui, None, tr("Save"), true).clicked() {
                    match store_cover(Path::new(self.text.trim().trim_matches('"')), self.request.id.as_str()) {
                        Ok(path) => {
                            cx.emit(Intent::SetPlaylistImage {
                                id: self.request.id.as_str().to_owned(),
                                path: Some(path.display().to_string()),
                            });
                            keep_open = false;
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
                if buttons::pill_button(ui, None, tr("Cancel"), false).clicked() {
                    keep_open = false;
                }
            });
        });
        keep_open
    }
}

/// Cancel and confirm buttons, right-aligned: (confirmed, cancelled).
fn actions(ui: &mut egui::Ui, confirm: &str, danger: bool) -> (bool, bool) {
    let mut out = (false, false);
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let label = if danger { RichText::new(confirm).color(palette::danger()) } else { RichText::new(confirm) };
        out.0 = if danger {
            ui.add(egui::Button::new(label).min_size(egui::vec2(0.0, 30.0))).clicked()
        } else {
            buttons::pill_button(ui, None, confirm, true).clicked()
        };
        out.1 = buttons::pill_button(ui, None, tr("Cancel"), false).clicked();
    });
    out
}

fn hint(ui: &mut egui::Ui, text: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(Icon::Info.glyph()).font(theme::icon_font(11.0)).color(palette::text_faint()));
        ui.label(RichText::new(text).font(theme::regular(theme::size::CAPTION)).color(palette::text_faint()));
    });
}

/// Folder holding the custom covers (next to the GUI settings).
fn covers_dir() -> Option<PathBuf> {
    crate::prefs::GuiPrefs::default_path().and_then(|p| p.parent().map(|d| d.join("playlist-covers")))
}

/// Checks `source` and copies it into the covers folder, so the cover stays
/// when the original file moves. Returns the copy's path.
pub fn store_cover(source: &Path, id: &str) -> Result<PathBuf, String> {
    let dir = covers_dir().ok_or_else(|| tr("No settings folder to keep the image in.").to_owned())?;
    copy_cover(source, &dir, id, std::time::SystemTime::now())
}

fn copy_cover(source: &Path, dir: &Path, id: &str, now: std::time::SystemTime) -> Result<PathBuf, String> {
    let ext = source.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    if !IMAGE_EXTENSIONS.contains(&ext.as_str()) {
        return Err(tr("Pick a PNG, JPEG, WebP or GIF image.").to_owned());
    }
    match std::fs::metadata(source) {
        Ok(m) if m.is_file() && m.len() <= MAX_IMAGE_BYTES => {}
        Ok(m) if m.is_file() => return Err(tr("This image is too big (20 MB at most).").to_owned()),
        _ => return Err(tr("No image at this path.").to_owned()),
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    // A new name each time, so the artwork cache shows the new image.
    let stamp = now.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let safe: String = id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
    let target = dir.join(format!("{safe}-{stamp}.{ext}"));
    std::fs::copy(source, &target).map_err(|e| e.to_string())?;
    // Older covers of this playlist are no longer used.
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(&format!("{safe}-")) && entry.path() != target {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    Ok(target)
}

/// The thumbnails to draw for a custom cover file.
pub fn local_thumbnails(path: &str) -> Vec<Thumbnail> {
    vec![Thumbnail { url: format!("{LOCAL_PREFIX}{path}"), width: 0, height: 0 }]
}

/// Reads a `local:` thumbnail (custom covers); `None` for other URLs.
pub fn read_local(url: &str) -> Option<std::io::Result<Vec<u8>>> {
    let path = Path::new(url.strip_prefix(LOCAL_PREFIX)?);
    Some(match std::fs::metadata(path) {
        Ok(m) if m.len() > MAX_IMAGE_BYTES => Err(std::io::Error::other("image too big")),
        _ => std::fs::read(path),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_are_copied_and_replace_the_previous_one() {
        let dir = std::env::temp_dir().join(format!("gengfi-covers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("pic.PNG");
        std::fs::write(&src, b"png").unwrap();
        let store = dir.join("covers");
        let t = |s| std::time::UNIX_EPOCH + std::time::Duration::from_secs(s);
        let first = copy_cover(&src, &store, "PL/x", t(1)).unwrap();
        assert_eq!(first.file_name().unwrap(), "PLx-1.png");
        let second = copy_cover(&src, &store, "PL/x", t(2)).unwrap();
        assert!(second.exists() && !first.exists(), "the old copy is removed");
        let url = &local_thumbnails(&second.display().to_string())[0].url;
        assert_eq!(read_local(url).unwrap().unwrap(), b"png");
        assert!(read_local("https://example.com/a.jpg").is_none());
        assert!(copy_cover(&dir.join("notes.txt"), &store, "PLx", t(3)).is_err());
        assert!(copy_cover(&dir.join("missing.png"), &store, "PLx", t(3)).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
