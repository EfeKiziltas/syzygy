use std::fmt;

use num_rational::Ratio;
use num_traits::CheckedMul;

use crate::cell::Cell;
use crate::time::{Beats, StepDuration};

/// A drum or cymbal that a track plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Instrument {
    /// Bass drum.
    Kick,
    /// Snare drum.
    Snare,
    /// Hi-hat.
    HiHat,
    /// Ride cymbal.
    Ride,
    /// Bell of the ride cymbal.
    RideBell,
}

impl Instrument {
    /// Every instrument, in display order.
    pub const ALL: [Self; 5] = [
        Self::Kick,
        Self::Snare,
        Self::HiHat,
        Self::Ride,
        Self::RideBell,
    ];

    /// The human-readable name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Kick => "Kick",
            Self::Snare => "Snare",
            Self::HiHat => "Hi-hat",
            Self::Ride => "Ride",
            Self::RideBell => "Ride bell",
        }
    }
}

impl fmt::Display for Instrument {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// One limb: an instrument, a looping cell, and how long each step lasts.
///
/// Tracks with the same step duration but different cell lengths make
/// polymetry. Tracks with different step durations make polyrhythm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    /// The instrument this track plays.
    pub instrument: Instrument,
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
        self.step.beats().checked_mul(&Ratio::from_integer(index))
    }

    /// The smallest step index that starts at or after `time`, or `None` on overflow.
    #[must_use]
    pub fn first_step_at_or_after(&self, time: Beats) -> Option<u64> {
        // ceil(time / step) = ceil((time.numer * step.denom) / (time.denom * step.numer)),
        // worked out in u128 where the products cannot overflow.
        let step = self.step.beats();
        let numerator = u128::from(*time.numer()) * u128::from(*step.denom());
        let denominator = u128::from(*time.denom()) * u128::from(*step.numer());
        if denominator == 0 {
            return None;
        }
        u64::try_from(numerator.div_ceil(denominator)).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(text: &str, step: StepDuration) -> Result<Track, crate::CellError> {
        Ok(Track {
            instrument: Instrument::Ride,
            cell: text.parse()?,
            step,
        })
    }

    #[test]
    fn instrument_names() {
        assert_eq!(Instrument::ALL.len(), 5);
        assert_eq!(Instrument::HiHat.name(), "Hi-hat");
        assert_eq!(Instrument::RideBell.to_string(), "Ride bell");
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
    fn a_malformed_time_has_no_step_index() -> Result<(), crate::CellError> {
        let ride = track("X", StepDuration::SIXTEENTH)?;
        // A time whose denominator is zero is not a time at all.
        assert_eq!(ride.first_step_at_or_after(Beats::new_raw(1, 0)), None);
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
