//! Connecting / offline screen shown until the daemon answers.

use crate::theme::{self, Icon, palette};
use crate::widgets::buttons;
use egui::{Align2, RichText, Sense, Ui, vec2};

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
        let (rect, _) = ui.allocate_exact_size(vec2(72.0, 72.0), Sense::hover());
        ui.painter().circle_filled(rect.center(), 36.0, palette::ACCENT);
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, Icon::Music.glyph(), theme::icon_font(32.0), palette::ON_ACCENT);
        ui.add_space(18.0);
        ui.label(RichText::new("Legato").font(theme::strong(34.0)));
        ui.add_space(10.0);
        match phase {
            Phase::Connecting => {
                ui.add(egui::Spinner::new().size(22.0).color(palette::ACCENT));
                ui.add_space(8.0);
                ui.label(RichText::new("Starting the player service…").color(palette::TEXT_DIM));
            }
            Phase::Offline(reason) => {
                ui.label(RichText::new("Can't reach the player service").font(theme::strong(17.0)));
                ui.add_space(4.0);
                ui.set_max_width(520.0);
                ui.add(egui::Label::new(RichText::new(reason).color(palette::TEXT_DIM)).wrap());
                ui.add_space(4.0);
                ui.label(
                    RichText::new("legatod.exe must be installed next to legato.exe (or on PATH).")
                        .font(theme::regular(12.5))
                        .color(palette::TEXT_FAINT),
                );
                ui.add_space(16.0);
                retry = buttons::pill_button(ui, Some(Icon::Refresh), "Retry", true).clicked();
            }
        }
    });
    retry
}
