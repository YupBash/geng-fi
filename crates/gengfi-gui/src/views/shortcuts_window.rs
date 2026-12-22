//! The "Keyboard shortcuts" window (opened with ? or F1, closed with Esc),
//! drawn from [`shortcuts::SHORTCUTS`], the table the key handling uses.

use crate::i18n::tr;
use crate::shortcuts::{self, Shortcut};
use crate::theme::{self, Icon, palette};
use crate::widgets::{buttons, common};
use egui::{Align, CornerRadius, Frame, Layout, Margin, RichText, Stroke, Ui, vec2};

/// Draws the window; returns `false` once the user closed it.
pub fn show(ctx: &egui::Context) -> bool {
    let mut close = false;
    let max_height = ctx.content_rect().height() - 208.0;
    let modal = common::dialog(ctx, "shortcuts-window").show(ctx, |ui| {
        ui.set_width(600.0);
        ui.horizontal(|ui| {
            ui.label(theme::title(tr("Keyboard shortcuts"), theme::size::SECTION + 2.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if buttons::icon_button(ui, Icon::Close, 12.0, tr("Close (Esc)")).clicked() {
                    close = true;
                }
            });
        });
        ui.add_space(10.0);
        egui::ScrollArea::vertical().max_height(max_height.max(160.0)).show(ui, grid);
        ui.add_space(10.0);
        ui.add(
            egui::Label::new(
                RichText::new(tr("Space, M, ?, Enter and the arrow keys work when no text field has focus."))
                    .font(theme::regular(theme::size::CAPTION))
                    .color(palette::text_faint()),
            )
            .wrap(),
        );
    });
    !(close || modal.should_close())
}

/// Every shortcut, one line each: the keys, then what they do.
pub fn grid(ui: &mut Ui) {
    egui::Grid::new("shortcuts-grid").num_columns(2).spacing(vec2(24.0, 8.0)).show(ui, |ui| {
        for shortcut in shortcuts::SHORTCUTS {
            ui.horizontal(|ui| keys(ui, shortcut));
            ui.add(egui::Label::new(RichText::new(tr(shortcut.what)).color(palette::text_dim())).wrap());
            ui.end_row();
        }
    });
}

/// The keys of one line as keycaps, separated by "or" or "/".
fn keys(ui: &mut Ui, shortcut: &Shortcut) {
    ui.spacing_mut().item_spacing.x = 6.0;
    for (i, binding) in shortcut.bindings.iter().enumerate() {
        if i > 0 {
            let sep = if shortcut.alternatives { tr("or") } else { "/" };
            ui.label(RichText::new(sep).font(theme::regular(theme::size::CAPTION)).color(palette::text_faint()));
        }
        keycap(ui, &binding.label());
    }
}

/// A key combination drawn as a small hairline keycap.
fn keycap(ui: &mut Ui, text: &str) {
    Frame::new()
        .stroke(Stroke::new(1.0, palette::hairline_strong()))
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin::symmetric(7, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).font(theme::regular(theme::size::SECONDARY)).color(palette::text()));
        });
}
