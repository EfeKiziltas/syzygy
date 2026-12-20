use std::fmt;
use std::sync::Arc;

use drumapp_engine::Pattern;
use thiserror::Error;

/// One sound as mono samples at the output sample rate.
///
/// Sounds are shared, not copied: the UI keeps one in a cache while the audio
/// thread plays it, and cloning an `Arc` only counts a reference.
pub type Sound = Arc<[f32]>;

/// Why an [`Arrangement`] could not be built.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ArrangementError {
    /// Every track needs exactly one sound.
    #[error(
        "an arrangement needs one sound per track, but there are {tracks} tracks and {sounds} sounds"
    )]
    LengthMismatch {
        /// How many tracks the pattern has.
        tracks: usize,
        /// How many sounds were given.
        sounds: usize,
    },
}

/// A [`Pattern`] together with the [`Sound`] each of its tracks plays.
///
/// This is the unit handed to the audio thread, and handed back from it, as a
/// whole. That way the pattern and its sounds can never get out of step.
#[derive(Clone, Default, PartialEq)]
pub struct Arrangement {
    pattern: Pattern,
    /// One per track, in track order.
    sounds: Vec<Sound>,
}

impl Arrangement {
    /// Pairs a pattern with one sound per track.
    ///
    /// The sounds must already be at the sample rate they will be played at.
    ///
    /// # Errors
    ///
    /// Returns [`ArrangementError::LengthMismatch`] when `sounds` does not
    /// have exactly one entry per track of `pattern`.
    pub fn new(pattern: Pattern, sounds: Vec<Sound>) -> Result<Self, ArrangementError> {
        if pattern.tracks.len() != sounds.len() {
            return Err(ArrangementError::LengthMismatch {
                tracks: pattern.tracks.len(),
                sounds: sounds.len(),
            });
        }
        Ok(Self { pattern, sounds })
    }

    /// The pattern.
    #[must_use]
    pub const fn pattern(&self) -> &Pattern {
        &self.pattern
    }

    /// The sounds, one per track.
    #[must_use]
    pub fn sounds(&self) -> &[Sound] {
        &self.sounds
    }

    /// The sound of one track, or `None` if there is no such track.
    #[must_use]
    pub fn sound(&self, track: usize) -> Option<&Sound> {
        self.sounds.get(track)
    }
}

impl fmt::Debug for Arrangement {
    /// Prints how long each sound is instead of every sample.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let lengths: Vec<usize> = self.sounds.iter().map(|sound| sound.len()).collect();
        f.debug_struct("Arrangement")
            .field("pattern", &self.pattern)
            .field("sound_lengths", &lengths)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use drumapp_engine::{Instrument, StepDuration, Track};

    use super::*;

    fn pattern(tracks: usize) -> Result<Pattern, Box<dyn Error>> {
        let track = Track {
            instrument: Instrument::Kick,
            cell: "X".parse()?,
            step: StepDuration::QUARTER,
        };
        Ok(Pattern {
            tracks: vec![track; tracks],
        })
    }

    fn sound(value: f32) -> Sound {
        Arc::from(vec![value])
    }

    #[test]
    fn one_sound_per_track_is_accepted() -> Result<(), Box<dyn Error>> {
        let shared = sound(1.0);
        let arrangement = Arrangement::new(pattern(2)?, vec![Arc::clone(&shared), sound(0.5)])?;
        assert_eq!(arrangement.pattern().tracks.len(), 2);
        assert_eq!(arrangement.sounds().len(), 2);
        let first = arrangement.sound(0).ok_or("no first sound")?;
        assert!(Arc::ptr_eq(first, &shared));
        assert!(arrangement.sound(2).is_none());
        Ok(())
    }

    #[test]
    fn a_length_mismatch_is_refused() -> Result<(), Box<dyn Error>> {
        assert_eq!(
            Arrangement::new(pattern(2)?, vec![sound(1.0)]),
            Err(ArrangementError::LengthMismatch {
                tracks: 2,
                sounds: 1
            })
        );
        assert!(Arrangement::new(pattern(0)?, vec![sound(1.0)]).is_err());
        Ok(())
    }

    #[test]
    fn the_default_is_empty() {
        let arrangement = Arrangement::default();
        assert_eq!(arrangement.pattern().tracks.len(), 0);
        assert_eq!(arrangement.sounds().len(), 0);
    }

    #[test]
    fn debug_stays_short() -> Result<(), Box<dyn Error>> {
        let big: Sound = Arc::from(vec![0.0; 100_000]);
        let arrangement = Arrangement::new(pattern(1)?, vec![big])?;
        let text = format!("{arrangement:?}");
        assert!(text.contains("100000"));
        assert!(text.len() < 500, "{} characters", text.len());
        Ok(())
    }
}
