//! The full-screen player, and the sheets sliding up over it: where the
//! sound goes, the queue, the sound mode, the sleep timer.

use super::{PRESSED, TOUCH, artists, eased, strong, text_line};
use crate::app::{DIM, Loadable, MobileApp, SURFACE, Sheet, TEXT, accent};
use crate::i18n::tr;
use crate::icons::{self, Icon};
use egui::{Color32, FontId, Rect, Sense, Ui, pos2, vec2};
use gengfi_model::{Command, RepeatMode};

fn time(ms: u64) -> String {
    let s = ms / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

/// Seek bar across `rect`; dragging previews, releasing seeks.
fn seek_bar(ui: &mut Ui, app: &mut MobileApp, rect: Rect, color: Color32, thick: f32) {
    let duration = app.state.as_ref().and_then(|s| s.duration_ms).unwrap_or(0);
    let r = ui.interact(rect.expand2(vec2(12.0, 20.0)), ui.scope_id().with("seek"), Sense::click_and_drag());
    let pos_f = |x: f32| ((x - rect.min.x) / rect.width()).clamp(0.0, 1.0);
    if let Some(p) = r.interact_pointer_pos()
        && (r.dragged() || r.is_pointer_button_down_on())
    {
        app.seek_drag = Some(pos_f(p.x));
    }
    if (r.drag_stopped() || r.clicked())
        && let Some(f) = app.seek_drag.take()
        && duration > 0
    {
        app.seek((f as f64 * duration as f64) as u64);
    }
    let f = app.seek_drag.unwrap_or(if duration > 0 { app.position_ms() as f32 / duration as f32 } else { 0.0 });
    let track = Rect::from_center_size(rect.center(), vec2(rect.width(), thick));
    ui.painter().rect_filled(track, thick / 2.0, Color32::from_white_alpha(40));
    let done = Rect::from_min_size(track.min, vec2(track.width() * f.clamp(0.0, 1.0), thick));
    ui.painter().rect_filled(done, thick / 2.0, color);
    let grown = if app.seek_drag.is_some() { 2.4 } else { 1.6 };
    ui.painter().circle_filled(pos2(done.max.x, track.center().y), thick * grown, color);
    if duration > 0 {
        let walking = app.playing() && !crate::perf::economy();
        let time = ui.input(|i| i.time);
        crate::buddy::paint_scaled(
            ui.painter(),
            app.look.buddy,
            pos2(done.max.x, track.top() - 1.0),
            walking,
            time,
            3.0,
        );
        if walking && app.look.buddy != crate::look::Buddy::None {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
    let shown = app.seek_drag.map_or_else(|| app.position_ms(), |f| (f as f64 * duration as f64) as u64);
    let below = rect.max.y + 10.0;
    ui.painter().text(pos2(rect.min.x, below), egui::Align2::LEFT_TOP, time(shown), FontId::proportional(13.0), DIM);
    ui.painter().text(
        pos2(rect.max.x, below),
        egui::Align2::RIGHT_TOP,
        time(duration),
        FontId::proportional(13.0),
        DIM,
    );
}

/// The full-screen player: on one flat color from the cover, the cover (or
/// the lyrics), the sound's spectrum, title and artist with the like button,
/// the seek bar, the controls, then the sound mode, lyrics, visualizer, timer,
/// queue and menu buttons. With `flying`, the cover is left out: the transition from
/// the mini player draws it on its way.
pub fn full(ui: &mut Ui, app: &mut MobileApp, flying: bool) {
    let rect = ui.max_rect();
    let Some(track) = app.current().cloned() else {
        // Nothing to show once the state is known; wait for it before.
        if app.state.is_some() {
            app.back();
        } else {
            super::loading(ui);
        }
        return;
    };
    let tint = app.art.accent(&track.thumbnails).unwrap_or(Color32::from_gray(140));
    ui.painter().rect_filled(ui.clip_rect(), 0.0, super::cover_tone(app.art.accent(&track.thumbnails)));
    let places = layout(rect);
    // A swipe down closes the player; over the lyrics, it scrolls them.
    let lyrics_at = places.lyrics;
    let swipe = super::swipe(&ui.interact(rect, ui.scope_id().with("player-swipe"), Sense::drag()));
    if swipe.is_some_and(|s| {
        s.done && s.by.y > 80.0 && s.by.y > s.by.x.abs() && !(app.show_lyrics && lyrics_at.contains(s.from))
    }) {
        app.back();
    }
    // The words and the buttons: across the screen, or its right half when it
    // is turned.
    let column = places.column;
    let (left, right, middle, w) = (column.min.x, column.max.x, column.center().x, column.width());

    // Top: close, what is playing from, where the sound goes.
    let top = rect.min.y + 8.0;
    let down = Rect::from_min_size(pos2(rect.min.x + 8.0, top), vec2(TOUCH, TOUCH));
    icons::paint(ui.painter(), down.shrink(12.0), Icon::Down, TEXT);
    if ui.interact(down, ui.scope_id().with("close"), Sense::click()).clicked() {
        app.back();
    }
    let output = Rect::from_min_size(pos2(rect.max.x - 56.0, top), vec2(48.0, 48.0));
    icons::paint(ui.painter(), output.shrink(12.0), Icon::Output, TEXT);
    if ui.interact(output, ui.scope_id().with("output"), Sense::click()).clicked() {
        app.open_sheet(Sheet::Outputs(gengfi_audio::output::outputs()));
    }
    ui.painter().text(
        pos2(rect.center().x, top + 14.0),
        egui::Align2::CENTER_CENTER,
        tr("Now playing").to_uppercase(),
        FontId::proportional(12.0),
        DIM,
    );
    let from = track.album.as_ref().map_or_else(|| artists(&track), |a| a.name.clone());
    let galley = ui.fonts_mut(|f| {
        let mut job =
            egui::text::LayoutJob::single_section(from, egui::TextFormat::simple(FontId::proportional(14.5), TEXT));
        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 144.0);
        f.layout_job(job)
    });
    ui.painter().galley(pos2(rect.center().x - galley.size().x / 2.0, top + 25.0), galley, TEXT);

    let Layout { tools_y, controls_y, seek_y, title_y, bars, art, .. } = places;
    if app.show_lyrics {
        app.want_lyrics();
        super::lyrics::show(ui, app, lyrics_at);
    } else {
        // A sideways swipe on the cover changes the song.
        let cr = ui.interact(art, ui.scope_id().with("cover-swipe"), Sense::click_and_drag());
        let swipe = super::swipe(&cr);
        let slide = swipe.as_ref().filter(|s| !s.done).map_or(0.0, |s| s.by.x.clamp(-60.0, 60.0));
        if cr.dragged() {
            ui.ctx().request_repaint();
        }
        if app.look.visualizer {
            visualizer(ui, app, art.translate(vec2(slide, 0.0)), &track.thumbnails, tint, !flying);
        } else if !flying {
            cover(ui, app, art.translate(vec2(slide, 0.0)), &track.thumbnails, super::MEDIUM);
        }
        if let Some(swipe) = swipe.filter(|s| s.done) {
            if let Some(command) = super::skip(swipe.by, 70.0) {
                app.command(command);
            } else if swipe.by.y > 80.0 {
                app.back();
            }
        }
        // The spectrum, under the cover (not in economy mode).
        if let Some(bars) = bars.filter(|_| !crate::perf::economy() && !app.look.visualizer) {
            spectrum(ui, app, bars, vis_colors(tint).0);
        }
    }

    // Title, artist and the like button.
    let title = super::cut_in(ui, &track.title, strong(22.0), TEXT, w - 56.0);
    ui.painter().galley(pos2(left, title_y), title, TEXT);
    text_line(ui, pos2(left, title_y + 32.0), &artists(&track), 16.0, DIM, w - 56.0);
    // The artist's name opens their page.
    if let Some(artist) = track.artists.iter().find_map(|a| a.id.clone()) {
        let name = Rect::from_min_size(pos2(left, title_y + 20.0), vec2(w - 60.0, TOUCH - 4.0));
        if ui.interact(name, ui.scope_id().with("artist"), Sense::click()).clicked() {
            app.stack.retain(|s| *s != crate::app::Screen::Player);
            app.go(crate::app::Screen::Detail(crate::app::DetailKey::Artist(artist)));
        }
    }
    let liked = app.liked(&track);
    // A file of the phone is not on YouTube Music: nothing to like.
    let likable = !track.video_id.is_local();
    let heart = Rect::from_center_size(pos2(right - 16.0, title_y + 24.0), vec2(48.0, 48.0));
    let hr = ui.interact(heart, ui.scope_id().with("like"), if likable { Sense::click() } else { Sense::hover() });
    let k = ui.ctx().animate_bool_with_time(ui.scope_id().with("liked"), liked, 0.25);
    let size = 26.0 + 6.0 * (k * std::f32::consts::PI).sin();
    if likable {
        icons::paint(
            ui.painter(),
            Rect::from_center_size(heart.center(), vec2(size, size)),
            if liked { Icon::HeartFilled } else { Icon::Heart },
            if liked { accent() } else { TEXT },
        );
    }
    if likable && hr.clicked() {
        app.toggle_like(&track);
    }

    seek_bar(ui, app, Rect::from_min_size(pos2(left, seek_y), vec2(w, 8.0)), TEXT, 4.0);

    // Shuffle, previous, play, next, repeat.
    let (shuffle, repeat) = app.state.as_ref().map_or((false, RepeatMode::Off), |s| (s.shuffle, s.repeat));
    let at = |x: f32| pos2(x, controls_y);
    let play = Rect::from_center_size(at(middle), vec2(72.0, 72.0));
    let pr = ui.interact(play, ui.scope_id().with("play"), Sense::click());
    let k = if pr.is_pointer_button_down_on() { 0.92 } else { 1.0 };
    ui.painter().circle_filled(play.center(), 36.0 * k, TEXT);
    icons::paint(
        ui.painter(),
        play.shrink(22.0 + (1.0 - k) * 30.0),
        if app.playing() { Icon::Pause } else { Icon::Play },
        Color32::BLACK,
    );
    if app.waiting() {
        super::waiting(ui, play.center(), 41.0, TEXT);
    }
    if pr.clicked() {
        app.toggle_play();
    }
    let span = w / 2.0;
    let buttons = [
        (left + 14.0, Icon::Shuffle, if shuffle { accent() } else { TEXT }, 26.0, Command::ToggleShuffle),
        (middle - span * 0.52, Icon::Previous, TEXT, 34.0, Command::Previous),
        (middle + span * 0.52, Icon::Next, TEXT, 34.0, Command::Next),
        (
            right - 14.0,
            if repeat == RepeatMode::One { Icon::RepeatOne } else { Icon::Repeat },
            if repeat == RepeatMode::Off { TEXT } else { accent() },
            26.0,
            Command::CycleRepeat,
        ),
    ];
    for (i, (x, icon, color, size, command)) in buttons.into_iter().enumerate() {
        let hit = Rect::from_center_size(at(x), vec2(if w < 260.0 { TOUCH } else { 60.0 }, 60.0));
        let r = ui.interact(hit, ui.scope_id().with(("ctl", i)), Sense::click());
        if r.is_pointer_button_down_on() {
            ui.painter().circle_filled(at(x), 24.0, PRESSED);
        }
        let size = if r.is_pointer_button_down_on() { size * 0.88 } else { size };
        icons::paint(ui.painter(), Rect::from_center_size(at(x), vec2(size, size)), icon, color);
        if color == accent() {
            ui.painter().circle_filled(at(x) + vec2(0.0, size / 2.0 + 8.0), 2.5, color);
        }
        if r.clicked() {
            match command {
                Command::ToggleShuffle => app.toggle_shuffle(),
                Command::CycleRepeat => app.cycle_repeat(),
                command => app.command(command),
            }
        }
    }

    // Sound mode, lyrics, sleep timer, queue, the song's menu.
    let effect = app.state.as_ref().is_some_and(|s| s.settings.sound != gengfi_model::settings::SoundEffect::None);
    let timer = app.state.as_ref().is_some_and(|s| s.sleep_timer.is_some());
    let tools = [
        (Icon::Sliders, effect, 0),
        (Icon::Lyrics, app.show_lyrics, 1),
        (Icon::Visualizer, app.look.visualizer && !app.show_lyrics, 4),
        (Icon::Moon, timer, 2),
        (Icon::Queue, false, 3),
        (Icon::More, false, 5),
    ];
    let gap = w / tools.len() as f32;
    for (slot, (icon, on, i)) in tools.into_iter().enumerate() {
        let c = pos2(left + gap * (slot as f32 + 0.5), tools_y);
        let hit = Rect::from_center_size(c, vec2(gap.min(56.0), TOUCH));
        let r = ui.interact(hit, ui.scope_id().with(("tool", i)), Sense::click());
        if on || r.is_pointer_button_down_on() {
            let fill = if on { accent().gamma_multiply(0.25) } else { PRESSED };
            ui.painter().rect_filled(Rect::from_center_size(c, vec2(gap.min(48.0), 36.0)), 18.0, fill);
        }
        icons::paint(ui.painter(), Rect::from_center_size(c, vec2(22.0, 22.0)), icon, if on { accent() } else { TEXT });
        if r.clicked() {
            match i {
                0 => app.open_sheet(Sheet::Sound),
                1 => app.show_lyrics = !app.show_lyrics,
                2 => app.open_sheet(Sheet::Timer),
                5 => app.open_sheet(Sheet::Song(Box::new(track.clone()))),
                4 => {
                    // Over the lyrics, a tap brings the visualizer back.
                    let on = !app.look.visualizer || app.show_lyrics;
                    app.show_lyrics = false;
                    if on != app.look.visualizer {
                        let look = crate::look::Look { visualizer: on, ..app.look.clone() };
                        app.set_look(ui.ctx(), look);
                    }
                }
                _ => app.open_sheet(Sheet::Queue),
            }
        }
    }
}

/// Where things go in the full player, from the bottom up; the cover gets
/// the room left. On a wide screen, it is on the left and the rest on the right.
struct Layout {
    /// The title, the seek bar and the buttons, from side to side.
    column: Rect,
    tools_y: f32,
    controls_y: f32,
    seek_y: f32,
    title_y: f32,
    /// The spectrum, where there is room for it.
    bars: Option<Rect>,
    lyrics: Rect,
    art: Rect,
}

fn layout(rect: Rect) -> Layout {
    let pad = if rect.width() < 340.0 { 16.0 } else { 24.0 };
    let whole = rect.shrink2(vec2(pad, 0.0));
    let wide = rect.width() > rect.height() * 1.2;
    let low = rect.height() < 640.0;
    let bottom = rect.max.y - if low { 4.0 } else { 12.0 };
    let tools_y = bottom - 24.0;
    let controls_y = tools_y - if low { 64.0 } else { 76.0 };
    let seek_y = controls_y - if low { 70.0 } else { 80.0 };
    let title_y = seek_y - if low { 64.0 } else { 72.0 };
    let cover_top = rect.min.y + 8.0 + if wide { TOUCH } else { 64.0 };
    let (column, room) = if wide {
        let half = whole.width() / 2.0 - pad / 2.0;
        let column = Rect::from_min_max(pos2(whole.max.x - half, rect.min.y), whole.max);
        (column, Rect::from_min_max(pos2(whole.min.x, cover_top), pos2(whole.min.x + half, rect.max.y - 16.0)))
    } else {
        (whole, Rect::from_min_max(pos2(whole.min.x, cover_top), pos2(whole.max.x, title_y - 16.0)))
    };
    // The spectrum goes first when the screen is small.
    let bars_h = if low || wide { 0.0 } else { 48.0 };
    let side = whole.width().min(room.width()).min(room.height() - bars_h).max(96.0);
    let art = Rect::from_center_size(room.center() - vec2(0.0, bars_h / 2.0), vec2(side, side));
    let bars = (bars_h > 0.0)
        .then(|| Rect::from_min_size(pos2(column.min.x, art.max.y + 12.0), vec2(column.width(), bars_h - 12.0)));
    Layout { column, tools_y, controls_y, seek_y, title_y, bars, lyrics: room, art }
}

/// Where the cover lands in the full player over `rect`, and its rounding,
/// in the chosen style (on a record, its label; in the visualizer, its middle).
pub fn cover_spot(app: &MobileApp, rect: Rect) -> (Rect, f32) {
    let art = layout(rect).art;
    if app.look.visualizer && !app.show_lyrics {
        let r = art.width() * VIS_COVER;
        return (Rect::from_center_size(art.center(), vec2(r * 2.0, r * 2.0)), r);
    }
    match app.look.cover {
        crate::look::Cover::Square => (art, super::MEDIUM),
        crate::look::Cover::Round => (art, art.width() / 2.0),
        crate::look::Cover::Vinyl => {
            let label = Rect::from_center_size(art.center(), art.size() * 0.6);
            (label, label.width() / 2.0)
        }
    }
}

/// The visualizer's round cover, as a share of its square's side (radius).
const VIS_COVER: f32 = 0.22;

/// The PC's visualizer ("Ring"), fitted to the cover's square: a glow and
/// slow particles pushed out by the bass, a liquid ring, glowing bars all
/// around the cover (bass at the bottom, mirrored, slowly turning) with
/// falling peak caps, and the song's progress around the cover.
fn visualizer(
    ui: &mut Ui,
    app: &mut MobileApp,
    rect: Rect,
    thumbs: &[gengfi_model::Thumbnail],
    tint: Color32,
    with_cover: bool,
) {
    use std::f32::consts::{PI, TAU};
    #[derive(Clone, Default)]
    struct Vis {
        levels: Vec<f32>,
        peaks: Vec<f32>,
        bass: f32,
    }
    let playing = app.playing();
    let fresh: Vec<f32> = match app.net.client.clone() {
        Some(client) if playing => app.spectrum.levels(&client, ui.ctx()).to_vec(),
        _ => Vec::new(),
    };
    let id = ui.make_persistent_id("vis-ring");
    let mut v: Vis = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    // Rise at once, fall slowly; the caps fall slower still.
    let n = v.levels.len().max(fresh.len()).max(crate::spectrum::BANDS);
    v.levels = (0..n)
        .map(|i| (v.levels.get(i).copied().unwrap_or(0.0) * 0.86).max(fresh.get(i).copied().unwrap_or(0.0)))
        .collect();
    v.peaks = (0..n).map(|i| (v.peaks.get(i).copied().unwrap_or(0.0) - 0.012).max(v.levels[i])).collect();
    let bass_now = v.levels.iter().take(4).sum::<f32>() / 4.0;
    v.bass = v.bass * 0.7 + bass_now * 0.3;
    let (levels, peaks, bass) = (v.levels.clone(), v.peaks.clone(), v.bass);
    let moving = levels.iter().any(|l| *l > 0.002);
    ui.data_mut(|d| d.insert_temp(id, v));

    let t = ui.input(|i| i.time) as f32;
    let (accent, warm, light) = vis_colors(tint);
    let painter = ui.painter().clone();
    let c = rect.center();
    let size = rect.width().min(rect.height());
    let cover_r = size * VIS_COVER * (1.0 + 0.045 * bass);
    let ring_r = cover_r + size * 0.025;

    vis_glow(&painter, c, size * 0.62, accent.gamma_multiply(0.10 + 0.25 * bass));
    // Slow dots around the circle, pushed out by the bass.
    let dots = if crate::perf::economy() { 30 } else { 60 };
    for i in 0..dots {
        let seed = i as f32 * 12.9898;
        let r0 = (seed.sin() * 43_758.547).fract().abs();
        let speed = 0.02 + 0.05 * (seed * 1.7).cos().abs();
        let a = r0 * TAU + t * speed * if i % 2 == 0 { 1.0 } else { -1.0 };
        let dist = size * (0.30 + 0.19 * (seed * 0.37).sin().abs()) * (1.0 + 0.08 * bass);
        let twinkle = 0.25 + 0.5 * ((t * (0.6 + r0) + seed).sin() * 0.5 + 0.5);
        let p = c + vec2(a.cos(), a.sin()) * dist;
        painter.circle_filled(p, 1.0 + 1.4 * r0, light.gamma_multiply(twinkle * (0.35 + 0.65 * bass)));
    }
    // The liquid ring, swelling with the levels.
    let ring_at = cover_r + size * 0.17;
    let points: Vec<egui::Pos2> = (0..120)
        .map(|i| {
            let a = i as f32 / 120.0 * TAU;
            let x = (a / TAU * 2.0).fract();
            let x = if x > 0.5 { 1.0 - x } else { x } * 2.0;
            let level = vis_sample(&levels, x);
            let wobble = (a * 3.0 + t * 0.9).sin() * size * 0.005;
            let turn = a - t * 0.05;
            c + vec2(turn.cos(), turn.sin()) * (ring_at + level * size * 0.05 + wobble)
        })
        .collect();
    let liquid = warm.gamma_multiply(0.55);
    painter.add(egui::Shape::closed_line(points.clone(), egui::Stroke::new(4.0, liquid.gamma_multiply(0.25))));
    painter.add(egui::Shape::closed_line(points, egui::Stroke::new(1.4, liquid)));

    // Bars: bass at the bottom, up both sides, slowly turning, glowing.
    let spin = t * 0.08;
    let base = ring_r + size * 0.015;
    let reach = size * 0.2;
    let bars = levels.len();
    let step = PI / bars.max(1) as f32;
    let count = (bars * 2).max(1) as f32;
    let thick = (TAU * base / count * 0.45).clamp(1.5, 4.0);
    for (i, level) in levels.iter().enumerate() {
        let off = (i as f32 + 0.5) * step;
        for (k, angle) in [PI / 2.0 - off, PI / 2.0 + off].into_iter().enumerate() {
            let a = angle + spin;
            let dir = vec2(a.cos(), a.sin());
            let start = c + dir * base;
            let end = start + dir * (3.0 + level * reach);
            let j = (i * 2 + k) as f32;
            let tone = super::lerp_color(accent, warm, (j / count * 2.0 - 1.0).abs());
            let tone = super::lerp_color(tone, light, level * 0.6);
            painter
                .line_segment([start, end], egui::Stroke::new(thick * 2.6, tone.gamma_multiply(0.12 + 0.25 * level)));
            painter.line_segment([start, end], egui::Stroke::new(thick, tone.gamma_multiply(0.55 + 0.45 * level)));
            painter.circle_filled(end, thick * 0.55, tone);
            let peak = peaks.get(i).copied().unwrap_or(0.0);
            if peak >= 0.03 {
                painter.circle_filled(c + dir * (base + 6.0 + peak * reach), 1.6, light.gamma_multiply(0.8));
            }
        }
    }

    // The cover with a soft halo, and the song's progress around it.
    for k in 1..=4 {
        let k = k as f32;
        painter.circle_filled(c, cover_r + k * 6.0, accent.gamma_multiply(0.05 * (1.0 + bass) / k));
    }
    if with_cover {
        app.art.paint(ui, &app.net, Rect::from_center_size(c, vec2(cover_r * 2.0, cover_r * 2.0)), thumbs, cover_r);
    }
    painter.circle_stroke(c, ring_r, egui::Stroke::new(2.0, TEXT.gamma_multiply(0.12)));
    let done = match app.state.as_ref().and_then(|s| s.duration_ms).filter(|d| *d > 0) {
        Some(d) => (app.position_ms() as f32 / d as f32).clamp(0.0, 1.0),
        None => 0.0,
    };
    if done > 0.0 {
        let (from, to) = (-PI / 2.0, -PI / 2.0 + TAU * done);
        let steps = ((to - from) / TAU * 120.0).ceil().max(2.0) as usize;
        let arc: Vec<egui::Pos2> = (0..=steps)
            .map(|i| {
                let a = from + (to - from) * i as f32 / steps as f32;
                c + vec2(a.cos(), a.sin()) * ring_r
            })
            .collect();
        painter.add(egui::Shape::line(arc, egui::Stroke::new(3.0, light)));
    }
    if playing || moving {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
    }
}

/// The visualizer's three colors, as on PC: the cover's color made bright
/// enough to glow, a warmer shade and a lighter one.
fn vis_colors(tint: Color32) -> (Color32, Color32, Color32) {
    let (h, s, l) = to_hsl(tint);
    // A black-and-white cover glows white.
    let accent = if s < 0.08 { Color32::from_gray(232) } else { from_hsl(h, s.max(0.55), l.clamp(0.55, 0.72)) };
    let (h, s, l) = to_hsl(accent);
    let warm = from_hsl(h + 40.0 / 360.0, (s * 1.1).min(1.0), (l + 0.08).min(0.8));
    let light = super::lerp_color(accent, Color32::WHITE, 0.35);
    (accent, warm, light)
}

/// A soft round glow: `color` in the middle, fading out at `r`.
fn vis_glow(painter: &egui::Painter, c: egui::Pos2, r: f32, color: Color32) {
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(c, color);
    let n = 48u32;
    for i in 0..=n {
        let a = i as f32 / n as f32 * std::f32::consts::TAU;
        mesh.colored_vertex(c + vec2(a.cos(), a.sin()) * r, Color32::TRANSPARENT);
    }
    for i in 1..=n {
        mesh.add_triangle(0, i, i + 1);
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// `levels` read at `x` (0..=1), linearly between bands.
fn vis_sample(levels: &[f32], x: f32) -> f32 {
    if levels.is_empty() {
        return 0.0;
    }
    let f = x.clamp(0.0, 1.0) * (levels.len() - 1) as f32;
    let i = f.floor() as usize;
    let j = (i + 1).min(levels.len() - 1);
    levels[i] + (levels[j] - levels[i]) * (f - i as f32)
}

/// Hue (0..1), saturation, lightness of a color.
pub fn to_hsl(c: Color32) -> (f32, f32, f32) {
    let [r, g, b] = [c.r(), c.g(), c.b()].map(|v| f32::from(v) / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    if max - min < 1e-6 {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0, s, l)
}

pub fn from_hsl(h: f32, s: f32, l: f32) -> Color32 {
    let h = h.rem_euclid(1.0);
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let channel = |t: f32| {
        let t = t.rem_euclid(1.0);
        let v = if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        };
        (v.clamp(0.0, 1.0) * 255.0).round() as u8
    };
    Color32::from_rgb(channel(h + 1.0 / 3.0), channel(h), channel(h - 1.0 / 3.0))
}

/// Bars rising with the sound, in the cover's color.
fn spectrum(ui: &mut Ui, app: &mut MobileApp, rect: Rect, color: Color32) {
    let Some(client) = app.net.client.clone() else { return };
    let playing = app.playing();
    let levels = app.spectrum.levels(&client, ui.ctx());
    let n = levels.len().max(1);
    let step = rect.width() / n as f32;
    for (i, v) in levels.iter().enumerate() {
        let v = if playing { *v } else { 0.0 };
        let h = (rect.height() * v).max(3.0);
        let x = rect.min.x + step * i as f32;
        let bar = Rect::from_min_max(pos2(x + step * 0.2, rect.max.y - h), pos2(x + step * 0.8, rect.max.y));
        ui.painter().rect_filled(bar, step * 0.3, color.gamma_multiply(0.45 + 0.55 * v));
    }
    if playing {
        // 30 images a second are plenty for bars.
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
    }
}

/// The output in use: the one picked, else what Android picks for music
/// (something plugged or paired rather than the speaker).
fn current_output(outputs: &[gengfi_audio::output::OutputChoice]) -> Option<String> {
    use gengfi_audio::output::OutputSort;
    gengfi_audio::output::chosen_output().filter(|id| outputs.iter().any(|o| &o.id == id)).or_else(|| {
        outputs.iter().find(|o| o.sort != OutputSort::Speaker).or_else(|| outputs.first()).map(|o| o.id.clone())
    })
}

/// The open sheet, sliding up over a dimmed screen. A tap above it, the
/// back button or a swipe down on its handle closes it.
pub fn sheet(ctx: &egui::Context, app: &mut MobileApp, screen: Rect) {
    /// The height of a sheet's handle and title.
    const SHEET_TOP: f32 = 72.0;
    let Some(kind) = app.sheet.clone() else { return };
    // Above the keyboard.
    let whole = screen;
    let end = screen.max.y.min(ctx.content_rect().max.y - app.keyboard);
    let screen = Rect::from_min_max(screen.min, pos2(screen.max.x, end));
    let t = eased(app.sheet_at, 0.26);
    if t < 1.0 {
        ctx.request_repaint();
    }
    let height = match &kind {
        Sheet::Outputs(o) => 96.0 + 64.0 * o.len().max(1) as f32 + 24.0,
        Sheet::Queue => screen.height() * 0.82,
        Sheet::Sound => 470.0_f32.min(screen.height() * 0.85),
        Sheet::Timer => 230.0,
        Sheet::WhatsNew => screen.height() * 0.75,
        Sheet::Song(track) => super::song_menu::height(app, track).min(screen.height() * 0.85),
        Sheet::Playlist(target) => super::playlist_menu::height(app, target).min(screen.height() * 0.85),
        Sheet::NamePlaylist(_) => 250.0,
        Sheet::DeletePlaylist(_) => 250.0,
        Sheet::AddTo(_) => screen.height() * 0.75,
        Sheet::Listen(_) => 400.0_f32.min(screen.height() * 0.85),
    };
    let mut close = false;
    egui::Area::new(egui::Id::unique("sheet")).order(egui::Order::Foreground).fixed_pos(screen.min).show(ctx, |ui| {
        // Behind the system's bars too.
        let everything = ctx.content_rect();
        ui.set_clip_rect(everything);
        let veil = ui.allocate_rect(whole, Sense::click());
        ui.painter().rect_filled(everything, 0.0, Color32::from_black_alpha((150.0 * t) as u8));
        let shown = Rect::from_min_max(
            pos2(screen.min.x, screen.max.y - height + (1.0 - t) * height),
            pos2(screen.max.x, screen.max.y + (1.0 - t) * height),
        );
        let filled = Rect::from_min_max(shown.min, pos2(shown.max.x, everything.max.y.max(shown.max.y)));
        ui.painter().rect_filled(filled, egui::CornerRadius { nw: 12, ne: 12, sw: 0, se: 0 }, SURFACE);
        // Taps on the sheet itself don't close it; its top drags it down
        // (lower, a finger scrolls what the sheet lists).
        let body = ui.interact(shown, ui.scope_id().with("body"), Sense::drag());
        if super::swipe(&body).is_some_and(|s| s.done && s.by.y > 60.0 && s.from.y < shown.min.y + SHEET_TOP) {
            close = true;
        }
        ui.painter().rect_filled(
            Rect::from_center_size(pos2(shown.center().x, shown.min.y + 12.0), vec2(40.0, 4.0)),
            2.0,
            DIM,
        );
        let inner = Rect::from_min_max(shown.min + vec2(0.0, 26.0), shown.max);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner));
        child.set_clip_rect(shown);
        match kind {
            Sheet::Outputs(outputs) => close |= outputs_body(&mut child, &outputs),
            Sheet::Queue => queue_body(&mut child, app),
            Sheet::Sound => padded_body(&mut child, tr("Sound"), |ui| {
                super::more::sound_modes(ui, app);
                ui.separator();
                super::more::equalizer(ui, app);
            }),
            Sheet::Timer => padded_body(&mut child, tr("Sleep timer"), |ui| super::more::sleep_timer(ui, app)),
            Sheet::WhatsNew => close |= crate::whats_new::body(&mut child, app),
            Sheet::Song(track) => {
                close |= super::scrolled(&mut child, "song-menu", |ui| super::song_menu::body(ui, app, &track));
            }
            Sheet::Playlist(target) => {
                close |=
                    super::scrolled(&mut child, "playlist-menu", |ui| super::playlist_menu::body(ui, app, &target));
            }
            Sheet::NamePlaylist(naming) => close |= super::playlist_menu::name_body(&mut child, app, &naming),
            Sheet::DeletePlaylist(target) => close |= super::playlist_menu::delete_body(&mut child, app, &target),
            Sheet::AddTo(track) => close |= super::playlist_menu::add_body(&mut child, app, &track),
            Sheet::Listen(link) => {
                close |= super::scrolled(&mut child, "listen", |ui| super::together::ask(ui, app, &link));
            }
        }
        if veil.clicked() {
            close = true;
        }
    });
    if close {
        app.sheet = None;
    }
}

pub fn sheet_title(ui: &mut Ui, title: &str) {
    ui.horizontal(|ui| {
        ui.add_space(24.0);
        ui.label(egui::RichText::new(title).font(strong(19.0)));
    });
    ui.add_space(6.0);
}

fn padded_body(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    sheet_title(ui, title);
    egui::Frame::new().inner_margin(egui::Margin::symmetric(24, 0)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing = super::CHIPS;
        add(ui);
    });
}

/// Where the sound can go: this phone, headphones, Bluetooth (car, headset,
/// speaker)… whatever is connected right now. True once one is picked.
fn outputs_body(ui: &mut Ui, outputs: &[gengfi_audio::output::OutputChoice]) -> bool {
    use gengfi_audio::output::OutputSort;
    sheet_title(ui, tr("Play on"));
    let current = current_output(outputs);
    if outputs.is_empty() {
        ui.horizontal(|ui| {
            ui.add_space(24.0);
            ui.label(egui::RichText::new(tr("No other output connected")).color(DIM));
        });
    }
    let mut picked = false;
    for o in outputs {
        let (r_rect, hit) = ui.allocate_exact_size(vec2(ui.available_width(), 64.0), Sense::click());
        let on = current.as_deref() == Some(o.id.as_str());
        let color = if on { accent() } else { TEXT };
        let (icon, label) = match o.sort {
            OutputSort::Speaker => (Icon::Phone, tr("This phone").to_owned()),
            OutputSort::Headphones => (Icon::Headphones, tr("Headphones").to_owned()),
            OutputSort::Bluetooth => (Icon::Bluetooth, o.name.clone()),
            OutputSort::Usb | OutputSort::Other => (Icon::Output, o.name.clone()),
        };
        if hit.is_pointer_button_down_on() {
            ui.painter().rect_filled(r_rect, 0.0, PRESSED);
        }
        icons::paint(
            ui.painter(),
            Rect::from_center_size(pos2(r_rect.min.x + 40.0, r_rect.center().y), vec2(28.0, 28.0)),
            icon,
            color,
        );
        text_line(ui, pos2(r_rect.min.x + 72.0, r_rect.center().y - 11.0), &label, 17.0, color, r_rect.width() - 140.0);
        if on {
            icons::paint(
                ui.painter(),
                Rect::from_center_size(pos2(r_rect.max.x - 36.0, r_rect.center().y), vec2(22.0, 22.0)),
                Icon::Check,
                color,
            );
        }
        if hit.clicked() {
            gengfi_audio::output::choose_output(Some(o.id.clone()));
            picked = true;
        }
    }
    picked
}

/// A song of the queue being moved by its handle.
#[derive(Clone, Copy)]
struct Moving {
    id: u64,
    /// Where it was, and how far the finger has gone since (with the list).
    from: usize,
    by: f32,
}

/// The height of a song in the queue.
const QUEUED: f32 = 64.0;

/// Where a song moved `by` points from `from` lands, among `first..count`.
fn landing(from: usize, by: f32, first: usize, count: usize) -> usize {
    let to = from as f32 + (by / QUEUED).round();
    (to.max(first as f32) as usize).min(count.saturating_sub(1))
}

/// What plays next: tap a song to jump to it, × to take it out, its handle
/// to move it. A long press opens its menu.
fn queue_body(ui: &mut Ui, app: &mut MobileApp) {
    ui.horizontal(|ui| {
        ui.add_space(24.0);
        ui.label(egui::RichText::new(tr("Queue")).font(strong(20.0)));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(12.0);
            if super::chip(ui, tr("Clear"), false).clicked() {
                app.command(Command::ClearQueue { keep_current: true });
            }
            if super::chip(ui, tr("Shuffle"), false).clicked() {
                app.command(Command::ShuffleQueue);
            }
        });
    });
    if matches!(app.queue, Loadable::Idle) {
        app.load_queue();
    }
    let queue = match app.queue.clone() {
        Loadable::Ready(q) => q,
        Loadable::Failed(e) => {
            if super::failure(ui, &e) {
                app.queue = Loadable::Idle;
            }
            return;
        }
        _ => return super::loading(ui),
    };
    if queue.items.is_empty() {
        return super::empty(ui, app, tr("The queue is empty"), tr("Play a song, or add some from their menu."));
    }
    let area = ui.available_rect_before_wrap();
    let handles = Rect::from_min_max(pos2(area.max.x - 56.0, area.min.y), area.max);
    let moving_id = ui.scope_id().with("queue-moving");
    let mut moving: Option<Moving> = ui.data(|d| d.get_temp(moving_id));
    let mut step = super::touch_scroll_except(ui, "queue-scroll", area, Some(handles));
    let finger = ui.input(|i| i.pointer.interact_pos());
    if let (Some(m), Some(at)) = (&mut moving, finger) {
        // Near an end of the list, it comes along.
        let edge = 56.0;
        let pull = (area.min.y + edge - at.y).max(0.0) - (at.y - area.max.y + edge).max(0.0);
        step = (pull / edge).clamp(-1.0, 1.0) * 600.0 * ui.input(|i| i.stable_dt).min(0.05);
        m.by -= step;
        ui.ctx().request_repaint();
    }
    let current = queue.current_index;
    let start = current.unwrap_or(0);
    let first = current.map_or(0, |c| c + 1);
    let count = queue.items.len();
    let out = egui::ScrollArea::vertical()
        .id_salt("queue")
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
            ui.spacing_mut().item_spacing.y = 0.0;
            // The one in the hand, drawn last: over the others.
            let mut lifted = None;
            for (i, item) in queue.items.iter().enumerate().skip(start) {
                if Some(i) == current.map(|c| c + 1) {
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.add_space(24.0);
                        ui.label(egui::RichText::new(tr("Next up")).color(DIM).size(14.0));
                    });
                    ui.add_space(4.0);
                }
                let (rect, r) = super::whole_line(ui, QUEUED);
                if moving.is_some_and(|m| m.id == item.id) {
                    lifted = Some((i, rect));
                } else if !ui.is_rect_visible(rect.expand(QUEUED)) {
                    continue;
                }
                // The others make room.
                let shift = match moving {
                    Some(m) if m.id != item.id => {
                        let to = landing(m.from, m.by, first, count);
                        if i > m.from && i <= to {
                            -QUEUED
                        } else if i < m.from && i >= to {
                            QUEUED
                        } else {
                            0.0
                        }
                    }
                    _ => 0.0,
                };
                let shift = ui.ctx().animate_value_with_time(
                    moving_id.with(item.id),
                    shift,
                    if moving.is_some() { 0.12 } else { 0.0 },
                );
                let here = Some(i) == current;
                if !here {
                    let handle = Rect::from_min_max(pos2(rect.max.x - 56.0, rect.min.y), rect.max);
                    let hr = ui.interact(handle, moving_id.with(("handle", item.id)), Sense::drag());
                    if hr.drag_started() {
                        moving = Some(Moving { id: item.id, from: i, by: 0.0 });
                    }
                    if let Some(m) = moving.as_mut().filter(|m| m.id == item.id) {
                        m.by += hr.drag_delta().y;
                        if hr.drag_stopped() {
                            let to = landing(m.from, m.by, first, count);
                            app.move_queued(m.id, m.from, to);
                            moving = None;
                        }
                    }
                }
                if moving.is_some_and(|m| m.id == item.id) {
                    continue;
                }
                if r.is_pointer_button_down_on() {
                    ui.painter().rect_filled(rect, 0.0, PRESSED);
                }
                queued(ui, app, item, rect.translate(vec2(0.0, shift)), here);
                if !here {
                    let x_rect = Rect::from_center_size(pos2(rect.max.x - 80.0, rect.center().y), vec2(TOUCH, QUEUED));
                    if ui.interact(x_rect, ui.scope_id().with(("remove", item.id)), Sense::click()).clicked() {
                        app.command(Command::RemoveFromQueue { item_id: item.id });
                        continue;
                    }
                }
                if r.secondary_clicked() {
                    app.open_sheet(Sheet::Song(Box::new(item.track.clone())));
                } else if r.clicked() && !here {
                    app.command(Command::PlayQueueItem { item_id: item.id });
                } else if r.clicked() {
                    app.toggle_play();
                }
            }
            if let (Some(m), Some((i, rect))) = (moving, lifted) {
                let rect = rect.translate(vec2(0.0, m.by));
                ui.painter().rect_filled(rect.shrink2(vec2(8.0, 0.0)), super::MEDIUM, crate::app::RAISED);
                queued(ui, app, &queue.items[i], rect, false);
            }
            ui.add_space(24.0);
        });
    // The finger is gone without a word (another app came over).
    if !ui.input(|i| i.pointer.any_down()) {
        moving = None;
    }
    ui.data_mut(|d| match moving {
        Some(m) => {
            d.insert_temp(moving_id, m);
        }
        None => {
            d.remove::<Moving>(moving_id);
        }
    });
    super::touch_scrolled(ui, "queue-scroll", area, out.state.clamped_offset().y);
}

/// A song of the queue, painted in `rect`: `here`, it is the one playing.
fn queued(ui: &Ui, app: &mut MobileApp, item: &gengfi_model::QueueItem, rect: Rect, here: bool) {
    let art = Rect::from_min_size(pos2(rect.min.x + 24.0, rect.min.y + 8.0), vec2(48.0, 48.0));
    app.art.paint(ui, &app.net, art, &item.track.thumbnails, super::SMALL);
    let x = art.max.x + 12.0;
    let width = rect.max.x - x - if here { 64.0 } else { 108.0 };
    text_line(ui, pos2(x, rect.min.y + 12.0), &item.track.title, 16.0, if here { accent() } else { TEXT }, width);
    text_line(ui, pos2(x, rect.min.y + 34.0), &artists(&item.track), 14.0, DIM, width);
    let at = |from_right: f32, side: f32| {
        Rect::from_center_size(pos2(rect.max.x - from_right, rect.center().y), vec2(side, side))
    };
    if here {
        icons::paint(ui.painter(), at(36.0, 20.0), if app.playing() { Icon::Pause } else { Icon::Play }, accent());
        return;
    }
    icons::paint(ui.painter(), at(80.0, 16.0), Icon::Close, DIM);
    // The handle: three lines.
    let handle = at(32.0, 18.0);
    for y in [-5.0, 0.0, 5.0] {
        let line = Rect::from_center_size(handle.center() + vec2(0.0, y), vec2(18.0, 2.0));
        ui.painter().rect_filled(line, 1.0, DIM);
    }
}

/// The playing song's cover in the chosen style.
fn cover(ui: &Ui, app: &mut MobileApp, rect: Rect, thumbs: &[gengfi_model::Thumbnail], rounding: f32) {
    match app.look.cover {
        crate::look::Cover::Square => app.art.paint(ui, &app.net, rect, thumbs, rounding),
        crate::look::Cover::Round => app.art.paint(ui, &app.net, rect, thumbs, rect.width() / 2.0),
        crate::look::Cover::Vinyl => {
            let id = egui::Id::unique("vinyl-angle");
            let dt = ui.input(|i| i.stable_dt).min(0.1);
            let mut angle: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(0.0);
            if app.playing() && !crate::perf::economy() {
                angle = (angle + dt * 0.9) % std::f32::consts::TAU;
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
            }
            ui.data_mut(|d| d.insert_temp(id, angle));
            vinyl(ui, app, rect, thumbs, angle);
        }
    }
}

fn vinyl(ui: &Ui, app: &mut MobileApp, rect: Rect, thumbs: &[gengfi_model::Thumbnail], angle: f32) {
    use std::f32::consts::TAU;
    let painter = ui.painter();
    let c = rect.center();
    let r = rect.width().min(rect.height()) / 2.0;
    let disc = Color32::from_rgb(0x12, 0x12, 0x16);
    painter.circle_filled(c, r, disc);
    for k in 1..6 {
        painter.circle_stroke(c, r * (0.62 + k as f32 * 0.065), egui::Stroke::new(0.8, Color32::from_white_alpha(14)));
    }
    let label = r * 0.6;
    let px = (label * 2.0 * ui.ctx().pixels_per_point()) as u32;
    match app.art.get(&app.net, thumbs, px) {
        Some(texture) => {
            let mut mesh = egui::Mesh::with_texture(texture.id());
            mesh.vertices.push(egui::epaint::Vertex { pos: c, uv: pos2(0.5, 0.5), color: Color32::WHITE });
            let n = 64;
            for i in 0..=n {
                let a = i as f32 / n as f32 * TAU;
                let p = c + egui::Vec2::angled(a) * label;
                let uv = pos2(0.5, 0.5) + egui::Vec2::angled(a - angle) * 0.5;
                mesh.vertices.push(egui::epaint::Vertex { pos: p, uv, color: Color32::WHITE });
                if i > 0 {
                    mesh.add_triangle(0, i as u32, i as u32 + 1);
                }
            }
            painter.add(egui::Shape::mesh(mesh));
        }
        None => {
            painter.circle_filled(c, label, SURFACE);
        }
    }
    painter.circle_filled(c, (r * 0.05).max(3.0), disc);
}

#[cfg(test)]
mod vis_tests {
    use super::*;

    #[test]
    fn hsl_round_trips() {
        for c in [Color32::from_rgb(200, 40, 90), Color32::from_rgb(20, 180, 120), Color32::from_rgb(60, 60, 220)] {
            let (h, s, l) = to_hsl(c);
            let back = from_hsl(h, s, l);
            for (a, b) in [(c.r(), back.r()), (c.g(), back.g()), (c.b(), back.b())] {
                assert!(a.abs_diff(b) <= 1, "{c:?} -> {back:?}");
            }
        }
        assert_eq!(vis_sample(&[], 0.5), 0.0);
        assert!((vis_sample(&[0.0, 1.0], 0.5) - 0.5).abs() < 1e-6);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Screen;
    use crate::testing::{Phone, song};
    use gengfi_model::{QueueItem, QueueSnapshot};
    use std::sync::Arc;

    #[test]
    fn nothing_overlaps_on_any_screen() {
        for (w, h) in [(412.0, 892.0), (320.0, 568.0), (277.0, 540.0), (844.0, 366.0), (800.0, 1200.0), (640.0, 320.0)]
        {
            let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(w, h));
            let l = layout(screen);
            let words = Rect::from_min_max(pos2(l.column.min.x, l.title_y), pos2(l.column.max.x, l.title_y + 52.0));
            assert!(screen.contains_rect(l.art) && !l.art.intersects(words), "{w}x{h}: {:?} {words:?}", l.art);
            assert!(l.title_y >= 56.0 && l.title_y + 52.0 <= l.seek_y, "{w}x{h}");
            assert!(l.seek_y + 34.0 <= l.controls_y - 36.0 + 8.0, "{w}x{h}: the times are above the buttons");
            assert!(l.tools_y + 24.0 <= h, "{w}x{h}");
            if let Some(bars) = l.bars {
                assert!(!bars.intersects(l.art) && !bars.intersects(words), "{w}x{h}");
            }
        }
    }

    /// The queue open, the first song playing.
    fn queue() -> Phone {
        let mut phone = Phone::playing(song("v0", "Song 0"));
        phone.app.go(Screen::Player);
        let items =
            (0..8).map(|i| QueueItem { id: i + 1, track: song(&format!("v{i}"), &format!("Song {i}")), origin: None });
        let items = items.collect();
        phone.app.queue =
            Loadable::Ready(Arc::new(QueueSnapshot { items, current_index: Some(0), ..Default::default() }));
        phone.app.sheet = Some(Sheet::Queue);
        phone.frame(vec![]);
        phone.frame(vec![]);
        phone
    }

    #[test]
    fn a_song_is_moved_by_its_handle() {
        let mut phone = queue();
        let from = phone.place("Song 1");
        let handle = pos2(crate::testing::SIZE.x - 28.0, from.center().y + 8.0);
        phone.swipe(handle, vec2(0.0, QUEUED * 2.0));
        assert_eq!(phone.sent(), vec![Command::MoveInQueue { item_id: 2, to_index: 3 }]);
        // Shown at once.
        let order = ["Song 2", "Song 3", "Song 1", "Song 4"].map(|t| phone.place(t).top());
        assert!(order.is_sorted(), "{order:?}");
        // Never before the song that plays.
        phone.swipe(pos2(handle.x, phone.place("Song 2").center().y + 8.0), vec2(0.0, -300.0));
        assert_eq!(phone.sent(), vec![]);
    }

    #[test]
    fn a_song_leaves_the_queue_with_its_cross() {
        let mut phone = queue();
        phone.tap(pos2(crate::testing::SIZE.x - 80.0, phone.place("Song 2").center().y + 8.0));
        assert_eq!(phone.sent(), vec![Command::RemoveFromQueue { item_id: 3 }]);
        phone.hold(phone.place("Song 3").center());
        assert!(matches!(&phone.app.sheet, Some(Sheet::Song(t)) if t.title == "Song 3"));
    }
}
