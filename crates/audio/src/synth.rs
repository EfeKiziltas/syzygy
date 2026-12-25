//! The built-in sounds. This is the one place to ask which there are, what they
//! are called and for the sound itself; what each is made of is in `bank`.

mod bank;
mod design;
mod strike;

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};

use syzygy_engine::{Instrument, Step};

use crate::sound::{Sound, SoundSet};
use bank::{Builtin, MadeOf};

pub use design::{Bell, Cymbal, Design, DesignError, Drum, Knob, Start, Unit};

/// The loudest sample of the loudest built-in sounds. Below 1.0 to leave room for
/// strokes that land together; where they still add up past full scale, the
/// master volume can bring the level back down, and the limiter at the end of
/// the chain catches whatever remains.
const PEAK: f32 = 0.45;

/// Which sound it is (an instrument and its variant), and the sample rate.
type Key = (Instrument, usize, u32);

/// Every sound made so far. They are few and always come out the same, so
/// they are kept until the program ends.
static MADE: LazyLock<Mutex<HashMap<Key, SoundSet>>> = LazyLock::new(Mutex::default);

/// The names of an instrument's built-in sounds, such as "Deep" for a kick.
///
/// There is at least one. A sound's place in this list, counted from 0, is
/// the `variant` that the other functions ask for.
pub fn builtin_names(instrument: Instrument) -> impl ExactSizeIterator<Item = &'static str> {
    bank::sounds(instrument).iter().map(|sound| sound.name)
}

/// The highest `variant` an instrument has. A higher one is taken to be this one.
#[must_use]
pub const fn last_builtin(instrument: Instrument) -> usize {
    bank::sounds(instrument).len().saturating_sub(1)
}

/// The name of one of an instrument's built-in sounds.
#[must_use]
pub fn builtin_name(instrument: Instrument, variant: usize) -> &'static str {
    find(instrument, variant).map_or("", |sound| sound.name)
}

/// One of an instrument's built-in sounds: a ghost stroke, a stroke and an
/// accent, as mono samples.
///
/// They are synthesised, which is how the repository ships no sample files.
/// Each is modelled on how the real instrument makes its sound: a blow sets
/// the tones of a drum head or a cymbal ringing, and a stick, a beater or snare
/// wires add noise. A harder blow is brighter. The three strengths have the
/// same peak level, so how loud a stroke is depends only on its [`gain`].
///
/// A sound is made the first time it is asked for, and always comes out the
/// same. After that everyone is given the very same buffers. The first time
/// takes some milliseconds and a lock is held, so this is not for the audio
/// thread.
#[must_use]
pub fn builtin_sound(instrument: Instrument, variant: usize, sample_rate: u32) -> SoundSet {
    let variant = variant.min(last_builtin(instrument));
    // If a thread panicked here, the sounds that were already made are still good.
    let mut made = MADE.lock().unwrap_or_else(PoisonError::into_inner);
    made.entry((instrument, variant, sample_rate))
        .or_insert_with(|| make(find(instrument, variant), sample_rate))
        .clone()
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

/// What to start from when making an instrument that sounds like this built-in
/// sound: its own design, or, if it was not made from one, the design that comes
/// nearest.
#[must_use]
pub fn design_like(instrument: Instrument, variant: usize) -> Design {
    find(instrument, variant).map_or(Design::Drum(Drum::KICK), |sound| sound.start)
}

/// A built-in sound, or the last one for a `variant` that is too big. There
/// is always one, since no list is empty (a test sees to it).
fn find(instrument: Instrument, variant: usize) -> Option<&'static Builtin> {
    let sounds = bank::sounds(instrument);
    sounds.get(variant).or(sounds.last())
}

/// Makes a built-in sound; no sound is silence.
fn make(sound: Option<&Builtin>, sample_rate: u32) -> SoundSet {
    match sound.map(|sound| &sound.made_of) {
        Some(MadeOf::Recipe(recipe)) => strike::strike(recipe, sample_rate),
        Some(MadeOf::Design(design)) => design.sounds(sample_rate),
        None => SoundSet::from(Sound::from([])),
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    const STRENGTHS: [Step; 3] = [Step::Ghost, Step::Stroke, Step::Accent];

    /// Every built-in sound at `rate`, with a name for messages.
    fn every_sound(rate: u32) -> Vec<(String, SoundSet)> {
        Instrument::ALL
            .into_iter()
            .flat_map(|instrument| {
                builtin_names(instrument)
                    .enumerate()
                    .map(move |(variant, name)| {
                        let sounds = builtin_sound(instrument, variant, rate);
                        (format!("{instrument} {name}"), sounds)
                    })
            })
            .collect()
    }

    fn peak(sound: &[f32]) -> f32 {
        sound
            .iter()
            .fold(0.0, |peak, sample| peak.max(sample.abs()))
    }

    /// How much of the sound is high: how far it jumps from sample to sample,
    /// for how loud it is.
    fn brightness(sound: &Sound) -> f32 {
        let jumps: f32 = sound
            .iter()
            .zip(sound.iter().skip(1))
            .map(|(before, after)| (after - before).powi(2))
            .sum();
        let loudness: f32 = sound.iter().map(|sample| sample.powi(2)).sum();
        jumps / loudness
    }

    /// Every built-in sound that is made from a [`Design`], with its instrument and
    /// name.
    fn builtin_designs() -> impl Iterator<Item = (Instrument, &'static str, Design)> {
        Instrument::ALL.into_iter().flat_map(|instrument| {
            bank::sounds(instrument)
                .iter()
                .filter_map(move |sound| match sound.made_of {
                    MadeOf::Design(design) => Some((instrument, sound.name, design)),
                    MadeOf::Recipe(_) => None,
                })
        })
    }

    #[test]
    fn gains_by_strength() {
        assert_eq!(gain(Step::Rest).to_bits(), 0.0_f32.to_bits());
        assert!(gain(Step::Ghost) < gain(Step::Stroke));
        assert!(gain(Step::Stroke) < gain(Step::Accent));
    }

    #[test]
    fn every_sound_is_sane() {
        for rate in [8_000, 44_100, 48_000, 192_000] {
            for (name, sounds) in every_sound(rate) {
                let loudest = peak(sounds.of(Step::Accent));
                assert!(loudest > 0.2 && loudest <= 0.4501, "{name}: {loudest}");
                for step in STRENGTHS {
                    let sound = sounds.of(step);
                    assert!(sound.iter().all(|sample| sample.is_finite()), "{name}");
                    // Only the gain makes a stroke louder than another.
                    assert!((peak(sound) - loudest).abs() < 1e-4, "{name} {step:?}");
                    // It ends in silence, so it does not click.
                    let end = sound.last().copied().unwrap_or(1.0);
                    assert!(end.abs() < 1e-4, "{name} {step:?} ends at {end}");
                }
            }
        }
    }

    #[test]
    fn every_stroke_is_heard_at_once() {
        // The app is for practising timing: a sound may not lag behind its step.
        for (name, sounds) in every_sound(48_000) {
            for step in STRENGTHS {
                let sound = sounds.of(step);
                let half = peak(sound) / 2.0;
                let reached = sound.iter().position(|sample| sample.abs() >= half);
                // 480 samples are 10 ms.
                assert!(
                    reached.is_some_and(|sample| sample < 480),
                    "{name} {step:?}: {reached:?}"
                );
            }
        }
    }

    #[test]
    fn a_harder_stroke_is_brighter_and_not_only_louder() {
        for (name, sounds) in every_sound(48_000) {
            let [ghost, stroke, accent] = STRENGTHS.map(|step| brightness(sounds.of(step)));
            assert!(
                ghost < stroke && stroke < accent,
                "{name}: {ghost} {stroke} {accent}"
            );
        }
    }

    #[test]
    fn synthesis_is_deterministic() {
        // Made here again, and not taken from the ones already made.
        for instrument in [Instrument::Snare, Instrument::Ride] {
            let again = make(find(instrument, 0), 48_000);
            assert_eq!(builtin_sound(instrument, 0, 48_000), again);
        }
    }

    #[test]
    fn every_instrument_has_sounds_that_can_be_told_apart() {
        for instrument in Instrument::ALL {
            let sounds: Vec<_> = builtin_names(instrument)
                .enumerate()
                .map(|(variant, name)| (name, builtin_sound(instrument, variant, 48_000)))
                .collect();
            assert!(!sounds.is_empty(), "{instrument}");
            assert_eq!(sounds.len(), last_builtin(instrument) + 1);
            for (index, (name, sound)) in sounds.iter().enumerate() {
                assert!(!name.is_empty(), "{instrument} {index}");
                for (other_name, other_sound) in sounds.iter().skip(index + 1) {
                    assert_ne!(name, other_name, "{instrument}");
                    assert!(sound != other_sound, "{instrument} {name} {other_name}");
                }
            }
        }
    }

    #[test]
    fn a_sound_is_made_once_for_each_sample_rate() {
        let sound = |variant, rate| builtin_sound(Instrument::Kick, variant, rate);
        assert!(sound(0, 48_000).is_same(&sound(0, 48_000)));
        assert!(!sound(0, 48_000).is_same(&sound(0, 44_100)));
        assert!(!sound(0, 48_000).is_same(&sound(1, 48_000)));
    }

    #[test]
    fn a_low_bell_is_lower_and_a_small_one_higher() {
        let [clear, low, ping] = [0, 1, 2].map(|variant| {
            let sounds = builtin_sound(Instrument::RideBell, variant, 48_000);
            brightness(sounds.of(Step::Accent))
        });
        assert!(low < clear && clear < ping, "{low} {clear} {ping}");
    }

    #[test]
    fn an_open_hi_hat_rings_longer_than_a_closed_one() {
        let closed = builtin_sound(Instrument::HiHat, 0, 48_000).frames();
        let open = builtin_sound(Instrument::HiHat, 2, 48_000).frames();
        assert!(open > closed * 4, "{open} vs {closed}");
    }

    #[test]
    fn a_big_variant_is_the_last_one() {
        for instrument in Instrument::ALL {
            let last = last_builtin(instrument);
            let sound = builtin_sound(instrument, 99, 48_000);
            assert!(sound.is_same(&builtin_sound(instrument, last, 48_000)));
            assert_eq!(builtin_name(instrument, 99), builtin_name(instrument, last));
        }
    }

    /// Where in a sound most of what is heard is over, in frames.
    fn heard_for(sound: &[f32]) -> usize {
        let energy = |sound: &[f32]| -> f32 { sound.iter().map(|sample| sample.powi(2)).sum() };
        let whole = energy(sound);
        let mut so_far = 0.0;
        sound
            .iter()
            .take_while(|sample| {
                so_far += sample.powi(2);
                so_far < 0.95 * whole
            })
            .count()
    }

    #[test]
    fn a_new_instrument_starts_out_near_the_sound_it_is_made_from() {
        for instrument in Instrument::ALL {
            for (variant, name) in builtin_names(instrument).enumerate() {
                let sound = builtin_sound(instrument, variant, 48_000);
                let start = design_like(instrument, variant).sounds(48_000);
                let near = |a: usize, b: usize, percent: usize| a * 100 <= b * percent;
                let (one, other) = (sound.frames(), start.frames());
                let long = near(one, other, 105) && near(other, one, 105);
                assert!(long, "{instrument} {name}: {one} and {other} frames");
                let [one, other] = [&sound, &start].map(|made| heard_for(made.of(Step::Accent)));
                let heard = near(one, other, 200) && near(other, one, 200);
                assert!(
                    heard,
                    "{instrument} {name}: heard for {one} and {other} frames"
                );
            }
        }
    }

    #[test]
    fn a_sound_with_a_design_is_its_own_start() {
        for (instrument, name, design) in builtin_designs() {
            let variant = builtin_names(instrument).position(|other| other == name);
            let like = design_like(instrument, variant.unwrap_or(usize::MAX));
            assert_eq!(like, design, "{instrument} {name}");
        }
    }

    #[test]
    fn a_design_from_the_bank_sounds_like_the_bank() {
        let mut count = 0;
        for (instrument, name, design) in builtin_designs() {
            let variant = builtin_names(instrument).position(|other| other == name);
            let from_bank = builtin_sound(instrument, variant.unwrap_or(usize::MAX), 48_000);
            assert_eq!(design.sounds(48_000), from_bank, "{instrument} {name}");
            count += 1;
        }
        assert!(count > 0);
    }

    #[test]
    fn no_sound_is_silence() {
        assert_eq!(make(None, 48_000).frames(), 0);
    }

    #[test]
    fn a_zero_sample_rate_still_gives_a_sound() {
        // The rate is treated as at least 1 Hz instead of dividing by zero.
        let sounds = builtin_sound(Instrument::Kick, 0, 0);
        assert_eq!(sounds.frames(), 1);
        assert!(
            sounds
                .of(Step::Accent)
                .iter()
                .all(|sample| sample.is_finite())
        );
    }
}
