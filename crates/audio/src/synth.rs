//! The built-in sounds. This is the one place to ask which there are, what they
//! are called and for the sound itself; what each is made of is in `bank`.

mod bank;
mod design;
mod flaw;
mod strike;

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use syzygy_engine::Instrument;

use crate::sound::{Sound, SoundSet};
use bank::{Builtin, MadeOf};

pub use design::{Bell, Cymbal, Design, DesignError, Drum, Knob, Start, Unit};
pub use flaw::Flaw;

/// The loudest sample of the loudest built-in sounds. Below 1.0 to leave room for
/// strokes that land together; where they still add up past full scale, the
/// master volume can bring the level back down, and the limiter at the end of
/// the chain catches whatever remains.
const PEAK: f32 = 0.45;

/// Which sound it is (an instrument and its variant), and the sample rate.
type Key = (Instrument, usize, u32);

/// Every sound made so far. They are few and always come out the same, so
/// they are kept until the program ends.
#[expect(clippy::disallowed_types, reason = "not for the audio thread")]
static MADE: std::sync::LazyLock<Mutex<HashMap<Key, SoundSet>>> =
    std::sync::LazyLock::new(Mutex::default);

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
/// same peak level, so how loud a stroke is, is up to what plays it.
///
/// A sound is made the first time it is asked for, and always comes out the
/// same. After that everyone is given the very same buffers. The first time
/// takes some milliseconds and a lock is held, so this is not for the audio
/// thread.
#[must_use]
pub fn builtin_sound(instrument: Instrument, variant: usize, sample_rate: u32) -> SoundSet {
    let variant = variant.min(last_builtin(instrument));
    // If a thread panicked here, the sounds that were already made are still good.
    #[expect(clippy::disallowed_methods, reason = "not for the audio thread")]
    let mut made = MADE.lock().unwrap_or_else(PoisonError::into_inner);
    made.entry((instrument, variant, sample_rate))
        .or_insert_with(|| make(find(instrument, variant), sample_rate))
        .clone()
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
    use syzygy_engine::Step;

    use super::flaw::brightness;
    use super::*;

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
    fn no_sound_of_the_kit_has_a_flaw() {
        for instrument in Instrument::ALL {
            for (variant, name) in builtin_names(instrument).enumerate() {
                let flaw = Flaw::of(|rate| builtin_sound(instrument, variant, rate));
                assert_eq!(flaw, None, "{instrument} {name}");
            }
        }
        // At a low rate there is no room for the high tones, and nothing else is wrong.
        for (name, sounds) in every_sound(8_000) {
            let flaw = Flaw::at(&sounds, 8_000);
            assert!(matches!(flaw, None | Some(Flaw::Dull)), "{name}: {flaw:?}");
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
                let start = design_like(instrument, variant);
                // It is heard as it is until somebody moves a knob.
                assert_eq!(
                    Flaw::of(|rate| start.sounds(rate)),
                    None,
                    "{instrument} {name}"
                );
                let start = start.sounds(48_000);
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
