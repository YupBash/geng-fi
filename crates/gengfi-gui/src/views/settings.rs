//! Settings: one page of options, each on a line with its switch and a
//! sentence (see [`Form`]). A search field and the list of sections stay at
//! hand beside them (above them in a narrow window). The account comes first:
//! one-click browser sign-in, plus browser headers, cookies.txt and the OAuth
//! device flow as other methods.

use crate::custom::{Corners, CoverStyle, Density, LyricsSize, Motion, SCALES, SeekShape};
use crate::i18n::{Lang, tr, trf};
use crate::messages;
use crate::net::{Msg, Net};
use crate::shortcuts;
use crate::state::Loadable;
use crate::theme::palette::CustomTheme;
use crate::theme::{self, AccentMode, Icon, ThemeKind, palette, space};
use crate::views::{Cx, Intent};
use crate::widgets::form::Form;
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

/// A section of the Settings page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    Account,
    Playback,
    Sound,
    Lyrics,
    Appearance,
    Connections,
    Games,
    Updates,
    Service,
}

impl Section {
    /// Every section, in page order.
    pub const ALL: [Section; 9] = [
        Section::Account,
        Section::Playback,
        Section::Sound,
        Section::Lyrics,
        Section::Appearance,
        Section::Connections,
        Section::Games,
        Section::Updates,
        Section::Service,
    ];

    /// Its title.
    pub fn label(self) -> &'static str {
        match self {
            Section::Account => tr("Account"),
            Section::Playback => tr("Playback"),
            Section::Sound => tr("Sound"),
            Section::Lyrics => tr("Lyrics"),
            Section::Appearance => tr("Appearance"),
            Section::Connections => tr("Connected services"),
            Section::Games => tr("Games"),
            Section::Updates => tr("Updates and privacy"),
            Section::Service => tr("Help and tools"),
        }
    }
}

/// Width of the search field and the list of sections beside the options.
const NAV_WIDTH: f32 = 200.0;
/// They are beside the options in a page wider than this.
const NAV_BESIDE: f32 = 800.0;
/// The options don't stretch further: a switch stays near its text.
const LINES_WIDTH: f32 = 760.0;

/// Draws a section with `add`; when `reveal` asks for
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
    /// Section to scroll to on the next frame.
    reveal: Option<Section>,
    /// What is typed in the search field.
    query: String,
    /// The section at the top of the page, marked in the list.
    current: Option<Section>,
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
        AuthMethod::None => tr("none"),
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
        let mut reveal = self.reveal.take();
        if reveal.is_some() {
            self.query.clear();
        }
        let area = ui.available_rect_before_wrap();
        let beside = area.width() > NAV_BESIDE;
        let left = if beside {
            // It stays on screen while the options scroll.
            let top = area.top().max(ui.clip_rect().top() + space::L);
            let nav = Rect::from_min_max(egui::pos2(area.left(), top), ui.clip_rect().max);
            let nav = nav.with_max_x(area.left() + NAV_WIDTH);
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(nav).id_salt("settings-nav"));
            child.spacing_mut().item_spacing.y = 0.0;
            self.search_field(&mut child, NAV_WIDTH);
            child.add_space(space::M);
            for section in Section::ALL {
                if nav_row(&mut child, section, self.query.is_empty() && self.current == Some(section)) {
                    reveal = Some(section);
                }
            }
            area.left() + NAV_WIDTH + space::XXL
        } else {
            self.search_field(ui, area.width().min(LINES_WIDTH));
            ui.add_space(space::M);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(space::S, space::S);
                for section in Section::ALL {
                    if buttons::chip(ui, section.label(), false).clicked() {
                        reveal = Some(section);
                    }
                }
            });
            ui.add_space(space::XL);
            area.left()
        };
        if reveal.is_some() {
            self.query.clear();
        }
        let lines = Rect::from_min_max(egui::pos2(left, ui.cursor().top()), area.max);
        let lines = lines.with_max_x(lines.right().min(left + LINES_WIDTH));
        ui.scope_builder(egui::UiBuilder::new().max_rect(lines).id_salt("settings-lines"), |ui| {
            let mut form = Form::new(&self.query);
            for section in Section::ALL {
                let top = ui.cursor().top();
                anchored(ui, &mut reveal, section, |ui| {
                    form.section(ui, section.label(), |ui, form| {
                        self.lines_of(section, ui, cx, form, daemon, extensions);
                    });
                });
                if section == Section::Account || top <= ui.clip_rect().top() + 120.0 {
                    self.current = Some(section);
                }
            }
            if form.found() == 0 {
                let text = trf("No setting matches “{query}”.", &[("query", self.query.trim())]);
                ui.label(RichText::new(text).color(palette::text_dim()));
                ui.add_space(space::M);
                if buttons::pill_button(ui, None, tr("Show every setting"), false).clicked() {
                    self.query.clear();
                }
            }
        });
        if self.headers_open {
            self.headers_dialog(ui, cx);
        }
    }

    /// The field that looks for a setting.
    fn search_field(&mut self, ui: &mut Ui, width: f32) {
        ui.scope(|ui| {
            ui.set_max_width(width);
            let response = common::search_field(ui, &mut self.query, tr("Search the settings"), width);
            if response.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.query.clear();
            }
        });
    }

    fn lines_of(
        &mut self,
        section: Section,
        ui: &mut Ui,
        cx: &mut Cx<'_>,
        form: &mut Form,
        daemon: &DaemonInfo,
        extensions: &mut crate::views::extensions::ExtensionsPage,
    ) {
        match section {
            Section::Account => {
                let words = [tr("Account"), tr("Sign in"), tr("Log out"), tr("Other methods")];
                form.block(ui, &words, |ui| self.account(ui, cx));
                let title = tr("Profile picture");
                form.block(ui, &[title, tr("Choose an image…")], |ui| {
                    line_title(ui, title);
                    let photo = cx.prefs.profile_photo.clone();
                    image_row(ui, cx, ImageKind::Profile, photo.as_deref());
                });
            }
            Section::Playback => self.playback.playback(ui, cx, form),
            Section::Sound => self.playback.sound(ui, cx, form),
            Section::Lyrics => self.lyrics(ui, cx, form),
            Section::Appearance => appearance(ui, cx, form),
            Section::Connections => {
                extensions.discord_option(ui, cx, form);
                let words = [tr("Scrobbling"), "Last.fm", "ListenBrainz"];
                form.block(ui, &words, |ui| self.scrobble.show(ui, cx));
            }
            Section::Games => extensions.game_options(ui, cx, form),
            Section::Updates => {
                updates(ui, cx, form);
                extensions.usage_option(ui, cx, form);
            }
            Section::Service => tools(ui, cx, form, daemon),
        }
    }

    fn lyrics(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, form: &mut Form) {
        let prefs = cx.prefs;
        crate::views::playback::synced_lyrics(ui, cx, form);
        let help = tr("Also show the lyrics in the app's language (sent to MyMemory, or DeepL with your key)");
        if form.switch(ui, tr("Translate the lyrics"), help, prefs.lyrics_translate) {
            cx.emit(Intent::SetLyricsTranslate(!prefs.lyrics_translate));
        }
        if form.switch(ui, "Romaji", tr("Japanese also in Latin letters"), prefs.lyrics_romaji) {
            cx.emit(Intent::SetLyricsRomaji(!prefs.lyrics_romaji));
        }
        let mut look = prefs.clone();
        let sizes = LyricsSize::ALL.map(|s| (s, s.label()));
        if let Some(size) = form.choice(ui, tr("Size of the lyrics"), "", &sizes, Some(prefs.lyrics_size)) {
            look.lyrics_size = size;
        }
        if form.switch(ui, tr("Centered lyrics"), "", prefs.lyrics_center) {
            look.lyrics_center = !prefs.lyrics_center;
        }
        set_look(cx, look);
        form.block(ui, &[tr("Lyrics translation"), "DeepL", "MyMemory"], |ui| self.translation.show(ui, cx));
    }

    /// Looks for `query`, as if typed.
    #[cfg(test)]
    pub fn search(&mut self, query: &str) {
        self.query = query.to_owned();
    }

    /// Scrolls to `section` the next time the page is drawn.
    pub fn reveal(&mut self, section: Section) {
        self.reveal = Some(section);
    }

    fn account(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        ui.scope(|ui| {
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

            ui.add_space(space::S);
            let open_oauth = self.oauth.device.is_some();
            egui::CollapsingHeader::new(RichText::new(tr("Other methods")).font(theme::strong(theme::size::LABEL)))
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
                    if buttons::text_link(ui, &url, theme::strong(theme::size::LABEL), palette::text()).clicked() {
                        cx.emit(Intent::OpenUrl(url.clone()));
                    }
                    if buttons::icon_button(ui, Icon::Copy, 12.0, tr("Copy the URL")).clicked() {
                        cx.emit(Intent::Copy(url.clone()));
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(tr("2. Enter the code"));
                    ui.label(RichText::new(&code).font(theme::strong(theme::size::SECTION)).color(palette::text()));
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
            ui.scope(|ui| {
                ui.label(RichText::new(tr("Sign in manually")).font(theme::strong(theme::size::LABEL)));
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
            ui.label(theme::title(tr("Sign in with browser headers"), theme::size::SECTION));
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
                    ui.label(RichText::new(format!("{}.", i + 1)).color(palette::text_dim()).font(theme::strong(theme::size::LABEL)));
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

/// Emits the look choices when they changed.
fn set_look(cx: &mut Cx<'_>, look: crate::prefs::GuiPrefs) {
    if look != *cx.prefs {
        cx.emit(Intent::SetLook(Box::new(look)));
    }
}

/// The title of a [`Form::block`], written as those of the other lines.
fn line_title(ui: &mut Ui, title: &str) {
    ui.label(RichText::new(title).font(theme::strong(theme::size::LABEL)).color(palette::text()));
}

/// One section in the list beside the options; returns `true` when clicked.
fn nav_row(ui: &mut Ui, section: Section, current: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), egui::Sense::click());
    crate::views::sidebar::row_fill(ui, &response, rect, current);
    let lit = current || response.hovered();
    let font = if current { theme::strong(theme::size::LABEL) } else { theme::regular(theme::size::LABEL) };
    let color = if lit { palette::text() } else { palette::text_dim() };
    let at = egui::pos2(rect.left() + space::M, rect.center().y);
    common::paint_elided(ui, at, section.label(), font, color, rect.width() - 2.0 * space::M);
    buttons::speak_toggle(&response, egui::Role::Tab, current, section.label());
    response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// Automatic updates from GitHub.
fn updates(ui: &mut Ui, cx: &mut Cx<'_>, form: &mut Form) {
    let on = cx.prefs.auto_update;
    let help = tr("Looks for a new version on GitHub when Geng-fi starts, and installs it.");
    if form.switch(ui, tr("Automatic updates"), help, on) {
        cx.emit(Intent::SetAutoUpdate(!on));
    }
    form.block(ui, &[tr("Updates"), tr("Version")], |ui| update_state(ui, cx, on));
}

/// The version in use, and what became of the last update.
fn update_state(ui: &mut Ui, cx: &mut Cx<'_>, on: bool) {
    use crate::updater::{Outcome, UpdateState};
    ui.scope(|ui| {
        let caption = |ui: &mut Ui, text: &str, color: egui::Color32| {
            ui.add(
                egui::Label::new(RichText::new(text).font(theme::regular(theme::size::SECONDARY)).color(color)).wrap(),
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
            if buttons::pill_button(ui, Some(Icon::Add), tr("Choose an image…"), false).clicked() {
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
        ui.label(note.font(theme::regular(theme::size::SECONDARY)));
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
            ui.painter().rect_filled(rect, f32::from(theme::RADIUS_DIALOG), fill);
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
            ui.painter().rect_filled(rect, f32::from(theme::RADIUS_DIALOG), fill);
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

/// Language, theme, accent, and everything else about the look.
fn appearance(ui: &mut Ui, cx: &mut Cx<'_>, form: &mut Form) {
    let prefs = cx.prefs;
    let mut look = prefs.clone();
    let help = tr("Automatic follows the language of your computer.");
    form.row(ui, tr("Language"), help, 210.0, |ui| language_picker(ui, cx));
    theme_lines(ui, cx, form);
    accent_line(ui, cx, form);

    let help = tr("The Now playing page takes one calm color from the cover.");
    if form.switch(ui, tr("Color of the cover"), help, prefs.cover_tint) {
        look.cover_tint = !prefs.cover_tint;
    }
    let help = tr("The other pages take it too. Not shown while a background image is set.");
    if form.switch(ui, tr("Color of the cover on every page"), help, prefs.ambient) {
        look.ambient = !prefs.ambient;
    }
    let help = tr("The whole interface takes the colors of the song's artwork.");
    if form.switch(ui, tr("Dynamic theme"), help, prefs.dynamic_theme) {
        cx.emit(Intent::SetDynamicTheme(!prefs.dynamic_theme));
    }
    let help = tr("Rounded see-through panels over the blurred cover of the song");
    if form.switch(ui, tr("Glass look"), help, prefs.glass) {
        look.glass = !prefs.glass;
    }
    let title = tr("Background image");
    form.block(ui, &[title, tr("Choose an image…")], |ui| {
        line_title(ui, title);
        image_row(ui, cx, ImageKind::Background, prefs.background_image.as_deref());
    });

    let sizes = SCALES.map(|s| format!("{s} %"));
    let sizes: Vec<(u16, &str)> = SCALES.into_iter().zip(sizes.iter().map(String::as_str)).collect();
    if let Some(scale) = form.choice(ui, tr("Interface size"), "", &sizes, Some(prefs.ui_scale)) {
        look.ui_scale = scale;
    }
    let options = Density::ALL.map(|d| (d, d.label()));
    if let Some(density) =
        form.choice(ui, tr("Density"), tr("Height of the songs in the lists"), &options, Some(prefs.density))
    {
        look.density = density;
    }
    let options = Corners::ALL.map(|c| (c, c.label()));
    if let Some(corners) = form.choice(ui, tr("Corners"), "", &options, Some(prefs.corners)) {
        look.corners = corners;
    }
    let options = Motion::ALL.map(|m| (m, m.label()));
    let help = tr("Off: nothing slides or fades, and pages change at once.");
    if let Some(motion) = form.choice(ui, tr("Animations"), help, &options, Some(prefs.motion)) {
        look.motion = motion;
    }
    if cfg!(windows) {
        let help = tr(
            "Turn it off if the window doesn't show properly. Close Geng-fi from its tray icon, then open it again.",
        );
        if form.switch(ui, tr("Draw with DirectX"), help, prefs.directx) {
            look.directx = !prefs.directx;
        }
    }
    let options = CoverStyle::ALL.map(|c| (c, c.label()));
    if let Some(style) = form.choice(ui, tr("Cover of the playing song"), "", &options, Some(prefs.cover_style)) {
        look.cover_style = style;
    }
    let options = SeekShape::ALL.map(|s| (s, s.label()));
    if let Some(shape) = form.choice(ui, tr("Seek bar"), "", &options, Some(prefs.seek_shape)) {
        look.seek_shape = shape;
    }
    companion_lines(ui, cx, form);
    let help = tr("The ghost at the top of the sidebar nods to the beat of the song.");
    if form.switch(ui, tr("Nodding mascot"), help, prefs.logo_nods) {
        cx.emit(Intent::SetLogoNods(!prefs.logo_nods));
    }
    let help = tr("Icons only. Also automatic when the window is narrow.");
    if form.switch(ui, tr("Compact sidebar"), help, prefs.compact_sidebar) {
        cx.emit(Intent::SetCompactSidebar(!prefs.compact_sidebar));
    }
    if cfg!(windows) {
        form.row(ui, tr("Desktop shortcut"), tr("A Geng-fi icon on the Windows desktop."), 120.0, |ui| {
            if buttons::pill_button(ui, None, tr("Create"), false).clicked() {
                cx.emit(Intent::CreateDesktopShortcut);
            }
        });
    }
    set_look(cx, look);
}

/// The theme, and the colors of one's own.
fn theme_lines(ui: &mut Ui, cx: &mut Cx<'_>, form: &mut Form) {
    let current = cx.prefs.theme;
    // Any custom theme stands for "Custom", which starts from the colors on screen.
    let custom = match current {
        ThemeKind::Custom(_) => current,
        _ => {
            let p = palette::current();
            let rgb = |c: egui::Color32| u32::from_be_bytes([0, c.r(), c.g(), c.b()]);
            ThemeKind::Custom(CustomTheme { background: rgb(p.bg), panels: rgb(p.panel), text: rgb(p.text) })
        }
    };
    let mut kinds: Vec<_> = ThemeKind::ALL.into_iter().map(|k| (k, k.label())).collect();
    kinds.push((custom, tr("Custom")));
    let hint = match current {
        ThemeKind::TrueBlack => tr("Pure black, for OLED screens"),
        ThemeKind::Dark => tr("Charcoal surfaces, for LCD screens"),
        ThemeKind::Light => tr("Light surfaces, dark text"),
        ThemeKind::Custom(_) => tr("Your own colors"),
    };
    if let Some(kind) = form.choice(ui, tr("Theme"), hint, &kinds, Some(current)) {
        cx.emit(Intent::SetTheme(kind));
    }
    let ThemeKind::Custom(colors) = current else { return };
    let help = tr("Pick an accent below. Text is adjusted if it would be hard to read.");
    let presets = CustomTheme::presets().map(|(name, theme)| (theme, name));
    if let Some(preset) = form.choice(ui, tr("Your theme"), help, &presets, Some(colors)) {
        cx.emit(Intent::SetTheme(ThemeKind::Custom(preset)));
    }
    form.block(ui, &[tr("Your theme"), tr("Background"), tr("Panels"), tr("Text")], |ui| {
        ui.horizontal_wrapped(|ui| {
            let mut next = colors;
            let fields: [(&str, &mut u32); 3] = [
                (tr("Background"), &mut next.background),
                (tr("Panels"), &mut next.panels),
                (tr("Text"), &mut next.text),
            ];
            for (label, value) in fields {
                let [_, r, g, b] = value.to_be_bytes();
                let mut c = egui::Color32::from_rgb(r, g, b);
                let alpha = egui::color_picker::Alpha::Opaque;
                if egui::color_picker::color_edit_button_srgba(ui, &mut c, alpha).changed() {
                    *value = u32::from_be_bytes([0, c.r(), c.g(), c.b()]);
                }
                ui.label(RichText::new(label).color(palette::text_dim()));
                ui.add_space(space::M);
            }
            if next != colors {
                cx.emit(Intent::SetTheme(ThemeKind::Custom(next)));
            }
        });
    });
}

fn accent_line(ui: &mut Ui, cx: &mut Cx<'_>, form: &mut Form) {
    let accent = cx.prefs.accent;
    let title = tr("Accent");
    form.block(ui, &[title, AccentMode::FromArtwork.label()], |ui| {
        line_title(ui, title);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for mode in AccentMode::SWATCHES {
                let color = mode.fixed().unwrap_or(palette::GHOST);
                if buttons::swatch(ui, color, accent == mode, mode.label()).clicked() && accent != mode {
                    cx.emit(Intent::SetAccent(mode));
                }
            }
            ui.add_space(space::S);
            let from_art = accent == AccentMode::FromArtwork;
            if buttons::chip(ui, AccentMode::FromArtwork.label(), from_art).clicked() && !from_art {
                cx.emit(Intent::SetAccent(AccentMode::FromArtwork));
            }
            ui.add_space(space::S);
            ui.spacing_mut().item_spacing.x = space::S;
            custom_accent(ui, cx, accent);
        });
    });
}

/// Who walks along the seek bar.
fn companion_lines(ui: &mut Ui, cx: &mut Cx<'_>, form: &mut Form) {
    use crate::widgets::buddy::Buddy;
    let title = tr("Seek bar companion");
    let hint = if crate::widgets::custom_buddy::list().is_empty() {
        tr("It walks along the seek bar while the music plays.")
    } else {
        tr("It walks along the seek bar while the music plays. Right-click an imported one to rename or delete it.")
    };
    form.block(ui, &[title, hint, tr("Shimeji")], |ui| {
        line_title(ui, title);
        hint_line(ui, hint);
        let prefs = cx.prefs;
        ui.horizontal_wrapped(|ui| {
            for b in Buddy::ALL {
                if buttons::chip(ui, b.label(), prefs.buddy == b).clicked() && prefs.buddy != b {
                    cx.emit(Intent::SetBuddy(b));
                }
            }
            imported_companions(ui, cx, prefs);
            if buttons::chip_add(ui, tr("Shimeji")).clicked() {
                ui.data_mut(|d| d.insert_temp(companion_import_id(), true));
            }
        });
        import_companion(ui, cx);
        rename_companion(ui);
    });
}

/// The sentence of a [`Form::block`].
fn hint_line(ui: &mut Ui, text: &str) {
    let text = RichText::new(text).font(theme::regular(theme::size::SECONDARY)).color(palette::text_dim());
    ui.add(egui::Label::new(text).wrap());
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

/// Shortcuts, extensions, diagnostics, and the addresses for other tools.
fn tools(ui: &mut Ui, cx: &mut Cx<'_>, form: &mut Form, daemon: &DaemonInfo) {
    let keys = shortcuts::keys_for(shortcuts::Action::ShowShortcuts);
    let help = trf("Press {keys} anywhere in the window to see them all.", &[("keys", &keys)]);
    form.row(ui, tr("Keyboard shortcuts"), &help, 120.0, |ui| {
        if buttons::pill_button(ui, None, tr("Show"), false).clicked() {
            cx.emit(Intent::ShowShortcuts);
        }
    });
    let help = tr("The details of the Game companion, OBS, Discord and offline playlists");
    form.row(ui, tr("Extensions"), help, 120.0, |ui| {
        if buttons::pill_button(ui, None, tr("Open"), false).clicked() {
            cx.navigate(crate::nav::Route::Extensions);
        }
    });
    let help = tr("Memory, sound, connection and logs, for when something goes wrong");
    form.row(ui, tr("Diagnostics"), help, 120.0, |ui| {
        if buttons::pill_button(ui, None, tr("Open"), false).clicked() {
            cx.navigate(crate::nav::Route::Diagnostics);
        }
    });
    let title = tr("Addresses for other tools");
    form.block(ui, &[title, "OBS", "API", tr("Overlay URL"), tr("Remote URL"), tr("Config file")], |ui| {
        line_title(ui, title);
        hint_line(ui, tr("The overlay for OBS, the remote control page and the API for your scripts. The overlay and remote URLs contain the access token: share them only with your own devices."));
        copy_row(ui, cx, tr("API base URL"), &daemon.base_url);
        copy_row(ui, cx, tr("Overlay URL"), &daemon.overlay_url);
        copy_row(ui, cx, tr("Remote URL"), &daemon.remote_url);
        if let Some(file) = &daemon.config_file {
            copy_row(ui, cx, tr("Config file"), file);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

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
                    anchored(ui, reveal, Section::Connections, |ui| {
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
        reveal = Some(Section::Connections);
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
