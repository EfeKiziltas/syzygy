use std::fmt;
use std::num::NonZeroUsize;
use std::str::FromStr;

use thiserror::Error;

use crate::step::{ParseStepError, Step};

/// A short, non-empty pattern of steps that one limb loops forever.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Cell {
    steps: Vec<Step>,
}

/// Reasons a [`Cell`] cannot be built.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CellError {
    /// A cell needs at least one step.
    #[error("a cell must have at least one step")]
    Empty,
    /// The text contained an unknown step symbol.
    #[error(transparent)]
    Step(#[from] ParseStepError),
}

impl Cell {
    /// Builds a cell from steps, failing with [`CellError::Empty`] if there are none.
    ///
    /// # Errors
    ///
    /// Returns [`CellError::Empty`] when `steps` is empty.
    pub fn new(steps: Vec<Step>) -> Result<Self, CellError> {
        if steps.is_empty() {
            Err(CellError::Empty)
        } else {
            Ok(Self { steps })
        }
    }

    /// Number of steps in the cell; never zero.
    #[must_use]
    pub fn len(&self) -> NonZeroUsize {
        // The constructor guarantees at least one step; `MIN` (1) is only a fallback.
        NonZeroUsize::new(self.steps.len()).unwrap_or(NonZeroUsize::MIN)
    }

    /// The steps in order.
    #[must_use]
    pub fn steps(&self) -> &[Step] {
        &self.steps
    }

    /// The step sounding at an absolute grid `position`, wrapping around the cell forever.
    #[must_use]
    pub fn step_at(&self, position: u64) -> Step {
        // None of the fallbacks below can be reached: the cell is never empty,
        // and the index is smaller than its length. They exist so that this
        // function provably cannot panic.
        let length = u64::try_from(self.steps.len()).unwrap_or(u64::MAX);
        let index = usize::try_from(position % length).unwrap_or(0);
        self.steps.get(index).copied().unwrap_or(Step::Rest)
    }
}

impl FromStr for Cell {
    type Err = CellError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let steps = text
            .chars()
            .map(Step::try_from)
            .collect::<Result<Vec<_>, _>>()?;
        Self::new(steps)
    }
}

impl fmt::Display for Cell {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.steps.iter().try_for_each(|step| write!(f, "{step}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn empty_vec_rejected() {
        assert_eq!(Cell::new(Vec::new()), Err(CellError::Empty));
    }

    #[test]
    fn empty_string_rejected() {
        assert_eq!("".parse::<Cell>(), Err(CellError::Empty));
    }

    #[test]
    fn bad_symbol_rejected() {
        assert_eq!(
            "X.q".parse::<Cell>(),
            Err(CellError::Step(ParseStepError('q')))
        );
    }

    #[test]
    fn parses_length() -> Result<(), CellError> {
        let cell: Cell = "X.xx.".parse()?;
        assert_eq!(cell.len().get(), 5);
        Ok(())
    }

    #[test]
    fn step_at_wraps() -> Result<(), CellError> {
        let cell: Cell = "X.xg.".parse()?;
        assert_eq!(cell.step_at(0), Step::Accent);
        assert_eq!(cell.step_at(2), Step::Stroke);
        assert_eq!(cell.step_at(5), Step::Accent);
        assert_eq!(cell.step_at(7), Step::Stroke);
        // u64::MAX = 18446744073709551615, which is 0 modulo 5.
        assert_eq!(cell.step_at(u64::MAX), Step::Accent);
        Ok(())
    }

    #[test]
    fn display_round_trip() -> Result<(), CellError> {
        let cell: Cell = "X.xxg".parse()?;
        assert_eq!(cell.to_string(), "X.xxg");
        Ok(())
    }

    fn any_step() -> impl Strategy<Value = Step> {
        prop_oneof![
            Just(Step::Rest),
            Just(Step::Ghost),
            Just(Step::Stroke),
            Just(Step::Accent),
        ]
    }

    proptest! {
        #[test]
        fn step_at_matches_modulo(
            steps in proptest::collection::vec(any_step(), 1..=32),
            position in any::<u64>(),
        ) {
            let cell = Cell::new(steps.clone())?;
            let index = usize::try_from(position % steps.len() as u64)
                .map_err(|e| TestCaseError::fail(e.to_string()))?;
            prop_assert_eq!(cell.step_at(position), steps[index]);
        }

        #[test]
        fn parse_display_round_trip(
            steps in proptest::collection::vec(any_step(), 1..=32),
        ) {
            let cell = Cell::new(steps)?;
            prop_assert_eq!(cell.to_string().parse::<Cell>(), Ok(cell));
        }
    }
}
