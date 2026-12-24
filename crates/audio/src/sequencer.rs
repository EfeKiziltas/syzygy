use std::mem;
use std::sync::Arc;

use num_traits::{CheckedAdd, CheckedSub, ToPrimitive};
use syzygy_engine::{Beats, Step, StepDuration, Tempo, frame_at};

use crate::arrangement::Arrangement;
use crate::strip::{ChannelStrip, StripSettings};
use crate::synth::gain;

/// How many tracks play at once; further tracks are ignored.
pub const MAX_TRACKS: usize = 16;

/// How many sounds can ring at once before one is cut off.
const MAX_VOICES: usize = 64;

/// How many stolen sounds can fade out at once; a further one is cut off.
const MAX_FADING: usize = 8;

/// How long a stolen sound takes to fade out, in thousandths of a second.
const FADE_MILLIS: u32 = 3;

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
    /// How hard the stroke was: which of the track's sounds this is.
    step: Step,
    /// How many samples of the sound have been played; also its age.
    position: usize,
    gain: f32,
    /// How many frames of its fade-out are left; only the voices in the
    /// fading pool use it.
    fade_left: u16,
}

impl Voice {
    const IDLE: Self = Self {
        active: false,
        track: 0,
        step: Step::Rest,
        position: 0,
        gain: 0.0,
        fade_left: 0,
    };
}

/// Where each track slot of a new arrangement was in the one it replaces.
type Sources = [Option<usize>; MAX_TRACKS];

/// For every track of `new`, the slot of the track of `old` with the same name.
fn sources(old: &Arrangement, new: &Arrangement) -> Sources {
    let known = old.pattern().tracks.len().min(MAX_TRACKS);
    let tracks = new.pattern().tracks.len();
    std::array::from_fn(|index| {
        if index >= tracks {
            return None;
        }
        let id = new.track_id(index);
        (0..known).find(|&before| old.track_id(before) == id)
    })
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
    /// Sounds that were cut off to make room, fading out. Mixed after `voices`.
    fading: [Voice; MAX_FADING],
    /// How long a stolen sound fades out, in frames; 0 cuts it off at once.
    fade_frames: u16,
    /// The volume and equalizer of each track slot.
    strips: [ChannelStrip; MAX_TRACKS],
    /// Where the voices of a track with an active strip are mixed before
    /// that strip, one block per track slot.
    buses: [[f32; RENDER_CHUNK]; MAX_TRACKS],
    /// The frame of every stroke that took the voice of a sound that was ringing.
    #[cfg(test)]
    steals: Vec<u64>,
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
            fading: [Voice::IDLE; MAX_FADING],
            fade_frames: u16::try_from(clock.sample_rate / 1000 * FADE_MILLIS).unwrap_or(u16::MAX),
            strips: std::array::from_fn(|_| ChannelStrip::new(sample_rate)),
            buses: [[0.0; RENDER_CHUNK]; MAX_TRACKS],
            #[cfg(test)]
            steals: Vec::new(),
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
    /// Tracks are matched by their [`TrackId`](crate::TrackId), not by position: a track that
    /// is still there keeps its strip, its clock and its ringing sounds even
    /// when tracks above it were removed. A track keeps its place when its own
    /// tempo, its step or its cell changes: only its speed changes. A track
    /// that gets an own tempo starts at the master position; a track that
    /// loses it rejoins the master beat, so that tracks following the master
    /// stay aligned with each other.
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
        let sources = sources(&old, &self.arrangement);
        self.carry_strips(&old, &sources);
        self.carry_voices(&old, &sources);
        if self.playing {
            self.place_lanes(&old, &sources);
        }
        old
    }

    /// Gives each track of the new arrangement the strip of the track it was.
    fn carry_strips(&mut self, old: &Arrangement, sources: &Sources) {
        let before = self.strips.clone();
        let known = old.pattern().tracks.len();
        let tracks = self.arrangement.pattern().tracks.len();
        let rate = self.clock.sample_rate;
        for (index, strip) in self.strips.iter_mut().enumerate() {
            let settings = self.arrangement.strip(index);
            let source = sources.get(index).copied().flatten();
            if let Some(previous) = source.and_then(|before_index| before.get(before_index)) {
                strip.clone_from(previous);
                strip.set(settings);
            } else if index < tracks {
                // A new track starts clean, at its volume, with no slide.
                *strip = ChannelStrip::new(rate);
                strip.snap(settings);
            } else if index < known {
                strip.set(settings);
            } else {
                strip.snap(settings);
            }
        }
    }

    /// Keeps the sounds that still play the same buffer, on the slot their track has now.
    fn carry_voices(&mut self, old: &Arrangement, sources: &Sources) {
        let voices = self.voices.iter_mut().chain(&mut self.fading);
        for voice in voices.filter(|voice| voice.active) {
            let now = sources
                .iter()
                .position(|source| *source == Some(voice.track));
            let unchanged = now.is_some_and(|slot| {
                old.sound(voice.track)
                    .zip(self.arrangement.sound(slot))
                    .is_some_and(|(before, after)| {
                        Arc::ptr_eq(before.of(voice.step), after.of(voice.step))
                    })
            });
            match now {
                Some(slot) if unchanged => voice.track = slot,
                _ => voice.active = false,
            }
        }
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

    /// The position in beats as a float.
    ///
    /// For display only. Floats are never used for scheduling, because their
    /// rounding errors would pile up; see [`position`](Self::position).
    #[must_use]
    pub fn position_beats_f64(&self) -> f64 {
        self.position().to_f64().unwrap_or(0.0)
    }

    /// The position of one track on its own clock, in its own beats, as a float.
    ///
    /// For a track that follows the master tempo this is the master
    /// position. A track with its own tempo keeps its place across a change of
    /// its tempo, and so does this. For display only. Past [`MAX_TRACKS`] there
    /// is no such track and the master position is given.
    #[must_use]
    pub fn track_position_beats_f64(&self, track: usize) -> f64 {
        self.lanes.get(track).map_or_else(
            || self.position_beats_f64(),
            |lane| {
                lane.clock
                    .position_after(self.elapsed.saturating_sub(lane.base))
                    .and_then(|position| position.to_f64())
                    .unwrap_or(0.0)
            },
        )
    }

    /// Whether strokes are currently being scheduled.
    #[must_use]
    pub const fn is_playing(&self) -> bool {
        self.playing
    }

    /// Fills `out` with mono audio, replacing what was in it, and advances time by its length.
    pub fn render(&mut self, out: &mut [f32]) {
        // No more at a time than a track's bus holds.
        for chunk in out.chunks_mut(RENDER_CHUNK) {
            self.render_chunk(chunk);
        }
    }

    /// Renders one block of at most [`RENDER_CHUNK`] frames.
    ///
    /// The block is mixed in runs, each of which ends where the next step of
    /// a track is due, and a stroke starts its voice at the head of a run. So
    /// a sound that has to make room rings up to the very frame of the stroke
    /// that takes its voice, a sound that ends before that frame has freed
    /// its voice by then, and the audio does not depend on how the output is
    /// cut into blocks.
    fn render_chunk(&mut self, out: &mut [f32]) {
        out.fill(0.0);
        let mut rest = out;
        while self.playing && !rest.is_empty() {
            self.schedule(self.elapsed);
            // At least one frame, so that every turn moves on.
            let run = self.frames_until_step(rest.len()).max(1);
            let frames = u64::try_from(run).unwrap_or(u64::MAX);
            let ends = (
                self.frames.checked_add(frames),
                self.elapsed.checked_add(frames),
            );
            let (Some(block_end), Some(played_end)) = ends else {
                self.playing = false;
                break;
            };
            self.frames = block_end;
            self.elapsed = played_end;
            let (now, later) = mem::take(&mut rest)
                .split_at_mut_checked(run)
                .unwrap_or_default();
            // No clipping here: the mix may pass full scale, because the
            // master volume comes after this and the limiter closes the chain.
            self.mix(now);
            rest = later;
        }
        // Not playing: what is still ringing rings out.
        if !rest.is_empty() {
            self.mix(rest);
        }
    }

    /// How many of the next `frames` frames pass before the next step of any
    /// track is due: `frames` if none is due that soon.
    fn frames_until_step(&self, frames: usize) -> usize {
        let tracks = self.arrangement.pattern().tracks.iter();
        tracks
            .zip(&self.lanes)
            .filter_map(|(_, lane)| {
                let due = lane.base.saturating_add(lane.next_frame?);
                usize::try_from(due.saturating_sub(self.elapsed)).ok()
            })
            .min()
            .map_or(frames, |wait| wait.min(frames))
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
    /// `old` is the arrangement that was replaced. The lane of a track is the
    /// one of the track with the same name in it (`sources`), wherever that was.
    fn place_lanes(&mut self, old: &Arrangement, sources: &Sources) {
        let (master, now) = (self.clock, self.elapsed);
        let before = self.lanes;
        let mut fits = true;
        let tracks = self.arrangement.pattern().tracks.iter();
        for (index, (track, lane)) in tracks.zip(&mut self.lanes).enumerate() {
            let source = sources.get(index).copied().flatten();
            *lane = source
                .and_then(|slot| before.get(slot))
                .copied()
                .unwrap_or_else(|| Lane::idle(master));
            // Whether the track had its own tempo, if it was there.
            let was_own = source.map(|slot| old.own_tempo(slot).is_some());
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

    /// Starts a voice for every stroke that is due at the frame `now`,
    /// counted since playback began, or was due before it.
    fn schedule(&mut self, now: u64) {
        let tracks = self.arrangement.pattern().tracks.iter();
        for (index, (track, lane)) in tracks.zip(&mut self.lanes).enumerate() {
            let now_in_lane = now.saturating_sub(lane.base);
            while lane.next_frame.is_some_and(|frame| frame <= now_in_lane) {
                let step = track.cell.step_at(lane.next_index);
                // A silenced track starts nothing, so it takes no voice from
                // the sounds that can be heard.
                let silenced = self.strips.get(index).is_some_and(ChannelStrip::is_silent);
                if step.is_sounding() && !silenced {
                    let stolen = start_voice(&mut self.voices, index, step);
                    if let Some(stolen) = stolen {
                        fade_out(&mut self.fading, stolen, self.fade_frames);
                        #[cfg(test)]
                        self.steals.push(now);
                    }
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
                let sound = sound_of(&self.arrangement, voice);
                add_voice(voice, sound, out);
            }
            for voice in self.fading.iter_mut().filter(|voice| voice.active) {
                let sound = sound_of(&self.arrangement, voice);
                add_fading_voice(voice, sound, out, self.fade_frames);
            }
        } else {
            self.mix_through_strips(out);
        }
    }

    /// [`mix`](Self::mix) when at least one strip has something to do.
    fn mix_through_strips(&mut self, out: &mut [f32]) {
        let frames = out.len();
        let mut direct = [true; MAX_TRACKS];
        // Whether a track's bus has anything to do in this block.
        let mut live = [false; MAX_TRACKS];
        let mut sounding = [false; MAX_TRACKS];
        for voice in self.voices.iter().chain(&self.fading).filter(|v| v.active) {
            for flag in sounding.iter_mut().skip(voice.track).take(1) {
                *flag = true;
            }
        }
        let tracks = self.strips.iter().zip(&mut self.buses);
        for (((strip, bus), direct), (live, sounding)) in
            tracks.zip(&mut direct).zip(live.iter_mut().zip(sounding))
        {
            *direct = strip.is_bypassed();
            // A strip with no sound going in and no tail left to ring out
            // would only write zeros: it costs nothing.
            *live = !*direct && (sounding || !strip.is_idle());
            if *live {
                bus.get_mut(..frames).unwrap_or_default().fill(0.0);
            }
        }
        let fade_frames = self.fade_frames;
        let pools = [
            (&mut self.voices[..], 0),
            (&mut self.fading[..], fade_frames),
        ];
        for (voices, fade_len) in pools {
            for voice in voices.iter_mut().filter(|voice| voice.active) {
                let sound = sound_of(&self.arrangement, voice);
                let is_direct = direct.get(voice.track).copied().unwrap_or(true);
                let target = match self.buses.get_mut(voice.track) {
                    Some(bus) if !is_direct => bus.get_mut(..frames).unwrap_or_default(),
                    _ => &mut *out,
                };
                if fade_len == 0 {
                    add_voice(voice, sound, target);
                } else {
                    add_fading_voice(voice, sound, target, fade_len);
                }
            }
        }
        for ((strip, bus), live) in self.strips.iter_mut().zip(&mut self.buses).zip(live) {
            if live {
                let bus = bus.get_mut(..frames).unwrap_or_default();
                strip.process(bus);
                for (slot, sample) in out.iter_mut().zip(bus.iter()) {
                    *slot += sample;
                }
            }
        }
    }
}

/// The samples that `voice` plays; empty if its track has none.
fn sound_of<'a>(arrangement: &'a Arrangement, voice: &Voice) -> &'a [f32] {
    arrangement
        .sound(voice.track)
        .map_or(&[][..], |sounds| sounds.of(voice.step))
}

/// Adds the rest of `sound` that `voice` has not played to `target`, and moves the voice on.
fn add_voice(voice: &mut Voice, sound: &[f32], target: &mut [f32]) {
    let heard = sound.get(voice.position..).unwrap_or_default();
    // Count first, add second: a loop whose body only touches the two
    // slices (no counter to bump) is one the compiler turns into SIMD
    // code, whatever the build profile inlines around it.
    let played = target.len().min(heard.len());
    let gain = voice.gain;
    for (slot, sample) in target.iter_mut().zip(heard) {
        *slot += sample * gain;
    }
    voice.position += played;
    voice.active = voice.position < sound.len();
}

/// Like [`add_voice`] for a sound that is fading out over `fade_len` frames:
/// its volume falls in a straight line to nothing over the frames it has left.
fn add_fading_voice(voice: &mut Voice, sound: &[f32], target: &mut [f32], fade_len: u16) {
    let heard = sound.get(voice.position..).unwrap_or_default();
    let length = f32::from(fade_len);
    let mut played = 0;
    for (slot, sample) in target.iter_mut().zip(heard) {
        if voice.fade_left == 0 {
            break;
        }
        *slot += sample * voice.gain * (f32::from(voice.fade_left) / length);
        voice.fade_left -= 1;
        played += 1;
    }
    voice.position += played;
    voice.active = voice.fade_left > 0 && voice.position < sound.len();
}

/// Starts the sound of a stroke in a free voice, or takes one over.
///
/// When every voice is busy, the sound that goes is the oldest one of the
/// track that holds the most voices (the oldest overall among tracks tied for
/// that), so a dense track pays for its own strokes and one long cymbal is
/// not sacrificed to it. The work is bounded by the size of the pool.
///
/// Returns the sound that was taken over, if it was still ringing, so it can
/// fade out instead of stopping with a click.
fn start_voice(voices: &mut [Voice], track: usize, step: Step) -> Option<Voice> {
    let any_free = voices.iter().any(|voice| !voice.active);
    let slot = if any_free {
        voices.iter_mut().find(|voice| !voice.active)
    } else {
        let mut held = [0_usize; MAX_TRACKS];
        for voice in voices.iter() {
            for count in held.iter_mut().skip(voice.track).take(1) {
                *count += 1;
            }
        }
        let most = held.iter().copied().max().unwrap_or(0);
        voices
            .iter_mut()
            .filter(|voice| held.get(voice.track).is_some_and(|&count| count == most))
            .max_by_key(|voice| voice.position)
    };
    // A pool that is not empty always has a slot; a pool with none starts
    // the sound in a stand-in voice that is thrown away.
    let mut stand_in = Voice::IDLE;
    let slot = slot.unwrap_or(&mut stand_in);
    // A sound that has not made a sound yet has nothing to fade.
    let stolen = (slot.active && slot.position > 0).then_some(*slot);
    *slot = Voice {
        active: true,
        track,
        step,
        gain: gain(step),
        ..Voice::IDLE
    };
    stolen
}

/// Lets a sound that lost its voice fade out in a spare slot, if there is one
/// (otherwise it is cut off, as it would be without a fade).
fn fade_out(fading: &mut [Voice], stolen: Voice, frames: u16) {
    if frames == 0 {
        return;
    }
    if let Some(slot) = fading.iter_mut().find(|voice| !voice.active) {
        *slot = Voice {
            fade_left: frames,
            ..stolen
        };
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use std::collections::BTreeSet;
    use syzygy_engine::{Cell, Instrument, Pattern, StepDuration, Track};

    use super::*;
    use crate::arrangement::TrackId;
    use crate::eq::{EqSettings, Equalizer};
    use crate::sound::{Sound, SoundSet};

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
            part: Instrument::Kick.into(),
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

        // Both tracks hit together on beat 0 and beat 4; the sum is not clipped.
        assert_all_close(
            &[sample_at(&out, 0), sample_at(&out, 96_000)],
            &[2.0, 2.0],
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

    /// One quarter-note track that plays `sounds`.
    fn playing(sounds: SoundSet, notation: &str) -> Result<Sequencer, TestCaseError> {
        let pattern = pattern(vec![track(notation, StepDuration::QUARTER)?]);
        let mut sequencer = Sequencer::new(48_000, Tempo::new(120)?);
        let _ = sequencer.set_arrangement(Arrangement::new(pattern, vec![sounds])?);
        sequencer.play();
        Ok(sequencer)
    }

    #[test]
    fn each_strength_plays_its_own_sound() -> TestResult {
        // The click is one frame later in each harder sound, to tell them apart.
        let sounds = SoundSet::new(
            sound(vec![1.0]),
            sound(vec![0.0, 1.0]),
            sound(vec![0.0, 0.0, 1.0]),
        );
        let mut sequencer = playing(sounds, "gxX.")?;
        // A quarter note lasts 24,000 frames.
        assert_eq!(
            impulses(&render(&mut sequencer, 96_000)),
            [
                (0, gain(Step::Ghost)),
                (24_001, gain(Step::Stroke)),
                (48_002, gain(Step::Accent)),
            ]
        );
        Ok(())
    }

    #[test]
    fn only_a_voice_whose_own_sound_changed_stops_at_a_swap() -> TestResult {
        let [ghost, stroke, accent] = [(); 3].map(|()| sound(vec![1.0; 4]));
        let before = SoundSet::new(ghost, stroke.clone(), accent.clone());
        // Only the ghost stroke has another buffer.
        let after = SoundSet::new(sound(vec![1.0; 4]), stroke, accent);
        for (notation, rest) in [("X.", [gain(Step::Accent); 2]), ("g.", [0.0; 2])] {
            let mut sequencer = playing(before.clone(), notation)?;
            let _ = render(&mut sequencer, 2);
            let silent = pattern(vec![track(".", StepDuration::QUARTER)?]);
            let _ = sequencer.set_arrangement(Arrangement::new(silent, vec![after.clone()])?);
            assert_eq!(render(&mut sequencer, 2), rest, "{notation}");
        }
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
                        prop_assert!(out.iter().all(|s| s.is_finite()));
                        prop_assert!(sequencer.position_beats_f64().is_finite());
                        prop_assert!(sequencer.track_position_beats_f64(0).is_finite());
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

    /// The arrangement of tracks that each have a name, a text, and maybe an
    /// own tempo, the way the app builds one for `master`.
    fn named(
        master: u16,
        tracks: &[(u64, &str, Option<Tempo>)],
    ) -> Result<Arrangement, TestCaseError> {
        let master = Tempo::new(master)?;
        let mut built = Vec::new();
        for (_, text, own) in tracks {
            let step = match own {
                Some(own) => StepDuration::QUARTER
                    .at_tempo(*own, master)
                    .ok_or(TestCaseError::fail("overflow"))?,
                None => StepDuration::QUARTER,
            };
            built.push(track(text, step)?);
        }
        let ids = tracks.iter().map(|(id, ..)| TrackId(*id)).collect();
        let own = tracks.iter().map(|(.., own)| *own).collect();
        Ok(impulse_arrangement(pattern(built))?
            .with_track_ids(ids)
            .with_own_tempo_tracks(master, own))
    }

    #[test]
    fn removing_a_track_above_an_own_tempo_track_leaves_its_clock_alone() -> TestResult {
        let own = Some(Tempo::new(60)?);
        let mut sequencer = Sequencer::new(1_000, Tempo::new(120)?);
        let before = named(120, &[(1, "x", None), (2, "x", None), (3, "X", own)])?;
        let _ = sequencer.set_arrangement(before);
        sequencer.play();
        // 10.5 seconds in: the own-tempo track (60 bpm) has played 10 strokes
        // and is at beat 10.5, while the master (120 bpm) is at beat 21.
        let _ = render(&mut sequencer, 10_500);
        assert!((sequencer.track_position_beats_f64(2) - 10.5).abs() < 1e-9);

        // The second track is removed: the own-tempo track is now the second.
        let after = named(120, &[(1, "x", None), (3, "X", own)])?;
        let _ = sequencer.set_arrangement(after);
        let (_, loud) = split_by_track(&render(&mut sequencer, 2_000));
        assert_eq!(loud, [500, 1_500]);
        assert!((sequencer.track_position_beats_f64(1) - 12.5).abs() < 1e-9);
        Ok(())
    }

    /// What a track is in a test of reordering: its name, cell, own tempo and volume.
    type Spec = (u64, &'static str, Option<Tempo>, f32);

    /// The arrangement of the tracks `order` picks from `specs`, as the app
    /// builds it: each track keeps its name and its volume.
    fn in_order(specs: &[Spec], order: &[usize]) -> Result<Arrangement, TestCaseError> {
        let picked: Vec<Spec> = order
            .iter()
            .filter_map(|&at| specs.get(at))
            .copied()
            .collect();
        let tracks: Vec<_> = picked
            .iter()
            .map(|&(id, text, own, _)| (id, text, own))
            .collect();
        let strips = picked
            .iter()
            .map(|&(.., gain)| StripSettings::new(gain, EqSettings::FLAT))
            .collect();
        Ok(named(120, &tracks)?.with_strips(strips))
    }

    #[test]
    fn reordering_the_tracks_keeps_every_clock_stroke_and_volume_with_its_track() -> TestResult {
        let specs: [Spec; 3] = [
            (1, "X.x", None, 1.0),
            (2, "Xx.", Some(Tempo::new(60)?), 0.5),
            (3, "x.X.", Some(Tempo::new(180)?), 0.25),
        ];
        let play = |order: &[usize]| -> Result<Sequencer, TestCaseError> {
            let mut sequencer = Sequencer::new(1_000, Tempo::new(120)?);
            let _ = sequencer.set_arrangement(in_order(&specs, order)?);
            sequencer.play();
            let _ = render(&mut sequencer, 2_300);
            Ok(sequencer)
        };
        let mut steady = play(&[0, 1, 2])?;
        let mut moved = play(&[0, 1, 2])?;
        let before = [0, 1, 2].map(|at| moved.track_position_beats_f64(at));
        // The tracks run at three speeds, so a clock in the wrong place shows.
        let [first, second, third] = before;
        assert!((first - second).abs() > 0.5 && (second - third).abs() > 0.5);

        // The last track goes to the top, and the other two move down.
        let order = [2, 0, 1];
        let _ = moved.set_arrangement(in_order(&specs, &order)?);
        for (slot, &was) in order.iter().enumerate() {
            let now = moved.track_position_beats_f64(slot);
            let then = before
                .get(was)
                .ok_or(TestCaseError::fail("no such track"))?;
            assert!(
                (now - then).abs() < 1e-9,
                "slot {slot}: {now} for the track that was at {was}"
            );
        }
        // And everything heard from then on is what it would have been with no reorder.
        let (kept, reordered) = (render(&mut steady, 6_000), render(&mut moved, 6_000));
        assert!(impulses(&kept).len() > 6);
        for (frame, (a, b)) in kept.iter().zip(&reordered).enumerate() {
            assert!((a - b).abs() < 1e-6, "frame {frame}: {a} against {b}");
        }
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
    fn a_new_track_starts_at_its_volume_and_the_others_are_not_disturbed() -> TestResult {
        let long = sound(vec![0.1; 100_000]);
        let both = |gains: &[f32], ids: &[u64]| -> Result<Arrangement, TestCaseError> {
            let mut tracks = Vec::new();
            for _ in ids {
                tracks.push((track("X", StepDuration::QUARTER)?, Arc::clone(&long)));
            }
            let strips = gains
                .iter()
                .map(|&gain| StripSettings::new(gain, EqSettings::FLAT))
                .collect();
            Ok(Arrangement::from_tracks(tracks)?
                .with_track_ids(ids.iter().map(|&id| TrackId(id)).collect())
                .with_strips(strips))
        };
        let mut sequencer = Sequencer::new(1_000, Tempo::new(120)?);
        let _ = sequencer.set_arrangement(both(&[0.5], &[1])?);
        sequencer.play();
        let _ = render(&mut sequencer, 10);
        // A second track is added, and sounds at once at its 0.25.
        let _ = sequencer.set_arrangement(both(&[0.5, 0.25], &[1, 2])?);
        let out = render(&mut sequencer, 100);
        // The new track's first stroke is on the next quarter, so only the old voice sounds.
        assert!(out.iter().all(|sample| (sample - 0.05).abs() < 1e-6));
        Ok(())
    }

    #[test]
    fn the_position_of_a_track_follows_its_own_tempo() -> TestResult {
        let own = Tempo::new(60)?;
        let mut sequencer = Sequencer::new(1_000, Tempo::new(120)?);
        let _ = sequencer.set_arrangement(named(120, &[(1, "x", None), (2, "X", Some(own))])?);
        sequencer.play();
        let _ = render(&mut sequencer, 1_000);
        assert!((sequencer.track_position_beats_f64(0) - 2.0).abs() < 1e-9);
        assert!((sequencer.track_position_beats_f64(1) - 1.0).abs() < 1e-9);

        // The own tempo doubles: the position carries on from where it was.
        let faster = Tempo::new(120)?;
        let _ = sequencer.set_arrangement(named(120, &[(1, "x", None), (2, "X", Some(faster))])?);
        assert!((sequencer.track_position_beats_f64(1) - 1.0).abs() < 1e-9);
        let _ = render(&mut sequencer, 500);
        assert!((sequencer.track_position_beats_f64(1) - 2.0).abs() < 1e-9);
        // A track that does not exist is at the master position.
        assert!(
            (sequencer.track_position_beats_f64(MAX_TRACKS) - sequencer.position_beats_f64()).abs()
                < 1e-9
        );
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

    /// Renders `frames` frames in buffers of `buffer` frames, as an audio device asks for them.
    fn render_in_buffers(sequencer: &mut Sequencer, frames: usize, buffer: usize) -> Vec<f32> {
        let mut out = vec![0.0; frames];
        for part in out.chunks_mut(buffer) {
            sequencer.render(part);
        }
        out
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
        let stolen = start_voice(&mut voices, 2, Step::Accent);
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
        let stolen = start_voice(&mut voices, 3, Step::Accent);
        assert_eq!(stolen.map(|v| (v.track, v.position)), Some((1, 800)));
    }

    #[test]
    fn a_free_voice_is_used_before_any_is_taken() {
        let mut voices = [voice(0, 500), Voice::IDLE, voice(0, 300)];
        assert!(start_voice(&mut voices, 1, Step::Accent).is_none());
        assert_eq!(voices.map(|v| v.active), [true; 3]);
        assert_eq!(voices.map(|v| v.position), [500, 0, 300]);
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
}
