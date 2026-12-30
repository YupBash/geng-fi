//! What went wrong, in the user's words: the engine's errors are English and
//! written for a log.

use crate::i18n::tr;
use gengfi_model::{ErrorKind, GengfiError};

/// An error as a sentence, with what to do about it.
pub fn error(e: &GengfiError) -> String {
    let said = match e.kind {
        _ if e.message.contains("Geng-fi daemon") => tr("The player is busy. Try again in a moment."),
        ErrorKind::Network => tr("Can't reach YouTube Music. Check your Internet connection, then try again."),
        ErrorKind::Auth => tr("You're not signed in. Sign in from the More tab, then try again."),
        ErrorKind::RateLimited => tr("YouTube Music is limiting requests for now. Wait a few minutes, then try again."),
        ErrorKind::Http | ErrorKind::StreamExpired => {
            tr("YouTube Music has a problem on its side. Try again in a moment.")
        }
        ErrorKind::Parse => {
            tr("YouTube Music sent something Geng-fi doesn't understand. Try again later, or update Geng-fi.")
        }
        _ if e.message.contains("the room's host manages the music") => tr("The host chooses the music."),
        // YouTube's own words, in the user's language, or what the user typed.
        _ => return e.message.clone(),
    };
    said.to_owned()
}

/// Why a song doesn't play (`title` when it is known for sure), from the
/// engine's words.
pub fn playback_error(message: &str, title: Option<&str>) -> String {
    let says = |words: &[&str]| words.iter().any(|w| message.contains(w));
    let said = match () {
        _ if no_network(message) => tr("Can't reach YouTube Music. Check your Internet connection, then try again."),
        _ if says(&["bot check"]) => {
            tr("YouTube is checking that Geng-fi isn't a robot. Wait a few minutes, then try again.")
        }
        _ if says(&["age-restricted"]) => tr("{title} is age-restricted: YouTube doesn't let Geng-fi play it."),
        _ if says(&["your country"]) => tr("{title} isn't available in your country."),
        _ if says(&["Premium"]) => tr("{title} is reserved for YouTube Premium members."),
        _ if says(&["private"]) => tr("{title} is a private video."),
        _ if says(&["removed", "terminated", "no longer available"]) => tr("{title} is no longer on YouTube."),
        _ if says(&["unavailable", "not available"]) => tr("{title} isn't available on YouTube."),
        _ => tr("{title} can't be played."),
    };
    let song = title.map_or_else(|| tr("This song").to_owned(), |t| tr("“{title}”").replace("{title}", t));
    said.replace("{title}", &song)
}

/// `true` when `message` comes from a missing connection.
pub fn no_network(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    ["lookup address", "dns", "network is unreachable", "connection refused", "timed out"].iter().any(|k| m.contains(k))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_sentences() {
        let said = error(&GengfiError::network("io: failed to lookup address information"));
        assert_eq!(said, "Can't reach YouTube Music. Check your Internet connection, then try again.");
        for kind in [ErrorKind::Auth, ErrorKind::RateLimited, ErrorKind::Http, ErrorKind::Parse] {
            let said = error(&GengfiError::new(kind, "HTTP 503: backend"));
            assert!(!said.contains("503"), "{kind:?}: {said}");
        }
        assert_eq!(error(&GengfiError::not_found("La playlist n'existe pas.")), "La playlist n'existe pas.");
    }

    #[test]
    fn a_song_that_does_not_play_is_named() {
        let said = |message| playback_error(message, Some("Aerials"));
        assert_eq!(said("This video is unavailable"), "“Aerials” isn't available on YouTube.");
        assert_eq!(playback_error("This video is unavailable", None), "This song isn't available on YouTube.");
        assert_eq!(said("decoder: unexpected end of file"), "“Aerials” can't be played.");
        assert!(said("io: Connection refused (os error 61)").starts_with("Can't reach YouTube Music"));
    }
}
