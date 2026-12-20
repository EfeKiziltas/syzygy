use std::f64::consts::TAU;

use syzygy_engine::{Instrument, Step};

/// How many built-in sounds every instrument has.
pub const VARIANTS: usize = 3;

/// The loudest sample of every synthesised sound. Below 1.0 to leave room for
/// strokes that land together; where they still add up past full scale, the
/// master volume can bring the level back down, and the limiter at the end of
/// the chain catches whatever remains.
const PEAK: f32 = 0.45;

/// The name of one of an instrument's built-in sounds, such as "Deep" for a kick.
///
/// `variant` counts from 0 and is clamped into range, like in [`synthesise`].
/// Variant 0 is the original sound of the instrument.
#[must_use]
pub const fn variant_name(instrument: Instrument, variant: usize) -> &'static str {
    // Destructuring into exactly `VARIANTS` names makes the compiler complain
    // if the constant ever changes without the names being updated.
    let [first, second, third]: [&str; VARIANTS] = match instrument {
        Instrument::Kick => ["Deep", "Punchy", "Tight"],
        Instrument::Snare => ["Crack", "Fat", "Rim"],
        Instrument::HiHat => ["Closed", "Half-open", "Open"],
        Instrument::Ride => ["Bright", "Dark", "Wash"],
        Instrument::RideBell => ["Clear", "Low", "Ping"],
    };
    match variant {
        0 => first,
        1 => second,
        _ => third,
    }
}

/// Generates one of an instrument's built-in sounds as mono samples.
///
/// This is how the repository ships no sample files. The result is fully
/// deterministic: the noise comes from a tiny built-in generator, not from a
/// random source. `variant` is clamped into `0..VARIANTS`, and every sound is
/// scaled to the same peak level so switching between them never jumps in volume.
#[must_use]
pub fn synthesise(instrument: Instrument, variant: usize, sample_rate: u32) -> Vec<f32> {
    match instrument {
        Instrument::Kick => kick(pick(KICKS, variant), sample_rate),
        Instrument::Snare => snare(pick(SNARES, variant), sample_rate),
        Instrument::HiHat => hi_hat(pick(HI_HATS, variant), sample_rate),
        Instrument::Ride => ride(pick(RIDES, variant), sample_rate),
        Instrument::RideBell => ride_bell(pick(BELLS, variant), sample_rate),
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

/// Chooses entry `variant` of a table, using the last entry for anything too big.
fn pick<T>(options: [T; VARIANTS], variant: usize) -> T {
    let [first, second, third] = options;
    match variant {
        0 => first,
        1 => second,
        _ => third,
    }
}

// Each instrument is one function that is shaped by a small table of numbers,
// one row per variant. Row 0 holds the numbers of the original sound.

/// A bass drum: a sine whose pitch falls quickly from `base + sweep` to `base`.
#[derive(Clone, Copy)]
struct Kick {
    seconds: f64,
    base_hz: f64,
    sweep_hz: f64,
    sweep_seconds: f64,
}

const KICKS: [Kick; VARIANTS] = [
    // Deep: low and long.
    Kick {
        seconds: 0.35,
        base_hz: 45.0,
        sweep_hz: 75.0,
        sweep_seconds: 0.03,
    },
    // Punchy: higher start, a fast steep drop and a medium tail.
    Kick {
        seconds: 0.22,
        base_hz: 55.0,
        sweep_hz: 140.0,
        sweep_seconds: 0.02,
    },
    // Tight: short and a little higher, more of a thud.
    Kick {
        seconds: 0.12,
        base_hz: 70.0,
        sweep_hz: 90.0,
        sweep_seconds: 0.012,
    },
];

fn kick(kick: Kick, sample_rate: u32) -> Vec<f32> {
    render_sound(sample_rate, kick.seconds, &mut {
        let mut phase = 0.0;
        move |t, dt| {
            let frequency = kick.base_hz + kick.sweep_hz * (-t / kick.sweep_seconds).exp();
            phase += TAU * frequency * dt;
            phase.sin() * envelope(t, kick.seconds)
        }
    })
}

/// A snare: noise mixed with a sine "body".
#[derive(Clone, Copy)]
struct Snare {
    seconds: f64,
    noise_mix: f64,
    tone_hz: f64,
    tone_mix: f64,
}

const SNARES: [Snare; VARIANTS] = [
    // Crack: mostly noise, short.
    Snare {
        seconds: 0.18,
        noise_mix: 0.7,
        tone_hz: 180.0,
        tone_mix: 0.5,
    },
    // Fat: a lower, stronger body and a longer tail.
    Snare {
        seconds: 0.30,
        noise_mix: 0.5,
        tone_hz: 150.0,
        tone_mix: 0.9,
    },
    // Rim: a very short, high and mostly tonal click.
    Snare {
        seconds: 0.07,
        noise_mix: 0.3,
        tone_hz: 420.0,
        tone_mix: 1.0,
    },
];

fn snare(snare: Snare, sample_rate: u32) -> Vec<f32> {
    render_sound(sample_rate, snare.seconds, &mut {
        let mut noise = Noise(0x9E37_79B9);
        move |t, _| {
            let body = (TAU * snare.tone_hz * t).sin();
            (noise.next() * snare.noise_mix + body * snare.tone_mix) * envelope(t, snare.seconds)
        }
    })
}

/// A hi-hat: high-passed noise; only how long it rings differs.
#[derive(Clone, Copy)]
struct HiHat {
    seconds: f64,
}

const HI_HATS: [HiHat; VARIANTS] = [
    // Closed.
    HiHat { seconds: 0.05 },
    // Half-open: the foot has let go a little.
    HiHat { seconds: 0.16 },
    // Open: rings for a good while.
    HiHat { seconds: 0.4 },
];

fn hi_hat(hat: HiHat, sample_rate: u32) -> Vec<f32> {
    render_sound(sample_rate, hat.seconds, &mut {
        let mut noise = Noise(0x85EB_CA6B);
        let mut previous = 0.0;
        move |t, _| {
            // Subtracting the previous sample keeps only the high frequencies.
            let current = noise.next();
            let high_passed = current - previous;
            previous = current;
            high_passed * envelope(t, hat.seconds)
        }
    })
}

/// A ride cymbal: inharmonic partials plus some noise.
#[derive(Clone, Copy)]
struct Ride {
    seconds: f64,
    /// Multiplies every partial's frequency.
    pitch: f64,
    noise_mix: f64,
}

const RIDES: [Ride; VARIANTS] = [
    // Bright.
    Ride {
        seconds: 0.8,
        pitch: 1.0,
        noise_mix: 0.1,
    },
    // Dark: the partials sit lower and there is less sizzle.
    Ride {
        seconds: 0.9,
        pitch: 0.62,
        noise_mix: 0.06,
    },
    // Wash: very long and noisy, like a crash-ish ride.
    Ride {
        seconds: 1.6,
        pitch: 1.0,
        noise_mix: 0.35,
    },
];

fn ride(ride: Ride, sample_rate: u32) -> Vec<f32> {
    render_sound(sample_rate, ride.seconds, &mut {
        let mut noise = Noise(0xC2B2_AE35);
        move |t, _| {
            let tone = partials(t, &RIDE_PARTIALS, ride.pitch);
            (tone + noise.next() * ride.noise_mix) * envelope(t, ride.seconds)
        }
    })
}

/// The bell of a ride cymbal: partials only, no noise.
#[derive(Clone, Copy)]
struct Bell {
    seconds: f64,
    /// Multiplies every partial's frequency.
    pitch: f64,
}

const BELLS: [Bell; VARIANTS] = [
    // Clear.
    Bell {
        seconds: 0.6,
        pitch: 1.0,
    },
    // Low: a bigger, darker bell that rings longer.
    Bell {
        seconds: 0.8,
        pitch: 0.7,
    },
    // Ping: small, high and short.
    Bell {
        seconds: 0.3,
        pitch: 1.6,
    },
];

fn ride_bell(bell: Bell, sample_rate: u32) -> Vec<f32> {
    render_sound(sample_rate, bell.seconds, &mut move |t, _| {
        partials(t, &BELL_PARTIALS, bell.pitch) * envelope(t, bell.seconds)
    })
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

/// The sum of sine partials at time `t`, every frequency multiplied by `pitch`.
fn partials(t: f64, partials: &[(f64, f64)], pitch: f64) -> f64 {
    partials
        .iter()
        .map(|(frequency, amplitude)| amplitude * (TAU * frequency * pitch * t).sin())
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
    voice: &mut dyn FnMut(f64, f64) -> f64,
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
    fn every_variant_is_sane() {
        for rate in [44_100, 48_000] {
            for instrument in Instrument::ALL {
                for variant in 0..VARIANTS {
                    let sound = synthesise(instrument, variant, rate);
                    let name = variant_name(instrument, variant);
                    assert!(!sound.is_empty(), "{instrument} {name} is empty");
                    assert!(sound.iter().all(|sample| sample.is_finite()));
                    let peak = sound.iter().fold(0.0_f32, |p, s| p.max(s.abs()));
                    assert!(peak > 0.4 && peak <= 0.5, "{instrument} {name} peak {peak}");
                }
            }
        }
    }

    #[test]
    fn synthesis_is_deterministic() {
        for instrument in Instrument::ALL {
            for variant in 0..VARIANTS {
                assert_eq!(
                    synthesise(instrument, variant, 48_000),
                    synthesise(instrument, variant, 48_000)
                );
            }
        }
    }

    #[test]
    fn the_variants_of_an_instrument_differ() {
        for instrument in Instrument::ALL {
            let sounds: Vec<Vec<f32>> = (0..VARIANTS)
                .map(|variant| synthesise(instrument, variant, 48_000))
                .collect();
            for (first, second) in [(0, 1), (0, 2), (1, 2)] {
                assert_ne!(sounds.get(first), sounds.get(second), "{instrument}");
            }
        }
    }

    #[test]
    fn an_open_hi_hat_rings_longer_than_a_closed_one() {
        let closed = synthesise(Instrument::HiHat, 0, 48_000).len();
        let open = synthesise(Instrument::HiHat, 2, 48_000).len();
        assert!(open > closed * 4, "{open} vs {closed}");
    }

    #[test]
    fn a_big_variant_is_clamped_to_the_last() {
        for instrument in Instrument::ALL {
            assert_eq!(
                synthesise(instrument, 99, 48_000),
                synthesise(instrument, VARIANTS - 1, 48_000)
            );
            assert_eq!(
                variant_name(instrument, 99),
                variant_name(instrument, VARIANTS - 1)
            );
        }
    }

    #[test]
    fn names_are_unique_per_instrument() {
        for instrument in Instrument::ALL {
            let names: Vec<&str> = (0..VARIANTS)
                .map(|variant| variant_name(instrument, variant))
                .collect();
            assert!(names.iter().all(|name| !name.is_empty()));
            assert_ne!(names.first(), names.get(1));
            assert_ne!(names.get(1), names.get(2));
            assert_ne!(names.first(), names.get(2));
        }
    }

    #[test]
    fn a_zero_sample_rate_still_gives_a_sound() {
        // The rate is treated as at least 1 Hz instead of dividing by zero.
        assert_eq!(synthesise(Instrument::Kick, 0, 0).len(), 1);
    }

    #[test]
    fn a_silent_voice_stays_silent_instead_of_being_scaled() {
        let sound = render_sound(48_000, 0.01, &mut |_, _| 0.0);
        assert_eq!(sound.len(), 480);
        assert!(
            sound
                .iter()
                .all(|sample| sample.to_bits() == 0.0_f32.to_bits())
        );
    }
}
