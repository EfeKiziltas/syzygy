//! The factories: an instrument is described by a few knobs that are named
//! after what one hears, and its factory works out the whole recipe.
//!
//! There is one for each family of instruments. Another family is another
//! file here and another line in [`Design`].

mod bell;
mod cymbal;
mod drum;

pub use bell::Bell;
pub use cymbal::Cymbal;
pub use drum::Drum;

use crate::sound::SoundSet;

/// An instrument that is made from a few knobs.
///
/// ```
/// use syzygy_audio::{Design, Drum};
///
/// let boomy = Design::Drum(Drum {
///     pitch_hz: 45.0,
///     seconds: 1.0,
///     ..Drum::KICK
/// });
/// assert!(boomy.sounds(48_000).frames() >= 48_000);
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Design {
    /// Anything with a head: a kick, a snare, a tom.
    Drum(Drum),
    /// Small, thick metal with a pitch: a cowbell, the bell of a ride.
    Bell(Bell),
    /// Thin metal that hisses: a ride, a hi-hat, a crash.
    Cymbal(Cymbal),
}

impl Design {
    /// Its ghost stroke, stroke and accent. Making them takes some
    /// milliseconds, so this is not for the audio thread.
    #[must_use]
    pub fn sounds(&self, sample_rate: u32) -> SoundSet {
        match self {
            Self::Drum(drum) => drum.sounds(sample_rate),
            Self::Bell(bell) => bell.sounds(sample_rate),
            Self::Cymbal(cymbal) => cymbal.sounds(sample_rate),
        }
    }
}

/// A knob that goes from 0 to 1.
const fn knob(value: f64) -> f64 {
    value.clamp(0.0, 1.0)
}

#[cfg(test)]
mod testing {
    use super::Design;
    use crate::sound::SoundSet;
    use syzygy_engine::Step;

    pub fn energy(sound: &[f32]) -> f32 {
        sound.iter().map(|sample| sample.powi(2)).sum()
    }

    /// How far a sound jumps from sample to sample, for how loud it is.
    pub fn jumpiness(sound: &[f32]) -> f32 {
        let after = sound.iter().skip(1);
        let jumps: f32 = sound.iter().zip(after).map(|(a, b)| (a - b).powi(2)).sum();
        jumps / energy(sound)
    }

    /// How bright the accent is.
    pub fn brightness(sounds: &SoundSet) -> f32 {
        jumpiness(sounds.of(Step::Accent))
    }

    /// The share of the accent's energy that comes after its first `frames`.
    pub fn tail(sounds: &SoundSet, frames: usize) -> f32 {
        let accent = sounds.of(Step::Accent);
        energy(accent.get(frames..).unwrap_or_default()) / energy(accent)
    }

    /// Checks that a design is a sound, and not a broken one. A low rate is the
    /// harder case, since there is less room for high tones, and it is quick.
    pub fn assert_unbroken(design: Design) {
        for rate in [0, 8_000] {
            let sounds = design.sounds(rate);
            for step in [Step::Ghost, Step::Stroke, Step::Accent] {
                let mut samples = sounds.of(step).iter();
                assert!(
                    samples.all(|sample| sample.abs() <= 1.0),
                    "{design:?} at {rate}"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{assert_unbroken, jumpiness};
    use super::*;
    use syzygy_engine::Step;

    #[test]
    fn every_start_is_a_good_drum_kit_sound() {
        for start in [
            Design::Drum(Drum::KICK),
            Design::Drum(Drum::SNARE),
            Design::Drum(Drum::TOM),
            Design::Bell(Bell::COWBELL),
            Design::Bell(Bell::RIDE_BELL),
            Design::Cymbal(Cymbal::RIDE),
            Design::Cymbal(Cymbal::HI_HAT),
        ] {
            assert_unbroken(start);
            let sounds = start.sounds(48_000);
            // A harder hit is brighter, and not only louder.
            let [ghost, stroke, accent] =
                [Step::Ghost, Step::Stroke, Step::Accent].map(|step| jumpiness(sounds.of(step)));
            assert!(
                ghost < stroke && stroke < accent,
                "{start:?}: {ghost} {stroke} {accent}"
            );
        }
    }
}
