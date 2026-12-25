//! The bar that beats are counted in.
//!
//! A pattern has none: its cells meet wherever they meet. A bar is what a person
//! counts, and what a metronome stresses.

use std::fmt;
use std::ops::RangeInclusive;

use crate::Beats;

/// How many beats, which are quarter notes, make a bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BeatsPerBar(u8);

impl BeatsPerBar {
    /// A bar of 4/4, as it is counted where nobody says otherwise.
    pub const FOUR: Self = Self(4);
    /// The bars there are.
    pub const RANGE: RangeInclusive<u8> = 1..=16;

    /// A bar of `beats` beats, or `None` outside [`RANGE`](Self::RANGE).
    #[must_use]
    pub fn new(beats: u8) -> Option<Self> {
        Self::RANGE.contains(&beats).then_some(Self(beats))
    }

    /// How many beats it has.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }

    /// How long it lasts.
    #[must_use]
    pub fn length(self) -> Beats {
        Beats::from_integer(u64::from(self.0))
    }

    /// Whether the beat with this number, counted from 0, is the first of a bar.
    #[must_use]
    pub const fn starts_at(self, beat: u64) -> bool {
        beat.is_multiple_of(self.0 as u64)
    }
}

impl Default for BeatsPerBar {
    fn default() -> Self {
        Self::FOUR
    }
}

/// As a time signature: `4/4`.
impl fmt::Display for BeatsPerBar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/4", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bar_has_one_to_sixteen_beats() -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(BeatsPerBar::new(0), None);
        assert_eq!(BeatsPerBar::new(17), None);
        assert_eq!(BeatsPerBar::new(1).map(BeatsPerBar::get), Some(1));
        let longest = BeatsPerBar::new(16).ok_or("no bar of 16")?;
        assert_eq!(longest.length(), Beats::from_integer(16));
        assert_eq!(longest.to_string(), "16/4");
        assert_eq!(BeatsPerBar::default().to_string(), "4/4");
        Ok(())
    }

    #[test]
    fn every_bar_starts_with_its_first_beat() -> Result<(), Box<dyn std::error::Error>> {
        let three = BeatsPerBar::new(3).ok_or("no bar of 3")?;
        let starts: Vec<_> = (0..8).filter(|beat| three.starts_at(*beat)).collect();
        assert_eq!(starts, [0, 3, 6]);
        Ok(())
    }
}
