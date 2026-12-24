//! Media cards (album / playlist / artist / track tiles), shelves and grids.

use crate::format;
use crate::i18n::tr;
use crate::nav::Route;
use crate::places::{Place, PlaceKind};
use crate::state::Loadable;
use crate::theme::{self, Icon, palette};
use crate::views::{Collection, Cx, Intent, PlayContext, enqueue_command, play_command};
use crate::widgets::{art, buttons, common};
use egui::{CornerRadius, CursorIcon, Rect, RichText, Sense, Ui, vec2};
use gengfi_model::{
    AlbumId, AlbumSummary, ArtistId, ArtistSummary, Command, EnqueuePosition, MediaItem, PlaylistId, PlaylistSummary,
    Thumbnail, Track,
};
use std::borrow::Cow;

/// What a card points to.
#[derive(Clone, Copy, Debug)]
pub enum CardTarget<'a> {
    Album(&'a AlbumId),
    Playlist(&'a PlaylistId),
    Artist(&'a ArtistId),
    Track(&'a Track),
}

/// Borrowed data needed to draw a card.
#[derive(Clone, Debug)]
pub struct CardData<'a> {
    pub thumbnails: &'a [Thumbnail],
    pub title: &'a str,
    pub subtitle: Cow<'a, str>,
    pub target: CardTarget<'a>,
}

impl<'a> CardData<'a> {
    /// Card for any media item.
    pub fn from_item(item: &'a MediaItem) -> Self {
        match item {
            MediaItem::Track(t) => Self::from_track(t),
            MediaItem::Album(a) => Self::from_album(a),
            MediaItem::Artist(a) => Self::from_artist(a),
            MediaItem::Playlist(p) => Self::from_playlist(p),
        }
    }

    pub fn from_track(t: &'a Track) -> Self {
        Self {
            thumbnails: &t.thumbnails,
            title: &t.title,
            subtitle: Cow::Owned(format::track_subtitle(t)),
            target: CardTarget::Track(t),
        }
    }

    pub fn from_album(a: &'a AlbumSummary) -> Self {
        Self {
            thumbnails: &a.thumbnails,
            title: &a.title,
            subtitle: Cow::Owned(format::album_subtitle(a)),
            target: CardTarget::Album(&a.id),
        }
    }

    pub fn from_artist(a: &'a ArtistSummary) -> Self {
        Self {
            thumbnails: &a.thumbnails,
            title: &a.name,
            subtitle: Cow::Borrowed(a.subtitle.as_deref().unwrap_or(tr("Artist"))),
            target: CardTarget::Artist(&a.id),
        }
    }

    pub fn from_playlist(p: &'a PlaylistSummary) -> Self {
        let subtitle = match (&p.subtitle, &p.author, p.track_count) {
            (Some(s), _, _) if !s.is_empty() => Cow::Borrowed(s.as_str()),
            (_, Some(a), Some(n)) => {
                Cow::Owned(format!("{a} • {}", format::count(u64::from(n), tr("track"), tr("tracks"))))
            }
            (_, Some(a), None) => Cow::Borrowed(a.as_str()),
            (_, None, Some(n)) => Cow::Owned(format::count(u64::from(n), tr("track"), tr("tracks"))),
            _ => Cow::Borrowed(tr("Playlist")),
        };
        Self { thumbnails: &p.thumbnails, title: &p.title, subtitle, target: CardTarget::Playlist(&p.id) }
    }

    /// What Home and the sidebar may keep of it.
    fn place(&self) -> Option<Place> {
        Place::of_card(self.target, self.title, self.thumbnails)
    }

    fn round(&self) -> bool {
        matches!(self.target, CardTarget::Artist(_))
    }
}

fn open(cx: &mut Cx<'_>, target: CardTarget<'_>) {
    match target {
        CardTarget::Album(id) => cx.navigate(Route::Album(id.clone())),
        CardTarget::Playlist(id) => cx.navigate(Route::Playlist(id.clone())),
        CardTarget::Artist(id) => cx.navigate(Route::Artist(id.clone())),
        CardTarget::Track(_) => {
            play(cx, target, false);
        }
    }
}

/// Plays the card, and remembers its album, playlist or artist for Home.
fn play_card(cx: &mut Cx<'_>, target: CardTarget<'_>, place: Option<&Place>, shuffle: bool) {
    if let Some(place) = place {
        cx.emit(Intent::Remember(place.clone()));
    }
    play(cx, target, shuffle);
}

/// The menu of an album, playlist or artist kept at hand.
pub fn place_menu(ui: &mut Ui, cx: &mut Cx<'_>, place: &Place) {
    let id = place.id.as_str();
    match place.kind {
        PlaceKind::Album => context_menu(ui, cx, CardTarget::Album(&id.into()), &place.title, Some(place)),
        PlaceKind::Playlist => context_menu(ui, cx, CardTarget::Playlist(&id.into()), &place.title, Some(place)),
        PlaceKind::Artist => context_menu(ui, cx, CardTarget::Artist(&id.into()), &place.title, Some(place)),
    }
}

fn play(cx: &mut Cx<'_>, target: CardTarget<'_>, shuffle: bool) -> Option<()> {
    let cmd = match target {
        CardTarget::Album(id) => Command::PlayAlbum { album_id: id.clone(), start_index: 0, shuffle },
        CardTarget::Playlist(id) => Command::PlayPlaylist { playlist_id: id.clone(), start_index: 0, shuffle },
        CardTarget::Artist(id) => Command::PlayArtist { artist_id: id.clone(), shuffle },
        CardTarget::Track(t) => play_command(PlayContext::Single, std::slice::from_ref(t), 0)?,
    };
    cx.command(cmd);
    Some(())
}

fn context_menu(ui: &mut Ui, cx: &mut Cx<'_>, target: CardTarget<'_>, title: &str, place: Option<&Place>) {
    if ui.button(tr("Play")).clicked() {
        play_card(cx, target, place, false);
    }
    match target {
        CardTarget::Track(t) => {
            if ui.button(tr("Play next")).clicked() {
                cx.command(enqueue_command(t, EnqueuePosition::Next));
            }
            if ui.button(tr("Add to queue")).clicked() {
                cx.command(enqueue_command(t, EnqueuePosition::End));
            }
            if ui.button(tr("Start radio")).clicked() {
                cx.command(Command::StartRadio { video_id: t.video_id.clone() });
            }
            let liked = cx.likes.status_of(t) == gengfi_model::LikeStatus::Like;
            if ui.button(if liked { tr("Remove from liked songs") } else { tr("Like") }).clicked() {
                cx.emit(Intent::ToggleLike(Box::new((*t).clone())));
            }
        }
        _ => {
            let whole = match target {
                CardTarget::Album(id) => Some(Collection::Album(id.clone())),
                CardTarget::Playlist(id) => Some(Collection::Playlist(id.clone())),
                CardTarget::Artist(_) | CardTarget::Track(_) => None,
            };
            if let Some(what) = whole {
                for (label, position) in
                    [(tr("Play next"), EnqueuePosition::Next), (tr("Add to queue"), EnqueuePosition::End)]
                {
                    if ui.button(label).clicked() {
                        cx.emit(Intent::Enqueue { what: what.clone(), position });
                    }
                }
            }
            if ui.button(tr("Shuffle play")).clicked() {
                play_card(cx, target, place, true);
            }
            if ui.button(tr("Open")).clicked() {
                open(cx, target);
            }
            if let Some(place) = place {
                crate::widgets::places::pin_entry(ui, cx, place);
            }
        }
    }
    if let CardTarget::Playlist(id) = target {
        playlist_menu(ui, cx, id, title);
    }
}

/// The entries of a playlist card: a blindtest, and for the user's playlists
/// rename, cover, hide and delete.
fn playlist_menu(ui: &mut Ui, cx: &mut Cx<'_>, id: &PlaylistId, title: &str) {
    use crate::views::playlist_edit::{EditKind, EditRequest};
    ui.separator();
    let request = |kind| EditRequest { kind, id: id.clone(), title: title.to_owned() };
    if ui.button(tr("Blindtest with this playlist")).clicked() {
        cx.emit(Intent::StartBlindtest(id.clone(), title.to_owned()));
    }
    if matches!(cx.my_playlists, Loadable::Idle) {
        cx.emit(Intent::LoadMyPlaylists);
    }
    if !cx.my_playlists.ready().is_some_and(|mine| mine.iter().any(|p| p.id == *id)) {
        return;
    }
    if ui.button(tr("Rename…")).clicked() {
        cx.emit(Intent::EditPlaylist(request(EditKind::Rename)));
    }
    if ui.button(tr("Custom cover…")).clicked() {
        cx.emit(Intent::EditPlaylist(request(EditKind::Image)));
    }
    let hidden = cx.prefs.hidden_playlists.iter().any(|h| h == id.as_str());
    if ui.button(if hidden { tr("Show in the library") } else { tr("Hide from the library") }).clicked() {
        cx.emit(Intent::HidePlaylist { id: id.as_str().to_owned(), hidden: !hidden });
    }
    if ui.button(RichText::new(tr("Delete…")).color(palette::danger())).clicked() {
        cx.emit(Intent::EditPlaylist(request(EditKind::Delete)));
    }
}

/// Height of a card of `width` points: the square artwork plus two text lines.
pub fn card_height(width: f32) -> f32 {
    width + 50.0
}

/// Draws one card of `width` points: the artwork tile with its title below.
/// No background (a faint one on hover in the Dark theme only).
pub fn card(ui: &mut Ui, cx: &mut Cx<'_>, data: &CardData<'_>, width: f32) {
    let (rect, response) = ui.allocate_exact_size(vec2(width, card_height(width)), Sense::click());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let art_rect = Rect::from_min_size(rect.min, vec2(width, width));
    let play_rect = Rect::from_center_size(art_rect.right_bottom() - vec2(28.0, 28.0), vec2(40.0, 40.0));
    // Registered after the card, so it wins the hit test inside its circle.
    let play_response = ui.interact(play_rect, response.id.with("play"), Sense::click());
    let hovered = response.hovered() || play_response.hovered();

    let p = palette::current();
    if hovered && !p.is_true_black() {
        ui.painter().rect_filled(
            rect.expand(8.0),
            CornerRadius::same(theme::radius_art().saturating_add(4)),
            p.surface,
        );
    }
    let radius = if data.round() { (width / 2.0).min(255.0) as u8 } else { theme::radius_art() };
    let t = ui.ctx().animate_bool_with_time(response.id, hovered, crate::custom::anim(0.16));
    art::paint_zoomed(ui, cx.art, art_rect, data.thumbnails, radius, data.title, 1.0 + 0.06 * t);
    if t > 0.0 {
        let size = crate::color::pop(t);
        let fill = if play_response.hovered() { p.accent_hover } else { p.accent };
        ui.painter().circle_filled(play_rect.center(), 20.0 * size, fill);
        common::paint_icon(ui, play_rect.center() + vec2(1.0, 0.0), Icon::Play, 15.0, p.on_accent.gamma_multiply(t));
    }
    let title_color = if hovered { p.text } else { crate::color::lerp(p.text_dim, p.text, 0.8) };
    let text_x = rect.left() + 1.0;
    let size = theme::size::BODY - 0.5;
    common::paint_elided(
        ui,
        egui::pos2(text_x, art_rect.bottom() + 17.0),
        data.title,
        theme::strong(size),
        title_color,
        width - 2.0,
    );
    common::paint_elided(
        ui,
        egui::pos2(text_x, art_rect.bottom() + 37.0),
        &data.subtitle,
        theme::regular(theme::size::SECONDARY),
        p.text_dim,
        width - 2.0,
    );

    if play_response.clicked() {
        play_card(cx, data.target, data.place().as_ref(), false);
    } else if response.clicked() {
        open(cx, data.target);
    }
    buttons::speak(&response, egui::Role::Button, data.title);
    buttons::speak(&play_response, egui::Role::Button, &format!("{}: {}", tr("Play"), data.title));
    response.on_hover_cursor(CursorIcon::PointingHand).context_menu(|ui| {
        context_menu(ui, cx, data.target, data.title, data.place().as_ref());
    });
    play_response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tr("Play"));
}

/// A row of cards scrolled with arrow buttons at its edges (and the wheel or
/// a touchpad), without a scroll bar: home shelves, artist sections.
pub fn shelf<'a>(
    ui: &mut Ui,
    cx: &mut Cx<'_>,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    cards: impl Iterator<Item = CardData<'a>>,
) {
    const CARD: f32 = 164.0;
    let anim_id = ui.make_persistent_id(("shelf-scroll", &id_salt));
    let now = ui.input(|i| i.time);
    let mut area = egui::ScrollArea::horizontal()
        .id_salt(("shelf", id_salt))
        .auto_shrink([false, true])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
    let glide: Option<ShelfGlide> = ui.data(|d| d.get_temp(anim_id));
    if let Some(g) = glide {
        let (x, done) = g.at(now);
        area = area.horizontal_scroll_offset(x);
        if done {
            ui.data_mut(|d| d.remove::<ShelfGlide>(anim_id));
        } else {
            ui.ctx().request_repaint();
        }
    }
    let out = area.show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 20.0;
            for data in cards {
                card(ui, cx, &data, CARD);
            }
            ui.add_space(8.0);
        });
        ui.add_space(10.0);
    });
    let view = out.inner_rect;
    let offset = out.state.clamped_offset().x;
    let max = (out.content_size.x - view.width()).max(0.0);
    let hovered = ui.rect_contains_pointer(view);
    // Centred on the artwork; a page is most of the visible width.
    let y = view.top() + CARD / 2.0;
    let page = (view.width() - CARD / 2.0).max(CARD);
    for (left, icon, label) in [(true, Icon::Back, tr("Scroll left")), (false, Icon::Forward, tr("Scroll right"))] {
        let can = if left { offset > 1.0 } else { offset < max - 1.0 };
        if !can {
            continue;
        }
        let x = if left { view.left() + 22.0 } else { view.right() - 22.0 };
        let rect = Rect::from_center_size(egui::pos2(x, y), vec2(36.0, 36.0));
        let response = ui.interact(rect, anim_id.with(left), Sense::click());
        let p = palette::current();
        let alpha = if response.hovered() {
            1.0
        } else if hovered {
            0.9
        } else {
            0.55
        };
        let fill = if response.hovered() { p.hover } else { p.raised };
        ui.painter().circle(
            rect.center(),
            18.0,
            fill.gamma_multiply(alpha).to_opaque(),
            egui::Stroke::new(1.0, p.hairline_strong.gamma_multiply(alpha)),
        );
        common::paint_icon(ui, rect.center(), icon, 13.0, p.text.gamma_multiply(alpha));
        let response = response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(label);
        buttons::speak(&response, egui::Role::Button, label);
        if response.clicked() {
            let to = if left { (offset - page).max(0.0) } else { (offset + page).min(max) };
            ui.data_mut(|d| d.insert_temp(anim_id, ShelfGlide { from: offset, to, start: now }));
            ui.ctx().request_repaint();
        }
    }
}

/// A shelf sliding to a new offset after an arrow click.
#[derive(Clone, Copy, Debug)]
struct ShelfGlide {
    from: f32,
    to: f32,
    start: f64,
}

impl ShelfGlide {
    const SECONDS: f64 = 0.28;

    /// The offset at `now`, and whether the slide is over (ease-out cubic).
    fn at(self, now: f64) -> (f32, bool) {
        let t = ((now - self.start) / Self::SECONDS).clamp(0.0, 1.0) as f32;
        let eased = 1.0 - (1.0 - t).powi(3);
        (self.from + (self.to - self.from) * eased, t >= 1.0)
    }
}

/// Number of columns and card width for a grid in `available` points.
pub fn grid_layout(available: f32, min_width: f32, gap: f32) -> (usize, f32) {
    let available = available.max(min_width);
    let cols = (((available + gap) / (min_width + gap)).floor() as usize).max(1);
    let width = (available - gap * (cols as f32 - 1.0)) / cols as f32;
    (cols, width)
}

/// A wrapping grid of cards. Rows outside the viewport only reserve space
/// (their card data is not even built).
pub fn grid<'a, T>(ui: &mut Ui, cx: &mut Cx<'_>, items: &'a [T], to_card: impl Fn(&'a T) -> CardData<'a>) {
    let gap = 22.0;
    let (cols, width) = grid_layout(ui.available_width(), 160.0, gap);
    let row_height = card_height(width);
    for row in items.chunks(cols) {
        ui.add_space(8.0);
        let (probe, _) = ui.allocate_exact_size(vec2(ui.available_width(), 0.0), Sense::hover());
        let row_rect = Rect::from_min_size(probe.min, vec2(probe.width(), row_height));
        if !ui.is_rect_visible(row_rect) {
            ui.add_space(row_height + 10.0);
            continue;
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for item in row {
                card(ui, cx, &to_card(item), width);
            }
        });
        ui.add_space(10.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the menu of a card asks for when `entry` is clicked.
    fn asked_from_the_menu(data: &CardData<'_>, entry: &str) -> Intent {
        let mut stage = crate::testing::Stage::new(vec2(500.0, 500.0));
        stage.my_playlists = Loadable::Ready(Vec::new());
        let mut draw = |ui: &mut Ui, cx: &mut Cx<'_>| card(ui, cx, data, 164.0);
        stage.frame(vec![], &mut draw);
        stage.right_click(data.title, &mut draw);
        stage.click(entry, &mut draw);
        assert_eq!(stage.intents.len(), 1);
        stage.intents.remove(0)
    }

    #[test]
    fn a_whole_album_or_playlist_can_be_queued() {
        let album = AlbumSummary { id: "MPREb_1".into(), title: "Discovery".into(), ..Default::default() };
        match asked_from_the_menu(&CardData::from_album(&album), "Play next") {
            Intent::Enqueue { what, position: EnqueuePosition::Next } => {
                assert_eq!(what, Collection::Album("MPREb_1".into()));
            }
            other => panic!("{other:?}"),
        }
        let playlist = PlaylistSummary { id: "PL1".into(), title: "Road trip".into(), ..Default::default() };
        match asked_from_the_menu(&CardData::from_playlist(&playlist), "Add to queue") {
            Intent::Enqueue { what, position: EnqueuePosition::End } => {
                assert_eq!(what, Collection::Playlist("PL1".into()));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn only_the_user_s_playlists_can_be_renamed_or_deleted() {
        let playlist = |id: &str| PlaylistSummary { id: id.into(), title: "Mix".into(), ..Default::default() };
        let menu = |id: &str, mine: Loadable<Vec<PlaylistSummary>>| {
            let playlist = playlist(id);
            let mut stage = crate::testing::Stage::new(vec2(500.0, 700.0));
            stage.my_playlists = mine;
            let mut draw = |ui: &mut Ui, cx: &mut Cx<'_>| card(ui, cx, &CardData::from_playlist(&playlist), 164.0);
            stage.frame(vec![], &mut draw);
            stage.right_click("Mix", &mut draw);
            stage
        };
        let mine = menu("PLmine", Loadable::Ready(vec![playlist("PLmine")]));
        assert!(mine.shows("Rename…") && mine.shows("Delete…") && mine.shows("Hide from the library"));
        let other = menu("RDother", Loadable::Ready(vec![playlist("PLmine")]));
        assert!(other.shows("Play next") && other.shows("Blindtest with this playlist"));
        for entry in ["Rename…", "Custom cover…", "Hide from the library", "Delete…"] {
            assert!(!other.shows(entry), "{entry} on a playlist of YouTube Music");
        }
        // Not known yet: asked for, once.
        let unknown = menu("PLmine", Loadable::Idle);
        assert!(!unknown.shows("Delete…"));
        assert!(unknown.intents.iter().any(|i| matches!(i, Intent::LoadMyPlaylists)));
        assert!(menu("PLmine", Loadable::Loading).intents.is_empty());
    }

    #[test]
    fn shelf_glide_eases_to_its_target() {
        let g = ShelfGlide { from: 0.0, to: 600.0, start: 10.0 };
        assert_eq!(g.at(10.0), (0.0, false));
        let (mid, done) = g.at(10.0 + ShelfGlide::SECONDS / 2.0);
        assert!(!done && mid > 300.0 && mid < 600.0, "eases out: {mid}");
        assert_eq!(g.at(11.0), (600.0, true));
    }

    #[test]
    fn grid_columns() {
        let (cols, width) = grid_layout(1000.0, 160.0, 20.0);
        assert_eq!(cols, 5);
        assert!((width * 5.0 + 80.0 - 1000.0).abs() < 0.01);
        assert_eq!(grid_layout(50.0, 160.0, 20.0).0, 1);
    }

    #[test]
    fn playlist_subtitles() {
        let p = PlaylistSummary { author: Some("Me".into()), track_count: Some(3), ..Default::default() };
        assert_eq!(CardData::from_playlist(&p).subtitle, "Me • 3 tracks");
        let bare = PlaylistSummary::default();
        assert_eq!(CardData::from_playlist(&bare).subtitle, "Playlist");
    }
}
