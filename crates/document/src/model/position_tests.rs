//! Tests of the playback position.

use std::error::Error;
use std::time::Duration;

use syzygy_audio::MAX_TRACKS;
use syzygy_engine::Instrument;

use super::test_support::{ride_and_hat, tempo};
use super::{Position, StepChoice, TrackTiming, seconds_until_visible_change};
use crate::fixtures::{four_tracks, row, row_mut, sixteenths};

#[test]
fn a_delayed_position_is_the_rendered_one_minus_the_latency() {
    let rows = four_tracks().rows;
    let rendered = Position::steady(2.0);
    // 500 ms at 120 bpm is one beat.
    let heard = rendered.delayed(Duration::from_millis(500), tempo(120), &rows);
    assert_eq!(heard, Position::steady(1.0));
    assert_eq!(
        rendered.delayed(Duration::ZERO, tempo(120), &rows),
        rendered
    );
    // Saturates at the start.
    let start = rendered.delayed(Duration::from_secs(10), tempo(120), &rows);
    assert_eq!(start, Position::steady(0.0));
}

#[test]
fn a_track_with_its_own_tempo_is_delayed_by_beats_of_its_own() {
    let mut model = ride_and_hat();
    model.set_own_bpm(0, Some(tempo(60)));
    let heard = Position::steady(2.0).delayed(Duration::from_millis(500), tempo(120), &model.rows);
    // The master and the others go back a beat; the track at 60 bpm half a beat.
    assert!((heard.beats - 1.0).abs() < 1e-9);
    assert!((heard.of_track(0) - 1.5).abs() < 1e-9);
    assert!((heard.of_track(1) - 1.0).abs() < 1e-9);
    // A track that does not exist is at the master position.
    assert!((heard.of_track(MAX_TRACKS) - heard.beats).abs() < 1e-12);
}

#[test]
fn the_playhead_and_the_wake_up_follow_the_delayed_position() -> Result<(), Box<dyn Error>> {
    let model = ride_and_hat();
    let ride = row(&model, 0)?;
    // 100 bpm, sixteenths of 0.25 beat = 150 ms. Rendered 0.30 s in
    // (step 2); with 100 ms latency the listener hears 0.20 s (step 1).
    let rendered = Position::steady(0.5);
    assert_eq!(rendered.playhead_step(0, ride), 2);
    let heard = rendered.delayed(Duration::from_millis(100), tempo(100), &model.rows);
    assert_eq!(heard.playhead_step(0, ride), 1);
    // The next change is 100 ms away for the delayed position (0.20 s -> 0.30 s),
    // and the same step edge arrives 100 ms later than for the rendered one.
    let wait = seconds_until_visible_change(&heard, &model.rows, tempo(100)).ok_or("no wake-up")?;
    assert!((wait - 0.1).abs() < 1e-9, "{wait}");
    Ok(())
}

#[test]
fn playhead_follows_the_position() -> Result<(), Box<dyn Error>> {
    let model = ride_and_hat();
    let hihat = row(&model, 1)?;
    // 1/16 steps: step 0 for the first quarter beat, then 1, 2, 3, then wrap.
    assert_eq!(Position::steady(0.0).playhead_step(0, hihat), 0);
    assert_eq!(Position::steady(0.26).playhead_step(0, hihat), 1);
    assert_eq!(Position::steady(0.99).playhead_step(0, hihat), 3);
    assert_eq!(Position::steady(1.0).playhead_step(0, hihat), 0);
    assert_eq!(Position::steady(1.5).playhead_step(0, hihat), 2);
    Ok(())
}

#[test]
fn playhead_uses_the_effective_step() -> Result<(), Box<dyn Error>> {
    let mut model = sixteenths(&[(Instrument::Ride, "X..")]);
    model.set_own_bpm(0, Some(tempo(200)));
    let ride = row(&model, 0)?;
    // At 200 against 100 a 1/16 step is 1/8 master beat, but the row's own
    // clock counts its own beats: step 1 starts at 0.25 of them.
    assert_eq!(Position::steady(0.26).playhead_step(0, ride), 1);
    assert_eq!(Position::steady(0.13).playhead_step(0, ride), 0);
    Ok(())
}

#[test]
fn tuplet_playheads_and_redraws_cross_the_same_boundary() -> Result<(), Box<dyn Error>> {
    let mut model = sixteenths(&[(Instrument::Ride, "X.xxx")]);
    row_mut(&mut model, 0)?.step = StepChoice::Tuplet {
        strokes: 5,
        beats: 4,
    };
    // At 120 bpm and 48 kHz, the fourth step starts at frame 57,600.
    let ride = row(&model, 0)?;
    for (frame, index) in [(57_599, 2), (57_600, 3), (57_601, 3)] {
        assert_eq!(
            Position::steady(f64::from(frame) / 24_000.0).playhead_step(0, ride),
            index
        );
    }
    // From 2.4 the next change is the readout at beat 3.
    assert_seconds(
        seconds_until_visible_change(&Position::steady(2.4), &model.rows, tempo(120)),
        0.3,
    )?;
    // An awkward ratio can round either way. Check both sides of every
    // displayed boundary, including the wrap to the start of the cell.
    let mut model = sixteenths(&[(Instrument::Snare, "X............")]);
    let snare = row_mut(&mut model, 0)?;
    snare.step = StepChoice::Tuplet {
        strokes: 13,
        beats: 4,
    };
    for index in 1_u16..=52 {
        let at = f64::from(4 * index) / 13.0;
        assert_eq!(
            Position::steady(at.next_down()).playhead_step(0, snare),
            usize::from((index - 1) % 13)
        );
        assert_eq!(
            Position::steady(at).playhead_step(0, snare),
            usize::from(index % 13)
        );
        assert_eq!(
            Position::steady(at.next_up()).playhead_step(0, snare),
            usize::from(index % 13)
        );
    }
    Ok(())
}

#[test]
fn the_next_visible_change_of_an_own_tempo_row_is_counted_on_its_own_clock()
-> Result<(), Box<dyn Error>> {
    let mut model = sixteenths(&[(Instrument::Ride, "X..")]);
    model.set_own_bpm(0, Some(tempo(120)));
    // The row is 0.2 of its own beats in. At 120 bpm a sixteenth (0.25
    // beat) lasts 0.125 s, so the next one is 0.05 beats or 0.025 s away,
    // although the master beats (300 bpm) say otherwise.
    let mut position = Position::steady(0.3);
    for beats in position.tracks.iter_mut().take(1) {
        *beats = 0.2;
    }
    assert_seconds(
        seconds_until_visible_change(&position, &model.rows, tempo(300)),
        0.025,
    )
}

#[test]
fn playhead_survives_nonsense() -> Result<(), Box<dyn Error>> {
    let model = four_tracks();
    let kick = row(&model, 3)?;
    for position in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -3.2, -0.0] {
        assert_eq!(Position::steady(position).playhead_step(0, kick), 0);
    }
    assert!(Position::steady(1.0e300).playhead_step(0, kick) < kick.cell.len().get());
    assert!(Position::steady(f64::MAX).playhead_step(0, kick) < kick.cell.len().get());
    Ok(())
}

fn assert_seconds(actual: Option<f64>, expected: f64) -> Result<(), Box<dyn Error>> {
    let actual = actual.ok_or("no change expected")?;
    assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    Ok(())
}

#[test]
fn the_next_visible_change_is_the_next_sixteenth() -> Result<(), Box<dyn Error>> {
    let model = four_tracks();
    // At 100 bpm a sixteenth is 0.25 beats: 0.15 s.
    let next = seconds_until_visible_change(&Position::steady(0.0), &model.rows, tempo(100));
    assert_seconds(next, 0.15)?;
    // A tenth of a beat in, 0.15 beats are left: 0.09 s.
    let next = seconds_until_visible_change(&Position::steady(0.1), &model.rows, tempo(100));
    assert_seconds(next, 0.09)?;
    Ok(())
}

#[test]
fn the_next_visible_change_can_be_the_next_whole_beat() -> Result<(), Box<dyn Error>> {
    let mut model = four_tracks();
    model.rows.truncate(1);
    let row = model.rows.first_mut().ok_or("no row")?;
    row.step = StepChoice::Tuplet {
        strokes: 1,
        beats: 8,
    };
    // Steps are 8 beats long, so the readout at beat 1 is next: 0.5 beats at 120 bpm.
    let next = seconds_until_visible_change(&Position::steady(0.5), &model.rows, tempo(120));
    assert_seconds(next, 0.25)?;
    Ok(())
}

#[test]
fn the_next_visible_change_follows_the_fastest_row() -> Result<(), Box<dyn Error>> {
    let mut model = ride_and_hat();
    let row = model.rows.get_mut(1).ok_or("no second row")?;
    row.step = StepChoice::Tuplet {
        strokes: 32,
        beats: 1,
    };
    // A step of 1/32 beat at 120 bpm is 1/64 s.
    let next = seconds_until_visible_change(&Position::steady(0.0), &model.rows, tempo(120));
    assert_seconds(next, 1.0 / 64.0)?;
    Ok(())
}

#[test]
fn the_next_visible_change_waits_for_a_readout_without_tracks() -> Result<(), Box<dyn Error>> {
    // No rows: only the beat readout can change. Half a beat at 60 bpm is half a second.
    assert_seconds(
        seconds_until_visible_change(&Position::steady(0.5), &[], tempo(60)),
        0.5,
    )
}

#[test]
fn the_next_visible_change_survives_nonsense() {
    let model = four_tracks();
    for position in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(
            seconds_until_visible_change(&Position::steady(position), &model.rows, tempo(100)),
            None
        );
    }
}

/// A count-in of four beats, `left` beats before the tracks start.
fn counting(left: f64) -> Position {
    Position {
        start: -4.0,
        ..Position::steady(-left)
    }
}

#[test]
fn a_count_in_is_heard_to_its_end_and_nothing_before_it() {
    // At 120 beats a minute half a second is one beat.
    let heard = |left| counting(left).delayed(Duration::from_millis(500), tempo(120), &[]);
    assert_eq!(heard(1.5), counting(2.5));
    assert_eq!(heard(4.0), counting(4.0));
    assert_eq!(heard(3.5), counting(4.0));
    // The tracks were rendered already, and the last beat of the count is heard.
    let end = heard(-0.25);
    assert_eq!(end, counting(0.75));
    assert!(end.is_counting_in());
    assert!(!heard(-1.0).is_counting_in());
    // Without a count nothing is heard of a beat before the first one.
    let start = Position::steady(0.25).delayed(Duration::from_millis(500), tempo(120), &[]);
    assert_eq!(start, Position::steady(0.0));
    assert!(!start.is_counting_in());
}

#[test]
fn while_it_counts_only_the_number_changes_and_the_tracks_wait() -> Result<(), Box<dyn Error>> {
    let rows = four_tracks().rows;
    // A beat takes 0.6 seconds, and the tracks have steps that are shorter.
    for (left, wait) in [(4.0, 0.6), (3.25, 0.15), (0.5, 0.3)] {
        let next = seconds_until_visible_change(&counting(left), &rows, tempo(100));
        assert_seconds(next, wait)?;
    }
    Ok(())
}

#[test]
fn swing_follows_the_published_pair_through_a_cell_and_wakes_on_its_boundary()
-> Result<(), Box<dyn Error>> {
    use syzygy_engine::{Swing, SwingAmount};
    let mut model = sixteenths(&[(Instrument::Kick, "X..")]);
    row_mut(&mut model, 0)?.own_bpm = Some(tempo(60));
    let kick = row(&model, 0)?;
    let mut position = Position::steady(0.7);
    *position.timing.first_mut().ok_or("swing")? = Some(TrackTiming {
        cell_len: kick.cell.len(),
        step: kick.timing(Swing::Eighth(SwingAmount::new(75).ok_or("amount")?)),
        tempo: tempo(60),
    });
    assert_eq!(position.playhead_step(0, kick), 1);
    assert_eq!(
        seconds_until_visible_change(&position, &model.rows, tempo(120)),
        Some(0.75 - 0.7)
    );
    *position.tracks.first_mut().ok_or("clock")? = 0.75;
    assert_eq!(position.playhead_step(0, kick), 2);
    assert_eq!(
        seconds_until_visible_change(&position, &model.rows, tempo(120)),
        Some(0.125)
    );
    *position.timing.first_mut().ok_or("swing")? = Some(TrackTiming {
        cell_len: kick.cell.len(),
        step: kick.timing(Swing::Sixteenth(SwingAmount::TRIPLET)),
        tempo: tempo(60),
    });
    for (i, n) in (1..).zip([2, 3, 5, 6, 8, 9, 11]) {
        let beat = f64::from(n) / 6.0;
        *position.tracks.first_mut().ok_or("clock")? = beat.next_down();
        assert_eq!(position.playhead_step(0, kick), (i - 1) % 3);
        *position.tracks.first_mut().ok_or("clock")? = beat;
        assert_eq!(position.playhead_step(0, kick), i % 3);
    }
    Ok(())
}

#[test]
fn swing_finishes_the_beat_when_the_new_grid_is_an_equivalent_tuplet() -> Result<(), Box<dyn Error>>
{
    use syzygy_engine::{Swing, SwingAmount};
    let mut model = sixteenths(&[(Instrument::Kick, ".X")]);
    let kick = row_mut(&mut model, 0)?;
    for strokes in [2, 4] {
        kick.step = StepChoice::Tuplet { strokes, beats: 1 };
        let (beat, swing) = if strokes == 2 {
            (0.6, Swing::Eighth(SwingAmount::TRIPLET))
        } else {
            (0.3, Swing::Sixteenth(SwingAmount::TRIPLET))
        };
        let mut position = Position::steady(beat);
        let grid = if strokes == 2 {
            StepChoice::Eighth
        } else {
            StepChoice::Sixteenth
        };
        *position.timing.first_mut().ok_or("track")? = Some(TrackTiming {
            cell_len: kick.cell.len(),
            step: grid.duration().swung(swing),
            tempo: tempo(120),
        });
        assert_eq!(position.playhead_step(0, kick), 0);
        assert_eq!(Position::steady(beat).playhead_step(0, kick), 1);
    }
    Ok(())
}

#[test]
fn the_swing_boundary_survives_three_beats_of_output_latency() -> Result<(), Box<dyn Error>> {
    use syzygy_engine::{Swing, SwingAmount};
    let mut model = sixteenths(&[(Instrument::Kick, ".X")]);
    let kick = row_mut(&mut model, 0)?;
    kick.step = StepChoice::Eighth;
    // At 48 kHz, frame 33,120 minus 21,600 frames lands at 11,520.
    let mut position = Position::steady(4.6).delayed(Duration::from_millis(450), tempo(400), &[]);
    *position.timing.first_mut().ok_or("track")? = Some(TrackTiming {
        cell_len: kick.cell.len(),
        step: kick.timing(Swing::Eighth(SwingAmount::DEFAULT)),
        tempo: tempo(400),
    });
    assert_eq!(position.playhead_step(0, kick), 1);
    Ok(())
}

#[test]
fn latency_at_an_exact_step_keeps_both_neighbouring_frames_distinct() -> Result<(), Box<dyn Error>>
{
    use syzygy_engine::{Swing, SwingAmount};
    let mut model = sixteenths(&[(Instrument::Kick, "X...")]);
    let row = row_mut(&mut model, 0)?;
    for (bpm, frame, delay, grid, swing) in [
        (100, 29_568, 16, StepChoice::Quarter, Swing::Straight),
        (90, 72_960, 20, StepChoice::Sixteenth, Swing::Straight),
        (
            120,
            15_360,
            10,
            StepChoice::Eighth,
            Swing::Eighth(SwingAmount::new(62).ok_or("amount")?),
        ),
        (
            60,
            15_360,
            10,
            StepChoice::Sixteenth,
            Swing::Sixteenth(SwingAmount::new(62).ok_or("amount")?),
        ),
    ] {
        row.step = grid;
        for offset in [-1, 0, 1] {
            let at = f64::from(frame + offset) * f64::from(bpm) / (48_000.0 * 60.0);
            let mut heard =
                Position::steady(at).delayed(Duration::from_millis(delay), tempo(bpm), &[]);
            *heard.timing.first_mut().ok_or("track")? = Some(TrackTiming {
                cell_len: row.cell.len(),
                step: row.timing(swing),
                tempo: tempo(bpm),
            });
            assert_eq!(
                heard.playhead_step(0, row),
                usize::from(offset >= 0),
                "{bpm} BPM at {frame} + {offset}"
            );
        }
    }
    Ok(())
}

#[test]
fn the_readout_waits_for_the_published_master_even_without_tracks() -> Result<(), Box<dyn Error>> {
    let mut position = Position::steady(0.75);
    position.master = Some(tempo(120));
    assert_seconds(
        seconds_until_visible_change(&position, &[], tempo(20)),
        0.125,
    )
}

#[test]
fn scaled_swing_changes_the_playhead_and_redraw_at_the_same_instant() -> Result<(), Box<dyn Error>>
{
    use syzygy_engine::{StepDuration, Swing, SwingAmount};
    let model = sixteenths(&[(Instrument::Kick, "X...")]);
    let kick = row(&model, 0)?;
    let mut pos = Position::steady(1.2);
    let step = StepDuration::EIGHTH
        .swung(Swing::Eighth(SwingAmount::DEFAULT))
        .at_tempo(tempo(300), tempo(120))
        .ok_or("step")?;
    *pos.timing.first_mut().ok_or("timing")? = Some(TrackTiming {
        cell_len: kick.cell.len(),
        step,
        tempo: tempo(120),
    });
    *pos.tracks.first_mut().ok_or("track")? = 1.2_f64.next_down();
    assert_eq!(pos.playhead_step(0, kick), 1);
    *pos.tracks.first_mut().ok_or("track")? = 1.2;
    let wait = seconds_until_visible_change(&pos, &model.rows, tempo(120));
    assert_eq!(pos.playhead_step(0, kick), 2);
    assert_seconds(wait, 0.12)
}

#[test]
fn a_long_delay_calculation_keeps_the_exact_seventh_of_a_beat() -> Result<(), Box<dyn Error>> {
    let mut model = sixteenths(&[(Instrument::Kick, "X......")]);
    row_mut(&mut model, 0)?.step = StepChoice::Tuplet {
        strokes: 7,
        beats: 1,
    };
    let kick = row(&model, 0)?;
    // Frame 27,933,696 minus 441 frames is exactly beat 29,559/7.
    for offset in [-1, 0, 1] {
        let frame = f64::from(27_933_696 + offset);
        let pos = Position::steady(frame * 400.0 / (44_100.0 * 60.0)).delayed(
            Duration::from_millis(10),
            tempo(400),
            &model.rows,
        );
        assert_eq!(pos.playhead_step(0, kick), if offset < 0 { 4 } else { 5 });
        if offset == 0 {
            assert_seconds(
                seconds_until_visible_change(&pos, &model.rows, tempo(400)),
                0.15 / 7.0,
            )?;
        }
    }
    Ok(())
}

#[test]
fn the_count_ends_on_the_first_audible_frame_even_after_rounding() -> Result<(), Box<dyn Error>> {
    let model = sixteenths(&[(Instrument::Kick, "X...")]);
    let kick = row(&model, 0)?;
    for (bpm, millis, samples) in [(96, 12, 576), (144, 8, 384)] {
        let beats_per_sample = f64::from(bpm) / (48_000.0 * 60.0);
        for offset in [-1, 0, 1] {
            let at = f64::from(samples + offset) * f64::from(bpm) / (48_000.0 * 60.0);
            let heard =
                counting(-at).delayed(Duration::from_millis(millis), tempo(bpm), &model.rows);
            assert_eq!(
                heard.is_counting_in(),
                offset < 0,
                "{bpm} BPM at frame {offset}"
            );
            assert_eq!(heard.playhead_step(0, kick), 0);
            let next = if offset < 0 { 0.0 } else { 0.25 };
            let wait = (next - f64::from(offset) * beats_per_sample) * 60.0 / f64::from(bpm);
            assert_seconds(
                seconds_until_visible_change(&heard, &model.rows, tempo(bpm)),
                wait,
            )?;
        }
    }
    let heard = counting(0.46).delayed(Duration::from_millis(135), tempo(240), &model.rows);
    assert_eq!(heard.beats, -1.0);
    Ok(())
}

#[test]
fn the_published_grid_and_tempo_stay_together_during_a_rewind() -> Result<(), Box<dyn Error>> {
    let model = sixteenths(&[(Instrument::Kick, "X...")]);
    let kick = row(&model, 0)?;
    let mut rendered = Position::steady(0.75);
    *rendered.timing.first_mut().ok_or("timing")? = Some(TrackTiming {
        cell_len: kick.cell.len(),
        step: syzygy_engine::StepDuration::EIGHTH,
        tempo: tempo(60),
    });
    let delay = Duration::from_millis(250);
    let from_rows = rendered.delayed(delay, tempo(120), &model.rows);
    let from_clocks = rendered.delayed_by(delay, tempo(120), |_| None);
    assert_eq!(from_rows, from_clocks);
    assert_eq!(from_clocks.beats, 0.25);
    assert_eq!(from_clocks.of_track(0), 0.5);
    assert_eq!(from_clocks.playhead_step(0, kick), 1);
    Ok(())
}

#[test]
fn the_published_master_wins_when_the_editor_has_already_changed_tempo()
-> Result<(), Box<dyn Error>> {
    let model = sixteenths(&[(Instrument::Kick, "X...")]);
    let mut snapshot = Position::steady(1.0);
    snapshot.master = Some(tempo(120));
    let heard = snapshot.delayed(Duration::from_millis(100), tempo(240), &model.rows);
    assert_eq!(heard.beats, 0.8);
    assert_eq!(heard.of_track(0), 0.8);
    assert_seconds(
        seconds_until_visible_change(&heard, &model.rows, tempo(240)),
        0.1,
    )
}
