use num_rational::Ratio;
use num_traits::CheckedMul;

use crate::cell::Cell;
use crate::part::Part;
use crate::time::{Beats, StepDuration};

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
    /// How long one pass through the cell lasts, or `None` on overflow.
    #[must_use]
    pub fn cycle(&self) -> Option<Beats> {
        let length = u64::try_from(self.cell.len().get()).ok()?;
        self.step.beats().checked_mul(&Ratio::from_integer(length))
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
}
