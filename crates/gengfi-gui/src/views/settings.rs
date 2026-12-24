//! Settings: account first (one-click browser sign-in, plus browser headers,
//! cookies.txt and the OAuth device flow as other methods, logout), then
//! playback, equalizer, scrobbling, appearance (applied live), overlay,
//! updates, daemon connection info and keyboard shortcuts. A row of chips at
//! the top scrolls to each card.

use crate::i18n::{Lang, tr, trf};
use crate::messages;
use crate::net::{Msg, Net};
use crate::shortcuts;
use crate::state::Loadable;
use crate::theme::palette::CustomTheme;
use crate::theme::{self, AccentMode, Icon, ThemeKind, palette};
use crate::views::{Cx, Intent};
use crate::widgets::{buttons, common};
use egui::{Align, Rect, RichText, Ui, vec2};
use gengfi_model::service::{
    AuthMethod, AuthStatus, BrowserLoginPhase, BrowserLoginState, BrowserLoginStep, DeviceCode, OAuthPoll,
};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Largest cookies.txt accepted.
const MAX_COOKIES_FILE: u64 = 4 * 1024 * 1024;
const MAX_HEADERS_CHARS: usize = 128 * 1024;
/// Status poll interval of the browser sign-in.
const BROWSER_POLL: Duration = Duration::from_millis(1500);
/// Page opened by "Window didn't open?".
const MUSIC_URL: &str = "https://music.youtube.com";

/// A card of the Settings page that the chips at the top scroll to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    Account,
    Playback,
    Equalizer,
    Scrobbling,
    Appearance,
    Overlay,
    Updates,
    Service,
    Shortcuts,
}

impl Section {
    /// Every section, in page order.
    pub const ALL: [Section; 9] = [
        Section::Account,
        Section::Playback,
        Section::Equalizer,
        Section::Scrobbling,
        Section::Appearance,
        Section::Overlay,
        Section::Updates,
        Section::Service,
        Section::Shortcuts,
    ];

    /// The sections of this computer, in page order.
    pub fn here() -> impl Iterator<Item = Section> {
        // The overlay is drawn by Windows only.
        Self::ALL.into_iter().filter(|s| *s != Section::Overlay || cfg!(windows))
    }

    /// The title of the card (also the chip's label).
    pub fn label(self) -> &'static str {
        match self {
            Section::Account => tr("Account"),
            Section::Playback => tr("Playback"),
            Section::Equalizer => tr("Equalizer"),
            Section::Scrobbling => tr("Scrobbling"),
            Section::Appearance => tr("Appearance"),
            Section::Overlay => tr("In-game overlay"),
            Section::Updates => tr("Updates"),
            Section::Service => tr("Player service"),
            Section::Shortcuts => tr("Keyboard shortcuts"),
        }
    }
}

/// Draws a card (or a group of cards) with `add`; when `reveal` asks for
/// `section`, scrolls so that its top sits at the top of the page.
fn anchored(ui: &mut Ui, reveal: &mut Option<Section>, section: Section, add: impl FnOnce(&mut Ui)) {
    let rect = ui.scope(add).response.rect;
    if *reveal == Some(section) {
        *reveal = None;
        let top = Rect::from_min_size(rect.min - vec2(0.0, 12.0), vec2(rect.width(), 1.0));
        ui.scroll_to_rect(top, Some(Align::TOP));
    }
}

/// Connection details of the daemon (filled when connected).
#[derive(Clone, Debug, Default)]
pub struct DaemonInfo {
    pub base_url: String,
    pub overlay_url: String,
    pub remote_url: String,
    pub config_file: Option<String>,
}

#[derive(Debug, Default)]
struct OAuthFlow {
    client_id: String,
    client_secret: String,
    device: Option<DeviceCode>,
    started: Option<Instant>,
    next_poll: Option<Instant>,
    polling: bool,
}

/// One-click browser sign-in, as seen by the GUI.
#[derive(Debug, Default)]
struct BrowserFlow {
    /// Last state reported by the daemon.
    state: Option<BrowserLoginState>,
    next_poll: Option<Instant>,
    polling: bool,
    /// A start request is in flight.
    starting: bool,
    /// A cancel request is in flight.
    cancelling: bool,
    /// A "Done" request is in flight.
    finishing: bool,
    /// "Window didn't open?" was clicked or the flow failed: show the manual method.
    fallback: bool,
}

impl BrowserFlow {
    fn waiting(&self) -> bool {
        self.state.as_ref().is_some_and(BrowserLoginState::is_active)
    }

    /// `true` while the session is being read (the sign-in window is closed).
    fn harvesting(&self) -> bool {
        self.waiting() && self.state.as_ref().is_some_and(|s| s.step == Some(BrowserLoginStep::Harvest))
    }
}

/// Settings page state.
#[derive(Debug, Default)]
pub struct SettingsPage {
    pub auth: Loadable<AuthStatus>,
    pub scrobble: super::scrobble::ScrobbleCard,
    pub translation: super::translation::TranslationCard,
    headers_open: bool,
    headers_text: String,
    cookies_path: String,
    oauth: OAuthFlow,
    browser: BrowserFlow,
    busy: bool,
    /// The user was told that YouTube ended the session (once per ended session).
    ended_told: bool,
    /// Playback, equalizer, autoplay and blocklist cards.
    pub playback: crate::views::playback::PlaybackCards,
    /// Card to scroll to on the next frame.
    reveal: Option<Section>,
}

/// Reads a cookies.txt file with a size limit.
pub fn read_cookies_file(path: &std::path::Path) -> gengfi_model::Result<String> {
    let meta =
        std::fs::metadata(path).map_err(|e| gengfi_model::GengfiError::io(format!("{}: {e}", path.display())))?;
    if !meta.is_file() {
        return Err(gengfi_model::GengfiError::invalid(trf(
            "{path} is not a file",
            &[("path", &path.display().to_string())],
        )));
    }
    if meta.len() > MAX_COOKIES_FILE {
        return Err(gengfi_model::GengfiError::invalid(tr("cookies file is too large (max 4 MB)")));
    }
    std::fs::read_to_string(path).map_err(|e| gengfi_model::GengfiError::io(format!("{}: {e}", path.display())))
}

/// Normalises a path typed or pasted by the user (quotes from "Copy as path").
pub fn clean_path(input: &str) -> PathBuf {
    PathBuf::from(input.trim().trim_matches('"').trim())
}

/// Name of a sign-in method.
fn method_label(method: AuthMethod) -> &'static str {
    match method {
        AuthMethod::None => "anonymous",
        AuthMethod::Browser => tr("browser window"),
        AuthMethod::BrowserHeaders => tr("browser headers"),
        AuthMethod::Cookies => "cookies.txt",
        AuthMethod::OAuth => "OAuth",
    }
}

/// Why YouTube ended a session signed in with `method`, and what to do.
fn ended_explanation(method: AuthMethod) -> &'static str {
    match method {
        AuthMethod::BrowserHeaders | AuthMethod::Cookies => tr(
            "YouTube ended the session copied from your browser. This happens when that browser renews its cookies or signs out. Sign in again below: Geng-fi then gets a session of its own.",
        ),
        AuthMethod::OAuth => tr("Google no longer accepts this sign-in. Sign in again."),
        AuthMethod::Browser | AuthMethod::None => tr(
            "YouTube ended this session (signed out of Google everywhere, password changed or session too old). Sign in again below.",
        ),
    }
}

/// First step of the manual sign-in: a private window, whose session the
/// browser does not renew (and so end) once it is closed.
const PRIVATE_WINDOW_STEP: &str = crate::n_!(
    "Open a private window (Ctrl+Shift+N, in Firefox Ctrl+Shift+P), go to music.youtube.com and sign in. Your browser can fill in your saved password."
);
/// Shown under the manual steps.
const PRIVATE_WINDOW_NOTE: &str = crate::n_!(
    "Then close the private window without signing out: that session stays with Geng-fi. Headers copied from your everyday window stop working once that browser renews its cookies."
);

impl SettingsPage {
    /// Fetches the account status (on page entry / auth events).
    pub fn refresh_auth(&mut self, net: &Net) {
        if self.auth.ready().is_none() {
            self.auth = Loadable::Loading;
        }
        net.fetch(|c| Msg::Auth(c.auth_status()));
        if !self.browser.waiting() && !self.browser.starting {
            // Picks up a sign-in started elsewhere (CLI, previous GUI session).
            net.fetch(|c| Msg::BrowserLogin(c.browser_login_status()));
        }
    }

    /// Applies a browser sign-in response. Returns a toast: `Ok` = info, `Err` = error.
    pub fn apply_browser_login(
        &mut self,
        result: gengfi_model::Result<BrowserLoginState>,
    ) -> Option<Result<String, String>> {
        let was_active = self.browser.waiting() || self.browser.starting;
        let was_starting = std::mem::take(&mut self.browser.starting);
        self.browser.polling = false;
        self.browser.cancelling = false;
        self.browser.finishing = false;
        match result {
            Ok(st) => {
                self.browser.next_poll = st.is_active().then(|| Instant::now() + BROWSER_POLL);
                let toast = match st.state {
                    BrowserLoginPhase::Done if was_active => {
                        if let Some(status) = st.status.clone() {
                            self.set_auth(status);
                        }
                        self.browser.fallback = false;
                        Some(Ok(st.message.as_deref().map_or_else(|| tr("Signed in").to_owned(), messages::sign_in)))
                    }
                    BrowserLoginPhase::Failed if was_active => {
                        self.browser.fallback = true;
                        Some(Err(st
                            .message
                            .as_deref()
                            .map_or_else(|| tr("Browser sign-in failed").to_owned(), messages::sign_in)))
                    }
                    _ => None,
                };
                self.browser.state = Some(st);
                toast
            }
            // Status polls retry quietly; a failed start is reported and reveals the manual method.
            Err(e) if was_starting => {
                self.browser.fallback = true;
                Some(Err(messages::sign_in_error(&e)))
            }
            Err(_) => {
                if self.browser.waiting() {
                    self.browser.next_poll = Some(Instant::now() + BROWSER_POLL * 2);
                }
                None
            }
        }
    }

    fn poll_browser(&mut self, ui: &Ui, net: &Net) {
        if !self.browser.waiting() || self.browser.polling {
            return;
        }
        let now = Instant::now();
        match self.browser.next_poll {
            Some(at) if now >= at => {
                self.browser.polling = true;
                self.browser.next_poll = None;
                net.fetch(|c| Msg::BrowserLogin(c.browser_login_status()));
            }
            Some(at) => ui.ctx().request_repaint_after(at.saturating_duration_since(now)),
            None => {}
        }
    }

    /// Applies an account status response (login, logout, refresh). Returns an
    /// error toast.
    pub fn apply_auth(&mut self, result: gengfi_model::Result<AuthStatus>) -> Option<String> {
        self.busy = false;
        match result {
            Ok(status) => {
                if status.signed_in {
                    self.headers_open = false;
                    self.headers_text.clear();
                }
                self.set_auth(status)
            }
            Err(e) => {
                if self.auth.ready().is_none() {
                    self.auth = Loadable::Failed(e.clone());
                }
                Some(messages::sign_in_error(&e))
            }
        }
    }

    /// The `AuthChanged` event carries the new status. Returns an error toast
    /// the first time the status says that YouTube ended the session.
    pub fn set_auth(&mut self, status: AuthStatus) -> Option<String> {
        let told = std::mem::replace(&mut self.ended_told, status.expired);
        let tell = status.expired && !told;
        self.auth = Loadable::Ready(status);
        tell.then(|| tr("YouTube ended your session. Sign in again in Settings.").to_owned())
    }

    /// Applies the OAuth start response.
    pub fn apply_oauth_start(&mut self, result: gengfi_model::Result<DeviceCode>) -> Option<String> {
        self.busy = false;
        match result {
            Ok(code) => {
                let now = Instant::now();
                self.oauth.next_poll = Some(now + Duration::from_secs(code.interval_secs.max(2)));
                self.oauth.started = Some(now);
                self.oauth.device = Some(code);
                None
            }
            Err(e) => Some(messages::sign_in_error(&e)),
        }
    }

    /// Applies an OAuth poll response; returns a toast message when finished.
    pub fn apply_oauth_poll(&mut self, result: gengfi_model::Result<OAuthPoll>) -> Option<String> {
        self.oauth.polling = false;
        let interval = self.oauth.device.as_ref().map_or(5, |d| d.interval_secs.max(2));
        match result {
            Ok(OAuthPoll::Pending) => {
                self.oauth.next_poll = Some(Instant::now() + Duration::from_secs(interval));
                None
            }
            Ok(OAuthPoll::Done { status }) => {
                self.oauth.device = None;
                self.oauth.next_poll = None;
                self.oauth.client_secret.clear();
                self.set_auth(status);
                Some(tr("Signed in with Google").into())
            }
            Ok(OAuthPoll::Expired) => {
                self.oauth.device = None;
                Some(tr("The sign-in code expired, start again").into())
            }
            Ok(OAuthPoll::Denied) => {
                self.oauth.device = None;
                Some(tr("Sign-in was denied").into())
            }
            Err(e) => {
                self.oauth.next_poll = Some(Instant::now() + Duration::from_secs(interval * 2));
                Some(messages::sign_in_error(&e))
            }
        }
    }

    /// Photo of the signed-in account (empty when signed out).
    pub fn account_photo(&self) -> &[gengfi_model::Thumbnail] {
        self.auth.ready().filter(|a| a.signed_in).and_then(|a| a.account.as_ref()).map_or(&[], |a| a.photo.as_slice())
    }

    /// Display name of the signed-in account.
    pub fn account_name(&self) -> Option<&str> {
        self.auth.ready().filter(|a| a.signed_in).and_then(|a| a.account.as_ref()).map(|a| a.name.as_str())
    }

    fn poll_oauth(&mut self, ui: &Ui, net: &Net) {
        let Some(device) = &self.oauth.device else {
            return;
        };
        let now = Instant::now();
        let expired = self
            .oauth
            .started
            .is_some_and(|s| now.duration_since(s) > Duration::from_secs(device.expires_in_secs.max(60)));
        if expired {
            self.oauth.device = None;
            return;
        }
        match self.oauth.next_poll {
            Some(at) if now >= at && !self.oauth.polling => {
                self.oauth.polling = true;
                self.oauth.next_poll = None;
                net.fetch(|c| Msg::OAuthPolled(c.oauth_poll()));
            }
            Some(at) => ui.ctx().request_repaint_after(at.saturating_duration_since(now)),
            None => {}
        }
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        cx: &mut Cx<'_>,
        daemon: &DaemonInfo,
        extensions: &mut crate::views::extensions::ExtensionsPage,
    ) {
        self.poll_oauth(ui, cx.net);
        self.poll_browser(ui, cx.net);
        common::page_title(ui, tr("Settings"), None);
        about_header(ui);
        ui.add_space(theme::GAP);
        let mut reveal = self.reveal.take();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            for section in Section::here() {
                if buttons::chip(ui, section.label(), false).clicked() {
                    reveal = Some(section);
                }
            }
        });
        ui.add_space(theme::GAP);
        let r = &mut reveal;
        anchored(ui, r, Section::Account, |ui| self.account_card(ui, cx));
        ui.add_space(theme::GAP);
        anchored(ui, r, Section::Playback, |ui| self.playback.show_playback(ui, cx));
        ui.add_space(theme::GAP);
        anchored(ui, r, Section::Equalizer, |ui| self.playback.show_equalizer_and_more(ui, cx));
        ui.add_space(theme::GAP);
        anchored(ui, r, Section::Scrobbling, |ui| self.scrobble.show(ui, cx));
        ui.add_space(theme::GAP);
        anchored(ui, r, Section::Appearance, |ui| {
            appearance_card(ui, cx);
            ui.add_space(theme::GAP);
            look_card(ui, cx);
            ui.add_space(theme::GAP);
            self.translation.show(ui, cx);
        });
        ui.add_space(theme::GAP);
        if Section::here().any(|s| s == Section::Overlay) {
            anchored(ui, r, Section::Overlay, |ui| extensions.overlay_settings_card(ui, cx));
            ui.add_space(theme::GAP);
        }
        anchored(ui, r, Section::Updates, |ui| updates_card(ui, cx));
        ui.add_space(theme::GAP);
        anchored(ui, r, Section::Service, |ui| daemon_card(ui, cx, daemon));
        ui.add_space(theme::GAP);
        anchored(ui, r, Section::Shortcuts, |ui| shortcuts_card(ui, cx));
        if self.headers_open {
            self.headers_dialog(ui, cx);
        }
    }

    /// Scrolls to `section` the next time the page is drawn.
    pub fn reveal(&mut self, section: Section) {
        self.reveal = Some(section);
    }

    fn account_card(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        common::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            common::card_title(ui, tr("Account"));
            ui.add_space(8.0);
            let auth = self.auth.clone();
            match &auth {
                Loadable::Ready(status) => {
                    let method = method_label(status.method);
                    if status.expired && !status.signed_in {
                        let name = status.account.as_ref().map_or(tr("your account"), |a| a.name.as_str());
                        let headline = ui.add(
                            egui::Label::new(
                                RichText::new(trf("The YouTube Music session of {name} ended.", &[("name", name)]))
                                    .font(theme::strong(theme::size::BODY))
                                    .color(palette::danger()),
                            )
                            .wrap(),
                        );
                        // The technical reason, in English, for bug reports.
                        if let Some(err) = &status.error {
                            headline.on_hover_text(err);
                        }
                        ui.add(
                            egui::Label::new(
                                RichText::new(ended_explanation(status.method)).color(palette::text_dim()),
                            )
                            .wrap(),
                        );
                    } else if status.signed_in {
                        let name = status.account.as_ref().map_or(tr("your account"), |a| a.name.as_str());
                        let handle = status.account.as_ref().and_then(|a| a.handle.as_deref()).unwrap_or("");
                        ui.label(
                            RichText::new(trf("Signed in as {name} {handle}", &[("name", name), ("handle", handle)]))
                                .color(palette::text()),
                        );
                        ui.label(
                            RichText::new(trf("Method: {method}", &[("method", method)])).color(palette::text_dim()),
                        );
                    } else {
                        ui.label(
                            RichText::new(tr("Not signed in: only the public catalog is available."))
                                .color(palette::text_dim()),
                        );
                    }
                    if let Some(err) = status.error.as_ref().filter(|_| !status.expired) {
                        ui.label(RichText::new(messages::account_error(err)).color(palette::danger()));
                    }
                    let signed_in = status.signed_in;
                    // An ended session is kept until a new sign-in: it can be checked again or removed.
                    let stored = signed_in || status.expired;
                    ui.add_space(10.0);
                    if !signed_in || self.browser.waiting() {
                        self.browser_sign_in(ui, cx);
                    }
                    if stored {
                        ui.horizontal(|ui| {
                            ui.add_enabled_ui(!self.busy, |ui| {
                                let check = if signed_in { tr("Check") } else { tr("Check again") };
                                if buttons::pill_button(ui, Some(Icon::Refresh), check, false).clicked() {
                                    self.busy = true;
                                    cx.net.fetch(|c| Msg::Auth(c.auth_refresh()));
                                }
                                if buttons::pill_button(ui, Some(Icon::Close), tr("Log out"), false).clicked() {
                                    self.busy = true;
                                    cx.net.fetch(|c| Msg::Auth(c.logout().and_then(|()| c.auth_status())));
                                }
                            });
                        });
                    }
                }
                Loadable::Failed(e) => {
                    ui.label(
                        RichText::new(trf("Cannot read the account status: {e}", &[("e", &messages::error(e))]))
                            .color(palette::danger()),
                    );
                    if buttons::pill_button(ui, Some(Icon::Refresh), tr("Retry"), false).clicked() {
                        self.refresh_auth(cx.net);
                    }
                }
                _ => {
                    ui.add(egui::Spinner::new().color(palette::text_dim()));
                }
            }

            ui.add_space(14.0);
            common::hairline(ui);
            ui.add_space(4.0);
            let open_oauth = self.oauth.device.is_some();
            egui::CollapsingHeader::new(RichText::new(tr("Other methods")).font(theme::strong(14.0)))
                .id_salt("account-other-methods")
                .default_open(open_oauth)
                .show(ui, |ui| self.other_methods(ui, cx));
        });
    }

    /// Manual sign-in methods: browser headers, cookies.txt, OAuth device flow.
    fn other_methods(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        ui.add_space(4.0);
        ui.label(RichText::new(tr("Paste browser headers")).font(theme::strong(theme::size::BODY)));
        ui.label(
            RichText::new(tr(
                "Copy the request headers of a signed-in music.youtube.com request from the browser developer tools.",
            ))
            .color(palette::text_dim()),
        );
        ui.add_enabled_ui(!self.busy, |ui| {
            if buttons::pill_button(ui, Some(Icon::Copy), tr("Paste browser headers"), false).clicked() {
                self.headers_open = true;
            }
        });

        ui.add_space(14.0);
        ui.separator();
        ui.add_space(8.0);
        ui.label(RichText::new(tr("Import a cookies.txt file")).font(theme::strong(theme::size::BODY)));
        ui.label(
            RichText::new(tr("Netscape format, exported from music.youtube.com with a browser extension."))
                .color(palette::text_dim()),
        );
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.cookies_path)
                    .hint_text("C:\\Users\\you\\Downloads\\cookies.txt")
                    .desired_width(420.0),
            );
            let enabled = !self.busy && !self.cookies_path.trim().is_empty();
            ui.add_enabled_ui(enabled, |ui| {
                if buttons::pill_button(ui, None, tr("Import"), false).clicked() {
                    self.busy = true;
                    let path = clean_path(&self.cookies_path);
                    cx.net.fetch(move |c| Msg::Auth(read_cookies_file(&path).and_then(|text| c.login_cookies(&text))));
                }
            });
        });

        ui.add_space(14.0);
        ui.separator();
        ui.add_space(8.0);
        ui.label(RichText::new(tr("Sign in with Google (OAuth device flow)")).font(theme::strong(theme::size::BODY)));
        ui.label(
            RichText::new(tr("Requires your own Google Cloud OAuth client of type \"TVs and Limited Input devices\"."))
                .color(palette::text_dim()),
        );
        match &self.oauth.device {
            Some(device) => {
                let (code, url) = (device.user_code.clone(), device.verification_url.clone());
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("1. Open");
                    if buttons::text_link(ui, &url, theme::strong(14.0), palette::text()).clicked() {
                        cx.emit(Intent::OpenUrl(url.clone()));
                    }
                    if buttons::icon_button(ui, Icon::Copy, 12.0, tr("Copy the URL")).clicked() {
                        cx.emit(Intent::Copy(url.clone()));
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(tr("2. Enter the code"));
                    ui.label(RichText::new(&code).font(theme::strong(22.0)).color(palette::text()));
                    if buttons::icon_button(ui, Icon::Copy, 12.0, tr("Copy the code")).clicked() {
                        cx.emit(Intent::Copy(code.clone()));
                    }
                });
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(14.0).color(palette::text_dim()));
                    ui.label(RichText::new(tr("Waiting for approval…")).color(palette::text_dim()));
                    if buttons::pill_button(ui, None, tr("Cancel"), false).clicked() {
                        self.oauth.device = None;
                    }
                });
            }
            None => {
                egui::Grid::new("oauth-grid").num_columns(2).spacing(vec2(10.0, 6.0)).show(ui, |ui| {
                    ui.label(tr("Client ID"));
                    ui.add(egui::TextEdit::singleline(&mut self.oauth.client_id).desired_width(360.0));
                    ui.end_row();
                    ui.label(tr("Client secret"));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.oauth.client_secret).password(true).desired_width(360.0),
                    );
                    ui.end_row();
                });
                let ready = !self.busy
                    && !self.oauth.client_id.trim().is_empty()
                    && !self.oauth.client_secret.trim().is_empty();
                ui.add_space(6.0);
                ui.add_enabled_ui(ready, |ui| {
                    if buttons::pill_button(ui, None, tr("Get a sign-in code"), false).clicked() {
                        self.busy = true;
                        let (id, secret) =
                            (self.oauth.client_id.trim().to_owned(), self.oauth.client_secret.trim().to_owned());
                        cx.net.fetch(move |c| Msg::OAuthStarted(c.oauth_start(&id, &secret)));
                    }
                });
            }
        }
    }

    /// The primary sign-in: one button, then a waiting panel while the browser window is open.
    fn browser_sign_in(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        if self.browser.waiting() {
            let state = self.browser.state.clone().unwrap_or_default();
            let browser = state.browser.clone().unwrap_or_else(|| "browser".to_owned());
            if self.browser.harvesting() {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(18.0).color(palette::text_dim()));
                    ui.label(RichText::new(tr("Reading your session…")).font(theme::strong(theme::size::BODY)));
                });
                if let Some(m) = state.message.as_deref().filter(|m| !m.starts_with("Reading your session")) {
                    ui.label(RichText::new(messages::sign_in(m)).color(palette::text_dim()));
                }
            } else {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(18.0).color(palette::text_dim()));
                    ui.add(
                        egui::Label::new(
                            RichText::new(trf(
                                "Sign in to Google in the {browser} window that opened.",
                                &[("browser", &browser.to_string())],
                            ))
                            .font(theme::strong(theme::size::BODY)),
                        )
                        .wrap(),
                    );
                });
                ui.label(
                    RichText::new(
                        // Elsewhere than on Windows, Geng-fi can't see that YouTube Music loaded.
                        if cfg!(windows) {
                            tr("Geng-fi closes that window and finishes by itself once YouTube Music has loaded (or click Done). Your usual browser profile is not touched.")
                        } else {
                            tr("Once YouTube Music shows in that window, click Done: Geng-fi closes it and finishes. Your usual browser profile is not touched.")
                        },
                    )
                    .color(palette::text_dim()),
                );
                // Progress notes of the daemon ("Close the … window to continue."): its
                // first message repeats the line above.
                if let Some(m) = state.message.as_deref().filter(|m| !m.starts_with("Sign in to Google")) {
                    ui.label(RichText::new(messages::sign_in(m)).color(palette::text_dim()));
                }
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if !self.browser.harvesting() {
                    ui.add_enabled_ui(!self.browser.finishing && !self.browser.cancelling, |ui| {
                        if buttons::pill_button(ui, Some(Icon::Check), tr("Done"), true).clicked() {
                            self.browser.finishing = true;
                            cx.net.fetch(|c| {
                                Msg::BrowserLogin(c.browser_login_finish().and_then(|()| c.browser_login_status()))
                            });
                        }
                    });
                }
                ui.add_enabled_ui(!self.browser.cancelling, |ui| {
                    if buttons::pill_button(ui, Some(Icon::Close), tr("Cancel"), false).clicked() {
                        self.browser.cancelling = true;
                        cx.net.fetch(|c| {
                            Msg::BrowserLogin(c.browser_login_cancel().and_then(|()| c.browser_login_status()))
                        });
                    }
                });
            });
            ui.add_space(6.0);
            if !self.browser.harvesting()
                && buttons::text_link(
                    ui,
                    tr("Window didn't open? Open the page in my browser"),
                    theme::regular(theme::size::SECONDARY),
                    palette::text_dim(),
                )
                .clicked()
            {
                self.browser.fallback = true;
                let url = MUSIC_URL.to_owned();
                cx.net.fetch(move |c| {
                    let result = c.open_url(&url);
                    Msg::UrlOpened { url, result }
                });
            }
        } else {
            let starting = self.browser.starting;
            // The daemon names the browser a start opens (the default one when it can).
            let browser = self.browser.state.as_ref().and_then(|s| s.browser.clone());
            let label = match &browser {
                Some(b) => trf("Sign in with {browser}", &[("browser", b)]),
                None => tr("Sign in with browser").to_owned(),
            };
            ui.add_enabled_ui(!starting && !self.busy, |ui| {
                if buttons::big_button(ui, Some(Icon::Music), &label).clicked() {
                    self.browser.starting = true;
                    cx.net.fetch(|c| Msg::BrowserLogin(c.browser_login_start()));
                }
            });
            if starting {
                ui.add(egui::Spinner::new().color(palette::text_dim()));
            }
            let name = browser.as_deref().unwrap_or(tr("a browser"));
            for text in [
                if cfg!(windows) {
                    trf(
                        "Opens {browser} in a separate window on the Google sign-in page. Once YouTube Music shows up, Geng-fi closes it and you are signed in.",
                        &[("browser", name)],
                    )
                } else {
                    trf(
                        "Opens {browser} in a separate window on the Google sign-in page. Once YouTube Music shows up, click Done here and you are signed in.",
                        &[("browser", name)],
                    )
                },
                tr("Why sign in again? Geng-fi never reads the session or the passwords of your usual browser: a session of its own is not cut off when that browser renews its cookies.").to_owned(),
            ] {
                ui.add(
                    egui::Label::new(
                        RichText::new(text).font(theme::regular(theme::size::CAPTION)).color(palette::text_faint()),
                    )
                    .wrap(),
                );
            }
            if let Some(st) = &self.browser.state {
                let color = match st.state {
                    BrowserLoginPhase::Failed => Some(palette::danger()),
                    BrowserLoginPhase::Cancelled => Some(palette::text_dim()),
                    _ => None,
                };
                if let (Some(color), Some(m)) = (color, st.message.as_deref()) {
                    ui.label(RichText::new(messages::sign_in(m)).color(color));
                }
            }
        }
        if self.browser.fallback {
            ui.add_space(8.0);
            common::card_frame().show(ui, |ui| {
                ui.label(RichText::new(tr("Sign in manually")).font(theme::strong(14.0)));
                let steps = [
                    tr(PRIVATE_WINDOW_STEP),
                    tr("Press F12, open the Network tab and type \"browse\" in the filter box, then click Home."),
                    tr("Right-click a \"browse\" request, choose Copy, then Copy request headers (Firefox: Raw), and paste them here."),
                ];
                for (i, step) in steps.iter().enumerate() {
                    ui.horizontal_top(|ui| {
                        ui.label(RichText::new(format!("{}.", i + 1)).color(palette::text_dim()).font(theme::strong(theme::size::SECONDARY)));
                        ui.add(egui::Label::new(shortcuts::keys(step)).wrap());
                    });
                }
                ui.add(
                    egui::Label::new(
                        RichText::new(tr(PRIVATE_WINDOW_NOTE)).font(theme::regular(theme::size::CAPTION)).color(palette::text_faint()),
                    )
                    .wrap(),
                );
                ui.add_space(6.0);
                ui.add_enabled_ui(!self.busy, |ui| {
                    if buttons::pill_button(ui, Some(Icon::Copy), tr("Paste browser headers"), true).clicked() {
                        self.headers_open = true;
                    }
                });
            });
        }
        ui.add_space(10.0);
    }

    fn headers_dialog(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let mut close = false;
        let modal = common::dialog(ui.ctx(), "headers-dialog").show(ui.ctx(), |ui| {
            ui.set_width(620.0);
            ui.label(theme::title(tr("Sign in with browser headers"), theme::size::SECTION + 2.0));
            ui.add_space(6.0);
            let steps = [
                tr(PRIVATE_WINDOW_STEP),
                tr("Press F12 to open the developer tools and select the Network tab."),
                tr("Type \"browse\" in the filter box, then click Home or Library on the page."),
                tr("Select a \"browse\" request (POST, status 200)."),
                tr("Chrome / Edge: right-click it, then Copy, then Copy request headers. Firefox: Headers tab, Request headers, Raw, then copy everything."),
                tr("Paste below and press Sign in."),
            ];
            for (i, step) in steps.iter().enumerate() {
                ui.horizontal_top(|ui| {
                    ui.label(RichText::new(format!("{}.", i + 1)).color(palette::text_dim()).font(theme::strong(14.0)));
                    ui.add(egui::Label::new(shortcuts::keys(step)).wrap());
                });
            }
            ui.add(
                egui::Label::new(
                    RichText::new(tr(PRIVATE_WINDOW_NOTE)).font(theme::regular(theme::size::CAPTION)).color(palette::text_faint()),
                )
                .wrap(),
            );
            ui.add_space(8.0);
            egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.headers_text)
                        .hint_text(tr("accept: */*\ncookie: …\nx-goog-authuser: 0\n…"))
                        .char_limit(MAX_HEADERS_CHARS)
                        .desired_rows(9)
                        .desired_width(f32::INFINITY)
                        .font(egui::TextStyle::Monospace),
                );
            });
            ui.add_space(6.0);
            ui.label(
                RichText::new(tr("The headers contain your session cookies. They are sent only to the local Geng-fi service, which stores them encrypted on this PC."))
                    .font(theme::regular(theme::size::CAPTION))
                    .color(palette::text_faint()),
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let ready = !self.busy && self.headers_text.contains(':');
                ui.add_enabled_ui(ready, |ui| {
                    if buttons::pill_button(ui, Some(Icon::Check), tr("Sign in"), true).clicked() {
                        self.busy = true;
                        let text = self.headers_text.clone();
                        cx.net.fetch(move |c| Msg::Auth(c.login_headers(&text)));
                    }
                });
                if buttons::pill_button(ui, None, tr("Cancel"), false).clicked() {
                    close = true;
                }
                if self.busy {
                    ui.add(egui::Spinner::new().color(palette::text_dim()));
                }
            });
        });
        if close || modal.should_close() {
            self.headers_open = false;
        }
    }
}

/// The app's identity: logo, name, tagline and version.
fn about_header(ui: &mut Ui) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(56.0, 56.0), egui::Sense::hover());
        crate::widgets::logo::paint(ui, rect);
        ui.add_space(8.0);
        ui.vertical(|ui| {
            ui.add_space(6.0);
            ui.label(
                RichText::new(gengfi_model::DISPLAY_NAME)
                    .font(theme::display(theme::size::SECTION + 4.0))
                    .color(palette::text()),
            );
            ui.label(
                RichText::new(trf(
                    "{tagline} · version {version}",
                    &[("tagline", tr(gengfi_model::TAGLINE)), ("version", env!("CARGO_PKG_VERSION"))],
                ))
                .font(theme::regular(theme::size::SECONDARY))
                .color(palette::text_dim()),
            );
        });
    });
}

/// Automatic updates from GitHub.
fn updates_card(ui: &mut Ui, cx: &mut Cx<'_>) {
    use crate::updater::{Outcome, UpdateState};
    let on = cx.prefs.auto_update;
    common::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        common::card_title(ui, tr("Updates"));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if buttons::switch(ui, on, tr("Automatic updates")).clicked() {
                cx.emit(Intent::SetAutoUpdate(!on));
            }
            ui.add_space(6.0);
            ui.label(RichText::new(tr("Automatic updates")).color(palette::text()));
        });
        let caption = |ui: &mut Ui, text: &str, color: egui::Color32| {
            ui.add(
                egui::Label::new(RichText::new(text).font(theme::regular(theme::size::CAPTION)).color(color)).wrap(),
            );
        };
        if !on {
            caption(
                ui,
                tr("Off: Geng-fi no longer checks GitHub for new versions. Turn it back on anytime."),
                palette::text_faint(),
            );
            return;
        }
        if cx.update_reenabled {
            caption(ui, tr("Back on. Geng-fi updates itself the next time it starts."), palette::accent());
            return;
        }
        let version = env!("CARGO_PKG_VERSION");
        let (text, color) = match cx.update {
            UpdateState::Idle => (
                trf("Checked each time Geng-fi starts. Version {version}.", &[("version", version)]),
                palette::text_faint(),
            ),
            UpdateState::Done(Outcome::UpToDate) => {
                (trf("Version {version} is the latest.", &[("version", version)]), palette::text_faint())
            }
            UpdateState::Done(Outcome::Installed(v)) => {
                (trf("Updated to version {version}.", &[("version", v)]), palette::accent())
            }
            UpdateState::Done(Outcome::Managed(_)) => (
                trf(
                    "Version {version}, installed with {manager}: update it with \"{command}\".",
                    &[("version", version), ("manager", "Scoop"), ("command", "scoop update geng-fi")],
                ),
                palette::text_faint(),
            ),
            UpdateState::Done(Outcome::Available(v)) => {
                caption(
                    ui,
                    &trf(
                        "Version {version} is out. To update, paste this command in a terminal (the one that installed Geng-fi):",
                        &[("version", v)],
                    ),
                    palette::accent(),
                );
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(crate::updater::INSTALL_COMMAND)
                            .font(egui::FontId::monospace(12.0))
                            .color(palette::text_dim()),
                    );
                    if buttons::pill_button(ui, Some(Icon::Copy), tr("Copy"), false).clicked() {
                        cx.emit(Intent::Copy(crate::updater::INSTALL_COMMAND.to_owned()));
                    }
                });
                return;
            }
            UpdateState::Done(Outcome::Skipped) => (
                trf(
                    "Development build ({version}): updates only apply to geng-fi.exe from GitHub.",
                    &[("version", version)],
                ),
                palette::text_faint(),
            ),
            UpdateState::Failed(e) => {
                (trf("Couldn't update: {error}. Next try at the next start.", &[("error", e)]), palette::text_faint())
            }
        };
        caption(ui, &text, color);
    });
}

/// Theme, accent and sidebar preferences (applied live, persisted in gui.toml).
/// A color picker and a `#RRGGBB` field for any accent color.
fn custom_accent(ui: &mut Ui, cx: &mut Cx<'_>, accent: AccentMode) {
    let current = match accent {
        AccentMode::Custom(rgb) => Some(palette::rgb_color(rgb)),
        _ => None,
    };
    let mut color = current.unwrap_or_else(palette::accent);
    let picked = egui::color_picker::color_edit_button_srgba(ui, &mut color, egui::color_picker::Alpha::Opaque);
    if picked.on_hover_text(tr("Pick any color")).changed() {
        cx.emit(Intent::SetAccent(AccentMode::Custom(u32::from_be_bytes([0, color.r(), color.g(), color.b()]))));
    }
    // The field keeps what is typed until it parses; it shows the color otherwise.
    let id = ui.make_persistent_id("accent-hex");
    let mut text: String = ui.data(|d| d.get_temp(id)).unwrap_or_else(|| palette::to_hex(color));
    let edit = ui.add(egui::TextEdit::singleline(&mut text).desired_width(104.0).char_limit(7).hint_text("#FFFFFF"));
    if edit.changed()
        && let Some(rgb) = palette::parse_hex(&text)
        && text.trim().trim_start_matches('#').len() == 6
    {
        cx.emit(Intent::SetAccent(AccentMode::Custom(rgb)));
    }
    if edit.has_focus() {
        ui.data_mut(|d| d.insert_temp(id, text));
    } else {
        ui.data_mut(|d| d.remove::<String>(id));
    }
}

/// Which picked image a row sets.
#[derive(Clone, Copy, PartialEq)]
enum ImageKind {
    Background,
    Profile,
}

fn background_row(ui: &mut Ui, cx: &mut Cx<'_>, current: Option<&str>) {
    image_row(ui, cx, ImageKind::Background, current);
}

/// A picked image file, shared with the thread of the system file dialog.
type Picked = std::sync::Arc<parking_lot::Mutex<Option<std::path::PathBuf>>>;

/// "Choose an image": a window with a drop zone that also opens the file explorer.
fn image_row(ui: &mut Ui, cx: &mut Cx<'_>, kind: ImageKind, current: Option<&str>) {
    let (salt, stem) = match kind {
        ImageKind::Background => ("background-pick", "background"),
        ImageKind::Profile => ("profile-pick", "profile"),
    };
    let set = |path: Option<String>| match kind {
        ImageKind::Background => Intent::SetBackground(path),
        ImageKind::Profile => Intent::SetProfilePhoto(path),
    };
    let id = ui.make_persistent_id(salt);
    let mut open: bool = ui.data(|d| d.get_temp(id)).unwrap_or(false);
    let mut error: Option<String> = ui.data(|d| d.get_temp(id.with("error")));
    let picked: Picked = ui.data_mut(|d| d.get_temp_mut_or_default::<Picked>(id.with("picked")).clone());
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            if buttons::pill_button(ui, Some(Icon::Add), tr("Choose an image…"), true).clicked() {
                open = true;
                error = None;
            }
            if current.is_some() && buttons::pill_button(ui, None, tr("Remove"), false).clicked() {
                cx.emit(set(None));
            }
        });
        let file = current.map(|path| std::path::Path::new(path).file_name().and_then(|f| f.to_str()).unwrap_or(path));
        let note = match (file, kind) {
            (Some(file), ImageKind::Background) => {
                RichText::new(trf("Showing {file} behind the pages.", &[("file", file)])).color(palette::text_faint())
            }
            (None, ImageKind::Background) => {
                RichText::new(tr("An image behind the pages, softened so the text stays readable."))
                    .color(palette::text_faint())
            }
            (Some(file), ImageKind::Profile) => {
                RichText::new(trf("Your picture: {file}.", &[("file", file)])).color(palette::text_faint())
            }
            (None, ImageKind::Profile) => {
                RichText::new(tr("Your YouTube Music photo, or an image of your choice.")).color(palette::text_faint())
            }
        };
        ui.label(note.font(theme::regular(theme::size::CAPTION)));
    });

    if open {
        // A file dropped anywhere on the window, or chosen in the explorer.
        let dropped = ui
            .input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).find(|p| !p.as_os_str().is_empty()));
        if let Some(path) = dropped.or_else(|| picked.lock().take()) {
            match crate::views::playlist_edit::store_cover(&path, stem) {
                Ok(stored) => {
                    cx.emit(set(Some(stored.display().to_string())));
                    open = false;
                    error = None;
                }
                Err(e) => error = Some(e),
            }
        }
    }
    if open {
        let hovering = ui.input(|i| !i.raw.hovered_files.is_empty());
        let title = match kind {
            ImageKind::Background => tr("Background image"),
            ImageKind::Profile => tr("Profile picture"),
        };
        let modal = common::dialog(ui.ctx(), id.with("modal")).show(ui.ctx(), |ui| {
            ui.set_width(460.0);
            ui.label(theme::title(title, theme::size::SECTION));
            ui.add_space(12.0);
            let (rect, zone) = ui.allocate_exact_size(egui::vec2(460.0, 210.0), egui::Sense::click());
            let lit = hovering || zone.hovered();
            let accent = palette::accent();
            let fill = if lit { accent.gamma_multiply(0.14) } else { palette::current().surface };
            ui.painter().rect_filled(rect, 14.0, fill);
            dashed_border(ui.painter(), rect.shrink(1.0), if lit { accent } else { palette::text_faint() });
            common::paint_icon(
                ui,
                rect.center() - egui::vec2(0.0, 34.0),
                Icon::Add,
                34.0,
                if lit { accent } else { palette::text_dim() },
            );
            ui.painter().text(
                rect.center() + egui::vec2(0.0, 12.0),
                egui::Align2::CENTER_CENTER,
                if hovering { tr("Drop it here") } else { tr("Drag an image here") },
                theme::regular(theme::size::BODY),
                palette::text(),
            );
            ui.painter().text(
                rect.center() + egui::vec2(0.0, 40.0),
                egui::Align2::CENTER_CENTER,
                tr("or click to browse your files (PNG, JPG, WebP)"),
                theme::regular(theme::size::CAPTION),
                palette::text_faint(),
            );
            if zone.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                browse(ui.ctx(), &picked);
            }
            if let Some(e) = &error {
                ui.add_space(8.0);
                ui.add(egui::Label::new(RichText::new(e.as_str()).color(palette::danger())).wrap());
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| buttons::pill_button(ui, None, tr("Cancel"), false).clicked()).inner
        });
        if modal.inner || modal.should_close() {
            open = false;
            error = None;
        }
        // Keep checking for the explorer's answer.
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
    }
    ui.data_mut(|d| {
        d.insert_temp(id, open);
        match error {
            Some(e) => {
                d.insert_temp(id.with("error"), e);
            }
            None => d.remove::<String>(id.with("error")),
        }
    });
}

/// One chip per imported companion: a click picks it, a right click
/// renames or deletes it.
fn imported_companions(ui: &mut Ui, cx: &mut Cx<'_>, prefs: &crate::prefs::GuiPrefs) {
    use crate::widgets::custom_buddy;
    let all = custom_buddy::list();
    let walking = (prefs.buddy == crate::widgets::buddy::Buddy::Custom)
        .then(|| custom_buddy::resolve(prefs.custom_buddy.as_deref()))
        .flatten();
    for companion in &all {
        let selected = walking.as_deref() == Some(companion.slot.as_str());
        let chip = buttons::chip(ui, &companion.name, selected);
        if chip.clicked() && !selected {
            cx.emit(Intent::SetCustomBuddy(companion.slot.clone()));
        }
        chip.context_menu(|ui| {
            if ui.button(tr("Rename")).clicked() {
                let state = (companion.slot.clone(), companion.name.clone());
                ui.data_mut(|d| d.insert_temp(companion_rename_id(), Some(state)));
                ui.close();
            }
            if ui.button(tr("Delete")).clicked() {
                match custom_buddy::remove(&companion.slot) {
                    Ok(()) if selected => {
                        // The next one walks instead, or none is left.
                        match custom_buddy::list().first() {
                            Some(next) => cx.emit(Intent::SetCustomBuddy(next.slot.clone())),
                            None => cx.emit(Intent::SetBuddy(crate::widgets::buddy::Buddy::None)),
                        }
                    }
                    Ok(()) => {}
                    Err(e) => cx.emit(Intent::Toast(e)),
                }
                ui.close();
            }
        });
    }
}

fn companion_rename_id() -> egui::Id {
    egui::Id::unique("companion-rename")
}

/// The window that renames an imported companion, while open.
fn rename_companion(ui: &mut Ui) {
    let id = companion_rename_id();
    let Some((slot, mut name)) = ui.data(|d| d.get_temp::<Option<(String, String)>>(id)).flatten() else { return };
    let mut open = true;
    let modal = common::dialog(ui.ctx(), id.with("modal")).show(ui.ctx(), |ui| {
        ui.set_width(360.0);
        ui.label(theme::title(tr("Rename the companion"), theme::size::SECTION));
        ui.add_space(12.0);
        let field = ui.add(egui::TextEdit::singleline(&mut name).desired_width(f32::INFINITY).char_limit(40));
        if !field.has_focus() && ui.memory(|m| m.focused().is_none()) {
            field.request_focus();
        }
        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let save = buttons::pill_button(ui, None, tr("Save"), true).clicked() || enter;
            let cancel = buttons::pill_button(ui, None, tr("Cancel"), false).clicked();
            (save, cancel)
        })
        .inner
    });
    let (save, cancel) = modal.inner;
    if save {
        let _ = crate::widgets::custom_buddy::rename(&slot, &name);
        open = false;
    }
    if cancel || modal.should_close() {
        open = false;
    }
    let state = open.then_some((slot, name));
    ui.data_mut(|d| d.insert_temp(id, state));
}

/// The "+ Shimeji" card: drop a Shimeji (its folder or shime1.png) or any
/// image, or click to browse. Shown while open.
/// Whether the card is open: one id for the button and the card (they sit
/// in different parts of the page).
fn companion_import_id() -> egui::Id {
    egui::Id::unique("companion-import")
}

fn import_companion(ui: &mut Ui, cx: &mut Cx<'_>) {
    let id = companion_import_id();
    let mut open: bool = ui.data(|d| d.get_temp(id)).unwrap_or(false);
    if !open {
        return;
    }
    let picked: Picked = ui.data_mut(|d| d.get_temp_mut_or_default::<Picked>(id.with("picked")).clone());
    let mut error: Option<String> = ui.data(|d| d.get_temp(id.with("error")));
    let dropped =
        ui.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).find(|p| !p.as_os_str().is_empty()));
    if let Some(path) = dropped.or_else(|| picked.lock().take()) {
        match crate::widgets::custom_buddy::import(&path) {
            Ok(companion) => {
                error = None;
                open = false;
                cx.emit(Intent::SetCustomBuddy(companion.slot));
            }
            Err(e) => error = Some(e),
        }
    }
    if open {
        let hovering = ui.input(|i| !i.raw.hovered_files.is_empty());
        let modal = common::dialog(ui.ctx(), id.with("modal")).show(ui.ctx(), |ui| {
            ui.set_width(460.0);
            ui.label(theme::title(tr("Shimeji companion"), theme::size::SECTION));
            ui.add_space(12.0);
            let (rect, zone) = ui.allocate_exact_size(egui::vec2(460.0, 210.0), egui::Sense::click());
            let lit = hovering || zone.hovered();
            let accent = palette::accent();
            let fill = if lit { accent.gamma_multiply(0.14) } else { palette::current().surface };
            ui.painter().rect_filled(rect, 14.0, fill);
            dashed_border(ui.painter(), rect.shrink(1.0), if lit { accent } else { palette::text_faint() });
            common::paint_icon(
                ui,
                rect.center() - egui::vec2(0.0, 34.0),
                Icon::Add,
                34.0,
                if lit { accent } else { palette::text_dim() },
            );
            ui.painter().text(
                rect.center() + egui::vec2(0.0, 12.0),
                egui::Align2::CENTER_CENTER,
                if hovering { tr("Drop it here") } else { tr("Drag a Shimeji file here") },
                theme::regular(theme::size::BODY),
                palette::text(),
            );
            ui.painter().text(
                rect.center() + egui::vec2(0.0, 40.0),
                egui::Align2::CENTER_CENTER,
                tr("or click to browse your files"),
                theme::regular(theme::size::CAPTION),
                palette::text_faint(),
            );
            if zone.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                browse(ui.ctx(), &picked);
            }
            ui.add_space(8.0);
            ui.add(
                egui::Label::new(
                    RichText::new(tr(
                        "A Shimeji (desktop mascot) found online: unzip it, then drop its folder or its shime1.png here. Any other image works too. Only use characters you are allowed to use.",
                    ))
                    .font(theme::regular(theme::size::CAPTION))
                    .color(palette::text_faint()),
                )
                .wrap(),
            );
            if let Some(e) = &error {
                ui.add_space(8.0);
                ui.add(egui::Label::new(RichText::new(e.as_str()).color(palette::danger())).wrap());
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| buttons::pill_button(ui, None, tr("Cancel"), false).clicked()).inner
        });
        if modal.inner || modal.should_close() {
            open = false;
            error = None;
        }
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
    }
    ui.data_mut(|d| {
        d.insert_temp(id, open);
        match error {
            Some(e) => {
                d.insert_temp(id.with("error"), e);
            }
            None => d.remove::<String>(id.with("error")),
        }
    });
}

/// Opens the system's file explorer to pick an image; the answer lands in `picked`.
fn browse(ctx: &egui::Context, picked: &Picked) {
    let dialog = rfd::FileDialog::new()
        .set_title(tr("Choose an image"))
        .add_filter(tr("Images"), &["png", "jpg", "jpeg", "webp"]);
    let slot = picked.clone();
    let ctx = ctx.clone();
    let run = move || {
        if let Some(path) = dialog.pick_file() {
            *slot.lock() = Some(path);
        }
        ctx.request_repaint();
    };
    // Windows: off the interface thread, so the window keeps drawing.
    // (macOS, used for development, wants its dialogs on the main thread.)
    if cfg!(windows) {
        std::thread::spawn(run);
    } else {
        run();
    }
}

/// A rounded dashed outline around `rect`.
fn dashed_border(painter: &egui::Painter, rect: egui::Rect, color: egui::Color32) {
    let stroke = egui::Stroke::new(1.6, color);
    let r = rect.shrink(14.0);
    let edges = [
        (egui::pos2(r.left(), rect.top()), egui::pos2(r.right(), rect.top())),
        (egui::pos2(r.left(), rect.bottom()), egui::pos2(r.right(), rect.bottom())),
        (egui::pos2(rect.left(), r.top()), egui::pos2(rect.left(), r.bottom())),
        (egui::pos2(rect.right(), r.top()), egui::pos2(rect.right(), r.bottom())),
    ];
    for (a, b) in edges {
        painter.extend(egui::Shape::dashed_line(&[a, b], stroke, 8.0, 6.0));
    }
    for (c, start) in
        [(r.left_top(), 180.0f32), (r.right_top(), 270.0), (r.right_bottom(), 0.0), (r.left_bottom(), 90.0)]
    {
        let pts: Vec<egui::Pos2> = (0..=6)
            .map(|i| {
                let a = (start + 15.0 * i as f32).to_radians();
                c + egui::vec2(a.cos(), a.sin()) * 14.0
            })
            .collect();
        painter.add(egui::Shape::line(pts, stroke));
    }
}

/// App-wide look: interface size, corners, cover, seek bar, ambient glow.
fn look_card(ui: &mut Ui, cx: &mut Cx<'_>) {
    use crate::custom::{Corners, CoverStyle, Density, LyricsSize, Motion, SCALES, SeekShape};
    let prefs = cx.prefs.clone();
    let mut look = prefs.clone();
    common::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        common::card_title(ui, tr("Personalization"));
        ui.add_space(10.0);
        egui::Grid::new("look").num_columns(2).spacing([24.0, 14.0]).show(ui, |ui| {
            ui.label(RichText::new(tr("Interface size")).color(palette::text_dim()));
            ui.horizontal_wrapped(|ui| {
                for s in SCALES {
                    if buttons::chip(ui, &format!("{s} %"), prefs.ui_scale == s).clicked() {
                        look.ui_scale = s;
                    }
                }
            });
            ui.end_row();
            ui.label(RichText::new(tr("Density")).color(palette::text_dim()));
            ui.horizontal_wrapped(|ui| {
                for d in Density::ALL {
                    if buttons::chip(ui, d.label(), prefs.density == d).clicked() {
                        look.density = d;
                    }
                }
            });
            ui.end_row();
            ui.label(RichText::new(tr("Animations")).color(palette::text_dim()));
            ui.horizontal_wrapped(|ui| {
                for m in Motion::ALL {
                    if buttons::chip(ui, m.label(), prefs.motion == m).clicked() {
                        look.motion = m;
                    }
                }
            });
            ui.end_row();
            ui.label(RichText::new(tr("Lyrics")).color(palette::text_dim()));
            ui.horizontal_wrapped(|ui| {
                for s in LyricsSize::ALL {
                    if buttons::chip(ui, s.label(), prefs.lyrics_size == s).clicked() {
                        look.lyrics_size = s;
                    }
                }
                ui.add_space(8.0);
                if buttons::chip(ui, tr("Centered"), prefs.lyrics_center).clicked() {
                    look.lyrics_center = !prefs.lyrics_center;
                }
            });
            ui.end_row();
            ui.label(RichText::new(tr("Corners")).color(palette::text_dim()));
            ui.horizontal_wrapped(|ui| {
                for c in Corners::ALL {
                    if buttons::chip(ui, c.label(), prefs.corners == c).clicked() {
                        look.corners = c;
                    }
                }
            });
            ui.end_row();
            ui.label(RichText::new(tr("Cover of the playing song")).color(palette::text_dim()));
            ui.horizontal_wrapped(|ui| {
                for c in CoverStyle::ALL {
                    if buttons::chip(ui, c.label(), prefs.cover_style == c).clicked() {
                        look.cover_style = c;
                    }
                }
            });
            ui.end_row();
            ui.label(RichText::new(tr("Seek bar")).color(palette::text_dim()));
            ui.horizontal_wrapped(|ui| {
                for s in SeekShape::ALL {
                    if buttons::chip(ui, s.label(), prefs.seek_shape == s).clicked() {
                        look.seek_shape = s;
                    }
                }
            });
            ui.end_row();
            ui.label(RichText::new(tr("Glass look")).color(palette::text_dim()));
            ui.horizontal(|ui| {
                if buttons::switch(ui, prefs.glass, tr("Glass look")).clicked() {
                    look.glass = !prefs.glass;
                }
                ui.add_space(6.0);
                ui.label(
                    RichText::new(tr("Rounded see-through panels over the blurred cover of the song"))
                        .font(theme::regular(theme::size::CAPTION))
                        .color(palette::text_faint()),
                );
            });
            ui.end_row();
            ui.label(RichText::new(tr("Ambient background")).color(palette::text_dim()));
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    if buttons::switch(ui, prefs.ambient, tr("Ambient background")).clicked() {
                        look.ambient = !prefs.ambient;
                    }
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(tr("Tint the page with the colors of the song's cover"))
                            .font(theme::regular(theme::size::CAPTION))
                            .color(palette::text_faint()),
                    );
                });
                ui.label(
                    RichText::new(tr("Not shown while a background image is set."))
                        .font(theme::regular(theme::size::CAPTION))
                        .color(palette::text_faint()),
                );
            });
            ui.end_row();
        });
    });
    if look != prefs {
        cx.emit(Intent::SetLook(Box::new(look)));
    }
}

fn appearance_card(ui: &mut Ui, cx: &mut Cx<'_>) {
    let prefs = cx.prefs.clone();
    common::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        common::card_title(ui, tr("Appearance"));
        ui.add_space(10.0);
        egui::Grid::new("appearance").num_columns(2).spacing(vec2(24.0, 14.0)).show(ui, |ui| {
            ui.label(RichText::new(tr("Language")).color(palette::text_dim()));
            ui.horizontal(|ui| {
                language_picker(ui, cx);
                ui.add_space(6.0);
                ui.label(
                    RichText::new(tr("Automatic follows the language of your computer."))
                        .font(theme::regular(theme::size::CAPTION))
                        .color(palette::text_faint()),
                );
            });
            ui.end_row();

            ui.label(RichText::new(tr("Theme")).color(palette::text_dim()));
            ui.horizontal(|ui| {
                for kind in ThemeKind::ALL {
                    if buttons::chip(ui, kind.label(), prefs.theme == kind).clicked() && prefs.theme != kind {
                        cx.emit(Intent::SetTheme(kind));
                    }
                }
                let custom = matches!(prefs.theme, ThemeKind::Custom(_));
                if buttons::chip(ui, tr("Custom"), custom).clicked() && !custom {
                    // Start from the colors on screen.
                    let p = palette::current();
                    let rgb = |c: egui::Color32| u32::from_be_bytes([0, c.r(), c.g(), c.b()]);
                    let start = CustomTheme { background: rgb(p.bg), panels: rgb(p.panel), text: rgb(p.text) };
                    cx.emit(Intent::SetTheme(ThemeKind::Custom(start)));
                }
                ui.add_space(6.0);
                let hint = match prefs.theme {
                    ThemeKind::TrueBlack => tr("Pure black, for OLED screens"),
                    ThemeKind::Dark => tr("Charcoal surfaces, for LCD screens"),
                    ThemeKind::Light => tr("Light surfaces, dark text"),
                    ThemeKind::Custom(_) => tr("Your own colors"),
                };
                ui.label(RichText::new(hint).font(theme::regular(theme::size::CAPTION)).color(palette::text_faint()));
            });
            ui.end_row();

            if let ThemeKind::Custom(current) = prefs.theme {
                ui.label(RichText::new(tr("Your theme")).color(palette::text_dim()));
                ui.vertical(|ui| {
                    ui.horizontal_wrapped(|ui| {
                        for (name, preset) in CustomTheme::presets() {
                            if buttons::chip(ui, name, current == preset).clicked() && current != preset {
                                cx.emit(Intent::SetTheme(ThemeKind::Custom(preset)));
                            }
                        }
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let mut next = current;
                        let fields: [(&str, &mut u32); 3] = [
                            (tr("Background"), &mut next.background),
                            (tr("Panels"), &mut next.panels),
                            (tr("Text"), &mut next.text),
                        ];
                        for (label, value) in fields {
                            let [_, r, g, b] = value.to_be_bytes();
                            let mut c = egui::Color32::from_rgb(r, g, b);
                            if egui::color_picker::color_edit_button_srgba(
                                ui,
                                &mut c,
                                egui::color_picker::Alpha::Opaque,
                            )
                            .changed()
                            {
                                *value = u32::from_be_bytes([0, c.r(), c.g(), c.b()]);
                            }
                            ui.label(RichText::new(label).color(palette::text_dim()));
                            ui.add_space(12.0);
                        }
                        if next != current {
                            cx.emit(Intent::SetTheme(ThemeKind::Custom(next)));
                        }
                    });
                    ui.label(
                        RichText::new(tr("Pick an accent below. Text is adjusted if it would be hard to read."))
                            .font(theme::regular(theme::size::CAPTION))
                            .color(palette::text_faint()),
                    );
                });
                ui.end_row();
            }

            ui.label(RichText::new(tr("Accent")).color(palette::text_dim()));
            ui.horizontal(|ui| {
                let from_art = prefs.accent == AccentMode::FromArtwork;
                if buttons::chip(ui, AccentMode::FromArtwork.label(), from_art).clicked() && !from_art {
                    cx.emit(Intent::SetAccent(AccentMode::FromArtwork));
                }
                ui.add_space(6.0);
                ui.spacing_mut().item_spacing.x = 2.0;
                for mode in AccentMode::SWATCHES {
                    let color = mode.fixed().unwrap_or(palette::GHOST);
                    if buttons::swatch(ui, color, prefs.accent == mode, mode.label()).clicked() && prefs.accent != mode
                    {
                        cx.emit(Intent::SetAccent(mode));
                    }
                }
                ui.add_space(8.0);
                custom_accent(ui, cx, prefs.accent);
            });
            ui.end_row();

            ui.label(RichText::new(tr("Dynamic theme")).color(palette::text_dim()));
            ui.horizontal(|ui| {
                if buttons::switch(ui, prefs.dynamic_theme, tr("Dynamic theme")).clicked() {
                    cx.emit(Intent::SetDynamicTheme(!prefs.dynamic_theme));
                }
                ui.add_space(6.0);
                ui.label(
                    RichText::new(tr("The whole interface takes the colors of the song's artwork."))
                        .font(theme::regular(theme::size::CAPTION))
                        .color(palette::text_faint()),
                );
            });
            ui.end_row();

            ui.label(RichText::new(tr("Nodding mascot")).color(palette::text_dim()));
            ui.horizontal(|ui| {
                if buttons::switch(ui, prefs.logo_nods, tr("Nodding mascot")).clicked() {
                    cx.emit(Intent::SetLogoNods(!prefs.logo_nods));
                }
                ui.add_space(6.0);
                ui.label(
                    RichText::new(tr("The ghost at the top of the sidebar nods to the beat of the song."))
                        .font(theme::regular(theme::size::CAPTION))
                        .color(palette::text_faint()),
                );
            });
            ui.end_row();

            ui.label(RichText::new(tr("Background")).color(palette::text_dim()));
            background_row(ui, cx, prefs.background_image.as_deref());
            ui.end_row();

            ui.label(RichText::new(tr("Profile picture")).color(palette::text_dim()));
            image_row(ui, cx, ImageKind::Profile, prefs.profile_photo.as_deref());
            ui.end_row();

            ui.label(RichText::new(tr("Seek bar companion")).color(palette::text_dim()));
            ui.vertical(|ui| {
                ui.horizontal_wrapped(|ui| {
                    for b in crate::widgets::buddy::Buddy::ALL {
                        if buttons::chip(ui, b.label(), prefs.buddy == b).clicked() && prefs.buddy != b {
                            cx.emit(Intent::SetBuddy(b));
                        }
                    }
                    imported_companions(ui, cx, &prefs);
                    if buttons::chip_add(ui, tr("Shimeji")).clicked() {
                        ui.data_mut(|d| d.insert_temp(companion_import_id(), true));
                    }
                });
                let hint = if crate::widgets::custom_buddy::list().is_empty() {
                    tr("It walks along the seek bar while the music plays.")
                } else {
                    tr("It walks along the seek bar while the music plays. Right-click an imported one to rename or delete it.")
                };
                ui.label(RichText::new(hint).font(theme::regular(theme::size::CAPTION)).color(palette::text_faint()));
                import_companion(ui, cx);
                rename_companion(ui);
            });
            ui.end_row();

            if cfg!(windows) {
                ui.label(RichText::new(tr("Desktop shortcut")).color(palette::text_dim()));
                ui.horizontal(|ui| {
                    if buttons::pill_button(ui, None, tr("Create"), false).clicked() {
                        cx.emit(Intent::CreateDesktopShortcut);
                    }
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(tr("A Geng-fi icon on the Windows desktop."))
                            .font(theme::regular(theme::size::CAPTION))
                            .color(palette::text_faint()),
                    );
                });
                ui.end_row();
            }

            ui.label(RichText::new(tr("Compact sidebar")).color(palette::text_dim()));
            ui.horizontal(|ui| {
                if buttons::switch(ui, prefs.compact_sidebar, tr("Compact sidebar")).clicked() {
                    cx.emit(Intent::SetCompactSidebar(!prefs.compact_sidebar));
                }
                ui.add_space(6.0);
                ui.label(
                    RichText::new(tr("Icons only. Also automatic when the window is narrow."))
                        .font(theme::regular(theme::size::CAPTION))
                        .color(palette::text_faint()),
                );
            });
            ui.end_row();
        });
    });
}

/// The interface language drop-down ("Automatic" follows the system).
pub fn language_picker(ui: &mut Ui, cx: &mut Cx<'_>) {
    let current = cx.prefs.language;
    let name = |choice: Option<Lang>| match choice {
        Some(lang) => lang.native_name().to_owned(),
        None => trf("Automatic ({language})", &[("language", crate::i18n::system_language().native_name())]),
    };
    let mut choice = current;
    egui::ComboBox::from_id_salt("language").selected_text(name(choice)).width(200.0).show_ui(ui, |ui| {
        for option in std::iter::once(None).chain(Lang::ALL.into_iter().map(Some)) {
            ui.selectable_value(&mut choice, option, name(option));
        }
    });
    if choice != current {
        cx.emit(Intent::SetLanguage(choice));
    }
}

fn copy_row(ui: &mut Ui, cx: &mut Cx<'_>, label: &str, value: &str) {
    ui.horizontal(|ui| {
        common::row_label(ui, label);
        // However long the address is, its button stays in the card.
        let room = ui.available_width() - 48.0;
        ui.scope(|ui| {
            ui.set_max_width(room);
            let value = RichText::new(value).font(egui::TextStyle::Monospace.resolve(ui.style()));
            ui.add(egui::Label::new(value).truncate());
        });
        if !value.is_empty() && buttons::icon_button(ui, Icon::Copy, 12.0, tr("Copy")).clicked() {
            cx.emit(Intent::Copy(value.to_owned()));
        }
    });
}

fn daemon_card(ui: &mut Ui, cx: &mut Cx<'_>, daemon: &DaemonInfo) {
    common::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        common::card_title(ui, tr("Player service"));
        ui.label(
            RichText::new(tr(
                "Addresses for other tools: the overlay for OBS, the remote control page and the API for your scripts.",
            ))
            .color(palette::text_dim()),
        );
        ui.add_space(8.0);
        if buttons::pill_button(ui, Some(Icon::Diagnostics), tr("Diagnostics"), false).clicked() {
            cx.navigate(crate::nav::Route::Diagnostics);
        }
        ui.add_space(8.0);
        copy_row(ui, cx, tr("API base URL"), &daemon.base_url);
        copy_row(ui, cx, tr("Overlay URL"), &daemon.overlay_url);
        copy_row(ui, cx, tr("Remote URL"), &daemon.remote_url);
        if let Some(file) = &daemon.config_file {
            copy_row(ui, cx, tr("Config file"), file);
        }
        ui.add_space(4.0);
        ui.label(
            RichText::new(tr(
                "The overlay and remote URLs contain the access token: share them only with your own devices.",
            ))
            .font(theme::regular(theme::size::CAPTION))
            .color(palette::text_faint()),
        );
    });
}

fn shortcuts_card(ui: &mut Ui, cx: &mut Cx<'_>) {
    common::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        common::card_title(ui, tr("Keyboard shortcuts"));
        ui.add_space(4.0);
        let keys = shortcuts::keys_for(shortcuts::Action::ShowShortcuts);
        ui.label(
            RichText::new(trf("Press {keys} anywhere in the window to see them all.", &[("keys", &keys)]))
                .color(palette::text_dim()),
        );
        ui.add_space(10.0);
        if buttons::pill_button(ui, Some(Icon::Keyboard), tr("Show the keyboard shortcuts"), false).clicked() {
            cx.emit(Intent::ShowShortcuts);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_works_on_this_computer_is_listed() {
        let overlay = Section::here().any(|s| s == Section::Overlay);
        assert_eq!(overlay, cfg!(windows), "the overlay is drawn by Windows");
        assert_eq!(Section::here().count(), Section::ALL.len() - usize::from(!cfg!(windows)));
    }

    #[test]
    fn a_long_address_leaves_its_copy_button_in_the_card() {
        let url = format!("http://127.0.0.1:54838/overlay?token={}", "e598f5c4".repeat(8));
        let mut stage = crate::testing::Stage::new(vec2(520.0, 200.0));
        stage.frame(vec![], &mut |ui, cx| {
            copy_row(ui, cx, "API", "http://127.0.0.1:54838");
            copy_row(ui, cx, "Overlay address", &url);
        });
        let copies: Vec<_> = stage.items.iter().filter(|i| i.label == "Copy").collect();
        assert_eq!(copies.len(), 2);
        assert!(copies.iter().all(|c| c.rect.right() <= 520.0), "{copies:?}");
        assert!((stage.place("API").left() - stage.place("Overlay address").left()).abs() < 3.0);
    }

    #[test]
    fn a_whole_color_code_fits_in_its_field() {
        let mut stage = crate::testing::Stage::new(vec2(600.0, 200.0));
        let mut needed = 0.0;
        stage.frame(vec![], &mut |ui, cx| {
            let font = egui::TextStyle::Body.resolve(ui.style());
            needed = ui.painter().layout_no_wrap("#DDDDDD".into(), font, egui::Color32::WHITE).size().x;
            custom_accent(ui, cx, AccentMode::Custom(0x00DD_DDDD));
        });
        let field = stage.items.iter().find(|i| i.role == egui::Role::TextInput).expect("the field");
        let margins = 2.0 * 14.0;
        assert!(field.rect.width() >= needed + margins, "{} for {needed}", field.rect.width());
    }

    #[test]
    fn sections_start_with_the_account() {
        assert_eq!(Section::ALL[0], Section::Account);
        let labels: std::collections::HashSet<_> = Section::ALL.iter().map(|s| s.label()).collect();
        assert_eq!(labels.len(), Section::ALL.len(), "one chip per card");
    }

    /// Runs one frame (0.1 s after the previous one) of a tall scrolling page
    /// with a card at y = 2000 and returns the scroll offset after it.
    fn frame(ctx: &egui::Context, reveal: &mut Option<Section>) -> f32 {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0))),
            time: Some(ctx.input(|i| i.time) + 0.1),
            ..Default::default()
        };
        let mut offset = 0.0;
        let mut output = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let out = egui::ScrollArea::vertical().id_salt("page").show(ui, |ui| {
                    ui.add_space(2000.0);
                    anchored(ui, reveal, Section::Scrobbling, |ui| {
                        ui.add_space(300.0);
                    });
                    ui.add_space(2000.0);
                });
                offset = out.state.clamped_offset().y;
            });
        });
        output.textures_delta.clear();
        offset
    }

    #[test]
    fn a_revealed_card_scrolls_into_view_once() {
        let ctx = egui::Context::default();
        let mut reveal = None;
        frame(&ctx, &mut reveal);
        assert_eq!(frame(&ctx, &mut reveal), 0.0, "nothing asked");
        reveal = Some(Section::Account);
        frame(&ctx, &mut reveal);
        assert_eq!(reveal, Some(Section::Account), "another card: still pending");
        assert_eq!(frame(&ctx, &mut None), 0.0);
        reveal = Some(Section::Scrobbling);
        frame(&ctx, &mut reveal);
        assert_eq!(reveal, None, "done");
        // The scroll is animated: let it finish.
        let offset = (0..40).map(|_| frame(&ctx, &mut reveal)).last().unwrap_or_default();
        assert!((1900.0..2100.0).contains(&offset), "scrolled to the card, got {offset}");
    }

    /// The "+ Shimeji" button sits in a row the card isn't in: a click on it
    /// must still open the card.
    #[test]
    fn the_shimeji_button_opens_the_card() {
        let ctx = egui::Context::default();
        let mut button = Rect::NOTHING;
        let mut open = false;
        let run = |events: Vec<egui::Event>, button: &mut Rect, open: &mut bool| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0))),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.horizontal_wrapped(|ui| {
                            let r = buttons::chip_add(ui, "Shimeji");
                            *button = r.rect;
                            if r.clicked() {
                                ui.data_mut(|d| d.insert_temp(companion_import_id(), true));
                            }
                        });
                        *open = ui.data(|d| d.get_temp(companion_import_id())).unwrap_or(false);
                    });
                });
            });
            output.textures_delta.clear();
        };
        run(vec![], &mut button, &mut open);
        assert!(!open);
        let at = button.center();
        let press = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        run(vec![egui::Event::PointerMoved(at), press(true)], &mut button, &mut open);
        run(vec![press(false)], &mut button, &mut open);
        assert!(open, "the click opened the card");
    }

    #[test]
    fn paths_are_cleaned() {
        assert_eq!(clean_path("  \"C:\\x\\cookies.txt\" "), PathBuf::from("C:\\x\\cookies.txt"));
        assert_eq!(clean_path("a.txt"), PathBuf::from("a.txt"));
    }

    #[test]
    fn cookie_file_errors() {
        assert!(read_cookies_file(std::path::Path::new("definitely/not/here.txt")).is_err());
        assert!(read_cookies_file(&std::env::temp_dir()).is_err(), "directories are rejected");
    }

    #[test]
    fn browser_login_transitions() {
        let mut page = SettingsPage::default();
        assert!(!page.browser.waiting());
        let waiting = BrowserLoginState {
            state: BrowserLoginPhase::WaitingForUser,
            step: Some(BrowserLoginStep::SignIn),
            browser: Some("Brave".into()),
            ..Default::default()
        };
        page.browser.starting = true;
        assert!(page.apply_browser_login(Ok(waiting.clone())).is_none());
        assert!(page.browser.waiting() && page.browser.next_poll.is_some());
        assert!(!page.browser.harvesting());
        // "Done" -> harvest step: still waiting, still polled.
        page.browser.finishing = true;
        let harvest = BrowserLoginState { step: Some(BrowserLoginStep::Harvest), ..waiting.clone() };
        assert!(page.apply_browser_login(Ok(harvest)).is_none());
        assert!(page.browser.harvesting() && !page.browser.finishing && page.browser.next_poll.is_some());
        // An older daemon without `step` still counts as signing in.
        let legacy = BrowserLoginState { step: None, ..waiting.clone() };
        page.apply_browser_login(Ok(legacy));
        assert!(page.browser.waiting() && !page.browser.harvesting());
        assert!(
            page.apply_browser_login(Err(gengfi_model::GengfiError::network("blip"))).is_none(),
            "poll errors are quiet"
        );
        assert!(page.browser.waiting());
        let done = BrowserLoginState {
            state: BrowserLoginPhase::Done,
            message: Some("Signed in as Ada".into()),
            status: Some(AuthStatus { signed_in: true, ..Default::default() }),
            ..Default::default()
        };
        assert_eq!(page.apply_browser_login(Ok(done.clone())), Some(Ok("Signed in as Ada".into())));
        assert!(!page.browser.waiting() && page.browser.next_poll.is_none());
        assert!(page.auth.ready().is_some_and(|a| a.signed_in));
        // A stale "done" seen on page entry does not toast again.
        assert!(page.apply_browser_login(Ok(done)).is_none());

        // A failed start reveals the manual method.
        let mut page = SettingsPage::default();
        page.browser.starting = true;
        let r = page.apply_browser_login(Err(gengfi_model::GengfiError::unsupported("no browser")));
        assert_eq!(r, Some(Err("no browser".into())));
        assert!(page.browser.fallback && !page.browser.starting);
        // A failed flow too.
        page.apply_browser_login(Ok(waiting));
        page.browser.fallback = false;
        let failed = BrowserLoginState {
            state: BrowserLoginPhase::Failed,
            message: Some("policy".into()),
            ..Default::default()
        };
        assert_eq!(page.apply_browser_login(Ok(failed)), Some(Err("policy".into())));
        assert!(page.browser.fallback);
    }

    #[test]
    fn an_ended_session_is_told_once() {
        let mut page = SettingsPage::default();
        let account = Some(gengfi_model::AccountInfo { name: "Ada".into(), ..Default::default() });
        let signed_in =
            AuthStatus { method: AuthMethod::BrowserHeaders, signed_in: true, account, ..Default::default() };
        let ended = AuthStatus { signed_in: false, expired: true, error: Some("HTTP 401".into()), ..signed_in.clone() };
        assert!(page.apply_auth(Ok(signed_in.clone())).is_none());
        // The event of the automatic check, then the status fetched on page entry.
        assert!(page.set_auth(ended.clone()).is_some_and(|m| m.contains("Sign in again")));
        assert!(page.apply_auth(Ok(ended.clone())).is_none(), "told once");
        assert!(page.set_auth(ended.clone()).is_none());
        assert_eq!(page.account_name(), None);
        // Known at start (GUI opened after the session ended): told too.
        let mut fresh = SettingsPage::default();
        assert!(fresh.apply_auth(Ok(ended.clone())).is_some());
        // Signed in again, then ended again: told again.
        let done =
            BrowserLoginState { state: BrowserLoginPhase::Done, status: Some(signed_in.clone()), ..Default::default() };
        fresh.browser.starting = true;
        fresh.apply_browser_login(Ok(done));
        assert_eq!(fresh.account_name(), Some("Ada"));
        assert!(fresh.set_auth(ended).is_some());
        // A plain signed-out status is not a session that ended.
        assert!(SettingsPage::default().apply_auth(Ok(AuthStatus::default())).is_none());
    }

    #[test]
    fn ended_sessions_are_explained_by_method() {
        let copied = ended_explanation(AuthMethod::BrowserHeaders);
        assert!(copied.contains("renews its cookies"), "{copied}");
        assert_eq!(ended_explanation(AuthMethod::Cookies), copied);
        assert!(ended_explanation(AuthMethod::Browser).contains("signed out of Google"));
        assert!(ended_explanation(AuthMethod::OAuth).contains("no longer accepts"));
        assert_eq!(method_label(AuthMethod::Browser), "browser window");
    }

    #[test]
    fn oauth_poll_transitions() {
        let mut page = SettingsPage::default();
        let code = DeviceCode {
            user_code: "ABC".into(),
            verification_url: "u".into(),
            expires_in_secs: 600,
            interval_secs: 5,
        };
        assert!(page.apply_oauth_start(Ok(code)).is_none());
        assert!(page.oauth.device.is_some());
        assert!(page.apply_oauth_poll(Ok(OAuthPoll::Pending)).is_none());
        assert!(page.oauth.next_poll.is_some());
        let done =
            page.apply_oauth_poll(Ok(OAuthPoll::Done { status: AuthStatus { signed_in: true, ..Default::default() } }));
        assert!(done.is_some());
        assert!(page.oauth.device.is_none());
        assert!(page.auth.ready().is_some_and(|a| a.signed_in));
    }
}
