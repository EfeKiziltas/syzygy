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
use std::num::NonZeroUsize;

use clock::{Before, Clock, Count, Lane, Listener, Spacing, Timing};
use num_traits::{CheckedSub as _, ToPrimitive as _};
use std::time::Duration;
use syzygy_engine::{Beats, BeatsPerBar, Hat, Part, Step, StepDuration, Tempo, Track};
pub(crate) use tail::Tail;
use tail::Tails;
use voice::{Voice, add_fading_voice, add_voice, fade_out, gain, mix_voice, start_voice};

use crate::arrangement::{Arrangement, TrackId};
use crate::metronome::Metronome;
use crate::strip::{ChannelStrip, StripSettings};
use crate::transport::Transport;

/// One clock at the output, including the time until a different clock is heard.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Audible {
    cell_len: Option<NonZeroUsize>,
    /// Phase before display rounding, unknown outside the retained history.
    shifted: Option<bool>,
    /// Bar of the click reaching the listener during a count-in.
    pub count_bar: Option<BeatsPerBar>,
    /// Beat at the listener, negative during the count.
    pub beats: f64,
    /// Earliest beat of the run, including any count still audible.
    pub start: f64,
    /// Rate at that beat.
    pub tempo: Tempo,
    /// Grid at that beat.
    pub step: StepDuration,
    /// Frames to the next rendered change in grid, rate, length or phase.
    pub change_in: Option<u64>,
}

/// A track in one published buffer, identified across moves in the editor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrackClock {
    /// The audible track has moved away from its phase for a fresh Play.
    /// False while either clock predates the retained history.
    pub shifted: bool,
    /// Stable track identity.
    pub id: crate::TrackId,
    /// Local beat reaching the listener.
    pub beats: f64,
    /// Tempo of this local clock.
    pub tempo: Tempo,
    /// Resolved step being heard, including its original swing subdivision.
    pub step: StepDuration,
    /// Number of steps in the cell reaching the listener.
    pub cell_len: NonZeroUsize,
    /// Frames until the next timing change already rendered but still unheard.
    pub change_in: Option<u64>,
}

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

/// Changing the master tempo leaves independent clocks alone.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Edit {
    MasterTempo,
    Arrangement,
}

/// Where each track slot of a new arrangement was in the one it replaces.
type Sources = [Option<usize>; MAX_TRACKS];

/// Reserve every same-slot match before looking for moves. An explicit
/// ID can coincide with another row's default. Pair any remaining
/// duplicates in order so that no two rows take the same clock or voice.
fn sources(new: &Arrangement, old_id: impl Fn(usize) -> Option<TrackId>) -> Sources {
    let count = new.pattern().tracks.len();
    let mut from: Sources =
        std::array::from_fn(|i| (i < count && old_id(i) == Some(new.track_id(i))).then_some(i));
    let mut taken = from.map(|slot| slot.is_some());
    for (index, source) in from.iter_mut().take(count).enumerate() {
        if source.is_some() {
            continue;
        }
        let id = new.track_id(index);
        for (old, used) in taken.iter_mut().enumerate() {
            if !*used && old_id(old) == Some(id) {
                *source = Some(old);
                *used = true;
                break;
            }
        }
    }
    from
}

/// A ringing voice or a preview waiting for the next sample survives a
/// reorder when the same track still plays the very same buffer.
fn retained_slot(
    old: &Arrangement,
    new: &Arrangement,
    sources: &Sources,
    track: usize,
    step: Step,
) -> Option<usize> {
    let slot = sources.iter().position(|source| *source == Some(track))?;
    old.sound(track)?
        .same_hit(new.sound(slot)?, step)
        .then_some(slot)
}

/// Strokes in a single frame share one hi-hat position. Until we know
/// which of them can sound, none of them may steal another drum's voice.
#[derive(Debug, Clone, Copy)]
struct Strike {
    track: usize,
    step: Step,
    hat: Option<Hat>,
}

impl Strike {
    fn new(track: usize, step: Step, part: &Part, strip: &ChannelStrip) -> Option<Self> {
        (step.is_sounding() && !strip.is_silent()).then(|| Self {
            track,
            step,
            hat: part.hat(),
        })
    }

    fn start(
        self,
        voices: &mut [Voice],
        tightest: Option<Hat>,
        lane: Option<&mut Lane>,
    ) -> Option<Voice> {
        if self.hat.is_some() && self.hat != tightest {
            return None;
        }
        start_voice(
            voices,
            self.track,
            self.step,
            self.hat.map(Hat::ringing),
            lane,
        )
    }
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
    /// Each active lane owns a slot, carried by identity through edits.
    /// The rings stay in place during moves and hi-hat lookahead.
    spacing: [Spacing; MAX_TRACKS],
    master_spacing: Spacing,
    /// Clocks at the first edit since the last rendered frame, including
    /// tracks that a later edit in the same buffer can bring back.
    before_edits: Option<[Option<(TrackId, Before)>; MAX_TRACKS]>,
    /// The timing of the beats that a metronome clicks on, whether there is one or not.
    beats: Lane,
    metronome: Option<Metronome>,
    /// How many beats were counted, or still are, before beat 0 of the pattern.
    count: u64,
    /// Initial strip settings take effect at once until this set of tracks
    /// has rendered. Stop alone can leave a voice ringing.
    sounded: bool,
    /// The click that is ringing. It belongs to no track.
    click: Voice,
    /// A manual click due at the next sample, unless a beat takes its place.
    preview_click: bool,
    voices: [Voice; MAX_VOICES],
    /// Manual strikes due at the next sample.
    previews: Vec<Strike>,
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
            spacing: std::array::from_fn(|_| Spacing::EMPTY),
            master_spacing: Spacing::EMPTY,
            before_edits: None,
            beats: Lane::idle(clock),
            metronome: None,
            count: 0,
            sounded: false,
            click: Voice::IDLE,
            preview_click: false,
            voices: [Voice::IDLE; MAX_VOICES],
            previews: Vec::with_capacity(MAX_VOICES),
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
        self.cancel_previews();
        self.count = self.metronome.as_ref().map_or(0, Metronome::beats_before);
        self.rewind();
        self.transport = if self.count == 0 {
            Transport::Playing
        } else {
            Transport::CountingIn
        };
        self.reset_lanes();
    }

    /// A new Play has no sound in flight from an earlier clock.
    fn rewind(&mut self) {
        self.elapsed = 0;
        self.master_spacing = Spacing::EMPTY;
        self.reset_beat();
    }

    /// The scheduling origin is local to the count or the pattern.
    /// The frame number shared by their audible clocks spans both.
    fn reset_beat(&mut self) {
        self.clock.anchor = Beats::from_integer(0);
        self.frames = 0;
        self.before_edits = None;
        self.beats = Lane::start(
            self.clock,
            self.elapsed,
            Some(StepDuration::QUARTER),
            self.clock.anchor,
        );
    }

    fn start_tracks(&mut self) {
        self.reset_beat();
        self.transport = Transport::Playing;
        self.reset_lanes();
    }

    /// Start each track at the current master position. A stopped arrangement
    /// replacement must not publish the old occupant's clock under a new ID.
    fn reset_lanes(&mut self) {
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
            *lane = Lane::start(clock, self.elapsed, step, clock.anchor);
            // The first playing buffer needs these clocks even when it
            // starts exactly at the end of the count. Only the click is
            // scheduled until start_tracks arms the lanes at beat zero.
            if self.transport == Transport::CountingIn {
                lane.next_frame = None;
            }
        }
    }

    /// Stops scheduling new strokes. Sounds already playing ring out.
    ///
    /// While it counts in the pattern has not begun, so the position is its start.
    pub fn stop(&mut self) {
        self.cancel_previews();
        if self.transport == Transport::CountingIn {
            self.count = 0;
            self.rewind();
            self.reset_lanes();
        }
        self.transport = Transport::Stopped;
    }

    /// Ends a fixed export after rendering `frame_at(span, tempo, sample_rate)`
    /// frames from beat zero, without a metronome or any edits. Tracks with
    /// their own tempo must have been converted for this master tempo as
    /// in [`Arrangement::with_own_tempo_tracks`].
    ///
    /// A step just before `span` can round to the first frame of the tail.
    /// Start it there, using the pattern's master beats even for a track
    /// with its own clock. Further rendering lets the last hits ring out.
    pub fn finish_export(&mut self, span: Beats) {
        self.schedule_tracks(self.elapsed, |track, index| {
            track
                .first_step_at_or_after(span)
                .is_some_and(|end| index < end)
        });
        self.stop();
    }

    /// Several commands can arrive before the first sample. Discard only
    /// previews that have not started. A ringing cymbal or click keeps its tail.
    fn cancel_previews(&mut self) {
        self.previews.clear();
        self.preview_click = false;
    }

    /// Plays `track` once through its strip at the next sample. A Play or Stop
    /// before then cancels the preview. The scheduled pattern stays as it is.
    ///
    /// Nothing is heard of a rest, of a track that does not exist or of one
    /// that is silenced.
    pub fn strike(&mut self, track: usize, step: Step) {
        let Some(strip) = self.strips.get(track) else {
            return;
        };
        let Some(row) = self.arrangement.pattern().tracks.get(track) else {
            return;
        };
        let Some(hit) = Strike::new(track, step, &row.part, strip) else {
            return;
        };
        // Reserved in new(). A burst of manual strikes cannot grow the pool,
        // crowd out a closer hat or use space needed for a scheduled stroke.
        if self.previews.len() < MAX_VOICES {
            self.previews.push(hit);
        } else if let Some(hat) = hit.hat.filter(|position| *position != Hat::Open)
            && self
                .previews
                .iter()
                .filter_map(|h| h.hat)
                .all(|other| other > hat)
            && let Some(slot) = self.previews.iter_mut().max_by_key(|h| h.hat)
        {
            // Replace a looser hat first, otherwise the last preview.
            // A second close at the same instant would close nothing more.
            *slot = hit;
        }
    }

    /// Changes the tempo, keeping the current musical position.
    ///
    /// Tracks with their own tempo do not notice: they keep their clocks.
    pub fn set_tempo(&mut self, tempo: Tempo) {
        self.rebase(tempo);
        match self.transport {
            Transport::CountingIn => self.reset_lanes(),
            Transport::Stopped | Transport::Playing => self.place_lanes(Edit::MasterTempo),
        }
    }

    /// Swaps in a new arrangement, keeping the current musical position.
    ///
    /// Tracks are matched by [`TrackId`]. A track that
    /// is still there keeps its strip, its clock and its ringing sounds even
    /// when tracks above it were removed. Removing and restoring the same
    /// ID before the next frame retains its clock. A frame played without
    /// the track ends that continuity. A track keeps its place when its own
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
        self.replace_tracks(arrangement, None)
    }

    /// Opening a document preserves the master position, but even equal
    /// track IDs name different tracks on opposite sides of the switch.
    #[must_use = "drop the old arrangement off the audio thread"]
    pub(crate) fn replace_tracks(
        &mut self,
        arrangement: Arrangement,
        opening_at: Option<Tempo>,
    ) -> Arrangement {
        if opening_at.is_some() {
            self.before_edits = Some([None; MAX_TRACKS]);
            self.cancel_previews();
        }
        self.rebase(opening_at.unwrap_or(self.clock.tempo));
        let old = mem::replace(&mut self.arrangement, arrangement);
        let sources = if opening_at.is_some() {
            [None; MAX_TRACKS]
        } else {
            sources(&self.arrangement, |slot| {
                (slot < old.pattern().tracks.len()).then(|| old.track_id(slot))
            })
        };
        // The sounds first: those of a removed track need its old strip.
        self.carry_voices(&old, &sources);
        self.sounded &= sources.iter().any(Option::is_some);
        self.carry_strips(&sources);
        match self.transport {
            Transport::Playing | Transport::Stopped => self.place_lanes(Edit::Arrangement),
            Transport::CountingIn => self.reset_lanes(),
        }
        old
    }

    /// Gives each track of the new arrangement the strip of the track it was.
    fn carry_strips(&mut self, sources: &Sources) {
        let before = self.strips.clone();
        for (index, strip) in self.strips.iter_mut().enumerate() {
            let settings = self.arrangement.strip(index);
            let source = sources.get(index).copied().flatten();
            if self.sounded
                && let Some(previous) = source.and_then(|slot| before.get(slot))
            {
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
        let new = &self.arrangement;
        self.previews.retain_mut(|hit| {
            let Some(slot) = retained_slot(old, new, sources, hit.track, hit.step) else {
                return false;
            };
            hit.track = slot;
            let position = new
                .pattern()
                .tracks
                .get(slot)
                .and_then(|track| track.part.hat());
            position == hit.hat && new.strip(slot).gain() > 0.0
        });
        // A sound that was fading already goes on from where it was.
        for voice in &mut self.voices {
            voice.fade_left = self.fade_frames;
        }
        let voices = self.voices.iter_mut().chain(&mut self.fading);
        for voice in voices.filter(|voice| voice.active) {
            if let Some(slot) = retained_slot(old, new, sources, voice.track, voice.step) {
                voice.track = slot;
            } else {
                let end = self.tails.open(voice.track);
                mix_voice(voice, old, end, self.fade_frames);
                voice.active = false;
            }
        }
        self.tails.carry(sources, &mut self.strips);
    }

    pub(crate) const fn sounded(&self) -> bool {
        self.sounded
    }

    pub(crate) fn silent_tail(&self) -> Tail {
        Tail::silent(self.fade_frames)
    }

    /// All previous tracks have left the mix. Finish the outgoing click
    /// and loose ends through the master they belonged to.
    pub(crate) fn finish_mix(&mut self, master: &mut ChannelStrip, outgoing: &mut Tail) {
        self.end_click();
        self.tails.finish(master, outgoing);
    }

    /// Changes the volume and equalizer of one track. After the first stroke,
    /// the volume slides to avoid clicks.
    ///
    /// Does nothing for a track number past [`MAX_TRACKS`]. The change lasts
    /// until the next [`set_arrangement`](Self::set_arrangement), which brings
    /// the strips of its own arrangement.
    pub fn set_track_strip(&mut self, track: usize, settings: StripSettings) {
        if let Some(strip) = self.strips.get_mut(track) {
            if self.sounded {
                strip.set(settings);
            } else {
                strip.snap(settings);
            }
            if strip.is_silent() {
                self.previews.retain(|hit| hit.track != track);
            }
        }
    }

    /// Previews the first beat of a bar, if a metronome is set. Like
    /// [`strike`](Self::strike), this lasts only until the next Play or Stop
    /// if the click has not sounded yet.
    pub fn click(&mut self) {
        self.preview_click = true;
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

    /// The tempo of the master clock for the published position.
    #[must_use]
    pub const fn tempo(&self) -> Tempo {
        self.clock.tempo
    }

    /// Between clicks the listener is still counting the last one, even
    /// if a different bar has been requested for the next click.
    fn counting(&self) -> Option<Count> {
        if self.transport != Transport::CountingIn {
            return None;
        }
        if !self.beats.is_due(self.elapsed) {
            return self.master_spacing.latest_count();
        }
        Some(Count {
            length: u16::try_from(self.count).ok()?,
            bar: self.metronome.as_ref()?.beats_per_bar(),
        })
    }

    fn listener(&self, latency: Duration) -> Listener {
        // A stopped clock stays where it stopped. There is no pending redraw.
        let delay = if self.transport == Transport::Stopped {
            Duration::ZERO
        } else {
            latency
        };
        Listener::new(self.elapsed, self.clock.sample_rate, delay)
    }

    /// Master beat and tempo heard at the output, even without tracks.
    #[must_use]
    pub fn master_clock(&self, latency: Duration) -> Audible {
        self.heard_master(self.listener(latency), self.master_timing())
    }

    fn master_timing(&self) -> Timing {
        if self.count_is_over() {
            // The first sample of the next callback is already the downbeat.
            Timing::downbeat(self.elapsed, self.clock.tempo, StepDuration::QUARTER)
        } else {
            self.beats.timing(self.elapsed, self.counting())
        }
    }

    fn heard_master(&self, at: Listener, timing: Timing) -> Audible {
        let mut heard = self.master_spacing.heard(timing, at);
        heard.start = heard.start.min(self.start_beats_f64());
        heard
    }

    /// Local clocks and grids at the same audible instant. If the delay
    /// exceeds the retained transitions, extend the oldest clock backwards.
    pub fn track_clocks(
        &self,
        latency: Duration,
    ) -> impl ExactSizeIterator<Item = TrackClock> + '_ {
        self.audible_clocks(latency).1
    }

    /// Resolve the master once for a coherent publication of all clocks.
    pub fn audible_clocks(
        &self,
        latency: Duration,
    ) -> (Audible, impl ExactSizeIterator<Item = TrackClock> + '_) {
        let at = self.listener(latency);
        let current = self.master_timing();
        let master = self.heard_master(at, current);
        let tracks = self
            .arrangement
            .pattern()
            .tracks
            .iter()
            .zip(&self.lanes)
            .enumerate()
            .map(move |(index, (track, lane))| {
                let timing = lane.track_timing(track, current);
                let heard = if master.beats < 0.0 {
                    Audible {
                        step: timing.step,
                        ..master
                    }
                } else if self.transport == Transport::CountingIn {
                    // The callback starts exactly on the downbeat, before
                    // render has armed the independent clocks.
                    Timing::downbeat(self.elapsed, lane.clock.tempo, timing.step)
                        .heard(at, master.change_in)
                } else {
                    let spacing = lane
                        .slot
                        .and_then(|slot| self.spacing.get(slot))
                        .unwrap_or(&Spacing::EMPTY);
                    spacing.heard(timing, at)
                };
                TrackClock {
                    shifted: master.shifted.is_some() && heard.shifted == Some(true),
                    id: self.arrangement.track_id(index),
                    beats: heard.beats,
                    tempo: heard.tempo,
                    step: heard.step,
                    // A count has no track history until the downbeat.
                    cell_len: heard.cell_len.unwrap_or_else(|| track.cell.len()),
                    change_in: heard.change_in,
                }
            });
        (master, tracks)
    }

    /// Commit only the clocks that reach a real sample. Repeated edits,
    /// including an Undo, cannot consume any extra slots in the rings.
    fn record_clocks(&mut self) {
        let rate = self.clock.sample_rate;
        let counting = self.transport == Transport::CountingIn;
        let master = self.beats.timing(self.elapsed, self.counting());
        self.master_spacing.record(master, rate);
        if counting {
            return;
        }
        let count = self.arrangement.pattern().tracks.len();
        let mut used = [false; MAX_TRACKS];
        for lane in self.lanes.iter().take(count) {
            if let Some(taken) = lane.slot.and_then(|i| used.get_mut(i)) {
                *taken = true;
            }
        }
        let mut vacant = used
            .iter()
            .enumerate()
            .filter_map(|(i, used)| (!used).then_some(i));
        for (track, lane) in self
            .arrangement
            .pattern()
            .tracks
            .iter()
            .zip(&mut self.lanes)
        {
            let fresh = lane.slot.is_none();
            if fresh {
                lane.slot = vacant.next();
            }
            let slot = lane.slot.unwrap_or(MAX_TRACKS);
            for spacing in self.spacing.iter_mut().skip(slot).take(1) {
                if fresh {
                    *spacing = Spacing::EMPTY;
                }
                spacing.record(lane.track_timing(track, master), rate);
            }
        }
    }

    /// What it is doing.
    #[must_use]
    pub const fn transport(&self) -> Transport {
        self.transport
    }

    /// Fills `out` with mono audio, replacing what was in it, and advances time by its length.
    pub fn render(&mut self, out: &mut [f32]) {
        // An empty output buffer processes commands without advancing a frame.
        if !out.is_empty() {
            self.sounded |= self.transport != Transport::Stopped
                || !self.previews.is_empty()
                || self.preview_click;
            if self.transport == Transport::Playing && self.beats.base == self.elapsed {
                self.record_clocks();
            }
            self.before_edits = None;
        }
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
                self.record_clocks();
            } else if self.transport == Transport::CountingIn
                && (self.beats.is_due(self.elapsed) || self.beats.base == self.elapsed)
            {
                // Capture bar edits at the click even inside a buffer.
                self.record_clocks();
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
            self.start_previews(None);
            self.mix(rest);
        }
    }

    /// Whether the metronome counts and beat 0 of the pattern is due.
    fn count_is_over(&self) -> bool {
        self.transport == Transport::CountingIn && self.beats.boundary_due(self.count, self.elapsed)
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
        // A whole batch of edits shares the clocks that actually played.
        if self.before_edits.is_none() {
            let count = self.arrangement.pattern().tracks.len();
            self.before_edits = Some(std::array::from_fn(|index| {
                let lane = self.lanes.get(index)?;
                (index < count && self.elapsed != 0).then(|| {
                    (
                        self.arrangement.track_id(index),
                        lane.before_edit(self.elapsed),
                    )
                })
            }));
        }
        if let Some(position) = self.clock.position_after(self.frames) {
            self.clock.anchor = position;
            self.frames = 0;
        } else {
            self.stop();
        }
        self.clock.tempo = tempo;
        let due_from = self.beats.first_unrendered(self.elapsed, self.clock.anchor);
        self.beats = Lane::start(
            self.clock,
            self.elapsed,
            Some(StepDuration::QUARTER),
            due_from,
        );
    }

    /// Rebuild from the last rendered clocks, even if an intermediate
    /// arrangement removed a track or switched it to the master tempo.
    fn place_lanes(&mut self, edit: Edit) {
        let (master, now) = (self.clock, self.elapsed);
        let mut fits = true;
        let prior = |slot: usize| self.before_edits.as_ref()?.get(slot)?.as_ref();
        let from = sources(&self.arrangement, |slot| prior(slot).map(|(id, _)| *id));
        let tracks = self.arrangement.pattern().tracks.iter();
        for (index, ((track, lane), source)) in tracks.zip(&mut self.lanes).zip(from).enumerate() {
            let own = self.arrangement.own_timing(index);
            if edit == Edit::MasterTempo && own.is_some() {
                continue;
            }
            let before = source.and_then(prior).map(|(_, old)| old);
            let (clock, step, due_from) = match own {
                None => (master, Some(track.step), self.beats.due_from),
                Some((tempo, step)) => {
                    let Some(anchor) = before.map_or(Some(master.anchor), |old| old.anchor) else {
                        fits = false;
                        continue;
                    };
                    let due_from = before.map_or(self.beats.due_from, |old| old.due_from);
                    (
                        Clock {
                            anchor,
                            tempo,
                            ..master
                        },
                        step,
                        due_from,
                    )
                }
            };
            *lane = if self.transport == Transport::Stopped {
                Lane::start(clock, now, step, clock.anchor)
            } else {
                Lane::edited(clock, now, step, due_from, before)
            };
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
        self.schedule_tracks(now, |_, _| true);
    }

    fn schedule_tracks(&mut self, now: u64, include: impl Fn(&Track, u64) -> bool) {
        let due = |track: &Track, lane: &Lane| lane.is_due(now) && include(track, lane.next_index);
        let tightest = self.start_previews(self.scheduled_hat(due));
        let tracks = self.arrangement.pattern().tracks.iter();
        let slots = tracks.zip(&mut self.lanes).zip(&self.strips);
        for (index, ((track, lane), strip)) in slots.enumerate() {
            while due(track, lane) {
                let step = track.cell.step_at(lane.next_index);
                if let Some(hit) = Strike::new(index, step, &track.part, strip)
                    && let Some(stolen) = hit.start(&mut self.voices, tightest, Some(lane))
                {
                    fade_out(&mut self.fading, stolen, self.fade_frames);
                    #[cfg(test)]
                    self.steals.push(now);
                }
                if lane.changes_grid()
                    && let Some(spacing) = lane.slot.and_then(|i| self.spacing.get_mut(i))
                {
                    let master = self.beats.timing(now, None);
                    spacing.record(lane.track_timing(track, master), self.clock.sample_rate);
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
        self.preview_click = false;
        self.click.active &= self.click.position > 0;
        if let Some(metronome) = self.metronome.as_ref().filter(|_| self.click.active) {
            self.click.fade_left = self.fade_frames;
            let end = self.tails.open_loose();
            let samples = metronome.samples(self.click.step);
            add_fading_voice(&mut self.click, samples, end, self.fade_frames);
        }
    }

    /// Look ahead only on hat lanes that are due. Other strokes still take
    /// voices in track order, including when the pool is full.
    fn scheduled_hat(&self, due: impl Fn(&Track, &Lane) -> bool) -> Option<Hat> {
        let tracks = self.arrangement.pattern().tracks.iter();
        tracks
            .zip(&self.lanes)
            .zip(&self.strips)
            .filter_map(|((track, lane), strip)| {
                if !due(track, lane) || strip.is_silent() {
                    return None;
                }
                let hat = track.part.hat()?;
                // Several steps can round onto one frame at very low rates.
                let mut probe = *lane;
                while due(track, &probe) {
                    if track.cell.step_at(probe.next_index).is_sounding() {
                        return Some(hat);
                    }
                    probe.point_at(probe.next_index.checked_add(1));
                }
                None
            })
            .min()
    }

    /// A scheduled click has first choice. Fade looser hat strokes through
    /// their own strips before taking any voices.
    fn start_previews(&mut self, scheduled: Option<Hat>) -> Option<Hat> {
        if self.preview_click {
            self.start_click(0);
        }
        let tightest = self
            .previews
            .iter()
            .filter_map(|hit| hit.hat)
            .chain(scheduled)
            .min();
        if let Some(tightest) = tightest.filter(|hat| *hat != Hat::Open) {
            for voice in self
                .voices
                .iter_mut()
                .filter(|v| v.active && v.hat.is_some_and(|position| position > tightest))
            {
                voice.fade_left = self.fade_frames;
                let end = self.tails.open(voice.track);
                mix_voice(voice, &self.arrangement, end, self.fade_frames);
                voice.active = false;
            }
        }
        for hit in self.previews.drain(..) {
            if let Some(stolen) = hit.start(&mut self.voices, tightest, None) {
                fade_out(&mut self.fading, stolen, self.fade_frames);
            }
        }
        tightest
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
                mix_voice(voice, &self.arrangement, out, 0);
            }
            for voice in self.fading.iter_mut().filter(|voice| voice.active) {
                mix_voice(voice, &self.arrangement, out, self.fade_frames);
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
                let target = input_of(voice.track, &direct, &mut self.buses, out);
                mix_voice(voice, &self.arrangement, target, fade_len);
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
