use super::*;
use gengfi_model::player::QueueItem;
use gengfi_model::{Track, VideoId};

#[derive(Default)]
struct FakePlayer {
    snapshot: Mutex<PlayerSnapshot>,
    commands: Mutex<Vec<Command>>,
}

impl Player for FakePlayer {
    fn snapshot(&self) -> PlayerSnapshot {
        self.snapshot.lock().clone()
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
        ..Default::default()
    }
}

#[test]
fn a_guest_follows_the_host_and_learns_when_it_leaves() {
    let host_player = Arc::new(FakePlayer::default());
    *host_player.snapshot.lock() = playing("dQw4w9WgXcQ", 61_000);
    let room = Room::host(host_player.clone(), "Ben", false).expect("room");
    let status = room.status();
    assert_eq!(status.role, Some(RoomRole::Host));
    let code = status.code.expect("code");
    assert!(status.reachability.contains(&"router-closed".to_owned()), "{:?}", status.reachability);

    let guest_player = Arc::new(FakePlayer::default());
    let guest = Room::join(guest_player.clone(), &code, "Alex").expect("joined");
    assert_eq!(guest.status().host_name, "Ben");
    wait_for("the guest to load the song", || {
        let c = guest_player.commands.lock();
        c.len() >= 2
            && matches!(&c[0], Command::PlayTracks { tracks, .. } if tracks[0].video_id.as_str() == "dQw4w9WgXcQ")
    });
    assert_eq!(guest_player.commands.lock()[1], Command::Seek { position_ms: 61_000 });
    wait_for("the host to list the guest", || room.status().members == ["Alex"]);
    wait_for("the guest to see the members", || guest.status().members == ["Alex"]);

    // The host pauses: the guest (now on the song) pauses too.
    *guest_player.snapshot.lock() = playing("dQw4w9WgXcQ", 61_500);
    guest_player.commands.lock().clear();
    host_player.snapshot.lock().status = PlaybackStatus::Paused;
    wait_for("the guest to pause", || guest_player.commands.lock().contains(&Command::Pause));

    room.leave();
    wait_for("the guest to notice", || !guest.status().connected);
    assert_eq!(guest.status().error.as_deref(), Some("the host closed the room"));
}

#[test]
fn a_wrong_key_or_a_bad_code_is_refused() {
    let room = Room::host(Arc::new(FakePlayer::default()), "Ben", false).expect("room");
    let mut code = decode(&room.status().code.unwrap()).unwrap();
    code.key = "ffffffffffffffffffffffffffffffff".into();
    let err = Room::join(Arc::new(FakePlayer::default()), &encode(&code), "Eve").unwrap_err();
    assert!(err.to_string().contains("wrong room code"), "{err}");
    assert!(room.status().members.is_empty());
    assert!(Room::join(Arc::new(FakePlayer::default()), "not a code", "Eve").is_err());
}

#[test]
fn garbage_on_the_room_port_is_dropped() {
    let room = Room::host(Arc::new(FakePlayer::default()), "Ben", false).expect("room");
    let addr = decode(&room.status().code.unwrap()).unwrap().addresses[0];
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).expect("connect");
    let _ = s.write_all(&vec![b'x'; 70 * 1024]);
    let mut buf = [0u8; 16];
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    // The host closes the connection without answering.
    assert!(matches!(std::io::Read::read(&mut s, &mut buf), Ok(0) | Err(_)));
    assert!(room.status().members.is_empty());
}
