use crate::swing::{StepTiming, Swing};
use num_rational::Ratio;
use num_traits::{CheckedAdd, CheckedMul, ToPrimitive};
use thiserror::Error;

/// A point in time or a duration, measured in beats (quarter notes).
///
/// Musical time is kept as an exact fraction, so polyrhythms never drift.
pub type Beats = Ratio<u64>;

/// A display reading on a track's grid, before wrapping to its cell.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StepPosition {
    /// Step containing the supplied beat, starting at zero.
    pub index: u64,
    /// First beat of the following step, strictly after the supplied beat.
    pub next_boundary: f64,
}

/// Nominal length of a step in beats, with its placement within a swing pair.
/// The length is always greater than zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StepDuration(Beats, StepTiming);

/// Reasons a time value cannot be built.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TimeError {
    /// A step duration must be greater than zero.
    #[error("a step duration must be greater than zero")]
    ZeroDuration,
    /// The tempo is outside the supported range.
    #[error("tempo {0} bpm is outside the supported range of 20 to 400")]
    TempoOutOfRange(u16),
}

impl StepDuration {
    /// One quarter note: 1 beat.
    pub const QUARTER: Self = Self(Ratio::new_raw(1, 1), StepTiming::Straight);
    /// One eighth note: 1/2 beat.
    pub const EIGHTH: Self = Self(Ratio::new_raw(1, 2), StepTiming::Straight);
    /// One eighth-note triplet: 1/3 beat.
    pub const EIGHTH_TRIPLET: Self = Self(Ratio::new_raw(1, 3), StepTiming::Straight);
    /// One sixteenth note: 1/4 beat.
    pub const SIXTEENTH: Self = Self(Ratio::new_raw(1, 4), StepTiming::Straight);

    /// Builds the duration `numer / denom` beats, reduced to lowest terms.
    ///
    /// # Errors
    ///
    /// Returns [`TimeError::ZeroDuration`] when `numer` or `denom` is zero.
    pub fn new(numer: u64, denom: u64) -> Result<Self, TimeError> {
        if numer == 0 || denom == 0 {
            Err(TimeError::ZeroDuration)
        } else {
            Ok(Self(Ratio::new(numer, denom), StepTiming::Straight))
        }
    }

    /// The duration of one stroke when `strokes` evenly spaced strokes share `beats` beats.
    ///
    /// For example `tuplet(5, 4)` is five strokes in the space of four beats.
    ///
    /// # Errors
    ///
    /// Returns [`TimeError::ZeroDuration`] when `strokes` or `beats` is zero.
    pub fn tuplet(strokes: u64, beats: u64) -> Result<Self, TimeError> {
        Ok(Self(Self::new(beats, strokes)?.0, StepTiming::Tuplet))
    }

    /// Apply swing in the track's own beats, before [`at_tempo`](Self::at_tempo).
    /// Explicit tuplets keep their even spacing even if their length is
    /// the same as an eighth or a sixteenth.
    #[must_use]
    pub fn swung(self, swing: Swing) -> Self {
        if self.1 == StepTiming::Tuplet {
            return self;
        }
        let timing = match swing {
            Swing::Eighth(amount) if self.0 == Self::EIGHTH.0 => StepTiming::Eighths(amount),
            Swing::Eighth(amount) if self.0 == Self::SIXTEENTH.0 => StepTiming::Fours(amount),
            Swing::Sixteenth(amount) if self.0 == Self::SIXTEENTH.0 => {
                StepTiming::Sixteenths(amount)
            }
            Swing::Straight | Swing::Eighth(_) | Swing::Sixteenth(_) => StepTiming::Straight,
        };
        Self(self.0, timing)
    }

    /// Keep only the spacing the audio and overview need. Once the grid
    /// has chosen its swing, a straight tuplet needs no special treatment.
    #[must_use]
    pub const fn resolved(self) -> Self {
        match self.1 {
            StepTiming::Tuplet => Self(self.0, StepTiming::Straight),
            StepTiming::Straight
            | StepTiming::Eighths(_)
            | StepTiming::Sixteenths(_)
            | StepTiming::Fours(_) => self,
        }
    }

    /// Rescale a resolved grid to a new nominal length without reinterpreting
    /// its pairs. A scaled eighth and two scaled sixteenths can have the same
    /// nominal step length but a different phase within the pair.
    #[must_use]
    pub const fn scaled_to(self, length: Self) -> Self {
        Self(length.0, self.1)
    }

    /// The swing being played, expressed in the original track's notes.
    #[must_use]
    pub const fn swing(self) -> Swing {
        match self.1 {
            StepTiming::Straight | StepTiming::Tuplet => Swing::Straight,
            StepTiming::Eighths(amount) | StepTiming::Fours(amount) => Swing::Eighth(amount),
            StepTiming::Sixteenths(amount) => Swing::Sixteenth(amount),
        }
    }

    /// Steps before the same spacing starts again, including rests.
    #[must_use]
    pub const fn period(self) -> u64 {
        self.1.period()
    }

    /// Actual length of step `index`, or `None` on overflow.
    #[must_use]
    pub fn duration_at(self, index: u64) -> Option<Beats> {
        if self.period() == 1 {
            return Some(self.0);
        }
        let phase = index % self.period();
        let length = Beats::from_integer(1) + self.1.offset(phase + 1) - self.1.offset(phase);
        self.0.checked_mul(&length)
    }

    /// The shortest gap between steps. The last step in a pair is short.
    #[must_use]
    pub fn shortest(self) -> Option<Beats> {
        self.duration_at(self.period() - 1)
    }

    /// The nominal duration in beats, averaged over a whole pair.
    #[must_use]
    pub const fn beats(self) -> Beats {
        self.0
    }

    /// Nominal width in beats for drawing the editing grid.
    #[must_use]
    pub fn nominal_beats_f64(self) -> f64 {
        self.0.to_f64().unwrap_or(f64::INFINITY)
    }

    /// The step containing `beats` and the next change, for display only.
    /// A boundary belongs to the step starting there. Negative, non-finite
    /// and unrepresentable positions give `None`. Scheduling and export use
    /// the exact fractions from [`Self::time_of`] and [`Self::duration_at`].
    #[must_use]
    pub fn position_at(self, beats: f64) -> Option<StepPosition> {
        if beats < 0.0 {
            return None;
        }
        // Division only estimates the index (1.2 / 0.2 can fall below 6).
        // Start at the nearest nominal edge and walk back over actual
        // boundaries. Swing can delay an edge by at most one nominal step.
        let mut index = (beats / self.nominal_beats_f64()).round().to_u64()?;
        let mut edge = self.time_of(index)?.to_f64()?;
        while edge > beats {
            index = index.checked_sub(1)?;
            let previous = self.time_of(index)?.to_f64()?;
            if previous <= beats {
                return Some(StepPosition {
                    index,
                    next_boundary: edge,
                });
            }
            edge = previous;
        }
        let next_boundary = self.time_of(index.checked_add(1)?)?.to_f64()?;
        (next_boundary > beats).then_some(StepPosition {
            index,
            next_boundary,
        })
    }

    /// The start time of the step with the given absolute `index`, or `None` on overflow.
    #[must_use]
    pub fn time_of(self, index: u64) -> Option<Beats> {
        let mut steps = Ratio::from_integer(index);
        let offset = self.1.offset(index);
        if *offset.numer() != 0 {
            steps = steps.checked_add(&offset)?;
        }
        self.0.checked_mul(&steps)
    }

    /// The smallest step index that starts at or after `time`, or `None` on overflow.
    ///
    /// Also `None` for a `time` whose denominator is zero, which is not a time
    /// at all (only [`Ratio::new_raw`] can build one).
    #[must_use]
    pub fn first_index_at_or_after(self, time: Beats) -> Option<u64> {
        // ceil(time / step) = ceil((time.numer * step.denom) / (time.denom * step.numer)),
        // worked out in u128 where the products cannot overflow.
        let numerator = u128::from(*time.numer()) * u128::from(*self.0.denom());
        let denominator = u128::from(*time.denom()) * u128::from(*self.0.numer());
        // The step is never zero, so only a malformed `time` makes this zero.
        if denominator == 0 {
            return None;
        }
        let next = u64::try_from(numerator.div_ceil(denominator)).ok()?;
        // Only the preceding step could have been delayed into this range.
        if self.period() > 1 && next > 0 && self.time_of(next - 1)? >= time {
            return Some(next - 1);
        }
        Some(next)
    }

    /// This step's length in master beats, when it is played at its own tempo.
    ///
    /// A track that runs at `own` BPM while the master runs at `master` BPM
    /// plays faster or slower than the master beats. Its step of `d` beats
    /// lasts `d * master / own` master beats, an exact fraction. Returns
    /// `None` if that does not fit in the fraction type.
    #[must_use]
    pub fn at_tempo(self, own: Tempo, master: Tempo) -> Option<Self> {
        let numer = (*self.0.numer()).checked_mul(u64::from(master.bpm()))?;
        let denom = (*self.0.denom()).checked_mul(u64::from(own.bpm()))?;
        // Neither number is zero, so `Ratio::new` cannot divide by zero.
        Some(Self(Ratio::new(numer, denom), self.1))
    }
}

/// A tempo in whole beats per minute.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Tempo(u16);

impl Tempo {
    /// Slowest supported tempo.
    pub const MIN_BPM: u16 = 20;
    /// Fastest supported tempo.
    pub const MAX_BPM: u16 = 400;

    /// Builds a tempo from beats per minute.
    ///
    /// # Errors
    ///
    /// Returns [`TimeError::TempoOutOfRange`] when `bpm` is outside
    /// [`Tempo::MIN_BPM`] to [`Tempo::MAX_BPM`].
    pub fn new(bpm: u16) -> Result<Self, TimeError> {
        if (Self::MIN_BPM..=Self::MAX_BPM).contains(&bpm) {
            Ok(Self(bpm))
        } else {
            Err(TimeError::TempoOutOfRange(bpm))
        }
    }

    /// Builds a tempo from beats per minute, moved into
    /// [`Tempo::MIN_BPM`] to [`Tempo::MAX_BPM`] if it is outside.
    ///
    /// For values that come from a control that has no say in the range, so
    /// there is nothing to refuse.
    #[must_use]
    pub const fn clamped(bpm: u16) -> Self {
        if bpm < Self::MIN_BPM {
            Self(Self::MIN_BPM)
        } else if bpm > Self::MAX_BPM {
            Self(Self::MAX_BPM)
        } else {
            Self(bpm)
        }
    }

    /// The tempo in beats per minute.
    #[must_use]
    pub const fn bpm(self) -> u16 {
        self.0
    }
}

/// The audio frame index at which a beat position falls.
///
/// Computes `round(time * 60 * sample_rate / bpm)` exactly in integer
/// arithmetic, rounding halves up. Each position is rounded on its own from an
/// exact value, so rounding error never accumulates. Returns `None` if the
/// result does not fit in a `u64`.
#[must_use]
pub fn frame_at(time: Beats, tempo: Tempo, sample_rate: u32) -> Option<u64> {
    // Widest inputs: 64 bits * 6 bits * 32 bits, which fits in a u128 with room to spare.
    let numerator = u128::from(*time.numer()) * 60 * u128::from(sample_rate);
    let denominator = u128::from(*time.denom()) * u128::from(tempo.bpm());
    // Adding half the denominator before dividing rounds halves up.
    let doubled = denominator * 2;
    let frames = (numerator * 2 + denominator).checked_div(doubled)?;
    u64::try_from(frames).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn zero_duration_rejected() {
        assert_eq!(StepDuration::new(0, 4), Err(TimeError::ZeroDuration));
        assert_eq!(StepDuration::new(1, 0), Err(TimeError::ZeroDuration));
        assert_eq!(StepDuration::tuplet(0, 4), Err(TimeError::ZeroDuration));
    }

    #[test]
    fn new_reduces() -> Result<(), TimeError> {
        assert_eq!(StepDuration::new(2, 8)?, StepDuration::SIXTEENTH);
        Ok(())
    }

    #[test]
    fn tuplet_five_in_four() -> Result<(), TimeError> {
        assert_eq!(StepDuration::tuplet(5, 4)?.beats(), Beats::new(4, 5));
        Ok(())
    }

    #[test]
    fn presets() {
        assert_eq!(StepDuration::QUARTER.beats(), Beats::from_integer(1));
        assert_eq!(StepDuration::EIGHTH.beats(), Beats::new(1, 2));
        assert_eq!(StepDuration::EIGHTH_TRIPLET.beats(), Beats::new(1, 3));
        assert_eq!(StepDuration::SIXTEENTH.beats(), Beats::new(1, 4));
    }

    #[test]
    fn steps_are_counted_from_exact_times() -> Result<(), TimeError> {
        let triplet = StepDuration::EIGHTH_TRIPLET;
        assert_eq!(triplet.time_of(6), Some(Beats::from_integer(2)));
        assert_eq!(triplet.time_of(1), Some(Beats::new(1, 3)));
        // Exact hit, between two steps, and the start.
        assert_eq!(
            triplet.first_index_at_or_after(Beats::from_integer(2)),
            Some(6)
        );
        assert_eq!(triplet.first_index_at_or_after(Beats::new(1, 2)), Some(2));
        assert_eq!(
            triplet.first_index_at_or_after(Beats::from_integer(0)),
            Some(0)
        );
        assert_eq!(StepDuration::new(2, 1)?.time_of(u64::MAX), None);
        Ok(())
    }

    #[test]
    fn a_malformed_time_has_no_step_index_and_no_frame() {
        // A fraction whose denominator is zero is not a time at all.
        let malformed = Beats::new_raw(1, 0);
        assert_eq!(
            StepDuration::SIXTEENTH.first_index_at_or_after(malformed),
            None
        );
        assert_eq!(frame_at(malformed, Tempo(120), 48_000), None);
    }

    #[test]
    fn at_tempo_is_identity_for_equal_tempos() -> Result<(), TimeError> {
        let tempo = Tempo::new(133)?;
        assert_eq!(
            StepDuration::EIGHTH_TRIPLET.at_tempo(tempo, tempo),
            Some(StepDuration::EIGHTH_TRIPLET)
        );
        Ok(())
    }

    #[test]
    fn at_tempo_scales_by_the_ratio() -> Result<(), TimeError> {
        // Twice as fast as the master: half as many master beats.
        assert_eq!(
            StepDuration::SIXTEENTH.at_tempo(Tempo::new(120)?, Tempo::new(60)?),
            Some(StepDuration::new(1, 8)?)
        );
        // Half as fast as the master: twice as many master beats.
        assert_eq!(
            StepDuration::SIXTEENTH.at_tempo(Tempo::new(60)?, Tempo::new(120)?),
            Some(StepDuration::new(1, 2)?)
        );
        Ok(())
    }

    #[test]
    fn at_tempo_overflow_is_none() -> Result<(), TimeError> {
        let huge = StepDuration::new(u64::MAX, 1)?;
        assert_eq!(huge.at_tempo(Tempo::new(20)?, Tempo::new(400)?), None);
        Ok(())
    }

    #[test]
    fn tempo_range() -> Result<(), TimeError> {
        assert_eq!(Tempo::new(19), Err(TimeError::TempoOutOfRange(19)));
        assert_eq!(Tempo::new(401), Err(TimeError::TempoOutOfRange(401)));
        assert_eq!(Tempo::new(20)?.bpm(), 20);
        assert_eq!(Tempo::new(400)?.bpm(), 400);
        Ok(())
    }

    #[test]
    fn a_clamped_tempo_is_moved_into_the_range() -> Result<(), TimeError> {
        assert_eq!(Tempo::clamped(0), Tempo::new(20)?);
        assert_eq!(Tempo::clamped(19), Tempo::new(20)?);
        assert_eq!(Tempo::clamped(120), Tempo::new(120)?);
        assert_eq!(Tempo::clamped(401), Tempo::new(400)?);
        assert_eq!(Tempo::clamped(u16::MAX), Tempo::new(400)?);
        Ok(())
    }

    #[test]
    fn frame_at_whole_beat() -> Result<(), TimeError> {
        let tempo = Tempo::new(120)?;
        assert_eq!(
            frame_at(Beats::from_integer(1), tempo, 48_000),
            Some(24_000)
        );
        assert_eq!(frame_at(Beats::from_integer(0), tempo, 48_000), Some(0));
        Ok(())
    }

    #[test]
    fn frame_at_third_of_a_beat() -> Result<(), TimeError> {
        let tempo = Tempo::new(120)?;
        assert_eq!(frame_at(Beats::new(1, 3), tempo, 44_100), Some(7_350));
        Ok(())
    }

    #[test]
    fn frame_at_rounds_to_nearest() -> Result<(), TimeError> {
        let tempo = Tempo::new(120)?;
        // 1/7 beat is 3428.57 frames, which rounds up.
        assert_eq!(frame_at(Beats::new(1, 7), tempo, 48_000), Some(3_429));
        // 1/48000 beat is exactly half a frame, which rounds up.
        assert_eq!(frame_at(Beats::new(1, 48_000), tempo, 48_000), Some(1));
        // 1/96000 beat is a quarter of a frame, which rounds down.
        assert_eq!(frame_at(Beats::new(1, 96_000), tempo, 48_000), Some(0));
        Ok(())
    }

    #[test]
    fn frame_at_huge_time_is_none() -> Result<(), TimeError> {
        let tempo = Tempo::new(20)?;
        assert_eq!(frame_at(Beats::from_integer(u64::MAX), tempo, 48_000), None);
        Ok(())
    }

    fn sample_rate() -> impl Strategy<Value = u32> {
        prop_oneof![Just(44_100), Just(48_000)]
    }

    proptest! {
        #[test]
        fn frame_at_is_monotonic(
            first in (0u64..10_000, 1u64..=64),
            second in (0u64..10_000, 1u64..=64),
            bpm in Tempo::MIN_BPM..=Tempo::MAX_BPM,
            rate in sample_rate(),
        ) {
            let tempo = Tempo::new(bpm)?;
            let a = Beats::new(first.0, first.1);
            let b = Beats::new(second.0, second.1);
            let (earlier, later) = if a <= b { (a, b) } else { (b, a) };
            let early_frame = frame_at(earlier, tempo, rate);
            let late_frame = frame_at(later, tempo, rate);
            prop_assert!(early_frame <= late_frame);
        }

        #[test]
        fn frame_at_never_drifts(
            numer in 1u64..=8,
            denom in 1u64..=16,
            bpm in Tempo::MIN_BPM..=Tempo::MAX_BPM,
            rate in sample_rate(),
            k in 0u64..=1_000_000,
        ) {
            let tempo = Tempo::new(bpm)?;
            let step = StepDuration::new(numer, denom)?;
            let time = step.beats() * Beats::from_integer(k);
            let frame = frame_at(time, tempo, rate)
                .ok_or(TestCaseError::fail("frame overflow"))?;
            // The exact frame is k * numer * 60 * rate / (bpm * denom). Compare
            // both sides scaled by 2 * bpm * denom to stay in integers.
            let scaled_frame = 2 * u128::from(frame) * u128::from(bpm) * u128::from(denom);
            let scaled_exact = 2 * u128::from(k) * u128::from(numer) * 60 * u128::from(rate);
            prop_assert!(scaled_frame.abs_diff(scaled_exact) <= u128::from(bpm) * u128::from(denom));
        }

        #[test]
        fn at_tempo_lands_on_the_same_frame(
            numer in 1u64..=8,
            denom in 1u64..=16,
            own_bpm in Tempo::MIN_BPM..=Tempo::MAX_BPM,
            master_bpm in Tempo::MIN_BPM..=Tempo::MAX_BPM,
            rate in sample_rate(),
            k in 0u64..=10_000,
        ) {
            let own = Tempo::new(own_bpm)?;
            let master = Tempo::new(master_bpm)?;
            let step = StepDuration::new(numer, denom)?;
            let scaled = step
                .at_tempo(own, master)
                .ok_or(TestCaseError::fail("duration overflow"))?;
            let count = Beats::from_integer(k);
            prop_assert_eq!(
                frame_at(scaled.beats() * count, master, rate),
                frame_at(step.beats() * count, own, rate)
            );
        }
    }
}
