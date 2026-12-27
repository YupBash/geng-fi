//! What the player service says, in the user's words. Its notices and errors
//! are English and written for a log: the window shows a clear sentence
//! instead, with what to do about it when there is something to do.

use crate::i18n::{Lang, current, tr_in, trf_in};
use crate::n_;
use gengfi_model::{ErrorKind, GengfiError};

/// The notices of the player service, as it writes them.
const NOTICES: &[&str] = &[
    n_!("Queue shuffled"),
    n_!("Queue is full: added {added} of {wanted} tracks"),
    n_!("Added {added} track to the queue"),
    n_!("Added {added} tracks to the queue"),
    n_!("Playback stopped after repeated errors"),
    n_!("End of the queue"),
    n_!("Audio output: {name}"),
    n_!("Sleep timer: playback paused"),
    n_!("Every track here is blocked"),
    n_!("Blocked {label}"),
];

/// Errors of our own crates, by a part of their text: what the window says.
const OWN_ERRORS: &[(&str, &str)] = &[
    ("cannot reach the Geng-fi daemon", n_!("Can't reach the player service")),
    ("Geng-fi daemon not running", n_!("Can't reach the player service")),
    ("nothing playable was found", n_!("There's nothing to play here.")),
    ("nothing is playing", n_!("Nothing playing")),
    ("no audio output device", n_!("No sound output was found. Plug in or turn on headphones or speakers.")),
    (
        "a local file is not on YouTube Music",
        n_!("This song is a file on this computer: YouTube Music doesn't have it."),
    ),
    ("this file is no longer in the library", n_!("This file isn't in your folders anymore.")),
    ("was moved or deleted", n_!("This file was moved or deleted.")),
    ("the room's host manages the music", n_!("The host manages the music in this room.")),
    ("engine is busy", n_!("The player is busy. Try again in a moment.")),
];

/// The steps and ends of signing in with a browser, as the service writes them.
const SIGN_IN_STEPS: &[&str] = &[
    n_!("Closing the {browser} window…"),
    n_!("Close the {browser} window to continue."),
    n_!("Signed in, closing the window…"),
    n_!("Reading your session…"),
    n_!("Signed in, checking the account…"),
    n_!("Signed in as {account}"),
    n_!("Sign-in cancelled"),
    n_!("The sign-in timed out (10 minutes): start again"),
];

/// Why signing in failed, by a part of the text.
const SIGN_IN_ERRORS: &[(&str, &str)] = &[
    (
        "You did not finish signing in",
        n_!(
            "The sign-in wasn't finished. Try again, and wait until YouTube Music has loaded before closing the window."
        ),
    ),
    (
        "closed right after starting (is it blocked by a policy?)",
        n_!("The browser closed as soon as it opened. Close all its windows and try again, or sign in manually."),
    ),
    (
        "No supported browser found",
        n_!(
            "No compatible browser was found. Install Google Chrome, Microsoft Edge, Brave, Vivaldi, Opera or Chromium (Safari and Firefox don't work for this), or sign in manually."
        ),
    ),
    (
        "did not recognize these credentials",
        n_!("YouTube Music doesn't recognise this session: it was signed out or has expired. Sign in again."),
    ),
    (
        "closed right after starting in the background",
        n_!("The browser closed as soon as it opened. Close all its windows and try again, or sign in manually."),
    ),
    (
        "did not open its DevTools endpoint",
        n_!(
            "This browser doesn't let Geng-fi read the sign-in (a company or school rule may block it). Sign in manually instead."
        ),
    ),
    (
        "no Cookie header found",
        n_!("These headers have no Cookie line. Copy the ones of a music.youtube.com request while signed in."),
    ),
    (
        "the cookies contain neither SAPISID",
        n_!("These cookies don't come from a signed-in session. Sign in on music.youtube.com, then copy them again."),
    ),
    (
        "no valid youtube.com cookies found",
        n_!("These cookies don't come from a signed-in session. Sign in on music.youtube.com, then copy them again."),
    ),
];

/// Why YouTube refuses a song, by words of its (English) answer, the most
/// telling ones first.
const REFUSALS: &[(&str, &str)] = &[
    ("bot check", n_!("YouTube is checking that Geng-fi isn't a robot. Wait a few minutes, then try again.")),
    ("age-restricted", n_!("{title} is age-restricted: YouTube doesn't let Geng-fi play it.")),
    ("your country", n_!("{title} isn't available in your country.")),
    ("Premium", n_!("{title} is reserved for YouTube Premium members.")),
    ("private", n_!("{title} is a private video.")),
    ("removed", n_!("{title} is no longer on YouTube.")),
    ("terminated", n_!("{title} is no longer on YouTube.")),
    ("no longer available", n_!("{title} is no longer on YouTube.")),
    ("unavailable", n_!("{title} isn't available on YouTube.")),
    ("not available", n_!("{title} isn't available on YouTube.")),
];

/// The sentence for a text that contains one of `known`.
fn find(known: &[(&'static str, &'static str)], text: &str) -> Option<&'static str> {
    known.iter().find(|(part, _)| text.contains(part)).map(|(_, said)| *said)
}

/// The `{name}` values of a text written from `template`.
fn values<'a>(template: &'a str, text: &'a str) -> Option<Vec<(&'a str, &'a str)>> {
    let mut parts = template.split('{');
    let mut rest = text.strip_prefix(parts.next()?)?;
    let mut values = Vec::new();
    for part in parts {
        let (name, after) = part.split_once('}')?;
        let (value, left) = if after.is_empty() { (rest, "") } else { rest.split_once(after)? };
        values.push((name, value));
        rest = left;
    }
    rest.is_empty().then_some(values)
}

/// The translation of a text written from one of `templates`.
fn fill(lang: Lang, templates: &[&str], text: &str) -> Option<String> {
    templates.iter().find_map(|template| Some(trf_in(lang, template, &values(template, text)?)))
}

/// A notice of the player service in the user's language. Scripts write
/// their own: shown as they are.
pub fn notice(text: &str) -> String {
    notice_in(current(), text)
}

fn notice_in(lang: Lang, text: &str) -> String {
    fill(lang, NOTICES, text).unwrap_or_else(|| text.to_owned())
}

/// An error as a sentence.
pub fn error(e: &GengfiError) -> String {
    error_in(current(), e)
}

fn error_in(lang: Lang, e: &GengfiError) -> String {
    if let Some(said) = find(OWN_ERRORS, &e.message) {
        return tr_in(lang, said).to_owned();
    }
    let said = match e.kind {
        ErrorKind::Network => n_!("Can't reach YouTube Music. Check your Internet connection, then try again."),
        ErrorKind::Auth => n_!("You're not signed in. Sign in from Settings, then retry."),
        ErrorKind::RateLimited => {
            n_!("YouTube Music is limiting requests for now. Wait a few minutes, then try again.")
        }
        ErrorKind::Http => n_!("YouTube Music has a problem on its side. Try again in a moment."),
        ErrorKind::Parse => {
            n_!("YouTube Music sent something Geng-fi doesn't understand. Try again later, or update Geng-fi.")
        }
        ErrorKind::StreamExpired => n_!("YouTube stopped sending this song. Try again in a moment."),
        ErrorKind::Io => n_!("A file can't be read or written: {detail}"),
        ErrorKind::Audio => n_!("The sound stopped because of a problem: {detail}"),
        ErrorKind::Internal => n_!("Geng-fi ran into a problem: {detail}"),
        // YouTube's own words, in the user's language, or what the user typed.
        ErrorKind::NotFound
        | ErrorKind::Unavailable
        | ErrorKind::Unsupported
        | ErrorKind::InvalidInput
        | ErrorKind::Cancelled => return e.message.clone(),
    };
    trf_in(lang, said, &[("detail", &e.message)])
}

/// Why a song doesn't play (`title` when it's known).
pub fn playback_error(e: &GengfiError, title: Option<&str>) -> String {
    playback_error_in(current(), e, title)
}

fn playback_error_in(lang: Lang, e: &GengfiError, title: Option<&str>) -> String {
    let said = match e.kind {
        _ if find(OWN_ERRORS, &e.message).is_some() => return error_in(lang, e),
        ErrorKind::NotFound | ErrorKind::Unavailable => {
            find(REFUSALS, &e.message).unwrap_or(n_!("{title} can't be played: YouTube refuses it."))
        }
        ErrorKind::Unsupported => n_!("{title} is in a format Geng-fi can't play."),
        _ => return error_in(lang, e),
    };
    let song = match title {
        Some(title) => trf_in(lang, n_!("“{title}”"), &[("title", title)]),
        None => tr_in(lang, n_!("This song")).to_owned(),
    };
    trf_in(lang, said, &[("title", &song)])
}

/// Where signing in stands or why it failed, from the text of the service.
pub fn sign_in(text: &str) -> String {
    sign_in_in(current(), text)
}

fn sign_in_in(lang: Lang, text: &str) -> String {
    match find(SIGN_IN_ERRORS, text) {
        Some(said) => tr_in(lang, said).to_owned(),
        None => fill(lang, SIGN_IN_STEPS, text).unwrap_or_else(|| text.to_owned()),
    }
}

/// Why signing in failed.
pub fn sign_in_error(e: &GengfiError) -> String {
    let said = sign_in(&e.message);
    // An account that is refused: "you're not signed in" would say nothing.
    if said != e.message || e.kind == ErrorKind::Auth { said } else { error(e) }
}

/// Why the account of an earlier sign-in couldn't be checked.
pub fn account_error(text: &str) -> String {
    let said = sign_in(text);
    if said == text {
        trf_in(current(), n_!("The account couldn't be checked: {detail}"), &[("detail", text)])
    } else {
        said
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_model::ErrorKind;
    use std::path::Path;

    fn fr(e: GengfiError) -> String {
        error_in(Lang::Fr, &e)
    }

    #[test]
    fn notices_are_translated() {
        let fr = |text| notice_in(Lang::Fr, text);
        assert_eq!(fr("Queue shuffled"), "File d'attente mélangée");
        assert_eq!(fr("Added 1 track to the queue"), "1 titre ajouté à la file d'attente");
        assert_eq!(fr("Added 12 tracks to the queue"), "12 titres ajoutés à la file d'attente");
        assert_eq!(fr("Queue is full: added 3 of 40 tracks"), "File d'attente pleine : 3 titres ajoutés sur 40");
        assert_eq!(fr("Audio output: Casque de Zoé"), "Sortie audio : Casque de Zoé");
        assert_eq!(fr("my script says hi"), "my script says hi", "a script's own words");
        assert_eq!(notice_in(Lang::En, "Added 12 tracks to the queue"), "Added 12 tracks to the queue");
    }

    #[test]
    fn every_notice_of_the_player_is_known() {
        let source = include_str!("../../gengfi-core/src/engine/runner.rs");
        let notices: Vec<&str> = source.split("self.notice(").skip(1).filter_map(|s| s.split('"').nth(1)).collect();
        assert!(notices.len() >= 10, "found only {notices:?}");
        for written in notices {
            let said = ["{s}", "{added}", "{wanted}", "{name}", "{label}"]
                .iter()
                .fold(written.to_owned(), |t, p| t.replace(p, if *p == "{s}" { "s" } else { "7" }));
            assert!(!said.contains('{'), "new placeholder in {written:?}");
            assert_ne!(notice_in(Lang::Fr, &said), said, "{written:?} stays in English");
        }
    }

    #[test]
    fn errors_say_what_to_do() {
        let offline = "Impossible de joindre YouTube Music. Vérifiez votre connexion Internet, puis réessayez.";
        assert_eq!(fr(GengfiError::network("io: Connection refused (os error 61)")), offline);
        assert_eq!(
            fr(GengfiError::network("cannot reach the Geng-fi daemon: io: Connection refused")),
            "Impossible de joindre le service de lecture"
        );
        assert_eq!(
            fr(GengfiError::auth("sign in to YouTube Music first")),
            "Vous n'êtes pas connecté. Connectez-vous depuis les Paramètres, puis réessayez."
        );
        assert_eq!(
            fr(GengfiError::audio("no audio output device")),
            "Aucune sortie audio trouvée. Branchez ou allumez un casque ou des enceintes."
        );
        assert_eq!(fr(GengfiError::not_found("nothing playable was found")), "Il n'y a rien à écouter ici.");
        // YouTube answers in the user's language: its words say it best.
        assert_eq!(fr(GengfiError::not_found("La playlist n'existe pas.")), "La playlist n'existe pas.");
    }

    #[test]
    fn no_error_shows_a_technical_text_alone() {
        for kind in [ErrorKind::Http, ErrorKind::RateLimited, ErrorKind::Parse, ErrorKind::Io, ErrorKind::Internal] {
            let said = fr(GengfiError::new(kind, "HTTP 503: backend"));
            assert!(said.len() > "HTTP 503: backend".len() + 10, "{kind:?}: {said}");
        }
    }

    #[test]
    fn a_song_youtube_refuses_is_named() {
        let said = |e: &GengfiError, title| playback_error_in(Lang::Fr, e, title);
        let gone = GengfiError::not_found("This video is unavailable");
        assert_eq!(said(&gone, Some("Aerials")), "« Aerials » n'est pas disponible sur YouTube.");
        assert_eq!(said(&gone, None), "Ce titre n'est pas disponible sur YouTube.");
        let country = "android_vr: UNPLAYABLE: The uploader has not made this video available in your country; \
                       yt-dlp: yt-dlp is not installed";
        assert_eq!(
            said(&GengfiError::unavailable(country), Some("Aerials")),
            "« Aerials » n'est pas disponible dans votre pays."
        );
        let other = GengfiError::unavailable("android_vr: UNPLAYABLE: something new; yt-dlp: yt-dlp is not installed");
        assert_eq!(said(&other, Some("Aerials")), "« Aerials » ne peut pas être lu : YouTube le refuse.");
        let offline = GengfiError::network("io: Connection refused (os error 61)");
        assert_eq!(said(&offline, Some("Aerials")), fr(offline.clone()), "nothing to do with the song");
    }

    #[test]
    fn sign_in_failures_are_explained() {
        let said = sign_in_in(
            Lang::Fr,
            "No supported browser found (Google Chrome, Microsoft Edge, Brave, Vivaldi, Opera or Chromium; Safari \
             and Firefox can't be used). Install Google Chrome, or use one of the manual sign-in methods.",
        );
        assert!(said.starts_with("Aucun navigateur compatible"), "{said}");
        let refused = "Signed in, but YouTube Music rejected the session: YouTube Music did not recognize these \
                       credentials (signed out or expired)";
        assert!(sign_in_in(Lang::Fr, refused).starts_with("YouTube Music ne reconnaît pas"));
        assert_eq!(sign_in_in(Lang::Fr, "something else"), "something else");
    }

    #[test]
    fn the_steps_of_signing_in_are_translated() {
        let fr = |text| sign_in_in(Lang::Fr, text);
        assert_eq!(fr("Signed in as Ada"), "Connecté en tant que Ada");
        assert_eq!(fr("Closing the Google Chrome window…"), "Fermeture de la fenêtre Google Chrome…");
        assert_eq!(fr("Sign-in cancelled"), "Connexion annulée");
        let sources = service_sources();
        for template in SIGN_IN_STEPS {
            assert!(sources.contains(template), "nothing says {template:?} anymore");
        }
    }

    /// The sources of the crates behind the window, string continuations joined.
    fn service_sources() -> String {
        fn walk(dir: &Path, out: &mut String) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
                    let mut parts = text.split("\\\n");
                    out.push_str(parts.next().unwrap_or_default());
                    parts.for_each(|p| out.push_str(p.trim_start()));
                }
            }
        }
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut out = String::new();
        for name in ["gengfi-core", "gengfi-ytm", "gengfi-audio", "gengfi-client", "gengfi-daemon"] {
            walk(&crates.join(name).join("src"), &mut out);
        }
        out
    }

    #[test]
    fn the_texts_looked_for_are_still_written_by_the_service() {
        let sources = service_sources();
        for (text, _) in OWN_ERRORS.iter().chain(SIGN_IN_ERRORS) {
            assert!(sources.contains(text), "nothing says {text:?} anymore");
        }
    }
}
