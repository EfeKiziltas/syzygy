//! Musical time in frames, for the whole pattern and for each track.

use crate::sound::Contact;
use num_traits::{CheckedAdd as _, CheckedSub as _, ToPrimitive as _};
use std::num::NonZeroUsize;
use syzygy_engine::{Beats, BeatsPerBar, Step, StepDuration, Tempo, Track, frame_at, lcm};

/// Maps musical time to frames since the last anchor.
#[derive(Debug, Clone, Copy)]
pub(super) struct Clock {
    /// The musical position that frame 0 of the current stretch stands for.
    pub(super) anchor: Beats,
    pub(super) tempo: Tempo,
    pub(super) sample_rate: u32,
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
    pub(super) fn position_after(self, frames: u64) -> Option<Beats> {
        let numerator = frames.checked_mul(u64::from(self.tempo.bpm()))?;
        let denominator = 60_u64.checked_mul(u64::from(self.sample_rate))?;
        self.anchor.checked_add(&Beats::new(numerator, denominator))
    }

    /// The earliest time that does not round to one of the `rendered` frames
    /// after the anchor: half a frame before the next one.
    fn unrendered_from(self, rendered: u64) -> Option<Beats> {
        let halves = rendered.checked_mul(2)?.checked_sub(1)?;
        let numerator = halves.checked_mul(u64::from(self.tempo.bpm()))?;
        let denominator = 120_u64.checked_mul(u64::from(self.sample_rate))?;
        self.anchor.checked_add(&Beats::new(numerator, denominator))
    }
}

/// A swing edit waiting for the start of a local beat.
#[derive(Debug, Clone, Copy)]
struct Change {
    index: u64,
    step: StepDuration,
}

impl Change {
    /// Switch on a whole beat where both grids start a fresh pair. With
    /// local eighths or sixteenths this is the next beat. A caller supplying
    /// a scaled grid directly may have a pair spanning several master beats.
    fn between(old: StepDuration, step: StepDuration, due_from: Beats) -> Option<Self> {
        if old.resolved() == step.resolved() {
            return None;
        }
        let length = step.beats();
        let period = lcm(old.period(), step.period())?;
        let steps = lcm(period, *length.denom())?;
        let beats = length.numer().checked_mul(steps / length.denom())?;
        let first = due_from.numer().div_ceil(*due_from.denom());
        let groups = first.div_ceil(beats);
        Some(Self {
            index: groups.checked_mul(steps)?,
            step,
        })
    }
}

/// Previous changes retained in addition to the current stretch of music.
pub(super) const HISTORY: usize = 32;

/// Play sets the length once. The bar can change at each click.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Count {
    pub(super) length: u16,
    pub(super) bar: BeatsPerBar,
}

/// Keep the phase with the grid and cell that produced it. A later
/// length edit can change the answer before the old audio is heard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Count(Count),
    Aligned,
    Shifted,
}

impl Phase {
    fn count(self) -> Option<Count> {
        match self {
            Self::Count(count) => Some(count),
            Self::Aligned | Self::Shifted => None,
        }
    }
}

/// An exact clock starting on a rendered frame. During a count, beats are
/// counted up from zero and the count length is subtracted only for display.
#[derive(Debug, Clone, Copy)]
pub(super) struct Timing {
    frame: u64,
    anchor: Beats,
    tempo: Tempo,
    pub(super) step: StepDuration,
    phase: Phase,
    // The master counts beats without a repeating cell.
    cell_len: Option<NonZeroUsize>,
}

impl Timing {
    pub(super) fn downbeat(frame: u64, tempo: Tempo, step: StepDuration) -> Self {
        Self {
            frame,
            tempo,
            anchor: Beats::from_integer(0),
            step,
            phase: Phase::Aligned,
            cell_len: None,
        }
    }

    fn clock(self, sample_rate: u32) -> Clock {
        Clock {
            anchor: self.anchor,
            tempo: self.tempo,
            sample_rate,
        }
    }

    /// Rebasing an unchanged clock (for instance after moving a track)
    /// must not evict an audible transition.
    fn continues(self, old: Self, rate: u32) -> bool {
        self.tempo == old.tempo
            && self.step == old.step
            && self.phase == old.phase
            && self.cell_len == old.cell_len
            && old
                .clock(rate)
                .position_after(self.frame.saturating_sub(old.frame))
                == Some(self.anchor)
    }

    /// Resolve the continuous beat at the listener, with the same rounding
    /// as the renderer for a stroke that has already hit its output frame.
    pub(super) fn heard(self, at: Listener, change_in: Option<u64>) -> super::Audible {
        let clock = self.clock(at.rate);
        let frames = at.frame.saturating_sub(self.frame);
        let position = clock.position_after(frames).unwrap_or(self.anchor);
        let mut beats = position.to_f64().unwrap_or_default();
        let per_frame = f64::from(self.tempo.bpm()) / (60.0 * f64::from(at.rate));
        if at.frame < self.frame {
            // The requested instant predates even the oldest retained
            // segment. Extend that segment backwards until Play.
            beats -= (self.frame - at.frame).to_f64().unwrap_or_default() * per_frame;
        }
        let on_frame = beats;
        let start = -f64::from(self.phase.count().map_or(0, |count| count.length));
        beats = (beats + at.fraction * per_frame).max(0.0) + start;
        // A sample can carry several steps. Find the first one rounded
        // to a later frame, without walking the intervening strokes.
        if at.frame >= self.frame
            && let Some(step) = self.step.position_at(on_frame)
            && step.next_boundary - on_frame <= per_frame
            && let Some(cutoff) = frames.checked_add(1).and_then(|n| clock.unrendered_from(n))
            && let Some(next) = self.step.first_index_at_or_after(cutoff)
            && let Some(last) = next.checked_sub(1).and_then(|i| self.step.time_of(i))
            && let Some(end) = self.step.time_of(next)
        {
            // Clamp after shifting the origin. Subtracting a count of
            // four from 1.0.next_down() would round back onto the click.
            let low = last.to_f64().unwrap_or_default() + start;
            let high = end.to_f64().unwrap_or_default() + start;
            beats = beats.max(low).min(high.next_down());
        }
        super::Audible {
            cell_len: self.cell_len,
            count_bar: self.phase.count().map(|count| count.bar),
            // Extrapolation beyond the retained clocks is for display only.
            shifted: (at.frame >= self.frame).then_some(self.phase == Phase::Shifted),
            beats,
            start,
            tempo: self.tempo,
            step: self.step,
            change_in,
        }
    }
}

/// The frame reaching the speakers and the fraction already played.
/// Never round a fractional delay down across a change of clock.
#[derive(Clone, Copy)]
pub(super) struct Listener {
    frame: u64,
    fraction: f64,
    rate: u32,
    delay: u64,
}

impl Listener {
    pub(super) fn new(now: u64, rate: u32, latency: std::time::Duration) -> Self {
        const SECOND: u128 = 1_000_000_000;
        let scaled = latency.as_nanos() * u128::from(rate);
        let delay = u64::try_from(scaled.div_ceil(SECOND)).unwrap_or(u64::MAX);
        let remainder = (SECOND - scaled % SECOND) % SECOND;
        let fraction = if delay > now {
            0.0
        } else {
            f64::from(u32::try_from(remainder).unwrap_or_default()) / 1e9
        };
        Self {
            frame: now.saturating_sub(delay),
            fraction,
            rate,
            delay,
        }
    }
}

/// One ring per clock. Entries are committed only when a frame is
/// rendered. A callback can preview a pending edit without consuming space.
#[derive(Debug)]
pub(super) struct Spacing {
    spans: [Option<Timing>; HISTORY + 1],
    next: usize,
}

impl Spacing {
    pub(super) const EMPTY: Self = Self {
        spans: [None; HISTORY + 1],
        next: 0,
    };

    fn newest_first(&self) -> impl Iterator<Item = &Timing> {
        let (head, tail) = self.spans.split_at(self.next);
        head.iter()
            .rev()
            .chain(tail.iter().rev())
            .map_while(Option::as_ref)
    }

    pub(super) fn latest_count(&self) -> Option<Count> {
        self.newest_first().next()?.phase.count()
    }

    pub(super) fn record(&mut self, timing: Timing, rate: u32) {
        if self
            .newest_first()
            .next()
            .is_some_and(|old| timing.continues(*old, rate))
        {
            return;
        }
        for slot in self.spans.iter_mut().skip(self.next).take(1) {
            *slot = Some(timing);
        }
        self.next = (self.next + 1) % self.spans.len();
    }

    pub(super) fn heard(&self, now: Timing, at: Listener) -> super::Audible {
        let mut selected = now;
        let mut next = None;
        if at.delay > 0 {
            let mut older = self.newest_first().peekable();
            // A newly added track has no earlier clock, but its first
            // sample is still on its way to the listener.
            if older
                .peek()
                .map_or(now.frame > at.frame, |old| !now.continues(**old, at.rate))
            {
                next = Some(at.delay);
            }
            for earlier in older {
                selected = *earlier;
                if selected.frame <= at.frame {
                    break;
                }
                let age = now.frame.saturating_sub(selected.frame);
                next = Some(at.delay.saturating_sub(age));
            }
        }
        selected.heard(at, next)
    }
}

/// What an edit must preserve from the last rendered frame. The new
/// arrangement supplies the next step, requested grid and tempo.
#[derive(Debug, Clone, Copy)]
pub(super) struct Before {
    pub(super) anchor: Option<Beats>,
    pub(super) due_from: Beats,
    step: StepDuration,
    pub(super) slot: Option<usize>,
    contacts: [Contact; 3],
}

/// Where one track is: its own clock and the next step to play.
///
/// A track that follows the master tempo has a copy of the master clock. A
/// track with its own tempo has a clock running at that tempo, anchored at its
/// own musical position. Either clock is re-anchored whenever its tempo or
/// the pattern changes, which keeps the musical position and changes only the
/// speed.
#[derive(Debug, Clone, Copy)]
pub(super) struct Lane {
    /// Each strength has its own rotation so that, for example, g x X
    /// does not keep playing the same three contacts.
    contacts: [Contact; 3],
    /// Maps the beats of this track to frames since `base`.
    pub(super) clock: Clock,
    /// The frame, counted since playback began, at which the clock's anchor holds.
    pub(super) base: u64,
    /// Strokes from this time on have not sounded before `base`. It is the
    /// anchor or up to half a frame before it.
    pub(super) due_from: Beats,
    /// One step of the track, in the beats of `clock`.
    step: StepDuration,
    pub(super) slot: Option<usize>,
    /// Change the spacing after this beat boundary has actually sounded.
    pending: Option<Change>,
    pub(super) next_index: u64,
    /// The frame, counted from `base`, of the next step.
    ///
    /// `None` once the track has nothing left to schedule (or its timing overflowed).
    pub(super) next_frame: Option<u64>,
}

impl Lane {
    /// A lane with nothing to play.
    pub(super) const fn idle(clock: Clock) -> Self {
        Self {
            clock,
            base: 0,
            due_from: clock.anchor,
            step: StepDuration::QUARTER,
            slot: None,
            contacts: [Contact::First; 3],
            pending: None,
            next_index: 0,
            next_frame: None,
        }
    }

    /// A lane on `clock`, whose anchor holds at frame `base`, pointing at the
    /// first step at or after `due_from`. One before the anchor falls on the
    /// first frame.
    ///
    /// With no `step` (its timing overflowed) the lane has nothing to play.
    pub(super) fn start(
        clock: Clock,
        base: u64,
        step: Option<StepDuration>,
        due_from: Beats,
    ) -> Self {
        let mut lane = Self::idle(clock);
        lane.base = base;
        lane.due_from = due_from;
        if let Some(step) = step {
            lane.step = step;
            lane.point_at(step.first_index_at_or_after(due_from));
        }
        lane
    }

    /// Earliest stroke still due, including one rounded up to this frame.
    pub(super) fn first_unrendered(&self, now: u64, anchor: Beats) -> Beats {
        let frames = now.saturating_sub(self.base);
        if frames == 0 {
            self.due_from
        } else {
            // Half-frame arithmetic can overflow before the full position.
            // Fall back to the new anchor, never replay the previous block.
            self.clock.unrendered_from(frames).unwrap_or(anchor)
        }
    }

    pub(super) fn before_edit(&self, now: u64) -> Before {
        let anchor = self.clock.position_after(now.saturating_sub(self.base));
        Before {
            anchor,
            due_from: self.first_unrendered(now, anchor.unwrap_or(self.clock.anchor)),
            step: self.step,
            slot: self.slot,
            contacts: self.contacts,
        }
    }

    /// Keep a sounding beat on its grid. A new note length takes effect
    /// immediately. Only an edit of the same length can wait for a beat.
    pub(super) fn edited(
        clock: Clock,
        now: u64,
        step: Option<StepDuration>,
        due_from: Beats,
        before: Option<&Before>,
    ) -> Self {
        let Some(old) = before else {
            return Self::start(clock, now, step, due_from);
        };
        let mut next = match step {
            Some(new) if old.step.beats() == new.beats() => {
                let mut lane = Self::start(clock, now, Some(old.step), due_from);
                lane.pending = Change::between(old.step, new, due_from);
                lane
            }
            Some(_) | None => Self::start(clock, now, step, due_from),
        };
        next.slot = old.slot;
        next.contacts = old.contacts;
        next
    }

    pub(super) fn next_contact(&mut self, step: Step) -> Contact {
        let [ghost, stroke, accent] = &mut self.contacts;
        match step {
            Step::Rest | Step::Ghost => ghost,
            Step::Stroke => stroke,
            Step::Accent => accent,
        }
        .advance()
    }

    /// Whether the next step falls on the frame `now`, counted since playback
    /// began, or before it.
    pub(super) fn is_due(&self, now: u64) -> bool {
        self.next_frame
            .is_some_and(|frame| frame <= now.saturating_sub(self.base))
    }

    /// The boundary and one or more earlier steps can round onto the
    /// same frame. Check the boundary directly without walking the steps.
    pub(super) fn boundary_due(&self, index: u64, now: u64) -> bool {
        self.is_due(now)
            && (self.next_index >= index
                || self
                    .frame_of_step(index)
                    .is_some_and(|frame| frame <= now.saturating_sub(self.base)))
    }

    /// How many frames after `now`, counted since playback began, the next step
    /// falls; `None` if there is none.
    pub(super) fn frames_until_step(&self, now: u64) -> Option<u64> {
        let due = self.base.saturating_add(self.next_frame?);
        Some(due.saturating_sub(now))
    }

    /// The start of a new segment, including a swing change due at
    /// the first frame of the buffer about to be rendered.
    pub(super) fn timing(&self, now: u64, count: Option<Count>) -> Timing {
        let step = self
            .pending
            .filter(|change| self.boundary_due(change.index, now))
            .map_or(self.step, |change| change.step);
        Timing {
            frame: now,
            anchor: self
                .clock
                .position_after(now.saturating_sub(self.base))
                .unwrap_or(self.clock.anchor),
            tempo: self.clock.tempo,
            step: step.resolved(),
            phase: count.map_or(Phase::Aligned, Phase::Count),
            cell_len: None,
        }
    }

    /// The exact phase offset is constant until a rate, grid, length or
    /// anchor changes. A master edit can change it even on an untouched lane.
    pub(super) fn track_timing(&self, track: &Track, master: Timing) -> Timing {
        let mut local = self.timing(master.frame, None);
        local.cell_len = Some(track.cell.len());
        let aligned = track.in_phase_on(
            local.step,
            (local.anchor, local.tempo),
            (master.anchor, master.tempo),
        );
        if aligned == Some(false) {
            local.phase = Phase::Shifted;
        }
        local
    }

    pub(super) fn changes_grid(&self) -> bool {
        self.pending
            .is_some_and(|change| self.next_index == change.index)
    }

    /// Points at step `index`, or at nothing.
    pub(super) fn point_at(&mut self, index: Option<u64>) {
        self.next_index = index.unwrap_or(0);
        if let Some(change) = self.pending
            && self.next_index > change.index
        {
            self.step = change.step;
            self.pending = None;
        }
        self.next_frame = index.and_then(|i| self.frame_of_step(i));
    }

    fn frame_of_step(&self, index: u64) -> Option<u64> {
        self.clock.frame_of(self.step.time_of(index)?)
    }
}
