//! Tests of when a stroke falls, whatever changes meanwhile.

use proptest::prelude::*;
use std::collections::BTreeSet;

use syzygy_engine::{Beats, StepDuration, Tempo, frame_at};

use super::test_support::{
    TestResult, assert_all_close, frames_of, impulse_arrangement, impulses, pattern, render,
    sample_at, sequencer, track,
};
use super::{MAX_TRACKS, Sequencer};
use crate::arrangement::{Arrangement, TrackId};
use crate::eq::EqSettings;
use crate::strip::StripSettings;
use crate::transport::Transport;

#[test]
fn polyrhythm_lands_on_the_exact_frames() -> TestResult {
    let tempo = Tempo::new(120)?;
    let quarter = track("X", StepDuration::QUARTER)?;
    let five_in_four = track("X", StepDuration::tuplet(5, 4)?)?;
    let mut sequencer = sequencer(48_000, 120, pattern(vec![quarter, five_in_four]))?;
    sequencer.play();
    let out = render(&mut sequencer, 4 * 24_000 + 1);

    let mut expected = BTreeSet::new();
    for beat in 0..=4 {
        expected.insert(frame_at(Beats::from_integer(beat), tempo, 48_000));
    }
    for stroke in 0..=5 {
        expected.insert(frame_at(Beats::new(4 * stroke, 5), tempo, 48_000));
    }
    let expected: Vec<usize> = expected
        .into_iter()
        .flatten()
        .map(usize::try_from)
        .collect::<Result<_, _>>()?;
    assert_eq!(frames_of(&out), expected);

    // Both tracks hit together on beat 0 and beat 4; the sum is not clipped.
    assert_all_close(
        &[sample_at(&out, 0), sample_at(&out, 96_000)],
        &[2.0, 2.0],
        1e-6,
    );
    Ok(())
}

#[test]
fn set_arrangement_returns_the_old_one_and_keeps_the_position() -> TestResult {
    let quarters = pattern(vec![track("X", StepDuration::QUARTER)?]);
    let eighths = impulse_arrangement(pattern(vec![track("X", StepDuration::EIGHTH)?]))?;
    let mut sequencer = sequencer(48_000, 120, quarters.clone())?;
    sequencer.play();
    // 30,000 frames is beat 1.25.
    let _ = render(&mut sequencer, 30_000);

    let old = sequencer.set_arrangement(eighths);
    assert_eq!(old.pattern(), &quarters);
    assert_eq!(sequencer.position(), Beats::new(5, 4));

    // The next eighth note after beat 1.25 is beat 1.5, then 2.0.
    let out = render(&mut sequencer, 30_000);
    assert_eq!(frames_of(&out), [6_000, 18_000]);
    Ok(())
}

#[test]
fn tempo_change_neither_doubles_nor_loses_strokes() -> TestResult {
    let quarters = pattern(vec![track("X", StepDuration::QUARTER)?]);
    let mut sequencer = sequencer(48_000, 120, quarters)?;
    sequencer.play();
    // 36,000 frames is beat 1.5 at 120 bpm; the strokes at 0 and 24,000 are done.
    let first = render(&mut sequencer, 36_000);
    assert_eq!(frames_of(&first), [0, 24_000]);

    sequencer.set_tempo(Tempo::new(60)?);
    assert_eq!(sequencer.position(), Beats::new(3, 2));
    // At 60 bpm a beat is 48,000 frames: beat 2 is 24,000 frames away, beat 3 is 72,000.
    let second = render(&mut sequencer, 80_000);
    assert_eq!(frames_of(&second), [24_000, 72_000]);
    Ok(())
}

#[test]
fn a_stroke_on_the_change_point_sounds_once() -> TestResult {
    let quarters = pattern(vec![track("X", StepDuration::QUARTER)?]);
    let mut sequencer = sequencer(48_000, 120, quarters)?;
    sequencer.play();
    // Beat 1 is exactly at frame 24,000, the first frame after this block.
    let first = render(&mut sequencer, 24_000);
    assert_eq!(frames_of(&first), [0]);

    sequencer.set_tempo(Tempo::new(240)?);
    let second = render(&mut sequencer, 24_000);
    assert_eq!(frames_of(&second), [0, 12_000]);
    Ok(())
}

#[test]
fn playback_stops_rather_than_wrapping_at_the_end_of_time() -> TestResult {
    let quarters = pattern(vec![track("X", StepDuration::QUARTER)?]);
    let mut sequencer = sequencer(48_000, 120, quarters)?;
    sequencer.play();
    // The frame counter is about to run out: the next block does not fit.
    sequencer.frames = u64::MAX - 2;
    let _ = render(&mut sequencer, 8);
    assert_eq!(sequencer.transport(), Transport::Stopped);
    Ok(())
}

#[test]
fn a_tempo_change_that_cannot_be_placed_exactly_stops_playback() -> TestResult {
    let quarters = pattern(vec![track("X", StepDuration::QUARTER)?]);
    let mut sequencer = sequencer(48_000, 120, quarters)?;
    sequencer.play();
    sequencer.frames = u64::MAX;
    sequencer.set_tempo(Tempo::new(60)?);
    assert_eq!(sequencer.transport(), Transport::Stopped);
    Ok(())
}

#[test]
fn position_follows_the_frames() -> TestResult {
    let mut sequencer = sequencer(48_000, 120, pattern(Vec::new()))?;
    sequencer.play();
    let _ = render(&mut sequencer, 24_000);
    assert_eq!(sequencer.position(), Beats::from_integer(1));
    assert!((sequencer.position_beats_f64() - 1.0).abs() < 1e-12);
    Ok(())
}

/// A master-tempo track (soft strokes, `x`) and a track with its own tempo
/// of 60 bpm (accents, `X`), the way the app converts them for `master`.
fn mixed_arrangement(master: u16) -> Result<Arrangement, TestCaseError> {
    mixed_arrangement_at(master, Tempo::new(60)?)
}

/// [`mixed_arrangement`] with the own-tempo track at `own`.
fn mixed_arrangement_at(master: u16, own: Tempo) -> Result<Arrangement, TestCaseError> {
    let own_step = StepDuration::QUARTER
        .at_tempo(own, Tempo::new(master)?)
        .ok_or(TestCaseError::fail("overflow"))?;
    let tracks = vec![track("x", StepDuration::QUARTER)?, track("X", own_step)?];
    Ok(impulse_arrangement(pattern(tracks))?
        .with_own_tempo_tracks(Tempo::new(master)?, vec![None, Some(own)]))
}

/// The frames at which the soft (master) and loud (own tempo) strokes land.
fn split_by_track(samples: &[f32]) -> (Vec<usize>, Vec<usize>) {
    let found = impulses(samples);
    let at = |loud: bool| {
        found
            .iter()
            .filter(|(_, height)| (*height > 0.9) == loud)
            .map(|&(frame, _)| frame)
            .collect()
    };
    (at(false), at(true))
}

/// The next step of a track with its own tempo is not found by master beats:
/// they pile up at the old and the new tempo alike, so the track would jump to
/// another step (and another place in its cell) whenever the tempo moves.
#[test]
fn a_track_with_its_own_tempo_does_not_notice_a_master_tempo_change() -> TestResult {
    for tempo_first in [false, true] {
        let mut sequencer = Sequencer::new(1_000, Tempo::new(60)?);
        let _ = sequencer.set_arrangement(mixed_arrangement(60)?);
        sequencer.play();
        // 10.5 seconds in: the own-tempo track (60 bpm) has played 10 strokes.
        let _ = render(&mut sequencer, 10_500);
        // What the app sends when the master tempo goes to 120.
        if tempo_first {
            sequencer.set_tempo(Tempo::new(120)?);
        }
        let _ = sequencer.set_arrangement(mixed_arrangement(120)?);
        if !tempo_first {
            sequencer.set_tempo(Tempo::new(120)?);
        }
        let (soft, loud) = split_by_track(&render(&mut sequencer, 3_000));
        // Still one stroke per second, on the seconds: 11, 12 and 13.
        assert_eq!(loud, [500, 1_500, 2_500], "tempo first: {tempo_first}");
        // The master track plays on in beats: 10.5 beats in, then a beat every half second.
        assert_eq!(
            soft,
            [250, 750, 1_250, 1_750, 2_250, 2_750],
            "tempo first: {tempo_first}"
        );
    }
    Ok(())
}

/// The same, for a tempo that is dragged: many changes in a row.
#[test]
fn dragging_the_master_tempo_leaves_an_own_tempo_track_on_the_clock() -> TestResult {
    let mut sequencer = Sequencer::new(1_000, Tempo::new(60)?);
    let _ = sequencer.set_arrangement(mixed_arrangement(60)?);
    sequencer.play();
    let mut loud_frames = Vec::new();
    let mut done = 0;
    for bpm in (60..=400_u16)
        .step_by(7)
        .chain((20..=400).rev().step_by(11))
    {
        let _ = sequencer.set_arrangement(mixed_arrangement(bpm)?);
        sequencer.set_tempo(Tempo::new(bpm)?);
        let (_, loud) = split_by_track(&render(&mut sequencer, 130));
        loud_frames.extend(loud.into_iter().map(|frame| frame + done));
        done += 130;
    }
    // One stroke per second of the clock, whatever the master did.
    let expected: Vec<usize> = (0..done).filter(|frame| frame % 1_000 == 0).collect();
    assert_eq!(loud_frames, expected);
    Ok(())
}

/// One own-tempo track of quarter notes under a master of 120 bpm, the way
/// the app converts it: the step is in master beats.
fn own_quarters(own_bpm: u16) -> Result<Arrangement, TestCaseError> {
    let (own, master) = (Tempo::new(own_bpm)?, Tempo::new(120)?);
    let step = StepDuration::QUARTER
        .at_tempo(own, master)
        .ok_or(TestCaseError::fail("overflow"))?;
    let arrangement = impulse_arrangement(pattern(vec![track("X", step)?]))?;
    Ok(arrangement.with_own_tempo_tracks(master, vec![Some(own)]))
}

/// A sequencer at 1 kHz (so a beat at 120 bpm is 500 frames) playing `arrangement`.
fn kilohertz(arrangement: Arrangement) -> Result<Sequencer, TestCaseError> {
    let mut sequencer = Sequencer::new(1_000, Tempo::new(120)?);
    let _ = sequencer.set_arrangement(arrangement);
    sequencer.play();
    Ok(sequencer)
}

/// After a minute at an own tempo of 120 bpm, "frames since Play" times the new
/// tempo is far from the musical position of the track, which is what counts.
#[test]
fn changing_an_own_tempo_keeps_the_musical_position() -> TestResult {
    // The tempo it changes to, and where the next three strokes then fall.
    let changes = [
        // Half a beat to go at 121 bpm: 247.9 frames, then 495.9 apart.
        (121, [248, 744, 1_240]),
        // Half a beat at 180 bpm: 166.7 frames, then 333.3 apart.
        (180, [167, 500, 833]),
        (60, [500, 1_500, 2_500]),
    ];
    for (bpm, strokes) in changes {
        let mut sequencer = kilohertz(own_quarters(120)?)?;
        // 120.5 beats in: the last stroke was beat 120, the next is beat 121.
        let before = render(&mut sequencer, 60_250);
        assert_eq!(frames_of(&before).last(), Some(&60_000));

        let _ = sequencer.set_arrangement(own_quarters(bpm)?);
        let after = frames_of(&render(&mut sequencer, 2_600));
        assert_eq!(after.get(..3), Some(&strokes[..]), "{bpm} bpm");
    }
    Ok(())
}

/// 1000 changes in a row, alternating between two tempos: every stroke
/// lands on the frame an exact calculation gives, and playback never stops.
#[test]
fn a_thousand_own_tempo_changes_do_not_drift() -> TestResult {
    const RATE: u32 = 1_000;
    const SEGMENT: u64 = 97;
    let mut sequencer = Sequencer::new(RATE, Tempo::new(120)?);
    let _ = sequencer.set_arrangement(own_quarters(120)?);
    sequencer.play();

    let mut out = Vec::new();
    let mut expected = Vec::new();
    // The exact beat at which the current segment began, and its first frame.
    let (mut beat, mut frame) = (Beats::from_integer(0), 0_u64);
    let mut next_stroke = 0_u64;
    for change in 0..1_000_u16 {
        let bpm = if change % 2 == 0 { 120 } else { 121 };
        let _ = sequencer.set_arrangement(own_quarters(bpm)?);
        out.extend(render(&mut sequencer, usize::try_from(SEGMENT)?));

        let tempo = Tempo::new(bpm)?;
        let end = beat + Beats::new(SEGMENT * u64::from(bpm), 60 * u64::from(RATE));
        while Beats::from_integer(next_stroke) < end {
            let time = Beats::from_integer(next_stroke) - beat;
            let offset = frame_at(time, tempo, RATE).ok_or(TestCaseError::fail("overflow"))?;
            expected.push(usize::try_from(frame + offset)?);
            next_stroke += 1;
        }
        (beat, frame) = (end, frame + SEGMENT);
    }
    assert_eq!(sequencer.transport(), Transport::Playing);
    assert!(expected.len() > 150);
    assert_eq!(frames_of(&out), expected);
    Ok(())
}

#[test]
fn changing_an_own_tempo_leaves_the_other_tracks_alone() -> TestResult {
    // A master track of quarters, and a silent track whose tempo changes.
    let arrangement = |own: Tempo| -> Result<Arrangement, TestCaseError> {
        let master = Tempo::new(120)?;
        let step = StepDuration::QUARTER
            .at_tempo(own, master)
            .ok_or(TestCaseError::fail("overflow"))?;
        let tracks = vec![track("x", StepDuration::QUARTER)?, track(".", step)?];
        Ok(impulse_arrangement(pattern(tracks))?
            .with_own_tempo_tracks(master, vec![None, Some(own)]))
    };
    let render_with = |changes: bool| -> Result<Vec<usize>, TestCaseError> {
        let mut sequencer = kilohertz(arrangement(Tempo::new(60)?)?)?;
        let mut out = Vec::new();
        for step in 0..20_u16 {
            if changes {
                let _ = sequencer.set_arrangement(arrangement(Tempo::new(40 + 13 * step)?)?);
            }
            out.extend(render(&mut sequencer, 333));
        }
        Ok(frames_of(&out))
    };
    let plain = render_with(false)?;
    assert_eq!(plain.len(), 14);
    assert_eq!(render_with(true)?, plain);
    Ok(())
}

#[test]
fn a_track_keeps_its_position_when_it_gets_or_loses_its_own_tempo() -> TestResult {
    let quarter = StepDuration::QUARTER;
    let master = |own: Option<u16>| -> Result<Arrangement, TestCaseError> {
        let tempo = Tempo::new(120)?;
        let (step, own) = match own {
            Some(bpm) => {
                let own = Tempo::new(bpm)?;
                (quarter.at_tempo(own, tempo), Some(own))
            }
            None => (Some(quarter), None),
        };
        let step = step.ok_or(TestCaseError::fail("overflow"))?;
        let arrangement = impulse_arrangement(pattern(vec![track("X", step)?]))?;
        Ok(arrangement.with_own_tempo_tracks(tempo, vec![own]))
    };
    let mut sequencer = kilohertz(master(None)?)?;
    // 2.5 beats in at 120 bpm: strokes at 0, 500, 1000 and 1500 are done.
    assert_eq!(frames_of(&render(&mut sequencer, 1_250)).len(), 3);

    // Own tempo 60: half a beat to the next stroke, which takes 500 frames.
    let _ = sequencer.set_arrangement(master(Some(60))?);
    let own = frames_of(&render(&mut sequencer, 2_000));
    assert_eq!(own, [500, 1_500]);

    // Back to the master: the track rejoins the master beat. The master
    // is at beat 6.5 by now (4.5 beats at its tempo plus the 2 elapsed),
    // so the next stroke is half a beat, 250 frames, away.
    let _ = sequencer.set_arrangement(master(None)?);
    let rejoined = frames_of(&render(&mut sequencer, 1_000));
    assert_eq!(rejoined, [250, 750]);
    Ok(())
}

#[test]
fn an_own_tempo_position_that_cannot_be_placed_exactly_stops_playback() -> TestResult {
    let mut sequencer = kilohertz(own_quarters(120)?)?;
    // The own clock has run for longer than its position can be worked out.
    sequencer.elapsed = u64::MAX - 10;
    let _ = sequencer.set_arrangement(own_quarters(121)?);
    assert_eq!(sequencer.transport(), Transport::Stopped);
    Ok(())
}

#[test]
fn an_own_tempo_step_that_cannot_be_converted_back_plays_nothing() -> TestResult {
    let (own, master) = (Tempo::new(20)?, Tempo::new(400)?);
    // 2^62 master beats a step: times the own tempo, it overflows.
    let huge = StepDuration::new(1 << 62, 1)?;
    let arrangement = impulse_arrangement(pattern(vec![track("X", huge)?]))?
        .with_own_tempo_tracks(master, vec![Some(own)]);
    let mut sequencer = kilohertz(arrangement.clone())?;
    assert_eq!(frames_of(&render(&mut sequencer, 5_000)), [] as [usize; 0]);
    let mut playing = kilohertz(own_quarters(120)?)?;
    assert_eq!(frames_of(&render(&mut playing, 500)), [0]);
    let _ = playing.set_arrangement(arrangement);
    assert_eq!(frames_of(&render(&mut playing, 3_000)), [] as [usize; 0]);
    let _ = playing.set_arrangement(own_quarters(120)?);
    assert_eq!(frames_of(&render(&mut playing, 500)), [0]);
    Ok(())
}

/// The first stroke of the reference runs below falls at 4,973.68 frames,
/// which rounds to 4,974: the very frame a change after 4,974 frames
/// starts. The stroke is less than half a frame before the change point
/// in exact time, and must not be dropped for that.
fn sixteenths() -> Result<Arrangement, TestCaseError> {
    impulse_arrangement(pattern(vec![track("X", StepDuration::SIXTEENTH)?]))
}

fn reference_frames(frames: usize) -> Result<Vec<usize>, TestCaseError> {
    let mut sequencer = Sequencer::new(44_100, Tempo::new(133)?);
    let _ = sequencer.set_arrangement(sixteenths()?);
    sequencer.play();
    Ok(frames_of(&render(&mut sequencer, frames)))
}

#[test]
fn a_stroke_just_before_a_tempo_change_is_not_dropped() -> TestResult {
    let reference = reference_frames(20_000)?;
    assert_eq!(reference.get(..3), Some(&[0, 4_974, 9_947][..]));

    let mut sequencer = Sequencer::new(44_100, Tempo::new(133)?);
    let _ = sequencer.set_arrangement(sixteenths()?);
    sequencer.play();
    let mut out = render(&mut sequencer, 4_974);
    sequencer.set_tempo(Tempo::new(133)?);
    // Twice in a row: the carried stroke is still only played once.
    sequencer.set_tempo(Tempo::new(133)?);
    out.extend(render(&mut sequencer, 20_000 - 4_974));
    assert_eq!(frames_of(&out), reference);
    Ok(())
}

#[test]
fn a_stroke_just_before_an_arrangement_change_is_not_dropped() -> TestResult {
    let mut sequencer = Sequencer::new(44_100, Tempo::new(133)?);
    let _ = sequencer.set_arrangement(sixteenths()?);
    sequencer.play();
    let mut out = render(&mut sequencer, 4_974);
    let _ = sequencer.set_arrangement(sixteenths()?);
    out.extend(render(&mut sequencer, 20_000 - 4_974));
    assert_eq!(frames_of(&out), reference_frames(20_000)?);
    Ok(())
}

#[test]
fn a_stroke_just_before_an_own_tempo_change_is_not_dropped() -> TestResult {
    let own = |bpm: u16| -> Result<Arrangement, TestCaseError> {
        let (own, master) = (Tempo::new(bpm)?, Tempo::new(133)?);
        let step = StepDuration::SIXTEENTH
            .at_tempo(own, master)
            .ok_or(TestCaseError::fail("overflow"))?;
        let arrangement = impulse_arrangement(pattern(vec![track("X", step)?]))?;
        Ok(arrangement.with_own_tempo_tracks(master, vec![Some(own)]))
    };
    let mut sequencer = Sequencer::new(44_100, Tempo::new(133)?);
    let _ = sequencer.set_arrangement(own(133)?);
    sequencer.play();
    let mut out = render(&mut sequencer, 4_974);
    // The tempo does not change, so the strokes must not either.
    let _ = sequencer.set_arrangement(own(133)?);
    out.extend(render(&mut sequencer, 20_000 - 4_974));
    assert_eq!(frames_of(&out), reference_frames(20_000)?);
    Ok(())
}

/// The arrangement of tracks that each have a name, a text, and maybe an
/// own tempo, the way the app builds one for `master`.
fn named(master: u16, tracks: &[(u64, &str, Option<Tempo>)]) -> Result<Arrangement, TestCaseError> {
    let master = Tempo::new(master)?;
    let mut built = Vec::new();
    for (_, text, own) in tracks {
        let step = match own {
            Some(own) => StepDuration::QUARTER
                .at_tempo(*own, master)
                .ok_or(TestCaseError::fail("overflow"))?,
            None => StepDuration::QUARTER,
        };
        built.push(track(text, step)?);
    }
    let ids = tracks.iter().map(|(id, ..)| TrackId(*id)).collect();
    let own = tracks.iter().map(|(.., own)| *own).collect();
    Ok(impulse_arrangement(pattern(built))?
        .with_track_ids(ids)
        .with_own_tempo_tracks(master, own))
}

#[test]
fn removing_a_track_above_an_own_tempo_track_leaves_its_clock_alone() -> TestResult {
    let own = Some(Tempo::new(60)?);
    let mut sequencer = Sequencer::new(1_000, Tempo::new(120)?);
    let before = named(120, &[(1, "x", None), (2, "x", None), (3, "X", own)])?;
    let _ = sequencer.set_arrangement(before);
    sequencer.play();
    // 10.5 seconds in: the own-tempo track (60 bpm) has played 10 strokes
    // and is at beat 10.5, while the master (120 bpm) is at beat 21.
    let _ = render(&mut sequencer, 10_500);
    assert!((sequencer.track_position_beats_f64(2) - 10.5).abs() < 1e-9);

    // The second track is removed: the own-tempo track is now the second.
    let after = named(120, &[(1, "x", None), (3, "X", own)])?;
    let _ = sequencer.set_arrangement(after);
    let (_, loud) = split_by_track(&render(&mut sequencer, 2_000));
    assert_eq!(loud, [500, 1_500]);
    assert!((sequencer.track_position_beats_f64(1) - 12.5).abs() < 1e-9);
    Ok(())
}

/// What a track is in a test of reordering: its name, cell, own tempo and volume.
type Spec = (u64, &'static str, Option<Tempo>, f32);

/// The arrangement of the tracks `order` picks from `specs`, as the app
/// builds it: each track keeps its name and its volume.
fn in_order(specs: &[Spec], order: &[usize]) -> Result<Arrangement, TestCaseError> {
    let picked: Vec<Spec> = order
        .iter()
        .filter_map(|&at| specs.get(at))
        .copied()
        .collect();
    let tracks: Vec<_> = picked
        .iter()
        .map(|&(id, text, own, _)| (id, text, own))
        .collect();
    let strips = picked
        .iter()
        .map(|&(.., gain)| StripSettings::new(gain, EqSettings::FLAT))
        .collect();
    Ok(named(120, &tracks)?.with_strips(strips))
}

#[test]
fn reordering_the_tracks_keeps_every_clock_stroke_and_volume_with_its_track() -> TestResult {
    let specs: [Spec; 3] = [
        (1, "X.x", None, 1.0),
        (2, "Xx.", Some(Tempo::new(60)?), 0.5),
        (3, "x.X.", Some(Tempo::new(180)?), 0.25),
    ];
    let play = |order: &[usize]| -> Result<Sequencer, TestCaseError> {
        let mut sequencer = Sequencer::new(1_000, Tempo::new(120)?);
        let _ = sequencer.set_arrangement(in_order(&specs, order)?);
        sequencer.play();
        let _ = render(&mut sequencer, 2_300);
        Ok(sequencer)
    };
    let mut steady = play(&[0, 1, 2])?;
    let mut moved = play(&[0, 1, 2])?;
    let before = [0, 1, 2].map(|at| moved.track_position_beats_f64(at));
    // The tracks run at three speeds, so a clock in the wrong place shows.
    let [first, second, third] = before;
    assert!((first - second).abs() > 0.5 && (second - third).abs() > 0.5);

    // The last track goes to the top, and the other two move down.
    let order = [2, 0, 1];
    let _ = moved.set_arrangement(in_order(&specs, &order)?);
    for (slot, &was) in order.iter().enumerate() {
        let now = moved.track_position_beats_f64(slot);
        let then = before
            .get(was)
            .ok_or(TestCaseError::fail("no such track"))?;
        assert!(
            (now - then).abs() < 1e-9,
            "slot {slot}: {now} for the track that was at {was}"
        );
    }
    // And everything heard from then on is what it would have been with no reorder.
    let (kept, reordered) = (render(&mut steady, 6_000), render(&mut moved, 6_000));
    assert!(impulses(&kept).len() > 6);
    for (frame, (a, b)) in kept.iter().zip(&reordered).enumerate() {
        assert!((a - b).abs() < 1e-6, "frame {frame}: {a} against {b}");
    }
    Ok(())
}

#[test]
fn the_position_of_a_track_follows_its_own_tempo() -> TestResult {
    let own = Tempo::new(60)?;
    let mut sequencer = Sequencer::new(1_000, Tempo::new(120)?);
    let _ = sequencer.set_arrangement(named(120, &[(1, "x", None), (2, "X", Some(own))])?);
    sequencer.play();
    let _ = render(&mut sequencer, 1_000);
    assert!((sequencer.track_position_beats_f64(0) - 2.0).abs() < 1e-9);
    assert!((sequencer.track_position_beats_f64(1) - 1.0).abs() < 1e-9);

    // The own tempo doubles: the position carries on from where it was.
    let faster = Tempo::new(120)?;
    let _ = sequencer.set_arrangement(named(120, &[(1, "x", None), (2, "X", Some(faster))])?);
    assert!((sequencer.track_position_beats_f64(1) - 1.0).abs() < 1e-9);
    let _ = render(&mut sequencer, 500);
    assert!((sequencer.track_position_beats_f64(1) - 2.0).abs() < 1e-9);
    // A track that does not exist is at the master position.
    assert!(
        (sequencer.track_position_beats_f64(MAX_TRACKS) - sequencer.position_beats_f64()).abs()
            < 1e-9
    );
    Ok(())
}

/// The frames at which strokes start when the tempo becomes each of `tempos`, one
/// after the other, before frame `at` is rendered. There are 7 strokes a beat at
/// 100 bpm, which are 4114.29 frames apart.
fn strokes_around(tempos: &[u16], at: usize) -> Result<Vec<usize>, TestCaseError> {
    let click = track("X", StepDuration::tuplet(7, 1)?)?;
    let mut sequencer = sequencer(48_000, 100, pattern(vec![click]))?;
    sequencer.play();
    let mut out = render(&mut sequencer, at);
    for bpm in tempos {
        sequencer.set_tempo(Tempo::new(*bpm)?);
    }
    out.extend(render(&mut sequencer, 100));
    Ok(frames_of(&out))
}

#[test]
fn several_tempo_changes_at_one_moment_lose_and_repeat_no_stroke() -> TestResult {
    // The second stroke, at 4114.29, has just sounded.
    for tempos in [&[160][..], &[160, 170], &[400, 20, 400]] {
        assert_eq!(strokes_around(tempos, 4_115)?, [0, 4_114], "{tempos:?}");
    }
    // The third, at 8228.57, is due on the very next frame.
    for tempos in [&[80][..], &[80, 79], &[400, 20, 30]] {
        let strokes = strokes_around(tempos, 8_229)?;
        assert_eq!(strokes, [0, 4_114, 8_229], "{tempos:?}");
    }
    Ok(())
}

#[test]
fn swing_edits_do_not_double_or_skip_the_current_offbeat() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let straight = StepDuration::EIGHTH;
    let triplet = straight.swung(Swing::Eighth(SwingAmount::TRIPLET));
    let moderate = straight.swung(Swing::Eighth(SwingAmount::DEFAULT));
    for (before, after, expected) in [
        (straight, triplet, [0, 12_000, 24_000, 40_000, 48_000]),
        (triplet, straight, [0, 16_000, 24_000, 36_000, 48_000]),
        (triplet, triplet, [0, 16_000, 24_000, 40_000, 48_000]),
    ] {
        let mut player = sequencer(48_000, 120, pattern(vec![track("X", before)?]))?;
        player.play();
        // Both directions, with more than one edit between the two possible hits.
        let mut out = render(&mut player, 14_000);
        for step in [moderate, after] {
            let _ = player.set_arrangement(impulse_arrangement(pattern(vec![track("X", step)?]))?);
            out.extend(render(&mut player, 50));
        }
        out.extend(render(&mut player, 33_901));
        assert_eq!(frames_of(&out), expected);
    }
    Ok(())
}

#[test]
fn swing_starts_on_a_beat_rounded_up_to_the_next_buffer() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let straight = StepDuration::EIGHTH;
    let triplet = straight.swung(Swing::Eighth(SwingAmount::TRIPLET));
    let mut player = sequencer(44_100, 76, pattern(vec![track("X", straight)?]))?;
    player.play();
    let mut out = render(&mut player, 20_000);
    let _ = player.set_arrangement(impulse_arrangement(pattern(vec![track("X", triplet)?]))?);
    out.extend(render(&mut player, 14_816));
    // Beat 1 falls at frame 34,815.789, still due on the first frame here.
    player.set_tempo(Tempo::new(76)?);
    out.extend(render(&mut player, 24_000));
    assert_eq!(frames_of(&out), [0, 17_408, 34_816, 58_026]);
    Ok(())
}

#[test]
fn swing_survives_rejoining_an_identical_master_clock() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let straight = StepDuration::EIGHTH;
    let triplet = straight.swung(Swing::Eighth(SwingAmount::TRIPLET));
    let tempo = Tempo::new(120)?;
    for (before, after, offbeat) in [(straight, triplet, 12_000), (triplet, straight, 16_000)] {
        let own = |step| -> Result<Arrangement, TestCaseError> {
            Ok(impulse_arrangement(pattern(vec![track("X", step)?]))?
                .with_own_tempo_tracks(tempo, vec![Some(tempo)]))
        };
        let mut player = Sequencer::new(48_000, tempo);
        let _ = player.set_arrangement(own(before)?);
        player.play();
        let mut out = render(&mut player, 14_000);
        let _ = player.set_arrangement(own(after)?);
        let _ = player.set_arrangement(impulse_arrangement(pattern(vec![track("X", after)?]))?);
        out.extend(render(&mut player, 10_001));
        assert_eq!(frames_of(&out), [0, offbeat, 24_000]);
    }
    Ok(())
}

fn heard_swing(player: &Sequencer, millis: u64) -> Result<syzygy_engine::Swing, TestCaseError> {
    let clock = player
        .track_clocks(std::time::Duration::from_millis(millis))
        .next()
        .ok_or(TestCaseError::fail("no clock"))?;
    Ok(clock.step.swing())
}

#[test]
fn swing_report_matches_the_start_of_the_buffer_before_rendering() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let straight = StepDuration::SIXTEENTH;
    let new = Swing::Sixteenth(SwingAmount::DEFAULT);
    for (rate, bpm, first, second) in [(48_000, 240, 12_000, 24_000), (44_100, 76, 34_816, 69_632)]
    {
        let mut player = sequencer(rate, bpm, pattern(vec![track("X", straight)?]))?;
        player.play();
        render(&mut player, 1_000);
        let _ = player.set_arrangement(impulse_arrangement(pattern(vec![track(
            "X",
            straight.swung(new),
        )?]))?);
        render(&mut player, first - 1_001);
        assert_eq!(heard_swing(&player, 0)?, Swing::Straight);
        render(&mut player, 1);
        assert_eq!(heard_swing(&player, 0)?, new);
        assert_eq!(heard_swing(&player, 1)?, Swing::Straight);
        render(&mut player, second - first);
        assert_eq!(heard_swing(&player, 1)?, new);
        assert_eq!(heard_swing(&player, 1_000)?, Swing::Straight);
    }
    Ok(())
}

#[test]
fn swing_survives_several_changes_on_the_way_to_the_speakers() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let step = StepDuration::EIGHTH;
    let mut player = sequencer(48_000, 400, pattern(vec![track(".X", step)?]))?;
    player.play();
    render(&mut player, 4_320);
    let first = Swing::Eighth(SwingAmount::new(75).ok_or(TestCaseError::fail("amount"))?);
    let second = Swing::Eighth(SwingAmount::DEFAULT);
    let third = Swing::Eighth(SwingAmount::TRIPLET);
    for swing in [first, second, third] {
        let _ = player.set_arrangement(impulse_arrangement(pattern(vec![track(
            ".X",
            step.swung(swing),
        )?]))?);
        render(&mut player, 7_200);
    }
    // Here 450 ms of output latency spans three local beats.
    assert_eq!(heard_swing(&player, 450)?, Swing::Straight);
    assert_eq!(heard_swing(&player, 300)?, first);
    assert_eq!(heard_swing(&player, 150)?, second);
    assert_eq!(heard_swing(&player, 0)?, third);
    render(&mut player, 7_200);
    let _ = player.set_arrangement(impulse_arrangement(pattern(vec![track(".X", step)?]))?);
    render(&mut player, 7_200);
    assert_eq!(heard_swing(&player, 450)?, second);
    assert_eq!(heard_swing(&player, 300)?, third);
    assert_eq!(heard_swing(&player, 150)?, third);
    assert_eq!(heard_swing(&player, 0)?, Swing::Straight);
    render(&mut player, 14_400);
    let _ = player.set_arrangement(impulse_arrangement(pattern(vec![track(
        ".X",
        step.swung(first),
    )?]))?);
    render(&mut player, 7_200);
    assert_eq!(heard_swing(&player, 450)?, Swing::Straight);
    assert_eq!(heard_swing(&player, 0)?, first);
    // The initial clock is still available after all five changes.
    assert_eq!(heard_swing(&player, 2_000)?, Swing::Straight);
    Ok(())
}

#[test]
fn swing_edits_finish_the_offbeat_when_rejoining_a_different_clock() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let straight = StepDuration::EIGHTH;
    let triplet = straight.swung(Swing::Eighth(SwingAmount::TRIPLET));
    let (own, master) = (Tempo::new(125)?, Tempo::new(120)?);
    for (before, after, expected) in [
        (straight, triplet, [0, 11_520, 24_000, 40_000]),
        (triplet, straight, [0, 16_000, 24_000, 36_000]),
    ] {
        let local = |step: StepDuration| -> Result<Arrangement, TestCaseError> {
            let converted = step
                .at_tempo(own, master)
                .ok_or(TestCaseError::fail("step"))?;
            Ok(impulse_arrangement(pattern(vec![track("X", converted)?]))?
                .with_own_tempo_tracks(master, vec![Some(own)]))
        };
        let mut player = Sequencer::new(48_000, master);
        let _ = player.set_arrangement(local(before)?);
        player.play();
        // Both clocks have passed the straight eighth and neither has
        // reached the triplet. Rejoining must leave that distinction intact.
        let mut out = render(&mut player, 14_000);
        let _ = player.set_arrangement(local(after)?);
        let _ = player.set_arrangement(impulse_arrangement(pattern(vec![track("X", after)?]))?);
        out.extend(render(&mut player, 30_000));
        assert_eq!(frames_of(&out), expected);
    }
    Ok(())
}

#[test]
fn an_unrendered_grid_edit_cannot_move_a_pending_offbeat() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let triplet = Swing::Eighth(SwingAmount::TRIPLET);
    for (before, after, offbeat) in [
        (Swing::Straight, triplet, 12_000),
        (triplet, Swing::Straight, 16_000),
    ] {
        let start = StepDuration::EIGHTH.swung(before);
        let mut player = sequencer(48_000, 120, pattern(vec![track("X", start)?]))?;
        player.play();
        let mut out = render(&mut player, 14_000);
        for grid in [
            StepDuration::EIGHTH,
            StepDuration::SIXTEENTH,
            StepDuration::EIGHTH,
        ] {
            let _ = player.set_arrangement(impulse_arrangement(pattern(vec![track(
                "X",
                grid.swung(after),
            )?]))?);
        }
        out.extend(render(&mut player, 10_001));
        assert_eq!(frames_of(&out), [0, offbeat, 24_000]);
    }
    Ok(())
}

#[test]
fn a_scaled_swung_grid_waits_for_a_shared_boundary() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let scaled = |swing| -> Result<_, TestCaseError> {
        let step = StepDuration::EIGHTH
            .swung(swing)
            .at_tempo(Tempo::clamped(60), Tempo::clamped(120))
            .ok_or(TestCaseError::fail("step"))?;
        impulse_arrangement(pattern(vec![track("X", step)?]))
    };
    let swing = Swing::Eighth(SwingAmount::new(75).ok_or(TestCaseError::fail("amount"))?);
    let mut player = Sequencer::new(48_000, Tempo::new(120)?);
    let _ = player.set_arrangement(scaled(Swing::Straight)?);
    player.play();
    let mut out = render(&mut player, 12_000);
    let _ = player.set_arrangement(scaled(swing)?);
    out.extend(render(&mut player, 18_000));
    let _ = player.set_arrangement(scaled(swing)?);
    out.extend(render(&mut player, 55_000));
    assert_eq!(frames_of(&out), [0, 24_000, 48_000, 84_000]);
    Ok(())
}

#[test]
fn an_unrendered_grid_edit_preserves_the_swing_already_on_its_way() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let eighth = StepDuration::EIGHTH;
    let swing = Swing::Eighth(SwingAmount::new(75).ok_or(TestCaseError::fail("amount"))?);
    let mut player = sequencer(48_000, 120, pattern(vec![track("X", eighth)?]))?;
    player.play();
    render(&mut player, 14_000);
    let arrangement = |grid: StepDuration| -> Result<_, TestCaseError> {
        impulse_arrangement(pattern(vec![track("X", grid.swung(swing))?]))
    };
    let _ = player.set_arrangement(arrangement(eighth)?);
    render(&mut player, 11_200);
    assert_eq!(heard_swing(&player, 225)?, Swing::Straight);
    assert_eq!(heard_swing(&player, 0)?, swing);
    let _ = player.set_arrangement(arrangement(StepDuration::SIXTEENTH)?);
    let _ = player.set_arrangement(arrangement(eighth)?);
    assert_eq!(heard_swing(&player, 225)?, Swing::Straight);
    assert_eq!(heard_swing(&player, 0)?, swing);
    Ok(())
}

#[test]
fn a_new_tuplet_never_inherits_pending_swing() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let eighth = StepDuration::EIGHTH;
    let swung = eighth.swung(Swing::Eighth(SwingAmount::TRIPLET));
    let mut player = sequencer(48_000, 120, pattern(vec![track("X", swung)?]))?;
    player.play();
    let mut out = render(&mut player, 14_000);
    for step in [eighth, StepDuration::tuplet(4, 1)?.resolved()] {
        let _ = player.set_arrangement(impulse_arrangement(pattern(vec![track("X", step)?]))?);
    }
    out.extend(render(&mut player, 9_999));
    assert_eq!(frames_of(&out), [0, 18_000]);
    Ok(())
}

#[test]
fn a_scaled_phase_change_with_the_same_amount_cannot_repeat_a_hit() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let swing = Swing::Eighth(SwingAmount::new(75).ok_or(TestCaseError::fail("amount"))?);
    let old = StepDuration::EIGHTH.swung(swing);
    let new = StepDuration::SIXTEENTH
        .swung(swing)
        .at_tempo(Tempo::clamped(60), Tempo::clamped(120))
        .ok_or(TestCaseError::fail("step"))?;
    let mut player = sequencer(48_000, 120, pattern(vec![track("X", old)?]))?;
    player.play();
    let mut out = render(&mut player, 28_800);
    let _ = player.set_arrangement(impulse_arrangement(pattern(vec![track("X", new)?]))?);
    out.extend(render(&mut player, 41_200));
    assert_eq!(frames_of(&out), [0, 18_000, 24_000, 42_000, 48_000, 66_000]);
    Ok(())
}

#[test]
fn rejoining_swing_keeps_the_rounded_master_beat() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let (own, master) = (Tempo::new(75)?, Tempo::new(76)?);
    let straight = StepDuration::EIGHTH;
    let triplet = straight.swung(Swing::Eighth(SwingAmount::TRIPLET));
    let local = |step: StepDuration| -> Result<_, TestCaseError> {
        let converted = step
            .at_tempo(own, master)
            .ok_or(TestCaseError::fail("step"))?;
        Ok(impulse_arrangement(pattern(vec![track("X", converted)?]))?
            .with_own_tempo_tracks(master, vec![Some(own)]))
    };
    let mut player = Sequencer::new(44_100, master);
    let _ = player.set_arrangement(local(straight)?);
    player.play();
    let mut out = render(&mut player, 20_000);
    let _ = player.set_arrangement(local(triplet)?);
    out.extend(render(&mut player, 14_816));
    // The local eighth was at 17,640. Beat one of the master, at 34,815.789,
    // is still due at the start of this buffer. Its offbeat is at 5/3 beats.
    let _ = player.set_arrangement(impulse_arrangement(pattern(vec![track("X", triplet)?]))?);
    out.extend(render(&mut player, 24_000));
    assert_eq!(frames_of(&out), [0, 17_640, 34_816, 58_026]);
    Ok(())
}

#[test]
fn a_new_track_starts_with_the_last_swing_queued_before_its_first_frame() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let straight = StepDuration::EIGHTH;
    let triplet = straight.swung(Swing::Eighth(SwingAmount::TRIPLET));
    for steps in [vec![triplet], vec![straight, triplet]] {
        let mut player = Sequencer::new(48_000, Tempo::new(120)?);
        player.play();
        let mut out = render(&mut player, 14_000);
        for step in steps {
            let _ = player.set_arrangement(impulse_arrangement(pattern(vec![track("X", step)?]))?);
        }
        out.extend(render(&mut player, 11_000));
        assert_eq!(frames_of(&out), [16_000, 24_000]);
    }
    Ok(())
}

#[test]
fn stopped_own_clocks_keep_their_position_on_tempo_and_order_edits() -> TestResult {
    let own = Tempo::new(60)?;
    for change_master in [true, false] {
        let mut player = Sequencer::new(48_000, Tempo::new(120)?);
        let _ = player.set_arrangement(named(120, &[(1, "X", Some(own)), (2, "X", None)])?);
        player.play();
        render(&mut player, 12_000);
        player.stop();
        let slot = if change_master {
            player.set_tempo(Tempo::new(100)?);
            0
        } else {
            let _ = player.set_arrangement(named(120, &[(2, "X", None), (1, "X", Some(own))])?);
            1
        };
        assert!((player.track_position_beats_f64(slot) - 0.25).abs() < 1e-9);
        assert!((player.position_beats_f64() - 0.5).abs() < 1e-9);
    }
    Ok(())
}

#[test]
fn undoing_a_rejoin_before_a_buffer_keeps_the_local_swing_phase() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let (own, master) = (Tempo::new(60)?, Tempo::new(120)?);
    let step = StepDuration::EIGHTH.swung(Swing::Eighth(SwingAmount::TRIPLET));
    let converted = step
        .at_tempo(own, master)
        .ok_or(TestCaseError::fail("step"))?;
    let local = impulse_arrangement(pattern(vec![track("X", converted)?]))?
        .with_own_tempo_tracks(master, vec![Some(own)]);
    let mut player = Sequencer::new(48_000, master);
    let _ = player.set_arrangement(local.clone());
    player.play();
    let mut out = render(&mut player, 24_000);
    let _ = player.set_arrangement(impulse_arrangement(pattern(vec![track("X", step)?]))?);
    let _ = player.set_arrangement(local);
    out.extend(render(&mut player, 12_000));
    assert_eq!(frames_of(&out), [0, 32_000]);
    Ok(())
}

#[test]
fn a_fractional_output_frame_still_belongs_to_the_old_swing_grid() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let step = StepDuration::EIGHTH.swung(Swing::Eighth(SwingAmount::TRIPLET));
    let mut player = sequencer(48_000, 120, pattern(vec![track("X", step)?]))?;
    player.play();
    render(&mut player, 12_000);
    let new = StepDuration::SIXTEENTH;
    let _ = player.set_arrangement(impulse_arrangement(pattern(vec![track("X", new)?]))?);
    let heard = |player: &Sequencer| {
        player
            .track_clocks(std::time::Duration::from_micros(5_333))
            .next()
            .map(|clock| (clock.step, clock.change_in))
    };
    render(&mut player, 255);
    assert_eq!(heard(&player), Some((step, Some(1))));
    render(&mut player, 1);
    assert_eq!(heard(&player), Some((new, None)));
    Ok(())
}

#[test]
fn a_new_swing_track_gets_the_rounded_downbeat_once_even_after_repeated_edits() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let step = StepDuration::EIGHTH.swung(Swing::Eighth(SwingAmount::TRIPLET));
    for copies in [1, 2] {
        let mut player = Sequencer::new(44_100, Tempo::new(76)?);
        player.play();
        render(&mut player, 34_816);
        for _ in 0..copies {
            let _ = player.set_arrangement(impulse_arrangement(pattern(vec![track("X", step)?]))?);
        }
        let out = render(&mut player, 23_211);
        assert_eq!(frames_of(&out), [0, 23_210]);
    }
    Ok(())
}

#[test]
fn the_next_swing_grid_change_is_the_first_unheard_one() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let old = StepDuration::EIGHTH.swung(Swing::Eighth(
        SwingAmount::new(75).ok_or(TestCaseError::fail("amount"))?,
    ));
    let mut player = sequencer(44_100, 355, pattern(vec![track("X", old)?]))?;
    player.play();
    render(&mut player, 5_000);
    let _ = player.set_arrangement(impulse_arrangement(pattern(vec![track(
        "X",
        StepDuration::EIGHTH,
    )?]))?);
    render(&mut player, 2_680);
    // The listener has reached frame 7453.9875. Beat 1 starts at frame 7454.
    let clock = |player: &Sequencer| {
        player
            .track_clocks(std::time::Duration::from_micros(5_125))
            .next()
            .map(|clock| (clock.step, clock.change_in))
    };
    assert_eq!(clock(&player), Some((old, Some(1))));
    let _ = player.set_arrangement(impulse_arrangement(pattern(vec![track(
        "X",
        StepDuration::QUARTER,
    )?]))?);
    assert_eq!(clock(&player), Some((old, Some(1))));
    render(&mut player, 1);
    assert_eq!(clock(&player), Some((StepDuration::EIGHTH, Some(226))));
    render(&mut player, 226);
    assert_eq!(clock(&player), Some((StepDuration::QUARTER, None)));
    Ok(())
}

fn check_restored_offbeat(reverse: bool) -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let straight = StepDuration::EIGHTH;
    let triplet = straight.swung(Swing::Eighth(SwingAmount::TRIPLET));
    let (a, b, expected) = if reverse {
        (triplet, straight, [0, 16_000, 24_000, 36_000])
    } else {
        (straight, triplet, [0, 12_000, 24_000, 40_000])
    };
    for drop_restore in [false, true] {
        let mut player = Sequencer::new(48_000, Tempo::new(120)?);
        let make = |step| -> Result<_, TestCaseError> {
            Ok(impulse_arrangement(pattern(vec![track("X", step)?]))?
                .with_track_ids(vec![TrackId(45)]))
        };
        let _ = player.set_arrangement(make(a)?);
        player.play();
        let mut out = render(&mut player, 13_000);
        let _ = player.set_arrangement(make(b)?);
        out.extend(render(&mut player, 1_000));
        if drop_restore {
            let _ = player.set_arrangement(Arrangement::default());
            player.render(&mut []);
            let _ = player.set_arrangement(make(b)?);
        }
        out.extend(render(&mut player, 26_001));
        assert_eq!(
            frames_of(&out),
            expected,
            "remove and undo = {drop_restore}"
        );
    }
    Ok(())
}

#[test]
fn undoing_removal_cannot_add_a_swung_offbeat() -> TestResult {
    check_restored_offbeat(false)
}

#[test]
fn undoing_removal_cannot_lose_a_swung_offbeat() -> TestResult {
    check_restored_offbeat(true)
}

#[test]
fn a_new_identity_or_a_frame_played_without_the_track_starts_a_fresh_grid() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let straight = StepDuration::EIGHTH;
    let triplet = straight.swung(Swing::Eighth(SwingAmount::TRIPLET));
    let make =
        |step, id| -> Result<_, TestCaseError> {
            Ok(impulse_arrangement(pattern(vec![track("X", step)?]))?
                .with_track_ids(vec![TrackId(id)]))
        };
    for (absent, id) in [(0, 46), (1, 45)] {
        let mut player = Sequencer::new(48_000, Tempo::new(120)?);
        let _ = player.set_arrangement(make(straight, 45)?);
        player.play();
        let mut out = render(&mut player, 14_000);
        let _ = player.set_arrangement(Arrangement::default());
        out.extend(render(&mut player, absent));
        let _ = player.set_arrangement(make(triplet, id)?);
        out.extend(render(&mut player, 10_001));
        assert_eq!(frames_of(&out), [0, 12_000, 16_000, 24_000]);
    }
    Ok(())
}

#[test]
fn a_tempo_edit_keeps_the_clock_of_each_slot_when_track_ids_coincide() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let step = StepDuration::EIGHTH;
    let swing = step.swung(Swing::Eighth(SwingAmount::TRIPLET));
    let tracks = pattern(vec![track(".", step)?, track(".X", swing)?]);
    // The second track's default ID is also 1.
    let arrangement = impulse_arrangement(tracks)?.with_track_ids(vec![TrackId(1)]);
    let mut player = Sequencer::new(48_000, Tempo::new(120)?);
    let _ = player.set_arrangement(arrangement);
    player.play();
    let mut out = render(&mut player, 14_000);
    player.set_tempo(Tempo::new(60)?);
    out.extend(render(&mut player, 4_001));
    assert_eq!(frames_of(&out), [18_000]);
    Ok(())
}

#[test]
fn a_half_frame_overflow_never_rewinds_the_click_to_beat_zero() -> TestResult {
    let mut player = sequencer(48_000, 120, pattern(Vec::new()))?;
    player.play();
    // The full frame position fits, but doubling for half-frames overflows
    // when it is multiplied by the tempo. No earlier beats should be replayed.
    let elapsed = 1_u64 << 57;
    player.frames = elapsed;
    player.elapsed = elapsed;
    player.set_tempo(Tempo::new(60)?);
    assert_eq!(player.beats.next_index, elapsed.div_ceil(24_000));
    Ok(())
}

mod audible;
