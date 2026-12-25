//! How loud something is, as the user sets it.

use std::ops::RangeInclusive;

/// The place of a volume slider, in percent.
///
/// Whatever has a volume has this one, so that half way up is as loud everywhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Volume(u8);

impl Volume {
    /// The top of the slider, which leaves the level as it is.
    pub const FULL: Self = Self(100);

    /// The places of the slider, in percent.
    pub const RANGE: RangeInclusive<u8> = 0..=Self::FULL.0;

    /// The slider at `percent`, or `None` if that is not in [`RANGE`](Self::RANGE).
    #[must_use]
    pub fn new(percent: u8) -> Option<Self> {
        Self::RANGE.contains(&percent).then_some(Self(percent))
    }

    /// The slider at `percent`, or at the top if that is past it.
    #[must_use]
    pub fn clamped(percent: u8) -> Self {
        Self::new(percent).unwrap_or(Self::FULL)
    }

    /// The place of the slider, in percent.
    #[must_use]
    pub const fn percent(self) -> u8 {
        self.0
    }

    /// What a sound is multiplied by, from 0 to 1.
    ///
    /// It is the square of the slider position, so the lower half of the slider
    /// is gentler than a straight line would be. At the top it is exactly 1, which
    /// keeps the sound bit for bit as it was.
    #[must_use]
    pub fn gain(self) -> f32 {
        let position = f32::from(self.0) / f32::from(Self::FULL.0);
        position * position
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_top_is_exactly_one_and_the_rest_is_a_square() {
        for (percent, gain) in [(0, 0.0_f32), (50, 0.25), (100, 1.0)] {
            let volume = Volume::clamped(percent);
            assert_eq!(volume.gain().to_bits(), gain.to_bits());
        }
        let gains: Vec<f32> = Volume::RANGE.map(|at| Volume::clamped(at).gain()).collect();
        assert!(gains.is_sorted_by(|a, b| a < b));
    }

    #[test]
    fn there_is_nothing_past_the_top() {
        assert_eq!(Volume::new(100), Some(Volume::FULL));
        assert_eq!(Volume::new(101), None);
        assert_eq!(Volume::clamped(250), Volume::FULL);
        assert_eq!(Volume::clamped(35).percent(), 35);
    }
}
