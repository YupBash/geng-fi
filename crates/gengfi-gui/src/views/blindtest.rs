//! Blindtest: excerpts of a playlist's songs play with the title hidden; pick
//! the right one of four before the time runs out. Faster answers score more.

use crate::format;
use crate::i18n::{tr, trf};
use crate::net::Msg;
use crate::theme::{self, palette};
use crate::views::{Cx, Intent};
use crate::widgets::{art, buttons};
use egui::{Color32, Id, Modal, RichText, vec2};
use gengfi_model::{Command, PlaylistId, Track};
use std::time::{Duration, Instant};

/// Rounds of a game (fewer when the playlist is short).
pub const ROUNDS: usize = 10;
/// Choices per round.
const CHOICES: usize = 4;
/// Time to answer.
const ROUND_TIME: Duration = Duration::from_secs(20);
/// Points for a right answer, plus up to as much again for speed.
const BASE_POINTS: u32 = 100;

/// One round: the song playing and the choices shown (indexes in `tracks`).
#[derive(Clone, Debug, PartialEq)]
struct Round {
    answer: usize,
    choices: Vec<usize>,
}

#[derive(Debug)]
enum Stage {
    Loading,
    Failed(String),
    /// Asking; `started` is when the excerpt was asked to play.
    Asking {
        started: Instant,
    },
    /// Answered (`None` = time ran out).
    Revealed {
        picked: Option<usize>,
        points: u32,
    },
    Finished,
}

#[derive(Debug)]
pub struct Blindtest {
    title: String,
    tracks: Vec<Track>,
    rounds: Vec<Round>,
    round: usize,
    score: u32,
    right: usize,
    stage: Stage,
    seed: u64,
}

impl Blindtest {
    /// Starts loading the songs of `playlist`.
    pub fn new(cx: &mut Cx<'_>, playlist: PlaylistId, title: String) -> Self {
        cx.net.fetch(move |c| Msg::BlindtestTracks(c.playlist(&playlist, None).map(|p| p.tracks)));
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0x9E37_79B9, |d| d.as_nanos() as u64);
        Self {
            title,
            tracks: Vec::new(),
            rounds: Vec::new(),
            round: 0,
            score: 0,
            right: 0,
            stage: Stage::Loading,
            seed,
        }
    }

    /// The playlist's songs arrived.
    pub fn apply(&mut self, cx: &mut Cx<'_>, result: gengfi_model::Result<Vec<Track>>) {
        match result {
            Ok(tracks) => {
                self.tracks = tracks.into_iter().filter(|t| t.duration_ms.is_some_and(|d| d > 30_000)).collect();
                self.rounds = make_rounds(self.tracks.len(), &mut self.seed);
                if self.rounds.is_empty() {
                    self.stage = Stage::Failed(tr("This playlist needs at least 4 songs for a blindtest.").to_owned());
                } else {
                    self.start_round(cx);
                }
            }
            Err(e) => self.stage = Stage::Failed(e.message),
        }
    }

    fn start_round(&mut self, cx: &mut Cx<'_>) {
        let track = self.tracks[self.rounds[self.round].answer].clone();
        // Start a third of the way in: past the intro, before the end.
        let at = track.duration_ms.unwrap_or(0) / 3;
        // Commands go out in order: the seek lands on the new song.
        cx.emit(Intent::Command(Command::PlayTracks {
            tracks: vec![track],
            start_index: 0,
            origin_title: Some(tr("Blindtest").to_owned()),
        }));
        cx.emit(Intent::Command(Command::Seek { position_ms: at }));
        self.stage = Stage::Asking { started: Instant::now() };
    }

    fn answer(&mut self, picked: Option<usize>, elapsed: Duration) {
        let round = &self.rounds[self.round];
        let points = if picked == Some(round.answer) { points_for(elapsed) } else { 0 };
        if points > 0 {
            self.right += 1;
        }
        self.score += points;
        self.stage = Stage::Revealed { picked, points };
    }

    /// Draws the game over the whole window; returns `false` once closed.
    pub fn show(&mut self, ctx: &egui::Context, cx: &mut Cx<'_>) -> bool {
        if let Stage::Asking { started } = self.stage {
            if started.elapsed() >= ROUND_TIME {
                self.answer(None, ROUND_TIME);
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        let mut open = true;
        // An opaque backdrop: the player bar would give the answer away.
        let modal = Modal::new(Id::unique("blindtest")).backdrop_color(palette::bg()).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Blindtest")).font(theme::display(theme::size::SECTION + 2.0)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if buttons::icon_button(ui, crate::theme::Icon::Close, 14.0, tr("Quit")).clicked() {
                        open = false;
                    }
                    if !self.rounds.is_empty() {
                        ui.label(
                            RichText::new(trf("{score} pts", &[("score", &self.score.to_string())]))
                                .color(palette::accent()),
                        );
                    }
                });
            });
            ui.label(RichText::new(&self.title).color(palette::text_faint()));
            ui.add_space(12.0);
            open &= self.body(ui, cx);
        });
        let open = open && !modal.should_close();
        if !open && !matches!(self.stage, Stage::Loading | Stage::Failed(_)) {
            cx.emit(Intent::Command(Command::Pause));
        }
        open
    }

    fn body(&mut self, ui: &mut egui::Ui, cx: &mut Cx<'_>) -> bool {
        match &self.stage {
            Stage::Loading => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(tr("Loading…"));
                });
            }
            Stage::Failed(e) => {
                ui.add(egui::Label::new(RichText::new(e).color(palette::text_dim())).wrap());
            }
            Stage::Asking { started } => {
                let elapsed = started.elapsed();
                self.round_header(ui);
                let left = 1.0 - (elapsed.as_secs_f32() / ROUND_TIME.as_secs_f32()).clamp(0.0, 1.0);
                ui.add(egui::ProgressBar::new(left).desired_height(4.0).fill(palette::accent()));
                ui.add_space(10.0);
                if let Some(picked) = self.choice_buttons(ui, None) {
                    self.answer(Some(picked), elapsed);
                }
            }
            Stage::Revealed { picked, points } => {
                let (picked, points) = (*picked, *points);
                self.round_header(ui);
                ui.add_space(6.0);
                let answer = &self.tracks[self.rounds[self.round].answer];
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(56.0, 56.0), egui::Sense::hover());
                    art::paint(ui, cx.art, rect, &answer.thumbnails, theme::radius_art(), &answer.title);
                    ui.vertical(|ui| {
                        let verdict = match (picked, points) {
                            (_, p) if p > 0 => {
                                (trf("Right! +{points}", &[("points", &p.to_string())]), palette::accent())
                            }
                            (None, _) => (tr("Time's up!").to_owned(), palette::danger()),
                            _ => (tr("Wrong!").to_owned(), palette::danger()),
                        };
                        ui.label(
                            RichText::new(verdict.0).font(theme::display(theme::size::BODY + 1.0)).color(verdict.1),
                        );
                        ui.label(RichText::new(format!("{} — {}", answer.title, format::artists(&answer.artists))));
                    });
                });
                ui.add_space(10.0);
                let _ = self.choice_buttons(ui, picked);
                ui.add_space(10.0);
                let last = self.round + 1 >= self.rounds.len();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = if last { tr("See the score") } else { tr("Next song") };
                    if buttons::pill_button(ui, None, label, true).clicked() {
                        if last {
                            self.stage = Stage::Finished;
                            cx.emit(Intent::Command(Command::Pause));
                        } else {
                            self.round += 1;
                            self.start_round(cx);
                        }
                    }
                });
            }
            Stage::Finished => {
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(trf("{score} points", &[("score", &self.score.to_string())]))
                            .font(theme::display(theme::size::PAGE_TITLE))
                            .color(palette::accent()),
                    );
                    ui.label(trf(
                        "{right} right answers out of {rounds}",
                        &[("right", &self.right.to_string()), ("rounds", &self.rounds.len().to_string())],
                    ));
                    ui.add_space(4.0);
                    ui.label(RichText::new(verdict(self.right, self.rounds.len())).color(palette::text_dim()));
                    ui.add_space(14.0);
                });
                let mut again = false;
                let mut close = false;
                ui.horizontal(|ui| {
                    close = buttons::pill_button(ui, None, tr("Close"), false).clicked();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        again = buttons::pill_button(ui, None, tr("Play again"), true).clicked();
                    });
                });
                if close {
                    return false;
                }
                if again {
                    self.rounds = make_rounds(self.tracks.len(), &mut self.seed);
                    (self.round, self.score, self.right) = (0, 0, 0);
                    self.start_round(cx);
                }
            }
        }
        true
    }

    fn round_header(&self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new(trf(
                "Song {n} of {total}",
                &[("n", &(self.round + 1).to_string()), ("total", &self.rounds.len().to_string())],
            ))
            .color(palette::text_dim()),
        );
    }

    /// The four choices; colored once `revealed`. Returns the one clicked.
    fn choice_buttons(&self, ui: &mut egui::Ui, revealed: Option<usize>) -> Option<usize> {
        let round = &self.rounds[self.round];
        let showing = matches!(self.stage, Stage::Revealed { .. });
        let mut clicked = None;
        for &i in &round.choices {
            let t = &self.tracks[i];
            let text =
                format!("{}\n{}", format::ellipsize(&t.title, 48), format::ellipsize(&format::artists(&t.artists), 48));
            let fill = match (showing, i == round.answer, revealed == Some(i)) {
                (true, true, _) => palette::accent().gamma_multiply(0.35),
                (true, false, true) => palette::danger().gamma_multiply(0.35),
                _ => palette::current().surface,
            };
            let button = egui::Button::new(RichText::new(text).color(palette::text()))
                .fill(Color32::from(fill))
                .corner_radius(theme::radius_art())
                .min_size(vec2(ui.available_width(), 46.0));
            if ui.add_enabled(!showing, button).clicked() {
                clicked = Some(i);
            }
            ui.add_space(4.0);
        }
        clicked
    }
}

/// Points for a right answer given after `elapsed`.
fn points_for(elapsed: Duration) -> u32 {
    let left = 1.0 - (elapsed.as_secs_f32() / ROUND_TIME.as_secs_f32()).clamp(0.0, 1.0);
    BASE_POINTS + (BASE_POINTS as f32 * left).round() as u32
}

fn verdict(right: usize, rounds: usize) -> &'static str {
    match right * 10 / rounds.max(1) {
        10 => tr("Perfect score!"),
        7..=9 => tr("You know this playlist by heart."),
        4..=6 => tr("Not bad at all."),
        _ => tr("Time to listen to it more often!"),
    }
}

/// xorshift64*: enough randomness for a party game, no extra dependency.
fn next(seed: &mut u64) -> u64 {
    let mut x = (*seed).max(1);
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    *seed = x;
    x.wrapping_mul(0x2545_F491_4F6C_DD1D)
}

fn shuffle<T>(items: &mut [T], seed: &mut u64) {
    for i in (1..items.len()).rev() {
        items.swap(i, (next(seed) % (i as u64 + 1)) as usize);
    }
}

/// Up to [`ROUNDS`] rounds over `n` songs, each answer used once; empty
/// below [`CHOICES`] songs.
fn make_rounds(n: usize, seed: &mut u64) -> Vec<Round> {
    if n < CHOICES {
        return Vec::new();
    }
    let mut order: Vec<usize> = (0..n).collect();
    shuffle(&mut order, seed);
    order
        .into_iter()
        .take(ROUNDS)
        .map(|answer| {
            let mut others: Vec<usize> = (0..n).filter(|&i| i != answer).collect();
            shuffle(&mut others, seed);
            let mut choices: Vec<usize> = others.into_iter().take(CHOICES - 1).collect();
            choices.push(answer);
            shuffle(&mut choices, seed);
            Round { answer, choices }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_have_four_distinct_choices_including_the_answer() {
        let mut seed = 42;
        let rounds = make_rounds(25, &mut seed);
        assert_eq!(rounds.len(), ROUNDS);
        let mut answers: Vec<usize> = rounds.iter().map(|r| r.answer).collect();
        answers.sort_unstable();
        answers.dedup();
        assert_eq!(answers.len(), ROUNDS, "each song is asked once");
        for r in &rounds {
            let mut c = r.choices.clone();
            c.sort_unstable();
            c.dedup();
            assert_eq!(c.len(), CHOICES);
            assert!(r.choices.contains(&r.answer));
        }
        assert_eq!(make_rounds(6, &mut seed).len(), 6, "short playlist: one round per song");
        assert!(make_rounds(3, &mut seed).is_empty());
    }

    #[test]
    fn faster_answers_score_more() {
        assert_eq!(points_for(Duration::ZERO), 200);
        assert_eq!(points_for(ROUND_TIME), 100);
        assert!(points_for(Duration::from_secs(3)) > points_for(Duration::from_secs(12)));
        assert_eq!(verdict(10, 10), "Perfect score!");
        assert_eq!(verdict(0, 10), "Time to listen to it more often!");
    }
}
