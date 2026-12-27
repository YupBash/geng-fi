//! "Listen on Geng-fi" links (`gengfi://listen?…`) opened on this PC, wherever
//! they come from: the command line (Windows, Linux), an Apple event (macOS),
//! or a second launch that hands its link to the running one.
//!
//! A link only ever opens a question ([`crate::views::listen_popup`]): nothing
//! plays, and nobody is contacted, before the user answers.

use gengfi_model::listen::ListenLink;
use std::ffi::OsStr;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// Hands a link over to the new version when an update restarts the app.
pub const LINK_ENV: &str = "GENGFI_LINK";

static WAITING: Mutex<Option<ListenLink>> = Mutex::new(None);
static SHOW: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// The link in a command line argument, if it is one.
pub fn from_arg(arg: &OsStr) -> Option<ListenLink> {
    ListenLink::parse(arg.to_str()?)
}

/// A link was opened: kept until the window asks about it.
pub fn opened(link: ListenLink) {
    if let Ok(mut waiting) = WAITING.lock() {
        *waiting = Some(link);
    }
    if let Some(show) = SHOW.get() {
        show();
    }
}

/// The link to ask about, once.
pub fn take() -> Option<ListenLink> {
    WAITING.lock().ok()?.take()
}

/// The link not asked about yet, for the version an update starts.
pub fn waiting() -> Option<String> {
    WAITING.lock().ok()?.as_ref().map(ListenLink::app_url)
}

/// How to bring the window up when a link arrives.
pub fn on_arrival(show: impl Fn() + Send + Sync + 'static) {
    let _ = SHOW.set(Box::new(show));
}

/// Receives links from now on, and has the system send them to this copy.
pub fn listen() {
    gengfi_win::links::on_open(|text| match ListenLink::parse(&text) {
        Some(link) => opened(link),
        None => eprintln!("geng-fi: not a link Geng-fi understands"),
    });
    // Not for a build being worked on: it would take the links of the real one.
    if cfg!(debug_assertions) {
        return;
    }
    std::thread::spawn(|| {
        if let Err(e) = std::env::current_exe().map_err(Into::into).and_then(|exe| gengfi_win::links::register(&exe)) {
            eprintln!("geng-fi: can't open gengfi:// links ({e})");
        }
    });
}

/// Gives the link to the Geng-fi already running, which may still be starting.
pub fn hand_over(link: &ListenLink) {
    for _ in 0..40 {
        let sent = gengfi_model::paths::AppPaths::discover()
            .and_then(|paths| gengfi_client::Client::discover_in(&paths))
            .and_then(|client| client.listen(&link.app_url()));
        if sent.is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_links_are_read_from_the_command_line() {
        let link = from_arg(OsStr::new("gengfi://listen?v=dQw4w9WgXcQ")).expect("a link");
        assert_eq!(link.video_id.unwrap().as_str(), "dQw4w9WgXcQ");
        for other in ["--service", "gengfi://listen?v=../../x", "C:\\song.mp3", ""] {
            assert_eq!(from_arg(OsStr::new(other)), None, "{other}");
        }
    }

    #[test]
    fn a_link_is_asked_about_once() {
        let link = ListenLink::song("dQw4w9WgXcQ").unwrap();
        opened(link.clone());
        assert_eq!(waiting().as_deref(), Some("gengfi://listen?v=dQw4w9WgXcQ"));
        assert_eq!(take(), Some(link));
        assert_eq!((take(), waiting()), (None, None));
    }
}
