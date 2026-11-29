// Game volume: lowers the music while any watched game runs and restores it
// afterwards. Games are detected by the Deadlock companion extension
// ([extensions.deadlock] games = [...]), which emits `game_state` events;
// this script is an alternative to its built-in on_start/on_stop policy.

const GAME_VOLUME = 20;

fn on_game_state(game, running) {
    if running {
        this.saved = state().volume;
        set_volume(GAME_VOLUME);
        notify(game + " started: music lowered");
    } else if this.saved != () {
        set_volume(this.saved);
        this.saved = ();
        notify(game + " closed: volume restored");
    }
}
