//! Effects applied by the decoder thread (never in the real-time callback):
//! the 10-band equalizer and the equal-power crossfade curve.
//!
//! The equalizer is a cascade of RBJ biquads: a low shelf for the lowest band,
//! a high shelf for the highest, peaking filters in between. Filters run in
//! `f64` (cheap at audio rates, and stable for 31 Hz at 48 kHz).

use gengfi_model::settings::{EQ_BANDS_HZ, EQ_MAX_DB};

/// Bands whose gain is below this are skipped (no audible effect).
const MIN_BAND_DB: f32 = 0.05;
/// Q of the peaking bands (one octave apart).
const PEAK_Q: f64 = 1.41;
/// Slope of the shelves (1 = steepest without overshoot).
const SHELF_SLOPE: f64 = 1.0;
/// Bands above this fraction of the Nyquist frequency are skipped.
const MAX_FREQ_RATIO: f64 = 0.45;

#[derive(Clone, Copy, Debug, Default)]
struct Coefs {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

#[derive(Clone, Copy, Debug)]
enum Shape {
    LowShelf,
    Peak,
    HighShelf,
}

impl Coefs {
    /// RBJ audio EQ cookbook coefficients, normalized by `a0`.
    fn design(shape: Shape, freq: f64, gain_db: f64, rate: f64) -> Self {
        let a = 10f64.powf(gain_db / 40.0);
        let w0 = 2.0 * std::f64::consts::PI * freq / rate;
        let (sin, cos) = w0.sin_cos();
        let (b0, b1, b2, a0, a1, a2) = match shape {
            Shape::Peak => {
                let alpha = sin / (2.0 * PEAK_Q);
                (1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a, 1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a)
            }
            Shape::LowShelf | Shape::HighShelf => {
                let alpha = sin / 2.0 * ((a + 1.0 / a) * (1.0 / SHELF_SLOPE - 1.0) + 2.0).sqrt();
                let k = 2.0 * a.sqrt() * alpha;
                if matches!(shape, Shape::LowShelf) {
                    (
                        a * ((a + 1.0) - (a - 1.0) * cos + k),
                        2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                        a * ((a + 1.0) - (a - 1.0) * cos - k),
                        (a + 1.0) + (a - 1.0) * cos + k,
                        -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                        (a + 1.0) + (a - 1.0) * cos - k,
                    )
                } else {
                    (
                        a * ((a + 1.0) + (a - 1.0) * cos + k),
                        -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                        a * ((a + 1.0) + (a - 1.0) * cos - k),
                        (a + 1.0) - (a - 1.0) * cos + k,
                        2.0 * ((a - 1.0) - (a + 1.0) * cos),
                        (a + 1.0) - (a - 1.0) * cos - k,
                    )
                }
            }
        };
        Self { b0: b0 / a0, b1: b1 / a0, b2: b2 / a0, a1: a1 / a0, a2: a2 / a0 }
    }

    /// Magnitude response at `freq` (for tests).
    #[cfg(test)]
    fn magnitude(&self, freq: f64, rate: f64) -> f64 {
        use std::f64::consts::PI;
        let w = 2.0 * PI * freq / rate;
        let (c1, s1, c2, s2) = (w.cos(), w.sin(), (2.0 * w).cos(), (2.0 * w).sin());
        let num = ((self.b0 + self.b1 * c1 + self.b2 * c2).powi(2) + (self.b1 * s1 + self.b2 * s2).powi(2)).sqrt();
        let den = ((1.0 + self.a1 * c1 + self.a2 * c2).powi(2) + (self.a1 * s1 + self.a2 * s2).powi(2)).sqrt();
        num / den
    }
}

/// One biquad with per-channel state (transposed direct form II).
#[derive(Clone, Debug)]
struct Biquad {
    /// Index of its band in [`EQ_BANDS_HZ`].
    band: usize,
    c: Coefs,
    z: Vec<[f64; 2]>,
}

impl Biquad {
    #[inline]
    fn run(&mut self, ch: usize, x: f64) -> f64 {
        let z = &mut self.z[ch];
        let y = self.c.b0 * x + z[0];
        z[0] = self.c.b1 * x - self.c.a1 * y + z[1];
        z[1] = self.c.b2 * x - self.c.a2 * y;
        y
    }
}

/// The equalizer of the decoder thread.
#[derive(Debug, Default)]
pub struct Equalizer {
    settings: Option<gengfi_model::Equalizer>,
    rate: u32,
    channels: usize,
    filters: Vec<Biquad>,
    /// Linear gain: preamp minus automatic headroom for boosts.
    gain: f64,
}

impl Equalizer {
    /// An equalizer that does nothing until configured.
    pub fn new() -> Self {
        Self::default()
    }

    /// Applies new settings (or a new format). Filter state is kept when only
    /// the gains change, so the change is click-free enough.
    pub fn configure(&mut self, settings: &gengfi_model::Equalizer, rate: u32, channels: usize) {
        let same_format = self.rate == rate && self.channels == channels;
        if same_format && self.settings.as_ref() == Some(settings) {
            return;
        }
        self.settings = Some(settings.clone());
        self.rate = rate;
        self.channels = channels.max(1);
        let old = std::mem::take(&mut self.filters);
        self.filters.clear();
        self.gain = 1.0;
        if !settings.is_active() || rate == 0 {
            return;
        }
        let bands = settings.effective_bands();
        let rate_f = f64::from(rate);
        let last = EQ_BANDS_HZ.len() - 1;
        for (i, (&hz, &db)) in EQ_BANDS_HZ.iter().zip(bands.iter()).enumerate() {
            let db = db.clamp(-EQ_MAX_DB, EQ_MAX_DB);
            if db.abs() < MIN_BAND_DB || f64::from(hz) > rate_f * MAX_FREQ_RATIO {
                continue;
            }
            let shape = match i {
                0 => Shape::LowShelf,
                i if i == last => Shape::HighShelf,
                _ => Shape::Peak,
            };
            let c = Coefs::design(shape, f64::from(hz), f64::from(db), rate_f);
            // Keep the state of the same band (bands turned on or off shift the
            // others in the list): no click on an edit.
            let z = old
                .iter()
                .find(|b| b.band == i)
                .filter(|_| same_format)
                .map_or_else(|| vec![[0.0; 2]; self.channels], |b| b.z.clone());
            self.filters.push(Biquad { band: i, c, z });
        }
        let boost = bands.iter().copied().fold(0.0f32, f32::max);
        let preamp = settings.preamp_db.clamp(-EQ_MAX_DB, EQ_MAX_DB);
        self.gain = 10f64.powf(f64::from(preamp - boost) / 20.0);
    }

    /// `true` when `process` changes the samples.
    pub fn is_active(&self) -> bool {
        !self.filters.is_empty() || (self.gain - 1.0).abs() > 1e-6
    }

    /// Clears the filter memory (after a flush: the next samples are unrelated).
    pub fn reset(&mut self) {
        for f in &mut self.filters {
            f.z.iter_mut().for_each(|z| *z = [0.0; 2]);
        }
    }

    /// Filters interleaved `samples` in place.
    pub fn process(&mut self, samples: &mut [f32]) {
        if !self.is_active() {
            return;
        }
        let ch = self.channels;
        let gain = self.gain;
        for frame in samples.chunks_exact_mut(ch) {
            for (c, s) in frame.iter_mut().enumerate() {
                let mut x = f64::from(*s) * gain;
                for f in &mut self.filters {
                    x = f.run(c, x);
                }
                *s = x as f32;
            }
        }
    }
}

/// Equal-power crossfade gains `(fade_in, fade_out)` at progress `t` (0..=1).
pub fn crossfade_gains(t: f32) -> (f32, f32) {
    let t = t.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2;
    (t.sin(), t.cos())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_model::Equalizer as Settings;

    fn db(x: f64) -> f64 {
        20.0 * x.log10()
    }

    #[test]
    fn peaking_band_hits_its_gain() {
        let c = Coefs::design(Shape::Peak, 1000.0, 6.0, 48_000.0);
        assert!((db(c.magnitude(1000.0, 48_000.0)) - 6.0).abs() < 0.05);
        assert!(db(c.magnitude(100.0, 48_000.0)).abs() < 0.5, "far bands are untouched");
        let s = Coefs::design(Shape::LowShelf, 31.0, -6.0, 48_000.0);
        assert!((db(s.magnitude(10.0, 48_000.0)) + 6.0).abs() < 0.5);
        assert!(db(s.magnitude(2_000.0, 48_000.0)).abs() < 0.1);
        let h = Coefs::design(Shape::HighShelf, 16_000.0, 4.0, 48_000.0);
        assert!((db(h.magnitude(20_000.0, 48_000.0)) - 4.0).abs() < 0.8);
    }

    #[test]
    fn flat_or_disabled_is_a_no_op() {
        let mut eq = Equalizer::new();
        eq.configure(&Settings::default(), 48_000, 2);
        assert!(!eq.is_active());
        let mut s = vec![0.5f32, -0.25, 0.1, 0.9];
        let copy = s.clone();
        eq.process(&mut s);
        assert_eq!(s, copy);
        let mut on = Settings::from_preset("flat");
        on.enabled = true;
        eq.configure(&on, 48_000, 2);
        assert!(!eq.is_active());
    }

    /// RMS gain of the equalizer on a sine at `freq`.
    fn sine_gain(eq: &mut Equalizer, freq: f32, rate: u32) -> f32 {
        let n = rate as usize; // one second, stereo
        let mut buf: Vec<f32> = (0..n)
            .flat_map(|i| {
                let v = (2.0 * std::f32::consts::PI * freq * i as f32 / rate as f32).sin() * 0.25;
                [v, v]
            })
            .collect();
        eq.reset();
        eq.process(&mut buf);
        let tail = &buf[buf.len() / 2..]; // skip the transient
        let rms = (tail.iter().map(|s| s * s).sum::<f32>() / tail.len() as f32).sqrt();
        rms / (0.25 / 2f32.sqrt())
    }

    #[test]
    fn competitive_preset_cuts_mids_and_keeps_bass() {
        let mut eq = Equalizer::new();
        let comp = Settings::from_preset("competitive");
        assert!(comp.enabled);
        eq.configure(&comp, 48_000, 2);
        assert!(eq.is_active());
        let bass = sine_gain(&mut eq, 60.0, 48_000);
        let presence = sine_gain(&mut eq, 2_000.0, 48_000);
        assert!((0.9..1.1).contains(&bass), "bass {bass}");
        assert!(presence < 0.5, "2 kHz is cut for footsteps: {presence}");
    }

    #[test]
    fn boosts_get_headroom() {
        let mut eq = Equalizer::new();
        let boost = Settings::from_preset("bass_boost");
        eq.configure(&boost, 44_100, 2);
        // Boosted band ends near unity, the rest is attenuated: no clipping.
        let bass = sine_gain(&mut eq, 40.0, 44_100);
        let mid = sine_gain(&mut eq, 3_000.0, 44_100);
        assert!(bass <= 1.15, "bass {bass}");
        assert!(mid < bass);
    }

    fn custom(bands_db: [f32; 10]) -> Settings {
        Settings { enabled: true, preset: "custom".into(), bands_db, preamp_db: 0.0 }
    }

    /// Interleaved stereo 1 kHz sine, frames `from..to`.
    fn sine_1k(from: usize, to: usize) -> Vec<f32> {
        (from..to)
            .flat_map(|i| {
                let v = (2.0 * std::f32::consts::PI * 1_000.0 * i as f32 / 48_000.0).sin() * 0.25;
                [v, v]
            })
            .collect()
    }

    #[test]
    fn custom_band_edits_apply_at_once_without_a_click() {
        let mut both = custom([3.0, 0.0, 0.0, 0.0, 0.0, 6.0, 0.0, 0.0, 0.0, 0.0]);
        let one = custom([0.0, 0.0, 0.0, 0.0, 0.0, 6.0, 0.0, 0.0, 0.0, 0.0]);
        // The 31 Hz band is set back to 0 dB mid-stream: the 1 kHz band goes on
        // as if it had always been alone.
        let mut eq = Equalizer::new();
        eq.configure(&both, 48_000, 2);
        eq.process(&mut sine_1k(0, 24_000));
        eq.configure(&one, 48_000, 2);
        let mut after = sine_1k(24_000, 24_096);
        eq.process(&mut after);
        let mut reference = Equalizer::new();
        reference.configure(&one, 48_000, 2);
        reference.process(&mut sine_1k(0, 24_000));
        let mut expected = sine_1k(24_000, 24_096);
        reference.process(&mut expected);
        let jump = after.iter().zip(&expected).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(jump < 0.01, "click of {jump} when a band is turned off");
        // A new curve changes the very next samples.
        both.bands_db[5] = -6.0;
        eq.configure(&both, 48_000, 2);
        let cut = sine_gain(&mut eq, 1_000.0, 48_000);
        assert!(cut < 0.5, "1 kHz now cut: {cut}");
    }

    #[test]
    fn crossfade_is_equal_power() {
        for t in [0.0, 0.25, 0.5, 0.9, 1.0] {
            let (i, o) = crossfade_gains(t);
            assert!((i * i + o * o - 1.0).abs() < 1e-5);
        }
        assert_eq!(crossfade_gains(0.0), (0.0, 1.0));
        assert!((crossfade_gains(1.0).0 - 1.0).abs() < 1e-6);
    }
}
