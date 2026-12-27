//! Tests of the playback position.

use std::error::Error;
use std::time::Duration;

use syzygy_audio::MAX_TRACKS;
use syzygy_engine::Instrument;

use super::test_support::{ride_and_hat, tempo};
use super::{Position, StepChoice, playhead_step, seconds_until_visible_change};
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
    assert_eq!(playhead_step(rendered.of_track(0), ride), 2);
    let heard = rendered.delayed(Duration::from_millis(100), tempo(100), &model.rows);
    assert_eq!(playhead_step(heard.of_track(0), ride), 1);
    // The next change is 100 ms away for the delayed position (0.20 s -> 0.30 s),
    // and the same step edge arrives 100 ms later than for the rendered one.
    let wait = seconds_until_visible_change(heard, &model.rows, tempo(100)).ok_or("no wake-up")?;
    assert!((wait - 0.1).abs() < 1e-9, "{wait}");
    Ok(())
}

#[test]
fn playhead_follows_the_position() -> Result<(), Box<dyn Error>> {
    let model = ride_and_hat();
    let hihat = row(&model, 1)?;
    // 1/16 steps: step 0 for the first quarter beat, then 1, 2, 3, then wrap.
    assert_eq!(playhead_step(0.0, hihat), 0);
    assert_eq!(playhead_step(0.26, hihat), 1);
    assert_eq!(playhead_step(0.99, hihat), 3);
    assert_eq!(playhead_step(1.0, hihat), 0);
    assert_eq!(playhead_step(1.5, hihat), 2);
    Ok(())
}

#[test]
fn playhead_uses_the_effective_step() -> Result<(), Box<dyn Error>> {
    let mut model = sixteenths(&[(Instrument::Ride, "X..")]);
    model.set_own_bpm(0, Some(tempo(200)));
    let ride = row(&model, 0)?;
    // At 200 against 100 a 1/16 step is 1/8 master beat, but the row's own
    // clock counts its own beats: step 1 starts at 0.25 of them.
    assert_eq!(playhead_step(0.26, ride), 1);
    assert_eq!(playhead_step(0.13, ride), 0);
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
        assert_eq!(playhead_step(f64::from(frame) / 24_000.0, ride), index);
    }
    // From 2.4 the next change is the readout at beat 3.
    assert_seconds(
        seconds_until_visible_change(Position::steady(2.4), &model.rows, tempo(120)),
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
            playhead_step(at.next_down(), snare),
            usize::from((index - 1) % 13)
        );
        assert_eq!(playhead_step(at, snare), usize::from(index % 13));
        assert_eq!(playhead_step(at.next_up(), snare), usize::from(index % 13));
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
        seconds_until_visible_change(position, &model.rows, tempo(300)),
        0.025,
    )
}

#[test]
fn playhead_survives_nonsense() -> Result<(), Box<dyn Error>> {
    let model = four_tracks();
    let kick = row(&model, 3)?;
    for position in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -3.2, -0.0] {
        assert_eq!(playhead_step(position, kick), 0);
    }
    assert!(playhead_step(1.0e300, kick) < kick.cell.len().get());
    assert!(playhead_step(f64::MAX, kick) < kick.cell.len().get());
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
    let next = seconds_until_visible_change(Position::steady(0.0), &model.rows, tempo(100));
    assert_seconds(next, 0.15)?;
    // A tenth of a beat in, 0.15 beats are left: 0.09 s.
    let next = seconds_until_visible_change(Position::steady(0.1), &model.rows, tempo(100));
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
    let next = seconds_until_visible_change(Position::steady(0.5), &model.rows, tempo(120));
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
    let next = seconds_until_visible_change(Position::steady(0.0), &model.rows, tempo(120));
    assert_seconds(next, 1.0 / 64.0)?;
    Ok(())
}

#[test]
fn the_next_visible_change_waits_for_a_readout_without_tracks() -> Result<(), Box<dyn Error>> {
    // No rows: only the beat readout can change. Half a beat at 60 bpm is half a second.
    assert_seconds(
        seconds_until_visible_change(Position::steady(0.5), &[], tempo(60)),
        0.5,
    )
}

#[test]
fn the_next_visible_change_survives_nonsense() {
    let model = four_tracks();
    for position in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(
            seconds_until_visible_change(Position::steady(position), &model.rows, tempo(100)),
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
        let next = seconds_until_visible_change(counting(left), &rows, tempo(100));
        assert_seconds(next, wait)?;
    }
    Ok(())
}
