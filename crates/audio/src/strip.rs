//! A channel strip: a volume control and a three-band equalizer.
//!
//! Every track has one and the master output has one, so the same code, the
//! same settings and the same tests serve both. The equalizer runs first, then
//! the volume.
//!
//! A strip that does nothing must not touch the sound: with flat equalizer,
//! full volume and no volume change under way, [`ChannelStrip::process`]
//! returns without writing a single sample.

use crate::eq::{EqSettings, Equalizer};

/// A change of volume takes a 200th of a second (5 ms) to arrive.
///
/// Jumping to a new volume in one sample is a click. Sliding there over about
/// five milliseconds is too quick to hear as a fade and too slow to click.
const RAMPS_PER_SECOND: u32 = 200;

/// Whether two gains are the very same number. Compared by their bits, which
/// is what "settled" means here: the ramp assigns the target itself.
const fn same(a: f32, b: f32) -> bool {
    a.to_bits() == b.to_bits()
}

/// The volume and equalizer of one strip.
///
/// The gain is a linear factor within `0.0..=1.0` and NaN counts as 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StripSettings {
    /// Linear gain: 0 is silence, 1 leaves the level as it is.
    gain: f32,
    eq: EqSettings,
}

impl StripSettings {
    /// Changes nothing: full volume and a flat equalizer.
    pub const NEUTRAL: Self = Self {
        gain: 1.0,
        eq: EqSettings::FLAT,
    };

    /// Settings with a linear `gain` (clamped to `0.0..=1.0`; NaN becomes 1) and an equalizer.
    #[must_use]
    pub const fn new(gain: f32, eq: EqSettings) -> Self {
        Self {
            gain: if gain.is_nan() {
                1.0
            } else {
                gain.clamp(0.0, 1.0)
            },
            eq,
        }
    }

    /// The linear gain, from 0 to 1.
    #[must_use]
    pub const fn gain(self) -> f32 {
        self.gain
    }

    /// The equalizer.
    #[must_use]
    pub const fn eq(self) -> EqSettings {
        self.eq
    }

    /// Whether these settings leave the sound as it is.
    #[must_use]
    pub const fn is_neutral(self) -> bool {
        same(self.gain, 1.0) && self.eq.is_flat()
    }
}

impl Default for StripSettings {
    /// [`StripSettings::NEUTRAL`].
    fn default() -> Self {
        Self::NEUTRAL
    }
}

/// Applies [`StripSettings`] to mono audio.
///
/// Real-time safe: nothing here allocates, locks, prints or panics.
#[derive(Debug, Clone)]
pub struct ChannelStrip {
    equalizer: Equalizer,
    /// The gain being moved towards.
    target: f32,
    /// The gain now, which is the target once a ramp is over.
    current: f32,
    /// The most the gain moves in one sample while ramping.
    step: f32,
    /// Whether the strip is neutral and settled. Kept up to date whenever
    /// that can change, because the mixer asks for every strip in every block.
    bypassed: bool,
}

impl ChannelStrip {
    /// A neutral strip for audio at `sample_rate` Hz.
    #[must_use]
    pub fn new(sample_rate: u32) -> Self {
        // A full-scale change (silence to full volume) takes this many samples.
        let frames = u16::try_from((sample_rate / RAMPS_PER_SECOND).max(1)).unwrap_or(u16::MAX);
        Self {
            equalizer: Equalizer::new(sample_rate),
            target: 1.0,
            current: 1.0,
            step: 1.0 / f32::from(frames),
            bypassed: true,
        }
    }

    /// Changes the strip. The volume slides to its new value over a few
    /// milliseconds, so turning a knob does not click.
    pub fn set(&mut self, settings: StripSettings) {
        self.equalizer.set(settings.eq);
        self.target = settings.gain;
        self.refresh();
    }

    /// Changes the strip at once, with no slide: for a strip that has not sounded yet.
    pub fn snap(&mut self, settings: StripSettings) {
        self.set(settings);
        self.equalizer.snap(settings.eq);
        self.current = self.target;
        self.refresh();
    }

    /// Works out again whether the strip is neutral and settled.
    fn refresh(&mut self) {
        self.bypassed =
            same(self.current, 1.0) && same(self.target, 1.0) && self.equalizer.is_bypassed();
    }

    /// The settings being moved towards.
    #[must_use]
    pub const fn settings(&self) -> StripSettings {
        StripSettings::new(self.target, self.equalizer.settings())
    }

    /// Whether [`process`](Self::process) would leave every sample untouched.
    #[must_use]
    pub const fn is_bypassed(&self) -> bool {
        self.bypassed
    }

    /// Whether the target volume is 0, so the strip is silenced.
    #[must_use]
    pub fn is_silent(&self) -> bool {
        // Either sign of zero is silence, regardless of the ramp's bits.
        self.target <= 0.0
    }

    /// Has the slide actually reached silence?
    pub(crate) fn at_zero(&self) -> bool {
        self.current <= 0.0
    }

    /// Whether the strip has nothing left to do for silent input: the volume
    /// has arrived and the equalizer has no tail still ringing. Processing a
    /// block of silence through it would only write zeros.
    #[must_use]
    pub fn is_idle(&self) -> bool {
        same(self.current, self.target) && self.equalizer.is_at_rest()
    }

    /// Equalizes `samples` in place, then applies the volume.
    pub fn process(&mut self, samples: &mut [f32]) {
        self.equalizer.process(samples);
        if same(self.current, self.target) {
            if !same(self.target, 1.0) {
                for sample in samples.iter_mut() {
                    *sample *= self.target;
                }
            }
        } else {
            for sample in samples.iter_mut() {
                *sample *= self.next_gain();
            }
        }
        self.refresh();
    }

    /// Moves the gain one sample's worth towards the target.
    fn next_gain(&mut self) -> f32 {
        let distance = self.target - self.current;
        self.current = if distance.abs() <= self.step {
            self.target
        } else {
            self.current + self.step.copysign(distance)
        };
        self.current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;
    /// The ramp bound at 48 kHz: 5 ms is 240 samples for a full-scale change.
    const STEP: f32 = 1.0 / 240.0;

    fn ramp(length: usize) -> Vec<f32> {
        (0..length)
            .map(|index| f32::from(u16::try_from(index % 50).unwrap_or(0)) / 100.0 - 0.25)
            .collect()
    }

    #[test]
    fn settings_are_clamped_and_nan_is_full_volume() {
        assert_eq!(
            StripSettings::new(2.0, EqSettings::FLAT).gain().to_bits(),
            1.0_f32.to_bits()
        );
        assert_eq!(
            StripSettings::new(-1.0, EqSettings::FLAT).gain().to_bits(),
            0.0_f32.to_bits()
        );
        assert_eq!(
            StripSettings::new(f32::NAN, EqSettings::FLAT),
            StripSettings::NEUTRAL
        );
        let half = StripSettings::new(0.5, EqSettings::new(1.0, 0.0, 0.0));
        assert_eq!(half.gain().to_bits(), 0.5_f32.to_bits());
        assert_eq!(half.eq(), EqSettings::new(1.0, 0.0, 0.0));
    }

    #[test]
    fn neutral_means_full_volume_and_a_flat_equalizer() {
        assert!(StripSettings::NEUTRAL.is_neutral());
        assert_eq!(StripSettings::default(), StripSettings::NEUTRAL);
        assert!(!StripSettings::new(0.99, EqSettings::FLAT).is_neutral());
        assert!(!StripSettings::new(1.0, EqSettings::new(0.0, 1.0, 0.0)).is_neutral());
    }

    #[test]
    fn a_neutral_strip_leaves_every_bit_alone() {
        let mut strip = ChannelStrip::new(RATE);
        assert!(strip.is_bypassed());
        let original = ramp(500);
        let mut samples = original.clone();
        // Values a multiplication or clamp would change: signed zero, NaN, beyond full scale.
        samples.extend([-0.0, f32::NAN, 3.0, -3.0]);
        let expected: Vec<u32> = samples.iter().map(|s| s.to_bits()).collect();
        strip.process(&mut samples);
        let actual: Vec<u32> = samples.iter().map(|s| s.to_bits()).collect();
        assert_eq!(actual, expected);
    }

    #[test]
    fn a_settled_gain_scales_every_sample() {
        let mut strip = ChannelStrip::new(RATE);
        strip.snap(StripSettings::new(0.25, EqSettings::FLAT));
        assert!(!strip.is_bypassed());
        let input = ramp(300);
        let mut output = input.clone();
        strip.process(&mut output);
        for (before, after) in input.iter().zip(&output) {
            assert_eq!(after.to_bits(), (before * 0.25).to_bits());
        }
        assert_eq!(strip.settings().gain().to_bits(), 0.25_f32.to_bits());
    }

    #[test]
    fn a_change_ramps_in_small_steps_and_arrives() {
        let mut strip = ChannelStrip::new(RATE);
        strip.set(StripSettings::new(0.0, EqSettings::FLAT));
        assert!(!strip.is_bypassed());
        let mut gains = vec![1.0_f32; 400];
        strip.process(&mut gains);
        // Each sample is the gain itself, so the steps between them are the ramp.
        let mut previous = 1.0_f32;
        for gain in &gains {
            assert!(previous - gain <= STEP + 1e-6, "{previous} to {gain}");
            assert!(*gain <= previous);
            previous = *gain;
        }
        assert!(gains.get(10).is_some_and(|gain| *gain > 0.9));
        assert!(gains.iter().take(100).all(|gain| *gain > 0.0));
        // About 240 samples, then silence for good.
        assert!(gains.iter().skip(250).all(|gain| *gain == 0.0));
        let mut later = ramp(100);
        strip.process(&mut later);
        assert!(later.iter().all(|sample| *sample == 0.0));
    }

    #[test]
    fn a_rising_change_also_ramps_and_stops_at_the_target() {
        let mut strip = ChannelStrip::new(RATE);
        strip.snap(StripSettings::new(0.2, EqSettings::FLAT));
        strip.set(StripSettings::new(0.7, EqSettings::FLAT));
        let mut gains = vec![1.0_f32; 400];
        strip.process(&mut gains);
        let mut previous = 0.2_f32;
        for gain in &gains {
            assert!(gain - previous <= STEP + 1e-6);
            previous = *gain;
        }
        assert!(
            gains
                .iter()
                .skip(130)
                .all(|gain| gain.to_bits() == 0.7_f32.to_bits())
        );
    }

    #[test]
    fn a_ramp_back_to_neutral_becomes_a_bypass_again() {
        let mut strip = ChannelStrip::new(RATE);
        strip.snap(StripSettings::new(0.5, EqSettings::FLAT));
        strip.set(StripSettings::NEUTRAL);
        assert!(!strip.is_bypassed());
        strip.process(&mut [0.0; 300]);
        assert!(strip.is_bypassed());
    }

    #[test]
    fn the_equalizer_runs_before_the_gain() {
        let eq = EqSettings::new(6.0, -3.0, 4.0);
        let input = ramp(600);
        let mut expected = input.clone();
        let mut equalizer = Equalizer::new(RATE);
        equalizer.snap(eq);
        equalizer.process(&mut expected);
        for sample in &mut expected {
            *sample *= 0.5;
        }

        let mut strip = ChannelStrip::new(RATE);
        strip.snap(StripSettings::new(0.5, eq));
        let mut actual = input;
        strip.process(&mut actual);
        assert_eq!(actual, expected);
        assert_eq!(strip.settings(), StripSettings::new(0.5, eq));
    }

    #[test]
    fn a_strip_is_silent_when_its_target_is_zero() {
        let mut strip = ChannelStrip::new(RATE);
        assert!(!strip.is_silent());
        strip.set(StripSettings::new(0.0, EqSettings::FLAT));
        assert!(strip.is_silent());
        strip.set(StripSettings::new(0.01, EqSettings::FLAT));
        assert!(!strip.is_silent());
    }

    #[test]
    fn a_strip_is_idle_when_the_volume_has_arrived_and_the_tone_has_died_down() {
        let mut strip = ChannelStrip::new(RATE);
        strip.snap(StripSettings::new(0.5, EqSettings::new(6.0, 0.0, 0.0)));
        assert!(strip.is_idle());
        // Sound in: the equalizer rings, so the strip has work to do.
        strip.process(&mut [1.0, 0.0, 0.0]);
        assert!(!strip.is_idle());
        // Silence out until the tail is gone, and the strip rests again.
        let mut tail = vec![0.0_f32; 20 * RATE as usize];
        strip.process(&mut tail);
        assert!(strip.is_idle());
        // Processing silence in that state changes nothing: it is all zeros.
        let mut more = [0.0_f32; 64];
        strip.process(&mut more);
        assert!(more.iter().all(|s| s.to_bits() == 0.0_f32.to_bits()));
        assert!(strip.is_idle());
        // A volume still sliding is not idle.
        strip.set(StripSettings::new(0.9, EqSettings::new(6.0, 0.0, 0.0)));
        assert!(!strip.is_idle());
    }

    #[test]
    fn odd_sample_rates_still_ramp() {
        for rate in [0, 1, 100, 192_000, u32::MAX] {
            let mut strip = ChannelStrip::new(rate);
            strip.set(StripSettings::new(0.0, EqSettings::FLAT));
            let mut samples = vec![1.0_f32; 3_000];
            strip.process(&mut samples);
            assert!(
                samples.iter().all(|sample| (0.0..=1.0).contains(sample)),
                "{rate}"
            );
        }
    }
}
