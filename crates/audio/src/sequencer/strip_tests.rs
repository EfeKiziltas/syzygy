//! Tests of the volume and equalizer of the tracks.

use proptest::prelude::*;
use std::sync::Arc;

use syzygy_engine::{StepDuration, Tempo, Track};

use super::test_support::{
    TestResult, assert_all_close, constant_arrangement, render, render_fresh, sound, track,
};
use super::{MAX_TRACKS, RENDER_CHUNK, Sequencer};
use crate::arrangement::{Arrangement, TrackId};
use crate::eq::{EqSettings, Equalizer};
use crate::sound::Sound;
use crate::strip::{ChannelStrip, StripSettings};
use crate::synth::Design;

/// Two tracks that play different, quiet, 2000-sample sounds, so they sound
/// apart and together stay inside full scale.
fn mix_tracks() -> Result<Vec<(Track, Sound)>, TestCaseError> {
    let wave = |period: u16| -> Sound {
        let samples = (0..2_000_u16)
            .map(|index| f32::from(index % period) / f32::from(period) * 0.5 - 0.25)
            .collect();
        sound(samples)
    };
    Ok(vec![
        (track("X.x.", StepDuration::EIGHTH)?, wave(37)),
        (track("xXg", StepDuration::SIXTEENTH)?, wave(91)),
    ])
}

fn mixed(
    tracks: Vec<(Track, Sound)>,
    strips: Vec<StripSettings>,
) -> Result<Arrangement, TestCaseError> {
    Ok(Arrangement::from_tracks(tracks)?.with_strips(strips))
}

#[test]
fn neutral_strips_change_no_bit() -> TestResult {
    let plain = render_fresh(mixed(mix_tracks()?, vec![])?, 30_000)?;
    let neutral = mixed(mix_tracks()?, vec![StripSettings::NEUTRAL; 2])?;
    let explicit = render_fresh(neutral, 30_000)?;
    assert!(plain.iter().any(|sample| *sample != 0.0));
    assert_eq!(bits(&plain), bits(&explicit));

    // A strip that was changed and then put back is a bypass again once it has settled.
    let mut sequencer = Sequencer::new(48_000, Tempo::new(120)?);
    let _ = sequencer.set_arrangement(mixed(mix_tracks()?, vec![])?);
    sequencer.set_track_strip(0, StripSettings::new(0.3, EqSettings::new(6.0, 0.0, 0.0)));
    sequencer.play();
    render(&mut sequencer, 1_000);
    sequencer.set_track_strip(0, StripSettings::NEUTRAL);
    render(&mut sequencer, 1_000);
    let mut fresh = Sequencer::new(48_000, Tempo::new(120)?);
    let _ = fresh.set_arrangement(mixed(mix_tracks()?, vec![])?);
    fresh.play();
    render(&mut fresh, 2_000);
    // The equalizer's memory was cleared when it went flat, so only the
    // voices that started before the change differ; later strokes agree.
    let after = render(&mut sequencer, 30_000);
    let reference = render(&mut fresh, 30_000);
    assert_eq!(
        bits(after.get(12_000..).unwrap_or_default()),
        bits(reference.get(12_000..).unwrap_or_default())
    );
    Ok(())
}

fn bits(samples: &[f32]) -> Vec<u32> {
    samples.iter().map(|sample| sample.to_bits()).collect()
}

#[test]
fn a_track_gain_scales_only_that_track() -> TestResult {
    let tracks = mix_tracks()?;
    let solo = |index: usize| -> Result<Vec<f32>, TestCaseError> {
        let one = tracks
            .get(index)
            .cloned()
            .ok_or(TestCaseError::fail("no track"))?;
        render_fresh(Arrangement::from_tracks([one])?, 30_000)
    };
    let (first, second) = (solo(0)?, solo(1)?);
    let strips = vec![
        StripSettings::new(0.5, EqSettings::FLAT),
        StripSettings::NEUTRAL,
    ];
    let both = render_fresh(mixed(tracks, strips)?, 30_000)?;
    let expected: Vec<f32> = first
        .iter()
        .zip(&second)
        .map(|(a, b)| a * 0.5 + b)
        .collect();
    assert_all_close(&both, &expected, 1e-6);
    Ok(())
}

#[test]
fn a_track_equalizer_shapes_only_that_track() -> TestResult {
    let tracks = mix_tracks()?;
    let eq = EqSettings::new(6.0, -4.0, 5.0);
    let solo = |index: usize| -> Result<Vec<f32>, TestCaseError> {
        let one = tracks
            .get(index)
            .cloned()
            .ok_or(TestCaseError::fail("no track"))?;
        render_fresh(Arrangement::from_tracks([one])?, 30_000)
    };
    let (mut first, second) = (solo(0)?, solo(1)?);
    let mut equalizer = Equalizer::new(48_000);
    equalizer.snap(eq);
    equalizer.process(&mut first);
    let expected: Vec<f32> = first.iter().zip(&second).map(|(a, b)| a + b).collect();
    let strips = vec![StripSettings::new(1.0, eq), StripSettings::NEUTRAL];
    let both = render_fresh(mixed(tracks, strips)?, 30_000)?;
    assert_all_close(&both, &expected, 5e-4);
    Ok(())
}

#[test]
fn a_track_that_goes_quiet_leaves_the_others_alone() -> TestResult {
    let tracks = mix_tracks()?;
    let only_second = Arrangement::from_tracks([tracks
        .get(1)
        .cloned()
        .ok_or(TestCaseError::fail("no track"))?])?;
    let second = render_fresh(only_second, 30_000)?;
    let strips = vec![
        StripSettings::new(0.0, EqSettings::FLAT),
        StripSettings::NEUTRAL,
    ];
    let both = render_fresh(mixed(tracks, strips)?, 30_000)?;
    assert_eq!(bits(&both), bits(&second));
    Ok(())
}

fn constant_sequencer() -> Result<Sequencer, TestCaseError> {
    let mut sequencer = Sequencer::new(48_000, Tempo::new(120)?);
    let _ = sequencer.set_arrangement(constant_arrangement(&sound(vec![1.0; 100_000]))?);
    sequencer.play();
    Ok(sequencer)
}

#[test]
fn a_gain_change_slides_to_the_target_and_holds_it() -> TestResult {
    let mut sequencer = constant_sequencer()?;
    let first = render(&mut sequencer, 100);
    assert!(
        first
            .iter()
            .all(|sample| sample.to_bits() == 1.0_f32.to_bits())
    );

    sequencer.set_track_strip(0, StripSettings::new(0.25, EqSettings::FLAT));
    let sliding = render(&mut sequencer, 500);
    let mut previous = 1.0_f32;
    for sample in &sliding {
        // 5 ms at 48 kHz is 240 samples for a change from 0 to 1.
        assert!(previous - sample <= 1.0 / 240.0 + 1e-6);
        assert!(*sample <= previous);
        previous = *sample;
    }
    assert!(sliding.get(100).is_some_and(|sample| *sample > 0.25));
    assert!(
        sliding
            .iter()
            .skip(200)
            .all(|sample| sample.to_bits() == 0.25_f32.to_bits())
    );

    sequencer.set_track_strip(0, StripSettings::new(0.0, EqSettings::FLAT));
    render(&mut sequencer, 500);
    assert!(
        render(&mut sequencer, 1_000)
            .iter()
            .all(|sample| *sample == 0.0)
    );
    Ok(())
}

#[test]
fn a_strip_for_a_track_that_does_not_exist_is_ignored() -> TestResult {
    let mut sequencer = constant_sequencer()?;
    sequencer.set_track_strip(MAX_TRACKS, StripSettings::new(0.0, EqSettings::FLAT));
    sequencer.set_track_strip(usize::MAX, StripSettings::new(0.0, EqSettings::FLAT));
    assert!(
        render(&mut sequencer, 500)
            .iter()
            .all(|sample| sample.to_bits() == 1.0_f32.to_bits())
    );
    Ok(())
}

#[test]
fn removing_a_track_leaves_the_strips_of_the_others_where_they_were() -> TestResult {
    let long = sound(vec![0.1; 100_000]);
    let tracks = |keep: &[usize], gains: &[f32]| -> Result<Arrangement, TestCaseError> {
        let mut kept = Vec::new();
        for _ in keep {
            kept.push((track("X", StepDuration::QUARTER)?, Arc::clone(&long)));
        }
        let ids = keep.iter().map(|&index| TrackId(index as u64)).collect();
        let strips = gains
            .iter()
            .map(|&gain| StripSettings::new(gain, EqSettings::FLAT))
            .collect();
        Ok(Arrangement::from_tracks(kept)?
            .with_track_ids(ids)
            .with_strips(strips))
    };
    let mut sequencer = Sequencer::new(1_000, Tempo::new(120)?);
    let _ = sequencer.set_arrangement(tracks(&[1, 2, 3], &[1.0, 0.5, 0.25])?);
    sequencer.play();
    let _ = render(&mut sequencer, 100);

    // Track 2 goes: track 3 moves up a place and must keep its own 0.25,
    // with no slide from the 0.5 of the track that was there.
    let _ = sequencer.set_arrangement(tracks(&[1, 3], &[1.0, 0.25])?);
    // The sound of track 2 fades out first, over 3 frames at this rate.
    let _ = render(&mut sequencer, 3);
    let out = render(&mut sequencer, 300);
    let first = out
        .first()
        .copied()
        .ok_or(TestCaseError::fail("no output"))?;
    assert!((first - 0.125).abs() < 1e-6, "{first}");
    assert!(out.iter().all(|sample| sample.to_bits() == first.to_bits()));
    Ok(())
}

#[test]
fn a_strip_with_nothing_to_do_is_skipped_and_the_sound_stays_the_same() -> TestResult {
    // Two tracks with a tone control; the first sounds once, the second never.
    let eq = EqSettings::new(6.0, -4.0, 5.0);
    let strips = vec![StripSettings::new(0.5, eq), StripSettings::new(0.5, eq)];
    let tracks = vec![
        (track("X...", StepDuration::QUARTER)?, sound(vec![0.5; 40])),
        (track("....", StepDuration::QUARTER)?, sound(vec![0.5; 40])),
    ];
    let arrangement = Arrangement::from_tracks(tracks)?.with_strips(strips);
    let mut sequencer = Sequencer::new(48_000, Tempo::new(120)?);
    let _ = sequencer.set_arrangement(arrangement);
    sequencer.play();
    for bus in &mut sequencer.buses {
        bus.fill(7.0);
    }
    let mut quiet = vec![0.0_f32; RENDER_CHUNK];
    sequencer.render(&mut quiet);
    // The second track never sounded: its bus was left alone, which is
    // the work saved. The first track is playing, so its bus was used.
    assert!(
        sequencer
            .buses
            .get(1)
            .is_some_and(|bus| bus.iter().all(|s| s.to_bits() == 7.0_f32.to_bits()))
    );
    assert!(
        sequencer
            .buses
            .first()
            .is_some_and(|bus| bus.iter().all(|s| s.to_bits() != 7.0_f32.to_bits()))
    );
    assert!(quiet.iter().any(|s| *s != 0.0));

    // Once the sound and the filter tail are over, every strip is skipped
    // and the output is exactly zero, as processing the silence would give.
    let _ = render(&mut sequencer, 12_000);
    assert!(sequencer.strips.iter().take(2).all(ChannelStrip::is_idle));
    for bus in &mut sequencer.buses {
        bus.fill(7.0);
    }
    let silence = render(&mut sequencer, 4 * RENDER_CHUNK);
    assert!(silence.iter().all(|s| s.to_bits() == 0.0_f32.to_bits()));
    assert!(
        sequencer
            .buses
            .iter()
            .all(|bus| bus.iter().all(|s| s.to_bits() == 7.0_f32.to_bits()))
    );
    Ok(())
}

/// The largest step from one sample to the next in the 10 ms around a change
/// of the equalizer, 25 ms into a kick.
fn largest_step(before: EqSettings, after: EqSettings) -> Result<f32, TestCaseError> {
    let kick = Design::Drum(super::test_support::DRUM).sounds(48_000);
    let arrangement = Arrangement::from_tracks([(track("X", StepDuration::QUARTER)?, kick)])?;
    let strips = vec![StripSettings::new(1.0, before)];
    let mut sequencer = Sequencer::new(48_000, Tempo::new(60)?);
    let _ = sequencer.set_arrangement(arrangement.with_strips(strips));
    sequencer.play();
    let mut out = render(&mut sequencer, 1_200);
    sequencer.set_track_strip(0, StripSettings::new(1.0, after));
    out.extend(render(&mut sequencer, 240));
    let around = out.iter().skip(960);
    let steps = around
        .clone()
        .zip(around.skip(1))
        .map(|(a, b)| (b - a).abs());
    Ok(steps.fold(0.0, f32::max))
}

#[test]
fn a_change_of_the_equalizer_does_not_click() -> TestResult {
    let eq = EqSettings::new;
    for (before, after) in [
        (eq(6.0, 0.0, 0.0), EqSettings::FLAT),
        (EqSettings::FLAT, eq(12.0, 12.0, 12.0)),
        (eq(1.0, 0.0, 3.0), eq(0.0, 0.0, 3.0)),
        (eq(6.0, 0.0, 6.0), eq(6.0, 0.0, 0.0)),
        (eq(0.0, 0.0, 12.0), eq(0.0, 0.0, -12.0)),
        (eq(0.0, 0.0, 3.0), eq(0.0, 0.0, 2.0)),
        (eq(12.0, 12.0, 12.0), eq(12.0, 0.0, 0.0)),
    ] {
        let own = largest_step(before, before)?.max(largest_step(after, after)?);
        let changed = largest_step(before, after)?;
        assert!(
            changed <= 1.5 * own,
            "{before:?} to {after:?}: {changed}, not {own}"
        );
    }
    Ok(())
}
