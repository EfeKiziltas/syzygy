//! Which stroke sounds at which frame, and the mix of all that is ringing.
//!
//! Real-time rules for everything in this file and the ones below it: no
//! allocation, no locking, no I/O and no panics. That is why the pools have a
//! fixed size, set aside before playback, why arithmetic is checked with a quiet
//! fallback, and why nothing is ever dropped here (a replaced [`Arrangement`] is
//! handed back to the caller instead).

mod clock;
mod tail;
mod voice;

use std::mem;
use std::sync::Arc;

use clock::{Clock, Lane, replace_lane};
use num_traits::{CheckedSub as _, ToPrimitive as _};
use syzygy_engine::{Beats, Hat, Part, Step, StepDuration, Tempo};
use tail::Tails;
use voice::{Voice, add_fading_voice, add_voice, fade_out, gain, sound_of, start_voice};

use crate::arrangement::Arrangement;
use crate::metronome::Metronome;
use crate::strip::{ChannelStrip, StripSettings};
use crate::transport::Transport;

/// How many tracks play at once; further tracks are ignored.
pub const MAX_TRACKS: usize = 16;
/// How many sounds can ring at once before one is cut off.
const MAX_VOICES: usize = 64;
/// How many stolen sounds can fade out at once; a further one is cut off.
const MAX_FADING: usize = 8;
/// How long a sound that is stolen, replaced or removed takes to fade out, in
/// thousandths of a second.
const FADE_MILLIS: u32 = 3;
/// Frames handled per internal step of [`Sequencer::render`].
const RENDER_CHUNK: usize = 128;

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

/// Where the sounds of a track are added up: straight in `out` if its strip
/// does nothing (`direct`), else in the track's own bus, as many frames of it.
fn input_of<'a>(
    track: usize,
    direct: &[bool; MAX_TRACKS],
    buses: &'a mut [[f32; RENDER_CHUNK]; MAX_TRACKS],
    out: &'a mut [f32],
) -> &'a mut [f32] {
    let is_direct = direct.get(track).copied().unwrap_or(true);
    match buses.get_mut(track) {
        Some(bus) if !is_direct => bus.get_mut(..out.len()).unwrap_or_default(),
        _ => out,
    }
}

/// Starts the voice of a stroke of `track`, and returns the sound that had to
/// make room for it. A rest starts nothing, and neither does a silenced track,
/// so it takes no voice from the sounds that can be heard.
fn sound_stroke(
    voices: &mut [Voice],
    strip: &ChannelStrip,
    track: usize,
    step: Step,
    part: &Part,
    tightest: &mut Hat,
) -> Option<Voice> {
    if !step.is_sounding() || strip.is_silent() {
        return None;
    }
    let hat = part.articulation().and_then(|stroke| stroke.info().hat);
    if let Some(position) = hat {
        *tightest = (*tightest).min(position);
    }
    start_voice(voices, track, step, hat)
}

/// Turns an [`Arrangement`] into audio, one block at a time.
///
/// This type knows nothing about audio devices, so it can be tested offline.
/// Everything it does in [`render`](Self::render) is real-time safe.
#[derive(Debug)]
pub struct Sequencer {
    arrangement: Arrangement,
    clock: Clock,
    transport: Transport,
    /// Frames rendered since the anchor.
    frames: u64,
    /// Frames rendered since playback started. Unlike `frames` it is never
    /// reset by a tempo or pattern change; each lane notes the value it had
    /// when its own clock was anchored.
    elapsed: u64,
    /// The timing of each track slot.
    lanes: [Lane; MAX_TRACKS],
    /// The timing of the beats that a metronome clicks on, whether there is one or not.
    beats: Lane,
    metronome: Option<Metronome>,
    /// How many beats were counted, or still are, before beat 0 of the pattern.
    count: u64,
    /// The click that is ringing. It belongs to no track.
    click: Voice,
    voices: [Voice; MAX_VOICES],
    /// Tightest hi-hat stroke due at the next sample, including previews.
    tightest: Hat,
    /// Sounds that were cut off to make room, fading out. Mixed after `voices`.
    fading: [Voice; MAX_FADING],
    /// Ends of sounds cut short by an edit or by closing the hi-hat.
    tails: Tails,
    /// How long a sound fades out, in frames; 0 cuts it off at once.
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
        let fade_frames = u16::try_from(clock.sample_rate / 1000 * FADE_MILLIS).unwrap_or(u16::MAX);
        Self {
            arrangement: Arrangement::default(),
            clock,
            transport: Transport::Stopped,
            frames: 0,
            elapsed: 0,
            lanes: [Lane::idle(clock); MAX_TRACKS],
            beats: Lane::idle(clock),
            metronome: None,
            count: 0,
            click: Voice::IDLE,
            voices: [Voice::IDLE; MAX_VOICES],
            tightest: Hat::Open,
            fading: [Voice::IDLE; MAX_FADING],
            tails: Tails::new(fade_frames),
            fade_frames,
            strips: std::array::from_fn(|_| ChannelStrip::new(sample_rate)),
            buses: [[0.0; RENDER_CHUNK]; MAX_TRACKS],
            #[cfg(test)]
            steals: Vec::new(),
        }
    }

    /// Starts playing from beat 0, after the count-in of the metronome if there is one.
    pub fn play(&mut self) {
        self.count = self.metronome.as_ref().map_or(0, Metronome::beats_before);
        if self.count == 0 {
            self.start_tracks();
        } else {
            self.rewind();
            self.lanes = [Lane::idle(self.clock); MAX_TRACKS];
            self.transport = Transport::CountingIn;
        }
    }

    /// Puts the clock back to its start.
    fn rewind(&mut self) {
        self.clock.anchor = Beats::from_integer(0);
        self.frames = 0;
        self.elapsed = 0;
        self.beats = Lane::start(
            self.clock,
            0,
            Some(StepDuration::QUARTER),
            self.clock.anchor,
        );
    }

    /// Starts every track at beat 0, now.
    fn start_tracks(&mut self) {
        self.rewind();
        self.transport = Transport::Playing;
        let master = self.clock;
        let tracks = self.arrangement.pattern().tracks.iter();
        for (index, (track, lane)) in tracks.zip(&mut self.lanes).enumerate() {
            let (clock, step) = match self.arrangement.own_timing(index) {
                Some((own, step)) => (
                    Clock {
                        tempo: own,
                        ..master
                    },
                    step,
                ),
                None => (master, Some(track.step)),
            };
            *lane = Lane::start(clock, 0, step, clock.anchor);
        }
    }

    /// Stops scheduling new strokes. Sounds already playing ring out.
    ///
    /// While it counts in the pattern has not begun, so the position is its start.
    pub fn stop(&mut self) {
        if self.transport == Transport::CountingIn {
            self.count = 0;
            self.rewind();
        }
        self.transport = Transport::Stopped;
    }

    /// Starts the sound of `track` once, now, through its strip, whether playing
    /// or not. The position and what is scheduled stay as they are.
    ///
    /// Nothing is heard of a rest, of a track that does not exist or of one
    /// that is silenced.
    pub fn strike(&mut self, track: usize, step: Step) {
        if let Some(strip) = self.strips.get(track)
            && let Some(row) = self.arrangement.pattern().tracks.get(track)
        {
            let stolen = sound_stroke(
                &mut self.voices,
                strip,
                track,
                step,
                &row.part,
                &mut self.tightest,
            );
            if let Some(stolen) = stolen {
                fade_out(&mut self.fading, stolen, self.fade_frames);
            }
        }
    }

    /// Changes the tempo, keeping the current musical position.
    ///
    /// Tracks with their own tempo do not notice: they keep their clocks.
    pub fn set_tempo(&mut self, tempo: Tempo) {
        self.rebase(tempo);
        if self.transport != Transport::Playing {
            return;
        }
        let (master, now) = (self.clock, self.elapsed);
        let tracks = self.arrangement.pattern().tracks.iter();
        for (index, (track, lane)) in tracks.zip(&mut self.lanes).enumerate() {
            if self.arrangement.own_timing(index).is_none() {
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
    /// buffer, or is gone, fades out over a few milliseconds instead of
    /// stopping with a click. The old buffer is about to leave the audio thread
    /// and must not be read from again, so that fade is worked out here and
    /// played in the blocks that follow.
    ///
    /// The strips of the tracks take their settings from the new arrangement:
    /// by a short slide for a track that was already there, and at once for a
    /// track that is new, so a freshly built sequencer starts with no fade-in.
    ///
    /// Returns the old arrangement instead of dropping it, because freeing
    /// memory is not allowed on the audio thread. The caller should drop it elsewhere.
    #[must_use = "drop the old arrangement off the audio thread"]
    pub fn set_arrangement(&mut self, arrangement: Arrangement) -> Arrangement {
        self.rebase(self.clock.tempo);
        let old = mem::replace(&mut self.arrangement, arrangement);
        let sources = sources(&old, &self.arrangement);
        // The sounds first: those of a removed track need its old strip.
        self.carry_voices(&old, &sources);
        self.carry_strips(&sources);
        if self.transport == Transport::Playing {
            self.place_lanes(&old, &sources);
        }
        old
    }

    /// Gives each track of the new arrangement the strip of the track it was.
    fn carry_strips(&mut self, sources: &Sources) {
        let before = self.strips.clone();
        for (index, strip) in self.strips.iter_mut().enumerate() {
            let settings = self.arrangement.strip(index);
            let source = sources.get(index).copied().flatten();
            if let Some(previous) = source.and_then(|slot| before.get(slot)) {
                strip.clone_from(previous);
                strip.set(settings);
            } else {
                // A new track starts clean, at its volume, with no slide. So
                // does a slot without a track, whose settings are neutral.
                *strip = ChannelStrip::new(self.clock.sample_rate);
                strip.snap(settings);
            }
        }
    }

    /// Keeps the sounds that still play the same buffer, on the slot their
    /// track has now, and turns the others into tails.
    fn carry_voices(&mut self, old: &Arrangement, sources: &Sources) {
        // A sound that was fading already goes on from where it was.
        for voice in &mut self.voices {
            voice.fade_left = self.fade_frames;
        }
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
                _ => {
                    let end = self.tails.open(voice.track);
                    add_fading_voice(voice, sound_of(old, voice), end, self.fade_frames);
                    voice.active = false;
                }
            }
        }
        self.tails.carry(sources, &mut self.strips);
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

    /// Has the click of the first beat of a bar heard once, now, whether playing or
    /// not. Without a metronome there is none.
    pub fn click(&mut self) {
        self.start_click(0);
    }

    /// Puts another metronome in place of the one there is, or none.
    ///
    /// One that is new while the tracks play clicks from the next beat on, unless it
    /// [only counts in](Metronome::count_in_only). The length of a count-in goes by the
    /// metronome that Play found, and without a metronome there is nothing to wait for:
    /// the tracks start at once.
    ///
    /// Returns the old one instead of dropping it, like
    /// [`set_arrangement`](Self::set_arrangement).
    #[must_use = "drop the old metronome off the audio thread"]
    pub fn set_metronome(&mut self, metronome: Option<Metronome>) -> Option<Metronome> {
        // A click that is ringing goes on in the new one only if it has the same.
        let same = self
            .metronome
            .as_ref()
            .zip(metronome.as_ref())
            .is_some_and(|(old, new)| old.sounds_like(new));
        if !same {
            self.end_click();
        }
        let old = mem::replace(&mut self.metronome, metronome);
        if self.metronome.is_none() && self.transport == Transport::CountingIn {
            self.count = 0;
            self.start_tracks();
        }
        old
    }

    /// The [position in beats](Self::position_beats_f64) at which the last Play began:
    /// 0, or before that by the length of the count-in.
    ///
    /// It stays when the count is over, because the end of it is still on its way to
    /// the listener by then.
    #[must_use]
    pub fn start_beats_f64(&self) -> f64 {
        0.0 - Beats::from_integer(self.count).to_f64().unwrap_or(0.0)
    }

    /// The exact musical position in the pattern, in beats from its start. It is 0
    /// for as long as the metronome counts in.
    #[must_use]
    pub fn position(&self) -> Beats {
        match self.transport {
            Transport::CountingIn => Beats::from_integer(0),
            Transport::Stopped | Transport::Playing => self.on_clock(),
        }
    }

    /// How far the clock is, which starts again when the count is over.
    fn on_clock(&self) -> Beats {
        self.clock
            .position_after(self.frames)
            .unwrap_or(self.clock.anchor)
    }

    /// The position in beats as a float. While the metronome counts in it is negative:
    /// how far away beat 0 is.
    ///
    /// For display only. Floats are never used for scheduling, because their
    /// rounding errors would pile up; see [`position`](Self::position).
    #[must_use]
    pub fn position_beats_f64(&self) -> f64 {
        if self.transport == Transport::CountingIn {
            let left = Beats::from_integer(self.count).checked_sub(&self.on_clock());
            return -left.and_then(|left| left.to_f64()).unwrap_or(0.0);
        }
        self.position().to_f64().unwrap_or(0.0)
    }

    /// The position of one track on its own clock, in its own beats, as a float.
    ///
    /// For a track that follows the master tempo this is the master
    /// position. A track with its own tempo keeps its place across a change of
    /// its tempo, and so does this. For display only. Past [`MAX_TRACKS`] there
    /// is no such track and the master position is given, as it is while the
    /// metronome counts in.
    #[must_use]
    pub fn track_position_beats_f64(&self, track: usize) -> f64 {
        let counting = self.transport == Transport::CountingIn;
        self.lanes.get(track).filter(|_| !counting).map_or_else(
            || self.position_beats_f64(),
            |lane| {
                lane.clock
                    .position_after(self.elapsed.saturating_sub(lane.base))
                    .and_then(|position| position.to_f64())
                    .unwrap_or(0.0)
            },
        )
    }

    /// What it is doing.
    #[must_use]
    pub const fn transport(&self) -> Transport {
        self.transport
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
        while self.transport != Transport::Stopped && !rest.is_empty() {
            if self.count_is_over() {
                self.start_tracks();
            }
            self.schedule(self.elapsed);
            // At least one frame, so that every turn moves on.
            let run = self.frames_until_step(rest.len()).max(1);
            let frames = u64::try_from(run).unwrap_or(u64::MAX);
            let ends = (
                self.frames.checked_add(frames),
                self.elapsed.checked_add(frames),
            );
            let (Some(block_end), Some(played_end)) = ends else {
                self.stop();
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

    /// Whether the metronome counts and beat 0 of the pattern is due.
    fn count_is_over(&self) -> bool {
        self.transport == Transport::CountingIn
            && self.beats.next_index >= self.count
            && self.beats.is_due(self.elapsed)
    }

    /// How many of the next `frames` frames pass before the next beat or the next
    /// step of any track is due: `frames` if none is due that soon.
    fn frames_until_step(&self, frames: usize) -> usize {
        let tracks = self.arrangement.pattern().tracks.iter();
        let tracks = tracks.zip(&self.lanes).map(|(_, lane)| lane);
        tracks
            .chain([&self.beats])
            .filter_map(|lane| usize::try_from(lane.frames_until_step(self.elapsed)?).ok())
            .min()
            .map_or(frames, |wait| wait.min(frames))
    }

    /// Makes the current position the new anchor, from which the clock and the beats
    /// go on at `tempo`. The tracks are left to the caller.
    ///
    /// If the position cannot be worked out exactly, playback stops rather than guessing.
    fn rebase(&mut self, tempo: Tempo) {
        if let Some(position) = self.clock.position_after(self.frames) {
            self.clock.anchor = position;
            self.frames = 0;
        } else {
            self.stop();
        }
        self.clock.tempo = tempo;
        let step = Some(self.beats.step);
        replace_lane(&mut self.beats, step, self.clock, self.elapsed, true);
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
            let was_own = source.map(|slot| old.own_timing(slot).is_some());
            match self.arrangement.own_timing(index) {
                None => {
                    // Rejoins the master beat; a stroke is carried over only
                    // from a lane that already used master beats.
                    replace_lane(lane, Some(track.step), master, now, was_own == Some(false));
                }
                Some((own, step)) => {
                    let position = if was_own == Some(true) {
                        lane.clock.position_after(now.saturating_sub(lane.base))
                    } else {
                        Some(master.anchor)
                    };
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
            self.stop();
        }
    }

    /// Starts a voice for every beat and every stroke that is due at the frame
    /// `now`, counted since playback began, or was due before it.
    fn schedule(&mut self, now: u64) {
        while self.beats.is_due(now) {
            let beat = self.beats.next_index;
            self.beats.point_at(beat.checked_add(1));
            if self.transport == Transport::CountingIn {
                self.start_click(self.count.saturating_sub(beat));
            } else if self
                .metronome
                .as_ref()
                .is_some_and(Metronome::clicks_while_playing)
            {
                self.start_click(beat);
            }
        }
        let tracks = self.arrangement.pattern().tracks.iter();
        let slots = tracks.zip(&mut self.lanes).zip(&self.strips);
        for (index, ((track, lane), strip)) in slots.enumerate() {
            while lane.is_due(now) {
                let step = track.cell.step_at(lane.next_index);
                if let Some(stolen) = sound_stroke(
                    &mut self.voices,
                    strip,
                    index,
                    step,
                    &track.part,
                    &mut self.tightest,
                ) {
                    fade_out(&mut self.fading, stolen, self.fade_frames);
                    #[cfg(test)]
                    self.steals.push(now);
                }
                lane.point_at(lane.next_index.checked_add(1));
            }
        }
    }

    /// Starts the click of the beat that is `beat` beats from beat 0 of the pattern.
    fn start_click(&mut self, beat: u64) {
        self.end_click();
        if let Some(metronome) = &self.metronome {
            let step = metronome.step(beat);
            self.click = Voice {
                active: true,
                step,
                gain: gain(step) * metronome.gain(),
                ..Voice::IDLE
            };
        }
    }

    /// Fades out the click that is ringing, so that another can take its place or its
    /// samples can go. One of which nobody has heard anything yet has nothing to fade.
    fn end_click(&mut self) {
        self.click.active &= self.click.position > 0;
        if let Some(metronome) = self.metronome.as_ref().filter(|_| self.click.active) {
            self.click.fade_left = self.fade_frames;
            let end = self.tails.open_loose();
            let samples = metronome.samples(self.click.step);
            add_fading_voice(&mut self.click, samples, end, self.fade_frames);
        }
    }

    /// Apply a close once all strokes on this sample are known, in either
    /// track order. Earlier hits fade through their own strips. A simultaneous
    /// open hit has not sounded yet, so it leaves no tail.
    fn close_hats(&mut self) {
        let closed_to = mem::replace(&mut self.tightest, Hat::Open);
        for voice in self
            .voices
            .iter_mut()
            .filter(|v| v.active && v.hat.is_some_and(|position| position > closed_to))
        {
            if voice.position > 0 {
                voice.fade_left = self.fade_frames;
                let end = self.tails.open(voice.track);
                add_fading_voice(
                    voice,
                    sound_of(&self.arrangement, voice),
                    end,
                    self.fade_frames,
                );
            }
            voice.active = false;
        }
    }

    /// Adds every active voice to `out`.
    ///
    /// A voice of a track whose strip does nothing goes straight into `out`.
    /// The voices of any other track are first added up in that track's own
    /// bus, which then goes through the strip and into `out`.
    fn mix(&mut self, out: &mut [f32]) {
        if self.tightest != Hat::Open {
            self.close_hats();
        }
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
            for tail in self.tails.active() {
                tail.add_to(out);
            }
        } else {
            self.mix_through_strips(out);
        }
        if let Some(metronome) = self.metronome.as_ref().filter(|_| self.click.active) {
            let samples = metronome.samples(self.click.step);
            add_voice(&mut self.click, samples, out);
        }
        self.tails.add_loose_to(out);
    }

    /// [`mix`](Self::mix) when at least one strip has something to do.
    fn mix_through_strips(&mut self, out: &mut [f32]) {
        let frames = out.len();
        let mut direct = [true; MAX_TRACKS];
        // Whether a track's bus has anything to do in this block.
        let mut live = [false; MAX_TRACKS];
        let mut sounding = [false; MAX_TRACKS];
        let voices = self.voices.iter().chain(&self.fading);
        let voices = voices.filter(|voice| voice.active).map(|voice| voice.track);
        for track in voices.chain(self.tails.sounding()) {
            for flag in sounding.iter_mut().skip(track).take(1) {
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
                let target = input_of(voice.track, &direct, &mut self.buses, out);
                if fade_len == 0 {
                    add_voice(voice, sound, target);
                } else {
                    add_fading_voice(voice, sound, target, fade_len);
                }
            }
        }
        for tail in self.tails.active() {
            tail.add_to(input_of(tail.track, &direct, &mut self.buses, out));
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

#[cfg(test)]
mod hat_tests;

#[cfg(test)]
mod metronome_tests;

#[cfg(test)]
mod playing_tests;

#[cfg(test)]
mod strip_tests;

#[cfg(test)]
mod swap_tests;

#[cfg(test)]
mod test_support;

#[cfg(test)]
mod timing_tests;

#[cfg(test)]
mod voice_tests;
