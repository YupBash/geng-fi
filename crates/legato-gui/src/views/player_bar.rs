//! Bottom now-playing bar, and the compact mini player.

use crate::format;
use crate::nav::Route;
use crate::theme::{self, Icon, palette};
use crate::views::{Cx, Intent};
use crate::widgets::slider::{SliderChange, slider_preview, thin_slider};
use crate::widgets::{art, buttons, common, tracks};
use egui::{Align, CursorIcon, Layout, Rect, Sense, Ui, UiBuilder, pos2, vec2};
use legato_model::{Command, LikeStatus, RepeatMode};
use std::time::{Duration, Instant};

/// Height of the bar in points.
pub const HEIGHT: f32 = 92.0;
const VOLUME_SEND_INTERVAL: Duration = Duration::from_millis(120);

/// Per-bar interaction state (volume throttling).
#[derive(Debug, Default)]
pub struct BarState {
    last_volume_sent: Option<Instant>,
}

fn child(ui: &mut Ui, rect: Rect, layout: Layout) -> Ui {
    ui.new_child(UiBuilder::new().max_rect(rect).layout(layout))
}

/// Draws the full-width bar.
pub fn show(ui: &mut Ui, cx: &mut Cx<'_>, state: &mut BarState, queue_open: bool) {
    let rect = ui.max_rect();
    let side = (rect.width() * 0.3).clamp(220.0, 380.0);
    let left = Rect::from_min_max(rect.min, pos2(rect.left() + side, rect.bottom()));
    let right = Rect::from_min_max(pos2(rect.right() - side, rect.top()), rect.max);
    let center = Rect::from_min_max(pos2(left.right() + 12.0, rect.top()), pos2(right.left() - 12.0, rect.bottom()));
    now_playing(ui, cx, left.shrink2(vec2(16.0, 0.0)), 58.0);
    let mut c = child(ui, center, Layout::top_down(Align::Center));
    c.add_space(10.0);
    transport(&mut c, cx, true);
    c.add_space(2.0);
    seek_row(&mut c, cx, center.width().min(640.0));
    let mut r = child(ui, right.shrink2(vec2(16.0, 0.0)), Layout::right_to_left(Align::Center));
    extras(&mut r, cx, state, queue_open);
}

/// Artwork, title, artists and like button of the current track.
fn now_playing(ui: &mut Ui, cx: &mut Cx<'_>, rect: Rect, art_side: f32) {
    let Some(track) = cx.player.current_track().cloned() else {
        common::paint_elided(ui, pos2(rect.left(), rect.center().y), "Nothing playing", theme::regular(14.0), palette::TEXT_FAINT, rect.width());
        return;
    };
    let art_rect = Rect::from_min_size(pos2(rect.left(), rect.center().y - art_side / 2.0), vec2(art_side, art_side));
    let art_response = ui.interact(art_rect, ui.scope_id().with("bar-art"), Sense::click());
    art::paint(ui, cx.art, art_rect, &track.thumbnails, theme::RADIUS_SMALL, &track.title);
    if art_response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Now playing").clicked() {
        cx.navigate(Route::NowPlaying);
    }
    let text_left = art_rect.right() + 12.0;
    let like_center = pos2(rect.right() - 16.0, rect.center().y);
    let text_w = (like_center.x - 22.0 - text_left).max(20.0);
    let title_rect = Rect::from_min_size(pos2(text_left, rect.center().y - 20.0), vec2(text_w, 20.0));
    let title_response = ui.interact(title_rect, ui.scope_id().with("bar-title"), Sense::click());
    let title_color = if title_response.hovered() { palette::ACCENT_HOVER } else { palette::TEXT };
    common::paint_elided(ui, pos2(text_left, rect.center().y - 10.0), &track.title, theme::strong(14.5), title_color, text_w);
    if title_response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        match track.album.as_ref().and_then(|a| a.id.clone()) {
            Some(id) => cx.navigate(Route::Album(id)),
            None => cx.navigate(Route::NowPlaying),
        }
    }
    let line = Rect::from_min_size(pos2(text_left, rect.center().y + 1.0), vec2(text_w, 20.0));
    tracks::artist_links(ui, cx, &track, line, ui.scope_id().with("bar-artists"));

    let liked = cx.likes.status_of(&track) == LikeStatus::Like;
    let like_rect = Rect::from_center_size(like_center, vec2(30.0, 30.0));
    let mut c = child(ui, like_rect, Layout::left_to_right(Align::Center));
    let icon = if liked { Icon::HeartFilled } else { Icon::Heart };
    if buttons::icon_toggle(&mut c, icon, 16.0, liked, if liked { "Unlike (Ctrl+L)" } else { "Like (Ctrl+L)" }).clicked() {
        cx.emit(Intent::ToggleLike(Box::new(track)));
    }
}

/// Shuffle / previous / play-pause / next / repeat.
fn transport(ui: &mut Ui, cx: &mut Cx<'_>, with_modes: bool) {
    let snap = &cx.player.snapshot;
    let (shuffle, repeat, playing) = (snap.shuffle, snap.repeat, cx.player.is_playing());
    // Icon buttons are `size + 14` wide, separated by 6 points.
    let width = if with_modes { 29.0 + 30.0 + 42.0 + 30.0 + 29.0 + 4.0 * 6.0 } else { 30.0 + 36.0 + 30.0 + 2.0 * 6.0 };
    ui.allocate_ui_with_layout(vec2(width, 44.0), Layout::left_to_right(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if with_modes && buttons::icon_toggle(ui, Icon::Shuffle, 15.0, shuffle, "Shuffle").clicked() {
            cx.command(Command::ToggleShuffle);
        }
        if buttons::icon_button(ui, Icon::Previous, 16.0, "Previous (Ctrl+Left)").clicked() {
            cx.command(Command::Previous);
        }
        if buttons::play_button(ui, playing, if with_modes { 42.0 } else { 36.0 }).clicked() {
            cx.command(Command::TogglePlay);
        }
        if buttons::icon_button(ui, Icon::Next, 16.0, "Next (Ctrl+Right)").clicked() {
            cx.command(Command::Next);
        }
        if with_modes {
            let (icon, tip) = match repeat {
                RepeatMode::Off => (Icon::Repeat, "Repeat: off"),
                RepeatMode::All => (Icon::Repeat, "Repeat: all"),
                RepeatMode::One => (Icon::RepeatOne, "Repeat: one"),
            };
            if buttons::icon_toggle(ui, icon, 15.0, repeat != RepeatMode::Off, tip).clicked() {
                cx.command(Command::CycleRepeat);
            }
        }
    });
}

/// Elapsed time, seek slider and total time.
fn seek_row(ui: &mut Ui, cx: &mut Cx<'_>, width: f32) {
    let position = cx.player.position(cx.now_ms);
    let duration = cx.player.snapshot.duration_ms;
    let fraction = match duration {
        Some(d) if d > 0 => position as f32 / d as f32,
        _ => 0.0,
    };
    let preview = slider_preview(ui, "seek");
    let shown_ms = match (preview, duration) {
        (Some(v), Some(d)) => (f64::from(v) * d as f64) as u64,
        _ => position,
    };
    let (elapsed, total) = format::progress(shown_ms, duration);
    ui.allocate_ui_with_layout(vec2(width, 22.0), Layout::left_to_right(Align::Center), |ui| {
        let label_w = 44.0;
        let slider_w = (width - 2.0 * label_w - 16.0).max(40.0);
        let time = |text: String| egui::Label::new(egui::RichText::new(text).font(theme::regular(12.0)).color(palette::TEXT_DIM));
        ui.add_sized(vec2(label_w, 20.0), time(elapsed));
        let (change, _) = thin_slider(ui, "seek", fraction, slider_w);
        ui.add_sized(vec2(label_w, 20.0), time(total));
        if let (Some(SliderChange::Committed(v)), Some(d)) = (change, duration) {
            cx.command(Command::Seek { position_ms: (f64::from(v) * d as f64) as u64 });
        }
    });
}

/// Mini toggle, queue toggle, volume.
fn extras(ui: &mut Ui, cx: &mut Cx<'_>, state: &mut BarState, queue_open: bool) {
    if buttons::icon_button(ui, Icon::Mini, 15.0, "Mini player (Ctrl+M)").clicked() {
        cx.emit(Intent::ToggleMini);
    }
    if buttons::icon_toggle(ui, Icon::Queue, 15.0, queue_open, "Queue (Ctrl+Q)").clicked() {
        cx.emit(Intent::ToggleQueuePanel);
    }
    ui.add_space(6.0);
    volume(ui, cx, state, 110.0);
}

fn volume(ui: &mut Ui, cx: &mut Cx<'_>, state: &mut BarState, width: f32) {
    let snap = &cx.player.snapshot;
    let (volume, muted) = (snap.volume, snap.muted);
    let shown = if muted { 0.0 } else { f32::from(volume) / 100.0 };
    let (change, _) = thin_slider(ui, "volume", shown, width);
    let icon = if muted || volume == 0 { Icon::Mute } else { Icon::Volume };
    let tip = if muted { "Unmute" } else { "Mute" };
    if buttons::icon_button(ui, icon, 15.0, tip).clicked() {
        cx.command(Command::SetMuted { muted: !muted });
    }
    let now = Instant::now();
    let to_volume = |v: f32| (v * 100.0).round().clamp(0.0, 100.0) as u8;
    match change {
        Some(SliderChange::Dragging(v)) => {
            if state.last_volume_sent.is_none_or(|t| now.duration_since(t) >= VOLUME_SEND_INTERVAL) {
                state.last_volume_sent = Some(now);
                cx.command(Command::SetVolume { volume: to_volume(v) });
            }
        }
        Some(SliderChange::Committed(v)) => {
            state.last_volume_sent = None;
            if muted {
                cx.command(Command::SetMuted { muted: false });
            }
            cx.command(Command::SetVolume { volume: to_volume(v) });
        }
        None => {}
    }
}

/// The compact mini player (whole window).
pub fn show_mini(ui: &mut Ui, cx: &mut Cx<'_>, always_on_top: bool) -> MiniAction {
    let mut action = MiniAction::None;
    let rect = ui.max_rect().shrink(10.0);
    let art_side = (rect.height() - 4.0).clamp(48.0, 112.0);
    let art_rect = Rect::from_min_size(pos2(rect.left(), rect.center().y - art_side / 2.0), vec2(art_side, art_side));
    let track = cx.player.current_track().cloned();
    match &track {
        Some(t) => art::paint(ui, cx.art, art_rect, &t.thumbnails, theme::RADIUS_CARD, &t.title),
        None => {
            ui.painter().rect_filled(art_rect, egui::CornerRadius::same(theme::RADIUS_CARD), palette::SURFACE);
        }
    }
    let right = Rect::from_min_max(pos2(art_rect.right() + 12.0, rect.top()), rect.max);
    // Header buttons (top-right).
    let mut header = child(ui, Rect::from_min_size(pos2(right.right() - 80.0, right.top()), vec2(80.0, 28.0)), Layout::right_to_left(Align::Center));
    if buttons::icon_button(&mut header, Icon::Expand, 13.0, "Back to the full window (Ctrl+M)").clicked() {
        action = MiniAction::Exit;
    }
    if buttons::icon_toggle(&mut header, Icon::Pin, 13.0, always_on_top, "Keep on top").clicked() {
        action = MiniAction::ToggleOnTop;
    }
    let text_w = right.width() - 84.0;
    let (title, artists) = match &track {
        Some(t) => (t.title.clone(), format::track_subtitle(t)),
        None => ("Nothing playing".to_owned(), String::new()),
    };
    common::paint_elided(ui, pos2(right.left(), right.top() + 12.0), &title, theme::strong(14.0), palette::TEXT, text_w);
    common::paint_elided(ui, pos2(right.left(), right.top() + 31.0), &artists, theme::regular(12.5), palette::TEXT_DIM, right.width());
    let mut controls = child(ui, Rect::from_min_max(pos2(right.left() - 6.0, right.top() + 42.0), right.max), Layout::top_down(Align::Min));
    controls.horizontal(|ui| transport(ui, cx, false));
    let position = cx.player.position(cx.now_ms);
    let fraction = cx.player.snapshot.duration_ms.filter(|d| *d > 0).map_or(0.0, |d| position as f32 / d as f32);
    controls.horizontal(|ui| {
        ui.add_space(6.0);
        let w = (right.width() - 60.0).max(40.0);
        let (change, _) = thin_slider(ui, "mini-seek", fraction, w);
        ui.label(egui::RichText::new(format::duration(Some(position))).font(theme::regular(11.5)).color(palette::TEXT_DIM));
        if let (Some(SliderChange::Committed(v)), Some(d)) = (change, cx.player.snapshot.duration_ms) {
            cx.command(Command::Seek { position_ms: (v as f64 * d as f64) as u64 });
        }
    });
    action
}

/// Window-level requests from the mini player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MiniAction {
    None,
    Exit,
    ToggleOnTop,
}
