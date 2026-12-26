//! Helpers that several of the tests use.

use proptest::prelude::*;
use std::sync::Arc;

use syzygy_engine::{Cell, Instrument, Pattern, Step, StepDuration, Tempo, Track};

use super::Sequencer;
use crate::arrangement::Arrangement;
use crate::sound::{Sound, SoundSet};

pub(super) type TestResult = Result<(), TestCaseError>;

pub(super) fn sound(samples: Vec<f32>) -> Sound {
    Arc::from(samples)
}

/// Every track plays one sample of height 1.0, so a stroke is an impulse of height = gain.
pub(super) fn impulse_arrangement(pattern: Pattern) -> Result<Arrangement, TestCaseError> {
    let sounds = pattern.tracks.iter().map(|_| sound(vec![1.0])).collect();
    Ok(Arrangement::new(pattern, sounds)?)
}

/// Every track plays the same `samples`.
pub(super) fn arrangement_of(
    pattern: Pattern,
    samples: &[f32],
) -> Result<Arrangement, TestCaseError> {
    let sounds = pattern
        .tracks
        .iter()
        .map(|_| sound(samples.to_vec()))
        .collect();
    Ok(Arrangement::new(pattern, sounds)?)
}

pub(super) fn track(text: &str, step: StepDuration) -> Result<Track, TestCaseError> {
    Ok(Track {
        part: Instrument::Kick.into(),
        cell: text.parse::<Cell>()?,
        step,
    })
}

pub(super) fn pattern(tracks: Vec<Track>) -> Pattern {
    Pattern { tracks }
}

pub(super) fn sequencer(rate: u32, bpm: u16, pattern: Pattern) -> Result<Sequencer, TestCaseError> {
    let mut sequencer = Sequencer::new(rate, Tempo::new(bpm)?);
    let _ = sequencer.set_arrangement(impulse_arrangement(pattern)?);
    Ok(sequencer)
}

pub(super) fn render(sequencer: &mut Sequencer, frames: usize) -> Vec<f32> {
    let mut out = vec![0.0; frames];
    sequencer.render(&mut out);
    out
}

/// Renders `frames` frames in buffers of `buffer` frames, as an audio device asks for them.
pub(super) fn render_in_buffers(
    sequencer: &mut Sequencer,
    frames: usize,
    buffer: usize,
) -> Vec<f32> {
    let mut out = vec![0.0; frames];
    for part in out.chunks_mut(buffer) {
        sequencer.render(part);
    }
    out
}

/// The (frame, height) of every non-zero sample.
pub(super) fn impulses(samples: &[f32]) -> Vec<(usize, f32)> {
    samples
        .iter()
        .enumerate()
        .filter(|(_, sample)| sample.abs() > 0.0)
        .map(|(frame, &sample)| (frame, sample))
        .collect()
}

pub(super) fn frames_of(samples: &[f32]) -> Vec<usize> {
    impulses(samples)
        .into_iter()
        .map(|(frame, _)| frame)
        .collect()
}

/// One sample, or NaN (which no assertion accepts) past the end.
pub(super) fn sample_at(samples: &[f32], frame: usize) -> f32 {
    samples.get(frame).copied().unwrap_or(f32::NAN)
}

/// Renders `frames` frames of `arrangement` from a fresh sequencer.
pub(super) fn render_fresh(
    arrangement: Arrangement,
    frames: usize,
) -> Result<Vec<f32>, TestCaseError> {
    let mut sequencer = Sequencer::new(48_000, Tempo::new(120)?);
    let _ = sequencer.set_arrangement(arrangement);
    sequencer.play();
    Ok(render(&mut sequencer, frames))
}

pub(super) fn assert_all_close(actual: &[f32], expected: &[f32], tolerance: f32) {
    assert_eq!(actual.len(), expected.len());
    for (index, (a, e)) in actual.iter().zip(expected).enumerate() {
        assert!((a - e).abs() <= tolerance, "sample {index}: {a} vs {e}");
    }
}

/// One long constant sound on one track: every sample of the output is the track's gain.
pub(super) fn constant_arrangement(long: &Sound) -> Result<Arrangement, TestCaseError> {
    let tracks = [(track("X", StepDuration::QUARTER)?, Arc::clone(long))];
    Ok(Arrangement::from_tracks(tracks)?)
}

/// One quarter-note track that plays `sounds`.
pub(super) fn playing(sounds: SoundSet, notation: &str) -> Result<Sequencer, TestCaseError> {
    let pattern = pattern(vec![track(notation, StepDuration::QUARTER)?]);
    let mut sequencer = Sequencer::new(48_000, Tempo::new(120)?);
    let _ = sequencer.set_arrangement(Arrangement::new(pattern, vec![sounds])?);
    sequencer.play();
    Ok(sequencer)
}

pub(super) fn notation(max_steps: usize) -> impl Strategy<Value = String> {
    let symbol = prop::sample::select(&Step::ALL).prop_map(Step::symbol);
    prop::collection::vec(symbol, 1..=max_steps).prop_map(String::from_iter)
}

pub(super) fn specs() -> impl Strategy<Value = Vec<(String, usize)>> {
    prop::collection::vec((notation(8), 0..6_usize), 1..=4)
}

pub(super) fn rate() -> impl Strategy<Value = u32> {
    prop_oneof![Just(44_100), Just(48_000)]
}

/// Fixed low drum for timing and discontinuity tests.
pub(super) const DRUM: crate::Drum = crate::Drum {
    pitch_hz: 50.0,
    seconds: 0.6,
    drop: 0.45,
    overtones: 0.5,
    click: 0.3,
    wires: 0.0,
    brightness: 0.25,
    punch: 0.5,
    body: 0.0,
    level: 1.0,
};
