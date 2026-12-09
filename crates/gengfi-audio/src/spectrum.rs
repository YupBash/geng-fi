//! Spectrum of what is playing, for the visualizer: the render thread keeps
//! the last samples it played in a small tap, and the bands are computed on
//! request (never on the audio thread).

use realfft::RealFftPlanner;

/// Samples kept (mono), and the FFT size.
pub const TAP_SIZE: usize = 2048;
/// Lowest and highest frequencies shown.
const LOW_HZ: f32 = 40.0;
const HIGH_HZ: f32 = 16_000.0;
/// dB range mapped to 0..=1.
const FLOOR_DB: f32 = -72.0;
const CEIL_DB: f32 = -12.0;

/// The last [`TAP_SIZE`] mono samples played.
#[derive(Debug)]
pub struct Tap {
    buf: Box<[f32; TAP_SIZE]>,
    pos: usize,
}

impl Default for Tap {
    fn default() -> Self {
        Self { buf: Box::new([0.0; TAP_SIZE]), pos: 0 }
    }
}

impl Tap {
    #[inline]
    pub fn push(&mut self, sample: f32) {
        self.buf[self.pos] = sample;
        self.pos = (self.pos + 1) % TAP_SIZE;
    }

    /// The samples, oldest first.
    pub fn snapshot(&self) -> Vec<f32> {
        let mut out = Vec::with_capacity(TAP_SIZE);
        out.extend_from_slice(&self.buf[self.pos..]);
        out.extend_from_slice(&self.buf[..self.pos]);
        out
    }

    pub fn clear(&mut self) {
        self.buf.fill(0.0);
    }
}

/// `bands` levels (0..=1) on a log frequency scale for `samples` at `rate` Hz.
pub fn bands(samples: &[f32], rate: u32, bands: usize) -> Vec<f32> {
    let n = samples.len();
    if bands == 0 || n < 64 || rate == 0 {
        return vec![0.0; bands];
    }
    let mut input: Vec<f32> = samples
        .iter()
        .enumerate()
        .map(|(i, s)| {
            // Hann window.
            let w = 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / (n - 1) as f32).cos();
            s * w
        })
        .collect();
    let fft = RealFftPlanner::<f32>::new().plan_fft_forward(n);
    let mut spectrum = fft.make_output_vec();
    if fft.process(&mut input, &mut spectrum).is_err() {
        return vec![0.0; bands];
    }
    // Amplitude of a full-scale sine is n / 4 with the Hann window.
    let norm = 4.0 / n as f32;
    let bin_hz = rate as f32 / n as f32;
    let high = HIGH_HZ.min(rate as f32 / 2.0);
    (0..bands)
        .map(|b| {
            let f0 = LOW_HZ * (high / LOW_HZ).powf(b as f32 / bands as f32);
            let f1 = LOW_HZ * (high / LOW_HZ).powf((b + 1) as f32 / bands as f32);
            let (i0, i1) = ((f0 / bin_hz) as usize, ((f1 / bin_hz) as usize).max((f0 / bin_hz) as usize + 1));
            let peak = spectrum[i0.min(spectrum.len() - 1)..i1.min(spectrum.len())]
                .iter()
                .map(|c| c.norm() * norm)
                .fold(0.0f32, f32::max);
            let db = 20.0 * peak.max(1e-9).log10();
            ((db - FLOOR_DB) / (CEIL_DB - FLOOR_DB)).clamp(0.0, 1.0)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(hz: f32, rate: u32) -> Vec<f32> {
        (0..TAP_SIZE).map(|i| 0.5 * (std::f32::consts::TAU * hz * i as f32 / rate as f32).sin()).collect()
    }

    #[test]
    fn a_tone_lights_its_band() {
        let levels = bands(&sine(1000.0, 48_000), 48_000, 32);
        let loudest = levels.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap().0;
        // 1 kHz on a 40 Hz..16 kHz log scale of 32 bands sits in band ~17.
        assert!((15..=19).contains(&loudest), "band {loudest}: {levels:?}");
        assert!(levels[loudest] > 0.8);
        assert!(levels[2] < 0.3 && levels[30] < 0.3, "far bands stay low: {levels:?}");
    }

    #[test]
    fn silence_and_edge_cases() {
        assert!(bands(&[0.0; TAP_SIZE], 48_000, 16).iter().all(|&v| v == 0.0));
        assert_eq!(bands(&[0.5; 10], 48_000, 8), vec![0.0; 8]);
        assert!(bands(&sine(440.0, 44_100), 44_100, 0).is_empty());
    }

    #[test]
    fn the_tap_keeps_the_latest_samples_in_order() {
        let mut tap = Tap::default();
        for i in 0..(TAP_SIZE + 3) {
            tap.push(i as f32);
        }
        let s = tap.snapshot();
        assert_eq!(s.len(), TAP_SIZE);
        assert_eq!((s[0], s[TAP_SIZE - 1]), (3.0, (TAP_SIZE + 2) as f32));
    }
}
