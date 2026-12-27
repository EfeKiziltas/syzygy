//! Tests of the sounds that a new arrangement replaces or removes while they ring.

use proptest::prelude::*;
use std::sync::Arc;

use syzygy_engine::{Step, StepDuration, Tempo};

use super::test_support::{
    TestResult, assert_all_close, playing, render, render_in_buffers, sample_at, sound, track,
};
use super::voice::gain;
use super::{MAX_TRACKS, Sequencer};
use crate::arrangement::{Arrangement, TrackId};
use crate::eq::{EqSettings, Equalizer};
use crate::sound::{Sound, SoundSet};
use crate::strip::{ChannelStrip, StripSettings};
use crate::synth::{Design, Drum};

const RATE: u32 = 48_000;
/// How long a cut sound fades out: 3 ms at 48 kHz.
const FADE: u16 = 144;

#[test]
fn contacts_follow_the_track_across_a_move_and_tempo_change_and_ignore_listen() -> TestResult {
    let varied = SoundSet::from_hits(std::array::from_fn(|_| {
        (
            sound(vec![0.1; 8]),
            Some([sound(vec![0.2; 2]), sound(vec![0.3; 2])]),
        )
    }));
    let mut tracks = [
        (track("X", StepDuration::QUARTER)?, varied.clone()),
        (track(".", StepDuration::QUARTER)?, varied),
    ];
    let mut seq = Sequencer::new(1_000, Tempo::new(120)?);
    let _ = seq.set_arrangement(
        Arrangement::from_tracks(tracks.clone())?.with_track_ids(vec![TrackId(1), TrackId(2)]),
    );
    seq.play();
    assert_eq!(render(&mut seq, 125).first(), Some(&0.1));
    seq.strike(0, Step::Accent);
    assert_eq!(render(&mut seq, 125).first(), Some(&0.1));
    tracks.reverse();
    let moved = Arrangement::from_tracks(tracks)?.with_track_ids(vec![TrackId(2), TrackId(1)]);
    let _ = seq.set_arrangement(moved);
    seq.set_tempo(Tempo::new(60)?);
    // Half a beat to go at the new tempo.
    assert_eq!(render(&mut seq, 501).last(), Some(&0.2));
    Ok(())
}

/// The volume of a sound `frame` frames after it was cut.
fn ramp(frame: usize) -> f32 {
    let gone = u16::try_from(frame).unwrap_or(FADE).min(FADE);
    f32::from(FADE - gone) / f32::from(FADE)
}

/// The largest step from one sample to the next.
fn largest_step(samples: &[f32]) -> f32 {
    samples
        .windows(2)
        .map(|pair| (sample_at(pair, 1) - sample_at(pair, 0)).abs())
        .fold(0.0, f32::max)
}

/// A long, smooth sound with peaks of 0.5: one wave lasts 400 frames.
fn wave() -> Sound {
    (0..20_000_u16)
        .map(|frame| (f32::from(frame) * std::f32::consts::TAU / 400.0).cos() * 0.5)
        .collect()
}

/// An equalizer that is far from flat.
fn tone() -> EqSettings {
    EqSettings::new(9.0, -4.0, 6.0)
}

/// A long sound that stays at 1.
fn level() -> Sound {
    sound(vec![1.0; 20_000])
}

/// One track for each entry, with this name, notation, sound and strip.
fn tracks(entries: &[(u64, &str, &Sound, StripSettings)]) -> Result<Arrangement, TestCaseError> {
    let mut parts = Vec::new();
    for (_, notation, sound, _) in entries {
        parts.push((track(notation, StepDuration::QUARTER)?, Arc::clone(sound)));
    }
    Ok(Arrangement::from_tracks(parts)?
        .with_track_ids(entries.iter().map(|entry| TrackId(entry.0)).collect())
        .with_strips(entries.iter().map(|entry| entry.3).collect()))
}

/// A sequencer that has struck the first beat of `arrangement` and played `frames` frames.
fn struck(arrangement: Arrangement, frames: usize) -> Result<Sequencer, TestCaseError> {
    let mut sequencer = Sequencer::new(RATE, Tempo::new(120)?);
    let _ = sequencer.set_arrangement(arrangement);
    sequencer.play();
    render(&mut sequencer, frames);
    Ok(sequencer)
}

fn bits(samples: &[f32]) -> Vec<u32> {
    samples.iter().map(|sample| sample.to_bits()).collect()
}

fn volume(gain: f32) -> StripSettings {
    StripSettings::new(gain, EqSettings::FLAT)
}

#[test]
fn a_replaced_or_removed_kick_does_not_click() -> TestResult {
    let kick = |place| {
        let drum = super::test_support::DRUM;
        let pitch_hz = if place == 1 { 110.0 } else { drum.pitch_hz };
        Design::Drum(Drum { pitch_hz, ..drum }).sounds(RATE)
    };
    let whole = render(&mut playing(kick(0), "X.")?, 6_000);
    // The loudest moment once the attack is over: the worst place to cut.
    let after_attack = whole.iter().enumerate().skip(2_000);
    let (swap, height) = after_attack
        .map(|(frame, sample)| (frame, sample.abs()))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap_or_default();
    let normal = largest_step(whole.get(2_000..).unwrap_or_default());
    assert!(height > 10.0 * normal, "{height} is no worse than {normal}");

    let rest = track(".", StepDuration::QUARTER)?;
    let replaced = Arrangement::from_tracks([(rest, kick(1))])?;
    for next in [replaced, Arrangement::default()] {
        let mut sequencer = playing(kick(0), "X.")?;
        let mut out = render(&mut sequencer, swap + 1);
        let _ = sequencer.set_arrangement(next);
        out.extend(render(&mut sequencer, 1_000));
        let largest = largest_step(out.get(2_000..).unwrap_or_default());
        // The fade adds its own slope, and no more.
        assert!(
            largest <= normal + height / f32::from(FADE),
            "a step of {largest} where {normal} is normal"
        );
        let after = out.iter().skip(swap + 1 + usize::from(FADE));
        assert!(after.copied().all(|sample| sample == 0.0));
    }
    Ok(())
}

#[test]
fn a_cut_sound_fades_at_the_volume_of_its_track() -> TestResult {
    let old = wave();
    let half = volume(0.5);
    let mut uncut = struck(tracks(&[(1, "X...", &old, half)])?, 1_000)?;
    let expected: Vec<f32> = render(&mut uncut, 400)
        .iter()
        .enumerate()
        .map(|(frame, sample)| sample * ramp(frame))
        .collect();
    let replaced = tracks(&[(1, ".", &wave(), half)])?;
    let mut sequencer = struck(tracks(&[(1, "X...", &old, half)])?, 1_000)?;
    let _ = sequencer.set_arrangement(replaced);
    assert_all_close(&render(&mut sequencer, 400), &expected, 1e-6);
    Ok(())
}

#[test]
fn a_replaced_sound_fades_through_the_equalizer_of_its_track() -> TestResult {
    let strip = StripSettings::new(1.0, tone());
    let old = wave();
    // The same signal, faded first and then put through one equalizer.
    let mut dry = struck(tracks(&[(1, "X...", &old, StripSettings::NEUTRAL)])?, 0)?;
    let mut expected = render(&mut dry, 1_400);
    for (frame, sample) in expected.iter_mut().skip(1_000).enumerate() {
        *sample *= ramp(frame);
    }
    let mut equalizer = Equalizer::new(RATE);
    equalizer.set(tone());
    equalizer.process(&mut expected);

    let mut sequencer = struck(tracks(&[(1, "X...", &old, strip)])?, 1_000)?;
    let _ = sequencer.set_arrangement(tracks(&[(1, ".", &wave(), strip)])?);
    let actual = render(&mut sequencer, 400);
    assert_all_close(&actual, expected.get(1_000..).unwrap_or_default(), 1e-4);
    Ok(())
}

#[test]
fn a_removed_track_fades_with_the_strip_it_had() -> TestResult {
    let strip = StripSettings::new(0.5, tone());
    let short = sound(vec![0.5; 1_000]);
    // While the sound rings, and when only the equalizer still does.
    for old in [wave(), short] {
        let before = || tracks(&[(1, "X...", &old, strip)]);
        let uncut = render(&mut struck(before()?, 1_010)?, 400);
        let mut sequencer = struck(before()?, 1_010)?;
        let _ = sequencer.set_arrangement(Arrangement::default());
        let out = render(&mut sequencer, 400);
        let height = sample_at(&uncut, 0);
        assert!(height.abs() > 0.01, "{height}");
        // It starts where the sound was and falls to nothing without a jump.
        assert!((sample_at(&out, 0) - height).abs() < 1e-6);
        let slope = 2.0 * height.abs() / f32::from(FADE);
        assert!(largest_step(&out) <= largest_step(&uncut) + slope);
        assert!(out.iter().skip(usize::from(FADE)).all(|s| *s == 0.0));
    }
    Ok(())
}

#[test]
fn a_muted_track_stays_silent_and_a_mute_works_during_the_fade() -> TestResult {
    let (old, new) = (level(), level());
    let muted = volume(0.0);
    for next in [tracks(&[(1, ".", &new, muted)])?, Arrangement::default()] {
        let mut sequencer = struck(tracks(&[(1, "X...", &old, StripSettings::NEUTRAL)])?, 100)?;
        sequencer.set_track_strip(0, muted);
        render(&mut sequencer, 500);
        let _ = sequencer.set_arrangement(next);
        assert!(render(&mut sequencer, 400).iter().all(|s| *s == 0.0));
    }

    // Muted in the middle of the fade: the volume slides down (5 ms) on top of it.
    let mut sequencer = struck(tracks(&[(1, "X...", &old, StripSettings::NEUTRAL)])?, 100)?;
    let _ = sequencer.set_arrangement(tracks(&[(1, ".", &new, StripSettings::NEUTRAL)])?);
    render(&mut sequencer, 50);
    sequencer.set_track_strip(0, muted);
    let out = render(&mut sequencer, 50);
    assert!((sample_at(&out, 47) - ramp(97) * 0.8).abs() < 1e-3);
    Ok(())
}

/// A ghost stroke and then an accent, 112 frames apart, both long and level.
fn ghost_and_accent(sounds: &SoundSet) -> Result<Sequencer, TestCaseError> {
    let hits = track(&format!("gX{}", ".".repeat(62)), StepDuration::new(1, 64)?)?;
    let mut sequencer = Sequencer::new(RATE, Tempo::new(400)?);
    let _ = sequencer.set_arrangement(Arrangement::from_tracks([(hits, sounds.clone())])?);
    sequencer.play();
    render(&mut sequencer, 200);
    Ok(sequencer)
}

#[test]
fn a_second_swap_adds_to_a_fade_that_is_not_over() -> TestResult {
    let accent = level();
    let set = |ghost: Sound, accent: &Sound| SoundSet::new(ghost, level(), Arc::clone(accent));
    let rest = track(".", StepDuration::QUARTER)?;
    let first = Arrangement::from_tracks([(rest.clone(), set(level(), &accent))])?;
    let second = Arrangement::from_tracks([(rest, set(level(), &level()))])?;
    let ghost = gain(Step::Ghost);
    let expected: Vec<f32> = (0..200)
        .map(|frame| ghost * ramp(frame + 50) + ramp(frame))
        .collect();
    // The track gets yet another sound, or is removed.
    for second in [second, Arrangement::default()] {
        let mut sequencer = ghost_and_accent(&set(level(), &accent))?;
        // The ghost stroke is cut first; the accent rings on.
        let _ = sequencer.set_arrangement(first.clone());
        let out = render(&mut sequencer, 50);
        assert!((sample_at(&out, 49) - (ghost * ramp(49) + 1.0)).abs() < 1e-6);
        let _ = sequencer.set_arrangement(second);
        assert_all_close(&render(&mut sequencer, 200), &expected, 1e-6);
    }
    Ok(())
}

#[test]
fn a_fade_follows_its_track_to_another_slot() -> TestResult {
    let (one, two) = (level(), level());
    let (half, quarter) = (volume(0.5), volume(0.25));
    let before = tracks(&[(1, "X...", &one, half), (2, "X...", &two, quarter)])?;
    let mut sequencer = struck(before, 100)?;
    // Track 2 gets another sound, and then track 1 is removed.
    let new = level();
    let replaced = tracks(&[(1, "....", &one, half), (2, ".", &new, quarter)])?;
    let _ = sequencer.set_arrangement(replaced);
    render(&mut sequencer, 40);
    let _ = sequencer.set_arrangement(tracks(&[(2, ".", &new, quarter)])?);
    let expected: Vec<f32> = (0..200)
        .map(|frame| 0.25 * ramp(frame + 40) + 0.5 * ramp(frame))
        .collect();
    let out = render(&mut sequencer, 200);
    // The volume of track 1, faded, is gone; that of track 2 did not change.
    assert_eq!(
        sequencer.strips.first().map(ChannelStrip::settings),
        Some(quarter)
    );
    let first = sample_at(&out, 0);
    assert!((first - sample_at(&expected, 0)).abs() < 1e-6, "{first}");
    assert!(largest_step(&out) <= 2.0 * largest_step(&expected));
    assert!(out.iter().skip(usize::from(FADE)).all(|s| *s == 0.0));
    Ok(())
}

#[test]
fn a_sound_that_was_already_fading_goes_on_from_where_it_was() -> TestResult {
    // One stroke every 112.5 frames: the 65th, on frame 7200, takes a voice.
    let level = sound(vec![0.01; 20_000]);
    let busy = track("X", StepDuration::new(1, 64)?)?;
    let mut sequencer = Sequencer::new(RATE, Tempo::new(400)?);
    let _ = sequencer.set_arrangement(Arrangement::from_tracks([(busy, level)])?);
    sequencer.play();
    render(&mut sequencer, 7_250);
    assert_eq!(sequencer.steals, [7_200]);
    let _ = sequencer.set_arrangement(Arrangement::default());
    let expected: Vec<f32> = (0..200)
        .map(|frame| 0.64 * ramp(frame) + 0.01 * ramp(frame + 50))
        .collect();
    assert_all_close(&render(&mut sequencer, 200), &expected, 1e-5);
    Ok(())
}

#[test]
fn every_track_can_fade_at_once_and_again() -> TestResult {
    let slots = 0..MAX_TRACKS as u64;
    let all = |notation| -> Result<Arrangement, TestCaseError> {
        let level = sound(vec![0.01; 20_000]);
        let entry = |id| (id, notation, &level, StripSettings::NEUTRAL);
        tracks(&slots.clone().map(entry).collect::<Vec<_>>())
    };
    let mut sequencer = struck(all("X...")?, 100)?;
    let _ = sequencer.set_arrangement(all(".")?);
    let first = render(&mut sequencer, 50);
    let _ = sequencer.set_arrangement(Arrangement::default());
    let second = render(&mut sequencer, 200);
    let out = [first, second].concat();
    let expected: Vec<f32> = (0..250).map(|frame| 0.16 * ramp(frame)).collect();
    assert_all_close(&out, &expected, 1e-6);
    Ok(())
}

#[test]
fn a_fade_goes_on_after_stop() -> TestResult {
    let old = level();
    for next in [
        tracks(&[(1, ".", &level(), StripSettings::NEUTRAL)])?,
        Arrangement::default(),
    ] {
        // Stopped after the swap, and before it.
        for stop_first in [false, true] {
            let mut sequencer = struck(tracks(&[(1, "X...", &old, StripSettings::NEUTRAL)])?, 100)?;
            if stop_first {
                sequencer.stop();
            }
            let _ = sequencer.set_arrangement(next.clone());
            sequencer.stop();
            let expected: Vec<f32> = (0..300).map(ramp).collect();
            assert_eq!(render(&mut sequencer, 300), expected);
        }
    }
    Ok(())
}

#[test]
fn a_swap_that_changes_no_sound_changes_no_bit() -> TestResult {
    let (one, two) = (wave(), level());
    let strip = StripSettings::new(0.8, tone());
    let arrangement = tracks(&[
        (1, "Xx", &one, StripSettings::NEUTRAL),
        (2, "xgX", &two, strip),
    ])?;
    let mut left_alone = struck(arrangement.clone(), 700)?;
    let mut swapped = struck(arrangement.clone(), 700)?;
    for _ in 0..40 {
        let _ = swapped.set_arrangement(arrangement.clone());
        let expected = render(&mut left_alone, 1_111);
        assert_eq!(bits(&render(&mut swapped, 1_111)), bits(&expected));
    }
    Ok(())
}

#[test]
fn the_size_of_the_buffers_does_not_matter_to_a_fade() -> TestResult {
    // Not rendered until every filter is silent: an equalizer rounds what is
    // left of its ringing (some 1e-20) to zero at the end of a buffer.
    let (one, two) = (wave(), wave());
    for strip in [StripSettings::NEUTRAL, StripSettings::new(0.8, tone())] {
        let run = |buffer: usize| -> Result<Vec<f32>, TestCaseError> {
            let mut out = Vec::new();
            let mut sequencer = struck(
                tracks(&[(1, "Xx", &one, strip), (2, "xX", &two, strip)])?,
                0,
            )?;
            out.extend(render_in_buffers(&mut sequencer, 1_100, buffer));
            // Track 1 is replaced, and 60 frames later track 2 is removed.
            let new = wave();
            let _ = sequencer
                .set_arrangement(tracks(&[(1, "Xx", &new, strip), (2, "xX", &two, strip)])?);
            out.extend(render_in_buffers(&mut sequencer, 60, buffer));
            let _ = sequencer.set_arrangement(tracks(&[(1, "Xx", &new, strip)])?);
            out.extend(render_in_buffers(&mut sequencer, 1_000, buffer));
            Ok(out)
        };
        let expected = bits(&run(2_160)?);
        for buffer in [1, 7, 64, 97, 128, 129, 512, 1_000] {
            assert!(bits(&run(buffer)?) == expected, "buffers of {buffer}");
        }
    }
    Ok(())
}

#[test]
fn a_fade_takes_three_milliseconds_at_any_sample_rate() -> TestResult {
    let old = level();
    // Below 1000 Hz there is no room for a fade, and the sound is cut off.
    for (rate, frames) in [
        (0, 0),
        (1, 0),
        (999, 0),
        (1_000, 3),
        (8_000, 24),
        (44_100, 132),
        (192_000, 576),
        (768_000, 2_304),
    ] {
        for next in [
            tracks(&[(1, ".", &level(), StripSettings::NEUTRAL)])?,
            Arrangement::default(),
        ] {
            let mut sequencer = Sequencer::new(rate, Tempo::new(120)?);
            let rests = ".".repeat(63);
            let hit = tracks(&[(1, &format!("X{rests}"), &old, StripSettings::NEUTRAL)])?;
            let _ = sequencer.set_arrangement(hit);
            sequencer.play();
            render(&mut sequencer, 1);
            let _ = sequencer.set_arrangement(next);
            let out = render(&mut sequencer, frames + 10);
            let heard = out.iter().filter(|sample| **sample > 0.0).count();
            assert_eq!(heard, frames, "{rate} Hz");
            if frames > 0 {
                assert_eq!(sample_at(&out, 0).to_bits(), 1.0_f32.to_bits());
                let slope = 1.0 / f32::from(u16::try_from(frames)?);
                assert!(largest_step(&out) <= slope + 1e-6, "{rate} Hz");
            }
        }
    }
    Ok(())
}
