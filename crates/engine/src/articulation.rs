//! The playing part of a kit sound. The area or technique, the suggested
//! limb and the General MIDI approximation are independent of its timbre.

use crate::{Instrument, PercussionKey};

/// A hand or foot that can play one stroke at an instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Limb {
    /// Right hand.
    RightHand,
    /// Left hand.
    LeftHand,
    /// Right foot.
    RightFoot,
    /// Left foot.
    LeftFoot,
}

impl Limb {
    /// In the order of the limb selector.
    pub const ALL: [Self; 4] = crate::all_variants!(Limb: RightHand, LeftHand, RightFoot, LeftFoot);

    /// Either hand can move between drums. The feet stay on their pedals.
    #[must_use]
    pub const fn is_hand(self) -> bool {
        match self {
            Self::RightHand | Self::LeftHand => true,
            Self::RightFoot | Self::LeftFoot => false,
        }
    }

    /// The abbreviation for the score and saved patterns.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::RightHand => "RH",
            Self::LeftHand => "LH",
            Self::RightFoot => "RF",
            Self::LeftFoot => "LF",
        }
    }

    /// The full name, as read by a screen reader.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::RightHand => "Right hand",
            Self::LeftHand => "Left hand",
            Self::RightFoot => "Right foot",
            Self::LeftFoot => "Left foot",
        }
    }
}

/// What the hi-hat does at the stroke, in order of precedence on one pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Hat {
    /// The cymbals close and stay together.
    Closed,
    /// The foot brings them together, then releases them immediately.
    Splash,
    /// The cymbals rattle together.
    HalfOpen,
    /// The cymbals ring freely.
    Open,
}

impl Hat {
    /// The gap for the ringing sound, after the initial contact.
    #[must_use]
    pub const fn ringing(self) -> Self {
        match self {
            Self::Splash => Self::Open,
            Self::Closed | Self::HalfOpen | Self::Open => self,
        }
    }
}

/// How a drummer plays a stroke. Several sounds can suit the same stroke.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Articulation {
    /// Kick · Beater.
    Kick,
    /// Snare · Centre.
    SnareCentre,
    /// Snare · Rimshot.
    SnareRimshot,
    /// Snare · Rim.
    SnareRim,
    /// Snare · Edge.
    SnareEdge,
    /// Snare · Cross-stick.
    SnareCrossStick,
    /// Hi-hat · Bow · Closed.
    HatBowClosed,
    /// Hi-hat · Bow · Half-open.
    HatBowHalfOpen,
    /// Hi-hat · Bow · Open.
    HatBowOpen,
    /// Hi-hat · Edge · Closed.
    HatEdgeClosed,
    /// Hi-hat · Edge · Half-open.
    HatEdgeHalfOpen,
    /// Hi-hat · Edge · Open.
    HatEdgeOpen,
    /// Hi-hat · Bell · Closed.
    HatBellClosed,
    /// Hi-hat · Bell · Half-open.
    HatBellHalfOpen,
    /// Hi-hat · Bell · Open.
    HatBellOpen,
    /// Hi-hat · Pedal.
    HatPedal,
    /// Hi-hat · Foot splash.
    HatSplash,
    /// Ride · Bow.
    RideBow,
    /// Ride · Bell.
    RideBell,
    /// Ride · Edge.
    RideEdge,
    /// Cowbell · Body.
    Cowbell,
    /// Tom · Low · Centre.
    TomLowCentre,
    /// Tom · Low · Edge.
    TomLowEdge,
    /// Tom · Mid · Centre.
    TomMidCentre,
    /// Tom · Mid · Edge.
    TomMidEdge,
    /// Tom · High · Centre.
    TomHighCentre,
    /// Tom · High · Edge.
    TomHighEdge,
}

/// The musical defaults shared by the kit, the editor and export.
#[derive(Debug, Clone, Copy)]
pub struct ArticulationInfo {
    /// Stable identifier in the kit and saved instruments.
    pub id: &'static str,
    /// The drum or cymbal this belongs to.
    pub instrument: Instrument,
    /// What to play on it.
    pub label: &'static str,
    /// A suitable General MIDI note. Some techniques share one.
    pub key: PercussionKey,
    /// The suggested limb in a right-handed kit.
    pub limb: Limb,
    /// The hi-hat position, independent of the export key.
    pub hat: Option<Hat>,
}

impl Articulation {
    /// Every playing part, grouped in kit order.
    pub const ALL: [Self; 27] = crate::all_variants!(Articulation:
        Kick,
        SnareCentre, SnareRimshot, SnareRim,
        SnareEdge, SnareCrossStick,
        HatBowClosed, HatBowHalfOpen, HatBowOpen,
        HatEdgeClosed, HatEdgeHalfOpen, HatEdgeOpen,
        HatBellClosed, HatBellHalfOpen, HatBellOpen,
        HatPedal, HatSplash,
        RideBow, RideBell, RideEdge,
        Cowbell,
        TomLowCentre, TomLowEdge, TomMidCentre,
        TomMidEdge, TomHighCentre, TomHighEdge,
    );

    /// What this stroke means, even when it plays a WAV file.
    #[must_use]
    pub const fn info(self) -> ArticulationInfo {
        use Hat::{Closed, HalfOpen, Open};
        use Instrument::{Cowbell, HiHat, Kick, Ride, Snare, Tom};
        use Limb::{LeftFoot, LeftHand, RightFoot, RightHand};
        // General MIDI has no separate edge, rimshot or half-open hat.
        // 37 is specifically a side stick, and 40 is an electric snare.
        match self {
            Self::Kick => stroke("kick", Kick, "Beater", 36, RightFoot, None),
            Self::SnareCentre => stroke("snare_centre", Snare, "Centre", 38, LeftHand, None),
            Self::SnareRimshot => stroke("snare_rimshot", Snare, "Rimshot", 38, LeftHand, None),
            Self::SnareRim => stroke("snare_rim", Snare, "Rim", 38, LeftHand, None),
            Self::SnareEdge => stroke("snare_edge", Snare, "Edge", 38, LeftHand, None),
            Self::SnareCrossStick => stroke(
                "snare_cross_stick",
                Snare,
                "Cross-stick",
                37,
                LeftHand,
                None,
            ),
            Self::HatBowClosed => stick("hat_bow_closed", "Bow · Closed", Closed),
            Self::HatBowHalfOpen => stick("hat_bow_half_open", "Bow · Half-open", HalfOpen),
            Self::HatBowOpen => stick("hat_bow_open", "Bow · Open", Open),
            Self::HatEdgeClosed => stick("hat_edge_closed", "Edge · Closed", Closed),
            Self::HatEdgeHalfOpen => stick("hat_edge_half_open", "Edge · Half-open", HalfOpen),
            Self::HatEdgeOpen => stick("hat_edge_open", "Edge · Open", Open),
            Self::HatBellClosed => stick("hat_bell_closed", "Bell · Closed", Closed),
            Self::HatBellHalfOpen => stick("hat_bell_half_open", "Bell · Half-open", HalfOpen),
            Self::HatBellOpen => stick("hat_bell_open", "Bell · Open", Open),
            Self::HatPedal => stroke("hat_pedal", HiHat, "Pedal", 44, LeftFoot, Some(Closed)),
            Self::HatSplash => stroke(
                "hat_splash",
                HiHat,
                "Foot splash",
                46,
                LeftFoot,
                Some(Hat::Splash),
            ),
            Self::RideBow => stroke("ride_bow", Ride, "Bow", 51, RightHand, None),
            Self::RideBell => stroke("ride_bell", Ride, "Bell", 53, RightHand, None),
            Self::RideEdge => stroke("ride_edge", Ride, "Edge", 51, RightHand, None),
            Self::Cowbell => stroke("cowbell", Cowbell, "Body", 56, RightHand, None),
            Self::TomLowCentre => {
                stroke("tom_low_centre", Tom, "Low · Centre", 45, RightHand, None)
            }
            Self::TomLowEdge => stroke("tom_low_edge", Tom, "Low · Edge", 45, RightHand, None),
            Self::TomMidCentre => {
                stroke("tom_mid_centre", Tom, "Mid · Centre", 47, RightHand, None)
            }
            Self::TomMidEdge => stroke("tom_mid_edge", Tom, "Mid · Edge", 47, RightHand, None),
            Self::TomHighCentre => {
                stroke("tom_high_centre", Tom, "High · Centre", 50, RightHand, None)
            }
            Self::TomHighEdge => stroke("tom_high_edge", Tom, "High · Edge", 50, RightHand, None),
        }
    }

    /// What distinguishes strokes on a drum with more than one playing
    /// area. Use the same words on the sound button and the exported track.
    #[must_use]
    pub const fn area(self) -> Option<&'static str> {
        let info = self.info();
        match info.instrument {
            Instrument::Kick | Instrument::Cowbell => None,
            Instrument::Snare | Instrument::HiHat | Instrument::Ride | Instrument::Tom => {
                Some(info.label)
            }
        }
    }

    /// The part with this saved identifier.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|part| part.info().id == id)
    }
}

const fn stroke(
    id: &'static str,
    instrument: Instrument,
    label: &'static str,
    key: u8,
    limb: Limb,
    hat: Option<Hat>,
) -> ArticulationInfo {
    ArticulationInfo {
        id,
        instrument,
        label,
        key: PercussionKey::of_the_kit(key),
        limb,
        hat,
    }
}

const fn stick(id: &'static str, label: &'static str, position: Hat) -> ArticulationInfo {
    let key = match position {
        Hat::Closed => 42,
        Hat::HalfOpen | Hat::Open | Hat::Splash => 46,
    };
    stroke(
        id,
        Instrument::HiHat,
        label,
        key,
        Limb::RightHand,
        Some(position),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn ids_are_unique_even_when_notes_are_shared() {
        let mut names = HashSet::new();
        for part in Articulation::ALL {
            let info = part.info();
            assert_eq!(Articulation::from_id(info.id), Some(part));
            assert!(names.insert(crate::Part::from(part).label().into_owned()));
            assert_eq!(PercussionKey::new(info.key.number()), Some(info.key));
            assert_eq!(info.hat.is_some(), info.instrument == Instrument::HiHat);
        }
        assert_eq!(Articulation::from_id("ride"), None);
    }

    #[test]
    fn saved_stroke_ids_stay_with_the_same_kit_choices() {
        assert_eq!(
            Articulation::ALL.map(|s| s.info().id),
            [
                "kick",
                "snare_centre",
                "snare_rimshot",
                "snare_rim",
                "snare_edge",
                "snare_cross_stick",
                "hat_bow_closed",
                "hat_bow_half_open",
                "hat_bow_open",
                "hat_edge_closed",
                "hat_edge_half_open",
                "hat_edge_open",
                "hat_bell_closed",
                "hat_bell_half_open",
                "hat_bell_open",
                "hat_pedal",
                "hat_splash",
                "ride_bow",
                "ride_bell",
                "ride_edge",
                "cowbell",
                "tom_low_centre",
                "tom_low_edge",
                "tom_mid_centre",
                "tom_mid_edge",
                "tom_high_centre",
                "tom_high_edge",
            ]
        );
    }

    #[test]
    fn the_four_limbs_have_distinct_codes_and_names() {
        assert_eq!(Limb::ALL.map(Limb::code), ["RH", "LH", "RF", "LF"]);
        assert_eq!(
            Limb::ALL.map(Limb::name),
            ["Right hand", "Left hand", "Right foot", "Left foot"]
        );
    }
}
