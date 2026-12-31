//! Tests of the clicks of the metronome and of counting in.

use proptest::prelude::*;
use syzygy_engine::{Beats, BeatsPerBar, Pattern, Step, StepDuration, Tempo, frame_at};

use super::Sequencer;
use super::test_support::{
    TestResult, arrangement_of, assert_all_close, frames_of, impulse_arrangement, pattern, rate,
    render, render_in_buffers, sample_at, sequencer, specs, track,
};
use crate::arrangement::Arrangement;
use crate::eq::EqSettings;
use crate::metronome::{ClickSound, CountIn, Metronome};
use crate::strip::StripSettings;
use crate::transport::Transport;

/// At 120 beats a minute and this rate, a beat has [`BEAT`] frames.
const RATE: u32 = 8_000;
const BEAT: usize = 4_000;

fn bar(beats: u8) -> Result<BeatsPerBar, TestCaseError> {
    BeatsPerBar::new(beats).ok_or_else(|| TestCaseError::fail("no such bar"))
}

fn metronome(count_in: CountIn, beats: u8) -> Result<Metronome, TestCaseError> {
    Ok(Metronome::new(
        ClickSound::Click,
        RATE,
        1.0,
        bar(beats)?,
        count_in,
    ))
}

/// The same, but nothing is heard of it, so that only the tracks are.
fn silent(count_in: CountIn, beats: u8) -> Result<Metronome, TestCaseError> {
    let bar = bar(beats)?;
    Ok(Metronome::new(ClickSound::Click, RATE, 0.0, bar, count_in))
}

/// A sequencer whose metronome counts and clicks as given, with a track of `cell`.
fn counted(cell: &str, count_in: CountIn, beats: u8) -> Result<Sequencer, TestCaseError> {
    let mut sequencer = quarters(cell)?;
    let _ = sequencer.set_metronome(Some(metronome(count_in, beats)?));
    Ok(sequencer)
}

/// A stopped sequencer with one track of quarter notes, each an impulse of height 1.0.
fn quarters(cell: &str) -> Result<Sequencer, TestCaseError> {
    sequencer(RATE, 120, quarter_pattern(cell)?)
}

fn quarter_pattern(cell: &str) -> Result<Pattern, TestCaseError> {
    Ok(pattern(vec![track(cell, StepDuration::QUARTER)?]))
}

/// What a sequencer with only that metronome plays of the beats in `clicks`: the
/// strength of each click, and where it falls.
fn clicks_at(metronome: &Metronome, clicks: &[(usize, Step)], frames: usize) -> Vec<f32> {
    let mut out = vec![0.0; frames];
    for &(frame, step) in clicks {
        let samples = metronome.samples(step);
        let gain = super::voice::gain(step) * metronome.gain();
        for (slot, sample) in out.iter_mut().skip(frame).zip(samples) {
            *slot += sample * gain;
        }
    }
    out
}

/// What can happen to a pattern that plays.
#[derive(Debug, Clone, Copy)]
enum Change {
    Tempo(u16),
    Arrangement,
}

fn change() -> impl Strategy<Value = Change> {
    prop_oneof![
        (20_u16..=400).prop_map(Change::Tempo),
        Just(Change::Arrangement),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn one_that_was_switched_off_changes_no_sample(
        specs in specs(), rate in rate(), bpm in 20_u16..=400, late in 0_usize..9_000,
    ) {
        let steps = [
            StepDuration::QUARTER, StepDuration::EIGHTH, StepDuration::EIGHTH_TRIPLET,
            StepDuration::SIXTEENTH, StepDuration::tuplet(5, 4)?, StepDuration::tuplet(7, 4)?,
        ];
        let tracks = specs.iter().map(|(cell, step)| {
            track(cell, steps.get(*step).copied().unwrap_or(StepDuration::QUARTER))
        }).collect::<Result<Vec<_>, _>>()?;
        let mut plain = sequencer(rate, bpm, pattern(tracks.clone()))?;
        let mut with = sequencer(rate, bpm, pattern(tracks))?;
        let loud = Metronome::new(ClickSound::Beep, rate, 1.0, BeatsPerBar::FOUR, CountIn::TwoBars);
        let _ = with.set_metronome(Some(loud));
        let _ = with.set_metronome(None);
        for sequencer in [&mut plain, &mut with] {
            sequencer.play();
            prop_assert_eq!(sequencer.transport(), Transport::Playing);
        }
        prop_assert_eq!(render(&mut plain, late), render(&mut with, late));
        prop_assert_eq!(plain.position(), with.position());
        prop_assert_eq!(with.count, 0);
    }

    /// The groove after a count is the very same as without one, only later, and it
    /// starts on the frame that is exactly that many beats away.
    #[test]
    fn the_groove_starts_exactly_when_the_count_is_over(
        specs in specs(), rate in rate(), bpm in 60_u16..=400, beats in 1_u8..=16, buffer in 1_usize..700,
    ) {
        let tracks = specs.iter().map(|(cell, _)| track(cell, StepDuration::EIGHTH_TRIPLET))
            .collect::<Result<Vec<_>, _>>()?;
        let mut plain = sequencer(rate, bpm, pattern(tracks.clone()))?;
        let mut with = sequencer(rate, bpm, pattern(tracks))?;
        let bar = BeatsPerBar::new(beats).unwrap_or_default();
        // Without a sound, so that only the tracks are heard.
        let _ = with.set_metronome(Some(Metronome::new(ClickSound::Click, rate, 0.0, bar, CountIn::OneBar)));
        plain.play();
        with.play();
        let count = frame_at(bar.length(), Tempo::new(bpm)?, rate).unwrap_or(0);
        let count = usize::try_from(count)?;
        let frames = 6_000;
        let out = render_in_buffers(&mut with, count + frames, buffer);
        prop_assert!(out.iter().take(count).all(|sample| *sample == 0.0));
        let groove = out.get(count..).unwrap_or_default();
        prop_assert_eq!(groove, &render(&mut plain, frames)[..]);
        prop_assert_eq!(with.position(), plain.position());
        prop_assert_eq!(with.transport(), Transport::Playing);
    }

    /// A click and the stroke of a track on the same beat are one, whatever happens.
    /// A count is compared up to the beat on which the tracks start: they have a clock of
    /// their own, which begins on a whole frame.
    #[test]
    fn a_click_falls_where_a_quarter_note_does(
        changes in prop::collection::vec((1_usize..5_000, change()), 1..6),
        count_in in prop::sample::select(&CountIn::ALL),
    ) {
        let bar = BeatsPerBar::new(3).unwrap_or_default();
        let clicks = Metronome::new(ClickSound::Click, RATE, 1.0, bar, count_in);
        let quarters = || Ok::<_, TestCaseError>(pattern(vec![track("X", StepDuration::QUARTER)?]));
        let resting = || Ok::<_, TestCaseError>(pattern(vec![track(".", StepDuration::QUARTER)?]));
        let mut notes = sequencer(RATE, 120, quarters()?)?;
        let mut metronome = sequencer(RATE, 120, resting()?)?;
        let _ = metronome.set_metronome(Some(clicks.clone()));
        notes.play();
        metronome.play();
        let (mut struck, mut clicked) = (Vec::new(), Vec::new());
        for (frames, change) in changes {
            struck.extend(render(&mut notes, frames));
            clicked.extend(render(&mut metronome, frames));
            match change {
                Change::Tempo(bpm) => {
                    notes.set_tempo(Tempo::new(bpm)?);
                    metronome.set_tempo(Tempo::new(bpm)?);
                }
                Change::Arrangement => {
                    let _ = notes.set_arrangement(impulse_arrangement(quarters()?)?);
                    let _ = metronome.set_arrangement(impulse_arrangement(resting()?)?);
                }
            }
        }
        struck.extend(render(&mut notes, 6_000));
        clicked.extend(render(&mut metronome, 6_000));
        let beats: Vec<_> = frames_of(&struck).into_iter().enumerate().map(|(beat, frame)| {
            (frame, if beat % 3 == 0 { Step::Accent } else { Step::Stroke })
        }).collect();
        let start = usize::try_from(clicks.beats_before())?;
        let end = match beats.get(start) {
            Some((frame, _)) if start > 0 => frame + 500,
            _ => struck.len(),
        };
        let expected = clicks_at(&clicks, &beats, struck.len());
        prop_assert_eq!(clicked.get(..end), expected.get(..end));
    }
}

#[test]
fn it_clicks_on_every_beat_and_the_first_of_a_bar_is_the_accent() -> TestResult {
    let mut sequencer = counted(".", CountIn::Off, 3)?;
    sequencer.play();
    assert_eq!(sequencer.transport(), Transport::Playing);
    let clicks: Vec<_> = (0..7)
        .map(|beat| {
            (
                beat * BEAT,
                if beat % 3 == 0 {
                    Step::Accent
                } else {
                    Step::Stroke
                },
            )
        })
        .collect();
    let expected = clicks_at(&metronome(CountIn::Off, 3)?, &clicks, 7 * BEAT);
    assert_eq!(render(&mut sequencer, 7 * BEAT), expected);
    Ok(())
}

#[test]
fn it_counts_before_the_tracks_start_and_clicks_on() -> TestResult {
    for (count_in, bars) in [(CountIn::OneBar, 1), (CountIn::TwoBars, 2)] {
        let mut sequencer = counted("X", count_in, 3)?;
        sequencer.play();
        assert_eq!(sequencer.transport(), Transport::CountingIn);
        let count = 3 * bars;
        assert_eq!(sequencer.count, count as u64);
        let frames = (count + 4) * BEAT;
        let clicks: Vec<_> = (0..count + 4)
            .map(|beat| {
                (
                    beat * BEAT,
                    if beat % 3 == 0 {
                        Step::Accent
                    } else {
                        Step::Stroke
                    },
                )
            })
            .collect();
        let mut expected = clicks_at(&metronome(count_in, 3)?, &clicks, frames);
        for slot in expected.iter_mut().skip(count * BEAT).step_by(BEAT) {
            *slot += 1.0;
        }
        assert_all_close(&render(&mut sequencer, frames), &expected, 1e-6);
        assert_eq!(sequencer.position(), Beats::from_integer(4));
    }
    Ok(())
}

#[test]
fn one_that_only_counts_in_is_silent_once_the_tracks_play() -> TestResult {
    let clicks = metronome(CountIn::OneBar, 3)?;
    let mut sequencer = quarters("X")?;
    let _ = sequencer.set_metronome(Some(clicks.clone().count_in_only()));
    sequencer.play();
    let count = [
        (0, Step::Accent),
        (BEAT, Step::Stroke),
        (2 * BEAT, Step::Stroke),
    ];
    let mut expected = clicks_at(&clicks, &count, 5 * BEAT);
    for slot in expected.iter_mut().skip(3 * BEAT).step_by(BEAT) {
        *slot += 1.0;
    }
    assert_all_close(&render(&mut sequencer, 5 * BEAT), &expected, 1e-6);
    // It can still be heard by itself, to choose its sound.
    let _ = sequencer.set_arrangement(impulse_arrangement(quarter_pattern(".")?)?);
    render(&mut sequencer, BEAT / 2);
    sequencer.click();
    let one = clicks_at(&clicks, &[(0, Step::Accent)], BEAT);
    assert_eq!(render(&mut sequencer, BEAT), one);
    Ok(())
}

#[test]
fn whether_it_clicks_while_the_tracks_play_can_change_while_they_do() -> TestResult {
    let clicks = metronome(CountIn::Off, 4)?;
    let mut sequencer = quarters(".")?;
    let _ = sequencer.set_metronome(Some(clicks.clone().count_in_only()));
    sequencer.play();
    assert_eq!(frames_of(&render(&mut sequencer, BEAT + BEAT / 2)), []);
    let _ = sequencer.set_metronome(Some(clicks.clone()));
    let next = [(BEAT / 2, Step::Stroke)];
    assert_eq!(
        render(&mut sequencer, BEAT),
        clicks_at(&clicks, &next, BEAT)
    );
    // The click that rings is left alone, and it is the last one.
    let _ = sequencer.set_metronome(Some(clicks.clone().count_in_only()));
    let rest = clicks_at(&clicks, &next, 3 * BEAT);
    assert_eq!(
        Some(render(&mut sequencer, 2 * BEAT).as_slice()),
        rest.get(BEAT..)
    );
    Ok(())
}

#[test]
fn the_position_of_a_count_is_how_far_the_start_is() -> TestResult {
    let mut sequencer = counted("X", CountIn::TwoBars, 2)?;
    sequencer.play();
    for left in [4.0, 3.5, 3.0, 2.5, 2.0, 1.5, 1.0, 0.5] {
        assert!((sequencer.start_beats_f64() + 4.0).abs() < 1e-9);
        assert!(
            (sequencer.position_beats_f64() + left).abs() < 1e-9,
            "{left}"
        );
        for track in [0, 1, 99] {
            assert!((sequencer.track_position_beats_f64(track) + left).abs() < 1e-9);
        }
        assert_eq!(sequencer.position(), Beats::from_integer(0));
        render(&mut sequencer, BEAT / 2);
    }
    render(&mut sequencer, BEAT / 2);
    assert_eq!(sequencer.position(), Beats::new(1, 2));
    // Until the end of the count was heard, the window has to know of it.
    assert!((sequencer.start_beats_f64() + 4.0).abs() < 1e-9);
    assert!((sequencer.position_beats_f64() - 0.5).abs() < 1e-9);
    assert!((sequencer.track_position_beats_f64(0) - 0.5).abs() < 1e-9);
    Ok(())
}

#[test]
fn stop_ends_a_count_and_the_next_play_counts_from_the_start() -> TestResult {
    let mut sequencer = counted("X", CountIn::OneBar, 4)?;
    sequencer.play();
    render(&mut sequencer, 2 * BEAT + BEAT / 2);
    sequencer.stop();
    assert_eq!(sequencer.transport(), Transport::Stopped);
    assert_eq!(
        (sequencer.count, sequencer.position()),
        (0, Beats::from_integer(0))
    );
    assert!(sequencer.position_beats_f64().abs() < 1e-9);
    assert_eq!(frames_of(&render(&mut sequencer, 4 * BEAT)), []);
    sequencer.play();
    assert!((sequencer.position_beats_f64() + 4.0).abs() < 1e-9);
    let first = render(&mut sequencer, BEAT);
    let accent = clicks_at(&metronome(CountIn::OneBar, 4)?, &[(0, Step::Accent)], BEAT);
    assert_eq!(first, accent);
    Ok(())
}

#[test]
fn play_while_the_tracks_play_counts_again_and_they_wait() -> TestResult {
    let mut sequencer = quarters("X")?;
    let _ = sequencer.set_metronome(Some(silent(CountIn::OneBar, 2)?));
    sequencer.play();
    // The track is half a beat before its next stroke, which nobody hears.
    render(&mut sequencer, 2 * BEAT + BEAT / 2);
    assert_eq!(sequencer.transport(), Transport::Playing);
    sequencer.play();
    assert_eq!(sequencer.transport(), Transport::CountingIn);
    let out = render(&mut sequencer, 4 * BEAT);
    assert_eq!(frames_of(&out), [2 * BEAT, 3 * BEAT]);
    // Every Play goes by the metronome there is by then.
    for (count_in, count) in [(CountIn::OneBar, 1), (CountIn::Off, 0)] {
        let _ = sequencer.set_metronome(Some(silent(count_in, 1)?));
        sequencer.play();
        assert_eq!(sequencer.count, count);
        assert_eq!(
            frames_of(&render(&mut sequencer, 2 * BEAT)).len(),
            2 - usize::try_from(count)?
        );
    }
    Ok(())
}

#[test]
fn a_tempo_change_while_it_counts_keeps_the_place() -> TestResult {
    let mut sequencer = quarters("X")?;
    let _ = sequencer.set_metronome(Some(silent(CountIn::OneBar, 2)?));
    sequencer.play();
    render(&mut sequencer, BEAT);
    sequencer.set_tempo(Tempo::new(240)?);
    assert!((sequencer.position_beats_f64() + 1.0).abs() < 1e-9);
    // One beat of the count is left, and it lasts half as long.
    assert_eq!(
        frames_of(&render(&mut sequencer, BEAT + 1)),
        [BEAT / 2, BEAT]
    );
    Ok(())
}

#[test]
fn a_new_pattern_while_it_counts_is_what_starts_after_it() -> TestResult {
    let mut sequencer = quarters("X")?;
    let _ = sequencer.set_metronome(Some(silent(CountIn::OneBar, 2)?));
    sequencer.play();
    render(&mut sequencer, BEAT / 2);
    let other = arrangement_of(quarter_pattern(".X")?, &[0.5])?;
    let _ = sequencer.set_arrangement(other);
    assert_eq!(sequencer.transport(), Transport::CountingIn);
    let out = render(&mut sequencer, 4 * BEAT);
    assert_eq!(frames_of(&out), [2 * BEAT + BEAT / 2]);
    assert!((sample_at(&out, 2 * BEAT + BEAT / 2) - 0.5).abs() < 1e-6);
    Ok(())
}

#[test]
fn without_a_metronome_there_is_nothing_to_wait_for() -> TestResult {
    let mut sequencer = quarters("X")?;
    let _ = sequencer.set_metronome(Some(silent(CountIn::TwoBars, 4)?));
    sequencer.play();
    render(&mut sequencer, BEAT + 7);
    assert!(sequencer.set_metronome(None).is_some());
    assert_eq!(
        (sequencer.transport(), sequencer.count),
        (Transport::Playing, 0)
    );
    assert_eq!(frames_of(&render(&mut sequencer, BEAT + 1)), [0, BEAT]);
    Ok(())
}

#[test]
fn switching_it_off_starts_nothing_and_stops_nothing() -> TestResult {
    let mut sequencer = quarters("X")?;
    let _ = sequencer.set_metronome(Some(silent(CountIn::OneBar, 4)?));
    let _ = sequencer.set_metronome(None);
    assert_eq!(sequencer.transport(), Transport::Stopped);
    assert_eq!(frames_of(&render(&mut sequencer, 2 * BEAT)), []);
    let _ = sequencer.set_metronome(Some(silent(CountIn::Off, 4)?));
    sequencer.play();
    render(&mut sequencer, BEAT + BEAT / 2);
    let _ = sequencer.set_metronome(None);
    assert_eq!(sequencer.transport(), Transport::Playing);
    assert_eq!(sequencer.position(), Beats::new(3, 2));
    assert_eq!(frames_of(&render(&mut sequencer, BEAT)), [BEAT / 2]);
    Ok(())
}

#[test]
fn a_beat_that_is_over_and_was_not_rendered_yet_still_clicks() -> TestResult {
    // At 113 beats a minute beat 1 is at 4247.8 frames, so its click falls on 4248.
    let clicks = metronome(CountIn::Off, 4)?;
    let expected = clicks_at(&clicks, &[(0, Step::Stroke)], 500);
    let changes: [fn(&mut Sequencer); 2] = [
        |sequencer| sequencer.set_tempo(Tempo::clamped(90)),
        |sequencer| drop(sequencer.set_arrangement(Arrangement::default())),
    ];
    for change in changes {
        let mut sequencer = sequencer(RATE, 113, quarter_pattern(".")?)?;
        let _ = sequencer.set_metronome(Some(clicks.clone()));
        sequencer.play();
        render(&mut sequencer, 4_248);
        change(&mut sequencer);
        assert_eq!(render(&mut sequencer, 500), expected);
    }
    Ok(())
}

#[test]
fn one_that_is_new_while_the_tracks_play_clicks_from_the_next_beat() -> TestResult {
    let mut sequencer = quarters(".")?;
    sequencer.play();
    render(&mut sequencer, BEAT + BEAT / 2);
    let clicks = metronome(CountIn::TwoBars, 3)?;
    assert!(sequencer.set_metronome(Some(clicks.clone())).is_none());
    assert_eq!(
        (sequencer.transport(), sequencer.count),
        (Transport::Playing, 0)
    );
    // Beat 2 is the last of its bar, and beat 3 the first of the next.
    let next = [(BEAT / 2, Step::Stroke), (BEAT / 2 + BEAT, Step::Accent)];
    let out = render(&mut sequencer, 2 * BEAT);
    assert_eq!(out, clicks_at(&clicks, &next, 2 * BEAT));
    Ok(())
}

#[test]
fn other_settings_while_it_counts_leave_its_length() -> TestResult {
    let mut sequencer = counted("X", CountIn::OneBar, 4)?;
    sequencer.play();
    render(&mut sequencer, BEAT / 2);
    let clicks = metronome(CountIn::TwoBars, 3)?;
    let _ = sequencer.set_metronome(Some(clicks.clone().count_in_only()));
    assert_eq!(sequencer.count, 4);
    // Three beats before the start a bar of three begins.
    let next = [
        (BEAT / 2, Step::Accent),
        (BEAT / 2 + BEAT, Step::Stroke),
        (BEAT / 2 + 2 * BEAT, Step::Stroke),
    ];
    let frames = 3 * BEAT + BEAT / 2;
    let out = render(&mut sequencer, frames);
    assert_eq!(out, clicks_at(&clicks, &next, frames));
    assert_eq!(sequencer.transport(), Transport::CountingIn);
    // From there on only the track is heard.
    assert_eq!(frames_of(&render(&mut sequencer, BEAT)), [0]);
    assert_eq!(sequencer.transport(), Transport::Playing);
    Ok(())
}

#[test]
fn another_volume_leaves_the_click_that_rings_and_no_beat_out() -> TestResult {
    // At 113 beats a minute a beat lasts 4247.8 frames, so beat 1 falls on 4248: it is
    // over, and not rendered yet, when the volume changes.
    let mut sequencer = sequencer(RATE, 113, quarter_pattern(".")?)?;
    let clicks = metronome(CountIn::Off, 4)?;
    let _ = sequencer.set_metronome(Some(clicks.clone()));
    sequencer.play();
    let half = Metronome::new(ClickSound::Click, RATE, 0.5, bar(3)?, CountIn::TwoBars);
    let mut out = render(&mut sequencer, 100);
    assert!(sequencer.set_metronome(Some(half.clone())).is_some());
    out.extend(render(&mut sequencer, 4_148));
    assert!(sequencer.set_metronome(Some(half.clone())).is_some());
    out.extend(render(&mut sequencer, 500));
    let mut expected = clicks_at(&clicks, &[(0, Step::Accent)], out.len());
    let later = clicks_at(&half, &[(4_248, Step::Stroke)], out.len());
    for (slot, sample) in expected.iter_mut().zip(later) {
        *slot += sample;
    }
    assert_eq!(out, expected);
    Ok(())
}

#[test]
fn a_click_that_has_to_go_fades_out() -> TestResult {
    let beep = || {
        Ok::<_, TestCaseError>(Metronome::new(
            ClickSound::Beep,
            RATE,
            1.0,
            bar(4)?,
            CountIn::Off,
        ))
    };
    let fade = 24;
    let played = 40;
    let whole = clicks_at(&beep()?, &[(0, Step::Accent)], 2 * played);
    let goes: [fn(&mut Sequencer) -> TestResult; 3] = [
        |sequencer| {
            let _ = sequencer.set_metronome(None);
            Ok(())
        },
        |sequencer| {
            let _ = sequencer.set_metronome(Some(metronome(CountIn::Off, 4)?));
            Ok(())
        },
        // Here the next click starts at once, and the rest of the old one fades below it.
        |sequencer| {
            sequencer.play();
            Ok(())
        },
    ];
    for (index, go) in goes.into_iter().enumerate() {
        let mut sequencer = quarters(".")?;
        let _ = sequencer.set_metronome(Some(beep()?));
        sequencer.play();
        assert_eq!(
            render(&mut sequencer, played),
            whole.get(..played).unwrap_or_default()
        );
        go(&mut sequencer)?;
        let mut out = render(&mut sequencer, played);
        if index == 2 {
            for (slot, sample) in out.iter_mut().zip(&whole) {
                *slot -= sample;
            }
        }
        let rest = whole.iter().skip(played);
        let expected: Vec<f32> = rest
            .zip((0..=fade).rev().chain(std::iter::repeat(0)))
            .map(|(sample, left)| sample * f32::from(u8::try_from(left).unwrap_or(0)) / 24.0)
            .collect();
        assert_all_close(&out, &expected, 1e-6);
        assert!(expected.iter().take(5).any(|sample| sample.abs() > 0.1));
    }
    Ok(())
}

#[test]
fn a_click_that_rings_when_it_stops_rings_out() -> TestResult {
    let mut sequencer = counted(".", CountIn::Off, 4)?;
    sequencer.play();
    let mut out = render(&mut sequencer, 50);
    sequencer.stop();
    out.extend(render(&mut sequencer, 2 * BEAT));
    let clicks = metronome(CountIn::Off, 4)?;
    assert_eq!(out, clicks_at(&clicks, &[(0, Step::Accent)], out.len()));
    Ok(())
}

#[test]
fn cancelling_an_unheard_preview_leaves_the_ringing_click_intact() -> TestResult {
    let clicks = metronome(CountIn::Off, 4)?;
    let mut sequencer = counted(".", CountIn::Off, 4)?;
    sequencer.play();
    let mut out = render(&mut sequencer, 50);
    sequencer.click();
    sequencer.render(&mut []);
    sequencer.stop();
    out.extend(render(&mut sequencer, BEAT));
    let expected = clicks_at(&clicks, &[(0, Step::Accent)], out.len());
    assert_all_close(&out, &expected, 0.0);
    Ok(())
}

#[test]
fn a_scheduled_beat_takes_precedence_over_a_preview_at_the_same_sample() -> TestResult {
    let mut sequencer = counted(".", CountIn::Off, 4)?;
    sequencer.play();
    let mut out = render(&mut sequencer, BEAT);
    sequencer.click();
    out.extend(render(&mut sequencer, BEAT));
    let clicks = metronome(CountIn::Off, 4)?;
    let expected = clicks_at(
        &clicks,
        &[(0, Step::Accent), (BEAT, Step::Stroke)],
        out.len(),
    );
    assert_all_close(&out, &expected, 0.0);
    Ok(())
}

#[test]
fn a_click_can_be_heard_without_playing() -> TestResult {
    let mut sequencer = quarters("X")?;
    sequencer.click();
    assert_eq!(frames_of(&render(&mut sequencer, BEAT)), []);
    let clicks = metronome(CountIn::OneBar, 4)?;
    // Installing a metronome before the next buffer must not make an
    // earlier request audible.
    sequencer.click();
    let _ = sequencer.set_metronome(Some(clicks.clone()));
    assert_eq!(frames_of(&render(&mut sequencer, BEAT)), []);
    sequencer.click();
    let out = render(&mut sequencer, 2 * BEAT);
    assert_eq!(out, clicks_at(&clicks, &[(0, Step::Accent)], 2 * BEAT));
    assert_eq!(sequencer.transport(), Transport::Stopped);
    Ok(())
}

#[test]
fn an_unheard_test_click_cannot_leak_across_play_or_stop() -> TestResult {
    let mut seq = quarters(".")?;
    let only = metronome(CountIn::Off, 4)?.count_in_only();
    let _ = seq.set_metronome(Some(only));
    seq.click();
    seq.play();
    assert_eq!(frames_of(&render(&mut seq, BEAT)), []);
    seq.click();
    seq.stop();
    assert_eq!(frames_of(&render(&mut seq, BEAT)), []);
    Ok(())
}

#[test]
fn a_click_that_nobody_heard_yet_makes_way_without_a_trace() -> TestResult {
    let clicks = metronome(CountIn::OneBar, 4)?;
    let once = clicks_at(&clicks, &[(0, Step::Accent)], BEAT);
    let mut sequencer = quarters("X")?;
    let _ = sequencer.set_metronome(Some(clicks));
    sequencer.click();
    sequencer.click();
    sequencer.play();
    assert_eq!(render(&mut sequencer, BEAT), once);
    // Nor does it wait for the next metronome.
    sequencer.stop();
    render(&mut sequencer, BEAT);
    sequencer.click();
    let _ = sequencer.set_metronome(None);
    let _ = sequencer.set_metronome(Some(metronome(CountIn::OneBar, 4)?));
    assert_eq!(frames_of(&render(&mut sequencer, BEAT)), []);
    Ok(())
}

#[test]
fn a_click_goes_through_the_strip_of_no_track() -> TestResult {
    let muted = StripSettings::new(0.0, EqSettings::FLAT);
    let arrangement = arrangement_of(quarter_pattern("X")?, &[1.0; 50])?;
    let mut sequencer = quarters("X")?;
    let _ = sequencer.set_arrangement(Arrangement::with_strips(arrangement, vec![muted]));
    let clicks = metronome(CountIn::OneBar, 1)?;
    let _ = sequencer.set_metronome(Some(clicks.clone()));
    sequencer.play();
    let out = render(&mut sequencer, 2 * BEAT);
    let beats = [(0, Step::Accent), (BEAT, Step::Accent)];
    assert_eq!(out, clicks_at(&clicks, &beats, 2 * BEAT));
    Ok(())
}

/// What is heard after a click that rings has to go, with the track at this volume.
fn end_of_a_click(volume: f32) -> Result<Vec<f32>, TestCaseError> {
    let strip = StripSettings::new(volume, EqSettings::FLAT);
    let arrangement = arrangement_of(quarter_pattern(".")?, &[1.0])?;
    let mut sequencer = counted(".", CountIn::Off, 4)?;
    let _ = sequencer.set_arrangement(arrangement.with_strips(vec![strip]));
    sequencer.click();
    render(&mut sequencer, 40);
    let _ = sequencer.set_metronome(None);
    Ok(render(&mut sequencer, 40))
}

#[test]
fn the_end_of_a_click_goes_through_the_strip_of_no_track() -> TestResult {
    let end = end_of_a_click(1.0)?;
    assert!(end.iter().any(|sample| sample.abs() > 0.01));
    assert_eq!(end_of_a_click(0.0)?, end);
    Ok(())
}

#[test]
fn a_click_that_had_to_go_is_not_heard_again_at_the_next_beat() -> TestResult {
    let mut sequencer = counted(".", CountIn::Off, 4)?;
    sequencer.play();
    render(&mut sequencer, 40);
    let beep = Metronome::new(ClickSound::Beep, RATE, 1.0, bar(4)?, CountIn::Off);
    let _ = sequencer.set_metronome(Some(beep.clone()));
    render(&mut sequencer, BEAT - 40);
    let next = clicks_at(&beep, &[(0, Step::Stroke)], BEAT);
    assert_eq!(render(&mut sequencer, BEAT), next);
    Ok(())
}

#[test]
fn two_clicks_that_have_to_go_fade_side_by_side() -> TestResult {
    let beep = Metronome::new(ClickSound::Beep, RATE, 1.0, bar(4)?, CountIn::Off);
    let click = metronome(CountIn::Off, 4)?;
    // Each of them alone: `played` frames of it, and then its end.
    let alone = |clicks: &Metronome, played| {
        let mut sequencer = quarters(".")?;
        let _ = sequencer.set_metronome(Some(clicks.clone()));
        sequencer.click();
        let mut out = render(&mut sequencer, played);
        let _ = sequencer.set_metronome(None);
        out.extend(render(&mut sequencer, 40));
        Ok::<_, TestCaseError>(out)
    };
    let (first, second) = (alone(&beep, 40)?, alone(&click, 10)?);
    let mut sequencer = quarters(".")?;
    let _ = sequencer.set_metronome(Some(beep));
    sequencer.click();
    render(&mut sequencer, 40);
    let _ = sequencer.set_metronome(Some(click));
    sequencer.click();
    let mut out = render(&mut sequencer, 10);
    let _ = sequencer.set_metronome(None);
    out.extend(render(&mut sequencer, 30));
    let rest = first.iter().skip(40);
    let expected: Vec<f32> = rest.zip(&second).map(|(a, b)| a + b).collect();
    assert_all_close(&out, &expected, 1e-6);
    Ok(())
}

#[test]
fn a_count_in_that_is_switched_off_while_it_counts_goes_on_to_its_end() -> TestResult {
    let mut sequencer = quarters("X")?;
    let _ = sequencer.set_metronome(Some(silent(CountIn::OneBar, 2)?));
    sequencer.play();
    render(&mut sequencer, BEAT / 2);
    let _ = sequencer.set_metronome(Some(silent(CountIn::Off, 2)?));
    let out = render(&mut sequencer, 2 * BEAT);
    assert_eq!(frames_of(&out), [BEAT + BEAT / 2]);
    Ok(())
}

#[test]
fn a_track_with_its_own_tempo_starts_with_the_others_after_a_count() -> TestResult {
    let own = || {
        let tracks = pattern(vec![
            track("X", StepDuration::QUARTER)?,
            track("X", StepDuration::QUARTER)?,
        ]);
        let at_90 = vec![None, Some(Tempo::new(90)?)];
        let arrangement = arrangement_of(tracks, &[0.5])?;
        Ok::<_, TestCaseError>(arrangement.with_own_tempo_tracks(Tempo::new(120)?, at_90))
    };
    let (mut plain, mut counts) = (quarters("X")?, quarters("X")?);
    let _ = counts.set_metronome(Some(silent(CountIn::OneBar, 2)?));
    for sequencer in [&mut plain, &mut counts] {
        let _ = sequencer.set_arrangement(own()?);
        sequencer.play();
    }
    assert_eq!(frames_of(&render(&mut counts, 2 * BEAT)), []);
    assert_eq!(render(&mut counts, 4 * BEAT), render(&mut plain, 4 * BEAT));
    let place = plain.track_position_beats_f64(1);
    assert!((place - 3.0).abs() < 1e-9);
    assert!((counts.track_position_beats_f64(1) - place).abs() < 1e-9);
    Ok(())
}

#[test]
fn swing_starts_after_the_count_in_and_leaves_the_click_on_each_beat() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let step = StepDuration::EIGHTH.swung(Swing::Eighth(SwingAmount::DEFAULT));
    let mut player = sequencer(RATE, 120, pattern(vec![track(".X", step)?]))?;
    let click = metronome(CountIn::OneBar, 2)?;
    let mut expected = clicks_at(
        &click,
        &[
            (0, Step::Accent),
            (BEAT, Step::Stroke),
            (2 * BEAT, Step::Accent),
            (3 * BEAT, Step::Stroke),
        ],
        4 * BEAT,
    );
    let _ = player.set_metronome(Some(click));
    player.play();
    for frame in [10_400, 14_400] {
        let hit = expected
            .get_mut(frame)
            .ok_or(TestCaseError::fail("missing frame"))?;
        *hit += 1.0;
    }
    assert_eq!(render(&mut player, 4 * BEAT), expected);
    Ok(())
}

#[test]
fn stopping_an_edited_count_rewinds_every_track_clock() -> TestResult {
    let (master, own) = (Tempo::new(120)?, Tempo::new(60)?);
    let mut player = counted("X", CountIn::OneBar, 4)?;
    player.play();
    render(&mut player, BEAT);
    let tracks = pattern(vec![
        track("X", StepDuration::EIGHTH)?,
        track("X", StepDuration::QUARTER)?,
    ]);
    let _ = player.set_arrangement(
        impulse_arrangement(tracks)?.with_own_tempo_tracks(master, vec![None, Some(own)]),
    );
    player.set_tempo(Tempo::new(100)?);
    player.stop();
    assert!(player.position_beats_f64().abs() < 1e-9);
    for index in 0..2 {
        assert!(player.track_position_beats_f64(index).abs() < 1e-9);
    }
    Ok(())
}
