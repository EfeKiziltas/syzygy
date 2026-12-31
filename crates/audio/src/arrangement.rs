use std::fmt;

use syzygy_engine::{Beats, Pattern, StepDuration, Tempo, Track};
use thiserror::Error;

use crate::sound::SoundSet;
use crate::strip::StripSettings;

/// The shortest step an [`Arrangement`] accepts: 1/1024 of a beat.
///
/// It comfortably allows a 32-tuplet over a beat, even for a track whose own
/// tempo of 400 bpm runs under a master of 20 bpm (1/640 of a master beat).
/// It also bounds the work of one audio block by construction. A step is
/// timed in master beats, so at the fastest tempo of 400 bpm (150 ms a beat)
/// it lasts at least 146 microseconds: seven frames at 48 kHz, and 1.2 frames
/// at 8 kHz. A track therefore starts at most 19 strokes in one chunk of 128
/// frames at 48 kHz, and at most 110 at 8 kHz.
pub const MIN_STEP: Beats = Beats::new_raw(1, 1024);

/// Names a track for as long as it exists.
///
/// The sequencer matches the tracks of a new [`Arrangement`] to the ones it
/// replaces by this name, not by position, so removing a track above others
/// does not hand its volume, equalizer or clock to the next one. An arrangement
/// that carries no names uses each track's position as its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TrackId(pub u64);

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
    /// A track has a step shorter than [`MIN_STEP`].
    #[error("track {track} has a step shorter than 1/1024 of a beat")]
    StepTooShort {
        /// The track, counted from 0.
        track: usize,
    },
}

/// A [`Pattern`] together with the [`SoundSet`] each of its tracks plays.
///
/// This is the unit handed to the audio thread, and handed back from it, as a
/// whole. That way the pattern and its sounds can never get out of step.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Arrangement {
    pattern: Pattern,
    /// One per track, in track order.
    channels: Vec<Channel>,
    /// The master tempo the own-tempo tracks' steps were converted for.
    converted_for: Option<Tempo>,
}

/// All that the audio needs to know about a track beside its notes.
#[derive(Clone, PartialEq)]
struct Channel {
    id: TrackId,
    sounds: SoundSet,
    strip: StripSettings,
    /// The tempo of a track that does not follow the master.
    own_tempo: Option<Tempo>,
}

impl fmt::Debug for Channel {
    /// Prints how long the sound is instead of every sample.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Channel")
            .field("id", &self.id)
            .field("sound_length", &self.sounds.frames())
            .field("strip", &self.strip)
            .field("own_tempo", &self.own_tempo)
            .finish()
    }
}

impl Arrangement {
    /// Pairs a pattern with the sounds of each track: a [`SoundSet`], or a
    /// single [`Sound`](crate::Sound) for every strength of stroke.
    ///
    /// The sounds must already be at the sample rate they will be played at.
    ///
    /// # Errors
    ///
    /// Returns [`ArrangementError::LengthMismatch`] when `sounds` does not
    /// have exactly one entry per track of `pattern`, and
    /// [`ArrangementError::StepTooShort`] when a step is shorter than [`MIN_STEP`].
    pub fn new<S: Into<SoundSet>>(
        pattern: Pattern,
        sounds: Vec<S>,
    ) -> Result<Self, ArrangementError> {
        if pattern.tracks.len() != sounds.len() {
            return Err(ArrangementError::LengthMismatch {
                tracks: pattern.tracks.len(),
                sounds: sounds.len(),
            });
        }
        Self::from_tracks(pattern.tracks.into_iter().zip(sounds))
    }

    /// Pairs every track with its own sound.
    ///
    /// Unlike [`Arrangement::new`] there is no length to get wrong: there is
    /// exactly one sound per track because they are given together.
    ///
    /// # Errors
    ///
    /// Returns [`ArrangementError::StepTooShort`] when a step is shorter than [`MIN_STEP`].
    pub fn from_tracks<S: Into<SoundSet>>(
        tracks: impl IntoIterator<Item = (Track, S)>,
    ) -> Result<Self, ArrangementError> {
        let (tracks, channels) = tracks
            .into_iter()
            .zip(0..)
            .map(|((track, sounds), position)| {
                let channel = Channel {
                    id: TrackId(position),
                    sounds: sounds.into(),
                    strip: StripSettings::NEUTRAL,
                    own_tempo: None,
                };
                (track, channel)
            })
            .unzip();
        let pattern = Pattern { tracks };
        check_steps(&pattern)?;
        Ok(Self {
            pattern,
            channels,
            converted_for: None,
        })
    }

    /// Says which tracks keep their own tempo.
    ///
    /// The steps of such a track must already be converted to master beats
    /// with `StepDuration::at_tempo(own, master)` for the given `master`
    /// tempo. The sequencer then times those tracks by the clock alone, not
    /// by master beats, so that changing the master tempo (which comes with
    /// a new arrangement converted for the new tempo) does not move them.
    /// `own_tempo` has one entry per track: the tempo of a track that keeps
    /// its own, `None` for one that follows the master. Missing entries mean `None`.
    ///
    /// The own tempo is what lets the sequencer keep a track's musical
    /// position when that tempo changes: only its speed changes.
    #[must_use]
    pub fn with_own_tempo_tracks(mut self, master: Tempo, own_tempo: Vec<Option<Tempo>>) -> Self {
        let mut tempos = own_tempo.into_iter();
        for channel in &mut self.channels {
            channel.own_tempo = tempos.next().flatten();
        }
        self.converted_for = Some(master);
        self
    }

    /// Sets the volume and equalizer of each track, in track order.
    ///
    /// A track without an entry stays neutral. The sequencer takes these as
    /// the starting point; [`Sequencer::set_track_strip`](crate::Sequencer::set_track_strip)
    /// changes a strip later without a new arrangement.
    #[must_use]
    pub fn with_strips(mut self, strips: Vec<StripSettings>) -> Self {
        let mut strips = strips.into_iter();
        for channel in &mut self.channels {
            channel.strip = strips.next().unwrap_or_default();
        }
        self
    }

    /// Names the tracks, in track order.
    ///
    /// A track keeps its volume, equalizer and place in time across a new
    /// arrangement when the new one gives it the same name. A track without
    /// an entry is named by its position.
    #[must_use]
    pub fn with_track_ids(mut self, ids: Vec<TrackId>) -> Self {
        let mut ids = ids.into_iter();
        for (channel, position) in self.channels.iter_mut().zip(0..) {
            channel.id = ids.next().unwrap_or(TrackId(position));
        }
        self
    }

    /// The pattern.
    #[must_use]
    pub const fn pattern(&self) -> &Pattern {
        &self.pattern
    }

    /// The sounds, one per track.
    pub fn sounds(&self) -> impl ExactSizeIterator<Item = &SoundSet> {
        self.channels.iter().map(|channel| &channel.sounds)
    }

    /// For a track with its own tempo, that tempo and its step in beats of its
    /// own (`None` if that does not fit); `None` for a track that follows the
    /// master tempo.
    #[must_use]
    pub(crate) fn own_timing(&self, track: usize) -> Option<(Tempo, Option<StepDuration>)> {
        let own = self.channels.get(track)?.own_tempo?;
        let step = self.pattern.tracks.get(track)?.step;
        // Back from the master beats that the step was converted to.
        Some((own, step.at_tempo(self.converted_for?, own)))
    }

    /// The name of one track: the one given with
    /// [`with_track_ids`](Self::with_track_ids), else its position.
    #[must_use]
    pub fn track_id(&self, track: usize) -> TrackId {
        self.channels.get(track).map_or_else(
            || TrackId(u64::try_from(track).unwrap_or(u64::MAX)),
            |channel| channel.id,
        )
    }

    /// The volume and equalizer of one track; neutral if there is no such track.
    #[must_use]
    pub fn strip(&self, track: usize) -> StripSettings {
        self.channels
            .get(track)
            .map_or(StripSettings::NEUTRAL, |channel| channel.strip)
    }

    /// The sounds of one track, or `None` if there is no such track.
    #[must_use]
    pub fn sound(&self, track: usize) -> Option<&SoundSet> {
        self.channels.get(track).map(|channel| &channel.sounds)
    }
}

/// Refuses a pattern with a step shorter than [`MIN_STEP`].
fn check_steps(pattern: &Pattern) -> Result<(), ArrangementError> {
    match pattern
        .tracks
        .iter()
        .position(|track| track.step.shortest().is_none_or(|gap| gap < MIN_STEP))
    {
        Some(track) => Err(ArrangementError::StepTooShort { track }),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::sync::Arc;

    use syzygy_engine::{Instrument, StepDuration, Track};

    use super::*;
    use crate::eq::EqSettings;
    use crate::sound::Sound;

    fn pattern(tracks: usize) -> Result<Pattern, Box<dyn Error>> {
        let track = Track {
            part: Instrument::Kick.into(),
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
    fn a_shorter_replacement_resets_the_remaining_channels() -> Result<(), Box<dyn Error>> {
        let master = Tempo::new(120)?;
        let own = Tempo::new(90)?;
        let quiet = StripSettings::new(0.25, EqSettings::FLAT);
        let pair = Arrangement::new(pattern(2)?, vec![sound(0.5), sound(0.75)])?
            .with_track_ids(vec![TrackId(5), TrackId(6)])
            .with_strips(vec![quiet; 2])
            .with_own_tempo_tracks(master, vec![Some(own); 2])
            .with_track_ids(vec![TrackId(8)])
            .with_strips(vec![quiet])
            .with_own_tempo_tracks(master, vec![Some(own)]);
        assert_eq!(pair.track_id(0), TrackId(8));
        assert_eq!(pair.strip(0), quiet);
        assert!(pair.own_timing(0).is_some());
        assert_eq!(pair.track_id(1), TrackId(1));
        assert_eq!(pair.strip(1), StripSettings::NEUTRAL);
        assert_eq!(pair.own_timing(1), None);

        let empty = pair
            .with_track_ids(vec![])
            .with_strips(vec![])
            .with_own_tempo_tracks(master, vec![]);
        assert_eq!(empty.track_id(0), TrackId(0));
        assert_eq!(empty.strip(0), StripSettings::NEUTRAL);
        assert_eq!(empty.own_timing(0), None);
        Ok(())
    }

    #[test]
    fn one_sound_per_track_is_accepted() -> Result<(), Box<dyn Error>> {
        let shared = sound(1.0);
        let arrangement = Arrangement::new(pattern(2)?, vec![Arc::clone(&shared), sound(0.5)])?;
        assert_eq!(arrangement.pattern().tracks.len(), 2);
        assert_eq!(arrangement.sounds().len(), 2);
        let first = arrangement.sound(0).ok_or("no first sound")?;
        assert!(first.is_same(&shared.into()));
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
            part: Instrument::Snare.into(),
            ..kick.first().cloned().ok_or("no track")?
        };
        let (a, b) = (sound(1.0), sound(0.5));
        let tracks = [
            (kick.first().cloned().ok_or("no track")?, Arc::clone(&a)),
            (snare.clone(), Arc::clone(&b)),
        ];
        let arrangement = Arrangement::from_tracks(tracks)?;
        assert_eq!(arrangement.pattern().tracks.get(1), Some(&snare));
        assert!(arrangement.sound(0).is_some_and(|s| s.is_same(&a.into())));
        assert!(arrangement.sound(1).is_some_and(|s| s.is_same(&b.into())));
        assert_eq!(
            Arrangement::from_tracks::<Sound>([])?,
            Arrangement::default()
        );
        Ok(())
    }

    fn fast(step: StepDuration) -> Result<Pattern, Box<dyn Error>> {
        let slow = pattern(1)?.tracks;
        let track = Track {
            step,
            ..slow.first().cloned().ok_or("no track")?
        };
        Ok(Pattern {
            tracks: vec![slow.first().cloned().ok_or("no track")?, track],
        })
    }

    #[test]
    fn a_step_shorter_than_the_minimum_is_refused() -> Result<(), Box<dyn Error>> {
        // Two million strokes in a beat: 21 ms of work for every 256 frames.
        let tiny = fast(StepDuration::new(1, 2_000_000)?)?;
        let sounds = vec![sound(1.0), sound(1.0)];
        assert_eq!(
            Arrangement::new(tiny.clone(), sounds),
            Err(ArrangementError::StepTooShort { track: 1 })
        );
        let tracks = tiny.tracks.into_iter().zip([sound(1.0), sound(1.0)]);
        assert_eq!(
            Arrangement::from_tracks(tracks),
            Err(ArrangementError::StepTooShort { track: 1 })
        );
        Ok(())
    }

    #[test]
    fn the_short_gap_of_a_swung_pair_must_fit_too() -> Result<(), Box<dyn Error>> {
        use syzygy_engine::{Swing, SwingAmount};
        let (own, master) = (Tempo::new(320)?, Tempo::new(20)?);
        let swing = Swing::Sixteenth(SwingAmount::new(75).ok_or("swing")?);
        let step = StepDuration::SIXTEENTH
            .swung(swing)
            .at_tempo(own, master)
            .ok_or("step")?
            .at_tempo(own, master)
            .ok_or("step")?;
        assert_eq!(step.beats(), MIN_STEP);
        assert_eq!(
            Arrangement::new(fast(step)?, vec![sound(1.0), sound(1.0)]),
            Err(ArrangementError::StepTooShort { track: 1 })
        );
        Ok(())
    }

    #[test]
    fn the_shortest_step_and_a_32_tuplet_are_accepted() -> Result<(), Box<dyn Error>> {
        let at_the_minimum = fast(StepDuration::new(1, 1024)?)?;
        assert!(Arrangement::new(at_the_minimum, vec![sound(1.0), sound(1.0)]).is_ok());
        let tuplet = fast(StepDuration::tuplet(32, 1)?)?;
        assert!(Arrangement::new(tuplet, vec![sound(1.0), sound(1.0)]).is_ok());
        Ok(())
    }

    #[test]
    fn own_tempos_are_kept_per_track() -> Result<(), Box<dyn Error>> {
        let (own, master) = (Tempo::new(90)?, Tempo::new(120)?);
        let arrangement = Arrangement::new(pattern(2)?, vec![sound(1.0), sound(1.0)])?
            .with_own_tempo_tracks(master, vec![None, Some(own)]);
        assert_eq!(arrangement.own_timing(0), None);
        // A master beat at 120 bpm is three quarters of a beat at 90 bpm.
        let step = StepDuration::new(3, 4)?;
        assert_eq!(arrangement.own_timing(1), Some((own, Some(step))));
        // A track past the end follows the master.
        assert_eq!(arrangement.own_timing(2), None);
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
    fn tracks_are_named_by_position_unless_given_a_name() -> Result<(), Box<dyn Error>> {
        let plain = Arrangement::new(pattern(2)?, vec![sound(1.0), sound(1.0)])?;
        assert_eq!(plain.track_id(1), TrackId(1));
        let named = plain.clone().with_track_ids(vec![TrackId(7)]);
        assert_eq!(named.track_id(0), TrackId(7));
        // A track without an entry keeps the name of its position.
        assert_eq!(named.track_id(1), TrackId(1));
        // So does a track past the end.
        assert_eq!(named.track_id(9), TrackId(9));
        assert_ne!(named, plain);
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
