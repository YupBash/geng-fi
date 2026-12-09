//! What you listened to: time, plays, top songs and artists, by hour.

use super::{PAD, card, chip, dim, glow, header, loading, section, text_line};
use crate::app::{DIM, Loadable, MobileApp, RAISED, TEXT, accent};
use crate::i18n::tr;
use egui::{FontId, Rect, Sense, Ui, pos2, vec2};
use gengfi_model::{StatsRange, Thumbnail};

/// "12 h 05" or "34 min".
fn duration(ms: u64) -> String {
    let min = ms / 60_000;
    if min >= 60 { format!("{} h {:02}", min / 60, min % 60) } else { format!("{min} min") }
}

pub fn show(ui: &mut Ui, app: &mut MobileApp) {
    glow(ui, accent(), 220.0);
    header(ui, app, tr("Stats"), false);
    ui.horizontal_wrapped(|ui| {
        ui.add_space(PAD);
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        for (range, label) in [
            (StatsRange::Week, tr("7 days")),
            (StatsRange::Month, tr("30 days")),
            (StatsRange::Year, tr("12 months")),
            (StatsRange::All, tr("All time")),
        ] {
            if chip(ui, label, app.stats_range == range).clicked() && app.stats_range != range {
                app.stats_range = range;
                app.load_stats();
            }
        }
    });
    ui.add_space(10.0);
    let report = match app.stats.clone() {
        Loadable::Ready(r) => r,
        Loadable::Failed(e) => return dim(ui, &e),
        _ => return loading(ui),
    };
    if report.plays == 0 {
        dim(ui, tr("Nothing listened to in this period yet. Play some music and come back!"));
        return;
    }
    // Four numbers, two by two.
    let tiles = [
        (duration(report.total_played_ms), tr("listened")),
        (report.plays.to_string(), tr("plays")),
        (report.distinct_tracks.to_string(), tr("songs")),
        (report.distinct_artists.to_string(), tr("artists")),
    ];
    let gap = 10.0;
    let w = (ui.available_width() - PAD * 2.0 - gap) / 2.0;
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 84.0 * 2.0 + gap), Sense::hover());
    for (i, (value, label)) in tiles.iter().enumerate() {
        let tile = Rect::from_min_size(
            pos2(area.min.x + PAD + (i % 2) as f32 * (w + gap), area.min.y + (i / 2) as f32 * (84.0 + gap)),
            vec2(w, 84.0),
        );
        ui.painter().rect_filled(tile, 16.0, RAISED);
        let color = if i == 0 { accent() } else { TEXT };
        ui.painter().text(
            tile.min + vec2(16.0, 14.0),
            egui::Align2::LEFT_TOP,
            value,
            FontId::proportional(26.0),
            color,
        );
        ui.painter().text(tile.min + vec2(16.0, 52.0), egui::Align2::LEFT_TOP, label, FontId::proportional(14.0), DIM);
    }
    // When during the day.
    if report.by_hour_ms.iter().any(|&m| m > 0) {
        section(ui, tr("When you listen"));
        ui.add_space(4.0);
        card(ui, |ui| hours(ui, &report.by_hour_ms));
    }
    if !report.top_tracks.is_empty() {
        section(ui, tr("Top songs"));
        for (i, t) in report.top_tracks.iter().take(10).enumerate() {
            let thumbs: Vec<Thumbnail> =
                t.thumbnail.iter().map(|url| Thumbnail { url: url.clone(), width: 120, height: 120 }).collect();
            let sub = format!("{} · {} {}", t.artist, t.plays, tr("plays"));
            if ranked(ui, app, i + 1, &thumbs, &t.title, &sub).clicked() {
                app.command(gengfi_model::Command::PlayVideo { video_id: t.video_id.clone() });
            }
        }
    }
    if !report.top_artists.is_empty() {
        section(ui, tr("Top artists"));
        for (i, a) in report.top_artists.iter().take(10).enumerate() {
            let sub = format!("{} · {}", duration(a.played_ms), format_args!("{} {}", a.plays, tr("plays")));
            let r = ranked(ui, app, i + 1, &[], &a.name, &sub);
            if r.clicked()
                && let Some(id) = &a.id
            {
                app.go(crate::app::Screen::Detail(crate::app::DetailKey::Artist(id.clone())));
            }
        }
    }
}

/// 24 bars, midnight to midnight.
fn hours(ui: &mut Ui, by_hour: &[u64]) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(w, 120.0), Sense::hover());
    let max = by_hour.iter().copied().max().unwrap_or(1).max(1) as f32;
    let chart = Rect::from_min_max(rect.min, pos2(rect.max.x, rect.max.y - 20.0));
    let step = chart.width() / 24.0;
    let peak = by_hour.iter().enumerate().max_by_key(|(_, v)| **v).map_or(0, |(i, _)| i);
    for h in 0..24 {
        let v = by_hour.get(h).copied().unwrap_or(0) as f32 / max;
        let x = chart.min.x + step * h as f32;
        let bar_h = (chart.height() * v).max(3.0);
        let bar = Rect::from_min_max(pos2(x + step * 0.18, chart.max.y - bar_h), pos2(x + step * 0.82, chart.max.y));
        ui.painter().rect_filled(bar, 3.0, if h == peak { accent() } else { accent().gamma_multiply(0.35) });
    }
    for h in [0, 6, 12, 18] {
        ui.painter().text(
            pos2(chart.min.x + step * h as f32 + step / 2.0, rect.max.y - 8.0),
            egui::Align2::CENTER_CENTER,
            format!("{h}h"),
            FontId::proportional(12.0),
            DIM,
        );
    }
}

/// A numbered row.
fn ranked(
    ui: &mut Ui,
    app: &mut MobileApp,
    rank: usize,
    thumbs: &[Thumbnail],
    title: &str,
    sub: &str,
) -> egui::Response {
    let w = ui.available_width();
    let (rect, r) = ui.allocate_exact_size(vec2(w, 60.0), Sense::click());
    if !ui.is_rect_visible(rect) {
        return r;
    }
    if r.is_pointer_button_down_on() {
        ui.painter().rect_filled(rect, 0.0, egui::Color32::from_white_alpha(10));
    }
    ui.painter().text(
        pos2(rect.min.x + PAD + 10.0, rect.center().y),
        egui::Align2::CENTER_CENTER,
        rank.to_string(),
        FontId::proportional(17.0),
        if rank <= 3 { accent() } else { DIM },
    );
    let mut x = rect.min.x + PAD + 30.0;
    if !thumbs.is_empty() {
        let art = Rect::from_min_size(pos2(x, rect.min.y + 6.0), vec2(48.0, 48.0));
        app.art.paint(ui, &app.net, art, thumbs, 6.0);
        x = art.max.x + 12.0;
    }
    text_line(ui, pos2(x, rect.min.y + 10.0), title, 16.0, TEXT, rect.max.x - x - PAD);
    text_line(ui, pos2(x, rect.min.y + 33.0), sub, 13.5, DIM, rect.max.x - x - PAD);
    r
}
