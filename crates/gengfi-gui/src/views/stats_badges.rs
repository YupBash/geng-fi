//! Badges and headline numbers of the Stats page, worked out from a report.

use crate::i18n::tr;
use crate::theme::{self, Icon, palette};
use egui::{CornerRadius, Frame, Margin, RichText, Stroke, Ui, vec2};
use gengfi_model::StatsReport;

const HOUR_MS: u64 = 3_600_000;

/// One badge: earned, or how far along it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Badge {
    pub icon: Icon,
    pub title: &'static str,
    pub how: &'static str,
    /// 0..=1; 1 means earned.
    pub progress: f32,
}

impl Badge {
    pub fn earned(&self) -> bool {
        self.progress >= 1.0
    }
}

fn ratio(value: f64, goal: f64) -> f32 {
    if goal <= 0.0 { 0.0 } else { (value / goal).clamp(0.0, 1.0) as f32 }
}

/// Share of the listening time spent in `hours` (local hours of the day).
fn share_in(r: &StatsReport, hours: impl Iterator<Item = usize>) -> f64 {
    let total: u64 = r.by_hour_ms.iter().sum();
    if total == 0 {
        return 0.0;
    }
    let part: u64 = hours.filter_map(|h| r.by_hour_ms.get(h)).sum();
    part as f64 / total as f64
}

/// Days since 1970-01-01 of a `YYYY-MM-DD` date.
fn day_number(date: &str) -> Option<i64> {
    let mut it = date.splitn(3, '-').map(str::parse::<i64>);
    let (y, m, d) = (it.next()?.ok()?, it.next()?.ok()?, it.next()?.ok()?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    // Howard Hinnant's days_from_civil.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// Longest run of consecutive days with music.
pub fn longest_streak(r: &StatsReport) -> u32 {
    let mut days: Vec<i64> = r.by_day.iter().filter(|d| d.played_ms > 0).filter_map(|d| day_number(&d.date)).collect();
    days.sort_unstable();
    days.dedup();
    let (mut best, mut run) = (0u32, 0u32);
    let mut prev: Option<i64> = None;
    for d in days {
        run = if prev == Some(d - 1) { run + 1 } else { 1 };
        best = best.max(run);
        prev = Some(d);
    }
    best
}

/// Every badge, earned ones first.
pub fn badges(r: &StatsReport) -> Vec<Badge> {
    let total = r.total_played_ms as f64;
    let night = share_in(r, (22..24).chain(0..4));
    let morning = share_in(r, 5..9);
    let gaming: u64 = r.by_game.iter().map(|g| g.played_ms).sum();
    let top_artist = r.top_artists.first().map_or(0.0, |a| if total > 0.0 { a.played_ms as f64 / total } else { 0.0 });
    let top_track_plays = r.top_tracks.iter().map(|t| t.plays).max().unwrap_or(0);
    let best_day = r.by_day.iter().map(|d| d.played_ms).max().unwrap_or(0);
    // Hour shares mean little on a handful of plays.
    let enough = r.plays >= 20;
    let mut all = vec![
        Badge {
            icon: Icon::Music,
            title: tr("Hundred club"),
            how: tr("100 plays"),
            progress: ratio(f64::from(r.plays), 100.0),
        },
        Badge {
            icon: Icon::Moon,
            title: tr("Night owl"),
            how: tr("A third of your music between 10 pm and 4 am"),
            progress: if enough { ratio(night, 1.0 / 3.0) } else { 0.0 },
        },
        Badge {
            icon: Icon::Up,
            title: tr("Early bird"),
            how: tr("A quarter of your music between 5 and 9 am"),
            progress: if enough { ratio(morning, 0.25) } else { 0.0 },
        },
        Badge {
            icon: Icon::Game,
            title: tr("Gamer"),
            how: tr("5 hours of music while gaming"),
            progress: ratio(gaming as f64, 5.0 * HOUR_MS as f64),
        },
        Badge {
            icon: Icon::Search,
            title: tr("Explorer"),
            how: tr("50 different artists"),
            progress: ratio(f64::from(r.distinct_artists), 50.0),
        },
        Badge {
            icon: Icon::HeartFilled,
            title: tr("Loyal fan"),
            how: tr("A quarter of your time on one artist"),
            progress: if enough { ratio(top_artist, 0.25) } else { 0.0 },
        },
        Badge {
            icon: Icon::RepeatOne,
            title: tr("On repeat"),
            how: tr("One song played 25 times"),
            progress: ratio(f64::from(top_track_plays), 25.0),
        },
        Badge {
            icon: Icon::Stats,
            title: tr("Marathon"),
            how: tr("4 hours of music in one day"),
            progress: ratio(best_day as f64, 4.0 * HOUR_MS as f64),
        },
        Badge {
            icon: Icon::Check,
            title: tr("Every day"),
            how: tr("Music 7 days in a row"),
            progress: ratio(f64::from(longest_streak(r)), 7.0),
        },
    ];
    // Earned first, then the closest ones.
    all.sort_by(|a, b| b.progress.total_cmp(&a.progress));
    all
}

/// The headline numbers: hours, plays, tracks, artists, best streak.
pub fn tiles(ui: &mut Ui, r: &StatsReport) {
    let hours = r.total_played_ms as f64 / HOUR_MS as f64;
    let hours = if hours < 10.0 { format!("{hours:.1}") } else { format!("{hours:.0}") };
    let streak = longest_streak(r);
    let items = [
        (hours, tr("hours of music")),
        (r.plays.to_string(), tr("plays")),
        (r.distinct_tracks.to_string(), tr("different songs")),
        (r.distinct_artists.to_string(), tr("artists")),
        (streak.to_string(), if streak == 1 { tr("day in a row") } else { tr("days in a row") }),
    ];
    grid(ui, &items, 150.0, |ui, (value, label)| {
        ui.vertical(|ui| {
            ui.label(RichText::new(value).font(theme::display(theme::size::PAGE_TITLE)).color(palette::text()));
            ui.label(RichText::new(*label).color(palette::text_dim()));
        });
    });
}

/// Lays `items` out in equal columns of at least `min_width`, each in a card.
fn grid<T>(ui: &mut Ui, items: &[T], min_width: f32, mut cell: impl FnMut(&mut Ui, &T)) {
    let gap = 12.0;
    // Margins (2 × 14) and the 1 px stroke on both sides.
    let chrome = 30.0;
    let available = ui.available_width();
    let cols = (((available + gap) / (min_width + gap)).floor() as usize).clamp(1, items.len().max(1));
    let width = (available - gap * (cols as f32 - 1.0)) / cols as f32;
    for row in items.chunks(cols) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for item in row {
                card_frame().show(ui, |ui| {
                    ui.set_width(width - chrome);
                    cell(ui, item);
                });
            }
        });
        ui.add_space(gap);
    }
}

/// The badge grid: earned ones in the accent, the others faded with their progress.
pub fn show(ui: &mut Ui, r: &StatsReport) {
    let all = badges(r);
    let earned = all.iter().filter(|b| b.earned()).count();
    crate::widgets::common::section_title(
        ui,
        &crate::i18n::trf("Badges ({n} of {total})", &[("n", &earned.to_string()), ("total", &all.len().to_string())]),
    );
    grid(ui, &all, 230.0, badge);
}

fn card_frame() -> Frame {
    Frame::new()
        .fill(palette::current().surface)
        .stroke(Stroke::new(1.0, palette::hairline()))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(14, 12))
}

fn badge(ui: &mut Ui, b: &Badge) {
    let p = palette::current();
    let earned = b.earned();
    ui.horizontal_top(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(36.0, 36.0), egui::Sense::hover());
        let fill = if earned { p.accent } else { p.hover };
        ui.painter().circle_filled(rect.center(), 18.0, fill);
        let color = if earned { p.on_accent } else { p.text_faint };
        crate::widgets::common::paint_icon(ui, rect.center(), b.icon, 15.0, color);
        ui.vertical(|ui| {
            let title_color = if earned { p.text } else { p.text_dim };
            ui.label(RichText::new(b.title).font(theme::strong(theme::size::BODY)).color(title_color));
            ui.add(
                egui::Label::new(RichText::new(b.how).font(theme::regular(theme::size::CAPTION)).color(p.text_faint))
                    .wrap(),
            );
            ui.add_space(4.0);
            let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 3.0), egui::Sense::hover());
            ui.painter().rect_filled(bar, 1.5, p.hairline);
            let fill = egui::Rect::from_min_size(bar.min, vec2(bar.width() * b.progress, bar.height()));
            ui.painter().rect_filled(fill, 1.5, if earned { p.success } else { p.accent });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_model::stats::{DayStats, GameStats, TopArtist, TopTrack};

    fn day(date: &str, hours: u64) -> DayStats {
        DayStats { date: date.into(), played_ms: hours * HOUR_MS, ..Default::default() }
    }

    #[test]
    fn day_numbers_and_streaks() {
        assert_eq!(day_number("1970-01-01"), Some(0));
        assert_eq!(day_number("2024-03-01").unwrap() - day_number("2024-02-28").unwrap(), 2, "leap year");
        assert_eq!(day_number("2026-13-01"), None);
        let r = StatsReport {
            by_day: vec![day("2026-12-30", 1), day("2026-12-31", 1), day("2027-01-01", 1), day("2027-01-05", 1)],
            ..Default::default()
        };
        assert_eq!(longest_streak(&r), 3, "runs across the new year");
        assert_eq!(longest_streak(&StatsReport::default()), 0);
    }

    #[test]
    fn badges_follow_the_report() {
        let mut by_hour_ms = vec![0; 24];
        by_hour_ms[23] = 6 * HOUR_MS;
        by_hour_ms[15] = 4 * HOUR_MS;
        let r = StatsReport {
            total_played_ms: 10 * HOUR_MS,
            plays: 120,
            distinct_artists: 12,
            by_hour_ms,
            by_day: vec![day("2026-12-01", 5)],
            by_game: vec![GameStats { game: "CS2".into(), played_ms: 2 * HOUR_MS, ..Default::default() }],
            top_artists: vec![TopArtist { name: "A".into(), played_ms: 3 * HOUR_MS, ..Default::default() }],
            top_tracks: vec![TopTrack { plays: 5, ..Default::default() }],
            ..Default::default()
        };
        let all = badges(&r);
        let get = |t: &str| all.iter().find(|b| b.title == t).unwrap().clone();
        assert!(get("Hundred club").earned());
        assert!(get("Night owl").earned(), "60 % at night");
        assert!(!get("Early bird").earned());
        assert!(get("Marathon").earned());
        assert!(get("Loyal fan").earned(), "30 % on one artist");
        assert!((get("Gamer").progress - 0.4).abs() < 1e-6);
        assert!((get("On repeat").progress - 0.2).abs() < 1e-6);
        assert!(all[0].earned() && !all.last().unwrap().earned(), "earned first");
        // Hour-based badges need enough plays.
        let few = StatsReport { plays: 3, ..r };
        assert!(!badges(&few).iter().find(|b| b.title == "Night owl").unwrap().earned());
    }
}
