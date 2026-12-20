/// Greatest common divisor (Euclid's algorithm).
pub(crate) const fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// Least common multiple, or `None` if it does not fit in a `u64`.
///
/// The least common multiple involving zero is zero.
#[must_use]
pub const fn lcm(a: u64, b: u64) -> Option<u64> {
    let divisor = gcd(a, b);
    if divisor == 0 {
        return Some(0);
    }
    (a / divisor).checked_mul(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn small_numbers() {
        assert_eq!(lcm(4, 6), Some(12));
        assert_eq!(lcm(4, 4), Some(4));
        assert_eq!(lcm(3, 5), Some(15));
        assert_eq!(lcm(7, 1), Some(7));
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
        fn divisible_by_both(a in 1_u64..=1_000, b in 1_u64..=1_000) {
            let result = lcm(a, b).ok_or(TestCaseError::fail("no lcm"))?;
            prop_assert_eq!(result % a, 0);
            prop_assert_eq!(result % b, 0);
        }

        #[test]
        fn is_minimal(a in 1_u64..=60, b in 1_u64..=60) {
            let result = lcm(a, b).ok_or(TestCaseError::fail("no lcm"))?;
            for smaller in 1..result {
                prop_assert!(smaller % a != 0 || smaller % b != 0);
            }
        }
    }
}
