//! Screens and the pieces they share, sized for fingers.

pub mod field;
pub mod library;
pub mod lyrics;
pub mod more;
pub mod pages;
pub mod player;
pub mod playlist_menu;
pub mod scrobble;
pub mod song_menu;
pub mod stats;
pub mod together;

use crate::app::{DIM, MobileApp, Move, RAISED, SURFACE, Screen, Sheet, TEXT, accent, bg};
use crate::i18n::tr;
use crate::icons::{self, Icon};
use egui::{Color32, FontId, Rect, Response, RichText, Sense, Ui, pos2, vec2};
use gengfi_model::{Command, GengfiError, MediaItem, Track};

pub const NAV_HEIGHT: f32 = 64.0;
pub const MINI_HEIGHT: f32 = 60.0;
pub const MINI_GAP: f32 = 4.0;
pub const PAD: f32 = 16.0;
/// The rounding of corners: covers in lists; big covers, tiles and cards;
/// sheets and panels. What is round is round for good.
pub const SMALL: f32 = 6.0;
pub const MEDIUM: f32 = 8.0;
pub const LARGE: f32 = 12.0;
/// What went wrong, and what can't be undone.
pub const RED: Color32 = Color32::from_rgb(0xF0, 0x5D, 0x5D);
/// The words on the accent color.
pub const INK: Color32 = Color32::BLACK;
/// The least height and width of what a finger taps.
pub const TOUCH: f32 = 48.0;

/// The bold font, for titles.
pub fn strong(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name(crate::perf::STRONG.into()))
}

/// The mascot, standing at the middle of a line of its own: the companion
/// chosen in the settings, else the cat.
pub fn mascot(ui: &mut Ui, app: &MobileApp, walking: bool) {
    use crate::look::Buddy;
    let buddy = if app.look.buddy == Buddy::None { Buddy::Cat } else { app.look.buddy };
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 72.0), Sense::hover());
    let time = ui.input(|i| i.time);
    let walking = walking && !crate::perf::economy();
    crate::buddy::paint_scaled(ui.painter(), buddy, rect.center_bottom(), walking, time, 5.0);
    if walking {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
    }
}

/// Nothing to show here: the mascot, what is missing, and what to do about it.
pub fn empty(ui: &mut Ui, app: &MobileApp, title: &str, text: &str) {
    ui.add_space((ui.clip_rect().height() * 0.12).clamp(16.0, 96.0));
    mascot(ui, app, false);
    ui.add_space(12.0);
    egui::Frame::new().inner_margin(egui::Margin::symmetric(32, 0)).show(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(title).font(strong(18.0)));
            if !text.is_empty() {
                ui.label(RichText::new(text).size(14.5).color(DIM));
            }
        });
    });
    ui.add_space(12.0);
}

pub fn style(ctx: &egui::Context) {
    // Economy mode: no anti-aliasing fringe around shapes (about half the
    // triangles to draw; on a phone's dense screen it hardly shows).
    ctx.tessellation_options_mut(|o| o.feathering = !crate::perf::economy());
    ctx.set_visuals(egui::Visuals::dark());
    ctx.global_style_mut(|s| {
        use egui::TextStyle::*;
        s.text_styles.insert(Body, FontId::proportional(16.0));
        s.text_styles.insert(Button, FontId::proportional(16.0));
        s.text_styles.insert(Heading, strong(24.0));
        s.text_styles.insert(Small, FontId::proportional(13.0));
        s.spacing.item_spacing = vec2(10.0, 10.0);
        s.spacing.button_padding = vec2(16.0, 10.0);
        s.spacing.interact_size.y = 44.0;
        s.spacing.scroll.floating = true;
        s.visuals.panel_fill = bg();
        s.visuals.window_fill = SURFACE;
        s.visuals.override_text_color = Some(TEXT);
        s.visuals.selection.bg_fill = accent();
        s.visuals.widgets.inactive.weak_bg_fill = SURFACE;
        s.visuals.widgets.inactive.corner_radius = 22.0.into();
        s.visuals.widgets.hovered.corner_radius = 22.0.into();
        s.visuals.widgets.active.corner_radius = 22.0.into();
    });
}

pub fn starting(ui: &mut Ui, app: &MobileApp) {
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() / 2.0 - 80.0);
        mascot(ui, app, true);
        ui.add_space(12.0);
        ui.label(RichText::new(tr("Starting Geng-fi…")).color(DIM));
    });
}

/// A short word about what just happened, above the tabs (`below`: what the
/// system bar or the keyboard takes at the bottom).
pub fn toast(ctx: &egui::Context, text: &str, mini: bool, below: f32) {
    let lift = below + NAV_HEIGHT + if mini { MINI_HEIGHT + MINI_GAP } else { 0.0 } + 16.0;
    egui::Area::new(egui::Id::unique("toast"))
        .anchor(egui::Align2::CENTER_BOTTOM, vec2(0.0, -lift))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(Color32::from_rgb(0xEE, 0xEE, 0xF2))
                .corner_radius(MEDIUM)
                .inner_margin(egui::Margin::symmetric(16, 12))
                .show(ui, |ui| {
                    ui.set_max_width(320.0);
                    ui.label(RichText::new(text).color(INK));
                });
        });
}

/// 0 → 1 over `secs` since `since`, eased (fast, then gently settling).
pub fn eased(since: std::time::Instant, secs: f32) -> f32 {
    let t = (since.elapsed().as_secs_f32() / secs).clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// The one flat color a cover gives to the player: its hue, dark enough for
/// every text on it. A grey cover gives a grey.
pub fn cover_tone(cover: Option<Color32>) -> Color32 {
    let Some(color) = cover else { return RAISED };
    let (hue, saturation, _) = player::to_hsl(color);
    let saturation = if saturation < 0.08 { 0.0 } else { (saturation * 0.55).clamp(0.20, 0.42) };
    let mut light = 0.13;
    loop {
        let tone = player::from_hsl(hue, saturation, light);
        // Greens and yellows look lighter than the others.
        if luminance(tone) < 0.0135 || light < 0.05 {
            return tone;
        }
        light -= 0.005;
    }
}

/// How light a color looks (relative luminance, 0..=1).
fn luminance(c: Color32) -> f32 {
    let linear = |v: u8| {
        let v = f32::from(v) / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * linear(c.r()) + 0.7152 * linear(c.g()) + 0.0722 * linear(c.b())
}

/// The whole screen: the page (sliding in) with the mini player and the
/// tabs, or the player; and the sheet over them. Between the mini player and
/// the player, the one grows into the other.
pub fn screen(ui: &mut Ui, app: &mut MobileApp) {
    let rect = ui.max_rect();
    let screen = app.screen().clone();
    let (at, how) = app.moved;
    let vertical = matches!(how, Move::Up | Move::Down);
    // No transitions in economy mode: each one redraws the screen many times.
    let t = if crate::perf::economy() { 1.0 } else { eased(at, if vertical { MORPH_SECS } else { 0.24 }) };
    if t < 1.0 {
        ui.ctx().request_repaint();
    }
    let morph = vertical && t < 1.0 && app.current().is_some();
    if screen == Screen::Player && !morph {
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        player::full(&mut child, app, false);
    } else {
        // While the player opens, the page it opens from stays beneath.
        let under = if screen == Screen::Player {
            app.stack.iter().rev().nth(1).cloned().unwrap_or(Screen::Home)
        } else {
            screen.clone()
        };
        // The keyboard covers the tabs: the page ends above it.
        let end = (rect.max.y - NAV_HEIGHT).min(ui.ctx().content_rect().max.y - app.keyboard);
        let body = Rect::from_min_max(rect.min, pos2(rect.max.x, end.max(rect.min.y + 80.0)));
        let shift = match how {
            Move::Forward => vec2((1.0 - t) * 60.0, 0.0),
            Move::Back => vec2(-(1.0 - t) * 60.0, 0.0),
            Move::Tab => vec2(0.0, (1.0 - t) * 18.0),
            Move::Up | Move::Down => vec2(0.0, 0.0),
        };
        let mut page_ui = ui.new_child(egui::UiBuilder::new().max_rect(body.translate(shift)));
        page_ui.set_clip_rect(body);
        if t < 1.0 && !vertical {
            page_ui.multiply_opacity(0.2 + 0.8 * t);
        }
        page(&mut page_ui, app, &under);
        bottom(ui, app, rect, !morph);
        if morph {
            // Taps wait for the player to settle (nothing beneath takes them).
            ui.interact(rect, ui.scope_id().with("growing"), Sense::click_and_drag());
            let p = if how == Move::Up { t } else { 1.0 - t };
            grow(ui, app, rect, p);
        }
    }
    if app.sheet.is_some() {
        player::sheet(ui.ctx(), app, rect);
    }
}

/// How long the mini player takes to grow into the player, and back.
const MORPH_SECS: f32 = 0.42;

/// The mini player's card on a screen `rect`, and its cover.
fn mini_card(rect: Rect) -> (Rect, Rect) {
    let top = rect.max.y - NAV_HEIGHT - MINI_GAP - MINI_HEIGHT;
    let card = Rect::from_min_size(pos2(rect.min.x + 8.0, top), vec2(rect.width() - 16.0, MINI_HEIGHT));
    (card, Rect::from_min_size(card.min + vec2(8.0, 8.0), vec2(44.0, 44.0)))
}

fn lerp_rect(a: Rect, b: Rect, t: f32) -> Rect {
    Rect::from_min_max(a.min.lerp(b.min, t), a.max.lerp(b.max, t))
}

/// The mini player halfway (`p`, 0 → 1) to the full player: its card swells
/// to fill the screen in the cover's color, its words fade as the player's
/// appear, and the cover flies from the card to its place. Only drawn: taps
/// go through to nothing until it settles.
fn grow(ui: &Ui, app: &mut MobileApp, rect: Rect, p: f32) {
    let Some(track) = app.current().cloned() else { return };
    let (card, mini_art) = mini_card(rect);
    let (spot, spot_round) = player::cover_spot(app, rect);
    // The mini player and the player have the same color.
    let tone = cover_tone(app.art.accent(&track.thumbnails));
    let smooth = |a: f32, b: f32| {
        let x = ((p - a) / (b - a)).clamp(0.0, 1.0);
        x * x * (3.0 - 2.0 * x)
    };
    egui::Area::new(egui::Id::unique("player-grow"))
        .order(egui::Order::Middle)
        .interactable(false)
        .fixed_pos(rect.min)
        .show(ui.ctx(), |ui| {
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            // Under the system's bars too.
            let all = ui.ctx().content_rect();
            ui.set_clip_rect(all);
            let shape = lerp_rect(card, all, p);
            let radius = MEDIUM * (1.0 - p).powi(2);
            ui.painter().rect_filled(shape, radius, tone);
            // The mini player's words, fading out as the card grows.
            let fade = 1.0 - smooth(0.0, 0.3);
            if fade > 0.0 {
                let x = shape.min.x + 64.0;
                let w = card.width() - 44.0 - 24.0 - 104.0;
                let title = TEXT.gamma_multiply(fade);
                text_line(&ui, pos2(x, shape.min.y + 11.0), &track.title, 15.0, title, w);
                text_line(&ui, pos2(x, shape.min.y + 32.0), &artists(&track), 13.0, title.gamma_multiply(0.7), w);
            }
            // The player rising into it.
            let show = smooth(0.35, 1.0);
            if show > 0.0 {
                let mut inner =
                    ui.new_child(egui::UiBuilder::new().max_rect(rect.translate(vec2(0.0, (1.0 - p) * 48.0))));
                inner.set_clip_rect(shape);
                inner.multiply_opacity(show);
                player::full(&mut inner, app, true);
            }
            // The cover on its way (over the lyrics, it fades as it goes).
            let mut fly = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            if app.show_lyrics {
                fly.multiply_opacity(1.0 - smooth(0.2, 0.9));
            }
            let at = lerp_rect(mini_art, spot, p);
            let round = SMALL + (spot_round - SMALL) * p;
            let px = crate::art::Art::pixels(&fly, spot.width());
            app.art.paint_px(&fly, &app.net, at, &track.thumbnails, round, px);
        });
}

/// A list moved by hand, between two frames.
#[derive(Clone, Default)]
struct Touch {
    /// Where the finger was lately (its height, or sideways), with the times (s).
    trail: Vec<(f64, f32)>,
    /// Glide speed after the finger lifted (points per second).
    speed: f32,
    /// When the last glide step was drawn.
    at: f64,
    /// The glide a new touch stopped: a swipe the same way adds to it.
    carry: f32,
    /// The last step, and where it left the list.
    step: f32,
    offset: f32,
}

/// How far to scroll a list in `area` this frame, by hand: follows the
/// finger, then glides. egui won't drag a list from a finger on a button,
/// and most of a list is buttons (songs, cards): call [`touch_scrolled`]
/// once they are drawn.
pub fn touch_scroll(ui: &Ui, key: impl std::hash::Hash + std::fmt::Debug, area: Rect) -> f32 {
    touch_scroll_except(ui, key, area, None)
}

/// [`touch_scroll`], but a touch starting in `except` (a handle drawn over
/// the list) doesn't move the list.
fn touch_scroll_except(ui: &Ui, key: impl std::hash::Hash + std::fmt::Debug, area: Rect, except: Option<Rect>) -> f32 {
    touch_scroll_along(ui, key, area, except, 1)
}

/// [`touch_scroll`] sideways (`axis` 0) or up and down (1).
fn touch_scroll_along(
    ui: &Ui,
    key: impl std::hash::Hash + std::fmt::Debug,
    area: Rect,
    except: Option<Rect>,
    axis: usize,
) -> f32 {
    /// Fastest glide, in points per second (Android's own fling limit).
    const MAX_SPEED: f32 = 8000.0;
    /// How long the finger's moves are remembered to measure its speed, and
    /// how long it may rest before lifting and still throw the list. Long
    /// enough for a slow phone's frames.
    const WINDOW: f64 = 0.15;
    let id = ui.make_persistent_id(key);
    let mut t: Touch = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    let (now, pressed, released, down, origin, pos, delta) = ui.input(|i| {
        let p = &i.pointer;
        (
            i.time,
            p.any_pressed(),
            p.any_released(),
            p.primary_down(),
            p.press_origin(),
            p.interact_pos(),
            p.delta()[axis],
        )
    });
    if pressed {
        // A new touch stops the glide (and remembers it, for a repeat swipe).
        t.carry = t.speed;
        t.speed = 0.0;
        t.trail.clear();
    }
    let mut step = 0.0;
    let dragging = match (origin, pos) {
        (Some(from), Some(at)) if down && area.contains(from) && !except.is_some_and(|e| e.contains(from)) => {
            let moved = at - from;
            moved[axis].abs() >= moved[1 - axis].abs() && moved[axis].abs() > 10.0
        }
        _ => false,
    };
    if dragging {
        step = delta;
        if let Some(at) = pos {
            t.trail.push((now, at[axis]));
            t.trail.retain(|(time, _)| now - time <= WINDOW);
        }
        ui.ctx().request_repaint();
    } else if released && !t.trail.is_empty() {
        // The finger's last move, made in the frame it lifted.
        step = delta;
        if let Some(at) = pos {
            t.trail.push((now, at[axis]));
        }
        // Speed over the last moves, from the real times of the frames
        // (they come irregularly).
        if let (Some(first), Some(last)) = (t.trail.first(), t.trail.last()) {
            let span = (last.0 - first.0) as f32;
            if span > 0.01 && now - last.0 < WINDOW {
                t.speed = (last.1 - first.1) / span;
            }
        }
        if t.speed.abs() < 150.0 {
            t.speed = 0.0;
        } else if t.speed * t.carry > 0.0 {
            // Swiping again the same way while it glides: faster still.
            t.speed += t.carry;
        }
        t.speed = t.speed.clamp(-MAX_SPEED, MAX_SPEED);
        t.carry = 0.0;
        t.trail.clear();
        t.at = now;
        ui.ctx().request_repaint();
    } else if t.speed != 0.0 {
        // A slow frame moves further, so the glide keeps its real speed.
        let dt = ((now - t.at) as f32).clamp(0.0, 0.1);
        t.at = now;
        step = t.speed * dt;
        t.speed *= (-3.0 * dt).exp();
        if t.speed.abs() < 25.0 {
            t.speed = 0.0;
        }
        ui.ctx().request_repaint();
    }
    t.step = step;
    ui.data_mut(|d| d.insert_temp(id, t));
    step
}

/// To call once a list scrolled by [`touch_scroll`] is drawn, `offset` being
/// how far down it is: a finger on a gliding list only stops it, whatever is
/// underneath, and the glide ends with the list.
pub fn touch_scrolled(ui: &Ui, key: impl std::hash::Hash + std::fmt::Debug, area: Rect, offset: f32) {
    /// Slow enough to aim at a song (points per second): a tap counts again.
    const SLOW: f32 = 100.0;
    let id = ui.make_persistent_id(key);
    let mut t: Touch = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    if t.step != 0.0 && offset == t.offset {
        t.speed = 0.0;
    }
    t.offset = offset;
    if t.speed.abs() > SLOW {
        // Above the list: it takes the next touch.
        ui.interact(area, id.with("gliding"), Sense::click());
    }
    ui.data_mut(|d| d.insert_temp(id, t));
}

/// What a sheet lists, scrolled by hand when it is taller than the sheet.
pub fn scrolled<R>(ui: &mut Ui, key: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let area = ui.available_rect_before_wrap();
    let step = touch_scroll(ui, key, area);
    let out = egui::ScrollArea::vertical()
        .id_salt(key)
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
            add(ui)
        });
    touch_scrolled(ui, key, area, out.state.clamped_offset().y);
    out.inner
}

/// The fast-scroll handle of a long page, between two frames.
#[derive(Clone, Copy, Default)]
struct Fast {
    /// The page is long enough to want it.
    long: bool,
    /// The offset and the largest offset last seen, and when the offset
    /// last changed (s).
    last: f32,
    max: f32,
    moved_at: f64,
    /// The handle is held, this far below the thumb's top.
    held: bool,
    grab: f32,
    /// How far the page is pulled down past its top.
    pull: f32,
    /// Where the held handle sends the page, next frame.
    jump: Option<f32>,
}

/// How long the handle stays after the page stops moving (s).
const FAST_LINGER: f64 = 1.5;
/// The strip along the right edge the handle runs in (points).
const FAST_STRIP: f32 = 40.0;
const FAST_THUMB: f32 = 56.0;

/// The current page, scrolled by hand. A long page (a big playlist) also
/// gets a handle along the right edge, under the thumb: it shows while the
/// page moves, and dragging it moves through the whole page at once. Only
/// the handle itself takes a touch: a swipe anywhere else on the edge still
/// scrolls the page.
pub fn page(ui: &mut Ui, app: &mut MobileApp, screen: &Screen) {
    let rect = ui.max_rect();
    let key = format!("{screen:?}");
    let mini = app.current().is_some();
    let fast_id = ui.make_persistent_id(("fast", &key));
    let mut fast: Fast = ui.data(|d| d.get_temp(fast_id)).unwrap_or_default();
    let now = ui.input(|i| i.time);
    let lift = if mini { MINI_HEIGHT + MINI_GAP + 8.0 } else { 8.0 };
    let track =
        Rect::from_min_max(pos2(rect.max.x - FAST_STRIP, rect.min.y + 8.0), pos2(rect.max.x, rect.max.y - lift));
    let room = (track.height() - FAST_THUMB).max(1.0);
    let thumb_top =
        |offset: f32, max: f32| track.min.y + if max > 0.0 { (offset / max).clamp(0.0, 1.0) } else { 0.0 } * room;
    let shown = fast.long && (fast.held || now - fast.moved_at < FAST_LINGER);
    // Where a finger takes the handle: the thumb, a little taller, across the strip.
    let top = thumb_top(fast.last, fast.max);
    let grip = Rect::from_min_max(pos2(track.min.x, top - 14.0), pos2(track.max.x, top + FAST_THUMB + 14.0));
    // Neither on the mini player, which has its own swipes, nor under a sheet.
    app.reach = match app.sheet {
        Some(_) => Rect::NOTHING,
        None if mini => Rect::from_min_max(rect.min, rect.max - vec2(0.0, MINI_HEIGHT + MINI_GAP)),
        None => rect,
    };
    let step = touch_scroll_except(ui, ("fling", &key), app.reach, shown.then_some(grip));
    let mut area = egui::ScrollArea::vertical()
        .id_salt(("page", &key))
        .auto_shrink([false, false])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        // Animated, each frame's step would start from where the last
        // animation had got to: a fast swipe lost half its distance.
        .animated(step == 0.0 && fast.jump.is_none())
        .scroll_source(egui::scroll_area::ScrollSource {
            drag: egui::scroll_area::DragScroll::Never,
            ..Default::default()
        });
    if let Some(y) = fast.jump.take() {
        area = area.vertical_scroll_offset(y);
    }
    let out = area.show(ui, |ui| {
        if step != 0.0 {
            ui.scroll_with_delta_animation(egui::vec2(0.0, step), egui::style::ScrollAnimation::none());
        }
        ui.set_width(ui.available_width());
        match screen {
            Screen::Home => pages::home(ui, app),
            Screen::Search => pages::search(ui, app),
            Screen::Library => library::show(ui, app),
            Screen::Stats => stats::show(ui, app),
            Screen::More => more::show(ui, app),
            Screen::Detail(key) => pages::detail(ui, app, key),
            Screen::Together => together::show(ui, app),
            Screen::Player => {}
        }
        // Room to scroll the last items above the mini player.
        ui.add_space(if mini { MINI_HEIGHT + MINI_GAP + 24.0 } else { 24.0 });
    });
    let view = out.inner_rect.height();
    let max = (out.content_size.y - view).max(0.0);
    let offset = out.state.clamped_offset().y.clamp(0.0, max);
    touch_scrolled(ui, ("fling", &key), app.reach, offset);
    fast.long = max > view * 3.0;
    fast.max = max;
    if (offset - fast.last).abs() > 0.5 {
        fast.last = offset;
        fast.moved_at = now;
    }
    if !fast.long {
        fast.held = false;
    } else if shown || fast.held {
        let r = ui.interact(grip, fast_id.with("handle"), Sense::drag());
        if r.drag_started() {
            fast.held = true;
            // Held where it was taken: the thumb doesn't jump to the finger.
            let from = ui.input(|i| i.pointer.press_origin()).map_or(top + FAST_THUMB / 2.0, |p| p.y);
            fast.grab = (from - top).clamp(0.0, FAST_THUMB);
        }
        if fast.held
            && r.dragged()
            && let Some(p) = r.interact_pointer_pos()
        {
            let f = ((p.y - fast.grab - track.min.y) / room).clamp(0.0, 1.0);
            fast.jump = Some(f * max);
            fast.moved_at = now;
            ui.ctx().request_repaint();
        }
        if r.drag_stopped() || !ui.input(|i| i.pointer.any_down()) {
            fast.held = false;
        }
        // Fades out once the page has been still a moment.
        let fade = if fast.held { 1.0 } else { ((FAST_LINGER - (now - fast.moved_at)) / 0.3).clamp(0.0, 1.0) as f32 };
        if fade > 0.0 {
            let w = if fast.held { 10.0 } else { 6.0 };
            let y = thumb_top(fast.jump.unwrap_or(offset), max);
            let thumb = Rect::from_min_size(pos2(track.max.x - 8.0 - w, y), egui::vec2(w, FAST_THUMB));
            let color = if fast.held { accent() } else { TEXT.gamma_multiply(0.55) };
            ui.painter().rect_filled(thumb, w / 2.0, color.gamma_multiply(fade));
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
        }
    }
    pull_down(ui, app, screen, &mut fast.pull, step, offset);
    ui.data_mut(|d| d.insert_temp(fast_id, fast));
}

/// Pulling a page down from its top loads it again: a disc comes with the
/// finger, its ring closing until it is far enough.
fn pull_down(ui: &Ui, app: &mut MobileApp, screen: &Screen, pull: &mut f32, step: f32, offset: f32) {
    /// The way of the finger that is enough.
    const ENOUGH: f32 = 110.0;
    /// An answer that never comes stops being waited for.
    const PATIENCE: std::time::Duration = std::time::Duration::from_secs(20);
    let down = ui.input(|i| i.pointer.primary_down());
    if down && offset <= 0.0 && (step > 0.0 || *pull > 0.0) && app.refreshes(screen) {
        *pull = (*pull + step).clamp(0.0, ENOUGH * 1.4);
    } else if !down || offset > 0.0 {
        if *pull >= ENOUGH && !down {
            app.refresh(screen);
        }
        *pull = 0.0;
    }
    app.refreshing.take_if(|t| t.elapsed() > PATIENCE);
    let busy = app.refreshing.is_some();
    if !busy && *pull <= 12.0 {
        return;
    }
    let area = ui.max_rect();
    let center = pos2(area.center().x, area.min.y + if busy { 40.0 } else { *pull * 0.5 - 12.0 });
    let painter = ui.painter().with_clip_rect(area);
    painter.circle_filled(center, 20.0, RAISED);
    if busy {
        return waiting(ui, center, 10.0, accent());
    }
    let done = (*pull / ENOUGH).min(1.0);
    let arc = (0..=24).map(|i| {
        center + 10.0 * egui::Vec2::angled(i as f32 / 24.0 * done * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2)
    });
    let color = if done >= 1.0 { accent() } else { DIM };
    painter.add(egui::Shape::line(arc.collect(), egui::Stroke::new(2.0, color)));
}

/// A big page title, with a back arrow under the tabs' own pages.
pub fn header(ui: &mut Ui, app: &mut MobileApp, title: &str, back: bool) {
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.add_space(if back { 4.0 } else { PAD });
        if back && icon_button(ui, Icon::Back, TOUCH, TEXT).clicked() {
            app.back();
        }
        ui.label(RichText::new(title).font(strong(28.0)));
    });
    ui.add_space(8.0);
}

/// Chips side by side: their own height keeps the lines apart.
pub const CHIPS: egui::Vec2 = vec2(8.0, 0.0);

/// A small rounded choice: filled when `on`.
pub fn chip(ui: &mut Ui, label: &str, on: bool) -> Response {
    let font = FontId::proportional(14.5);
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, TEXT);
    // Taller for the finger than for the eye.
    let size = vec2(galley.size().x + 30.0, TOUCH);
    let (touch, r) = ui.allocate_exact_size(size, Sense::click());
    let rect = touch.shrink2(vec2(0.0, 6.0));
    if ui.is_rect_visible(rect) {
        let (fill, text) = if on { (TEXT, INK) } else { (RAISED, TEXT) };
        let fill = if r.is_pointer_button_down_on() { fill.gamma_multiply(0.8) } else { fill };
        ui.painter().rect_filled(rect, 18.0, fill);
        ui.painter().galley_with_override_text_color(rect.center() - galley.size() / 2.0, galley, text);
    }
    r
}

/// An on/off switch, moving to where it is set. Only drawn: its whole line
/// is tapped.
fn switch(ui: &mut Ui, on: bool) {
    let (rect, r) = ui.allocate_exact_size(vec2(50.0, 30.0), Sense::hover());
    let k = ui.ctx().animate_bool_with_time(r.id, on, 0.15);
    let fill = lerp_color(Color32::from_rgb(0x3A, 0x3A, 0x40), accent(), k);
    ui.painter().rect_filled(rect, 15.0, fill);
    let x = egui::lerp(rect.left() + 15.0..=rect.right() - 15.0, k);
    ui.painter().circle_filled(pos2(x, rect.center().y), 11.5, TEXT);
}

pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

/// A rounded panel grouping settings, kept off the screen's edges.
pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    padded(ui, |ui| {
        egui::Frame::new()
            .fill(SURFACE)
            .corner_radius(LARGE)
            .inner_margin(egui::Margin::symmetric(16, 14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                add(ui)
            })
            .inner
    })
}

/// A setting with a switch: title, an optional line under it.
pub fn toggle_row(ui: &mut Ui, title: &str, detail: &str, on: bool) -> bool {
    let behind = ui.painter().add(egui::Shape::Noop);
    let line = ui.horizontal(|ui| {
        ui.set_min_height(TOUCH);
        let w = ui.available_width() - 60.0;
        ui.vertical(|ui| {
            ui.set_width(w);
            ui.label(RichText::new(title).size(16.0));
            if !detail.is_empty() {
                ui.label(RichText::new(detail).size(13.0).color(DIM));
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            switch(ui, on);
        });
    });
    let rect = line.response.rect;
    let r = ui.interact(rect, line.response.id.with("line"), Sense::click());
    if r.is_pointer_button_down_on() {
        ui.painter().set(behind, egui::Shape::rect_filled(rect.expand2(vec2(8.0, 2.0)), MEDIUM, PRESSED));
    }
    r.clicked()
}

/// Over a line or a button while a finger is on it.
pub const PRESSED: Color32 = Color32::from_rgba_premultiplied(30, 30, 30, 30);

pub fn icon_button(ui: &mut Ui, icon: Icon, size: f32, color: Color32) -> Response {
    let (rect, r) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    if r.is_pointer_button_down_on() {
        ui.painter().circle_filled(rect.center(), size / 2.0, PRESSED);
    }
    icons::paint(ui.painter(), rect.shrink(size * 0.22), icon, color);
    r
}

/// A section's title with "Show all" at its end: true when it is tapped.
pub fn section_with_all(ui: &mut Ui, title: &str) -> bool {
    ui.add_space(14.0);
    let mut all = false;
    ui.horizontal(|ui| {
        ui.add_space(PAD);
        ui.label(RichText::new(title).font(strong(19.0)));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(PAD);
            let text = RichText::new(tr("Show all")).size(14.0).color(accent());
            let label = ui.label(text);
            // Room for a finger around the words.
            let touch = label.rect.expand2(vec2(PAD, 13.0));
            all = ui.interact(touch, label.id.with("all"), Sense::click()).clicked();
        });
    });
    all
}

pub fn section(ui: &mut Ui, title: &str) {
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        ui.add_space(PAD);
        ui.label(RichText::new(title).font(strong(19.0)));
    });
}

pub fn dim(ui: &mut Ui, text: &str) {
    padded(ui, |ui| {
        ui.label(RichText::new(text).color(DIM));
    });
}

/// What went wrong, and "Try again": true once pressed.
pub fn failure(ui: &mut Ui, error: &GengfiError) -> bool {
    dim(ui, &crate::messages::error(error));
    ui.add_space(6.0);
    pages::big_button(ui, tr("Try again")).clicked()
}

/// A finger dragging something.
pub struct Swipe {
    /// Where it went down, and how far it has gone since.
    pub from: egui::Pos2,
    pub by: egui::Vec2,
    /// It has just lifted.
    pub done: bool,
}

/// The finger dragging `r`, if any, from start to end (`drag_delta` only
/// tells the last frame's part of the way, and nothing once lifted).
pub fn swipe(r: &Response) -> Option<Swipe> {
    let id = r.id.with("swipe-from");
    let (origin, now) = r.ctx.input(|i| (i.pointer.press_origin(), i.pointer.interact_pos()));
    let done = r.drag_stopped();
    let from = if done { r.ctx.data_mut(|d| d.remove_temp(id)) } else { origin.filter(|_| r.dragged()) }?;
    if !done {
        r.ctx.data_mut(|d| d.insert_temp(id, from));
    }
    Some(Swipe { from, by: now? - from, done })
}

/// The command of a swipe sideways, when it went far enough.
pub fn skip(by: egui::Vec2, enough: f32) -> Option<Command> {
    let sideways = by.x.abs() > enough && by.x.abs() > by.y.abs();
    sideways.then_some(if by.x < 0.0 { Command::Next } else { Command::Previous })
}

/// Content kept [`PAD`] away from both sides of the screen, wrapped lines too.
pub fn padded<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(PAD as i8, 0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

pub fn loading(ui: &mut Ui) {
    ui.add_space(30.0);
    ui.vertical_centered(|ui| ui.add(egui::Spinner::new().size(28.0).color(DIM)));
}

/// One line: cover, two lines of text; the whole row is a button.
pub fn row(
    ui: &mut Ui,
    app: &mut MobileApp,
    thumbs: &[gengfi_model::Thumbnail],
    title: &str,
    subtitle: &str,
    round: bool,
    current: bool,
) -> Response {
    let color = if current { accent() } else { TEXT };
    line(ui, app, (thumbs, round), (title, color), subtitle, PAD)
}

/// A song's line: true when it is tapped. Its dots, or a long press, open
/// its menu.
pub fn song_row(ui: &mut Ui, app: &mut MobileApp, track: &Track, current: bool) -> bool {
    const DOTS: f32 = 52.0;
    let color = if current { accent() } else { TEXT };
    let r = line(ui, app, (&track.thumbnails, false), (&track.title, color), &artists(track), DOTS);
    if !ui.is_rect_visible(r.rect) {
        return false;
    }
    let dots = Rect::from_min_max(pos2(r.rect.max.x - DOTS, r.rect.min.y), r.rect.max);
    let more = ui.interact(dots, r.id.with("menu"), Sense::click());
    playlist_menu::dots(ui, dots, &more);
    if more.clicked() || more.secondary_clicked() || r.secondary_clicked() {
        app.open_sheet(Sheet::Song(Box::new(track.clone())));
        return false;
    }
    r.clicked()
}

/// A playlist's line, with its dots like a song's: a tap opens it.
pub fn playlist_row(ui: &mut Ui, app: &mut MobileApp, playlist: &gengfi_model::PlaylistSummary) {
    const DOTS: f32 = 52.0;
    let thumbs = app.mine.cover(&playlist.id).unwrap_or(&playlist.thumbnails).to_vec();
    let sub = playlist.subtitle.clone().or_else(|| playlist.author.clone()).unwrap_or_default();
    let r = line(ui, app, (&thumbs, false), (&playlist.title, TEXT), &sub, DOTS);
    if !ui.is_rect_visible(r.rect) {
        return;
    }
    let dots = Rect::from_min_max(pos2(r.rect.max.x - DOTS, r.rect.min.y), r.rect.max);
    let more = ui.interact(dots, r.id.with("menu"), Sense::click());
    playlist_menu::dots(ui, dots, &more);
    if more.clicked() || more.secondary_clicked() || r.secondary_clicked() {
        app.playlist_menu(playlist.into());
    } else if r.clicked() {
        app.go(Screen::Detail(crate::app::DetailKey::Playlist(playlist.id.clone())));
    }
}

/// Room for a line `height` tall to tap, touching the next one: no dead
/// space between two songs.
pub fn whole_line(ui: &mut Ui, height: f32) -> (Rect, Response) {
    let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.0);
    let line = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    ui.spacing_mut().item_spacing.y = gap;
    line
}

/// The line itself: its cover (round or not), its title and color, and the
/// room kept free on the right.
fn line(
    ui: &mut Ui,
    app: &mut MobileApp,
    (thumbs, round): (&[gengfi_model::Thumbnail], bool),
    (title, color): (&str, Color32),
    subtitle: &str,
    right: f32,
) -> Response {
    let (rect, r) = whole_line(ui, 64.0);
    // Off screen: nothing to lay out (long lists stay fast while scrolling).
    if !ui.is_rect_visible(rect) {
        return r;
    }
    if r.is_pointer_button_down_on() {
        ui.painter().rect_filled(rect, 0.0, PRESSED);
    }
    let art = Rect::from_min_size(pos2(rect.min.x + PAD, rect.min.y + 6.0), vec2(52.0, 52.0));
    app.art.paint(ui, &app.net, art, thumbs, if round { 26.0 } else { SMALL });
    let x = art.max.x + 12.0;
    let width = rect.max.x - x - right;
    text_line(ui, pos2(x, rect.min.y + 12.0), title, 16.0, color, width);
    text_line(ui, pos2(x, rect.min.y + 35.0), subtitle, 14.0, DIM, width);
    r
}

/// Text cut with "…" to `width`.
pub fn text_line(ui: &Ui, pos: egui::Pos2, text: &str, size: f32, color: Color32, width: f32) {
    ui.painter().galley(pos, cut(ui, text, size, color, width), color);
}

/// One line of text cut with "…" to `width`, to be painted.
pub fn cut(ui: &Ui, text: &str, size: f32, color: Color32, width: f32) -> std::sync::Arc<egui::Galley> {
    cut_in(ui, text, FontId::proportional(size), color, width)
}

/// The same in another font.
pub fn cut_in(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(text.to_owned(), egui::TextFormat::simple(font, color));
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(10.0));
    ui.fonts_mut(|f| f.layout_job(job))
}

pub fn artists(track: &Track) -> String {
    track.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ")
}

/// A list of songs: a tap plays from there.
pub fn tracks(ui: &mut Ui, app: &mut MobileApp, tracks: &[Track], play: impl Fn(usize) -> Command) {
    const ROW: f32 = 64.0;
    let current = app.current().map(|t| t.video_id.clone());
    // Only the rows on screen are drawn; the rest is empty space (a liked
    // list can hold thousands of songs).
    let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.0);
    let step = ROW;
    let top = ui.cursor().top();
    let clip = ui.clip_rect();
    let first = (((clip.top() - top) / step).floor().max(0.0) as usize).min(tracks.len());
    let last = ((((clip.bottom() - top) / step).ceil().max(0.0) as usize) + 1).min(tracks.len());
    let skip = |ui: &mut Ui, n: usize| {
        if n > 0 {
            ui.allocate_space(vec2(ui.available_width(), n as f32 * step));
        }
    };
    skip(ui, first);
    for (i, t) in tracks.iter().enumerate().take(last).skip(first) {
        if song_row(ui, app, t, current.as_ref() == Some(&t.video_id)) {
            app.command(play(i));
        }
    }
    skip(ui, tracks.len() - last.max(first));
    ui.spacing_mut().item_spacing.y = gap;
}

/// What tapping a home or search item does.
pub fn open_item(app: &mut MobileApp, item: &MediaItem) {
    use crate::app::DetailKey;
    match item {
        MediaItem::Track(t) => {
            app.command(Command::PlayTracks { tracks: vec![t.clone()], start_index: 0, origin_title: None })
        }
        MediaItem::Album(a) => app.go(Screen::Detail(DetailKey::Album(a.id.clone()))),
        MediaItem::Artist(a) => app.go(Screen::Detail(DetailKey::Artist(a.id.clone()))),
        MediaItem::Playlist(p) => app.go(Screen::Detail(DetailKey::Playlist(p.id.clone()))),
    }
}

pub fn item_subtitle(item: &MediaItem) -> String {
    match item {
        MediaItem::Track(t) => artists(t),
        MediaItem::Album(a) => a.artists.iter().map(|x| x.name.as_str()).collect::<Vec<_>>().join(", "),
        MediaItem::Artist(a) => a.subtitle.clone().unwrap_or_else(|| tr("Artist").to_owned()),
        MediaItem::Playlist(p) => p.author.clone().or_else(|| p.subtitle.clone()).unwrap_or_default(),
    }
}

/// The floating mini player and the five tabs.
pub fn bottom(ui: &mut Ui, app: &mut MobileApp, rect: Rect, show_mini: bool) {
    let nav = Rect::from_min_max(pos2(rect.min.x, rect.max.y - NAV_HEIGHT), rect.max);
    // The page ends at the mini player: nothing shows through around it.
    let dock = if app.current().is_some() { MINI_HEIGHT + MINI_GAP * 2.0 } else { 0.0 };
    ui.painter().rect_filled(Rect::from_min_max(nav.min - vec2(0.0, dock), nav.max), 0.0, bg());
    if let Some(track) = app.current().cloned() {
        if show_mini {
            mini(ui, app, &track, rect);
        }
        // The full player's cover, ready before it opens.
        let side = player::cover_spot(app, rect).0.width();
        app.art.prefetch(ui, &app.net, &track.thumbnails, side);
    }
    let tabs = [
        (Icon::Home, tr("Home"), Screen::Home),
        (Icon::Search, tr("Search"), Screen::Search),
        (Icon::Library, tr("Library"), Screen::Library),
        (Icon::Chart, tr("Stats"), Screen::Stats),
        (Icon::More, tr("More"), Screen::More),
    ];
    let w = nav.width() / tabs.len() as f32;
    let root = app.stack.first().cloned().unwrap_or(Screen::Home);
    let index = tabs.iter().position(|t| t.2 == root).unwrap_or(0) as f32;
    // The highlight glides from one tab to the next.
    let glide = if crate::perf::economy() { 0.0 } else { 0.22 };
    let x = ui.ctx().animate_value_with_time(egui::Id::unique("tab-highlight"), index, glide);
    let lit = Rect::from_center_size(pos2(nav.min.x + w * (x + 0.5), nav.min.y + 21.0), vec2(56.0, 30.0));
    ui.painter().rect_filled(lit, 15.0, accent().gamma_multiply(0.22));
    for (i, (icon, label, target)) in tabs.into_iter().enumerate() {
        let cell = Rect::from_min_size(pos2(nav.min.x + w * i as f32, nav.min.y), vec2(w, NAV_HEIGHT));
        let selected = target == root;
        let color = if selected { TEXT } else { DIM };
        let r = ui.interact(cell, ui.scope_id().with(("tab", i)), Sense::click());
        let size = if r.is_pointer_button_down_on() { 21.0 } else { 23.0 };
        icons::paint(
            ui.painter(),
            Rect::from_center_size(pos2(cell.center().x, nav.min.y + 21.0), vec2(size, size)),
            icon,
            if selected { accent() } else { color },
        );
        ui.painter().text(
            pos2(cell.center().x, nav.min.y + 47.0),
            egui::Align2::CENTER_CENTER,
            label,
            FontId::proportional(12.0),
            color,
        );
        if r.clicked() {
            if selected && app.stack.len() > 1 {
                // Back to the top of the tab.
                app.stack.truncate(1);
                app.moved = (std::time::Instant::now(), Move::Back);
            } else {
                app.go(target);
            }
        }
    }
}

/// An arc turning around a play button: the song is on its way.
pub fn waiting(ui: &Ui, center: egui::Pos2, radius: f32, color: Color32) {
    let turn = ui.input(|i| i.time) as f32 * 5.0;
    let arc = (0..=20).map(|i| center + radius * egui::Vec2::angled(turn + i as f32 / 20.0 * 4.0)).collect();
    ui.painter().add(egui::Shape::line(arc, egui::Stroke::new(2.0, color)));
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
}

/// The song playing, on a rounded card tinted by its cover: a tap opens the
/// player, a swipe up too, a swipe sideways changes the song.
fn mini(ui: &mut Ui, app: &mut MobileApp, track: &Track, screen: Rect) {
    let (card, _) = mini_card(screen);
    let r = ui.interact(card, egui::Id::unique("mini"), Sense::click_and_drag());
    let tint = cover_tone(app.art.accent(&track.thumbnails));
    let pressed = r.is_pointer_button_down_on();
    let swipe = swipe(&r);
    let slide = swipe.as_ref().filter(|s| !s.done).map_or(0.0, |s| s.by.x.clamp(-40.0, 40.0));
    let shown = card.translate(vec2(slide, 0.0));
    ui.painter().rect_filled(shown, MEDIUM, if pressed { lerp_color(tint, TEXT, 0.08) } else { tint });
    let art = Rect::from_min_size(shown.min + vec2(8.0, 8.0), vec2(44.0, 44.0));
    app.art.paint(ui, &app.net, art, &track.thumbnails, SMALL);
    let text_w = shown.width() - 44.0 - 24.0 - 104.0;
    text_line(ui, pos2(art.max.x + 12.0, shown.min.y + 11.0), &track.title, 15.0, TEXT, text_w);
    text_line(ui, pos2(art.max.x + 12.0, shown.min.y + 32.0), &artists(track), 13.0, TEXT.gamma_multiply(0.7), text_w);
    // Progress along the bottom edge.
    if let Some(d) = app.state.as_ref().and_then(|s| s.duration_ms).filter(|d| *d > 0) {
        let f = (app.position_ms() as f32 / d as f32).clamp(0.0, 1.0);
        let line = Rect::from_min_size(pos2(shown.min.x + 10.0, shown.max.y - 3.0), vec2(shown.width() - 20.0, 2.0));
        ui.painter().rect_filled(line, 1.0, Color32::from_white_alpha(40));
        ui.painter().rect_filled(Rect::from_min_size(line.min, vec2(line.width() * f, 2.0)), 1.0, TEXT);
    }
    let liked = app.liked(track);
    let heart = Rect::from_center_size(pos2(shown.max.x - 80.0, shown.center().y), vec2(TOUCH, TOUCH));
    let play = Rect::from_center_size(pos2(shown.max.x - 32.0, shown.center().y), vec2(TOUCH, 60.0));
    // A file of the phone is not on YouTube Music: nothing to like.
    let likable = !track.video_id.is_local();
    let hr = ui.interact(heart, egui::Id::unique("mini-like"), if likable { Sense::click() } else { Sense::hover() });
    let pr = ui.interact(play, egui::Id::unique("mini-play"), Sense::click());
    if likable {
        icons::paint(
            ui.painter(),
            heart.shrink(13.0),
            if liked { Icon::HeartFilled } else { Icon::Heart },
            if liked { accent() } else { TEXT },
        );
    }
    icons::paint(
        ui.painter(),
        play.shrink2(vec2(13.0, 19.0)),
        if app.playing() { Icon::Pause } else { Icon::Play },
        TEXT,
    );
    if app.waiting() {
        waiting(ui, play.center(), 19.0, TEXT);
    }
    if pr.clicked() {
        app.toggle_play();
    } else if hr.clicked() {
        app.toggle_like(track);
    } else if let Some(swipe) = swipe.filter(|s| s.done) {
        if let Some(command) = skip(swipe.by, 60.0) {
            app.command(command);
        } else if swipe.by.y < -20.0 {
            app.go(Screen::Player);
        }
    } else if r.clicked() {
        app.go(Screen::Player);
    }
    if r.dragged() {
        ui.ctx().request_repaint();
    }
}

#[cfg(test)]
mod scroll_tests {
    use super::*;

    /// The total scroll of a finger swiping up from `from` by 200 points.
    fn swipe(from: egui::Pos2, except: Option<Rect>) -> f32 {
        let ctx = egui::Context::default();
        let area = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(400.0, 800.0));
        let mut total = 0.0;
        let mut frame = |events: Vec<egui::Event>, t: f64| {
            let input = egui::RawInput { screen_rect: Some(area), time: Some(t), events, ..Default::default() };
            let out = ctx.run_ui(input, |ui| total += touch_scroll_except(ui, "test", area, except));
            let mut delta = out.textures_delta;
            delta.clear();
        };
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        frame(vec![egui::Event::PointerMoved(from), button(from, true)], 0.0);
        for k in 1..=10 {
            frame(vec![egui::Event::PointerMoved(from - egui::vec2(0.0, 20.0 * k as f32))], 0.016 * k as f64);
        }
        frame(vec![button(from - egui::vec2(0.0, 200.0), false)], 0.2);
        total
    }

    #[test]
    fn a_page_pulled_down_is_loaded_again() {
        use crate::app::Loadable;
        use crate::net::Msg;
        let mut phone = crate::testing::Phone::new();
        let shelf = |title: &str| gengfi_model::Shelf {
            title: title.into(),
            items: vec![MediaItem::Track(crate::testing::song("v1", "Aerials"))],
            ..Default::default()
        };
        phone.app.shelves = Loadable::Ready(std::sync::Arc::new(vec![shelf("Before")]));
        phone.frame(vec![]);
        phone.swipe(pos2(200.0, 300.0), vec2(0.0, 60.0));
        assert!(phone.app.refreshing.is_none(), "not far enough");
        phone.swipe(pos2(200.0, 300.0), vec2(0.0, 300.0));
        assert!(phone.app.refreshing.is_some() && phone.reads("Before"));
        // No network: what is there stays.
        phone.app.net.answer(Msg::Home(Err(GengfiError::network("dns"))));
        phone.frame(vec![]);
        assert!(phone.app.refreshing.is_none() && phone.reads("Before"));
        phone.app.net.answer(Msg::Home(Ok(vec![shelf("After")])));
        phone.frame(vec![]);
        phone.frame(vec![]);
        assert!(phone.reads("After"));
    }

    #[test]
    fn only_the_handle_keeps_a_swipe_from_the_page() {
        let handle = Rect::from_min_size(pos2(360.0, 300.0), egui::vec2(40.0, 84.0));
        // A swipe up moves the content up (negative step), like a list.
        assert!(swipe(pos2(380.0, 600.0), Some(handle)) < -100.0, "swipe on the edge, off the handle");
        assert!(swipe(pos2(200.0, 600.0), None) < -100.0);
        assert_eq!(swipe(pos2(380.0, 340.0), Some(handle)), 0.0, "swipe starting on the handle");
    }
}
