//! Blocking `Read + Seek` view of a sparse download.

use super::Shared;
use legato_model::LegatoError;
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicUsize, Ordering};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Duration;
use symphonia::core::io::MediaSource;

/// How long a blocked read sleeps between checks of the interrupt flag.
const WAIT_SLICE: Duration = Duration::from_millis(20);

/// Why a read failed (wrapped in an [`io::Error`] of kind `Other`).
#[derive(Clone, Debug, PartialEq)]
pub enum ReadError {
    /// The data was not available and the attached interrupt flag was raised:
    /// the caller has commands to process. The read may be retried later.
    Interrupted,
    /// The loader was dropped.
    Cancelled,
    /// The download failed for good (e.g. `StreamExpired`).
    Failed(LegatoError),
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReadError::Interrupted => f.write_str("read interrupted"),
            ReadError::Cancelled => f.write_str("download cancelled"),
            ReadError::Failed(e) => write!(f, "download failed: {e}"),
        }
    }
}

impl std::error::Error for ReadError {}

/// Extracts the [`ReadError`] carried by an I/O error produced by a [`StreamReader`].
pub fn read_error_of(e: &io::Error) -> Option<&ReadError> {
    e.get_ref().and_then(|inner| inner.downcast_ref::<ReadError>())
}

/// A replaceable interrupt counter shared with a reader: blocked reads abort while
/// it is non-zero (the engine counts commands not yet processed by the decoder
/// thread). A reader created on a helper thread (preload) watches that thread's
/// cancel flag; the thread that adopts the reader swaps in its own counter.
#[derive(Clone, Debug, Default)]
pub struct InterruptSlot(Arc<Mutex<Arc<AtomicUsize>>>);

impl InterruptSlot {
    /// A slot watching `flag`.
    pub fn new(flag: Arc<AtomicUsize>) -> Self {
        Self(Arc::new(Mutex::new(flag)))
    }

    /// Watches `flag` from now on.
    pub fn replace(&self, flag: Arc<AtomicUsize>) {
        *self.0.lock() = flag;
    }

    /// `true` when the watched counter is non-zero.
    pub fn is_raised(&self) -> bool {
        self.0.lock().load(Ordering::Acquire) > 0
    }
}

/// Reads a stream through its loader, blocking until bytes are downloaded.
///
/// Implements symphonia's [`MediaSource`]: seekable when the length is known.
pub struct StreamReader {
    shared: Arc<Shared>,
    file: File,
    /// Logical read position.
    pos: u64,
    /// Position of the OS file cursor (avoids redundant seeks).
    file_pos: u64,
    interrupt: InterruptSlot,
}

impl fmt::Debug for StreamReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StreamReader").field("pos", &self.pos).finish_non_exhaustive()
    }
}

impl StreamReader {
    pub(crate) fn new(shared: Arc<Shared>) -> legato_model::Result<Self> {
        let path = shared.state.lock().path.clone();
        let file = File::open(&path)
            .map_err(|e| LegatoError::io(format!("cannot open {}: {e}", path.display())))?;
        Ok(Self { shared, file, pos: 0, file_pos: 0, interrupt: InterruptSlot::default() })
    }

    /// Uses `slot` to abort blocked reads (see [`ReadError::Interrupted`]).
    pub fn with_interrupt(mut self, slot: InterruptSlot) -> Self {
        self.interrupt = slot;
        self
    }

    /// Current read position.
    pub fn position(&self) -> u64 {
        self.pos
    }

    /// Waits until `self.pos` is readable. Returns how many bytes are available
    /// from there (0 = end of stream).
    fn wait_available(&mut self) -> io::Result<u64> {
        let shared = self.shared.clone();
        let mut st = shared.state.lock();
        st.reader_pos = self.pos;
        let mut requested = false;
        loop {
            if let Some(total) = st.total
                && self.pos >= total
            {
                return Ok(0);
            }
            if let Some(end) = st.ranges.covered_end(self.pos) {
                return Ok(end - self.pos);
            }
            if let Some(e) = &st.error {
                return Err(io::Error::other(ReadError::Failed(e.clone())));
            }
            if st.complete {
                // Complete with unknown length: past the end.
                return Ok(0);
            }
            if shared.is_cancelled() {
                return Err(io::Error::other(ReadError::Cancelled));
            }
            if self.interrupt.is_raised() {
                return Err(io::Error::other(ReadError::Interrupted));
            }
            if !requested {
                st.priority = Some(self.pos);
                requested = true;
                shared.cond.notify_all();
            }
            shared.cond.wait_for(&mut st, WAIT_SLICE);
        }
    }
}

impl Read for StreamReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let available = self.wait_available()?;
        if available == 0 {
            return Ok(0);
        }
        let want = buf.len().min(usize::try_from(available).unwrap_or(usize::MAX));
        if self.file_pos != self.pos {
            self.file.seek(SeekFrom::Start(self.pos))?;
            self.file_pos = self.pos;
        }
        let n = self.file.read(&mut buf[..want])?;
        self.pos += n as u64;
        self.file_pos = self.pos;
        Ok(n)
    }
}

impl Seek for StreamReader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let target = match to {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
            SeekFrom::End(d) => match self.shared.total() {
                Some(total) => total.checked_add_signed(d),
                None => {
                    return Err(io::Error::new(io::ErrorKind::Unsupported, "stream length unknown"));
                }
            },
        };
        let target = target.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek out of range"))?;
        self.pos = target;
        Ok(target)
    }
}

impl MediaSource for StreamReader {
    fn is_seekable(&self) -> bool {
        self.shared.total().is_some()
    }

    fn byte_len(&self) -> Option<u64> {
        self.shared.total()
    }
}
