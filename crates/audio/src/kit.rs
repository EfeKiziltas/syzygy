use std::f64::consts::TAU;

use drumapp_engine::{Instrument, Step};

/// How many instruments a kit holds a sound for.
const SOUND_COUNT: usize = Instrument::ALL.len();

/// The loudest sample of every synthesised sound. Well below 1.0 so that two
/// accents landing together do not clip.
const PEAK: f32 = 0.45;

/// One mono sound per instrument.
#[derive(Debug, Clone, PartialEq)]
pub struct Kit {
    /// Indexed in [`Instrument::ALL`] order.
    sounds: [Vec<f32>; SOUND_COUNT],
}

impl Kit {
    /// Builds a kit from ready-made sounds, given in [`Instrument::ALL`] order.
    ///
    /// Tests use this to supply single-sample impulses; a recorded kit could
    /// use it later too.
    #[must_use]
    pub const fn from_sounds(sounds: [Vec<f32>; SOUND_COUNT]) -> Self {
        Self { sounds }
    }

    /// A placeholder kit generated in code, so the repository ships no sample files.
    ///
    /// The result is fully deterministic: the noise comes from a tiny
    /// built-in generator, not from a random source.
    #[must_use]
    pub fn synthesised(sample_rate: u32) -> Self {
        let kick = render_sound(sample_rate, 0.35, {
            let mut phase = 0.0;
            move |t, dt| {
                // The pitch drops quickly from ~120 Hz to ~45 Hz.
                let frequency = 45.0 + 75.0 * (-t / 0.03).exp();
                phase += TAU * frequency * dt;
                phase.sin() * envelope(t, 0.35)
            }
        });
        let snare = render_sound(sample_rate, 0.18, {
            let mut noise = Noise(0x9E37_79B9);
            move |t, _| {
                let body = (TAU * 180.0 * t).sin();
                (noise.next() * 0.7 + body * 0.5) * envelope(t, 0.18)
            }
        });
        let hi_hat = render_sound(sample_rate, 0.05, {
            let mut noise = Noise(0x85EB_CA6B);
            let mut previous = 0.0;
            move |t, _| {
                // Subtracting the previous sample keeps only the high frequencies.
                let current = noise.next();
                let high_passed = current - previous;
                previous = current;
                high_passed * envelope(t, 0.05)
            }
        });
        let ride = render_sound(sample_rate, 0.8, {
            let mut noise = Noise(0xC2B2_AE35);
            move |t, _| (partials(t, &RIDE_PARTIALS) + noise.next() * 0.1) * envelope(t, 0.8)
        });
        let ride_bell = render_sound(sample_rate, 0.6, move |t, _| {
            partials(t, &BELL_PARTIALS) * envelope(t, 0.6)
        });
        Self::from_sounds([kick, snare, hi_hat, ride, ride_bell])
    }

    /// The sound this kit plays for `instrument`.
    #[must_use]
    pub fn sound(&self, instrument: Instrument) -> &[f32] {
        self.sounds
            .get(index_of(instrument))
            .map_or(&[], Vec::as_slice)
    }
}

/// How loud a stroke of the given strength is, from 0.0 (silent) to 1.0.
#[must_use]
pub const fn gain(step: Step) -> f32 {
    match step {
        Step::Rest => 0.0,
        Step::Ghost => 0.2,
        Step::Stroke => 0.55,
        Step::Accent => 1.0,
    }
}

/// Position of an instrument in [`Instrument::ALL`].
const fn index_of(instrument: Instrument) -> usize {
    match instrument {
        Instrument::Kick => 0,
        Instrument::Snare => 1,
        Instrument::HiHat => 2,
        Instrument::Ride => 3,
        Instrument::RideBell => 4,
    }
}

/// Inharmonic partials as (frequency in Hz, amplitude); inharmonic means metallic.
const RIDE_PARTIALS: [(f64, f64); 5] = [
    (3_120.0, 1.0),
    (4_370.0, 0.8),
    (5_290.0, 0.7),
    (6_730.0, 0.5),
    (8_910.0, 0.4),
];
const BELL_PARTIALS: [(f64, f64); 5] = [
    (620.0, 1.0),
    (1_180.0, 0.6),
    (1_850.0, 0.7),
    (2_410.0, 0.4),
    (3_500.0, 0.3),
];

/// A tiny xorshift noise source: deterministic and allocation-free.
struct Noise(u32);

impl Noise {
    /// The next value, in `[-1.0, 1.0)`.
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        f64::from(self.0) / 2_147_483_648.0 - 1.0
    }
}

/// An exponential fade that has dropped by about 60 dB after `decay` seconds.
fn envelope(t: f64, decay: f64) -> f64 {
    (-6.9 * t / decay).exp()
}

/// The sum of sine partials at time `t`.
fn partials(t: f64, partials: &[(f64, f64)]) -> f64 {
    partials
        .iter()
        .map(|(frequency, amplitude)| amplitude * (TAU * frequency * t).sin())
        .sum()
}

/// Samples `voice(t, dt)` for `seconds` and scales the result to [`PEAK`].
///
/// `t` is the time of the sample in seconds and `dt` the time between samples.
// The only place that mixes integer sample counts with float time: the values
// are small and positive, so the casts cannot lose anything that matters.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn render_sound(
    sample_rate: u32,
    seconds: f64,
    mut voice: impl FnMut(f64, f64) -> f64,
) -> Vec<f32> {
    let dt = 1.0 / f64::from(sample_rate.max(1));
    let length = (seconds / dt).ceil() as usize;
    let mut sound: Vec<f32> = (0..length)
        .map(|i| voice(i as f64 * dt, dt) as f32)
        .collect();
    let loudest = sound
        .iter()
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
    if loudest > 0.0 {
        let scale = PEAK / loudest;
        for sample in &mut sound {
            *sample *= scale;
        }
    }
    sound
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gains_by_strength() {
        assert_eq!(gain(Step::Rest).to_bits(), 0.0_f32.to_bits());
        assert!(gain(Step::Ghost) < gain(Step::Stroke));
        assert!(gain(Step::Stroke) < gain(Step::Accent));
    }

    #[test]
    fn from_sounds_maps_instruments_in_order() {
        let kit = Kit::from_sounds([vec![1.0], vec![2.0], vec![3.0], vec![4.0], vec![5.0]]);
        let heard: Vec<f32> = Instrument::ALL
            .iter()
            .map(|&instrument| kit.sound(instrument).first().copied().unwrap_or(0.0))
            .collect();
        assert_eq!(heard, [1.0, 2.0, 3.0, 4.0, 5.0]);
    }

    #[test]
    fn synthesised_sounds_are_sane() {
        for rate in [44_100, 48_000] {
            let kit = Kit::synthesised(rate);
            for instrument in Instrument::ALL {
                let sound = kit.sound(instrument);
                assert!(!sound.is_empty(), "{instrument} is empty");
                assert!(sound.iter().all(|sample| sample.is_finite()));
                let peak = sound.iter().fold(0.0_f32, |p, s| p.max(s.abs()));
                assert!(peak > 0.4 && peak <= 0.5, "{instrument} peak {peak}");
            }
        }
    }

    #[test]
    fn synthesised_is_deterministic() {
        assert_eq!(Kit::synthesised(48_000), Kit::synthesised(48_000));
    }
}
