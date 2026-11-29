//! Settings: account (browser headers, cookies.txt, OAuth device flow,
//! logout), daemon connection info and keyboard shortcuts.

use crate::net::{Msg, Net};
use crate::shortcuts;
use crate::state::Loadable;
use crate::theme::{self, Icon, palette};
use crate::views::{Cx, Intent};
use crate::widgets::{buttons, common};
use egui::{Id, Modal, RichText, Ui, vec2};
use legato_model::service::{AuthMethod, AuthStatus, DeviceCode, OAuthPoll};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Largest cookies.txt accepted.
const MAX_COOKIES_FILE: u64 = 4 * 1024 * 1024;
const MAX_HEADERS_CHARS: usize = 128 * 1024;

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

/// Settings page state.
#[derive(Debug, Default)]
pub struct SettingsPage {
    pub auth: Loadable<AuthStatus>,
    headers_open: bool,
    headers_text: String,
    cookies_path: String,
    oauth: OAuthFlow,
    busy: bool,
}

/// Reads a cookies.txt file with a size limit.
pub fn read_cookies_file(path: &std::path::Path) -> legato_model::Result<String> {
    let meta = std::fs::metadata(path).map_err(|e| legato_model::LegatoError::io(format!("{}: {e}", path.display())))?;
    if !meta.is_file() {
        return Err(legato_model::LegatoError::invalid(format!("{} is not a file", path.display())));
    }
    if meta.len() > MAX_COOKIES_FILE {
        return Err(legato_model::LegatoError::invalid("cookies file is too large (max 4 MB)"));
    }
    std::fs::read_to_string(path).map_err(|e| legato_model::LegatoError::io(format!("{}: {e}", path.display())))
}

/// Normalises a path typed or pasted by the user (quotes from "Copy as path").
pub fn clean_path(input: &str) -> PathBuf {
    PathBuf::from(input.trim().trim_matches('"').trim())
}

impl SettingsPage {
    /// Fetches the account status (on page entry / auth events).
    pub fn refresh_auth(&mut self, net: &Net) {
        if self.auth.ready().is_none() {
            self.auth = Loadable::Loading;
        }
        net.fetch(|c| Msg::Auth(c.auth_status()));
    }

    /// Applies an account status response (login, logout, refresh).
    pub fn apply_auth(&mut self, result: legato_model::Result<AuthStatus>) -> Option<String> {
        self.busy = false;
        match result {
            Ok(status) => {
                let signed_in = status.signed_in;
                self.auth = Loadable::Ready(status);
                if signed_in {
                    self.headers_open = false;
                    self.headers_text.clear();
                }
                None
            }
            Err(e) => {
                if self.auth.ready().is_none() {
                    self.auth = Loadable::Failed(e.message.clone());
                }
                Some(e.message)
            }
        }
    }

    /// The `AuthChanged` event carries the new status.
    pub fn set_auth(&mut self, status: AuthStatus) {
        self.auth = Loadable::Ready(status);
    }

    /// Applies the OAuth start response.
    pub fn apply_oauth_start(&mut self, result: legato_model::Result<DeviceCode>) -> Option<String> {
        self.busy = false;
        match result {
            Ok(code) => {
                let now = Instant::now();
                self.oauth.next_poll = Some(now + Duration::from_secs(code.interval_secs.max(2)));
                self.oauth.started = Some(now);
                self.oauth.device = Some(code);
                None
            }
            Err(e) => Some(e.message),
        }
    }

    /// Applies an OAuth poll response; returns a toast message when finished.
    pub fn apply_oauth_poll(&mut self, result: legato_model::Result<OAuthPoll>) -> Option<String> {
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
                self.auth = Loadable::Ready(status);
                Some("Signed in with Google".into())
            }
            Ok(OAuthPoll::Expired) => {
                self.oauth.device = None;
                Some("The sign-in code expired, start again".into())
            }
            Ok(OAuthPoll::Denied) => {
                self.oauth.device = None;
                Some("Sign-in was denied".into())
            }
            Err(e) => {
                self.oauth.next_poll = Some(Instant::now() + Duration::from_secs(interval * 2));
                Some(e.message)
            }
        }
    }

    /// Esc closes the headers dialog. Returns `true` if handled.
    pub fn escape(&mut self) -> bool {
        std::mem::replace(&mut self.headers_open, false)
    }

    /// `true` while a modal dialog is open (page shortcuts are suspended).
    pub fn dialog_open(&self) -> bool {
        self.headers_open
    }

    /// Display name of the signed-in account.
    pub fn account_name(&self) -> Option<&str> {
        self.auth.ready().filter(|a| a.signed_in).and_then(|a| a.account.as_ref()).map(|a| a.name.as_str())
    }

    fn poll_oauth(&mut self, ui: &Ui, net: &Net) {
        let Some(device) = &self.oauth.device else { return };
        let now = Instant::now();
        let expired = self.oauth.started.is_some_and(|s| now.duration_since(s) > Duration::from_secs(device.expires_in_secs.max(60)));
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

    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, daemon: &DaemonInfo) {
        self.poll_oauth(ui, cx.net);
        common::page_title(ui, "Settings", None);
        self.account_card(ui, cx);
        ui.add_space(theme::GAP);
        daemon_card(ui, cx, daemon);
        ui.add_space(theme::GAP);
        shortcuts_card(ui);
        if self.headers_open {
            self.headers_dialog(ui, cx);
        }
    }

    fn account_card(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        common::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Account").font(theme::strong(18.0)));
            ui.add_space(8.0);
            match &self.auth {
                Loadable::Ready(status) => {
                    let method = match status.method {
                        AuthMethod::None => "anonymous",
                        AuthMethod::BrowserHeaders => "browser headers",
                        AuthMethod::Cookies => "cookies.txt",
                        AuthMethod::OAuth => "OAuth",
                    };
                    if status.signed_in {
                        let name = status.account.as_ref().map_or("your account", |a| a.name.as_str());
                        let handle = status.account.as_ref().and_then(|a| a.handle.as_deref()).unwrap_or("");
                        ui.label(RichText::new(format!("Logged in as {name} {handle}")).color(palette::SUCCESS));
                        ui.label(RichText::new(format!("Method: {method}")).color(palette::TEXT_DIM));
                    } else {
                        ui.label(RichText::new("Not signed in: only the public catalog is available.").color(palette::TEXT_DIM));
                    }
                    if let Some(err) = &status.error {
                        ui.label(RichText::new(err).color(palette::DANGER));
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.add_enabled_ui(!self.busy, |ui| {
                            if buttons::pill_button(ui, Some(Icon::Copy), "Paste browser headers", !status.signed_in).clicked() {
                                self.headers_open = true;
                            }
                            if status.signed_in && buttons::pill_button(ui, Some(Icon::Refresh), "Check", false).clicked() {
                                self.busy = true;
                                cx.net.fetch(|c| Msg::Auth(c.auth_refresh()));
                            }
                            if status.signed_in && buttons::pill_button(ui, Some(Icon::Close), "Log out", false).clicked() {
                                self.busy = true;
                                cx.net.fetch(|c| {
                                    Msg::Auth(c.logout().and_then(|()| c.auth_status()))
                                });
                            }
                        });
                    });
                }
                Loadable::Failed(e) => {
                    ui.label(RichText::new(format!("Cannot read the account status: {e}")).color(palette::DANGER));
                    if ui.button("Retry").clicked() {
                        self.refresh_auth(cx.net);
                    }
                }
                _ => {
                    ui.add(egui::Spinner::new().color(palette::ACCENT));
                }
            }

            ui.add_space(14.0);
            ui.separator();
            ui.add_space(8.0);
            ui.label(RichText::new("Import a cookies.txt file").font(theme::strong(14.5)));
            ui.label(RichText::new("Netscape format, exported from music.youtube.com with a browser extension.").color(palette::TEXT_DIM));
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.cookies_path).hint_text("C:\\Users\\you\\Downloads\\cookies.txt").desired_width(420.0));
                let enabled = !self.busy && !self.cookies_path.trim().is_empty();
                if ui.add_enabled(enabled, egui::Button::new("Import")).clicked() {
                    self.busy = true;
                    let path = clean_path(&self.cookies_path);
                    cx.net.fetch(move |c| Msg::Auth(read_cookies_file(&path).and_then(|text| c.login_cookies(&text))));
                }
            });

            ui.add_space(14.0);
            ui.separator();
            ui.add_space(8.0);
            ui.label(RichText::new("Sign in with Google (OAuth device flow)").font(theme::strong(14.5)));
            ui.label(
                RichText::new("Requires your own Google Cloud OAuth client of type \"TVs and Limited Input devices\".")
                    .color(palette::TEXT_DIM),
            );
            match &self.oauth.device {
                Some(device) => {
                    let (code, url) = (device.user_code.clone(), device.verification_url.clone());
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label("1. Open");
                        if buttons::text_link(ui, &url, theme::strong(14.0), palette::ACCENT).clicked() {
                            cx.emit(Intent::OpenUrl(url.clone()));
                        }
                        if buttons::icon_button(ui, Icon::Copy, 12.0, "Copy the URL").clicked() {
                            cx.emit(Intent::Copy(url.clone()));
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("2. Enter the code");
                        ui.label(RichText::new(&code).font(theme::strong(22.0)).color(palette::ACCENT));
                        if buttons::icon_button(ui, Icon::Copy, 12.0, "Copy the code").clicked() {
                            cx.emit(Intent::Copy(code.clone()));
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(14.0).color(palette::ACCENT));
                        ui.label(RichText::new("Waiting for approval…").color(palette::TEXT_DIM));
                        if ui.button("Cancel").clicked() {
                            self.oauth.device = None;
                        }
                    });
                }
                None => {
                    egui::Grid::new("oauth-grid").num_columns(2).spacing(vec2(10.0, 6.0)).show(ui, |ui| {
                        ui.label("Client ID");
                        ui.add(egui::TextEdit::singleline(&mut self.oauth.client_id).desired_width(360.0));
                        ui.end_row();
                        ui.label("Client secret");
                        ui.add(egui::TextEdit::singleline(&mut self.oauth.client_secret).password(true).desired_width(360.0));
                        ui.end_row();
                    });
                    let ready = !self.busy && !self.oauth.client_id.trim().is_empty() && !self.oauth.client_secret.trim().is_empty();
                    if ui.add_enabled(ready, egui::Button::new("Get a sign-in code")).clicked() {
                        self.busy = true;
                        let (id, secret) = (self.oauth.client_id.trim().to_owned(), self.oauth.client_secret.trim().to_owned());
                        cx.net.fetch(move |c| Msg::OAuthStarted(c.oauth_start(&id, &secret)));
                    }
                }
            }
        });
    }

    fn headers_dialog(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let mut close = false;
        let modal = Modal::new(Id::unique("headers-dialog")).show(ui.ctx(), |ui| {
            ui.set_width(620.0);
            ui.label(RichText::new("Sign in with browser headers").font(theme::strong(20.0)));
            ui.add_space(6.0);
            let steps = [
                "Open https://music.youtube.com in Chrome, Edge or Firefox and sign in.",
                "Press F12 to open the developer tools and select the Network tab.",
                "Type \"browse\" in the filter box, then click Home or Library on the page.",
                "Select a \"browse\" request (POST, status 200).",
                "Chrome / Edge: right-click it → Copy → Copy request headers.  Firefox: Headers tab → Request headers → Raw → copy everything.",
                "Paste below and press Sign in.",
            ];
            for (i, step) in steps.iter().enumerate() {
                ui.horizontal_top(|ui| {
                    ui.label(RichText::new(format!("{}.", i + 1)).color(palette::ACCENT).font(theme::strong(14.0)));
                    ui.add(egui::Label::new(*step).wrap());
                });
            }
            ui.add_space(8.0);
            egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.headers_text)
                        .hint_text("accept: */*\ncookie: …\nx-goog-authuser: 0\n…")
                        .char_limit(MAX_HEADERS_CHARS)
                        .desired_rows(9)
                        .desired_width(f32::INFINITY)
                        .font(egui::TextStyle::Monospace),
                );
            });
            ui.add_space(6.0);
            ui.label(
                RichText::new("The headers contain your session cookies. They are sent only to the local Legato daemon, which stores them encrypted on this PC.")
                    .font(theme::regular(12.0))
                    .color(palette::TEXT_FAINT),
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let ready = !self.busy && self.headers_text.contains(':');
                ui.add_enabled_ui(ready, |ui| {
                    if buttons::pill_button(ui, Some(Icon::Check), "Sign in", true).clicked() {
                        self.busy = true;
                        let text = self.headers_text.clone();
                        cx.net.fetch(move |c| Msg::Auth(c.login_headers(&text)));
                    }
                });
                if buttons::pill_button(ui, None, "Cancel", false).clicked() {
                    close = true;
                }
                if self.busy {
                    ui.add(egui::Spinner::new().color(palette::ACCENT));
                }
            });
        });
        if close || modal.should_close() {
            self.headers_open = false;
        }
    }
}

fn copy_row(ui: &mut Ui, cx: &mut Cx<'_>, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.add_sized(vec2(130.0, 22.0), egui::Label::new(RichText::new(label).color(palette::TEXT_DIM)));
        ui.add(egui::Label::new(RichText::new(value).font(egui::TextStyle::Monospace.resolve(ui.style()))).truncate());
        if !value.is_empty() && buttons::icon_button(ui, Icon::Copy, 12.0, "Copy").clicked() {
            cx.emit(Intent::Copy(value.to_owned()));
        }
    });
}

fn daemon_card(ui: &mut Ui, cx: &mut Cx<'_>, daemon: &DaemonInfo) {
    common::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new("Daemon").font(theme::strong(18.0)));
        ui.label(
            RichText::new("Legato plays through a background service (legatod); this window is only a remote control.")
                .color(palette::TEXT_DIM),
        );
        ui.add_space(8.0);
        copy_row(ui, cx, "API base URL", &daemon.base_url);
        copy_row(ui, cx, "Overlay URL", &daemon.overlay_url);
        copy_row(ui, cx, "Remote URL", &daemon.remote_url);
        copy_row(ui, cx, "Config file", daemon.config_file.as_deref().unwrap_or("unknown"));
        ui.add_space(4.0);
        ui.label(
            RichText::new("The overlay and remote URLs contain the access token: share them only with your own devices.")
                .font(theme::regular(12.0))
                .color(palette::TEXT_FAINT),
        );
    });
}

fn shortcuts_card(ui: &mut Ui) {
    common::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new(Icon::Keyboard.glyph()).font(theme::icon_font(16.0)).color(palette::ACCENT));
            ui.label(RichText::new("Keyboard shortcuts").font(theme::strong(18.0)));
        });
        ui.add_space(8.0);
        egui::Grid::new("shortcuts").num_columns(2).spacing(vec2(28.0, 8.0)).show(ui, |ui| {
            for (keys, what) in shortcuts::HELP {
                ui.label(RichText::new(*keys).font(egui::TextStyle::Monospace.resolve(ui.style())).color(palette::TEXT));
                ui.label(RichText::new(*what).color(palette::TEXT_DIM));
                ui.end_row();
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn oauth_poll_transitions() {
        let mut page = SettingsPage::default();
        let code = DeviceCode { user_code: "ABC".into(), verification_url: "u".into(), expires_in_secs: 600, interval_secs: 5 };
        assert!(page.apply_oauth_start(Ok(code)).is_none());
        assert!(page.oauth.device.is_some());
        assert!(page.apply_oauth_poll(Ok(OAuthPoll::Pending)).is_none());
        assert!(page.oauth.next_poll.is_some());
        let done = page.apply_oauth_poll(Ok(OAuthPoll::Done { status: AuthStatus { signed_in: true, ..Default::default() } }));
        assert!(done.is_some());
        assert!(page.oauth.device.is_none());
        assert!(page.auth.ready().is_some_and(|a| a.signed_in));
    }
}
