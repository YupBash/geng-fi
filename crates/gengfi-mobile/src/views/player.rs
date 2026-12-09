//! The full-screen player and the car mode.

use super::{artists, text_line};
use crate::app::{DIM, MobileApp, SURFACE, TEXT, accent};
use crate::i18n::tr;
use crate::icons::{self, Icon};
use egui::{Color32, FontId, Rect, Sense, Ui, pos2, vec2};
use gengfi_model::{Command, PlaylistId, RepeatMode};

fn time(ms: u64) -> String {
    let s = ms / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

/// Seek bar across `rect`; dragging previews, releasing seeks.
fn seek_bar(ui: &mut Ui, app: &mut MobileApp, rect: Rect, color: Color32, thick: f32) {
    let duration = app.state.as_ref().and_then(|s| s.duration_ms).unwrap_or(0);
    let r = ui.interact(rect.expand2(vec2(0.0, 14.0)), ui.scope_id().with("seek"), Sense::click_and_drag());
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
        app.command(Command::Seek { position_ms: (f as f64 * duration as f64) as u64 });
    }
    let f = app.seek_drag.unwrap_or(if duration > 0 { app.position_ms() as f32 / duration as f32 } else { 0.0 });
    let track = Rect::from_center_size(rect.center(), vec2(rect.width(), thick));
    ui.painter().rect_filled(track, thick / 2.0, Color32::from_white_alpha(40));
    let done = Rect::from_min_size(track.min, vec2(track.width() * f.clamp(0.0, 1.0), thick));
    ui.painter().rect_filled(done, thick / 2.0, color);
    ui.painter().circle_filled(pos2(done.max.x, track.center().y), thick * 1.6, color);
    if duration > 0 {
        let walking = app.playing();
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

/// The full-screen player: the cover's color fades into the page, a big
/// cover, title and artist with the like button, the seek bar, the controls.
pub fn full(ui: &mut Ui, app: &mut MobileApp) {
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
    // The cover's color at the top, fading into the page.
    let tint = app.art.accent(&track.thumbnails).map_or(Color32::from_rgb(40, 40, 52), deepen);
    gradient(ui, rect, tint, crate::app::bg());
    // A swipe down closes the player.
    let swipe = ui.interact(rect, ui.scope_id().with("player-swipe"), Sense::drag());
    if swipe.drag_stopped() && swipe.drag_delta().y > 0.0 && ui.input(|i| i.pointer.velocity().y > 300.0) {
        app.back();
    }
    let pad = 24.0;
    let w = rect.width() - pad * 2.0;
    let left = rect.min.x + pad;

    // Top: close, what is playing from, car mode.
    let top = rect.min.y + 8.0;
    let down = Rect::from_min_size(pos2(rect.min.x + 8.0, top), vec2(48.0, 48.0));
    icons::paint(ui.painter(), down.shrink(12.0), Icon::Down, TEXT);
    if ui.interact(down, ui.scope_id().with("close"), Sense::click()).clicked() {
        app.back();
    }
    let car = Rect::from_min_size(pos2(rect.max.x - 56.0, top), vec2(48.0, 48.0));
    icons::paint(ui.painter(), car.shrink(12.0), Icon::Car, TEXT);
    if ui.interact(car, ui.scope_id().with("car"), Sense::click()).clicked() {
        app.go(crate::app::Screen::Car);
    }
    ui.painter().text(
        pos2(rect.center().x, top + 14.0),
        egui::Align2::CENTER_CENTER,
        tr("Now playing").to_uppercase(),
        FontId::proportional(12.0),
        TEXT.gamma_multiply(0.8),
    );
    let from = track.album.as_ref().map_or_else(|| artists(&track), |a| a.name.clone());
    let from_w = w - 96.0;
    let galley = ui.fonts_mut(|f| {
        let mut job =
            egui::text::LayoutJob::single_section(from, egui::TextFormat::simple(FontId::proportional(15.0), TEXT));
        job.wrap = egui::text::TextWrapping::truncate_at_width(from_w);
        f.layout_job(job)
    });
    ui.painter().galley(pos2(rect.center().x - galley.size().x / 2.0, top + 24.0), galley, TEXT);

    // Laid out from the bottom up; the cover gets the room left.
    let bottom = rect.max.y - 16.0;
    let controls_y = bottom - 52.0;
    let seek_y = controls_y - 84.0;
    let title_y = seek_y - 84.0;
    let cover_top = top + 72.0;
    let side = w.min(title_y - cover_top - 24.0).max(120.0);
    let art = Rect::from_min_size(
        pos2(rect.center().x - side / 2.0, cover_top + (title_y - cover_top - 24.0 - side) / 2.0),
        vec2(side, side),
    );
    cover(ui, app, art, &track.thumbnails, 8.0);

    // Title, artist and the like button.
    text_line(ui, pos2(left, title_y), &track.title, 24.0, TEXT, w - 60.0);
    text_line(ui, pos2(left, title_y + 34.0), &artists(&track), 17.0, DIM, w - 60.0);
    let liked = track.like_status == Some(gengfi_model::LikeStatus::Like);
    let heart = Rect::from_center_size(pos2(rect.max.x - pad - 20.0, title_y + 26.0), vec2(48.0, 48.0));
    if liked {
        ui.painter().circle_filled(heart.center(), 17.0, accent());
        icons::paint(
            ui.painter(),
            Rect::from_center_size(heart.center(), vec2(20.0, 20.0)),
            Icon::Check,
            Color32::BLACK,
        );
    } else {
        ui.painter().circle_stroke(heart.center(), 15.0, egui::Stroke::new(2.0, TEXT));
        icons::paint(ui.painter(), Rect::from_center_size(heart.center(), vec2(18.0, 18.0)), Icon::Plus, TEXT);
    }
    if ui.interact(heart, ui.scope_id().with("like"), Sense::click()).clicked() {
        app.command(Command::ToggleLikeCurrent);
        app.toast(if liked { tr("Removed from liked songs") } else { tr("Added to liked songs") });
    }

    seek_bar(ui, app, Rect::from_min_size(pos2(left, seek_y), vec2(w, 8.0)), TEXT, 4.0);

    // Shuffle, previous, play, next, repeat.
    let (shuffle, repeat) = app.state.as_ref().map_or((false, RepeatMode::Off), |s| (s.shuffle, s.repeat));
    let cy = controls_y;
    let at = |x: f32| pos2(x, cy);
    let play = Rect::from_center_size(at(rect.center().x), vec2(76.0, 76.0));
    ui.painter().circle_filled(play.center(), 38.0, TEXT);
    icons::paint(ui.painter(), play.shrink(22.0), if app.playing() { Icon::Pause } else { Icon::Play }, Color32::BLACK);
    let span = w / 2.0;
    let buttons = [
        (left + 14.0, Icon::Shuffle, if shuffle { accent() } else { TEXT }, 28.0, Command::ToggleShuffle),
        (rect.center().x - span * 0.5, Icon::Previous, TEXT, 36.0, Command::Previous),
        (rect.center().x, Icon::Play, TEXT, 0.0, Command::TogglePlay),
        (rect.center().x + span * 0.5, Icon::Next, TEXT, 36.0, Command::Next),
        (
            rect.max.x - pad - 14.0,
            if repeat == RepeatMode::One { Icon::RepeatOne } else { Icon::Repeat },
            if repeat == RepeatMode::Off { TEXT } else { accent() },
            28.0,
            Command::CycleRepeat,
        ),
    ];
    for (i, (x, icon, color, size, command)) in buttons.into_iter().enumerate() {
        let hit = Rect::from_center_size(at(x), vec2(64.0, 64.0));
        if size > 0.0 {
            icons::paint(ui.painter(), Rect::from_center_size(at(x), vec2(size, size)), icon, color);
            if color == accent() {
                ui.painter().circle_filled(at(x) + vec2(0.0, size / 2.0 + 7.0), 2.5, color);
            }
        }
        if ui.interact(hit, ui.scope_id().with(("ctl", i)), Sense::click()).clicked() {
            app.command(command);
        }
    }
}

/// A darker, richer version of a cover color, for the background.
fn deepen(c: Color32) -> Color32 {
    let [r, g, b, _] = c.to_array();
    let max = r.max(g).max(b).max(1) as f32;
    // Same hue, at a fixed, fairly dark brightness.
    let k = 150.0 / max;
    let f = |v: u8| ((v as f32 * k).min(255.0) * 0.55) as u8;
    Color32::from_rgb(f(r), f(g), f(b))
}

/// `top` at the top of `rect`, fading to `bottom` two thirds of the way down.
fn gradient(ui: &Ui, rect: Rect, top: Color32, bottom: Color32) {
    let mid = rect.top() + rect.height() * 0.68;
    let mut mesh = egui::Mesh::default();
    for (y, c) in [(rect.top(), top), (mid, bottom), (rect.bottom(), bottom)] {
        mesh.colored_vertex(pos2(rect.left(), y), c);
        mesh.colored_vertex(pos2(rect.right(), y), c);
    }
    for i in 0..2u32 {
        let k = i * 2;
        mesh.add_triangle(k, k + 1, k + 2);
        mesh.add_triangle(k + 1, k + 3, k + 2);
    }
    ui.painter().add(egui::Shape::mesh(mesh));
}

/// Car mode: black, huge buttons, big text, swipes to change songs, the
/// screen stays on.
pub fn car(ui: &mut Ui, app: &mut MobileApp) {
    let rect = ui.max_rect();
    ui.painter().rect_filled(rect, 0.0, Color32::BLACK);
    let pad = 20.0;
    // Exit, top left, big.
    let exit = Rect::from_min_size(rect.min + vec2(8.0, 8.0), vec2(64.0, 64.0));
    icons::paint(ui.painter(), exit.shrink(18.0), Icon::Close, DIM);
    if ui.interact(exit, ui.scope_id().with("car-exit"), Sense::click()).clicked() {
        app.back();
        return;
    }
    ui.painter().text(
        pos2(rect.center().x, rect.min.y + 40.0),
        egui::Align2::CENTER_CENTER,
        tr("Car mode"),
        FontId::proportional(15.0),
        DIM,
    );
    let controls_h = (rect.height() * 0.30).clamp(150.0, 260.0);
    let info =
        Rect::from_min_max(pos2(rect.min.x, rect.min.y + 80.0), pos2(rect.max.x, rect.max.y - controls_h - 70.0));
    let Some(track) = app.current().cloned() else {
        // Nothing playing: one big way to start.
        let start = Rect::from_center_size(info.center(), vec2(rect.width() - pad * 2.0, 120.0));
        ui.painter().rect_filled(start, 24.0, SURFACE);
        icons::paint(
            ui.painter(),
            Rect::from_center_size(start.center() - vec2(0.0, 18.0), vec2(40.0, 40.0)),
            Icon::Shuffle,
            accent(),
        );
        ui.painter().text(
            start.center() + vec2(0.0, 28.0),
            egui::Align2::CENTER_CENTER,
            tr("Shuffle my liked songs"),
            FontId::proportional(22.0),
            TEXT,
        );
        if ui.interact(start, ui.scope_id().with("car-start"), Sense::click()).clicked() {
            if app.signed_in() {
                app.command(Command::PlayPlaylist {
                    playlist_id: PlaylistId::new("LM"),
                    start_index: 0,
                    shuffle: true,
                });
            } else {
                app.toast(tr("Sign in to YouTube Music to see your playlists and liked songs."));
            }
        }
        return;
    };
    // Swipe the song area: left = next, right = previous.
    let swipe = ui.interact(info, ui.scope_id().with("car-swipe"), Sense::click_and_drag());
    if swipe.drag_stopped() {
        let dx = swipe.drag_delta().x;
        let total =
            ui.input(|i| i.pointer.press_origin().zip(i.pointer.interact_pos()).map(|(a, b)| b.x - a.x)).unwrap_or(dx);
        if total < -80.0 {
            app.command(Command::Next);
        } else if total > 80.0 {
            app.command(Command::Previous);
        }
    }
    let side = (info.height() - 110.0).min(rect.width() * 0.62).max(80.0);
    let art = Rect::from_min_size(pos2(info.center().x - side / 2.0, info.min.y), vec2(side, side));
    cover(ui, app, art, &track.thumbnails, 16.0);
    let tw = rect.width() - pad * 2.0;
    let title_y = art.max.y + 18.0;
    centered_line(ui, pos2(rect.center().x, title_y), &track.title, 30.0, TEXT, tw);
    centered_line(ui, pos2(rect.center().x, title_y + 42.0), &artists(&track), 21.0, DIM, tw);
    seek_bar(
        ui,
        app,
        Rect::from_min_size(pos2(rect.min.x + pad, rect.max.y - controls_h - 44.0), vec2(tw, 10.0)),
        accent(),
        6.0,
    );
    // Three huge buttons across the bottom.
    let controls = Rect::from_min_max(
        pos2(rect.min.x + 10.0, rect.max.y - controls_h),
        pos2(rect.max.x - 10.0, rect.max.y - 10.0),
    );
    let gap = 10.0;
    let bw = (controls.width() - gap * 2.0) / 3.0;
    let items = [
        (Icon::Previous, Command::Previous),
        (if app.playing() { Icon::Pause } else { Icon::Play }, Command::TogglePlay),
        (Icon::Next, Command::Next),
    ];
    for (i, (icon, command)) in items.into_iter().enumerate() {
        let b = Rect::from_min_size(
            pos2(controls.min.x + (bw + gap) * i as f32, controls.min.y),
            vec2(bw, controls.height()),
        );
        let r = ui.interact(b, ui.scope_id().with(("car", i)), Sense::click());
        let main = i == 1;
        let fill = if r.is_pointer_button_down_on() {
            Color32::from_white_alpha(60)
        } else if main {
            accent()
        } else {
            Color32::from_rgb(0x1E, 0x1E, 0x24)
        };
        ui.painter().rect_filled(b, 26.0, fill);
        let s = bw.min(b.height()) * 0.42;
        icons::paint(
            ui.painter(),
            Rect::from_center_size(b.center(), vec2(s, s)),
            icon,
            if main { Color32::BLACK } else { TEXT },
        );
        if r.clicked() {
            app.command(command);
        }
    }
}

fn centered_line(ui: &Ui, top: egui::Pos2, text: &str, size: f32, color: Color32, width: f32) {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat::simple(FontId::proportional(size), color),
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let pos = pos2(top.x - galley.size().x / 2.0, top.y);
    ui.painter().galley(pos, galley, color);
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
            if app.playing() {
                angle = (angle + dt * 0.9) % std::f32::consts::TAU;
                ui.ctx().request_repaint();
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
