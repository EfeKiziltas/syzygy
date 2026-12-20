use std::fmt;
use std::sync::Arc;

use drumapp_engine::{Pattern, Tempo, Track};
use thiserror::Error;

use crate::strip::StripSettings;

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
    /// Which tracks keep their own tempo, in track order (missing means none).
    own_tempo: Vec<bool>,
    /// The master tempo the own-tempo tracks' steps were converted for.
    converted_for: Option<Tempo>,
    /// The volume and equalizer of each track, in track order (missing means neutral).
    strips: Vec<StripSettings>,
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
        Ok(Self {
            pattern,
            sounds,
            own_tempo: Vec::new(),
            converted_for: None,
            strips: Vec::new(),
        })
    }

    /// Pairs every track with its own sound.
    ///
    /// Unlike [`Arrangement::new`] this cannot fail: there is exactly one sound
    /// per track because they are given together.
    #[must_use]
    pub fn from_tracks(tracks: impl IntoIterator<Item = (Track, Sound)>) -> Self {
        let (tracks, sounds) = tracks.into_iter().unzip();
        Self {
            pattern: Pattern { tracks },
            sounds,
            own_tempo: Vec::new(),
            converted_for: None,
            strips: Vec::new(),
        }
    }

    /// Says which tracks keep their own tempo.
    ///
    /// The steps of such a track must already be converted to master beats
    /// with `StepDuration::at_tempo(own, master)` for the given `master`
    /// tempo. The sequencer then times those tracks by the clock alone, not
    /// by master beats, so that changing the master tempo (which comes with
    /// a new arrangement converted for the new tempo) does not move them.
    /// `own_tempo` has one entry per track; missing entries mean `false`.
    #[must_use]
    pub fn with_own_tempo_tracks(mut self, master: Tempo, own_tempo: Vec<bool>) -> Self {
        self.own_tempo = own_tempo;
        self.converted_for = Some(master);
        self
    }

    /// Sets the volume and equalizer of each track, in track order.
    ///
    /// A track without an entry stays neutral. The sequencer takes these as
    /// the starting point; [`Player::set_track_strip`](crate::Player::set_track_strip)
    /// changes a strip later without a new arrangement.
    #[must_use]
    pub fn with_strips(mut self, strips: Vec<StripSettings>) -> Self {
        self.strips = strips;
        self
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

    /// For a track with its own tempo, the master tempo its steps were
    /// converted for; `None` for a track that follows the master tempo.
    #[must_use]
    pub(crate) fn converted_for(&self, track: usize) -> Option<Tempo> {
        let own = self.own_tempo.get(track).copied().unwrap_or(false);
        self.converted_for.filter(|_| own)
    }

    /// The volume and equalizer of one track; neutral if there is no such track.
    #[must_use]
    pub fn strip(&self, track: usize) -> StripSettings {
        self.strips.get(track).copied().unwrap_or_default()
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
            .field("own_tempo", &self.own_tempo)
            .field("converted_for", &self.converted_for)
            .field("strips", &self.strips)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use drumapp_engine::{Instrument, StepDuration, Track};

    use super::*;
    use crate::eq::EqSettings;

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
    fn tracks_given_with_their_sounds_stay_paired() -> Result<(), Box<dyn Error>> {
        let kick = pattern(1)?.tracks;
        let snare = Track {
            instrument: Instrument::Snare,
            ..kick.first().cloned().ok_or("no track")?
        };
        let (a, b) = (sound(1.0), sound(0.5));
        let arrangement = Arrangement::from_tracks([
            (kick.first().cloned().ok_or("no track")?, Arc::clone(&a)),
            (snare.clone(), Arc::clone(&b)),
        ]);
        assert_eq!(arrangement.pattern().tracks.get(1), Some(&snare));
        assert!(arrangement.sound(0).is_some_and(|s| Arc::ptr_eq(s, &a)));
        assert!(arrangement.sound(1).is_some_and(|s| Arc::ptr_eq(s, &b)));
        assert_eq!(Arrangement::from_tracks([]), Arrangement::default());
        Ok(())
    }

    #[test]
    fn the_default_is_empty() {
        let arrangement = Arrangement::default();
        assert_eq!(arrangement.pattern().tracks.len(), 0);
        assert_eq!(arrangement.sounds().len(), 0);
    }

    #[test]
    fn strips_default_to_neutral_and_are_kept_per_track() -> Result<(), Box<dyn Error>> {
        let plain = Arrangement::new(pattern(2)?, vec![sound(1.0), sound(1.0)])?;
        assert_eq!(plain.strip(0), StripSettings::NEUTRAL);
        let quiet = StripSettings::new(0.5, EqSettings::new(3.0, 0.0, 0.0));
        let mixed = plain.clone().with_strips(vec![quiet]);
        assert_eq!(mixed.strip(0), quiet);
        // A track without an entry, or past the end, is neutral.
        assert_eq!(mixed.strip(1), StripSettings::NEUTRAL);
        assert_eq!(mixed.strip(9), StripSettings::NEUTRAL);
        assert_ne!(mixed, plain);
        Ok(())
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
