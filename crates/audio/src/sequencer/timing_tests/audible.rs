//! Where the listener is when commands arrive between buffers.

use super::{
    Arrangement, EqSettings, Sequencer, StripSettings, Tempo, TestCaseError, TestResult, TrackId,
    named, render,
};
use crate::sequencer::clock::HISTORY;
use crate::{ClickSound, CountIn, Metronome};
use std::time::Duration;
use syzygy_engine::BeatsPerBar;

const DELAY: Duration = Duration::from_millis(100);

#[test]
fn cancelling_the_count_keeps_the_clicks_on_their_old_clock() -> TestResult {
    let mut s = Sequencer::new(48_000, Tempo::new(120)?);
    let bar = BeatsPerBar::new(1).ok_or(TestCaseError::fail("one beat"))?;
    let _ = s.set_metronome(Some(Metronome::new(
        ClickSound::Click,
        48_000,
        0.0,
        bar,
        CountIn::OneBar,
    )));
    s.play();
    render(&mut s, 12_000);
    let _ = s.set_metronome(None);
    s.set_tempo(Tempo::new(240)?);
    assert!((s.master_clock(DELAY).beats + 0.7).abs() < 1e-12);
    render(&mut s, 2_400);
    let heard = s.master_clock(DELAY);
    assert!((heard.beats + 0.6).abs() < 1e-12);
    assert_eq!(heard.change_in, Some(2_400));
    render(&mut s, 2_400);
    let heard = s.master_clock(DELAY);
    assert_eq!(
        (heard.beats, heard.tempo, heard.change_in),
        (0.0, Tempo::new(240)?, None)
    );
    Ok(())
}

#[test]
fn stopped_restore_keeps_the_same_id_until_the_next_real_buffer() -> TestResult {
    for (frames, id, expected) in [(0, 42, 0.25), (0, 43, 0.5), (1, 42, 0.5)] {
        let own = Some(Tempo::new(60)?);
        let mut s = Sequencer::new(48_000, Tempo::new(120)?);
        let _ = s.set_arrangement(named(120, &[(42, "X", own)])?);
        s.play();
        render(&mut s, 12_000);
        s.stop();
        let _ = s.set_arrangement(Arrangement::default());
        render(&mut s, frames);
        let _ = s.set_arrangement(named(120, &[(id, "X", own)])?);
        assert_eq!(s.track_position_beats_f64(0), expected);
        let track = s
            .track_clocks(DELAY)
            .next()
            .ok_or(TestCaseError::fail("restored"))?;
        assert_eq!(
            (track.id, track.beats, track.change_in),
            (TrackId(id), expected, None)
        );
    }
    Ok(())
}

#[test]
fn stopped_master_has_no_unreachable_deadline_and_play_restarts_history() -> TestResult {
    let mut s = Sequencer::new(48_000, Tempo::new(120)?);
    s.play();
    render(&mut s, 24_000);
    s.stop();
    s.set_tempo(Tempo::new(240)?);
    render(&mut s, 24_000);
    let frozen = s.master_clock(DELAY);
    assert_eq!(
        (frozen.tempo, frozen.beats, frozen.change_in),
        (Tempo::new(240)?, 1.0, None)
    );
    s.play();
    render(&mut s, 1);
    let fresh = s.master_clock(DELAY);
    assert_eq!(
        (fresh.tempo, fresh.beats, fresh.change_in),
        (Tempo::new(240)?, 0.0, None)
    );
    Ok(())
}

#[test]
fn unrelated_edits_and_undone_rates_preserve_the_oldest_audible_grid() -> TestResult {
    let mut s = Sequencer::new(48_000, Tempo::new(120)?);
    let _ = s.set_arrangement(named(120, &[(41, "X..", None), (42, "x", None)])?);
    s.play();
    render(&mut s, 24_000);
    s.set_tempo(Tempo::new(180)?);
    render(&mut s, 48);
    for n in 0..=HISTORY {
        for bpm in [180, 240, 120, 180] {
            s.set_tempo(Tempo::new(bpm)?);
        }
        let mut rows = [
            (41, if n % 2 == 0 { "X.." } else { "x.." }, None),
            (42, "x", None),
        ];
        if n % 2 == 0 {
            rows.swap(0, 1);
        }
        let edited = named(180, &rows)?;
        let sample = if n % 2 == 0 { 0.125 } else { 0.75 };
        let sounds = vec![crate::Sound::from([sample]); rows.len()];
        let ids = rows.iter().map(|(id, ..)| TrackId(*id)).collect();
        let _ = s.set_arrangement(
            Arrangement::new(edited.pattern().clone(), sounds)?.with_track_ids(ids),
        );
        s.set_track_strip(0, StripSettings::new(0.5, EqSettings::new(1.0, 2.0, 3.0)));
        render(&mut s, 48);
    }
    let frames = u64::try_from(HISTORY + 2)? * 48;
    let delay = Duration::from_millis(100 + frames / 48);
    let master = s.master_clock(delay);
    assert_eq!(
        (master.tempo, master.beats, master.change_in),
        (Tempo::new(120)?, 0.8, Some(4_800))
    );
    assert_eq!(s.track_clocks(delay).len(), 2);
    for track in s.track_clocks(delay) {
        assert_eq!(
            (track.tempo, track.beats, track.change_in),
            (master.tempo, master.beats, master.change_in)
        );
    }
    Ok(())
}

#[test]
fn exhausted_history_extends_the_oldest_clock_then_recovers() -> TestResult {
    let mut s = Sequencer::new(48_000, Tempo::new(120)?);
    s.play();
    render(&mut s, 24_000);
    for n in 0..=HISTORY {
        s.set_tempo(Tempo::new(if n % 2 == 0 { 180 } else { 240 })?);
        render(&mut s, 48);
    }
    let millis = u64::try_from(HISTORY + 1)?;
    let older = s.master_clock(Duration::from_millis(millis + 100));
    // The first retained rate starts at beat 1 and runs at three beats/s.
    assert_eq!((older.tempo, older.beats), (Tempo::new(180)?, 0.7));
    let inside = s.master_clock(Duration::from_millis(millis - 1));
    assert_eq!(inside.tempo, Tempo::new(240)?);
    assert!((inside.beats - 1.003).abs() < 1e-12);
    assert_eq!(inside.change_in, Some(48));
    render(&mut s, 4_800);
    let current = s.master_clock(DELAY);
    assert_eq!((current.tempo, current.change_in), (s.tempo(), None));
    Ok(())
}

#[test]
fn one_frame_of_edits_including_undo_has_no_audible_transition() -> TestResult {
    let mut s = Sequencer::new(48_000, Tempo::new(120)?);
    let _ = s.set_arrangement(named(120, &[(42, "X", None)])?);
    s.play();
    render(&mut s, 20_400);
    for bpm in [180, 240, 180, 120] {
        s.set_tempo(Tempo::new(bpm)?);
        render(&mut s, 0);
    }
    assert_eq!(s.master_clock(DELAY).change_in, None);
    render(&mut s, 256);
    assert_eq!(s.master_clock(DELAY).change_in, None);
    assert_eq!(
        s.track_clocks(DELAY)
            .next()
            .ok_or(TestCaseError::fail("clock"))?
            .change_in,
        None
    );
    Ok(())
}

#[test]
fn continuous_tempo_drag_covers_a_hundred_milliseconds_of_buffers() -> TestResult {
    let mut s = Sequencer::new(48_000, Tempo::new(120)?);
    let _ = s.set_arrangement(named(120, &[(42, "X", None)])?);
    s.play();
    render(&mut s, 24_000);
    for bpm in 121..140 {
        s.set_tempo(Tempo::new(bpm)?);
        render(&mut s, 256);
    }
    // Nineteen buffers later the listener is 64 frames into the first edit.
    let (master, mut tracks) = s.audible_clocks(DELAY);
    assert_eq!(
        (master.tempo, master.change_in),
        (Tempo::new(121)?, Some(192))
    );
    assert!((master.beats - (1.0 + 64.0 * 121.0 / 2_880_000.0)).abs() < 1e-12);
    let row = tracks.next().ok_or(TestCaseError::fail("row"))?;
    assert_eq!(
        (row.tempo, row.beats, row.change_in),
        (master.tempo, master.beats, master.change_in)
    );
    Ok(())
}

#[test]
fn two_rows_with_the_same_id_cannot_overwrite_each_others_history() -> TestResult {
    let mut s = Sequencer::new(48_000, Tempo::new(120)?);
    let _ = s.set_arrangement(named(120, &[(1, "X", None)])?);
    s.play();
    render(&mut s, 12_000);
    // A caller can give the first row the second row's default ID.
    let own = Tempo::new(60)?;
    let _ = s.set_arrangement(named(120, &[(1, "X", None), (1, "X", Some(own))])?);
    render(&mut s, 4_800);
    s.set_tempo(Tempo::new(240)?);
    render(&mut s, 2_400);
    let mut tracks = s.track_clocks(DELAY);
    let first = tracks.next().ok_or(TestCaseError::fail("old row"))?;
    let second = tracks.next().ok_or(TestCaseError::fail("new row"))?;
    assert_eq!(
        (first.tempo, first.beats, first.change_in),
        (Tempo::new(120)?, 0.6, Some(2_400))
    );
    assert_eq!(
        (second.tempo, second.beats, second.change_in),
        (own, 0.55, None)
    );
    Ok(())
}

#[test]
fn an_earlier_alias_cannot_take_the_history_of_a_surviving_slot() -> TestResult {
    let mut s = Sequencer::new(48_000, Tempo::new(120)?);
    let _ = s.set_arrangement(named(120, &[(42, "X", None), (1, "X", None)])?);
    s.play();
    render(&mut s, 24_000);
    s.set_tempo(Tempo::new(240)?);
    render(&mut s, 48);
    let _ = s.set_arrangement(named(240, &[(1, "X", None), (1, "X", None)])?);
    for frames in [0, 48] {
        render(&mut s, frames);
        let mut tracks = s.track_clocks(DELAY);
        let added = tracks.next().ok_or(TestCaseError::fail("new alias"))?;
        let survivor = tracks.next().ok_or(TestCaseError::fail("same slot"))?;
        assert_eq!(survivor.tempo, Tempo::new(120)?);
        assert_eq!(added.tempo, Tempo::new(240)?);
    }
    let survivor = s
        .track_clocks(DELAY)
        .nth(1)
        .ok_or(TestCaseError::fail("same slot"))?;
    assert!((survivor.beats - 0.804).abs() < 1e-12);
    assert_eq!(survivor.change_in, Some(4_704));
    Ok(())
}

#[test]
fn moving_both_aliases_preserves_two_independent_clocks() -> TestResult {
    let slow = Some(Tempo::new(60)?);
    let fast = Some(Tempo::new(240)?);
    let mut s = Sequencer::new(48_000, Tempo::new(120)?);
    let _ = s.set_arrangement(named(120, &[(42, "X", slow), (42, "X", fast)])?);
    s.play();
    render(&mut s, 24_000);
    let _ = s.set_arrangement(named(
        120,
        &[
            (1, "X", None),
            (2, "X", None),
            (42, "X", slow),
            (42, "X", fast),
        ],
    )?);
    render(&mut s, 48);
    let mut moved = s.track_clocks(DELAY).skip(2);
    let a = moved.next().ok_or(TestCaseError::fail("first moved"))?;
    let b = moved.next().ok_or(TestCaseError::fail("second moved"))?;
    assert_eq!((a.beats, b.beats), (0.401, 1.604));
    assert_eq!((a.change_in, b.change_in), (None, None));
    Ok(())
}

#[test]
fn the_master_reaches_a_rounded_down_quarter_on_the_click_frame() -> TestResult {
    let mut s = Sequencer::new(48_000, Tempo::new(127)?);
    s.play();
    // A quarter lasts 22,677.165... frames. Allow another 4,800 for output.
    render(&mut s, 22_676 + 4_800);
    assert!(s.master_clock(DELAY).beats < 1.0);
    render(&mut s, 1);
    assert_eq!(s.master_clock(DELAY).beats, 1.0);
    render(&mut s, 1);
    assert!(s.master_clock(DELAY).beats > 1.0);
    Ok(())
}

#[test]
fn the_playhead_reports_the_last_of_several_strokes_sharing_a_frame() -> TestResult {
    use super::{StepDuration, pattern, sequencer, track};
    let step = StepDuration::new(1, 1024)?;
    let mut clock = sequencer(4_000, 400, pattern(vec![track("X", step)?]))?;
    clock.play();
    let impulses = render(&mut clock, 6);
    super::assert_all_close(&impulses, &[1., 2., 2., 1., 2., 2.], 1e-6);
    // At 250 µs per frame the last stroke heard is the sum of the
    // impulses through that frame, less one for the zero-based index.
    for (delay, last) in [(500, 7), (300, 7), (251, 7), (250, 9), (249, 9), (1, 9)] {
        let heard = clock
            .track_clocks(Duration::from_micros(delay))
            .next()
            .ok_or(TestCaseError::fail("track"))?;
        assert_eq!(
            step.position_at(heard.beats).map(|p| p.index),
            Some(last),
            "{delay} µs"
        );
    }
    Ok(())
}

#[test]
fn the_downbeat_after_a_count_reports_every_stroke_on_the_first_frame() -> TestResult {
    use super::{StepDuration, pattern, sequencer, track};
    let step = StepDuration::new(1, 1024)?;
    let mut clock = sequencer(3_000, 400, pattern(vec![track("X", step)?]))?;
    let bar = BeatsPerBar::new(1).ok_or(TestCaseError::fail("one beat"))?;
    let _ = clock.set_metronome(Some(Metronome::new(
        ClickSound::Click,
        3_000,
        0.0,
        bar,
        CountIn::OneBar,
    )));
    clock.play();
    render(&mut clock, 450);
    let heard = clock
        .track_clocks(Duration::ZERO)
        .next()
        .ok_or(TestCaseError::fail("track"))?;
    super::assert_all_close(&render(&mut clock, 1), &[2.0], 1e-6);
    assert_eq!(step.position_at(heard.beats).map(|p| p.index), Some(1));
    Ok(())
}

#[test]
fn a_swing_change_applies_to_the_last_of_several_steps_on_one_frame() -> TestResult {
    use super::{StepDuration, impulse_arrangement, pattern, sequencer, track};
    use syzygy_engine::{Swing, SwingAmount};
    let step = StepDuration::new(1, 512)?;
    let swung = StepDuration::SIXTEENTH
        .swung(Swing::Eighth(
            SwingAmount::new(75).ok_or(TestCaseError::fail("swing"))?,
        ))
        .scaled_to(step);
    let mut clock = sequencer(760, 400, pattern(vec![track("X", step)?]))?;
    clock.play();
    let mut samples = render(&mut clock, 57);
    let _ = clock.set_arrangement(impulse_arrangement(pattern(vec![track("X", swung)?]))?);
    samples.extend(render(&mut clock, 57));
    let heard = clock
        .track_clocks(Duration::ZERO)
        .next()
        .ok_or(TestCaseError::fail("track"))?;
    let sample = render(&mut clock, 1);
    let history = clock
        .track_clocks(Duration::from_micros(1300))
        .next()
        .ok_or(TestCaseError::fail("track"))?;
    assert_eq!(samples.iter().sum::<f32>(), 510.);
    assert_eq!(heard.step, swung.resolved());
    assert_eq!(history.step, heard.step);
    assert_eq!(sample, vec![4.]);
    assert_eq!(
        history.step.position_at(history.beats).map(|p| p.index),
        Some(513)
    );
    assert_eq!(
        heard.step.position_at(heard.beats).map(|p| p.index),
        Some(513)
    );
    Ok(())
}

fn independent(
    cell: &str,
    grid: syzygy_engine::StepDuration,
    bpm: u16,
) -> Result<Arrangement, TestCaseError> {
    use super::{impulse_arrangement, pattern, track};
    let master = Tempo::new(120)?;
    let own = Tempo::new(bpm)?;
    let step = grid
        .at_tempo(own, master)
        .ok_or(TestCaseError::fail("grid"))?;
    Ok(impulse_arrangement(pattern(vec![track(cell, step)?]))?
        .with_own_tempo_tracks(master, vec![Some(own)]))
}

fn phase(s: &Sequencer, delay: Duration) -> Result<(bool, Option<u64>), TestCaseError> {
    let clock = s
        .track_clocks(delay)
        .next()
        .ok_or(TestCaseError::fail("track"))?;
    Ok((clock.shifted, clock.change_in))
}

#[test]
fn whole_cycles_are_measured_on_the_local_grid_to_the_frame() -> TestResult {
    use syzygy_engine::StepDuration;
    // At 0.9 seconds the local clock reads 9/5 beats. A fresh 200 BPM
    // clock would read 3, exactly two repeats of the three quintuplets ahead.
    // At 0.3 seconds the offset is 2/5, short of a full 3/5-beat cycle.
    let grid = StepDuration::tuplet(5, 1)?;
    for (frames, shifted) in [
        (14_400, true),
        (43_199, true),
        (43_200, false),
        (43_201, true),
    ] {
        let mut s = Sequencer::new(48_000, Tempo::new(120)?);
        let _ = s.set_arrangement(independent("X..", grid, 120)?);
        s.play();
        render(&mut s, frames);
        let _ = s.set_arrangement(independent("X..", grid, 200)?);
        assert_eq!(phase(&s, Duration::ZERO)?.0, shifted, "{frames}");
        render(&mut s, 4_800);
        assert_eq!(phase(&s, DELAY)?.0, shifted, "{frames}");
    }
    Ok(())
}

#[test]
fn the_audible_cell_length_can_change_phase_without_a_rate_change() -> TestResult {
    use syzygy_engine::StepDuration;
    let mut s = Sequencer::new(48_000, Tempo::new(120)?);
    let at = |cell| independent(cell, StepDuration::EIGHTH, 240);
    let _ = s.set_arrangement(at("X")?);
    s.play();
    render(&mut s, 12_000);
    // One beat on the local clock, half a beat on a fresh 240/240 clock.
    s.set_tempo(Tempo::new(240)?);
    render(&mut s, 4_800);
    assert_eq!(phase(&s, DELAY)?, (false, None));
    let _ = s.set_arrangement(at("X.")?);
    assert_eq!(phase(&s, DELAY)?, (false, Some(4_800)));
    let _ = s.set_arrangement(at("X")?);
    assert_eq!(phase(&s, DELAY)?, (false, None));
    let _ = s.set_arrangement(at("X.")?);
    render(&mut s, 4_799);
    assert_eq!(phase(&s, DELAY)?, (false, Some(1)));
    render(&mut s, 1);
    assert_eq!(phase(&s, DELAY)?, (true, None));
    let _ = s.set_arrangement(at("X")?);
    render(&mut s, 4_800);
    assert_eq!(phase(&s, DELAY)?, (false, None));
    Ok(())
}

#[test]
fn an_odd_cell_waits_for_the_audible_swing_pair_to_repeat() -> TestResult {
    use syzygy_engine::{StepDuration, Swing, SwingAmount};
    let mut s = Sequencer::new(48_000, Tempo::new(120)?);
    let straight = StepDuration::EIGHTH;
    let swung = straight.swung(Swing::Eighth(SwingAmount::DEFAULT));
    let _ = s.set_arrangement(independent("X", straight, 120)?);
    s.play();
    render(&mut s, 12_000);
    // A half-beat offset is a whole straight cell. The new spacing
    // takes effect at local beat one, 6,000 frames into this buffer.
    let _ = s.set_arrangement(independent("X", swung, 240)?);
    assert_eq!(phase(&s, Duration::ZERO)?, (false, None));
    render(&mut s, 10_799);
    assert_eq!(phase(&s, DELAY)?, (false, Some(1)));
    render(&mut s, 1);
    assert_eq!(phase(&s, DELAY)?, (true, None));
    Ok(())
}

#[test]
fn the_downbeat_can_share_a_frame_with_the_last_count_click() -> TestResult {
    use super::{StepDuration, pattern, sequencer, track};
    // At 400 BPM a beat takes 0.45 frames at 3 Hz and 0.6 at 4 Hz.
    for (rate, length, downbeat) in [(3, 1, 0), (4, 2, 1), (5, 3, 2)] {
        let step = StepDuration::new(4, 1)?;
        let mut s = sequencer(rate, 400, pattern(vec![track("X", step)?]))?;
        let bar = BeatsPerBar::new(length).ok_or(TestCaseError::fail("bar"))?;
        let _ = s.set_metronome(Some(Metronome::new(
            ClickSound::Click,
            rate,
            0.0,
            bar,
            CountIn::OneBar,
        )));
        s.play();
        assert_eq!(render(&mut s, downbeat), vec![0.0; downbeat]);
        let preview = s.master_clock(Duration::ZERO);
        assert_eq!(render(&mut s, 1), [1.0], "rate {rate}");
        assert_eq!(preview.count_bar, None);
        assert!(preview.beats >= 0.0);
    }
    Ok(())
}

#[test]
fn the_audible_length_follows_the_track_across_a_move_and_an_undo() -> TestResult {
    let mut s = Sequencer::new(48_000, Tempo::new(120)?);
    let initial = named(120, &[(1, "X..", None), (2, "X.", None)])?;
    let moved = named(120, &[(2, "X.", None), (1, "X....", None)])?;
    let _ = s.set_arrangement(initial.clone());
    s.play();
    render(&mut s, 24_000);
    let heard = |s: &Sequencer| {
        s.track_clocks(DELAY)
            .map(|t| (t.id.0, t.cell_len.get(), t.change_in))
            .collect::<Vec<_>>()
    };
    let _ = s.set_arrangement(moved.clone());
    assert_eq!(heard(&s), [(2, 2, None), (1, 3, Some(4_800))]);
    // Undo before a single sample of the new length reaches the buffer.
    let _ = s.set_arrangement(initial);
    render(&mut s, 1);
    assert_eq!(heard(&s), [(1, 3, None), (2, 2, None)]);
    let _ = s.set_arrangement(moved);
    render(&mut s, 4_799);
    assert_eq!(heard(&s), [(2, 2, None), (1, 3, Some(1))]);
    render(&mut s, 1);
    assert_eq!(heard(&s), [(2, 2, None), (1, 5, None)]);
    Ok(())
}
