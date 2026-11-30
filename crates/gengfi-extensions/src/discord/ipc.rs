//! Discord RPC over the local IPC pipe of the Discord app
//! (`\\.\pipe\discord-ipc-0` .. `-9`). Nothing goes through the Internet.
//!
//! Every frame is an 8-byte header (opcode, payload length; little-endian
//! `u32`) followed by a JSON payload. The client sends a handshake with its
//! application id, waits for the `READY` dispatch, then sends `SET_ACTIVITY`
//! commands; Discord answers each command with a frame carrying the same nonce.
//!
//! Reads are bounded by a timeout (the Windows transport polls
//! `PeekNamedPipe`, like Discord's own `discord-rpc` library), so a Discord
//! client that stops answering can never block the extension thread for good.

use serde_json::{Value, json};
use std::fmt;
use std::time::Duration;

pub const OP_HANDSHAKE: u32 = 0;
pub const OP_FRAME: u32 = 1;
pub const OP_CLOSE: u32 = 2;
pub const OP_PING: u32 = 3;
pub const OP_PONG: u32 = 4;

/// Largest payload accepted from Discord (bounded memory).
const MAX_PAYLOAD: usize = 64 * 1024;
/// How long Discord gets to answer the handshake or a command.
pub const REPLY_TIMEOUT: Duration = Duration::from_secs(5);
/// Frames skipped while waiting for an answer before giving up.
const MAX_SKIPPED_FRAMES: usize = 32;

/// A byte stream to the Discord app.
pub trait Transport: Send {
    fn write_all(&mut self, bytes: &[u8]) -> std::io::Result<()>;
    /// Fills `buf` completely, or fails (`TimedOut` after `timeout`).
    fn read_exact(&mut self, buf: &mut [u8], timeout: Duration) -> std::io::Result<()>;
}

/// Why a Discord exchange failed.
#[derive(Debug)]
pub enum IpcError {
    /// The Discord app is not running (no IPC pipe).
    NotRunning,
    /// The connection broke or Discord stopped answering.
    Io(std::io::Error),
    /// Discord refused: invalid application id, invalid activity, ...
    Rejected(String),
}

impl fmt::Display for IpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IpcError::NotRunning => f.write_str("Discord is not running"),
            IpcError::Io(e) => write!(f, "connection to Discord lost ({e})"),
            IpcError::Rejected(m) => write!(f, "Discord refused: {m}"),
        }
    }
}

impl From<std::io::Error> for IpcError {
    fn from(e: std::io::Error) -> Self {
        IpcError::Io(e)
    }
}

/// Header + JSON payload.
pub fn encode(op: u32, payload: &Value) -> Vec<u8> {
    let body = payload.to_string();
    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(&op.to_le_bytes());
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(body.as_bytes());
    out
}

/// Reads one frame.
pub fn read_frame(t: &mut dyn Transport, timeout: Duration) -> Result<(u32, Value), IpcError> {
    let mut header = [0u8; 8];
    t.read_exact(&mut header, timeout)?;
    let op = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    if len > MAX_PAYLOAD {
        return Err(IpcError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("frame of {len} bytes"),
        )));
    }
    let mut body = vec![0u8; len];
    t.read_exact(&mut body, timeout)?;
    let value = serde_json::from_slice(&body)
        .map_err(|e| IpcError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, e)))?;
    Ok((op, value))
}

/// Text of a `CLOSE` frame or an `ERROR` event.
fn error_text(v: &Value) -> String {
    let message = v["message"].as_str().or_else(|| v["data"]["message"].as_str()).unwrap_or("unknown error");
    match v["code"].as_u64().or_else(|| v["data"]["code"].as_u64()) {
        Some(code) => format!("{message} (code {code})"),
        None => message.to_owned(),
    }
}

/// An open, handshaken connection.
pub struct Connection {
    transport: Box<dyn Transport>,
    nonce: u64,
    /// Discord user name from the `READY` event.
    pub user: Option<String>,
}

impl Connection {
    /// Sends the handshake and waits for `READY`.
    pub fn handshake(mut transport: Box<dyn Transport>, client_id: &str) -> Result<Connection, IpcError> {
        transport.write_all(&encode(OP_HANDSHAKE, &json!({ "v": 1, "client_id": client_id })))?;
        let mut conn = Connection { transport, nonce: 0, user: None };
        let ready = conn.wait(|v| v["evt"] == "READY")?;
        let user = &ready["data"]["user"];
        conn.user = user["global_name"].as_str().or_else(|| user["username"].as_str()).map(str::to_owned);
        Ok(conn)
    }

    /// Shows `activity` on the user's profile (`None` clears it). `pid` ties it
    /// to a process: Discord clears it by itself when that process exits.
    pub fn set_activity(&mut self, pid: u32, activity: Option<&Value>) -> Result<(), IpcError> {
        self.nonce += 1;
        let nonce = self.nonce.to_string();
        let command = json!({
            "cmd": "SET_ACTIVITY",
            "args": { "pid": pid, "activity": activity },
            "nonce": nonce,
        });
        self.transport.write_all(&encode(OP_FRAME, &command))?;
        let answer = self.wait(|v| v["nonce"] == nonce.as_str())?;
        if answer["evt"] == "ERROR" { Err(IpcError::Rejected(error_text(&answer))) } else { Ok(()) }
    }

    /// Says goodbye (best effort).
    pub fn close(mut self) {
        let _ = self.transport.write_all(&encode(OP_CLOSE, &json!({})));
    }

    /// Reads frames until one matches, answering pings on the way.
    fn wait(&mut self, matches: impl Fn(&Value) -> bool) -> Result<Value, IpcError> {
        for _ in 0..MAX_SKIPPED_FRAMES {
            let (op, value) = read_frame(self.transport.as_mut(), REPLY_TIMEOUT)?;
            match op {
                OP_FRAME if matches(&value) => return Ok(value),
                OP_PING => self.transport.write_all(&encode(OP_PONG, &value))?,
                OP_CLOSE => return Err(IpcError::Rejected(error_text(&value))),
                _ => {}
            }
        }
        Err(IpcError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, "no answer from Discord")))
    }
}

/// Opens the first Discord IPC pipe found.
pub fn connect() -> Result<Box<dyn Transport>, IpcError> {
    imp::connect()
}

#[cfg(windows)]
mod imp {
    use super::{IpcError, Transport};
    use std::fs::File;
    use std::io::{Read, Write};
    use std::os::windows::io::AsRawHandle;
    use std::time::{Duration, Instant};

    // Linked through the toolchain's regular libkernel32.a (not windows-sys'
    // raw-dylib import library), like gengfi-win's ffi.rs.
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn PeekNamedPipe(
            pipe: *mut core::ffi::c_void,
            buffer: *mut core::ffi::c_void,
            buffer_size: u32,
            bytes_read: *mut u32,
            total_available: *mut u32,
            bytes_left_this_message: *mut u32,
        ) -> i32;
    }

    struct Pipe(File);

    impl Pipe {
        fn available(&self) -> std::io::Result<usize> {
            let mut avail = 0u32;
            // SAFETY: the handle is a pipe owned by `self.0`; only the
            // `total_available` out-pointer is used.
            let ok = unsafe {
                PeekNamedPipe(
                    self.0.as_raw_handle(),
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut(),
                    &mut avail,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 { Err(std::io::Error::last_os_error()) } else { Ok(avail as usize) }
        }
    }

    impl Transport for Pipe {
        fn write_all(&mut self, bytes: &[u8]) -> std::io::Result<()> {
            self.0.write_all(bytes)?;
            self.0.flush()
        }

        fn read_exact(&mut self, buf: &mut [u8], timeout: Duration) -> std::io::Result<()> {
            let deadline = Instant::now() + timeout;
            let mut filled = 0;
            while filled < buf.len() {
                let avail = self.available()?;
                if avail > 0 {
                    let end = filled + avail.min(buf.len() - filled);
                    match self.0.read(&mut buf[filled..end])? {
                        0 => return Err(std::io::ErrorKind::UnexpectedEof.into()),
                        n => filled += n,
                    }
                } else if Instant::now() >= deadline {
                    return Err(std::io::ErrorKind::TimedOut.into());
                } else {
                    std::thread::sleep(Duration::from_millis(15));
                }
            }
            Ok(())
        }
    }

    pub fn connect() -> Result<Box<dyn Transport>, IpcError> {
        for i in 0..10 {
            let path = format!(r"\\.\pipe\discord-ipc-{i}");
            if let Ok(file) = std::fs::OpenOptions::new().read(true).write(true).open(&path) {
                return Ok(Box::new(Pipe(file)));
            }
        }
        Err(IpcError::NotRunning)
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{IpcError, Transport};

    pub fn connect() -> Result<Box<dyn Transport>, IpcError> {
        Err(IpcError::NotRunning)
    }
}

#[cfg(test)]
pub(crate) mod testing {
    //! An in-memory Discord: answers the handshake and every command.
    use super::*;
    use parking_lot::Mutex;
    use std::collections::VecDeque;
    use std::sync::Arc;

    /// What the fake Discord saw and how it behaves.
    #[derive(Default)]
    pub struct FakeDiscord {
        /// Frames received from the client: `(op, payload)`.
        pub received: Vec<(u32, Value)>,
        /// Bytes waiting to be read by the client.
        pub outgoing: VecDeque<u8>,
        /// Refuse the handshake with this message (bad application id).
        pub reject_handshake: Option<String>,
        /// Answer `SET_ACTIVITY` with an `ERROR` event carrying this message.
        pub reject_activity: Option<String>,
        /// Send a ping before each answer.
        pub ping_first: bool,
        /// Stop answering (simulates a frozen client).
        pub silent: bool,
    }

    impl FakeDiscord {
        fn push(&mut self, op: u32, payload: Value) {
            self.outgoing.extend(encode(op, &payload));
        }

        fn on_frame(&mut self, op: u32, v: Value) {
            self.received.push((op, v.clone()));
            if self.silent {
                return;
            }
            if self.ping_first && op != OP_PONG {
                self.push(OP_PING, json!({ "ping": 1 }));
            }
            match op {
                OP_HANDSHAKE => match self.reject_handshake.clone() {
                    Some(message) => self.push(OP_CLOSE, json!({ "code": 4000, "message": message })),
                    None => self.push(
                        OP_FRAME,
                        json!({ "cmd": "DISPATCH", "evt": "READY", "data": { "v": 1, "user": { "username": "ghost_fan", "global_name": "Ghost Fan" } } }),
                    ),
                },
                OP_FRAME => {
                    let nonce = v["nonce"].clone();
                    match self.reject_activity.clone() {
                        Some(message) => self.push(
                            OP_FRAME,
                            json!({ "cmd": "SET_ACTIVITY", "evt": "ERROR", "data": { "code": 4000, "message": message }, "nonce": nonce }),
                        ),
                        None => self.push(
                            OP_FRAME,
                            json!({ "cmd": "SET_ACTIVITY", "evt": null, "data": v["args"]["activity"], "nonce": nonce }),
                        ),
                    }
                }
                _ => {}
            }
        }

        /// Activities set so far (`Value::Null` = cleared).
        pub fn activities(&self) -> Vec<Value> {
            self.received
                .iter()
                .filter(|(op, v)| *op == OP_FRAME && v["cmd"] == "SET_ACTIVITY")
                .map(|(_, v)| v["args"]["activity"].clone())
                .collect()
        }
    }

    /// Client end of the fake pipe.
    pub struct FakePipe(pub Arc<Mutex<FakeDiscord>>);

    impl Transport for FakePipe {
        fn write_all(&mut self, bytes: &[u8]) -> std::io::Result<()> {
            let op = u32::from_le_bytes(bytes[0..4].try_into().expect("header"));
            let v: Value = serde_json::from_slice(&bytes[8..]).expect("json payload");
            self.0.lock().on_frame(op, v);
            Ok(())
        }

        fn read_exact(&mut self, buf: &mut [u8], _timeout: Duration) -> std::io::Result<()> {
            let mut d = self.0.lock();
            if d.outgoing.len() < buf.len() {
                return Err(std::io::ErrorKind::TimedOut.into());
            }
            for b in buf.iter_mut() {
                *b = d.outgoing.pop_front().expect("checked length");
            }
            Ok(())
        }
    }

    pub fn fake() -> (Arc<Mutex<FakeDiscord>>, Box<dyn Transport>) {
        let d = Arc::new(Mutex::new(FakeDiscord::default()));
        (d.clone(), Box::new(FakePipe(d)))
    }
}

#[cfg(test)]
mod tests {
    use super::testing::fake;
    use super::*;

    #[test]
    fn frames_round_trip() {
        let bytes = encode(OP_FRAME, &json!({ "a": 1 }));
        assert_eq!(&bytes[0..4], &1u32.to_le_bytes());
        assert_eq!(&bytes[4..8], &7u32.to_le_bytes());
        let (discord, mut t) = fake();
        discord.lock().outgoing.extend(bytes);
        let (op, v) = read_frame(t.as_mut(), REPLY_TIMEOUT).unwrap();
        assert_eq!((op, v), (OP_FRAME, json!({ "a": 1 })));
        // Oversized frames are refused before allocating.
        let mut huge = 1u32.to_le_bytes().to_vec();
        huge.extend_from_slice(&(10_000_000u32).to_le_bytes());
        discord.lock().outgoing.extend(huge);
        assert!(matches!(read_frame(t.as_mut(), REPLY_TIMEOUT), Err(IpcError::Io(_))));
    }

    #[test]
    fn handshake_activity_and_pings() {
        let (discord, t) = fake();
        discord.lock().ping_first = true;
        let mut conn = Connection::handshake(t, "1234567890123456789").unwrap();
        assert_eq!(conn.user.as_deref(), Some("Ghost Fan"));
        conn.set_activity(42, Some(&json!({ "type": 2, "details": "Song" }))).unwrap();
        conn.set_activity(42, None).unwrap();
        let d = discord.lock();
        assert_eq!(d.received[0], (OP_HANDSHAKE, json!({ "v": 1, "client_id": "1234567890123456789" })));
        assert!(d.received.iter().any(|(op, _)| *op == OP_PONG), "pings are answered");
        assert_eq!(d.activities(), vec![json!({ "type": 2, "details": "Song" }), Value::Null]);
        let set = d.received.iter().find(|(op, _)| *op == OP_FRAME).unwrap();
        assert_eq!(set.1["args"]["pid"], 42);
    }

    /// Real Discord app: a made-up id is refused, which exercises the pipe,
    /// the polling reads and the framing without showing anything.
    #[test]
    #[ignore = "needs the Discord app running on this PC"]
    fn live_discord_refuses_a_made_up_id() {
        let transport = connect().expect("Discord is running");
        match Connection::handshake(transport, "10000000000000001") {
            Err(IpcError::Rejected(m)) => eprintln!("Discord answered: {m}"),
            Err(e) => panic!("expected a refusal, got {e}"),
            Ok(_) => panic!("a made-up id was accepted"),
        }
    }

    /// Geng-fi's own application id is accepted (handshake only: nothing is
    /// shown on the profile).
    #[test]
    #[ignore = "needs the Discord app running on this PC"]
    fn live_discord_accepts_geng_fi_application() {
        let transport = connect().expect("Discord is running");
        let conn = Connection::handshake(transport, super::super::DEFAULT_CLIENT_ID).expect("accepted");
        eprintln!("connected as {:?}", conn.user);
        conn.close();
    }

    #[test]
    fn refusals_and_silence() {
        let (discord, t) = fake();
        discord.lock().reject_handshake = Some("Invalid Client ID".into());
        let err = Connection::handshake(t, "1").err().expect("refused");
        assert!(
            matches!(&err, IpcError::Rejected(m) if m.contains("Invalid Client ID") && m.contains("4000")),
            "{err}"
        );

        let (discord, t) = fake();
        let mut conn = Connection::handshake(t, "1").unwrap();
        discord.lock().reject_activity = Some("child \"activity\" fails".into());
        assert!(matches!(conn.set_activity(1, None), Err(IpcError::Rejected(_))));
        discord.lock().silent = true;
        assert!(matches!(conn.set_activity(1, None), Err(IpcError::Io(e)) if e.kind() == std::io::ErrorKind::TimedOut));
    }
}
