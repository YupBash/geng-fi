//! Bottom now-playing bar, and the compact mini player.
//!
//! The bar is topped by the slur seek bar (elapsed and total time at its
//! ends); below it: artwork + title + artist on the left, the transport in
//! the center, like / volume / queue / mini on the right.

use crate::format;
use crate::i18n::{tr, trf};
use crate::nav::Route;
use crate::theme::{self, Icon, palette};
use crate::views::{Cx, Intent};
use crate::widgets::slider::{SliderChange, thin_slider};
use crate::widgets::{art, buttons, common, slur, tracks};
use egui::{Align, Align2, CursorIcon, Layout, Rect, Sense, Ui, UiBuilder, pos2, vec2};
use gengfi_model::{Command, LikeStatus, RepeatMode};
use std::time::{Duration, Instant};

/// Height of the bar in points.
pub const HEIGHT: f32 = 114.0;
/// Height of the slur strip at the top of the bar.
const SLUR_STRIP: f32 = 24.0;
/// Visible rise of the bar's slur.
const SLUR_RISE: f32 = 11.0;
/// Room between the seek bar and the row under it (about half a centimetre).
const SLUR_GAP: f32 = 18.0;
/// Room for the times at both ends of the slur.
const TIME_W: f32 = 52.0;
const ART: f32 = 56.0;
const VOLUME_SEND_INTERVAL: Duration = Duration::from_millis(120);

/// Per-bar interaction state (volume throttling).
#[derive(Debug, Default)]
pub struct BarState {
    last_volume_sent: Option<Instant>,
    wheel: Wheel,
}

fn child(ui: &mut Ui, rect: Rect, layout: Layout) -> Ui {
    ui.new_child(UiBuilder::new().max_rect(rect).layout(layout))
}

/// Playback fraction (0..=1) of the current track.
fn fraction(cx: &Cx<'_>) -> f32 {
    let position = cx.player.position(cx.now_ms);
    match cx.player.snapshot.duration_ms {
        Some(d) if d > 0 => (position as f64 / d as f64).clamp(0.0, 1.0) as f32,
        _ => 0.0,
    }
}

/// The slur seek bar over `rect` with the times at both ends.
fn slur_progress(ui: &mut Ui, cx: &mut Cx<'_>, rect: Rect, id_salt: &str, rise: f32) {
    let duration = cx.player.snapshot.duration_ms;
    let arc = Rect::from_min_max(pos2(rect.left() + TIME_W, rect.top()), pos2(rect.right() - TIME_W, rect.bottom()));
    let shown_ms = match (slur::preview(ui, id_salt), duration) {
        (Some(v), Some(d)) => (f64::from(v) * d as f64) as u64,
        _ => cx.player.position(cx.now_ms),
    };
    let change = slur::seek(ui, id_salt, arc, rise, fraction(cx), duration);
    if let (Some(SliderChange::Committed(v)), Some(d)) = (change, duration) {
        cx.command(Command::Seek { position_ms: (f64::from(v) * d as f64) as u64 });
    }
    let buddy = cx.prefs.buddy;
    if buddy != crate::widgets::buddy::Buddy::None && duration.is_some_and(|d| d > 0) {
        let t = slur::preview(ui, id_salt).unwrap_or_else(|| fraction(cx));
        let foot = slur::Slur::in_rect(arc.shrink2(vec2(0.0, 3.0)), rise).point(t);
        let playing = cx.player.is_playing();
        let time = ui.input(|i| i.time);
        // Over the page above the bar, under menus.
        let layer =
            ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Middle, ui.scope_id().with(("buddy", id_salt))));
        if buddy == crate::widgets::buddy::Buddy::Custom {
            if let Some(slot) = crate::widgets::custom_buddy::resolve(cx.prefs.custom_buddy.as_deref()) {
                crate::widgets::custom_buddy::paint(&layer, &slot, foot, playing, time);
            }
        } else {
            crate::widgets::buddy::paint(&layer, buddy, foot, playing, time);
        }
        if playing {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
    }
    let (elapsed, total) = format::progress(shown_ms, duration);
    let y = arc.bottom() - 3.0;
    let font = theme::regular(theme::size::CAPTION);
    let painter = ui.painter();
    painter.text(pos2(arc.left() - 10.0, y), Align2::RIGHT_CENTER, elapsed, font.clone(), palette::text_dim());
    painter.text(pos2(arc.right() + 10.0, y), Align2::LEFT_CENTER, total, font, palette::text_dim());
}

/// Draws the full-width bar.
pub fn show(ui: &mut Ui, cx: &mut Cx<'_>, state: &mut BarState, queue_open: bool, visualizer_open: bool) {
    let rect = ui.max_rect();
    let strip = Rect::from_min_size(rect.min + vec2(8.0, 2.0), vec2(rect.width() - 16.0, SLUR_STRIP));
    let rise = if cx.prefs.seek_shape == crate::custom::SeekShape::Straight { 0.0 } else { SLUR_RISE };
    slur_progress(ui, cx, strip, "seek", rise);

    let row = Rect::from_min_max(pos2(rect.left(), strip.bottom() + SLUR_GAP), rect.max);
    let side = (row.width() * 0.32).clamp(220.0, 400.0);
    let left = Rect::from_min_max(row.min, pos2(row.left() + side, row.bottom()));
    let right = Rect::from_min_max(pos2(row.right() - side, row.top()), row.max);
    let center = Rect::from_min_max(pos2(left.right(), row.top()), pos2(right.left(), row.bottom()));
    now_playing(ui, cx, left.shrink2(vec2(18.0, 0.0)));
    let w = transport_width(true);
    let slot = Rect::from_center_size(center.center(), vec2(w, center.height()));
    let mut c = child(ui, slot, Layout::left_to_right(Align::Center));
    transport(&mut c, cx, true);
    let mut r = child(ui, right.shrink2(vec2(18.0, 0.0)), Layout::right_to_left(Align::Center));
    extras(&mut r, cx, state, queue_open, visualizer_open);
}

/// Artwork, title and artists of the current track.
fn now_playing(ui: &mut Ui, cx: &mut Cx<'_>, rect: Rect) {
    let Some(track) = cx.player.current_track().cloned() else {
        common::paint_elided(
            ui,
            pos2(rect.left(), rect.center().y),
            tr("Nothing playing"),
            theme::regular(theme::size::SECONDARY),
            palette::text_faint(),
            rect.width(),
        );
        return;
    };
    // Right click anywhere on the song: its menu (registered first, so the
    // cover, the title and the artists drawn after it keep their clicks).
    let zone = ui.interact(rect, ui.scope_id().with("bar-song"), Sense::click());
    let playlist = cx
        .player
        .snapshot
        .current
        .as_ref()
        .and_then(|i| i.origin.as_ref())
        .filter(|o| o.kind == gengfi_model::OriginKind::Playlist)
        .and_then(|o| o.id.as_deref())
        .map(gengfi_model::PlaylistId::from_browse_id);
    let menu = |response: &egui::Response, cx: &mut Cx<'_>| {
        response.context_menu(|ui| tracks::playing_menu(ui, cx, &track, playlist.as_ref()));
    };
    menu(&zone, cx);
    let art_rect = Rect::from_min_size(pos2(rect.left(), rect.center().y - ART / 2.0), vec2(ART, ART));
    let art_response = ui.interact(art_rect, ui.scope_id().with("bar-art"), Sense::click());
    menu(&art_response, cx);
    let playing = cx.player.is_playing();
    art::paint_styled(ui, cx.art, art_rect, &track.thumbnails, cx.prefs.cover_style, playing, &track.title);
    if art_response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tr("Now playing")).clicked() {
        cx.navigate(Route::NowPlaying);
    }
    let text_left = art_rect.right() + 14.0;
    let text_w = (rect.right() - text_left).max(20.0);
    let title_rect = Rect::from_min_size(pos2(text_left, rect.center().y - 20.0), vec2(text_w, 20.0));
    let title_response = ui.interact(title_rect, ui.scope_id().with("bar-title"), Sense::click());
    menu(&title_response, cx);
    let title_color = if title_response.hovered() {
        palette::text()
    } else {
        crate::color::lerp(palette::text_dim(), palette::text(), 0.92)
    };
    let title = common::paint_elided(
        ui,
        pos2(text_left, rect.center().y - 9.0),
        &track.title,
        theme::strong(theme::size::BODY),
        title_color,
        text_w,
    );
    if title_response.hovered() {
        ui.painter().hline(title.x_range(), title.bottom(), egui::Stroke::new(1.0, palette::text()));
    }
    if title_response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        match track.album.as_ref().and_then(|a| a.id.clone()) {
            Some(id) => cx.navigate(Route::Album(id)),
            None => cx.navigate(Route::NowPlaying),
        }
    }
    let line = Rect::from_min_size(pos2(text_left, rect.center().y + 3.0), vec2(text_w, 18.0));
    tracks::artist_links(ui, cx, &track, line, ui.scope_id().with("bar-artists"));
}

/// Width of [`transport`] (icon buttons are `size + 14` wide).
fn transport_width(with_modes: bool) -> f32 {
    if with_modes { 27.0 + 29.0 + 42.0 + 29.0 + 27.0 + 4.0 * 10.0 } else { 29.0 + 34.0 + 29.0 + 2.0 * 6.0 }
}

/// Shuffle / previous / play-pause / next / repeat.
fn transport(ui: &mut Ui, cx: &mut Cx<'_>, with_modes: bool) {
    let snap = &cx.player.snapshot;
    let (shuffle, repeat, playing) = (snap.shuffle, snap.repeat, cx.player.is_playing());
    ui.spacing_mut().item_spacing.x = if with_modes { 10.0 } else { 6.0 };
    if with_modes && buttons::icon_toggle(ui, Icon::Shuffle, 13.0, shuffle, tr("Shuffle")).clicked() {
        cx.command(Command::ToggleShuffle);
    }
    if buttons::icon_button(ui, Icon::Previous, 15.0, tr("Previous (Ctrl+Left)")).clicked() {
        cx.command(Command::Previous);
    }
    if buttons::play_button(ui, playing, if with_modes { 42.0 } else { 34.0 }).clicked() {
        cx.command(Command::TogglePlay);
    }
    if buttons::icon_button(ui, Icon::Next, 15.0, tr("Next (Ctrl+Right)")).clicked() {
        cx.command(Command::Next);
    }
    if with_modes {
        let (icon, tip) = match repeat {
            RepeatMode::Off => (Icon::Repeat, tr("Repeat: off")),
            RepeatMode::All => (Icon::Repeat, tr("Repeat: all")),
            RepeatMode::One => (Icon::RepeatOne, tr("Repeat: one")),
        };
        if buttons::icon_toggle(ui, icon, 13.0, repeat != RepeatMode::Off, tip).clicked() {
            cx.command(Command::CycleRepeat);
        }
    }
}

/// Right side, laid out right to left: mini, queue, volume, like.
fn extras(ui: &mut Ui, cx: &mut Cx<'_>, state: &mut BarState, queue_open: bool, visualizer_open: bool) {
    ui.spacing_mut().item_spacing.x = 4.0;
    if buttons::icon_button(ui, Icon::Mini, 14.0, tr("Mini player (Ctrl+M)")).clicked() {
        cx.emit(Intent::ToggleMini);
    }
    if buttons::icon_toggle(ui, Icon::Queue, 14.0, queue_open, tr("Queue (Ctrl+Q)")).clicked() {
        cx.emit(Intent::ToggleQueuePanel);
    }
    if buttons::icon_toggle(ui, Icon::Stats, 14.0, visualizer_open, tr("Visualizer")).clicked() {
        cx.emit(Intent::ToggleVisualizer);
    }
    let sleep = cx.player.snapshot.sleep_timer;
    let tip = sleep_tooltip(sleep, cx.now_ms);
    let moon = buttons::icon_toggle(ui, Icon::Moon, 14.0, sleep.is_some(), &tip);
    egui::Popup::menu(&moon).show(|ui| sleep_menu(ui, cx, sleep.is_some()));
    ui.add_space(8.0);
    volume(ui, cx, state, 96.0);
    sound_effects(ui, cx);
    ui.add_space(8.0);
    if let Some(track) = cx.player.current_track().cloned() {
        let liked = cx.likes.status_of(&track) == LikeStatus::Like;
        let icon = if liked { Icon::HeartFilled } else { Icon::Heart };
        if buttons::icon_toggle(ui, icon, 15.0, false, if liked { tr("Unlike (Ctrl+L)") } else { tr("Like (Ctrl+L)") })
            .clicked()
        {
            cx.emit(Intent::ToggleLike(Box::new(track)));
        }
    }
}

/// Sound effects next to the volume: lit when one is on, a click lists them.
fn sound_effects(ui: &mut Ui, cx: &mut Cx<'_>) {
    use gengfi_model::settings::SoundEffect;
    let settings = cx.player.snapshot.settings.clone();
    let on = settings.sound != SoundEffect::None;
    let tip = if on {
        format!("{} : {}", tr("Sound effects"), crate::views::playback::sound_label(settings.sound))
    } else {
        tr("Sound effects").to_owned()
    };
    let button = buttons::icon_toggle(ui, Icon::Music, 14.0, on, &tip);
    egui::Popup::menu(&button).show(|ui| {
        ui.set_min_width(170.0);
        for e in SoundEffect::ALL {
            let label = crate::views::playback::sound_label(e);
            if ui.radio(settings.sound == e, label).clicked() && settings.sound != e {
                cx.command(Command::SetPlaybackSettings {
                    settings: gengfi_model::settings::PlaybackSettings { sound: e, ..settings.clone() },
                });
                ui.close();
            }
        }
    });
}

fn volume(ui: &mut Ui, cx: &mut Cx<'_>, state: &mut BarState, width: f32) {
    let snap = &cx.player.snapshot;
    let (volume, muted) = (snap.volume, snap.muted);
    let shown = if muted { 0.0 } else { f32::from(volume) / 100.0 };
    let zone = ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let (change, preview, on_slider) = thin_slider(ui, "volume", shown, width, tr("Volume"));
        let slider = ui.min_rect();
        mute_button(ui, cx, 14.0);
        game_badge(ui, cx);
        (change, preview, on_slider, slider)
    });
    let (change, preview, on_slider, slider) = zone.inner;
    let hovered = ui.rect_contains_pointer(zone.response.rect);
    if hovered {
        wheel_volume(ui, cx, state);
    }
    if on_slider || hovered {
        // The value above the slider while the pointer is on the volume.
        let text = if change.is_some() { volume_label(to_volume(preview), false) } else { volume_label(volume, muted) };
        let x = (slider.left() + slider.width() * preview).clamp(slider.left() + 12.0, slider.right() - 12.0);
        ui.painter().text(
            pos2(x, slider.top() - 2.0),
            Align2::CENTER_BOTTOM,
            text,
            theme::regular(theme::size::CAPTION),
            palette::text_dim(),
        );
    }
    let now = Instant::now();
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

/// Slider fraction (0..=1) to a volume.
fn to_volume(v: f32) -> u8 {
    (v * 100.0).round().clamp(0.0, 100.0) as u8
}

/// The volume as shown next to the slider and in the mini player.
fn volume_label(volume: u8, muted: bool) -> String {
    if muted { tr("Muted").to_owned() } else { format!("{volume} %") }
}

/// Mute / unmute icon button (speaker or crossed speaker).
fn mute_button(ui: &mut Ui, cx: &mut Cx<'_>, size: f32) {
    let (volume, muted) = (cx.player.snapshot.volume, cx.player.snapshot.muted);
    let icon = if muted || volume == 0 { Icon::Mute } else { Icon::Volume };
    let tip = if muted { tr("Unmute (M)") } else { tr("Mute (M)") };
    if buttons::icon_button(ui, icon, size, tip).clicked() {
        cx.command(Command::SetMuted { muted: !muted });
    }
}

/// Game controller badge while the Game companion keeps the music lowered.
fn game_badge(ui: &mut Ui, cx: &mut Cx<'_>) {
    let Some(lowered) = cx.game_mode.lowered() else {
        return;
    };
    let tip = lowered.tooltip();
    let (rect, response) = ui.allocate_exact_size(vec2(18.0, 22.0), Sense::hover());
    common::paint_icon(ui, rect.center(), Icon::Game, 13.0, palette::accent());
    buttons::speak(&response, egui::Role::Image, &tip);
    response.on_hover_text(tip);
}

/// Mouse wheel over the volume: ±2 per notch.
fn wheel_volume(ui: &Ui, cx: &mut Cx<'_>, state: &mut BarState) {
    let notches = ui.input(|i| state.wheel.notches(&i.events));
    if notches != 0 {
        let delta = (notches * WHEEL_STEP).clamp(-100, 100) as i8;
        if cx.player.snapshot.muted && delta > 0 {
            cx.command(Command::SetMuted { muted: false });
        }
        cx.command(Command::ChangeVolume { delta });
    }
}

/// Volume change per wheel notch.
const WHEEL_STEP: i32 = 2;
/// Points of smooth (touchpad) scrolling that count as one notch.
const POINTS_PER_NOTCH: f32 = 50.0;

/// Turns mouse wheel events into whole notches, keeping the fractions of
/// high-resolution wheels and touchpads for the next events.
#[derive(Debug, Default)]
struct Wheel {
    rest: f32,
}

impl Wheel {
    /// Notches scrolled up (positive) or down (negative) in `events`.
    fn notches(&mut self, events: &[egui::Event]) -> i32 {
        for event in events {
            if let egui::Event::MouseWheel { unit, delta, .. } = event {
                let step = match unit {
                    egui::MouseWheelUnit::Line => delta.y,
                    egui::MouseWheelUnit::Point => delta.y / POINTS_PER_NOTCH,
                    egui::MouseWheelUnit::Page => delta.y.signum(),
                };
                // Turning back drops what was left of the other direction.
                if step * self.rest < 0.0 {
                    self.rest = 0.0;
                }
                self.rest += step;
            }
        }
        let whole = self.rest.trunc();
        self.rest -= whole;
        whole as i32
    }
}

/// The mini player (a small borderless window of fixed size): artwork, title
/// and artists on top, the transport centred below, the volume on the right,
/// the slur seek bar along the bottom. Dragging the background moves it.
pub fn show_mini(ui: &mut Ui, cx: &mut Cx<'_>, state: &mut BarState, always_on_top: bool) -> MiniAction {
    let mut action = MiniAction::None;
    let window = ui.max_rect();
    // Registered first, so every button drawn after it wins the clicks.
    let drag = ui.interact(window, ui.scope_id().with("mini-drag"), Sense::drag());
    if drag.drag_started() {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    ui.painter().rect_stroke(
        window.shrink(0.5),
        egui::CornerRadius::ZERO,
        egui::Stroke::new(1.0, palette::hairline()),
        egui::StrokeKind::Inside,
    );
    let full = window.shrink2(vec2(14.0, 12.0));
    let strip =
        Rect::from_min_max(pos2(full.left() - 4.0, full.bottom() - 20.0), pos2(full.right() + 4.0, full.bottom()));

    // Top row: artwork and text, window buttons at the right.
    let art_side = 52.0;
    let art_rect = Rect::from_min_size(full.min, vec2(art_side, art_side));
    let track = cx.player.current_track().cloned();
    match &track {
        Some(t) => art::paint(ui, cx.art, art_rect, &t.thumbnails, theme::radius_art(), &t.title),
        None => {
            ui.painter().rect_stroke(
                art_rect,
                egui::CornerRadius::same(theme::radius_art()),
                egui::Stroke::new(1.0, palette::hairline()),
                egui::StrokeKind::Inside,
            );
            crate::widgets::logo::paint(ui, art_rect.shrink(art_side * 0.18));
        }
    }
    let mut header = child(
        ui,
        Rect::from_min_size(pos2(full.right() - 92.0, full.top() - 4.0), vec2(92.0, 26.0)),
        Layout::right_to_left(Align::Center),
    );
    header.spacing_mut().item_spacing.x = 2.0;
    if buttons::icon_button(&mut header, Icon::Expand, 12.0, tr("Back to the full window (Ctrl+M)")).clicked() {
        action = MiniAction::Exit;
    }
    if buttons::icon_toggle(&mut header, Icon::Pin, 12.0, always_on_top, tr("Keep on top")).clicked() {
        action = MiniAction::ToggleOnTop;
    }
    if let Some(t) = &track {
        let liked = cx.likes.status_of(t) == LikeStatus::Like;
        let icon = if liked { Icon::HeartFilled } else { Icon::Heart };
        let tip = if liked { tr("Unlike (Ctrl+L)") } else { tr("Like (Ctrl+L)") };
        if buttons::icon_toggle(&mut header, icon, 12.0, liked, tip).clicked() {
            cx.emit(Intent::ToggleLike(Box::new(t.clone())));
        }
    }
    let text_left = art_rect.right() + 12.0;
    let text_w = (full.right() - 98.0 - text_left).max(20.0);
    let (title, artists) = match &track {
        Some(t) => (t.title.clone(), format::track_subtitle(t)),
        None => (tr("Nothing playing").to_owned(), String::new()),
    };
    common::paint_elided(
        ui,
        pos2(text_left, art_rect.center().y - 9.0),
        &title,
        theme::strong(theme::size::BODY),
        palette::text(),
        text_w,
    );
    common::paint_elided(
        ui,
        pos2(text_left, art_rect.center().y + 10.0),
        &artists,
        theme::regular(theme::size::SECONDARY),
        palette::text_dim(),
        text_w,
    );

    // Middle row: the transport in the middle of the window, the volume on the right.
    let row = Rect::from_min_max(pos2(full.left(), art_rect.bottom() + 6.0), pos2(full.right(), strip.top() - 2.0));
    let w = transport_width(true);
    let mut c =
        child(ui, Rect::from_center_size(row.center(), vec2(w, row.height())), Layout::left_to_right(Align::Center));
    transport(&mut c, cx, true);
    let mut v = child(
        ui,
        Rect::from_min_max(pos2(row.right() - 70.0, row.top()), row.max),
        Layout::right_to_left(Align::Center),
    );
    mini_volume(&mut v, cx, state);
    slur_progress(ui, cx, strip, "mini-seek", 7.0);
    action
}

/// Volume of the mini player: the value and the mute button (the wheel
/// over them changes the volume).
fn mini_volume(ui: &mut Ui, cx: &mut Cx<'_>, state: &mut BarState) {
    let zone = ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let snap = &cx.player.snapshot;
        let text = volume_label(snap.volume, snap.muted);
        let label = egui::Label::new(
            egui::RichText::new(text).font(theme::regular(theme::size::CAPTION)).color(palette::text_dim()),
        )
        .selectable(false);
        ui.add(label).on_hover_text(tr("Volume (scroll to change)"));
        mute_button(ui, cx, 12.0);
        game_badge(ui, cx);
    });
    if ui.rect_contains_pointer(zone.response.rect) {
        wheel_volume(ui, cx, state);
    }
}

/// Window-level requests from the mini player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MiniAction {
    None,
    Exit,
    ToggleOnTop,
}

/// Tooltip of the sleep timer button.
fn sleep_tooltip(timer: Option<gengfi_model::SleepTimer>, now_ms: u64) -> String {
    match timer {
        Some(t) if t.end_of_track => tr("Sleep timer: pauses at the end of this track").into(),
        Some(t) => match t.ends_at_ms {
            Some(end) => {
                let mins = end.saturating_sub(now_ms).div_ceil(60_000);
                trf("Sleep timer: pauses in {mins} min", &[("mins", &mins.to_string())])
            }
            None => tr("Sleep timer").into(),
        },
        None => tr("Sleep timer").into(),
    }
}

/// The sleep timer menu.
fn sleep_menu(ui: &mut Ui, cx: &mut Cx<'_>, active: bool) {
    ui.label(egui::RichText::new(tr("Pause playback")).color(crate::theme::palette::text_dim()));
    for (label, minutes) in [
        (tr("In 15 minutes"), 15),
        (tr("In 30 minutes"), 30),
        (tr("In 45 minutes"), 45),
        (tr("In 1 hour"), 60),
        (tr("In 2 hours"), 120),
    ] {
        if ui.button(label).clicked() {
            cx.command(Command::SetSleepTimer { minutes: Some(minutes), end_of_track: false });
        }
    }
    if ui.button(tr("At the end of this track")).clicked() {
        cx.command(Command::SetSleepTimer { minutes: None, end_of_track: true });
    }
    if active {
        ui.separator();
        if ui.button(tr("Turn off the sleep timer")).clicked() {
            cx.command(Command::SetSleepTimer { minutes: None, end_of_track: false });
        }
    }
}

#[cfg(test)]
mod volume_tests {
    use super::{Wheel, to_volume, volume_label};
    use egui::{Event, Modifiers, MouseWheelUnit, vec2};

    fn wheel(unit: MouseWheelUnit, y: f32) -> Event {
        Event::MouseWheel {
            unit,
            delta: vec2(0.0, y),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: Modifiers::NONE,
        }
    }

    #[test]
    fn wheel_notches() {
        let mut w = Wheel::default();
        assert_eq!(w.notches(&[]), 0);
        assert_eq!(w.notches(&[wheel(MouseWheelUnit::Line, 1.0)]), 1, "wheel up: louder");
        assert_eq!(w.notches(&[wheel(MouseWheelUnit::Line, -1.0), wheel(MouseWheelUnit::Line, -1.0)]), -2);
        // High-resolution wheel: half notches add up.
        assert_eq!(w.notches(&[wheel(MouseWheelUnit::Line, 0.5)]), 0);
        assert_eq!(w.notches(&[wheel(MouseWheelUnit::Line, 0.5)]), 1);
        // Touchpad: 50 points make a notch.
        assert_eq!(w.notches(&[wheel(MouseWheelUnit::Point, 30.0)]), 0);
        assert_eq!(w.notches(&[wheel(MouseWheelUnit::Point, 30.0)]), 1);
        assert_eq!(w.notches(&[wheel(MouseWheelUnit::Page, -3.0)]), -1, "turning back drops the rest");
        let other = Event::PointerGone;
        assert_eq!(w.notches(&[other]), 0);
    }

    #[test]
    fn volume_values() {
        assert_eq!(volume_label(45, false), "45 %");
        assert_eq!(volume_label(45, true), "Muted");
        assert_eq!(to_volume(0.456), 46);
        assert_eq!(to_volume(1.2), 100);
        assert_eq!(to_volume(-0.1), 0);
    }
}

#[cfg(test)]
mod sleep_tests {
    use super::sleep_tooltip;
    use gengfi_model::SleepTimer;

    #[test]
    fn sleep_tooltips() {
        assert_eq!(sleep_tooltip(None, 0), "Sleep timer");
        let t = SleepTimer { ends_at_ms: Some(10 * 60_000 + 1), end_of_track: false };
        assert_eq!(sleep_tooltip(Some(t), 0), "Sleep timer: pauses in 11 min");
        let e = SleepTimer { ends_at_ms: None, end_of_track: true };
        assert!(sleep_tooltip(Some(e), 0).contains("end of this track"));
    }
}
