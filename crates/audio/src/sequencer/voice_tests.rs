//! Tests of which sounds ring, and of what happens when there are too many.

use proptest::prelude::*;
use std::sync::Arc;

use syzygy_engine::{Step, StepDuration, Tempo, Track};

use super::test_support::{
    TestResult, arrangement_of, assert_all_close, constant_arrangement, pattern, playing, render,
    render_fresh, render_in_buffers, sample_at, sound, track,
};
use super::voice::{Voice, add_fading_voice, gain, mix_voice, start_voice};
use super::{MAX_FADING, MAX_TRACKS, MAX_VOICES, Sequencer};
use crate::arrangement::Arrangement;
use crate::eq::EqSettings;
use crate::sound::{Contact, Sound, SoundSet};
use crate::strip::StripSettings;
use crate::transport::Transport;

#[test]
fn a_harder_stroke_is_played_louder_and_a_rest_not_at_all() {
    assert_eq!(gain(Step::Rest).to_bits(), 0.0_f32.to_bits());
    assert!(gain(Step::Ghost) < gain(Step::Stroke));
    assert!(gain(Step::Stroke) < gain(Step::Accent));
}

#[test]
fn repeated_hits_vary_the_contact_but_keep_their_level_and_tail() -> TestResult {
    let sounds = crate::Design::Drum(crate::Drum {
        pitch_hz: 180.0,
        seconds: 0.3,
        click: 0.9,
        wires: 0.8,
        brightness: 0.75,
        overtones: 0.8,
        body: 0.7,
        level: 1.0,
        ..Default::default()
    })
    .sounds(48_000);
    // At 120 bpm the drum has stopped ringing before the next quarter.
    // Interleaving strengths catches variation tied to the step index.
    let mut seq = playing(sounds, "gxX")?;
    let mut hits = vec![0.0; 24_000 * 3 * 4];
    let memory = allocation_counter::measure(|| seq.render(&mut hits));
    assert_eq!((memory.count_total, memory.count_current), (0, 0));
    let energy = |contact: &[f32]| contact.iter().map(|x| x * x).sum::<f32>();
    for strength in 0..3 {
        let mut strokes = hits
            .as_chunks::<24_000>()
            .0
            .iter()
            .skip(strength)
            .step_by(3);
        let first = strokes
            .next()
            .ok_or_else(|| TestCaseError::fail("no first stroke"))?;
        let (contact, tail) = first
            .split_at_checked(960)
            .ok_or_else(|| TestCaseError::fail("short stroke"))?;
        assert!(energy(tail) > 0.0);
        let mut last = contact;
        for stroke in strokes.by_ref().take(2) {
            let (next, ringing) = stroke
                .split_at_checked(960)
                .ok_or_else(|| TestCaseError::fail("short repeat"))?;
            assert!(
                next != last && next != contact,
                "identical contact at strength {strength}"
            );
            assert_all_close(ringing, tail, 0.0);
            assert!((0.8..1.25).contains(&(energy(next) / energy(contact))));
            last = next;
        }
        let fourth = strokes
            .next()
            .ok_or_else(|| TestCaseError::fail("no fourth stroke"))?;
        assert_all_close(fourth, first, 0.0);
    }
    seq.stop();
    seq.play();
    // The device can end a buffer on either side of the join or exactly on it.
    for size in [127, 960, 1024] {
        let replay = render_in_buffers(&mut seq, hits.len(), size);
        assert_all_close(&hits, &replay, 0.0);
        seq.stop();
        seq.play();
    }
    Ok(())
}

#[test]
fn a_burst_of_previews_leaves_each_scheduled_accent_in_place() -> TestResult {
    let varied = SoundSet::from_hits(std::array::from_fn(|_| {
        (
            sound(vec![0.4; 4]),
            Some([sound(vec![0.2; 2]), sound(vec![0.3; 2])]),
        )
    }));
    let other = SoundSet::from(sound(vec![0.1; 4]));
    for (preview, tracks) in [(0, [varied.clone(), other.clone()]), (1, [other, varied])] {
        for count in [MAX_VOICES - 1, MAX_VOICES] {
            let rows = vec![track("X", StepDuration::QUARTER)?; 2];
            let mut seq = Sequencer::new(1_000, Tempo::new(120)?);
            let _ = seq.set_arrangement(Arrangement::new(pattern(rows), tracks.to_vec())?);
            seq.play();
            let mut frame = [0.0];
            let memory = allocation_counter::measure(|| {
                for _ in 0..count {
                    seq.strike(preview, Step::Ghost);
                }
                seq.render(&mut frame);
            });
            assert_eq!(memory.count_total, 0);
            // Both accents plus the 62 previews that fit alongside them.
            assert_all_close(&frame, &[0.4 + 0.1 + 62.0 * 0.4 * gain(Step::Ghost)], 1e-5);
            render(&mut seq, 499);
            assert_all_close(&render(&mut seq, 1), &[0.2 + 0.1], 1e-6);
        }
    }
    Ok(())
}

#[test]
fn a_new_arrangement_brings_its_strips_without_a_fade_in() -> TestResult {
    // From fresh: the very first sample is already at the gain.
    let strip = StripSettings::new(0.5, EqSettings::FLAT);
    let hit = (track("X", StepDuration::QUARTER)?, sound(vec![1.0; 100]));
    let hit = Arrangement::from_tracks([hit])?.with_strips(vec![strip]);
    let first = render_fresh(hit, 10)?;
    assert!(
        first
            .iter()
            .all(|sample| sample.to_bits() == 0.5_f32.to_bits())
    );

    // A track that was already there slides to its new setting instead.
    let long = sound(vec![1.0; 100_000]);
    let mut sequencer = Sequencer::new(48_000, Tempo::new(120)?);
    let _ = sequencer.set_arrangement(constant_arrangement(&long)?);
    sequencer.play();
    render(&mut sequencer, 10);
    let strip = StripSettings::new(0.5, EqSettings::FLAT);
    let again = constant_arrangement(&long)?.with_strips(vec![strip]);
    let _ = sequencer.set_arrangement(again);
    let sliding = render(&mut sequencer, 400);
    assert!(sliding.first().is_some_and(|sample| *sample > 0.9));
    assert!(
        sliding
            .last()
            .is_some_and(|sample| sample.to_bits() == 0.5_f32.to_bits())
    );
    Ok(())
}

#[test]
fn stealing_voices_never_panics() -> TestResult {
    let mut sequencer = Sequencer::new(48_000, Tempo::new(400)?);
    // 20 tracks (four more than MAX_TRACKS) of very fast strokes.
    let fast = StepDuration::new(1, 64)?;
    let mut tracks = Vec::new();
    for _ in 0..20 {
        tracks.push(track("X", fast)?);
    }
    let long_sound = vec![0.01; 100_000];
    let _ = sequencer.set_arrangement(arrangement_of(pattern(tracks), &long_sound)?);
    sequencer.play();
    for _ in 0..10 {
        let out = render(&mut sequencer, 2_000);
        assert!(out.iter().all(|sample| (-1.0..=1.0).contains(sample)));
    }
    Ok(())
}

/// A one-track arrangement whose single stroke sounds at frame 0 and then only rests.
fn ringing(sound: &Sound, notation: &str) -> Result<Arrangement, TestCaseError> {
    let pattern = pattern(vec![track(notation, StepDuration::QUARTER)?]);
    Ok(Arrangement::new(pattern, vec![Arc::clone(sound)])?)
}

#[test]
fn the_same_sound_keeps_ringing_after_a_swap() -> TestResult {
    let long = sound(vec![1.0, 0.5, 0.25, 0.125]);
    let mut sequencer = Sequencer::new(48_000, Tempo::new(120)?);
    let _ = sequencer.set_arrangement(ringing(&long, "X.")?);
    sequencer.play();
    let _ = render(&mut sequencer, 2);
    // A new pattern, but the track still plays the same buffer.
    let _ = sequencer.set_arrangement(ringing(&long, ".")?);
    assert_eq!(render(&mut sequencer, 4), [0.25, 0.125, 0.0, 0.0]);
    Ok(())
}

#[test]
fn a_different_sound_fades_the_ringing_voice_out() -> TestResult {
    let long = sound(vec![1.0, 0.5, 0.25, 0.125]);
    let mut sequencer = Sequencer::new(48_000, Tempo::new(120)?);
    let _ = sequencer.set_arrangement(ringing(&long, "X.")?);
    sequencer.play();
    let _ = render(&mut sequencer, 2);
    // Equal samples in a different buffer: the old voice must still go.
    let other = sound(vec![1.0, 0.5, 0.25, 0.125]);
    let _ = sequencer.set_arrangement(ringing(&other, ".")?);
    let next = 0.125 * (143.0 / 144.0);
    assert_eq!(render(&mut sequencer, 4), [0.25, next, 0.0, 0.0]);
    assert!(sequencer.voices.iter().all(|voice| !voice.active));
    Ok(())
}

#[test]
fn only_a_voice_whose_own_sound_changed_fades_at_a_swap() -> TestResult {
    let [ghost, stroke, accent] = [(); 3].map(|()| sound(vec![1.0; 4]));
    let before = SoundSet::new(ghost, stroke.clone(), accent.clone());
    // Only the ghost stroke has another buffer.
    let after = SoundSet::new(sound(vec![1.0; 4]), stroke, accent);
    let (accent, ghost) = (gain(Step::Accent), gain(Step::Ghost));
    let fading = [ghost, ghost * (143.0 / 144.0)];
    for (notation, rest) in [("X.", [accent; 2]), ("g.", fading)] {
        let mut sequencer = playing(before.clone(), notation)?;
        let _ = render(&mut sequencer, 2);
        let silent = pattern(vec![track(".", StepDuration::QUARTER)?]);
        let _ = sequencer.set_arrangement(Arrangement::new(silent, vec![after.clone()])?);
        assert_eq!(render(&mut sequencer, 2), rest, "{notation}");
    }
    Ok(())
}

#[test]
fn removing_a_track_fades_its_voice_out() -> TestResult {
    let long = sound(vec![1.0, 0.5, 0.25, 0.125]);
    let mut sequencer = Sequencer::new(48_000, Tempo::new(120)?);
    let _ = sequencer.set_arrangement(ringing(&long, "X.")?);
    sequencer.play();
    let _ = render(&mut sequencer, 2);
    let _ = sequencer.set_arrangement(Arrangement::default());
    let next = 0.125 * (143.0 / 144.0);
    assert_eq!(render(&mut sequencer, 4), [0.25, next, 0.0, 0.0]);
    Ok(())
}

#[test]
fn a_fading_sound_falls_in_a_straight_line_and_then_ends() {
    let mut voice = Voice {
        active: true,
        gain: 1.0,
        fade_left: 4,
        ..Voice::IDLE
    };
    let mut out = [0.0; 6];
    add_fading_voice(&mut voice, &[1.0; 10], &mut out, 4);
    assert_eq!(out, [1.0, 0.75, 0.5, 0.25, 0.0, 0.0]);
    assert!(!voice.active);
}

/// Every sound a stolen voice leaves behind fades out over the next few
/// milliseconds, and nothing else changes: with the fade switched off (the
/// old way, which cut the sound off) the output is the same bit for bit
/// everywhere but in the first frames after each steal.
#[test]
fn stealing_a_voice_changes_nothing_but_the_fade() -> TestResult {
    let long: Vec<f32> = (0..20_000_u16)
        .map(|index| f32::from(index % 97) / 97.0 * 0.01)
        .collect();
    let tracks = vec![track("X", StepDuration::new(1, 64)?)?];
    let render_with = |fade: Option<u16>| -> Result<(Vec<f32>, Vec<u64>, u16), TestCaseError> {
        let mut sequencer = Sequencer::new(48_000, Tempo::new(400)?);
        if let Some(frames) = fade {
            sequencer.fade_frames = frames;
        }
        let _ = sequencer.set_arrangement(arrangement_of(pattern(tracks.clone()), &long)?);
        sequencer.play();
        let out = render(&mut sequencer, 12_000);
        Ok((out, sequencer.steals.clone(), sequencer.fade_frames))
    };
    let (faded, steals, fade) = render_with(None)?;
    let (cut, old_steals, _) = render_with(Some(0))?;
    assert_eq!(fade, 144, "3 ms at 48 kHz");
    assert_ne!(steals, Vec::<u64>::new());
    assert_eq!(steals, old_steals);
    let in_a_window = |frame: usize| {
        steals.iter().any(|&steal| {
            u64::try_from(frame)
                .is_ok_and(|frame| (steal..steal + u64::from(fade)).contains(&frame))
        })
    };
    let mut differing = 0;
    for (frame, (a, b)) in faded.iter().zip(&cut).enumerate() {
        if a.to_bits() != b.to_bits() {
            differing += 1;
            prop_assert!(in_a_window(frame), "frame {frame} differs outside a fade");
        }
    }
    assert!(differing > 0);
    Ok(())
}

/// Three tracks that strike a long sound at different, short distances,
/// so that the voices run out and strokes take voices at many places in
/// a block, some of them in the same frame.
fn crowd(strips: Vec<StripSettings>) -> Result<Sequencer, TestCaseError> {
    let long: Vec<f32> = (0..20_000_u16)
        .map(|index| f32::from(index % 97) / 97.0 * 0.01)
        .collect();
    let mut tracks = Vec::new();
    for parts in [64, 48, 40] {
        let step = StepDuration::new(1, parts)?;
        tracks.push((track("Xxg", step)?, sound(long.clone())));
    }
    busy_sequencer(Arrangement::from_tracks(tracks)?.with_strips(strips))
}

#[test]
fn the_size_of_the_buffers_does_not_matter_when_voices_run_out() -> TestResult {
    let through_a_strip = StripSettings::new(0.8, EqSettings::new(6.0, -4.0, 3.0));
    for strips in [Vec::new(), vec![through_a_strip; 3]] {
        let mut whole = crowd(strips.clone())?;
        let expected = render(&mut whole, 12_000);
        assert!(whole.steals.len() > 20, "{} steals", whole.steals.len());
        // A stroke that takes a voice somewhere inside a block of the sequencer.
        assert!(whole.steals.iter().any(|frame| frame % 128 != 0));
        for buffer in [1, 64, 96, 97, 128, 192, 256, 512, 7_199] {
            let mut split = crowd(strips.clone())?;
            let actual = render_in_buffers(&mut split, 12_000, buffer);
            let differs = actual
                .iter()
                .zip(&expected)
                .position(|(a, b)| a.to_bits() != b.to_bits());
            assert_eq!(differs, None, "buffers of {buffer} frames");
            assert_eq!(split.steals, whole.steals, "buffers of {buffer} frames");
        }
    }
    Ok(())
}

/// `tracks` tracks that strike the same long, level sound every `1/parts`
/// of a beat, at 48 kHz and 400 beats a minute.
fn level_crowd(tracks: usize, parts: u64) -> Result<Sequencer, TestCaseError> {
    let step = StepDuration::new(1, parts)?;
    let level = sound(vec![0.01; 20_000]);
    let mut crowd = Vec::new();
    for _ in 0..tracks {
        crowd.push((track("X", step)?, Arc::clone(&level)));
    }
    busy_sequencer(Arrangement::from_tracks(crowd)?)
}

/// The frame, 32 frames into a block, of the first stroke that finds
/// every voice taken in [`level_crowd`] when 64 strokes went before it.
const FULL_AT: usize = 7_200;

/// That nothing is heard of a stroke before its frame: the 64 sounds
/// that are ringing ring on level up to it.
fn assert_level_until_full(out: &[f32]) {
    let before = sample_at(out, FULL_AT - 1);
    assert!(before > 0.0);
    for frame in FULL_AT - 100..FULL_AT {
        assert_eq!(
            sample_at(out, frame).to_bits(),
            before.to_bits(),
            "frame {frame}"
        );
    }
}

#[test]
fn a_sound_that_makes_room_rings_up_to_the_stroke_that_takes_its_voice() -> TestResult {
    // One stroke every 112.5 frames: the 65th falls on frame 7200.
    let mut sequencer = level_crowd(1, 64)?;
    let out = render(&mut sequencer, FULL_AT + 100);
    assert_eq!(sequencer.steals, vec![7_200]);
    assert_level_until_full(&out);
    // From the stroke on, the new sound is there and the old one fades:
    // 65 for a moment where there were 64.
    let one = sample_at(&out, FULL_AT - 1) / 64.0;
    assert!((sample_at(&out, FULL_AT) - 65.0 * one).abs() < one / 100.0);
    assert!(sample_at(&out, FULL_AT + 99) < sample_at(&out, FULL_AT));
    Ok(())
}

#[test]
fn more_sounds_than_can_fade_are_cut_at_the_stroke_and_not_before() -> TestResult {
    // Sixteen tracks strike together every 1800 frames: four times fill
    // the voices, and the fifth time sixteen sounds make room at once.
    let mut sequencer = level_crowd(16, 4)?;
    let out = render(&mut sequencer, FULL_AT + 1);
    assert_eq!(sequencer.steals, vec![7_200; 16]);
    assert_level_until_full(&out);
    // Eight of them fade, and eight had to be cut off.
    let fading = sequencer.fading.iter().filter(|voice| voice.active);
    assert_eq!(fading.count(), MAX_FADING);
    let one = sample_at(&out, FULL_AT - 1) / 64.0;
    assert!((sample_at(&out, FULL_AT) - 72.0 * one).abs() < one / 100.0);
    // When the fade is over, 64 sounds ring again.
    let later = render(&mut sequencer, 200);
    assert!((sample_at(&later, 199) - 64.0 * one).abs() < one / 100.0);
    Ok(())
}

/// A busy track: a stroke every 1/64 beat of a short, quiet sound.
fn busy_track() -> Result<(Track, Sound), TestCaseError> {
    Ok((
        track("x", StepDuration::new(1, 64)?)?,
        sound(vec![0.001; 20_000]),
    ))
}

/// One long, loud sound struck once on beat 0, then `busy` busy tracks, with
/// the strips given for every track.
fn ride_and_busy_tracks(
    busy: usize,
    busy_strip: StripSettings,
) -> Result<Arrangement, TestCaseError> {
    // One stroke, then silence for 64 beats (the cell loops, so the ride never sounds again soon).
    let ride = (
        track(&format!("X{}", ".".repeat(63)), StepDuration::QUARTER)?,
        sound(vec![1.0; 30_000]),
    );
    let mut tracks = vec![ride];
    for _ in 0..busy {
        tracks.push(busy_track()?);
    }
    let mut strips = vec![StripSettings::NEUTRAL];
    strips.extend(std::iter::repeat_n(busy_strip, busy));
    Ok(Arrangement::from_tracks(tracks)?.with_strips(strips))
}

fn busy_sequencer(arrangement: Arrangement) -> Result<Sequencer, TestCaseError> {
    let mut sequencer = Sequencer::new(48_000, Tempo::new(400)?);
    let _ = sequencer.set_arrangement(arrangement);
    sequencer.play();
    Ok(sequencer)
}

#[test]
fn a_long_sound_survives_a_crowd_of_busy_tracks() -> TestResult {
    let mut sequencer = busy_sequencer(ride_and_busy_tracks(8, StripSettings::NEUTRAL)?)?;
    let out = render(&mut sequencer, 29_000);
    // The ride is still at full height near the end of its 30 000 frames
    // (the busy tracks add well under 0.2 all together), though the pool
    // was full of busy strokes for almost all that time.
    assert_ne!(sequencer.steals, Vec::<u64>::new(), "the pool never filled");
    assert!(sample_at(&out, 28_900) > 0.9, "{}", sample_at(&out, 28_900));
    Ok(())
}

#[test]
fn a_silenced_track_takes_no_voices() -> TestResult {
    let muted = StripSettings::new(0.0, EqSettings::FLAT);
    let mut sequencer = busy_sequencer(ride_and_busy_tracks(12, muted)?)?;
    let out = render(&mut sequencer, 29_000);
    assert_eq!(sequencer.steals, Vec::<u64>::new());
    // Only the ride has a voice, and it is heard to the end.
    let active: Vec<usize> = sequencer
        .voices
        .iter()
        .filter(|voice| voice.active)
        .map(|voice| voice.track)
        .collect();
    assert_eq!(active, [0]);
    assert!(sample_at(&out, 28_900) > 0.9);
    Ok(())
}

#[test]
fn a_track_that_is_unmuted_starts_sounding_again() -> TestResult {
    let muted = StripSettings::new(0.0, EqSettings::FLAT);
    let mut sequencer = busy_sequencer(ride_and_busy_tracks(1, muted)?)?;
    let _ = render(&mut sequencer, 5_000);
    assert_eq!(sequencer.voices.iter().filter(|v| v.active).count(), 1);
    sequencer.set_track_strip(1, StripSettings::NEUTRAL);
    let _ = render(&mut sequencer, 5_000);
    assert!(sequencer.voices.iter().filter(|v| v.active).count() > 10);
    Ok(())
}

fn voice(track: usize, position: usize) -> Voice {
    Voice {
        active: true,
        track,
        position,
        ..Voice::IDLE
    }
}

#[test]
fn a_full_pool_takes_the_oldest_voice_of_the_track_with_most_voices() {
    // Track 1 has one old voice (the longest ringing of all); track 0 has three.
    let mut voices = [
        voice(1, 900),
        voice(0, 500),
        voice(0, 300),
        voice(0, 100),
        voice(2, 700),
    ];
    let stolen = start_voice(&mut voices, 2, Step::Accent, None, None);
    // The oldest voice of track 0 goes, not the oldest of all.
    assert_eq!(stolen.map(|v| (v.track, v.position)), Some((0, 500)));
    assert_eq!(voices.map(|v| v.track), [1, 2, 0, 0, 2]);
    assert_eq!(voices.map(|v| v.position), [900, 0, 300, 100, 700]);
    // ... and the new voice is the fresh one, of the track that asked.
    let fresh = voices.get(1).copied().unwrap_or(Voice::IDLE);
    assert!(fresh.active);
    assert_eq!(fresh.gain.to_bits(), 1.0_f32.to_bits());
}

#[test]
fn a_tie_goes_to_the_oldest_voice_among_the_tied_tracks() {
    let mut voices = [
        voice(0, 500),
        voice(0, 300),
        voice(1, 800),
        voice(1, 100),
        voice(2, 999),
    ];
    // Tracks 0 and 1 hold two each, track 2 one.
    let stolen = start_voice(&mut voices, 3, Step::Accent, None, None);
    assert_eq!(stolen.map(|v| (v.track, v.position)), Some((1, 800)));
}

#[test]
fn a_free_voice_is_used_before_any_is_taken() {
    let mut voices = [voice(0, 500), Voice::IDLE, voice(0, 300)];
    assert!(start_voice(&mut voices, 1, Step::Accent, None, None).is_none());
    assert_eq!(voices.map(|v| v.active), [true; 3]);
    assert_eq!(voices.map(|v| v.position), [500, 0, 300]);
}

#[test]
fn a_preview_cannot_borrow_the_last_slot_from_a_stroke_due_now() {
    let mut voices = [Voice {
        scheduled: Some(Contact::Second),
        step: Step::Accent,
        ..voice(0, 0)
    }];
    assert!(start_voice(&mut voices, 1, Step::Ghost, None, None).is_none());
    let [still_due] = voices;
    assert_eq!(still_due.track, 0);
    assert_eq!(still_due.step, Step::Accent);
    assert_eq!(still_due.scheduled, Some(Contact::Second));
}

#[test]
fn a_voice_without_its_track_retires_without_touching_the_mix() -> TestResult {
    let mix = constant_arrangement(&Arc::from([1.0; 8]))?;
    for fade in [0, 4] {
        let mut missing = Voice {
            step: Step::Accent,
            gain: 1.0,
            fade_left: fade,
            ..voice(1, 1)
        };
        let mut out = [0.25; 4];
        mix_voice(&mut missing, &mix, &mut out, fade);
        assert!(!missing.active);
        assert_eq!(out.map(f32::to_bits), [0.25_f32.to_bits(); 4]);
    }
    Ok(())
}

#[test]
fn a_voice_that_has_not_sounded_yet_has_nothing_to_fade() {
    let mut voices = [voice(0, 0)];
    assert!(start_voice(&mut voices, 1, Step::Stroke, None, None).is_none());
}

#[test]
fn a_fading_voice_ends_with_its_sound() {
    let mut fading = Voice {
        fade_left: 8,
        ..voice(0, 1)
    };
    let mut out = [0.0; 16];
    add_fading_voice(&mut fading, &[1.0; 4], &mut out, 8);
    assert!(!fading.active);
}

/// A stopped sequencer with one track per notation, each of which plays `samples`.
fn loaded(notations: &[&str], samples: &[f32]) -> Result<Sequencer, TestCaseError> {
    let tracks = notations
        .iter()
        .map(|notation| track(notation, StepDuration::QUARTER))
        .collect::<Result<Vec<_>, _>>()?;
    let mut sequencer = Sequencer::new(48_000, Tempo::new(120)?);
    let _ = sequencer.set_arrangement(arrangement_of(pattern(tracks), samples)?);
    Ok(sequencer)
}

#[test]
fn a_struck_track_is_heard_once_while_stopped() -> TestResult {
    let mut sequencer = loaded(&["X"], &[1.0])?;
    sequencer.strike(0, Step::Accent);
    let out = render(&mut sequencer, 30_000);
    assert_eq!(out.first().copied(), Some(gain(Step::Accent)));
    assert!(out.iter().skip(1).all(|sample| sample.abs() <= 0.0));
    assert_eq!(sequencer.transport(), Transport::Stopped);
    assert_eq!(sequencer.position_beats_f64().to_bits(), 0.0_f64.to_bits());
    Ok(())
}

#[test]
fn a_stroke_by_hand_leaves_the_playing_music_as_it_was() -> TestResult {
    let beat = 24_000;
    let mut plain = loaded(&["X", "."], &[1.0])?;
    let mut struck = loaded(&["X", "."], &[1.0])?;
    plain.play();
    struck.play();
    render(&mut plain, 100);
    render(&mut struck, 100);
    struck.strike(1, Step::Stroke);
    let expected = render(&mut plain, beat);
    let heard = render(&mut struck, beat);
    assert_eq!(heard.first().copied(), Some(gain(Step::Stroke)));
    assert_eq!(heard.get(1..), expected.get(1..));
    assert_eq!(struck.position(), plain.position());
    Ok(())
}

#[test]
fn nothing_is_heard_of_a_rest_a_silenced_track_or_one_that_is_not_there() -> TestResult {
    let mut sequencer = loaded(&["X", "X"], &[1.0])?;
    sequencer.set_track_strip(1, StripSettings::new(0.0, EqSettings::FLAT));
    sequencer.strike(0, Step::Rest);
    sequencer.strike(1, Step::Accent);
    sequencer.strike(2, Step::Accent);
    sequencer.strike(MAX_TRACKS, Step::Accent);
    let out = render(&mut sequencer, 100);
    assert!(out.iter().all(|sample| sample.abs() <= 0.0));
    Ok(())
}

#[test]
fn a_stroke_by_hand_takes_a_voice_as_any_other_does() -> TestResult {
    let long = vec![0.001; 10_000];
    let mut sequencer = loaded(&["X"], &long)?;
    for _ in 0..MAX_VOICES {
        sequencer.strike(0, Step::Accent);
    }
    render(&mut sequencer, 10);
    let fading = |sequencer: &Sequencer| {
        let voices = sequencer.fading.iter();
        voices.filter(|voice| voice.active).count()
    };
    // A track that is not there takes none.
    sequencer.strike(1, Step::Accent);
    render(&mut sequencer, 1);
    assert_eq!(fading(&sequencer), 0);
    sequencer.strike(0, Step::Accent);
    render(&mut sequencer, 1);
    assert_eq!(fading(&sequencer), 1);
    Ok(())
}

#[test]
fn the_same_slot_keeps_ringing_when_an_explicit_id_matches_a_default_one() -> TestResult {
    let tracks = pattern(vec![
        track(".", StepDuration::QUARTER)?,
        track("X", StepDuration::QUARTER)?,
    ]);
    let sounds = vec![sound(vec![0.0]), sound(vec![1.0; 320])];
    let arrangement = Arrangement::new(tracks, sounds)?.with_track_ids(vec![crate::TrackId(1)]);
    let mut player = Sequencer::new(48_000, Tempo::new(120)?);
    let _ = player.set_arrangement(arrangement.clone());
    player.play();
    assert_eq!(render(&mut player, 1), [1.0]);
    let _ = player.set_arrangement(arrangement);
    // A discarded voice would have faded to silence in three milliseconds.
    let tail = render(&mut player, 240);
    assert_eq!(tail.last(), Some(&1.0));
    Ok(())
}
