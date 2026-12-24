//! Effects applied by the decoder thread (never in the real-time callback):
//! the 10-band equalizer and the equal-power crossfade curve.
//!
//! The equalizer is a cascade of RBJ biquads: a low shelf for the lowest band,
//! a high shelf for the highest, peaking filters in between. Filters run in
//! `f64` (cheap at audio rates, and stable for 31 Hz at 48 kHz).

use gengfi_model::settings::{EQ_BANDS_HZ, EQ_MAX_DB, SoundEffect};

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
    LowPass,
    HighPass,
}

impl Coefs {
    /// RBJ audio EQ cookbook coefficients, normalized by `a0`.
    fn design(shape: Shape, freq: f64, gain_db: f64, rate: f64) -> Self {
        let a = 10f64.powf(gain_db / 40.0);
        let w0 = 2.0 * std::f64::consts::PI * freq / rate;
        let (sin, cos) = w0.sin_cos();
        let (b0, b1, b2, a0, a1, a2) = match shape {
            Shape::LowPass | Shape::HighPass => {
                // Butterworth: flat up to the corner, 12 dB per octave after it.
                let alpha = sin * std::f64::consts::FRAC_1_SQRT_2;
                let (edge, b1) = if matches!(shape, Shape::LowPass) {
                    ((1.0 - cos) / 2.0, 1.0 - cos)
                } else {
                    ((1.0 + cos) / 2.0, -1.0 - cos)
                };
                (edge, b1, edge, 1.0 + alpha, -2.0 * cos, 1.0 - alpha)
            }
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
    /// The sound effect after the bands.
    sound: SoundFx,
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
        self.sound.reset();
    }

    /// Sets the sound effect (reverb or bass boost; the speed is the resampler's).
    pub fn set_sound(&mut self, effect: SoundEffect, rate: u32, channels: usize) {
        if self.sound.effect != effect || self.sound.rate != rate || self.sound.channels != channels {
            self.sound = SoundFx::new(effect, rate, channels.max(1));
        }
    }

    /// Filters interleaved `samples` in place.
    pub fn process(&mut self, samples: &mut [f32]) {
        self.bands(samples);
        self.sound.process(samples);
    }

    fn bands(&mut self, samples: &mut [f32]) {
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

/// Bass boost: a low shelf, with headroom so it doesn't clip.
const BASS_DB: f64 = 9.0;
const BASS_HZ: f64 = 110.0;
/// Freeverb-style tunings (samples at 44.1 kHz).
const COMBS: [usize; 4] = [1116, 1188, 1277, 1356];
const ALLPASSES: [usize; 2] = [556, 441];
/// Right channel delays are a little longer (stereo width).
const SPREAD: usize = 23;
const ROOM: f32 = 0.86;
const DAMP: f32 = 0.3;
const WET: f32 = 0.32;
const DRY: f32 = 0.8;

#[derive(Debug, Default)]
struct Line {
    buf: Vec<f32>,
    pos: usize,
    /// Low-pass memory of a comb.
    low: f32,
}

impl Line {
    fn new(len: usize) -> Self {
        Self { buf: vec![0.0; len.max(1)], pos: 0, low: 0.0 }
    }

    #[inline]
    fn comb(&mut self, x: f32) -> f32 {
        let y = self.buf[self.pos];
        self.low = y * (1.0 - DAMP) + self.low * DAMP;
        self.buf[self.pos] = x + self.low * ROOM;
        self.pos = (self.pos + 1) % self.buf.len();
        y
    }

    #[inline]
    fn allpass(&mut self, x: f32) -> f32 {
        let b = self.buf[self.pos];
        self.buf[self.pos] = x + b * 0.5;
        self.pos = (self.pos + 1) % self.buf.len();
        b - x
    }
}

/// The sound effect of the decoder thread (reverb or bass boost).
#[derive(Debug, Default)]
struct SoundFx {
    effect: SoundEffect,
    rate: u32,
    channels: usize,
    /// Per channel: combs then allpasses.
    reverb: Vec<(Vec<Line>, Vec<Line>)>,
    bass: Option<Biquad>,
    bass_gain: f64,
    /// Reverb level (1: slowed + reverb's).
    wet: f32,
    /// 8D: where the sound is around the head, in turns.
    turn: Option<f64>,
    /// What Underwater, Lo-fi and Telephone do before the reverb.
    voice: Option<Voice>,
}

/// Filters one after the other, with the movement and the wear around them.
#[derive(Debug)]
struct Voice {
    filters: Vec<Biquad>,
    /// Seconds played, for the slow movements.
    time: f64,
    /// Lo-fi: the last milliseconds (interleaved), read back at a wavering
    /// distance like a tired tape.
    tape: Vec<f32>,
    pos: usize,
    /// Lo-fi: random state and the click dying out.
    seed: u32,
    click: f64,
}

/// Longest way back on the tape, in seconds.
const TAPE_SECS: f64 = 0.012;

impl Voice {
    fn new(effect: SoundEffect, rate: u32, channels: usize) -> Option<Self> {
        let filters: &[(Shape, f64)] = match effect {
            SoundEffect::Underwater => &[(Shape::LowPass, 520.0), (Shape::LowPass, 700.0)],
            SoundEffect::LoFi => &[(Shape::HighPass, 70.0), (Shape::LowPass, 3_800.0)],
            SoundEffect::Telephone => &[
                (Shape::HighPass, 420.0),
                (Shape::HighPass, 420.0),
                (Shape::LowPass, 2_900.0),
                (Shape::LowPass, 2_900.0),
            ],
            _ => return None,
        };
        let rate = f64::from(rate.max(1));
        let filters = filters
            .iter()
            .map(|&(shape, hz)| Biquad {
                band: 0,
                c: Coefs::design(shape, hz.min(rate * MAX_FREQ_RATIO), 0.0, rate),
                z: vec![[0.0; 2]; channels],
            })
            .collect();
        let tape = if effect == SoundEffect::LoFi { ((TAPE_SECS * rate) as usize + 2) * channels } else { 0 };
        Some(Self { filters, time: 0.0, tape: vec![0.0; tape], pos: 0, seed: 0x9E37_79B9, click: 0.0 })
    }

    /// Next random number, from 0 to 1 (xorshift).
    fn random(&mut self) -> f64 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        f64::from(self.seed) / f64::from(u32::MAX)
    }

    fn filter(&mut self, ch: usize, x: f64) -> f64 {
        self.filters.iter_mut().fold(x, |x, f| f.run(ch, x))
    }

    fn process(&mut self, effect: SoundEffect, samples: &mut [f32], channels: usize, rate: u32) {
        let rate = f64::from(rate.max(1));
        let wave = |hz: f64, time: f64| (time * hz * std::f64::consts::TAU).sin();
        for frame in samples.chunks_exact_mut(channels) {
            match effect {
                SoundEffect::Underwater => {
                    // The current rocks the sound, slowly.
                    let sway = 1.35 + 0.15 * wave(0.17, self.time);
                    for (c, s) in frame.iter_mut().enumerate() {
                        *s = (self.filter(c, f64::from(*s)) * sway) as f32;
                    }
                }
                SoundEffect::Telephone => {
                    // One small, overdriven speaker.
                    let mid = frame.iter().map(|s| f64::from(*s)).sum::<f64>() / channels as f64;
                    let y = ((self.filter(0, mid) * 2.6).tanh() * 0.6) as f32;
                    frame.fill(y);
                }
                _ => self.tape_frame(
                    frame,
                    channels,
                    rate,
                    0.0045 + 0.0016 * wave(0.6, self.time) + 0.00012 * wave(6.1, self.time),
                ),
            }
            self.time += 1.0 / rate;
        }
    }

    /// One Lo-fi frame, read `back` seconds behind.
    fn tape_frame(&mut self, frame: &mut [f32], channels: usize, rate: f64, back: f64) {
        let len = self.tape.len() / channels;
        // A few clicks a second, each one different, over a faint hiss.
        if self.random() < 5.0 / rate {
            self.click = (self.random() - 0.5) * 0.11;
        }
        let dust = self.click + (self.random() - 0.5) * 0.003;
        self.click *= 1.0 - (900.0 / rate).min(1.0);
        let distance = (back * rate).clamp(1.0, (len - 2) as f64);
        let (whole, part) = (distance as usize, distance.fract());
        for (c, s) in frame.iter_mut().enumerate() {
            self.tape[self.pos * channels + c] = *s;
            let at = |n: usize| f64::from(self.tape[((self.pos + len - n) % len) * channels + c]);
            let x = at(whole) * (1.0 - part) + at(whole + 1) * part;
            let y = self.filter(c, x);
            *s = ((y * 1.5).tanh() * 0.72 + dust) as f32;
        }
        self.pos = (self.pos + 1) % len;
    }
}

/// One turn of the 8D effect around the head, in seconds.
const EIGHT_D_TURN_SECS: f64 = 9.0;

impl SoundFx {
    fn new(effect: SoundEffect, rate: u32, channels: usize) -> Self {
        let mut fx = Self { effect, rate, channels, ..Default::default() };
        let scale = |n: usize| (n as f64 * f64::from(rate) / 44_100.0) as usize;
        let reverb = |channels: usize| -> Vec<(Vec<Line>, Vec<Line>)> {
            (0..channels)
                .map(|c| {
                    let extra = if c % 2 == 1 { SPREAD } else { 0 };
                    (
                        COMBS.iter().map(|&n| Line::new(scale(n + extra))).collect(),
                        ALLPASSES.iter().map(|&n| Line::new(scale(n + extra))).collect(),
                    )
                })
                .collect()
        };
        match effect {
            SoundEffect::EightD => {
                // A little room, so the turning sound feels around the head.
                fx.reverb = reverb(channels);
                fx.wet = 0.35;
                fx.turn = (channels == 2).then_some(0.0);
            }
            SoundEffect::SlowedReverb => {
                fx.wet = 1.0;
                fx.reverb = reverb(channels);
            }
            SoundEffect::BassBoost => {
                let c = Coefs::design(Shape::LowShelf, BASS_HZ, BASS_DB, f64::from(rate.max(1)));
                fx.bass = Some(Biquad { band: 0, c, z: vec![[0.0; 2]; channels] });
                fx.bass_gain = 10f64.powf(-BASS_DB * 0.6 / 20.0);
            }
            SoundEffect::Underwater => {
                fx.reverb = reverb(channels);
                fx.wet = 0.45;
            }
            SoundEffect::None | SoundEffect::Nightcore | SoundEffect::LoFi | SoundEffect::Telephone => {}
        }
        fx.voice = Voice::new(effect, rate, channels);
        fx
    }

    fn reset(&mut self) {
        *self = Self::new(self.effect, self.rate, self.channels.max(1));
    }

    fn process(&mut self, samples: &mut [f32]) {
        let ch = self.channels.max(1);
        if let Some(b) = self.bass.as_mut() {
            for frame in samples.chunks_exact_mut(ch) {
                for (c, s) in frame.iter_mut().enumerate() {
                    *s = b.run(c, f64::from(*s) * self.bass_gain) as f32;
                }
            }
        }
        if let Some(voice) = self.voice.as_mut() {
            voice.process(self.effect, samples, ch, self.rate);
        }
        if !self.reverb.is_empty() {
            for frame in samples.chunks_exact_mut(ch) {
                for (c, s) in frame.iter_mut().enumerate() {
                    let (combs, passes) = &mut self.reverb[c];
                    let input = *s * 0.03;
                    let mut wet: f32 = combs.iter_mut().map(|l| l.comb(input)).sum();
                    for p in passes.iter_mut() {
                        wet = p.allpass(wet);
                    }
                    *s = *s * (1.0 - (1.0 - DRY) * self.wet) + wet * WET * 4.0 * self.wet;
                }
            }
        }
        if let Some(turn) = self.turn.as_mut() {
            let step = 1.0 / (EIGHT_D_TURN_SECS * f64::from(self.rate.max(1)));
            for frame in samples.as_chunks_mut::<2>().0 {
                let angle = *turn * std::f64::consts::TAU;
                // Left-right position, and a softer sound behind the head.
                let pan = angle.sin();
                let behind = 0.85 + 0.15 * angle.cos();
                let quarter = (1.0 + pan) * std::f64::consts::FRAC_PI_4;
                let (l_gain, r_gain) = (quarter.cos(), quarter.sin());
                let mid = f64::from(frame[0] + frame[1]) * 0.5;
                let side = f64::from(frame[0] - frame[1]) * 0.5 * 0.3;
                frame[0] = ((mid * l_gain * std::f64::consts::SQRT_2 + side) * behind) as f32;
                frame[1] = ((mid * r_gain * std::f64::consts::SQRT_2 - side) * behind) as f32;
                *turn = (*turn + step).fract();
            }
        }
    }
}

/// Equal-power crossfade gains `(fade_in, fade_out)` at progress `t` (0..=1).
pub fn crossfade_gains(t: f32) -> (f32, f32) {
    let t = t.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2;
    (t.sin(), t.cos())
}

/// Loudness normalization measured while playing, for streams whose loudness
/// YouTube does not report. The gain starts at 0 dB, then glides toward the
/// level that brings the song to [`AutoGain::TARGET_DB`] once a few seconds
/// were heard, and stops moving after [`AutoGain::FREEZE_SECS`].
#[derive(Debug, Clone)]
pub struct AutoGain {
    sum_sq: f64,
    counted: u64,
    seen: u64,
    /// Current linear gain, and the one it glides to.
    current: f32,
    target: f32,
}

impl AutoGain {
    /// Mean level aimed at (RMS, dBFS): close to YouTube's -14 LUFS for music.
    pub const TARGET_DB: f64 = -15.0;
    const MIN_DB: f64 = -12.0;
    const MAX_DB: f64 = 6.0;
    /// Seconds heard before the gain moves, and after which it stays put.
    const START_SECS: f64 = 1.5;
    pub const FREEZE_SECS: f64 = 30.0;
    /// Blocks quieter than this (silence, fade-ins) are not counted.
    const GATE_DB: f64 = -50.0;
    /// Glide time constant.
    const GLIDE_SECS: f32 = 2.0;

    pub fn new() -> Self {
        Self { sum_sq: 0.0, counted: 0, seen: 0, current: 1.0, target: 1.0 }
    }

    /// The gain reached so far (linear).
    pub fn gain(&self) -> f32 {
        self.current
    }

    /// Measures `samples` (interleaved, `channels` wide, at `rate`) and
    /// applies the gain to them.
    pub fn process(&mut self, samples: &mut [f32], channels: usize, rate: u32) {
        let channels = channels.max(1);
        let frames = (samples.len() / channels) as u64;
        if frames == 0 {
            return;
        }
        let rate_f = f64::from(rate.max(1));
        if (self.seen as f64) < Self::FREEZE_SECS * rate_f {
            self.seen += frames;
            let block: f64 = samples.iter().map(|&s| f64::from(s) * f64::from(s)).sum::<f64>() / samples.len() as f64;
            if 10.0 * block.max(1e-12).log10() > Self::GATE_DB {
                self.sum_sq += block * frames as f64;
                self.counted += frames;
            }
            if self.counted as f64 >= Self::START_SECS * rate_f {
                let rms_db = 10.0 * (self.sum_sq / self.counted as f64).max(1e-12).log10();
                let db = (Self::TARGET_DB - rms_db).clamp(Self::MIN_DB, Self::MAX_DB);
                self.target = 10f64.powf(db / 20.0) as f32;
            }
        }
        let k = 1.0 - (-1.0 / (Self::GLIDE_SECS * rate as f32)).exp();
        for frame in samples.chunks_mut(channels) {
            self.current += (self.target - self.current) * k;
            for s in frame {
                *s *= self.current;
            }
        }
    }
}

impl Default for AutoGain {
    fn default() -> Self {
        Self::new()
    }
}

/// Peak limiter at the end of the chain: boosts (normalization of quiet songs,
/// equalizer) never clip. Instant attack, smooth release; silent below the
/// ceiling.
#[derive(Debug, Clone)]
pub struct Limiter {
    gain: f32,
}

impl Limiter {
    const CEILING: f32 = 0.98;
    const RELEASE_SECS: f32 = 0.25;

    pub fn new() -> Self {
        Self { gain: 1.0 }
    }

    pub fn reset(&mut self) {
        self.gain = 1.0;
    }

    pub fn process(&mut self, samples: &mut [f32], channels: usize, rate: u32) {
        let release = 1.0 - (-1.0 / (Self::RELEASE_SECS * rate.max(1) as f32)).exp();
        for frame in samples.chunks_mut(channels.max(1)) {
            let peak = frame.iter().fold(0.0f32, |m, s| m.max(s.abs()));
            let wanted = if peak * self.gain > Self::CEILING { Self::CEILING / peak } else { 1.0 };
            self.gain = if wanted < self.gain { wanted } else { self.gain + (wanted.min(1.0) - self.gain) * release };
            if self.gain < 1.0 {
                for s in frame.iter_mut() {
                    *s = (*s * self.gain).clamp(-1.0, 1.0);
                }
            }
        }
    }
}

impl Default for Limiter {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_effects_change_the_sound_and_stay_bounded() {
        let mut eq = Equalizer::new();
        eq.configure(&gengfi_model::Equalizer::from_preset("flat"), 48_000, 2);
        eq.set_sound(SoundEffect::SlowedReverb, 48_000, 2);
        let mut click = vec![0.0f32; 48_000 * 2];
        click[0] = 1.0;
        click[1] = 1.0;
        eq.process(&mut click);
        let late: f32 = click[20_000..].iter().map(|s| s.abs()).sum();
        assert!(late > 0.01, "the reverb rings on");
        assert!(click.iter().all(|s| s.is_finite() && s.abs() < 1.5));

        let mut eq = Equalizer::new();
        eq.configure(&gengfi_model::Equalizer::from_preset("flat"), 48_000, 1);
        eq.set_sound(SoundEffect::BassBoost, 48_000, 1);
        let tone = |hz: f32| {
            (0..48_000).map(|i| (i as f32 * hz * std::f32::consts::TAU / 48_000.0).sin() * 0.3).collect::<Vec<_>>()
        };
        let (mut low, mut high) = (tone(60.0), tone(4_000.0));
        eq.process(&mut low);
        eq.reset();
        eq.process(&mut high);
        let peak = |v: &[f32]| v[24_000..].iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!(peak(&low) > peak(&high) * 1.8, "bass louder than treble");
        assert!(peak(&low) < 1.0, "no clipping");
    }

    /// Peak of a `hz` tone (at 0.3) through `effect`, once settled.
    fn tone_through(effect: SoundEffect, hz: f32) -> f32 {
        let mut fx = SoundFx::new(effect, 48_000, 2);
        let wave = |i: usize| (i as f32 * hz * std::f32::consts::TAU / 48_000.0).sin() * 0.3;
        let mut sound: Vec<f32> = (0..96_000).map(|i| wave(i / 2)).collect();
        // In uneven pieces, as the decoder gives them.
        sound.chunks_mut(1_234).for_each(|piece| fx.process(piece));
        assert!(sound.iter().all(|s| s.is_finite() && s.abs() < 1.2), "{effect:?} at {hz} Hz");
        // The middle of the peaks: Lo-fi's clicks don't count.
        let mut peaks: Vec<f32> =
            sound[48_000..].chunks(2_400).map(|c| c.iter().fold(0.0, |m: f32, s| m.max(s.abs()))).collect();
        peaks.sort_by(f32::total_cmp);
        peaks[peaks.len() / 2]
    }

    #[test]
    fn underwater_muffles_everything_but_the_bass() {
        let tone = |hz| tone_through(SoundEffect::Underwater, hz);
        assert!(tone(120.0) > 0.2 && tone(4_000.0) < 0.02, "{} {}", tone(120.0), tone(4_000.0));
    }

    #[test]
    fn a_telephone_only_carries_the_voice() {
        let tone = |hz| tone_through(SoundEffect::Telephone, hz);
        assert!(tone(1_000.0) > 0.25, "{}", tone(1_000.0));
        assert!(tone(80.0) < 0.05 && tone(10_000.0) < 0.05, "{} {}", tone(80.0), tone(10_000.0));
        // One speaker: both ears hear the same.
        let mut fx = SoundFx::new(SoundEffect::Telephone, 48_000, 2);
        let mut left_only: Vec<f32> = (0..9_600).map(|i| if i % 4 == 0 { 0.5 } else { 0.0 }).collect();
        fx.process(&mut left_only);
        assert!(left_only.as_chunks::<2>().0.iter().all(|f| f[0] == f[1]));
    }

    #[test]
    fn lofi_softens_the_highs_and_crackles() {
        let tone = |hz| tone_through(SoundEffect::LoFi, hz);
        assert!(tone(500.0) > 0.2 && tone(12_000.0) < tone(500.0) / 4.0, "{} {}", tone(500.0), tone(12_000.0));
        let mut fx = SoundFx::new(SoundEffect::LoFi, 48_000, 2);
        let mut silence = vec![0.0f32; 48_000 * 4];
        fx.process(&mut silence);
        let loudest = silence.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!((0.01..0.08).contains(&loudest), "heard, never loud: {loudest}");
    }

    #[test]
    fn every_effect_takes_any_format() {
        for effect in SoundEffect::ALL {
            for (rate, channels) in [(8_000, 1), (44_100, 2), (96_000, 6)] {
                let mut fx = SoundFx::new(effect, rate, channels);
                let mut sound = vec![0.5f32; channels * 4_000];
                fx.process(&mut sound);
                fx.reset();
                fx.process(&mut sound);
                assert!(sound.iter().all(|s| s.is_finite() && s.abs() < 3.0), "{effect:?} {rate} {channels}");
            }
        }
    }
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
    fn eight_d_moves_the_sound_from_one_ear_to_the_other() {
        let mut fx = SoundFx::new(SoundEffect::EightD, 1_000, 2);
        // A steady centered tone, over one full turn.
        let mut samples = vec![0.5f32; 2 * 9_000];
        fx.process(&mut samples);
        let level = |from: usize, ch: usize| -> f32 {
            samples[from * 2..(from + 300) * 2].as_chunks::<2>().0.iter().map(|f| f[ch].abs()).sum::<f32>() / 300.0
        };
        // A quarter turn: on the right; three quarters: on the left.
        assert!(level(2_100, 1) > level(2_100, 0) * 3.0, "right ear first");
        assert!(level(6_600, 0) > level(6_600, 1) * 3.0, "then the left");
        assert!(samples.iter().all(|s| s.is_finite() && s.abs() < 1.5));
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

    #[test]
    fn auto_gain_brings_quiet_and_loud_songs_together() {
        let tone = |amp: f32, secs: usize| -> Vec<f32> {
            (0..48_000 * secs)
                .flat_map(|i| {
                    let v = amp * (i as f32 * 2.0 * std::f32::consts::PI * 440.0 / 48_000.0).sin();
                    [v, v]
                })
                .collect()
        };
        let level = |s: &[f32]| 10.0 * (s.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>() / s.len() as f64).log10();
        let mut out = Vec::new();
        for amp in [0.15f32, 0.9] {
            let mut g = AutoGain::new();
            let mut all = tone(amp, 12);
            for block in all.chunks_mut(2048) {
                g.process(block, 2, 48_000);
            }
            out.push(level(&all[all.len() - 96_000..]));
        }
        assert!((out[0] - out[1]).abs() < 1.5, "quiet {} vs loud {}", out[0], out[1]);
        // Silence is not boosted.
        let mut g = AutoGain::new();
        let mut silence = vec![0.0f32; 48_000 * 4];
        g.process(&mut silence, 2, 48_000);
        assert_eq!(g.gain(), 1.0);
    }

    #[test]
    fn limiter_keeps_peaks_under_the_ceiling_and_leaves_quiet_audio_alone() {
        let mut l = Limiter::new();
        let mut quiet = vec![0.5f32, -0.5, 0.3, -0.3];
        l.process(&mut quiet, 2, 48_000);
        assert_eq!(quiet, vec![0.5, -0.5, 0.3, -0.3]);
        let mut loud: Vec<f32> = (0..9600).map(|i| if i % 2 == 0 { 1.8 } else { -1.6 }).collect();
        l.process(&mut loud, 2, 48_000);
        assert!(loud.iter().all(|s| s.abs() <= 0.981), "max {:?}", loud.iter().fold(0.0f32, |m, s| m.max(s.abs())));
    }
}
