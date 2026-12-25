//! The instruments that a new sound can start from.

use syzygy_engine::{Instrument, PercussionKey};

use super::{Bell, Cymbal, Design, Drum};

/// One of the instruments that the factories know well. Every kind of design
/// has at least one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    /// The bass drum.
    Kick,
    /// The snare drum.
    Snare,
    /// A tom.
    Tom,
    /// The hi-hat.
    HiHat,
    /// The ride cymbal.
    Ride,
    /// The bell of the ride cymbal.
    RideBell,
    /// The cowbell.
    Cowbell,
}

impl Start {
    /// Every start, in the order a menu shows them.
    pub const ALL: [Self; 7] = [
        Self::Kick,
        Self::Snare,
        Self::Tom,
        Self::HiHat,
        Self::Ride,
        Self::RideBell,
        Self::Cowbell,
    ];

    /// The human-readable name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Kick => "Kick",
            Self::Snare => "Snare",
            Self::Tom => "Tom",
            Self::HiHat => "Hi-hat",
            Self::Ride => "Ride",
            Self::RideBell => "Ride bell",
            Self::Cowbell => "Cowbell",
        }
    }

    /// Where the knobs stand for it.
    #[must_use]
    pub const fn design(self) -> Design {
        match self {
            Self::Kick => Design::Drum(Drum::KICK),
            Self::Snare => Design::Drum(Drum::SNARE),
            Self::Tom => Design::Drum(Drum::TOM),
            Self::HiHat => Design::Cymbal(Cymbal::HI_HAT),
            Self::Ride => Design::Cymbal(Cymbal::RIDE),
            Self::RideBell => Design::Bell(Bell::RIDE_BELL),
            Self::Cowbell => Design::Bell(Bell::COWBELL),
        }
    }

    /// The key that General MIDI has it on.
    #[must_use]
    pub const fn key(self) -> PercussionKey {
        match self {
            Self::Kick => Instrument::Kick.key(),
            Self::Snare => Instrument::Snare.key(),
            Self::Tom => PercussionKey::LOW_TOM,
            Self::HiHat => Instrument::HiHat.key(),
            Self::Ride => Instrument::Ride.key(),
            Self::RideBell => Instrument::RideBell.key(),
            Self::Cowbell => Instrument::Cowbell.key(),
        }
    }

    /// The start that `design` equals, if it is still one.
    #[must_use]
    pub fn of(design: &Design) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|start| start.design() == *design)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_start_has_its_general_midi_key() {
        let keys = Start::ALL.map(|start| (start.name(), start.key().number()));
        assert_eq!(
            keys,
            [
                ("Kick", 36),
                ("Snare", 38),
                ("Tom", 45),
                ("Hi-hat", 42),
                ("Ride", 51),
                ("Ride bell", 53),
                ("Cowbell", 56),
            ]
        );
    }

    #[test]
    fn a_design_is_told_from_its_start_until_a_knob_is_turned() {
        for start in Start::ALL {
            let mut design = start.design();
            assert_eq!(Start::of(&design), Some(start));
            for knob in design.knobs() {
                *knob.value = *knob.range.start();
            }
            assert_eq!(Start::of(&design), None);
        }
    }
}
