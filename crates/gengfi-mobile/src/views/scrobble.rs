//! Last.fm and ListenBrainz, in the settings: the songs listened to go to the
//! user's profile. Nothing is sent before an account is connected.

use super::field::{self, Field};
use super::{card, chip, section, strong};
use crate::app::{DIM, Loadable, MobileApp};
use crate::i18n::tr;
use crate::net::Msg;
use egui::{RichText, Ui};
use serde::Deserialize;
use std::time::{Duration, Instant};

const ID: &str = "scrobble";
const POLL: Duration = Duration::from_secs(2);

/// What the engine's extension says (`GET /api/v1/ext/scrobble/status`).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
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
pub struct Scrobble {
    pub doc: Loadable<ScrobbleDoc>,
    token: String,
    /// The engine works on what was asked since then.
    asked: Option<Instant>,
    fetched: Option<Instant>,
    /// The page of Last.fm that was opened.
    opened: Option<String>,
}

fn fetch(app: &mut MobileApp) {
    app.scrobble.fetched = Some(Instant::now());
    app.net.fetch(|c| Msg::Scrobble(c.ext_get(ID, "/status")));
}

fn put(app: &mut MobileApp, path: &'static str, body: serde_json::Value) {
    app.scrobble.asked = Some(Instant::now());
    app.scrobble.fetched = Some(Instant::now());
    app.net.fetch(move |c| Msg::Scrobble(c.ext_put(ID, path, &body)));
}

pub fn show(ui: &mut Ui, app: &mut MobileApp) {
    if matches!(app.scrobble.doc, Loadable::Idle) {
        app.scrobble.doc = Loadable::Loading;
        fetch(app);
    }
    // The approval on Last.fm's page, or the check of a token, takes a moment.
    let approving = matches!(&app.scrobble.doc, Loadable::Ready(d) if d.lastfm_auth_url.is_some());
    let busy = app.scrobble.asked.is_some_and(|t| t.elapsed() < Duration::from_secs(15));
    if approving || busy {
        if app.scrobble.fetched.is_none_or(|t| t.elapsed() >= POLL) {
            fetch(app);
        }
        ui.ctx().request_repaint_after(POLL);
    }
    section(ui, tr("Scrobbling"));
    ui.add_space(4.0);
    card(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        let what = tr(
            "Sends the songs you listen to to your Last.fm or ListenBrainz profile, once you've heard half of them (or 4 minutes).",
        );
        ui.label(RichText::new(what).color(DIM).size(13.5));
        let doc = match app.scrobble.doc.clone() {
            Loadable::Ready(doc) => doc,
            Loadable::Failed(e) => {
                ui.label(RichText::new(crate::messages::error(&e)).color(DIM));
                if chip(ui, tr("Try again"), false).clicked() {
                    app.scrobble.doc = Loadable::Idle;
                }
                return;
            }
            _ => {
                ui.spinner();
                return;
            }
        };
        if let Some(url) = &doc.lastfm_auth_url
            && app.scrobble.opened.as_ref() != Some(url)
        {
            app.scrobble.opened = Some(url.clone());
            crate::platform::open_url(url);
        }
        lastfm(ui, app, &doc);
        ui.separator();
        listenbrainz(ui, app, &doc);
        if doc.listenbrainz_user.is_some() || doc.lastfm_user.is_some() {
            let sent = tr("{count} songs sent since Geng-fi started.").replace("{count}", &doc.sent.to_string());
            ui.label(RichText::new(sent).color(DIM).size(13.5));
            if doc.pending > 0 {
                let waiting = tr("{count} waiting for a connection.").replace("{count}", &doc.pending.to_string());
                ui.label(RichText::new(waiting).color(DIM).size(13.5));
            }
        }
        if let Some(e) = &doc.error {
            ui.label(RichText::new(e).color(super::RED).size(13.5));
        }
    });
}

/// "Connected as …" and the way out: true when it is tapped.
fn connected(ui: &mut Ui, user: &str) -> bool {
    ui.label(RichText::new(tr("Connected as {user}").replace("{user}", user)).color(DIM));
    chip(ui, tr("Disconnect"), false).clicked()
}

fn lastfm(ui: &mut Ui, app: &mut MobileApp, doc: &ScrobbleDoc) {
    ui.label(RichText::new("Last.fm").font(strong(15.0)));
    match (&doc.lastfm_user, &doc.lastfm_auth_url) {
        (Some(user), _) => {
            if connected(ui, user) {
                put(app, "/lastfm/disconnect", serde_json::json!({}));
            }
        }
        (None, Some(url)) => {
            let text = tr("Approve Geng-fi on the Last.fm page that opened; this card updates by itself.");
            ui.label(RichText::new(text).color(DIM));
            if chip(ui, tr("Open the page again"), false).clicked() {
                crate::platform::open_url(url);
            }
        }
        (None, None) if doc.lastfm_available => {
            if chip(ui, tr("Connect Last.fm"), true).clicked() {
                app.scrobble.opened = None;
                put(app, "/lastfm/connect", serde_json::json!({}));
            }
        }
        (None, None) => {
            ui.label(RichText::new(tr("Last.fm isn't available in this version.")).color(DIM));
        }
    }
}

fn listenbrainz(ui: &mut Ui, app: &mut MobileApp, doc: &ScrobbleDoc) {
    ui.label(RichText::new("ListenBrainz").font(strong(15.0)));
    if let Some(user) = &doc.listenbrainz_user {
        if connected(ui, user) {
            put(app, "/listenbrainz", serde_json::json!({ "token": "" }));
        }
        return;
    }
    let mut token = std::mem::take(&mut app.scrobble.token);
    let asked = Field { secret: true, ..Field::new("listenbrainz-token", tr("User token")) };
    let said = field::boxed(ui, app, &mut token, asked);
    let ready = token.trim().len() >= 8;
    let mut connect = said.entered && ready;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = super::CHIPS;
        connect |= ready && chip(ui, tr("Connect"), true).clicked();
        if chip(ui, tr("Get my token"), false).clicked() {
            crate::platform::open_url("https://listenbrainz.org/settings/");
        }
    });
    if connect {
        put(app, "/listenbrainz", serde_json::json!({ "token": token.trim() }));
        token.clear();
    }
    app.scrobble.token = token;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Screen;
    use crate::testing::Phone;

    fn settings(doc: ScrobbleDoc) -> Phone {
        let mut phone = Phone::new();
        // A tall screen: the whole page shows.
        phone.size.y = 4000.0;
        phone.app.go(Screen::More);
        phone.app.net.answer(Msg::Scrobble(Ok(doc)));
        phone.frame(vec![]);
        phone.frame(vec![]);
        phone
    }

    #[test]
    fn an_account_is_connected_or_offered() {
        let phone = settings(ScrobbleDoc { lastfm_available: true, ..Default::default() });
        assert!(phone.reads("Connect Last.fm") && phone.reads("Get my token"), "{:?}", phone.texts());
        assert!(!phone.reads("Connect"), "no token yet");
        let phone = settings(ScrobbleDoc { listenbrainz_user: Some("ada".into()), sent: 3, ..Default::default() });
        assert!(phone.reads("Connected as ada") && phone.reads("3 songs sent since Geng-fi started."));
        assert!(phone.reads("Last.fm isn't available in this version."));
    }
}
