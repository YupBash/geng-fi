// Skip list: automatically skips tracks by artists you never want to hear
// (handy with radios and autoplay). Matching is case-insensitive.

const BLOCKED = ["Example Artist", "Another Band"];

fn on_track_changed(track) {
    if track == () { return; }           // queue ended
    for artist in track.artists {
        for blocked in BLOCKED {
            if artist.to_lower() == blocked.to_lower() {
                log("skipping " + track.title + " by " + artist);
                next();
                return;
            }
        }
    }
}
