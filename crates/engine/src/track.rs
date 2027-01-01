use num_rational::Ratio;
use num_traits::CheckedMul;

use crate::cell::Cell;
use crate::part::Part;
use crate::step::Step;
use crate::time::{Beats, StepDuration, Tempo};

/// A sounding step with its position in the full sequence, including rests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexedStroke {
    /// Absolute index since the start of playback, across every cell repeat.
    pub index: u64,
    /// Onset in beats.
    pub time: Beats,
    /// Strength of the stroke.
    pub step: Step,
}

/// One limb: what it plays, a looping cell, and how long each step lasts.
///
/// Tracks with the same step duration but different cell lengths make
/// polymetry. Tracks with different step durations make polyrhythm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    /// What this track plays.
    pub part: Part,
    /// The steps that loop forever.
    pub cell: Cell,
    /// How long each step lasts, in beats.
    pub step: StepDuration,
}

impl Track {
    /// When both cell and swing return to their start, or `None` on overflow.
    #[must_use]
    pub fn cycle(&self) -> Option<Beats> {
        self.cycle_on(self.step)
    }

    fn cycle_on(&self, grid: StepDuration) -> Option<Beats> {
        let length = u64::try_from(self.cell.len().get()).ok()?;
        let steps = crate::lcm(length, grid.period())?;
        grid.beats().checked_mul(&Ratio::from_integer(steps))
    }

    /// Does this track sound at the same phase as a fresh start at the
    /// given rates? Supply the local grid actually playing and both exact
    /// clocks at the same instant. A whole cell may be only half a swing pair.
    /// Returns `None` on overflow or a malformed beat fraction.
    #[must_use]
    pub fn in_phase_on(
        &self,
        grid: StepDuration,
        (local, own): (Beats, Tempo),
        (master, bpm): (Beats, Tempo),
    ) -> Option<bool> {
        // The offset in local beats is |local - master × own / bpm|.
        // Widen before multiplying. Clock denominators divide 60 × sample
        // rate, but external callers can supply arbitrary beat fractions.
        let product = |a: u64, b: u64, rate: Tempo| {
            (u128::from(a) * u128::from(b)).checked_mul(u128::from(rate.bpm()))
        };
        let denominator = product(*local.denom(), *master.denom(), bpm)?;
        if denominator == 0 {
            return None;
        }
        let actual = product(*local.numer(), *master.denom(), bpm)?;
        let fresh = product(*master.numer(), *local.denom(), own)?;
        if actual == fresh {
            return Some(true);
        }
        let offset = Ratio::new(actual.abs_diff(fresh), denominator);
        let cycle = self.cycle_on(grid)?;
        // Both fractions are reduced. Test for a whole number of cycles
        // without multiplying two more potentially large fractions.
        Some(
            offset.numer().is_multiple_of(u128::from(*cycle.numer()))
                && u128::from(*cycle.denom()).is_multiple_of(*offset.denom()),
        )
    }

    /// The start time of the step with the given absolute `index`, or `None` on overflow.
    #[must_use]
    pub fn step_time(&self, index: u64) -> Option<Beats> {
        self.step.time_of(index)
    }

    /// The smallest step index that starts at or after `time`, or `None` on overflow.
    #[must_use]
    pub fn first_step_at_or_after(&self, time: Beats) -> Option<u64> {
        self.step.first_index_at_or_after(time)
    }

    /// Every sounding step with `from <= time < to`, with its time, in order.
    ///
    /// Rests are skipped. A `from` or `to` whose denominator is zero (only
    /// [`Ratio::new_raw`] can build one) is not a time, and gives nothing. The
    /// strokes end where a step time overflows. Nothing is stored, so they can be
    /// counted however many there are.
    pub fn strokes(&self, from: Beats, to: Beats) -> impl Iterator<Item = (Beats, Step)> + '_ {
        self.indexed_strokes(from, to)
            .map(|stroke| (stroke.time, stroke.step))
    }

    /// Like [`Self::strokes`], but also yields each step's absolute index.
    /// Use it for [`StepDuration::duration_at`]. Counting just the strokes
    /// would lose the swing phase across rests and odd-length cells.
    pub fn indexed_strokes(
        &self,
        from: Beats,
        to: Beats,
    ) -> impl Iterator<Item = IndexedStroke> + '_ {
        // Comparing a malformed fraction would divide by zero.
        let first = if *to.denom() == 0 || !self.cell.steps().iter().any(|step| step.is_sounding())
        {
            None
        } else {
            self.first_step_at_or_after(from)
        };
        std::iter::successors(first, |index| index.checked_add(1))
            .map_while(|index| {
                Some(IndexedStroke {
                    index,
                    time: self.step_time(index)?,
                    step: self.cell.step_at(index),
                })
            })
            .take_while(move |stroke| stroke.time < to)
            .filter(|stroke| stroke.step.is_sounding())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instrument::Instrument;

    fn track(text: &str, step: StepDuration) -> Result<Track, crate::CellError> {
        Ok(Track {
            part: Instrument::Ride.into(),
            cell: text.parse()?,
            step,
        })
    }

    #[test]
    fn indices_survive_a_late_start_rests_and_odd_repeats() -> Result<(), crate::CellError> {
        use crate::{Swing, SwingAmount};
        let grid = StepDuration::EIGHTH.swung(Swing::Eighth(SwingAmount::DEFAULT));
        let ride = track(".X.", grid)?;
        let hits: Vec<_> = ride
            .indexed_strokes(Beats::new(1, 1), Beats::new(5, 1))
            .collect();
        assert_eq!(
            hits,
            [
                IndexedStroke {
                    index: 4,
                    time: Beats::new(2, 1),
                    step: Step::Accent
                },
                IndexedStroke {
                    index: 7,
                    time: Beats::new(18, 5),
                    step: Step::Accent
                },
            ]
        );
        Ok(())
    }

    #[test]
    fn cycle_of_five_sixteenths() -> Result<(), crate::CellError> {
        let ride = track("X.xx.", StepDuration::SIXTEENTH)?;
        assert_eq!(ride.cycle(), Some(Beats::new(5, 4)));
        Ok(())
    }

    #[test]
    fn equal_elapsed_times_align_even_when_the_cycle_would_overflow()
    -> Result<(), Box<dyn std::error::Error>> {
        let local = (Beats::new(3, 2), Tempo::new(180)?);
        let master = (Beats::from_integer(1), Tempo::new(120)?);
        let track = track("X.", StepDuration::new(u64::MAX, 1)?)?;
        assert_eq!(track.cycle(), None);
        assert_eq!(track.in_phase_on(track.step, local, master), Some(true));
        Ok(())
    }

    #[test]
    fn phase_needs_the_entire_swing_period_and_valid_clocks()
    -> Result<(), Box<dyn std::error::Error>> {
        use crate::{Swing, SwingAmount};
        let track = track("X.", StepDuration::SIXTEENTH)?;
        let rate = Tempo::new(120)?;
        let local = (Beats::new(3, 2), rate);
        let master = (Beats::from_integer(1), rate);
        let pair = track.step.swung(Swing::Sixteenth(SwingAmount::DEFAULT));
        let four = track.step.swung(Swing::Eighth(SwingAmount::DEFAULT));
        assert_eq!(track.in_phase_on(pair, local, master), Some(true));
        assert_eq!(track.in_phase_on(four, local, master), Some(false));
        assert_eq!(track.in_phase_on(four, master, local), Some(false));
        assert_eq!(
            track.in_phase_on(pair, (Beats::new_raw(1, 0), rate), master),
            None
        );
        let tiny = (Beats::new(1, u64::MAX), rate);
        let huge = (Beats::from_integer(u64::MAX), rate);
        assert_eq!(track.in_phase_on(pair, tiny, tiny), None);
        assert_eq!(track.in_phase_on(pair, huge, tiny), None);
        assert_eq!(track.in_phase_on(pair, tiny, huge), None);
        assert_eq!(
            track.in_phase_on(StepDuration::new(u64::MAX, 1)?, local, master),
            None
        );
        Ok(())
    }

    #[test]
    fn step_time_in_triplets() -> Result<(), crate::CellError> {
        let ride = track("X", StepDuration::EIGHTH_TRIPLET)?;
        assert_eq!(ride.step_time(6), Some(Beats::from_integer(2)));
        Ok(())
    }

    #[test]
    fn step_time_overflow_is_none() -> Result<(), Box<dyn std::error::Error>> {
        let ride = track("X", StepDuration::new(2, 1)?)?;
        assert_eq!(ride.step_time(u64::MAX), None);
        Ok(())
    }

    #[test]
    fn first_step_at_or_after() -> Result<(), crate::CellError> {
        let ride = track("X", StepDuration::SIXTEENTH)?;
        // Exact hit: 1/2 beat is step 2.
        assert_eq!(ride.first_step_at_or_after(Beats::new(1, 2)), Some(2));
        // Between steps 1 and 2: the next one is step 2.
        assert_eq!(ride.first_step_at_or_after(Beats::new(3, 8)), Some(2));
        assert_eq!(ride.first_step_at_or_after(Beats::from_integer(0)), Some(0));
        Ok(())
    }

    #[test]
    fn a_silent_cell_skips_the_whole_span() -> Result<(), crate::CellError> {
        let silent = track("....", StepDuration::QUARTER)?;
        let mut strokes = silent.indexed_strokes(Beats::from_integer(0), Beats::from_integer(4096));
        // Already empty before next() could walk through any rests.
        assert_eq!(strokes.size_hint(), (0, Some(0)));
        assert!(strokes.next().is_none());
        Ok(())
    }

    #[test]
    fn strokes_leave_out_the_rests_and_the_end() -> Result<(), crate::CellError> {
        let ride = track("X.g", StepDuration::EIGHTH)?;
        let strokes: Vec<_> = ride
            .strokes(Beats::new(1, 2), Beats::from_integer(3))
            .collect();
        // Steps 0, 2, 3 and 5 sound; step 0 is before the start, step 6 is the end.
        assert_eq!(
            strokes,
            [
                (Beats::from_integer(1), Step::Ghost),
                (Beats::new(3, 2), Step::Accent),
                (Beats::new(5, 2), Step::Ghost),
            ]
        );
        Ok(())
    }

    #[test]
    fn strokes_between_times_that_are_none_are_none() -> Result<(), crate::CellError> {
        let ride = track("X", StepDuration::QUARTER)?;
        let (zero, one) = (Beats::from_integer(0), Beats::from_integer(1));
        let malformed = Beats::new_raw(1, 0);
        assert_eq!(ride.strokes(zero, one).count(), 1);
        assert_eq!(ride.strokes(malformed, one).count(), 0);
        assert_eq!(ride.strokes(zero, malformed).count(), 0);
        Ok(())
    }
}
