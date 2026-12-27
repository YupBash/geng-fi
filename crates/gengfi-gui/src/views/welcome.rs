//! First-start screen, shown once. Step 1: what Geng-fi does, the language,
//! the theme and the way to sign in. Step 2 (optional): the game companion's
//! two main switches and a shortcut to the Spotify import. "Skip" closes it
//! from either step.

use crate::i18n::tr;
use crate::theme::{self, Icon, ThemeKind, palette, space};
use crate::views::extensions::ExtensionsPage;
use crate::views::{Cx, Intent, settings};
use crate::widgets::form::Form;
use crate::widgets::{buttons, logo};
use egui::{Align, Layout, RichText, Sense, Ui, UiBuilder, vec2};

/// Steps of the first-start screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Step {
    #[default]
    Intro,
    Games,
}

/// First-start screen state.
#[derive(Debug, Default)]
pub struct WelcomePage {
    step: Step,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WelcomeAction {
    None,
    Next,
    Back,
    /// Close the welcome screen.
    Start,
    /// Close it and open the sign-in part of Settings.
    SignIn,
    /// Close it and open the playlist import.
    Import,
}

impl WelcomePage {
    /// Applies a button: returns the intents to emit (all but Next / Back
    /// close the screen).
    fn apply(&mut self, action: WelcomeAction) -> Vec<Intent> {
        match action {
            WelcomeAction::None => Vec::new(),
            WelcomeAction::Next => {
                self.step = Step::Games;
                Vec::new()
            }
            WelcomeAction::Back => {
                self.step = Step::Intro;
                Vec::new()
            }
            WelcomeAction::Start => vec![Intent::WelcomeDone],
            WelcomeAction::SignIn => vec![Intent::WelcomeDone, Intent::OpenSettings(settings::Section::Account)],
            WelcomeAction::Import => vec![Intent::WelcomeDone, Intent::OpenImport],
        }
    }
}

const POINTS: [(Icon, &str); 4] = [
    (Icon::Music, crate::n_!("All of YouTube Music, without ads, even without Premium")),
    (Icon::Album, crate::n_!("Synced lyrics, an equalizer, radio and offline playlists")),
    (Icon::Stats, crate::n_!("Your listening stats stay on this PC")),
    (Icon::Extensions, crate::n_!("A game mode: lower music, an overlay, pause on death")),
];

/// Width of the column in the middle of the window; its texts start at its left.
const COLUMN: f32 = 440.0;

pub fn show(ui: &mut Ui, cx: &mut Cx<'_>, page: &mut WelcomePage, extensions: &mut ExtensionsPage) {
    let mut action = WelcomeAction::None;
    let height = ui.available_height();
    let screen = ui.max_rect();
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        let width = COLUMN.min(ui.available_width() - space::XXL);
        let area = ui.available_rect_before_wrap();
        let left = area.center().x - width / 2.0;
        let column = egui::Rect::from_x_y_ranges(left..=left + width, area.y_range());
        ui.scope_builder(UiBuilder::new().max_rect(column), |ui| {
            ui.add_space((height * 0.10).max(space::XL));
            action = match page.step {
                Step::Intro => intro(ui, cx, width),
                Step::Games => games(ui, cx, extensions, width),
            };
            ui.add_space(space::XL);
            step_dots(ui, page.step);
            ui.add_space(space::XL);
        });
    });
    // "Skip" stays in the top-right corner, whatever the step and the scroll.
    let corner = egui::Rect::from_min_size(screen.right_top() + vec2(-160.0, 16.0), vec2(136.0, 24.0));
    ui.scope_builder(UiBuilder::new().max_rect(corner).layout(Layout::right_to_left(Align::Center)), |ui| {
        let skip = buttons::text_link(ui, tr("Skip"), theme::regular(theme::size::SECONDARY), palette::text_dim());
        if skip.clicked() {
            action = WelcomeAction::Start;
        }
    });
    for intent in page.apply(action) {
        cx.emit(intent);
    }
}

fn intro(ui: &mut Ui, cx: &mut Cx<'_>, width: f32) -> WelcomeAction {
    let mut action = WelcomeAction::None;
    let (rect, _) = ui.allocate_exact_size(vec2(72.0, 72.0), Sense::hover());
    logo::paint(ui, rect);
    ui.add_space(12.0);
    ui.label(
        RichText::new(tr("Welcome to Geng-fi")).font(theme::display(theme::size::PAGE_TITLE)).color(palette::text()),
    );
    ui.label(
        RichText::new(if cfg!(windows) {
            tr("A light YouTube Music player for Windows.")
        } else {
            tr("A light YouTube Music player.")
        })
        .font(theme::regular(theme::size::SECONDARY))
        .color(palette::text_dim()),
    );
    ui.add_space(space::XL);
    ui.allocate_ui(vec2(width, 0.0), |ui| {
        ui.set_width(width);
        for (icon, text) in POINTS {
            ui.horizontal(|ui| {
                ui.label(RichText::new(icon.glyph()).font(theme::icon_font(16.0)).color(palette::accent()));
                ui.add_space(space::S);
                ui.add(egui::Label::new(RichText::new(tr(text)).color(palette::text())).wrap());
            });
            ui.add_space(space::S);
        }
        ui.add_space(space::L);
        egui::Grid::new("welcome-settings").num_columns(2).spacing(vec2(space::L, space::M)).show(ui, |ui| {
            ui.label(RichText::new(tr("Language")).color(palette::text_dim()));
            settings::language_picker(ui, cx);
            ui.end_row();
            ui.label(RichText::new(tr("Theme")).color(palette::text_dim()));
            ui.horizontal(|ui| {
                let current = cx.prefs.theme;
                for kind in ThemeKind::ALL {
                    if buttons::chip(ui, kind.label(), current == kind).clicked() && current != kind {
                        cx.emit(Intent::SetTheme(kind));
                    }
                }
            });
            ui.end_row();
        });
    });
    ui.add_space(space::XXL);
    if buttons::big_button(ui, None, tr("Next")).clicked() {
        action = WelcomeAction::Next;
    }
    ui.add_space(space::M);
    let link = buttons::text_link(
        ui,
        tr("Sign in to see your playlists and likes"),
        theme::regular(theme::size::SECONDARY),
        palette::text_dim(),
    );
    if link.clicked() {
        action = WelcomeAction::SignIn;
    }
    ui.add_space(8.0);
    ui.label(
        RichText::new(tr("Everything here can be changed later in Settings."))
            .font(theme::regular(theme::size::CAPTION))
            .color(palette::text_dim()),
    );
    action
}

fn games(ui: &mut Ui, cx: &mut Cx<'_>, extensions: &mut ExtensionsPage, width: f32) -> WelcomeAction {
    let mut action = WelcomeAction::None;
    ui.label(RichText::new(Icon::Extensions.glyph()).font(theme::icon_font(40.0)).color(palette::accent()));
    ui.add_space(12.0);
    ui.label(
        RichText::new(tr("Do you play games on this PC?"))
            .font(theme::display(theme::size::PAGE_TITLE))
            .color(palette::text()),
    );
    ui.add_space(4.0);
    ui.allocate_ui(vec2(width, 0.0), |ui| {
        ui.set_width(width);
        ui.scope(|ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(tr(
                        "The Game companion turns the music down when a game starts. It never touches the game.",
                    ))
                    .font(theme::regular(theme::size::SECONDARY))
                    .color(palette::text_dim()),
                )
                .wrap(),
            );
        });
        ui.add_space(space::XL);
        extensions.game_options(ui, cx, &mut Form::new(""));
    });
    ui.add_space(space::XXL);
    if buttons::big_button(ui, Some(Icon::Play), tr("Start listening")).clicked() {
        action = WelcomeAction::Start;
    }
    ui.add_space(space::M);
    let import = buttons::text_link(
        ui,
        tr("Import a playlist (Spotify, Deezer, Apple Music…)"),
        theme::regular(theme::size::SECONDARY),
        palette::text_dim(),
    );
    if import.clicked() {
        action = WelcomeAction::Import;
    }
    ui.add_space(8.0);
    let back = buttons::text_link(ui, tr("Back"), theme::regular(theme::size::CAPTION), palette::text_dim());
    if back.clicked() {
        action = WelcomeAction::Back;
    }
    action
}

/// Two small dots telling which step is shown.
fn step_dots(ui: &mut Ui, step: Step) {
    let (rect, _) = ui.allocate_exact_size(vec2(26.0, 8.0), Sense::hover());
    for (i, s) in [Step::Intro, Step::Games].into_iter().enumerate() {
        let center = rect.left_center() + vec2(4.0 + i as f32 * 18.0, 0.0);
        let color = if s == step { palette::accent() } else { palette::hairline_strong() };
        ui.painter().circle_filled(center, 3.5, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(intents: &[Intent]) -> Vec<String> {
        intents.iter().map(|i| format!("{i:?}")).collect()
    }

    #[test]
    fn steps_and_exits() {
        let mut page = WelcomePage::default();
        assert!(page.apply(WelcomeAction::None).is_empty());
        assert!(page.apply(WelcomeAction::Next).is_empty());
        assert_eq!(page.step, Step::Games);
        assert!(page.apply(WelcomeAction::Back).is_empty());
        assert_eq!(page.step, Step::Intro);
        assert_eq!(names(&page.apply(WelcomeAction::Start)), ["WelcomeDone"]);
        assert_eq!(names(&page.apply(WelcomeAction::SignIn)), ["WelcomeDone", "OpenSettings(Account)"]);
        assert_eq!(names(&page.apply(WelcomeAction::Import)), ["WelcomeDone", "OpenImport"]);
    }
}
