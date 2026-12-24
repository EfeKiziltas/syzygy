//! A volume and an equalizer as the user sets them.

use syzygy_audio::{EqSettings, StripSettings};

/// The equalizer as the user sets it: whole decibels per band, `-12..=12`.
///
/// Whole numbers keep comparisons exact and the file format simple. The audio
/// side works in `f32` decibels; [`EqChoice::to_settings`] converts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EqChoice {
    /// Bass boost or cut, in decibels.
    pub low: i8,
    /// Mid boost or cut, in decibels.
    pub mid: i8,
    /// Treble boost or cut, in decibels.
    pub high: i8,
}

impl EqChoice {
    /// The most a band can boost or cut, in whole decibels. Matches the audio crate's limit.
    pub const MAX_DB: i8 = 12;

    /// The allowed range of one band, for sliders and for checking files.
    pub const RANGE: std::ops::RangeInclusive<i8> = -Self::MAX_DB..=Self::MAX_DB;

    /// A choice with every band clamped into [`EqChoice::RANGE`].
    #[must_use]
    pub fn new(low: i8, mid: i8, high: i8) -> Self {
        let clamp = |db: i8| db.clamp(*Self::RANGE.start(), *Self::RANGE.end());
        Self {
            low: clamp(low),
            mid: clamp(mid),
            high: clamp(high),
        }
    }

    /// Whether every band is 0 dB, so the sound is not changed.
    #[must_use]
    pub const fn is_flat(self) -> bool {
        self.low == 0 && self.mid == 0 && self.high == 0
    }

    /// The settings the audio side understands.
    #[must_use]
    pub fn to_settings(self) -> EqSettings {
        EqSettings::new(
            f32::from(self.low),
            f32::from(self.mid),
            f32::from(self.high),
        )
    }
}

/// One channel strip as the user sets it: a volume and an equalizer.
///
/// Every track has one and so does the master output. The volume is a whole
/// number from 0 to 100 on a slider; [`StripChoice::to_settings`] turns it
/// into the audio side's linear gain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StripChoice {
    /// The volume in percent of the slider, `0..=100`.
    pub volume: u8,
    /// The three-band equalizer.
    pub eq: EqChoice,
}

impl StripChoice {
    /// The slider's full volume, which leaves the level as it is.
    pub const MAX_VOLUME: u8 = 100;

    /// The allowed volumes, for sliders and for checking files.
    pub const VOLUME_RANGE: std::ops::RangeInclusive<u8> = 0..=Self::MAX_VOLUME;

    /// A strip with its volume clamped into [`StripChoice::VOLUME_RANGE`].
    #[must_use]
    pub fn new(volume: u8, eq: EqChoice) -> Self {
        Self {
            volume: volume.min(Self::MAX_VOLUME),
            eq,
        }
    }

    /// Sets the equalizer bands in decibels, each clamped to `-12..=12`.
    pub fn set_eq(&mut self, low: i8, mid: i8, high: i8) {
        self.eq = EqChoice::new(low, mid, high);
    }

    /// Makes the equalizer flat again.
    pub fn reset_eq(&mut self) {
        self.eq = EqChoice::default();
    }

    /// Whether the strip leaves the sound alone: full volume and a flat equalizer.
    #[must_use]
    pub const fn is_neutral(self) -> bool {
        self.volume == Self::MAX_VOLUME && self.eq.is_flat()
    }

    /// The settings the audio side understands.
    ///
    /// The gain is the square of the slider position, so the lower half of the
    /// slider is gentler than a straight line would be. Full volume is
    /// exactly 1, which keeps the sound bit for bit as it was.
    #[must_use]
    pub fn to_settings(self) -> StripSettings {
        let position = f32::from(self.volume.min(Self::MAX_VOLUME)) / f32::from(Self::MAX_VOLUME);
        StripSettings::new(position * position, self.eq.to_settings())
    }
}

impl Default for StripChoice {
    /// Full volume and a flat equalizer.
    fn default() -> Self {
        Self {
            volume: Self::MAX_VOLUME,
            eq: EqChoice::default(),
        }
    }
}
