//! Tempo of the song being decoded, for the head-bobbing mascot: the bass
//! energy gives an onset curve (100 per second), whose autocorrelation gives
//! the beat period and a comb over it the phase. Runs on the decoder thread,
//! on track time (not wall time), so buffering ahead does not matter.

/// Envelope rate: one value every 10 ms of track time.
const HOPS_PER_SEC: u32 = 100;
/// Onset history kept (hops).
const WINDOW: usize = 12 * HOPS_PER_SEC as usize;
/// Hops needed before a first estimate, and between estimates.
const FIRST: usize = 6 * HOPS_PER_SEC as usize;
const EVERY: usize = 3 * HOPS_PER_SEC as usize;
/// Tempo range searched (BPM).
const MIN_BPM: f32 = 70.0;
const MAX_BPM: f32 = 180.0;
/// Periodicity needed to call it a beat (autocorrelation at the period over
/// the variance: about 0 for noise, near 1 for a clean beat).
const MIN_CLARITY: f32 = 0.2;

/// A tempo estimate: beats per minute, and the track time (ms) of one beat.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Estimate {
    pub bpm: f32,
    pub beat_ms: u64,
}

/// Follows the tempo of one source.
#[derive(Debug, Clone)]
pub struct TempoTracker {
    rate: u32,
    /// Track time (ms) of hop 0.
    base_ms: u64,
    /// One-pole low-pass state (bass) and its coefficient.
    low: f32,
    alpha: f32,
    /// Current hop: frames and energy so far.
    hop_frames: u32,
    hop_len: u32,
    energy: f32,
    last_log: Option<f32>,
    /// Onsets, by hop index (`hops - onsets.len()` is the first one kept).
    onsets: std::collections::VecDeque<f32>,
    hops: usize,
    next_estimate: usize,
}

impl TempoTracker {
    /// A tracker for audio at `rate` frames per second of track time,
    /// starting at `start_ms` into the track.
    pub fn new(rate: u32, start_ms: u64) -> Self {
        let rate = rate.max(1000);
        let alpha = 1.0 - (-std::f32::consts::TAU * 150.0 / rate as f32).exp();
        Self {
            rate,
            base_ms: start_ms,
            low: 0.0,
            alpha,
            hop_frames: 0,
            hop_len: rate / HOPS_PER_SEC,
            energy: 0.0,
            last_log: None,
            onsets: std::collections::VecDeque::with_capacity(WINDOW),
            hops: 0,
            next_estimate: FIRST,
        }
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Feeds interleaved samples; returns a fresh estimate now and then.
    pub fn feed(&mut self, samples: &[f32], channels: usize) -> Option<Estimate> {
        let channels = channels.max(1);
        let mut out = None;
        for frame in samples.chunks_exact(channels) {
            let mono = frame.iter().sum::<f32>() / channels as f32;
            self.low += (mono - self.low) * self.alpha;
            self.energy += self.low * self.low;
            self.hop_frames += 1;
            if self.hop_frames >= self.hop_len {
                self.end_hop();
                if self.hops >= self.next_estimate {
                    self.next_estimate = self.hops + EVERY;
                    out = self.estimate().or(out);
                }
            }
        }
        out
    }

    fn end_hop(&mut self) {
        let log = (self.energy / self.hop_len as f32 + 1e-9).ln();
        let onset = self.last_log.map_or(0.0, |prev| (log - prev).max(0.0));
        self.last_log = Some(log);
        self.energy = 0.0;
        self.hop_frames = 0;
        if self.onsets.len() == WINDOW {
            self.onsets.pop_front();
        }
        self.onsets.push_back(onset);
        self.hops += 1;
    }

    /// Tempo of the onsets kept, if they are periodic enough.
    pub fn estimate(&self) -> Option<Estimate> {
        let o: Vec<f32> = self.onsets.iter().copied().collect();
        let n = o.len();
        let hps = HOPS_PER_SEC as f32;
        let min_lag = (60.0 * hps / MAX_BPM).floor() as usize;
        let max_lag = (60.0 * hps / MIN_BPM).ceil() as usize;
        if n < max_lag * 4 {
            return None;
        }
        let mean = o.iter().sum::<f32>() / n as f32;
        let c: Vec<f32> = o.iter().map(|v| v - mean).collect();
        let ac = |lag: usize| -> f32 { (lag..n).map(|i| c[i] * c[i - lag]).sum::<f32>() / (n - lag) as f32 };
        let raw: Vec<f32> = (min_lag..=max_lag + 1).map(ac).collect();
        let at = |lag: usize| raw[lag - min_lag];
        // Prefer tempos near 120 BPM, against octave errors.
        let weight = |lag: f32| {
            let bpm = 60.0 * hps / lag;
            let x = (bpm / 120.0).log2();
            (-0.5 * (x / 0.9).powi(2)).exp()
        };
        let best = (min_lag..=max_lag).max_by(|&a, &b| {
            (at(a) * weight(a as f32)).partial_cmp(&(at(b) * weight(b as f32))).unwrap_or(std::cmp::Ordering::Equal)
        })?;
        let variance = ac(0);
        tracing::debug!(bpm = 60.0 * hps / best as f32, clarity = at(best) / variance.max(1e-12), "tempo candidate");
        if variance <= 0.0 || at(best) / variance < MIN_CLARITY {
            return None;
        }
        // Parabolic refinement of the peak.
        let period = if best > min_lag && best <= max_lag {
            let (l, m, r) = (at(best - 1), at(best), at(best + 1));
            let d = l - 2.0 * m + r;
            best as f32 + if d.abs() > 1e-12 { (0.5 * (l - r) / d).clamp(-0.5, 0.5) } else { 0.0 }
        } else {
            best as f32
        };
        // Phase: the offset whose comb of beats collects the most onset.
        let first_hop = self.hops - n;
        let beats = (n as f32 / period).floor() as usize;
        let phase = (0..period.ceil() as usize).max_by(|&a, &b| {
            let score = |off: usize| -> f32 {
                (0..beats)
                    .filter_map(|k| {
                        let i = (n - 1).checked_sub(off + (k as f32 * period).round() as usize)?;
                        Some(
                            o[i] + 0.5 * o.get(i + 1).copied().unwrap_or(0.0)
                                + 0.5 * i.checked_sub(1).map_or(0.0, |j| o[j]),
                        )
                    })
                    .sum()
            };
            score(a).partial_cmp(&score(b)).unwrap_or(std::cmp::Ordering::Equal)
        })?;
        let beat_hop = first_hop + n - 1 - phase;
        Some(Estimate {
            bpm: 60.0 * hps / period,
            beat_ms: self.base_ms + (beat_hop as u64 * 1000) / u64::from(HOPS_PER_SEC),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A kick drum at `bpm` (first kick at `offset_ms`) over a quiet hiss.
    fn kicks(bpm: f32, offset_ms: f32, secs: f32, rate: u32) -> Vec<f32> {
        let period = 60.0 / bpm;
        let mut seed = 7u32;
        (0..(secs * rate as f32) as usize)
            .flat_map(|i| {
                let t = i as f32 / rate as f32;
                let since = (t - offset_ms / 1000.0).rem_euclid(period);
                let kick = if t * 1000.0 >= offset_ms {
                    (-since * 30.0).exp() * (std::f32::consts::TAU * 55.0 * since).sin() * 0.8
                } else {
                    0.0
                };
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = ((seed >> 9) as f32 / (1u32 << 23) as f32 - 0.5) * 0.02;
                let v = kick + noise;
                [v, v]
            })
            .collect()
    }

    fn track(bpm: f32, offset_ms: f32, start_ms: u64) -> Option<Estimate> {
        let rate = 44_100;
        let mut t = TempoTracker::new(rate, start_ms);
        let mut last = None;
        for block in kicks(bpm, offset_ms, 14.0, rate).chunks(4096) {
            if let Some(e) = t.feed(block, 2) {
                last = Some(e);
            }
        }
        last
    }

    #[test]
    fn finds_the_tempo_and_the_beat() {
        for (bpm, offset) in [(128.0f32, 120.0f32), (95.0, 300.0), (150.0, 40.0)] {
            let e = track(bpm, offset, 0).unwrap_or_else(|| panic!("{bpm}: no estimate"));
            assert!((e.bpm - bpm).abs() < 2.0, "{bpm}: got {}", e.bpm);
            let period = 60_000.0 / bpm;
            let off = (e.beat_ms as f32 - offset).rem_euclid(period);
            let err = off.min(period - off);
            assert!(err < 40.0, "{bpm}: beat {} is {err} ms off", e.beat_ms);
        }
    }

    #[test]
    fn beat_times_follow_the_start_position() {
        let a = track(120.0, 0.0, 0).unwrap();
        let b = track(120.0, 0.0, 60_000).unwrap();
        assert_eq!(b.beat_ms - a.beat_ms, 60_000);
    }

    #[test]
    fn noise_has_no_tempo() {
        let rate = 44_100;
        let mut t = TempoTracker::new(rate, 0);
        let mut seed = 1u32;
        let noise: Vec<f32> = (0..rate as usize * 14 * 2)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((seed >> 9) as f32 / (1u32 << 23) as f32 - 0.5) * 0.3
            })
            .collect();
        let got: Vec<Estimate> = noise.chunks(4096).filter_map(|b| t.feed(b, 2)).collect();
        assert!(got.is_empty(), "{got:?}");
    }
}
