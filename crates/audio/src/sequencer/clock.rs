//! Musical time in frames, for the whole pattern and for each track.

use super::TrackSwing;
use crate::sound::Contact;
use num_traits::{CheckedAdd as _, CheckedSub as _};
use syzygy_engine::{Beats, Step, StepDuration, Swing, Tempo, frame_at, lcm};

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
    beat: u64,
    index: u64,
    step: StepDuration,
}

impl Change {
    /// Switch on a whole beat where both grids start a fresh pair. With
    /// local eighths or sixteenths this is the next beat. A caller supplying
    /// a scaled grid directly may have a pair spanning several master beats.
    fn between(old: StepDuration, step: StepDuration, due_from: Beats) -> Option<Self> {
        if old.swing() == step.swing() {
            return None;
        }
        let length = step.beats();
        let period = lcm(old.period(), step.period())?;
        let steps = lcm(period, *length.denom())?;
        let beats = length.numer().checked_mul(steps / length.denom())?;
        let first = due_from.numer().div_ceil(*due_from.denom());
        let groups = first.div_ceil(beats);
        Some(Self {
            beat: groups.checked_mul(beats)?,
            index: groups.checked_mul(steps)?,
            step,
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
    due_from: Beats,
    /// One step of the track, in the beats of `clock`.
    pub(super) step: StepDuration,
    /// Spacing before any edits at this frame. Several arrangements can
    /// arrive together, including an edit and its Undo.
    before_edits: StepDuration,
    /// Change the spacing after this beat boundary has actually sounded.
    pending: Option<Change>,
    /// Local beat of the last change and the spacing before it.
    previous: Option<(u64, [Swing; 3])>,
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
            before_edits: StepDuration::QUARTER,
            contacts: [Contact::First; 3],
            pending: None,
            previous: None,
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
            lane.before_edits = step;
            lane.step = step;
            lane.point_at(step.first_index_at_or_after(due_from));
        }
        lane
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

    /// How many frames after `now`, counted since playback began, the next step
    /// falls; `None` if there is none.
    pub(super) fn frames_until_step(&self, now: u64) -> Option<u64> {
        let due = self.base.saturating_add(self.next_frame?);
        Some(due.saturating_sub(now))
    }

    fn changed(&self, change: Change) -> TrackSwing {
        let current = self.step.swing();
        let (since, [last, earlier, _]) = self.previous.unwrap_or((0, [current; 3]));
        let previous = match change.beat.saturating_sub(since) {
            1 => [current, last, earlier],
            2 => [current, current, last],
            _ => [current; 3],
        };
        TrackSwing {
            current: change.step.swing(),
            previous,
            since: change.beat,
        }
    }

    pub(super) fn swing(&self, now: u64) -> TrackSwing {
        // The player publishes before rendering the buffer. Include a
        // change due on its first frame, even when the beat rounded up.
        if let Some(change) = self.pending
            && self.next_index == change.index
            && self.is_due(now)
        {
            return self.changed(change);
        }
        let current = self.step.swing();
        let (since, previous) = self.previous.unwrap_or((0, [current; 3]));
        TrackSwing {
            current,
            previous,
            since,
        }
    }

    /// Points at step `index`, or at nothing.
    pub(super) fn point_at(&mut self, index: Option<u64>) {
        self.next_index = index.unwrap_or(0);
        if let Some(change) = self.pending
            && self.next_index > change.index
        {
            self.previous = Some((change.beat, self.changed(change).previous));
            self.step = change.step;
            self.pending = None;
        }
        self.next_frame = index
            .and_then(|index| self.step.time_of(index))
            .and_then(|time| self.clock.frame_of(time));
    }
}

/// A rejoining track moves to the master position, but still finishes
/// the current beat with the same swing. Only a new track starts afresh.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Transition {
    New,
    Continue,
    Rejoin,
}

/// Puts a track on a new clock from `now` (frames since playback began).
pub(super) fn replace_lane(
    lane: &mut Lane,
    step: Option<StepDuration>,
    clock: Clock,
    now: u64,
    transition: Transition,
) {
    let due_from = if transition != Transition::Continue {
        clock.anchor
    } else if now == lane.base {
        // Nothing was rendered since the last change, so what was due still is.
        lane.due_from
    } else {
        let rendered = now.saturating_sub(lane.base);
        lane.clock.unrendered_from(rendered).unwrap_or(clock.anchor)
    };
    let before = if lane.base == now {
        lane.before_edits
    } else {
        lane.step
    };
    let established = transition != Transition::New && now > 0;
    let same_grid = established && step.is_some_and(|new| new.beats() == before.beats());
    let pending = step.and_then(|new| {
        // A written grid can change immediately. While a swing edit waits,
        // keep the spacing already heard where the new grid supports it.
        let active = if same_grid {
            before
        } else if established && lane.pending.is_some() {
            new.swung(before.swing())
        } else {
            return None;
        };
        Change::between(active, new, due_from).map(|change| (active, change))
    });
    let (active, pending) = pending.map_or((step, None), |(old, change)| (Some(old), Some(change)));
    *lane = Lane {
        before_edits: if established {
            before
        } else {
            active.unwrap_or(StepDuration::QUARTER)
        },
        pending,
        previous: if same_grid && transition == Transition::Continue {
            lane.previous
        } else {
            None
        },
        contacts: lane.contacts,
        ..Lane::start(clock, now, active, due_from)
    };
}
