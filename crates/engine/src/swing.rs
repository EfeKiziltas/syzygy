//! Swing divides a pair of notes unequally without moving the next pair.

use crate::Beats;

/// The share of a pair taken by its first note. Whole percentages and
/// an exact two thirds are distinct, even at MIDI resolutions that round them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SwingAmount(u8);

// Thirds of a percentage point represent both whole percentages and 2:1 exactly.
const HALF: u8 = 150;

impl SwingAmount {
    /// An exact two-to-one long and short pair.
    pub const TRIPLET: Self = Self(200);
    /// The starting point for a new swing setting.
    pub const DEFAULT: Self = Self(180);
    /// 50% is represented by [`Swing::Straight`].
    pub const RANGE: std::ops::RangeInclusive<u8> = 51..=75;

    /// A whole percentage above straight, up to three quarters.
    #[must_use]
    pub fn new(percent: u8) -> Option<Self> {
        Self::RANGE.contains(&percent).then(|| Self(3 * percent))
    }

    /// The whole percentage, or `None` for exactly two thirds.
    #[must_use]
    pub const fn percent(self) -> Option<u8> {
        if self.0 == Self::TRIPLET.0 {
            None
        } else {
            Some(self.0 / 3)
        }
    }
}

/// Which notes come in long and short pairs.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Swing {
    /// Even spacing, equivalent to 50%.
    #[default]
    Straight,
    /// Two eighths to each beat.
    Eighth(SwingAmount),
    /// Two sixteenths to each half beat.
    Sixteenth(SwingAmount),
}

/// How the chosen swing falls on this track's own grid. Keep this through
/// tempo conversions: a converted eighth may look like a sixteenth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum StepTiming {
    Straight,
    Tuplet,
    Eighths(SwingAmount),
    Sixteenths(SwingAmount),
    // Both sixteenths in the same eighth last equally long.
    Fours(SwingAmount),
}

impl StepTiming {
    pub(super) const fn period(self) -> u64 {
        match self {
            Self::Straight | Self::Tuplet => 1,
            Self::Eighths(_) | Self::Sixteenths(_) => 2,
            Self::Fours(_) => 4,
        }
    }

    /// Distance from a straight boundary in nominal steps. For a group of
    /// four the multipliers are 0, 1, 2, 1. No boundary moves by more than
    /// one step, even at 75%.
    pub(super) fn offset(self, index: u64) -> Beats {
        let amount = match self {
            Self::Straight | Self::Tuplet => return Beats::from_integer(0),
            Self::Eighths(amount) | Self::Sixteenths(amount) | Self::Fours(amount) => amount,
        };
        let period = self.period();
        let phase = index % period;
        Beats::new(
            u64::from(amount.0 - HALF) * phase.min(period - phase),
            u64::from(HALF),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Instrument, Overview, Pattern, Step, StepDuration, Tempo, Track};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn displayed_boundaries_follow_exact_durations_after_scaling() -> TestResult {
        use num_traits::ToPrimitive as _;
        for amount in (51..=75)
            .filter_map(SwingAmount::new)
            .chain([SwingAmount::TRIPLET])
        {
            for (step, swing, half) in [
                (StepDuration::EIGHTH, Swing::Eighth(amount), 1),
                (StepDuration::SIXTEENTH, Swing::Sixteenth(amount), 1),
                (StepDuration::SIXTEENTH, Swing::Eighth(amount), 2),
            ] {
                for (own, master) in [(300, 120), (77, 131), (20, 400), (400, 20)] {
                    let grid = step
                        .swung(swing)
                        .at_tempo(Tempo::new(own)?, Tempo::new(master)?)
                        .ok_or("grid")?;
                    let nominal = step.beats() * Beats::new(u64::from(master), u64::from(own));
                    let share = amount
                        .percent()
                        .map_or(Beats::new(2, 3), |n| Beats::new(u64::from(n), 100));
                    let long = nominal * 2 * share;
                    let short = nominal * 2 - long;
                    let mut time = Beats::from_integer(0);
                    for i in 0..12 {
                        let at = time.to_f64().ok_or("beat")?;
                        time += if (i / half) % 2 == 0 { long } else { short };
                        let end = time.to_f64().ok_or("end")?;
                        for beat in [at, at.next_up(), end.next_down()] {
                            let shown = grid.position_at(beat).ok_or("position")?;
                            assert_eq!((shown.index, shown.next_boundary), (i, end));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn swing_positions_and_inverse_include_both_sides_of_every_boundary() -> TestResult {
        assert_eq!(SwingAmount::new(50), None);
        assert_eq!(SwingAmount::new(76), None);
        assert_eq!(SwingAmount::new(u8::MAX), None);
        assert_eq!(SwingAmount::DEFAULT.percent(), Some(60));
        assert_eq!(SwingAmount::TRIPLET.percent(), None);
        for percent in 51..=75 {
            let amount = SwingAmount::new(percent).ok_or("swing")?;
            assert_eq!(amount.percent(), Some(percent));
            for (step, swing, half) in [
                (StepDuration::EIGHTH, Swing::Eighth(amount), 1),
                (StepDuration::SIXTEENTH, Swing::Sixteenth(amount), 1),
                (StepDuration::SIXTEENTH, Swing::Eighth(amount), 2),
            ] {
                let timed = step.swung(swing);
                assert_eq!(timed.swing(), swing);
                let long = step.beats() * Beats::new(u64::from(percent), 50);
                let short = step.beats() * 2 - long;
                assert_eq!(timed.shortest(), Some(short));
                let mut time = Beats::from_integer(0);
                for i in 0..64 {
                    let duration = if (i / half) % 2 == 0 { long } else { short };
                    // Both inverse lookups inspect at most one adjacent step.
                    let nominal = step.beats() * i;
                    assert!((nominal..=nominal + step.beats()).contains(&time));
                    assert_eq!(timed.time_of(i), Some(time));
                    assert_eq!(timed.duration_at(i), Some(duration));
                    assert_eq!(timed.first_index_at_or_after(time), Some(i));
                    let after = time + Beats::new(1, 100_000);
                    assert_eq!(timed.first_index_at_or_after(after), Some(i + 1));
                    time += duration;
                    assert_eq!(
                        timed.first_index_at_or_after(time - Beats::new(1, 100_000)),
                        Some(i + 1)
                    );
                }
            }
        }
        Ok(())
    }

    #[test]
    fn swing_keeps_the_local_grid_and_exact_triplets() -> TestResult {
        let swing = Swing::Eighth(SwingAmount::TRIPLET);
        let eighth = StepDuration::EIGHTH.swung(swing);
        let fine = StepDuration::SIXTEENTH.swung(swing);
        let beats = [0, 2, 4, 5, 6, 8, 10, 11, 12].map(|n| Beats::new(n, 6));
        for (index, time) in (0..).zip(beats) {
            assert_eq!(fine.time_of(index), Some(time));
            if index % 2 == 0 {
                assert_eq!(eighth.time_of(index / 2), Some(time));
            }
        }
        let faster = eighth
            .at_tempo(Tempo::new(200)?, Tempo::new(100)?)
            .ok_or("tempo")?;
        assert_eq!(faster.swing(), swing);
        assert_eq!(StepDuration::QUARTER.swing(), Swing::Straight);
        assert_eq!(faster.time_of(1), Some(Beats::new(1, 3)));
        assert_eq!(faster.time_of(2), Some(Beats::new(1, 2)));
        assert_eq!(fine.swung(Swing::Straight), StepDuration::SIXTEENTH);
        for plain in [
            StepDuration::QUARTER,
            StepDuration::EIGHTH_TRIPLET,
            StepDuration::tuplet(5, 4)?,
            StepDuration::tuplet(2, 1)?,
            StepDuration::tuplet(4, 1)?,
        ] {
            assert_eq!(plain.swung(swing), plain);
            assert_eq!(plain.swung(Swing::Sixteenth(SwingAmount::DEFAULT)), plain);
        }
        assert_eq!(
            StepDuration::EIGHTH.swung(Swing::Sixteenth(SwingAmount::DEFAULT)),
            StepDuration::EIGHTH
        );
        assert_eq!(fine.time_of(u64::MAX), None);
        assert_eq!(fine.first_index_at_or_after(Beats::new_raw(1, 0)), None);
        Ok(())
    }

    #[test]
    fn swing_continues_through_rests_and_odd_cells() -> TestResult {
        let mut track = Track {
            part: Instrument::Kick.into(),
            cell: "X..".parse()?,
            step: StepDuration::SIXTEENTH.swung(Swing::Sixteenth(SwingAmount::TRIPLET)),
        };
        assert_eq!(track.cycle(), Some(Beats::new(3, 2)));
        let hits: Vec<_> = track.strokes(Beats::new(4, 5), Beats::new(7, 3)).collect();
        assert_eq!(
            hits,
            [
                (Beats::new(5, 6), Step::Accent),
                (Beats::new(3, 2), Step::Accent)
            ]
        );
        track.step = StepDuration::SIXTEENTH.swung(Swing::Eighth(SwingAmount::TRIPLET));
        let pattern = Pattern {
            tracks: vec![track],
        };
        let overview = Overview::new(&pattern)?;
        assert_eq!(overview.cycle(), Beats::from_integer(3));
        let steps = &overview.lanes().first().ok_or("lane")?.steps;
        assert_eq!(steps.len(), 12);
        for (i, step) in (0..).zip(steps) {
            assert_eq!(step.duration, Beats::new(if i % 4 < 2 { 2 } else { 1 }, 6));
            assert_eq!(step.kind.is_sounding(), i % 3 == 0);
        }
        Ok(())
    }

    #[test]
    fn swing_extends_only_cycles_that_end_mid_pair() -> TestResult {
        for (length, count) in [(2, 4), (4, 4), (6, 12), (7, 28)] {
            let track = Track {
                part: Instrument::Kick.into(),
                cell: "x".repeat(length).parse()?,
                step: StepDuration::SIXTEENTH.swung(Swing::Eighth(SwingAmount::DEFAULT)),
            };
            let cycle = Beats::new(count, 4);
            assert_eq!(track.cycle(), Some(cycle));
            assert_eq!(track.step_time(count), Some(cycle));
            assert_eq!(track.step_time(count + 1), Some(cycle + Beats::new(3, 10)));
        }
        Ok(())
    }

    #[test]
    fn only_exact_triplet_swing_meets_the_last_triplet() -> TestResult {
        use crate::Limb;
        let mut pattern = Pattern {
            tracks: vec![
                Track {
                    part: Instrument::Ride.into(),
                    cell: ".X".parse()?,
                    step: StepDuration::EIGHTH,
                },
                Track {
                    part: Instrument::Snare.into(),
                    cell: "..X".parse()?,
                    step: StepDuration::EIGHTH_TRIPLET,
                },
            ],
        };
        for amount in [SwingAmount::TRIPLET, SwingAmount::new(67).ok_or("percent")?] {
            pattern.tracks.first_mut().ok_or("ride")?.step =
                StepDuration::EIGHTH.swung(Swing::Eighth(amount));
            let score = Overview::with_limbs(&pattern, &[Some(Limb::RightHand); 2])?;
            if amount == SwingAmount::TRIPLET {
                assert_eq!(score.meetings().len(), 1);
                let conflict = score.conflicts().first().ok_or("clash")?;
                assert_eq!(conflict.time, Beats::new(2, 3));
                assert_eq!(conflict.lanes, [0, 1]);
            } else {
                assert_eq!(score.meetings(), []);
                assert_eq!(score.conflicts(), []);
            }
        }
        Ok(())
    }
}
