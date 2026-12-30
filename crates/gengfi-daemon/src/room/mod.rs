//! Listening rooms: the PC that opens a room serves it itself; friends'
//! Geng-fi connect to it and follow its music (each plays the songs from
//! YouTube on its own: only "which song, where, playing or not" travels).
//!
//! Friends come in through Geng-fi's relay on Cloudflare ([`relay`]) or, when it
//! can't be used, a Cloudflare tunnel ([`tunnel`]): both work behind any router
//! and show nobody this PC's address. Or they come directly ([`router`]) on
//! the same network and wherever the router opens a port. All only speak this
//! protocol ([`conn`]), to guests holding the room's secret key; the local API
//! is another server, never reachable from here.
//!
//! guest → host: `hello` (key, name), `ping`, `say` (words or a song), `sync`
//! (how it follows);
//! host → guest: `welcome` (host name) or `denied`, then `state` and
//! `members` whenever they change (and every few seconds), `queue` (the songs
//! to come), `chat`, `pong`,
//! `closed`.
//!
//! The host stamps each `state` with its clock; guests measure how far their
//! own clock is from it with `ping` and `pong` ([`clock`]), so the time a
//! message spends on its way doesn't delay them. The host may hand the music to
//! a guest (`lead`): that guest then sends `state` and `queue`, which the host
//! passes on and follows too. Every field added since the
//! first version is optional: older and newer Geng-fi share a room.

mod clock;
mod code;
mod conn;
mod follow;
mod relay;
mod router;
mod tunnel;

pub use code::{RoomCode, decode, encode};
pub use follow::RemoteState;

use clock::Clock;
use conn::{Conn, Received};
use gengfi_model::api::{MAX_ROOM_TEXT, ROOM_QUEUE, RoomMessage, RoomRole, RoomStatus, RoomStep, RoomSync};
use gengfi_model::listen::{ListenLink, RoomInvite, clean_name, clean_text};
use gengfi_model::settings::SoundEffect;
use gengfi_model::{Command, GengfiError, PlaybackSettings, PlaybackStatus, PlayerSnapshot, RepeatMode, Result, Track};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Ports tried first for direct connections (any free port otherwise).
const PORTS: std::ops::RangeInclusive<u16> = 47820..=47829;
/// Most guests in a room.
pub const MAX_GUESTS: usize = 12;
/// Connections open at once, those that haven't shown the key yet included.
const MAX_CONNECTIONS: usize = MAX_GUESTS + 8;
/// The host repeats its state this often (and on every change).
const STATE_EVERY: Duration = Duration::from_secs(3);
/// A connection silent this long is dropped (guests ping every few seconds).
const SILENCE: Duration = Duration::from_secs(20);
/// The host repeats its state every few seconds: without news for this long, a
/// guest makes the connection again.
const NO_NEWS: Duration = Duration::from_secs(10);
/// A guest says how it follows this often, and on changes (at most each second).
const SYNC_EVERY: Duration = Duration::from_secs(3);
/// Messages a guest may send in ten seconds: it only has pings to send.
const MAX_IN_TEN_SECS: u32 = 60;
/// The same for the one whose music plays: states, and pages of the queue.
const MAX_LEADING: u32 = 400;
/// Chat messages kept, and shown to those who come in.
const CHAT_KEPT: usize = 50;
/// Chat messages a guest may send in ten seconds; the others are ignored.
const MAX_SAID: u32 = 8;
/// Songs of the queue in one message: far from [`conn::MAX_MESSAGE`].
const QUEUE_PAGE: usize = 10;
/// How soon the host's changes are noticed, with and without guests.
const WATCH: Duration = Duration::from_millis(100);
const WATCH_ALONE: Duration = Duration::from_millis(500);
/// How long a guest's thread listens before it looks for something to send.
const TURN: Duration = Duration::from_millis(50);
/// A guest that lost the host tries again for this long.
const RETRY_FOR: Duration = Duration::from_secs(120);
/// The host may be coming back, or its tunnel be new.
const JOIN_TRIES: u32 = 4;
const STACK: usize = 512 * 1024;

const FULL: &str = "the room is full";
const WRONG_KEY: &str = "wrong room code";
const REMOVED: &str = "the host removed you from the room";

/// The songs that come after the current one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Upcoming {
    /// The first ones.
    pub tracks: Vec<Track>,
    /// How many in all.
    pub total: usize,
    /// How many of the first ones were added by hand.
    pub added: usize,
    /// Name of the playlist that goes on after them.
    pub from: Option<String>,
}

impl Upcoming {
    /// As the room shows them: only what the others can play.
    fn listed(self) -> Upcoming {
        let added = self.tracks.iter().take(self.added).filter_map(follow::listed).count();
        Upcoming { tracks: self.tracks.iter().filter_map(follow::listed).collect(), added, ..self }
    }

    fn show(self, status: &mut RoomStatus) {
        status.queue = self.tracks;
        status.queue_len = self.total;
        status.queue_added = self.added;
        status.queue_from = self.from;
    }
}

/// What the room needs from the player.
pub trait Player: Send + Sync + 'static {
    fn snapshot(&self) -> PlayerSnapshot;
    fn dispatch(&self, command: Command) -> Result<()>;
    /// The first songs that come after the current one.
    fn upcoming(&self) -> Upcoming {
        Upcoming::default()
    }
}

impl Player for gengfi_core::engine::EngineHandle {
    fn snapshot(&self) -> PlayerSnapshot {
        gengfi_core::engine::EngineHandle::snapshot(self)
    }
    fn dispatch(&self, command: Command) -> Result<()> {
        gengfi_core::engine::EngineHandle::dispatch(self, command)
    }
    fn upcoming(&self) -> Upcoming {
        let queue = self.queue();
        let first = queue.current_index.map_or(0, |i| i + 1);
        let total = queue.items.len().saturating_sub(first);
        let goes_on = queue.items.get(first + queue.added);
        let from = goes_on.and_then(|i| i.origin.as_ref()).and_then(|o| o.title.clone());
        let tracks = queue.items.into_iter().skip(first).take(ROOM_QUEUE).map(|i| i.track).collect();
        Upcoming { tracks, total, added: queue.added, from }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)] // read and used at once, never stored
enum Message {
    Hello {
        v: u32,
        key: String,
        name: String,
        /// Random, the same when a guest comes back after losing the connection.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        guest: Option<String>,
        /// Address of the guest's profile photo.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        photo: Option<String>,
        /// This guest can be handed the music.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        leads: bool,
    },
    Ping {
        /// The guest's clock, returned in `pong`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<u64>,
    },
    Pong {
        at: u64,
        /// The host's clock when it answered.
        host: u64,
    },
    Welcome {
        host: String,
        /// The host reads `say`.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        chat: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        photo: Option<String>,
    },
    Denied {
        why: String,
    },
    State(RemoteState),
    Members {
        names: Vec<String>,
        #[serde(default)]
        photos: Vec<Option<String>>,
    },
    /// Whose music everybody follows: a guest's, or the host's.
    Lead {
        #[serde(default)]
        you: bool,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        at: Option<usize>,
    },
    /// A guest's words, or a song it proposes.
    Say {
        #[serde(default)]
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        track: Option<Track>,
    },
    /// How this guest follows the host.
    Sync(RoomSync),
    /// The host's songs to come, a few per message: a long one is refused.
    /// `from` is the rank of the first, `last` ends the list.
    Queue {
        #[serde(default)]
        from: usize,
        #[serde(default)]
        last: bool,
        tracks: Vec<Track>,
        #[serde(default)]
        total: usize,
        #[serde(default)]
        added: usize,
        /// Name of the playlist that goes on after them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        playlist: Option<String>,
    },
    /// What someone in the room said.
    Chat(RoomMessage),
    Closed,
    /// From a newer version.
    #[serde(other)]
    Unknown,
}

/// Shared state of an open room.
#[derive(Default)]
struct Shared {
    status: Mutex<RoomStatus>,
    stop: AtomicBool,
    /// This guest just paused for themselves.
    hold: AtomicBool,
    /// What this guest still has to say.
    outbox: Mutex<Vec<Message>>,
}

/// What may be said: `None` when nothing is left of it. Both sides check.
fn checked(text: &str, track: Option<&Track>) -> Option<(String, Option<Track>)> {
    let (text, track) = (clean_text(text, MAX_ROOM_TEXT), track.and_then(follow::shared));
    (!text.is_empty() || track.is_some()).then_some((text, track))
}

/// Adds a message to the chat, forgetting the oldest.
fn keep(chat: &mut Vec<RoomMessage>, message: RoomMessage) {
    if chat.len() >= CHAT_KEPT {
        chat.remove(0);
    }
    chat.push(message);
}

/// Host: shows what `name` said to everybody.
fn say_to_all(shared: &Shared, name: &str, host: bool, text: String, track: Option<Track>) {
    let mut status = shared.status.lock();
    let id = status.chat.last().map_or(1, |m| m.id + 1);
    keep(&mut status.chat, RoomMessage { id, name: name.to_owned(), host, text, track });
}

/// What every guest is told. Each guest's thread sends what it hasn't yet.
struct Board {
    started: Instant,
    state: Mutex<(u64, Option<RemoteState>)>,
    members: Mutex<(u64, Vec<String>, Vec<Option<String>>)>,
    queue: Mutex<(u64, Upcoming)>,
    guests: Mutex<Vec<Guest>>,
    /// The guest the music was handed to.
    lead: Mutex<Option<u64>>,
    /// Tokens of the guests removed: they don't come back.
    removed: Mutex<Vec<String>>,
    connections: AtomicUsize,
    /// Keys that open the room: the direct code's and the tunnel's. Two, so
    /// that a published invitation can be cancelled without the friends' code.
    direct_key: String,
    tunnel_key: Mutex<String>,
}

impl Board {
    /// The host's clock, in ms.
    fn now(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }
}

/// A connected guest, as the host sees it.
struct Guest {
    id: u64,
    name: String,
    photo: Option<String>,
    sync: RoomSync,
    /// See `Message::Hello::guest`.
    token: Option<String>,
    /// Can be handed the music.
    leads: bool,
    /// Set when the same guest came back: this connection is a dead one.
    replaced: Arc<AtomicBool>,
    /// The host removed this guest.
    removed: Arc<AtomicBool>,
}

/// An open room (hosted or joined). Dropping it leaves the room.
pub struct Room {
    shared: Arc<Shared>,
    /// Sockets to shut down to wake the threads.
    sockets: Arc<Mutex<Vec<TcpStream>>>,
    listeners: Vec<SocketAddr>,
    mapping: Option<router::Mapping>,
    /// Host only.
    board: Option<Arc<Board>>,
    /// The host's.
    player: Option<Arc<dyn Player>>,
    tunnel: Option<tunnel::Tunnel>,
    /// The user opened the room for friends, rather than only the Discord switch.
    for_friends: bool,
    /// The thread following the host, to wait for: it puts settings back.
    follower: Option<std::thread::JoinHandle<()>>,
}

impl std::fmt::Debug for Room {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Room").field("role", &self.shared.status.lock().role).finish_non_exhaustive()
    }
}

fn new_key() -> Result<String> {
    gengfi_win::random::hex(gengfi_model::listen::KEY_LEN / 2)
        .map_err(|e| GengfiError::io(format!("no secure random bytes: {e}")))
}

/// What a host knows this PC by, in the room of `key`.
fn token_of(device: &str, key: &str) -> String {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(format!("geng-fi room {key} {device}"));
    hash.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

/// A name to show, never empty.
fn name_or_default(name: &str) -> String {
    let n = clean_name(name);
    if n.is_empty() { "Geng-fi".into() } else { n }
}

/// A profile photo to show: only from where YouTube keeps them, so that nobody
/// makes the others' Geng-fi call a server of their choice.
fn photo_of(url: Option<&str>) -> Option<String> {
    url.filter(|u| follow::from_youtube(u)).map(str::to_owned)
}

impl Room {
    pub fn status(&self) -> RoomStatus {
        self.shared.status.lock().clone()
    }

    pub fn is_host(&self) -> bool {
        self.board.is_some()
    }

    /// `command` is the host's to give. The settings are only asked of a guest.
    pub fn refuses(&self, command: &Command, settings: impl FnOnce() -> PlaybackSettings) -> bool {
        if self.shared.status.lock().managed_by().is_none() {
            return false;
        }
        let settings = settings();
        self.shared.status.lock().refuses(command, &settings)
    }

    /// A guest pauses for themselves only: the host's music goes on, and `play`
    /// catches up with it.
    pub fn pause_here(&self) {
        let mut status = self.shared.status.lock();
        if status.managed_by().is_some() {
            status.paused_here = true;
            self.shared.hold.store(true, Ordering::Relaxed);
        }
    }

    /// Opens a room on this PC. Nobody can come in before [`Room::open_tunnel`]
    /// or [`Room::open_direct`].
    pub fn host(player: Arc<dyn Player>, name: &str, photo: Option<&str>) -> Result<Room> {
        let shared = Arc::new(Shared::default());
        *shared.status.lock() = RoomStatus {
            role: Some(RoomRole::Host),
            host_name: name_or_default(name),
            connected: true,
            can_chat: true,
            host_photo: photo_of(photo),
            ..Default::default()
        };
        let board = Arc::new(Board {
            started: Instant::now(),
            state: Mutex::default(),
            members: Mutex::default(),
            queue: Mutex::default(),
            guests: Mutex::default(),
            lead: Mutex::default(),
            removed: Mutex::default(),
            connections: AtomicUsize::new(0),
            direct_key: new_key()?,
            tunnel_key: Mutex::new(new_key()?),
        });
        let (shared2, board2, player2) = (shared.clone(), board.clone(), player.clone());
        spawn("gengfi-room-host", move || watch_loop(player2, shared2, board2));
        Ok(Room {
            shared,
            sockets: Arc::default(),
            listeners: Vec::new(),
            mapping: None,
            board: Some(board),
            player: Some(player),
            tunnel: None,
            for_friends: false,
            follower: None,
        })
    }

    /// Hands the music to a guest, or takes it back (`None`).
    pub fn hand_over(&self, member: Option<u64>) -> Result<()> {
        let board = self.board()?;
        if let Some(id) = member {
            match board.guests.lock().iter().find(|g| g.id == id) {
                None => return Err(GengfiError::invalid("this guest left the room")),
                Some(g) if !g.leads => return Err(GengfiError::unsupported("this guest needs a newer Geng-fi")),
                Some(_) => {}
            }
        }
        if board.lead.lock().is_none()
            && let Some(player) = &self.player
        {
            // The queue goes on at the guest's: as it is now.
            show_queue(&self.shared, &board, player.upcoming().listed());
        }
        *board.lead.lock() = member;
        publish_members(&self.shared, &board);
        Ok(())
    }

    /// Sends a guest out, for as long as the room is open.
    pub fn remove(&self, member: u64) -> Result<()> {
        let board = self.board()?;
        let guests = board.guests.lock();
        let guest =
            guests.iter().find(|g| g.id == member).ok_or_else(|| GengfiError::invalid("this guest left the room"))?;
        board.removed.lock().extend(guest.token.clone());
        guest.removed.store(true, Ordering::Relaxed);
        Ok(())
    }

    /// Writes in the chat, or proposes a song there.
    pub fn say(&self, text: &str, track: Option<&Track>) -> Result<()> {
        let (text, track) =
            checked(text, track).ok_or_else(|| GengfiError::invalid("only songs from YouTube can be proposed"))?;
        let status = self.status();
        if self.is_host() {
            say_to_all(&self.shared, &status.host_name, true, text, track);
            return Ok(());
        }
        if !status.connected {
            return Err(GengfiError::network("not connected to the room"));
        }
        if !status.can_chat {
            return Err(GengfiError::unsupported("the host's Geng-fi is too old for the chat"));
        }
        let mut outbox = self.shared.outbox.lock();
        if outbox.len() >= MAX_SAID as usize {
            return Err(GengfiError::invalid("too many messages at once"));
        }
        outbox.push(Message::Say { text, track });
        Ok(())
    }

    fn board(&self) -> Result<Arc<Board>> {
        self.board.clone().ok_or_else(|| GengfiError::invalid("only the host can do this"))
    }

    /// Lets guests in through Cloudflare (the relay, else a tunnel), in the
    /// background: see the status. Cloudflare's program for tunnels is kept in
    /// `dir`.
    pub fn open_tunnel(&mut self, dir: &Path) -> Result<()> {
        self.open_through(relay::Server::ours(), dir)
    }

    fn open_through(&mut self, relay: Option<relay::Server>, dir: &Path) -> Result<()> {
        if self.tunnel.is_some() {
            return Ok(());
        }
        let port = self.listen_loopback()?;
        self.tunnel = Some(tunnel::Tunnel::open(relay, dir, port, self.shared.clone(), self.board()?));
        Ok(())
    }

    /// Serves the room on this PC only, for cloudflared; the port it is on.
    fn listen_loopback(&mut self) -> Result<u16> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|e| GengfiError::io(e.to_string()))?;
        self.listen(listener, Door::Tunnel)
    }

    fn listen(&mut self, listener: TcpListener, door: Door) -> Result<u16> {
        let addr = listener.local_addr().map_err(|e| GengfiError::io(e.to_string()))?;
        let (shared, board) = (self.shared.clone(), self.board()?);
        self.listeners.push(addr);
        spawn("gengfi-room-accept", move || accept_loop(listener, door, shared, board));
        Ok(addr.port())
    }

    /// Lets guests in directly: `open_router` asks the home router to let
    /// friends in (UPnP); tests skip it.
    pub fn open_direct(&mut self, open_router: bool) -> Result<()> {
        if self.shared.status.lock().code.is_some() {
            return Ok(());
        }
        let board = self.board()?;
        let (v4, port) = bind_v4()?;
        // IPv6 on the same port when the system has it.
        let v6 = TcpListener::bind((Ipv6Addr::UNSPECIFIED, port)).ok();
        let lan = local_ip(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)));
        let global_v6 = local_ip(IpAddr::V6("2001:4860:4860::8888".parse().expect("address"))).filter(is_global);
        let mapping = if open_router { router::open(port, lan, global_v6) } else { None };

        let mut reach = Vec::new();
        let mut addresses = Vec::new();
        if let Some(m) = &mapping {
            if let Some(ip) = m.external_v4 {
                addresses.push(SocketAddr::new(ip, port));
                reach.push(format!("router:{ip}"));
            }
            if m.pinhole.is_some() {
                reach.push("ipv6-firewall".into());
            }
        }
        if let (Some(ip), Some(_)) = (global_v6, &v6) {
            addresses.push(SocketAddr::new(ip, port));
            reach.push(format!("ipv6:{ip}"));
        }
        match lan {
            Some(ip) if !ip.is_loopback() => addresses.push(SocketAddr::new(ip, port)),
            // No network: same-PC only (tests).
            _ => addresses.push(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)),
        }
        if mapping.as_ref().is_none_or(|m| m.external_v4.is_none()) {
            reach.push("router-closed".into());
        }
        self.mapping = mapping;
        for listener in std::iter::once(v4).chain(v6) {
            self.listen(listener, Door::Direct)?;
        }
        let mut status = self.shared.status.lock();
        status.code = Some(encode(&RoomCode { addresses, key: board.direct_key.clone() }));
        status.reachability = reach;
        Ok(())
    }

    /// Remembers who the room is open for: the user's friends, and (or) anyone
    /// who sees the user's Discord profile.
    pub fn opened_for(&mut self, public: bool) {
        if public {
            self.shared.status.lock().public = true;
        } else {
            self.for_friends = true;
        }
    }

    /// The published invitation stops working. `false` when nobody else was
    /// invited: the room has no reason to stay open.
    pub fn unpublish(&mut self) -> bool {
        if !std::mem::take(&mut self.shared.status.lock().public) {
            return true;
        }
        if !self.for_friends {
            return false;
        }
        if let (Some(board), Ok(key)) = (&self.board, new_key()) {
            *board.tunnel_key.lock() = key.clone();
            let mut status = self.shared.status.lock();
            status.invite = status.invite.take().and_then(|i| RoomInvite::new(&i.tunnel, &key));
        }
        true
    }

    /// Joins the room of `code` (an invitation link or a room code), following
    /// its music on `player`. `device` is a secret of this PC, the same every
    /// time: a guest removed from a room stays out of it.
    pub fn join(
        player: Arc<dyn Player>,
        code: &str,
        name: &str,
        photo: Option<&str>,
        device: Option<&str>,
    ) -> Result<Room> {
        let way = Way::read(code).ok_or_else(|| GengfiError::invalid("this room code isn't valid"))?;
        Room::join_by(player, way, name, photo, device)
    }

    fn join_by(
        player: Arc<dyn Player>,
        way: Way,
        name: &str,
        photo: Option<&str>,
        device: Option<&str>,
    ) -> Result<Room> {
        // Another one in each room: hosts can't tell that it is the same PC.
        let token = device.map(|d| token_of(d, way.key()));
        let hello = Message::Hello {
            v: 2,
            key: way.key().to_owned(),
            name: name_or_default(name),
            guest: token.or_else(|| new_key().ok()),
            photo: photo_of(photo),
            leads: true,
        };
        let mut tries = 0;
        let (conn, host) = loop {
            tries += 1;
            match enter(&way, &hello) {
                Ok(done) => break done,
                Err(e) if e.is_transient() && matches!(way, Way::Tunnel(_) | Way::Relay(..)) && tries < JOIN_TRIES => {
                    tracing::debug!("room: {e}; trying again");
                    std::thread::sleep(Duration::from_millis(1500));
                }
                Err(e) => return Err(e),
            }
        };
        let shared = Arc::new(Shared::default());
        *shared.status.lock() = RoomStatus {
            role: Some(RoomRole::Guest),
            host_name: host.name,
            host_photo: host.photo,
            connected: true,
            can_chat: host.chat,
            ..Default::default()
        };
        let sockets = Arc::new(Mutex::new(conn.handle().into_iter().collect::<Vec<_>>()));
        let visit = Visit { player, way, hello, shared: shared.clone(), sockets: sockets.clone() };
        let follower = std::thread::Builder::new()
            .name("gengfi-room-follow".into())
            .stack_size(STACK)
            .spawn(move || visit.run(conn))
            .map_err(|e| GengfiError::internal(format!("cannot start a thread: {e}")))?;
        Ok(Room {
            shared,
            sockets,
            listeners: Vec::new(),
            mapping: None,
            board: None,
            player: None,
            tunnel: None,
            for_friends: false,
            follower: Some(follower),
        })
    }

    /// Leaves (or closes) the room. When it returns, nobody can come in any
    /// more and Cloudflare's program is gone.
    pub fn leave(mut self) {
        self.close();
    }

    fn close(&mut self) {
        if self.shared.stop.swap(true, Ordering::SeqCst) {
            return;
        }
        // Guests are told by their own threads: a moment for the message to
        // leave before the way it takes is closed.
        if let Some(board) = &self.board {
            let until = Instant::now() + Duration::from_millis(700);
            while !board.guests.lock().is_empty() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(10));
            }
            if self.tunnel.is_some() && board.members.lock().0 > 0 {
                std::thread::sleep(Duration::from_millis(150));
            }
        }
        for s in self.sockets.lock().drain(..) {
            let _ = s.shutdown(Shutdown::Both);
        }
        if let Some(t) = self.tunnel.take() {
            t.close();
        }
        // Wake the accept loops.
        for addr in &self.listeners {
            let local = match addr.ip() {
                IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::LOCALHOST),
                IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::LOCALHOST),
            };
            let _ = TcpStream::connect_timeout(&SocketAddr::new(local, addr.port()), Duration::from_millis(300));
        }
        if let Some(m) = self.mapping.take() {
            std::thread::spawn(move || m.close());
        }
        if let Some(f) = self.follower.take() {
            let _ = f.join();
        }
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        self.close();
    }
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) {
    if let Err(e) = std::thread::Builder::new().name(name.into()).stack_size(STACK).spawn(f) {
        tracing::warn!("room: cannot start a thread: {e}");
    }
}

fn sleep_unless(stop: &AtomicBool, wait: Duration) {
    let until = Instant::now() + wait;
    while !stop.load(Ordering::Relaxed) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn bind_v4() -> Result<(TcpListener, u16)> {
    for port in PORTS {
        if let Ok(l) = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)) {
            return Ok((l, port));
        }
    }
    let l = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).map_err(|e| GengfiError::io(e.to_string()))?;
    let port = l.local_addr().map_err(|e| GengfiError::io(e.to_string()))?.port();
    Ok((l, port))
}

/// The address this PC uses towards `target` (no packet is sent).
fn local_ip(target: IpAddr) -> Option<IpAddr> {
    let bind: SocketAddr = match target {
        IpAddr::V4(_) => (Ipv4Addr::UNSPECIFIED, 0).into(),
        IpAddr::V6(_) => (Ipv6Addr::UNSPECIFIED, 0).into(),
    };
    let s = std::net::UdpSocket::bind(bind).ok()?;
    s.connect((target, 9)).ok()?;
    Some(s.local_addr().ok()?.ip())
}

/// A public IPv6 address (not link-local, unique-local or loopback).
fn is_global(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V6(v6) => {
            let first = v6.segments()[0];
            !v6.is_loopback() && !v6.is_unspecified() && (first & 0xe000) == 0x2000
        }
        IpAddr::V4(_) => false,
    }
}

/// The way a connection came in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Door {
    Tunnel,
    Direct,
}

fn accept_loop(listener: TcpListener, door: Door, shared: Arc<Shared>, board: Arc<Board>) {
    for stream in listener.incoming() {
        if shared.stop.load(Ordering::Relaxed) {
            break;
        }
        let Ok(stream) = stream else {
            // Out of file handles, for instance: don't spin.
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        if board.connections.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
            board.connections.fetch_sub(1, Ordering::SeqCst);
            continue; // closed at once
        }
        let (shared, board) = (shared.clone(), board.clone());
        spawn("gengfi-room-guest", move || {
            let conn = match door {
                Door::Tunnel => Conn::accept(stream),
                Door::Direct => Conn::direct(stream),
            };
            match conn {
                Ok(conn) => serve_guest(conn, door, &shared, &board),
                Err(e) => tracing::debug!("room: connection refused ({e})"),
            }
            board.connections.fetch_sub(1, Ordering::SeqCst);
        });
    }
}

/// Key, name, token, photo, and whether they can be handed the music.
type Hello = (String, String, Option<String>, Option<String>, bool);

/// Waits for the first message; `None` when it isn't a proper `hello`.
fn read_hello(conn: &mut Conn) -> Option<Hello> {
    match conn.receive(conn::HANDSHAKE) {
        Ok(Received::Message(Message::Hello { key, name, guest, photo, leads, .. })) => Some((
            key,
            name_or_default(&name),
            guest.filter(|g| (8..=64).contains(&g.len())),
            photo_of(photo.as_deref()),
            leads,
        )),
        _ => None,
    }
}

fn serve_guest(mut conn: Conn, door: Door, shared: &Shared, board: &Board) {
    static IDS: AtomicUsize = AtomicUsize::new(0);
    let Some((key, name, token, photo, leads)) = read_hello(&mut conn) else { return };
    let expected = match door {
        Door::Tunnel => board.tunnel_key.lock().clone(),
        Door::Direct => board.direct_key.clone(),
    };
    if !same_key(&key, &expected) {
        let _ = conn.send(&Message::Denied { why: WRONG_KEY.into() });
        return conn.close();
    }
    if token.as_ref().is_some_and(|t| board.removed.lock().contains(t)) {
        let _ = conn.send(&Message::Denied { why: REMOVED.into() });
        return conn.close();
    }
    let id = IDS.fetch_add(1, Ordering::Relaxed) as u64;
    let (replaced, removed) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    {
        let mut guests = board.guests.lock();
        if token.is_some() {
            guests.retain(|g| {
                let same = g.token == token;
                if same {
                    g.replaced.store(true, Ordering::Relaxed);
                    let mut lead = board.lead.lock();
                    if *lead == Some(g.id) {
                        *lead = Some(id);
                    }
                }
                !same
            });
        }
        if guests.len() >= MAX_GUESTS {
            drop(guests);
            let _ = conn.send(&Message::Denied { why: FULL.into() });
            return conn.close();
        }
        guests.push(Guest {
            id,
            name: name.clone(),
            photo,
            sync: RoomSync::default(),
            token,
            leads,
            replaced: replaced.clone(),
            removed: removed.clone(),
        });
    }
    publish_members(shared, board);
    let welcome = {
        let status = shared.status.lock();
        Message::Welcome { host: status.host_name.clone(), chat: true, photo: status.host_photo.clone() }
    };
    if conn.send(&welcome).is_ok() {
        attend(&mut conn, (id, &name), shared, board, (&replaced, &removed));
    }
    conn.close();
    board.guests.lock().retain(|g| g.id != id);
    {
        // The music is the host's again.
        let mut lead = board.lead.lock();
        if *lead == Some(id) {
            *lead = None;
        }
    }
    publish_members(shared, board);
}

/// Tells one guest what happens until either side leaves.
fn attend(
    conn: &mut Conn,
    (id, name): (u64, &str),
    shared: &Shared,
    board: &Board,
    (replaced, removed): (&AtomicBool, &AtomicBool),
) {
    let mut songs = Upcoming::default();
    let (mut state_sent, mut members_sent) = (0, 0);
    let mut heard = Instant::now();
    let (mut window, mut count, mut said) = (Instant::now(), 0u32, 0u32);
    let (mut chat_sent, mut queue_sent) = (0, 0);
    while !replaced.load(Ordering::Relaxed) {
        if shared.stop.load(Ordering::Relaxed) {
            let _ = conn.send(&Message::Closed);
            return;
        }
        if removed.load(Ordering::Relaxed) {
            let _ = conn.send(&Message::Denied { why: REMOVED.into() });
            return;
        }
        let (version, state) = board.state.lock().clone();
        if version != state_sent {
            state_sent = version;
            if let Some(state) = state
                && conn.send(&Message::State(state)).is_err()
            {
                return;
            }
        }
        let members = board.members.lock().clone();
        // Before who leads: they go on with it.
        if board.queue.lock().0 != queue_sent {
            let (version, songs) = board.queue.lock().clone();
            queue_sent = version;
            for page in pages(&songs) {
                if conn.send(&page).is_err() {
                    return;
                }
            }
        }
        let (version, names, photos) = members;
        if version != members_sent {
            members_sent = version;
            if conn.send(&Message::Members { names, photos }).is_err() {
                return;
            }
            let (at, name) = lead_of(board).unzip();
            let you = *board.lead.lock() == Some(id);
            if conn.send(&Message::Lead { you, name, at }).is_err() {
                return;
            }
        }
        let news: Vec<RoomMessage> = shared.status.lock().chat.iter().filter(|m| m.id > chat_sent).cloned().collect();
        for message in news {
            chat_sent = message.id;
            if conn.send(&Message::Chat(message)).is_err() {
                return;
            }
        }
        match conn.receive(TURN) {
            Ok(Received::Nothing) if heard.elapsed() < SILENCE => {}
            Ok(Received::Message(message)) => {
                heard = Instant::now();
                if window.elapsed() >= Duration::from_secs(10) {
                    (window, count, said) = (Instant::now(), 0, 0);
                }
                count += 1;
                let leads = *board.lead.lock() == Some(id);
                if count > if leads { MAX_LEADING } else { MAX_IN_TEN_SECS } {
                    tracing::info!("room: a guest sends too much; dropped");
                    return;
                }
                match message {
                    Message::Ping { at: Some(at) } => {
                        if conn.send(&Message::Pong { at, host: board.now() }).is_err() {
                            return;
                        }
                    }
                    Message::Say { text, track } => {
                        said += 1;
                        if said <= MAX_SAID
                            && let Some((text, track)) = checked(&text, track.as_ref())
                        {
                            say_to_all(shared, name, false, text, track);
                        }
                    }
                    Message::State(state) if leads => {
                        let mut state = state.checked();
                        let now = board.now();
                        state.at_ms = state.at_ms.clamp(now.saturating_sub(5_000), now);
                        let mut shown = board.state.lock();
                        *shown = (shown.0 + 1, Some(state));
                    }
                    Message::Queue { from, last, tracks, total, added, playlist } if leads => {
                        if add_page(&mut songs, from, last, &tracks, (total, added, playlist)) {
                            show_queue(shared, board, std::mem::take(&mut songs));
                        }
                    }
                    // Sent before knowing that the music is someone else's.
                    Message::State(_) | Message::Queue { .. } => {}
                    Message::Sync(sync) => {
                        if let Some(g) = board.guests.lock().iter_mut().find(|g| g.id == id) {
                            g.sync = sync;
                        }
                        show_syncs(shared, board);
                    }
                    // Older guests ping without a clock; newer ones may know more.
                    Message::Ping { at: None } | Message::Unknown => {}
                    // Nothing else is a guest's to say.
                    _ => return,
                }
            }
            _ => return,
        }
    }
}

/// Adds a page of the queue to `songs`; `true` at its end.
fn add_page(
    songs: &mut Upcoming,
    from: usize,
    last: bool,
    tracks: &[Track],
    (total, added, playlist): (usize, usize, Option<String>),
) -> bool {
    if from == 0 {
        songs.tracks.clear();
    }
    let room = ROOM_QUEUE.saturating_sub(songs.tracks.len()).min(QUEUE_PAGE);
    songs.tracks.extend(tracks.iter().take(room).filter_map(follow::listed));
    songs.total = total.max(songs.tracks.len()).min(100_000);
    songs.added = added.min(songs.tracks.len());
    songs.from = playlist.map(|p| p.chars().filter(|c| !c.is_control()).take(80).collect());
    last
}

/// The queue, cut in messages.
fn pages(songs: &Upcoming) -> impl Iterator<Item = Message> + '_ {
    let count = songs.tracks.len().div_ceil(QUEUE_PAGE).max(1);
    (0..count).map(move |n| {
        let from = n * QUEUE_PAGE;
        let tracks = songs.tracks.iter().skip(from).take(QUEUE_PAGE).cloned().collect();
        Message::Queue {
            from,
            last: n + 1 == count,
            tracks,
            total: songs.total,
            added: songs.added,
            playlist: songs.from.clone(),
        }
    })
}

/// Host: the songs to come, for this PC and the guests.
fn show_queue(shared: &Shared, board: &Board, songs: Upcoming) {
    songs.clone().show(&mut shared.status.lock());
    let mut shown = board.queue.lock();
    if shown.1 != songs {
        *shown = (shown.0 + 1, songs);
    }
}

/// Place and name of the guest the music was handed to.
fn lead_of(board: &Board) -> Option<(usize, String)> {
    let lead = (*board.lead.lock())?;
    let guests = board.guests.lock();
    guests.iter().position(|g| g.id == lead).map(|at| (at, guests[at].name.clone()))
}

/// Compares two keys in constant time.
fn same_key(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn show_syncs(shared: &Shared, board: &Board) {
    let syncs = board.guests.lock().iter().map(|g| g.sync).collect();
    shared.status.lock().syncs = syncs;
}

fn publish_members(shared: &Shared, board: &Board) {
    show_syncs(shared, board);
    let (names, photos): (Vec<_>, Vec<_>) =
        board.guests.lock().iter().map(|g| (g.name.clone(), g.photo.clone())).unzip();
    {
        let mut status = shared.status.lock();
        status.members.clone_from(&names);
        status.photos.clone_from(&photos);
        (status.lead_at, status.lead) = lead_of(board).unzip();
        (status.member_ids, status.can_lead) = board.guests.lock().iter().map(|g| (g.id, g.leads)).unzip();
    }
    let mut members = board.members.lock();
    *members = (members.0 + 1, names, photos);
}

/// What the one whose music plays tells the others: its state and its queue,
/// when they change.
#[derive(Default)]
struct Teller {
    last: Option<(RemoteState, Instant)>,
    /// Reading the queue is only worth it when it changed.
    read: Option<(u64, Option<usize>, RepeatMode)>,
    next: Option<Track>,
}

impl Teller {
    fn news(&mut self, player: &dyn Player, clock_ms: u64) -> (Option<RemoteState>, Option<Upcoming>) {
        let snapshot = player.snapshot();
        let key = (snapshot.queue_version, snapshot.index, snapshot.repeat);
        let mut songs = None;
        if self.read != Some(key) {
            self.read = Some(key);
            let upcoming = player.upcoming();
            self.next = upcoming.tracks.first().filter(|_| snapshot.repeat != RepeatMode::One).cloned();
            songs = Some(upcoming.listed());
        }
        let state = RemoteState::of(&snapshot, self.next.as_ref(), gengfi_model::time::now_ms(), clock_ms);
        let due = self.last.as_ref().is_none_or(|(l, at)| at.elapsed() >= STATE_EVERY || l.differs(&state));
        if due {
            self.last = Some((state.clone(), Instant::now()));
        }
        (due.then_some(state), songs)
    }
}

/// The room's music becomes this PC's: its queue goes on here.
fn take_over(player: &dyn Player, shared: &Shared) {
    let (tracks, added) = {
        let status = shared.status.lock();
        (status.queue.clone(), status.queue_added)
    };
    if !tracks.is_empty() {
        let _ = player.dispatch(Command::SetUpNext { tracks, added });
    }
}

/// Tells the guests what plays on this PC; once the music is handed to one of
/// them, follows it like the others.
fn watch_loop(player: Arc<dyn Player>, shared: Arc<Shared>, board: Arc<Board>) {
    let player = player.as_ref();
    let mut teller = Teller::default();
    let mut follower = follow::Follower::default();
    let mut sound = Borrowed::default();
    let mut led_by = None;
    while !shared.stop.load(Ordering::Relaxed) {
        let lead = *board.lead.lock();
        if lead != led_by {
            follower = follow::Follower::default();
            if lead.is_none() {
                sound.give_back(player);
                take_over(player, &shared);
                teller = Teller::default();
                let mut status = shared.status.lock();
                (status.paused_here, status.sync) = (false, RoomSync::default());
            }
            led_by = lead;
        }
        if lead.is_some() {
            if let Some(remote) = board.state.lock().1.clone() {
                let local = player.snapshot();
                sound.match_host(player, &local, remote.speed);
                let elapsed = board.now().saturating_sub(remote.at_ms);
                for command in follower.next(&local, &remote, elapsed, Instant::now()) {
                    if let Err(e) = player.dispatch(command) {
                        tracing::warn!("room: {e}");
                    }
                }
                let mut status = shared.status.lock();
                (status.paused_here, status.sync) = (follower.held(), follower.sync(&local, &remote, elapsed));
            }
            std::thread::sleep(WATCH);
            continue;
        }
        let (state, songs) = teller.news(player, board.now());
        // Handed over meanwhile: the guest's word counts.
        if board.lead.lock().is_none() {
            if let Some(songs) = songs {
                show_queue(&shared, &board, songs);
            }
            if let Some(state) = state {
                let mut shown = board.state.lock();
                *shown = (shown.0 + 1, Some(state));
            }
        }
        let alone = board.guests.lock().is_empty();
        std::thread::sleep(if alone { WATCH_ALONE } else { WATCH });
    }
    sound.give_back(player);
}

/// How a guest reaches the host.
enum Way {
    Tunnel(RoomInvite),
    Direct(RoomCode),
    Relay(relay::Server, RoomInvite),
    /// The tunnel's end on this PC, without Cloudflare.
    #[cfg(test)]
    Loopback(u16, String),
}

impl Way {
    fn read(code: &str) -> Option<Way> {
        if let Some(link) = ListenLink::parse(code) {
            let room = link.room?;
            return if room.relayed() {
                relay::Server::ours().map(|server| Way::Relay(server, room))
            } else {
                Some(Way::Tunnel(room))
            };
        }
        decode(code).map(Way::Direct)
    }

    fn key(&self) -> &str {
        match self {
            Way::Tunnel(invite) | Way::Relay(_, invite) => &invite.key,
            Way::Direct(code) => &code.key,
            #[cfg(test)]
            Way::Loopback(_, key) => key,
        }
    }

    fn connect(&self) -> Result<Conn> {
        let code = match self {
            Way::Tunnel(invite) => return Conn::connect_tunnel(invite),
            Way::Relay(server, invite) => {
                return Conn::connect_relay(server, &format!("{}/{}", conn::PATH, invite.tunnel), None);
            }
            Way::Direct(code) => code,
            #[cfg(test)]
            Way::Loopback(port, _) => {
                return Conn::connect_loopback(*port, conn::PATH).map_err(|e| GengfiError::network(e.to_string()));
            }
        };
        let mut last = None;
        for addr in &code.addresses {
            match Conn::connect_direct(addr) {
                Ok(c) => return Ok(c),
                Err(e) => last = Some(e),
            }
        }
        let why = last.map_or_else(|| "no address".to_owned(), |e| e.to_string());
        Err(GengfiError::network(format!("can't reach the room's host ({why})")))
    }
}

/// What the host says of itself when the room opens.
struct Welcome {
    name: String,
    photo: Option<String>,
    chat: bool,
}

/// Connects and shows the key.
fn enter(way: &Way, hello: &Message) -> Result<(Conn, Welcome)> {
    let mut conn = way.connect()?;
    conn.send(hello).map_err(|e| GengfiError::network(format!("can't reach the room's host ({e})")))?;
    match conn.receive(conn::HANDSHAKE) {
        Ok(Received::Message(Message::Welcome { host, chat, photo })) => {
            Ok((conn, Welcome { name: name_or_default(&host), photo: photo_of(photo.as_deref()), chat }))
        }
        // Only our own words are shown, not the host's.
        Ok(Received::Message(Message::Denied { why })) => {
            Err(GengfiError::invalid([FULL, REMOVED].into_iter().find(|w| *w == why).unwrap_or(WRONG_KEY)))
        }
        _ => Err(GengfiError::network("the room's host didn't answer")),
    }
}

/// Why following the host stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ended {
    /// We left.
    Left,
    /// The host closed the room.
    Closed,
    /// The host sent us out.
    Removed,
    /// The connection broke: worth trying again.
    Lost,
}

/// A guest's stay in a room.
struct Visit {
    player: Arc<dyn Player>,
    way: Way,
    hello: Message,
    shared: Arc<Shared>,
    sockets: Arc<Mutex<Vec<TcpStream>>>,
}

impl Visit {
    fn run(self, conn: Conn) {
        let mut follower = follow::Follower::default();
        let mut sound = Borrowed::default();
        let mut conn = Some(conn);
        let ended = loop {
            let end = match conn.take() {
                Some(c) => self.follow(c, &mut follower, &mut sound),
                None => Ended::Lost,
            };
            match end {
                Ended::Left => break None,
                Ended::Closed => break Some("the host closed the room"),
                Ended::Removed => break Some(REMOVED),
                Ended::Lost => match self.come_back() {
                    Ok(c) => conn = Some(c),
                    Err(why) => break why,
                },
            }
        };
        sound.give_back(self.player.as_ref());
        let mut status = self.shared.status.lock();
        status.connected = false;
        status.reconnecting = false;
        if let Some(why) = ended {
            status.error = Some(why.into());
            // Don't keep playing the host's music on our own.
            if follower.following() && self.player.snapshot().status == PlaybackStatus::Playing {
                let _ = self.player.dispatch(Command::Pause);
            }
        }
    }

    /// Follows the host until the connection ends.
    fn follow(&self, mut conn: Conn, follower: &mut follow::Follower, sound: &mut Borrowed) -> Ended {
        let started = Instant::now();
        let now = || started.elapsed().as_millis() as u64;
        let mut clock = Clock::default();
        let mut remote: Option<RemoteState> = None;
        let mut remote_since = Instant::now();
        let mut heard = Instant::now();
        let mut ping_at = Instant::now();
        let mut told: Option<(RoomSync, Instant)> = None;
        let mut queue = Upcoming::default();
        let mut teller = Teller::default();
        loop {
            if self.shared.stop.load(Ordering::Relaxed) {
                conn.close();
                return Ended::Left;
            }
            if Instant::now() >= ping_at {
                if conn.send(&Message::Ping { at: Some(now()) }).is_err() {
                    return self.gone();
                }
                // A few quick ones first, to know the host's clock.
                ping_at = Instant::now() + if clock.settled() { Duration::from_secs(5) } else { TURN * 10 };
            }
            let words = std::mem::take(&mut *self.shared.outbox.lock());
            for (n, message) in words.iter().enumerate() {
                if conn.send(message).is_err() {
                    // Said once back in the room.
                    self.shared.outbox.lock().splice(0..0, words[n..].iter().cloned());
                    return self.gone();
                }
            }
            let leading = self.shared.status.lock().leading;
            match conn.receive(if leading { WATCH } else { Duration::from_millis(250) }) {
                Ok(Received::Nothing) if heard.elapsed() < NO_NEWS => {}
                Ok(Received::Message(message)) => {
                    heard = Instant::now();
                    match message {
                        Message::State(state) => {
                            remote = Some(state.checked());
                            remote_since = Instant::now();
                        }
                        Message::Members { names, photos } => {
                            let mut status = self.shared.status.lock();
                            status.members = names.iter().take(MAX_GUESTS).map(|n| name_or_default(n)).collect();
                            status.photos = photos.iter().take(MAX_GUESTS).map(|p| photo_of(p.as_deref())).collect();
                        }
                        Message::Chat(said) => {
                            let mut status = self.shared.status.lock();
                            // After a loss, the host tells the last ones again.
                            if status.chat.last().is_none_or(|m| said.id > m.id)
                                && let Some((text, track)) = checked(&said.text, said.track.as_ref())
                            {
                                let name = name_or_default(&said.name);
                                keep(&mut status.chat, RoomMessage { name, text, track, ..said });
                            }
                        }
                        Message::Queue { from, last, tracks, total, added, playlist } => {
                            if add_page(&mut queue, from, last, &tracks, (total, added, playlist)) {
                                std::mem::take(&mut queue).show(&mut self.shared.status.lock());
                            }
                        }
                        Message::Pong { at, host } => clock.heard(at, host, now()),
                        Message::Lead { you, name, at } => {
                            let was = {
                                let mut status = self.shared.status.lock();
                                status.lead = name.map(|n| name_or_default(&n));
                                status.lead_at = at;
                                status.paused_here = false;
                                std::mem::replace(&mut status.leading, you)
                            };
                            if was != you {
                                *follower = follow::Follower::default();
                                teller = Teller::default();
                            }
                            if you && !was {
                                sound.give_back(self.player.as_ref());
                                take_over(self.player.as_ref(), &self.shared);
                            }
                        }
                        Message::Closed => return Ended::Closed,
                        Message::Denied { .. } => return Ended::Removed,
                        _ => {}
                    }
                }
                _ => return self.gone(),
            }
            if self.shared.status.lock().leading {
                // This PC's music is the room's.
                let Some(at) = clock.host_time(now()) else { continue };
                let (state, songs) = teller.news(self.player.as_ref(), at);
                let mut news: Vec<Message> = state.map(Message::State).into_iter().collect();
                if let Some(songs) = songs {
                    news.extend(pages(&songs));
                }
                if told.is_none_or(|(_, at)| at.elapsed() >= SYNC_EVERY) {
                    let sync = RoomSync { step: RoomStep::InStep, offset_ms: 0 };
                    told = Some((sync, Instant::now()));
                    news.push(Message::Sync(sync));
                    self.shared.status.lock().sync = RoomSync::default();
                }
                if news.iter().any(|m| conn.send(m).is_err()) {
                    return self.gone();
                }
                continue;
            }
            let Some(remote) = &remote else { continue };
            let local = self.player.snapshot();
            sound.match_host(self.player.as_ref(), &local, remote.speed);
            // An older host doesn't say when: as if the message took no time.
            let elapsed = clock
                .host_time(now())
                .map_or_else(|| remote_since.elapsed().as_millis() as u64, |host| host.saturating_sub(remote.at_ms));
            if self.shared.hold.swap(false, Ordering::Relaxed) {
                follower.hold(Instant::now());
            }
            for command in follower.next(&local, remote, elapsed, Instant::now()) {
                if let Err(e) = self.player.dispatch(command) {
                    tracing::warn!("room: {e}");
                }
            }
            let sync = follower.sync(&local, remote, elapsed);
            {
                let mut status = self.shared.status.lock();
                status.paused_here = follower.held();
                status.sync = sync;
            }
            let due = told.is_none_or(|(last, at)| {
                at.elapsed() >= if last.step == sync.step { SYNC_EVERY } else { Duration::from_secs(1) }
            });
            if due {
                if told.is_some_and(|(last, _)| last.step != sync.step) {
                    tracing::info!("room: {:?}, {} ms from the host", sync.step, sync.offset_ms);
                }
                told = Some((sync, Instant::now()));
                if conn.send(&Message::Sync(sync)).is_err() {
                    return self.gone();
                }
            }
        }
    }

    /// The connection ended without a word: we closed it, or it broke.
    fn gone(&self) -> Ended {
        if self.shared.stop.load(Ordering::Relaxed) { Ended::Left } else { Ended::Lost }
    }

    /// Connects again after a loss, waiting longer each time. The music goes on
    /// meanwhile. `Err(None)`: the user left.
    fn come_back(&self) -> std::result::Result<Conn, Option<&'static str>> {
        {
            let mut status = self.shared.status.lock();
            status.connected = false;
            status.reconnecting = true;
        }
        let stop = &self.shared.stop;
        let until = Instant::now() + RETRY_FOR;
        let mut wait = Duration::from_millis(500);
        while Instant::now() < until {
            sleep_unless(stop, wait);
            if stop.load(Ordering::Relaxed) {
                return Err(None);
            }
            // Not long: the host's music goes on without us.
            wait = (wait * 2).min(Duration::from_secs(3));
            match enter(&self.way, &self.hello) {
                Ok((conn, host)) => {
                    *self.sockets.lock() = conn.handle().into_iter().collect();
                    let mut status = self.shared.status.lock();
                    status.connected = true;
                    status.reconnecting = false;
                    status.host_name = host.name;
                    status.host_photo = host.photo;
                    status.can_chat = host.chat;
                    return Ok(conn);
                }
                // The invitation was cancelled.
                Err(e) if e.message == WRONG_KEY => return Err(Some("the host closed the room")),
                Err(e) if e.message == REMOVED => return Err(Some(REMOVED)),
                Err(e) => tracing::debug!("room: {e}"),
            }
        }
        Err(Some("lost the connection to the host"))
    }
}

/// The host may play with an effect that changes the speed (nightcore, slowed):
/// it plays here too. Otherwise the effect is the guest's own. No song repeats
/// on its own, and no radio follows the host's songs: without news from the
/// host, silence rather than something else. The user's choices come back at the end.
#[derive(Default)]
struct Borrowed {
    own: Option<SoundEffect>,
    asked: Option<Instant>,
    repeat: Option<RepeatMode>,
    /// Autoplay was on.
    autoplay: bool,
}

impl Borrowed {
    fn match_host(&mut self, player: &dyn Player, local: &PlayerSnapshot, speed: u32) {
        if local.repeat != RepeatMode::Off && self.repeat.is_none() {
            self.repeat = Some(local.repeat);
            let _ = player.dispatch(Command::SetRepeat { mode: RepeatMode::Off });
        }
        if local.autoplay && !self.autoplay {
            self.autoplay = true;
            let _ = player.dispatch(Command::SetAutoplay { enabled: false });
        }
        let here = local.settings.sound;
        if here.speed_permille() == speed {
            // Back to their own effect, which they may change from now on.
            if here.keeps_time() && self.own.is_some_and(SoundEffect::keeps_time) {
                self.own = None;
            }
            return;
        }
        // One request at a time: the snapshot follows a moment later.
        if self.asked.is_some_and(|t| t.elapsed() < Duration::from_secs(2)) {
            return;
        }
        let own = *self.own.get_or_insert(here);
        let sound = if own.speed_permille() == speed {
            own
        } else {
            SoundEffect::ALL.into_iter().find(|s| s.speed_permille() == speed).unwrap_or_default()
        };
        self.asked = Some(Instant::now());
        let settings = PlaybackSettings { sound, ..local.settings.clone() };
        let _ = player.dispatch(Command::SetPlaybackSettings { settings });
    }

    fn give_back(&mut self, player: &dyn Player) {
        if let Some(mode) = self.repeat.take() {
            let _ = player.dispatch(Command::SetRepeat { mode });
        }
        if std::mem::take(&mut self.autoplay) {
            let _ = player.dispatch(Command::SetAutoplay { enabled: true });
        }
        let Some(own) = self.own.take() else { return };
        let settings = player.snapshot().settings;
        // Unless they picked another one since.
        if settings.sound != own && (settings.sound == SoundEffect::None || !settings.sound.keeps_time()) {
            let _ =
                player.dispatch(Command::SetPlaybackSettings { settings: PlaybackSettings { sound: own, ..settings } });
        }
    }
}

#[cfg(test)]
mod tests;
