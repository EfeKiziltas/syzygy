//! A single pair of hi-hat cymbals can be played from several tracks.

use super::Sequencer;
use super::test_support::{assert_all_close, pattern, render, render_in_buffers, sound};
use crate::{Arrangement, EqSettings, StripSettings};
use std::error::Error;
use syzygy_engine::Articulation::{
    HatBellHalfOpen, HatBowClosed, HatBowHalfOpen, HatBowOpen, HatEdgeClosed, HatEdgeOpen,
    HatPedal, HatSplash, RideBell,
};
use syzygy_engine::{Articulation, Step, StepDuration, Tempo, Track};

type TestResult = Result<(), Box<dyn Error>>;

// 1 kHz and 120 bpm give 125 frames per step and three per fade.
fn pair(
    first: Articulation,
    second: Articulation,
    cells: [&str; 2],
) -> Result<Sequencer, Box<dyn Error>> {
    let mut tracks = Vec::new();
    for (stroke, text) in [first, second].into_iter().zip(cells) {
        tracks.push(Track {
            part: stroke.into(),
            cell: text.parse()?,
            step: StepDuration::SIXTEENTH,
        });
    }
    let sounds = vec![sound(vec![0.3; 600]), sound(vec![0.1; 600])];
    let mut seq = Sequencer::new(1_000, Tempo::new(120)?);
    let _ = seq.set_arrangement(Arrangement::new(pattern(tracks), sounds)?);
    Ok(seq)
}

#[test]
fn closing_the_hats_fades_looser_strokes_across_tracks_without_allocating() -> TestResult {
    for (first, next) in [
        (HatBowOpen, HatPedal),
        (HatSplash, HatEdgeClosed),
        (HatEdgeOpen, HatBellHalfOpen),
        (HatBowHalfOpen, HatBowClosed),
    ] {
        let mut seq = pair(first, next, ["X...", ".X.."])?;
        seq.play();
        let mut samples = [0.0; 400];
        let measured = allocation_counter::measure(|| {
            for block in samples.chunks_mut(127) {
                seq.render(block);
            }
        });
        assert_eq!((measured.count_total, measured.count_current), (0, 0));
        assert_all_close(
            samples.get(124..129).ok_or("short")?,
            &[0.3, 0.4, 0.3, 0.2, 0.1],
            1e-6,
        );
        assert_all_close(samples.get(128..).ok_or("tail")?, &[0.1; 272], 1e-6);
    }
    Ok(())
}

#[test]
fn simultaneous_hats_use_the_tighter_position_in_either_track_order() -> TestResult {
    for (a, b, level) in [(HatBowOpen, HatPedal, 0.1), (HatPedal, HatBowOpen, 0.3)] {
        let mut seq = pair(a, b, ["X...", "X..."])?;
        seq.play();
        assert_all_close(&render(&mut seq, 400), &[level; 400], 1e-6);
    }
    Ok(())
}

#[test]
fn a_muted_close_a_rest_another_open_and_an_unrelated_drum_leave_the_sound_alone() -> TestResult {
    for (first, second, cell, muted, expected) in [
        (HatBowOpen, HatPedal, ".X..", true, 0.3),
        (HatBowOpen, HatPedal, "....", false, 0.3),
        (HatBowOpen, HatEdgeOpen, ".X..", false, 0.4),
        (HatBowHalfOpen, HatBowOpen, ".X..", false, 0.4),
        (RideBell, HatEdgeClosed, ".X..", false, 0.4),
    ] {
        let mut seq = pair(first, second, ["X...", cell])?;
        if muted {
            seq.set_track_strip(1, StripSettings::new(0.0, EqSettings::FLAT));
        }
        seq.play();
        let samples = render(&mut seq, 400);
        assert_all_close(samples.get(125..).ok_or("short")?, &[expected; 275], 1e-6);
    }
    Ok(())
}

#[test]
fn a_pedal_on_the_next_downbeat_closes_the_previous_bar_with_any_buffer_size() -> TestResult {
    for buffer in [1, 37, 127, 512] {
        let mut seq = pair(HatEdgeOpen, HatPedal, ["...X", "X..."])?;
        seq.play();
        let samples = render_in_buffers(&mut seq, 700, buffer);
        assert_all_close(
            samples.get(499..504).ok_or("short")?,
            &[0.4, 0.5, 0.4, 0.3, 0.2],
            1e-6,
        );
    }
    Ok(())
}

#[test]
fn a_manual_close_damps_every_open_voice_through_its_own_strip() -> TestResult {
    let mut seq = pair(HatBowOpen, HatPedal, ["....", "...."])?;
    seq.set_track_strip(0, StripSettings::new(0.5, EqSettings::FLAT));
    let _ = render(&mut seq, 32);
    // More tails than the spare voices for stolen sounds can hold.
    for _ in 0..12 {
        seq.strike(0, Step::Accent);
    }
    let _ = render(&mut seq, 1);
    seq.strike(1, Step::Accent);
    assert_all_close(&render(&mut seq, 5), &[1.9, 1.3, 0.7, 0.1, 0.1], 1e-5);
    Ok(())
}
