//! A single pair of hi-hat cymbals can be played from several tracks.

use super::Sequencer;
use super::test_support::{assert_all_close, pattern, render, render_in_buffers, sound};
use crate::sound::SoundSet;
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
fn play_starts_with_the_open_hat_even_if_a_pedal_preview_has_not_sounded() -> TestResult {
    let mut seq = pair(HatBowOpen, HatPedal, ["X...", "...."])?;
    seq.strike(1, Step::Accent);
    seq.play();
    assert_all_close(&render(&mut seq, 1), &[0.3], 1e-6);
    Ok(())
}

#[test]
fn stop_discards_only_unheard_previews_and_accepts_a_later_one() -> TestResult {
    let mut seq = pair(HatBowOpen, HatPedal, ["X...", "...."])?;
    seq.play();
    assert_all_close(&render(&mut seq, 1), &[0.3], 1e-6);
    seq.strike(1, Step::Accent);
    seq.stop();
    assert_all_close(&render(&mut seq, 4), &[0.3; 4], 1e-6);
    seq.strike(1, Step::Accent);
    assert_all_close(&render(&mut seq, 4), &[0.4, 0.3, 0.2, 0.1], 1e-6);
    Ok(())
}

#[test]
fn closing_the_hats_fades_looser_strokes_across_tracks_without_allocating() -> TestResult {
    for (first, next) in [
        (HatBowOpen, HatPedal),
        (HatBowOpen, HatSplash),
        (HatBowHalfOpen, HatSplash),
        (HatSplash, HatSplash),
        (HatSplash, HatBowHalfOpen),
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
    for (a, b, level) in [
        (HatBowOpen, HatPedal, 0.1),
        (HatPedal, HatBowOpen, 0.3),
        (HatSplash, HatPedal, 0.1),
        (HatPedal, HatSplash, 0.3),
        (HatBowOpen, HatSplash, 0.1),
        (HatSplash, HatBowOpen, 0.3),
        (HatEdgeClosed, HatPedal, 0.4),
    ] {
        let mut seq = pair(a, b, ["X...", "X..."])?;
        seq.play();
        assert_all_close(&render(&mut seq, 400), &[level; 400], 1e-6);
    }
    Ok(())
}

#[test]
fn scheduled_and_manual_hats_share_one_decision_even_at_the_voice_limit() -> TestResult {
    for (scheduled, manual, level) in [(HatBowOpen, HatPedal, 0.1), (HatPedal, HatBowOpen, 0.3)] {
        let mut seq = pair(scheduled, manual, ["X...", "...."])?;
        seq.play();
        seq.strike(1, Step::Accent);
        assert_all_close(&render(&mut seq, 5), &[level; 5], 1e-6);
    }

    let mut seq = pair(HatEdgeOpen, HatPedal, ["....", "...."])?;
    for _ in 0..super::MAX_VOICES {
        seq.strike(0, Step::Accent);
    }
    seq.strike(1, Step::Accent);
    assert_all_close(&render(&mut seq, 5), &[0.1; 5], 1e-6);
    Ok(())
}

#[test]
fn a_close_after_a_rest_in_the_same_frame_still_wins() -> TestResult {
    // At 5 Hz each step is 0.625 frames. Steps 2 and 3 share frame 1.
    let tracks = pair(HatBowOpen, HatPedal, [".X..", "..X."])?;
    let mut seq = Sequencer::new(5, Tempo::new(120)?);
    let _ = seq.set_arrangement(tracks.arrangement);
    seq.play();
    assert_all_close(&render(&mut seq, 2), &[0.0, 0.1], 1e-6);
    Ok(())
}

#[test]
fn a_muted_close_a_rest_another_open_and_an_unrelated_drum_leave_the_sound_alone() -> TestResult {
    for (first, second, cell, muted, expected) in [
        (HatBowOpen, HatPedal, ".X..", true, 0.3),
        (HatBowOpen, HatPedal, "....", false, 0.3),
        (HatBowOpen, HatEdgeOpen, ".X..", false, 0.4),
        (HatBowHalfOpen, HatBowOpen, ".X..", false, 0.4),
        (HatSplash, HatBowOpen, ".X..", false, 0.4),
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
fn closing_the_pedal_across_a_second_contact_fades_through_the_join() -> TestResult {
    let open = SoundSet::from_hits(std::array::from_fn(|_| {
        (
            sound(vec![0.3; 100]),
            Some([sound(vec![0.2; 20]), sound(vec![0.4; 20])]),
        )
    }));
    for size in [1, 2, 4] {
        let mut seq = pair(HatBowOpen, HatPedal, ["XX.", "..."])?;
        let tracks = seq.arrangement.pattern().clone();
        let _ = seq.set_arrangement(Arrangement::new(
            tracks,
            vec![open.clone(), sound(vec![0.1; 100]).into()],
        )?);
        seq.play();
        // The second contact starts at 125. Close it one frame before the join.
        render(&mut seq, 144);
        seq.strike(1, Step::Accent);
        assert_all_close(
            &render_in_buffers(&mut seq, 4, size),
            &[0.3, 0.3, 0.2, 0.1],
            1e-6,
        );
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

#[test]
fn an_unheard_pedal_removed_or_muted_before_the_next_buffer_cannot_close_a_hat() -> TestResult {
    for remove in [true, false] {
        let mut seq = pair(HatBowOpen, HatPedal, ["....", "...."])?;
        seq.strike(0, Step::Accent);
        assert_all_close(&render(&mut seq, 1), &[0.3], 1e-6);
        seq.strike(1, Step::Accent);
        if remove {
            let tracks = seq.arrangement.pattern().tracks.iter().cloned();
            let sounds = seq.arrangement.sounds().cloned();
            let kept = Arrangement::from_tracks(tracks.zip(sounds).take(1))?;
            let _ = seq.set_arrangement(kept);
        } else {
            seq.set_track_strip(1, StripSettings::new(0.0, EqSettings::FLAT));
        }
        assert_all_close(&render(&mut seq, 5), &[0.3; 5], 1e-6);
    }
    Ok(())
}

fn hats_and_ride(a: Articulation, b: Articulation) -> Result<Sequencer, Box<dyn Error>> {
    let mut seq = pair(a, b, ["....", "...."])?;
    let ride = Track {
        part: RideBell.into(),
        cell: ".".parse()?,
        step: StepDuration::SIXTEENTH,
    };
    let mut tracks = seq.arrangement.pattern().tracks.clone();
    tracks.push(ride);
    let mut buffers: Vec<_> = seq.arrangement.sounds().cloned().collect();
    buffers.push(sound(vec![0.01; 600]).into());
    let _ = seq.set_arrangement(Arrangement::new(pattern(tracks), buffers)?);
    Ok(seq)
}

#[test]
fn a_pedal_can_close_a_ringing_hat_after_a_full_burst_of_ride_previews() -> TestResult {
    let mut seq = hats_and_ride(HatBowOpen, HatPedal)?;
    seq.strike(0, Step::Accent);
    let _ = render(&mut seq, 1);
    let mut out = [0.0; 5];
    let measured = allocation_counter::measure(|| {
        for _ in 0..super::MAX_VOICES {
            seq.strike(2, Step::Accent);
        }
        seq.strike(1, Step::Accent);
        seq.strike(1, Step::Accent);
        seq.render(&mut out);
    });
    assert_eq!((measured.count_total, measured.count_current), (0, 0));
    // One ride yields to the pedal. Another pedal adds nothing to the closure.
    assert_all_close(out.get(3..).ok_or("short")?, &[0.73; 2], 1e-5);
    Ok(())
}

#[test]
fn a_pedal_at_either_signed_zero_cannot_cut_off_an_open_hat() -> TestResult {
    for gain in [0.0, -0.0] {
        let mut seq = pair(HatBowOpen, HatPedal, ["X...", ".X.."])?;
        seq.set_track_strip(1, StripSettings::new(gain, EqSettings::FLAT));
        seq.play();
        assert_all_close(&render(&mut seq, 300), &[0.3; 300], 1e-6);
    }
    Ok(())
}

#[test]
fn closing_the_hats_never_steals_a_ride_to_start_a_suppressed_stroke() -> TestResult {
    for (a, b) in [(HatBowOpen, HatPedal), (HatPedal, HatBowOpen)] {
        for already_ringing in [true, false] {
            let mut seq = hats_and_ride(a, b)?;
            for _ in 1..super::MAX_VOICES {
                seq.strike(2, Step::Accent);
            }
            let _ = render(&mut seq, 1);
            let (open, pedal, level) = if a == HatBowOpen {
                (0, 1, 0.1)
            } else {
                (1, 0, 0.3)
            };
            if already_ringing {
                seq.strike(open, Step::Accent);
                let _ = render(&mut seq, 1);
                seq.strike(pedal, Step::Accent);
            } else {
                seq.strike(0, Step::Accent);
                seq.strike(1, Step::Accent);
            }
            let samples = render(&mut seq, 5);
            assert_all_close(samples.get(3..).ok_or("short")?, &[0.63 + level; 2], 1e-5);
        }
    }
    Ok(())
}

#[test]
fn a_queued_hat_follows_its_track_but_not_a_muted_or_reassigned_pad() -> TestResult {
    let mut seq = pair(HatBowOpen, HatPedal, ["....", "...."])?;
    let mut rows = seq.arrangement.pattern().tracks.clone();
    let mut sounds: Vec<_> = seq.arrangement.sounds().cloned().collect();
    rows.reverse();
    sounds.reverse();
    let ids = [seq.arrangement.track_id(1), seq.arrangement.track_id(0)];
    let swapped =
        Arrangement::new(pattern(rows.clone()), sounds.clone())?.with_track_ids(ids.to_vec());
    seq.strike(0, Step::Accent);
    let mut old = None;
    let mut out = [0.0; 1];
    let measured = allocation_counter::measure(|| {
        old = Some(seq.set_arrangement(swapped));
        seq.render(&mut out);
    });
    assert_eq!((measured.count_total, measured.count_current), (0, 0));
    assert_all_close(&out, &[0.3], 1e-6);
    seq.strike(0, Step::Accent);
    let muted = seq
        .arrangement
        .clone()
        .with_strips(vec![StripSettings::new(0.0, EqSettings::FLAT)]);
    let _ = seq.set_arrangement(muted);
    assert_all_close(&render(&mut seq, 5), &[0.3; 5], 1e-6);

    seq.set_track_strip(0, StripSettings::NEUTRAL);
    seq.strike(0, Step::Accent);
    // A WAV can remain the same buffer when its playing part changes.
    rows.first_mut().ok_or("no pedal")?.part = RideBell.into();
    let reassigned = Arrangement::new(pattern(rows), sounds)?.with_track_ids(ids.to_vec());
    let _ = seq.set_arrangement(reassigned);
    assert_all_close(&render(&mut seq, 5), &[0.3; 5], 1e-6);
    Ok(())
}

#[test]
fn a_burst_of_manual_hats_cannot_crowd_out_the_scheduled_close_or_allocate() -> TestResult {
    let mut seq = pair(HatBowOpen, HatPedal, ["....", "X..."])?;
    seq.play();
    let mut out = [0.0; 5];
    let measured = allocation_counter::measure(|| {
        for _ in 0..=super::MAX_VOICES {
            seq.strike(0, Step::Accent);
        }
        seq.render(&mut out);
    });
    assert_eq!((measured.count_total, measured.count_current), (0, 0));
    assert_all_close(&out, &[0.1; 5], 1e-6);

    for _ in 0..super::MAX_VOICES {
        seq.strike(0, Step::Accent);
    }
    let heard = render(&mut seq, 10);
    // The pedal keeps its slot. The busiest track gives up its own voice.
    assert_all_close(heard.get(3..).ok_or("short")?, &[19.0; 7], 2e-5);
    Ok(())
}

#[test]
fn mute_cancels_only_its_own_unheard_stroke() -> TestResult {
    let mut seq = pair(RideBell, HatPedal, ["....", "...."])?;
    seq.strike(0, Step::Accent);
    seq.strike(1, Step::Accent);
    seq.set_track_strip(1, StripSettings::new(0.0, EqSettings::FLAT));
    assert_all_close(&render(&mut seq, 4), &[0.3; 4], 1e-6);
    Ok(())
}
