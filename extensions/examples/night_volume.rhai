// Night volume: caps the volume between 22:00 and 07:00 so a late session
// never starts at full blast. Copy this file into your scripts folder
// (%APPDATA%\Geng-fi\config\scripts by default) and adjust the constants.

const NIGHT_START = 22;   // hour (local time) the cap starts
const NIGHT_END = 7;      // hour the cap ends
const NIGHT_MAX = 25;     // maximum volume at night (0-100)

fn is_night() {
    let hour = now().hour;
    hour >= NIGHT_START || hour < NIGHT_END
}

fn enforce() {
    if is_night() && state().volume > NIGHT_MAX {
        set_volume(NIGHT_MAX);
        log("night cap: volume lowered to " + NIGHT_MAX);
    }
}

fn on_start() { enforce(); }

// Re-check whenever playback starts and whenever the volume is raised.
fn on_status_changed(status) {
    if status == "playing" { enforce(); }
}

fn on_volume_changed(volume, muted) {
    if volume > NIGHT_MAX && is_night() { set_volume(NIGHT_MAX); }
}
