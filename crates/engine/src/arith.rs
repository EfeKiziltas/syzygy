use crate::cell::Cell;

/// Greatest common divisor (Euclid's algorithm).
pub(crate) const fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// Least common multiple, or `None` if it does not fit in a `u64`.
pub(crate) const fn lcm(a: u64, b: u64) -> Option<u64> {
    let divisor = gcd(a, b);
    if divisor == 0 {
        return Some(0);
    }
    (a / divisor).checked_mul(b)
}

/// Number of grid steps after which all cells are back at their first step together.
///
/// This is the least common multiple of the cell lengths. Returns `None` for an
/// empty slice, or if the result is too large for a `u64`.
#[must_use]
pub fn cycle_length(cells: &[Cell]) -> Option<u64> {
    let mut lengths = cells
        .iter()
        .map(|cell| u64::try_from(cell.len().get()).ok());
    let first = lengths.next()??;
    lengths.try_fold(first, |acc, length| lcm(acc, length?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::step::Step;
    use proptest::prelude::*;

    fn rest_cell(length: usize) -> Result<Cell, crate::CellError> {
        Cell::new(vec![Step::Rest; length])
    }

    fn cells(lengths: &[usize]) -> Result<Vec<Cell>, crate::CellError> {
        lengths.iter().map(|&n| rest_cell(n)).collect()
    }

    #[test]
    fn four_three_five() -> Result<(), crate::CellError> {
        assert_eq!(cycle_length(&cells(&[4, 3, 5])?), Some(60));
        Ok(())
    }

    #[test]
    fn single_cell() -> Result<(), crate::CellError> {
        assert_eq!(cycle_length(&cells(&[7])?), Some(7));
        Ok(())
    }

    #[test]
    fn empty_slice() {
        assert_eq!(cycle_length(&[]), None);
    }

    #[test]
    fn duplicates() -> Result<(), crate::CellError> {
        assert_eq!(cycle_length(&cells(&[4, 4])?), Some(4));
        Ok(())
    }

    #[test]
    fn four_six() -> Result<(), crate::CellError> {
        assert_eq!(cycle_length(&cells(&[4, 6])?), Some(12));
        Ok(())
    }

    #[test]
    fn lcm_of_zeros_is_zero() {
        // Nothing divides evenly into zero steps; this must not divide by zero.
        assert_eq!(lcm(0, 0), Some(0));
        assert_eq!(lcm(0, 5), Some(0));
    }

    #[test]
    fn lcm_overflow_is_none() {
        assert_eq!(lcm(u64::MAX, u64::MAX - 1), None);
    }

    proptest! {
        #[test]
        fn divisible_by_every_length(lengths in proptest::collection::vec(1usize..=16, 1..=5)) {
            let result = cycle_length(&cells(&lengths)?).ok_or(TestCaseError::fail("no cycle"))?;
            for length in lengths {
                prop_assert_eq!(result % length as u64, 0);
            }
        }

        #[test]
        fn is_minimal(lengths in proptest::collection::vec(1usize..=16, 1..=5)) {
            let result = cycle_length(&cells(&lengths)?).ok_or(TestCaseError::fail("no cycle"))?;
            for smaller in 1..result {
                prop_assert!(lengths.iter().any(|&n| smaller % n as u64 != 0));
            }
        }
    }
}
