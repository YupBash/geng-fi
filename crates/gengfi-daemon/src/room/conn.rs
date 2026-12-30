//! The ways the room's messages travel, behind one type.
//!
//! * Through Geng-fi's relay: a WebSocket, both ends connecting out to it.
//! * Through a Cloudflare tunnel: a WebSocket. The host's end listens on 127.0.0.1 and
//!   only cloudflared talks to it; guests connect to
//!   `wss://<tunnel>.trycloudflare.com/room`.
//! * Directly (same network, or a port opened on the router): one JSON object
//!   per line over TCP, as since the first version of the rooms.
//!
//! Everything here is bounded, since the other end may be anybody: the size of
//! a message, the time a handshake or a message may take, the time a write may
//! block.

use super::Message;
use super::relay::Server;
use gengfi_model::listen::{RoomInvite, TUNNEL_DOMAIN};
use gengfi_model::{GengfiError, Result};
use serde::de::DeserializeOwned;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tungstenite::client::IntoClientRequest;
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
pub enum Heard<T> {
    Message(T),
    /// Nothing in the time given.
    Nothing,
    /// The other end closed the connection.
    End,
}

/// What the other end of a room says.
pub type Received = Heard<Message>;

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
    /// When something last came.
    heard: Instant,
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
        Ok(Conn { until: timed.until.clone(), wire: Wire::Lines(timed, Vec::new()), socket, heard: Instant::now() })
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
        Ok(Conn { wire: Wire::Socket(Box::new(socket_end)), until, socket, heard: Instant::now() })
    }

    /// Connects to a direct address of the host.
    pub fn connect_direct(addr: &SocketAddr) -> io::Result<Conn> {
        Conn::direct(TcpStream::connect_timeout(addr, CONNECT)?)
    }

    /// Connects to a room through its tunnel.
    pub fn connect_tunnel(invite: &RoomInvite) -> Result<Conn> {
        Conn::connect_socket(&invite.host(), 443, true, PATH, None, &[&invite.host(), TUNNEL_DOMAIN])
    }

    /// The same for a tunnel of ours, to know whether it works yet. Its name is
    /// not looked up: this PC would remember for minutes that it doesn't exist.
    pub fn try_tunnel(invite: &RoomInvite) -> Result<()> {
        Conn::connect_socket(&invite.host(), 443, true, PATH, None, &[TUNNEL_DOMAIN]).map(Conn::close)
    }

    /// Connects to the relay; `secret` for the host's ends.
    pub fn connect_relay(server: &Server, path: &str, secret: Option<&str>) -> Result<Conn> {
        Conn::connect_socket(&server.host, server.port, server.tls, path, secret, &[&server.host])
    }

    /// Opens a WebSocket to `host`, found at one of `names`.
    fn connect_socket(
        host: &str,
        port: u16,
        tls: bool,
        path: &str,
        secret: Option<&str>,
        names: &[&str],
    ) -> Result<Conn> {
        let network = |e: String| GengfiError::network(format!("can't reach the room's host ({e})"));
        let stream = reach(names, port).map_err(|e| network(e.to_string()))?;
        let (timed, socket) = timed(stream, GUEST_HANDSHAKE).map_err(|e| network(e.to_string()))?;
        let until = timed.until.clone();
        // Checked against the system's certificates, for this very name.
        let stream: Box<dyn ReadWrite> = if tls {
            let tls = native_tls::TlsConnector::new().map_err(|e| network(e.to_string()))?;
            Box::new(tls.connect(host, timed).map_err(|e| match e {
                native_tls::HandshakeError::Failure(e) => network(e.to_string()),
                native_tls::HandshakeError::WouldBlock(_) => network("timed out".into()),
            })?)
        } else {
            Box::new(timed)
        };
        let scheme = if tls { "wss" } else { "ws" };
        let mut request = format!("{scheme}://{host}:{port}{path}")
            .into_client_request()
            .map_err(|e| GengfiError::internal(e.to_string()))?;
        if let Some(secret) = secret {
            let secret = http::HeaderValue::from_str(secret).map_err(|e| GengfiError::internal(e.to_string()))?;
            request.headers_mut().insert("X-Room-Secret", secret);
        }
        let (socket_end, _) =
            tungstenite::client::client_with_config(request, stream, Some(config())).map_err(|e| match e {
                // Cloudflare answers for a tunnel that is gone, or isn't there yet.
                tungstenite::HandshakeError::Failure(tungstenite::Error::Http(r)) => {
                    network(format!("Cloudflare says {}", r.status().as_u16()))
                }
                tungstenite::HandshakeError::Failure(e) => network(e.to_string()),
                tungstenite::HandshakeError::Interrupted(_) => network("timed out".into()),
            })?;
        Ok(Conn { wire: Wire::Socket(Box::new(socket_end)), until, socket, heard: Instant::now() })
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
        Ok(Conn { wire: Wire::Socket(Box::new(end)), until, socket, heard: Instant::now() })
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

    /// Asks the other end for a sign of life; see [`Conn::silent_for`].
    pub fn ping(&mut self) -> io::Result<()> {
        match &mut self.wire {
            Wire::Lines(..) => Ok(()),
            Wire::Socket(ws) => {
                ws.send(tungstenite::Message::Ping(Vec::new().into())).map_err(|e| io::Error::other(e.to_string()))
            }
        }
    }

    /// For how long nothing came, answers to [`Conn::ping`] included.
    pub fn silent_for(&self) -> Duration {
        self.heard.elapsed()
    }

    /// The next message, waiting for it at most `wait`.
    pub fn receive(&mut self, wait: Duration) -> io::Result<Received> {
        self.receive_as(wait)
    }

    /// The same, for another kind of message.
    pub fn receive_as<T: DeserializeOwned>(&mut self, wait: Duration) -> io::Result<Heard<T>> {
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
                    Ok(0) => return Ok(Heard::End),
                    Ok(n) => pending.extend_from_slice(&buf[..n]),
                    Err(e) if would_block(&e) => return Ok(Heard::Nothing),
                    Err(e) => return Err(e),
                }
            },
            Wire::Socket(ws) => loop {
                match ws.read() {
                    Ok(tungstenite::Message::Text(text)) => {
                        self.heard = Instant::now();
                        return parse(text.as_bytes());
                    }
                    // Answered by the library.
                    Ok(tungstenite::Message::Ping(_) | tungstenite::Message::Pong(_)) => {
                        self.heard = Instant::now();
                        if self.until.lock().saturating_duration_since(Instant::now()).is_zero() {
                            return Ok(Heard::Nothing);
                        }
                    }
                    Ok(tungstenite::Message::Close(_)) => return Ok(Heard::End),
                    Ok(_) => return Err(io::Error::other("unexpected kind of message")),
                    Err(tungstenite::Error::Io(e)) if would_block(&e) => return Ok(Heard::Nothing),
                    Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                        return Ok(Heard::End);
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

fn parse<T: DeserializeOwned>(text: &[u8]) -> io::Result<Heard<T>> {
    serde_json::from_slice(text).map(Heard::Message).map_err(io::Error::other)
}

/// Connects to the first of `names` that answers. A tunnel's name is a few seconds old when
/// a friend first asks for it: a name server that doesn't know it yet may
/// repeat so for minutes. Every tunnel is behind the same addresses, so those
/// of the domain itself do as well (TLS then checks who answers).
fn reach(names: &[&str], port: u16) -> io::Result<TcpStream> {
    let mut last = io::Error::new(ErrorKind::NotFound, "no address");
    for name in names {
        match (*name, port).to_socket_addrs() {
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
