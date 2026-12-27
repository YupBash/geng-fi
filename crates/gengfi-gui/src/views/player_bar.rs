//! Bottom now-playing bar, and the compact mini player.
//!
//! The bar is topped by the slur seek bar (elapsed and total time at its
//! ends); below it: artwork + title + artist on the left, the transport in
//! the center, like / volume / queue / mini on the right.

use crate::format;
use crate::i18n::{tr, trf};
use crate::nav::Route;
use crate::shortcuts::keys;
use crate::theme::{self, Icon, palette};
use crate::views::{Cx, Intent, Managed};
use crate::widgets::slider::{SliderChange, thin_slider};
use crate::widgets::{art, buttons, common, slur, tracks};
use egui::{Align, Align2, CursorIcon, Layout, Rect, Sense, Ui, UiBuilder, pos2, vec2};
use gengfi_model::settings::SoundEffect;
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
    /// A song was just liked: hearts fly from its button.
    pub liked_at: Option<Instant>,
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
    // Only the host of a room moves in the song.
    let change = slur::seek(ui, id_salt, arc, rise, fraction(cx), duration, cx.managed.is_none());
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
        if playing && cx.visible {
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
    // Both sides stop before the transport: in the middle, or as far to the left
    // as the buttons on its right need.
    let modes = row.width() >= MODES_FROM;
    let badge = cx.game_mode.lowered().is_some();
    let width = transport_width(modes);
    let center = row.center().x.min(row.right() - 2.0 * MARGIN - Room::least(badge) - width / 2.0);
    let slot = Rect::from_center_size(pos2(center, row.center().y), vec2(width, row.height()));
    let left = Rect::from_min_max(row.min + vec2(MARGIN, 0.0), pos2(slot.left() - MARGIN, row.bottom()));
    let right = Rect::from_min_max(pos2(slot.right() + MARGIN, row.top()), row.max - vec2(MARGIN, 0.0));
    // The cover, and the title if some words fit.
    if left.width() >= ART {
        now_playing(ui, cx, left);
    }
    let mut c = child(ui, slot, Layout::left_to_right(Align::Center));
    transport(&mut c, cx, modes);
    let room = Room { modes, ..Room::share(right.width(), badge) };
    let mut r = child(ui, right, Layout::right_to_left(Align::Center));
    extras(&mut r, cx, state, queue_open, visualizer_open, room);
}

/// Margin of the bar, also kept between its three parts.
const MARGIN: f32 = 18.0;
/// Narrower, shuffle and repeat go in a menu.
const MODES_FROM: f32 = 640.0;
/// Shortest useful volume slider: without room for it, only the speaker shows.
const SHORTEST_VOLUME: f32 = 20.0;
/// Length of the volume slider when there is room for it.
const VOLUME_LENGTH: f32 = 96.0;
/// Width of [`extras`] without its slider: everything, or part of it in a menu.
const EXTRAS_WIDTH: f32 = 233.0;
const FOLDED_EXTRAS_WIDTH: f32 = 169.0;

/// How [`extras`] use the room they have.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Room {
    /// The visualizer, the sleep timer and the sound effects go in a menu.
    folded: bool,
    /// Shuffle and repeat are next to the transport, not in the menu.
    modes: bool,
    /// Length of the volume slider, 0 for none.
    slider: f32,
}

impl Room {
    /// Shares `width`; `badge`: the game controller is next to the volume.
    fn share(width: f32, badge: bool) -> Self {
        let width = if badge { width - BADGE_WIDTH - 4.0 } else { width };
        let folded = width < EXTRAS_WIDTH + VOLUME_LENGTH;
        let rest = if folded { FOLDED_EXTRAS_WIDTH } else { EXTRAS_WIDTH };
        let slider = (width - rest).min(VOLUME_LENGTH);
        Self { folded, modes: true, slider: if slider < SHORTEST_VOLUME { 0.0 } else { slider } }
    }

    /// The least room [`extras`] need.
    fn least(badge: bool) -> f32 {
        FOLDED_EXTRAS_WIDTH + if badge { BADGE_WIDTH + 4.0 } else { 0.0 }
    }
}

/// Artwork, title and artists of the current track.
fn now_playing(ui: &mut Ui, cx: &mut Cx<'_>, rect: Rect) {
    let Some(track) = cx.player.current_track().cloned() else {
        common::paint_elided(
            ui,
            pos2(rect.left(), rect.center().y),
            if cx.player.is_loading(cx.now_ms) { tr("Loading…") } else { tr("Nothing playing") },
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
    let title = common::paint_elided(
        ui,
        pos2(text_left, rect.center().y - 9.0),
        &track.title,
        theme::strong(theme::size::BODY),
        palette::text(),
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
    if let Some(managed) = cx.managed.clone() {
        managed_by(ui, cx, &managed);
        return;
    }
    let snap = &cx.player.snapshot;
    let (shuffle, repeat, playing) = (snap.shuffle, snap.repeat, cx.player.is_playing());
    let loading = cx.player.is_loading(cx.now_ms);
    if !loading && cx.player.is_loading(cx.now_ms + 200) {
        ui.ctx().request_repaint_after(Duration::from_millis(200));
    }
    ui.spacing_mut().item_spacing.x = if with_modes { 10.0 } else { 6.0 };
    if with_modes && buttons::icon_toggle(ui, Icon::Shuffle, 13.0, shuffle, tr("Shuffle")).clicked() {
        cx.command(Command::ToggleShuffle);
    }
    if buttons::icon_button(ui, Icon::Previous, 15.0, &keys(tr("Previous (Ctrl+Left)"))).clicked() {
        cx.command(Command::Previous);
    }
    if buttons::play_button(ui, playing, loading, if with_modes { 42.0 } else { 34.0 }).clicked() {
        cx.command(Command::TogglePlay);
    }
    if buttons::icon_button(ui, Icon::Next, 15.0, &keys(tr("Next (Ctrl+Right)"))).clicked() {
        cx.command(Command::Next);
    }
    if with_modes {
        let icon = if repeat == RepeatMode::One { Icon::RepeatOne } else { Icon::Repeat };
        if buttons::icon_toggle(ui, icon, 13.0, repeat != RepeatMode::Off, repeat_label(repeat)).clicked() {
            cx.command(Command::CycleRepeat);
        }
    }
}

/// In a friend's room, instead of the transport: who directs the music.
fn managed_by(ui: &mut Ui, cx: &mut Cx<'_>, managed: &Managed) {
    ui.spacing_mut().item_spacing.x = 6.0;
    if managed.paused_here && buttons::play_button(ui, false, cx.player.is_loading(cx.now_ms), 34.0).clicked() {
        cx.command(Command::Play);
    }
    let label = managed.label();
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    buttons::speak(&response, egui::Role::Button, &label);
    let strength = if response.hovered() { 0.24 } else { 0.15 };
    ui.painter().rect_filled(rect, rect.height() / 2.0, palette::accent().gamma_multiply(strength));
    let font = theme::strong(theme::size::SECONDARY);
    let text = common::elided(ui, &label, font, palette::text(), rect.width() - 44.0);
    let left = rect.center().x - (text.size().x + 20.0) / 2.0;
    common::paint_icon(ui, pos2(left + 7.0, rect.center().y), Icon::Radio, 13.0, palette::accent());
    ui.painter().galley(pos2(left + 20.0, rect.center().y - text.size().y / 2.0), text, palette::text());
    if response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(managed.why()).clicked() {
        cx.navigate(Route::Together);
    }
}

fn repeat_label(repeat: RepeatMode) -> &'static str {
    match repeat {
        RepeatMode::Off => tr("Repeat: off"),
        RepeatMode::All => tr("Repeat: all"),
        RepeatMode::One => tr("Repeat: one"),
    }
}

/// Right side, laid out right to left: mini, queue, volume, like.
fn extras(ui: &mut Ui, cx: &mut Cx<'_>, state: &mut BarState, queue_open: bool, visualizer_open: bool, room: Room) {
    ui.spacing_mut().item_spacing.x = 4.0;
    if buttons::icon_button(ui, Icon::Mini, 14.0, &keys(tr("Mini player (Ctrl+M)"))).clicked() {
        cx.emit(Intent::ToggleMini);
    }
    if buttons::icon_toggle(ui, Icon::Queue, 14.0, queue_open, &keys(tr("Queue (Ctrl+Q)"))).clicked() {
        cx.emit(Intent::ToggleQueuePanel);
    }
    if room.folded {
        more_menu(ui, cx, visualizer_open, room.modes);
    } else {
        if buttons::icon_toggle(ui, Icon::Stats, 14.0, visualizer_open, tr("Visualizer")).clicked() {
            cx.emit(Intent::ToggleVisualizer);
        }
        let sleep = cx.player.snapshot.sleep_timer;
        let tip = sleep_tooltip(sleep, cx.now_ms);
        let moon = buttons::icon_toggle(ui, Icon::Moon, 14.0, sleep.is_some(), &tip);
        egui::Popup::menu(&moon).show(|ui| sleep_menu(ui, cx, sleep.is_some()));
    }
    ui.add_space(8.0);
    volume(ui, cx, state, room.slider);
    if !room.folded {
        sound_effects(ui, cx);
    }
    if let Some(track) = cx.player.current_track().cloned() {
        let liked = cx.likes.status_of(&track) == LikeStatus::Like;
        let icon = if liked { Icon::HeartFilled } else { Icon::Heart };
        let tip = keys(if liked { tr("Unlike (Ctrl+L)") } else { tr("Like (Ctrl+L)") });
        let heart = buttons::icon_toggle(ui, icon, 15.0, liked, &tip);
        if let Some(at) = state.liked_at {
            let t = at.elapsed().as_secs_f32() / crate::custom::anim(HEARTS_SECS).max(0.001);
            if t < 1.0 {
                hearts(ui, heart.rect.center(), t);
            } else {
                state.liked_at = None;
            }
        }
        if heart.clicked() {
            cx.emit(Intent::ToggleLike(Box::new(track)));
        }
    }
}

const HEARTS_SECS: f32 = 0.9;

/// Hearts flying up from `from`, at `t` (0 to 1) of their way.
fn hearts(ui: &Ui, from: egui::Pos2, t: f32) {
    let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("hearts"));
    let painter = ui.ctx().layer_painter(layer);
    let out = 1.0 - (1.0 - t).powi(3);
    for i in 0..9 {
        // Each its own way: a fan, some further and bigger than others.
        let lean = (i as f32 - 4.0) / 4.0;
        let far = 46.0 + 13.0 * ((i * 5) % 4) as f32;
        let at = from + vec2(lean * 34.0 * out + (t * 9.0 + i as f32).sin() * 3.0, -far * out);
        let size = theme::fonts::snap_coarse(9.0 + 3.0 * ((i * 7) % 3) as f32);
        let color = palette::accent().gamma_multiply((1.0 - t).powf(0.7));
        painter.text(at, Align2::CENTER_CENTER, Icon::HeartFilled.glyph(), theme::icon_font(size), color);
    }
    ui.ctx().request_repaint();
}

/// What a narrow window has no room for; lit when one of them is on.
fn more_menu(ui: &mut Ui, cx: &mut Cx<'_>, visualizer_open: bool, modes: bool) {
    let snap = &cx.player.snapshot;
    let (shuffle, repeat) = (snap.shuffle, snap.repeat);
    let sleep = snap.sleep_timer.is_some();
    let sound = cx.player.snapshot.settings.sound != SoundEffect::None;
    let button = buttons::icon_toggle(ui, Icon::More, 14.0, visualizer_open || sleep || sound, tr("More actions"));
    egui::Popup::menu(&button).show(|ui| {
        if !modes && cx.managed.is_none() {
            if ui.selectable_label(shuffle, tr("Shuffle")).clicked() {
                cx.command(Command::ToggleShuffle);
            }
            if ui.selectable_label(repeat != RepeatMode::Off, repeat_label(repeat)).clicked() {
                cx.command(Command::CycleRepeat);
            }
            ui.separator();
        }
        if ui.button(tr("Visualizer")).clicked() {
            cx.emit(Intent::ToggleVisualizer);
        }
        ui.menu_button(tr("Sleep timer"), |ui| sleep_menu(ui, cx, sleep));
        ui.menu_button(tr("Sound effects"), |ui| sound_menu(ui, cx));
    });
}

/// Sound effects next to the volume: lit when one is on, a click lists them.
fn sound_effects(ui: &mut Ui, cx: &mut Cx<'_>) {
    let sound = cx.player.snapshot.settings.sound;
    let on = sound != SoundEffect::None;
    let tip = if on {
        format!("{} : {}", tr("Sound effects"), crate::views::playback::sound_label(sound))
    } else {
        tr("Sound effects").to_owned()
    };
    let button = buttons::icon_toggle(ui, Icon::Music, 14.0, on, &tip);
    egui::Popup::menu(&button).show(|ui| sound_menu(ui, cx));
}

/// The list of the sound effects.
fn sound_menu(ui: &mut Ui, cx: &mut Cx<'_>) {
    let settings = cx.player.snapshot.settings.clone();
    ui.set_min_width(170.0);
    for e in SoundEffect::ALL {
        let label = crate::views::playback::sound_label(e);
        let fits = cx.managed.is_none() || settings.sound.guest_may_pick(e);
        let mut radio = ui.add_enabled(fits, egui::RadioButton::new(settings.sound == e, label));
        if let Some(managed) = cx.managed.as_ref().filter(|_| !fits) {
            radio = radio.on_disabled_hover_text(managed.label());
        }
        if radio.clicked() && settings.sound != e {
            cx.command(Command::SetPlaybackSettings {
                settings: gengfi_model::settings::PlaybackSettings { sound: e, ..settings.clone() },
            });
            ui.close();
        }
    }
}

fn volume(ui: &mut Ui, cx: &mut Cx<'_>, state: &mut BarState, width: f32) {
    let snap = &cx.player.snapshot;
    let (volume, muted) = (snap.volume, snap.muted);
    let shown = if muted { 0.0 } else { f32::from(volume) / 100.0 };
    let zone = ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let (change, preview, on_slider) = match width {
            0.0 => (None, shown, false),
            _ => thin_slider(ui, "volume", shown, width, tr("Volume")),
        };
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
        let x = (slider.left() + slider.width() * preview).min(slider.right() - 12.0).max(slider.left() + 12.0);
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

const BADGE_WIDTH: f32 = 18.0;

/// Game controller badge while the Game companion keeps the music lowered.
fn game_badge(ui: &mut Ui, cx: &mut Cx<'_>) {
    let Some(lowered) = cx.game_mode.lowered() else {
        return;
    };
    let tip = lowered.tooltip();
    let (rect, response) = ui.allocate_exact_size(vec2(BADGE_WIDTH, 22.0), Sense::hover());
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
    if buttons::icon_button(&mut header, Icon::Expand, 12.0, &keys(tr("Back to the full window (Ctrl+M)"))).clicked() {
        action = MiniAction::Exit;
    }
    if buttons::icon_toggle(&mut header, Icon::Pin, 12.0, always_on_top, tr("Keep on top")).clicked() {
        action = MiniAction::ToggleOnTop;
    }
    if let Some(t) = &track {
        let liked = cx.likes.status_of(t) == LikeStatus::Like;
        let icon = if liked { Icon::HeartFilled } else { Icon::Heart };
        let tip = keys(if liked { tr("Unlike (Ctrl+L)") } else { tr("Like (Ctrl+L)") });
        if buttons::icon_toggle(&mut header, icon, 12.0, liked, &tip).clicked() {
            cx.emit(Intent::ToggleLike(Box::new(t.clone())));
        }
    }
    let text_left = art_rect.right() + 12.0;
    let text_w = (full.right() - 98.0 - text_left).max(20.0);
    let (title, artists) = match &track {
        Some(t) => (t.title.clone(), format::track_subtitle(t)),
        None if cx.player.is_loading(cx.now_ms) => (tr("Loading…").to_owned(), String::new()),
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
        Rect::from_min_max(pos2(row.right() - 88.0, row.top()), row.max),
        Layout::right_to_left(Align::Center),
    );
    // The same volume as the full bar, shorter: drag it, or scroll over it.
    volume(&mut v, cx, state, 52.0);
    slur_progress(ui, cx, strip, "mini-seek", 7.0);
    action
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
mod width_tests {
    use super::*;
    use crate::testing::{Item, Stage, song};
    use egui::Role;

    /// A window `width` wide, with a song in its bar.
    fn stage(width: f32) -> Stage {
        let mut stage = Stage::new(vec2(width, 540.0));
        stage.load(song("dQw4w9WgXcQ", "Never Gonna Give You Up"));
        stage
    }

    #[test]
    fn a_guest_sees_who_directs_the_music_instead_of_the_buttons() {
        for width in [1280.0, 720.0, 480.0] {
            let mut stage = stage(width);
            stage.managed = Some(Managed { name: "Ben".into(), paused_here: false });
            stage.frame(vec![], &mut draw);
            stage.frame(vec![], &mut draw);
            assert!(stage.texts.iter().any(|t| t.starts_with("Managed")), "{width}: {:?}", stage.texts);
            let named = |start: &str| stage.items.iter().any(|i| i.label.starts_with(start));
            assert!(!named("Next") && !named("Previous") && !named("Shuffle"), "{width}");
            assert!(named("Mute"), "{width}: the volume stays theirs");
        }
    }

    fn draw(ui: &mut Ui, cx: &mut Cx<'_>) {
        let bar = egui::Panel::bottom("player-bar").exact_size(HEIGHT).frame(egui::Frame::new());
        bar.show(ui, |ui| show(ui, cx, &mut BarState::default(), false, false));
    }

    #[test]
    fn what_a_narrow_window_has_no_room_for_is_in_a_menu() {
        let mut wide = stage(1280.0);
        wide.frame(vec![], &mut draw);
        assert!(wide.shows("Visualizer") && wide.shows("Sleep timer") && wide.shows("Sound effects"));
        assert!(!wide.shows("More actions"), "everything is there already");

        let mut narrow = stage(720.0);
        narrow.frame(vec![], &mut draw);
        assert!(!narrow.shows("Visualizer") && !narrow.shows("Sleep timer") && !narrow.shows("Sound effects"));
        narrow.click("More actions", &mut draw);
        assert!(narrow.shows("Sleep timer") && narrow.shows("Sound effects"));
        narrow.click("Visualizer", &mut draw);
        assert!(matches!(narrow.intents[..], [Intent::ToggleVisualizer]), "{}", narrow.intents.len());
        assert!(!narrow.shows("Visualizer"), "the menu closes");
    }

    #[test]
    fn the_room_is_shared_without_overflowing() {
        for width in 211..700 {
            for badge in [false, true] {
                let room = Room::share(width as f32, badge);
                let rest = if room.folded { FOLDED_EXTRAS_WIDTH } else { EXTRAS_WIDTH };
                let used = rest + room.slider + if badge { BADGE_WIDTH + 4.0 } else { 0.0 };
                assert!(used <= width as f32 || room.slider == 0.0, "{width}: {room:?}");
                assert!(room.slider == 0.0 || (SHORTEST_VOLUME..=VOLUME_LENGTH).contains(&room.slider), "{room:?}");
            }
        }
        assert_eq!(Room::share(700.0, false), Room { folded: false, modes: true, slider: VOLUME_LENGTH });
        assert_eq!(Room::share(Room::least(true), true).slider, 0.0);
    }

    #[test]
    fn the_bar_shows_that_music_is_coming() {
        let mut stage = Stage::new(vec2(1280.0, 540.0));
        stage.frame(vec![], &mut draw);
        assert!(stage.reads("Nothing playing"));
        let play = Command::PlayPlaylist { playlist_id: "PL1".into(), start_index: 0, shuffle: false };
        stage.player.optimistic(&play, stage.now_ms);
        stage.wait(1_000, &mut draw);
        assert!(stage.reads("Loading…") && !stage.reads("Nothing playing"), "{:?}", stage.texts);
    }

    #[test]
    fn shuffle_and_repeat_stay_reachable_in_the_smallest_window() {
        let mut tiny = stage(480.0);
        tiny.frame(vec![], &mut draw);
        assert!(!tiny.shows("Shuffle"));
        tiny.click("More actions", &mut draw);
        assert!(tiny.shows("Shuffle") && tiny.shows("Repeat: off"));
    }

    /// The controls under the seek bar.
    fn controls(stage: &Stage) -> Vec<Item> {
        let control =
            |i: &&Item| matches!(i.role, Role::Button | Role::Slider) && i.rect.top() > 540.0 - HEIGHT + SLUR_STRIP;
        stage.items.iter().filter(control).cloned().collect()
    }

    #[test]
    fn no_control_covers_another() {
        // From the smallest window with the interface at 200 %.
        for width in (360..=1600).step_by(40) {
            let mut stage = stage(width as f32);
            stage.frame(vec![], &mut draw);
            let all = controls(&stage);
            assert!(all.len() >= 8, "{width}: {all:?}");
            for (i, a) in all.iter().enumerate() {
                assert!(a.rect.left() >= 0.0 && a.rect.right() <= width as f32, "{width}: {a:?} is cut");
                for b in &all[i + 1..] {
                    assert!(!a.rect.shrink(0.5).intersects(b.rect), "{width}: {:?} covers {:?}", a.label, b.label);
                }
            }
        }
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
