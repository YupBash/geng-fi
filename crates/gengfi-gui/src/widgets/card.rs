//! Media cards (album / playlist / artist / track tiles), shelves and grids.

use crate::format;
use crate::i18n::tr;
use crate::nav::Route;
use crate::theme::{self, Icon, palette};
use crate::views::{Cx, PlayContext, enqueue_command, play_command};
use crate::widgets::{art, buttons, common};
use egui::{CornerRadius, CursorIcon, Rect, Sense, Ui, vec2};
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
            (_, Some(a), Some(n)) => Cow::Owned(format!("{a} • {}", format::count(u64::from(n), "track", "tracks"))),
            (_, Some(a), None) => Cow::Borrowed(a.as_str()),
            (_, None, Some(n)) => Cow::Owned(format::count(u64::from(n), "track", "tracks")),
            _ => Cow::Borrowed(tr("Playlist")),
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
    if ui.button(tr("Play")).clicked() {
        play(cx, target, false);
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
                cx.emit(crate::views::Intent::ToggleLike(Box::new((*t).clone())));
            }
        }
        _ => {
            if ui.button(tr("Shuffle play")).clicked() {
                play(cx, target, true);
            }
            if ui.button(tr("Open")).clicked() {
                open(cx, target);
            }
        }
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
        ui.painter().rect_filled(rect.expand(8.0), CornerRadius::same(theme::RADIUS_ART + 4), p.surface);
    }
    let radius = if data.round() { (width / 2.0).min(255.0) as u8 } else { theme::RADIUS_ART };
    art::paint(ui, cx.art, art_rect, data.thumbnails, radius, data.title);
    if hovered {
        let fill = if play_response.hovered() { p.accent_hover } else { p.accent };
        ui.painter().circle_filled(play_rect.center(), 20.0, fill);
        common::paint_icon(ui, play_rect.center() + vec2(1.0, 0.0), Icon::Play, 15.0, p.on_accent);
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
        play(cx, data.target, false);
    } else if response.clicked() {
        open(cx, data.target);
    }
    buttons::speak(&response, egui::Role::Button, data.title);
    buttons::speak(&play_response, egui::Role::Button, &format!("{}: {}", tr("Play"), data.title));
    response.on_hover_cursor(CursorIcon::PointingHand).context_menu(|ui| context_menu(ui, cx, data.target));
    play_response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tr("Play"));
}

/// A horizontally scrolling row of cards (home shelves, artist sections).
pub fn shelf<'a>(
    ui: &mut Ui,
    cx: &mut Cx<'_>,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    cards: impl Iterator<Item = CardData<'a>>,
) {
    egui::ScrollArea::horizontal().id_salt(("shelf", id_salt)).auto_shrink([false, true]).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 20.0;
            for data in cards {
                card(ui, cx, &data, 164.0);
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
