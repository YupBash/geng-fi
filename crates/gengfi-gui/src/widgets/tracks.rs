//! Track tables: artwork or number, title, clickable artists and album, like,
//! duration and an actions menu. Off-screen rows only reserve space, so long
//! lists stay cheap. Supports keyboard selection (Up/Down/Enter).

use crate::format;
use crate::i18n::{tr, trf};
use crate::messages;
use crate::nav::Route;
use crate::theme::{self, Icon, palette};
use crate::views::{Cx, Intent, ListKey, PlayContext, enqueue_command, play_command};
use crate::widgets::{art, buttons, common, eq};
use egui::{
    Align, CornerRadius, CursorIcon, Layout, Popup, Rect, RichText, Sense, Stroke, StrokeKind, Ui, UiBuilder, pos2,
    vec2,
};
use gengfi_model::{Command, EnqueuePosition, LikeStatus, Track};

/// Presentation options of a track table.
#[derive(Clone, Copy, Debug)]
pub struct TrackListOpts<'a> {
    pub context: PlayContext<'a>,
    /// Show the position number instead of the artwork (album pages).
    pub numbered: bool,
    /// Show the album column when there is room.
    pub show_album: bool,
    /// Receives keyboard navigation for the page.
    pub primary: bool,
}

impl<'a> TrackListOpts<'a> {
    /// Default options for `context` (artwork, album column, primary).
    pub fn new(context: PlayContext<'a>) -> Self {
        Self { context, numbered: false, show_album: true, primary: true }
    }
}

/// Applies a keyboard navigation key to a selection over `len` rows.
/// Returns the new selection and whether the selected row should be played.
pub fn apply_list_key(selected: Option<usize>, len: usize, key: ListKey) -> (Option<usize>, bool) {
    if len == 0 {
        return (None, false);
    }
    match key {
        ListKey::Down => (Some(selected.map_or(0, |i| (i + 1).min(len - 1))), false),
        ListKey::Up => (Some(selected.map_or(0, |i| i.saturating_sub(1))), false),
        ListKey::Activate => match selected {
            Some(i) if i < len => (Some(i), true),
            _ => (selected, false),
        },
    }
}

fn play_row(cx: &mut Cx<'_>, tracks: &[Track], index: usize, context: PlayContext<'_>) {
    if let Some(cmd) = play_command(context, tracks, index) {
        cx.command(cmd);
    }
}

/// The actions menu of a track (right click or "more" button).
pub fn track_menu(ui: &mut Ui, cx: &mut Cx<'_>, tracks: &[Track], index: usize, context: PlayContext<'_>) {
    let Some(track) = tracks.get(index) else {
        return;
    };
    if ui.button(tr("Play")).clicked() {
        play_row(cx, tracks, index, context);
    }
    if ui.button(tr("Play next")).clicked() {
        cx.command(enqueue_command(track, EnqueuePosition::Next));
    }
    if ui.button(tr("Add to queue")).clicked() {
        cx.command(enqueue_command(track, EnqueuePosition::Added));
    }
    track_actions(ui, cx, track, context);
}

/// The menu of the song playing (right click on it in the player bar):
/// `playlist` is the playlist it plays from, if any, to take it out of.
pub fn playing_menu(ui: &mut Ui, cx: &mut Cx<'_>, track: &Track, playlist: Option<&gengfi_model::PlaylistId>) {
    let context = match playlist {
        Some(id) => PlayContext::Playlist(id),
        None => PlayContext::Single,
    };
    track_actions(ui, cx, track, context);
}

/// Everything in a track's menu but playing it.
fn track_actions(ui: &mut Ui, cx: &mut Cx<'_>, track: &Track, context: PlayContext<'_>) {
    if cx.in_room && ui.button(tr("Propose to the room")).clicked() {
        cx.emit(Intent::Propose(Box::new(track.clone())));
        ui.close();
    }
    if ui.button(tr("Start radio")).clicked() {
        cx.command(Command::StartRadio { video_id: track.video_id.clone() });
    }
    // Opens on hover, like the desktop's own menus.
    ui.menu_button(tr("Add to playlist"), |ui| add_to_playlist_menu(ui, cx, track));
    // Liked songs are not edited like a playlist (the like toggle below does it).
    if let PlayContext::Playlist(playlist) | PlayContext::Sorted(playlist, _) = context
        && playlist.as_str() != gengfi_model::PlaylistId::LIKED_MUSIC
        && let Some(set_video_id) = &track.set_video_id
        && ui.button(tr("Remove from this playlist")).clicked()
    {
        cx.emit(Intent::RemoveFromPlaylist {
            playlist: playlist.clone(),
            item: gengfi_model::service::PlaylistItemRef {
                video_id: track.video_id.clone(),
                set_video_id: set_video_id.clone(),
            },
        });
        ui.close();
    }
    ui.separator();
    let liked = cx.likes.status_of(track) == LikeStatus::Like;
    if ui.button(if liked { tr("Remove from liked songs") } else { tr("Add to liked songs") }).clicked() {
        cx.emit(Intent::ToggleLike(Box::new(track.clone())));
    }
    if let Some((id, name)) = track.album.as_ref().and_then(|a| a.id.as_ref().map(|id| (id, &a.name)))
        && ui.button(trf("Go to album: {name}", &[("name", &(format::ellipsize(name, 28)).to_string())])).clicked()
    {
        cx.navigate(Route::Album(id.clone()));
    }
    for artist in track.artists.iter().filter(|a| a.id.is_some()).take(4) {
        if let Some(id) = &artist.id
            && ui
                .button(trf("Go to artist: {name}", &[("name", &(format::ellipsize(&artist.name, 28)).to_string())]))
                .clicked()
        {
            cx.navigate(Route::Artist(id.clone()));
        }
    }
    ui.separator();
    if ui.button(tr("Copy link")).clicked() {
        cx.emit(Intent::Copy(format!("https://music.youtube.com/watch?v={}", track.video_id)));
    }
    ui.separator();
    block_menu_items(ui, cx, track);
}

/// The submenu of "Add to playlist": a new playlist, then the user's playlists (scrolling).
fn add_to_playlist_menu(ui: &mut Ui, cx: &mut Cx<'_>, track: &Track) {
    use crate::state::Loadable;
    if matches!(cx.my_playlists, Loadable::Idle) {
        cx.emit(Intent::LoadMyPlaylists);
    }
    // A fixed width: a wide submenu can't open beside the menu and lands under it.
    ui.set_min_width(240.0);
    ui.set_max_width(280.0);
    let id = ui.make_persistent_id("new-playlist-name");
    let mut name: String = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    ui.horizontal(|ui| {
        let field = ui.add(egui::TextEdit::singleline(&mut name).hint_text(tr("New playlist")).desired_width(150.0));
        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let ok = !name.trim().is_empty();
        if (ui.add_enabled(ok, egui::Button::new(tr("Create"))).clicked() || (enter && ok)) && ok {
            cx.emit(Intent::NewPlaylistWith { title: name.trim().to_owned(), video_id: track.video_id.clone() });
            name.clear();
            ui.close();
        }
    });
    ui.data_mut(|d| d.insert_temp(id, name));
    ui.separator();
    match cx.my_playlists {
        Loadable::Idle | Loadable::Loading => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr("Loading…"));
            });
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
        }
        Loadable::Failed(e) => {
            ui.add(egui::Label::new(RichText::new(messages::error(e)).color(palette::text_dim())).wrap());
        }
        Loadable::Ready(list) if list.is_empty() => {
            ui.label(RichText::new(tr("No playlists yet")).color(palette::text_dim()));
        }
        Loadable::Ready(list) => {
            let list = list.clone();
            egui::ScrollArea::vertical().max_height(320.0).max_width(280.0).show(ui, |ui| {
                for p in &list {
                    if ui.button(format::ellipsize(&p.title, 40)).clicked() {
                        cx.emit(Intent::AddToPlaylist {
                            playlist: p.id.clone(),
                            title: p.title.clone(),
                            video_id: track.video_id.clone(),
                        });
                        ui.close();
                    }
                }
            });
        }
    }
}

/// "Don't play this track / artist" entries (track menus, queue, player bar).
pub fn block_menu_items(ui: &mut Ui, cx: &mut Cx<'_>, track: &Track) {
    if ui.button(tr("Don't play this track")).on_hover_text(tr("Skipped in radio, autoplay and collections")).clicked()
    {
        cx.command(Command::Block {
            target: gengfi_model::BlockTarget::Track {
                video_id: track.video_id.clone(),
                title: track.title.clone(),
                artist: track.artist_line(),
            },
        });
        ui.close();
    }
    if let Some(artist) = track.artists.first()
        && ui
            .button(trf("Don't play {name}", &[("name", &(format::ellipsize(&artist.name, 28)).to_string())]))
            .clicked()
    {
        cx.command(Command::Block {
            target: gengfi_model::BlockTarget::Artist { id: artist.id.clone(), name: artist.name.clone() },
        });
        ui.close();
    }
}

/// Draws a track table. `selected` is the page's keyboard selection.
pub fn track_list(
    ui: &mut Ui,
    cx: &mut Cx<'_>,
    tracks: &[Track],
    opts: TrackListOpts<'_>,
    selected: &mut Option<usize>,
) {
    let mut scroll_to_selection = false;
    if opts.primary
        && let Some(key) = cx.list_key.take()
    {
        let (sel, play) = apply_list_key(*selected, tracks.len(), key);
        *selected = sel;
        scroll_to_selection = true;
        if play && let Some(i) = sel {
            play_row(cx, tracks, i, opts.context);
        }
    }
    // Rows touch; hairlines separate them. Only those in sight are made: a
    // playlist may have thousands.
    let height = crate::custom::density().row_height();
    let size = vec2(ui.available_width(), height * tracks.len() as f32);
    let (list, whole) = ui.allocate_exact_size(size, Sense::hover());
    let row_rect =
        |index: usize| Rect::from_min_size(list.min + vec2(0.0, height * index as f32), vec2(list.width(), height));
    if scroll_to_selection && let Some(index) = *selected {
        ui.scroll_to_rect(row_rect(index), None);
    }
    // Its own id: two lists of a page may hold the same songs.
    let id = whole.id;
    for index in rows_in_sight(list, ui.clip_rect(), height, tracks.len()) {
        let track = &tracks[index];
        let rect = row_rect(index);
        let response = ui.interact(rect, id.with(index), Sense::click());
        let is_selected = *selected == Some(index);
        row(ui, cx, tracks, index, track, rect, &response, is_selected, opts);
        let name = format!("{}, {}", track.title, format::track_subtitle(track));
        buttons::speak_toggle(&response, egui::Role::ListItem, is_selected, &name);
        if response.clicked() {
            *selected = Some(index);
        }
        if response.double_clicked() {
            play_row(cx, tracks, index, opts.context);
        }
        response.context_menu(|ui| track_menu(ui, cx, tracks, index, opts.context));
    }
}

/// The rows of a list drawn in `list` that `clip` lets see.
fn rows_in_sight(list: Rect, clip: Rect, height: f32, count: usize) -> std::ops::Range<usize> {
    let first = ((clip.top() - list.top()) / height).floor().max(0.0) as usize;
    let last = ((clip.bottom() - list.top()) / height).ceil().max(0.0) as usize;
    first.min(count)..last.min(count)
}

#[allow(clippy::too_many_arguments)]
fn row(
    ui: &mut Ui,
    cx: &mut Cx<'_>,
    tracks: &[Track],
    index: usize,
    track: &Track,
    rect: Rect,
    response: &egui::Response,
    is_selected: bool,
    opts: TrackListOpts<'_>,
) {
    let hovered = response.hovered() || response.contains_pointer();
    let current = cx.is_current(&track.video_id);
    let painter = ui.painter().clone();
    let p = palette::current();
    if is_selected {
        painter.rect_filled(rect, theme::radius_control(), p.active);
    } else if hovered {
        painter.rect_filled(rect, theme::radius_control(), p.hover);
    } else {
        painter.hline(rect.shrink2(vec2(theme::space::S, 0.0)).x_range(), rect.bottom(), Stroke::new(1.0, p.hairline));
    }
    buttons::focus_ring(ui, response, rect.shrink(3.0), theme::radius_control());
    let dim = !track.available;
    let title_color = if current {
        p.accent
    } else if dim {
        p.text_faint
    } else {
        p.text
    };
    let playing = current && cx.player.is_playing() && cx.visible;

    // Leading cell: number or artwork; play icon on hover, equalizer on the current track.
    let lead = Rect::from_min_size(pos2(rect.left() + 10.0, rect.center().y - 16.0), vec2(32.0, 32.0));
    let lead_response = ui.interact(lead, response.id.with("lead"), Sense::click());
    let eq_rect = Rect::from_center_size(lead.center(), vec2(12.0, 11.0));
    if opts.numbered {
        if hovered {
            common::paint_icon(ui, lead.center(), Icon::Play, 13.0, p.text);
        } else if current {
            eq::show(ui, eq_rect, p.accent, playing);
        } else {
            painter.text(
                lead.center(),
                egui::Align2::CENTER_CENTER,
                (index + 1).to_string(),
                theme::regular(theme::size::SECONDARY),
                p.text_dim,
            );
        }
    } else {
        art::paint(ui, cx.art, lead, &track.thumbnails, 4, &track.title);
        if hovered || current {
            painter.rect_filled(lead, CornerRadius::same(4), egui::Color32::from_black_alpha(150));
            if hovered {
                common::paint_icon(ui, lead.center(), Icon::Play, 13.0, p.text);
            } else {
                eq::show(ui, eq_rect, p.accent, playing);
            }
        }
    }
    if lead_response.clicked() {
        play_row(cx, tracks, index, opts.context);
    }
    buttons::speak(&lead_response, egui::Role::Button, &format!("{}: {}", tr("Play"), track.title));
    lead_response.on_hover_cursor(CursorIcon::PointingHand);

    // Right side: more, duration, like.
    let more_rect = Rect::from_center_size(pos2(rect.right() - 24.0, rect.center().y), vec2(32.0, 32.0));
    let duration_right = more_rect.left() - 8.0;
    let like_rect = Rect::from_center_size(pos2(duration_right - 70.0, rect.center().y), vec2(32.0, 32.0));
    // YouTube leaves the duration out of some lists: nothing rather than dashes.
    if track.duration_ms.is_some() {
        painter.text(
            pos2(duration_right, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            format::duration(track.duration_ms),
            theme::regular(theme::size::SECONDARY),
            p.text_dim,
        );
    }

    let liked = cx.likes.status_of(track) == LikeStatus::Like;
    let like_response = ui.interact(like_rect, response.id.with("like"), Sense::click());
    if hovered || liked {
        let (icon, color) = if liked {
            (Icon::HeartFilled, p.text)
        } else if like_response.hovered() {
            (Icon::Heart, palette::text())
        } else {
            (Icon::Heart, palette::text_dim())
        };
        common::paint_icon(ui, like_rect.center(), icon, 15.0, color);
    }
    if like_response.clicked() {
        cx.emit(Intent::ToggleLike(Box::new(track.clone())));
    }
    let like_tip = if liked { tr("Unlike") } else { tr("Like") };
    buttons::speak(&like_response, egui::Role::Button, like_tip);
    like_response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(like_tip);

    let more_response = ui.interact(more_rect, response.id.with("more"), Sense::click());
    if hovered || Popup::is_id_open(ui.ctx(), Popup::default_response_id(&more_response)) {
        let color = if more_response.hovered() { palette::text() } else { palette::text_dim() };
        common::paint_icon(ui, more_rect.center(), Icon::More, 16.0, color);
    }
    buttons::speak(&more_response, egui::Role::Button, tr("More actions"));
    Popup::menu(&more_response).show(|ui| {
        ui.set_min_width(220.0);
        track_menu(ui, cx, tracks, index, opts.context);
    });

    // Text columns.
    let text_left = lead.right() + 14.0;
    let text_top = rect.center().y - 9.0;
    let text_right = like_rect.left() - 10.0;
    let show_album = opts.show_album && rect.width() > 720.0 && track.album.is_some();
    let album_width = if show_album { ((text_right - text_left) * 0.34).min(300.0) } else { 0.0 };
    let main_width = (text_right - text_left - album_width - if show_album { 16.0 } else { 0.0 }).max(40.0);

    let title_rect = common::paint_elided(
        ui,
        pos2(text_left, text_top),
        &track.title,
        theme::regular(theme::size::LABEL),
        title_color,
        main_width,
    );
    if track.explicit {
        let badge = Rect::from_min_size(pos2(title_rect.right() + 6.0, title_rect.center().y - 7.0), vec2(14.0, 14.0));
        if badge.right() < text_left + main_width {
            painter.rect_stroke(badge, CornerRadius::same(3), Stroke::new(1.0, p.text_faint), StrokeKind::Inside);
            painter.text(badge.center(), egui::Align2::CENTER_CENTER, "E", theme::strong(9.0), p.text_dim);
        }
    }

    // Artists line: each artist with an id is a link.
    let line_rect = Rect::from_min_size(pos2(text_left, rect.center().y + 1.0), vec2(main_width, 18.0));
    artist_links(ui, cx, track, line_rect, response.id.with("artists"));

    if show_album && let Some(album) = &track.album {
        let album_rect =
            Rect::from_min_size(pos2(text_right - album_width, rect.center().y - 10.0), vec2(album_width, 20.0));
        let album_rect = album_rect.translate(vec2(0.0, 1.0));
        let mut child =
            ui.new_child(UiBuilder::new().max_rect(album_rect).layout(Layout::left_to_right(Align::Center)));
        child.set_clip_rect(album_rect.intersect(ui.clip_rect()));
        let text = RichText::new(&album.name).font(theme::regular(theme::size::SECONDARY)).color(p.text_dim);
        match &album.id {
            Some(id) => {
                let r = child.add(egui::Label::new(text).truncate().sense(Sense::click()));
                if r.clicked() {
                    cx.navigate(Route::Album(id.clone()));
                }
                r.on_hover_cursor(CursorIcon::PointingHand);
            }
            None => {
                child.add(egui::Label::new(text).truncate());
            }
        }
    }
}

/// Paints the comma-separated artist names of `track` in `rect`, linking the
/// ones that have an id to their artist page.
pub fn artist_links(ui: &mut Ui, cx: &mut Cx<'_>, track: &Track, rect: Rect, id: egui::Id) {
    let font = theme::regular(theme::size::SECONDARY);
    if track.artists.is_empty() {
        let sub = format::track_subtitle(track);
        common::paint_elided(ui, pos2(rect.left(), rect.center().y), &sub, font, palette::text_dim(), rect.width());
        return;
    }
    let mut child =
        ui.new_child(UiBuilder::new().max_rect(rect).layout(Layout::left_to_right(Align::Center)).id_salt(id));
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    child.spacing_mut().item_spacing.x = 0.0;
    for (i, artist) in track.artists.iter().enumerate() {
        // The last one that fits is cut with an ellipsis.
        if child.available_width() < 16.0 {
            break;
        }
        if i > 0 {
            child.label(RichText::new(", ").font(font.clone()).color(palette::text_dim()));
        }
        let text = RichText::new(&artist.name).font(font.clone()).color(palette::text_dim());
        match &artist.id {
            Some(artist_id) => {
                let r = child.add(egui::Label::new(text).truncate().sense(Sense::click()));
                if r.hovered() {
                    child.painter().hline(
                        r.rect.x_range(),
                        r.rect.bottom() - 1.0,
                        egui::Stroke::new(1.0, palette::text()),
                    );
                }
                if r.clicked() {
                    cx.navigate(Route::Artist(artist_id.clone()));
                }
                r.on_hover_cursor(CursorIcon::PointingHand);
            }
            None => {
                child.add(egui::Label::new(text).truncate());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_rows_in_sight_are_drawn() {
        let list = Rect::from_min_size(pos2(0.0, 100.0), vec2(500.0, 56.0 * 5000.0));
        let see = |top: f32| rows_in_sight(list, Rect::from_min_size(pos2(0.0, top), vec2(500.0, 560.0)), 56.0, 5000);
        assert_eq!(see(0.0), 0..9, "the start, under a header");
        assert_eq!(see(100.0 + 56.0 * 100.5), 100..111);
        assert_eq!(see(100.0 + 56.0 * 4995.0), 4995..5000, "the end");
        assert!(see(-5000.0).is_empty() && see(1e7).is_empty());
    }

    #[test]
    fn keyboard_selection() {
        assert_eq!(apply_list_key(None, 0, ListKey::Down), (None, false));
        assert_eq!(apply_list_key(None, 3, ListKey::Down), (Some(0), false));
        assert_eq!(apply_list_key(Some(2), 3, ListKey::Down), (Some(2), false));
        assert_eq!(apply_list_key(Some(0), 3, ListKey::Up), (Some(0), false));
        assert_eq!(apply_list_key(Some(2), 3, ListKey::Up), (Some(1), false));
        assert_eq!(apply_list_key(Some(1), 3, ListKey::Activate), (Some(1), true));
        assert_eq!(apply_list_key(None, 3, ListKey::Activate), (None, false));
        assert_eq!(apply_list_key(Some(7), 3, ListKey::Activate), (Some(7), false));
    }
}
