//! Tests of what is heard when a pattern plays.

use proptest::prelude::*;
use std::collections::BTreeSet;
use std::sync::Arc;

use syzygy_engine::{Beats, Pattern, Step, StepDuration, Tempo, frame_at};

use super::test_support::{
    TestResult, arrangement_of, assert_all_close, frames_of, impulse_arrangement, impulses,
    pattern, playing, rate, render, sequencer, sound, specs, track,
};
use super::voice::gain;
use super::{MAX_TRACKS, Sequencer};
use crate::arrangement::{Arrangement, TrackId};
use crate::eq::EqSettings;
use crate::sound::SoundSet;
use crate::strip::StripSettings;
use crate::transport::Transport;

/// The heights of impulses found by [`impulses`].
fn heights(found: &[(usize, f32)]) -> Vec<f32> {
    found.iter().map(|&(_, height)| height).collect()
}

#[test]
fn four_on_the_floor() -> TestResult {
    let quarters = pattern(vec![track("X", StepDuration::QUARTER)?]);
    let mut sequencer = sequencer(48_000, 120, quarters)?;
    sequencer.play();
    let out = render(&mut sequencer, 96_000);
    assert_eq!(frames_of(&out), [0, 24_000, 48_000, 72_000]);
    Ok(())
}

#[test]
fn dynamics_set_the_height() -> TestResult {
    let quarters = pattern(vec![track("Xxg.", StepDuration::QUARTER)?]);
    let mut sequencer = sequencer(48_000, 120, quarters)?;
    sequencer.play();
    let found = impulses(&render(&mut sequencer, 96_000));
    let frames: Vec<usize> = found.iter().map(|&(frame, _)| frame).collect();
    assert_eq!(frames, [0, 24_000, 48_000]);
    assert_all_close(&heights(&found), &[1.0, 0.55, 0.2], 1e-6);
    Ok(())
}

#[test]
fn silent_until_played_and_after_stop() -> TestResult {
    let quarters = pattern(vec![track("X", StepDuration::QUARTER)?]);
    let mut sequencer = sequencer(48_000, 120, quarters)?;
    assert_eq!(sequencer.transport(), Transport::Stopped);
    assert_eq!(
        frames_of(&render(&mut sequencer, 50_000)),
        Vec::<usize>::new()
    );

    sequencer.play();
    assert_eq!(sequencer.transport(), Transport::Playing);
    assert_eq!(frames_of(&render(&mut sequencer, 30_000)), [0, 24_000]);

    sequencer.stop();
    assert_eq!(sequencer.transport(), Transport::Stopped);
    assert_eq!(
        frames_of(&render(&mut sequencer, 100_000)),
        Vec::<usize>::new()
    );
    Ok(())
}

#[test]
fn long_sounds_continue_across_blocks() -> TestResult {
    let mut sequencer = Sequencer::new(48_000, Tempo::new(120)?);
    let quarters = pattern(vec![track("X", StepDuration::QUARTER)?]);
    let long = arrangement_of(quarters, &[1.0, 0.5, 0.25])?;
    let _ = sequencer.set_arrangement(long);
    sequencer.play();
    // The block boundary falls inside the second stroke's sound.
    let _ = render(&mut sequencer, 24_001);
    let tail = render(&mut sequencer, 5);
    assert_eq!(tail, [0.5, 0.25, 0.0, 0.0, 0.0]);
    Ok(())
}

#[test]
fn each_track_plays_its_own_sound() -> TestResult {
    // The first track hits on beats 0 and 2, the second on beat 1.
    let pattern = pattern(vec![
        track("X.", StepDuration::QUARTER)?,
        track(".X", StepDuration::QUARTER)?,
    ]);
    let arrangement = Arrangement::new(pattern, vec![sound(vec![1.0]), sound(vec![0.5])])?;
    let mut sequencer = Sequencer::new(48_000, Tempo::new(120)?);
    let _ = sequencer.set_arrangement(arrangement);
    sequencer.play();
    let found = impulses(&render(&mut sequencer, 60_000));
    let frames: Vec<usize> = found.iter().map(|&(frame, _)| frame).collect();
    assert_eq!(frames, [0, 24_000, 48_000]);
    assert_all_close(&heights(&found), &[1.0, 0.5, 1.0], 1e-6);
    Ok(())
}

#[test]
fn each_strength_plays_its_own_sound() -> TestResult {
    // The click is one frame later in each harder sound, to tell them apart.
    let sounds = SoundSet::new(
        sound(vec![1.0]),
        sound(vec![0.0, 1.0]),
        sound(vec![0.0, 0.0, 1.0]),
    );
    let mut sequencer = playing(sounds, "gxX.")?;
    // A quarter note lasts 24,000 frames.
    assert_eq!(
        impulses(&render(&mut sequencer, 96_000)),
        [
            (0, gain(Step::Ghost)),
            (24_001, gain(Step::Stroke)),
            (48_002, gain(Step::Accent)),
        ]
    );
    Ok(())
}

fn step_choice(index: usize) -> Result<StepDuration, TestCaseError> {
    [
        StepDuration::QUARTER,
        StepDuration::EIGHTH,
        StepDuration::EIGHTH_TRIPLET,
        StepDuration::SIXTEENTH,
        StepDuration::tuplet(5, 4)?,
        StepDuration::tuplet(3, 2)?,
    ]
    .get(index)
    .copied()
    .ok_or(TestCaseError::fail("no such step"))
}

fn random_pattern(specs: &[(String, usize)]) -> Result<Pattern, TestCaseError> {
    let mut tracks = Vec::new();
    for (text, step) in specs {
        tracks.push(track(text, step_choice(*step)?)?);
    }
    Ok(pattern(tracks))
}

proptest! {
    #[test]
    fn block_size_does_not_matter(
        specs in specs(),
        bpm in Tempo::MIN_BPM..=Tempo::MAX_BPM,
        rate in rate(),
        blocks in prop::collection::vec(1..3_000_usize, 1..12),
    ) {
        let total: usize = blocks.iter().sum();
        let mut whole = sequencer(rate, bpm, random_pattern(&specs)?)?;
        whole.play();
        let expected = render(&mut whole, total);

        let mut split = sequencer(rate, bpm, random_pattern(&specs)?)?;
        split.play();
        let mut actual = Vec::new();
        for size in blocks {
            actual.extend(render(&mut split, size));
        }
        prop_assert_eq!(actual, expected);
    }

    #[test]
    fn sounds_where_the_engine_says(
        specs in specs(),
        bpm in Tempo::MIN_BPM..=Tempo::MAX_BPM,
        rate in rate(),
        span in 1..60_000_usize,
    ) {
        let pattern = random_pattern(&specs)?;
        let tempo = Tempo::new(bpm)?;
        let end = Beats::new(
            u64::try_from(span)? * u64::from(bpm),
            60 * u64::from(rate),
        );
        let mut expected = BTreeSet::new();
        for event in pattern.events(Beats::from_integer(0), end) {
            let frame = frame_at(event.time, tempo, rate)
                .ok_or(TestCaseError::fail("frame overflow"))?;
            // Rounding can push a stroke just before the end onto the end itself.
            if frame < u64::try_from(span)? {
                expected.insert(usize::try_from(frame)?);
            }
        }

        let mut sequencer = sequencer(rate, bpm, pattern)?;
        sequencer.play();
        let actual: BTreeSet<usize> = frames_of(&render(&mut sequencer, span)).into_iter().collect();
        prop_assert_eq!(actual, expected);
    }
}

/// One of the things that can happen to a running sequencer.
#[derive(Debug, Clone)]
enum Action {
    Play,
    Stop,
    Tempo(u16),
    /// A new arrangement: per track a cell, strokes, beats, an optional own tempo.
    Swap(Vec<(String, u64, u64, Option<u16>)>),
    Render(usize),
}

fn action() -> impl Strategy<Value = Action> {
    let cell = prop::collection::vec(prop::sample::select(vec!['.', 'g', 'x', 'X']), 1..=32)
        .prop_map(|chars| chars.into_iter().collect::<String>());
    let track = (cell, 1..=32_u64, 1..=32_u64, prop::option::of(20..=400_u16));
    prop_oneof![
        Just(Action::Play),
        Just(Action::Stop),
        (20..=400_u16).prop_map(Action::Tempo),
        prop::collection::vec(track, 0..=MAX_TRACKS + 2).prop_map(Action::Swap),
        (1..5_000_usize).prop_map(Action::Render),
    ]
}

/// The arrangement the app would build for `master`: own-tempo steps converted and flagged.
fn app_arrangement(
    spec: &[(String, u64, u64, Option<u16>)],
    master: Tempo,
) -> Result<Arrangement, TestCaseError> {
    let mut tracks = Vec::new();
    let mut own_flags = Vec::new();
    for (text, strokes, beats, own) in spec {
        let plain = StepDuration::tuplet(*strokes, *beats)?;
        let step = match own {
            Some(bpm) => plain
                .at_tempo(Tempo::new(*bpm)?, master)
                .ok_or(TestCaseError::fail("overflow"))?,
            None => plain,
        };
        tracks.push(track(text, step)?);
        own_flags.push(own.map(Tempo::new).transpose()?);
    }
    Ok(impulse_arrangement(pattern(tracks))?.with_own_tempo_tracks(master, own_flags))
}

proptest! {
    /// Nothing the UI can send, in any order, panics or makes a sample that is not finite.
    #[test]
    fn random_commands_never_panic_and_stay_finite(
        actions in prop::collection::vec(action(), 1..30),
        rate in prop_oneof![Just(8_000_u32), Just(44_100), Just(48_000), Just(192_000)],
    ) {
        let mut master = Tempo::new(100)?;
        let mut sequencer = Sequencer::new(rate, master);
        for action in actions {
            match action {
                Action::Play => sequencer.play(),
                Action::Stop => sequencer.stop(),
                Action::Tempo(bpm) => {
                    master = Tempo::new(bpm)?;
                    sequencer.set_tempo(master);
                }
                Action::Swap(spec) => {
                    let arrangement = app_arrangement(&spec, master)?;
                    let _ = sequencer.set_arrangement(arrangement);
                }
                Action::Render(frames) => {
                    let out = render(&mut sequencer, frames);
                    prop_assert!(out.iter().all(|s| s.is_finite()));
                    prop_assert!(sequencer.position_beats_f64().is_finite());
                    prop_assert!(sequencer.track_position_beats_f64(0).is_finite());
                }
            }
        }
    }

    /// A track with its own tempo plays exactly where its own clock says,
    /// however the master tempo is changed in between: no stroke is
    /// dropped, doubled or moved.
    #[test]
    fn own_tempo_strokes_sit_on_their_own_clock(
        own_bpm in 20..=400_u16,
        strokes in 1..=32_u64,
        beats in 1..=32_u64,
        rate in prop_oneof![Just(8_000_u32), Just(44_100), Just(48_000)],
        changes in prop::collection::vec((1..3_000_usize, 20..=400_u16), 0..6),
    ) {
        let plain = StepDuration::tuplet(strokes, beats)?;
        let own = Tempo::new(own_bpm)?;
        let spec = [("X".to_owned(), strokes, beats, Some(own_bpm))];
        let mut master = Tempo::new(120)?;
        let mut sequencer = Sequencer::new(rate, master);
        let _ = sequencer.set_arrangement(app_arrangement(&spec, master)?);
        sequencer.play();
        let mut out = Vec::new();
        for (frames, bpm) in &changes {
            out.extend(render(&mut sequencer, *frames));
            master = Tempo::new(*bpm)?;
            let _ = sequencer.set_arrangement(app_arrangement(&spec, master)?);
            sequencer.set_tempo(master);
        }
        out.extend(render(&mut sequencer, 3_000));
        let mut expected = BTreeSet::new();
        for k in 0..u64::try_from(out.len())? {
            let time = plain.beats() * Beats::from_integer(k);
            let frame = frame_at(time, own, rate).ok_or(TestCaseError::fail("overflow"))?;
            if frame >= u64::try_from(out.len())? {
                break;
            }
            expected.insert(usize::try_from(frame)?);
        }
        let actual: BTreeSet<usize> = frames_of(&out).into_iter().collect();
        prop_assert_eq!(actual, expected);
    }
}

#[test]
fn a_new_track_starts_at_its_volume_and_the_others_are_not_disturbed() -> TestResult {
    let long = sound(vec![0.1; 100_000]);
    let both = |gains: &[f32], ids: &[u64]| -> Result<Arrangement, TestCaseError> {
        let mut tracks = Vec::new();
        for _ in ids {
            tracks.push((track("X", StepDuration::QUARTER)?, Arc::clone(&long)));
        }
        let strips = gains
            .iter()
            .map(|&gain| StripSettings::new(gain, EqSettings::FLAT))
            .collect();
        Ok(Arrangement::from_tracks(tracks)?
            .with_track_ids(ids.iter().map(|&id| TrackId(id)).collect())
            .with_strips(strips))
    };
    let mut sequencer = Sequencer::new(1_000, Tempo::new(120)?);
    let _ = sequencer.set_arrangement(both(&[0.5], &[1])?);
    sequencer.play();
    let _ = render(&mut sequencer, 10);
    // A second track is added, and sounds at once at its 0.25.
    let _ = sequencer.set_arrangement(both(&[0.5, 0.25], &[1, 2])?);
    let out = render(&mut sequencer, 100);
    // The new track's first stroke is on the next quarter, so only the old voice sounds.
    assert!(out.iter().all(|sample| (sample - 0.05).abs() < 1e-6));
    Ok(())
}
