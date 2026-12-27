//! The two ways the room's messages travel, behind one type.
//!
//! * Through Cloudflare: a WebSocket. The host's end listens on 127.0.0.1 and
//!   only cloudflared talks to it; guests connect to
//!   `wss://<tunnel>.trycloudflare.com/room`.
//! * Directly (same network, or a port opened on the router): one JSON object
//!   per line over TCP, as since the first version of the rooms.
//!
//! Everything here is bounded, since the other end may be anybody: the size of
//! a message, the time a handshake or a message may take, the time a write may
//! block.

use super::Message;
use gengfi_model::listen::{RoomInvite, TUNNEL_DOMAIN};
use gengfi_model::{GengfiError, Result};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{WebSocket, http};

/// Longest message accepted.
pub const MAX_MESSAGE: usize = 64 * 1024;
/// How long opening a connection may take, up to the first message.
pub const HANDSHAKE: Duration = Duration::from_secs(5);
/// Same through Cloudflare and TLS, for a guest far away.
const GUEST_HANDSHAKE: Duration = Duration::from_secs(12);
const CONNECT: Duration = Duration::from_secs(4);
/// A write stuck this long means the other end is gone.
const WRITE: Duration = Duration::from_secs(5);
/// Path of the WebSocket: anything else gets a 404.
pub const PATH: &str = "/room";

/// What [`Conn::receive`] found.
#[derive(Debug)]
#[allow(clippy::large_enum_variant)] // read and used at once, never stored
pub enum Received {
    Message(Message),
    /// Nothing in the time given.
    Nothing,
    /// The other end closed the connection.
    End,
}

/// A TCP stream whose reads stop at a set moment, however slowly the bytes
/// come (a plain read timeout starts again with every byte).
struct Timed {
    stream: TcpStream,
    until: Arc<parking_lot::Mutex<Instant>>,
}

impl Read for Timed {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.until.lock().saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ErrorKind::WouldBlock.into());
        }
        self.stream.set_read_timeout(Some(left.max(Duration::from_millis(1))))?;
        self.stream.read(buf)
    }
}

impl Write for Timed {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.stream.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

trait ReadWrite: Read + Write + Send {}
impl<T: Read + Write + Send> ReadWrite for T {}

enum Wire {
    /// Lines, and what was read after the last one.
    Lines(Timed, Vec<u8>),
    Socket(Box<WebSocket<Box<dyn ReadWrite>>>),
}

/// An open connection to a guest or to the host.
pub struct Conn {
    wire: Wire,
    until: Arc<parking_lot::Mutex<Instant>>,
    /// The connection underneath, to close it from another thread.
    socket: TcpStream,
}

fn config() -> WebSocketConfig {
    // Small buffers: messages are a few hundred bytes.
    WebSocketConfig::default()
        .read_buffer_size(4 * 1024)
        .write_buffer_size(0)
        .max_write_buffer_size(2 * MAX_MESSAGE)
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE))
}

fn timed(stream: TcpStream, limit: Duration) -> io::Result<(Timed, TcpStream)> {
    stream.set_nodelay(true)?;
    stream.set_write_timeout(Some(WRITE))?;
    let socket = stream.try_clone()?;
    Ok((Timed { stream, until: Arc::new(parking_lot::Mutex::new(Instant::now() + limit)) }, socket))
}

fn would_block(e: &io::Error) -> bool {
    matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted)
}

impl Conn {
    /// A direct connection, at either end.
    pub fn direct(stream: TcpStream) -> io::Result<Conn> {
        let (timed, socket) = timed(stream, HANDSHAKE)?;
        Ok(Conn { until: timed.until.clone(), wire: Wire::Lines(timed, Vec::new()), socket })
    }

    /// The host's end of a WebSocket: answers the request cloudflared passes on.
    pub fn accept(stream: TcpStream) -> io::Result<Conn> {
        let (timed, socket) = timed(stream, HANDSHAKE)?;
        let until = timed.until.clone();
        #[allow(clippy::result_large_err, reason = "tungstenite's signature")]
        let check = |request: &Request, response: Response| -> std::result::Result<Response, ErrorResponse> {
            if request.uri().path() == PATH {
                return Ok(response);
            }
            let mut refused = ErrorResponse::new(None);
            *refused.status_mut() = http::StatusCode::NOT_FOUND;
            Err(refused)
        };
        let stream: Box<dyn ReadWrite> = Box::new(timed);
        let socket_end = tungstenite::accept_hdr_with_config(stream, check, Some(config()))
            .map_err(|e| io::Error::other(e.to_string()))?;
        Ok(Conn { wire: Wire::Socket(Box::new(socket_end)), until, socket })
    }

    /// Connects to a direct address of the host.
    pub fn connect_direct(addr: &SocketAddr) -> io::Result<Conn> {
        Conn::direct(TcpStream::connect_timeout(addr, CONNECT)?)
    }

    /// Connects to a room through its tunnel.
    pub fn connect_tunnel(invite: &RoomInvite) -> Result<Conn> {
        let host = invite.host();
        let network = |e: String| GengfiError::network(format!("can't reach the room's host ({e})"));
        let stream = reach(&host).map_err(|e| network(e.to_string()))?;
        let (timed, socket) = timed(stream, GUEST_HANDSHAKE).map_err(|e| network(e.to_string()))?;
        let until = timed.until.clone();
        // Checked against the system's certificates, for this very name.
        let tls = native_tls::TlsConnector::new().map_err(|e| network(e.to_string()))?;
        let secure = tls.connect(&host, timed).map_err(|e| match e {
            native_tls::HandshakeError::Failure(e) => network(e.to_string()),
            native_tls::HandshakeError::WouldBlock(_) => network("timed out".into()),
        })?;
        let stream: Box<dyn ReadWrite> = Box::new(secure);
        let (socket_end, _) =
            tungstenite::client::client_with_config(format!("wss://{host}{PATH}"), stream, Some(config())).map_err(
                |e| match e {
                    // Cloudflare answers for a tunnel that is gone.
                    tungstenite::HandshakeError::Failure(tungstenite::Error::Http(r)) => {
                        network(format!("Cloudflare says {}", r.status().as_u16()))
                    }
                    tungstenite::HandshakeError::Failure(e) => network(e.to_string()),
                    tungstenite::HandshakeError::Interrupted(_) => network("timed out".into()),
                },
            )?;
        Ok(Conn { wire: Wire::Socket(Box::new(socket_end)), until, socket })
    }

    /// A WebSocket guest of a host on this PC, without Cloudflare (tests).
    #[cfg(test)]
    pub fn connect_loopback(port: u16, path: &str) -> io::Result<Conn> {
        let (timed, socket) = timed(TcpStream::connect(("127.0.0.1", port))?, HANDSHAKE)?;
        let until = timed.until.clone();
        let stream: Box<dyn ReadWrite> = Box::new(timed);
        let url = format!("ws://127.0.0.1:{port}{path}");
        let (end, _) = tungstenite::client::client_with_config(url, stream, Some(config()))
            .map_err(|e| io::Error::other(e.to_string()))?;
        Ok(Conn { wire: Wire::Socket(Box::new(end)), until, socket })
    }

    /// The connection underneath, to end it from another thread.
    pub fn handle(&self) -> io::Result<TcpStream> {
        self.socket.try_clone()
    }

    pub fn send(&mut self, message: &Message) -> io::Result<()> {
        let mut text = serde_json::to_string(message).map_err(io::Error::other)?;
        match &mut self.wire {
            Wire::Lines(stream, _) => {
                text.push('\n');
                stream.write_all(text.as_bytes())
            }
            Wire::Socket(ws) => ws.send(tungstenite::Message::text(text)).map_err(|e| io::Error::other(e.to_string())),
        }
    }

    /// The next message, waiting for it at most `wait`.
    pub fn receive(&mut self, wait: Duration) -> io::Result<Received> {
        *self.until.lock() = Instant::now() + wait;
        match &mut self.wire {
            Wire::Lines(stream, pending) => loop {
                if let Some(end) = pending.iter().position(|b| *b == b'\n') {
                    let line: Vec<u8> = pending.drain(..=end).collect();
                    return parse(&line);
                }
                if pending.len() > MAX_MESSAGE {
                    return Err(io::Error::other("message too long"));
                }
                let mut buf = [0u8; 4096];
                match stream.read(&mut buf) {
                    Ok(0) => return Ok(Received::End),
                    Ok(n) => pending.extend_from_slice(&buf[..n]),
                    Err(e) if would_block(&e) => return Ok(Received::Nothing),
                    Err(e) => return Err(e),
                }
            },
            Wire::Socket(ws) => loop {
                match ws.read() {
                    Ok(tungstenite::Message::Text(text)) => return parse(text.as_bytes()),
                    // Answered by the library.
                    Ok(tungstenite::Message::Ping(_) | tungstenite::Message::Pong(_)) => {
                        if self.until.lock().saturating_duration_since(Instant::now()).is_zero() {
                            return Ok(Received::Nothing);
                        }
                    }
                    Ok(tungstenite::Message::Close(_)) => return Ok(Received::End),
                    Ok(_) => return Err(io::Error::other("unexpected kind of message")),
                    Err(tungstenite::Error::Io(e)) if would_block(&e) => return Ok(Received::Nothing),
                    Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                        return Ok(Received::End);
                    }
                    Err(e) => return Err(io::Error::other(e.to_string())),
                }
            },
        }
    }

    /// Ends the connection, saying so.
    pub fn close(mut self) {
        if let Wire::Socket(ws) = &mut self.wire {
            let _ = ws.close(None);
            let _ = ws.flush();
        }
        let _ = self.socket.shutdown(Shutdown::Both);
    }
}

fn parse(text: &[u8]) -> io::Result<Received> {
    serde_json::from_slice(text).map(Received::Message).map_err(io::Error::other)
}

/// Connects to Cloudflare for `host`. A tunnel's name is a few seconds old when
/// a friend first asks for it: a name server that doesn't know it yet may
/// repeat so for minutes. Every tunnel is behind the same addresses, so those
/// of the domain itself do as well (TLS then checks who answers).
fn reach(host: &str) -> io::Result<TcpStream> {
    let mut last = io::Error::new(ErrorKind::NotFound, "no address");
    for name in [host, TUNNEL_DOMAIN] {
        match (name, 443).to_socket_addrs() {
            Ok(addrs) => {
                for addr in addrs.take(4) {
                    match TcpStream::connect_timeout(&addr, CONNECT) {
                        Ok(s) => return Ok(s),
                        Err(e) => last = e,
                    }
                }
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}
