use std::fmt;

use crate::{Articulation, PercussionKey};

/// A drum or cymbal that a track plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Instrument {
    /// Bass drum.
    Kick,
    /// Snare drum.
    Snare,
    /// Hi-hat.
    HiHat,
    /// Ride cymbal.
    Ride,
    /// Bell of the ride cymbal.
    RideBell,
    /// Cowbell.
    Cowbell,
    /// A tom.
    Tom,
}

/// What the rest of the program has to know to name an instrument.
struct Facts {
    name: &'static str,
    id: &'static str,
    stroke: Articulation,
}

const fn facts(name: &'static str, id: &'static str, stroke: Articulation) -> Facts {
    Facts { name, id, stroke }
}

impl Instrument {
    /// Every instrument, in display order.
    pub const ALL: [Self; 7] =
        crate::all_variants!(Instrument: Kick, Snare, HiHat, Ride, RideBell, Cowbell, Tom);

    /// The name, id and usual stroke of each instrument.
    const fn facts(self) -> Facts {
        match self {
            Self::Kick => facts("Kick", "kick", Articulation::Kick),
            Self::Snare => facts("Snare", "snare", Articulation::SnareCentre),
            Self::HiHat => facts("Hi-hat", "hi_hat", Articulation::HatBowClosed),
            Self::Ride => facts("Ride", "ride", Articulation::RideBow),
            Self::RideBell => facts("Ride bell", "ride_bell", Articulation::RideBell),
            Self::Cowbell => facts("Cowbell", "cowbell", Articulation::Cowbell),
            Self::Tom => facts("Tom", "tom", Articulation::TomLowCentre),
        }
    }

    /// The human-readable name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        self.facts().name
    }

    /// The name that saved files use. It never changes, so that old files can
    /// still be opened.
    #[must_use]
    pub const fn id(self) -> &'static str {
        self.facts().id
    }

    /// The instrument with this [`id`](Self::id), if there is one.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|instrument| instrument.id() == id)
    }

    /// The stroke when no other one is chosen.
    #[must_use]
    pub const fn default_stroke(self) -> Articulation {
        self.facts().stroke
    }

    /// The General MIDI key of its usual stroke.
    #[must_use]
    pub const fn key(self) -> PercussionKey {
        self.default_stroke().info().key
    }
}

impl fmt::Display for Instrument {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn an_instrument_is_shown_by_its_name() {
        let names = [
            "Kick",
            "Snare",
            "Hi-hat",
            "Ride",
            "Ride bell",
            "Cowbell",
            "Tom",
        ];
        assert_eq!(Instrument::ALL.map(Instrument::name), names);
        assert_eq!(Instrument::RideBell.to_string(), "Ride bell");
    }

    #[test]
    fn an_id_leads_back_to_its_instrument() {
        for instrument in Instrument::ALL {
            assert_eq!(Instrument::from_id(instrument.id()), Some(instrument));
        }
        assert_eq!(Instrument::from_id("gong"), None);
        assert_eq!(Instrument::from_id("Kick"), None);
    }

    #[test]
    fn instruments_do_not_share_a_name_an_id_or_a_midi_key() {
        let count = Instrument::ALL.len();
        let names: HashSet<_> = Instrument::ALL.iter().map(|one| one.name()).collect();
        let ids: HashSet<_> = Instrument::ALL.iter().map(|one| one.id()).collect();
        let keys: HashSet<_> = Instrument::ALL.iter().map(|one| one.key()).collect();
        assert_eq!((names.len(), ids.len(), keys.len()), (count, count, count));
        // General MIDI has percussion on the keys from 35 to 81.
        assert!(
            keys.iter()
                .all(|key| PercussionKey::new(key.number()) == Some(*key))
        );
    }

    #[test]
    fn the_ids_and_midi_keys_of_released_instruments_stay_as_they_are() {
        // Files that people have saved and exported depend on these.
        let released = [
            (Instrument::Kick, "kick", 36),
            (Instrument::Snare, "snare", 38),
            (Instrument::HiHat, "hi_hat", 42),
            (Instrument::Ride, "ride", 51),
            (Instrument::RideBell, "ride_bell", 53),
            (Instrument::Cowbell, "cowbell", 56),
            (Instrument::Tom, "tom", 45),
        ];
        for (instrument, id, midi_key) in released {
            assert_eq!((instrument.id(), instrument.key().number()), (id, midi_key));
        }
    }
}
