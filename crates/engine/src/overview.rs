use std::cmp::Reverse;
use std::collections::BinaryHeap;

use num_traits::CheckedDiv;
use thiserror::Error;

use crate::pattern::Pattern;
use crate::step::Step;
use crate::time::Beats;
use crate::track::Instrument;

/// The most steps, summed over all tracks, that an [`Overview`] will hold.
pub const MAX_OVERVIEW_STEPS: u64 = 20_000;

/// Reasons an [`Overview`] cannot be built.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum OverviewError {
    /// The pattern has no tracks.
    #[error("the pattern has no tracks")]
    Empty,
    /// The cycle holds more than [`MAX_OVERVIEW_STEPS`] steps, or is too long to count.
    #[error("the cycle is too long to lay out in full")]
    TooLong,
}

/// One step of a lane: where it starts, how long it lasts and what it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaneStep {
    /// When the step starts, in beats from the start of the cycle.
    pub start: Beats,
    /// How long the step lasts, in beats.
    pub duration: Beats,
    /// The strength of the step; [`Step::Rest`] for a rest.
    pub kind: Step,
    /// Whether this is the first step of a pass through the track's cell.
    pub restart: bool,
}

/// One track unrolled over the whole cycle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lane {
    /// The instrument the track plays.
    pub instrument: Instrument,
    /// Every step of the cycle, in time order, with no gap and no overlap.
    pub steps: Vec<LaneStep>,
}

/// A moment at which two or more tracks have a stroke at exactly the same time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Meeting {
    /// When the strokes fall, in beats from the start of the cycle.
    pub time: Beats,
    /// The numbers of the lanes (from 0, in track order) that have a stroke
    /// then; always at least two.
    pub lanes: Vec<usize>,
}

/// A pattern unrolled over one full cycle: where every step falls, and where
/// the tracks hit together.
///
/// Everything is exact, so two strokes meet only when their times are equal as
/// fractions of a beat, never merely close.
///
/// # Example
///
/// ```
/// use syzygy_engine::{Beats, Instrument, Overview, Pattern, StepDuration, Track};
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let track = |text: &str| -> Result<Track, Box<dyn std::error::Error>> {
///     Ok(Track {
///         instrument: Instrument::Kick,
///         cell: text.parse()?,
///         step: StepDuration::SIXTEENTH,
///     })
/// };
/// let pattern = Pattern { tracks: vec![track("X...")?, track("X..")?] };
/// let overview = Overview::new(&pattern)?;
/// assert_eq!(overview.cycle, Beats::from_integer(3));
/// // The two tracks hit together at the start. They meet again only when
/// // they realign, which is the end of the cycle and so not part of it.
/// assert_eq!(overview.meetings.len(), 1);
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overview {
    /// The time after which every track is back at its first step, in beats.
    pub cycle: Beats,
    /// One lane per track, in track order.
    pub lanes: Vec<Lane>,
    /// The meetings, in time order.
    pub meetings: Vec<Meeting>,
}

impl Overview {
    /// Unrolls `pattern` over one full cycle.
    ///
    /// The steps are counted first, with checked arithmetic and without
    /// building anything, so a huge cycle is refused before it can use memory.
    ///
    /// # Errors
    ///
    /// [`OverviewError::Empty`] when there are no tracks, and
    /// [`OverviewError::TooLong`] when the cycle holds more than
    /// [`MAX_OVERVIEW_STEPS`] steps or its length does not fit.
    pub fn new(pattern: &Pattern) -> Result<Self, OverviewError> {
        if pattern.tracks.is_empty() {
            return Err(OverviewError::Empty);
        }
        let cycle = pattern.cycle().ok_or(OverviewError::TooLong)?;
        let counts = step_counts(pattern, cycle)?;
        let mut lanes = Vec::with_capacity(counts.len());
        for (track, count) in pattern.tracks.iter().zip(counts) {
            let length = u64::try_from(track.cell.len().get()).unwrap_or(u64::MAX);
            let mut steps = Vec::new();
            for index in 0..count {
                steps.push(LaneStep {
                    start: track.step_time(index).ok_or(OverviewError::TooLong)?,
                    duration: track.step.beats(),
                    kind: track.cell.step_at(index),
                    restart: index % length == 0,
                });
            }
            lanes.push(Lane {
                instrument: track.instrument,
                steps,
            });
        }
        let meetings = meetings(&lanes);
        Ok(Self {
            cycle,
            lanes,
            meetings,
        })
    }
}

/// How many steps each track has over `cycle`, or `TooLong` when they add up to more than the cap.
fn step_counts(pattern: &Pattern, cycle: Beats) -> Result<Vec<u64>, OverviewError> {
    let mut total = 0_u64;
    let mut counts = Vec::with_capacity(pattern.tracks.len());
    for track in &pattern.tracks {
        let own = track.cycle().ok_or(OverviewError::TooLong)?;
        // The cycle is a whole number of passes through every track's cell.
        let passes = cycle.checked_div(&own).ok_or(OverviewError::TooLong)?;
        let length = u64::try_from(track.cell.len().get()).unwrap_or(u64::MAX);
        let count = passes
            .to_integer()
            .checked_mul(length)
            .ok_or(OverviewError::TooLong)?;
        total = total.checked_add(count).ok_or(OverviewError::TooLong)?;
        if total > MAX_OVERVIEW_STEPS {
            return Err(OverviewError::TooLong);
        }
        counts.push(count);
    }
    Ok(counts)
}

/// The times at which two or more lanes have a stroke, found by merging the
/// lanes, which are already in time order.
fn meetings(lanes: &[Lane]) -> Vec<Meeting> {
    // Each lane offers its next stroke; the earliest comes out first, ties by lane.
    let mut next: BinaryHeap<Reverse<(Beats, usize, usize)>> = lanes
        .iter()
        .enumerate()
        .filter_map(|(number, lane)| following_stroke(lane, number, 0).map(Reverse))
        .collect();
    let mut meetings: Vec<Meeting> = Vec::new();
    while let Some(Reverse((time, number, index))) = next.pop() {
        match meetings.last_mut() {
            Some(last) if last.time == time => last.lanes.push(number),
            _ => meetings.push(Meeting {
                time,
                lanes: vec![number],
            }),
        }
        let following = lanes
            .get(number)
            .and_then(|lane| following_stroke(lane, number, index + 1));
        next.extend(following.map(Reverse));
    }
    // What was grouped so far includes lone strokes; a meeting needs two.
    meetings.retain(|meeting| meeting.lanes.len() >= 2);
    meetings
}

/// The first stroke of `lane` (number `number`) at step `from` or later, as
/// (time, lane number, step index).
fn following_stroke(lane: &Lane, number: usize, from: usize) -> Option<(Beats, usize, usize)> {
    lane.steps
        .iter()
        .enumerate()
        .skip(from)
        .find(|(_, step)| step.kind.is_sounding())
        .map(|(index, step)| (step.start, number, index))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cell::Cell;
    use crate::time::StepDuration;
    use crate::track::Track;
    use proptest::prelude::*;
    use std::error::Error;

    fn track(text: &str, step: StepDuration) -> Result<Track, Box<dyn Error>> {
        Ok(Track {
            instrument: Instrument::Ride,
            cell: text.parse()?,
            step,
        })
    }

    fn showcase() -> Result<Pattern, Box<dyn Error>> {
        Ok(Pattern {
            tracks: vec![
                track("X...", StepDuration::SIXTEENTH)?,
                track("X..", StepDuration::SIXTEENTH)?,
                track("X.xx.", StepDuration::SIXTEENTH)?,
            ],
        })
    }

    #[test]
    fn an_empty_pattern_has_no_overview() {
        assert_eq!(
            Overview::new(&Pattern::default()),
            Err(OverviewError::Empty)
        );
        assert_eq!(
            OverviewError::Empty.to_string(),
            "the pattern has no tracks"
        );
    }

    #[test]
    fn the_showcase_unrolls_over_fifteen_beats() -> Result<(), Box<dyn Error>> {
        let overview = Overview::new(&showcase()?)?;
        assert_eq!(overview.cycle, Beats::from_integer(15));
        let counts: Vec<usize> = overview.lanes.iter().map(|lane| lane.steps.len()).collect();
        // 15 beats of sixteenths is 60 steps; each lane has a whole number of passes.
        assert_eq!(counts, vec![60, 60, 60]);
        let restarts: Vec<usize> = overview
            .lanes
            .iter()
            .map(|lane| lane.steps.iter().filter(|step| step.restart).count())
            .collect();
        assert_eq!(restarts, vec![15, 20, 12]);
        Ok(())
    }

    #[test]
    fn the_showcase_tracks_meet_where_their_strokes_coincide() -> Result<(), Box<dyn Error>> {
        let overview = Overview::new(&showcase()?)?;
        // At step 0 all three tracks have a stroke; the kick and the second
        // track meet again whenever step i is a multiple of 4 and of 3, i.e. 12.
        let first = overview.meetings.first().ok_or("no meeting")?;
        assert_eq!(first.time, Beats::from_integer(0));
        assert_eq!(first.lanes, vec![0, 1, 2]);
        // Step 12: lane 0 (12 % 4 == 0 -> X) and lane 1 (12 % 3 == 0 -> X); lane 2: 12 % 5 == 2 -> x.
        let second = overview
            .meetings
            .iter()
            .find(|meeting| meeting.time == Beats::from_integer(3))
            .ok_or("no meeting at beat 3")?;
        assert_eq!(second.lanes, vec![0, 1, 2]);
        assert!(overview.meetings.iter().all(|m| m.lanes.len() >= 2));
        assert!(
            overview
                .meetings
                .iter()
                .zip(overview.meetings.iter().skip(1))
                .all(|(a, b)| a.time < b.time)
        );
        Ok(())
    }

    #[test]
    fn a_triplet_and_a_sixteenth_meet_only_on_the_beat() -> Result<(), Box<dyn Error>> {
        let pattern = Pattern {
            tracks: vec![
                track("X", StepDuration::SIXTEENTH)?,
                track("X", StepDuration::EIGHTH_TRIPLET)?,
            ],
        };
        let overview = Overview::new(&pattern)?;
        assert_eq!(overview.cycle, Beats::from_integer(1));
        // Within one beat they share only beat 0: 1/4 and 1/3 steps coincide at 0 and 1.
        let times: Vec<Beats> = overview.meetings.iter().map(|m| m.time).collect();
        assert_eq!(times, vec![Beats::from_integer(0)]);
        Ok(())
    }

    #[test]
    fn rests_do_not_make_a_meeting() -> Result<(), Box<dyn Error>> {
        let pattern = Pattern {
            tracks: vec![
                track("X.", StepDuration::QUARTER)?,
                track(".X", StepDuration::QUARTER)?,
            ],
        };
        let overview = Overview::new(&pattern)?;
        assert_eq!(overview.meetings, Vec::new());
        Ok(())
    }

    #[test]
    fn a_cycle_with_too_many_steps_is_refused_before_anything_is_built()
    -> Result<(), Box<dyn Error>> {
        let pattern = Pattern {
            tracks: [32, 31, 29, 27]
                .into_iter()
                .map(|length| track(&"x".repeat(length), StepDuration::SIXTEENTH))
                .collect::<Result<_, _>>()?,
        };
        assert_eq!(Overview::new(&pattern), Err(OverviewError::TooLong));
        assert_eq!(
            OverviewError::TooLong.to_string(),
            "the cycle is too long to lay out in full"
        );
        Ok(())
    }

    #[test]
    fn a_cycle_that_does_not_fit_in_a_number_is_too_long() -> Result<(), Box<dyn Error>> {
        let pattern = Pattern {
            tracks: vec![
                track("X", StepDuration::new(1, u64::MAX)?)?,
                track("X", StepDuration::new(1, u64::MAX - 1)?)?,
            ],
        };
        assert_eq!(Overview::new(&pattern), Err(OverviewError::TooLong));
        Ok(())
    }

    #[test]
    fn the_cap_itself_is_still_allowed() -> Result<(), Box<dyn Error>> {
        // One track of exactly MAX_OVERVIEW_STEPS steps of a quarter, and one of 1 step more.
        let build = |length: u64| -> Result<Pattern, Box<dyn Error>> {
            let length = usize::try_from(length)?;
            Ok(Pattern {
                tracks: vec![track(&"x".repeat(length), StepDuration::QUARTER)?],
            })
        };
        let at_cap = Overview::new(&build(MAX_OVERVIEW_STEPS)?)?;
        assert_eq!(
            at_cap.lanes.first().map(|lane| lane.steps.len() as u64),
            Some(MAX_OVERVIEW_STEPS)
        );
        assert_eq!(
            Overview::new(&build(MAX_OVERVIEW_STEPS + 1)?),
            Err(OverviewError::TooLong)
        );
        Ok(())
    }

    #[test]
    fn a_lane_total_that_overflows_a_number_is_too_long() -> Result<(), Box<dyn Error>> {
        // Steps of 1/2^40 beat: the first track has 2^40 steps per beat.
        let tiny = StepDuration::new(1, 1 << 40)?;
        let pattern = Pattern {
            tracks: vec![
                track("X", tiny)?,
                track("X", StepDuration::new(1 << 40, 1)?)?,
            ],
        };
        assert_eq!(Overview::new(&pattern), Err(OverviewError::TooLong));
        Ok(())
    }

    fn choices() -> Result<Vec<StepDuration>, crate::TimeError> {
        Ok(vec![
            StepDuration::QUARTER,
            StepDuration::EIGHTH,
            StepDuration::EIGHTH_TRIPLET,
            StepDuration::SIXTEENTH,
            StepDuration::tuplet(5, 4)?,
            StepDuration::tuplet(3, 2)?,
        ])
    }

    fn any_step() -> impl Strategy<Value = Step> {
        prop_oneof![
            Just(Step::Rest),
            Just(Step::Ghost),
            Just(Step::Stroke),
            Just(Step::Accent),
        ]
    }

    fn random_pattern(specs: &[(Vec<Step>, usize)]) -> Result<Pattern, TestCaseError> {
        let choices = choices()?;
        let mut tracks = Vec::new();
        for (steps, choice) in specs {
            let step = *choices
                .get(*choice)
                .ok_or(TestCaseError::fail("bad step choice"))?;
            tracks.push(Track {
                instrument: Instrument::Kick,
                cell: Cell::new(steps.clone())?,
                step,
            });
        }
        Ok(Pattern { tracks })
    }

    fn specs() -> impl Strategy<Value = Vec<(Vec<Step>, usize)>> {
        proptest::collection::vec(
            (proptest::collection::vec(any_step(), 1..=6), 0_usize..6),
            1..=3,
        )
    }

    proptest! {
        #[test]
        fn every_lane_tiles_the_cycle_exactly(specs in specs()) {
            let pattern = random_pattern(&specs)?;
            let overview = Overview::new(&pattern)?;
            for lane in &overview.lanes {
                let mut at = Beats::from_integer(0);
                for step in &lane.steps {
                    prop_assert_eq!(step.start, at);
                    at += step.duration;
                }
                prop_assert_eq!(at, overview.cycle);
            }
        }

        #[test]
        fn strokes_and_restarts_follow_the_cell(specs in specs()) {
            let pattern = random_pattern(&specs)?;
            let overview = Overview::new(&pattern)?;
            for (track, lane) in pattern.tracks.iter().zip(&overview.lanes) {
                let length = track.cell.len().get();
                let passes = lane.steps.len() / length;
                prop_assert_eq!(lane.steps.len(), passes * length);
                let in_cell = track.cell.steps().iter().filter(|s| s.is_sounding()).count();
                let in_lane = lane.steps.iter().filter(|s| s.kind.is_sounding()).count();
                prop_assert_eq!(in_lane, passes * in_cell);
                prop_assert_eq!(lane.steps.iter().filter(|s| s.restart).count(), passes);
                prop_assert_eq!(lane.steps.first().map(|s| s.restart), Some(true));
            }
        }

        #[test]
        fn meetings_are_exactly_the_shared_stroke_times(specs in specs()) {
            let pattern = random_pattern(&specs)?;
            let overview = Overview::new(&pattern)?;
            let strokes_at = |lane: &Lane, time: Beats| {
                lane.steps.iter().any(|s| s.start == time && s.kind.is_sounding())
            };
            for meeting in &overview.meetings {
                prop_assert!(meeting.lanes.len() >= 2);
                for &lane in &meeting.lanes {
                    let lane = overview.lanes.get(lane).ok_or(TestCaseError::fail("no lane"))?;
                    prop_assert!(strokes_at(lane, meeting.time));
                }
            }
            // Conversely, no time with strokes in two lanes is missing from the list.
            for lane in &overview.lanes {
                for step in lane.steps.iter().filter(|s| s.kind.is_sounding()) {
                    let count = overview.lanes.iter().filter(|l| strokes_at(l, step.start)).count();
                    let listed = overview.meetings.iter().find(|m| m.time == step.start);
                    prop_assert_eq!(listed.map_or(0, |m| m.lanes.len()), if count >= 2 { count } else { 0 });
                }
            }
            prop_assert!(overview.meetings.iter().zip(overview.meetings.iter().skip(1)).all(|(a, b)| a.time < b.time));
        }

        #[test]
        fn the_cap_is_honoured(
            lengths in proptest::collection::vec(1_usize..=64, 1..=4),
            choice in 0_usize..6,
        ) {
            let specs: Vec<(Vec<Step>, usize)> =
                lengths.iter().map(|&l| (vec![Step::Stroke; l], choice)).collect();
            let pattern = random_pattern(&specs)?;
            match Overview::new(&pattern) {
                Ok(overview) => {
                    let total: usize = overview.lanes.iter().map(|l| l.steps.len()).sum();
                    prop_assert!(total as u64 <= MAX_OVERVIEW_STEPS);
                }
                Err(error) => prop_assert_eq!(error, OverviewError::TooLong),
            }
        }
    }
}
