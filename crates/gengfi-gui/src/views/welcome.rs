//! First-start screen: what Geng-fi does, the language and theme, and the
//! way to sign in. Shown once, until "Start listening" or "Sign in".

use crate::i18n::tr;
use crate::nav::Route;
use crate::theme::{self, Icon, ThemeKind, palette};
use crate::views::{Cx, Intent, settings};
use crate::widgets::{buttons, logo};
use egui::{RichText, Sense, Ui, vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WelcomeAction {
    None,
    /// Close the welcome screen.
    Start,
    /// Close it and open the sign-in part of Settings.
    SignIn,
}

const POINTS: [(Icon, &str); 4] = [
    (Icon::Music, crate::n_!("All of YouTube Music, without ads, even without Premium")),
    (Icon::Album, crate::n_!("Synced lyrics, an equalizer, radio and offline playlists")),
    (Icon::Stats, crate::n_!("Your listening stats stay on this PC")),
    (Icon::Extensions, crate::n_!("A game mode: lower music, an overlay, pause on death")),
];

pub fn show(ui: &mut Ui, cx: &mut Cx<'_>) {
    let mut action = WelcomeAction::None;
    let height = ui.available_height();
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space((height * 0.10).max(20.0));
            let (rect, _) = ui.allocate_exact_size(vec2(72.0, 72.0), Sense::hover());
            logo::paint(ui, rect);
            ui.add_space(12.0);
            ui.label(RichText::new(tr("Welcome to Geng-fi")).font(theme::display(32.0)).color(palette::text()));
            ui.label(
                RichText::new(tr("A light YouTube Music player for Windows."))
                    .font(theme::regular(theme::size::SECONDARY))
                    .color(palette::text_dim()),
            );
            ui.add_space(22.0);

            let width = 440.0_f32.min(ui.available_width() - 32.0);
            ui.allocate_ui(vec2(width, 0.0), |ui| {
                ui.set_width(width);
                for (icon, text) in POINTS {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(icon.glyph()).font(theme::icon_font(18.0)).color(palette::accent()));
                        ui.add_space(6.0);
                        ui.add(egui::Label::new(RichText::new(tr(text)).color(palette::text())).wrap());
                    });
                    ui.add_space(6.0);
                }
                ui.add_space(14.0);
                egui::Grid::new("welcome-settings").num_columns(2).spacing(vec2(18.0, 12.0)).show(ui, |ui| {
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
            ui.add_space(26.0);
            if buttons::big_button(ui, Some(Icon::Play), tr("Start listening")).clicked() {
                action = WelcomeAction::Start;
            }
            ui.add_space(10.0);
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
                    .color(palette::text_faint()),
            );
            ui.add_space(20.0);
        });
    });
    if action != WelcomeAction::None {
        cx.emit(Intent::WelcomeDone);
    }
    if action == WelcomeAction::SignIn {
        cx.navigate(Route::Settings);
    }
}
