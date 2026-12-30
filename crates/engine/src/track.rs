use num_rational::Ratio;
use num_traits::CheckedMul;

use crate::cell::Cell;
use crate::part::Part;
use crate::step::Step;
use crate::time::{Beats, StepDuration};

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
        let length = u64::try_from(self.cell.len().get()).ok()?;
        self.step
            .beats()
            .checked_mul(&Ratio::from_integer(crate::lcm(
                length,
                self.step.period(),
            )?))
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
        let first = if *to.denom() == 0 {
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
