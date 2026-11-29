// Sleep timer: pauses playback after SLEEP_MINUTES of continuous listening.
// Uses `this` (a per-script map that survives between handler calls) to
// count seconds; `on_tick` runs once per second because it is defined here.

const SLEEP_MINUTES = 45;

fn on_start() {
    this.seconds = 0;
}

fn on_tick() {
    if this.seconds == () { this.seconds = 0; }
    if !state().playing { return; }
    this.seconds += 1;
    if this.seconds == (SLEEP_MINUTES - 1) * 60 {
        notify("Sleep timer: pausing in one minute");
    }
    if this.seconds >= SLEEP_MINUTES * 60 {
        this.seconds = 0;
        pause();
        notify("Sleep timer: playback paused");
    }
}

// Any manual pause resets the timer.
fn on_status_changed(status) {
    if status == "paused" || status == "stopped" { this.seconds = 0; }
}
