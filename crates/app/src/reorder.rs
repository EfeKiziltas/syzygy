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

impl Extent {
    /// The line halfway between the top and the bottom.
    fn middle(self) -> f32 {
        f32::midpoint(self.top, self.bottom)
    }
}

/// The place the track at `from` takes if it is dropped with the pointer at
/// `pointer_y`, as [`Model::move_row`](syzygy::model::Model::move_row) reads it.
///
/// `cards` are the cards of all the tracks, from the top down. The track lands
/// before the first other track whose middle is below the pointer, or last if
/// there is none. Dropped over its own place it stays where it is, so the
/// answer is `from`. The answer is a valid place whenever `from` is.
pub fn landing(cards: &[Extent], from: usize, pointer_y: f32) -> usize {
    let above = cards
        .iter()
        .enumerate()
        .filter(|(index, _)| *index != from)
        .take_while(|(_, card)| card.middle() <= pointer_y)
        .count();
    above.min(cards.len().saturating_sub(1))
}

/// The height of the line that shows where the track at `from` would land at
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

    use super::{Extent, drop_line, landing};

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
            let middle = cards().get(from).map(|card| card.middle());
            assert_eq!(
                middle.map(|y| landing(&cards(), from, y)),
                Some(from),
                "{from}"
            );
        }
    }

    #[test]
    fn the_track_lands_before_the_first_other_track_whose_middle_is_below_the_pointer() {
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
    fn a_pointer_exactly_on_a_middle_is_not_below_it() {
        assert_eq!(landing(&cards(), 0, 68.0), 1);
        assert_eq!(landing(&cards(), 3, 68.0), 2);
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

    /// Cards from the top down, `count` of them, with different heights and gaps.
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
        /// Wherever the pointer is, the answer is a place that exists.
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

        /// Dragging further down never lands higher up.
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

        /// With the pointer over the track's own card, the track stays where it is.
        #[test]
        fn dropping_over_the_own_card_gives_the_own_place(
            sizes in sizes(),
            from in 0_usize..16,
            fraction in 0.0_f32..=1.0,
        ) {
            let cards = stacked(&sizes);
            let from = from % cards.len();
            let own = cards.get(from).copied().ok_or(TestCaseError::fail("no card"))?;
            // Within the card, between the middles of its neighbours.
            let y = own.top + (own.bottom - own.top) * fraction;
            let lowest = from.checked_sub(1).and_then(|i| cards.get(i)).map(|c| c.middle());
            let highest = cards.get(from + 1).map(|c| c.middle());
            prop_assume!(lowest.is_none_or(|low| y >= low));
            prop_assume!(highest.is_none_or(|high| y < high));
            prop_assert_eq!(landing(&cards, from, y), from);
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
