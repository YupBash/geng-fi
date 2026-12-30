//! The usual way into a room: Geng-fi's own relay on Cloudflare (`relay/` in
//! the repository). The host and its guests all connect out to it, so no router
//! has to open anything and nobody sees anybody's address. Its name never
//! changes: a room can be joined as soon as it opens, when the name of a
//! [`super::tunnel`] may take many minutes to work.
//!
//! The host keeps one connection open, on which the relay says who comes, and
//! opens another for each guest. From there on that guest is served like any
//! other; the relay only passes messages on.

use super::conn::{Conn, Heard};
use super::{Board, Door, MAX_CONNECTIONS, Shared, serve_guest, sleep_unless, spawn};
use gengfi_model::api::TunnelState;
use gengfi_model::listen::{RELAY_DOMAIN, RELAYED, RoomInvite};
use gengfi_model::{GengfiError, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// Tries before another way in is used, when the relay never answered.
const FIRST_TRIES: usize = 3;
/// Waits between two tries, in seconds.
const RETRIES: [u64; 5] = [1, 2, 5, 15, 30];
/// The connection is checked this often (the relay answers without waking up).
const PING_EVERY: Duration = Duration::from_secs(20);
/// Silent this long, it is dead.
const DEAD: Duration = Duration::from_secs(50);

/// Where a relay is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Server {
    pub host: String,
    pub port: u16,
    /// Always, except for a relay on this PC (tests).
    pub tls: bool,
}

impl Server {
    /// Geng-fi's; `None` in a build without one.
    pub fn ours() -> Option<Server> {
        RELAY_DOMAIN.map(|host| Server { host: host.to_owned(), port: 443, tls: true })
    }
}

/// What the relay tells the host.
#[derive(Debug, Deserialize)]
struct Comes {
    guest: String,
}

/// The room's name at the relay, and the secret that proves it is ours: the
/// name is its hash.
struct Place {
    name: String,
    secret: String,
}

impl Place {
    fn new() -> Result<Place> {
        let secret = super::new_key()?;
        let hash = Sha256::digest(&secret);
        let hex: String = hash.iter().take(16).map(|b| format!("{b:02x}")).collect();
        Ok(Place { name: format!("{RELAYED}{hex}"), secret })
    }
}

/// Keeps the room open at the relay until it closes. An error when the relay
/// could never be reached: another way in is needed.
pub(super) fn keep_open(server: &Server, shared: &Arc<Shared>, board: &Arc<Board>) -> Result<()> {
    let place = Place::new()?;
    let mut opened = false;
    let mut failures = 0;
    while !shared.stop.load(Ordering::Relaxed) {
        let since = Instant::now();
        let why = match wait_for_guests(server, &place, shared, board, &mut opened) {
            Ok(()) => break,
            Err(e) => e,
        };
        tracing::warn!("room: {why}");
        if opened {
            // The same link works again once we are back.
            let mut status = shared.status.lock();
            status.tunnel = TunnelState::Failed;
            status.tunnel_error = Some(why.message);
        } else if failures + 1 >= FIRST_TRIES {
            return Err(why);
        }
        if since.elapsed() >= DEAD {
            failures = 0;
        }
        sleep_unless(&shared.stop, Duration::from_secs(RETRIES[failures.min(RETRIES.len() - 1)]));
        failures += 1;
    }
    let mut status = shared.status.lock();
    status.invite = None;
    status.tunnel = TunnelState::Off;
    Ok(())
}

/// One connection to the relay, for as long as it lasts.
fn wait_for_guests(
    server: &Server,
    place: &Place,
    shared: &Arc<Shared>,
    board: &Arc<Board>,
    opened: &mut bool,
) -> Result<()> {
    let started = Instant::now();
    let Some(mut conn) = connect_unless(server, place, shared)? else { return Ok(()) };
    {
        let mut status = shared.status.lock();
        if status.invite.is_none() {
            status.invite = RoomInvite::new(&place.name, &board.tunnel_key.lock());
        }
        status.tunnel = TunnelState::Ready;
        status.tunnel_error = None;
    }
    *opened = true;
    tracing::info!("room: open at the relay after {} ms", started.elapsed().as_millis());
    let lost = |e: String| GengfiError::network(format!("lost the relay ({e})"));
    let mut pinged = Instant::now();
    loop {
        if shared.stop.load(Ordering::Relaxed) {
            conn.close();
            return Ok(());
        }
        match conn.receive_as::<Comes>(Duration::from_millis(100)) {
            Ok(Heard::Message(Comes { guest })) => let_in(server, place, &guest, shared, board),
            Ok(Heard::Nothing) => {}
            Ok(Heard::End) => return Err(lost("closed".into())),
            Err(e) => return Err(lost(e.to_string())),
        }
        if pinged.elapsed() >= PING_EVERY {
            pinged = Instant::now();
            conn.ping().map_err(|e| lost(e.to_string()))?;
        }
        if conn.silent_for() >= DEAD {
            return Err(lost("no answer".into()));
        }
    }
}

/// Connects on another thread, so that closing the room never waits for a
/// network that doesn't answer. `None` when the room closed meanwhile.
fn connect_unless(server: &Server, place: &Place, shared: &Shared) -> Result<Option<Conn>> {
    let (done, wait) = crossbeam_channel::bounded(1);
    let (server, path, secret) = (server.clone(), format!("/host/{}", place.name), place.secret.clone());
    spawn("gengfi-room-relay-in", move || {
        // Dropped, and so closed, when nobody waits any more.
        let _ = done.send(Conn::connect_relay(&server, &path, Some(&secret)));
    });
    loop {
        if shared.stop.load(Ordering::Relaxed) {
            return Ok(None);
        }
        match wait.recv_timeout(Duration::from_millis(100)) {
            Ok(result) => return result.map(Some),
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                return Err(GengfiError::internal("cannot start a thread"));
            }
        }
    }
}

/// Opens our end of a guest's connection, and serves them.
fn let_in(server: &Server, place: &Place, guest: &str, shared: &Arc<Shared>, board: &Arc<Board>) {
    if guest.len() != 32 || !guest.bytes().all(|b| b.is_ascii_hexdigit()) {
        return;
    }
    if board.connections.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
        board.connections.fetch_sub(1, Ordering::SeqCst);
        return;
    }
    let (server, path, secret) = (server.clone(), format!("/host/{}/{guest}", place.name), place.secret.clone());
    let (shared, board) = (shared.clone(), board.clone());
    spawn("gengfi-room-guest", move || {
        match Conn::connect_relay(&server, &path, Some(&secret)) {
            // Closed while we connected: nobody comes in any more.
            Ok(conn) if shared.stop.load(Ordering::Relaxed) => conn.close(),
            Ok(conn) => serve_guest(conn, Door::Tunnel, &shared, &board),
            Err(e) => tracing::debug!("room: a guest couldn't be let in ({e})"),
        }
        board.connections.fetch_sub(1, Ordering::SeqCst);
    });
}
