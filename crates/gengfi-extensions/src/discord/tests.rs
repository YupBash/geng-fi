use super::ipc::testing::{FakeDiscord, FakePipe};
use super::*;
use gengfi_model::PlaybackStatus;
use gengfi_plugin::Host;
use gengfi_plugin::testing::{MockHost, sample_track};
use parking_lot::Mutex;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const APP_ID: &str = "1234567890123456789";

fn playing_info() -> NowInfo {
    NowInfo {
        status: "playing",
        title: "Song".into(),
        artist: "Band".into(),
        album: "Record".into(),
        video_id: "abcdefghijk".into(),
        duration_ms: Some(200_000),
        position_ms: 30_000,
        url: "https://music.youtube.com/watch?v=abcdefghijk".into(),
        thumbnail: "https://lh3.googleusercontent.com/cover=w544-h544".into(),
        ..NowInfo::default()
    }
}

#[test]
fn the_sound_effect_shows_and_nightcore_ends_sooner() {
    let info = NowInfo { sound: gengfi_model::settings::SoundEffect::Nightcore, ..playing_info() };
    let a = activity(&info, &DiscordSettings::default(), None, 1_000_000).expect("activity");
    assert_eq!(a["state"], "Band · Nightcore");
    // 30 s into the song took 24 s; the 200 s song lasts 160 s.
    assert_eq!(a["timestamps"], json!({ "start": 976_000, "end": 1_136_000 }));
}

#[test]
fn activity_for_a_playing_track() {
    let a = activity(&playing_info(), &DiscordSettings::default(), None, 1_000_000).expect("activity");
    assert_eq!(a["type"], 2);
    assert_eq!((a["details"].as_str(), a["state"].as_str()), (Some("Song"), Some("Band")));
    assert_eq!(a["timestamps"], json!({ "start": 970_000, "end": 1_170_000 }));
    assert_eq!(a["assets"]["large_image"], "https://lh3.googleusercontent.com/cover=w544-h544");
    assert_eq!(a["assets"]["large_text"], "Record");
    // A song nobody else can play (a file): only what Geng-fi is.
    assert_eq!(a["buttons"], json!([{ "label": "What's Geng-fi?", "url": gengfi_model::WEBSITE_URL }]));
}

#[test]
fn the_buttons_lead_to_the_song_and_to_the_website() {
    let link = Share::default().link("abcdefghijk");
    let a = activity(&playing_info(), &DiscordSettings::default(), link.as_ref(), 0).unwrap();
    assert_eq!(
        a["buttons"],
        json!([
            { "label": "Listen on Geng-fi", "url": "https://yupbash.github.io/geng-fi/listen/#v=abcdefghijk" },
            { "label": "What's Geng-fi?", "url": "https://yupbash.github.io/geng-fi/" },
        ])
    );
    assert_eq!(Share::default().link("local:0123456789"), None);
}

#[test]
fn listening_along_is_only_offered_when_the_user_turned_it_on() {
    use gengfi_model::api::{RoomRole, RoomStatus};
    use gengfi_model::listen::RoomInvite;
    let (f, mut ext) = fixture("along", json!({ "client_id": APP_ID }));
    f.host.set_playing(sample_track("abcdefghijk", "Song", "Band"));
    ext.start(&f.ctx).unwrap();
    ext.on_tick(&f.ctx);
    let button = || f.discord.lock().activities().last().unwrap()["buttons"][0]["url"].as_str().unwrap().to_owned();
    let song = "https://yupbash.github.io/geng-fi/listen/#v=abcdefghijk";
    assert!(f.host.room_requests.lock().is_empty(), "no room by default");
    assert_eq!(button(), song);

    let put = |on: bool| ExtHttpRequest {
        method: "PUT".into(),
        path: "/config".into(),
        body: serde_json::to_vec(&json!({ "client_id": APP_ID, "listen_along": on })).unwrap(),
        ..Default::default()
    };
    ext.on_http(&f.ctx, &put(true)).unwrap();
    ext.on_tick(&f.ctx);
    {
        let requests = f.host.room_requests.lock();
        assert_eq!(requests.len(), 1);
        assert_eq!((requests[0].tunnel, requests[0].public, requests[0].direct), (true, true, false), "no address");
        assert_eq!(requests[0].name, "Ghost Fan");
    }
    // The tunnel gets ready a moment later.
    f.host.room.lock().invite = RoomInvite::new("four-random-words", &"0a".repeat(16));
    ext.on_tick(&f.ctx);
    let url = button();
    assert_eq!(url, format!("{song}&r=four-random-words.{}&n=Ghost%20Fan", "0a".repeat(16)));
    assert!(url.len() <= gengfi_model::listen::MAX_BUTTON_URL);

    // Paused: kept for a while, then closed.
    f.host.snapshot.lock().status = PlaybackStatus::Paused;
    ext.on_tick(&f.ctx);
    assert!(f.host.room.lock().public);
    ext.share.idle_for(Duration::from_secs(3_600));
    ext.on_tick(&f.ctx);
    assert_eq!(f.host.room.lock().role, None);
    // Playing again: open again. The user closes it by hand: off for good.
    f.host.snapshot.lock().status = PlaybackStatus::Playing;
    ext.on_event(&f.ctx, &Event::StatusChanged { status: PlaybackStatus::Playing });
    ext.on_tick(&f.ctx);
    assert_eq!(f.host.room_requests.lock().len(), 2);
    f.host.room_leave();
    ext.on_tick(&f.ctx);
    ext.on_tick(&f.ctx);
    assert_eq!(f.host.room_requests.lock().len(), 2);
    assert!(!ext.status().settings.listen_along);
    assert!(!saved_settings(&f.dir).unwrap().listen_along);
    assert_eq!(button(), song);

    // In a friend's room: their music isn't shared further.
    *f.host.room.lock() = RoomStatus { role: Some(RoomRole::Guest), ..Default::default() };
    ext.on_http(&f.ctx, &put(true)).unwrap();
    ext.on_tick(&f.ctx);
    assert_eq!(f.host.room_requests.lock().len(), 2);
    // Turning the switch off, or quitting, closes the room at once.
    f.host.room_leave();
    ext.on_tick(&f.ctx);
    assert!(f.host.room.lock().public);
    ext.on_http(&f.ctx, &put(false)).unwrap();
    assert!(!f.host.room.lock().public);
    ext.on_http(&f.ctx, &put(true)).unwrap();
    ext.on_tick(&f.ctx);
    ext.stop(&f.ctx);
    assert!(!f.host.room.lock().public);
    let _ = std::fs::remove_dir_all(&f.dir);
}

#[test]
fn activity_options_and_limits() {
    let mut s = DiscordSettings::default();
    let mut info = playing_info();
    info.status = "paused";
    assert_eq!(activity(&info, &s, None, 0), None, "hidden while paused by default");
    s.show_when_paused = true;
    let paused = activity(&info, &s, None, 0).unwrap();
    assert_eq!(paused["state"], "Band · paused");
    assert!(paused.get("timestamps").is_none(), "no progress bar while paused");

    s = DiscordSettings { show_cover: false, show_button: false, ..DiscordSettings::default() };
    let bare = activity(&playing_info(), &s, None, 0).unwrap();
    assert!(bare.get("assets").is_none() && bare.get("buttons").is_none());

    // Discord's 2..=128 character limits.
    let mut info = playing_info();
    info.title = "x".repeat(300);
    info.artist = "A".into();
    let a = activity(&info, &DiscordSettings::default(), None, 0).unwrap();
    assert_eq!(a["details"].as_str().unwrap().chars().count(), 128);
    assert!(a["details"].as_str().unwrap().ends_with('…'));
    assert_eq!(a["state"].as_str().unwrap().chars().count(), 2);

    // Too long a cover URL falls back to YouTube's thumbnail.
    info.thumbnail = format!("https://lh3.googleusercontent.com/{}", "y".repeat(300));
    let a = activity(&info, &DiscordSettings::default(), None, 0).unwrap();
    assert_eq!(a["assets"]["large_image"], "https://i.ytimg.com/vi/abcdefghijk/hqdefault.jpg");

    assert_eq!(activity(&NowInfo::default(), &DiscordSettings::default(), None, 0), None);
    let stopped = NowInfo { status: "stopped", ..playing_info() };
    assert_eq!(activity(&stopped, &DiscordSettings::default(), None, 0), None);
}

#[test]
fn updates_only_on_real_changes() {
    let s = DiscordSettings::default();
    let a = activity(&playing_info(), &s, None, 1_000_000);
    // One second later, one second further: same start timestamp.
    let later = NowInfo { position_ms: 31_000, ..playing_info() };
    let b = activity(&later, &s, None, 1_001_000);
    assert!(!needs_update(a.as_ref(), b.as_ref()));
    // A seek moves the start.
    let seeked = NowInfo { position_ms: 120_000, ..playing_info() };
    assert!(needs_update(a.as_ref(), activity(&seeked, &s, None, 1_001_000).as_ref()));
    // Pause (cleared), new track, first show.
    assert!(needs_update(a.as_ref(), None));
    let other = NowInfo { title: "Other".into(), ..playing_info() };
    assert!(needs_update(a.as_ref(), activity(&other, &s, None, 1_000_000).as_ref()));
    assert!(needs_update(None, a.as_ref()));
    assert!(!needs_update(None, None));
}

#[test]
fn application_id_validation() {
    let with = |id: &str| DiscordSettings { client_id: id.into(), ..DiscordSettings::default() };
    assert!(with("").validate().is_ok());
    assert!(with(APP_ID).validate().is_ok());
    assert!(with("1234").validate().is_err());
    assert!(with("12345678901234567a").validate().is_err());
}

struct Fixture {
    host: Arc<MockHost>,
    ctx: ExtensionContext,
    discord: Arc<Mutex<FakeDiscord>>,
    /// The fake Discord app is "running".
    running: Arc<AtomicBool>,
    dir: PathBuf,
}

fn fixture(tag: &str, config: Value) -> (Fixture, Discord) {
    let dir = std::env::temp_dir().join(format!("gengfi-discord-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let host = MockHost::new();
    let ctx = ExtensionContext::new(host.clone(), ID, config, dir.clone());
    let discord = Arc::new(Mutex::new(FakeDiscord::default()));
    let running = Arc::new(AtomicBool::new(true));
    let (d, r) = (discord.clone(), running.clone());
    let mut ext = Discord::with_connector(Box::new(move || {
        if r.load(Ordering::SeqCst) {
            Ok(Box::new(FakePipe(d.clone())) as Box<dyn Transport>)
        } else {
            Err(IpcError::NotRunning)
        }
    }));
    ext.min_gap = Duration::ZERO;
    ext.retry = Duration::ZERO;
    (Fixture { host, ctx, discord, running, dir }, ext)
}

#[test]
fn presence_follows_playback() {
    let (f, mut ext) = fixture("flow", json!({ "client_id": APP_ID }));
    ext.start(&f.ctx).unwrap();
    assert_eq!(ext.status().state, "connected");
    assert_eq!(ext.status().user.as_deref(), Some("Ghost Fan"));
    assert!(f.discord.lock().activities().is_empty(), "nothing playing: nothing sent");

    f.host.set_playing(sample_track("abcdefghijk", "Song", "Band"));
    ext.on_event(&f.ctx, &Event::TrackChanged { item: f.host.snapshot().current, index: Some(0) });
    let acts = f.discord.lock().activities();
    assert_eq!(acts.len(), 1);
    assert_eq!(acts[0]["details"], "Song");

    // Regular progress: nothing new. A seek: a new start timestamp.
    ext.on_event(&f.ctx, &Event::Position { position_ms: 0, duration_ms: Some(200_000) });
    assert_eq!(f.discord.lock().activities().len(), 1);
    f.host.snapshot.lock().position_ms = 150_000;
    f.host.snapshot.lock().captured_at_ms = gengfi_model::time::now_ms();
    ext.on_event(&f.ctx, &Event::Position { position_ms: 150_000, duration_ms: Some(200_000) });
    assert_eq!(f.discord.lock().activities().len(), 2);

    // Pause clears it; stop clears nothing more (already clear) and says goodbye.
    f.host.snapshot.lock().status = PlaybackStatus::Paused;
    ext.on_event(&f.ctx, &Event::StatusChanged { status: PlaybackStatus::Paused });
    assert_eq!(f.discord.lock().activities().last(), Some(&Value::Null));
    ext.stop(&f.ctx);
    let d = f.discord.lock();
    assert_eq!(d.activities().len(), 3);
    assert_eq!(d.received.last().map(|(op, _)| *op), Some(ipc::OP_CLOSE));
}

#[test]
fn stop_clears_a_visible_status() {
    let (f, mut ext) = fixture("stop", json!({ "client_id": APP_ID }));
    f.host.set_playing(sample_track("abcdefghijk", "Song", "Band"));
    ext.start(&f.ctx).unwrap();
    assert_eq!(f.discord.lock().activities().len(), 1);
    ext.stop(&f.ctx);
    assert_eq!(f.discord.lock().activities().last(), Some(&Value::Null));
}

#[test]
fn waits_for_discord_and_reconnects() {
    let (f, mut ext) = fixture("wait", json!({ "client_id": APP_ID }));
    f.running.store(false, Ordering::SeqCst);
    f.host.set_playing(sample_track("abcdefghijk", "Song", "Band"));
    ext.start(&f.ctx).unwrap();
    assert_eq!(ext.status().state, "waiting");
    assert_eq!(ext.status().error, None);

    f.running.store(true, Ordering::SeqCst);
    ext.on_tick(&f.ctx);
    assert_eq!(ext.status().state, "connected");
    assert_eq!(f.discord.lock().activities().len(), 1, "the current track is shown right away");

    // Discord freezes: the update times out, the extension reconnects later.
    f.discord.lock().silent = true;
    f.host.set_playing(sample_track("bcdefghijkl", "Next song", "Band"));
    ext.on_event(&f.ctx, &Event::TrackChanged { item: f.host.snapshot().current, index: Some(0) });
    assert_ne!(ext.status().state, "connected");
    f.discord.lock().silent = false;
    ext.on_tick(&f.ctx);
    assert_eq!(ext.status().state, "connected");
    assert_eq!(f.discord.lock().activities().last().unwrap()["details"], "Next song");
}

#[test]
fn refused_id_is_reported_and_not_retried() {
    let (f, mut ext) = fixture("refused", json!({ "client_id": APP_ID }));
    f.discord.lock().reject_handshake = Some("Invalid Client ID".into());
    ext.start(&f.ctx).unwrap();
    let status = ext.status();
    assert_eq!(status.state, "error");
    assert!(status.error.unwrap().contains("Invalid Client ID"));
    let attempts = |d: &FakeDiscord| d.received.iter().filter(|(op, _)| *op == ipc::OP_HANDSHAKE).count();
    ext.on_tick(&f.ctx);
    assert_eq!(attempts(&f.discord.lock()), 1, "no retry with the same id");
}

#[test]
fn idle_when_turned_off() {
    let (f, mut ext) = fixture("idle", json!({ "enabled": false, "client_id": APP_ID }));
    f.host.set_playing(sample_track("abcdefghijk", "Song", "Band"));
    ext.start(&f.ctx).unwrap();
    ext.on_tick(&f.ctx);
    assert_eq!(ext.status().state, "off");
    assert!(f.discord.lock().received.is_empty(), "Discord is never contacted");
}

#[test]
fn geng_fi_application_by_default() {
    let (f, mut ext) = fixture("default-id", Value::Null);
    ext.start(&f.ctx).unwrap();
    ext.on_tick(&f.ctx);
    assert_eq!(ext.status().state, "connected");
    let d = f.discord.lock();
    let (_, hello) = d.received.iter().find(|(op, _)| *op == ipc::OP_HANDSHAKE).expect("handshake");
    assert_eq!(hello["client_id"], DEFAULT_CLIENT_ID);
}

#[test]
fn settings_from_the_gui() {
    let (f, mut ext) = fixture("http", Value::Null);
    ext.start(&f.ctx).unwrap();
    let get = ExtHttpRequest { method: "GET".into(), path: "/status".into(), ..Default::default() };
    let v: Value = serde_json::from_slice(&ext.on_http(&f.ctx, &get).unwrap().body).unwrap();
    assert_eq!(
        (v["state"].as_str(), v["client_id"].as_str(), v["show_cover"].as_bool()),
        (Some("connected"), Some(""), Some(true)),
        "Geng-fi's application out of the box"
    );

    let put = |body: Value| ExtHttpRequest {
        method: "PUT".into(),
        path: "/config".into(),
        body: serde_json::to_vec(&body).unwrap(),
        ..Default::default()
    };
    let bad = ext.on_http(&f.ctx, &put(json!({ "client_id": "my app" }))).unwrap();
    assert_eq!(bad.status, 400);

    let ok =
        ext.on_http(&f.ctx, &put(json!({ "client_id": format!(" {APP_ID} "), "show_when_paused": true }))).unwrap();
    assert_eq!(ok.status, 200);
    assert!(f.dir.join(SETTINGS_FILE).is_file());
    ext.on_tick(&f.ctx);
    assert_eq!(ext.status().state, "connected", "connects on the next tick");
    assert_eq!(ext.status().settings.client_id, APP_ID);

    // The switch turns it off (and back on).
    assert_eq!(ext.on_http(&f.ctx, &put(json!({ "enabled": false, "client_id": APP_ID }))).unwrap().status, 200);
    ext.on_tick(&f.ctx);
    assert_eq!(ext.status().state, "off");
    assert_eq!(
        ext.on_http(&f.ctx, &put(json!({ "client_id": APP_ID, "show_when_paused": true }))).unwrap().status,
        200
    );
    ext.on_tick(&f.ctx);
    assert_eq!(ext.status().state, "connected");

    // Saved settings win over the config table after a restart.
    let saved = std::fs::read(f.dir.join(SETTINGS_FILE)).unwrap();
    let (f2, mut again) = fixture("http-restart", json!({ "client_id": "", "show_cover": false }));
    std::fs::create_dir_all(&f2.dir).unwrap();
    std::fs::write(f2.dir.join(SETTINGS_FILE), saved).unwrap();
    again.start(&f2.ctx).unwrap();
    let settings = again.status().settings;
    assert!(settings.show_when_paused && settings.show_cover);
    assert_eq!(settings.client_id, APP_ID);
    let _ = std::fs::remove_dir_all(&f.dir);
    let _ = std::fs::remove_dir_all(&f2.dir);
}
