use std::mem;
use std::sync::Arc;

use drumapp_engine::{Beats, Tempo, Track, frame_at};
use num_traits::{CheckedAdd, CheckedSub, ToPrimitive};

use crate::arrangement::Arrangement;
use crate::synth::gain;

/// How many tracks play at once; further tracks are ignored.
pub const MAX_TRACKS: usize = 16;

/// How many sounds can ring at once before the oldest is cut off.
const MAX_VOICES: usize = 32;

/// Frames handled per internal step of [`Sequencer::render`].
const RENDER_CHUNK: usize = 128;

// Real-time rules for everything in this file: no allocation, no locking, no
// I/O and no panics. That is why the pools below are fixed-size arrays, why
// arithmetic is checked with a quiet fallback, and why nothing is ever dropped
// here (a replaced `Arrangement` is handed back to the caller instead).

/// Maps musical time to frames since the last anchor.
#[derive(Debug, Clone, Copy)]
struct Clock {
    /// The musical position that frame 0 of the current stretch stands for.
    anchor: Beats,
    tempo: Tempo,
    sample_rate: u32,
}

impl Clock {
    /// The frame, counted from the anchor, at which `time` falls.
    ///
    /// Every time is rounded on its own from an exact value, so nothing
    /// accumulates. A time before the anchor falls on frame 0.
    fn frame_of(self, time: Beats) -> Option<u64> {
        let relative = if time > self.anchor {
            time.checked_sub(&self.anchor)?
        } else {
            Beats::from_integer(0)
        };
        frame_at(relative, self.tempo, self.sample_rate)
    }

    /// The exact musical position `frames` after the anchor.
    ///
    /// The denominator is at most `60 * sample_rate`, so the fractions stay small.
    fn position_after(self, frames: u64) -> Option<Beats> {
        let numerator = frames.checked_mul(u64::from(self.tempo.bpm()))?;
        let denominator = 60_u64.checked_mul(u64::from(self.sample_rate))?;
        self.anchor.checked_add(&Beats::new(numerator, denominator))
    }
}

/// Where one track is: the next step to play and the frame it falls on.
#[derive(Debug, Clone, Copy, Default)]
struct Cursor {
    next_index: u64,
    /// `None` once the track has nothing left to schedule (or its timing overflowed).
    next_frame: Option<u64>,
}

impl Cursor {
    /// A cursor pointing at step `index` of `track`.
    fn at(track: &Track, clock: Clock, index: Option<u64>) -> Self {
        Self {
            next_index: index.unwrap_or(0),
            next_frame: index
                .and_then(|i| track.step_time(i))
                .and_then(|time| clock.frame_of(time)),
        }
    }
}

/// One sound currently playing.
#[derive(Debug, Clone, Copy)]
struct Voice {
    active: bool,
    /// The track whose sound this is. A track number, not the sound itself,
    /// so a voice owns nothing that would have to be freed.
    track: usize,
    /// How many samples of the sound have been played; also its age.
    position: usize,
    gain: f32,
    /// Where in the current block the sound begins.
    start: usize,
}

impl Voice {
    const IDLE: Self = Self {
        active: false,
        track: 0,
        position: 0,
        gain: 0.0,
        start: 0,
    };
}

/// Turns an [`Arrangement`] into audio, one block at a time.
///
/// This type knows nothing about audio devices, so it can be tested offline.
/// Everything it does in [`render`](Self::render) is real-time safe.
#[derive(Debug)]
pub struct Sequencer {
    arrangement: Arrangement,
    clock: Clock,
    playing: bool,
    /// Frames rendered since the anchor.
    frames: u64,
    cursors: [Cursor; MAX_TRACKS],
    voices: [Voice; MAX_VOICES],
}

impl Sequencer {
    /// Creates a stopped sequencer with an empty arrangement.
    #[must_use]
    pub fn new(sample_rate: u32, tempo: Tempo) -> Self {
        Self {
            arrangement: Arrangement::default(),
            clock: Clock {
                anchor: Beats::from_integer(0),
                tempo,
                // Never zero, so the time maths cannot divide by zero.
                sample_rate: sample_rate.max(1),
            },
            playing: false,
            frames: 0,
            cursors: [Cursor::default(); MAX_TRACKS],
            voices: [Voice::IDLE; MAX_VOICES],
        }
    }

    /// Starts playing from beat 0.
    pub fn play(&mut self) {
        self.clock.anchor = Beats::from_integer(0);
        self.frames = 0;
        self.playing = true;
        self.reset_cursors();
    }

    /// Stops scheduling new strokes. Sounds already playing ring out.
    pub fn stop(&mut self) {
        self.playing = false;
    }

    /// Changes the tempo, keeping the current musical position.
    pub fn set_tempo(&mut self, tempo: Tempo) {
        self.rebase();
        self.clock.tempo = tempo;
        self.reset_cursors();
    }

    /// Swaps in a new arrangement, keeping the current musical position.
    ///
    /// A sound that is already ringing keeps ringing if its track still plays
    /// the very same sound buffer (the same `Arc`), so editing the pattern
    /// does not cut off the tails. A sound whose track now has a different
    /// buffer is stopped: the old buffer is about to leave the audio thread
    /// and must not be read from again.
    ///
    /// Returns the old arrangement instead of dropping it, because freeing
    /// memory is not allowed on the audio thread. The caller should drop it elsewhere.
    #[must_use = "drop the old arrangement off the audio thread"]
    pub fn set_arrangement(&mut self, arrangement: Arrangement) -> Arrangement {
        self.rebase();
        let old = mem::replace(&mut self.arrangement, arrangement);
        for voice in self.voices.iter_mut().filter(|voice| voice.active) {
            let unchanged = match (old.sound(voice.track), self.arrangement.sound(voice.track)) {
                (Some(before), Some(after)) => Arc::ptr_eq(before, after),
                _ => false,
            };
            voice.active = unchanged;
        }
        self.reset_cursors();
        old
    }

    /// The exact musical position, in beats from the start.
    #[must_use]
    pub fn position(&self) -> Beats {
        self.clock
            .position_after(self.frames)
            .unwrap_or(self.clock.anchor)
    }

    /// The position in beats as a float.
    ///
    /// For display only. Floats are never used for scheduling, because their
    /// rounding errors would pile up; see [`position`](Self::position).
    #[must_use]
    pub fn position_beats_f64(&self) -> f64 {
        self.position().to_f64().unwrap_or(0.0)
    }

    /// Whether strokes are currently being scheduled.
    #[must_use]
    pub const fn is_playing(&self) -> bool {
        self.playing
    }

    /// Fills `out` with mono audio, replacing what was in it, and advances time by its length.
    pub fn render(&mut self, out: &mut [f32]) {
        // Small chunks keep the voice pool from filling up with strokes that
        // started in the same big block but have long since finished.
        for chunk in out.chunks_mut(RENDER_CHUNK) {
            self.render_chunk(chunk);
        }
    }

    fn render_chunk(&mut self, out: &mut [f32]) {
        out.fill(0.0);
        if self.playing {
            let block_start = self.frames;
            let length = u64::try_from(out.len()).unwrap_or(u64::MAX);
            match block_start.checked_add(length) {
                Some(block_end) => {
                    self.schedule(block_start, block_end);
                    self.frames = block_end;
                }
                None => self.playing = false,
            }
        }
        self.mix(out);
        for sample in out.iter_mut() {
            *sample = sample.clamp(-1.0, 1.0);
        }
    }

    /// Makes the current position the new anchor, so the tempo or pattern can change.
    ///
    /// If the position cannot be worked out exactly, playback stops rather than guessing.
    fn rebase(&mut self) {
        if let Some(position) = self.clock.position_after(self.frames) {
            self.clock.anchor = position;
            self.frames = 0;
        } else {
            self.playing = false;
        }
    }

    /// Points every cursor at the first step at or after the anchor.
    ///
    /// A stroke exactly on the anchor has not sounded yet: it would have
    /// fallen on the first frame of the next block. So starting at the first
    /// step at or after the anchor never repeats a stroke. The only price is
    /// that a stroke less than half a frame before the anchor, which rounding
    /// would have placed on the anchor, is dropped.
    fn reset_cursors(&mut self) {
        self.cursors = [Cursor::default(); MAX_TRACKS];
        if !self.playing {
            return;
        }
        let clock = self.clock;
        let tracks = self.arrangement.pattern().tracks.iter();
        for (track, cursor) in tracks.zip(&mut self.cursors) {
            *cursor = Cursor::at(track, clock, track.first_step_at_or_after(clock.anchor));
        }
    }

    /// Starts a voice for every stroke that falls in frames `[start, end)`.
    fn schedule(&mut self, start: u64, end: u64) {
        let clock = self.clock;
        let tracks = self.arrangement.pattern().tracks.iter();
        for (index, (track, cursor)) in tracks.zip(&mut self.cursors).enumerate() {
            while let Some(frame) = cursor.next_frame.filter(|&frame| frame < end) {
                let step = track.cell.step_at(cursor.next_index);
                if step.is_sounding() {
                    let offset = usize::try_from(frame.saturating_sub(start)).unwrap_or(0);
                    start_voice(&mut self.voices, index, gain(step), offset);
                }
                *cursor = Cursor::at(track, clock, cursor.next_index.checked_add(1));
            }
        }
    }

    /// Adds every active voice to `out`.
    fn mix(&mut self, out: &mut [f32]) {
        for voice in self.voices.iter_mut().filter(|voice| voice.active) {
            let sound: &[f32] = self
                .arrangement
                .sound(voice.track)
                .map_or(&[][..], AsRef::as_ref);
            let heard = sound.get(voice.position..).unwrap_or_default();
            let audible = out.get_mut(voice.start..).unwrap_or_default();
            // Count first, add second: a loop whose body only touches the two
            // slices (no counter to bump) is one the compiler turns into SIMD
            // code, whatever the build profile inlines around it.
            let played = audible.len().min(heard.len());
            let gain = voice.gain;
            for (slot, sample) in audible.iter_mut().zip(heard) {
                *slot += sample * gain;
            }
            voice.position += played;
            voice.start = 0;
            voice.active = voice.position < sound.len();
        }
    }
}

/// Starts a sound in a free voice, or cuts off the one that has played longest.
///
/// Stealing happens before the block is mixed, so a voice stolen within its
/// own block loses that block's part of its tail. That is inaudible next to
/// 32 sounds ringing at once.
fn start_voice(voices: &mut [Voice; MAX_VOICES], track: usize, gain: f32, start: usize) {
    let free = voices.iter().position(|voice| !voice.active);
    let oldest = || {
        voices
            .iter()
            .enumerate()
            .max_by_key(|(_, voice)| voice.position)
            .map(|(index, _)| index)
    };
    let slot = free.or_else(oldest).and_then(|index| voices.get_mut(index));
    if let Some(voice) = slot {
        *voice = Voice {
            active: true,
            track,
            position: 0,
            gain,
            start,
        };
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::error::Error;

    use drumapp_engine::{Cell, Instrument, Pattern, StepDuration};
    use proptest::prelude::*;

    use super::*;
    use crate::arrangement::Sound;

    type TestResult = Result<(), Box<dyn Error>>;

    fn sound(samples: Vec<f32>) -> Sound {
        Arc::from(samples)
    }

    /// Every track plays one sample of height 1.0, so a stroke is an impulse of height = gain.
    fn impulse_arrangement(pattern: Pattern) -> Result<Arrangement, Box<dyn Error>> {
        let sounds = pattern.tracks.iter().map(|_| sound(vec![1.0])).collect();
        Ok(Arrangement::new(pattern, sounds)?)
    }

    /// Every track plays the same `samples`.
    fn arrangement_of(pattern: Pattern, samples: &[f32]) -> Result<Arrangement, Box<dyn Error>> {
        let sounds = pattern
            .tracks
            .iter()
            .map(|_| sound(samples.to_vec()))
            .collect();
        Ok(Arrangement::new(pattern, sounds)?)
    }

    fn track(text: &str, step: StepDuration) -> Result<Track, Box<dyn Error>> {
        Ok(Track {
            instrument: Instrument::Kick,
            cell: text.parse::<Cell>()?,
            step,
        })
    }

    fn pattern(tracks: Vec<Track>) -> Pattern {
        Pattern { tracks }
    }

    fn sequencer(rate: u32, bpm: u16, pattern: Pattern) -> Result<Sequencer, Box<dyn Error>> {
        let mut sequencer = Sequencer::new(rate, Tempo::new(bpm)?);
        let _ = sequencer.set_arrangement(impulse_arrangement(pattern)?);
        Ok(sequencer)
    }

    fn render(sequencer: &mut Sequencer, frames: usize) -> Vec<f32> {
        let mut out = vec![0.0; frames];
        sequencer.render(&mut out);
        out
    }

    /// The (frame, height) of every non-zero sample.
    fn impulses(samples: &[f32]) -> Vec<(usize, f32)> {
        samples
            .iter()
            .enumerate()
            .filter(|(_, sample)| sample.abs() > 0.0)
            .map(|(frame, &sample)| (frame, sample))
            .collect()
    }

    fn frames_of(samples: &[f32]) -> Vec<usize> {
        impulses(samples)
            .into_iter()
            .map(|(frame, _)| frame)
            .collect()
    }

    fn assert_close(actual: f32, expected: f32) {
        assert!((actual - expected).abs() < 1e-6, "{actual} != {expected}");
    }

    #[test]
    fn four_on_the_floor() -> TestResult {
        let mut sequencer = sequencer(
            48_000,
            120,
            pattern(vec![track("X", StepDuration::QUARTER)?]),
        )?;
        sequencer.play();
        let out = render(&mut sequencer, 96_000);
        assert_eq!(frames_of(&out), [0, 24_000, 48_000, 72_000]);
        Ok(())
    }

    #[test]
    fn dynamics_set_the_height() -> TestResult {
        let mut sequencer = sequencer(
            48_000,
            120,
            pattern(vec![track("Xxg.", StepDuration::QUARTER)?]),
        )?;
        sequencer.play();
        let found = impulses(&render(&mut sequencer, 96_000));
        let frames: Vec<usize> = found.iter().map(|&(frame, _)| frame).collect();
        assert_eq!(frames, [0, 24_000, 48_000]);
        assert_close(found[0].1, 1.0);
        assert_close(found[1].1, 0.55);
        assert_close(found[2].1, 0.2);
        Ok(())
    }

    #[test]
    fn silent_until_played_and_after_stop() -> TestResult {
        let mut sequencer = sequencer(
            48_000,
            120,
            pattern(vec![track("X", StepDuration::QUARTER)?]),
        )?;
        assert!(!sequencer.is_playing());
        assert_eq!(
            frames_of(&render(&mut sequencer, 50_000)),
            Vec::<usize>::new()
        );

        sequencer.play();
        assert!(sequencer.is_playing());
        assert_eq!(frames_of(&render(&mut sequencer, 30_000)), [0, 24_000]);

        sequencer.stop();
        assert!(!sequencer.is_playing());
        assert_eq!(
            frames_of(&render(&mut sequencer, 100_000)),
            Vec::<usize>::new()
        );
        Ok(())
    }

    #[test]
    fn polyrhythm_lands_on_the_exact_frames() -> TestResult {
        let tempo = Tempo::new(120)?;
        let quarter = track("X", StepDuration::QUARTER)?;
        let five_in_four = track("X", StepDuration::tuplet(5, 4)?)?;
        let mut sequencer = sequencer(48_000, 120, pattern(vec![quarter, five_in_four]))?;
        sequencer.play();
        let out = render(&mut sequencer, 4 * 24_000 + 1);

        let mut expected = BTreeSet::new();
        for beat in 0..=4 {
            expected.insert(frame_at(Beats::from_integer(beat), tempo, 48_000));
        }
        for stroke in 0..=5 {
            expected.insert(frame_at(Beats::new(4 * stroke, 5), tempo, 48_000));
        }
        let expected: Vec<usize> = expected
            .into_iter()
            .flatten()
            .map(usize::try_from)
            .collect::<Result<_, _>>()?;
        assert_eq!(frames_of(&out), expected);

        // Both tracks hit together on beat 0 and beat 4; the sum is clamped.
        assert_close(out[0], 1.0);
        assert_close(out[96_000], 1.0);
        Ok(())
    }

    #[test]
    fn set_arrangement_returns_the_old_one_and_keeps_the_position() -> TestResult {
        let quarters = pattern(vec![track("X", StepDuration::QUARTER)?]);
        let eighths = impulse_arrangement(pattern(vec![track("X", StepDuration::EIGHTH)?]))?;
        let mut sequencer = sequencer(48_000, 120, quarters.clone())?;
        sequencer.play();
        // 30,000 frames is beat 1.25.
        let _ = render(&mut sequencer, 30_000);

        let old = sequencer.set_arrangement(eighths);
        assert_eq!(old.pattern(), &quarters);
        assert_eq!(sequencer.position(), Beats::new(5, 4));

        // The next eighth note after beat 1.25 is beat 1.5, then 2.0.
        let out = render(&mut sequencer, 30_000);
        assert_eq!(frames_of(&out), [6_000, 18_000]);
        Ok(())
    }

    #[test]
    fn tempo_change_neither_doubles_nor_loses_strokes() -> TestResult {
        let mut sequencer = sequencer(
            48_000,
            120,
            pattern(vec![track("X", StepDuration::QUARTER)?]),
        )?;
        sequencer.play();
        // 36,000 frames is beat 1.5 at 120 bpm; the strokes at 0 and 24,000 are done.
        let first = render(&mut sequencer, 36_000);
        assert_eq!(frames_of(&first), [0, 24_000]);

        sequencer.set_tempo(Tempo::new(60)?);
        assert_eq!(sequencer.position(), Beats::new(3, 2));
        // At 60 bpm a beat is 48,000 frames: beat 2 is 24,000 frames away, beat 3 is 72,000.
        let second = render(&mut sequencer, 80_000);
        assert_eq!(frames_of(&second), [24_000, 72_000]);
        Ok(())
    }

    #[test]
    fn a_stroke_on_the_change_point_sounds_once() -> TestResult {
        let mut sequencer = sequencer(
            48_000,
            120,
            pattern(vec![track("X", StepDuration::QUARTER)?]),
        )?;
        sequencer.play();
        // Beat 1 is exactly at frame 24,000, the first frame after this block.
        let first = render(&mut sequencer, 24_000);
        assert_eq!(frames_of(&first), [0]);

        sequencer.set_tempo(Tempo::new(240)?);
        let second = render(&mut sequencer, 24_000);
        assert_eq!(frames_of(&second), [0, 12_000]);
        Ok(())
    }

    #[test]
    fn position_follows_the_frames() -> TestResult {
        let mut sequencer = sequencer(48_000, 120, pattern(Vec::new()))?;
        sequencer.play();
        let _ = render(&mut sequencer, 24_000);
        assert_eq!(sequencer.position(), Beats::from_integer(1));
        assert!((sequencer.position_beats_f64() - 1.0).abs() < 1e-12);
        Ok(())
    }

    #[test]
    fn long_sounds_continue_across_blocks() -> TestResult {
        let mut sequencer = Sequencer::new(48_000, Tempo::new(120)?);
        let long = arrangement_of(
            pattern(vec![track("X", StepDuration::QUARTER)?]),
            &[1.0, 0.5, 0.25],
        )?;
        let _ = sequencer.set_arrangement(long);
        sequencer.play();
        // The block boundary falls inside the second stroke's sound.
        let _ = render(&mut sequencer, 24_001);
        let tail = render(&mut sequencer, 5);
        assert_eq!(tail, [0.5, 0.25, 0.0, 0.0, 0.0]);
        Ok(())
    }

    #[test]
    fn stealing_voices_never_panics() -> TestResult {
        let mut sequencer = Sequencer::new(48_000, Tempo::new(400)?);
        // 20 tracks (four more than MAX_TRACKS) of very fast strokes.
        let fast = StepDuration::new(1, 64)?;
        let tracks = (0..20)
            .map(|_| track("X", fast))
            .collect::<Result<_, _>>()?;
        let _ = sequencer.set_arrangement(arrangement_of(pattern(tracks), &vec![0.01; 100_000])?);
        sequencer.play();
        for _ in 0..10 {
            let out = render(&mut sequencer, 2_000);
            assert!(out.iter().all(|sample| (-1.0..=1.0).contains(sample)));
        }
        Ok(())
    }

    #[test]
    fn each_track_plays_its_own_sound() -> TestResult {
        // The first track hits on beats 0 and 2, the second on beat 1.
        let pattern = pattern(vec![
            track("X.", StepDuration::QUARTER)?,
            track(".X", StepDuration::QUARTER)?,
        ]);
        let arrangement = Arrangement::new(pattern, vec![sound(vec![1.0]), sound(vec![0.5])])?;
        let mut sequencer = Sequencer::new(48_000, Tempo::new(120)?);
        let _ = sequencer.set_arrangement(arrangement);
        sequencer.play();
        let found = impulses(&render(&mut sequencer, 60_000));
        let frames: Vec<usize> = found.iter().map(|&(frame, _)| frame).collect();
        assert_eq!(frames, [0, 24_000, 48_000]);
        assert_close(found[0].1, 1.0);
        assert_close(found[1].1, 0.5);
        assert_close(found[2].1, 1.0);
        Ok(())
    }

    /// A one-track arrangement whose single stroke sounds at frame 0 and then only rests.
    fn ringing(sound: &Sound, notation: &str) -> Result<Arrangement, Box<dyn Error>> {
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
    fn a_different_sound_stops_the_ringing_voice() -> TestResult {
        let long = sound(vec![1.0, 0.5, 0.25, 0.125]);
        let mut sequencer = Sequencer::new(48_000, Tempo::new(120)?);
        let _ = sequencer.set_arrangement(ringing(&long, "X.")?);
        sequencer.play();
        let _ = render(&mut sequencer, 2);
        // Equal samples in a different buffer: the old voice must still stop.
        let other = sound(vec![1.0, 0.5, 0.25, 0.125]);
        let _ = sequencer.set_arrangement(ringing(&other, ".")?);
        assert_eq!(render(&mut sequencer, 4), [0.0; 4]);
        Ok(())
    }

    #[test]
    fn removing_a_track_stops_its_voice() -> TestResult {
        let long = sound(vec![1.0, 0.5, 0.25, 0.125]);
        let mut sequencer = Sequencer::new(48_000, Tempo::new(120)?);
        let _ = sequencer.set_arrangement(ringing(&long, "X.")?);
        sequencer.play();
        let _ = render(&mut sequencer, 2);
        let _ = sequencer.set_arrangement(Arrangement::default());
        assert_eq!(render(&mut sequencer, 4), [0.0; 4]);
        Ok(())
    }

    fn step_choice(index: usize) -> Result<StepDuration, Box<dyn Error>> {
        Ok([
            StepDuration::QUARTER,
            StepDuration::EIGHTH,
            StepDuration::EIGHTH_TRIPLET,
            StepDuration::SIXTEENTH,
            StepDuration::tuplet(5, 4)?,
            StepDuration::tuplet(3, 2)?,
        ][index])
    }

    fn random_pattern(specs: &[(String, usize)]) -> Result<Pattern, Box<dyn Error>> {
        let tracks = specs
            .iter()
            .map(|(text, step)| track(text, step_choice(*step)?))
            .collect::<Result<_, _>>()?;
        Ok(pattern(tracks))
    }

    fn specs() -> impl Strategy<Value = Vec<(String, usize)>> {
        let cell = prop::collection::vec(prop::sample::select(vec!['.', 'g', 'x', 'X']), 1..=8)
            .prop_map(|chars| chars.into_iter().collect::<String>());
        prop::collection::vec((cell, 0..6_usize), 1..=4)
    }

    fn rate() -> impl Strategy<Value = u32> {
        prop_oneof![Just(44_100), Just(48_000)]
    }

    proptest! {
        #[test]
        fn block_size_does_not_matter(
            specs in specs(),
            bpm in Tempo::MIN_BPM..=Tempo::MAX_BPM,
            rate in rate(),
            blocks in prop::collection::vec(1..3_000_usize, 1..12),
        ) {
            let total: usize = blocks.iter().sum();
            let mut whole = sequencer(rate, bpm, random_pattern(&specs).map_err(|e| TestCaseError::fail(e.to_string()))?)
                .map_err(|e| TestCaseError::fail(e.to_string()))?;
            whole.play();
            let expected = render(&mut whole, total);

            let mut split = sequencer(rate, bpm, random_pattern(&specs).map_err(|e| TestCaseError::fail(e.to_string()))?)
                .map_err(|e| TestCaseError::fail(e.to_string()))?;
            split.play();
            let mut actual = Vec::new();
            for size in blocks {
                actual.extend(render(&mut split, size));
            }
            prop_assert_eq!(actual, expected);
        }

        #[test]
        fn sounds_where_the_engine_says(
            specs in specs(),
            bpm in Tempo::MIN_BPM..=Tempo::MAX_BPM,
            rate in rate(),
            span in 1..60_000_usize,
        ) {
            let pattern = random_pattern(&specs).map_err(|e| TestCaseError::fail(e.to_string()))?;
            let tempo = Tempo::new(bpm)?;
            let end = Beats::new(
                u64::try_from(span)? * u64::from(bpm),
                60 * u64::from(rate),
            );
            let mut expected = BTreeSet::new();
            for event in pattern.events(Beats::from_integer(0), end) {
                let frame = frame_at(event.time, tempo, rate)
                    .ok_or_else(|| TestCaseError::fail("frame overflow"))?;
                // Rounding can push a stroke just before the end onto the end itself.
                if frame < u64::try_from(span)? {
                    expected.insert(usize::try_from(frame)?);
                }
            }

            let mut sequencer = sequencer(rate, bpm, pattern)
                .map_err(|e| TestCaseError::fail(e.to_string()))?;
            sequencer.play();
            let actual: BTreeSet<usize> = frames_of(&render(&mut sequencer, span)).into_iter().collect();
            prop_assert_eq!(actual, expected);
        }
    }
}
