//! Extensions: status of every extension registered in the daemon.

use crate::net::{Msg, Net};
use crate::state::Loadable;
use crate::theme::{self, Icon, palette};
use crate::views::{Cx, Intent};
use crate::widgets::{buttons, common};
use egui::{CornerRadius, RichText, Ui};
use legato_model::diagnostics::{ExtensionState, ExtensionStatus};

/// Extensions page state.
#[derive(Debug, Default)]
pub struct ExtensionsPage {
    pub list: Loadable<Vec<ExtensionStatus>>,
}

/// Label and color of an extension state.
pub fn state_badge(state: ExtensionState) -> (&'static str, egui::Color32) {
    match state {
        ExtensionState::Running => ("Running", palette::success()),
        ExtensionState::Registered => ("Registered", palette::text_dim()),
        ExtensionState::Stopped => ("Stopped", palette::text_faint()),
        ExtensionState::Failed => ("Failed", palette::danger()),
        ExtensionState::Disabled => ("Disabled", palette::text_faint()),
    }
}

impl ExtensionsPage {
    pub fn reload(&mut self, net: &Net) {
        if self.list.ready().is_none() {
            self.list = Loadable::Loading;
        }
        net.fetch(|c| Msg::Extensions(c.extensions()));
    }

    pub fn apply(&mut self, result: legato_model::Result<Vec<ExtensionStatus>>) {
        self.list = Loadable::from_result(result);
    }

    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        common::page_title(ui, "Extensions", Some("Add-ons running inside the daemon"));
        match &self.list {
            Loadable::Idle | Loadable::Loading => common::loading(ui, "Loading extensions…"),
            Loadable::Failed(e) => {
                if common::error_state(ui, e) {
                    cx.emit(Intent::Reload);
                }
            }
            Loadable::Ready(list) if list.is_empty() => {
                common::empty_state(ui, Icon::Extensions, "No extensions", "Extensions and scripts are configured in the daemon config file.");
            }
            Loadable::Ready(list) => {
                for ext in list {
                    common::card_frame().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&ext.name).font(theme::display(16.0)));
                            ui.label(RichText::new(format!("v{}", ext.version)).color(palette::text_faint()));
                            let (label, color) = state_badge(ext.state);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                egui::Frame::new()
                                    .fill(color.gamma_multiply(0.18))
                                    .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
                                    .inner_margin(egui::Margin::symmetric(10, 3))
                                    .show(ui, |ui| {
                                        ui.label(RichText::new(label).font(theme::strong(12.0)).color(color));
                                    });
                            });
                        });
                        ui.label(RichText::new(&ext.id).font(theme::regular(12.0)).color(palette::text_faint()));
                        if !ext.description.is_empty() {
                            ui.add(egui::Label::new(RichText::new(&ext.description).color(palette::text_dim())).wrap());
                        }
                        if ext.events_dropped > 0 {
                            ui.label(RichText::new(format!("{} events dropped (slow consumer)", ext.events_dropped)).color(palette::text_dim()));
                        }
                        if let Some(err) = &ext.last_error {
                            ui.add(egui::Label::new(RichText::new(err).color(palette::danger())).wrap());
                        }
                    });
                    ui.add_space(10.0);
                }
                ui.add_space(4.0);
                if buttons::pill_button(ui, Some(Icon::Refresh), "Refresh", false).clicked() {
                    cx.emit(Intent::Reload);
                }
            }
        }
    }
}
