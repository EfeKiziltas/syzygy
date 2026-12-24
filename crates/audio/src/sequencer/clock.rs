//! Musical time in frames, for the whole pattern and for each track.

use num_traits::{CheckedAdd as _, CheckedSub as _};
use syzygy_engine::{Beats, StepDuration, Tempo, frame_at};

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
pub(super) struct Lane {
    /// Maps the beats of this track to frames since `base`.
    pub(super) clock: Clock,
    /// The frame, counted since playback began, at which the clock's anchor holds.
    pub(super) base: u64,
    /// One step of the track, in the beats of `clock`.
    pub(super) step: StepDuration,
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
    pub(super) fn start(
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
    pub(super) fn point_at(&mut self, index: Option<u64>) {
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
pub(super) fn replace_lane(
    lane: &mut Lane,
    step: Option<StepDuration>,
    clock: Clock,
    now: u64,
    continues: bool,
) {
    let carry = continues.then(|| (lane.clock, now.saturating_sub(lane.base)));
    *lane = Lane::start(clock, now, step, carry);
}
