//! Where a track dropped by dragging lands, and where to draw the line that shows it.
//!
//! Only numbers go in and come out, so the rules can be tested without a window.

/// The top and bottom of one track's card on screen, in points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Extent {
    /// The upper edge of the card.
    pub top: f32,
    /// The lower edge of the card.
    pub bottom: f32,
}

/// How much of a card counts for a drag: about the height of a track with its panels
/// closed. A track whose instrument is being made is three times as high, and would
/// have to be dragged that much further.
pub const REACH: f32 = 125.0;

impl Extent {
    /// Half of the part of the card that counts.
    fn half_reach(self) -> f32 {
        (self.bottom - self.top).min(REACH) / 2.0
    }

    /// The height that a dragged card is held at: the middle of the card, or of its
    /// upper part if it is a high one. The handle is up there.
    pub fn hold(self) -> f32 {
        self.top + self.half_reach()
    }

    /// The height that a card which comes from below has to pass.
    fn line_from_below(self) -> f32 {
        self.bottom - self.half_reach()
    }

    /// How much higher the card is than what counts of it.
    fn excess(self) -> f32 {
        self.bottom - self.top - 2.0 * self.half_reach()
    }
}

/// The place the track at `from` takes if it is dropped with its card held at
/// `held`, as [`Model::move_row`](syzygy_document::model::Model::move_row) reads it.
///
/// `cards` are the cards of all the tracks, from the top down. `held` is where
/// the [`hold`](Extent::hold) of the dragged card would be, which is the pointer
/// plus the way from the pointer to it where the card was grabbed.
///
/// Between cards of the usual height the track passes another one when its middle
/// does. Of a high card only the nearest part counts, so that passing it takes no
/// longer. The cards below a high one that is dragged count as if they were moved up
/// by what it is too high, so that it is dragged as far as any other track to each
/// place. Dropped near its own place it stays there, so the answer is `from`.
/// The answer is a valid place whenever `from` is.
pub fn landing(cards: &[Extent], from: usize, held: f32) -> usize {
    let excess = cards.get(from).map_or(0.0, |card| card.excess());
    let line = |index: usize, card: &Extent| {
        if index < from {
            card.line_from_below()
        } else {
            card.hold() - excess
        }
    };
    cards
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != from)
        .take_while(|(index, card)| line(*index, card) <= held)
        .count()
}

/// The y coordinate of the line that shows where the track at `from` would land at
/// `to`, in the gap between two cards, `half_gap` from the card it lies next to.
///
/// `None` when the track stays where it is, or when there is no card at `to`.
pub fn drop_line(cards: &[Extent], from: usize, to: usize, half_gap: f32) -> Option<f32> {
    let card = cards.get(to).filter(|_| to != from)?;
    Some(if to > from {
        card.bottom + half_gap
    } else {
        card.top - half_gap
    })
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::{Extent, REACH, drop_line, landing};

    /// Four cards of height 40, 8 apart: their middles are at 20, 68, 116 and 164.
    fn cards() -> Vec<Extent> {
        (0..4_u8)
            .map(|index| Extent {
                top: f32::from(index) * 48.0,
                bottom: f32::from(index) * 48.0 + 40.0,
            })
            .collect()
    }

    #[test]
    fn dropping_over_the_own_place_changes_nothing() {
        for from in 0..4 {
            let middle = cards().get(from).map(|card| card.hold());
            assert_eq!(
                middle.map(|y| landing(&cards(), from, y)),
                Some(from),
                "{from}"
            );
        }
    }

    #[test]
    fn the_track_lands_before_the_first_other_track_whose_middle_is_below_its_own() {
        // Dragging the first track down: 70 is below the second's middle (68), not the third's.
        assert_eq!(landing(&cards(), 0, 70.0), 1);
        assert_eq!(landing(&cards(), 0, 67.0), 0);
        assert_eq!(landing(&cards(), 0, 120.0), 2);
        // Dragging the last track up: above the first middle (20) is the very top.
        assert_eq!(landing(&cards(), 3, 19.0), 0);
        assert_eq!(landing(&cards(), 3, 21.0), 1);
        assert_eq!(landing(&cards(), 3, 100.0), 2);
    }

    #[test]
    fn past_the_ends_the_track_lands_first_or_last() {
        assert_eq!(landing(&cards(), 2, -500.0), 0);
        assert_eq!(landing(&cards(), 1, 5_000.0), 3);
        assert_eq!(landing(&cards(), 3, 5_000.0), 3);
        assert_eq!(landing(&cards(), 0, -5.0), 0);
    }

    #[test]
    fn a_middle_exactly_on_another_middle_goes_past_it() {
        assert_eq!(landing(&cards(), 0, 68.0), 1);
        assert_eq!(landing(&cards(), 3, 68.0), 2);
    }

    /// The first card is 380 high, the others 100, and they are 10 apart.
    fn with_a_high_first() -> Vec<Extent> {
        stacked(&[(380.0, 10.0), (100.0, 10.0), (100.0, 10.0)])
    }

    #[test]
    fn a_high_card_is_passed_and_dragged_as_easily_as_another() {
        let cards = with_a_high_first();
        // Down by half of what counts of it, the gap and half the next card.
        let start = 62.5;
        let travel = 62.5 + 10.0 + 50.0;
        assert_eq!(landing(&cards, 0, start), 0);
        assert_eq!(landing(&cards, 0, start + travel - 1.0), 0);
        assert_eq!(landing(&cards, 0, start + travel), 1);
        // The next one goes up past it by as much.
        let start = 390.0 + 50.0;
        assert_eq!(landing(&cards, 1, start - travel), 1);
        assert_eq!(landing(&cards, 1, start - travel - 1.0), 0);
    }

    #[test]
    fn a_high_card_goes_two_places_down_by_one_more_card_and_gap() {
        let cards = with_a_high_first();
        let two_places = 62.5 + 122.5 + 110.0;
        assert_eq!(landing(&cards, 0, two_places - 1.0), 1);
        assert_eq!(landing(&cards, 0, two_places), 2);
    }

    #[test]
    fn one_card_or_none_has_only_one_place() {
        let one = [Extent {
            top: 0.0,
            bottom: 40.0,
        }];
        assert_eq!(landing(&one, 0, 900.0), 0);
        assert_eq!(landing(&one, 0, -900.0), 0);
        assert_eq!(landing(&[], 0, 10.0), 0);
    }

    #[test]
    fn the_line_is_drawn_in_the_gap_next_to_the_card_the_track_lands_by() {
        // Going down, the track goes after the card at `to`; going up, before it.
        assert_eq!(drop_line(&cards(), 0, 2, 4.0), Some(140.0));
        assert_eq!(drop_line(&cards(), 3, 1, 4.0), Some(44.0));
        assert_eq!(drop_line(&cards(), 3, 0, 4.0), Some(-4.0));
        assert_eq!(drop_line(&cards(), 0, 3, 4.0), Some(188.0));
    }

    #[test]
    fn there_is_no_line_where_the_track_stays_or_where_there_is_no_card() {
        assert_eq!(drop_line(&cards(), 2, 2, 4.0), None);
        assert_eq!(drop_line(&cards(), 0, 4, 4.0), None);
        assert_eq!(drop_line(&[], 0, 0, 4.0), None);
    }

    /// Cards from the top down, one for each (height, gap below) pair of `sizes`.
    fn stacked(sizes: &[(f32, f32)]) -> Vec<Extent> {
        let mut top = 0.0;
        sizes
            .iter()
            .map(|(height, gap)| {
                let card = Extent {
                    top,
                    bottom: top + height,
                };
                top += height + gap;
                card
            })
            .collect()
    }

    fn sizes() -> impl Strategy<Value = Vec<(f32, f32)>> {
        proptest::collection::vec((1.0_f32..300.0, 0.0_f32..30.0), 1..=16)
    }

    proptest! {
        /// Wherever the middle is, the answer is a place that exists.
        #[test]
        fn the_landing_place_always_exists(
            sizes in sizes(),
            from in 0_usize..16,
            y in -1_000.0_f32..6_000.0,
        ) {
            let cards = stacked(&sizes);
            let from = from % cards.len();
            prop_assert!(landing(&cards, from, y) < cards.len());
        }

        /// A middle further down never lands higher up.
        #[test]
        fn the_landing_place_never_goes_back_as_the_pointer_moves_down(
            sizes in sizes(),
            from in 0_usize..16,
            y in -1_000.0_f32..6_000.0,
            more in 0.0_f32..3_000.0,
        ) {
            let cards = stacked(&sizes);
            let from = from % cards.len();
            prop_assert!(landing(&cards, from, y) <= landing(&cards, from, y + more));
        }

        /// Up or down by less than half of what counts of it, the track stays where it is.
        #[test]
        fn a_short_way_from_the_start_gives_the_own_place(
            sizes in sizes(),
            from in 0_usize..16,
            fraction in -0.99_f32..0.99,
        ) {
            let cards = stacked(&sizes);
            let from = from % cards.len();
            let own = cards.get(from).copied().ok_or(TestCaseError::fail("no card"))?;
            let held = own.hold() + own.half_reach() * fraction;
            prop_assert_eq!(landing(&cards, from, held), from);
        }

        /// However high a card is, it is dragged as far to any place as one that is not.
        #[test]
        fn a_high_card_is_dragged_as_far_as_one_with_its_panels_closed(
            sizes in proptest::collection::vec((1_u16..900, 0_u16..30), 1..=16),
            from in 0_usize..16,
            travel in -9_000_i16..9_000,
        ) {
            // Whole numbers, so that nothing is rounded.
            let mut sizes: Vec<(f32, f32)> = sizes
                .into_iter()
                .map(|(height, gap)| (height.into(), gap.into()))
                .collect();
            let from = from % sizes.len();
            let place = |sizes: &[(f32, f32)]| {
                let cards = stacked(sizes);
                let own = cards.get(from).copied();
                own.map(|own| landing(&cards, from, own.hold() + f32::from(travel)))
            };
            let open = place(&sizes);
            sizes.iter_mut().skip(from).take(1).for_each(|size| size.0 = size.0.min(REACH));
            prop_assert_eq!(open, place(&sizes));
        }

        /// Moving down one place takes as far as moving back up does, and never much
        /// further than between two tracks with their panels closed.
        #[test]
        fn passing_a_neighbour_takes_the_same_short_travel_down_as_up(
            sizes in sizes(),
            from in 0_usize..15,
        ) {
            let cards = stacked(&sizes);
            prop_assume!(from + 1 < cards.len());
            let (upper, lower) = (
                cards.get(from).copied().ok_or(TestCaseError::fail("no card"))?,
                cards.get(from + 1).copied().ok_or(TestCaseError::fail("no card"))?,
            );
            let gap = lower.top - upper.bottom;
            let travel = upper.half_reach() + gap + lower.half_reach();
            prop_assert!(travel <= REACH + gap + 0.01);
            let (down, up) = (upper.hold(), lower.hold());
            prop_assert_eq!(landing(&cards, from, down + travel * 0.9), from);
            prop_assert_eq!(landing(&cards, from, down + travel + 0.1), from + 1);
            prop_assert_eq!(landing(&cards, from + 1, up - travel * 0.9), from + 1);
            prop_assert_eq!(landing(&cards, from + 1, up - travel - 0.1), from);
        }

        /// A line is only drawn when the track moves, and then between two cards or at an end.
        #[test]
        fn a_line_is_drawn_exactly_when_the_track_moves(
            sizes in sizes(),
            from in 0_usize..16,
            to in 0_usize..16,
        ) {
            let cards = stacked(&sizes);
            let (from, to) = (from % cards.len(), to % cards.len());
            prop_assert_eq!(drop_line(&cards, from, to, 4.0).is_some(), from != to);
        }
    }
}
