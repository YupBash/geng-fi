//! Settings card for the translation of lyrics: a DeepL key or an e-mail
//! address for MyMemory, when the free daily translations are not enough.

use crate::i18n::tr;
use crate::messages;
use crate::net::Msg;
use crate::state::Loadable;
use crate::theme::{self, palette};
use crate::views::{Cx, Intent};
use crate::widgets::{buttons, common};
use egui::{RichText, Ui};
use gengfi_model::LyricsTranslationSettings;

/// Where a free DeepL key is made.
const DEEPL_SIGN_UP: &str = "https://www.deepl.com/pro-api";

#[derive(Debug, Default)]
pub struct TranslationCard {
    settings: Loadable<LyricsTranslationSettings>,
    key: String,
    email: String,
    /// The answer to the last save, shown under the fields.
    error: Option<String>,
    saved: bool,
}

impl TranslationCard {
    pub fn apply(&mut self, result: gengfi_model::Result<LyricsTranslationSettings>, saved: bool) {
        match result {
            Ok(s) => {
                self.email.clone_from(&s.email);
                self.key.clear();
                self.error = None;
                self.saved = saved;
                self.settings = Loadable::Ready(s);
            }
            Err(e) if saved => {
                self.error = Some(if e.message.contains("e-mail") {
                    tr("This e-mail address is not valid").to_owned()
                } else if e.message.contains("DeepL key") {
                    tr("This DeepL key is not valid").to_owned()
                } else {
                    messages::error(&e)
                })
            }
            Err(e) => self.settings = Loadable::from_result(Err(e)),
        }
    }

    fn save(&mut self, cx: &Cx<'_>, key: Option<String>, email: Option<String>) {
        self.saved = false;
        cx.net.fetch(move |c| Msg::TranslationSettings {
            result: c.set_translation_settings(key.as_deref(), email.as_deref()),
            saved: true,
        });
    }

    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        if matches!(self.settings, Loadable::Idle) {
            self.settings = Loadable::Loading;
            cx.net.fetch(|c| Msg::TranslationSettings { result: c.translation_settings(), saved: false });
        }
        common::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            common::card_title(ui, tr("Lyrics translation"));
            ui.add_space(4.0);
            caption(
                ui,
                tr("Free and without an account, MyMemory translates a few songs a day. For many more, add a free DeepL key (500,000 characters a month) or your e-mail address (10 times more on MyMemory). A song already translated never counts again."),
            );
            ui.add_space(10.0);
            let current = match &self.settings {
                Loadable::Ready(s) => s.clone(),
                Loadable::Failed(e) => {
                    caption(ui, &messages::error(e));
                    return;
                }
                Loadable::Idle | Loadable::Loading => {
                    caption(ui, tr("Loading…"));
                    return;
                }
            };
            let width = ui.available_width().clamp(200.0, 380.0);
            egui::Grid::new("translation-settings").num_columns(2).spacing(egui::vec2(16.0, 8.0)).show(ui, |ui| {
                ui.label(RichText::new(tr("DeepL key")).color(palette::text_dim()));
                let hint = if current.deepl_key.is_empty() { tr("Optional") } else { current.deepl_key.as_str() };
                ui.add(egui::TextEdit::singleline(&mut self.key).password(true).hint_text(hint).desired_width(width));
                ui.end_row();
                ui.label(RichText::new(tr("E-mail for MyMemory")).color(palette::text_dim()));
                ui.add(egui::TextEdit::singleline(&mut self.email).hint_text(tr("Optional")).desired_width(width));
                ui.end_row();
            });
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                let changed = !self.key.trim().is_empty() || self.email.trim() != current.email;
                ui.add_enabled_ui(changed, |ui| {
                    if buttons::pill_button(ui, None, tr("Save"), true).clicked() {
                        let key = Some(self.key.trim().to_owned()).filter(|k| !k.is_empty());
                        let email = Some(self.email.trim().to_owned()).filter(|e| *e != current.email);
                        self.save(cx, key, email);
                    }
                });
                if !current.deepl_key.is_empty() && buttons::pill_button(ui, None, tr("Remove the key"), false).clicked() {
                    self.save(cx, Some(String::new()), None);
                }
                if buttons::pill_button(ui, None, tr("Get a free DeepL key"), false).clicked() {
                    cx.emit(Intent::OpenUrl(DEEPL_SIGN_UP.to_owned()));
                }
            });
            if let Some(e) = &self.error {
                ui.label(RichText::new(e).font(theme::regular(theme::size::CAPTION)).color(palette::danger()));
            } else if self.saved {
                caption(ui, tr("Saved."));
            }
        });
    }
}

fn caption(ui: &mut Ui, text: &str) {
    ui.add(
        egui::Label::new(RichText::new(text).font(theme::regular(theme::size::CAPTION)).color(palette::text_faint()))
            .wrap(),
    );
}
