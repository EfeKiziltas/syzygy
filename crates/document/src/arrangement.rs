//! A pattern as the audio plays it: its tracks and their timing, with a sound for each.

use std::path::{Path, PathBuf};

use syzygy_audio::{
    Arrangement, ArrangementError, Design, Sound, SoundSet, StripSettings, TrackId,
};
use syzygy_engine::{Pattern, Tempo};

use crate::instrument::Voice;
use crate::model::{Model, StripChoice, TrackRow};
use crate::sound_library::SoundLibrary;

/// Everything of the model that goes into the arrangement besides the sounds and strips.
///
/// Comparing layouts can flag a tempo edit that might affect alignment
/// ([`shifts_alignment`](Self::shifts_alignment)). Only playback knows the phase.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    /// The tracks as the audio plays them, in master beats.
    pattern: Pattern,
    /// The name of each track, which the audio keeps its clock and its sound under.
    ids: Vec<TrackId>,
    /// The own tempo of each track, if it has one.
    own_tempos: Vec<Option<Tempo>>,
    /// The master tempo the steps of the own-tempo tracks were converted for;
    /// `None` when no track has an own tempo, as nothing then depends on it.
    converted_for: Option<Tempo>,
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

    /// The score in master beats, with rows in playback order.
    #[must_use]
    pub const fn pattern(&self) -> &Pattern {
        &self.pattern
    }

    /// Whether accepting the new arrangement calls for another reading
    /// of the track clocks, even if the master tempo is still pending.
    #[must_use]
    pub fn changes_clocks(&self, now: &Self) -> bool {
        // The same length in master beats can mean different local grids.
        self.ids != now.ids
            || self.own_tempos != now.own_tempos
            || self.converted_for != now.converted_for
            || now
                .pattern
                .tracks
                .iter()
                .zip(&self.pattern.tracks)
                .zip(&now.own_tempos)
                .any(|((new, old), own)| {
                    // A different repeat can turn a whole-cycle offset
                    // into a partial one on an independent clock.
                    new.step.beats() != old.step.beats()
                        || new.cell.len() != old.cell.len()
                        || (own.is_some() && new.step.period() != old.step.period())
                })
    }

    /// Whether any track has an own tempo.
    #[must_use]
    pub fn has_own_tempo(&self) -> bool {
        self.converted_for.is_some()
    }

    /// A conservative prediction that a tempo edit could affect alignment.
    /// Enabling an own tempo at the same rate or rejoining the master can
    /// return true even when the tracks line up. This checks tempo settings
    /// alone. For the audible result, use the player's `TrackPosition::shifted`.
    #[must_use]
    pub fn shifts_alignment(&self, later: &Self) -> bool {
        let master_moved = later.has_own_tempo() && self.converted_for != later.converted_for;
        master_moved || self.changes_track_tempo(later)
    }

    /// The track part of an alignment change. The output accepts this
    /// arrangement and the master tempo as separate commands.
    #[must_use]
    pub fn changes_track_tempo(&self, later: &Self) -> bool {
        later.ids.iter().zip(&later.own_tempos).any(|(id, own)| {
            match self.ids.iter().position(|before| before == id) {
                Some(index) => self.own_tempos.get(index) != Some(own),
                None => own.is_some(),
            }
        })
    }
}

/// The tracks as they are played: when, and with which sounds.
///
/// It is compared as a whole to tell whether the audio needs another arrangement. So
/// what an arrangement is made of belongs here, and only what can be changed while
/// it plays has a place of its own in a [`Snapshot`].
#[derive(Debug, Clone, PartialEq)]
pub struct Tracks {
    /// The tracks and their timing.
    layout: Layout,
    /// What each track sounds like, with what stands in while that is a file
    /// that cannot be loaded.
    voices: Vec<(Voice, Design)>,
}

impl Tracks {
    /// The timing used to build these voices.
    #[must_use]
    pub const fn layout(&self) -> &Layout {
        &self.layout
    }

    pub(crate) fn voices(&self) -> &[(Voice, Design)] {
        &self.voices
    }

    /// Whether these tracks can keep the arrangement already playing.
    #[must_use]
    pub fn same_playback(&self, other: &Self) -> bool {
        let Self { layout, voices } = self;
        let Layout {
            pattern,
            ids,
            own_tempos,
            converted_for,
        } = layout;
        *ids == other.layout.ids
            && *own_tempos == other.layout.own_tempos
            && *converted_for == other.layout.converted_for
            && pattern.same_score(&other.layout.pattern)
            && *voices == other.voices
    }
}

/// What a pattern asks of the audio at one moment: all of it that reaches the sound.
/// An arrangement is built from this alone.
#[derive(Debug, Clone)]
pub struct Snapshot {
    /// The tracks, which take an arrangement to change.
    tracks: Tracks,
    /// Whether each track is heard: not muted, nor silent beside a soloed one.
    heard: Vec<bool>,
    /// The master tempo.
    bpm: Tempo,
    /// The master volume and equalizer.
    master: StripChoice,
    /// The strip of each track as the audio plays it, so a mute or a solo
    /// somewhere else changes it too.
    strips: Vec<StripSettings>,
}

/// The parts of a snapshot sent to the player. Borrow the ordered tracks
/// and strips together so neither can be changed under an existing snapshot.
pub struct Playback<'a> {
    /// What has to be replaced as one arrangement.
    pub tracks: &'a Tracks,
    /// The master tempo.
    pub bpm: Tempo,
    /// The master volume and equalizer.
    pub master: StripChoice,
    /// Mixer settings in track order.
    pub strips: &'a [StripSettings],
}

/// A caller can construct a design with NaN, even though the editor and
/// files cannot. Such a key would reject every worker reply. Apply the
/// synthesiser's knob limits only when the key cannot match itself.
fn playback_voice(row: &TrackRow) -> (Voice, Design) {
    let design = row.stand_in();
    if design.eq(&design) {
        return (row.voice(), design);
    }
    let playable = design.settled();
    let voice = match row.voice() {
        Voice::Own(_) => Voice::Own(playable),
        file @ Voice::File(_) => file,
    };
    (voice, playable)
}

impl Snapshot {
    /// The current strip for a track still playing at its previously
    /// accepted index. A move preserves its identity, removal silences it.
    #[must_use]
    pub fn strip_for(&self, accepted: &Tracks, index: usize) -> Option<StripSettings> {
        let id = accepted.layout.ids.get(index)?;
        let place = self
            .tracks
            .layout
            .ids
            .iter()
            .position(|current| current == id)?;
        self.strips.get(place).copied()
    }

    /// Playback uses the mixed strips. WAV preparation also needs the
    /// separate mute and solo decisions, even when gain is zero.
    #[must_use]
    pub fn playback(&self) -> Playback<'_> {
        let Self {
            tracks,
            heard: _,
            bpm,
            master,
            strips,
        } = self;
        Playback {
            tracks,
            bpm: *bpm,
            master: *master,
            strips,
        }
    }

    /// What `model` asks for now.
    #[must_use]
    pub fn of(model: &Model) -> Self {
        let (heard, strips) = model.mix().unzip();
        Self {
            tracks: Tracks {
                layout: Layout::of(model),
                voices: model.rows.iter().map(playback_voice).collect(),
            },
            heard,
            bpm: model.bpm,
            master: model.master,
            strips,
        }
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

/// Playback prepares every track in case it is unmuted. A WAV only needs
/// audible sounds and must stop at the first one it cannot load.
enum Destination<'a> {
    Playback(&'a mut Vec<Problem>),
    Wav,
}

impl Destination<'_> {
    fn missing(&mut self, path: &Path, text: String) -> Result<(), Problem> {
        let problem = || Problem {
            file: Some(path.to_owned()),
            text,
        };
        match self {
            Self::Wav => Err(problem()),
            Self::Playback(problems) => {
                // Report a missing file once even when several tracks use it.
                if problems
                    .iter()
                    .all(|known| known.file.as_deref() != Some(path))
                {
                    problems.push(problem());
                }
                Ok(())
            }
        }
    }
}

/// What `wanted` asks for, with the sound of every track at `sample_rate`: its
/// tracks and their timing, and the strip, the name and the own tempo of each.
///
/// A sound file that cannot be loaded is replaced by the synthesised sound
/// of the track (see [`TrackRow::stand_in`](crate::model::TrackRow::stand_in)),
/// so playback always works. Each such problem is also returned as a sentence.
///
/// A model cannot make a step the audio refuses, so building does not fail
/// there; if it ever did, the problem is returned as a sentence next to a
/// silent arrangement, for a notice, instead of being hidden.
#[must_use]
pub fn arrange(
    wanted: &Snapshot,
    library: &mut SoundLibrary,
    sample_rate: u32,
) -> (Arrangement, Vec<Problem>) {
    let mut problems = Vec::new();
    let arrangement = build(
        wanted,
        library,
        sample_rate,
        Destination::Playback(&mut problems),
    )
    .unwrap_or_else(|problem| {
        problems.push(problem);
        Arrangement::default()
    });
    (arrangement, problems)
}

/// A track that is not heard keeps its timing but gets an empty sound.
/// It requires no file or synthesis and adds nothing to the WAV's ring-out.
pub(crate) fn for_wav(
    wanted: &Snapshot,
    library: &mut SoundLibrary,
    sample_rate: u32,
) -> Result<Arrangement, Problem> {
    build(wanted, library, sample_rate, Destination::Wav)
}

fn build(
    wanted: &Snapshot,
    library: &mut SoundLibrary,
    sample_rate: u32,
    mut destination: Destination<'_>,
) -> Result<Arrangement, Problem> {
    let wav = matches!(destination, Destination::Wav);
    let Tracks { layout, voices } = &wanted.tracks;
    let count = layout.pattern.tracks.len();
    // Check the parallel collections before any zip could silently drop a track.
    if [
        voices.len(),
        wanted.heard.len(),
        wanted.strips.len(),
        layout.ids.len(),
        layout.own_tempos.len(),
    ]
    .into_iter()
    .any(|length| length != count)
    {
        return Err(Problem {
            file: None,
            text: "the pattern cannot be played: the track counts disagree".to_owned(),
        });
    }
    let voices = voices.iter().zip(&wanted.heard);
    let mut tracks = Vec::with_capacity(count);
    for (track, ((voice, stand_in), heard)) in layout.pattern.tracks.iter().zip(voices) {
        let sound = if wav && !heard {
            SoundSet::from(Sound::from([]))
        } else {
            match library.resolve(voice, sample_rate, wav) {
                Ok(sound) => sound,
                Err((path, text)) => {
                    destination.missing(path, text)?;
                    library.own(*stand_in, sample_rate)
                }
            }
        };
        tracks.push((track.clone(), sound));
    }
    let arrangement = Arrangement::from_tracks(tracks)
        .map_err(|error| Problem {
            file: None,
            text: describe(&error),
        })?
        .with_strips(wanted.strips.clone())
        .with_track_ids(layout.ids.clone());
    // Changing the master tempo must not move independent tracks.
    Ok(match layout.converted_for {
        Some(master) => arrangement.with_own_tempo_tracks(master, layout.own_tempos.clone()),
        None => arrangement,
    })
}

/// The sentence for a pattern the audio cannot play.
fn describe(error: &ArrangementError) -> String {
    format!("the pattern cannot be played: {error}")
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use syzygy_engine::StepDuration;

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
    fn a_snapshot_keeps_its_order_and_mix_through_later_edits() -> TestResult {
        let mut model = with_first_own_tempo(&four_tracks(), 81)?;
        let first = model.rows.first_mut().ok_or("track")?;
        let id = TrackId(first.id.get());
        first.muted = true;
        let wanted = Snapshot::of(&model);
        model.move_row(0, 1);
        model.set_own_bpm(1, None);
        model.rows.get_mut(1).ok_or("moved track")?.muted = false;
        let edited = Snapshot::of(&model);
        let mut library = SoundLibrary::new();
        for (snapshot, index, own) in [(&wanted, 0, true), (&edited, 1, false)] {
            let view = snapshot.playback();
            let (mix, problems) = arrange(snapshot, &mut library, RATE);
            assert_eq!(problems, []);
            assert_eq!(mix.track_id(index), id);
            assert_eq!(mix.pattern(), view.tracks.layout().pattern());
            assert_eq!(view.tracks.layout().has_own_tempo(), own);
            assert_eq!(view.strips.get(index), Some(&mix.strip(index)));
        }
        assert!(wanted.playback().strips.first().ok_or("old strip")?.gain() < f32::EPSILON);
        assert!(edited.playback().strips.get(1).ok_or("new strip")?.gain() > 0.0);
        Ok(())
    }

    #[test]
    fn an_inconsistent_snapshot_reports_an_error_before_resolving_sounds() -> TestResult {
        let mut library = SoundLibrary::new();
        let wanted = Snapshot::of(&four_tracks());
        let faults: [fn(&mut Snapshot); 6] = [
            |s| s.heard.clear(),
            |s| s.tracks.voices.clear(),
            |s| s.strips.clear(),
            |s| s.tracks.layout.own_tempos.clear(),
            |s| s.tracks.layout.ids.clear(),
            |s| s.heard.push(true),
        ];
        for break_one in faults {
            let mut broken = wanted.clone();
            break_one(&mut broken);
            let (arrangement, problems) = arrange(&broken, &mut library, RATE);
            let problem = for_wav(&broken, &mut library, RATE)
                .err()
                .ok_or("accepted incomplete tracks")?;
            assert!(problem.text.contains("track counts"));
            assert_eq!(problems, [problem]);
            assert_eq!(arrangement, Arrangement::default());
        }
        let (valid, problems) = arrange(&wanted, &mut library, RATE);
        assert_eq!(problems, []);
        assert_eq!(valid.pattern().tracks.len(), 4);
        Ok(())
    }

    #[test]
    fn only_midi_notes_can_differ_in_the_same_playback() -> TestResult {
        use syzygy_engine::{Articulation, PercussionKey, Track};
        fn first(tracks: &mut Tracks) -> Result<&mut Track, &'static str> {
            tracks.layout.pattern.tracks.first_mut().ok_or("no ride")
        }
        let model = crate::fixtures::shared_ride(2)?;
        let original = Snapshot::of(&model).tracks;
        let mut changed = model.clone();
        let before = model.made_of(0).ok_or("no ride")?;
        let mut after = (*before).clone();
        after.sounds.get_mut(0).key = PercussionKey::new(47).ok_or("bad note")?;
        changed.edit_instrument(0, &before, &after);
        let other = Snapshot::of(&changed).tracks;
        assert_ne!(original, other);
        assert!(original.same_playback(&other));
        // Keep the new key while varying one more thing at a time.
        let differs = |edit: fn(&mut Tracks)| {
            let mut tracks = other.clone();
            edit(&mut tracks);
            assert!(!original.same_playback(&tracks));
        };
        differs(|t| t.layout.ids.reverse());
        let mut own_tempo = other.clone();
        *own_tempo.layout.own_tempos.first_mut().ok_or("no tempo")? = Some(model.bpm);
        assert!(!original.same_playback(&own_tempo));
        differs(|t| t.layout.converted_for = Some(Tempo::clamped(120)));
        differs(|t| t.voices.reverse());
        differs(|t| {
            t.layout.pattern.tracks.pop();
        });
        let mut stroke = other.clone();
        let track = first(&mut stroke)?;
        track.part = track
            .part
            .clone()
            .with_articulation(Some(Articulation::RideBell));
        assert!(!original.same_playback(&stroke));
        let mut grid = other.clone();
        first(&mut grid)?.step = StepDuration::QUARTER;
        assert!(!original.same_playback(&grid));
        let mut hit = other.clone();
        first(&mut hit)?.cell = "X..xg".parse()?;
        assert!(!original.same_playback(&hit));
        let mut name = other;
        let part = &mut first(&mut name)?.part;
        *part =
            syzygy_engine::Part::new("Cymbal", part.key()).with_articulation(part.articulation());
        assert!(!original.same_playback(&name));
        Ok(())
    }

    #[test]
    fn the_arrangement_names_tracks_by_their_row_and_not_their_place() {
        let mut model = four_tracks();
        let mut library = SoundLibrary::new();
        let (before, _) = arrange(&Snapshot::of(&model), &mut library, RATE);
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
        let (after, _) = arrange(&Snapshot::of(&model), &mut library, RATE);
        // The third track is the second now, and still has its name.
        assert_eq!(after.track_id(1), before.track_id(2));
        assert_eq!(after.track_id(2), before.track_id(3));
    }

    #[test]
    fn only_the_heard_tracks_need_sounds_even_at_an_independent_tempo() -> TestResult {
        use crate::model::SoundChoice;

        let dir = tempfile::tempdir()?;
        let missing = dir.path().join("ride.wav");
        let mut model = with_first_own_tempo(&four_tracks(), 80)?;
        model.set_sound(0, SoundChoice::file(missing.clone()));
        crate::fixtures::row_mut(&mut model, 0)?.muted = true;
        let wanted = Snapshot::of(&model);
        let mut library = SoundLibrary::new();

        let wav = for_wav(&wanted, &mut library, RATE).map_err(crate::exports::Refusal::Sound)?;
        assert_eq!(library.reads(), 0);
        assert_eq!(wav.sound(0).ok_or("muted track missing")?.frames(), 0);
        assert_eq!(wav.pattern(), &wanted.tracks.layout.pattern);

        // Once heard, the same missing file stops a WAV but allows playback.
        crate::fixtures::row_mut(&mut model, 0)?.muted = false;
        let wanted = Snapshot::of(&model);
        let refusal = for_wav(&wanted, &mut library, RATE)
            .err()
            .ok_or("expected refusal")?;
        assert_eq!(library.reads(), 1);
        let (playing, problems) = arrange(&wanted, &mut library, RATE);
        assert!(playing.sound(0).ok_or("no stand-in")?.frames() > 0);
        assert_eq!(refusal.file.as_deref(), Some(missing.as_path()));
        assert_eq!(problems, [refusal]);
        Ok(())
    }

    #[test]
    fn a_pattern_the_audio_cannot_play_is_reported_not_hidden() -> TestResult {
        let mut wanted = Snapshot::of(&four_tracks());
        wanted
            .tracks
            .layout
            .pattern
            .tracks
            .first_mut()
            .ok_or("no track")?
            .step = StepDuration::new(1, 2_000_000)?;
        let mut library = SoundLibrary::new();
        let (arrangement, problems) = arrange(&wanted, &mut library, RATE);
        assert_eq!(arrangement, Arrangement::default());
        let expected = Problem {
            file: None,
            text: "the pattern cannot be played: track 0 has a step shorter than 1/1024 of a beat"
                .to_owned(),
        };
        assert_eq!(
            for_wav(&wanted, &mut library, RATE).as_ref(),
            Err(&expected)
        );
        assert_eq!(problems, [expected]);
        Ok(())
    }

    #[test]
    fn clock_changes_compare_rows_in_order_even_on_matching_grids() {
        let mut model = four_tracks();
        model.rows.truncate(2);
        model.set_notation(0, "Xx");
        model.set_notation(1, "Xx");
        let before = Layout::of(&model);
        model.move_row(0, 1);
        let moved = Layout::of(&model);
        assert!(before.changes_clocks(&moved));
        assert!(!before.shifts_alignment(&moved));
        model.set_own_bpm(0, Some(model.bpm));
        let own = Layout::of(&model);
        model.set_own_bpm(0, None);
        model.set_own_bpm(1, Some(model.bpm));
        let other = Layout::of(&model);
        assert_eq!(own.pattern(), other.pattern());
        assert!(own.changes_clocks(&other));
        model.cycle_step(1, 1);
        assert!(!other.changes_clocks(&Layout::of(&model)));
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

    #[test]
    fn the_mix_keeps_solo_and_mute_distinct_from_zero_volume() -> TestResult {
        let mut model = four_tracks();
        let zero = crate::fixtures::row_mut(&mut model, 0)?;
        zero.solo = true;
        zero.strip.volume = crate::volume::Volume::clamped(0);
        let muted = crate::fixtures::row_mut(&mut model, 1)?;
        muted.solo = true;
        muted.muted = true;
        muted.strip.set_eq(3, -2, 1);
        let expected_eq = muted.strip.to_settings().eq();
        let snapshot = Snapshot::of(&model);
        assert_eq!(snapshot.heard, [true, false, false, false]);
        assert_eq!(snapshot.strips.len(), model.rows.len());
        assert!(
            snapshot
                .strips
                .iter()
                .all(|strip| strip.gain() < f32::EPSILON)
        );
        assert_eq!(
            snapshot
                .strips
                .get(1)
                .copied()
                .ok_or("no second strip")?
                .eq(),
            expected_eq
        );
        Ok(())
    }
}
