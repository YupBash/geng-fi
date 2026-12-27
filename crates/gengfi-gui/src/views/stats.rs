//! Stats: local listening statistics (top artists and tracks, time of day,
//! music while gaming). Everything comes from plays recorded on this PC.

use crate::i18n::{tr, trf};
use crate::net::{Msg, Net};
use crate::state::Loadable;
use crate::theme::{self, Icon, palette};
use crate::views::Cx;
use crate::widgets::{art, buttons, common};
use egui::{Align2, Rect, RichText, Sense, Ui, pos2, vec2};
use gengfi_model::{StatsRange, StatsReport};

#[derive(Debug, Default)]
pub struct StatsPage {
    range: StatsRange,
    data: Loadable<StatsReport>,
}

/// The range's name in the interface language.
fn range_label(range: StatsRange) -> &'static str {
    match range {
        StatsRange::Week => tr("Last 7 days"),
        StatsRange::Month => tr("Last 30 days"),
        StatsRange::Year => tr("Last 12 months"),
        StatsRange::All => tr("All time"),
    }
}

/// "3 h 05 min" / "42 min".
pub fn duration_words(ms: u64) -> String {
    let mins = ms / 60_000;
    match mins {
        0 if ms > 0 => tr("under a minute").into(),
        m if m < 60 => format!("{m} min"),
        m => format!("{} h {:02} min", m / 60, m % 60),
    }
}

impl StatsPage {
    pub fn load(&mut self, net: &Net) {
        self.data = Loadable::Loading;
        let range = self.range;
        net.fetch(move |c| Msg::Stats { range, result: c.stats(range) });
    }

    pub fn apply(&mut self, range: StatsRange, result: gengfi_model::Result<StatsReport>) {
        if range != self.range {
            return;
        }
        self.data = Loadable::from_result(result);
    }

    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        crate::views::library::header(ui, cx, &crate::nav::Route::Stats);
        ui.horizontal(|ui| {
            for r in StatsRange::ALL {
                if buttons::chip(ui, range_label(r), self.range == r).clicked() && self.range != r {
                    self.range = r;
                    self.load(cx.net);
                }
            }
            ui.add_space(theme::space::S);
            common::caption(ui, tr("Recorded on this PC only"));
        });
        ui.add_space(theme::GAP);
        let report = match &self.data {
            Loadable::Ready(r) => r.clone(),
            Loadable::Failed(e) => {
                if common::error_state(ui, cx, e) {
                    self.load(cx.net);
                }
                return;
            }
            _ => {
                common::loading(ui, tr("Counting your plays"));
                return;
            }
        };
        if report.plays == 0 {
            common::empty_state(
                ui,
                Icon::Stats,
                tr("Nothing recorded yet"),
                tr(
                    "Every track you listen to for more than 10 seconds is counted here, including what you play while gaming.",
                ),
            );
            return;
        }
        crate::views::stats_badges::tiles(ui, &report);
        crate::views::stats_badges::show(ui, &report);
        ui.add_space(theme::GAP * 1.5);
        if ui.available_width() < 640.0 {
            top_artists(ui, &report);
            ui.add_space(theme::space::XL);
            top_tracks(ui, cx, &report);
        } else {
            ui.columns(2, |cols| {
                cols[1].set_max_width(cols[1].available_width() - theme::space::S);
                cols[0].set_max_width(cols[0].available_width() - theme::space::S);
                top_artists(&mut cols[0], &report);
                top_tracks(&mut cols[1], cx, &report);
            });
        }
        ui.add_space(theme::GAP * 1.5);
        hours(ui, &report);
        if !report.by_game.is_empty() {
            ui.add_space(theme::GAP * 1.5);
            games(ui, &report);
        }
    }
}

/// A row with a proportional hairline bar under the text.
fn bar_row(ui: &mut Ui, rank: usize, title: &str, detail: &str, fraction: f32) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 40.0), Sense::hover());
    let p = ui.painter();
    p.text(
        pos2(rect.left(), rect.top() + 12.0),
        Align2::LEFT_CENTER,
        format!("{rank}"),
        theme::regular(theme::size::CAPTION),
        palette::text_dim(),
    );
    let text_left = rect.left() + 26.0;
    let galley = common::elided(ui, title, theme::regular(theme::size::BODY), palette::text(), width - 26.0 - 90.0);
    p.galley(pos2(text_left, rect.top() + 3.0), galley, palette::text());
    p.text(
        pos2(rect.right(), rect.top() + 12.0),
        Align2::RIGHT_CENTER,
        detail,
        theme::regular(theme::size::CAPTION),
        palette::text_dim(),
    );
    let track = Rect::from_min_size(pos2(text_left, rect.top() + 28.0), vec2(width - 26.0, 2.0));
    p.rect_filled(track, 1.0, palette::hairline());
    let filled = Rect::from_min_size(track.min, vec2(track.width() * fraction.clamp(0.0, 1.0), 2.0));
    p.rect_filled(filled, 1.0, palette::accent());
}

fn top_artists(ui: &mut Ui, r: &StatsReport) {
    common::section_title(ui, tr("Top artists"));
    let max = r.top_artists.first().map_or(1, |a| a.played_ms.max(1));
    for (i, a) in r.top_artists.iter().take(10).enumerate() {
        bar_row(ui, i + 1, &a.name, &duration_words(a.played_ms), a.played_ms as f32 / max as f32);
    }
}

fn top_tracks(ui: &mut Ui, cx: &mut Cx<'_>, r: &StatsReport) {
    common::section_title(ui, tr("Top tracks"));
    for (i, t) in r.top_tracks.iter().take(10).enumerate() {
        let resp = ui
            .horizontal(|ui| {
                ui.label(
                    RichText::new(format!("{}", i + 1))
                        .font(theme::regular(theme::size::CAPTION))
                        .color(palette::text_faint()),
                );
                ui.add_space(4.0);
                let thumbs: Vec<gengfi_model::Thumbnail> = t
                    .thumbnail
                    .iter()
                    .map(|url| gengfi_model::Thumbnail { url: url.clone(), width: 0, height: 0 })
                    .collect();
                let art = art::square(ui, cx.art, &thumbs, 36.0, 4, &t.title, Sense::click());
                if art.hovered() {
                    // One click on the cover plays the track.
                    ui.painter().rect_filled(art.rect, 4.0, egui::Color32::from_black_alpha(170));
                    common::paint_icon(ui, art.rect.center(), Icon::Play, 13.0, palette::text());
                }
                if art.on_hover_text(tr("Play")).clicked() {
                    cx.command(gengfi_model::Command::PlayVideo { video_id: t.video_id.clone() });
                }
                ui.vertical(|ui| {
                    let w = ui.available_width() - 70.0;
                    let g = common::elided(ui, &t.title, theme::regular(theme::size::BODY), palette::text(), w);
                    ui.label(g);
                    let g =
                        common::elided(ui, &t.artist, theme::regular(theme::size::SECONDARY), palette::text_dim(), w);
                    ui.label(g);
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let plays = if t.plays == 1 {
                        tr("1 play").to_owned()
                    } else {
                        trf("{plays} plays", &[("plays", &t.plays.to_string())])
                    };
                    ui.label(
                        RichText::new(plays).font(theme::regular(theme::size::CAPTION)).color(palette::text_dim()),
                    );
                });
            })
            .response;
        if resp.interact(Sense::click()).on_hover_text(tr("Double-click to play")).double_clicked() {
            cx.command(gengfi_model::Command::PlayVideo { video_id: t.video_id.clone() });
        }
    }
}

fn hours(ui: &mut Ui, r: &StatsReport) {
    common::section_title(ui, tr("When you listen"));
    let width = ui.available_width().min(720.0);
    let height = 72.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, height + 18.0), Sense::hover());
    let p = ui.painter();
    let max = r.by_hour_ms.iter().copied().max().unwrap_or(0).max(1);
    let slot = width / 24.0;
    let mut hovered = None;
    for (h, ms) in r.by_hour_ms.iter().enumerate().take(24) {
        let x = rect.left() + slot * h as f32;
        let bar_h = (*ms as f32 / max as f32 * height).max(if *ms > 0 { 2.0 } else { 1.0 });
        let bar =
            Rect::from_min_max(pos2(x + 2.0, rect.top() + height - bar_h), pos2(x + slot - 2.0, rect.top() + height));
        let hot = resp.hover_pos().is_some_and(|pos| pos.x >= x && pos.x < x + slot);
        if hot {
            hovered = Some((h, *ms));
        }
        let color = if *ms == 0 {
            palette::hairline()
        } else if hot {
            palette::accent_hover()
        } else {
            palette::accent()
        };
        p.rect_filled(bar, 2.0, color);
        if h % 6 == 0 {
            p.text(
                pos2(x + 2.0, rect.top() + height + 10.0),
                Align2::LEFT_CENTER,
                format!("{h:02}:00"),
                theme::regular(theme::size::CAPTION),
                palette::text_faint(),
            );
        }
    }
    if let Some((h, ms)) = hovered {
        resp.on_hover_text(format!("{h:02}:00–{:02}:00: {}", (h + 1) % 24, duration_words(ms)));
    }
}

fn games(ui: &mut Ui, r: &StatsReport) {
    common::section_title(ui, tr("While gaming"));
    for g in &r.by_game {
        ui.horizontal(|ui| {
            ui.label(RichText::new(&g.game).font(theme::strong(theme::size::BODY)).color(palette::text()));
            ui.add_space(8.0);
            ui.label(RichText::new(duration_words(g.played_ms)).color(palette::text_dim()));
            if let Some(a) = &g.top_artist {
                ui.add_space(8.0);
                ui.label(RichText::new(trf("mostly {a}", &[("a", &a.to_string())])).color(palette::text_faint()));
            }
        });
        common::hairline(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::duration_words;

    #[test]
    fn durations() {
        assert_eq!(duration_words(0), "0 min");
        assert_eq!(duration_words(30_000), "under a minute");
        assert_eq!(duration_words(42 * 60_000), "42 min");
        assert_eq!(duration_words(185 * 60_000), "3 h 05 min");
    }
}
