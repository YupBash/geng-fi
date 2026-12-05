//! Settings card for the `scrobble` extension: Last.fm and ListenBrainz.

use crate::i18n::{tr, trf};
use crate::net::Msg;
use crate::state::Loadable;
use crate::theme::{self, Icon, palette};
use crate::views::{Cx, Intent};
use crate::widgets::{buttons, common};
use egui::{RichText, Ui};
use serde::Deserialize;
use std::time::{Duration, Instant};

pub const ID: &str = "scrobble";
const POLL: Duration = Duration::from_secs(2);

/// `GET /api/v1/ext/scrobble/status`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ScrobbleDoc {
    pub listenbrainz_user: Option<String>,
    pub lastfm_user: Option<String>,
    pub lastfm_available: bool,
    pub lastfm_auth_url: Option<String>,
    pub sent: u64,
    pub pending: usize,
    pub error: Option<String>,
}

#[derive(Debug, Default)]
pub struct ScrobbleCard {
    doc: Loadable<ScrobbleDoc>,
    token: String,
    /// Waiting for an answer that the service works on in the background.
    waiting_since: Option<Instant>,
    last_fetch: Option<Instant>,
    opened_auth: Option<String>,
}

impl ScrobbleCard {
    pub fn apply(&mut self, result: gengfi_model::Result<ScrobbleDoc>) {
        self.doc = Loadable::from_result(result);
    }

    fn fetch(&mut self, cx: &Cx<'_>) {
        self.last_fetch = Some(Instant::now());
        cx.net.fetch(|c| Msg::Scrobble(c.ext_get(ID, "/status")));
    }

    fn post(&mut self, cx: &Cx<'_>, path: &'static str, body: serde_json::Value) {
        self.waiting_since = Some(Instant::now());
        self.last_fetch = Some(Instant::now());
        cx.net.fetch(move |c| Msg::Scrobble(c.ext_put(ID, path, &body)));
    }

    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        if matches!(self.doc, Loadable::Idle) {
            self.doc = Loadable::Loading;
            self.fetch(cx);
        }
        // Follows the background work (token check, Last.fm approval).
        let auth_pending = matches!(&self.doc, Loadable::Ready(d) if d.lastfm_auth_url.is_some());
        let busy = self.waiting_since.is_some_and(|t| t.elapsed() < Duration::from_secs(15));
        if (auth_pending || busy) && self.last_fetch.is_none_or(|t| t.elapsed() >= POLL) {
            self.fetch(cx);
        }
        if auth_pending || busy {
            ui.ctx().request_repaint_after(POLL);
        }
        common::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            common::card_title(ui, tr("Scrobbling"));
            ui.add_space(4.0);
            caption(ui, tr("Sends the songs you listen to to your Last.fm or ListenBrainz profile, once you've heard half of them (or 4 minutes)."));
            ui.add_space(10.0);
            let doc = match &self.doc {
                Loadable::Ready(doc) => doc.clone(),
                Loadable::Failed(_) => {
                    caption(ui, tr("The scrobbling extension isn't running. Restart the player service after an update."));
                    if buttons::pill_button(ui, Some(Icon::Refresh), tr("Try again"), false).clicked() {
                        self.doc = Loadable::Idle;
                    }
                    return;
                }
                Loadable::Idle | Loadable::Loading => {
                    caption(ui, tr("Loading…"));
                    return;
                }
            };
            if let Some(url) = &doc.lastfm_auth_url
                && self.opened_auth.as_deref() != Some(url)
            {
                self.opened_auth = Some(url.clone());
                cx.emit(Intent::OpenUrl(url.clone()));
            }
            self.lastfm(ui, cx, &doc);
            ui.add_space(12.0);
            self.listenbrainz(ui, cx, &doc);
            ui.add_space(10.0);
            let mut line = trf("{count} songs sent since the player service started.", &[("count", &doc.sent.to_string())]);
            if doc.pending > 0 {
                line.push(' ');
                line.push_str(&trf("{count} waiting for a connection.", &[("count", &doc.pending.to_string())]));
            }
            if doc.listenbrainz_user.is_some() || doc.lastfm_user.is_some() {
                caption(ui, &line);
            }
            if let Some(e) = &doc.error {
                ui.label(RichText::new(e).font(theme::regular(theme::size::CAPTION)).color(palette::danger()));
            }
        });
    }

    fn lastfm(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, doc: &ScrobbleDoc) {
        ui.label(RichText::new("Last.fm").font(theme::strong(15.0)).color(palette::text()));
        match (&doc.lastfm_user, &doc.lastfm_auth_url) {
            (Some(user), _) => {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(trf("Connected as {user}", &[("user", user)])).color(palette::text_dim()));
                    if buttons::pill_button(ui, None, tr("Disconnect"), false).clicked() {
                        self.post(cx, "/lastfm/disconnect", serde_json::json!({}));
                    }
                });
            }
            (None, Some(url)) => {
                caption(ui, tr("Approve Geng-fi on the Last.fm page that opened; this card updates by itself."));
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().color(palette::text_dim()));
                    if buttons::pill_button(ui, None, tr("Open the page again"), false).clicked() {
                        cx.emit(Intent::OpenUrl(url.clone()));
                    }
                });
            }
            (None, None) if doc.lastfm_available => {
                if buttons::pill_button(ui, Some(Icon::Check), tr("Connect Last.fm"), true).clicked() {
                    self.opened_auth = None;
                    self.post(cx, "/lastfm/connect", serde_json::json!({}));
                }
            }
            (None, None) => caption(
                ui,
                tr(
                    "This build has no Last.fm API key. Put yours (last.fm/api/account/create) in the config file under [extensions.scrobble] lastfm_api_key and lastfm_secret, then restart the player service.",
                ),
            ),
        }
    }

    fn listenbrainz(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, doc: &ScrobbleDoc) {
        ui.label(RichText::new("ListenBrainz").font(theme::strong(15.0)).color(palette::text()));
        if let Some(user) = &doc.listenbrainz_user {
            ui.horizontal(|ui| {
                ui.label(RichText::new(trf("Connected as {user}", &[("user", user)])).color(palette::text_dim()));
                if buttons::pill_button(ui, None, tr("Disconnect"), false).clicked() {
                    self.post(cx, "/listenbrainz", serde_json::json!({ "token": "" }));
                }
            });
            return;
        }
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.token)
                    .hint_text(tr("User token"))
                    .password(true)
                    .char_limit(200)
                    .desired_width(260.0),
            );
            let ready = self.token.trim().len() >= 8;
            ui.add_enabled_ui(ready, |ui| {
                if buttons::pill_button(ui, Some(Icon::Check), tr("Connect"), true).clicked() {
                    let token = std::mem::take(&mut self.token);
                    self.post(cx, "/listenbrainz", serde_json::json!({ "token": token.trim() }));
                }
            });
            if buttons::text_link(ui, tr("Get my token"), theme::regular(theme::size::SECONDARY), palette::text_dim())
                .clicked()
            {
                cx.emit(Intent::OpenUrl("https://listenbrainz.org/settings/".into()));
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
