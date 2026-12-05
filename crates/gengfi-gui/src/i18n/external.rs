//! Texts shown by the GUI that come from other crates (extension names and
//! descriptions, equalizer presets, autoplay modes). Listed here so they get
//! translated: the GUI passes them through `tr` where it shows them.

#[allow(dead_code)] // read by the tests as source text
pub const EXTERNAL_TEXTS: &[&str] = &[
    crate::n_!("Music player lightweight"),
    crate::n_!("Scrobbling"),
    crate::n_!("Sends the songs you listen to to Last.fm and ListenBrainz"),
    crate::n_!("Discord status"),
    crate::n_!("Shows what you're listening to on your Discord profile (Rich Presence)"),
    crate::n_!("Command hooks"),
    crate::n_!("Runs configured programs when player events happen"),
    crate::n_!("Now playing files"),
    crate::n_!("Writes now_playing.txt / .json and cover.jpg for OBS and stream overlays"),
    crate::n_!("Offline playlists"),
    crate::n_!("Keeps the playlists you pin on disk, to listen without a connection"),
    crate::n_!("Rhai scripts"),
    crate::n_!("Runs *.rhai automation scripts from the scripts folder"),
    crate::n_!("Anonymous usage count"),
    crate::n_!("Lets the author count how many people have Geng-fi open, with a random ID and nothing else"),
    crate::n_!("Game companion"),
    crate::n_!(
        "Detects games (Deadlock, CS2, Valorant... or any fullscreen app) and switches to game mode: lower volume, overlay, pause or resume"
    ),
    crate::n_!("Flat"),
    crate::n_!("No change"),
    crate::n_!("Competitive"),
    crate::n_!("Pulls the music out of the 1-5 kHz range so footsteps and callouts stay audible"),
    crate::n_!("Bass boost"),
    crate::n_!("More low end"),
    crate::n_!("Treble boost"),
    crate::n_!("More air and detail"),
    crate::n_!("Vocal"),
    crate::n_!("Voices up front"),
    crate::n_!("Electronic"),
    crate::n_!("Punchy lows and crisp highs"),
    crate::n_!("Rock"),
    crate::n_!("Guitars and drums forward"),
    crate::n_!("Acoustic"),
    crate::n_!("Warm and open"),
    crate::n_!("Low volume"),
    crate::n_!("Keeps bass and treble present when listening quietly"),
    crate::n_!("Balanced"),
    crate::n_!("Familiar"),
    crate::n_!("Discover"),
    crate::n_!("Popular"),
    crate::n_!("Deep cuts"),
];
