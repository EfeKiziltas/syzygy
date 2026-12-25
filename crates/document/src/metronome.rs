//! How the user has set the metronome.
//!
//! It belongs to the person and not to a pattern: it is kept with the
//! [`settings`](crate::settings) of the app, no pattern file or export has it, and Undo
//! does not know it.

use syzygy_audio::{ClickSound, CountIn, Metronome};
use syzygy_engine::BeatsPerBar;

use crate::volume::Volume;

/// What the controls of the metronome say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MetronomeChoice {
    /// Whether it is switched on. The rest is remembered while it is off.
    pub on: bool,
    /// What a click sounds like.
    pub sound: ClickSound,
    /// How loud the clicks are.
    pub volume: Volume,
    /// The length of a bar, whose first beat has a click of its own.
    pub beats_per_bar: BeatsPerBar,
    /// How long it counts before the tracks start.
    pub count_in: CountIn,
}

impl MetronomeChoice {
    /// The metronome to play at `sample_rate`, or `None` while it is off.
    ///
    /// This makes its clicks, so it is not for the audio thread.
    #[must_use]
    pub fn to_play(&self, sample_rate: u32) -> Option<Metronome> {
        let Self {
            on,
            sound,
            volume,
            beats_per_bar,
            count_in,
        } = *self;
        on.then(|| Metronome::new(sound, sample_rate, volume.gain(), beats_per_bar, count_in))
    }

    /// The bar that the user counts in: 4/4 while it is off.
    #[must_use]
    pub const fn bar(&self) -> BeatsPerBar {
        if self.on {
            self.beats_per_bar
        } else {
            BeatsPerBar::FOUR
        }
    }
}

/// Off, and set so that it is of use as soon as it is switched on.
impl Default for MetronomeChoice {
    fn default() -> Self {
        Self {
            on: false,
            sound: ClickSound::default(),
            volume: Volume::clamped(80),
            beats_per_bar: BeatsPerBar::default(),
            count_in: CountIn::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn while_it_is_off_nothing_is_played_and_a_bar_is_four_beats()
    -> Result<(), Box<dyn std::error::Error>> {
        let three = BeatsPerBar::new(3).ok_or("no bar of 3")?;
        let off = MetronomeChoice {
            beats_per_bar: three,
            ..MetronomeChoice::default()
        };
        assert!(!off.on && off.to_play(8_000).is_none());
        assert_eq!(off.bar(), BeatsPerBar::FOUR);
        let on = MetronomeChoice { on: true, ..off };
        assert!(on.to_play(8_000).is_some());
        assert_eq!(on.bar(), three);
        Ok(())
    }
}
