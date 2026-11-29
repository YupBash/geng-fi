//! Sample-rate conversion (rubato 5) and channel mapping.
//!
//! The pipeline works in at most two channels ("render layout"): sources are
//! mapped to mono or stereo before resampling, and the output stage spreads the
//! render layout onto the device channels. This keeps the resampler and the ring
//! buffer small even on 7.1 devices.

use crate::config::ResamplerQuality;
use legato_model::{LegatoError, Result};
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Async, Fft, FixedAsync, FixedSync, Indexing, PolynomialDegree};

/// Resampler input chunk, in frames.
const CHUNK_FRAMES: usize = 1024;
/// -3 dB weight for centre/surround channels in downmixes.
const MINUS_3DB: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// Channel count of the render layout for a device with `device_channels` channels.
pub fn render_channels(device_channels: usize) -> usize {
    device_channels.clamp(1, 2)
}

/// Maps interleaved `input` with `in_ch` channels to `out_ch` (1 or 2) channels,
/// appending to `out`:
/// * mono -> stereo: duplicated;
/// * stereo -> mono: averaged;
/// * N > 2 -> stereo: front L/R plus centre and surrounds at -3 dB (normalized);
/// * N -> mono: average of all channels.
pub fn map_channels(input: &[f32], in_ch: usize, out_ch: usize, out: &mut Vec<f32>) {
    let in_ch = in_ch.max(1);
    let frames = input.len() / in_ch;
    out.reserve(frames * out_ch);
    match (in_ch, out_ch) {
        (a, b) if a == b => out.extend_from_slice(&input[..frames * in_ch]),
        (1, 2) => {
            for &s in &input[..frames] {
                out.push(s);
                out.push(s);
            }
        }
        (n, 1) => {
            let scale = 1.0 / n as f32;
            for f in input.chunks_exact(n) {
                out.push(f.iter().sum::<f32>() * scale);
            }
        }
        (n, _) => {
            // Weights per input channel: (left, right). Channel order follows the
            // usual FL, FR, FC, LFE, SL, SR(, BL, BR) layout; LFE is dropped.
            let mut wl = [0.0f32; 8];
            let mut wr = [0.0f32; 8];
            for c in 0..n.min(8) {
                let (l, r) = match c {
                    0 => (1.0, 0.0),
                    1 => (0.0, 1.0),
                    2 => (MINUS_3DB, MINUS_3DB),
                    3 if n >= 6 => (0.0, 0.0),
                    c if c % 2 == 0 => (MINUS_3DB, 0.0),
                    _ => (0.0, MINUS_3DB),
                };
                wl[c] = l;
                wr[c] = r;
            }
            let nl: f32 = wl.iter().sum::<f32>().max(1.0);
            let nr: f32 = wr.iter().sum::<f32>().max(1.0);
            for f in input.chunks_exact(n) {
                let (mut l, mut r) = (0.0, 0.0);
                for (c, &s) in f.iter().take(8).enumerate() {
                    l += s * wl[c];
                    r += s * wr[c];
                }
                out.push(l / nl);
                out.push(r / nr);
            }
        }
    }
}

/// Streaming resampler for interleaved `f32` with a fixed channel count.
/// A pass-through when the rates are equal.
pub struct Resampler {
    inner: Option<Box<dyn rubato::Resampler<f32>>>,
    channels: usize,
    in_rate: u32,
    out_rate: u32,
    /// Input frames waiting for a full chunk (interleaved, < one chunk + one packet).
    pending: Vec<f32>,
    out_buf: Vec<f32>,
    /// Output frames still to drop (resampler start-up delay).
    delay_left: usize,
    in_total: u64,
    out_total: u64,
    delay: usize,
}

impl std::fmt::Debug for Resampler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Resampler")
            .field("in_rate", &self.in_rate)
            .field("out_rate", &self.out_rate)
            .field("channels", &self.channels)
            .field("active", &self.inner.is_some())
            .finish()
    }
}

impl Resampler {
    /// Creates a resampler from `in_rate` to `out_rate` for `channels` channels.
    pub fn new(in_rate: u32, out_rate: u32, channels: usize, quality: ResamplerQuality) -> Result<Self> {
        if in_rate == 0 || out_rate == 0 || channels == 0 {
            return Err(LegatoError::audio(format!("invalid resampler config {in_rate}->{out_rate} x{channels}")));
        }
        let inner: Option<Box<dyn rubato::Resampler<f32>>> = if in_rate == out_rate {
            None
        } else {
            let r: Box<dyn rubato::Resampler<f32>> = match quality {
                ResamplerQuality::Fast => Box::new(
                    Async::<f32>::new_poly(
                        f64::from(out_rate) / f64::from(in_rate),
                        1.0,
                        PolynomialDegree::Cubic,
                        CHUNK_FRAMES,
                        channels,
                        FixedAsync::Input,
                    )
                    .map_err(|e| LegatoError::audio(format!("resampler: {e}")))?,
                ),
                ResamplerQuality::High => Box::new(
                    Fft::<f32>::new(in_rate as usize, out_rate as usize, CHUNK_FRAMES, channels, FixedSync::Input)
                        .map_err(|e| LegatoError::audio(format!("resampler: {e}")))?,
                ),
            };
            Some(r)
        };
        let (out_cap, delay) = match &inner {
            Some(r) => (r.output_frames_max() * channels, r.output_delay()),
            None => (0, 0),
        };
        Ok(Self {
            inner,
            channels,
            in_rate,
            out_rate,
            pending: Vec::with_capacity(CHUNK_FRAMES * channels * 2),
            out_buf: vec![0.0; out_cap],
            delay_left: delay,
            in_total: 0,
            out_total: 0,
            delay,
        })
    }

    /// `true` when the rates differ.
    pub fn is_active(&self) -> bool {
        self.inner.is_some()
    }

    /// Input rate.
    pub fn in_rate(&self) -> u32 {
        self.in_rate
    }

    /// Output rate.
    pub fn out_rate(&self) -> u32 {
        self.out_rate
    }

    /// Channel count.
    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Feeds interleaved `input`; resampled output is handed to `sink` in pieces.
    pub fn process(&mut self, input: &[f32], sink: &mut dyn FnMut(&[f32])) -> Result<()> {
        if self.inner.is_none() {
            sink(input);
            return Ok(());
        }
        self.in_total += (input.len() / self.channels) as u64;
        self.pending.extend_from_slice(input);
        loop {
            let need = self.inner.as_ref().map_or(0, |r| r.input_frames_next());
            if need == 0 || self.pending.len() < need * self.channels {
                return Ok(());
            }
            self.run_chunk(need, None, sink)?;
            self.pending.drain(..need * self.channels);
        }
    }

    /// End of stream: pushes the buffered input and the resampler tail through.
    pub fn flush(&mut self, sink: &mut dyn FnMut(&[f32])) -> Result<()> {
        if self.inner.is_none() {
            return Ok(());
        }
        let expected = self.in_total * u64::from(self.out_rate) / u64::from(self.in_rate);
        // Bounded: each round produces at least one output frame.
        for _ in 0..64 {
            if self.out_total >= expected {
                break;
            }
            let need = self.inner.as_ref().map_or(0, |r| r.input_frames_next());
            let have = (self.pending.len() / self.channels).min(need);
            self.pending.resize(need * self.channels, 0.0);
            let limit = expected - self.out_total;
            self.run_chunk(need, Some((have, limit)), sink)?;
            self.pending.clear();
        }
        self.pending.clear();
        Ok(())
    }

    /// Drops buffered audio and restarts (after a seek).
    pub fn reset(&mut self) {
        if let Some(r) = self.inner.as_mut() {
            r.reset();
        }
        self.pending.clear();
        self.delay_left = self.delay;
        self.in_total = 0;
        self.out_total = 0;
    }

    /// Resamples the first `need` frames of `pending`. `partial` = (valid input
    /// frames, max output frames to emit) while flushing.
    fn run_chunk(&mut self, need: usize, partial: Option<(usize, u64)>, sink: &mut dyn FnMut(&[f32])) -> Result<()> {
        let Some(r) = self.inner.as_mut() else { return Ok(()) };
        let ch = self.channels;
        let out_frames_cap = self.out_buf.len() / ch;
        let input = InterleavedSlice::new(&self.pending[..need * ch], ch, need)
            .map_err(|e| LegatoError::audio(format!("resampler input: {e}")))?;
        let mut output = InterleavedSlice::new_mut(&mut self.out_buf[..], ch, out_frames_cap)
            .map_err(|e| LegatoError::audio(format!("resampler output: {e}")))?;
        let mut indexing = Indexing::new();
        if let Some((valid, _)) = partial {
            indexing.partial_len = Some(valid);
        }
        let (_, written) = r
            .process_into_buffer(&input, &mut output, Some(&indexing))
            .map_err(|e| LegatoError::audio(format!("resampling failed: {e}")))?;
        let skip = self.delay_left.min(written);
        self.delay_left -= skip;
        let mut emit = written - skip;
        if let Some((_, limit)) = partial {
            emit = emit.min(usize::try_from(limit).unwrap_or(usize::MAX));
        }
        if emit > 0 {
            self.out_total += emit as u64;
            sink(&self.out_buf[skip * ch..(skip + emit) * ch]);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_maps() {
        let mut out = Vec::new();
        map_channels(&[0.1, 0.2], 1, 2, &mut out);
        assert_eq!(out, vec![0.1, 0.1, 0.2, 0.2]);
        out.clear();
        map_channels(&[0.2, 0.4, 1.0, 0.0], 2, 1, &mut out);
        assert!((out[0] - 0.3).abs() < 1e-6 && (out[1] - 0.5).abs() < 1e-6);
        out.clear();
        map_channels(&[0.5, -0.5, 0.0, 1.0, 0.0, 0.0], 6, 2, &mut out);
        assert_eq!(out.len(), 2);
        assert!(out[0] > 0.0 && out[1] < 0.0);
        assert!(out.iter().all(|s| s.abs() <= 1.0));
        out.clear();
        map_channels(&[0.3, 0.4], 2, 2, &mut out);
        assert_eq!(out, vec![0.3, 0.4]);
        assert_eq!(render_channels(8), 2);
        assert_eq!(render_channels(1), 1);
    }

    fn run(quality: ResamplerQuality, in_rate: u32, out_rate: u32) -> Vec<f32> {
        let mut r = Resampler::new(in_rate, out_rate, 2, quality).unwrap();
        assert!(r.is_active());
        let frames = in_rate as usize; // 1 s
        let input: Vec<f32> = (0..frames)
            .flat_map(|i| {
                let s = (i as f32 * 440.0 * std::f32::consts::TAU / in_rate as f32).sin() * 0.5;
                [s, s]
            })
            .collect();
        let mut out = Vec::new();
        // Odd piece sizes, like decoder packets.
        for piece in input.chunks(2 * 1000 + 6) {
            r.process(piece, &mut |s| out.extend_from_slice(s)).unwrap();
        }
        r.flush(&mut |s| out.extend_from_slice(s)).unwrap();
        out
    }

    #[test]
    fn resample_length_and_level() {
        for q in [ResamplerQuality::Fast, ResamplerQuality::High] {
            let out = run(q, 44_100, 48_000);
            let frames = out.len() / 2;
            assert_eq!(frames, 48_000, "{q:?}");
            // Steady-state amplitude preserved (skip edges).
            let peak = out[2000..out.len() - 2000].iter().fold(0.0f32, |m, s| m.max(s.abs()));
            assert!((peak - 0.5).abs() < 0.02, "{q:?} peak {peak}");
        }
        let out = run(ResamplerQuality::Fast, 48_000, 44_100);
        assert_eq!(out.len() / 2, 44_100);
    }

    #[test]
    fn passthrough() {
        let mut r = Resampler::new(48_000, 48_000, 2, ResamplerQuality::Fast).unwrap();
        assert!(!r.is_active());
        let mut out = Vec::new();
        r.process(&[1.0, 2.0], &mut |s| out.extend_from_slice(s)).unwrap();
        r.flush(&mut |s| out.extend_from_slice(s)).unwrap();
        assert_eq!(out, vec![1.0, 2.0]);
        assert!(Resampler::new(0, 48_000, 2, ResamplerQuality::Fast).is_err());
    }
}
