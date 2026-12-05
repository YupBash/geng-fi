//! Connecting / offline screen shown until the daemon answers.

use crate::i18n::tr;
use crate::theme::{self, Icon, palette};
use crate::widgets::{buttons, logo};
use egui::{RichText, Sense, Ui, vec2};

/// Connection phase shown by [`show`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    Connecting,
    Offline(String),
}

/// Draws the screen; returns `true` when the user asked to retry.
pub fn show(ui: &mut Ui, phase: &Phase) -> bool {
    let mut retry = false;
    let height = ui.available_height();
    ui.vertical_centered(|ui| {
        ui.add_space((height * 0.28).max(24.0));
        let (rect, _) = ui.allocate_exact_size(vec2(64.0, 64.0), Sense::hover());
        logo::paint(ui, rect);
        ui.add_space(14.0);
        ui.label(RichText::new(gengfi_model::DISPLAY_NAME).font(theme::display(34.0)));
        ui.label(
            RichText::new(tr(gengfi_model::TAGLINE))
                .font(theme::regular(theme::size::SECONDARY))
                .color(palette::text_dim()),
        );
        ui.add_space(14.0);
        match phase {
            Phase::Connecting => {
                ui.add(egui::Spinner::new().size(22.0).color(palette::text_dim()));
                ui.add_space(8.0);
                ui.label(RichText::new(tr("Starting the player service…")).color(palette::text_dim()));
            }
            Phase::Offline(reason) => {
                ui.label(RichText::new(tr("Can't reach the player service")).font(theme::display(theme::size::SECTION)));
                ui.add_space(4.0);
                ui.set_max_width(520.0);
                ui.add(egui::Label::new(RichText::new(reason).color(palette::text_dim())).wrap());
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        tr("The background service starts from this same geng-fi.exe. If an antivirus blocked it, allow geng-fi.exe, then click Retry."),
                    )
                    .font(theme::regular(theme::size::CAPTION))
                    .color(palette::text_faint()),
                );
                ui.add_space(16.0);
                retry = buttons::pill_button(ui, Some(Icon::Refresh), tr("Retry"), true).clicked();
            }
        }
    });
    retry
}
