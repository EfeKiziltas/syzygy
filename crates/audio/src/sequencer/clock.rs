//! Musical time in frames, for the whole pattern and for each track.

use crate::sound::Contact;
use num_traits::{CheckedAdd as _, CheckedSub as _};
use syzygy_engine::{Beats, Step, StepDuration, Tempo, frame_at, lcm};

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

/// The step on this grid and the earlier spacing still on its way to the speakers.
#[derive(Debug, Clone, Copy)]
struct Spacing {
    step: StepDuration,
    /// Frame of each change and the grid just before it, newest first.
    previous: [(u64, StepDuration); 3],
}

impl Spacing {
    const fn new(step: StepDuration) -> Self {
        Self {
            step,
            previous: [(0, step); 3],
        }
    }

    fn changed(self, frame: u64, step: StepDuration) -> Self {
        let [last, earlier, _] = self.previous;
        Self {
            step,
            previous: [(frame, self.step), last, earlier],
        }
    }

    /// Rewind the changes that are still travelling to the speakers.
    /// The last change we cross is the first one the listener will hear.
    fn heard(self, now: u64, delay: u64) -> (StepDuration, Option<u64>) {
        let mut step = self.step;
        let mut next = None;
        for (start, old) in self.previous {
            let age = now.saturating_sub(start);
            if start == 0 || age >= delay {
                break;
            }
            step = old;
            next = Some(delay - age);
        }
        (step, next)
    }
}

/// State immediately before the first edit at a frame. Undoing a switch
/// to the master must restore the local position as well as the old grid.
#[derive(Debug, Clone, Copy)]
struct Before {
    anchor: Beats,
    due_from: Beats,
    spacing: Spacing,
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
    spacing: Spacing,
    /// Spacing before any edits at this frame. Several arrangements can
    /// arrive together, including an edit and its Undo. A new lane has
    /// no earlier spacing until it has actually played.
    before_edits: Option<Before>,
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
            spacing: Spacing::new(StepDuration::QUARTER),
            before_edits: None,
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
            lane.spacing = Spacing::new(step);
            lane.point_at(step.first_index_at_or_after(due_from));
        }
        lane
    }

    /// Repeated edits at the same instant all start from the last audible clock.
    pub(super) fn anchor_at_edit(&self, now: u64) -> Option<Beats> {
        if self.base == now {
            Some(
                self.before_edits
                    .map_or(self.clock.anchor, |old| old.anchor),
            )
        } else {
            self.clock.position_after(now.saturating_sub(self.base))
        }
    }

    /// Step in beats of this track's clock.
    pub(super) fn step(&self) -> StepDuration {
        self.spacing.step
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

    /// Spacing heard at the output, including a change due on the first
    /// frame of the buffer about to be rendered.
    pub(super) fn heard_step(&self, now: u64, delay: u64) -> (StepDuration, Option<u64>) {
        if let Some(change) = self.pending
            && self.next_index == change.index
            && self.is_due(now)
        {
            return self.spacing.changed(now, change.step).heard(now, delay);
        }
        self.spacing.heard(now, delay)
    }

    /// Points at step `index`, or at nothing.
    pub(super) fn point_at(&mut self, index: Option<u64>) {
        self.next_index = index.unwrap_or(0);
        if let Some(change) = self.pending
            && self.next_index > change.index
        {
            let frame = self.base.saturating_add(self.next_frame.unwrap_or(0));
            self.spacing = self.spacing.changed(frame, change.step);
            self.pending = None;
        }
        self.next_frame = index
            .and_then(|index| self.spacing.step.time_of(index))
            .and_then(|time| self.clock.frame_of(time));
    }
}

/// A rejoining track moves to the master position, but still finishes
/// the current beat with the same swing. Only a new track starts afresh.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Transition {
    New(Beats),
    Continue,
    /// Earliest time still due on the master, including rounding at the boundary.
    Rejoin(Beats),
}

/// Puts a track on a new clock from `now` (frames since playback began).
pub(super) fn replace_lane(
    lane: &mut Lane,
    step: Option<StepDuration>,
    clock: Clock,
    now: u64,
    transition: Transition,
) {
    let before = match transition {
        Transition::New(_) => None,
        Transition::Continue | Transition::Rejoin(_) if now == lane.base => lane.before_edits,
        Transition::Continue | Transition::Rejoin(_) => {
            let anchor = match transition {
                Transition::Rejoin(_) => lane.anchor_at_edit(now).unwrap_or(clock.anchor),
                Transition::Continue | Transition::New(_) => clock.anchor,
            };
            let rendered = now.saturating_sub(lane.base);
            Some(Before {
                anchor,
                due_from: lane.clock.unrendered_from(rendered).unwrap_or(anchor),
                spacing: lane.spacing,
            })
        }
    };
    let due_from = match transition {
        Transition::New(due) | Transition::Rejoin(due) => due,
        Transition::Continue => before.map_or(lane.due_from, |old| old.due_from),
    };
    // Finish the current beat on the same grid. A new note length takes
    // effect immediately, including its own swing eligibility. An edit
    // undone in the queue has neither sounded nor erased earlier history.
    let mut next = match (before.map(|old| old.spacing), step) {
        (Some(old), Some(new)) if old.step.beats() == new.beats() => {
            let mut next = Lane::start(clock, now, Some(old.step), due_from);
            next.spacing = old;
            next.pending = Change::between(old.step, new, due_from);
            next
        }
        (Some(old), Some(new)) => {
            let mut next = Lane::start(clock, now, step, due_from);
            next.spacing = old.changed(now, new);
            next
        }
        (None, _) | (_, None) => Lane::start(clock, now, step, due_from),
    };
    next.before_edits = before;
    next.contacts = lane.contacts;
    *lane = next;
}
