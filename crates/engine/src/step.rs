use std::fmt;

use thiserror::Error;

/// One slot on the grid: silence, or a stroke of some strength.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Step {
    /// No sound (`.`).
    Rest,
    /// A very quiet stroke (`g`).
    Ghost,
    /// A normal stroke (`x`).
    Stroke,
    /// A loud, emphasised stroke (`X`).
    Accent,
}

impl Step {
    /// Every step, from silence to the strongest stroke.
    pub const ALL: [Self; 4] = crate::all_variants!(Step: Rest, Ghost, Stroke, Accent);

    /// Returns `true` for every step that makes a sound, i.e. all but [`Step::Rest`].
    #[must_use]
    pub const fn is_sounding(self) -> bool {
        !matches!(self, Self::Rest)
    }

    /// Every sounding step from the quietest to the strongest.
    pub fn strengths() -> impl Iterator<Item = Self> {
        Self::ALL.into_iter().filter(|step| step.is_sounding())
    }

    /// The name used in the notation key and by screen readers.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Rest => "rest",
            Self::Ghost => "ghost",
            Self::Stroke => "stroke",
            Self::Accent => "accent",
        }
    }

    /// The symbols a player can type, from the loudest stroke to silence.
    #[must_use]
    pub fn notation_key() -> String {
        Self::list(" · ", " · ")
    }

    fn list(separator: &str, last_separator: &str) -> String {
        let mut text = String::new();
        for (index, step) in Self::ALL.into_iter().enumerate().rev() {
            text.push(step.symbol());
            text.push(' ');
            text.push_str(step.name());
            text.push_str(match index {
                0 => "",
                1 => last_separator,
                _ => separator,
            });
        }
        text
    }

    /// Returns the notation character for this step.
    #[must_use]
    pub const fn symbol(self) -> char {
        match self {
            Self::Rest => '.',
            Self::Ghost => 'g',
            Self::Stroke => 'x',
            Self::Accent => 'X',
        }
    }
}

/// Error returned when a character is not a known step symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("'{0}' is not a step. Use {key}.", key = Step::list(", ", " or "))]
pub struct ParseStepError(
    /// The character that could not be understood.
    pub char,
);

impl TryFrom<char> for Step {
    type Error = ParseStepError;

    fn try_from(symbol: char) -> Result<Self, Self::Error> {
        Self::ALL
            .into_iter()
            .find(|step| step.symbol() == symbol)
            .ok_or(ParseStepError(symbol))
    }
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.symbol())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn char_round_trip() {
        assert_eq!(Step::ALL.map(Step::symbol), ['.', 'g', 'x', 'X']);
        for step in Step::ALL {
            assert_eq!(Step::try_from(step.symbol()), Ok(step));
        }
    }

    #[test]
    fn unknown_char_errors() {
        assert_eq!(Step::try_from('q'), Err(ParseStepError('q')));
        assert_eq!(
            ParseStepError('q').to_string(),
            "'q' is not a step. Use X accent, x stroke, g ghost or . rest."
        );
    }

    #[test]
    fn strengths_run_from_ghost_to_accent() {
        assert!(Step::strengths().eq([Step::Ghost, Step::Stroke, Step::Accent]));
    }

    #[test]
    fn only_rest_is_silent() {
        assert!(!Step::Rest.is_sounding());
        assert!(Step::Ghost.is_sounding());
        assert!(Step::Stroke.is_sounding());
        assert!(Step::Accent.is_sounding());
    }

    #[test]
    fn display_uses_symbol() {
        assert_eq!(Step::Accent.to_string(), "X");
    }
}
