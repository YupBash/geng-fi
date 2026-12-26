//! What can be done with a playlist: its menu, the sheets to name or delete
//! one, and the choice of a playlist to add a song to.

use super::{PAD, pages::big_button, pages::pill, text_line};
use crate::app::{DIM, Loadable, MobileApp, RAISED, Sheet, TEXT};
use crate::i18n::tr;
use crate::icons::{self, Icon};
use crate::playlists::{MAX_TITLE, Target};
use egui::{Color32, FontId, Rect, RichText, Sense, Ui, pos2, vec2};
use gengfi_model::{PlaylistId, Track};

/// The heights of the playlist shown at the top, and of a line.
const HEAD: f32 = 70.0;
const LINE: f32 = 54.0;
const RED: Color32 = Color32::from_rgb(0xFF, 0x7A, 0x7A);

/// What the sheet asking for a name is for.
#[derive(Clone, Debug)]
pub enum Naming {
    Rename(Target),
    /// A new playlist, with a song in it or empty.
    New(Option<Box<Track>>),
}

#[derive(Clone, Copy)]
enum Entry {
    Pin,
    Unpin,
    Rename,
    Cover,
    OriginalCover,
    Delete,
}

fn entries(app: &MobileApp, id: &PlaylistId) -> Vec<Entry> {
    let mut all = vec![if app.mine.is_pinned(id) { Entry::Unpin } else { Entry::Pin }];
    let editable = app.can_edit(id);
    if editable {
        all.push(Entry::Rename);
    }
    all.push(Entry::Cover);
    if app.mine.cover(id).is_some() {
        all.push(Entry::OriginalCover);
    }
    if editable {
        all.push(Entry::Delete);
    }
    all
}

/// The height of the menu, its handle included.
pub fn height(app: &MobileApp, target: &Target) -> f32 {
    26.0 + HEAD + LINE * entries(app, &target.id).len() as f32 + 20.0
}

/// The menu; true once it is to be closed.
pub fn body(ui: &mut Ui, app: &mut MobileApp, target: &Target) -> bool {
    ui.spacing_mut().item_spacing.y = 0.0;
    let width = ui.available_width();
    let (head, _) = ui.allocate_exact_size(vec2(width, HEAD), Sense::hover());
    let art = Rect::from_min_size(head.min + vec2(24.0, 4.0), vec2(48.0, 48.0));
    app.art.paint(ui, &app.net, art, app.mine.cover(&target.id).unwrap_or(&target.thumbnails), 6.0);
    let x = art.max.x + 14.0;
    text_line(ui, pos2(x, art.center().y - 10.0), &target.title, 16.5, TEXT, head.max.x - x - 24.0);
    let mut close = false;
    for entry in entries(app, &target.id) {
        let label = match entry {
            Entry::Pin => tr("Pin"),
            Entry::Unpin => tr("Unpin"),
            Entry::Rename => tr("Rename"),
            Entry::Cover => tr("Choose a picture"),
            Entry::OriginalCover => tr("Use the original cover"),
            Entry::Delete => tr("Delete"),
        };
        let color = if matches!(entry, Entry::Delete) { RED } else { TEXT };
        let (rect, r) = ui.allocate_exact_size(vec2(width, LINE), Sense::click());
        if r.is_pointer_button_down_on() {
            ui.painter().rect_filled(rect, 0.0, Color32::from_white_alpha(10));
        }
        text_line(ui, pos2(rect.min.x + 24.0, rect.center().y - 10.0), label, 16.0, color, width - 48.0);
        if r.clicked() {
            close = act(app, target, entry);
        }
    }
    close
}

/// True when the menu is done, false when another sheet took its place.
fn act(app: &mut MobileApp, target: &Target, entry: Entry) -> bool {
    match entry {
        Entry::Pin if !app.mine.toggle_pin(target) => app.toast(tr("Too many pins: unpin a playlist first.")),
        Entry::Pin => app.toast(tr("Pinned to Home and Library")),
        Entry::Unpin => {
            app.mine.toggle_pin(target);
            app.toast(tr("Unpinned"));
        }
        Entry::Rename => {
            app.name_draft.clone_from(&target.title);
            app.open_sheet(Sheet::NamePlaylist(Naming::Rename(target.clone())));
            return false;
        }
        Entry::Cover => app.pick_cover(&target.id),
        Entry::OriginalCover => app.mine.clear_cover(&target.id),
        Entry::Delete => {
            app.open_sheet(Sheet::DeletePlaylist(target.clone()));
            return false;
        }
    }
    true
}

/// Asks for the name of a playlist; true once done. The field is at the top
/// of a tall sheet: the keyboard covers the bottom of the screen.
pub fn name_body(ui: &mut Ui, app: &mut MobileApp, naming: &Naming) -> bool {
    let (title, button) = match naming {
        Naming::Rename(_) => (tr("Rename the playlist"), tr("Rename")),
        Naming::New(_) => (tr("New playlist"), tr("Create")),
    };
    super::player::sheet_title(ui, title);
    let mut entered = false;
    super::padded(ui, |ui| {
        let edit = egui::TextEdit::singleline(&mut app.name_draft)
            .id_salt("playlist-name")
            .char_limit(MAX_TITLE)
            .hint_text(RichText::new(tr("Name")).color(DIM))
            .font(FontId::proportional(17.0))
            .margin(egui::Margin::symmetric(16, 13))
            .background_color(RAISED)
            .desired_width(f32::INFINITY);
        let field = ui.add(edit);
        // The keyboard comes with the sheet, once.
        let asked = field.id.with("asked");
        if ui.data(|d| d.get_temp(asked)) != Some(app.sheet_at) {
            ui.data_mut(|d| d.insert_temp(asked, app.sheet_at));
            field.request_focus();
        }
        entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    });
    let name = app.name_draft.trim().to_owned();
    let changed = !matches!(naming, Naming::Rename(target) if target.title == name);
    ui.add_space(6.0);
    if !(big_button(ui, button).clicked() || entered) || name.is_empty() {
        return false;
    }
    match naming {
        Naming::Rename(target) if changed => app.rename_playlist(&target.id, name),
        Naming::Rename(_) => {}
        Naming::New(song) => app.create_playlist(name, song.as_ref().map(|t| t.video_id.clone())),
    }
    true
}

/// Asks before deleting; true once answered.
pub fn delete_body(ui: &mut Ui, app: &mut MobileApp, target: &Target) -> bool {
    super::player::sheet_title(ui, tr("Delete the playlist?"));
    let mut done = false;
    egui::Frame::new().inner_margin(egui::Margin::symmetric(24, 0)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let text = tr("“{title}” will be deleted from your YouTube Music account. This can't be undone.");
        ui.label(RichText::new(text.replace("{title}", &target.title)).color(DIM));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let delete = egui::Button::new(RichText::new(tr("Delete")).strong().color(Color32::BLACK))
                .fill(RED)
                .corner_radius(22.0)
                .min_size(vec2(0.0, 44.0));
            if ui.add(delete).clicked() {
                app.delete_playlist(&target.id, target.title.clone());
                done = true;
            }
            done |= pill(ui, tr("Cancel"), false).clicked();
        });
    });
    done
}

/// The playlists a song can go to; true once one was chosen.
pub fn add_body(ui: &mut Ui, app: &mut MobileApp, track: &Track) -> bool {
    super::player::sheet_title(ui, tr("Add to a playlist"));
    if big_button(ui, tr("New playlist")).clicked() {
        app.name_draft.clear();
        app.open_sheet(Sheet::NamePlaylist(Naming::New(Some(Box::new(track.clone())))));
        return false;
    }
    ui.add_space(6.0);
    let list = match app.playlists.clone() {
        Loadable::Ready(list) => list,
        Loadable::Failed(e) => {
            if super::failure(ui, &e) {
                app.load_playlists();
            }
            return false;
        }
        _ => {
            super::loading(ui);
            return false;
        }
    };
    let mut chosen = false;
    let area = ui.available_rect_before_wrap();
    let step = super::touch_scroll(ui, "add-scroll", area);
    let out = egui::ScrollArea::vertical()
        .id_salt("add-to")
        .animated(step == 0.0)
        .auto_shrink([false, false])
        .scroll_source(egui::scroll_area::ScrollSource {
            drag: egui::scroll_area::DragScroll::Never,
            ..Default::default()
        })
        .show(ui, |ui| {
            if step != 0.0 {
                ui.scroll_with_delta_animation(vec2(0.0, step), egui::style::ScrollAnimation::none());
            }
            for p in list.iter().filter(|p| p.id.as_str() != PlaylistId::LIKED_MUSIC) {
                let thumbs = app.mine.cover(&p.id).unwrap_or(&p.thumbnails).to_vec();
                let sub = p.subtitle.clone().unwrap_or_default();
                if super::row(ui, app, &thumbs, &p.title, &sub, false, false).clicked() {
                    app.add_song(&p.id, p.title.clone(), track.video_id.clone());
                    chosen = true;
                }
            }
            ui.add_space(PAD);
        });
    super::touch_scrolled(ui, "add-scroll", area, out.state.clamped_offset().y);
    chosen
}

/// The dots that open a playlist's menu, in `rect`.
pub fn dots(ui: &Ui, rect: Rect, r: &egui::Response) {
    if r.is_pointer_button_down_on() {
        ui.painter().circle_filled(rect.center(), 20.0, Color32::from_white_alpha(18));
    }
    icons::paint(ui.painter(), Rect::from_center_size(rect.center(), vec2(24.0, 24.0)), Icon::More, DIM);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Detail, DetailKey, LibTab, Screen};
    use crate::net::Msg;
    use crate::playlists::Change;
    use crate::testing::{Phone, song};
    use gengfi_model::PlaylistSummary;
    use gengfi_model::service::{AuthStatus, PlaylistItemRef};
    use std::sync::Arc;

    fn summary(id: &str, title: &str) -> PlaylistSummary {
        PlaylistSummary { id: id.into(), title: title.into(), ..Default::default() }
    }

    /// The library of a signed-in user, with two playlists.
    fn library() -> Phone {
        let mut phone = Phone::new();
        // Each test its own pins.
        let home = std::env::temp_dir().join(format!("geng-fi-menu-{:?}", std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        phone.app.mine = crate::playlists::Mine::load(&home);
        phone.app.auth = Some(AuthStatus { signed_in: true, ..Default::default() });
        phone.app.playlists = Loadable::Ready(Arc::new(vec![summary("PL1", "Road trip"), summary("PL2", "Sleep")]));
        phone.app.lib_tab = LibTab::Playlists;
        phone.app.go(Screen::Library);
        phone.frame(vec![]);
        phone
    }

    fn menu(phone: &mut Phone, title: &str) {
        phone.hold(phone.place(title).center());
        phone.frame(vec![]);
    }

    fn open(phone: &mut Phone, id: &str, title: &str, editable: bool) {
        let key = DetailKey::Playlist(id.into());
        phone.app.go(Screen::Detail(key.clone()));
        let mut track = song("v1", "Aerials");
        track.set_video_id = Some("S1".into());
        let detail = Detail { title: title.into(), tracks: vec![track], editable, ..Default::default() };
        phone.app.net.answer(Msg::Detail { key, result: Ok(detail) });
        phone.frame(vec![]);
    }

    fn done(phone: &mut Phone, id: &str, change: Change) {
        phone.app.net.answer(Msg::PlaylistChanged(Ok((id.into(), change))));
        phone.frame(vec![]);
    }

    #[test]
    fn a_pinned_playlist_shows_on_home_and_first_in_the_library() {
        let mut phone = library();
        menu(&mut phone, "Sleep");
        phone.tap_text("Pin");
        assert!(phone.app.sheet.is_none());
        assert!(phone.reads("Pinned"));
        assert!(phone.place("Sleep").top() < phone.place("Road trip").top());
        assert_eq!(phone.texts().iter().filter(|t| **t == "Sleep").count(), 1, "not twice");
        phone.app.go(Screen::Home);
        phone.frame(vec![]);
        assert!(phone.reads("Pinned") && phone.reads("Sleep"));
        menu(&mut phone, "Sleep");
        phone.tap_text("Unpin");
        assert!(!phone.reads("Pinned"));
    }

    #[test]
    fn renaming_shows_everywhere_once_done() {
        let mut phone = library();
        menu(&mut phone, "Sleep");
        phone.tap_text("Pin");
        menu(&mut phone, "Sleep");
        phone.tap_text("Rename");
        phone.frame(vec![]);
        assert_eq!(phone.app.name_draft, "Sleep");
        // What the keyboard types goes to the field without a tap.
        phone.frame(vec![egui::Event::Text(" well".into())]);
        assert_eq!(phone.app.name_draft, "Sleep well");
        phone.tap_text("Rename");
        assert!(phone.app.sheet.is_none());
        assert!(phone.reads("Sleep"), "until YouTube Music did it");
        done(&mut phone, "PL2", Change::Renamed("Sleep well".into()));
        assert!(phone.reads("Sleep well") && !phone.reads("Sleep"), "{:?}", phone.texts());
    }

    #[test]
    fn deleting_asks_first_and_leaves_the_page() {
        let mut phone = library();
        open(&mut phone, "PL1", "Road trip", true);
        phone.app.playlist_menu(Target { id: "PL1".into(), title: "Road trip".into(), thumbnails: vec![] });
        phone.frame(vec![]);
        phone.frame(vec![]);
        phone.tap_text("Delete");
        phone.frame(vec![]);
        assert!(phone.reads("Delete the playlist?"));
        phone.tap_text("Cancel");
        assert!(phone.app.sheet.is_none() && phone.reads("Aerials"));
        done(&mut phone, "PL1", Change::Deleted("Road trip".into()));
        assert_eq!(phone.app.screen(), &Screen::Library);
        assert!(!phone.reads("Road trip") && phone.reads("Sleep"));
    }

    #[test]
    fn someone_else_s_playlist_can_be_pinned_but_not_renamed() {
        let mut phone = library();
        open(&mut phone, "PL9", "Top 50", false);
        phone.app.playlist_menu(Target { id: "PL9".into(), title: "Top 50".into(), thumbnails: vec![] });
        phone.frame(vec![]);
        phone.frame(vec![]);
        assert!(phone.reads("Pin") && phone.reads("Choose a picture"));
        assert!(!phone.reads("Rename") && !phone.reads("Delete"));
    }

    #[test]
    fn a_song_goes_to_a_playlist_and_out_of_it() {
        let mut phone = library();
        open(&mut phone, "PL1", "Road trip", true);
        menu(&mut phone, "Aerials");
        phone.tap_text("Add to a playlist");
        phone.frame(vec![]);
        phone.frame(vec![]);
        assert!(phone.reads("New playlist"), "{:?}", phone.texts());
        phone.tap_text("Sleep");
        assert!(phone.app.sheet.is_none());
        menu(&mut phone, "Aerials");
        phone.tap_text("Remove from this playlist");
        let item = PlaylistItemRef { video_id: "v1".into(), set_video_id: "S1".into() };
        done(&mut phone, "PL1", Change::Removed(item));
        assert!(!phone.reads("Aerials"));
    }

    #[test]
    fn a_new_playlist_comes_first_in_the_library() {
        let mut phone = library();
        phone.tap_text("New playlist");
        phone.frame(vec![]);
        phone.frame(vec![egui::Event::Text("Gym".into())]);
        phone.tap_text("Create");
        assert!(phone.app.sheet.is_none());
        done(&mut phone, "PL3", Change::Created("Gym".into()));
        assert!(phone.place("Gym").top() < phone.place("Road trip").top());
    }
}
