//! Which simultaneous strokes one drummer can play. This checks the
//! hands and feet needed at each instant, not travel between strokes.

use crate::{Articulation, Beats, Lane, Limb, Meeting, Overview};

/// What a track asks of the drummer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Assignment {
    /// Decide anew at each stroke, after the fixed parts have been taken.
    EitherHand,
    /// Only this hand or foot can take the stroke.
    Fixed(Limb),
}

impl Assignment {
    /// A right-handed kit has the kick at the right foot and hi-hat at
    /// the left. A stick stroke may be taken by the other hand.
    #[must_use]
    pub fn automatic(stroke: Option<Articulation>) -> Self {
        stroke
            .map(|stroke| stroke.info().limb)
            .filter(|limb| !limb.is_hand())
            .map_or(Self::EitherHand, Self::Fixed)
    }

    fn needs_hand(self) -> bool {
        match self {
            Self::EitherHand => true,
            Self::Fixed(limb) => limb.is_hand(),
        }
    }
}

/// Why a set of simultaneous strokes cannot all be played.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictKind {
    /// At least two strokes can only use this one limb.
    DoubleBooked(Limb),
    /// Even with both hands available there are too many stick strokes.
    TooManyHands,
}

/// One conflict at an exact musical time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    /// Beats from the beginning of the cycle.
    pub time: Beats,
    /// The affected tracks in score order, counted from zero.
    pub lanes: Vec<usize>,
    /// The physical limit that was exceeded.
    pub kind: ConflictKind,
}

/// The summary is read every frame. Work it out once with the overview.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Coordination {
    pub(crate) meetings: usize,
    pub(crate) conflicts: Vec<Conflict>,
}

impl Coordination {
    pub(crate) fn of(lanes: &[Lane], meetings: &[Meeting]) -> Self {
        let mut result = Self::default();
        for meeting in meetings {
            result.check(lanes, meeting, None);
        }
        result
    }

    fn check(&mut self, lanes: &[Lane], meeting: &Meeting, change: Option<(usize, Assignment)>) {
        let players = meeting.lanes.iter().filter_map(|&index| {
            if change.is_some_and(|(lane, _)| lane == index) {
                return change;
            }
            lanes.get(index).map(|lane| (index, lane.assignment))
        });
        let mut occupied = 0;
        let mut free_hands = 2;
        for limb in Limb::ALL {
            let fixed = players.clone().filter_map(|(index, assignment)| {
                (assignment == Assignment::Fixed(limb)).then_some(index)
            });
            let count = fixed.clone().count();
            if count > 0 {
                occupied += 1;
                if limb.is_hand() {
                    free_hands -= 1;
                }
            }
            if count > 1 {
                self.conflicts.push(Conflict {
                    time: meeting.time,
                    lanes: fixed.collect(),
                    kind: ConflictKind::DoubleBooked(limb),
                });
            }
        }
        let flexible = players
            .clone()
            .filter(|(_, assignment)| *assignment == Assignment::EitherHand)
            .count();
        if flexible > free_hands {
            self.conflicts.push(Conflict {
                time: meeting.time,
                lanes: players
                    .filter_map(|(index, assignment)| assignment.needs_hand().then_some(index))
                    .collect(),
                kind: ConflictKind::TooManyHands,
            });
        }
        // A kick and a snare can still meet when a third stroke clashes
        // with the snare. Two strokes on just the right hand cannot.
        if occupied + flexible.min(free_hands) >= 2 {
            self.meetings += 1;
        }
    }
}

impl Overview {
    /// Would changing this lane's assignment for the whole cycle remove
    /// conflict `index` without introducing any new conflicts? Returns false
    /// for a missing conflict or a lane not involved in it.
    #[must_use]
    pub fn resolves(&self, index: usize, lane: usize, assignment: Assignment) -> bool {
        let Some(shown) = self.conflicts().get(index) else {
            return false;
        };
        if !shown.lanes.contains(&lane) {
            return false;
        }
        // Only meetings involving this lane can change. Both lists are in
        // score order, so look through the old conflicts just once. A changed
        // set of tracks counts as a new conflict, even at the same beat.
        let mut allowed = self.conflicts().iter().filter(|&c| c != shown);
        let mut trial = Coordination::default();
        for meeting in self.meetings().iter().filter(|m| m.lanes.contains(&lane)) {
            trial.check(self.lanes(), meeting, Some((lane, assignment)));
            for conflict in trial.conflicts.drain(..) {
                if !allowed
                    .by_ref()
                    .take_while(|old| old.time <= conflict.time)
                    .any(|old| *old == conflict)
                {
                    return false;
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Articulation::{HatBowOpen, HatPedal, Kick, RideBell, RideBow, SnareCentre};
    use crate::Limb::{LeftFoot, LeftHand, RightFoot, RightHand};
    use crate::{Overview, Pattern, StepDuration, Track};
    use std::error::Error;

    type TestResult = Result<(), Box<dyn Error>>;

    fn row(part: Articulation, cell: &str, step: StepDuration) -> Result<Track, Box<dyn Error>> {
        Ok(Track {
            part: part.into(),
            cell: cell.parse()?,
            step,
        })
    }

    fn simultaneous(strokes: &[Articulation]) -> Result<Pattern, Box<dyn Error>> {
        let mut tracks = Vec::with_capacity(strokes.len());
        for &stroke in strokes {
            tracks.push(row(stroke, "X", StepDuration::QUARTER)?);
        }
        Ok(Pattern { tracks })
    }

    #[test]
    fn the_spare_hand_plays_a_second_stick_stroke_but_a_third_needs_help() -> TestResult {
        let pair = simultaneous(&[RideBow, HatBowOpen])?;
        for pins in [
            [None, None],
            [Some(RightHand), None],
            [None, Some(RightHand)],
            [Some(LeftHand), Some(RightHand)],
        ] {
            let overview = Overview::with_limbs(&pair, &pins)?;
            assert_eq!(overview.limb_meetings(), 1);
            assert_eq!(overview.conflicts(), []);
        }
        let all = simultaneous(&[RideBell, HatBowOpen, Kick, SnareCentre])?;
        let overview = Overview::new(&all)?;
        assert_eq!(overview.limb_meetings(), 1);
        assert_eq!(
            overview.conflicts(),
            [Conflict {
                time: Beats::from_integer(0),
                lanes: vec![0, 1, 3],
                kind: ConflictKind::TooManyHands,
            }]
        );
        Ok(())
    }

    #[test]
    fn a_hand_can_change_what_it_plays_each_time() -> TestResult {
        // Every pair meets, but never all three. No single choice of a
        // fixed hand on each track could play these three cells.
        let ride = |cell| row(RideBow, cell, StepDuration::SIXTEENTH);
        let pattern = Pattern {
            tracks: vec![ride("xx.")?, ride(".xg")?, ride("x.x")?],
        };
        let free = Overview::new(&pattern)?;
        assert_eq!(free.limb_meetings(), 3);
        assert_eq!(free.conflicts(), []);
        let pinned = Overview::with_limbs(&pattern, &[Some(RightHand), Some(RightHand), None])?;
        assert_eq!(pinned.limb_meetings(), 2);
        assert_eq!(pinned.meetings().len(), 3);
        assert_eq!(
            pinned.conflicts(),
            [Conflict {
                time: Beats::new(1, 4),
                lanes: vec![0, 1],
                kind: ConflictKind::DoubleBooked(RightHand),
            }]
        );
        Ok(())
    }

    #[test]
    fn the_feet_have_distinct_pedals_and_a_second_kick_can_use_the_other_foot() -> TestResult {
        let feet = simultaneous(&[Kick, Kick])?;
        let fixed = Overview::new(&feet)?;
        assert_eq!(fixed.limb_meetings(), 0);
        assert_eq!(
            fixed.conflicts(),
            [Conflict {
                time: Beats::from_integer(0),
                lanes: vec![0, 1],
                kind: ConflictKind::DoubleBooked(RightFoot)
            }]
        );
        assert!(fixed.resolves(0, 1, Assignment::Fixed(LeftFoot)));
        assert!(!fixed.resolves(0, 1, Assignment::Fixed(RightFoot)));
        assert!(!fixed.resolves(1, 1, Assignment::Fixed(LeftFoot)));
        assert!(!fixed.resolves(0, 2, Assignment::Fixed(LeftFoot)));
        let double = Overview::with_limbs(&feet, &[None, Some(LeftFoot)])?;
        assert_eq!(double.limb_meetings(), 1);
        assert_eq!(double.conflicts(), []);
        let full = Overview::new(&simultaneous(&[Kick, HatPedal, SnareCentre, RideBow])?)?;
        assert_eq!(full.limb_meetings(), 1);
        assert_eq!(full.conflicts(), []);
        Ok(())
    }

    #[test]
    fn freeing_a_foot_can_leave_an_unrelated_hand_conflict_in_place() -> TestResult {
        let pattern = simultaneous(&[Kick, Kick, SnareCentre, RideBow])?;
        let limbs = [None, None, Some(RightHand), Some(RightHand)];
        let score = Overview::with_limbs(&pattern, &limbs)?;
        assert_eq!(score.conflicts().len(), 2);
        let kicks = score
            .conflicts()
            .iter()
            .position(|c| c.kind == ConflictKind::DoubleBooked(RightFoot))
            .ok_or("no kick conflict")?;
        assert!(score.resolves(kicks, 1, Assignment::Fixed(LeftFoot)));
        Ok(())
    }

    #[test]
    fn fractional_steps_meet_only_where_their_exact_times_agree() -> TestResult {
        let pattern = Pattern {
            tracks: vec![
                row(HatBowOpen, "x", StepDuration::EIGHTH_TRIPLET)?,
                row(RideBell, "g", StepDuration::EIGHTH)?,
                row(SnareCentre, ".X", StepDuration::QUARTER)?,
            ],
        };
        let score = Overview::new(&pattern)?;
        assert_eq!(score.cycle(), Beats::from_integer(2));
        assert_eq!(score.limb_meetings(), 2);
        assert_eq!(
            score.conflicts(),
            [Conflict {
                time: Beats::from_integer(1),
                lanes: vec![0, 1, 2],
                kind: ConflictKind::TooManyHands
            }]
        );
        Ok(())
    }

    /// Independent of the count in production. Try every way to take the
    /// strokes, removing a limb once it has played one.
    fn can_play(pins: &[Option<Limb>], used: &mut Vec<Limb>) -> bool {
        let Some((first, rest)) = pins.split_first() else {
            return true;
        };
        let choices = first.as_slice();
        let choices = if choices.is_empty() {
            &[RightHand, LeftHand]
        } else {
            choices
        };
        choices.iter().copied().any(|limb| {
            if used.contains(&limb) {
                return false;
            }
            used.push(limb);
            let possible = can_play(rest, used);
            used.pop();
            possible
        })
    }

    // Give each fixed limb just one stroke. If even that is impossible,
    // the explanation must include every stick stroke, including pinned ones.
    fn expected_conflicts(pins: &[Option<Limb>]) -> Vec<Conflict> {
        let time = Beats::from_integer(0);
        let mut expected = Vec::new();
        let mut distinct = Vec::new();
        for limb in Limb::ALL {
            let lanes: Vec<_> = pins
                .iter()
                .enumerate()
                .filter_map(|(i, pin)| (*pin == Some(limb)).then_some(i))
                .collect();
            if !lanes.is_empty() {
                distinct.push(Some(limb));
            }
            if lanes.len() > 1 {
                expected.push(Conflict {
                    time,
                    lanes,
                    kind: ConflictKind::DoubleBooked(limb),
                });
            }
        }
        distinct.extend(pins.iter().filter(|pin| pin.is_none()));
        if !can_play(&distinct, &mut Vec::new()) {
            let lanes = pins
                .iter()
                .enumerate()
                .filter_map(|(i, pin)| match pin {
                    None | Some(LeftHand | RightHand) => Some(i),
                    Some(LeftFoot | RightFoot) => None,
                })
                .collect();
            expected.push(Conflict {
                time,
                lanes,
                kind: ConflictKind::TooManyHands,
            });
        }
        expected
    }

    #[test]
    fn every_combination_up_to_five_strokes_agrees_with_trying_each_free_limb() -> TestResult {
        fn check(pins: &mut Vec<Option<Limb>>) -> TestResult {
            if !pins.is_empty() {
                let strokes: Vec<_> = pins
                    .iter()
                    .map(|pin| match pin {
                        Some(RightFoot) => Kick,
                        Some(LeftFoot) => HatPedal,
                        Some(LeftHand | RightHand) | None => RideBow,
                    })
                    .collect();
                let score = Overview::with_limbs(&simultaneous(&strokes)?, pins)?;
                assert_eq!(score.conflicts(), expected_conflicts(pins), "{pins:?}");
                assert_eq!(
                    score.conflicts().is_empty(),
                    can_play(pins, &mut Vec::new()),
                    "{pins:?}"
                );
            }
            if pins.len() < 5 {
                for pin in std::iter::once(None).chain(Limb::ALL.map(Some)) {
                    pins.push(pin);
                    check(pins)?;
                    pins.pop();
                }
            }
            Ok(())
        }
        check(&mut Vec::new())
    }
}
