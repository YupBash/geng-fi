//! Media cards (album / playlist / artist / track tiles), shelves and grids.

use crate::format;
use crate::nav::Route;
use crate::theme::{self, Icon, palette};
use crate::views::{Cx, PlayContext, enqueue_command, play_command};
use crate::widgets::{art, common};
use egui::{Align2, CornerRadius, CursorIcon, Rect, Sense, Ui, vec2};
use legato_model::{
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
            subtitle: Cow::Borrowed(a.subtitle.as_deref().unwrap_or("Artist")),
            target: CardTarget::Artist(&a.id),
        }
    }

    pub fn from_playlist(p: &'a PlaylistSummary) -> Self {
        let subtitle = match (&p.subtitle, &p.author, p.track_count) {
            (Some(s), _, _) if !s.is_empty() => Cow::Borrowed(s.as_str()),
            (_, Some(a), Some(n)) => Cow::Owned(format!("{a} • {}", format::count(u64::from(n), "track", "tracks"))),
            (_, Some(a), None) => Cow::Borrowed(a.as_str()),
            (_, None, Some(n)) => Cow::Owned(format::count(u64::from(n), "track", "tracks")),
            _ => Cow::Borrowed("Playlist"),
        };
        Self { thumbnails: &p.thumbnails, title: &p.title, subtitle, target: CardTarget::Playlist(&p.id) }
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

fn context_menu(ui: &mut Ui, cx: &mut Cx<'_>, target: CardTarget<'_>) {
    if ui.button("Play").clicked() {
        play(cx, target, false);
    }
    match target {
        CardTarget::Track(t) => {
            if ui.button("Play next").clicked() {
                cx.command(enqueue_command(t, EnqueuePosition::Next));
            }
            if ui.button("Add to queue").clicked() {
                cx.command(enqueue_command(t, EnqueuePosition::End));
            }
            if ui.button("Start radio").clicked() {
                cx.command(Command::StartRadio { video_id: t.video_id.clone() });
            }
            let liked = cx.likes.status_of(t) == legato_model::LikeStatus::Like;
            if ui.button(if liked { "Remove from liked songs" } else { "Like" }).clicked() {
                cx.emit(crate::views::Intent::ToggleLike(Box::new((*t).clone())));
            }
        }
        _ => {
            if ui.button("Shuffle play").clicked() {
                play(cx, target, true);
            }
            if ui.button("Open").clicked() {
                open(cx, target);
            }
        }
    }
}

/// Draws one card of `width` points (art square + two text lines).
pub fn card(ui: &mut Ui, cx: &mut Cx<'_>, data: &CardData<'_>, width: f32) {
    let height = width + 54.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let art_rect = Rect::from_min_size(rect.min, vec2(width, width));
    let play_rect = Rect::from_center_size(art_rect.right_bottom() - vec2(30.0, 30.0), vec2(42.0, 42.0));
    // Registered after the card, so it wins the hit test inside its circle.
    let play_response = ui.interact(play_rect, response.id.with("play"), Sense::click());
    let hovered = response.hovered() || play_response.hovered();

    if hovered {
        ui.painter().rect_filled(rect.expand(8.0), CornerRadius::same(theme::RADIUS_CARD + 4), palette::SURFACE);
    }
    let radius = if data.round() { (width / 2.0).min(255.0) as u8 } else { theme::RADIUS_CARD };
    art::paint(ui, cx.art, art_rect, data.thumbnails, radius, data.title);
    if hovered {
        let fill = if play_response.hovered() { palette::ACCENT_HOVER } else { palette::ACCENT };
        ui.painter().circle_filled(play_rect.center(), 21.0, fill);
        ui.painter().text(play_rect.center(), Align2::CENTER_CENTER, Icon::Play.glyph(), theme::icon_font(17.0), palette::ON_ACCENT);
    }
    let text_x = rect.left() + 2.0;
    common::paint_elided(ui, egui::pos2(text_x, art_rect.bottom() + 18.0), data.title, theme::strong(14.0), palette::TEXT, width - 4.0);
    common::paint_elided(ui, egui::pos2(text_x, art_rect.bottom() + 38.0), &data.subtitle, theme::regular(12.5), palette::TEXT_DIM, width - 4.0);

    if play_response.clicked() {
        play(cx, data.target, false);
    } else if response.clicked() {
        open(cx, data.target);
    }
    response.on_hover_cursor(CursorIcon::PointingHand).context_menu(|ui| context_menu(ui, cx, data.target));
    play_response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Play");
}

/// A horizontally scrolling row of cards (home shelves, artist sections).
pub fn shelf<'a>(ui: &mut Ui, cx: &mut Cx<'_>, id_salt: impl std::hash::Hash + std::fmt::Debug, cards: impl Iterator<Item = CardData<'a>>) {
    egui::ScrollArea::horizontal().id_salt(("shelf", id_salt)).auto_shrink([false, true]).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 18.0;
            ui.add_space(8.0);
            for data in cards {
                card(ui, cx, &data, 168.0);
            }
            ui.add_space(8.0);
        });
        ui.add_space(10.0);
    });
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
    let (cols, width) = grid_layout(ui.available_width() - 16.0, 160.0, gap);
    let row_height = width + 54.0;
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
            ui.add_space(8.0);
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
