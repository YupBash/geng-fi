//! An opened, probed source: loader + decoder, ready to produce audio.

use crate::decode::{DecodeError, Decoder};
use crate::loader::{InterruptSlot, LoadProgress, LoaderContext, StreamLoader};
use legato_model::{AudioSource, LoadRequest};
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

/// Longest wait for the stream length when the resolver did not provide it.
const LENGTH_WAIT: Duration = Duration::from_secs(10);

/// A source whose container was probed (headers are local).
#[derive(Debug)]
pub(crate) struct Prepared {
    pub request: LoadRequest,
    pub loader: StreamLoader,
    pub slot: InterruptSlot,
    pub decoder: Decoder,
    hint: Option<String>,
}

impl Prepared {
    /// Opens the request's source and probes it. Blocks on the network (until
    /// the headers are downloaded); returns `Interrupted` when `flag` is raised.
    pub fn open(request: LoadRequest, ctx: &LoaderContext, flag: Arc<AtomicUsize>) -> Result<Self, DecodeError> {
        let slot = InterruptSlot::new(flag);
        let (loader, hint) = match &request.source {
            AudioSource::Stream(info) => {
                let loader = ctx.open(info).map_err(DecodeError::Fatal)?;
                (loader, info.container.extension().map(str::to_owned))
            }
            AudioSource::File { path } => {
                let hint = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
                (StreamLoader::from_file(path).map_err(DecodeError::Fatal)?, hint)
            }
        };
        wait_for_length(&loader, &slot)?;
        let decoder = open_decoder(&loader, &slot, hint.as_deref())?;
        Ok(Self { request, loader, slot, decoder, hint })
    }

    /// Re-probes after an interrupted read and positions the decoder at `frame`.
    pub fn reopen(&mut self, frame: u64) -> Result<(), DecodeError> {
        let mut decoder = open_decoder(&self.loader, &self.slot, self.hint.as_deref())?;
        decoder.seek_to_frame(frame)?;
        self.decoder = decoder;
        Ok(())
    }

    /// Download progress of the source.
    pub fn progress(&self) -> LoadProgress {
        self.loader.progress()
    }

    /// The loader's fatal error, which explains a decoder I/O failure better.
    pub fn refine_error(&self, e: DecodeError) -> DecodeError {
        if self.slot.is_raised() {
            // Formats may wrap or swallow an aborted read: treat it as the interruption.
            return DecodeError::Interrupted;
        }
        match self.loader.error() {
            Some(le) => DecodeError::Source(le),
            None => e,
        }
    }
}

fn open_decoder(loader: &StreamLoader, slot: &InterruptSlot, hint: Option<&str>) -> Result<Decoder, DecodeError> {
    let reader = loader.reader().map_err(DecodeError::Fatal)?.with_interrupt(slot.clone());
    match Decoder::open(Box::new(reader), hint) {
        Ok(d) => Ok(d),
        // The probe reports aborted reads as "no format found": trust the flag.
        Err(_) if slot.is_raised() => Err(DecodeError::Interrupted),
        Err(e) => Err(match loader.error() {
            Some(le) => DecodeError::Source(le),
            None => e,
        }),
    }
}

fn wait_for_length(loader: &StreamLoader, slot: &InterruptSlot) -> Result<(), DecodeError> {
    let deadline = Instant::now() + LENGTH_WAIT;
    while loader.total_bytes().is_none() && Instant::now() < deadline {
        if let Some(e) = loader.error() {
            return Err(DecodeError::Source(e));
        }
        if slot.is_raised() {
            return Err(DecodeError::Interrupted);
        }
        loader.wait_for_length(Duration::from_millis(20));
    }
    // Unknown length after the wait: decode sequentially (not seekable).
    Ok(())
}
