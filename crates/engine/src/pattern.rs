use num_rational::Ratio;

use crate::arith::{gcd, lcm};
use crate::instrument::Instrument;
use crate::step::Step;
use crate::time::Beats;
use crate::track::Track;

/// Several tracks played together.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Pattern {
    /// The tracks, in order. The order breaks ties between simultaneous strokes.
    pub tracks: Vec<Track>,
}

/// One sounding step at a point in time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event {
    /// When the step starts, in beats from the start of the pattern.
    pub time: Beats,
    /// Index of the track in [`Pattern::tracks`].
    pub track: usize,
    /// The instrument that plays.
    pub instrument: Instrument,
    /// The strength of the stroke; never [`Step::Rest`].
    pub step: Step,
}

/// Least common multiple of two durations, or `None` on overflow.
///
/// For reduced fractions `a/b` and `c/d` it is `lcm(a, c) / gcd(b, d)`, which
/// is also already reduced.
fn lcm_beats(first: Beats, second: Beats) -> Option<Beats> {
    let numer = lcm(*first.numer(), *second.numer())?;
    let denom = gcd(*first.denom(), *second.denom());
    if numer == 0 || denom == 0 {
        None
    } else {
        Some(Ratio::new_raw(numer, denom))
    }
}

impl Pattern {
    /// The time after which every track is back at its first step together.
    ///
    /// This is the least common multiple of the track cycles. Returns `None`
    /// when there are no tracks or on overflow.
    #[must_use]
    pub fn cycle(&self) -> Option<Beats> {
        let mut cycles = self.tracks.iter().map(Track::cycle);
        let first = cycles.next()??;
        cycles.try_fold(first, |acc, cycle| lcm_beats(acc, cycle?))
    }

    /// Every sounding step with `from <= time < to`, sorted by time, then by track.
    ///
    /// Rests are skipped. A `from` or `to` whose denominator is zero (only
    /// [`Ratio::new_raw`] can build one) is not a time, and gives no events. If a step time cannot be computed because of
    /// overflow, that track's output simply ends there. This allocates, so it
    /// is meant for export, tests and the UI, not for the audio thread.
    #[must_use]
    pub fn events(&self, from: Beats, to: Beats) -> Vec<Event> {
        let mut events = Vec::new();
        // Comparing a malformed fraction would divide by zero.
        if *from.denom() == 0 || *to.denom() == 0 {
            return events;
        }
        for (track_index, track) in self.tracks.iter().enumerate() {
            let mut index = track.first_step_at_or_after(from);
            while let Some(i) = index {
                let Some(time) = track.step_time(i) else {
                    break;
                };
                if time >= to {
                    break;
                }
                let step = track.cell.step_at(i);
                if step.is_sounding() {
                    events.push(Event {
                        time,
                        track: track_index,
                        instrument: track.instrument,
                        step,
                    });
                }
                index = i.checked_add(1);
            }
        }
        events.sort_by_key(|event| (event.time, event.track));
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::StepDuration;
    use proptest::prelude::*;
    use std::error::Error;

    fn track(text: &str, step: StepDuration) -> Result<Track, Box<dyn Error>> {
        Ok(Track {
            instrument: Instrument::Ride,
            cell: text.parse()?,
            step,
        })
    }

    fn pattern(tracks: Vec<Track>) -> Pattern {
        Pattern { tracks }
    }

    fn five_over_four() -> Result<Pattern, Box<dyn Error>> {
        Ok(pattern(vec![
            track("X", StepDuration::QUARTER)?,
            track("X", StepDuration::tuplet(5, 4)?)?,
        ]))
    }

    #[test]
    fn showcase_cycle_is_fifteen_beats() -> Result<(), Box<dyn Error>> {
        let showcase = pattern(vec![
            track("X...", StepDuration::SIXTEENTH)?,
            track("X..", StepDuration::SIXTEENTH)?,
            track("X.xx.", StepDuration::SIXTEENTH)?,
        ]);
        assert_eq!(showcase.cycle(), Some(Beats::from_integer(15)));
        Ok(())
    }

    #[test]
    fn five_over_four_realigns_after_four_beats() -> Result<(), Box<dyn Error>> {
        assert_eq!(five_over_four()?.cycle(), Some(Beats::from_integer(4)));
        Ok(())
    }

    #[test]
    fn empty_pattern_has_no_cycle() {
        assert_eq!(Pattern::default().cycle(), None);
    }

    #[test]
    fn events_five_over_four() -> Result<(), Box<dyn Error>> {
        let events = five_over_four()?.events(Beats::from_integer(0), Beats::from_integer(4));
        assert_eq!(events.len(), 9);
        assert_eq!(
            events.first().map(|e| (e.time, e.track)),
            Some((Beats::from_integer(0), 0))
        );
        assert_eq!(
            events.get(1).map(|e| (e.time, e.track)),
            Some((Beats::from_integer(0), 1))
        );
        assert!(events.iter().all(|e| e.time < Beats::from_integer(4)));
        assert!(
            events
                .iter()
                .zip(events.iter().skip(1))
                .all(|(a, b)| a.time <= b.time)
        );
        Ok(())
    }

    #[test]
    fn events_skip_rests() -> Result<(), Box<dyn Error>> {
        let sparse = pattern(vec![track("X.", StepDuration::QUARTER)?]);
        let times: Vec<Beats> = sparse
            .events(Beats::from_integer(0), Beats::from_integer(4))
            .iter()
            .map(|e| e.time)
            .collect();
        assert_eq!(times, vec![Beats::from_integer(0), Beats::from_integer(2)]);
        Ok(())
    }

    #[test]
    fn events_from_inclusive_to_exclusive() -> Result<(), Box<dyn Error>> {
        let ticks = pattern(vec![track("X", StepDuration::QUARTER)?]);
        let times = |from: u64, to: u64| -> Vec<Beats> {
            ticks
                .events(Beats::from_integer(from), Beats::from_integer(to))
                .iter()
                .map(|e| e.time)
                .collect()
        };
        assert_eq!(
            times(1, 4),
            (1..4).map(Beats::from_integer).collect::<Vec<_>>()
        );
        assert_eq!(
            times(0, 3),
            (0..3).map(Beats::from_integer).collect::<Vec<_>>()
        );
        Ok(())
    }

    fn step_choices() -> Result<Vec<StepDuration>, crate::TimeError> {
        Ok(vec![
            StepDuration::QUARTER,
            StepDuration::EIGHTH,
            StepDuration::EIGHTH_TRIPLET,
            StepDuration::SIXTEENTH,
            StepDuration::tuplet(5, 4)?,
            StepDuration::tuplet(3, 2)?,
        ])
    }

    fn random_pattern(specs: &[(usize, usize)]) -> Result<Pattern, TestCaseError> {
        let choices = step_choices()?;
        let mut tracks = Vec::new();
        for &(length, choice) in specs {
            let step = *choices
                .get(choice)
                .ok_or(TestCaseError::fail("bad step choice"))?;
            tracks.push(Track {
                instrument: Instrument::Kick,
                cell: crate::Cell::new(vec![Step::Stroke; length])?,
                step,
            });
        }
        Ok(pattern(tracks))
    }

    #[test]
    fn a_zero_length_cycle_has_no_common_cycle() {
        let zero = Beats::from_integer(0);
        let one = Beats::from_integer(1);
        assert_eq!(lcm_beats(zero, one), None);
        let malformed = Beats::new_raw(1, 0);
        assert_eq!(lcm_beats(malformed, malformed), None);
        assert_eq!(lcm_beats(Beats::new(1, 2), Beats::new(1, 3)), Some(one));
    }

    #[test]
    fn a_malformed_time_gives_no_events_instead_of_a_panic() -> Result<(), Box<dyn Error>> {
        let pattern = five_over_four()?;
        let (zero, malformed) = (Beats::from_integer(0), Beats::new_raw(1, 0));
        assert_eq!(pattern.events(zero, malformed), Vec::new());
        assert_eq!(
            pattern.events(malformed, Beats::from_integer(4)),
            Vec::new()
        );
        assert_eq!(pattern.events(malformed, malformed), Vec::new());
        Ok(())
    }

    #[test]
    fn events_stop_where_a_step_time_no_longer_fits() -> Result<(), Box<dyn Error>> {
        // Steps of 2^63 beats: the third start (2 x 2^63) does not fit in a u64.
        let huge = pattern(vec![track("X", StepDuration::new(1 << 63, 1)?)?]);
        let events = huge.events(Beats::from_integer(0), Beats::from_integer(u64::MAX));
        assert_eq!(events.len(), 2);
        Ok(())
    }

    proptest! {
        #[test]
        fn cycle_is_multiple_of_every_track_cycle(
            specs in proptest::collection::vec((1usize..=12, 0usize..6), 1..=4),
        ) {
            let built = random_pattern(&specs)?;
            let cycle = built.cycle().ok_or(TestCaseError::fail("no cycle"))?;
            for track in &built.tracks {
                let own = track.cycle().ok_or(TestCaseError::fail("no track cycle"))?;
                prop_assert!((cycle / own).is_integer());
            }
        }

        #[test]
        fn every_track_is_at_its_start_at_the_cycle(
            specs in proptest::collection::vec((1usize..=12, 0usize..6), 1..=4),
        ) {
            let built = random_pattern(&specs)?;
            let cycle = built.cycle().ok_or(TestCaseError::fail("no cycle"))?;
            for track in &built.tracks {
                let index = track
                    .first_step_at_or_after(cycle)
                    .ok_or(TestCaseError::fail("no step index"))?;
                prop_assert_eq!(track.step_time(index), Some(cycle));
                prop_assert_eq!(index % track.cell.len().get() as u64, 0);
            }
        }
    }
}
