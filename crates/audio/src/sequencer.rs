use std::mem;
use std::sync::Arc;

use num_traits::{CheckedAdd, CheckedSub, ToPrimitive};
use syzygy_engine::{Beats, StepDuration, Tempo, frame_at};

use crate::arrangement::Arrangement;
use crate::strip::{ChannelStrip, StripSettings};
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
    /// The anchor starts at 0, and every position is the anchor plus a
    /// fraction whose denominator divides `60 * sample_rate`. By induction
    /// every anchor has a denominator that divides `60 * sample_rate` too, so
    /// the fractions stay small however often the clock is re-anchored.
    fn position_after(self, frames: u64) -> Option<Beats> {
        let numerator = frames.checked_mul(u64::from(self.tempo.bpm()))?;
        let denominator = 60_u64.checked_mul(u64::from(self.sample_rate))?;
        self.anchor.checked_add(&Beats::new(numerator, denominator))
    }

    /// Whether a stroke at `time` has not been rendered yet, when `rendered`
    /// frames after the anchor are done.
    ///
    /// A stroke before the anchor is still due if it rounds onto the very
    /// first frame: that is a stroke less than half a frame early (and only
    /// then, when nothing has been rendered since the anchor).
    fn is_due(self, time: Beats, rendered: u64) -> bool {
        if time >= self.anchor {
            self.frame_of(time).is_some_and(|frame| frame >= rendered)
        } else {
            rendered == 0 && self.is_within_half_frame(self.anchor.checked_sub(&time))
        }
    }

    /// Whether `gap` lasts no longer than half a frame.
    fn is_within_half_frame(self, gap: Option<Beats>) -> bool {
        gap.is_some_and(|gap| {
            // gap * 60 * rate / bpm <= 1/2, in u128 where nothing can overflow.
            let frames_times_bpm_2 =
                u128::from(*gap.numer()) * 2 * 60 * u128::from(self.sample_rate);
            frames_times_bpm_2 <= u128::from(*gap.denom()) * u128::from(self.tempo.bpm())
        })
    }
}

/// Where one track is: its own clock and the next step to play.
///
/// A track that follows the master tempo has a copy of the master clock. A
/// track with its own tempo has a clock running at that tempo, anchored at its
/// own musical position. Either clock is re-anchored whenever its tempo or
/// the pattern changes, which keeps the musical position and changes only the
/// speed.
#[derive(Debug, Clone, Copy)]
struct Lane {
    /// Maps the beats of this track to frames since `base`.
    clock: Clock,
    /// The frame, counted since playback began, at which the clock's anchor holds.
    base: u64,
    /// One step of the track, in the beats of `clock`.
    step: StepDuration,
    next_index: u64,
    /// The frame, counted from `base`, of the next step.
    ///
    /// `None` once the track has nothing left to schedule (or its timing overflowed).
    next_frame: Option<u64>,
}

impl Lane {
    /// A lane with nothing to play.
    const fn idle(clock: Clock) -> Self {
        Self {
            clock,
            base: 0,
            step: StepDuration::QUARTER,
            next_index: 0,
            next_frame: None,
        }
    }

    /// A lane on `clock`, whose anchor holds at frame `base`, pointing at the
    /// first step at or after the anchor.
    ///
    /// A stroke exactly on the anchor has not sounded yet: it falls on the
    /// first frame after it. So starting at the first step at or after the
    /// anchor never repeats a stroke. A stroke just before the anchor, though,
    /// may still be due: if `carry` (the clock and frames rendered of the lane
    /// this one replaces) says it had not been rendered, it is kept, and
    /// falls on the first frame. A step shorter than a frame is not expected.
    ///
    /// With no `step` (its timing overflowed) the lane has nothing to play.
    fn start(
        clock: Clock,
        base: u64,
        step: Option<StepDuration>,
        carry: Option<(Clock, u64)>,
    ) -> Self {
        let mut lane = Self::idle(clock);
        lane.base = base;
        if let Some(step) = step {
            lane.step = step;
            let first = step.first_index_at_or_after(clock.anchor);
            let earlier = first
                .and_then(|first| first.checked_sub(1))
                .filter(|&index| {
                    carry.is_some_and(|(old, rendered)| {
                        step.time_of(index)
                            .is_some_and(|time| old.is_due(time, rendered))
                    })
                });
            lane.point_at(earlier.or(first));
        }
        lane
    }

    /// Points at step `index`, or at nothing.
    fn point_at(&mut self, index: Option<u64>) {
        self.next_index = index.unwrap_or(0);
        self.next_frame = index
            .and_then(|index| self.step.time_of(index))
            .and_then(|time| self.clock.frame_of(time));
    }
}

/// Puts a track on a new clock from `now` (frames since playback began).
///
/// `continues` says whether the new clock keeps the beats of the lane it
/// replaces, so a stroke that lane had not rendered yet may be carried over.
fn replace_lane(
    lane: &mut Lane,
    step: Option<StepDuration>,
    clock: Clock,
    now: u64,
    continues: bool,
) {
    let carry = continues.then(|| (lane.clock, now.saturating_sub(lane.base)));
    *lane = Lane::start(clock, now, step, carry);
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
    /// Frames rendered since playback started. Unlike `frames` it is never
    /// reset by a tempo or pattern change; each lane notes the value it had
    /// when its own clock was anchored.
    elapsed: u64,
    /// The timing of each track slot.
    lanes: [Lane; MAX_TRACKS],
    voices: [Voice; MAX_VOICES],
    /// The volume and equalizer of each track slot.
    strips: [ChannelStrip; MAX_TRACKS],
    /// Where the voices of a track with an active strip are mixed before
    /// that strip, one block per track slot.
    buses: [[f32; RENDER_CHUNK]; MAX_TRACKS],
}

impl Sequencer {
    /// Creates a stopped sequencer with an empty arrangement.
    #[must_use]
    pub fn new(sample_rate: u32, tempo: Tempo) -> Self {
        let clock = Clock {
            anchor: Beats::from_integer(0),
            tempo,
            // Never zero, so the time maths cannot divide by zero.
            sample_rate: sample_rate.max(1),
        };
        Self {
            arrangement: Arrangement::default(),
            clock,
            playing: false,
            frames: 0,
            elapsed: 0,
            lanes: [Lane::idle(clock); MAX_TRACKS],
            voices: [Voice::IDLE; MAX_VOICES],
            strips: std::array::from_fn(|_| ChannelStrip::new(sample_rate)),
            buses: [[0.0; RENDER_CHUNK]; MAX_TRACKS],
        }
    }

    /// Starts playing from beat 0.
    pub fn play(&mut self) {
        self.clock.anchor = Beats::from_integer(0);
        self.frames = 0;
        self.elapsed = 0;
        self.playing = true;
        let master = self.clock;
        let tracks = self.arrangement.pattern().tracks.iter();
        for (index, (track, lane)) in tracks.zip(&mut self.lanes).enumerate() {
            let (clock, step) = match self.arrangement.own_tempo(index) {
                Some((own, converted_for)) => (
                    Clock {
                        tempo: own,
                        ..master
                    },
                    track.step.at_tempo(converted_for, own),
                ),
                None => (master, Some(track.step)),
            };
            *lane = Lane::start(clock, 0, step, None);
        }
    }

    /// Stops scheduling new strokes. Sounds already playing ring out.
    pub fn stop(&mut self) {
        self.playing = false;
    }

    /// Changes the tempo, keeping the current musical position.
    ///
    /// Tracks with their own tempo do not notice: they keep their clocks.
    pub fn set_tempo(&mut self, tempo: Tempo) {
        self.rebase();
        self.clock.tempo = tempo;
        if !self.playing {
            return;
        }
        let (master, now) = (self.clock, self.elapsed);
        let tracks = self.arrangement.pattern().tracks.iter();
        for (index, (track, lane)) in tracks.zip(&mut self.lanes).enumerate() {
            if self.arrangement.own_tempo(index).is_none() {
                replace_lane(lane, Some(track.step), master, now, true);
            }
        }
    }

    /// Swaps in a new arrangement, keeping the current musical position.
    ///
    /// A track keeps its place when its own tempo, its step or its cell
    /// changes: only its speed changes. A track that gets an own tempo starts
    /// at the master position; a track that loses it rejoins the master beat,
    /// so that tracks following the master stay aligned with each other.
    ///
    /// A sound that is already ringing keeps ringing if its track still plays
    /// the very same sound buffer (the same `Arc`), so editing the pattern
    /// does not cut off the tails. A sound whose track now has a different
    /// buffer is stopped: the old buffer is about to leave the audio thread
    /// and must not be read from again.
    ///
    /// The strips of the tracks take their settings from the new arrangement:
    /// by a short slide for a track that was already there, and at once for a
    /// track that is new, so a freshly built sequencer starts with no fade-in.
    ///
    /// Returns the old arrangement instead of dropping it, because freeing
    /// memory is not allowed on the audio thread. The caller should drop it elsewhere.
    #[must_use = "drop the old arrangement off the audio thread"]
    pub fn set_arrangement(&mut self, arrangement: Arrangement) -> Arrangement {
        self.rebase();
        let old = mem::replace(&mut self.arrangement, arrangement);
        let known = old.pattern().tracks.len();
        for (index, strip) in self.strips.iter_mut().enumerate() {
            let settings = self.arrangement.strip(index);
            if index < known {
                strip.set(settings);
            } else {
                strip.snap(settings);
            }
        }
        for voice in self.voices.iter_mut().filter(|voice| voice.active) {
            let unchanged = match (old.sound(voice.track), self.arrangement.sound(voice.track)) {
                (Some(before), Some(after)) => Arc::ptr_eq(before, after),
                _ => false,
            };
            voice.active = unchanged;
        }
        if self.playing {
            self.place_lanes(&old);
        }
        old
    }

    /// Changes the volume and equalizer of one track, sliding to the new volume.
    ///
    /// Does nothing for a track number past [`MAX_TRACKS`]. The change lasts
    /// until the next [`set_arrangement`](Self::set_arrangement), which brings
    /// the strips of its own arrangement.
    pub fn set_track_strip(&mut self, track: usize, settings: StripSettings) {
        if let Some(strip) = self.strips.get_mut(track) {
            strip.set(settings);
        }
    }

    /// The exact musical position, in beats from the start.
    #[must_use]
    pub fn position(&self) -> Beats {
        self.clock
            .position_after(self.frames)
            .unwrap_or(self.clock.anchor)
    }

    /// Seconds of audio rendered since [`play`](Self::play), as a float for display.
    ///
    /// Unlike the position in beats this does not depend on any tempo change.
    #[must_use]
    pub fn elapsed_seconds_f64(&self) -> f64 {
        self.elapsed.to_f64().unwrap_or(0.0) / f64::from(self.clock.sample_rate)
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
            let length = u64::try_from(out.len()).unwrap_or(u64::MAX);
            let block = self.frames.checked_add(length);
            let played = self.elapsed.checked_add(length);
            if let (Some(block_end), Some(played_end)) = (block, played) {
                self.schedule((self.elapsed, played_end));
                self.frames = block_end;
                self.elapsed = played_end;
            } else {
                self.playing = false;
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

    /// Places every lane on its new clock after a swap of arrangement.
    ///
    /// `old` is the arrangement that was replaced, whose lanes are still in place.
    fn place_lanes(&mut self, old: &Arrangement) {
        let (master, now) = (self.clock, self.elapsed);
        let known = old.pattern().tracks.len();
        let mut fits = true;
        let tracks = self.arrangement.pattern().tracks.iter();
        for (index, (track, lane)) in tracks.zip(&mut self.lanes).enumerate() {
            // Whether the slot held a track with its own tempo, if it held one.
            let was_own = (index < known).then(|| old.own_tempo(index).is_some());
            match self.arrangement.own_tempo(index) {
                None => {
                    // Rejoins the master beat; a stroke is carried over only
                    // from a lane that already used master beats.
                    replace_lane(lane, Some(track.step), master, now, was_own == Some(false));
                }
                Some((own, converted_for)) => {
                    let position = if was_own == Some(true) {
                        lane.clock.position_after(now.saturating_sub(lane.base))
                    } else {
                        Some(master.anchor)
                    };
                    let step = track.step.at_tempo(converted_for, own);
                    if let Some(anchor) = position {
                        let clock = Clock {
                            anchor,
                            tempo: own,
                            ..master
                        };
                        replace_lane(lane, step, clock, now, was_own.is_some());
                    } else {
                        fits = false;
                    }
                }
            }
        }
        if !fits {
            self.playing = false;
        }
    }

    /// Starts a voice for every stroke that falls in a block of frames
    /// `[start, end)`, counted since playback began.
    fn schedule(&mut self, (start, end): (u64, u64)) {
        let tracks = self.arrangement.pattern().tracks.iter();
        for (index, (track, lane)) in tracks.zip(&mut self.lanes).enumerate() {
            let (start, end) = (
                start.saturating_sub(lane.base),
                end.saturating_sub(lane.base),
            );
            while let Some(frame) = lane.next_frame.filter(|&frame| frame < end) {
                let step = track.cell.step_at(lane.next_index);
                if step.is_sounding() {
                    let offset = usize::try_from(frame.saturating_sub(start)).unwrap_or(0);
                    start_voice(&mut self.voices, index, gain(step), offset);
                }
                lane.point_at(lane.next_index.checked_add(1));
            }
        }
    }

    /// Adds every active voice to `out`.
    ///
    /// A voice of a track whose strip does nothing goes straight into `out`.
    /// The voices of any other track are first added up in that track's own
    /// bus, which then goes through the strip and into `out`.
    fn mix(&mut self, out: &mut [f32]) {
        // Only the slots of tracks that exist can have a voice.
        let tracks = self.arrangement.pattern().tracks.len().min(MAX_TRACKS);
        let all_direct = self
            .strips
            .iter()
            .take(tracks)
            .all(ChannelStrip::is_bypassed);
        if all_direct {
            for voice in self.voices.iter_mut().filter(|voice| voice.active) {
                let sound = sound_of(&self.arrangement, voice.track);
                add_voice(voice, sound, out);
            }
        } else {
            self.mix_through_strips(out);
        }
    }

    /// [`mix`](Self::mix) when at least one strip has something to do.
    fn mix_through_strips(&mut self, out: &mut [f32]) {
        let frames = out.len();
        let mut direct = [true; MAX_TRACKS];
        for ((strip, bus), direct) in self.strips.iter().zip(&mut self.buses).zip(&mut direct) {
            *direct = strip.is_bypassed();
            if !*direct {
                bus.get_mut(..frames).unwrap_or_default().fill(0.0);
            }
        }
        for voice in self.voices.iter_mut().filter(|voice| voice.active) {
            let sound = sound_of(&self.arrangement, voice.track);
            let is_direct = direct.get(voice.track).copied().unwrap_or(true);
            let target = match self.buses.get_mut(voice.track) {
                Some(bus) if !is_direct => bus.get_mut(..frames).unwrap_or_default(),
                _ => &mut *out,
            };
            add_voice(voice, sound, target);
        }
        for ((strip, bus), direct) in self.strips.iter_mut().zip(&mut self.buses).zip(direct) {
            if !direct {
                let bus = bus.get_mut(..frames).unwrap_or_default();
                strip.process(bus);
                for (slot, sample) in out.iter_mut().zip(bus.iter()) {
                    *slot += sample;
                }
            }
        }
    }
}

/// The samples of one track's sound; empty if the track has none.
fn sound_of(arrangement: &Arrangement, track: usize) -> &[f32] {
    arrangement.sound(track).map_or(&[][..], AsRef::as_ref)
}

/// Adds the rest of `sound` that `voice` has not played to `target`, and moves the voice on.
fn add_voice(voice: &mut Voice, sound: &[f32], target: &mut [f32]) {
    let heard = sound.get(voice.position..).unwrap_or_default();
    let audible = target.get_mut(voice.start..).unwrap_or_default();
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

/// Starts a sound in a free voice, or cuts off the one that has played longest.
///
/// Stealing happens before the block is mixed, so a voice stolen within its
/// own block loses that block's part of its tail. That is inaudible next to
/// 32 sounds ringing at once.
fn start_voice(voices: &mut [Voice], track: usize, gain: f32, start: usize) {
    let any_free = voices.iter().any(|voice| !voice.active);
    let slot = if any_free {
        voices.iter_mut().find(|voice| !voice.active)
    } else {
        voices.iter_mut().max_by_key(|voice| voice.position)
    };
    // A pool that is not empty always has a slot; a pool with none starts
    // the sound in a stand-in voice that is thrown away.
    let mut stand_in = Voice::IDLE;
    *slot.unwrap_or(&mut stand_in) = Voice {
        active: true,
        track,
        position: 0,
        gain,
        start,
    };
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use std::collections::BTreeSet;
    use syzygy_engine::{Cell, Instrument, Pattern, StepDuration, Track};

    use super::*;
    use crate::arrangement::Sound;
    use crate::eq::{EqSettings, Equalizer};

    type TestResult = Result<(), TestCaseError>;

    fn sound(samples: Vec<f32>) -> Sound {
        Arc::from(samples)
    }

    /// Every track plays one sample of height 1.0, so a stroke is an impulse of height = gain.
    fn impulse_arrangement(pattern: Pattern) -> Result<Arrangement, TestCaseError> {
        let sounds = pattern.tracks.iter().map(|_| sound(vec![1.0])).collect();
        Ok(Arrangement::new(pattern, sounds)?)
    }

    /// Every track plays the same `samples`.
    fn arrangement_of(pattern: Pattern, samples: &[f32]) -> Result<Arrangement, TestCaseError> {
        let sounds = pattern
            .tracks
            .iter()
            .map(|_| sound(samples.to_vec()))
            .collect();
        Ok(Arrangement::new(pattern, sounds)?)
    }

    fn track(text: &str, step: StepDuration) -> Result<Track, TestCaseError> {
        Ok(Track {
            instrument: Instrument::Kick,
            cell: text.parse::<Cell>()?,
            step,
        })
    }

    fn pattern(tracks: Vec<Track>) -> Pattern {
        Pattern { tracks }
    }

    fn sequencer(rate: u32, bpm: u16, pattern: Pattern) -> Result<Sequencer, TestCaseError> {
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

    /// The heights of impulses found by [`impulses`].
    fn heights(found: &[(usize, f32)]) -> Vec<f32> {
        found.iter().map(|&(_, height)| height).collect()
    }

    /// One sample, or NaN (which no assertion accepts) past the end.
    fn sample_at(samples: &[f32], frame: usize) -> f32 {
        samples.get(frame).copied().unwrap_or(f32::NAN)
    }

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

    /// Renders `frames` frames of `arrangement` from a fresh sequencer.
    fn render_fresh(arrangement: Arrangement, frames: usize) -> Result<Vec<f32>, TestCaseError> {
        let mut sequencer = Sequencer::new(48_000, Tempo::new(120)?);
        let _ = sequencer.set_arrangement(arrangement);
        sequencer.play();
        Ok(render(&mut sequencer, frames))
    }

    fn assert_all_close(actual: &[f32], expected: &[f32], tolerance: f32) {
        assert_eq!(actual.len(), expected.len());
        for (index, (a, e)) in actual.iter().zip(expected).enumerate() {
            assert!((a - e).abs() <= tolerance, "sample {index}: {a} vs {e}");
        }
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
        equalizer.set(eq);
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

    /// One long constant sound on one track: every sample of the output is the track's gain.
    fn constant_arrangement(long: &Sound) -> Result<Arrangement, TestCaseError> {
        let tracks = [(track("X", StepDuration::QUARTER)?, Arc::clone(long))];
        Ok(Arrangement::from_tracks(tracks)?)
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
    fn four_on_the_floor() -> TestResult {
        let quarters = pattern(vec![track("X", StepDuration::QUARTER)?]);
        let mut sequencer = sequencer(48_000, 120, quarters)?;
        sequencer.play();
        let out = render(&mut sequencer, 96_000);
        assert_eq!(frames_of(&out), [0, 24_000, 48_000, 72_000]);
        Ok(())
    }

    #[test]
    fn dynamics_set_the_height() -> TestResult {
        let quarters = pattern(vec![track("Xxg.", StepDuration::QUARTER)?]);
        let mut sequencer = sequencer(48_000, 120, quarters)?;
        sequencer.play();
        let found = impulses(&render(&mut sequencer, 96_000));
        let frames: Vec<usize> = found.iter().map(|&(frame, _)| frame).collect();
        assert_eq!(frames, [0, 24_000, 48_000]);
        assert_all_close(&heights(&found), &[1.0, 0.55, 0.2], 1e-6);
        Ok(())
    }

    #[test]
    fn silent_until_played_and_after_stop() -> TestResult {
        let quarters = pattern(vec![track("X", StepDuration::QUARTER)?]);
        let mut sequencer = sequencer(48_000, 120, quarters)?;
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
        assert_all_close(
            &[sample_at(&out, 0), sample_at(&out, 96_000)],
            &[1.0, 1.0],
            1e-6,
        );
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
        let quarters = pattern(vec![track("X", StepDuration::QUARTER)?]);
        let mut sequencer = sequencer(48_000, 120, quarters)?;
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
        let quarters = pattern(vec![track("X", StepDuration::QUARTER)?]);
        let mut sequencer = sequencer(48_000, 120, quarters)?;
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
    fn playback_stops_rather_than_wrapping_at_the_end_of_time() -> TestResult {
        let quarters = pattern(vec![track("X", StepDuration::QUARTER)?]);
        let mut sequencer = sequencer(48_000, 120, quarters)?;
        sequencer.play();
        // The frame counter is about to run out: the next block does not fit.
        sequencer.frames = u64::MAX - 2;
        let _ = render(&mut sequencer, 8);
        assert!(!sequencer.is_playing());
        Ok(())
    }

    #[test]
    fn a_tempo_change_that_cannot_be_placed_exactly_stops_playback() -> TestResult {
        let quarters = pattern(vec![track("X", StepDuration::QUARTER)?]);
        let mut sequencer = sequencer(48_000, 120, quarters)?;
        sequencer.play();
        sequencer.frames = u64::MAX;
        sequencer.set_tempo(Tempo::new(60)?);
        assert!(!sequencer.is_playing());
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
        let quarters = pattern(vec![track("X", StepDuration::QUARTER)?]);
        let long = arrangement_of(quarters, &[1.0, 0.5, 0.25])?;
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
        assert_all_close(&heights(&found), &[1.0, 0.5, 1.0], 1e-6);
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

    fn step_choice(index: usize) -> Result<StepDuration, TestCaseError> {
        [
            StepDuration::QUARTER,
            StepDuration::EIGHTH,
            StepDuration::EIGHTH_TRIPLET,
            StepDuration::SIXTEENTH,
            StepDuration::tuplet(5, 4)?,
            StepDuration::tuplet(3, 2)?,
        ]
        .get(index)
        .copied()
        .ok_or(TestCaseError::fail("no such step"))
    }

    fn random_pattern(specs: &[(String, usize)]) -> Result<Pattern, TestCaseError> {
        let mut tracks = Vec::new();
        for (text, step) in specs {
            tracks.push(track(text, step_choice(*step)?)?);
        }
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
            let mut whole = sequencer(rate, bpm, random_pattern(&specs)?)?;
            whole.play();
            let expected = render(&mut whole, total);

            let mut split = sequencer(rate, bpm, random_pattern(&specs)?)?;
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
            let pattern = random_pattern(&specs)?;
            let tempo = Tempo::new(bpm)?;
            let end = Beats::new(
                u64::try_from(span)? * u64::from(bpm),
                60 * u64::from(rate),
            );
            let mut expected = BTreeSet::new();
            for event in pattern.events(Beats::from_integer(0), end) {
                let frame = frame_at(event.time, tempo, rate)
                    .ok_or(TestCaseError::fail("frame overflow"))?;
                // Rounding can push a stroke just before the end onto the end itself.
                if frame < u64::try_from(span)? {
                    expected.insert(usize::try_from(frame)?);
                }
            }

            let mut sequencer = sequencer(rate, bpm, pattern)?;
            sequencer.play();
            let actual: BTreeSet<usize> = frames_of(&render(&mut sequencer, span)).into_iter().collect();
            prop_assert_eq!(actual, expected);
        }
    }

    /// A master-tempo track (soft strokes, `x`) and a track with its own tempo
    /// of 60 bpm (accents, `X`), the way the app converts them for `master`.
    fn mixed_arrangement(master: u16) -> Result<Arrangement, TestCaseError> {
        mixed_arrangement_at(master, Tempo::new(60)?)
    }

    /// [`mixed_arrangement`] with the own-tempo track at `own`.
    fn mixed_arrangement_at(master: u16, own: Tempo) -> Result<Arrangement, TestCaseError> {
        let own_step = StepDuration::QUARTER
            .at_tempo(own, Tempo::new(master)?)
            .ok_or(TestCaseError::fail("overflow"))?;
        let tracks = vec![track("x", StepDuration::QUARTER)?, track("X", own_step)?];
        Ok(impulse_arrangement(pattern(tracks))?
            .with_own_tempo_tracks(Tempo::new(master)?, vec![None, Some(own)]))
    }

    /// The frames at which the soft (master) and loud (own tempo) strokes land.
    fn split_by_track(samples: &[f32]) -> (Vec<usize>, Vec<usize>) {
        let found = impulses(samples);
        let at = |loud: bool| {
            found
                .iter()
                .filter(|(_, height)| (*height > 0.9) == loud)
                .map(|&(frame, _)| frame)
                .collect()
        };
        (at(false), at(true))
    }

    /// Changing the master tempo used to re-place a track with its own tempo:
    /// the sequencer found its next step by master beats, which pile up at the
    /// old and the new tempo alike, so the track jumped to another step (and
    /// another place in its cell) whenever the tempo moved.
    #[test]
    fn a_track_with_its_own_tempo_does_not_notice_a_master_tempo_change() -> TestResult {
        for tempo_first in [false, true] {
            let mut sequencer = Sequencer::new(1_000, Tempo::new(60)?);
            let _ = sequencer.set_arrangement(mixed_arrangement(60)?);
            sequencer.play();
            // 10.5 seconds in: the own-tempo track (60 bpm) has played 10 strokes.
            let _ = render(&mut sequencer, 10_500);
            // What the app sends when the master tempo goes to 120.
            if tempo_first {
                sequencer.set_tempo(Tempo::new(120)?);
            }
            let _ = sequencer.set_arrangement(mixed_arrangement(120)?);
            if !tempo_first {
                sequencer.set_tempo(Tempo::new(120)?);
            }
            let (soft, loud) = split_by_track(&render(&mut sequencer, 3_000));
            // Still one stroke per second, on the seconds: 11, 12 and 13.
            assert_eq!(loud, [500, 1_500, 2_500], "tempo first: {tempo_first}");
            // The master track plays on in beats: 10.5 beats in, then a beat every half second.
            assert_eq!(
                soft,
                [250, 750, 1_250, 1_750, 2_250, 2_750],
                "tempo first: {tempo_first}"
            );
        }
        Ok(())
    }

    /// The same, for a tempo that is dragged: many changes in a row.
    #[test]
    fn dragging_the_master_tempo_leaves_an_own_tempo_track_on_the_clock() -> TestResult {
        let mut sequencer = Sequencer::new(1_000, Tempo::new(60)?);
        let _ = sequencer.set_arrangement(mixed_arrangement(60)?);
        sequencer.play();
        let mut loud_frames = Vec::new();
        let mut done = 0;
        for bpm in (60..=400_u16)
            .step_by(7)
            .chain((20..=400).rev().step_by(11))
        {
            let _ = sequencer.set_arrangement(mixed_arrangement(bpm)?);
            sequencer.set_tempo(Tempo::new(bpm)?);
            let (_, loud) = split_by_track(&render(&mut sequencer, 130));
            loud_frames.extend(loud.into_iter().map(|frame| frame + done));
            done += 130;
        }
        // One stroke per second of the clock, whatever the master did.
        let expected: Vec<usize> = (0..done).filter(|frame| frame % 1_000 == 0).collect();
        assert_eq!(loud_frames, expected);
        Ok(())
    }

    /// One own-tempo track of quarter notes under a master of 120 bpm, the way
    /// the app converts it: the step is in master beats.
    fn own_quarters(own_bpm: u16) -> Result<Arrangement, TestCaseError> {
        let (own, master) = (Tempo::new(own_bpm)?, Tempo::new(120)?);
        let step = StepDuration::QUARTER
            .at_tempo(own, master)
            .ok_or(TestCaseError::fail("overflow"))?;
        let arrangement = impulse_arrangement(pattern(vec![track("X", step)?]))?;
        Ok(arrangement.with_own_tempo_tracks(master, vec![Some(own)]))
    }

    /// A sequencer at 1 kHz (so a beat at 120 bpm is 500 frames) playing `arrangement`.
    fn kilohertz(arrangement: Arrangement) -> Result<Sequencer, TestCaseError> {
        let mut sequencer = Sequencer::new(1_000, Tempo::new(120)?);
        let _ = sequencer.set_arrangement(arrangement);
        sequencer.play();
        Ok(sequencer)
    }

    /// After a minute at an own tempo of 120 bpm, changing it used to put the
    /// track where "frames since Play" times the new tempo said, however far
    /// ahead of (or behind) its musical position that was.
    #[test]
    fn changing_an_own_tempo_keeps_the_musical_position() -> TestResult {
        // The tempo it changes to, and where the next three strokes then fall.
        let changes = [
            // Half a beat to go at 121 bpm: 247.9 frames, then 495.9 apart.
            (121, [248, 744, 1_240]),
            // Half a beat at 180 bpm: 166.7 frames, then 333.3 apart.
            (180, [167, 500, 833]),
            (60, [500, 1_500, 2_500]),
        ];
        for (bpm, strokes) in changes {
            let mut sequencer = kilohertz(own_quarters(120)?)?;
            // 120.5 beats in: the last stroke was beat 120, the next is beat 121.
            let before = render(&mut sequencer, 60_250);
            assert_eq!(frames_of(&before).last(), Some(&60_000));

            let _ = sequencer.set_arrangement(own_quarters(bpm)?);
            let after = frames_of(&render(&mut sequencer, 2_600));
            assert_eq!(after.get(..3), Some(&strokes[..]), "{bpm} bpm");
        }
        Ok(())
    }

    /// 1000 changes in a row, alternating between two tempos: every stroke
    /// lands on the frame an exact calculation gives, and playback never stops.
    #[test]
    fn a_thousand_own_tempo_changes_do_not_drift() -> TestResult {
        const RATE: u32 = 1_000;
        const SEGMENT: u64 = 97;
        let mut sequencer = Sequencer::new(RATE, Tempo::new(120)?);
        let _ = sequencer.set_arrangement(own_quarters(120)?);
        sequencer.play();

        let mut out = Vec::new();
        let mut expected = Vec::new();
        // The exact beat at which the current segment began, and its first frame.
        let (mut beat, mut frame) = (Beats::from_integer(0), 0_u64);
        let mut next_stroke = 0_u64;
        for change in 0..1_000_u16 {
            let bpm = if change % 2 == 0 { 120 } else { 121 };
            let _ = sequencer.set_arrangement(own_quarters(bpm)?);
            out.extend(render(&mut sequencer, usize::try_from(SEGMENT)?));

            let tempo = Tempo::new(bpm)?;
            let end = beat + Beats::new(SEGMENT * u64::from(bpm), 60 * u64::from(RATE));
            while Beats::from_integer(next_stroke) < end {
                let time = Beats::from_integer(next_stroke) - beat;
                let offset = frame_at(time, tempo, RATE).ok_or(TestCaseError::fail("overflow"))?;
                expected.push(usize::try_from(frame + offset)?);
                next_stroke += 1;
            }
            (beat, frame) = (end, frame + SEGMENT);
        }
        assert!(sequencer.is_playing());
        assert!(expected.len() > 150);
        assert_eq!(frames_of(&out), expected);
        Ok(())
    }

    #[test]
    fn changing_an_own_tempo_leaves_the_other_tracks_alone() -> TestResult {
        // A master track of quarters, and a silent track whose tempo changes.
        let arrangement = |own: Tempo| -> Result<Arrangement, TestCaseError> {
            let master = Tempo::new(120)?;
            let step = StepDuration::QUARTER
                .at_tempo(own, master)
                .ok_or(TestCaseError::fail("overflow"))?;
            let tracks = vec![track("x", StepDuration::QUARTER)?, track(".", step)?];
            Ok(impulse_arrangement(pattern(tracks))?
                .with_own_tempo_tracks(master, vec![None, Some(own)]))
        };
        let render_with = |changes: bool| -> Result<Vec<usize>, TestCaseError> {
            let mut sequencer = kilohertz(arrangement(Tempo::new(60)?)?)?;
            let mut out = Vec::new();
            for step in 0..20_u16 {
                if changes {
                    let _ = sequencer.set_arrangement(arrangement(Tempo::new(40 + 13 * step)?)?);
                }
                out.extend(render(&mut sequencer, 333));
            }
            Ok(frames_of(&out))
        };
        let plain = render_with(false)?;
        assert_eq!(plain.len(), 14);
        assert_eq!(render_with(true)?, plain);
        Ok(())
    }

    #[test]
    fn a_track_keeps_its_position_when_it_gets_or_loses_its_own_tempo() -> TestResult {
        let quarter = StepDuration::QUARTER;
        let master = |own: Option<u16>| -> Result<Arrangement, TestCaseError> {
            let tempo = Tempo::new(120)?;
            let (step, own) = match own {
                Some(bpm) => {
                    let own = Tempo::new(bpm)?;
                    (quarter.at_tempo(own, tempo), Some(own))
                }
                None => (Some(quarter), None),
            };
            let step = step.ok_or(TestCaseError::fail("overflow"))?;
            let arrangement = impulse_arrangement(pattern(vec![track("X", step)?]))?;
            Ok(arrangement.with_own_tempo_tracks(tempo, vec![own]))
        };
        let mut sequencer = kilohertz(master(None)?)?;
        // 2.5 beats in at 120 bpm: strokes at 0, 500, 1000 and 1500 are done.
        assert_eq!(frames_of(&render(&mut sequencer, 1_250)).len(), 3);

        // Own tempo 60: half a beat to the next stroke, which takes 500 frames.
        let _ = sequencer.set_arrangement(master(Some(60))?);
        let own = frames_of(&render(&mut sequencer, 2_000));
        assert_eq!(own, [500, 1_500]);

        // Back to the master: the track rejoins the master beat. The master
        // is at beat 6.5 by now (4.5 beats at its tempo plus the 2 elapsed),
        // so the next stroke is half a beat, 250 frames, away.
        let _ = sequencer.set_arrangement(master(None)?);
        let rejoined = frames_of(&render(&mut sequencer, 1_000));
        assert_eq!(rejoined, [250, 750]);
        Ok(())
    }

    #[test]
    fn an_own_tempo_position_that_cannot_be_placed_exactly_stops_playback() -> TestResult {
        let mut sequencer = kilohertz(own_quarters(120)?)?;
        // The own clock has run for longer than its position can be worked out.
        sequencer.elapsed = u64::MAX - 10;
        let _ = sequencer.set_arrangement(own_quarters(121)?);
        assert!(!sequencer.is_playing());
        Ok(())
    }

    #[test]
    fn an_own_tempo_step_that_cannot_be_converted_back_plays_nothing() -> TestResult {
        let (own, master) = (Tempo::new(20)?, Tempo::new(400)?);
        // 2^62 master beats a step: times the own tempo, it overflows.
        let huge = StepDuration::new(1 << 62, 1)?;
        let arrangement = impulse_arrangement(pattern(vec![track("X", huge)?]))?
            .with_own_tempo_tracks(master, vec![Some(own)]);
        let mut sequencer = kilohertz(arrangement)?;
        assert_eq!(
            frames_of(&render(&mut sequencer, 5_000)),
            Vec::<usize>::new()
        );
        Ok(())
    }

    /// The first stroke of the reference runs below falls at 4,973.68 frames,
    /// which rounds to 4,974: the very frame a change after 4,974 frames
    /// starts. The stroke is less than half a frame before the change point
    /// in exact time, and used to be dropped.
    fn sixteenths() -> Result<Arrangement, TestCaseError> {
        impulse_arrangement(pattern(vec![track("X", StepDuration::SIXTEENTH)?]))
    }

    fn reference_frames(frames: usize) -> Result<Vec<usize>, TestCaseError> {
        let mut sequencer = Sequencer::new(44_100, Tempo::new(133)?);
        let _ = sequencer.set_arrangement(sixteenths()?);
        sequencer.play();
        Ok(frames_of(&render(&mut sequencer, frames)))
    }

    #[test]
    fn a_stroke_just_before_a_tempo_change_is_not_dropped() -> TestResult {
        let reference = reference_frames(20_000)?;
        assert_eq!(reference.get(..3), Some(&[0, 4_974, 9_947][..]));

        let mut sequencer = Sequencer::new(44_100, Tempo::new(133)?);
        let _ = sequencer.set_arrangement(sixteenths()?);
        sequencer.play();
        let mut out = render(&mut sequencer, 4_974);
        sequencer.set_tempo(Tempo::new(133)?);
        // Twice in a row: the carried stroke is still only played once.
        sequencer.set_tempo(Tempo::new(133)?);
        out.extend(render(&mut sequencer, 20_000 - 4_974));
        assert_eq!(frames_of(&out), reference);
        Ok(())
    }

    #[test]
    fn a_stroke_just_before_an_arrangement_change_is_not_dropped() -> TestResult {
        let mut sequencer = Sequencer::new(44_100, Tempo::new(133)?);
        let _ = sequencer.set_arrangement(sixteenths()?);
        sequencer.play();
        let mut out = render(&mut sequencer, 4_974);
        let _ = sequencer.set_arrangement(sixteenths()?);
        out.extend(render(&mut sequencer, 20_000 - 4_974));
        assert_eq!(frames_of(&out), reference_frames(20_000)?);
        Ok(())
    }

    #[test]
    fn a_stroke_just_before_an_own_tempo_change_is_not_dropped() -> TestResult {
        let own = |bpm: u16| -> Result<Arrangement, TestCaseError> {
            let (own, master) = (Tempo::new(bpm)?, Tempo::new(133)?);
            let step = StepDuration::SIXTEENTH
                .at_tempo(own, master)
                .ok_or(TestCaseError::fail("overflow"))?;
            let arrangement = impulse_arrangement(pattern(vec![track("X", step)?]))?;
            Ok(arrangement.with_own_tempo_tracks(master, vec![Some(own)]))
        };
        let mut sequencer = Sequencer::new(44_100, Tempo::new(133)?);
        let _ = sequencer.set_arrangement(own(133)?);
        sequencer.play();
        let mut out = render(&mut sequencer, 4_974);
        // The tempo does not change, so the strokes must not either.
        let _ = sequencer.set_arrangement(own(133)?);
        out.extend(render(&mut sequencer, 20_000 - 4_974));
        assert_eq!(frames_of(&out), reference_frames(20_000)?);
        Ok(())
    }

    /// One of the things that can happen to a running sequencer.
    #[derive(Debug, Clone)]
    enum Action {
        Play,
        Stop,
        Tempo(u16),
        /// A new arrangement: per track a cell, strokes, beats, an optional own tempo.
        Swap(Vec<(String, u64, u64, Option<u16>)>),
        Render(usize),
    }

    fn action() -> impl Strategy<Value = Action> {
        let cell = prop::collection::vec(prop::sample::select(vec!['.', 'g', 'x', 'X']), 1..=32)
            .prop_map(|chars| chars.into_iter().collect::<String>());
        let track = (cell, 1..=32_u64, 1..=32_u64, prop::option::of(20..=400_u16));
        prop_oneof![
            Just(Action::Play),
            Just(Action::Stop),
            (20..=400_u16).prop_map(Action::Tempo),
            prop::collection::vec(track, 0..=MAX_TRACKS + 2).prop_map(Action::Swap),
            (1..5_000_usize).prop_map(Action::Render),
        ]
    }

    /// The arrangement the app would build for `master`: own-tempo steps converted and flagged.
    fn app_arrangement(
        spec: &[(String, u64, u64, Option<u16>)],
        master: Tempo,
    ) -> Result<Arrangement, TestCaseError> {
        let mut tracks = Vec::new();
        let mut own_flags = Vec::new();
        for (text, strokes, beats, own) in spec {
            let plain = StepDuration::tuplet(*strokes, *beats)?;
            let step = match own {
                Some(bpm) => plain
                    .at_tempo(Tempo::new(*bpm)?, master)
                    .ok_or(TestCaseError::fail("overflow"))?,
                None => plain,
            };
            tracks.push(track(text, step)?);
            own_flags.push(own.map(Tempo::new).transpose()?);
        }
        Ok(impulse_arrangement(pattern(tracks))?.with_own_tempo_tracks(master, own_flags))
    }

    proptest! {
        /// Nothing the UI can send, in any order, panics or makes a sample that is not finite.
        #[test]
        fn random_commands_never_panic_and_stay_finite(
            actions in prop::collection::vec(action(), 1..30),
            rate in prop_oneof![Just(8_000_u32), Just(44_100), Just(48_000), Just(192_000)],
        ) {
            let mut master = Tempo::new(100)?;
            let mut sequencer = Sequencer::new(rate, master);
            for action in actions {
                match action {
                    Action::Play => sequencer.play(),
                    Action::Stop => sequencer.stop(),
                    Action::Tempo(bpm) => {
                        master = Tempo::new(bpm)?;
                        sequencer.set_tempo(master);
                    }
                    Action::Swap(spec) => {
                        let arrangement = app_arrangement(&spec, master)?;
                        let _ = sequencer.set_arrangement(arrangement);
                    }
                    Action::Render(frames) => {
                        let out = render(&mut sequencer, frames);
                        prop_assert!(out.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
                        prop_assert!(sequencer.position_beats_f64().is_finite());
                        prop_assert!(sequencer.elapsed_seconds_f64().is_finite());
                    }
                }
            }
        }

        /// A track with its own tempo plays exactly where its own clock says,
        /// however the master tempo is changed in between: no stroke is
        /// dropped, doubled or moved.
        #[test]
        fn own_tempo_strokes_sit_on_their_own_clock(
            own_bpm in 20..=400_u16,
            strokes in 1..=32_u64,
            beats in 1..=32_u64,
            rate in prop_oneof![Just(8_000_u32), Just(44_100), Just(48_000)],
            changes in prop::collection::vec((1..3_000_usize, 20..=400_u16), 0..6),
        ) {
            let plain = StepDuration::tuplet(strokes, beats)?;
            let own = Tempo::new(own_bpm)?;
            let spec = [("X".to_owned(), strokes, beats, Some(own_bpm))];
            let mut master = Tempo::new(120)?;
            let mut sequencer = Sequencer::new(rate, master);
            let _ = sequencer.set_arrangement(app_arrangement(&spec, master)?);
            sequencer.play();
            let mut out = Vec::new();
            for (frames, bpm) in &changes {
                out.extend(render(&mut sequencer, *frames));
                master = Tempo::new(*bpm)?;
                let _ = sequencer.set_arrangement(app_arrangement(&spec, master)?);
                sequencer.set_tempo(master);
            }
            out.extend(render(&mut sequencer, 3_000));
            let mut expected = BTreeSet::new();
            for k in 0..u64::try_from(out.len())? {
                let time = plain.beats() * Beats::from_integer(k);
                let frame = frame_at(time, own, rate).ok_or(TestCaseError::fail("overflow"))?;
                if frame >= u64::try_from(out.len())? {
                    break;
                }
                expected.insert(usize::try_from(frame)?);
            }
            let actual: BTreeSet<usize> = frames_of(&out).into_iter().collect();
            prop_assert_eq!(actual, expected);
        }
    }
}
