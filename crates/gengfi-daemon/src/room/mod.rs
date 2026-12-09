//! Listening rooms: the PC that opens a room serves it itself; friends'
//! Geng-fi connect to it and follow its music (each plays the songs from
//! YouTube on its own: only "which song, where, playing or not" travels).
//!
//! The room listens on its own port, separate from the local API, and only
//! speaks this protocol to guests holding the room's secret key. Its port is
//! opened on the home router with UPnP while the room is open.
//!
//! Protocol: one JSON object per line over TCP.
//! guest → host: `hello` (key, name), `ping`;
//! host → guest: `welcome` (host name) or `denied`, then `state` and
//! `members` whenever they change (and every few seconds), `closed`.

mod code;
mod follow;
mod router;

pub use code::{RoomCode, decode, encode};
pub use follow::{RemoteState, plan};

use gengfi_model::api::{RoomRole, RoomStatus};
use gengfi_model::{Command, GengfiError, PlaybackStatus, PlayerSnapshot, Result};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Ports tried first for a room (any free port otherwise).
const PORTS: std::ops::RangeInclusive<u16> = 47820..=47829;
/// Most guests in a room.
pub const MAX_GUESTS: usize = 12;
/// Longest line accepted from the other side.
const MAX_LINE: u64 = 64 * 1024;
/// The host repeats its state this often (and on every change).
const STATE_EVERY: Duration = Duration::from_secs(3);
/// How long a guest has to say hello.
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// A connection silent this long is dropped (guests ping every few seconds).
const SILENCE: Duration = Duration::from_secs(20);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);

/// What the room needs from the player.
pub trait Player: Send + Sync + 'static {
    fn snapshot(&self) -> PlayerSnapshot;
    fn dispatch(&self, command: Command) -> Result<()>;
}

impl Player for gengfi_core::engine::EngineHandle {
    fn snapshot(&self) -> PlayerSnapshot {
        gengfi_core::engine::EngineHandle::snapshot(self)
    }
    fn dispatch(&self, command: Command) -> Result<()> {
        gengfi_core::engine::EngineHandle::dispatch(self, command)
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Message {
    Hello { v: u32, key: String, name: String },
    Ping,
    Welcome { host: String },
    Denied { why: String },
    State(RemoteState),
    Members { names: Vec<String> },
    Closed,
}

fn send(stream: &mut TcpStream, msg: &Message) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(msg).map_err(std::io::Error::other)?;
    line.push(b'\n');
    stream.write_all(&line)
}

/// Reads one message; `Ok(None)` at the end of the stream.
fn receive(reader: &mut BufReader<TcpStream>) -> std::io::Result<Option<Message>> {
    let mut line = Vec::new();
    let n = reader.by_ref().take(MAX_LINE).read_until(b'\n', &mut line)?;
    if n == 0 {
        return Ok(None);
    }
    if line.last() != Some(&b'\n') {
        return Err(std::io::Error::other("message too long"));
    }
    serde_json::from_slice(&line).map(Some).map_err(std::io::Error::other)
}

/// Shared state of an open room.
#[derive(Default)]
struct Shared {
    status: Mutex<RoomStatus>,
    stop: AtomicBool,
}

/// An open room (hosted or joined). Dropping it leaves the room.
pub struct Room {
    shared: Arc<Shared>,
    /// Sockets to shut down to wake the threads.
    sockets: Arc<Mutex<Vec<TcpStream>>>,
    listeners: Vec<SocketAddr>,
    mapping: Option<router::Mapping>,
}

impl std::fmt::Debug for Room {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Room").field("status", &*self.shared.status.lock()).finish_non_exhaustive()
    }
}

impl Room {
    pub fn status(&self) -> RoomStatus {
        self.shared.status.lock().clone()
    }

    /// Opens a room on this PC. `open_router` asks the home router to let
    /// friends in (UPnP); tests skip it.
    pub fn host(player: Arc<dyn Player>, name: &str, open_router: bool) -> Result<Room> {
        let name = clean_name(name);
        let key = gengfi_win::random::hex(16).map_err(|e| GengfiError::io(format!("no secure random bytes: {e}")))?;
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
        let code = encode(&RoomCode { addresses, key: key.clone() });

        let shared = Arc::new(Shared::default());
        *shared.status.lock() = RoomStatus {
            role: Some(RoomRole::Host),
            code: Some(code),
            host_name: name.clone(),
            reachability: reach,
            connected: true,
            ..Default::default()
        };
        let sockets: Arc<Mutex<Vec<TcpStream>>> = Arc::default();
        let guests: Arc<Mutex<Vec<Guest>>> = Arc::default();
        let mut listeners = Vec::new();
        for listener in std::iter::once(v4).chain(v6) {
            listeners.push(listener.local_addr().map_err(|e| GengfiError::io(e.to_string()))?);
            let (shared, guests, key, name) = (shared.clone(), guests.clone(), key.clone(), name.clone());
            spawn("gengfi-room-accept", move || accept_loop(listener, shared, guests, key, name));
        }
        let (shared2, guests2) = (shared.clone(), guests.clone());
        spawn("gengfi-room-host", move || broadcast_loop(player, shared2, guests2));
        Ok(Room { shared, sockets, listeners, mapping })
    }

    /// Joins the room of `code`, following its music on `player`.
    pub fn join(player: Arc<dyn Player>, code: &str, name: &str) -> Result<Room> {
        let code = decode(code).ok_or_else(|| GengfiError::invalid("this room code isn't valid"))?;
        let name = clean_name(name);
        let mut last = None;
        let stream = code.addresses.iter().find_map(|addr| match TcpStream::connect_timeout(addr, CONNECT_TIMEOUT) {
            Ok(s) => Some(s),
            Err(e) => {
                last = Some(e);
                None
            }
        });
        let Some(mut stream) = stream else {
            return Err(GengfiError::network(format!(
                "can't reach the room's host ({})",
                last.map_or_else(|| "no address".to_owned(), |e| e.to_string())
            )));
        };
        let _ = stream.set_nodelay(true);
        stream.set_read_timeout(Some(HELLO_TIMEOUT)).map_err(|e| GengfiError::io(e.to_string()))?;
        send(&mut stream, &Message::Hello { v: 1, key: code.key, name })
            .map_err(|e| GengfiError::network(e.to_string()))?;
        let mut reader = BufReader::new(stream.try_clone().map_err(|e| GengfiError::io(e.to_string()))?);
        let host = match receive(&mut reader) {
            Ok(Some(Message::Welcome { host })) => host,
            Ok(Some(Message::Denied { why })) => return Err(GengfiError::invalid(why)),
            _ => return Err(GengfiError::network("the room's host didn't answer")),
        };
        let _ = stream.set_read_timeout(Some(SILENCE));
        let shared = Arc::new(Shared::default());
        *shared.status.lock() =
            RoomStatus { role: Some(RoomRole::Guest), host_name: host, connected: true, ..Default::default() };
        let sockets = Arc::new(Mutex::new(vec![stream.try_clone().map_err(|e| GengfiError::io(e.to_string()))?]));
        let (shared2, mut pinger) = (shared.clone(), stream);
        spawn("gengfi-room-ping", move || {
            while !shared2.stop.load(Ordering::Relaxed) {
                if send(&mut pinger, &Message::Ping).is_err() {
                    break;
                }
                sleep_unless(&shared2.stop, Duration::from_secs(5));
            }
        });
        let shared3 = shared.clone();
        spawn("gengfi-room-follow", move || follow_loop(player, reader, shared3));
        Ok(Room { shared, sockets, listeners: Vec::new(), mapping: None })
    }

    /// Leaves (or closes) the room.
    pub fn leave(mut self) {
        self.close();
    }

    fn close(&mut self) {
        if self.shared.stop.swap(true, Ordering::SeqCst) {
            return;
        }
        for s in self.sockets.lock().drain(..) {
            let _ = s.shutdown(Shutdown::Both);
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
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        self.close();
    }
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) {
    if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(f) {
        tracing::warn!("room: cannot start a thread: {e}");
    }
}

fn sleep_unless(stop: &AtomicBool, wait: Duration) {
    let until = Instant::now() + wait;
    while !stop.load(Ordering::Relaxed) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn clean_name(name: &str) -> String {
    let n: String = name.chars().filter(|c| !c.is_control()).take(32).collect();
    let n = n.trim();
    if n.is_empty() { "Geng-fi".into() } else { n.to_owned() }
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

/// A connected guest, as the host sees it.
struct Guest {
    name: String,
    stream: TcpStream,
}

fn accept_loop(
    listener: TcpListener,
    shared: Arc<Shared>,
    guests: Arc<Mutex<Vec<Guest>>>,
    key: String,
    host_name: String,
) {
    for stream in listener.incoming() {
        if shared.stop.load(Ordering::Relaxed) {
            break;
        }
        let Ok(stream) = stream else { continue };
        let (shared, guests, key, host_name) = (shared.clone(), guests.clone(), key.clone(), host_name.clone());
        spawn("gengfi-room-guest", move || serve_guest(stream, shared, guests, &key, &host_name));
    }
}

fn serve_guest(stream: TcpStream, shared: Arc<Shared>, guests: Arc<Mutex<Vec<Guest>>>, key: &str, host_name: &str) {
    let _ = stream.set_read_timeout(Some(HELLO_TIMEOUT));
    let _ = stream.set_nodelay(true);
    let Ok(read_half) = stream.try_clone() else { return };
    let mut reader = BufReader::new(read_half);
    let mut writer = stream;
    let name = match receive(&mut reader) {
        Ok(Some(Message::Hello { key: k, name, .. })) if same_key(&k, key) => clean_name(&name),
        Ok(Some(Message::Hello { .. })) => {
            let _ = send(&mut writer, &Message::Denied { why: "wrong room code".into() });
            return;
        }
        _ => return,
    };
    {
        let mut list = guests.lock();
        if list.len() >= MAX_GUESTS {
            let _ = send(&mut writer, &Message::Denied { why: "the room is full".into() });
            return;
        }
        if send(&mut writer, &Message::Welcome { host: host_name.to_owned() }).is_err() {
            return;
        }
        let Ok(copy) = writer.try_clone() else { return };
        list.push(Guest { name: name.clone(), stream: copy });
    }
    publish_members(&shared, &guests);
    let _ = writer.set_read_timeout(Some(SILENCE));
    let _ = reader.get_ref().set_read_timeout(Some(SILENCE));
    // Guests only ping; anything else (or silence) ends the connection.
    while !shared.stop.load(Ordering::Relaxed) {
        match receive(&mut reader) {
            Ok(Some(Message::Ping)) => {}
            _ => break,
        }
    }
    let _ = writer.shutdown(Shutdown::Both);
    guests.lock().retain(|g| g.stream.peer_addr().ok() != writer.peer_addr().ok() || g.name != name);
    publish_members(&shared, &guests);
}

/// Compares two keys in constant time.
fn same_key(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn publish_members(shared: &Shared, guests: &Mutex<Vec<Guest>>) {
    let names: Vec<String> = guests.lock().iter().map(|g| g.name.clone()).collect();
    shared.status.lock().members = names.clone();
    let msg = Message::Members { names };
    guests.lock().retain_mut(|g| send(&mut g.stream, &msg).is_ok());
}

fn broadcast_loop(player: Arc<dyn Player>, shared: Arc<Shared>, guests: Arc<Mutex<Vec<Guest>>>) {
    let mut last: Option<RemoteState> = None;
    let mut sent_at = Instant::now();
    let mut known = 0usize;
    while !shared.stop.load(Ordering::Relaxed) {
        let state = RemoteState::of(&player.snapshot());
        let count = guests.lock().len();
        let changed = last.as_ref().is_none_or(|l| l.differs(&state)) || count != known;
        if changed || sent_at.elapsed() >= STATE_EVERY {
            let msg = Message::State(state.clone());
            guests.lock().retain_mut(|g| send(&mut g.stream, &msg).is_ok());
            last = Some(state);
            sent_at = Instant::now();
            known = count;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    let mut list = guests.lock();
    for g in list.iter_mut() {
        let _ = send(&mut g.stream, &Message::Closed);
        let _ = g.stream.shutdown(Shutdown::Both);
    }
    list.clear();
}

fn follow_loop(player: Arc<dyn Player>, mut reader: BufReader<TcpStream>, shared: Arc<Shared>) {
    let mut follower = follow::Follower::default();
    let ended = loop {
        if shared.stop.load(Ordering::Relaxed) {
            break None;
        }
        match receive(&mut reader) {
            Ok(Some(Message::State(state))) => {
                for command in follower.next(&player.snapshot(), &state, Instant::now()) {
                    if let Err(e) = player.dispatch(command) {
                        tracing::warn!("room: {e}");
                    }
                }
            }
            Ok(Some(Message::Members { names })) => shared.status.lock().members = names,
            Ok(Some(Message::Closed)) | Ok(None) => break Some("the host closed the room"),
            Ok(Some(_)) => {}
            Err(_) => break Some("lost the connection to the host"),
        }
    };
    let mut status = shared.status.lock();
    status.connected = false;
    if let Some(why) = ended {
        status.error = Some(why.into());
        // Don't keep playing the host's music on our own.
        if player.snapshot().status == PlaybackStatus::Playing {
            let _ = player.dispatch(Command::Pause);
        }
    }
}

#[cfg(test)]
mod tests;
