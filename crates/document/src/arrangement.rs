//! A pattern as the audio plays it: its tracks and their timing, with a sound for each.

use std::path::PathBuf;

use syzygy_audio::{Arrangement, ArrangementError, Sound, SoundSet, TrackId};
use syzygy_engine::{Pattern, Tempo};

use crate::instrument::Voice;
use crate::model::Model;
use crate::sound_library::SoundLibrary;

/// Everything of the model that goes into the arrangement besides the sounds and strips.
///
/// The arrangement is built from it, and so is the check whether the audio
/// thread must be given a new one, so a part of the model that reaches the
/// audio cannot be left out of that check.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    /// The tracks as the audio plays them, in master beats.
    pub pattern: Pattern,
    /// The name of each track, which the audio keeps its clock and its sound under.
    pub ids: Vec<TrackId>,
    /// The own tempo of each track, if it has one.
    pub own_tempos: Vec<Option<Tempo>>,
    /// The master tempo the steps of the own-tempo tracks were converted for;
    /// `None` when no track has an own tempo, as nothing then depends on it.
    pub converted_for: Option<Tempo>,
}

impl Layout {
    /// The layout `model` asks for.
    #[must_use]
    pub fn of(model: &Model) -> Self {
        let own_tempos: Vec<Option<Tempo>> = model.rows.iter().map(|row| row.own_bpm).collect();
        Self {
            pattern: model.pattern(),
            ids: model.rows.iter().map(|row| TrackId(row.id.get())).collect(),
            converted_for: own_tempos.iter().any(Option::is_some).then_some(model.bpm),
            own_tempos,
        }
    }

    /// Whether any track has an own tempo.
    #[must_use]
    pub fn has_own_tempo(&self) -> bool {
        self.converted_for.is_some()
    }

    /// Whether going from this layout to `later`, while playing, moves a track
    /// with its own tempo against the others: the master tempo changed with
    /// such a track around, or a track that is still there got, lost or
    /// changed its own tempo. From then on the tracks no longer line up as
    /// they would have from beat 0, until the next Play.
    #[must_use]
    pub fn shifts_alignment(&self, later: &Self) -> bool {
        let master_moved = later.has_own_tempo() && self.converted_for != later.converted_for;
        let own_moved = later.ids.iter().zip(&later.own_tempos).any(|(id, own)| {
            match self.ids.iter().position(|before| before == id) {
                Some(index) => self.own_tempos.get(index) != Some(own),
                None => own.is_some(),
            }
        });
        master_moved || own_moved
    }
}

/// Why an arrangement does not sound as the pattern asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// The sound file that could not be loaded; `None` when the pattern
    /// itself could not be played. Two files of the same name read the same
    /// in `text`, and this tells them apart.
    pub file: Option<PathBuf>,
    /// What is wrong, as part of a sentence.
    pub text: String,
}

/// Which tracks need the sound they ask for when an arrangement is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    /// Every track, as playback does: a mute can be taken off at any moment.
    EveryTrack,
    /// Only the tracks that are heard, as a WAV export does.
    HeardTracks,
}

/// The pattern with the sound of every track at `sample_rate`.
///
/// A sound file that cannot be loaded is replaced by the synthesised sound
/// of the row (see [`TrackRow::stand_in`](crate::model::TrackRow::stand_in)),
/// so playback always works. Each such problem is also returned as a sentence.
///
/// With [`Which::HeardTracks`], a track that is not heard gets an empty
/// sound: nothing is read or made for it, and it does not count for how long
/// a WAV export lets the last sounds ring out. It stays in the arrangement,
/// so the length of the pattern does not change.
#[must_use]
pub fn arrange(
    model: &Model,
    library: &mut SoundLibrary,
    sample_rate: u32,
    which: Which,
) -> (Arrangement, Vec<Problem>) {
    // Two tracks with the same file have one problem; two files of the
    // same name in different folders have two, although the sentences
    // read the same.
    let mut problems: Vec<Problem> = Vec::new();
    let sounds: Vec<SoundSet> = model
        .rows
        .iter()
        .enumerate()
        .map(|(index, row)| {
            if which == Which::HeardTracks && !model.is_audible(index) {
                return SoundSet::from(Sound::from([]));
            }
            // A file is for what one hears now, even if the sound that
            // was read from it before is still playing.
            let failure = (which == Which::HeardTracks)
                .then(|| library.failure_of(row, sample_rate))
                .flatten()
                .map(str::to_owned);
            failure
                .map_or_else(|| library.sound_for(row, sample_rate), Err)
                .unwrap_or_else(|text| {
                    // Only a sound from a file can fail.
                    if let Voice::File(path) = row.voice()
                        && problems
                            .iter()
                            .all(|known| known.file.as_ref() != Some(&path))
                    {
                        let file = Some(path);
                        problems.push(Problem { file, text });
                    }
                    library.stand_in(row, sample_rate)
                })
        })
        .collect();
    // Sounds of tracks that were removed or changed are no longer needed.
    library.retain_used(&model.rows);
    let (arrangement, problem) = pair(Layout::of(model), model, sounds);
    problems.extend(problem);
    (arrangement, problems)
}

/// Pairs the tracks with their sounds and with what the model says about each
/// row: its strip, its name and its own tempo.
///
/// The model cannot make a step the audio refuses, so this does not fail
/// there; if it ever did, the problem is returned as a sentence next to a
/// silent arrangement, for a notice, instead of being hidden.
fn pair(layout: Layout, model: &Model, sounds: Vec<SoundSet>) -> (Arrangement, Option<Problem>) {
    let tracks: Vec<_> = layout.pattern.tracks.into_iter().zip(sounds).collect();
    let built = Arrangement::from_tracks(tracks).map(|arrangement| {
        let arrangement = arrangement
            .with_strips(model.strips())
            .with_track_ids(layout.ids);
        // Tells the audio which tracks keep their own tempo, so a change of
        // the master tempo does not move them (the pattern holds their steps
        // converted for the current master tempo).
        match layout.converted_for {
            Some(master) => arrangement.with_own_tempo_tracks(master, layout.own_tempos),
            None => arrangement,
        }
    });
    match built {
        Ok(arrangement) => (arrangement, None),
        Err(error) => {
            let text = describe(&error);
            (Arrangement::default(), Some(Problem { file: None, text }))
        }
    }
}

/// The sentence for a pattern the audio cannot play.
fn describe(error: &ArrangementError) -> String {
    format!("the pattern cannot be played: {error}")
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use syzygy_engine::{Instrument, StepDuration, Track};

    use super::*;
    use crate::fixtures::four_tracks;

    type TestResult = Result<(), Box<dyn Error>>;

    const RATE: u32 = 48_000;

    /// `base` with a tempo of its own for the first track.
    fn with_first_own_tempo(base: &Model, bpm: u16) -> Result<Model, Box<dyn Error>> {
        let mut model = base.clone();
        model.set_own_bpm(0, Some(Tempo::new(bpm)?));
        Ok(model)
    }

    #[test]
    fn the_arrangement_names_tracks_by_their_row_and_not_their_place() {
        let mut model = four_tracks();
        let mut library = SoundLibrary::new();
        let (before, _) = arrange(&model, &mut library, RATE, Which::EveryTrack);
        let names: Vec<_> = (0..4).map(|track| before.track_id(track)).collect();
        assert_eq!(
            names,
            model
                .rows
                .iter()
                .map(|row| TrackId(row.id.get()))
                .collect::<Vec<_>>()
        );
        model.remove_row(1);
        let (after, _) = arrange(&model, &mut library, RATE, Which::EveryTrack);
        // The third track is the second now, and still has its name.
        assert_eq!(after.track_id(1), before.track_id(2));
        assert_eq!(after.track_id(2), before.track_id(3));
    }

    #[test]
    fn a_pattern_the_audio_cannot_play_is_reported_not_hidden() -> TestResult {
        let model = four_tracks();
        let sound = Sound::from(vec![0.0_f32]);
        let (arrangement, problem) = pair(Layout::of(&model), &model, Vec::new());
        assert_eq!(arrangement.pattern().tracks.len(), 0);
        assert!(problem.is_none());

        let short = Track {
            part: Instrument::Kick.into(),
            cell: "X".parse()?,
            step: StepDuration::new(1, 2_000_000)?,
        };
        let mut layout = Layout::of(&model);
        layout.pattern.tracks = vec![short];
        let (arrangement, problem) = pair(layout, &model, vec![sound.into()]);
        assert_eq!(arrangement, Arrangement::default());
        let expected = Problem {
            file: None,
            text: "the pattern cannot be played: track 0 has a step shorter than 1/1024 of a beat"
                .to_owned(),
        };
        assert_eq!(problem, Some(expected));
        Ok(())
    }

    #[test]
    fn what_moves_a_track_against_the_others() -> TestResult {
        let base = four_tracks();
        let plain = Layout::of(&base);
        let own_model = with_first_own_tempo(&base, 80)?;
        let own = Layout::of(&own_model);

        // The master tempo, with no own-tempo track: nothing to be out of step with.
        let mut faster = base.clone();
        faster.bpm = Tempo::new(120)?;
        assert!(!plain.shifts_alignment(&Layout::of(&faster)));
        // With one, it moves it.
        let mut faster = own_model.clone();
        faster.bpm = Tempo::new(120)?;
        assert!(own.shifts_alignment(&Layout::of(&faster)));
        // An own tempo that appears, changes or goes away, on a track that stays.
        assert!(plain.shifts_alignment(&own));
        assert!(own.shifts_alignment(&Layout::of(&with_first_own_tempo(&base, 90)?)));
        assert!(own.shifts_alignment(&plain));
        // Nothing changed.
        assert!(!own.shifts_alignment(&own));
        // A new track with an own tempo moves; one without does not; a track that leaves does not.
        let mut added = own_model.clone();
        added.add_row();
        assert!(!own.shifts_alignment(&Layout::of(&added)));
        added.set_own_bpm(4, Some(Tempo::new(70)?));
        assert!(own.shifts_alignment(&Layout::of(&added)));
        let mut removed = own_model;
        removed.remove_row(2);
        assert!(!own.shifts_alignment(&Layout::of(&removed)));
        Ok(())
    }

    #[test]
    fn a_reorder_is_not_a_shift_of_the_alignment_but_is_a_new_layout() -> TestResult {
        let mut model = four_tracks();
        model.set_own_bpm(1, Some(Tempo::new(80)?));
        let before = Layout::of(&model);
        for (from, to) in [(0, 3), (3, 0), (1, 2), (2, 1)] {
            let mut moved = model.clone();
            moved.move_row(from, to);
            let after = Layout::of(&moved);
            assert!(!before.shifts_alignment(&after), "{from} to {to}");
            assert_ne!(before, after, "{from} to {to}");
            assert!(!after.shifts_alignment(&before), "{to} to {from}");
        }
        Ok(())
    }
}
