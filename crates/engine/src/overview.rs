use std::cmp::Reverse;
use std::collections::BinaryHeap;

use num_traits::CheckedAdd;
use thiserror::Error;

use crate::Limb;
use crate::coordination::{Assignment, Conflict, Coordination};
use crate::part::{Part, PercussionKey};
use crate::pattern::Pattern;
use crate::step::Step;
use crate::time::Beats;

/// The most steps, summed over all tracks, that an [`Overview`] will hold.
pub const MAX_OVERVIEW_STEPS: u64 = 20_000;

/// The longest cycle, in beats, that an [`Overview`] will hold.
///
/// The steps are capped by [`MAX_OVERVIEW_STEPS`], but a picture has a mark for
/// every beat (a line and a number), so a few very long steps could still make
/// a cycle of hundreds of thousands of beats. With both caps, the largest
/// picture that 16 tracks can make (measured by a test in `syzygy-export`) has
/// about 47,000 shapes on the export page, a 4.6 MB SVG file, and about
/// 106,000 shapes on a page so narrow that it holds one beat per line; in a
/// release build it is laid out in under 10 ms and written in under 60 ms.
/// Without the beat cap the same step count can need 650,000 shapes and a
/// 63 MB file.
pub const MAX_OVERVIEW_BEATS: u64 = 2_000;

/// Reasons an [`Overview`] cannot be built.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum OverviewError {
    /// The pattern has no tracks.
    #[error("the pattern has no tracks")]
    Empty,
    /// The cycle holds more than [`MAX_OVERVIEW_STEPS`] steps, lasts longer
    /// than [`MAX_OVERVIEW_BEATS`] beats, or is too long to count (its times
    /// do not fit in the fractions that hold them).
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
}

/// One track unrolled over the whole cycle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lane {
    /// What the track plays.
    pub part: Part,
    /// How to play this track, independently of its sound.
    pub assignment: Assignment,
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
/// Unlike [`Pattern`] and [`Event`](crate::Event), which are plain open data,
/// an overview carries invariants (every lane tiles the cycle exactly, every
/// meeting has at least two lanes). The constructors check the score.
/// Changing a lane's [MIDI key](Overview::set_key) leaves those checks intact.
///
/// # Example
///
/// ```
/// use syzygy_engine::{Beats, Instrument, Overview, Pattern, StepDuration, Track};
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let track = |text: &str| -> Result<Track, Box<dyn std::error::Error>> {
///     Ok(Track {
///         part: Instrument::Kick.into(),
///         cell: text.parse()?,
///         step: StepDuration::SIXTEENTH,
///     })
/// };
/// let pattern = Pattern { tracks: vec![track("X...")?, track("X..")?] };
/// let overview = Overview::new(&pattern)?;
/// assert_eq!(overview.cycle(), Beats::from_integer(3));
/// // The two tracks hit together at the start. They meet again only when
/// // they realign, which is the end of the cycle and so not part of it.
/// assert_eq!(overview.meetings().len(), 1);
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overview {
    cycle: Beats,
    lanes: Vec<Lane>,
    meetings: Vec<Meeting>,
    coordination: Coordination,
}

impl Overview {
    /// Unrolls `pattern` over one full cycle.
    ///
    /// The length of the cycle is checked first, and then the steps are
    /// counted, with checked arithmetic and without building anything, so a
    /// huge cycle is refused before it can use memory.
    ///
    /// # Errors
    ///
    /// [`OverviewError::Empty`] when there are no tracks, and
    /// [`OverviewError::TooLong`] when the cycle lasts longer than
    /// [`MAX_OVERVIEW_BEATS`] beats, holds more than [`MAX_OVERVIEW_STEPS`]
    /// steps, or its length does not fit.
    pub fn new(pattern: &Pattern) -> Result<Self, OverviewError> {
        Self::with_limbs(pattern, &[])
    }

    /// As [`Self::new`], with optional fixed limbs in track order. Missing
    /// and unassigned entries follow the part's [`Assignment::automatic`].
    ///
    /// # Errors
    ///
    /// The same length and size limits apply as for [`Self::new`].
    pub fn with_limbs(pattern: &Pattern, limbs: &[Option<Limb>]) -> Result<Self, OverviewError> {
        if pattern.tracks.is_empty() {
            return Err(OverviewError::Empty);
        }
        let cycle = pattern.cycle().ok_or(OverviewError::TooLong)?;
        if cycle > Beats::from_integer(MAX_OVERVIEW_BEATS) {
            return Err(OverviewError::TooLong);
        }
        let counts = step_counts(pattern, cycle)?;
        let mut lanes = Vec::with_capacity(counts.len());
        for (track, count) in pattern.tracks.iter().zip(counts) {
            let mut steps = Vec::with_capacity(usize::try_from(count).unwrap_or(0));
            for index in 0..count {
                let duration = track
                    .step
                    .duration_at(index)
                    .ok_or(OverviewError::TooLong)?;
                let start = track.step_time(index).ok_or(OverviewError::TooLong)?;
                // Where the step ends is worked out by whoever draws it, so it must fit.
                start.checked_add(&duration).ok_or(OverviewError::TooLong)?;
                steps.push(LaneStep {
                    start,
                    duration,
                    kind: track.cell.step_at(index),
                });
            }
            let assignment = limbs.get(lanes.len()).copied().flatten().map_or_else(
                || Assignment::automatic(track.part.articulation()),
                Assignment::Fixed,
            );
            lanes.push(Lane {
                part: track.part.clone(),
                assignment,
                steps,
            });
        }
        let meetings = meetings(&lanes);
        let coordination = Coordination::of(&lanes, &meetings);
        Ok(Self {
            cycle,
            lanes,
            meetings,
            coordination,
        })
    }

    /// The time after which all cells and their swing phases repeat, in beats.
    #[must_use]
    pub const fn cycle(&self) -> Beats {
        self.cycle
    }

    /// One lane per track, in track order.
    #[must_use]
    pub fn lanes(&self) -> &[Lane] {
        &self.lanes
    }

    /// Update one lane's MIDI note without disturbing its steps or limb.
    /// A missing lane is left alone.
    pub fn set_key(&mut self, lane: usize, key: PercussionKey) {
        if let Some(lane) = self.lanes.get_mut(lane) {
            lane.part.set_key(key);
        }
    }

    /// Simultaneous strokes on two or more tracks, including any conflicts.
    #[must_use]
    pub fn meetings(&self) -> &[Meeting] {
        &self.meetings
    }

    /// How often two or more distinct limbs can play together.
    #[must_use]
    pub const fn limb_meetings(&self) -> usize {
        self.coordination.meetings
    }

    /// Where the parts ask too much of a hand or foot, in time order.
    #[must_use]
    pub fn conflicts(&self) -> &[Conflict] {
        &self.coordination.conflicts
    }
}

/// How many steps each track has over `cycle`, or `TooLong` when they add up to more than the cap.
fn step_counts(pattern: &Pattern, cycle: Beats) -> Result<Vec<u64>, OverviewError> {
    let mut total = 0_u64;
    let mut counts = Vec::with_capacity(pattern.tracks.len());
    for track in &pattern.tracks {
        // The cycle ends where a step of every track starts, so this is how many
        // steps start before its end.
        let count = track
            .first_step_at_or_after(cycle)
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
    use crate::instrument::Instrument;
    use crate::time::StepDuration;
    use crate::track::Track;
    use proptest::prelude::*;
    use std::error::Error;

    fn track(text: &str, step: StepDuration) -> Result<Track, Box<dyn Error>> {
        Ok(Track {
            part: Instrument::Ride.into(),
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
    fn only_the_requested_lane_takes_the_new_midi_note() -> Result<(), Box<dyn Error>> {
        let mut pattern = showcase()?;
        let mut overview = Overview::new(&pattern)?;
        let key = Instrument::Snare.key();
        overview.set_key(pattern.tracks.len(), key);
        assert_eq!(overview, Overview::new(&pattern)?);
        overview.set_key(1, key);
        pattern
            .tracks
            .get_mut(1)
            .ok_or("no second track")?
            .part
            .set_key(key);
        assert_eq!(overview, Overview::new(&pattern)?);
        Ok(())
    }

    #[test]
    fn the_showcase_unrolls_over_fifteen_beats() -> Result<(), Box<dyn Error>> {
        let overview = Overview::new(&showcase()?)?;
        assert_eq!(overview.cycle(), Beats::from_integer(15));
        let counts: Vec<usize> = overview
            .lanes()
            .iter()
            .map(|lane| lane.steps.len())
            .collect();
        // 15 beats of sixteenths is 60 steps; each lane has a whole number of passes.
        assert_eq!(counts, vec![60, 60, 60]);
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
        assert!(overview.meetings().iter().all(|m| m.lanes.len() >= 2));
        assert!(
            overview
                .meetings
                .iter()
                .zip(overview.meetings().iter().skip(1))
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
        assert_eq!(overview.cycle(), Beats::from_integer(1));
        // Within one beat they share only beat 0: 1/4 and 1/3 steps coincide at 0 and 1.
        let times: Vec<Beats> = overview.meetings().iter().map(|m| m.time).collect();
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
        assert_eq!(overview.meetings(), []);
        Ok(())
    }

    #[test]
    fn a_cycle_with_too_many_steps_is_refused_before_anything_is_built()
    -> Result<(), Box<dyn Error>> {
        let mut tracks = Vec::new();
        for length in [32, 31, 29, 27] {
            tracks.push(track(&"x".repeat(length), StepDuration::SIXTEENTH)?);
        }
        let pattern = Pattern { tracks };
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
    fn the_step_cap_itself_is_still_allowed() -> Result<(), Box<dyn Error>> {
        // Every lane of tracks with cells of 25 and 32 steps has lcm(25, 32) =
        // 800 steps, so 25 tracks hold exactly the 20,000 allowed.
        let build = |tracks: usize| -> Result<Pattern, Box<dyn Error>> {
            let mut built = Vec::new();
            for number in 0..tracks {
                let length = if number == 0 { 25 } else { 32 };
                built.push(track(&"x".repeat(length), StepDuration::SIXTEENTH)?);
            }
            Ok(Pattern { tracks: built })
        };
        let at_cap = Overview::new(&build(25)?)?;
        let total: u64 = at_cap
            .lanes()
            .iter()
            .map(|lane| lane.steps.len() as u64)
            .sum();
        assert_eq!(total, MAX_OVERVIEW_STEPS);
        assert_eq!(at_cap.cycle(), Beats::from_integer(200));
        // One more track brings it to 20,800.
        assert_eq!(Overview::new(&build(26)?), Err(OverviewError::TooLong));
        Ok(())
    }

    #[test]
    fn a_step_whose_end_does_not_fit_in_a_fraction_is_too_long() -> Result<(), Box<dyn Error>> {
        // Steps of just over a beat, with a denominator so large that the end
        // of the third step (3n/d) overflows even though the cycle (3 beats
        // less a hair) does not.
        let d = 6_200_000_000_000_000_001_u64;
        let pattern = Pattern {
            tracks: vec![track("xxx", StepDuration::new(d + 1, d)?)?],
        };
        assert!(pattern.cycle().is_some());
        assert_eq!(Overview::new(&pattern), Err(OverviewError::TooLong));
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

    #[test]
    fn a_few_long_steps_that_pass_the_step_cap_but_make_a_huge_cycle_are_refused()
    -> Result<(), Box<dyn Error>> {
        // 32 steps of 32 beats and 9 steps of 31 beats: 41 steps in all, but
        // the two tracks only realign after 285,696 beats.
        let pattern = Pattern {
            tracks: vec![
                track(&"x".repeat(32), StepDuration::tuplet(1, 32)?)?,
                track(&"x".repeat(9), StepDuration::tuplet(1, 31)?)?,
            ],
        };
        assert_eq!(pattern.cycle(), Some(Beats::from_integer(285_696)));
        assert_eq!(Overview::new(&pattern), Err(OverviewError::TooLong));
        Ok(())
    }

    #[test]
    fn the_beat_limit_itself_is_allowed_and_a_fraction_over_it_is_not() -> Result<(), Box<dyn Error>>
    {
        let one_step = |beats: u64, over: u64| -> Result<Pattern, Box<dyn Error>> {
            Ok(Pattern {
                tracks: vec![track("x", StepDuration::new(beats, over)?)?],
            })
        };
        let at_limit = Overview::new(&one_step(MAX_OVERVIEW_BEATS, 1)?)?;
        assert_eq!(at_limit.cycle(), Beats::from_integer(MAX_OVERVIEW_BEATS));
        assert_eq!(
            Overview::new(&one_step(MAX_OVERVIEW_BEATS + 1, 1)?),
            Err(OverviewError::TooLong)
        );
        // Exactness: two thousand beats and a thousandth is over, too.
        assert_eq!(
            Overview::new(&one_step(2_000_001, 1000)?),
            Err(OverviewError::TooLong)
        );
        Ok(())
    }

    /// A step as the app allows it: `strokes` in the space of `beats`, each 1 to 32.
    fn tuplet(strokes: u64, beats: u64) -> Result<StepDuration, TestCaseError> {
        Ok(StepDuration::tuplet(strokes, beats)?)
    }

    /// The cell lengths that realign soon: divisors of 96.
    const FRIENDLY_LENGTHS: [usize; 10] = [1, 2, 3, 4, 6, 8, 12, 16, 24, 32];

    /// (cell, strokes, beats) of one track.
    type Spec = (Vec<Step>, u64, u64);

    fn cell(length: impl Strategy<Value = usize>) -> impl Strategy<Value = Vec<Step>> {
        length.prop_flat_map(|length| {
            // A union keeps the random draws of `prop_oneof!` for saved regression seeds.
            let step = prop::strategy::Union::new(Step::ALL.map(Just));
            prop::collection::vec(step, length)
        })
    }

    /// Patterns over the app's whole range: up to 16 tracks, cells of 1 to 32
    /// steps and tuplets n over m with both in 1 to 32. Wild ones mostly take
    /// too long to realign; the tame ones, whose cells are divisors of 96, are
    /// mostly accepted, so both outcomes are exercised.
    fn specs() -> impl Strategy<Value = Vec<Spec>> {
        let friendly = proptest::sample::select(FRIENDLY_LENGTHS.to_vec());
        prop_oneof![
            3 => proptest::collection::vec((cell(friendly), 1_u64..=32, 1_u64..=4), 1..=16),
            1 => proptest::collection::vec((cell(1_usize..=32), 1_u64..=32, 1_u64..=32), 1..=16),
            1 => proptest::collection::vec((cell(1_usize..=4), 1_u64..=3, 1_u64..=32), 1..=4),
        ]
    }

    fn random_pattern(specs: &[Spec]) -> Result<Pattern, TestCaseError> {
        let mut tracks = Vec::new();
        for (steps, strokes, beats) in specs {
            tracks.push(Track {
                part: Instrument::Kick.into(),
                cell: Cell::new(steps.clone())?,
                step: tuplet(*strokes, *beats)?,
            });
        }
        Ok(Pattern { tracks })
    }

    /// Whether the cycle of `pattern` is within both caps, worked out without
    /// `Overview`: the length with the pattern's own `cycle`, the steps in `u128`.
    fn within_the_caps(pattern: &Pattern) -> bool {
        pattern.cycle().is_some_and(|cycle| {
            // The length first: the steps of a cycle past it need not be counted,
            // and a very long cycle would not fit the fractions below.
            if cycle > Beats::from_integer(MAX_OVERVIEW_BEATS) {
                return false;
            }
            let steps: u128 = pattern
                .tracks
                .iter()
                // The cycle holds (cycle / step) steps of a track, a whole number.
                // Divided by hand in `u128`: the fraction's own division multiplies
                // in `u64`, which a cycle with a large denominator overflows.
                .map(|track| {
                    let step = track.step.beats();
                    let numer = u128::from(*cycle.numer()) * u128::from(*step.denom());
                    let denom = u128::from(*cycle.denom()) * u128::from(*step.numer());
                    numer / denom
                })
                .sum();
            steps <= u128::from(MAX_OVERVIEW_STEPS)
        })
    }

    /// The overview of `specs`, or `None` when the caps refuse it (and
    /// everything agrees that they should).
    fn accepted(specs: &[Spec]) -> Result<Option<(Pattern, Overview)>, TestCaseError> {
        let pattern = random_pattern(specs)?;
        match Overview::new(&pattern) {
            Ok(overview) => {
                prop_assert!(within_the_caps(&pattern));
                Ok(Some((pattern, overview)))
            }
            Err(error) => {
                prop_assert_eq!(error, OverviewError::TooLong);
                prop_assert!(!within_the_caps(&pattern));
                Ok(None)
            }
        }
    }

    proptest! {
        #[test]
        fn the_caps_decide_what_is_accepted(specs in specs()) {
            // Both outcomes are checked against an independent count.
            accepted(&specs)?;
        }

        #[test]
        fn every_lane_tiles_the_cycle_exactly(specs in specs()) {
            let Some((_, overview)) = accepted(&specs)? else { return Ok(()) };
            for lane in overview.lanes() {
                let mut at = Beats::from_integer(0);
                for step in &lane.steps {
                    prop_assert_eq!(step.start, at);
                    at += step.duration;
                }
                prop_assert_eq!(at, overview.cycle());
            }
        }

        #[test]
        fn strokes_follow_the_cell(specs in specs()) {
            let Some((pattern, overview)) = accepted(&specs)? else { return Ok(()) };
            for (track, lane) in pattern.tracks.iter().zip(overview.lanes()) {
                let length = track.cell.len().get();
                let passes = lane.steps.len() / length;
                prop_assert_eq!(lane.steps.len(), passes * length);
                let in_cell = track.cell.steps().iter().filter(|s| s.is_sounding()).count();
                let in_lane = lane.steps.iter().filter(|s| s.kind.is_sounding()).count();
                prop_assert_eq!(in_lane, passes * in_cell);
            }
        }

        #[test]
        fn meetings_are_exactly_the_shared_stroke_times(specs in specs()) {
            let Some((_, overview)) = accepted(&specs)? else { return Ok(()) };
            // Group every stroke by its time: the lanes that sound then.
            let mut by_time: std::collections::BTreeMap<Beats, Vec<usize>> =
                std::collections::BTreeMap::new();
            for (number, lane) in overview.lanes().iter().enumerate() {
                for step in lane.steps.iter().filter(|s| s.kind.is_sounding()) {
                    by_time.entry(step.start).or_default().push(number);
                }
            }
            let expected: Vec<(Beats, Vec<usize>)> = by_time
                .into_iter()
                .filter(|(_, lanes)| lanes.len() >= 2)
                .collect();
            let found: Vec<(Beats, Vec<usize>)> = overview
                .meetings()
                .iter()
                .map(|meeting| (meeting.time, meeting.lanes.clone()))
                .collect();
            prop_assert_eq!(found, expected);
        }

        #[test]
        fn the_cap_is_honoured(
            lengths in proptest::collection::vec(1_usize..=64, 1..=4),
            strokes in 1_u64..=32,
            beats in 1_u64..=32,
        ) {
            let specs: Vec<Spec> = lengths
                .iter()
                .map(|&l| (vec![Step::Stroke; l.min(32)], strokes, beats))
                .collect();
            if let Some((_, overview)) = accepted(&specs)? {
                let total: usize = overview.lanes().iter().map(|l| l.steps.len()).sum();
                prop_assert!(total as u64 <= MAX_OVERVIEW_STEPS);
                prop_assert!(overview.cycle() <= Beats::from_integer(MAX_OVERVIEW_BEATS));
            }
        }
    }
}
