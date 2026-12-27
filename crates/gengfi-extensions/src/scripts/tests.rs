use super::*;
use gengfi_model::{Command, PlaybackStatus};
use gengfi_plugin::Host;
use gengfi_plugin::testing::{MockHost, sample_track};

struct Fixture {
    host: Arc<MockHost>,
    ctx: ExtensionContext,
    dir: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn fixture(tag: &str, files: &[(&str, &str)], extra: serde_json::Value) -> Fixture {
    let dir = std::env::temp_dir().join(format!("gengfi-scripts-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (name, body) in files {
        std::fs::write(dir.join(name), body).unwrap();
    }
    let mut config = serde_json::json!({ "dir": dir });
    if let (Some(c), Some(e)) = (config.as_object_mut(), extra.as_object()) {
        c.extend(e.clone());
    }
    let host = MockHost::new();
    let ctx = ExtensionContext::new(host.clone(), ID, config, dir.join("data"));
    Fixture { host, ctx, dir }
}

fn errors(rx: &gengfi_plugin::EventReceiver) -> Vec<String> {
    rx.try_iter()
        .filter_map(|e| match e {
            Event::Extension { name, payload, .. } if name == "script_error" => {
                Some(payload["script"].as_str().unwrap_or_default().to_owned())
            }
            _ => None,
        })
        .collect()
}

#[test]
fn handlers_dispatch_commands() {
    let f = fixture(
        "dispatch",
        &[(
            "auto.rhai",
            r#"
            fn on_start() { set_volume(35); }
            fn on_track_changed(track) {
                if track != () && track.artist == "Loud Band" { change_volume(-10); }
            }
            fn on_status_changed(status) { if status == "paused" { if this.paused == () { this.paused = 0; } this.paused += 1; notify("paused " + this.paused); } }
            fn on_volume_changed(volume, muted) { if volume > 90 { set_volume(90); } }
            fn on_game_state(game, running) { if running { pause(); } else { play(); } }
            fn on_event(name, data) { if name == "notice" && data.message == "skip" { next(); } }
            "#,
        )],
        serde_json::Value::Null,
    );
    let mut ext = Scripts::new();
    ext.start(&f.ctx).unwrap();
    assert_eq!(ext.script_names(), vec!["auto".to_owned()]);
    assert_eq!(f.host.take_commands(), vec![Command::SetVolume { volume: 35 }]);

    f.host.set_playing(sample_track("v1", "Song", "Loud Band"));
    ext.on_event(&f.ctx, &Event::TrackChanged { item: f.host.snapshot().current, index: Some(0) });
    ext.on_event(&f.ctx, &Event::TrackChanged { item: None, index: None });
    ext.on_event(&f.ctx, &Event::VolumeChanged { volume: 95, muted: false });
    ext.on_event(&f.ctx, &Event::GameState { game: "Deadlock".into(), running: true });
    ext.on_event(&f.ctx, &Event::Notice { message: "skip".into() });
    assert_eq!(
        f.host.take_commands(),
        vec![Command::ChangeVolume { delta: -10 }, Command::SetVolume { volume: 90 }, Command::Pause, Command::Next]
    );

    // `this` persists between calls.
    let rx = f.host.subscribe();
    ext.on_event(&f.ctx, &Event::StatusChanged { status: PlaybackStatus::Paused });
    ext.on_event(&f.ctx, &Event::StatusChanged { status: PlaybackStatus::Paused });
    let notices: Vec<String> = rx
        .try_iter()
        .filter_map(|e| match e {
            Event::Notice { message } => Some(message),
            _ => None,
        })
        .collect();
    assert_eq!(notices, vec!["paused 1".to_owned(), "paused 2".to_owned()]);
}

#[test]
fn script_errors_are_isolated() {
    let f = fixture(
        "errors",
        &[
            ("a_broken.rhai", "fn on_tick() { let x = ; }"),
            ("b_throws.rhai", r#"fn on_track_changed(t) { throw "boom"; }"#),
            ("c_loop.rhai", "fn on_tick() { loop { } }"),
            ("d_spam.rhai", "fn on_status_changed(s) { for i in 0..100 { toggle(); } }"),
            ("e_good.rhai", "fn on_track_changed(t) { like(); }"),
        ],
        serde_json::json!({ "max_errors": 2, "max_operations": 10000 }),
    );
    let rx = f.host.subscribe();
    let mut ext = Scripts::new();
    ext.start(&f.ctx).unwrap();
    assert_eq!(errors(&rx), vec!["a_broken".to_owned()], "compile error reported at load");

    ext.on_event(&f.ctx, &Event::TrackChanged { item: None, index: None });
    ext.on_tick(&f.ctx);
    ext.on_event(&f.ctx, &Event::StatusChanged { status: PlaybackStatus::Playing });
    assert_eq!(errors(&rx), vec!["b_throws".to_owned(), "c_loop".to_owned(), "d_spam".to_owned()]);
    let commands = f.host.take_commands();
    assert_eq!(commands.iter().filter(|c| **c == Command::TogglePlay).count(), 16, "command budget per call");
    assert!(commands.contains(&Command::Rate { video_id: None, rating: gengfi_model::LikeStatus::Like }));

    // A second failure disables the looping script; the good one keeps working.
    ext.on_tick(&f.ctx);
    ext.on_tick(&f.ctx);
    assert_eq!(errors(&rx), vec!["c_loop".to_owned()]);
    ext.on_event(&f.ctx, &Event::TrackChanged { item: None, index: None });
    assert!(f.host.take_commands().contains(&Command::Rate { video_id: None, rating: gengfi_model::LikeStatus::Like }));

    let status = ext
        .on_http(&f.ctx, &ExtHttpRequest { method: "GET".into(), path: "/status".into(), ..Default::default() })
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&status.body).unwrap();
    assert_eq!(v["scripts"].as_array().map(Vec::len), Some(5));
    assert_eq!(v["scripts"][2]["disabled"], true);
}

#[test]
fn reloads_changed_added_and_removed_files() {
    let f = fixture("reload", &[("one.rhai", "fn on_start() { set_volume(10); }")], serde_json::Value::Null);
    let mut ext = Scripts::new();
    ext.start(&f.ctx).unwrap();
    assert_eq!(ext.tick_interval(), Some(RESCAN), "no on_tick: only the folder to watch");
    assert_eq!(f.host.take_commands(), vec![Command::SetVolume { volume: 10 }]);

    // Different length guarantees a new stamp even with coarse mtimes.
    std::fs::write(f.dir.join("one.rhai"), "fn on_start() { set_volume(20); }   ").unwrap();
    std::fs::write(f.dir.join("two.rhai"), "fn on_start() { set_volume(30); }").unwrap();
    ext.last_scan = None;
    ext.on_tick(&f.ctx);
    assert_eq!(f.host.take_commands(), vec![Command::SetVolume { volume: 20 }, Command::SetVolume { volume: 30 }]);

    std::fs::remove_file(f.dir.join("one.rhai")).unwrap();
    ext.last_scan = None;
    ext.on_tick(&f.ctx);
    assert_eq!(ext.script_names(), vec!["two".to_owned()]);
    assert!(f.host.take_commands().is_empty(), "unchanged script not reloaded");
}

#[test]
fn state_and_now_are_available() {
    let f = fixture(
        "state",
        &[(
            "s.rhai",
            r#"fn on_tick() {
                let s = state();
                let t = now();
                if s.playing && s.track.title == "Song" && t.hour >= 0 && s.volume == 70 { seek(1000); }
            }"#,
        )],
        serde_json::json!({ "watch": false }),
    );
    let mut ext = Scripts::new();
    ext.start(&f.ctx).unwrap();
    assert_eq!(ext.tick_interval(), Some(TICK), "on_tick defined");
    f.host.set_playing(sample_track("v", "Song", "A"));
    ext.on_tick(&f.ctx);
    assert_eq!(f.host.take_commands(), vec![Command::Seek { position_ms: 1000 }]);
}

#[test]
fn no_tick_without_watch_or_handler_and_sandbox() {
    let f = fixture(
        "sandbox",
        &[("x.rhai", r#"fn on_start() { eval("set_volume(1)"); }"#), ("y.rhai", r#"import "x" as x;"#)],
        serde_json::json!({ "watch": false }),
    );
    let rx = f.host.subscribe();
    let mut ext = Scripts::new();
    ext.start(&f.ctx).unwrap();
    assert_eq!(ext.tick_interval(), None);
    assert!(f.host.take_commands().is_empty(), "eval is disabled");
    let mut failed = errors(&rx);
    failed.sort();
    assert_eq!(failed, vec!["x".to_owned(), "y".to_owned()]);
}

#[test]
fn bundled_examples_load_and_run_cleanly() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extensions/examples");
    let f = fixture("examples", &[], serde_json::json!({ "dir": examples, "watch": false }));
    let rx = f.host.subscribe();
    let mut ext = Scripts::new();
    ext.start(&f.ctx).unwrap();
    assert!(ext.script_names().len() >= 4, "{:?}", ext.script_names());
    let mut track = sample_track("v", "Song", "Example Artist");
    track.artists.push(gengfi_model::ArtistRef { name: "Other".into(), id: None });
    f.host.set_playing(track);
    ext.on_event(&f.ctx, &Event::TrackChanged { item: f.host.snapshot().current, index: Some(0) });
    ext.on_event(&f.ctx, &Event::StatusChanged { status: PlaybackStatus::Playing });
    ext.on_event(&f.ctx, &Event::VolumeChanged { volume: 100, muted: false });
    ext.on_event(&f.ctx, &Event::GameState { game: "Deadlock".into(), running: true });
    ext.on_event(&f.ctx, &Event::GameState { game: "Deadlock".into(), running: false });
    for _ in 0..3 {
        ext.on_tick(&f.ctx);
    }
    assert_eq!(errors(&rx), Vec::<String>::new());
    let commands = f.host.take_commands();
    assert!(commands.contains(&Command::Next), "blocked artist skipped: {commands:?}");
    assert!(commands.contains(&Command::SetVolume { volume: 20 }), "game volume applied: {commands:?}");
}
