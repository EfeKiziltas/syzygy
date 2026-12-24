//! A three-band equalizer: bass, mid and treble, for every track and for the master.
//!
//! Each band is a "biquad", a tiny filter that needs only two past values to
//! work. The three run one after the other on the mono signal. The formulas
//! come from Robert Bristow-Johnson's "Audio EQ Cookbook", the usual reference
//! for this: <https://www.w3.org/TR/audio-eq-cookbook/>.
//!
//! The equalizer must never change the sound unless the user asks for it, so
//! flat settings are a true bypass: [`Equalizer::process`] returns without
//! touching a single sample.

use std::f64::consts::{FRAC_1_SQRT_2, TAU};

/// The most any band can boost or cut, in decibels.
pub const MAX_GAIN_DB: f32 = 12.0;

/// Where the bass shelf bends, in Hz. Everything below is boosted or cut.
const LOW_HZ: f64 = 200.0;
/// The centre of the mid band, in Hz.
const MID_HZ: f64 = 1_000.0;
/// How narrow the mid band is. 0.7 is a broad, musical bell.
const MID_Q: f64 = 0.7;
/// Where the treble shelf bends, in Hz. Everything above is boosted or cut.
const HIGH_HZ: f64 = 5_000.0;
/// A corner frequency is kept below this share of the sample rate, so an odd
/// sample rate cannot push a filter past Nyquist, where it becomes unstable.
const MAX_CORNER_SHARE: f64 = 0.45;
/// A filter memory smaller than this (in magnitude) is set to exactly 0.
///
/// It is checked after every [`FLUSH_EVERY`] samples rather than after each:
/// that keeps the check out of the filter's inner loop, and the memory cannot
/// fall far below the threshold in so short a time.
///
/// Left alone, a decaying filter keeps shrinking through the "subnormal"
/// numbers, which are very slow to compute on some processors, and it never
/// becomes 0. Far below anything audible, so flushing it changes no sound.
const FLUSH_BELOW: f32 = 1.0e-20;
/// How many samples are filtered between two flushes.
const FLUSH_EVERY: usize = 64;

/// How much each band boosts (positive) or cuts (negative), in decibels.
///
/// Every value is kept within `-MAX_GAIN_DB..=MAX_GAIN_DB`, and NaN counts as 0.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct EqSettings {
    /// Bass shelf gain, in decibels.
    low: f32,
    /// Mid bell gain, in decibels.
    mid: f32,
    /// Treble shelf gain, in decibels.
    high: f32,
}

impl EqSettings {
    /// No change to the sound.
    pub const FLAT: Self = Self {
        low: 0.0,
        mid: 0.0,
        high: 0.0,
    };

    /// Settings for the three bands. Each value is clamped to `±MAX_GAIN_DB`; NaN becomes 0.
    #[must_use]
    pub fn new(low_db: f32, mid_db: f32, high_db: f32) -> Self {
        Self {
            low: sanitise(low_db),
            mid: sanitise(mid_db),
            high: sanitise(high_db),
        }
    }

    /// The bass boost or cut, in decibels.
    #[must_use]
    pub const fn low_db(self) -> f32 {
        self.low
    }

    /// The mid boost or cut, in decibels.
    #[must_use]
    pub const fn mid_db(self) -> f32 {
        self.mid
    }

    /// The treble boost or cut, in decibels.
    #[must_use]
    pub const fn high_db(self) -> f32 {
        self.high
    }

    /// Whether every band is exactly 0 dB, which means the equalizer does nothing.
    #[must_use]
    pub const fn is_flat(self) -> bool {
        self.low == 0.0 && self.mid == 0.0 && self.high == 0.0
    }
}

/// Keeps a gain in range and turns NaN into 0.
fn sanitise(db: f32) -> f32 {
    if db.is_nan() {
        0.0
    } else {
        db.clamp(-MAX_GAIN_DB, MAX_GAIN_DB)
    }
}

/// Which curve a band has.
#[derive(Clone, Copy)]
enum Shape {
    LowShelf,
    Peak,
    HighShelf,
}

/// One filter stage in "transposed direct form II": two memory values, five coefficients.
#[derive(Debug, Clone, Copy)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Biquad {
    /// Passes the signal through unchanged.
    const IDENTITY: Self = Self {
        b0: 1.0,
        b1: 0.0,
        b2: 0.0,
        a1: 0.0,
        a2: 0.0,
        z1: 0.0,
        z2: 0.0,
    };

    /// Designs a band with the cookbook formulas. A gain of 0 dB is the identity.
    fn design(shape: Shape, sample_rate: f64, hz: f64, q: f64, db: f32) -> Self {
        if db == 0.0 {
            return Self::IDENTITY;
        }
        let hz = hz.min(sample_rate * MAX_CORNER_SHARE);
        // The cookbook's "A": the square root of the linear gain.
        let a = 10.0_f64.powf(f64::from(db) / 40.0);
        let w0 = TAU * hz / sample_rate;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * q);

        let (b0, b1, b2, a0, a1, a2) = match shape {
            Shape::Peak => (
                1.0 + alpha * a,
                -2.0 * cos,
                1.0 - alpha * a,
                1.0 + alpha / a,
                -2.0 * cos,
                1.0 - alpha / a,
            ),
            Shape::LowShelf => {
                let root = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) - (a - 1.0) * cos + root),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                    a * ((a + 1.0) - (a - 1.0) * cos - root),
                    (a + 1.0) + (a - 1.0) * cos + root,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                    (a + 1.0) + (a - 1.0) * cos - root,
                )
            }
            Shape::HighShelf => {
                let root = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) + (a - 1.0) * cos + root),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                    a * ((a + 1.0) + (a - 1.0) * cos - root),
                    (a + 1.0) - (a - 1.0) * cos + root,
                    2.0 * ((a - 1.0) - (a + 1.0) * cos),
                    (a + 1.0) - (a - 1.0) * cos - root,
                )
            }
        };
        // The cookbook divides everything by a0 so the filter needs no division later.
        Self {
            b0: to_f32(b0 / a0),
            b1: to_f32(b1 / a0),
            b2: to_f32(b2 / a0),
            a1: to_f32(a1 / a0),
            a2: to_f32(a2 / a0),
            z1: 0.0,
            z2: 0.0,
        }
    }

    /// Filters one sample.
    fn tick(&mut self, input: f32) -> f32 {
        let output = self.b0.mul_add(input, self.z1);
        self.z1 = self.b1.mul_add(input, self.z2) - self.a1 * output;
        self.z2 = self.b2 * input - self.a2 * output;
        // A NaN or infinity would otherwise ring in the memory forever.
        if output.is_finite() && self.z1.is_finite() && self.z2.is_finite() {
            output
        } else {
            self.z1 = 0.0;
            self.z2 = 0.0;
            0.0
        }
    }

    /// Sets a memory that has shrunk to next to nothing to exactly 0.
    fn flush(&mut self) {
        if self.z1.abs() < FLUSH_BELOW {
            self.z1 = 0.0;
        }
        if self.z2.abs() < FLUSH_BELOW {
            self.z2 = 0.0;
        }
    }
}

/// Narrows a filter coefficient to `f32`.
// Coefficients are computed in `f64` for accuracy and stored as `f32`; the
// small rounding is intended and far below what can be heard.
#[expect(clippy::cast_possible_truncation)]
const fn to_f32(value: f64) -> f32 {
    value as f32
}

/// A change of the bands is blended in over a 200th of a second (5 ms), as a
/// change of volume is. A filter's memory only fits the settings it was made
/// with: going on with it, or without it, would click.
const BLENDS_PER_SECOND: u32 = 200;

/// The three filters for one choice of settings, with what they remember.
#[derive(Debug, Clone)]
struct Bands {
    settings: EqSettings,
    filters: [Biquad; 3],
}

impl Bands {
    /// Filters that have heard nothing yet.
    fn new(settings: EqSettings, rate: f64) -> Self {
        let band = |shape, hz, q, db| Biquad::design(shape, rate, hz, q, db);
        Self {
            settings,
            filters: [
                band(Shape::LowShelf, LOW_HZ, FRAC_1_SQRT_2, settings.low),
                band(Shape::Peak, MID_HZ, MID_Q, settings.mid),
                band(Shape::HighShelf, HIGH_HZ, FRAC_1_SQRT_2, settings.high),
            ],
        }
    }

    /// Runs one sample through all three.
    fn tick(&mut self, sample: f32) -> f32 {
        self.filters
            .iter_mut()
            .fold(sample, |value, filter| filter.tick(value))
    }

    /// Whether every memory is exactly 0, so that silence in gives silence out.
    fn is_at_rest(&self) -> bool {
        self.filters
            .iter()
            .all(|filter| filter.z1 == 0.0 && filter.z2 == 0.0)
    }
}

/// A bass, mid and treble equalizer for mono audio.
///
/// Real-time safe: [`set`](Self::set) and [`process`](Self::process) never
/// allocate, lock, print or panic.
#[derive(Debug, Clone)]
pub struct Equalizer {
    sample_rate: f64,
    /// What is asked for.
    settings: EqSettings,
    /// What is heard.
    bands: Bands,
    /// What is being blended in, while `left` is not 0.
    coming: Bands,
    /// How many samples of the blend are left.
    left: u16,
    /// How many samples a blend takes.
    blend: u16,
}

impl Equalizer {
    /// A flat equalizer for audio at `sample_rate` Hz.
    #[must_use]
    pub fn new(sample_rate: u32) -> Self {
        // At least 1, so the maths never divides by zero.
        let rate = f64::from(sample_rate.max(1));
        let flat = Bands::new(EqSettings::FLAT, rate);
        Self {
            sample_rate: rate,
            settings: EqSettings::FLAT,
            bands: flat.clone(),
            coming: flat,
            left: 0,
            blend: u16::try_from((sample_rate / BLENDS_PER_SECOND).max(1)).unwrap_or(u16::MAX),
        }
    }

    /// Changes the bands. The new sound is blended in over a few milliseconds, so
    /// that turning a knob does not click. During a blend this waits for its end.
    pub const fn set(&mut self, settings: EqSettings) {
        self.settings = settings;
    }

    /// Changes the bands at once: for an equalizer that has not sounded yet.
    pub fn snap(&mut self, settings: EqSettings) {
        self.settings = settings;
        self.bands = Bands::new(settings, self.sample_rate);
        self.left = 0;
    }

    /// The settings asked for last.
    #[must_use]
    pub const fn settings(&self) -> EqSettings {
        self.settings
    }

    /// Whether the settings asked for are all that is heard.
    fn is_settled(&self) -> bool {
        self.left == 0 && self.bands.settings == self.settings
    }

    /// Whether [`process`](Self::process) would leave every sample untouched.
    #[must_use]
    pub fn is_bypassed(&self) -> bool {
        self.settings.is_flat() && self.is_settled()
    }

    /// Whether silence in gives silence out, and [`process`](Self::process)
    /// would only write zeros.
    #[must_use]
    pub fn is_at_rest(&self) -> bool {
        self.is_settled() && self.bands.is_at_rest()
    }

    /// Equalizes `samples` in place.
    ///
    /// With flat settings this returns at once and the samples are untouched.
    /// Otherwise a boost can take the result beyond full scale; that is left
    /// to the limiter at the end of the chain, so a later volume cut can
    /// bring it back. A non-finite result never leaves: it becomes silence.
    pub fn process(&mut self, samples: &mut [f32]) {
        if self.is_bypassed() {
            return;
        }
        for block in samples.chunks_mut(FLUSH_EVERY) {
            if self.is_settled() {
                for sample in block.iter_mut() {
                    *sample = self.bands.tick(*sample);
                }
            } else {
                for sample in block.iter_mut() {
                    *sample = self.blended(*sample);
                }
                self.coming.filters.iter_mut().for_each(Biquad::flush);
            }
            self.bands.filters.iter_mut().for_each(Biquad::flush);
        }
    }

    /// The next sample while the bands change.
    fn blended(&mut self, sample: f32) -> f32 {
        if self.left == 0 {
            if self.is_settled() {
                return self.bands.tick(sample);
            }
            self.coming = Bands::new(self.settings, self.sample_rate);
            self.left = self.blend;
        }
        let (before, after) = (self.bands.tick(sample), self.coming.tick(sample));
        let share = f32::from(self.left) / f32::from(self.blend);
        self.left -= 1;
        if self.left == 0 {
            self.bands.clone_from(&self.coming);
        }
        after + (before - after) * share
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::error::Error;

    type TestResult = Result<(), Box<dyn Error>>;

    const RATE: u32 = 48_000;

    /// A sine wave of `amplitude` at `hz`, `frames` samples long.
    fn sine(hz: f64, amplitude: f64, frames: u32, rate: u32) -> Vec<f32> {
        (0..frames)
            .map(|frame| {
                let phase = TAU * hz * f64::from(frame) / f64::from(rate);
                to_f32(amplitude * phase.sin())
            })
            .collect()
    }

    /// The root mean square (average loudness) of the samples.
    fn rms(samples: &[f32]) -> f64 {
        let sum: f64 = samples.iter().map(|s| f64::from(*s).powi(2)).sum();
        (sum / f64::from(u32::try_from(samples.len()).unwrap_or(u32::MAX))).sqrt()
    }

    /// How many decibels the equalizer adds to a sine wave at `hz`, measured after it settles.
    fn gain_db(settings: EqSettings, hz: f64) -> Result<f64, Box<dyn Error>> {
        let mut eq = Equalizer::new(RATE);
        eq.snap(settings);
        let input = sine(hz, 0.05, RATE, RATE);
        let mut output = input.clone();
        eq.process(&mut output);
        // The second half only: the start still has the filter settling.
        let half = usize::try_from(RATE / 2)?;
        let before = rms(input.get(half..).ok_or("short")?);
        let after = rms(output.get(half..).ok_or("short")?);
        Ok(20.0 * (after / before).log10())
    }

    fn assert_gain(settings: EqSettings, hz: f64, expected: f64, tolerance: f64) -> TestResult {
        let measured = gain_db(settings, hz)?;
        println!("{hz} Hz with {settings:?}: {measured:+.2} dB");
        assert!(
            (measured - expected).abs() <= tolerance,
            "{hz} Hz: {measured:+.2} dB, expected {expected:+.1} dB (±{tolerance})"
        );
        Ok(())
    }

    #[test]
    fn low_band_boosts_the_bass_only() -> TestResult {
        let boost = EqSettings::new(12.0, 0.0, 0.0);
        assert_gain(boost, 50.0, 12.0, 1.5)?;
        assert_gain(boost, 8_000.0, 0.0, 1.0)
    }

    #[test]
    fn mid_band_boosts_the_middle_only() -> TestResult {
        let boost = EqSettings::new(0.0, 12.0, 0.0);
        assert_gain(boost, 1_000.0, 12.0, 1.5)?;
        assert_gain(boost, 50.0, 0.0, 1.5)?;
        assert_gain(boost, 12_000.0, 0.0, 1.5)
    }

    #[test]
    fn high_band_boosts_the_treble_only() -> TestResult {
        let boost = EqSettings::new(0.0, 0.0, 12.0);
        assert_gain(boost, 12_000.0, 12.0, 1.5)?;
        assert_gain(boost, 100.0, 0.0, 1.0)
    }

    #[test]
    fn cuts_mirror_the_boosts() -> TestResult {
        let low = EqSettings::new(-12.0, 0.0, 0.0);
        assert_gain(low, 50.0, -12.0, 1.5)?;
        assert_gain(low, 8_000.0, 0.0, 1.0)?;
        let mid = EqSettings::new(0.0, -12.0, 0.0);
        assert_gain(mid, 1_000.0, -12.0, 1.5)?;
        assert_gain(mid, 50.0, 0.0, 1.5)?;
        assert_gain(mid, 12_000.0, 0.0, 1.5)?;
        let high = EqSettings::new(0.0, 0.0, -12.0);
        assert_gain(high, 12_000.0, -12.0, 1.5)?;
        assert_gain(high, 100.0, 0.0, 1.0)
    }

    #[test]
    fn settings_are_clamped_and_nan_is_zero() {
        let settings = EqSettings::new(99.0, -99.0, f32::NAN);
        assert_eq!(settings.low_db().to_bits(), MAX_GAIN_DB.to_bits());
        assert_eq!(settings.mid_db().to_bits(), (-MAX_GAIN_DB).to_bits());
        assert_eq!(settings.high_db().to_bits(), 0.0_f32.to_bits());
        let infinite = EqSettings::new(f32::INFINITY, f32::NEG_INFINITY, 3.0);
        assert_eq!(infinite, EqSettings::new(12.0, -12.0, 3.0));
    }

    #[test]
    fn flat_means_all_zero() {
        assert!(EqSettings::FLAT.is_flat());
        assert_eq!(EqSettings::default(), EqSettings::FLAT);
        assert!(EqSettings::new(f32::NAN, 0.0, 0.0).is_flat());
        assert!(!EqSettings::new(0.0, 0.5, 0.0).is_flat());
    }

    #[test]
    fn a_new_equalizer_is_flat_and_remembers_its_settings() {
        let mut eq = Equalizer::new(RATE);
        assert_eq!(eq.settings(), EqSettings::FLAT);
        let settings = EqSettings::new(1.0, 2.0, 3.0);
        eq.snap(settings);
        assert_eq!(eq.settings(), settings);
    }

    #[test]
    fn boosts_are_not_clipped_so_the_master_volume_can_bring_them_back() {
        let mut eq = Equalizer::new(RATE);
        eq.snap(EqSettings::new(12.0, 12.0, 12.0));
        let mut loud = sine(1_000.0, 1.0, RATE, RATE);
        eq.process(&mut loud);
        assert!(loud.iter().all(|s| s.is_finite()));
        // About 12 dB (a factor of four) above the input, far past full scale.
        let peak = loud.iter().map(|s| s.abs()).fold(0.0_f32, f32::max);
        assert!(peak > 2.0, "{peak}");
    }

    #[test]
    fn a_ringing_filter_dies_down_to_exact_silence() -> TestResult {
        for settings in [
            EqSettings::new(4.0, -3.0, 5.0),
            EqSettings::new(12.0, 12.0, 12.0),
            EqSettings::new(-12.0, -12.0, -12.0),
        ] {
            let mut eq = Equalizer::new(RATE);
            eq.snap(settings);
            let mut impulse = vec![0.0_f32; 10 * RATE as usize];
            *impulse.first_mut().ok_or("empty impulse")? = 1.0;
            eq.process(&mut impulse);
            assert!(impulse.iter().any(|s| s.abs() > 0.1));
            // Not one subnormal on the way, and exactly 0 from some point on.
            assert!(impulse.iter().all(|s| !s.is_subnormal()));
            let last = impulse.iter().rposition(|s| *s != 0.0);
            assert!(
                last.is_some_and(|last| last < 5 * RATE as usize),
                "{last:?}"
            );
            assert!(eq.is_at_rest());
        }
        Ok(())
    }

    #[test]
    fn a_filter_that_is_still_ringing_is_not_at_rest() {
        let mut eq = Equalizer::new(RATE);
        assert!(eq.is_at_rest());
        eq.snap(EqSettings::new(6.0, 0.0, 0.0));
        eq.process(&mut [1.0, 0.0, 0.0]);
        assert!(!eq.is_at_rest());
    }

    #[test]
    fn a_change_made_in_silence_is_over_before_the_next_sound() {
        let mut eq = Equalizer::new(RATE);
        eq.set(EqSettings::new(6.0, 0.0, 0.0));
        // Whoever skips an equalizer at rest must not skip this one yet.
        assert!(!eq.is_at_rest());
        eq.process(&mut [0.0; 480]);
        assert!(eq.is_at_rest());
    }

    #[test]
    fn a_setting_that_changes_all_the_time_does_not_click() {
        let largest_step = |samples: &[f32]| {
            let after = samples.iter().skip(1);
            let steps = samples.iter().zip(after).map(|(a, b)| (b - a).abs());
            steps.fold(0.0, f32::max)
        };
        let input = sine(50.0, 0.1, 9_600, RATE);
        let mut loudest = Equalizer::new(RATE);
        loudest.snap(EqSettings::new(12.0, 0.0, 0.0));
        let mut own = input.clone();
        loudest.process(&mut own);
        // As a slider that is moved does it: again long before the blend is over.
        let mut eq = Equalizer::new(RATE);
        let mut moved = input;
        for (buffer, bass) in moved.chunks_mut(128).zip([0.0, 12.0, 4.0].iter().cycle()) {
            eq.set(EqSettings::new(*bass, 0.0, 0.0));
            eq.process(buffer);
        }
        let (moved, own) = (largest_step(&moved), largest_step(&own));
        assert!(moved <= 2.0 * own, "{moved}, not {own}");
    }

    #[test]
    fn a_memory_that_is_not_finite_is_forgotten() {
        let mut filter = Biquad::design(Shape::LowShelf, f64::from(RATE), 100.0, 0.7, 6.0);
        filter.z2 = f32::INFINITY;
        assert_eq!(filter.tick(0.5).to_bits(), 0.0_f32.to_bits());
        assert!((filter.tick(0.5) - filter.b0 * 0.5).abs() < f32::EPSILON);
    }

    #[test]
    fn nan_input_does_not_poison_the_filter() {
        let mut eq = Equalizer::new(RATE);
        eq.snap(EqSettings::new(12.0, 12.0, 12.0));
        let mut bad = [f32::NAN, f32::INFINITY, 0.5, 0.5, 0.5, 0.5];
        eq.process(&mut bad);
        assert!(bad.iter().all(|s| s.is_finite()));
        let mut good = sine(1_000.0, 0.05, 1_000, RATE);
        eq.process(&mut good);
        assert!(good.iter().all(|s| s.is_finite()));
    }

    #[test]
    fn odd_sample_rates_stay_stable() {
        for rate in [0, 1, 8_000, 11_025, 192_000] {
            let mut eq = Equalizer::new(rate);
            eq.snap(EqSettings::new(12.0, -12.0, 12.0));
            let mut samples = sine(1_000.0, 1.0, 4_000, rate.max(1));
            eq.process(&mut samples);
            assert!(samples.iter().all(|s| s.is_finite()), "{rate}");
        }
    }

    fn gain() -> impl Strategy<Value = f32> {
        -MAX_GAIN_DB..=MAX_GAIN_DB
    }

    fn rate() -> impl Strategy<Value = u32> {
        prop_oneof![Just(44_100), Just(48_000)]
    }

    fn signal() -> impl Strategy<Value = Vec<f32>> {
        prop::collection::vec(-1.0_f32..=1.0, 0..600)
    }

    proptest! {
        #[test]
        fn flat_is_bit_identical(input in prop::collection::vec(any::<f32>(), 0..600)) {
            let mut eq = Equalizer::new(RATE);
            let mut output = input.clone();
            eq.process(&mut output);
            let before: Vec<u32> = input.iter().map(|s| s.to_bits()).collect();
            let after: Vec<u32> = output.iter().map(|s| s.to_bits()).collect();
            prop_assert_eq!(before, after);
        }

        #[test]
        fn output_is_finite(
            low in gain(), mid in gain(), high in gain(), rate in rate(), input in signal(),
        ) {
            let mut eq = Equalizer::new(rate);
            eq.snap(EqSettings::new(low, mid, high));
            let mut output = input;
            eq.process(&mut output);
            prop_assert!(output.iter().all(|s| s.is_finite()));
        }

        #[test]
        fn going_flat_clears_the_memory(
            low in gain(), mid in gain(), high in gain(),
            warm_up in signal(), input in signal(),
        ) {
            let settings = EqSettings::new(low, mid, high);
            let mut used = Equalizer::new(RATE);
            used.snap(settings);
            used.process(&mut warm_up.clone());
            used.snap(EqSettings::FLAT);
            used.snap(settings);
            let mut from_used = input.clone();
            used.process(&mut from_used);

            let mut fresh = Equalizer::new(RATE);
            fresh.snap(settings);
            let mut from_fresh = input;
            fresh.process(&mut from_fresh);

            let used_bits: Vec<u32> = from_used.iter().map(|s| s.to_bits()).collect();
            let fresh_bits: Vec<u32> = from_fresh.iter().map(|s| s.to_bits()).collect();
            prop_assert_eq!(used_bits, fresh_bits);
        }

        #[test]
        fn changing_settings_mid_stream_stays_finite(
            first in (gain(), gain(), gain()),
            second in (gain(), gain(), gain()),
            before in signal(), after in signal(),
        ) {
            let mut eq = Equalizer::new(RATE);
            eq.snap(EqSettings::new(first.0, first.1, first.2));
            let mut a = before;
            eq.process(&mut a);
            eq.snap(EqSettings::new(second.0, second.1, second.2));
            let mut b = after;
            eq.process(&mut b);
            prop_assert!(a.iter().chain(b.iter()).all(|s| s.is_finite()));
        }
    }
}
