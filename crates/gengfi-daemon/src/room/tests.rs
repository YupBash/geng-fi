use super::*;
use gengfi_model::player::QueueItem;
use gengfi_model::{Track, VideoId};

#[derive(Default)]
struct FakePlayer {
    snapshot: Mutex<PlayerSnapshot>,
    commands: Mutex<Vec<Command>>,
    upcoming: Mutex<Vec<Track>>,
}

impl Player for FakePlayer {
    fn snapshot(&self) -> PlayerSnapshot {
        self.snapshot.lock().clone()
    }
    fn upcoming(&self) -> Upcoming {
        let all = self.upcoming.lock();
        Upcoming {
            tracks: all.iter().take(ROOM_QUEUE).cloned().collect(),
            total: all.len(),
            added: all.len().min(1),
            from: Some("Mix".into()),
        }
    }
    fn dispatch(&self, command: Command) -> Result<()> {
        self.commands.lock().push(command);
        Ok(())
    }
}

fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(10);
    while !ok() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn playing(id: &str, position_ms: u64) -> PlayerSnapshot {
    let track = Track { video_id: VideoId::new(id), title: "Song".into(), ..Default::default() };
    PlayerSnapshot {
        status: PlaybackStatus::Playing,
        position_ms,
        current: Some(QueueItem { id: 1, track, origin: None }),
        captured_at_ms: gengfi_model::time::now_ms(),
        ..Default::default()
    }
}

/// A host open for direct connections (no router asked), and one open for the
/// tunnel's end only: its port and key stand for Cloudflare.
fn host(player: Arc<FakePlayer>) -> Room {
    Room::host(player, "Ben", None).expect("room")
}

fn direct(player: Arc<FakePlayer>) -> (Room, String) {
    let mut room = host(player);
    room.open_direct(false).expect("direct");
    let code = room.status().code.expect("code");
    (room, code)
}

fn through_tunnel(player: Arc<FakePlayer>) -> (Room, u16, String) {
    let mut room = host(player);
    let port = room.listen_loopback().expect("listening");
    let key = room.board().unwrap().tunnel_key.lock().clone();
    (room, port, key)
}

fn seek_near(commands: &[Command], ms: u64) -> bool {
    commands.iter().any(|c| matches!(c, Command::Seek { position_ms } if position_ms.abs_diff(ms) < 2_500))
}

/// The same visit whichever way the guest came in.
fn follows(host_player: Arc<FakePlayer>, room: Room, join: impl FnOnce(Arc<FakePlayer>) -> Room) {
    let guest_player = Arc::new(FakePlayer::default());
    let guest = join(guest_player.clone());
    assert_eq!(guest.status().host_name, "Ben");
    wait_for("the guest to load the song", || {
        let c = guest_player.commands.lock();
        matches!(c.first(), Some(Command::PlayTracks { tracks, .. }) if tracks[0].video_id.as_str() == "dQw4w9WgXcQ")
            && seek_near(&c, 61_000)
    });
    wait_for("the host to list the guest", || room.status().members == ["Alex"]);
    wait_for("the guest to see the members", || guest.status().members == ["Alex"]);

    // The host pauses: the guest (now on the song) pauses too.
    *guest_player.snapshot.lock() = playing("dQw4w9WgXcQ", 61_500);
    guest_player.commands.lock().clear();
    host_player.snapshot.lock().status = PlaybackStatus::Paused;
    wait_for("the guest to pause", || guest_player.commands.lock().contains(&Command::Pause));
    guest_player.snapshot.lock().status = PlaybackStatus::Paused;

    // Plays again, somewhere else.
    std::thread::sleep(Duration::from_millis(700));
    guest_player.commands.lock().clear();
    *host_player.snapshot.lock() = playing("dQw4w9WgXcQ", 150_000);
    wait_for("the guest to play there", || {
        let c = guest_player.commands.lock();
        c.contains(&Command::Play) && seek_near(&c, 150_000)
    });
    *guest_player.snapshot.lock() = playing("dQw4w9WgXcQ", 150_000);
    std::thread::sleep(Duration::from_millis(400));

    room.leave();
    wait_for("the guest to notice", || !guest.status().connected);
    assert_eq!(guest.status().error.as_deref(), Some("the host closed the room"));
    assert_eq!(guest_player.commands.lock().last(), Some(&Command::Pause), "not on its own");
}

#[test]
fn a_guest_follows_the_host_directly() {
    let player = Arc::new(FakePlayer::default());
    *player.snapshot.lock() = playing("dQw4w9WgXcQ", 61_000);
    let (room, code) = direct(player.clone());
    let status = room.status();
    assert_eq!((status.role, status.invite, status.public), (Some(RoomRole::Host), None, false));
    assert!(status.reachability.contains(&"router-closed".to_owned()), "{:?}", status.reachability);
    follows(player, room, |p| Room::join(p, &code, "Alex", None, None).expect("joined"));
}

#[test]
fn a_guest_follows_the_host_over_websocket() {
    let player = Arc::new(FakePlayer::default());
    *player.snapshot.lock() = playing("dQw4w9WgXcQ", 61_000);
    let (room, port, key) = through_tunnel(player.clone());
    assert_eq!(room.status().code, None, "no address of this PC anywhere");
    follows(player, room, |p| Room::join_by(p, Way::Loopback(port, key), "Alex", None, None).expect("joined"));
}

/// Speaks the protocol of the first version, as an older Geng-fi does.
#[test]
fn an_older_guest_is_still_welcome() {
    use std::io::{BufRead, Write};
    let player = Arc::new(FakePlayer::default());
    *player.snapshot.lock() = playing("dQw4w9WgXcQ", 61_000);
    let (_room, code) = direct(player);
    let code = decode(&code).unwrap();
    let mut s = TcpStream::connect(code.addresses.last().unwrap()).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    writeln!(s, r#"{{"t":"hello","v":1,"key":"{}","name":"Old"}}"#, code.key).unwrap();
    writeln!(s, r#"{{"t":"ping"}}"#).unwrap();
    let mut lines = std::io::BufReader::new(s).lines().map_while(std::result::Result::ok);
    assert_eq!(lines.next().unwrap(), r#"{"t":"welcome","host":"Ben","chat":true}"#);
    let state = lines.find(|l| l.contains(r#""t":"state""#)).expect("a state");
    let state: serde_json::Value = serde_json::from_str(&state).unwrap();
    assert_eq!((state["track"]["video_id"].as_str(), state["playing"].as_bool()), (Some("dQw4w9WgXcQ"), Some(true)));
    assert!(state["position_ms"].as_u64().is_some());
}

#[test]
fn a_wrong_key_or_a_bad_code_is_refused() {
    let guest = || Arc::new(FakePlayer::default());
    let (room, code) = direct(guest());
    let mut code = decode(&code).unwrap();
    code.key = "ffffffffffffffffffffffffffffffff".into();
    let err = Room::join(guest(), &encode(&code), "Eve", None, None).unwrap_err();
    assert!(err.to_string().contains("wrong room code"), "{err}");
    assert!(room.status().members.is_empty());
    for bad in ["not a code", "gengfi://listen?v=dQw4w9WgXcQ", "https://evil.example/listen/#r=a.b"] {
        assert!(Room::join(guest(), bad, "Eve", None, None).is_err(), "{bad}");
    }
    // The tunnel's key isn't the friends' code's, and the other way round.
    let (room, port, key) = through_tunnel(guest());
    let direct_key = room.board().unwrap().direct_key.clone();
    assert_ne!(key, direct_key);
    let err = Room::join_by(guest(), Way::Loopback(port, direct_key), "Eve", None, None).unwrap_err();
    assert!(err.to_string().contains("wrong room code"), "{err}");
}

/// What the internet can send to the tunnel's address.
#[test]
fn only_the_room_answers_on_the_tunnels_port() {
    use std::io::{Read, Write};
    let (room, port, key) = through_tunnel(Arc::new(FakePlayer::default()));
    let ask = |request: &str| {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
        let _ = s.write_all(request.as_bytes());
        let mut answer = Vec::new();
        let _ = s.read_to_end(&mut answer);
        String::from_utf8_lossy(&answer).into_owned()
    };
    for path in ["/", "/api/v1/state", "/remote", "/overlay"] {
        let plain = ask(&format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n"));
        assert!(!plain.contains(" 200 ") && !plain.contains(" 101 "), "{path}: {plain}");
    }
    assert!(Conn::connect_loopback(port, "/api/v1/events").is_err(), "a WebSocket somewhere else");
    // The protocol of the direct connections doesn't pass here.
    assert_eq!(ask(&format!("{{\"t\":\"hello\",\"v\":1,\"key\":\"{key}\",\"name\":\"x\"}}\n")), "");
    assert!(room.status().members.is_empty());
}

#[test]
fn garbage_and_floods_are_dropped() {
    let (room, port, key) = through_tunnel(Arc::new(FakePlayer::default()));
    let hello = |key: &str| Message::Hello {
        v: 2,
        key: key.into(),
        name: "\u{202E}Eve\n".into(),
        guest: None,
        photo: None,
        leads: false,
    };
    let gone = |mut c: Conn| {
        let until = Instant::now() + Duration::from_secs(8);
        while Instant::now() < until {
            match c.receive(Duration::from_millis(200)) {
                Ok(Received::End) | Err(_) => return true,
                _ => {}
            }
        }
        false
    };
    // Anything before a hello.
    let mut c = Conn::connect_loopback(port, conn::PATH).unwrap();
    c.send(&Message::Ping { at: Some(1) }).unwrap();
    assert!(gone(c), "no hello");
    // A message far too long.
    let mut c = Conn::connect_loopback(port, conn::PATH).unwrap();
    let _ = c.send(&Message::Members { names: vec!["x".repeat(conn::MAX_MESSAGE)], photos: vec![] });
    assert!(gone(c), "too long");
    // A guest that floods.
    let mut c = Conn::connect_loopback(port, conn::PATH).unwrap();
    c.send(&hello(&key)).unwrap();
    wait_for("the guest", || room.status().members == ["Eve"]);
    for at in 0..=MAX_IN_TEN_SECS as u64 {
        let _ = c.send(&Message::Ping { at: Some(at) });
    }
    assert!(gone(c), "flood");
    wait_for("the guest to be gone", || room.status().members.is_empty());
    // A guest that gives orders.
    let mut c = Conn::connect_loopback(port, conn::PATH).unwrap();
    c.send(&hello(&key)).unwrap();
    c.send(&Message::Closed).unwrap();
    assert!(gone(c), "orders");
}

#[test]
fn the_room_fills_up_and_a_returning_guest_takes_its_own_place() {
    let (room, port, key) = through_tunnel(Arc::new(FakePlayer::default()));
    let enter = |name: &str, token: &str| {
        let mut c = Conn::connect_loopback(port, conn::PATH).unwrap();
        c.send(&Message::Hello {
            v: 2,
            key: key.clone(),
            name: name.into(),
            guest: Some(token.into()),
            photo: None,
            leads: false,
        })
        .unwrap();
        let answer = c.receive(Duration::from_secs(5)).unwrap();
        (c, answer)
    };
    let mut open = Vec::new();
    for i in 0..MAX_GUESTS {
        let (c, answer) = enter(&format!("g{i}"), &format!("token-{i:04}"));
        assert!(matches!(answer, Received::Message(Message::Welcome { .. })), "{answer:?}");
        open.push(c);
    }
    let (_, answer) = enter("late", "token-late");
    assert!(matches!(&answer, Received::Message(Message::Denied { why }) if why == FULL), "{answer:?}");
    // g3 lost its connection without the host knowing.
    let (_back, answer) = enter("g3", "token-0003");
    assert!(matches!(answer, Received::Message(Message::Welcome { .. })), "{answer:?}");
    assert_eq!(room.status().members.len(), MAX_GUESTS);
}

#[test]
fn a_lost_connection_is_made_again() {
    let player = Arc::new(FakePlayer::default());
    *player.snapshot.lock() = playing("dQw4w9WgXcQ", 1_000);
    let (room, port, key) = through_tunnel(player);
    let guest_player = Arc::new(FakePlayer::default());
    let guest = Room::join_by(guest_player.clone(), Way::Loopback(port, key), "Alex", None, None).unwrap();
    wait_for("the guest", || room.status().members == ["Alex"]);
    let broken = guest.sockets.lock()[0].try_clone().unwrap();
    broken.shutdown(Shutdown::Both).unwrap();
    wait_for("the loss to show", || guest.status().reconnecting);
    wait_for("the guest to be back", || guest.status().connected && room.status().members == ["Alex"]);
    assert!(!guest_player.commands.lock().contains(&Command::Pause), "the music went on");
    guest.leave();
    wait_for("the host to see it leave", || room.status().members.is_empty());
}

#[test]
fn a_cancelled_invitation_no_longer_opens() {
    let guest = || Arc::new(FakePlayer::default());
    let (mut room, port, key) = through_tunnel(guest());
    room.opened_for(true);
    assert!(room.status().public);
    assert!(!room.unpublish(), "opened for Discord only: nothing keeps it open");
    room.opened_for(true);
    room.opened_for(false);
    assert!(room.unpublish(), "friends are still welcome");
    assert!(!room.status().public);
    assert!(Room::join_by(guest(), Way::Loopback(port, key), "Eve", None, None).is_err());
    let new = room.board().unwrap().tunnel_key.lock().clone();
    assert!(Room::join_by(guest(), Way::Loopback(port, new), "Alex", None, None).is_ok());
}

#[test]
fn the_hosts_speed_is_borrowed_and_given_back() {
    let player = FakePlayer::default();
    let mut local = playing("dQw4w9WgXcQ", 0);
    local.settings.sound = SoundEffect::EightD;
    let mut sound = Borrowed::default();
    sound.match_host(&player, &local, 1_000);
    assert!(player.commands.lock().is_empty(), "same speed: the guest's own taste");
    sound.match_host(&player, &local, 1_250);
    sound.match_host(&player, &local, 1_250);
    let asked = |c: &Command| match c {
        Command::SetPlaybackSettings { settings } => settings.sound,
        other => panic!("{other:?}"),
    };
    assert_eq!(player.commands.lock().iter().map(asked).collect::<Vec<_>>(), [SoundEffect::Nightcore]);
    player.snapshot.lock().settings.sound = SoundEffect::Nightcore;
    sound.give_back(&player);
    assert_eq!(asked(player.commands.lock().last().unwrap()), SoundEffect::EightD);
}

#[test]
fn a_guest_keeps_their_effect_and_nothing_repeats() {
    let player = FakePlayer::default();
    let sounds = || {
        let of = |c: &Command| match c {
            Command::SetPlaybackSettings { settings } => Some(settings.sound),
            _ => None,
        };
        player.commands.lock().drain(..).filter_map(|c| of(&c)).collect::<Vec<_>>()
    };
    let mut local = playing("dQw4w9WgXcQ", 0);
    local.repeat = RepeatMode::One;
    let mut sound = Borrowed::default();
    sound.match_host(&player, &local, 1_000);
    assert_eq!(player.commands.lock().drain(..).collect::<Vec<_>>(), [Command::SetRepeat { mode: RepeatMode::Off }]);
    local.repeat = RepeatMode::Off;
    for own in [SoundEffect::BassBoost, SoundEffect::LoFi] {
        // The host slows the music down, then not: their own effect is back,
        // the one they have now and not the first one.
        local.settings.sound = own;
        sound.match_host(&player, &local, 1_000);
        assert_eq!(sounds(), [], "{own:?}: theirs");
        sound.match_host(&player, &local, 850);
        assert_eq!(sounds(), [SoundEffect::SlowedReverb]);
        local.settings.sound = SoundEffect::SlowedReverb;
        sound.asked = None;
        sound.match_host(&player, &local, 1_000);
        assert_eq!(sounds(), [own]);
        sound.asked = None;
        local.settings.sound = own;
        sound.match_host(&player, &local, 1_000);
    }
    player.snapshot.lock().settings.sound = SoundEffect::LoFi;
    sound.give_back(&player);
    assert_eq!(player.commands.lock().drain(..).collect::<Vec<_>>(), [Command::SetRepeat { mode: RepeatMode::One }]);
}

#[test]
fn only_the_host_directs_the_music() {
    let (host_player, guest_player) = (Arc::new(FakePlayer::default()), Arc::new(FakePlayer::default()));
    *host_player.snapshot.lock() = playing("dQw4w9WgXcQ", 61_000);
    let (room, port, key) = through_tunnel(host_player);
    let guest = Room::join_by(guest_player.clone(), Way::Loopback(port, key), "Alex", None, None).expect("joined");
    let refused = |room: &Room, command: &Command| room.refuses(command, PlaybackSettings::default);
    let nightcore = Command::SetPlaybackSettings {
        settings: PlaybackSettings { sound: SoundEffect::Nightcore, ..Default::default() },
    };
    for command in [Command::Pause, Command::Next, Command::Seek { position_ms: 1 }, Command::Play] {
        assert!(refused(&guest, &command), "{command:?}");
        assert!(!refused(&room, &command), "the host's: {command:?}");
    }
    assert!(refused(&guest, &nightcore) && !refused(&room, &nightcore), "the host's, for all");
    let bass = Command::SetPlaybackSettings {
        settings: PlaybackSettings { sound: SoundEffect::BassBoost, ..Default::default() },
    };
    assert!(!refused(&guest, &bass) && !refused(&room, &bass), "each one's own");
    assert!(!refused(&guest, &Command::SetVolume { volume: 20 }));
    // Paused by something else than the user: they can come back.
    *guest_player.snapshot.lock() = playing("dQw4w9WgXcQ", 61_000);
    std::thread::sleep(Duration::from_millis(3_200));
    guest_player.snapshot.lock().status = PlaybackStatus::Paused;
    wait_for("the pause to be noticed", || guest.status().paused_here);
    assert!(!refused(&guest, &Command::TogglePlay) && refused(&guest, &Command::Next));
    room.leave();
    wait_for("the end", || !guest.status().connected);
    assert!(!refused(&guest, &Command::Next), "their own music again");
}

/// On a phone: a call comes in, and the music mustn't start again over it.
#[test]
fn a_guest_pauses_for_themselves_until_they_press_play() {
    let (host_player, guest_player) = (Arc::new(FakePlayer::default()), Arc::new(FakePlayer::default()));
    *host_player.snapshot.lock() = playing("dQw4w9WgXcQ", 61_000);
    let (room, port, key) = through_tunnel(host_player);
    room.pause_here();
    assert!(!room.status().paused_here, "the host's music is everyone's");
    let guest = Room::join_by(guest_player.clone(), Way::Loopback(port, key), "Alex", None, None).expect("joined");
    guest.pause_here();
    guest_player.snapshot.lock().status = PlaybackStatus::Paused;
    std::thread::sleep(Duration::from_millis(1_500));
    guest_player.commands.lock().clear();
    std::thread::sleep(Duration::from_millis(3_000));
    assert!(guest.status().paused_here);
    let sent = guest_player.commands.lock().clone();
    assert!(!sent.iter().any(|c| matches!(c, Command::Play | Command::PlayTracks { .. })), "{sent:?}");
    assert!(!guest.refuses(&Command::Play, PlaybackSettings::default), "they can come back");
    guest.leave();
    room.leave();
}

/// The real thing, through Cloudflare: fetches cloudflared, opens a tunnel and
/// joins through it. `GENGFI_TUNNEL_DIR` keeps the program between runs.
#[test]
#[ignore = "uses the network"]
fn live_tunnel() {
    let dir = std::env::var_os("GENGFI_TUNNEL_DIR").map_or_else(std::env::temp_dir, Into::into);
    let player = Arc::new(FakePlayer::default());
    *player.snapshot.lock() = playing("dQw4w9WgXcQ", 61_000);
    let mut room = host(player.clone());
    let since = Instant::now();
    room.open_tunnel(&dir).unwrap();
    while room.status().invite.is_none() {
        assert!(since.elapsed() < Duration::from_secs(180), "{:?}", room.status());
        std::thread::sleep(Duration::from_millis(100));
    }
    println!("open after {} ms", since.elapsed().as_millis());
    let link = room.status().invite_link().unwrap();
    let since = Instant::now();
    follows(player, room, |p| {
        let guest = Room::join(p, &link, "Alex", None, None).expect("joined");
        println!("joined after {} ms", since.elapsed().as_millis());
        guest
    });
}

/// The relay, on this PC (`npx wrangler dev --port 8787` in `relay/`) or the
/// real one: `GENGFI_RELAY` is its `host:port`.
fn at_the_relay(player: Arc<FakePlayer>) -> (Room, relay::Server, RoomInvite) {
    let address = std::env::var("GENGFI_RELAY").unwrap_or_else(|_| "127.0.0.1:8787".into());
    let (name, port) = address.rsplit_once(':').expect("host:port");
    let server = relay::Server { host: name.into(), port: port.parse().expect("port"), tls: port == "443" };
    let mut room = host(player);
    let since = Instant::now();
    room.open_through(Some(server.clone()), Path::new("/nonexistent")).unwrap();
    wait_for("the relay", || room.status().invite.is_some());
    println!("open after {} ms", since.elapsed().as_millis());
    let invite = room.status().invite.unwrap();
    assert!(invite.relayed() && room.status().tunnel == gengfi_model::api::TunnelState::Ready);
    (room, server, invite)
}

fn by_relay(player: Arc<FakePlayer>, server: &relay::Server, invite: &RoomInvite, name: &str) -> Result<Room> {
    Room::join_by(player, Way::Relay(server.clone(), invite.clone()), name, None, None)
}

#[test]
#[ignore = "needs the relay"]
fn relay_a_guest_follows_the_host() {
    let player = Arc::new(FakePlayer::default());
    *player.snapshot.lock() = playing("dQw4w9WgXcQ", 61_000);
    let (room, server, invite) = at_the_relay(player.clone());
    let since = Instant::now();
    follows(player, room, |p| {
        let guest = by_relay(p, &server, &invite, "Alex").expect("joined");
        println!("joined after {} ms", since.elapsed().as_millis());
        guest
    });
    assert!(by_relay(Arc::default(), &server, &invite, "Late").is_err(), "closed for good");
}

#[test]
#[ignore = "needs the relay"]
fn relay_guests_are_kept_apart_and_need_the_key() {
    let (room, server, invite) = at_the_relay(Arc::default());
    let wrong = RoomInvite::new(&invite.tunnel, &"0".repeat(32)).unwrap();
    assert_eq!(by_relay(Arc::default(), &server, &wrong, "Eve").unwrap_err().message, WRONG_KEY);
    // Nobody takes the host's place without its secret.
    let path = format!("/host/{}", invite.tunnel);
    assert!(Conn::connect_relay(&server, &path, Some("guess")).is_err());
    assert!(Conn::connect_relay(&server, &path, None).is_err());

    let (other, _, elsewhere) = at_the_relay(Arc::default());
    let alex = by_relay(Arc::default(), &server, &invite, "Alex").unwrap();
    let lea = by_relay(Arc::default(), &server, &invite, "Lea").unwrap();
    let nox = by_relay(Arc::default(), &server, &elsewhere, "Nox").unwrap();
    wait_for("both guests", || room.status().members.len() == 2);
    wait_for("the other room's", || other.status().members == ["Nox"]);
    alex.say("hi", None).unwrap();
    wait_for("the chat", || lea.status().chat.len() == 1);
    assert!(nox.status().chat.is_empty() && other.status().chat.is_empty());
    alex.leave();
    wait_for("Alex to be gone", || room.status().members == ["Lea"]);
    assert!(lea.status().connected);
}

#[test]
fn without_the_relay_another_way_is_tried() {
    // A port nobody listens on.
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let room = host(Arc::default());
    let server = relay::Server { host: "127.0.0.1".into(), port, tls: false };
    let since = Instant::now();
    assert!(relay::keep_open(&server, &room.shared, &room.board().unwrap()).is_err());
    assert!(room.status().invite.is_none());
    // Three tries and the waits between them. Windows takes 2 s to see that a
    // port is closed.
    assert!(since.elapsed() < Duration::from_secs(20), "{:?}", since.elapsed());
}

#[test]
fn the_room_talks_and_proposes_songs() {
    let (room, port, key) = through_tunnel(Arc::new(FakePlayer::default()));
    room.say("Welcome", None).unwrap();
    let join = |name: &str| {
        Room::join_by(Arc::new(FakePlayer::default()), Way::Loopback(port, key.clone()), name, None, None)
            .expect("joined")
    };
    let (alex, lea) = (join("Alex"), join("Lea"));
    wait_for("what was said before", || alex.status().chat.len() == 1);
    assert!(alex.status().chat[0].host && alex.status().can_chat);
    let song = Track {
        video_id: VideoId::new("dQw4w9WgXcQ"),
        title: "Song".into(),
        set_video_id: Some("private".into()),
        ..Default::default()
    };
    alex.say("  this one\n ", Some(&song)).unwrap();
    for seen in [&room, &alex, &lea] {
        wait_for("the proposal", || seen.status().chat.len() == 2);
        let said = seen.status().chat[1].clone();
        assert_eq!((said.name.as_str(), said.host, said.text.as_str()), ("Alex", false, "this one"));
        let track = said.track.unwrap();
        assert_eq!((track.video_id.as_str(), track.set_video_id), ("dQw4w9WgXcQ", None));
    }
    // Nothing to say, or a file of one's own.
    assert!(alex.say(" \n", None).is_err());
    assert!(alex.say("", Some(&Track { video_id: VideoId::new("local:1"), ..Default::default() })).is_err());
    // Someone who talks too much isn't heard, but stays.
    for _ in 0..3 {
        for n in 0..6 {
            lea.say(&format!("{n}"), None).unwrap();
        }
        wait_for("them to leave", || lea.shared.outbox.lock().is_empty());
    }
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(room.status().chat.len(), 2 + MAX_SAID as usize);
    assert!(lea.status().connected);
}

#[test]
fn the_chat_forgets_the_oldest() {
    let room = host(Arc::new(FakePlayer::default()));
    for n in 0..CHAT_KEPT + 5 {
        room.say(&format!("{n}"), None).unwrap();
    }
    let chat = room.status().chat;
    assert_eq!((chat.len(), chat[0].text.as_str(), chat[0].id), (CHAT_KEPT, "5", 6));
    room.say(&"a".repeat(5_000), None).unwrap();
    assert_eq!(room.status().chat.last().unwrap().text.len(), MAX_ROOM_TEXT);
}

#[test]
fn photos_are_shown_but_only_from_youtube() {
    let ok = "https://yt3.ggpht.com/abc=s88";
    let player = || Arc::new(FakePlayer::default());
    let mut room = Room::host(player(), "Ben", Some(ok)).unwrap();
    let port = room.listen_loopback().unwrap();
    let key = room.board().unwrap().tunnel_key.lock().clone();
    let alex = Room::join_by(player(), Way::Loopback(port, key.clone()), "Alex", Some(ok), None).unwrap();
    let eve =
        Room::join_by(player(), Way::Loopback(port, key), "Eve", Some("https://evil.example/a.png"), None).unwrap();
    assert_eq!(eve.status().host_photo.as_deref(), Some(ok));
    for seen in [&room, &alex, &eve] {
        wait_for("both", || seen.status().photos == [Some(ok.to_owned()), None]);
    }
}

#[test]
fn no_radio_of_the_guests_own_follows_the_hosts_songs() {
    let player = FakePlayer::default();
    let mut local = playing("dQw4w9WgXcQ", 0);
    local.autoplay = true;
    let mut sound = Borrowed::default();
    sound.match_host(&player, &local, 1_000);
    sound.match_host(&player, &local, 1_000);
    let said = || player.commands.lock().drain(..).collect::<Vec<_>>();
    assert_eq!(said(), [Command::SetAutoplay { enabled: false }]);
    sound.give_back(&player);
    assert_eq!(said(), [Command::SetAutoplay { enabled: true }], "theirs again after the room");
}

#[test]
fn the_host_knows_who_hears_the_same_thing() {
    use gengfi_model::api::RoomStep;
    let (host_player, guest_player) = (Arc::new(FakePlayer::default()), Arc::new(FakePlayer::default()));
    *host_player.snapshot.lock() = playing("dQw4w9WgXcQ", 61_000);
    let (room, port, key) = through_tunnel(host_player.clone());
    let guest = Room::join_by(guest_player.clone(), Way::Loopback(port, key), "Alex", None, None).expect("joined");
    let step = |room: &Room| room.status().syncs.first().map(|s| s.step);
    wait_for("the song to load", || step(&room) == Some(RoomStep::CatchingUp));
    *guest_player.snapshot.lock() = playing("dQw4w9WgXcQ", 61_000);
    *host_player.snapshot.lock() = playing("dQw4w9WgXcQ", 61_000);
    wait_for("both to be together", || step(&room) == Some(RoomStep::InStep));
    assert_eq!(guest.status().sync.step, RoomStep::InStep);
    // Another song plays there: seen at once.
    *guest_player.snapshot.lock() = playing("aaaaaaaaaaa", 5_000);
    wait_for("the difference to be seen", || step(&room) == Some(RoomStep::CatchingUp));
}

#[test]
fn guests_see_the_whole_queue_however_long() {
    let (host_player, guest_player) = (Arc::new(FakePlayer::default()), Arc::new(FakePlayer::default()));
    // The longest names there can be, far more than one message holds.
    let long = |n: usize| Track {
        video_id: VideoId::new(format!("{n:011}")),
        title: "é".repeat(200),
        artists: vec![gengfi_model::ArtistRef { name: "é".repeat(100), id: None }; 8],
        ..Default::default()
    };
    *host_player.upcoming.lock() = (0..ROOM_QUEUE + 30).map(long).collect();
    *host_player.snapshot.lock() = playing("dQw4w9WgXcQ", 61_000);
    let (room, port, key) = through_tunnel(host_player.clone());
    let guest = Room::join_by(guest_player, Way::Loopback(port, key), "Alex", None, None).expect("joined");
    wait_for("the queue", || guest.status().queue.len() == ROOM_QUEUE);
    let (here, there) = (guest.status(), room.status());
    assert_eq!((&here.queue, here.queue_len), (&there.queue, ROOM_QUEUE + 30), "in the same order");
    assert_eq!((here.queue_added, here.queue_from.as_deref()), (1, Some("Mix")));
    // One is added, the others are gone.
    *host_player.upcoming.lock() = vec![long(7)];
    host_player.snapshot.lock().queue_version += 1;
    wait_for("the new queue", || guest.status().queue_len == 1 && guest.status().queue.len() == 1);
    assert!(guest.status().connected);
}

#[test]
fn a_guest_leads_the_music() {
    let players: Vec<_> = (0..3).map(|_| Arc::new(FakePlayer::default())).collect();
    *players[0].snapshot.lock() = playing("dQw4w9WgXcQ", 61_000);
    *players[0].upcoming.lock() = vec![Track { video_id: VideoId::new("aaaaaaaaaaa"), ..Default::default() }];
    let (room, port, key) = through_tunnel(players[0].clone());
    let join = |n: usize, name: &str| {
        Room::join_by(players[n].clone(), Way::Loopback(port, key.clone()), name, None, None).expect("joined")
    };
    let lea = join(1, "Lea");
    let tom = join(2, "Tom");
    wait_for("everybody", || room.status().member_ids.len() == 2 && lea.status().queue.len() == 1);
    let pause = |r: &Room| r.refuses(&Command::Pause, PlaybackSettings::default);
    assert!(!pause(&room) && pause(&lea) && pause(&tom));
    assert!(lea.hand_over(None).is_err(), "only the host decides");

    let id = room.status().member_ids[0];
    players[1].commands.lock().clear();
    // Changed at the very last moment.
    *players[0].upcoming.lock() = vec![Track { video_id: VideoId::new("bbbbbbbbbbb"), ..Default::default() }];
    room.hand_over(Some(id)).unwrap();
    wait_for("Lea leads", || lea.status().leading && tom.status().lead.as_deref() == Some("Lea"));
    assert!(pause(&room) && !pause(&lea) && pause(&tom));
    assert_eq!(room.status().managed_by(), Some("Lea"));
    // The songs to come go on at Lea's.
    let goes_on = |p: &FakePlayer| {
        p.commands.lock().iter().any(
            |c| matches!(c, Command::SetUpNext { tracks, added: 1 } if tracks[0].video_id.as_str() == "bbbbbbbbbbb"),
        )
    };
    wait_for("the queue at Lea's", || goes_on(&players[1]));
    // Her song plays at the host's and at Tom's.
    *players[1].snapshot.lock() = playing("9bZkp7q19f0", 5_000);
    let plays = |p: &FakePlayer| p.commands.lock().iter().any(|c| format!("{c:?}").contains("9bZkp7q19f0"));
    wait_for("the host and Tom follow", || plays(&players[0]) && plays(&players[2]));

    room.hand_over(None).unwrap();
    wait_for("the host leads again", || !lea.status().leading && tom.status().lead.is_none());
    assert!(!pause(&room) && pause(&lea));
    // Lea leads, then leaves: the music is the host's again.
    room.hand_over(Some(id)).unwrap();
    wait_for("Lea leads again", || lea.status().leading);
    lea.leave();
    wait_for("the host's music", || room.status().lead.is_none() && tom.status().lead.is_none());
    assert!(!pause(&room));
}

#[test]
fn a_removed_guest_stays_out() {
    let (room, port, key) = through_tunnel(Arc::new(FakePlayer::default()));
    let join = |name: &str, device: &str| {
        Room::join_by(Arc::new(FakePlayer::default()), Way::Loopback(port, key.clone()), name, None, Some(device))
    };
    let eve = join("Eve", "eve's").expect("joined");
    let tom = join("Tom", "tom's").expect("joined");
    wait_for("both", || room.status().member_ids.len() == 2);
    assert!(tom.remove(0).is_err(), "only the host decides");
    room.remove(room.status().member_ids[0]).unwrap();
    wait_for("Eve is out", || {
        !eve.status().connected && !eve.status().reconnecting && room.status().members == ["Tom"]
    });
    assert_eq!(eve.status().error.as_deref(), Some(REMOVED));
    assert_eq!(join("Someone else", "eve's").unwrap_err().message, REMOVED, "another name doesn't help");
    assert!(tom.status().connected);
    assert!(join("Eve", "another Eve's").is_ok(), "the name isn't what counts");
}

#[test]
fn a_guest_who_does_not_lead_cannot_change_the_music() {
    let host = Arc::new(FakePlayer::default());
    *host.snapshot.lock() = playing("dQw4w9WgXcQ", 61_000);
    let (room, port, key) = through_tunnel(host);
    let mut c = Way::Loopback(port, key.clone()).connect().unwrap();
    c.send(&Message::Hello { v: 2, key, name: "Eve".into(), guest: None, photo: None, leads: true }).unwrap();
    wait_for("the host's song", || room.board().unwrap().state.lock().1.is_some());
    let state = RemoteState::of(&playing("9bZkp7q19f0", 5_000), None, gengfi_model::time::now_ms(), 0);
    c.send(&Message::State(state)).unwrap();
    std::thread::sleep(Duration::from_millis(600));
    let shown = room.board().unwrap().state.lock().1.clone().unwrap();
    assert!(!format!("{shown:?}").contains("9bZkp7q19f0"));
}
